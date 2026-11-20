import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { render, screen, fireEvent, waitFor, cleanup, within } from '@testing-library/react'
import { SttPane } from '../SttPane'
import * as tauri from '../../../lib/tauri'
import { LOCAL_MODEL_FIRERED, LOCAL_MODEL_QWEN3 } from '../../../lib/local-models'

// Mock Tauri
vi.mock('../../../lib/tauri')

// Mock i18n
vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string | number>) => {
      const translations: Record<string, string> = {
        'settings.provider': 'Provider',
        'nav.upgrade': 'Upgrade',
        'settings.apiKey': 'API Key',
        'settings.test': 'Test',
        'settings.enterApiKey': 'Enter API Key',
        'settings.connectionSuccess': 'Connection successful',
        'settings.connectionFailed': 'Connection failed',
        'settings.sttSearchTestSuccess': 'Test succeeded; found {{count}} supported models',
        'settings.storedLocally': 'Stored locally',
        'settings.sttLanguage': 'STT Language',
        'settings.maxRecordingDuration': 'Single recording duration',
        'recordingLimits.auto': 'Auto (recommended, up to {{duration}})',
        'recordingLimits.custom': 'Custom',
        'recordingLimits.customDuration': 'Custom duration',
        'recordingLimits.allowedRange': 'Supported range: {{min}}–{{max}}.',
        'recordingLimits.allowedRangeWithReason': 'Range: {{min}}–{{max}}. {{reason}}',
        'recordingLimits.allowedCloudRange':
          'Range: {{min}}–{{max}}. Set by current Cloud capability.',
        'recordingLimits.corrected': 'This provider will use {{duration}}.',
        'recordingLimits.currentSelectionWithCloudMax':
          'Current: {{current}}. Cloud supports up to {{max}}.',
        'recordingLimits.currentSelectionWithLimit':
          'Selected: {{current}}; app limit: {{max}}. {{reason}}',
        'recordingLimits.providerFixedLimit': 'This provider allows recordings up to {{max}}.',
        'recordingLimits.durationSeconds': '{{count}} seconds',
        'recordingLimits.durationMinute': '{{count}} minute',
        'recordingLimits.durationMinutes': '{{count}} minutes',
        'recordingLimits.secondsUnit': 'seconds',
        'recordingLimits.presets': 'Recording limit presets',
        'recordingLimits.numericEntry': 'Custom duration…',
        'recordingLimits.reasons.productSafety': 'Product safety limit',
        'recordingLimits.reasons.providerDuration': 'Provider duration limit',
        'recordingLimits.reasons.appleSpeech': 'Apple Speech session limit',
        'recordingLimits.reasons.clientBuffer': 'Client buffer limit',
        'recordingLimits.reasons.unknownUpstream': 'Upstream limit unknown',
        'recordingLimits.reasons.unknownProvider': 'Provider limit unknown',
        'recordingLimits.reasons.managedCapability': 'Set automatically for OpenTypeless Cloud.',
        'recordingLimits.reasons.managedFallback': 'Safe Cloud fallback',
        'settings.cloudSttPro': 'Cloud STT (Pro)',
        'settings.sttSignInHint': 'Sign in to use cloud STT',
        'settings.sttUpgradeHint': 'Upgrade to Pro to use cloud STT',
        'settings.sttProActive': 'Cloud STT active',
        'settings.customSttPreset': 'Preset',
        'settings.customSttPresetSpeaches': 'Speaches',
        'settings.customSttPresetCustom': 'Custom OpenAI-compatible',
        'settings.customSttBaseUrl': 'Base URL',
        'settings.customSttBaseUrlPlaceholder': 'http://localhost:8000/v1',
        'settings.customSttModel': 'Model',
        'settings.customSttModelPlaceholder': 'Systran/faster-whisper-large-v3',
        'settings.customSttApiKeyOptional': 'API Key (optional)',
        'settings.customSttSetupHint':
          'Start your local OpenAI-compatible STT server first, then test the connection here.',
        'settings.localSttReady': 'Local endpoint ready',
        'settings.localSttNeedsSetup': 'Local endpoint needs setup',
        'settings.appleSpeechReady': 'Apple Speech ready',
        'settings.appleSpeechUnavailable': 'Apple Speech unavailable',
        'settings.customSttConnectionFailed':
          'Local STT server is not reachable. Check that it is running and the port is correct.',
        'settings.volcengineSttKeyHint':
          'Use a Volcengine Speech API key, or app_id:access_token from the old console. Ark LLM keys are separate.',
        'settings.volcengineResourceId': 'Volcengine ASR resource',
        'settings.volcengineResourceSeedAsr': 'SeedASR 2.0',
        'settings.volcengineResourceBigAsr': 'BigASR 1.0',
        'settings.aliyunQwenRegion': 'Service region',
        'settings.aliyunQwenRegionChina': 'China Mainland (Beijing)',
        'settings.aliyunQwenRegionInternational': 'International (Singapore)',
        'settings.aliyunQwenRegionHint':
          'Use the region where your DashScope API key was created. Keys are region-specific.',
        'providers.stt.aliyun': 'Alibaba Cloud',
        'settings.aliyunModel': 'Model',
        'settings.aliyunUnsupportedCount': 'Unsupported: {{count}}',
        'settings.sttModelProbeSummary': 'settings.sttModelProbeSummary {{ok}}/{{total}}',
        'settings.aliyunModelQwen3': 'Qwen3 Realtime ASR',
        'settings.aliyunModelQwenAudio': 'Qwen-Audio 3.0 Streaming ASR',
        'settings.aliyunWorkspaceId': 'Workspace ID',
        'providers.stt.volcengineDoubao': 'Volcengine Doubao Realtime ASR',
        'providers.stt.appleSpeech': 'Apple Speech (Local)',
      }
      return Object.entries(values ?? {}).reduce(
        (text, [name, value]) => text.replace(`{{${name}}}`, String(value)),
        translations[key] || key,
      )
    },
  }),
}))

// Mock stores
const mockAppStore = {
  config: {
    stt_provider: 'deepgram' as string,
    stt_api_key: '',
    stt_custom_api_key: '',
    stt_local_model_mirror: '',
    stt_language: 'en',
    stt_custom_preset: 'speaches',
    stt_custom_base_url: 'http://localhost:8000/v1',
    stt_custom_model: 'Systran/faster-whisper-large-v3',
    stt_models: {},
    stt_volcengine_resource_id: 'volc.seedasr.sauc.duration',
    stt_aliyun_qwen_region: 'china-mainland' as 'china-mainland' | 'international',
    stt_aliyun_workspace_id: '',
    recording_limit_mode: 'auto' as 'auto' | 'custom',
    custom_recording_limit_seconds: 600,
    max_recording_seconds: 600,
  },
  updateConfig: vi.fn(),
  savedConfig: null as null | Record<string, unknown>,
  setSavedConfig: vi.fn(),
  sttTestStatus: 'idle' as 'idle' | 'testing' | 'success' | 'error',
  setSttTestStatus: vi.fn(),
  sttLatencyMs: null as number | null,
  setSttLatencyMs: vi.fn(),
  platformCapabilities: {
    os: 'macos',
    sessionType: 'unknown',
    globalHotkeyReliable: true,
    keyboardOutputReliable: true,
    clipboardAutoPasteReliable: true,
  },
}

const mockAuthStore = {
  user: null as any,
  plan: null as any,
  source: 'free',
  cloudWordsLimit: 0,
  licenseStatus: null as any,
}

vi.mock('../../../stores/appStore', () => ({
  useAppStore: Object.assign(
    (selector: any) => {
      if (typeof selector === 'function') {
        return selector(mockAppStore)
      }
      return mockAppStore
    },
    { getState: () => mockAppStore },
  ),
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

describe('SttPane', () => {
  beforeEach(() => {
    // Reset mock store state
    mockAppStore.config = {
      stt_provider: 'deepgram',
      stt_api_key: '',
      stt_custom_api_key: '',
      stt_local_model_mirror: '',
      stt_language: 'en',
      stt_custom_preset: 'speaches',
      stt_custom_base_url: 'http://localhost:8000/v1',
      stt_custom_model: 'Systran/faster-whisper-large-v3',
      stt_models: {},
      stt_volcengine_resource_id: 'volc.seedasr.sauc.duration',
      stt_aliyun_qwen_region: 'china-mainland',
      stt_aliyun_workspace_id: '',
      recording_limit_mode: 'auto',
      custom_recording_limit_seconds: 600,
      max_recording_seconds: 600,
    }
    mockAppStore.sttTestStatus = 'idle'
    mockAppStore.sttLatencyMs = null
    mockAppStore.platformCapabilities = {
      os: 'macos',
      sessionType: 'unknown',
      globalHotkeyReliable: true,
      keyboardOutputReliable: true,
      clipboardAutoPasteReliable: true,
    }
    mockAuthStore.user = null
    mockAuthStore.plan = null
    mockAuthStore.source = 'free'
    mockAuthStore.cloudWordsLimit = 0
    mockAuthStore.licenseStatus = null

    // Clear all mock function calls
    vi.clearAllMocks()
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'notDownloaded' })
    mockAppStore.setSttTestStatus.mockImplementation((status) => {
      mockAppStore.sttTestStatus = status
    })
    mockAppStore.setSttLatencyMs.mockImplementation((ms) => {
      mockAppStore.sttLatencyMs = ms
    })
    vi.mocked(tauri.readCredential).mockResolvedValue(null)
    vi.mocked(tauri.setCredential).mockResolvedValue(undefined)
    vi.mocked(tauri.getSttRecordingCapability).mockResolvedValue({
      capability: {
        registryVersion: 1,
        providerId: 'deepgram',
        transport: 'streaming',
        recommendedMaxSeconds: 600,
        hardMaxSeconds: 3600,
        maxUploadBytes: null,
        source: 'productSafety',
        explanationKey: 'recordingLimits.reasons.productSafety',
      },
      mode: 'auto',
      requestedSeconds: 600,
      effectiveMaxSeconds: 600,
    })
    vi.mocked(tauri.getSttProviderDiagnostics).mockResolvedValue({
      provider: 'custom-whisper',
      kind: 'localCompatible',
      endpoint: 'http://localhost:8000/v1/audio/transcriptions',
      model: 'Systran/faster-whisper-large-v3',
      requiresApiKey: false,
      apiKeyConfigured: false,
      ready: true,
      issues: [],
    })
  })

  it('shows local model controls without cloud credentials and gates the test on readiness', async () => {
    mockAppStore.config.stt_provider = 'local-sensevoice'
    const view = render(<SttPane />)
    await waitFor(() =>
      expect(screen.getAllByText('localModel.status.notDownloaded')).toHaveLength(2),
    )
    expect(screen.getByText('localModel.title')).toBeInTheDocument()
    expect(screen.getByText('localModel.firered.title')).toBeInTheDocument()
    expect(tauri.getLocalModelStatus).toHaveBeenCalledWith(LOCAL_MODEL_QWEN3)
    expect(tauri.getLocalModelStatus).toHaveBeenCalledWith(LOCAL_MODEL_FIRERED)
    expect(screen.queryByText('API Key')).not.toBeInTheDocument()
    expect(screen.queryByText('Service region')).not.toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Test' })).toBeDisabled()
    expect(screen.getByText('localModel.advanced').closest('details')).not.toHaveAttribute('open')
    fireEvent.click(screen.getByText('localModel.advanced'))
    fireEvent.change(screen.getByLabelText('localModel.mirror'), {
      target: { value: 'http://example.com' },
    })
    expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
      stt_local_model_mirror: 'http://example.com',
    })
    view.unmount()
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'ready' })
    render(<SttPane />)
    await waitFor(() => expect(screen.getByRole('button', { name: 'Test' })).toBeEnabled())
  })

  it('saves only the mirror before starting a download', async () => {
    mockAppStore.config.stt_provider = 'local-sensevoice'
    mockAppStore.config.stt_local_model_mirror = 'https://mirror.example'
    const saved = { ...mockAppStore.config, stt_provider: 'deepgram', stt_local_model_mirror: '' }
    mockAppStore.savedConfig = saved
    vi.mocked(tauri.getConfig).mockResolvedValue(saved as never)
    vi.mocked(tauri.updateConfig).mockResolvedValue(undefined)
    vi.mocked(tauri.startLocalModelDownload).mockResolvedValue({
      state: 'downloading',
      stage: 'model',
      downloaded: 0,
      total: 100,
    })
    render(<SttPane />)
    await waitFor(() =>
      expect(screen.getAllByRole('button', { name: 'localModel.download' })).toHaveLength(2),
    )
    // The first card is Qwen3, the second FireRed; each downloads its own model.
    fireEvent.click(screen.getAllByRole('button', { name: 'localModel.download' })[1])
    await waitFor(() => expect(tauri.startLocalModelDownload).toHaveBeenCalledOnce())
    expect(tauri.startLocalModelDownload).toHaveBeenCalledWith(LOCAL_MODEL_FIRERED)
    expect(tauri.updateConfig).toHaveBeenCalledWith({
      ...saved,
      stt_local_model_mirror: 'https://mirror.example',
    })
    expect(vi.mocked(tauri.updateConfig).mock.invocationCallOrder[0]).toBeLessThan(
      vi.mocked(tauri.startLocalModelDownload).mock.invocationCallOrder[0],
    )
    mockAppStore.savedConfig = null
  })

  it('picks the local model dictation uses, Qwen3 until FireRed is chosen', async () => {
    mockAppStore.config.stt_provider = 'local-sensevoice'
    mockAppStore.config.stt_models = {}
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'ready' })
    render(<SttPane />)
    // Nothing saved yet means Qwen3 is in use and FireRed offers itself.
    await waitFor(() => expect(screen.getByText('localModel.inUse')).toBeInTheDocument())
    fireEvent.click(screen.getByRole('button', { name: 'localModel.use' }))
    expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
      stt_models: { 'local-sensevoice': LOCAL_MODEL_FIRERED },
    })
    cleanup()
    mockAppStore.config.stt_models = { 'local-sensevoice': LOCAL_MODEL_FIRERED }
    render(<SttPane />)
    await waitFor(() => expect(screen.getByText('localModel.inUse')).toBeInTheDocument())
    fireEvent.click(screen.getByRole('button', { name: 'localModel.use' }))
    expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({
      stt_models: { 'local-sensevoice': LOCAL_MODEL_QWEN3 },
    })
    mockAppStore.config.stt_models = {}
  })

  it('tests the chosen local model', async () => {
    mockAppStore.config.stt_provider = 'local-sensevoice'
    mockAppStore.config.stt_models = { 'local-sensevoice': LOCAL_MODEL_FIRERED }
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'ready' })
    vi.mocked(tauri.benchSttConnection).mockResolvedValue(1200)
    render(<SttPane />)
    await waitFor(() => expect(screen.getByRole('button', { name: 'Test' })).toBeEnabled())
    fireEvent.click(screen.getByRole('button', { name: 'Test' }))
    await waitFor(() =>
      expect(tauri.benchSttConnection).toHaveBeenCalledWith(
        expect.anything(),
        'local-sensevoice',
        undefined,
        LOCAL_MODEL_FIRERED,
      ),
    )
    mockAppStore.config.stt_models = {}
  })

  afterEach(() => {
    cleanup()
    vi.clearAllMocks()
  })

  describe('Provider selection', () => {
    it('renders provider dropdown with current value', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0] // First select is provider
      expect(providerSelect).toHaveValue('deepgram')
    })

    it('lists Volcengine Doubao realtime ASR as an STT provider', () => {
      render(<SttPane />)
      expect(screen.getByRole('option', { name: 'Volcengine Doubao Realtime ASR' })).toHaveValue(
        'volcengine-doubao',
      )
    })

    it('lists one Alibaba Cloud provider whose model is chosen separately', () => {
      render(<SttPane />)
      expect(screen.getByRole('option', { name: 'Alibaba Cloud' })).toHaveValue('aliyun-qwen3-asr')
      expect(screen.queryByRole('option', { name: /Qwen-Audio/ })).toBeNull()
    })

    it('offers both default Alibaba models in one read-only field before searching', () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      render(<SttPane />)

      const model = screen.getByLabelText('Model')
      expect(model).toHaveValue('qwen3-asr-flash-realtime')
      expect(model).toHaveAttribute('readonly')
      expect(screen.queryByLabelText('settings.aliyunModelId')).not.toBeInTheDocument()
      expect(screen.getAllByText('Model')).toHaveLength(1)
      expect(screen.getByLabelText('Workspace ID')).toBeInTheDocument()
      fireEvent.click(model)
      const list = screen.getByRole('listbox')
      expect(within(list).getByText('qwen3-asr-flash-realtime')).toBeInTheDocument()
      fireEvent.click(within(list).getByText('qwen-audio-3.0-asr-flash-streaming'))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': 'qwen-audio-3.0-asr-flash-streaming' },
      })
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
      expect(tauri.fetchSttModels).not.toHaveBeenCalled()
    })

    it('lists Fun-ASR realtime before searching and runs it on the Qwen-Audio client', () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      render(<SttPane />)

      fireEvent.click(screen.getByLabelText('Model'))
      const list = screen.getByRole('listbox')
      fireEvent.click(within(list).getByText('fun-asr-realtime'))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': 'fun-asr-realtime' },
      })
      expect(tauri.fetchAliyunSttModels).not.toHaveBeenCalled()
    })

    it('displays the selected Alibaba model id and its default when none is saved', () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen-audio'
      const { rerender } = render(<SttPane />)
      expect(screen.getByLabelText('Model')).toHaveValue('qwen-audio-3.0-asr-flash-streaming')
      mockAppStore.config.stt_models = { 'aliyun-qwen-audio': 'qwen-audio-3.1-asr-flash-streaming' }
      rerender(<SttPane />)
      expect(screen.getByLabelText('Model')).toHaveValue('qwen-audio-3.1-asr-flash-streaming')
    })

    it('shows a persisted Beijing or Singapore region selector for Aliyun Qwen3', () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'

      render(<SttPane />)

      const region = screen.getByLabelText('Service region')
      expect(region).toHaveValue('china-mainland')
      expect(
        screen.getByText(
          'Use the region where your DashScope API key was created. Keys are region-specific.',
        ),
      ).toBeInTheDocument()

      fireEvent.change(region, { target: { value: 'international' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_aliyun_qwen_region: 'international',
      })
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
    })

    it('searches Aliyun Qwen3 against the selected region', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_aliyun_qwen_region = 'international'
      mockAppStore.config.stt_api_key = 'fake-key'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: 'qwen3-asr-flash-realtime', supported: true, provider: 'aliyun-qwen3-asr' },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(120)
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() =>
        expect(tauri.fetchAliyunSttModels).toHaveBeenCalledWith(
          'fake-key',
          'aliyun-qwen3-asr',
          undefined,
          'international',
          '',
        ),
      )
      expect(tauri.benchSttConnection).not.toHaveBeenCalled()
    })

    it('shows Apple Speech as a built-in local provider on macOS only', () => {
      render(<SttPane />)

      expect(screen.getByRole('option', { name: 'Apple Speech (Local)' })).toHaveValue(
        'apple-speech',
      )

      cleanup()
      mockAppStore.platformCapabilities = {
        os: 'windows',
        sessionType: 'unknown',
        globalHotkeyReliable: true,
        keyboardOutputReliable: true,
        clipboardAutoPasteReliable: true,
      }
      render(<SttPane />)

      expect(screen.queryByRole('option', { name: 'Apple Speech (Local)' })).not.toBeInTheDocument()
    })

    it('does not show API key input for Apple Speech and can test without credentials', async () => {
      mockAppStore.config.stt_provider = 'apple-speech'
      vi.mocked(tauri.getSttProviderDiagnostics).mockResolvedValueOnce({
        provider: 'apple-speech',
        kind: 'builtinLocal',
        endpoint: null,
        model: 'Apple Speech',
        requiresApiKey: false,
        apiKeyConfigured: false,
        ready: true,
        issues: [],
      })
      vi.mocked(tauri.benchSttConnection).mockResolvedValueOnce(0)

      const { container } = render(<SttPane />)

      expect(container.querySelector('input[placeholder="Enter API Key"]')).toBeNull()
      expect(await screen.findByText('Apple Speech ready')).toBeInTheDocument()

      fireEvent.click(screen.getByRole('button', { name: /test/i }))

      await waitFor(() => {
        expect(tauri.benchSttConnection).toHaveBeenCalledWith('', 'apple-speech')
      })
    })

    it('shows a credential hint for Volcengine Doubao realtime ASR', () => {
      mockAppStore.config.stt_provider = 'volcengine-doubao'

      render(<SttPane />)

      expect(
        screen.getByText(
          'Use a Volcengine Speech API key, or app_id:access_token from the old console. Ark LLM keys are separate.',
        ),
      ).toBeInTheDocument()
    })

    it('shows and updates Volcengine ASR resource id', () => {
      mockAppStore.config.stt_provider = 'volcengine-doubao'

      render(<SttPane />)

      const resourceSelect = screen.getByLabelText('Volcengine ASR resource')
      expect(resourceSelect).toHaveValue('volc.seedasr.sauc.duration')

      fireEvent.change(resourceSelect, { target: { value: 'volc.bigasr.sauc.duration' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_volcengine_resource_id: 'volc.bigasr.sauc.duration',
      })
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
    })

    it('updates config and resets state when provider changes', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0]

      fireEvent.change(providerSelect, { target: { value: 'assemblyai' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ stt_provider: 'assemblyai' })
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
    })
  })

  describe('Recording limit', () => {
    it('shows the Rust-resolved Auto value and governing reason', async () => {
      render(<SttPane />)

      expect(
        await screen.findByRole('option', { name: /Auto \(recommended,.*10 minutes/i }),
      ).toBeInTheDocument()
      expect(screen.getByText('Product safety limit')).toBeInTheDocument()
      expect(tauri.getSttRecordingCapability).toHaveBeenCalledWith('deepgram', 'auto', 600)
    })

    it('filters choices in the single duration selector using the Rust hard maximum', async () => {
      mockAppStore.config.stt_provider = 'glm-asr'
      mockAppStore.config.recording_limit_mode = 'custom'
      mockAppStore.config.custom_recording_limit_seconds = 600
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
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
        mode: 'custom',
        requestedSeconds: 600,
        effectiveMaxSeconds: 30,
      })

      render(<SttPane />)

      const duration = await screen.findByLabelText('Single recording duration')
      expect(within(duration).getByRole('option', { name: '30 seconds' })).toBeInTheDocument()
      expect(within(duration).queryByRole('option', { name: '1 minute' })).not.toBeInTheDocument()
      expect(
        within(duration).queryByRole('option', { name: 'Custom duration…' }),
      ).not.toBeInTheDocument()
      expect(
        screen.getByText('This provider allows recordings up to 30 seconds.'),
      ).toBeInTheDocument()
      expect(screen.getByText('This provider will use 30 seconds.')).toBeInTheDocument()
    })

    it('shows one selected duration and distinguishes it from the Cloud maximum', async () => {
      mockAppStore.config.stt_provider = 'cloud'
      mockAppStore.config.recording_limit_mode = 'custom'
      mockAppStore.config.custom_recording_limit_seconds = 30
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'cloud',
          transport: 'managedUpload',
          recommendedMaxSeconds: 600,
          hardMaxSeconds: 600,
          maxUploadBytes: 4_000_000,
          source: 'managedProduct',
          explanationKey: 'recordingLimits.reasons.managedCapability',
        },
        mode: 'custom',
        requestedSeconds: 30,
        effectiveMaxSeconds: 30,
      })

      render(<SttPane />)

      const duration = await screen.findByLabelText('Single recording duration')
      expect(duration).toHaveValue('30')
      expect(screen.queryByLabelText('Recording limit presets')).not.toBeInTheDocument()
      expect(screen.queryByLabelText('Custom duration')).not.toBeInTheDocument()
      expect(
        screen.getByText('Current: 30 seconds. Cloud supports up to 10 minutes.'),
      ).toBeInTheDocument()
    })

    it('reveals a bounded numeric entry only after Custom duration is selected', async () => {
      mockAppStore.config.stt_provider = 'cloud'
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'cloud',
          transport: 'managedUpload',
          recommendedMaxSeconds: 600,
          hardMaxSeconds: 600,
          maxUploadBytes: 4_000_000,
          source: 'managedProduct',
          explanationKey: 'recordingLimits.reasons.managedCapability',
        },
        mode: 'auto',
        requestedSeconds: 600,
        effectiveMaxSeconds: 600,
      })
      render(<SttPane />)

      const duration = await screen.findByLabelText('Single recording duration')
      expect(screen.queryByLabelText('Custom duration')).not.toBeInTheDocument()

      fireEvent.change(duration, { target: { value: 'custom' } })
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ recording_limit_mode: 'custom' })

      const input = await screen.findByLabelText('Custom duration')
      expect(input).toHaveAttribute('min', '30')
      expect(input).toHaveAttribute('max', '600')
      expect(screen.getByText('seconds')).toBeInTheDocument()
      expect(
        screen.getByText('Range: 30 seconds–10 minutes. Set by current Cloud capability.'),
      ).toBeInTheDocument()
      expect(
        screen.queryByText('Current: 10 minutes. Cloud supports up to 10 minutes.'),
      ).not.toBeInTheDocument()
      fireEvent.change(input, { target: { value: '300' } })
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        custom_recording_limit_seconds: 300,
      })
    })

    it('describes an app buffer limit without claiming it is provider support', async () => {
      mockAppStore.config.stt_provider = 'openai-whisper'
      mockAppStore.config.recording_limit_mode = 'custom'
      mockAppStore.config.custom_recording_limit_seconds = 600
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'openai-whisper',
          transport: 'fileUpload',
          recommendedMaxSeconds: 600,
          hardMaxSeconds: 720,
          maxUploadBytes: 24 * 1024 * 1024,
          source: 'clientBuffer',
          explanationKey: 'recordingLimits.reasons.clientBuffer',
        },
        mode: 'custom',
        requestedSeconds: 600,
        effectiveMaxSeconds: 600,
      })

      render(<SttPane />)

      expect(
        await screen.findByText('Selected: 10 minutes; app limit: 12 minutes. Client buffer limit'),
      ).toBeInTheDocument()
      expect(
        screen.queryByText('Current: 10 minutes. This service supports up to 12 minutes.'),
      ).not.toBeInTheDocument()
    })

    it('keeps the managed fallback explanation and hides meaningless custom entry', async () => {
      mockAppStore.config.stt_provider = 'cloud'
      mockAppStore.config.recording_limit_mode = 'custom'
      mockAppStore.config.custom_recording_limit_seconds = 30
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'cloud',
          transport: 'managedUpload',
          recommendedMaxSeconds: 30,
          hardMaxSeconds: 30,
          maxUploadBytes: 4_000_000,
          source: 'managedProduct',
          explanationKey: 'recordingLimits.reasons.managedFallback',
        },
        mode: 'custom',
        requestedSeconds: 30,
        effectiveMaxSeconds: 30,
      })

      render(<SttPane />)

      const duration = await screen.findByLabelText('Single recording duration')
      expect(
        within(duration).queryByRole('option', { name: 'Custom duration…' }),
      ).not.toBeInTheDocument()
      expect(screen.getByText('Safe Cloud fallback')).toBeInTheDocument()
      expect(
        screen.queryByText('Current: 30 seconds. Cloud supports up to 30 seconds.'),
      ).not.toBeInTheDocument()
    })

    it('stores a preset as a custom duration from the single selector', async () => {
      render(<SttPane />)
      const duration = await screen.findByLabelText('Single recording duration')

      fireEvent.change(duration, { target: { value: '300' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        recording_limit_mode: 'custom',
        custom_recording_limit_seconds: 300,
      })
    })

    it('shows 30 seconds for stale Cloud metadata and 10 minutes only for compatible v2', async () => {
      mockAppStore.config.stt_provider = 'cloud'
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'cloud',
          transport: 'managedUpload',
          recommendedMaxSeconds: 30,
          hardMaxSeconds: 30,
          maxUploadBytes: 4_000_000,
          source: 'managedProduct',
          explanationKey: 'recordingLimits.reasons.managedFallback',
        },
        mode: 'auto',
        requestedSeconds: 30,
        effectiveMaxSeconds: 30,
      })
      render(<SttPane />)

      expect(
        await screen.findByRole('option', { name: /Auto \(recommended,.*30 seconds/i }),
      ).toBeInTheDocument()
      expect(screen.getByText('Safe Cloud fallback')).toBeInTheDocument()

      cleanup()
      vi.mocked(tauri.getSttRecordingCapability).mockResolvedValueOnce({
        capability: {
          registryVersion: 1,
          providerId: 'cloud',
          transport: 'managedUpload',
          recommendedMaxSeconds: 600,
          hardMaxSeconds: 600,
          maxUploadBytes: 4_000_000,
          source: 'managedProduct',
          explanationKey: 'recordingLimits.reasons.managedCapability',
        },
        mode: 'auto',
        requestedSeconds: 600,
        effectiveMaxSeconds: 600,
      })
      render(<SttPane />)

      expect(
        await screen.findByRole('option', { name: /Auto \(recommended,.*10 minutes/i }),
      ).toBeInTheDocument()
      expect(screen.getByText('Set automatically for OpenTypeless Cloud.')).toBeInTheDocument()
    })
  })

  describe('Cloud provider UI', () => {
    it('shows cloud info when provider is cloud and user not signed in', () => {
      mockAppStore.config.stt_provider = 'cloud'
      render(<SttPane />)
      expect(screen.getByText('Sign in to use cloud STT')).toBeInTheDocument()
    })

    it('shows upgrade hint when user is signed in but not pro', () => {
      mockAppStore.config.stt_provider = 'cloud'
      mockAuthStore.user = { id: '1', email: 'test@example.com' }
      mockAuthStore.plan = 'free'

      render(<SttPane />)
      expect(screen.getByText('Upgrade to Pro to use cloud STT')).toBeInTheDocument()
      fireEvent.click(screen.getByRole('button', { name: 'Upgrade' }))
      expect(window.location.hash).toBe('#/upgrade')
    })

    it('shows active status when user is pro', () => {
      mockAppStore.config.stt_provider = 'cloud'
      mockAuthStore.user = { id: '1', email: 'test@example.com' }
      mockAuthStore.plan = 'pro'

      render(<SttPane />)
      expect(screen.getByText('Cloud STT active')).toBeInTheDocument()
    })

    it('hides API key input when provider is cloud', () => {
      mockAppStore.config.stt_provider = 'cloud'

      const { container } = render(<SttPane />)
      const inputs = container.querySelectorAll('input[placeholder="Enter API Key"]')
      expect(inputs.length).toBe(0)
    })
  })

  describe('API Key input', () => {
    it('renders API key input with current value', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      const { container } = render(<SttPane />)
      const input = container.querySelector(
        'input[placeholder="Enter API Key"]',
      ) as HTMLInputElement
      expect(input.value).toBe('sk-test123')
      expect(input.type).toBe('password')
    })

    it('stores API key in credential vault and resets test state when API key changes', async () => {
      const { container } = render(<SttPane />)
      const input = container.querySelector(
        'input[placeholder="Enter API Key"]',
      ) as HTMLInputElement

      fireEvent.change(input, { target: { value: 'sk-new-key' } })
      fireEvent.blur(input)

      await waitFor(() =>
        expect(tauri.setCredential).toHaveBeenCalledWith('stt', 'deepgram', 'sk-new-key'),
      )
      expect(mockAppStore.updateConfig).not.toHaveBeenCalledWith({ stt_api_key: 'sk-new-key' })
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
    })

    it('shows an inline error when credential vault save fails', async () => {
      vi.mocked(tauri.setCredential).mockRejectedValueOnce(new Error('vault unavailable'))
      const { container } = render(<SttPane />)
      const input = container.querySelector(
        'input[placeholder="Enter API Key"]',
      ) as HTMLInputElement

      fireEvent.change(input, { target: { value: 'sk-new-key' } })
      fireEvent.blur(input)

      expect(await screen.findByText(/settings.credentialSaveFailed/)).toBeInTheDocument()
    })
  })

  describe('Custom Whisper provider UI', () => {
    beforeEach(() => {
      mockAppStore.config.stt_provider = 'custom-whisper'
      mockAppStore.config.stt_api_key = ''
      mockAppStore.config.stt_custom_api_key = ''
    })

    it('shows preset, base URL, model, and optional API key fields', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const presetSelect = selects[1]

      expect(screen.getByText('Preset')).toBeInTheDocument()
      expect(screen.getByText('Base URL')).toBeInTheDocument()
      expect(screen.getByText('Model')).toBeInTheDocument()
      expect(screen.getByText('API Key (optional)')).toBeInTheDocument()
      expect(presetSelect).toHaveValue('speaches')
      expect(screen.getByDisplayValue('http://localhost:8000/v1')).toBeInTheDocument()
      expect(screen.getByDisplayValue('Systran/faster-whisper-large-v3')).toBeInTheDocument()
    })

    it('enables search without an API key when the base URL is present', () => {
      render(<SttPane />)
      const button = screen.getByRole('button', { name: 'settings.searchModels' })
      expect(button).not.toBeDisabled()
    })

    it('fills Speaches defaults when Speaches preset is selected', () => {
      mockAppStore.config.stt_custom_preset = 'custom'
      mockAppStore.config.stt_custom_base_url = 'http://localhost:9000/v1'
      mockAppStore.config.stt_custom_model = 'custom-model'

      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const presetSelect = selects[1]

      fireEvent.change(presetSelect, { target: { value: 'speaches' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_custom_preset: 'speaches',
        stt_custom_base_url: 'http://localhost:8000/v1',
        stt_custom_model: 'Systran/faster-whisper-large-v3',
      })
    })

    it('preserves values when Custom preset is selected', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const presetSelect = selects[1]

      fireEvent.change(presetSelect, { target: { value: 'custom' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_custom_preset: 'custom',
      })
    })

    it('searches the custom base URL', async () => {
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['local-model'])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(123)
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() =>
        expect(tauri.fetchSttModels).toHaveBeenCalledWith(
          '',
          'custom-whisper',
          'http://localhost:8000/v1',
        ),
      )
      expect(tauri.benchSttConnection).not.toHaveBeenCalled()
    })

    it('shows compact local endpoint diagnostics', async () => {
      render(<SttPane />)

      await waitFor(() => {
        expect(tauri.getSttProviderDiagnostics).toHaveBeenCalledWith(
          '',
          'custom-whisper',
          'http://localhost:8000/v1',
          'Systran/faster-whisper-large-v3',
        )
      })
      expect(screen.getByText('Local endpoint ready')).toBeInTheDocument()
      expect(screen.getByText('http://localhost:8000/v1/audio/transcriptions')).toBeInTheDocument()
    })

    it('shows a quiet setup status when local endpoint config is invalid', async () => {
      vi.mocked(tauri.getSttProviderDiagnostics).mockResolvedValueOnce({
        provider: 'custom-whisper',
        kind: 'localCompatible',
        endpoint: null,
        model: null,
        requiresApiKey: false,
        apiKeyConfigured: false,
        ready: false,
        issues: [{ code: 'invalid_custom_whisper_config', message: 'Model is required' }],
      })

      render(<SttPane />)

      expect(await screen.findByText('Local endpoint needs setup')).toBeInTheDocument()
    })

    it('does not reuse a hosted STT API key for custom Whisper searches', async () => {
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['local-model'])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(123)
      mockAppStore.config.stt_api_key = 'fake-hosted-secret'
      mockAppStore.config.stt_custom_api_key = ''
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() =>
        expect(tauri.fetchSttModels).toHaveBeenCalledWith(
          '',
          'custom-whisper',
          'http://localhost:8000/v1',
        ),
      )
    })

    it('stores the custom Whisper API key separately from hosted provider keys', async () => {
      mockAppStore.config.stt_api_key = 'hosted-secret'
      mockAppStore.config.stt_custom_api_key = ''

      const { container } = render(<SttPane />)
      const input = container.querySelector(
        'input[placeholder="Enter API Key"]',
      ) as HTMLInputElement

      expect(input.value).toBe('')

      fireEvent.change(input, { target: { value: 'custom-secret' } })
      fireEvent.blur(input)

      await waitFor(() =>
        expect(tauri.setCredential).toHaveBeenCalledWith('stt', 'custom-whisper', 'custom-secret'),
      )
      expect(mockAppStore.updateConfig).not.toHaveBeenCalledWith({ stt_api_key: 'custom-secret' })
    })
  })

  describe('Test button and latency display', () => {
    it('test button is disabled when API key is empty', () => {
      render(<SttPane />)
      const buttons = screen.getAllByRole('button', { name: /test/i })
      const button = buttons[0]
      expect(button).toBeDisabled()
    })

    it('test button is enabled when API key is present', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      render(<SttPane />)
      const buttons = screen.getAllByRole('button', { name: /test/i })
      const button = buttons[0]
      expect(button).not.toBeDisabled()
    })

    it('test button is disabled during testing', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'testing'
      render(<SttPane />)
      const buttons = screen.getAllByRole('button', { name: /test/i })
      const button = buttons[0]
      expect(button).toBeDisabled()
    })

    it('calls benchSttConnection on test button click', async () => {
      const mockBenchStt = vi.mocked(tauri.benchSttConnection)
      mockBenchStt.mockResolvedValue(234)

      mockAppStore.config.stt_api_key = 'sk-test123'
      render(<SttPane />)
      const buttons = screen.getAllByRole('button', { name: /test/i })
      const button = buttons[0]

      fireEvent.click(button)

      await waitFor(() => {
        expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('testing')
        expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
      })

      await waitFor(() => {
        expect(mockBenchStt).toHaveBeenCalledWith('sk-test123', 'deepgram')
      })
    })

    it('displays latency in milliseconds when test succeeds', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'success'
      mockAppStore.sttLatencyMs = 234

      render(<SttPane />)
      expect(screen.getByText('234ms')).toBeInTheDocument()
    })

    it('displays generic success message when latency is null', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'success'
      mockAppStore.sttLatencyMs = null

      render(<SttPane />)
      expect(screen.getByText('Connection successful')).toBeInTheDocument()
    })

    it('shows error state UI', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'error'

      render(<SttPane />)
      expect(screen.getByText('Connection failed')).toBeInTheDocument()
    })

    it('displays backend error details when benchmark fails', async () => {
      const mockBenchStt = vi.mocked(tauri.benchSttConnection)
      mockBenchStt.mockRejectedValue(new Error('Use a Volcengine Speech API key.'))

      mockAppStore.config.stt_provider = 'volcengine-doubao'
      mockAppStore.config.stt_api_key = 'ark-test'

      render(<SttPane />)
      fireEvent.click(screen.getAllByRole('button', { name: /test/i })[0])

      await waitFor(() => {
        expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('error')
        expect(screen.getByText('Use a Volcengine Speech API key.')).toBeInTheDocument()
      })
    })

    it('does not display latency when status is error', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'error'
      mockAppStore.sttLatencyMs = 234

      render(<SttPane />)
      expect(screen.queryByText('234ms')).not.toBeInTheDocument()
      expect(screen.getByText('Connection failed')).toBeInTheDocument()
    })
  })

  describe('Language selection', () => {
    it('renders language dropdown with current value', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const languageSelect = selects[1] // Second select is language
      expect(languageSelect).toHaveValue('en')
    })

    it('updates config when language changes', () => {
      render(<SttPane />)
      const selects = screen.getAllByRole('combobox')
      const languageSelect = selects[1]

      fireEvent.change(languageSelect, { target: { value: 'zh' } })

      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ stt_language: 'zh' })
    })
  })

  describe('Integration: state reset on config changes', () => {
    it('resets latency when API key changes after successful test', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'success'
      mockAppStore.sttLatencyMs = 234

      const { container } = render(<SttPane />)

      // Verify latency is displayed
      expect(screen.getByText('234ms')).toBeInTheDocument()

      // Change API key
      const input = container.querySelector(
        'input[placeholder="Enter API Key"]',
      ) as HTMLInputElement
      fireEvent.change(input, { target: { value: 'sk-new-key' } })

      // Verify state was reset
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
    })

    it('resets latency when provider changes after successful test', () => {
      mockAppStore.config.stt_api_key = 'sk-test123'
      mockAppStore.sttTestStatus = 'success'
      mockAppStore.sttLatencyMs = 234

      render(<SttPane />)

      // Change provider
      const selects = screen.getAllByRole('combobox')
      const providerSelect = selects[0]
      fireEvent.change(providerSelect, { target: { value: 'assemblyai' } })

      // Verify state was reset
      expect(mockAppStore.setSttLatencyMs).toHaveBeenCalledWith(null)
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('idle')
    })
  })
  describe('speech model search', () => {
    it.each([
      'openai-whisper',
      'groq-whisper',
      'siliconflow',
      'custom-whisper',
      'aliyun-qwen3-asr',
      'aliyun-qwen-audio',
    ])('replaces the separate connection button with search for %s', (provider) => {
      mockAppStore.config.stt_provider = provider
      render(<SttPane />)
      expect(screen.getByRole('button', { name: 'settings.searchModels' })).toBeInTheDocument()
      expect(screen.queryByRole('button', { name: 'Test' })).not.toBeInTheDocument()
    })

    it.each(['deepgram', 'assemblyai', 'volcengine-doubao', 'glm-asr'])(
      'keeps the connection test button for %s',
      (provider) => {
        mockAppStore.config.stt_provider = provider
        render(<SttPane />)
        expect(screen.getByRole('button', { name: 'Test' })).toBeInTheDocument()
        expect(
          screen.queryByRole('button', { name: 'settings.searchModels' }),
        ).not.toBeInTheDocument()
      },
    )

    it('marks search successful at list response even when a model probe fails', async () => {
      mockAppStore.config.stt_provider = 'groq-whisper'
      mockAppStore.config.stt_api_key = 'fake-key'
      let finish!: (value: string[]) => void
      vi.mocked(tauri.fetchSttModels).mockImplementation(
        () =>
          new Promise((resolve) => {
            finish = resolve
          }),
      )
      vi.mocked(tauri.probeSttModel).mockRejectedValue('HTTP 403')
      const { container } = render(<SttPane />)
      mockAppStore.setSttTestStatus.mockClear()
      const keyArea =
        container.querySelector('input[type="password"]')!.parentElement!.parentElement!
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('testing')
      expect(within(keyArea).getByRole('status')).toHaveTextContent('settings.healthChecking')
      finish(['whisper-a', 'whisper-b'])
      expect(
        await within(keyArea).findByText('Test succeeded; found 2 supported models'),
      ).toBeInTheDocument()
      await waitFor(() => expect(tauri.probeSttModel).toHaveBeenCalledTimes(2))
      expect(await screen.findAllByTitle('HTTP 403')).toHaveLength(2)
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('success')
      expect(mockAppStore.setSttTestStatus).not.toHaveBeenCalledWith('error')
      expect(
        within(keyArea).getByText('Test succeeded; found 2 supported models'),
      ).toBeInTheDocument()
      expect(screen.getByText(/settings.sttModelProbeSummary/)).toHaveTextContent('0/2')
    })

    it('shows the list failure under the key and clears it on key change', async () => {
      mockAppStore.config.stt_provider = 'openai-whisper'
      mockAppStore.config.stt_api_key = 'fake-key'
      vi.mocked(tauri.fetchSttModels).mockRejectedValue('HTTP 401')
      const { container } = render(<SttPane />)
      const input = container.querySelector('input[type="password"]')!
      const keyArea = input.parentElement!.parentElement!
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(await within(keyArea).findByText('HTTP 401')).toBeInTheDocument()
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('error')
      fireEvent.change(input, { target: { value: 'new-fake-key' } })
      expect(within(keyArea).queryByText('HTTP 401')).not.toBeInTheDocument()
      expect(mockAppStore.setSttTestStatus).toHaveBeenLastCalledWith('idle')
    })

    it('resets a successful search when the key changes', async () => {
      mockAppStore.config.stt_provider = 'groq-whisper'
      mockAppStore.config.stt_api_key = 'fake-key'
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['whisper-a'])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(20)
      const { container } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(
        await screen.findByText('Test succeeded; found 1 supported models'),
      ).toBeInTheDocument()
      fireEvent.change(container.querySelector('input[type="password"]')!, {
        target: { value: 'new-fake-key' },
      })
      expect(screen.queryByText('Test succeeded; found 1 supported models')).not.toBeInTheDocument()
      expect(mockAppStore.setSttTestStatus).toHaveBeenLastCalledWith('idle')
      expect(screen.queryByRole('listbox')).not.toBeInTheDocument()
    })

    it.each(['provider', 'url', 'region', 'workspace'])(
      'clears successful search results when %s changes',
      async (field) => {
        const isCustom = field === 'url'
        mockAppStore.config.stt_provider = isCustom ? 'custom-whisper' : 'aliyun-qwen3-asr'
        mockAppStore.config.stt_api_key = 'fake-key'
        mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
        if (isCustom) vi.mocked(tauri.fetchSttModels).mockResolvedValue(['whisper-a'])
        else
          vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
            { id: 'qwen3-asr-flash-realtime', supported: true, provider: 'aliyun-qwen3-asr' },
          ])
        vi.mocked(tauri.probeSttModel).mockResolvedValue(10)
        const { rerender } = render(<SttPane />)
        fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
        expect(
          await screen.findByText('Test succeeded; found 1 supported models'),
        ).toBeInTheDocument()
        if (field === 'provider') mockAppStore.config.stt_provider = 'deepgram'
        if (field === 'url') mockAppStore.config.stt_custom_base_url = 'http://localhost:8001/v1'
        if (field === 'region') mockAppStore.config.stt_aliyun_qwen_region = 'international'
        if (field === 'workspace') mockAppStore.config.stt_aliyun_workspace_id = 'ws-other'
        rerender(<SttPane />)
        await waitFor(() => expect(mockAppStore.setSttTestStatus).toHaveBeenLastCalledWith('idle'))
        expect(
          screen.queryByText('Test succeeded; found 1 supported models'),
        ).not.toBeInTheDocument()
        expect(screen.queryByRole('listbox')).not.toBeInTheDocument()
      },
    )

    it('treats an empty list as a failed connection test', async () => {
      mockAppStore.config.stt_provider = 'groq-whisper'
      mockAppStore.config.stt_api_key = 'fake-key'
      vi.mocked(tauri.fetchSttModels).mockResolvedValue([])
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(await screen.findByText('Connection failed')).toBeInTheDocument()
      expect(mockAppStore.setSttTestStatus).toHaveBeenLastCalledWith('error')
      expect(tauri.probeSttModel).not.toHaveBeenCalled()
    })

    it('counts only supported Alibaba models in the search success', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: 'qwen3-asr-flash-realtime', supported: true, provider: 'aliyun-qwen3-asr' },
        {
          id: 'paraformer-realtime-v2',
          supported: false,
          provider: 'aliyun-qwen-audio',
          reason: 'beijing_only',
        },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(10)
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(
        await screen.findByText('Test succeeded; found 1 supported models'),
      ).toBeInTheDocument()
    })

    it('probes four at a time, reports results and selects the exact model', async () => {
      mockAppStore.config.stt_provider = 'groq-whisper'
      mockAppStore.config.stt_api_key = 'test-key'
      vi.mocked(tauri.fetchSttModels).mockResolvedValue([
        'One/asr',
        'Two/asr',
        'Three/asr',
        'Four/asr',
        'Five/asr',
      ])
      const pending: Array<(value: number) => void> = []
      vi.mocked(tauri.probeSttModel).mockImplementation(
        () => new Promise((resolve) => pending.push(resolve)),
      )
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() => expect(tauri.probeSttModel).toHaveBeenCalledTimes(4))
      expect(screen.getByText('Five/asr')).toBeInTheDocument()
      pending[0](17)
      await waitFor(() => expect(tauri.probeSttModel).toHaveBeenCalledTimes(5))
      expect(screen.getByText('17 ms')).toBeInTheDocument()
      fireEvent.click(screen.getByText('One/asr'))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_models: { 'groq-whisper': 'One/asr' },
      })
      pending.slice(1).forEach((resolve) => resolve(20))
      await waitFor(() =>
        expect(screen.getByText(/settings.sttModelProbeSummary/)).toBeInTheDocument(),
      )
    })

    it('discards a list returned after the key changes', async () => {
      mockAppStore.config.stt_provider = 'openai-whisper'
      mockAppStore.config.stt_api_key = 'test-key'
      let finish!: (models: string[]) => void
      vi.mocked(tauri.fetchSttModels).mockImplementation(
        () =>
          new Promise((resolve) => {
            finish = resolve
          }),
      )
      const { container } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      fireEvent.change(container.querySelector('input[type="password"]')!, {
        target: { value: 'new-test-key' },
      })
      finish(['whisper-old'])
      await waitFor(() => expect(screen.queryByText('whisper-old')).not.toBeInTheDocument())
      expect(vi.mocked(tauri.probeSttModel).mock.calls.length).toBe(0)
    })

    it('stops scheduling queued probes when the key changes', async () => {
      mockAppStore.config.stt_provider = 'openai-whisper'
      mockAppStore.config.stt_api_key = 'test-key'
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['a', 'b', 'c', 'd', 'e'])
      const pending: Array<(value: number) => void> = []
      vi.mocked(tauri.probeSttModel).mockImplementation(
        () => new Promise((resolve) => pending.push(resolve)),
      )
      const { container } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() => expect(tauri.probeSttModel).toHaveBeenCalledTimes(4))
      fireEvent.change(container.querySelector('input[type="password"]')!, {
        target: { value: 'new-test-key' },
      })
      pending.forEach((resolve) => resolve(20))
      await waitFor(() => expect(screen.queryByRole('listbox')).not.toBeInTheDocument())
      expect(tauri.probeSttModel).toHaveBeenCalledTimes(4)
    })

    it('requires a workspace before mainland Alibaba search', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      const { container } = render(<SttPane />)
      const keyArea =
        container.querySelector('input[type="password"]')!.parentElement!.parentElement!
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(
        await within(keyArea).findByText('settings.aliyunSearchWorkspaceRequired'),
      ).toBeInTheDocument()
      expect(mockAppStore.setSttTestStatus).toHaveBeenCalledWith('error')
      expect(tauri.fetchAliyunSttModels).not.toHaveBeenCalled()
    })

    it('tests Alibaba results and selects the exact model and family', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const model = 'qwen-audio-3.1-asr-flash-streaming-20260102'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: model, supported: true, provider: 'aliyun-qwen-audio' },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(35)
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() =>
        expect(tauri.probeSttModel).toHaveBeenCalledWith(
          'fake-key',
          'aliyun-qwen3-asr',
          model,
          undefined,
          'china-mainland',
          'ws-test',
        ),
      )
      await screen.findByText('35 ms')
      fireEvent.click(screen.getByText(model))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': model },
      })
    })

    it('shows Alibaba search status and keeps the selected model and defaults without duplicates', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const selected = 'qwen3-asr-flash-realtime-20260101'
      const failed = 'qwen-audio-3.1-asr-flash-streaming'
      mockAppStore.config.stt_models = { 'aliyun-qwen3-asr': selected }
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: 'qwen3-asr-flash-realtime', supported: true, provider: 'aliyun-qwen3-asr' },
        { id: failed, supported: true, provider: 'aliyun-qwen-audio' },
      ])
      let finish!: (value: number) => void
      vi.mocked(tauri.probeSttModel).mockImplementation((_key, _provider, model) =>
        model === failed
          ? Promise.reject('HTTP 403')
          : new Promise((resolve) => {
              finish = resolve
            }),
      )
      const { container } = render(<SttPane />)
      const search = screen.getByRole('button', { name: 'settings.searchModels' })
      expect(search).toHaveTextContent('settings.searchModels')
      expect(search).toHaveAttribute('title', 'settings.searchModels')
      fireEvent.click(search)
      const list = await screen.findByRole('listbox')
      await waitFor(() => expect(within(list).getByTitle('HTTP 403')).toBeInTheDocument())
      expect(within(list).getByText(selected)).toBeInTheDocument()
      expect(screen.getByLabelText('Model')).toHaveValue(selected)
      expect(within(list).getAllByText('qwen3-asr-flash-realtime')).toHaveLength(1)
      expect(within(list).getByText('qwen-audio-3.0-asr-flash-streaming')).toBeInTheDocument()
      expect(container.querySelector('[role="listbox"] .animate-spin')).toBeInTheDocument()
      expect(screen.getByText('settings.modelProbeProgress')).toBeInTheDocument()
      finish(42)
      await screen.findByText('42 ms')
      expect(screen.getByText(/settings.sttModelProbeSummary/)).toBeInTheDocument()
    })

    it.each(['openai-whisper', 'groq-whisper', 'siliconflow', 'custom-whisper'])(
      'labels the search button for %s',
      (provider) => {
        mockAppStore.config.stt_provider = provider
        render(<SttPane />)
        expect(screen.getByRole('button', { name: 'settings.searchModels' })).toHaveTextContent(
          'settings.searchModels',
        )
      },
    )

    it('lists unsupported Alibaba models disabled without probing or selecting them', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const supported = 'qwen3-asr-flash-realtime-20260101'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: supported, supported: true, provider: 'aliyun-qwen3-asr' },
        { id: 'fun-asr', supported: false, provider: null },
        { id: 'paraformer', supported: false, provider: null },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(19)
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await screen.findByText('19 ms')
      const list = screen.getByRole('listbox')
      const rows = within(list).getAllByRole('option')
      expect(rows.map((row) => row.textContent)).toEqual([
        'qwen3-asr-flash-realtime',
        'fun-asr-realtime',
        'qwen-audio-3.0-asr-flash-streaming',
        `${supported}19 ms`,
        'fun-asrsettings.aliyunUnsupportedModel',
        'paraformersettings.aliyunUnsupportedModel',
      ])
      const unavailable = within(list).getByRole('button', { name: /^fun-asr(?!-)/ })
      expect(unavailable).toBeDisabled()
      expect(unavailable).toHaveAttribute('aria-disabled', 'true')
      expect(unavailable).toHaveAttribute('title', 'settings.aliyunUnsupportedModelHint')
      expect(unavailable.closest('[role="option"]')).toHaveAttribute('aria-disabled', 'true')
      fireEvent.click(unavailable)
      fireEvent.keyDown(unavailable, { key: 'Enter' })
      fireEvent.keyDown(unavailable, { key: ' ' })
      expect(mockAppStore.updateConfig).not.toHaveBeenCalled()
      expect(tauri.probeSttModel).toHaveBeenCalledTimes(1)
      expect(tauri.probeSttModel).toHaveBeenCalledWith(
        'fake-key',
        'aliyun-qwen3-asr',
        supported,
        undefined,
        'china-mainland',
        'ws-test',
      )
      expect(screen.getByText(/Unsupported: 2/)).toHaveTextContent(
        'settings.sttModelProbeSummary 1/1',
      )
      fireEvent.click(within(list).getByText(supported))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen3-asr',
        stt_models: { 'aliyun-qwen3-asr': supported },
      })
    })

    it('selects Fun-ASR realtime and preserves it after reopening while 8k and Paraformer remain disabled', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const model = 'fun-asr-realtime-2026-02-28'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: model, supported: true, provider: 'aliyun-qwen-audio' },
        { id: 'fun-asr-flash-8k-realtime', supported: false, provider: null },
        { id: 'paraformer-realtime-v2', supported: false, provider: null },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(21)
      const { unmount } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await screen.findByText('21 ms')
      const list = screen.getByRole('listbox')
      expect(within(list).getByRole('button', { name: /fun-asr-flash-8k-realtime/ })).toBeDisabled()
      expect(within(list).getByRole('button', { name: /paraformer-realtime-v2/ })).toBeDisabled()
      expect(tauri.probeSttModel).toHaveBeenCalledTimes(1)
      expect(tauri.probeSttModel).toHaveBeenCalledWith(
        'fake-key',
        'aliyun-qwen3-asr',
        model,
        undefined,
        'china-mainland',
        'ws-test',
      )
      fireEvent.click(within(list).getByText(model))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': model },
      })
      unmount()
      mockAppStore.config.stt_provider = 'aliyun-qwen-audio'
      mockAppStore.config.stt_models = { 'aliyun-qwen-audio': model }
      render(<SttPane />)
      expect(screen.getByLabelText('Model')).toHaveValue(model)
      fireEvent.click(screen.getByLabelText('Model'))
      fireEvent.click(within(screen.getByRole('listbox')).getByText(model))
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': model },
      })
    })

    it('requires a workspace for a Fun-ASR realtime probe', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_qwen_region = 'international'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: 'fun-asr-realtime', supported: true, provider: 'aliyun-qwen-audio' },
      ])
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      expect(await screen.findByTitle('settings.aliyunSearchWorkspaceRequired')).toBeInTheDocument()
      expect(tauri.probeSttModel).not.toHaveBeenCalled()
    })

    it('selects Beijing Paraformer and preserves the stored model after reopening', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const model = 'paraformer-realtime-v2'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: model, supported: true, provider: 'aliyun-qwen-audio', reason: null },
      ])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(25)
      const { unmount } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await screen.findByText('25 ms')
      expect(tauri.probeSttModel).toHaveBeenCalledWith(
        'fake-key',
        'aliyun-qwen3-asr',
        model,
        undefined,
        'china-mainland',
        'ws-test',
      )
      fireEvent.click(screen.getByText(model))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': model },
      })
      unmount()
      mockAppStore.config.stt_provider = 'aliyun-qwen-audio'
      mockAppStore.config.stt_models = { 'aliyun-qwen-audio': model }
      render(<SttPane />)
      expect(screen.getByLabelText('Model')).toHaveValue(model)
      fireEvent.click(screen.getByLabelText('Model'))
      fireEvent.click(within(screen.getByRole('listbox')).getByText(model))
      expect(mockAppStore.updateConfig).toHaveBeenLastCalledWith({
        stt_provider: 'aliyun-qwen-audio',
        stt_models: { 'aliyun-qwen-audio': model },
      })
    })

    it('marks international Paraformer as Beijing-only and does not probe or select it', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_qwen_region = 'international'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      const model = 'paraformer-realtime-v2'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: model, supported: false, provider: 'aliyun-qwen-audio', reason: 'beijing_only' },
      ])
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      const list = await screen.findByRole('listbox')
      const button = within(list).getByRole('button', { name: /paraformer-realtime-v2/ })
      expect(button).toBeDisabled()
      expect(button).toHaveTextContent('settings.aliyunBeijingOnly')
      expect(button).toHaveAttribute('title', 'settings.aliyunBeijingOnlyHint')
      fireEvent.click(button)
      expect(mockAppStore.updateConfig).not.toHaveBeenCalled()
      expect(tauri.probeSttModel).not.toHaveBeenCalled()
      expect(screen.getByText(/Unsupported: 1/)).toBeInTheDocument()
    })

    it('shows unsupported-only results and a zero-tested summary', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-test'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue([
        { id: 'fun-asr', supported: false, provider: null },
      ])
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      const list = await screen.findByRole('listbox')
      expect(within(list).getByRole('button', { name: /^fun-asr(?!-)/ })).toBeDisabled()
      expect(within(list).getByText('qwen3-asr-flash-realtime')).toBeInTheDocument()
      expect(within(list).getByText('qwen-audio-3.0-asr-flash-streaming')).toBeInTheDocument()
      expect(screen.getByText(/Unsupported: 1/)).toHaveTextContent(
        'settings.sttModelProbeSummary 0/0',
      )
      expect(tauri.probeSttModel).not.toHaveBeenCalled()
    })

    it('cancels queued Alibaba probes when workspace changes', async () => {
      mockAppStore.config.stt_provider = 'aliyun-qwen3-asr'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-one'
      vi.mocked(tauri.fetchAliyunSttModels).mockResolvedValue(
        ['a', 'b', 'c', 'd', 'e'].map((id) => ({
          id,
          supported: true,
          provider: 'aliyun-qwen3-asr' as const,
        })),
      )
      const pending: Array<(value: number) => void> = []
      vi.mocked(tauri.probeSttModel).mockImplementation(
        () => new Promise((resolve) => pending.push(resolve)),
      )
      const { rerender } = render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() => expect(tauri.probeSttModel).toHaveBeenCalledTimes(4))
      mockAppStore.config.stt_aliyun_workspace_id = 'ws-two'
      rerender(<SttPane />)
      pending.forEach((resolve) => resolve(20))
      await waitFor(() => expect(screen.queryByRole('listbox')).not.toBeInTheDocument())
      expect(tauri.probeSttModel).toHaveBeenCalledTimes(4)
    })

    it('searches Whisper models without a separate connection test', async () => {
      mockAppStore.config.stt_provider = 'groq-whisper'
      mockAppStore.config.stt_api_key = 'fake-key'
      mockAppStore.config.stt_models = { 'groq-whisper': 'whisper-new' }
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['whisper-new'])
      vi.mocked(tauri.probeSttModel).mockResolvedValue(10)
      render(<SttPane />)
      expect(screen.queryByRole('button', { name: 'Test' })).not.toBeInTheDocument()
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() =>
        expect(tauri.probeSttModel).toHaveBeenCalledWith(
          'fake-key',
          'groq-whisper',
          'whisper-new',
          undefined,
        ),
      )
      expect(tauri.benchSttConnection).not.toHaveBeenCalled()
    })

    it('shows failed status and selects custom models', async () => {
      mockAppStore.config.stt_provider = 'custom-whisper'
      vi.mocked(tauri.fetchSttModels).mockResolvedValue(['Vendor/ASR'])
      vi.mocked(tauri.probeSttModel).mockRejectedValue('HTTP 403')
      render(<SttPane />)
      fireEvent.click(screen.getByRole('button', { name: 'settings.searchModels' }))
      await waitFor(() => expect(screen.getByTitle('HTTP 403')).toBeInTheDocument())
      fireEvent.click(screen.getByText('Vendor/ASR'))
      expect(mockAppStore.updateConfig).toHaveBeenCalledWith({ stt_custom_model: 'Vendor/ASR' })
    })

    it('hides search for providers without supported model selection', () => {
      render(<SttPane />)
      expect(
        screen.queryByRole('button', { name: 'settings.searchModels' }),
      ).not.toBeInTheDocument()
    })
  })
})
