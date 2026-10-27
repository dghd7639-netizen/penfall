import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { listen } from '@tauri-apps/api/event'
import { useAppStore } from '../../../stores/appStore'
import { DashscopeSetup } from '../DashscopeSetup'
import * as tauri from '../../../lib/tauri'

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }))
vi.mock('../../../lib/tauri', () => ({
  getCredentialStatus: vi.fn(),
  getLocalModelStatus: vi.fn(),
  startLocalModelDownload: vi.fn(),
  cancelLocalModelDownload: vi.fn(),
  deleteLocalModel: vi.fn(),
  setCredential: vi.fn(),
  updateConfig: vi.fn(),
  getConfig: vi.fn(),
  testSttConnection: vi.fn(),
  testLlmConnection: vi.fn(),
}))
afterEach(cleanup)
beforeEach(() => {
  vi.resetAllMocks()
  vi.mocked(listen).mockResolvedValue(() => {})
  Object.defineProperty(navigator, 'platform', { configurable: true, value: 'MacIntel' })
  useAppStore.setState({
    config: { ...useAppStore.getInitialState().config, polish_enabled: false },
  })
  vi.mocked(tauri.getCredentialStatus).mockResolvedValue({
    namespace: 'stt',
    provider: 'aliyun-qwen3-asr',
    hasSecret: false,
    storage: 'os-vault',
    updatedAt: null,
  })
  vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'notDownloaded' })
  vi.mocked(tauri.updateConfig).mockResolvedValue(undefined)
  vi.mocked(tauri.getConfig).mockImplementation(async () => useAppStore.getState().config)
})
describe('DashscopeSetup local recognition', () => {
  it('only offers local recognition on macOS', () => {
    Object.defineProperty(navigator, 'platform', { configurable: true, value: 'Win32' })
    render(<DashscopeSetup />)
    expect(screen.queryByRole('option', { name: /本地识别/ })).not.toBeInTheDocument()
  })
  it('gates saving, hides credentials until polish, and cancels when postponed', async () => {
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({
      state: 'downloading',
      stage: 'model',
      downloaded: 10,
      total: 100,
    })
    vi.mocked(tauri.cancelLocalModelDownload).mockResolvedValue({ state: 'notDownloaded' })
    render(<DashscopeSetup onSaved={vi.fn()} />)
    fireEvent.change(screen.getByLabelText('语音识别'), { target: { value: 'local-sensevoice' } })
    await waitFor(() => expect(screen.getByRole('button', { name: '保存并继续' })).toBeDisabled())
    expect(screen.getByText('请先下载模型')).toBeInTheDocument()
    expect(screen.queryByLabelText('DashScope API Key')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('阿里云地域（与密钥一致）')).not.toBeInTheDocument()
    fireEvent.click(screen.getByLabelText('启用 Qwen 轻度润色'))
    expect(screen.getByLabelText('DashScope API Key')).toBeInTheDocument()
    fireEvent.click(screen.getByRole('button', { name: '以后再下载' }))
    await waitFor(() => expect(tauri.cancelLocalModelDownload).toHaveBeenCalledOnce())
    await waitFor(() =>
      expect(screen.getByText('已改回阿里云；以后可以在设置里改用本地识别')).toBeInTheDocument(),
    )
    expect(screen.getByLabelText('语音识别')).toHaveValue('aliyun-qwen3-asr')
  })
  it('saves and tests the ready local model without an Aliyun STT test or credential', async () => {
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'ready' })
    vi.mocked(tauri.testSttConnection).mockResolvedValue(true)
    const onSaved = vi.fn()
    render(<DashscopeSetup onSaved={onSaved} />)
    fireEvent.change(screen.getByLabelText('语音识别'), { target: { value: 'local-sensevoice' } })
    const save = screen.getByRole('button', { name: '保存并测试连接（可能计费）' })
    await waitFor(() => expect(save).toBeEnabled())
    fireEvent.click(save)
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce())
    expect(tauri.testSttConnection).toHaveBeenCalledWith('', 'local-sensevoice')
    expect(tauri.setCredential).not.toHaveBeenCalled()
    expect(tauri.testLlmConnection).not.toHaveBeenCalled()
  })
})
