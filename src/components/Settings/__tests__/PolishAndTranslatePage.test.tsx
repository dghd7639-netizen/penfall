import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import i18n from '../../../i18n'
import { useAppStore } from '../../../stores/appStore'
import * as tauri from '../../../lib/tauri'
import { PolishAndTranslatePage } from '../PolishAndTranslatePage'

vi.mock('../../../lib/tauri', () => ({
  benchLlmConnection: vi.fn().mockResolvedValue(120),
  fetchLlmModels: vi.fn().mockResolvedValue(['qwen-flash', 'qwen-plus']),
  getConfig: vi.fn(),
  getHotkeyRegistrationError: vi.fn().mockResolvedValue(null),
  getLatestMappingCandidate: vi.fn().mockResolvedValue(null),
  listCustomAppMappings: vi.fn().mockResolvedValue([]),
  readBackupCredential: vi.fn().mockResolvedValue(null),
  readCredential: vi.fn().mockResolvedValue('saved-qwen-key'),
  setAutoStart: vi.fn().mockResolvedValue(undefined),
  setCredential: vi.fn().mockResolvedValue(undefined),
  setFamilySceneAssignment: vi.fn().mockResolvedValue([]),
  updateConfig: vi.fn().mockResolvedValue(undefined),
}))

vi.mock('../../toast-service', () => ({
  toast: Object.assign(vi.fn(), { error: vi.fn(), success: vi.fn() }),
}))

describe('PolishAndTranslatePage', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    void i18n.changeLanguage('zh')
    useAppStore.setState(useAppStore.getInitialState())
    useAppStore.getState().setSavedConfig(useAppStore.getState().config)
    vi.mocked(tauri.readCredential).mockResolvedValue('saved-qwen-key')
    vi.mocked(tauri.updateConfig).mockResolvedValue(undefined)
  })

  afterEach(() => {
    cleanup()
    window.location.hash = ''
  })

  it('places AI polish master switch and 4 visual style cards above the collapsed LLM engine card', async () => {
    render(<PolishAndTranslatePage />)

    await waitFor(() => {
      expect(screen.getByText('已配置')).toBeInTheDocument()
    })

    const polishSwitch = screen.getByRole('switch', { name: 'AI 整理听写' })
    const engineSummary = screen.getByText('通义千问 · qwen-flash')
    expect(
      polishSwitch.compareDocumentPosition(engineSummary) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy()

    // 4 style cards and live preview are visible, raw API key input is collapsed
    for (const styleName of ['轻改', '清爽', '结构化', '专业']) {
      expect(screen.getByRole('radio', { name: new RegExp(styleName) })).toBeInTheDocument()
    }
    expect(
      screen.getByText('输出：“我们今天下午三点先把前端的设置页改一下吧”'),
    ).toBeInTheDocument()
    expect(screen.queryByPlaceholderText('输入 API 密钥...')).not.toBeInTheDocument()
  })

  it('updates live example preview and immediately persists when selecting a polish style', async () => {
    render(<PolishAndTranslatePage />)

    fireEvent.click(screen.getByRole('radio', { name: /结构化/ }))

    expect(
      screen.getByText('输出：“今日 15:00 计划：优先推进前端设置页优化”'),
    ).toBeInTheDocument()
    await waitFor(() => {
      expect(tauri.updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ polish_style: 'structured' }),
      )
    })
    expect(useAppStore.getState().config.polish_style).toBe('structured')
  })

  it('collapses style picker and shows direct-transcript hint when AI polish is turned off', async () => {
    render(<PolishAndTranslatePage />)

    fireEvent.click(screen.getByRole('switch', { name: 'AI 整理听写' }))

    expect(screen.queryByRole('radio', { name: /清爽/ })).toBeNull()
    expect(screen.getByText('关闭后将跳过大模型，直接输出语音识别原文。')).toBeInTheDocument()
    await waitFor(() => {
      expect(tauri.updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ polish_enabled: false }),
      )
    })
  })

  it('expands inline per-app writing modes and custom scenes inside the App Adaptation card', () => {
    render(<PolishAndTranslatePage />)

    expect(screen.queryByText('App 写作模式')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: /配置各应用写法与自定义场景/ }))

    expect(screen.getByText('App 写作模式')).toBeInTheDocument()
    expect(screen.getByText('我的场景')).toBeInTheDocument()
  })

  it('displays configured translate shortcut keycap and links back to General shortcuts', () => {
    const binding = { primary: 'LeftShift', modifiers: ['Fn'] }
    useAppStore.getState().updateConfig({
      hotkeys: {
        ...useAppStore.getState().config.hotkeys,
        translate: binding,
        translateBindings: [binding],
      },
    })
    useAppStore.getState().setSavedConfig(useAppStore.getState().config)

    render(<PolishAndTranslatePage />)

    const kbd = screen.getByText('Fn + LeftShift')
    expect(kbd.tagName).toBe('KBD')
    fireEvent.click(screen.getByRole('button', { name: '去通用修改' }))
    expect(window.location.hash).toBe('#/settings')
  })

  it('stages LLM model edits inside the bottom engine drawer until Apply, discarding on Cancel', async () => {
    render(<PolishAndTranslatePage />)
    await waitFor(() => expect(screen.getByText('已配置')).toBeInTheDocument())

    fireEvent.click(screen.getByRole('button', { name: '更换模型 / 密钥' }))
    const modelInput = screen.getByRole('textbox', { name: '模型' })
    expect(modelInput).toHaveValue('qwen-flash')

    fireEvent.change(modelInput, { target: { value: 'qwen-plus' } })
    expect(tauri.updateConfig).not.toHaveBeenCalled()
    expect(useAppStore.getState().config.llm_model).toBe('qwen-flash')

    // Cancel discards draft
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    expect(screen.queryByRole('textbox', { name: '模型' })).toBeNull()
    expect(useAppStore.getState().config.llm_model).toBe('qwen-flash')

    // Reopen, edit and Apply
    fireEvent.click(screen.getByRole('button', { name: '更换模型 / 密钥' }))
    fireEvent.change(screen.getByRole('textbox', { name: '模型' }), {
      target: { value: 'qwen-plus' },
    })
    fireEvent.click(screen.getByRole('button', { name: '应用配置' }))

    await waitFor(() => {
      expect(tauri.updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ llm_model: 'qwen-plus' }),
      )
    })
    expect(useAppStore.getState().config.llm_model).toBe('qwen-plus')
    expect(screen.queryByRole('textbox', { name: '模型' })).toBeNull()
  })
})
