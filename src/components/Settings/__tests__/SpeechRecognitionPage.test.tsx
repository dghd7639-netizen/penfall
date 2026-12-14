import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import '../../../i18n'
import { useAppStore } from '../../../stores/appStore'
import * as tauri from '../../../lib/tauri'
import { SpeechRecognitionPage } from '../SpeechRecognitionPage'

vi.mock('../../../lib/tauri', () => ({
  benchSttConnection: vi.fn().mockResolvedValue(95),
  getConfig: vi.fn(),
  updateConfig: vi.fn().mockResolvedValue(undefined),
  fetchSttModels: vi.fn().mockResolvedValue([]),
  fetchAliyunSttModels: vi.fn().mockResolvedValue([]),
  probeSttModel: vi.fn().mockResolvedValue(80),
  getSttRecordingCapability: vi.fn().mockResolvedValue({
    capability: {
      registryVersion: 1,
      providerId: 'aliyun-qwen3-asr',
      transport: 'streaming',
      recommendedMaxSeconds: 300,
      hardMaxSeconds: 1800,
      maxUploadBytes: null,
      source: 'productSafety',
      explanationKey: 'recordingLimits.reasons.productSafety',
    },
    mode: 'auto',
    requestedSeconds: 300,
    effectiveMaxSeconds: 300,
  }),
  getSttProviderDiagnostics: vi.fn().mockResolvedValue(null),
  getHotkeyRegistrationError: vi.fn().mockResolvedValue(null),
  getLocalModelStatus: vi.fn().mockResolvedValue({ state: 'notDownloaded' }),
  readCredential: vi.fn().mockResolvedValue('saved-dashscope-key'),
  setCredential: vi.fn().mockResolvedValue(undefined),
  setAutoStart: vi.fn().mockResolvedValue(undefined),
}))

vi.mock('../../toast-service', () => ({
  toast: Object.assign(vi.fn(), { error: vi.fn(), success: vi.fn() }),
}))

describe('SpeechRecognitionPage', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useAppStore.setState(useAppStore.getInitialState())
    useAppStore.getState().setSavedConfig(useAppStore.getState().config)
    vi.mocked(tauri.readCredential).mockResolvedValue('saved-dashscope-key')
    vi.mocked(tauri.updateConfig).mockResolvedValue(undefined)
  })

  afterEach(cleanup)

  it('starts with collapsed Engine Summary Card when credential is configured, showing spoken language below', async () => {
    render(<SpeechRecognitionPage />)

    await waitFor(() => {
      expect(screen.getByText('已配置')).toBeInTheDocument()
    })

    expect(screen.getByText('阿里云 · qwen3-asr-flash-realtime')).toBeInTheDocument()
    expect(screen.queryByPlaceholderText('输入 API 密钥...')).not.toBeInTheDocument()
    expect(screen.getByRole('combobox', { name: '说话语种' })).toHaveTextContent('中文')
    expect(await screen.findByRole('combobox', { name: '单次录音时长' })).toBeInTheDocument()
  })

  it('auto-saves spoken language changes immediately without opening the engine drawer', async () => {
    render(<SpeechRecognitionPage />)

    const langSelect = screen.getByRole('combobox', { name: '说话语种' })
    fireEvent.click(langSelect)
    fireEvent.click(screen.getByRole('option', { name: 'English' }))

    await waitFor(() => {
      expect(tauri.updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ stt_language: 'en' }),
      )
    })
    expect(useAppStore.getState().config.stt_language).toBe('en')
  })

  it('stages engine changes inside the drawer until Apply is clicked, and discards on Cancel', async () => {
    render(<SpeechRecognitionPage />)
    await waitFor(() => expect(screen.getByText('已配置')).toBeInTheDocument())

    // Open drawer
    fireEvent.click(screen.getByRole('button', { name: '更换模型 / 密钥' }))
    const regionSelect = screen.getByRole('combobox', { name: '服务区域' })
    expect(regionSelect).toHaveValue('china-mainland')

    // Edit region in draft — must NOT persist yet
    fireEvent.change(regionSelect, { target: { value: 'international' } })
    expect(tauri.updateConfig).not.toHaveBeenCalled()
    expect(useAppStore.getState().config.stt_aliyun_qwen_region).toBe('china-mainland')

    // Cancel discards draft
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByRole('combobox', { name: '服务区域' })).toBeNull()
    expect(useAppStore.getState().config.stt_aliyun_qwen_region).toBe('china-mainland')

    // Reopen, edit and Apply
    fireEvent.click(screen.getByRole('button', { name: '更换模型 / 密钥' }))
    fireEvent.change(screen.getByRole('combobox', { name: '服务区域' }), {
      target: { value: 'international' },
    })
    fireEvent.click(screen.getByRole('button', { name: '应用配置' }))

    await waitFor(() => {
      expect(tauri.updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ stt_aliyun_qwen_region: 'international' }),
      )
    })
    expect(useAppStore.getState().config.stt_aliyun_qwen_region).toBe('international')
    expect(screen.queryByRole('combobox', { name: '服务区域' })).toBeNull()
  })

  it('auto-expands the engine drawer when required API key is missing', async () => {
    vi.mocked(tauri.readCredential).mockResolvedValue(null)

    render(<SpeechRecognitionPage />)

    await waitFor(() => {
      expect(screen.getByPlaceholderText('输入 API 密钥...')).toBeInTheDocument()
    })
    expect(screen.getByText('待配置密钥')).toBeInTheDocument()
  })
})
