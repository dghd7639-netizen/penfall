import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { act, render, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { LlmPane } from '../LlmPane'
import * as tauri from '../../../lib/tauri'

const FAKE_COPIED_TOKEN = 'fake-copied-token'
const FAKE_BACKUP_TOKEN = 'fake-backup-token'
const FAKE_MAIN_TOKEN = 'fake-main-token'
const FAKE_OLD_TOKEN = 'fake-old-token'
const FAKE_LEGACY_TOKEN = 'fake-legacy-token'

// Mock Tauri
vi.mock('../../../lib/tauri')

// Mock i18n
vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: any) => {
      const translations: Record<string, string> = {
        'settings.provider': 'Provider',
        'nav.upgrade': 'Upgrade',
        'settings.apiKey': 'API Key',
        'settings.model': 'Model',
        'settings.baseUrl': 'Base URL',
        'settings.test': 'Test',
        'settings.enterApiKey': 'Enter API Key',
        'settings.connectionSuccess': 'Connection successful',
        'settings.connectionFailed': 'Connection failed',
        'settings.connectionTest': 'Test connection',
        'settings.connectionTestSuccess': `Test passed in ${params?.ms} ms`,
        'settings.connectionTestNeedsSetup': 'Fill in the API key, model and base URL',
        'settings.storedLocally': 'Stored locally',
        'settings.fetchModels': 'Fetch models',
        'settings.modelsAvailable': `${params?.count || 0} models available`,
        'settings.modelCertified': 'Optimized context and thought-aware support',
        'settings.modelBestEffort': 'Context and thought-aware support is best effort',
        'settings.llmModelPlaceholder': 'e.g. gpt-4o-mini',
        'settings.llmFallback': 'Backup model',
        'settings.enableAiPolish': 'AI cleanup for dictation',
        'settings.enableAiPolishDesc': 'Cleans up dictation before output',
        'settings.contextAdaptation': 'Adapt writing to the current app',
        'settings.contextAdaptationHint': 'Uses a private local app category',
        'settings.contextAdaptationApps': 'Apps adapted by context',
        'settings.lastDictationContext': 'Last dictation context',
        'settings.browserAccessHint':
          'Allow browser access to use Gmail, Docs, and Slack Web modes.',
        'settings.appStyleMenu': 'App writing style',
        'settings.useDifferentWritingStyle': 'Use a different writing style',
        'settings.manageAppMappings': 'Manage app mappings',
        'settings.appStyleDialogTitle': 'Writing style for this app',
        'settings.polishStyle': 'Polish style',
        'settings.polishStyleMinimal': 'Minimal',
        'settings.polishStyleClean': 'Clean',
        'settings.polishStyleStructured': 'Structured',
        'settings.polishStyleProfessional': 'Professional',
        'settings.advancedPolishSettings': 'Advanced polish settings',
        'settings.advancedPolishSettingsDesc': 'Optional writing rules',
        'settings.customPolishInstructions': 'Custom polish instructions',
        'settings.customPolishInstructionsPlaceholder': 'Example prompt',
        'settings.customPolishInstructionsCount': `${params?.count || 0} / 2000 characters`,
        'settings.activeScene': `Active scene: ${params?.name || ''}`,
        'settings.clearActiveScene': 'Clear scene',
        'settings.translationMode': 'Always translate output',
        'settings.translationModeDesc': 'Translate each dictation result',
        'settings.selectedTextContext': 'Use selected text as context',
        'settings.selectedTextContextDesc': 'Use selected text for context',
        'settings.targetLanguage': 'Translate to',
        'settings.manageTranslationTargets': 'Manage languages',
        'settings.cloudLlmPro': 'Cloud LLM (Pro)',
        'settings.llmSignInHint':
          'Sign in and subscribe to Pro to use cloud AI polish. No API key needed.',
        'settings.llmUpgradeHint':
          'Upgrade to Pro for cloud AI polish and monthly usage. No API key needed.',
        'settings.llmProActive': 'Pro active — cloud AI polish is ready. No API key needed.',
        'settings.askAnything': 'Ask Anything',
        'settings.askAnythingDesc': 'Voice question, one-shot answer. No chat history.',
        'ask.ready': 'Ready to ask',
        'ask.listening': 'Listening',
        'ask.thinking': 'Thinking',
        'ask.voiceQuestion': 'Voice question',
        'ask.voiceQuestionDesc': 'Speak your question. Stop recording to answer.',
        'ask.transcriptLabel': 'Question transcript',
        'ask.answerLabel': 'Answer',
        'ask.manualFallback': 'Type instead',
        'ask.placeholder': 'Type a question, or use the capsule above.',
        'ask.recordQuestion': 'Record question',
        'ask.stopAndAsk': 'Stop and ask',
        'ask.send': 'Ask',
        'providers.llm.doubao': 'Doubao (Volcengine)',
      }
      return translations[key] || key
    },
  }),
}))

// Mock stores - must be done before importing the component
const mockAppStore = {
  config: {
    llm_provider: 'openai' as string,
    llm_api_key: '',
    llm_base_url: 'https://api.openai.com/v1',
    llm_model: 'gpt-4o-mini',
    llm_fallback_enabled: false,
    llm_fallback_provider: '',
    llm_fallback_base_url: '',
    llm_fallback_model: '',
    polish_enabled: true,
    context_adaptation_enabled: true,
    polish_style: 'clean',
    polish_custom_prompt: '',
    polish_chinese_script: 'preserve',
    custom_scenes: [],
    active_scene: null as any,
    family_scene_assignments: [],
    translate_enabled: false,
    selected_text_enabled: false,
    target_lang: 'en',
    translation: { targets: ['en'], active_target: 'en' },
  },
  updateConfig: vi.fn(),
  setConfig: vi.fn(),
  setSavedConfig: vi.fn(),
  llmTestStatus: 'idle' as 'idle' | 'testing' | 'success' | 'error',
  setLlmTestStatus: vi.fn(),
  llmLatencyMs: null as number | null,
  setLlmLatencyMs: vi.fn(),
  llmModels: [] as string[],
  setLlmModels: vi.fn(),
  lastContext: null as any,
}

const mockAuthStore = {
  user: null as any,
  plan: null as any,
  source: 'free',
  cloudWordsLimit: 0,
  licenseStatus: null as any,
}

vi.mock('../../../stores/appStore', () => ({
  useAppStore: (selector: any) => {
    if (typeof selector === 'function') {
      return selector(mockAppStore)
    }
    return mockAppStore
  },
}))

vi.mock('../../../stores/authStore', () => ({
  hasManagedCloudAccess: (state: typeof mockAuthStore) =>
    state.licenseStatus !== 'refunded' &&
    state.licenseStatus !== 'deactivated' &&
    ((state.source === 'creem' && state.cloudWordsLimit > 0) ||
      (state.source === 'appsumo' &&
        state.cloudWordsLimit > 0 &&
        state.licenseStatus === 'active') ||
      state.plan === 'pro'),
  useAuthStore: (selector: any) => {
    if (typeof selector === 'function') {
      return selector(mockAuthStore)
    }
    return mockAuthStore
  },
}))

describe('LlmPane', () => {
  beforeEach(() => {
    // Reset mock store state
    mockAppStore.config = {
      llm_provider: 'openai',
      llm_api_key: '',
      llm_base_url: 'https://api.openai.com/v1',
      llm_model: 'gpt-4o-mini',
      llm_fallback_enabled: false,
      llm_fallback_provider: '',
      llm_fallback_base_url: '',
      llm_fallback_model: '',
      polish_enabled: true,
      context_adaptation_enabled: true,
      polish_style: 'clean',
      polish_custom_prompt: '',
      polish_chinese_script: 'preserve',
      custom_scenes: [],
      active_scene: null,
      family_scene_assignments: [],
      translate_enabled: false,
      selected_text_enabled: false,
      target_lang: 'en',
      translation: { targets: ['en'], active_target: 'en' },
    }
    mockAppStore.llmTestStatus = 'idle'
    mockAppStore.llmLatencyMs = null
    mockAppStore.llmModels = []
    mockAppStore.lastContext = null
    mockAuthStore.user = null
    mockAuthStore.plan = null
    mockAuthStore.source = 'free'
    mockAuthStore.cloudWordsLimit = 0
    mockAuthStore.licenseStatus = null

    vi.clearAllMocks()
    vi.mocked(tauri.readCredential).mockResolvedValue(null)
    vi.mocked(tauri.readBackupCredential).mockImplementation(async (provider) => {
      const value = await tauri.readCredential('llm-fallback', provider)
      return value ? { value, origin: null } : null
    })
    mockAppStore.setLlmModels.mockReset()
    vi.mocked(tauri.setCredential).mockResolvedValue(undefined)
    vi.mocked(tauri.getLlmModelCapability).mockResolvedValue('unknown')
    vi.mocked(tauri.getLatestMappingCandidate).mockResolvedValue(null)
    vi.mocked(tauri.listCustomAppMappings).mockResolvedValue([])
  })

  afterEach(() => {
    cleanup()
    vi.clearAllMocks()
  })

  describe('Backup model', () => {
    it('opens with the main service and an empty model, then hides without clearing setup', async () => {
      mockAppStore.config.llm_base_url = 'https://main.example/v1'
      const { rerender } = render(<LlmPane />)
      const toggle = screen.getByRole('switch', { name: 'Backup model' })

      expect(screen.queryByRole('group', { name: 'Backup model' })).not.toBeInTheDocument()
      await act(async () => {
        fireEvent.click(toggle)
      })
      const initialBackup = {
        llm_fallback_enabled: true,
        llm_fallback_provider: 'openai',
        llm_fallback_base_url: 'https://main.example/v1',
        llm_fallback_model: '',
      }
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith(initialBackup)
      Object.assign(mockAppStore.config, initialBackup)
      rerender(<LlmPane />)

      const backup = within(screen.getByRole('group', { name: 'Backup model' }))
      expect(backup.getByRole('combobox', { name: 'Provider' })).toHaveValue('openai')
      expect(backup.queryByRole('option', { name: 'providers.llm.cloud' })).not.toBeInTheDocument()
      expect(backup.getByRole('textbox', { name: 'Base URL' })).toHaveValue(
        'https://main.example/v1',
      )
      expect(backup.getByRole('textbox', { name: 'Model' })).toHaveValue('')

      fireEvent.click(toggle)
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({ llm_fallback_enabled: false })
      mockAppStore.config.llm_fallback_enabled = false
      rerender(<LlmPane />)
      expect(screen.queryByRole('group', { name: 'Backup model' })).not.toBeInTheDocument()

      fireEvent.click(toggle)
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({ llm_fallback_enabled: true })
    })

    it.each([
      { mainKey: 'test-main-key', existingKey: null, expectedKey: 'test-main-key', copies: true },
      {
        mainKey: 'test-main-key',
        existingKey: 'test-backup-key',
        expectedKey: 'test-backup-key',
        copies: false,
      },
      { mainKey: null, existingKey: null, expectedKey: '', copies: false },
    ])(
      'prefills the key only if the main key exists and the backup has none ($mainKey, $existingKey)',
      async ({ mainKey, existingKey, expectedKey, copies }) => {
        let backupKey = existingKey
        vi.mocked(tauri.readCredential).mockImplementation(async (namespace) =>
          namespace === 'llm-fallback' ? backupKey : mainKey,
        )
        vi.mocked(tauri.setCredential).mockImplementation(async (_, __, value) => {
          backupKey = value
        })
        const { rerender } = render(<LlmPane />)
        await act(async () => {
          fireEvent.click(screen.getByRole('switch', { name: 'Backup model' }))
          Object.assign(mockAppStore.config, mockAppStore.updateConfig.mock.lastCall?.[0])
          rerender(<LlmPane />)
        })

        const backup = within(screen.getByRole('group', { name: 'Backup model' }))
        expect(backup.getByLabelText('API Key')).toHaveValue(expectedKey)
        expect(tauri.readCredential).toHaveBeenCalledWith('llm', 'openai')
        expect(tauri.readCredential).toHaveBeenCalledWith('llm-fallback', 'openai')
        if (copies) {
          expect(tauri.setCredential).toHaveBeenCalledExactlyOnceWith(
            'llm-fallback',
            'openai',
            mainKey,
            'https://api.openai.com',
          )
        } else {
          expect(tauri.setCredential).not.toHaveBeenCalled()
        }
        expect(mockAppStore.updateConfig).toHaveBeenCalledExactlyOnceWith({
          llm_fallback_enabled: true,
          llm_fallback_provider: 'openai',
          llm_fallback_base_url: 'https://api.openai.com/v1',
          llm_fallback_model: '',
        })
      },
    )

    it('does not search a different backup host with a key copied from the main service', async () => {
      Object.assign(mockAppStore.config, {
        llm_fallback_enabled: true,
        llm_fallback_provider: 'openai',
        llm_fallback_base_url: 'https://api.openai.com/v1',
      })
      vi.mocked(tauri.readCredential).mockResolvedValue(FAKE_COPIED_TOKEN)
      vi.mocked(tauri.readBackupCredential).mockResolvedValue({
        value: FAKE_COPIED_TOKEN,
        origin: 'https://api.openai.com',
      })
      const { rerender } = render(<LlmPane />)

      const backup = within(screen.getByRole('group', { name: 'Backup model' }))
      const keyInput = backup.getByLabelText('API Key')
      await waitFor(() => expect(keyInput).toHaveValue(FAKE_COPIED_TOKEN))
      fireEvent.change(backup.getByLabelText('Base URL'), {
        target: { value: 'https://backup.example/v1' },
      })
      Object.assign(mockAppStore.config, mockAppStore.updateConfig.mock.lastCall?.[0])
      rerender(<LlmPane />)
      await waitFor(() => expect(keyInput).toHaveValue(''))
      expect(backup.getByText('settings.llmFallbackKeyNeededForAddress')).toBeInTheDocument()
      expect(backup.getByTitle('Fetch models')).toBeDisabled()
      fireEvent.click(backup.getByTitle('Fetch models'))
      expect(tauri.fetchLlmModels).not.toHaveBeenCalled()

      vi.mocked(tauri.fetchLlmModels).mockResolvedValue(['backup-model'])
      fireEvent.change(keyInput, { target: { value: FAKE_BACKUP_TOKEN } })
      fireEvent.blur(keyInput)
      await waitFor(() => expect(tauri.setCredential).toHaveBeenCalled())
      rerender(<LlmPane />)
      fireEvent.click(backup.getByTitle('Fetch models'))
      await waitFor(() =>
        expect(tauri.fetchLlmModels).toHaveBeenCalledWith(
          FAKE_BACKUP_TOKEN,
          'openai',
          'https://backup.example/v1',
        ),
      )
    })

    it('clears the backup model list and probe results when its service changes', async () => {
      Object.assign(mockAppStore.config, {
        llm_fallback_enabled: true,
        llm_fallback_provider: 'deepseek',
        llm_fallback_base_url: 'https://backup.example/v1',
      })
      vi.mocked(tauri.readCredential).mockResolvedValue(FAKE_BACKUP_TOKEN)
      vi.mocked(tauri.fetchLlmModels).mockResolvedValue(['stale-backup-model'])
      vi.mocked(tauri.benchLlmConnection).mockResolvedValue(42)
      const { rerender } = render(<LlmPane />)
      const backup = within(screen.getByRole('group', { name: 'Backup model' }))

      await waitFor(() => expect(backup.getByTitle('Fetch models')).toBeEnabled())
      fireEvent.click(backup.getByTitle('Fetch models'))
      expect(await backup.findByText('42 ms')).toBeInTheDocument()
      expect(backup.getByRole('listbox')).toBeInTheDocument()

      mockAppStore.config.llm_fallback_base_url = 'https://new-backup.example/v1'
      rerender(<LlmPane />)
      await waitFor(() => {
        expect(backup.queryByRole('listbox')).not.toBeInTheDocument()
        expect(backup.queryByRole('button', { name: /models available/i })).not.toBeInTheDocument()
      })
    })

    it('clears the main model list and probe results when its service changes', async () => {
      mockAppStore.llmModels = ['stale-main-model']
      mockAppStore.config.llm_model = 'stale-main-model'
      mockAppStore.setLlmModels.mockImplementation((models) => {
        mockAppStore.llmModels = models
      })
      vi.mocked(tauri.readCredential).mockResolvedValue(FAKE_MAIN_TOKEN)
      vi.mocked(tauri.benchLlmConnection).mockResolvedValue(42)
      vi.mocked(tauri.fetchLlmModels).mockResolvedValue(['stale-main-model'])
      const { rerender } = render(<LlmPane />)
      const main = within(document.body)

      await waitFor(() => expect(main.getByTitle('Fetch models')).toBeEnabled())
      fireEvent.click(main.getByRole('button', { name: /models available/i }))
      fireEvent.click(main.getByTitle('Fetch models'))
      expect(await main.findByText('42 ms')).toBeInTheDocument()
      mockAppStore.llmModels = ['stale-main-model']
      rerender(<LlmPane />)
      expect(main.getByRole('listbox')).toBeInTheDocument()

      mockAppStore.config.llm_base_url = 'https://new-main.example/v1'
      rerender(<LlmPane />)
      await waitFor(() => {
        expect(main.queryByRole('listbox')).not.toBeInTheDocument()
        expect(main.queryByRole('button', { name: /models available/i })).not.toBeInTheDocument()
      })
    })

    it('reads and writes the backup key separately even with the same provider', async () => {
      Object.assign(mockAppStore.config, {
        llm_fallback_enabled: true,
        llm_fallback_provider: 'openai',
        llm_fallback_base_url: 'https://backup.example/v1',
      })
      vi.mocked(tauri.readCredential).mockImplementation(async (namespace) =>
        namespace === 'llm-fallback' ? 'saved-backup-key' : 'saved-main-key',
      )
      render(<LlmPane />)

      const backup = within(screen.getByRole('group', { name: 'Backup model' }))
      const input = backup.getByLabelText('API Key')
      await waitFor(() => expect(input).toHaveValue('saved-backup-key'))
      expect(tauri.readCredential).toHaveBeenCalledWith('llm', 'openai')
      expect(tauri.readCredential).toHaveBeenCalledWith('llm-fallback', 'openai')

      fireEvent.change(input, { target: { value: 'new-backup-key' } })
      fireEvent.blur(input)
      await waitFor(() =>
        expect(tauri.setCredential).toHaveBeenCalledWith(
          'llm-fallback',
          'openai',
          'new-backup-key',
        ),
      )
      expect(tauri.setCredential).toHaveBeenCalledTimes(1)
      expect(mockAppStore.updateConfig).not.toHaveBeenCalled()
    })

    it('searches and probes with the backup service and applies the selected backup model', async () => {
      Object.assign(mockAppStore.config, {
        llm_fallback_enabled: true,
        llm_fallback_provider: 'deepseek',
        llm_fallback_base_url: 'https://backup.example/v1',
      })
      vi.mocked(tauri.readCredential).mockImplementation(async (namespace) =>
        namespace === 'llm-fallback' ? 'test-backup-key' : null,
      )
      vi.mocked(tauri.fetchLlmModels).mockResolvedValue(['backup-model'])
      vi.mocked(tauri.benchLlmConnection).mockResolvedValue(42)
      render(<LlmPane />)

      const backup = within(screen.getByRole('group', { name: 'Backup model' }))
      await waitFor(() => expect(backup.getByTitle('Fetch models')).toBeEnabled())
      fireEvent.click(backup.getByTitle('Fetch models'))

      expect(await backup.findByText('42 ms')).toBeInTheDocument()
      const service = ['test-backup-key', 'deepseek', 'https://backup.example/v1'] as const
      expect(tauri.fetchLlmModels).toHaveBeenCalledWith(...service)
      expect(tauri.benchLlmConnection).toHaveBeenCalledWith(...service, 'backup-model')
      expect(mockAppStore.setLlmModels).not.toHaveBeenCalled()
      fireEvent.click(backup.getByText('backup-model'))
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({
        llm_fallback_model: 'backup-model',
      })
    })
  })

  describe('Provider selection', () => {
    it('renders provider dropdown with current value', () => {
      render(<LlmPane />)
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0] // First select is provider
      expect(providerSelect).toHaveValue('openai')
    })

    it('updates config and resets state when provider changes', () => {
      render(<LlmPane />)
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0]

      fireEvent.change(providerSelect, { target: { value: 'anthropic' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalled()
      expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setLlmLatencyMs).toHaveBeenCalledWith(null)
      expect(mockAppStore.setLlmModels).toHaveBeenCalledWith([])
    })

    it('applies Doubao defaults when provider changes to Doubao', () => {
      render(<LlmPane />)
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0]

      fireEvent.change(providerSelect, { target: { value: 'doubao' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        llm_provider: 'doubao',
        llm_base_url: 'https://ark.cn-beijing.volces.com/api/v3',
        llm_model: 'doubao-seed-1-6-flash-250615',
      })
      expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setLlmLatencyMs).toHaveBeenCalledWith(null)
      expect(mockAppStore.setLlmModels).toHaveBeenCalledWith([])
    })
  })

  describe('Cloud provider UI', () => {
    it('keeps Ask Anything out of AI Polish settings', () => {
      render(<LlmPane />)

      expect(screen.queryByText('Ask Anything')).not.toBeInTheDocument()
      expect(screen.queryByText('Voice question')).not.toBeInTheDocument()
    })

    it('shows cloud info when provider is cloud and user not signed in', () => {
      mockAppStore.config.llm_provider = 'cloud'
      render(<LlmPane />)
      expect(screen.getByText('Cloud LLM (Pro)')).toBeInTheDocument()
      expect(
        screen.getByText('Sign in and subscribe to Pro to use cloud AI polish. No API key needed.'),
      ).toBeInTheDocument()
    })

    it('shows upgrade hint when user is signed in but not pro', () => {
      mockAppStore.config.llm_provider = 'cloud'
      mockAuthStore.user = { id: '1', email: 'test@example.com' }
      mockAuthStore.plan = 'free'

      render(<LlmPane />)
      expect(screen.getByText('Cloud LLM (Pro)')).toBeInTheDocument()
      expect(
        screen.getByText(
          'Upgrade to Pro for cloud AI polish and monthly usage. No API key needed.',
        ),
      ).toBeInTheDocument()
      fireEvent.click(screen.getByRole('button', { name: 'Upgrade' }))
      expect(window.location.hash).toBe('#/upgrade')
    })

    it('shows active status when user is pro', () => {
      mockAppStore.config.llm_provider = 'cloud'
      mockAuthStore.user = { id: '1', email: 'test@example.com' }
      mockAuthStore.plan = 'pro'

      render(<LlmPane />)
      expect(
        screen.getByText('Pro active — cloud AI polish is ready. No API key needed.'),
      ).toBeInTheDocument()
    })
  })

  describe('API Key input', () => {
    it('renders API key input with current value', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      render(<LlmPane />)
      const input = screen.getByPlaceholderText('Enter API Key') as HTMLInputElement
      expect(input.value).toBe('sk-test123')
      expect(input.type).toBe('password')
    })

    it('stores API key in credential vault and resets test state when API key changes', async () => {
      render(<LlmPane />)
      const input = screen.getByPlaceholderText('Enter API Key')

      fireEvent.change(input, { target: { value: 'sk-new-key' } })
      fireEvent.blur(input)

      await waitFor(() =>
        expect(tauri.setCredential).toHaveBeenCalledWith('llm', 'openai', 'sk-new-key'),
      )
      expect(mockAppStore.updateConfig).not.toHaveBeenCalledWith({ llm_api_key: 'sk-new-key' })
      expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setLlmLatencyMs).toHaveBeenCalledWith(null)
    })

    it('shows an inline error when credential vault save fails', async () => {
      vi.mocked(tauri.setCredential).mockRejectedValueOnce(new Error('vault unavailable'))
      render(<LlmPane />)
      const input = screen.getByPlaceholderText('Enter API Key')

      fireEvent.change(input, { target: { value: 'sk-new-key' } })
      fireEvent.blur(input)

      expect(await screen.findByText(/settings.credentialSaveFailed/)).toBeInTheDocument()
    })
  })

  describe('Test button and latency display', () => {
    it('test button is disabled when API key is empty', () => {
      render(<LlmPane />)
      const button = screen.getByRole('button', { name: /test/i })
      expect(button).toBeDisabled()
    })

    it('test button is enabled when API key is present', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      render(<LlmPane />)
      const button = screen.getByRole('button', { name: /test/i })
      expect(button).not.toBeDisabled()
    })

    it('allows testing Ollama without an API key', async () => {
      vi.mocked(tauri.benchLlmConnection).mockResolvedValue(42)
      mockAppStore.config.llm_provider = 'ollama'
      mockAppStore.config.llm_api_key = ''
      mockAppStore.config.llm_base_url = 'http://localhost:11434/v1'
      mockAppStore.config.llm_model = 'llama3.2'

      render(<LlmPane />)
      const button = screen.getByRole('button', { name: /test/i })

      expect(screen.queryByPlaceholderText('Enter API Key')).not.toBeInTheDocument()
      expect(button).not.toBeDisabled()
      fireEvent.click(button)
      await waitFor(() =>
        expect(tauri.benchLlmConnection).toHaveBeenCalledWith(
          '',
          'ollama',
          'http://localhost:11434/v1',
          'llama3.2',
        ),
      )
    })

    it('auto-fetches Ollama models without an API key', async () => {
      vi.useFakeTimers()
      try {
        mockAppStore.config.llm_provider = 'ollama'
        mockAppStore.config.llm_api_key = ''
        mockAppStore.config.llm_base_url = 'http://localhost:11434/v1'

        render(<LlmPane />)
        await vi.advanceTimersByTimeAsync(500)

        expect(tauri.fetchLlmModels).toHaveBeenCalledWith('', 'ollama', 'http://localhost:11434/v1')
      } finally {
        vi.useRealTimers()
      }
    })

    it('does not fetch keyed-provider models before an API key is entered', () => {
      render(<LlmPane />)

      expect(screen.getByTitle('Fetch models')).toBeDisabled()
    })

    describe('searching models', () => {
      beforeEach(() => {
        mockAppStore.config.llm_api_key = 'sk-test'
      })

      it('tests every listed model and shows which ones connect', async () => {
        mockAppStore.llmModels = ['gpt-4o-mini', 'gpt-retired']
        vi.mocked(tauri.fetchLlmModels).mockResolvedValue(['gpt-4o-mini', 'gpt-retired'])
        vi.mocked(tauri.benchLlmConnection).mockImplementation(async (_key, _p, _url, model) => {
          if (model === 'gpt-retired') throw 'HTTP 404 Not Found'
          return 120
        })
        render(<LlmPane />)

        fireEvent.click(screen.getByTitle('Fetch models'))

        expect(await screen.findByText('120 ms')).toBeInTheDocument()
        expect(screen.getByTitle('HTTP 404 Not Found')).toBeInTheDocument()
        expect(tauri.fetchLlmModels).toHaveBeenCalledWith(
          'sk-test',
          'openai',
          'https://api.openai.com/v1',
        )
        for (const model of ['gpt-4o-mini', 'gpt-retired']) {
          expect(tauri.benchLlmConnection).toHaveBeenCalledWith(
            'sk-test',
            'openai',
            'https://api.openai.com/v1',
            model,
          )
        }
        expect(screen.getByText('settings.modelProbeSummary')).toBeInTheDocument()
      })

      it('tests a few models at a time', async () => {
        const models = ['m1', 'm2', 'm3', 'm4', 'm5', 'm6']
        mockAppStore.llmModels = models
        vi.mocked(tauri.fetchLlmModels).mockResolvedValue(models)
        const finish: Array<() => void> = []
        vi.mocked(tauri.benchLlmConnection).mockImplementation(
          () => new Promise<number>((resolve) => finish.push(() => resolve(10))),
        )
        render(<LlmPane />)

        fireEvent.click(screen.getByTitle('Fetch models'))
        await waitFor(() => expect(tauri.benchLlmConnection).toHaveBeenCalledTimes(4))

        finish[0]()
        await waitFor(() => expect(tauri.benchLlmConnection).toHaveBeenCalledTimes(5))
        finish.forEach((done) => done())
        await waitFor(() => expect(tauri.benchLlmConnection).toHaveBeenCalledTimes(6))
      })

      it('tests nothing when the search fails', async () => {
        vi.mocked(tauri.fetchLlmModels).mockRejectedValue('The provider returned no models.')
        render(<LlmPane />)

        fireEvent.click(screen.getByTitle('Fetch models'))

        expect(await screen.findByText('The provider returned no models.')).toBeInTheDocument()
        expect(tauri.benchLlmConnection).not.toHaveBeenCalled()
      })
    })

    it('shows loading state during test', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      mockAppStore.llmTestStatus = 'testing'
      render(<LlmPane />)
      const button = screen.getByRole('button', { name: /test/i })
      expect(button).toBeDisabled()
    })

    it('calls benchLlmConnection on test button click', async () => {
      const mockBenchLlm = vi.mocked(tauri.benchLlmConnection)
      mockBenchLlm.mockResolvedValue(187)

      mockAppStore.config.llm_api_key = 'sk-test123'
      render(<LlmPane />)
      const button = screen.getByRole('button', { name: /test/i })

      fireEvent.click(button)

      await waitFor(() => {
        expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('testing')
        expect(mockAppStore.setLlmLatencyMs).toHaveBeenCalledWith(null)
      })

      await waitFor(() => {
        expect(mockBenchLlm).toHaveBeenCalledWith(
          'sk-test123',
          'openai',
          'https://api.openai.com/v1',
          'gpt-4o-mini',
        )
      })
    })

    it('says the test passed, with its latency, when it succeeds', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      mockAppStore.llmTestStatus = 'success'
      mockAppStore.llmLatencyMs = 187

      render(<LlmPane />)
      expect(screen.getByText('Test passed in 187 ms')).toBeInTheDocument()
    })

    it('waits for a model before the connection can be tested', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      mockAppStore.config.llm_model = ''
      render(<LlmPane />)

      expect(screen.getByRole('button', { name: 'Test connection' })).toBeDisabled()
      expect(screen.getByText('Fill in the API key, model and base URL')).toBeInTheDocument()
    })

    it('offers one connection test, below the key, model and base URL', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      render(<LlmPane />)

      const button = screen.getByRole('button', { name: 'Test connection' })
      expect(button).not.toBeDisabled()
      expect(screen.queryByText('Fill in the API key, model and base URL')).not.toBeInTheDocument()
      const baseUrl = screen.getByDisplayValue('https://api.openai.com/v1')
      expect(
        baseUrl.compareDocumentPosition(button) & Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy()
    })

    it('displays generic success message when latency is null', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      mockAppStore.llmTestStatus = 'success'
      mockAppStore.llmLatencyMs = null

      render(<LlmPane />)
      expect(screen.getByText('Connection successful')).toBeInTheDocument()
    })

    it('shows error state UI', () => {
      mockAppStore.config.llm_api_key = 'sk-test123'
      mockAppStore.llmTestStatus = 'error'

      render(<LlmPane />)
      expect(screen.getByText('Connection failed')).toBeInTheDocument()
    })

    it('shows backend error details when test fails', async () => {
      const mockBenchLlm = vi.mocked(tauri.benchLlmConnection)
      mockBenchLlm.mockRejectedValue('HTTP 429 Too Many Requests')

      mockAppStore.config.llm_api_key = 'sk-test123'
      render(<LlmPane />)

      fireEvent.click(screen.getByRole('button', { name: /test/i }))

      expect(await screen.findByText('HTTP 429 Too Many Requests')).toBeInTheDocument()
      expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('error')
    })
  })

  describe('AI polish behavior settings', () => {
    it('shows Clean as the default polish style outside advanced settings', () => {
      render(<LlmPane />)

      expect(screen.getByText('Polish style')).toBeInTheDocument()
      expect(screen.getByDisplayValue('Clean')).toBeInTheDocument()
    })

    it('updates the selected polish style without opening advanced settings', () => {
      render(<LlmPane />)

      fireEvent.change(screen.getByDisplayValue('Clean'), { target: { value: 'structured' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ polish_style: 'structured' })
      expect(screen.queryByText('Custom polish instructions')).not.toBeInTheDocument()
    })

    it('keeps custom instruction controls inside advanced settings', () => {
      render(<LlmPane />)

      expect(screen.getByText('Advanced polish settings')).toBeInTheDocument()
      expect(screen.queryByText('Optional writing rules')).not.toBeInTheDocument()
      expect(screen.queryByText('Chinese output')).not.toBeInTheDocument()
      expect(screen.queryByText('Custom polish instructions')).not.toBeInTheDocument()
      expect(screen.queryByText('Use selected text as context')).not.toBeInTheDocument()

      fireEvent.click(screen.getByRole('button', { name: /advanced polish settings/i }))

      expect(screen.getByText('Custom polish instructions')).toBeInTheDocument()
      expect(screen.getByText('Use selected text as context')).toBeInTheDocument()
      expect(screen.getByText('Use selected text for context')).toBeInTheDocument()
      expect(screen.queryByText('Chinese output')).not.toBeInTheDocument()
    })

    it('keeps selected-text controls reachable when cleanup is disabled', () => {
      mockAppStore.config.polish_enabled = false
      render(<LlmPane />)

      fireEvent.click(screen.getByRole('button', { name: /advanced polish settings/i }))

      expect(screen.getByText('Use selected text as context')).toBeInTheDocument()
      expect(screen.queryByText('Custom polish instructions')).not.toBeInTheDocument()
    })

    it('updates custom polish instructions from advanced settings', () => {
      render(<LlmPane />)

      fireEvent.click(screen.getByRole('button', { name: /advanced polish settings/i }))
      const textarea = screen.getByPlaceholderText('Example prompt')
      fireEvent.change(textarea, { target: { value: 'Keep a concise professional tone.' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        polish_custom_prompt: 'Keep a concise professional tone.',
      })
    })

    it('opens advanced settings automatically when custom instructions exist', () => {
      mockAppStore.config.polish_custom_prompt = 'Keep it concise.'

      render(<LlmPane />)

      expect(screen.getByText('Custom polish instructions')).toBeInTheDocument()
      expect(screen.queryByText('Chinese output')).not.toBeInTheDocument()
    })

    it('does not expose legacy global active scenes in AI Polish', () => {
      mockAppStore.config.active_scene = {
        id: 'custom_meeting',
        source: 'custom',
        name: 'Meeting Notes',
        prompt_template: 'Use bullets.',
      }

      render(<LlmPane />)

      expect(screen.queryByText('Active scene: Meeting Notes')).not.toBeInTheDocument()
      expect(screen.queryByText('Clear scene')).not.toBeInTheDocument()
    })
  })

  describe('Model input', () => {
    it('does not expose model capability implementation notes in the default flow', async () => {
      vi.mocked(tauri.getLlmModelCapability).mockResolvedValueOnce('certified')
      render(<LlmPane />)

      expect(
        screen.queryByText('Optimized context and thought-aware support'),
      ).not.toBeInTheDocument()
      expect(
        screen.queryByText('Context and thought-aware support is best effort'),
      ).not.toBeInTheDocument()
      expect(tauri.getLlmModelCapability).not.toHaveBeenCalled()
      expect(screen.queryByRole('table')).not.toBeInTheDocument()
    })

    it('keeps model editing available without a best-effort banner', () => {
      render(<LlmPane />)

      expect(
        screen.queryByText('Context and thought-aware support is best effort'),
      ).not.toBeInTheDocument()
      expect(screen.getByPlaceholderText('e.g. gpt-4o-mini')).not.toBeDisabled()
    })

    it('updates config and resets latency when model changes', () => {
      render(<LlmPane />)
      const input = screen.getByPlaceholderText('e.g. gpt-4o-mini')

      fireEvent.change(input, { target: { value: 'gpt-4o' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ llm_model: 'gpt-4o' })
      // A result for the old model no longer applies.
      expect(mockAppStore.setLlmTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setLlmLatencyMs).toHaveBeenCalledWith(null)
    })

    it('displays available models count', () => {
      mockAppStore.llmModels = ['gpt-4o', 'gpt-4o-mini', 'gpt-3.5-turbo']

      render(<LlmPane />)
      expect(screen.getByText('3 models available')).toBeInTheDocument()
    })
  })

  describe('Base URL input', () => {
    it('updates config when base URL changes', () => {
      render(<LlmPane />)
      const input = screen.getByPlaceholderText('https://api.openai.com/v1')

      fireEvent.change(input, { target: { value: 'https://custom.api.com/v1' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        llm_base_url: 'https://custom.api.com/v1',
      })
    })
  })

  describe('Feature toggles', () => {
    it('keeps context adaptation adjacent to AI polish and disables it when polish is off', () => {
      mockAppStore.config.polish_enabled = false
      render(<LlmPane />)

      const contextSwitch = screen
        .getByText('Adapt writing to the current app')
        .closest('label')
        ?.querySelector('[role="switch"]')
      expect(contextSwitch).toBeDisabled()
    })

    it('updates the context adaptation preference', () => {
      render(<LlmPane />)
      const contextSwitch = screen
        .getByText('Adapt writing to the current app')
        .closest('label')
        ?.querySelector('[role="switch"]')
      expect(contextSwitch).not.toBeNull()
      fireEvent.click(contextSwitch!)
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        context_adaptation_enabled: false,
      })
    })

    it('shows a compact noninteractive line of representative adapted apps', () => {
      render(<LlmPane />)

      const coverage = screen.getByLabelText('Apps adapted by context')
      for (const name of [
        'Gmail',
        'Slack',
        'Lark',
        'WeChat',
        'Google Docs',
        'Notion',
        'GitHub',
        'Cursor',
      ]) {
        expect(within(coverage).getByLabelText(name)).toBeInTheDocument()
      }
      expect(within(coverage).getByText('+63')).toBeInTheDocument()
      expect(within(coverage).getByText('+65')).toHaveClass('context-app-count--compact')
      expect(within(coverage).getByLabelText('Lark')).toHaveClass('context-app--compact-duplicate')
      expect(within(coverage).getByLabelText('Notion')).toHaveClass(
        'context-app--compact-duplicate',
      )
      expect(within(coverage).queryByRole('button')).not.toBeInTheDocument()
      expect(within(coverage).queryByRole('link')).not.toBeInTheDocument()
      expect(coverage).toHaveAttribute('aria-disabled', 'false')
      expect(coverage).toHaveClass('gap-1')
    })

    it('dims representative apps whenever app adaptation is not active', () => {
      mockAppStore.config.context_adaptation_enabled = false
      render(<LlmPane />)

      expect(screen.getByLabelText('Apps adapted by context')).toHaveAttribute(
        'aria-disabled',
        'true',
      )
    })

    it('keeps helper copy and advanced toggles out of the default flow', () => {
      render(<LlmPane />)

      expect(screen.queryByText('Cleans up dictation before output')).not.toBeInTheDocument()
      expect(screen.queryByText('Translate each dictation result')).not.toBeInTheDocument()
      expect(screen.queryByText('Uses a private local app category')).not.toBeInTheDocument()
      expect(screen.queryByText('Use selected text as context')).not.toBeInTheDocument()
      expect(screen.queryByText('Use selected text for context')).not.toBeInTheDocument()
    })

    it('hides last context until an operation snapshot exists', () => {
      render(<LlmPane />)
      expect(screen.queryByText('Last dictation context')).not.toBeInTheDocument()
    })

    it('shows only the safe last operation context after dictation', () => {
      mockAppStore.lastContext = {
        profileId: 'chat.slack',
        family: 'work_chat',
        appLabel: 'Slack',
        iconKey: 'slack',
        overrideId: 'slack',
        browserAccessStatus: 'available',
      }
      render(<LlmPane />)

      expect(screen.getByText('Last dictation context')).toBeInTheDocument()
      expect(screen.getByText('Slack')).toBeInTheDocument()
      expect(screen.queryByText(/window|host|confidence/i)).not.toBeInTheDocument()
    })

    it('shows a short browser access hint when browser context needs URL access', () => {
      mockAppStore.lastContext = {
        profileId: 'general.browser',
        family: 'general',
        appLabel: 'Browser',
        iconKey: 'general',
        overrideId: null,
        browserAccessStatus: 'needs_permission',
      }

      render(<LlmPane />)

      expect(
        screen.getByText('Allow browser access to use Gmail, Docs, and Slack Web modes.'),
      ).toBeInTheDocument()
    })

    it('keeps the app-style overflow hidden without a live candidate or user mappings', async () => {
      mockAppStore.lastContext = {
        profileId: 'chat.slack',
        family: 'work_chat',
        appLabel: 'Slack',
        iconKey: 'slack',
        overrideId: 'slack',
        browserAccessStatus: 'available',
      }

      render(<LlmPane />)

      await waitFor(() => expect(tauri.listCustomAppMappings).toHaveBeenCalled())
      expect(screen.queryByRole('button', { name: 'App writing style' })).not.toBeInTheDocument()
    })

    it('opens one compact writing-style dialog from a live safe candidate', async () => {
      mockAppStore.lastContext = {
        profileId: 'general.browser',
        family: 'general',
        appLabel: 'Example',
        iconKey: 'general',
        overrideId: null,
        browserAccessStatus: 'available',
      }
      vi.mocked(tauri.getLatestMappingCandidate).mockResolvedValue({
        generation: 7,
        matcherType: 'exact_web_host',
        displayValue: 'docs.example.com',
        suggestedLabel: 'docs.example.com',
        currentFamily: 'document',
        iconKey: 'general',
      })

      render(<LlmPane />)

      fireEvent.click(await screen.findByRole('button', { name: 'App writing style' }))
      fireEvent.click(screen.getByText('Use a different writing style'))

      expect(
        await screen.findByRole('dialog', { name: 'Writing style for this app' }),
      ).toBeVisible()
      expect(screen.getByText('docs.example.com')).toBeInTheDocument()
    })

    it('shows mapping management only for user-created mappings', async () => {
      mockAppStore.lastContext = {
        profileId: 'chat.slack',
        family: 'work_chat',
        appLabel: 'Slack',
        iconKey: 'slack',
        overrideId: 'slack',
        browserAccessStatus: 'available',
      }
      vi.mocked(tauri.listCustomAppMappings).mockResolvedValue([
        {
          id: 'mapping-1',
          label: 'Work Slack',
          matcherType: 'native_bundle_id',
          displayValue: 'Work Slack · macOS',
          family: 'work_chat',
          sceneId: null,
          enabled: true,
          iconKey: 'slack',
        },
      ])

      render(<LlmPane />)

      fireEvent.click(await screen.findByRole('button', { name: 'App writing style' }))
      expect(screen.getByText('Manage app mappings')).toBeInTheDocument()
      expect(screen.queryByText('Use a different writing style')).not.toBeInTheDocument()
      expect(screen.queryByText('Gmail')).not.toBeInTheDocument()
    })

    it('shows a compact translate-to control next to translation when enabled', () => {
      mockAppStore.config.translate_enabled = true

      render(<LlmPane />)
      expect(screen.getByText('Translate to')).toBeInTheDocument()
      expect(screen.queryByRole('radio')).not.toBeInTheDocument()
    })
  })

  describe('Review follow-ups', () => {
    it('copies the main key the user just typed, not the one saved before it', async () => {
      const saved: Record<string, string | null> = { llm: FAKE_OLD_TOKEN, 'llm-fallback': null }
      vi.mocked(tauri.readCredential).mockImplementation(
        async (namespace) => saved[namespace] ?? null,
      )
      vi.mocked(tauri.setCredential).mockImplementation(async (namespace, _provider, value) => {
        saved[namespace] = value
      })
      render(<LlmPane />)
      const mainKey = screen.getByLabelText('API Key')
      await waitFor(() => expect(mainKey).toHaveValue(FAKE_OLD_TOKEN))

      fireEvent.change(mainKey, { target: { value: FAKE_MAIN_TOKEN } })
      await act(async () => {
        fireEvent.click(screen.getByRole('switch', { name: 'Backup model' }))
      })

      await waitFor(() =>
        expect(tauri.setCredential).toHaveBeenCalledWith(
          'llm-fallback',
          'openai',
          FAKE_MAIN_TOKEN,
          'https://api.openai.com',
        ),
      )
      expect(saved.llm).toBe(FAKE_MAIN_TOKEN)
    })

    it('does not send a legacy key to a keyless service', async () => {
      vi.useFakeTimers()
      try {
        mockAppStore.config.llm_provider = 'ollama'
        mockAppStore.config.llm_api_key = FAKE_LEGACY_TOKEN
        mockAppStore.config.llm_base_url = 'http://ollama.example:11434/v1'

        render(<LlmPane />)
        await vi.advanceTimersByTimeAsync(500)

        expect(tauri.fetchLlmModels).toHaveBeenCalledWith(
          '',
          'ollama',
          'http://ollama.example:11434/v1',
        )
        expect(tauri.fetchLlmModels).not.toHaveBeenCalledWith(
          FAKE_LEGACY_TOKEN,
          expect.anything(),
          expect.anything(),
        )
      } finally {
        vi.useRealTimers()
      }
    })

    it('ignores a connection test that finishes after the model changed', async () => {
      mockAppStore.config.llm_api_key = 'sk-test'
      let finishTest: (ms: number) => void = () => {}
      vi.mocked(tauri.benchLlmConnection).mockImplementation(
        () => new Promise((resolve) => (finishTest = resolve)),
      )
      render(<LlmPane />)

      fireEvent.click(screen.getByRole('button', { name: /test/i }))
      fireEvent.change(screen.getByLabelText('Model'), { target: { value: 'gpt-other' } })
      await act(async () => finishTest(37))

      expect(mockAppStore.setLlmTestStatus).not.toHaveBeenCalledWith('success')
      expect(mockAppStore.setLlmLatencyMs).not.toHaveBeenCalledWith(37)
    })

    it('keeps a manual search when the automatic search was about to start', async () => {
      vi.useFakeTimers()
      try {
        mockAppStore.config.llm_api_key = 'sk-test'
        let finishSearch: (models: string[]) => void = () => {}
        vi.mocked(tauri.fetchLlmModels).mockImplementation(
          () => new Promise((resolve) => (finishSearch = resolve)),
        )
        vi.mocked(tauri.benchLlmConnection).mockResolvedValue(50)
        render(<LlmPane />)

        fireEvent.click(screen.getByTitle('Fetch models'))
        await vi.advanceTimersByTimeAsync(600)
        await act(async () => finishSearch(['gpt-4o-mini']))
        await vi.advanceTimersByTimeAsync(0)

        expect(tauri.fetchLlmModels).toHaveBeenCalledTimes(1)
        expect(mockAppStore.setLlmModels).toHaveBeenCalledWith(['gpt-4o-mini'])
        expect(tauri.benchLlmConnection).toHaveBeenCalledWith(
          'sk-test',
          'openai',
          'https://api.openai.com/v1',
          'gpt-4o-mini',
        )
      } finally {
        vi.useRealTimers()
      }
    })
  })
})
