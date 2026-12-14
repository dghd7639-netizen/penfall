/**
 * Settings 组件测试集
 *
 * 覆盖以下范围：
 * 1. 单层路由面板切换与通用页分组卡片（含界面语言归位）
 * 2. ScenesPane 本地场景与 App 写作模式
 * 3. 动画结构 — motion wrapper 正常渲染
 * 4. appStore.llmModels — 状态提升：初始值、读写、reset
 * 5. LlmPane provider 切换与缓存
 * 6. 分层自动保存与失败回滚事务（无 DirtyBar）
 * 7. appStore getInitialState — llmModels 在 reset 后为空数组
 */

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, waitFor, act, cleanup, within } from '@testing-library/react'
import React from 'react'
import { useAppStore } from '../../../stores/appStore'
import { LlmPane } from '../LlmPane'
import { ScenesPane } from '../ScenesPane'

afterEach(() => {
  cleanup()
  window.location.hash = ''
})

// ─── Mock framer-motion ───────────────────────────────────────────────────────
const MOTION_PROPS = new Set([
  'initial',
  'animate',
  'exit',
  'transition',
  'variants',
  'whileHover',
  'whileTap',
  'whileFocus',
  'whileDrag',
  'whileInView',
  'layoutId',
  'layout',
  'drag',
  'dragConstraints',
  'onAnimationComplete',
])
const motionComponentCache = new Map<string, React.ComponentType<any>>()

vi.mock('framer-motion', () => ({
  AnimatePresence: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  motion: new Proxy(
    {},
    {
      get: (_t, tag: string) => {
        if (!motionComponentCache.has(tag)) {
          motionComponentCache.set(tag, ({ children, ...rest }: any) => {
            const domProps: Record<string, unknown> = {}
            for (const [k, v] of Object.entries(rest)) {
              if (!MOTION_PROPS.has(k)) domProps[k] = v
            }
            return React.createElement(tag as string, { 'data-motion': tag, ...domProps }, children)
          })
        }
        return motionComponentCache.get(tag)
      },
    },
  ),
}))

// ─── Mock react-i18next ───────────────────────────────────────────────────────
vi.mock('react-i18next', async (importOriginal) => {
  const actual = await importOriginal<typeof import('react-i18next')>()
  return {
    ...actual,
    useTranslation: () => ({
      t: (key: string) =>
        ({
          'settings.unsavedChanges': 'Unsaved changes',
          'settings.autoSaved': 'Saved',
          'common.save': 'Save',
          'common.saving': 'Saving...',
          'common.reset': 'Reset',
          'common.connectionFail': 'Connection failed',
        })[key] ?? key,
      i18n: { language: 'zh', changeLanguage: vi.fn() },
    }),
  }
})

// ─── Mock Tauri plugins / lib/tauri ──────────────────────────────────────────
vi.mock('../../../lib/tauri', () => ({
  getLocalModelStatus: vi.fn().mockResolvedValue({ state: 'notDownloaded' }),
  getConfig: vi.fn().mockResolvedValue(null),
  getSttRecordingCapability: vi.fn().mockResolvedValue({
    capability: {
      registryVersion: 1,
      providerId: 'glm-asr',
      transport: 'fileUpload',
      recommendedMaxSeconds: 30,
      hardMaxSeconds: 30,
      maxUploadBytes: 24 * 1024 * 1024,
      source: 'provider',
      explanationKey: 'recordingLimits.reasons.providerDuration',
    },
    mode: 'auto',
    requestedSeconds: 30,
    effectiveMaxSeconds: 30,
  }),
  getSttProviderDiagnostics: vi.fn().mockResolvedValue(null),
  updateHotkey: vi.fn().mockResolvedValue(undefined),
  updateAskHotkey: vi.fn().mockResolvedValue(undefined),
  askAnything: vi.fn().mockResolvedValue('A concise answer.'),
  showAskWindow: vi.fn().mockResolvedValue(undefined),
  startAskFlow: vi.fn().mockResolvedValue(undefined),
  startAskDictation: vi.fn().mockResolvedValue(undefined),
  stopAskDictation: vi.fn().mockResolvedValue({
    question: 'What is OpenTypeless?',
    answer: 'A concise answer.',
  }),
  abortAskDictation: vi.fn().mockResolvedValue(undefined),
  pauseHotkey: vi.fn().mockResolvedValue(undefined),
  resumeHotkey: vi.fn().mockResolvedValue(undefined),
  openRecordingsDir: vi.fn().mockResolvedValue('/tmp/recordings'),
  previewCueSound: vi.fn().mockResolvedValue(undefined),
  captureMouseButton: vi.fn().mockResolvedValue(2),
  checkAccessibilityPermission: vi.fn().mockResolvedValue(true),
  requestAccessibilityPermission: vi.fn().mockResolvedValue(true),
  waitForAccessibilityPermission: vi.fn().mockResolvedValue(true),
  getPlatformCapabilities: vi.fn().mockResolvedValue({
    os: 'macos',
    sessionType: 'unknown',
    globalHotkeyReliable: true,
    keyboardOutputReliable: true,
    clipboardAutoPasteReliable: true,
  }),
  getHotkeyRegistrationError: vi.fn().mockResolvedValue(null),
  getHotkeyStatus: vi.fn().mockResolvedValue({
    dictation: { value: 'Ctrl+/', valid: true },
    ask: { value: 'Ctrl+.', valid: true },
    conflict: false,
    registration_error: null,
    roles: [
      {
        role: 'dictation',
        index: 0,
        display: 'Ctrl+/',
        backend: 'tauriGlobalShortcut',
        valid: true,
        conflictWith: null,
        adapter: 'tauriGlobalShortcut',
        state: 'installed',
        message: null,
        lastError: null,
      },
      {
        role: 'ask',
        index: 0,
        display: 'Ctrl+.',
        backend: 'tauriGlobalShortcut',
        valid: true,
        conflictWith: null,
        adapter: 'tauriGlobalShortcut',
        state: 'installed',
        message: null,
        lastError: null,
      },
    ],
    capability: {
      platform: 'macos',
      sessionType: 'unknown',
      supportsGlobalHotkey: true,
      supportsHoldMode: true,
      supportsReleasedEdge: true,
      supportsSideSpecificModifiers: false,
      requiresAccessibilityPermission: false,
      statusHint: null,
    },
  }),
  getSystemDiagnostics: vi.fn().mockResolvedValue({
    checkedAt: '2026-07-06T00:00:00',
    rows: [
      {
        id: 'microphone',
        status: 'ok',
        message: 'Built-in microphone / 48000 Hz',
        action: null,
        lastCheckedAt: '2026-07-06T00:00:00',
      },
      {
        id: 'hotkey',
        status: 'warning',
        message: 'Global hotkeys may be limited',
        action: null,
        lastCheckedAt: '2026-07-06T00:00:00',
      },
    ],
  }),
  setAutoStart: vi.fn().mockResolvedValue(undefined),
  testSttConnection: vi.fn().mockResolvedValue(true),
  testLlmConnection: vi.fn().mockResolvedValue(true),
  readCredential: vi.fn().mockResolvedValue(null),
  readBackupCredential: vi.fn().mockResolvedValue(null),
  setCredential: vi.fn().mockResolvedValue(undefined),
  getCredentialStatus: vi.fn().mockResolvedValue({
    namespace: 'stt',
    provider: 'aliyun-qwen3-asr',
    hasSecret: false,
    storage: 'os-vault',
    updatedAt: null,
  }),
  fetchLlmModels: vi.fn().mockResolvedValue(['gpt-4o', 'gpt-3.5-turbo']),
  getLlmModelCapability: vi.fn().mockResolvedValue('unknown'),
  addDictionaryEntry: vi.fn().mockResolvedValue(undefined),
  updateDictionaryEntry: vi.fn().mockResolvedValue(undefined),
  removeDictionaryEntry: vi.fn().mockResolvedValue(undefined),
  getDictionary: vi.fn().mockResolvedValue([]),
  addCorrectionRule: vi.fn().mockResolvedValue(undefined),
  updateCorrectionRule: vi.fn().mockResolvedValue(undefined),
  removeCorrectionRule: vi.fn().mockResolvedValue(undefined),
  setCorrectionRuleEnabled: vi.fn().mockResolvedValue(undefined),
  getCorrectionRules: vi.fn().mockResolvedValue([]),
  previewDictionaryImport: vi.fn().mockResolvedValue({
    accepted: 0,
    skippedDuplicates: 0,
    skippedInvalid: 0,
    errors: [],
  }),
  commitDictionaryImport: vi.fn().mockResolvedValue({
    accepted: 0,
    skippedDuplicates: 0,
    skippedInvalid: 0,
    errors: [],
  }),
  exportDictionaryJson: vi.fn().mockResolvedValue('{}'),
  exportDictionaryCsv: vi.fn().mockResolvedValue(''),
  getLatestMappingCandidate: vi.fn().mockResolvedValue(null),
  listCustomAppMappings: vi.fn().mockResolvedValue([]),
  setFamilySceneAssignment: vi.fn().mockResolvedValue([]),
  updateConfig: vi.fn().mockResolvedValue(undefined),
}))

vi.mock('../../../components/toast-service', () => ({
  toast: Object.assign(vi.fn(), { error: vi.fn(), success: vi.fn() }),
}))

vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }))

const mockAuthState = {
  user: null,
  plan: 'free',
  source: 'free',
  cloudWordsLimit: 0,
  licenseStatus: null,
}

vi.mock('../../../stores/authStore', () => ({
  hasManagedCloudAccess: (state: typeof mockAuthState) =>
    state.licenseStatus !== 'refunded' &&
    state.licenseStatus !== 'deactivated' &&
    ((state.source === 'creem' && state.cloudWordsLimit > 0) ||
      (state.source === 'appsumo' &&
        state.cloudWordsLimit > 0 &&
        state.licenseStatus === 'active') ||
      state.plan === 'pro'),
  useAuthStore: (selector: any) =>
    typeof selector === 'function' ? selector(mockAuthState) : mockAuthState,
}))

import { Settings } from '../index'
import {
  checkAccessibilityPermission,
  getConfig,
  getHotkeyRegistrationError,
  listCustomAppMappings,
  setFamilySceneAssignment,
  setAutoStart,
  updateConfig,
} from '../../../lib/tauri'
import { toast } from '../../../components/toast-service'
import type { HotkeyStatus } from '../../../lib/tauri'

function mockHotkeyStatus(overrides: Partial<HotkeyStatus> = {}): HotkeyStatus {
  return {
    dictation: { value: 'Ctrl+/', valid: true },
    ask: { value: 'Ctrl+.', valid: true },
    conflict: false,
    registration_error: null,
    roles: [
      {
        role: 'dictation',
        index: 0,
        display: 'Ctrl+/',
        backend: 'tauriGlobalShortcut',
        valid: true,
        conflictWith: null,
        adapter: 'tauriGlobalShortcut',
        state: 'installed',
        message: null,
        lastError: null,
      },
      {
        role: 'ask',
        index: 0,
        display: 'Ctrl+.',
        backend: 'tauriGlobalShortcut',
        valid: true,
        conflictWith: null,
        adapter: 'tauriGlobalShortcut',
        state: 'installed',
        message: null,
        lastError: null,
      },
    ],
    capability: {
      platform: 'macos',
      sessionType: 'unknown',
      supportsGlobalHotkey: true,
      supportsHoldMode: true,
      supportsReleasedEdge: true,
      supportsSideSpecificModifiers: false,
      requiresAccessibilityPermission: false,
      statusHint: null,
    },
    ...overrides,
  }
}

function resetStore() {
  useAppStore.setState(useAppStore.getInitialState())
}

function seedSavedConfig() {
  const { config } = useAppStore.getState()
  useAppStore.getState().setSavedConfig(config)
}

function navigatePane(pane: 'general' | 'stt' | 'polish' | 'dictionary' | 'about') {
  act(() => {
    window.location.hash = pane === 'general' ? '#/settings' : `#/settings?pane=${pane}`
    window.dispatchEvent(new HashChangeEvent('hashchange'))
  })
}

function renderSettings(pane: 'general' | 'stt' | 'polish' | 'dictionary' | 'about' = 'general') {
  window.location.hash = pane === 'general' ? '#/settings' : `#/settings?pane=${pane}`
  return render(<Settings />)
}

// ─────────────────────────────────────────────────────────────────────────────
// 1. 单层路由面板切换与通用页分组卡片
// ─────────────────────────────────────────────────────────────────────────────
describe('Settings 单层路由与通用页', () => {
  beforeEach(() => {
    resetStore()
    seedSavedConfig()
    vi.mocked(updateConfig).mockClear()
  })

  it('shows dictation, output, rescued UI language and local history without Ask controls', () => {
    renderSettings('general')
    expect(screen.getByText('settings.dictationHotkey')).toBeDefined()
    expect(screen.getByText('settings.dictationMode')).toBeDefined()
    expect(screen.getByText('settings.outputMode')).toBeDefined()
    expect(screen.getByText('settings.uiLanguage')).toBeDefined()
    expect(screen.getByText('历史记录与隐私')).toBeDefined()
    expect(screen.getByText('30 天')).toBeDefined()
    expect(screen.queryByText('settings.askHotkey')).toBeNull()
    expect(screen.getByText('settings.translateHotkey')).toBeDefined()
  })

  it('rescues UI language from About into General and auto-saves immediately on change', async () => {
    renderSettings('general')
    const langSelect = screen.getByRole('combobox', { name: 'settings.uiLanguage' })
    fireEvent.click(langSelect)
    fireEvent.click(screen.getByRole('option', { name: 'English' }))

    await waitFor(() => {
      expect(useAppStore.getState().config.ui_language).toBe('en')
      expect(vi.mocked(updateConfig)).toHaveBeenCalledWith(
        expect.objectContaining({ ui_language: 'en' }),
      )
    })

    navigatePane('about')
    expect(screen.getByText('settings.openSource')).toBeInTheDocument()
    expect(screen.queryByRole('combobox', { name: 'settings.uiLanguage' })).toBeNull()
    expect(screen.queryByText('settings.language')).toBeNull()
  })

  it('lets the user switch Appearance theme immediately from General settings', async () => {
    renderSettings('general')
    fireEvent.click(screen.getByRole('button', { name: 'settings.themeDark' }))

    await waitFor(() => {
      expect(useAppStore.getState().config.theme).toBe('dark')
      expect(vi.mocked(updateConfig)).toHaveBeenCalledWith(
        expect.objectContaining({ theme: 'dark' }),
      )
    })
  })

  it('adds a translate shortcut binding through the General pane and auto-saves', async () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })

    try {
      const { container } = renderSettings('general')
      const translateList = container.querySelector('[data-hotkey-role="translate"]') as HTMLElement
      expect(translateList).not.toBeNull()

      fireEvent.click(within(translateList).getByRole('button', { name: 'settings.shortcutAdd' }))
      fireEvent.click(within(translateList).getByRole('button', { name: 'Fn + Left Shift' }))

      const expectedBinding = { primary: 'LeftShift', modifiers: ['Fn'] }
      expect(useAppStore.getState().config.hotkeys.translateBindings).toEqual([expectedBinding])
      expect(useAppStore.getState().config.hotkeys.translate).toEqual(expectedBinding)
      await waitFor(() => {
        expect(vi.mocked(updateConfig)).toHaveBeenCalled()
      })
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('keeps startup and capsule preferences under Advanced', () => {
    renderSettings('general')
    expect(screen.getByText('历史记录与隐私')).toBeDefined()
    expect(screen.queryByText('settings.launchAtStartup')).toBeNull()
    fireEvent.click(screen.getByText('settings.advancedGeneral'))
    expect(screen.getByText('settings.launchAtStartup')).toBeDefined()
    expect(screen.getByText('settings.hideCapsuleWhenIdle')).toBeDefined()
    expect(screen.queryByText('settings.askHotkey')).toBeNull()
  })

  it('does not show a Wayland limitation while platform capabilities are still loading', () => {
    useAppStore.getState().setPlatformCapabilities(null)
    renderSettings('general')
    expect(screen.queryByText('settings.waylandHotkeyLimited')).toBeNull()
  })

  it('General pane leaves macOS Accessibility to the global permission banner', () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })
    const mockCheckAccessibilityPermission = vi.mocked(checkAccessibilityPermission)
    mockCheckAccessibilityPermission.mockClear()

    try {
      renderSettings('general')
      expect(screen.queryByText('settings.accessibilityPermission')).toBeNull()
      expect(screen.queryByText('settings.accessibilityRequired')).toBeNull()
      expect(screen.queryByText('settings.grantPermission')).toBeNull()
      expect(mockCheckAccessibilityPermission).not.toHaveBeenCalled()
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('allows disabling local history without clearing it', async () => {
    renderSettings('general')
    const historySwitch = screen.getByRole('switch', { name: '在本机保存文字历史' })
    fireEvent.click(historySwitch)
    expect(useAppStore.getState().config.history_enabled).toBe(false)
    expect(screen.getByText('历史页可清空已有记录', { exact: false })).toBeDefined()
    await waitFor(() => {
      expect(vi.mocked(updateConfig)).toHaveBeenCalledWith(
        expect.objectContaining({ history_enabled: false }),
      )
    })
  })

  it('allows toggling raw audio recording storage', async () => {
    renderSettings('general')
    const rawAudioSwitch = screen.getByRole('switch', { name: '在本机保存原始录音' })
    fireEvent.click(rawAudioSwitch)
    expect(useAppStore.getState().config.save_raw_audio).toBe(true)
    expect(screen.getByText('打开录音文件夹')).toBeDefined()
    await waitFor(() => {
      expect(vi.mocked(updateConfig)).toHaveBeenCalledWith(
        expect.objectContaining({ save_raw_audio: true }),
      )
    })
  })

  it('General pane shows compact hotkey conflict status', async () => {
    const { getHotkeyStatus } = await import('../../../lib/tauri')
    vi.mocked(getHotkeyStatus).mockResolvedValueOnce(
      mockHotkeyStatus({
        ask: { value: 'Ctrl+/', valid: true },
        conflict: true,
      }),
    )

    renderSettings('general')
    expect(await screen.findByText('settings.hotkeyConflict')).toBeDefined()
  })

  it('does not duplicate an Accessibility-limited Fn registration failure', () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })
    useAppStore.getState().setAccessibilityTrusted(false)
    useAppStore
      .getState()
      .setHotkeyRegistrationError(
        'Failed to create macOS native hotkey EventTap; Accessibility permission may be denied',
      )

    try {
      renderSettings('general')
      expect(screen.queryByText('settings.hotkeyRegistrationFailed')).toBeNull()
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('keeps unrelated shortcut registration failures visible', () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })
    useAppStore.getState().setAccessibilityTrusted(false)
    useAppStore.getState().setHotkeyRegistrationError('Shortcut is already registered')

    try {
      renderSettings('general')
      expect(screen.getByText('settings.hotkeyRegistrationFailed')).toBeDefined()
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('clears stale shortcut registration failures when current status recovered', async () => {
    const { getHotkeyStatus } = await import('../../../lib/tauri')
    useAppStore.getState().setHotkeyRegistrationError('Shortcut is already registered')
    vi.mocked(getHotkeyStatus).mockResolvedValueOnce(
      mockHotkeyStatus({
        registration_error: null,
      }),
    )

    renderSettings('general')

    await waitFor(() => {
      expect(useAppStore.getState().hotkeyRegistrationError).toBeNull()
    })
    expect(screen.queryByText('settings.hotkeyRegistrationFailed')).toBeNull()
  })

  it('re-registers failed Fn hotkeys after macOS Accessibility permission is granted', async () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })
    const { resumeHotkey } = await import('../../../lib/tauri')
    useAppStore.getState().setAccessibilityTrusted(true)
    useAppStore
      .getState()
      .setHotkeyRegistrationError(
        'Failed to create macOS native hotkey EventTap; Accessibility permission may be denied',
      )

    try {
      renderSettings('general')

      await waitFor(() => {
        expect(resumeHotkey).toHaveBeenCalled()
      })
      expect(useAppStore.getState().hotkeyRegistrationError).toBeNull()
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('renders native single-key dictation hotkeys without marking them invalid', async () => {
    const { getHotkeyStatus } = await import('../../../lib/tauri')
    vi.mocked(getHotkeyStatus).mockResolvedValueOnce(
      mockHotkeyStatus({
        dictation: { value: 'RightAlt', valid: true },
      }),
    )
    useAppStore.getState().updateConfig({ hotkey: 'RightAlt' })
    seedSavedConfig()

    renderSettings('general')

    expect(await screen.findByText('RightAlt')).toBeDefined()
    expect(screen.queryByText('settings.hotkeyInvalid')).toBeNull()
  })

  it('separates Speech Recognition and Polish & Translate into distinct panes', () => {
    renderSettings('stt')
    expect(screen.getByRole('heading', { name: 'settings.speechRecognition' })).toBeInTheDocument()
    expect(screen.queryByText('settings.enableAiPolish')).toBeNull()

    navigatePane('polish')
    expect(screen.getByRole('heading', { name: 'settings.polishAndTranslate' })).toBeInTheDocument()
    expect(screen.getByText('settings.enableAiPolish')).toBeInTheDocument()
  })

  it('renders Dictionary pane and updates PageHeader title on hash navigation', () => {
    renderSettings('dictionary')
    expect(
      screen.getByRole('heading', { name: 'settings.dictionaryAndHotwords' }),
    ).toBeInTheDocument()
    expect(screen.getByPlaceholderText('dictionary.word')).toBeInTheDocument()

    navigatePane('about')
    expect(screen.getByRole('heading', { name: 'settings.about' })).toBeInTheDocument()
    expect(screen.getByText('settings.openSource')).toBeInTheDocument()
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 2. ScenesPane 本地自定义场景与 App 写作模式
// ─────────────────────────────────────────────────────────────────────────────
describe('ScenesPane local custom scenes', () => {
  beforeEach(() => {
    resetStore()
    seedSavedConfig()
    vi.mocked(updateConfig).mockClear()
    vi.mocked(listCustomAppMappings).mockReset().mockResolvedValue([])
    vi.mocked(setFamilySceneAssignment).mockReset().mockResolvedValue([])
  })

  it('shows app writing modes with representative app logos and editable scene choices', async () => {
    useAppStore.getState().setConfig({
      ...useAppStore.getState().config,
      custom_scenes: [
        {
          id: 'custom_email',
          name: 'Warm Email',
          description: '',
          prompt_template: 'Use a warm email tone.',
          created_at: '',
          updated_at: '',
        },
      ],
      family_scene_assignments: [{ family: 'email', scene_id: 'custom_email' }],
    })
    seedSavedConfig()

    render(<ScenesPane />)

    expect(listCustomAppMappings).not.toHaveBeenCalled()
    expect(screen.getByText('scenes.appWritingModes')).toBeInTheDocument()
    expect(screen.getByText('contextFamilies.email')).toBeInTheDocument()
    expect(screen.getByLabelText('Gmail')).toBeInTheDocument()
    expect(screen.getByLabelText('Apple Mail')).toBeInTheDocument()
    expect(screen.getByText('contextFamilies.work_chat')).toBeInTheDocument()
    expect(screen.getByLabelText('Slack')).toBeInTheDocument()
    expect(screen.getByLabelText('Lark')).toBeInTheDocument()

    const emailSelect = screen.getByLabelText('contextFamilies.email scenes.appWritingScene')
    expect(emailSelect).toHaveValue('custom_email')
    const workChatSelect = screen.getByLabelText(
      'contextFamilies.work_chat scenes.appWritingScene',
    ) as HTMLSelectElement
    expect(workChatSelect).toHaveValue('')
    expect(workChatSelect.selectedOptions[0]?.textContent).toBe('scenes.systemModes.work_chat')
  })

  it('persists app writing mode scene choices directly', async () => {
    useAppStore.getState().setConfig({
      ...useAppStore.getState().config,
      custom_scenes: [
        {
          id: 'custom_email',
          name: 'Warm Email',
          description: '',
          prompt_template: 'Use a warm email tone.',
          created_at: '',
          updated_at: '',
        },
      ],
    })
    seedSavedConfig()
    const persistedAssignments = [{ family: 'email' as const, scene_id: 'custom_email' }]
    vi.mocked(setFamilySceneAssignment).mockResolvedValue(persistedAssignments)

    render(<ScenesPane />)

    fireEvent.change(screen.getByLabelText('contextFamilies.email scenes.appWritingScene'), {
      target: { value: 'custom_email' },
    })

    await waitFor(() => {
      expect(setFamilySceneAssignment).toHaveBeenCalledWith('email', 'custom_email')
      expect(useAppStore.getState().config.family_scene_assignments).toEqual(persistedAssignments)
      expect(useAppStore.getState().savedConfig?.family_scene_assignments).toEqual(
        persistedAssignments,
      )
    })
  })

  it('lets users edit and reset system scenes from My Scenes', async () => {
    render(<ScenesPane />)

    fireEvent.click(screen.getAllByText('scenes.systemModes.email')[1])
    fireEvent.click(screen.getByText('scenes.edit'))
    expect(screen.queryByLabelText('scenes.sceneName')).not.toBeInTheDocument()
    expect(screen.queryByLabelText('scenes.sceneDescription')).not.toBeInTheDocument()
    fireEvent.change(screen.getByLabelText('scenes.promptTemplate'), {
      target: { value: 'Use a warm email body with concise bullets.' },
    })
    fireEvent.click(screen.getAllByText('Save')[0])

    await waitFor(() => expect(vi.mocked(updateConfig)).toHaveBeenCalledTimes(1))
    expect(useAppStore.getState().config.system_scene_overrides).toEqual([
      {
        id: 'system_email',
        prompt_template: 'Use a warm email body with concise bullets.',
      },
    ])

    fireEvent.click(await screen.findByText('scenes.resetSystemScene'))

    await waitFor(() => expect(vi.mocked(updateConfig)).toHaveBeenCalledTimes(2))
    expect(useAppStore.getState().config.system_scene_overrides).toEqual([])
  })

  it('creates a local scene without exposing global activation', async () => {
    render(<ScenesPane />)

    fireEvent.click(screen.getByText('scenes.newScene'))
    fireEvent.change(screen.getByLabelText('scenes.sceneName'), {
      target: { value: 'Meeting Notes' },
    })
    fireEvent.change(screen.getByLabelText('scenes.promptTemplate'), {
      target: { value: 'Rewrite as concise meeting notes.' },
    })
    expect(screen.queryByText('scenes.saveAndActivate')).not.toBeInTheDocument()
    fireEvent.click(screen.getByText('Save'))

    await waitFor(() => {
      expect(vi.mocked(updateConfig)).toHaveBeenCalledTimes(1)
    })

    const { config, savedConfig } = useAppStore.getState()
    expect(config.custom_scenes).toHaveLength(1)
    expect(config.active_scene).toBeNull()
    expect(savedConfig?.custom_scenes).toHaveLength(1)
  })

  it('lets existing users clear a legacy globally active scene', async () => {
    useAppStore.getState().setConfig({
      ...useAppStore.getState().config,
      active_scene: {
        id: 'legacy_scene',
        source: 'custom',
        name: 'Legacy Scene',
        prompt_template: 'Keep using the old scene.',
      },
    })
    seedSavedConfig()

    render(<ScenesPane />)
    fireEvent.click(screen.getByRole('button', { name: 'scenes.clearActive' }))

    await waitFor(() => expect(useAppStore.getState().config.active_scene).toBeNull())
    expect(useAppStore.getState().savedConfig?.active_scene).toBeNull()
  })

  it('keeps the scene editor open when persistence fails', async () => {
    vi.mocked(updateConfig).mockRejectedValueOnce(new Error('disk full'))
    render(<ScenesPane />)

    fireEvent.click(screen.getByText('scenes.newScene'))
    fireEvent.change(screen.getByLabelText('scenes.sceneName'), {
      target: { value: 'Meeting Notes' },
    })
    fireEvent.change(screen.getByLabelText('scenes.promptTemplate'), {
      target: { value: 'Keep concise notes.' },
    })
    fireEvent.click(screen.getByText('Save'))

    expect(await screen.findByText('scenes.failedToSave')).toBeInTheDocument()
    expect(screen.getByLabelText('scenes.sceneName')).toHaveValue('Meeting Notes')
    expect(screen.getByLabelText('scenes.promptTemplate')).toHaveValue('Keep concise notes.')
  })

  it('removes family assignments that reference a deleted custom scene', async () => {
    const confirmSpy = vi.spyOn(window, 'confirm')
    useAppStore.getState().setConfig({
      ...useAppStore.getState().config,
      custom_scenes: [
        {
          id: 'custom_email',
          name: 'Warm Email',
          description: '',
          prompt_template: 'Use a warm email tone.',
          created_at: '',
          updated_at: '',
        },
      ],
      family_scene_assignments: [{ family: 'email', scene_id: 'custom_email' }],
    })
    seedSavedConfig()

    render(<ScenesPane />)
    const sceneName = screen
      .getAllByText('Warm Email')
      .find((element) => element.tagName === 'SPAN')
    expect(sceneName).toBeDefined()
    fireEvent.click(sceneName!.closest('button')!)
    fireEvent.click(screen.getByText('scenes.delete'))

    expect(screen.getByText('scenes.deleteConfirm')).toBeInTheDocument()
    expect(confirmSpy).not.toHaveBeenCalled()
    const deleteActions = screen.getAllByText('scenes.delete')
    fireEvent.click(deleteActions[deleteActions.length - 1])

    await waitFor(() => expect(useAppStore.getState().config.custom_scenes).toEqual([]))
    expect(useAppStore.getState().config.family_scene_assignments).toEqual([])
  })

  it('exports and imports local scenes from JSON without overwriting existing ids', async () => {
    useAppStore.getState().setConfig({
      ...useAppStore.getState().config,
      custom_scenes: [
        {
          id: 'custom_existing',
          name: 'Existing',
          description: '',
          prompt_template: 'Keep as-is.',
          created_at: '2026-07-01T00:00:00.000Z',
          updated_at: '2026-07-01T00:00:00.000Z',
        },
      ],
    })
    seedSavedConfig()

    render(<ScenesPane />)

    const file = new File(
      [
        JSON.stringify({
          version: 1,
          scenes: [
            {
              id: 'custom_existing',
              name: 'Imported',
              description: 'Imported scene',
              promptTemplate: 'Rewrite as a crisp note.',
            },
          ],
        }),
      ],
      'scenes.json',
      { type: 'application/json' },
    )

    fireEvent.change(screen.getByLabelText('scenes.import'), {
      target: { files: [file] },
    })

    await waitFor(() => {
      expect(vi.mocked(updateConfig)).toHaveBeenCalledTimes(1)
    })

    const { config, savedConfig } = useAppStore.getState()
    expect(config.custom_scenes).toHaveLength(2)
    expect(config.custom_scenes[1].id).not.toBe('custom_existing')
    expect(config.custom_scenes[1].name).toBe('Imported')
    expect(savedConfig?.custom_scenes).toHaveLength(2)
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 3. 动画结构 — motion wrapper 正常渲染
// ─────────────────────────────────────────────────────────────────────────────
describe('Settings 动画结构', () => {
  beforeEach(() => {
    resetStore()
    seedSavedConfig()
  })

  it('motion wrapper 正常渲染 pane 内容', () => {
    const { container } = renderSettings('general')
    expect(container.querySelector('[data-motion]')).not.toBeNull()
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 4. appStore.llmModels — store 层测试
// ─────────────────────────────────────────────────────────────────────────────
describe('appStore.llmModels', () => {
  beforeEach(() => {
    resetStore()
  })

  it('初始值为空数组并支持读写与清空', () => {
    expect(useAppStore.getState().llmModels).toEqual([])
    useAppStore.getState().setLlmModels(['model-a', 'model-b'])
    expect(useAppStore.getState().llmModels).toEqual(['model-a', 'model-b'])
    useAppStore.getState().setLlmModels([])
    expect(useAppStore.getState().llmModels).toHaveLength(0)
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 5. LlmPane — provider 切换与缓存行为
// ─────────────────────────────────────────────────────────────────────────────
describe('LlmPane provider 切换与 models 缓存', () => {
  beforeEach(() => {
    resetStore()
    seedSavedConfig()
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
    vi.clearAllMocks()
  })

  it('clears the model cache when switching LLM provider', async () => {
    useAppStore.getState().setLlmModels(['model-x', 'model-y'])
    render(<LlmPane />)
    const providerSelect = screen.getAllByRole('combobox')[0]
    await act(async () => {
      fireEvent.change(providerSelect, { target: { value: 'openai' } })
    })
    expect(useAppStore.getState().llmModels).toEqual([])
  })

  it('skips automatic fetch when llmModels already has cached items', async () => {
    const { fetchLlmModels } = await import('../../../lib/tauri')
    const mockFetch = vi.mocked(fetchLlmModels)
    mockFetch.mockClear()

    useAppStore.getState().setLlmModels(['cached-model'])
    useAppStore.getState().updateConfig({
      llm_api_key: 'sk-test',
      llm_base_url: 'https://api.openai.com/v1',
      llm_provider: 'openai',
    })

    render(<LlmPane />)
    await act(async () => {
      vi.runAllTimers()
    })
    expect(mockFetch).not.toHaveBeenCalled()
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 6. 即时自动保存与失败回滚行为（替代旧 DirtyBar）
// ─────────────────────────────────────────────────────────────────────────────
describe('GeneralPane 即时自动保存与回滚行为', () => {
  beforeEach(() => {
    resetStore()
    seedSavedConfig()
    vi.mocked(updateConfig).mockReset().mockResolvedValue(undefined)
    vi.mocked(getConfig).mockReset().mockResolvedValue(useAppStore.getState().config)
    vi.mocked(getHotkeyRegistrationError).mockReset().mockResolvedValue(null)
    vi.mocked(setAutoStart).mockReset().mockResolvedValue(undefined)
    vi.mocked(toast).mockClear()
  })

  it('does not render a legacy Unsaved changes DirtyBar', () => {
    renderSettings('general')
    expect(screen.queryByText('Unsaved changes')).toBeNull()
  })

  it('auto-saves auto_start immediately and rolls back system login item if config save fails', async () => {
    useAppStore.getState().updateConfig({ auto_start: true })
    seedSavedConfig()
    const backendConfig = {
      ...useAppStore.getState().config,
      auto_start: true,
    }
    vi.mocked(updateConfig).mockRejectedValueOnce(new Error('Shortcut registration failed'))
    vi.mocked(getConfig).mockResolvedValueOnce(backendConfig)

    renderSettings('general')
    fireEvent.click(screen.getByText('settings.advancedGeneral'))
    fireEvent.click(screen.getByRole('switch', { name: 'settings.launchAtStartup' }))

    await waitFor(() => {
      expect(vi.mocked(setAutoStart)).toHaveBeenCalledWith(false)
    })
    await waitFor(() => {
      expect(vi.mocked(setAutoStart)).toHaveBeenCalledWith(true)
    })
    expect(vi.mocked(setAutoStart).mock.calls).toEqual([[false], [true]])
    expect(useAppStore.getState().config.auto_start).toBe(true)
    expect(useAppStore.getState().savedConfig?.auto_start).toBe(true)
    expect(toast).toHaveBeenCalledWith('Shortcut registration failed', 'error')
  })

  it('does not call updateConfig when setAutoStart fails', async () => {
    useAppStore.getState().updateConfig({ auto_start: true })
    seedSavedConfig()
    const backendConfig = {
      ...useAppStore.getState().config,
      auto_start: true,
    }
    vi.mocked(setAutoStart).mockRejectedValueOnce(new Error('Login item failed'))
    vi.mocked(getConfig).mockResolvedValueOnce(backendConfig)

    renderSettings('general')
    fireEvent.click(screen.getByText('settings.advancedGeneral'))
    fireEvent.click(screen.getByRole('switch', { name: 'settings.launchAtStartup' }))

    await waitFor(() => {
      expect(vi.mocked(setAutoStart)).toHaveBeenCalledWith(false)
    })
    expect(vi.mocked(updateConfig)).not.toHaveBeenCalled()
    expect(useAppStore.getState().config.auto_start).toBe(true)
    expect(toast).toHaveBeenCalledWith('Login item failed', 'error')
  })

  it('lets macOS users switch recording system audio behavior between mute, duck, and off', async () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })

    try {
      useAppStore.getState().updateConfig({ recording_audio_behavior: 'mute' })
      seedSavedConfig()

      renderSettings('general')
      expect(screen.getByText('settings.recordingAudioBehavior')).toBeInTheDocument()

      fireEvent.click(screen.getByRole('button', { name: 'settings.recordingAudioDuck' }))
      await waitFor(() => {
        expect(useAppStore.getState().config.recording_audio_behavior).toBe('duck')
      })
      expect(vi.mocked(updateConfig)).toHaveBeenLastCalledWith(
        expect.objectContaining({ recording_audio_behavior: 'duck' }),
      )

      fireEvent.click(screen.getByRole('button', { name: 'settings.recordingAudioOff' }))
      await waitFor(() => {
        expect(useAppStore.getState().config.recording_audio_behavior).toBe('off')
      })
      expect(vi.mocked(updateConfig)).toHaveBeenLastCalledWith(
        expect.objectContaining({ recording_audio_behavior: 'off' }),
      )
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })

  it('hides the macOS recording system audio row on non-macOS platforms', () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'Win32',
      configurable: true,
    })

    try {
      renderSettings('general')
      expect(screen.queryByText('settings.recordingAudioBehavior')).toBeNull()
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })
})

// ─────────────────────────────────────────────────────────────────────────────
// 7. appStore getInitialState — llmModels 包含在初始状态中
// ─────────────────────────────────────────────────────────────────────────────
describe('appStore getInitialState 包含 llmModels', () => {
  it('getInitialState().llmModels 为空数组且默认字段保持不变', () => {
    const initial = useAppStore.getInitialState()
    expect(initial.llmModels).toEqual([])
    expect(initial.config.hotkey).toBe('Ctrl+/')
    expect(initial.pipelineState).toBe('idle')
    expect(initial.dictionary).toEqual([])
  })
})
