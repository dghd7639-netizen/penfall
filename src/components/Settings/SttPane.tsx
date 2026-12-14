import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { isMacPlatform, useAppStore, type AppConfig } from '../../stores/appStore'
import { hasManagedCloudAccess, useAuthStore } from '../../stores/authStore'
import { useEngineConfig } from './shared/EngineConfigContext'
import {
  STT_PROVIDERS,
  LANGUAGES,
  APPLE_SPEECH_PROVIDER,
  LOCAL_SENSEVOICE_PROVIDER,
  CUSTOM_WHISPER_PROVIDER,
  CUSTOM_STT_DEFAULTS,
  CUSTOM_STT_PRESETS,
  VOLCENGINE_STT_RESOURCES,
} from '../../lib/constants'
import {
  benchSttConnection,
  getConfig,
  updateConfig as persistConfig,
  fetchSttModels,
  fetchAliyunSttModels,
  type AliyunSttModel,
  probeSttModel,
  getSttRecordingCapability,
  getSttProviderDiagnostics,
  readCredential,
  setCredential,
  type ResolvedSttRecordingLimit,
  type SttProviderDiagnostics,
} from '../../lib/tauri'
import { useLocalModel } from '../../hooks/useLocalModel'
import { LOCAL_MODEL_FIRERED, LOCAL_MODEL_QWEN3, resolveLocalModel } from '../../lib/local-models'
import { LocalModelCard } from './LocalModelCard'
import { FormField } from './shared/FormField'
import { SelectMenu } from './shared/SelectMenu'
import { SettingRow } from './shared/SettingPrimitives'
import { CheckCircle2, XCircle, Loader2, Crown, RefreshCw, ChevronDown } from 'lucide-react'

type ModelProbe =
  | { status: 'queued' | 'testing' }
  | { status: 'ok'; ms: number }
  | { status: 'error'; message: string }

const SEARCHABLE_STT_PROVIDERS = ['openai-whisper', 'groq-whisper', 'siliconflow', 'custom-whisper']
const DEFAULT_STT_MODELS: Record<string, string> = {
  'openai-whisper': 'whisper-1',
  'groq-whisper': 'whisper-large-v3-turbo',
  siliconflow: 'FunAudioLLM/SenseVoiceSmall',
  'aliyun-qwen3-asr': 'qwen3-asr-flash-realtime',
  'aliyun-qwen-audio': 'qwen-audio-3.0-asr-flash-streaming',
}
/** Alibaba Cloud models listed without searching, and the client each one runs on. */
const ALIYUN_BUILTIN_MODELS: Record<string, 'aliyun-qwen3-asr' | 'aliyun-qwen-audio'> = {
  'qwen3-asr-flash-realtime': 'aliyun-qwen3-asr',
  'fun-asr-realtime': 'aliyun-qwen-audio',
  'qwen-audio-3.0-asr-flash-streaming': 'aliyun-qwen-audio',
}

const RECORDING_LIMIT_PRESETS = [30, 60, 120, 300, 600, 1800, 3600]
const MIN_CUSTOM_RECORDING_SECONDS = 30

function formatRecordingDuration(
  seconds: number,
  t: (key: string, values?: Record<string, number>) => string,
) {
  if (seconds === 60) return t('recordingLimits.durationMinute', { count: 1 })
  if (seconds > 0 && seconds % 60 === 0) {
    return t('recordingLimits.durationMinutes', { count: seconds / 60 })
  }
  return t('recordingLimits.durationSeconds', { count: seconds })
}

export function SttPane({
  section = 'all',
  onPreferenceCommit,
}: {
  section?: 'all' | 'engine' | 'preferences'
  onPreferenceCommit?: (patch: Partial<AppConfig>) => void
} = {}) {
  const { config, updateConfig } = useEngineConfig()
  const commitPreference = (patch: Partial<AppConfig>) => {
    if (onPreferenceCommit) {
      onPreferenceCommit(patch)
    } else {
      updateConfig(patch)
    }
  }
  const showEngine = section === 'all' || section === 'engine'
  const showPreferences = section === 'all' || section === 'preferences'
  const sttTestStatus = useAppStore((s) => s.sttTestStatus)
  const setSttTestStatus = useAppStore((s) => s.setSttTestStatus)
  const sttLatencyMs = useAppStore((s) => s.sttLatencyMs)
  const setSttLatencyMs = useAppStore((s) => s.setSttLatencyMs)
  const platformCapabilities = useAppStore((s) => s.platformCapabilities)
  const { user } = useAuthStore()
  const hasCloudAccess = useAuthStore(hasManagedCloudAccess)
  const { t } = useTranslation()
  const [testErrorMessage, setTestErrorMessage] = useState<string | null>(null)
  const [credentialErrorMessage, setCredentialErrorMessage] = useState<string | null>(null)
  const [recordingLimit, setRecordingLimit] = useState<ResolvedSttRecordingLimit | null>(null)
  const [customDurationEntryRequested, setCustomDurationEntryRequested] = useState(false)

  const [models, setModels] = useState<string[]>([])
  const [aliyunModels, setAliyunModels] = useState<AliyunSttModel[]>([])
  const [modelProbes, setModelProbes] = useState<Record<string, ModelProbe>>({})
  const [modelMenuOpen, setModelMenuOpen] = useState(false)
  const [fetchingModels, setFetchingModels] = useState(false)
  const [probingModels, setProbingModels] = useState(false)
  const [searchedModelCount, setSearchedModelCount] = useState<number | null>(null)
  const modelRunRef = useRef(0)
  const previousSearchableRef = useRef(false)

  const isCloud = config.stt_provider === 'cloud'
  const isAppleSpeech = config.stt_provider === APPLE_SPEECH_PROVIDER
  const isLocal = config.stt_provider === LOCAL_SENSEVOICE_PROVIDER
  const qwen3Model = useLocalModel(LOCAL_MODEL_QWEN3)
  const fireRedModel = useLocalModel(LOCAL_MODEL_FIRERED)
  // Which local model dictation uses; a missing name means Qwen3, as before FireRed existed.
  const selectedLocalModel = resolveLocalModel(config.stt_models?.[LOCAL_SENSEVOICE_PROVIDER])
  const localModel = selectedLocalModel === LOCAL_MODEL_FIRERED ? fireRedModel : qwen3Model
  const selectLocalModel = (model: string) =>
    updateConfig({ stt_models: { ...config.stt_models, [LOCAL_SENSEVOICE_PROVIDER]: model } })
  const beforeLocalDownload = async () => {
    const mirror = config.stt_local_model_mirror
    if (mirror && !mirror.startsWith('https://'))
      throw new Error('Local model mirror must be an HTTPS base URL')
    try {
      const saved = await getConfig()
      if (saved.stt_local_model_mirror !== mirror) {
        await persistConfig({ ...saved, stt_local_model_mirror: mirror })
        const snapshot = useAppStore.getState().savedConfig
        if (snapshot)
          useAppStore.getState().setSavedConfig({ ...snapshot, stt_local_model_mirror: mirror })
      }
    } catch {
      throw new Error('Local model configuration could not be saved')
    }
  }
  const mirrorInvalid = Boolean(
    config.stt_local_model_mirror && !config.stt_local_model_mirror.startsWith('https://'),
  )
  const isCustomWhisper = config.stt_provider === CUSTOM_WHISPER_PROVIDER
  const isVolcengineDoubao = config.stt_provider === 'volcengine-doubao'
  const isAliyunQwen3 = config.stt_provider === 'aliyun-qwen3-asr'
  const isAliyunQwenAudio = config.stt_provider === 'aliyun-qwen-audio'
  const isAliyun = isAliyunQwen3 || isAliyunQwenAudio
  const credentialProvider = isCustomWhisper ? CUSTOM_WHISPER_PROVIDER : config.stt_provider
  const legacyApiKey = isCustomWhisper ? config.stt_custom_api_key : config.stt_api_key
  const volcengineResourceId =
    config.stt_volcengine_resource_id || VOLCENGINE_STT_RESOURCES[0].value
  const credentialSaveRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const [apiKeyDraft, setApiKeyDraft] = useState(legacyApiKey)
  const [sttDiagnostics, setSttDiagnostics] = useState<SttProviderDiagnostics | null>(null)
  const supportsAppleSpeech = platformCapabilities
    ? platformCapabilities.os === 'macos'
    : isMacPlatform()
  const visibleSttProviders = STT_PROVIDERS.filter(
    (provider) =>
      ![APPLE_SPEECH_PROVIDER, LOCAL_SENSEVOICE_PROVIDER].includes(
        provider.value as typeof APPLE_SPEECH_PROVIDER | typeof LOCAL_SENSEVOICE_PROVIDER,
      ) || supportsAppleSpeech,
  )
  const appleSpeechReady = sttDiagnostics?.ready === true
  const appleSpeechUnavailable = sttDiagnostics?.ready === false
  const canTest = isLocal
    ? localModel.state?.state === 'ready'
    : isAppleSpeech
      ? appleSpeechReady
      : isCustomWhisper
        ? Boolean(config.stt_custom_base_url.trim() && config.stt_custom_model.trim())
        : Boolean(apiKeyDraft)
  const searchable = isAliyun || SEARCHABLE_STT_PROVIDERS.includes(config.stt_provider)
  const selectedModel = isCustomWhisper
    ? config.stt_custom_model
    : (config.stt_models?.[config.stt_provider] ?? DEFAULT_STT_MODELS[config.stt_provider] ?? '')
  const displayedModels = isAliyun
    ? [
        ...new Set([
          ...Object.keys(ALIYUN_BUILTIN_MODELS),
          ...[
            ...models,
            ...(aliyunModels.some((model) => model.id === selectedModel && !model.supported)
              ? []
              : [selectedModel]),
          ].sort(),
          ...aliyunModels.filter((model) => !model.supported).map((model) => model.id),
        ]),
      ]
    : models
  const unsupportedCount = aliyunModels.filter((model) => !model.supported).length
  const modelProbeResults = Object.values(modelProbes)
  const modelProbeDone = modelProbeResults.filter(
    (p) => p.status === 'ok' || p.status === 'error',
  ).length
  const modelProbeOk = modelProbeResults.filter((p) => p.status === 'ok').length

  useEffect(() => {
    modelRunRef.current += 1
    setModels([])
    setAliyunModels([])
    setModelProbes({})
    setModelMenuOpen(false)
    setFetchingModels(false)
    setProbingModels(false)
    setSearchedModelCount(null)
    setTestErrorMessage(null)
    if (searchable || previousSearchableRef.current) {
      setSttTestStatus('idle')
      setSttLatencyMs(null)
    }
    previousSearchableRef.current = searchable
    return () => {
      modelRunRef.current += 1
    }
  }, [
    config.stt_provider,
    config.stt_custom_base_url,
    config.stt_aliyun_qwen_region,
    config.stt_aliyun_workspace_id,
    config.stt_volcengine_resource_id,
    apiKeyDraft,
    searchable,
    setSttLatencyMs,
    setSttTestStatus,
  ])

  const handleSearchModels = async () => {
    const run = ++modelRunRef.current
    const isCurrent = () => modelRunRef.current === run
    const provider = config.stt_provider
    const baseUrl = isCustomWhisper ? config.stt_custom_base_url : undefined
    setModels([])
    setAliyunModels([])
    setModelProbes({})
    setSearchedModelCount(null)
    setTestErrorMessage(null)
    setSttLatencyMs(null)
    setSttTestStatus('testing')
    setFetchingModels(true)
    let listAccepted = false
    try {
      if (
        isAliyun &&
        config.stt_aliyun_qwen_region === 'china-mainland' &&
        !config.stt_aliyun_workspace_id.trim()
      ) {
        throw new Error(t('settings.aliyunSearchWorkspaceRequired'))
      }
      const response = isAliyun
        ? await fetchAliyunSttModels(
            apiKeyDraft,
            provider,
            baseUrl,
            config.stt_aliyun_qwen_region,
            config.stt_aliyun_workspace_id,
          )
        : await fetchSttModels(apiKeyDraft, provider, baseUrl)
      if (!isCurrent()) return
      if (response.length === 0) throw new Error(t('settings.connectionFailed'))
      const list = isAliyun
        ? (response as AliyunSttModel[])
            .filter((model) => model.supported && model.provider)
            .map((model) => model.id)
        : (response as string[])
      listAccepted = true
      setSearchedModelCount(list.length)
      setSttTestStatus('success')
      if (isAliyun) setAliyunModels(response as AliyunSttModel[])
      setModels(list)
      setModelMenuOpen(true)
      setFetchingModels(false)
      setModelProbes(
        Object.fromEntries(list.map((model) => [model, { status: 'queued' } as ModelProbe])),
      )
      setProbingModels(list.length > 0)
      let next = 0
      const worker = async () => {
        while (isCurrent() && next < list.length) {
          const model = list[next++]
          setModelProbes((prev) => ({ ...prev, [model]: { status: 'testing' } }))
          let result: ModelProbe
          try {
            result = {
              status: 'ok',
              ms: isAliyun
                ? (response as AliyunSttModel[]).find((item) => item.id === model)?.provider ===
                    'aliyun-qwen-audio' && !config.stt_aliyun_workspace_id.trim()
                  ? await Promise.reject(t('settings.aliyunSearchWorkspaceRequired'))
                  : await probeSttModel(
                      apiKeyDraft,
                      provider,
                      model,
                      baseUrl,
                      config.stt_aliyun_qwen_region,
                      config.stt_aliyun_workspace_id,
                    )
                : await probeSttModel(apiKeyDraft, provider, model, baseUrl),
            }
          } catch (error) {
            result = {
              status: 'error',
              message: error instanceof Error ? error.message : String(error ?? ''),
            }
          }
          if (!isCurrent()) return
          setModelProbes((prev) => ({ ...prev, [model]: result }))
        }
      }
      await Promise.all(Array.from({ length: Math.min(4, list.length) }, worker))
      if (isCurrent()) setProbingModels(false)
    } catch (error) {
      if (isCurrent() && !listAccepted) {
        setTestErrorMessage(
          error instanceof Error ? error.message : typeof error === 'string' ? error : null,
        )
        setSttTestStatus('error')
      }
    } finally {
      if (isCurrent()) setFetchingModels(false)
    }
  }

  const selectModel = (model: string) => {
    if (isCustomWhisper) updateConfig({ stt_custom_model: model })
    else if (isAliyun) {
      const entry = aliyunModels.find((item) => item.id === model)
      if (entry && (!entry.supported || !entry.provider)) return
      const provider = entry?.provider ?? ALIYUN_BUILTIN_MODELS[model] ?? config.stt_provider
      updateConfig({
        stt_provider: provider,
        stt_models: { ...config.stt_models, [provider]: model },
      })
      setCredentialErrorMessage(null)
    } else updateConfig({ stt_models: { ...config.stt_models, [config.stt_provider]: model } })
  }

  const modelField = searchable && (
    <FormField label={t(isAliyun ? 'settings.aliyunModel' : 'settings.customSttModel')}>
      <div className="flex gap-2">
        <input
          aria-label={t(isAliyun ? 'settings.aliyunModel' : 'settings.customSttModel')}
          value={selectedModel}
          readOnly={isAliyun}
          role={isAliyun ? 'combobox' : undefined}
          aria-expanded={isAliyun ? modelMenuOpen : undefined}
          aria-controls={isAliyun ? 'stt-model-list' : undefined}
          onClick={isAliyun ? () => setModelMenuOpen((open) => !open) : undefined}
          onKeyDown={
            isAliyun
              ? (event) => {
                  if (event.key === 'Enter' || event.key === ' ' || event.key === 'ArrowDown') {
                    event.preventDefault()
                    setModelMenuOpen(true)
                  } else if (event.key === 'Escape') {
                    setModelMenuOpen(false)
                  }
                }
              : undefined
          }
          onChange={(e) => selectModel(e.target.value)}
          placeholder={t('settings.customSttModelPlaceholder')}
          className="min-w-0 flex-1 px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
        />
        {displayedModels.length > 0 && (
          <button
            type="button"
            aria-label={t('settings.modelsAvailable', { count: displayedModels.length })}
            aria-expanded={modelMenuOpen}
            onClick={() => setModelMenuOpen(!modelMenuOpen)}
            className="px-2.5 bg-bg-primary border border-border rounded-[8px] text-text-secondary cursor-pointer hover:border-[var(--color-border-strong)] hover:text-text-primary transition-colors"
          >
            <ChevronDown size={14} />
          </button>
        )}
        <button
          type="button"
          aria-label={t('settings.searchModels')}
          title={t('settings.searchModels')}
          onClick={() => void handleSearchModels()}
          disabled={
            fetchingModels ||
            probingModels ||
            (isCustomWhisper ? !config.stt_custom_base_url.trim() : !apiKeyDraft.trim())
          }
          className="px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[12.5px] text-text-secondary cursor-pointer hover:border-[var(--color-border-strong)] hover:text-text-primary disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-1.5 whitespace-nowrap"
        >
          {fetchingModels || probingModels ? (
            <Loader2 size={14} className="animate-spin" />
          ) : (
            <RefreshCw size={14} />
          )}
          {t('settings.searchModels')}
        </button>
      </div>
      {modelMenuOpen && displayedModels.length > 0 && (
        <ul
          id="stt-model-list"
          role="listbox"
          className="mt-2 max-h-60 overflow-y-auto rounded-[10px] bg-[var(--color-popover)] p-1 shadow-[var(--shadow-popover)]"
        >
          {displayedModels.map((model) => {
            const probe = modelProbes[model]
            const entry = isAliyun ? aliyunModels.find((item) => item.id === model) : undefined
            const unsupported = Boolean(entry && (!entry.supported || !entry.provider))
            const beijingOnly = entry?.reason === 'beijing_only'
            const unsupportedHint = t(
              beijingOnly
                ? 'settings.aliyunBeijingOnlyHint'
                : 'settings.aliyunUnsupportedModelHint',
            )
            return (
              <li
                key={model}
                role="option"
                aria-selected={selectedModel === model}
                aria-disabled={unsupported || undefined}
                title={unsupported ? unsupportedHint : undefined}
              >
                <button
                  type="button"
                  disabled={unsupported}
                  aria-disabled={unsupported || undefined}
                  title={unsupported ? unsupportedHint : undefined}
                  onClick={() => {
                    selectModel(model)
                    setModelMenuOpen(false)
                  }}
                  className="flex w-full items-center justify-between gap-3 text-left px-3 py-1.5 text-[13px] text-text-secondary hover:bg-bg-tertiary disabled:opacity-40 disabled:cursor-not-allowed"
                >
                  <span className="min-w-0 truncate">{model}</span>
                  {unsupported && (
                    <span className="flex-shrink-0 text-[11px]">
                      {t(
                        beijingOnly
                          ? 'settings.aliyunBeijingOnly'
                          : 'settings.aliyunUnsupportedModel',
                      )}
                    </span>
                  )}
                  {probe?.status === 'testing' && <Loader2 size={12} className="animate-spin" />}
                  {probe?.status === 'ok' && (
                    <span className="flex items-center gap-1 text-[11px] text-success">
                      <CheckCircle2 size={12} />
                      {probe.ms} ms
                    </span>
                  )}
                  {probe?.status === 'error' && (
                    <span
                      title={probe.message}
                      className="flex items-center gap-1 text-[11px] text-error"
                    >
                      <XCircle size={12} />
                      {t('settings.modelProbeFailed')}
                    </span>
                  )}
                </button>
              </li>
            )
          })}
        </ul>
      )}
      {(modelProbeResults.length > 0 || unsupportedCount > 0) && (
        <p className="mt-1.5 text-[11px] text-text-tertiary">
          {probingModels
            ? t('settings.modelProbeProgress', {
                done: modelProbeDone,
                total: modelProbeResults.length,
              })
            : t('settings.sttModelProbeSummary', {
                ok: modelProbeOk,
                total: modelProbeResults.length,
              })}
          {unsupportedCount > 0 &&
            ` · ${t('settings.aliyunUnsupportedCount', { count: unsupportedCount })}`}
        </p>
      )}
      <p className="mt-1.5 text-[11px] text-text-tertiary">
        {t(isAliyun ? 'settings.aliyunSearchModelsHint' : 'settings.sttSearchModelsHint')}
      </p>
    </FormField>
  )

  const goUpgrade = () => {
    window.location.hash = '#/upgrade'
  }

  useEffect(() => {
    if (!showEngine) return
    if (isCloud || isAppleSpeech || isLocal) {
      setApiKeyDraft('')
      setCredentialErrorMessage(null)
      return
    }

    let cancelled = false
    setApiKeyDraft(legacyApiKey)
    setCredentialErrorMessage(null)
    readCredential('stt', credentialProvider)
      .then((secret) => {
        if (!cancelled) setApiKeyDraft(legacyApiKey || secret || '')
      })
      .catch((error) => console.error('[credentials] failed to read STT credential', error))

    return () => {
      cancelled = true
    }
  }, [credentialProvider, isAppleSpeech, isCloud, isLocal, legacyApiKey, showEngine])

  useEffect(() => {
    if (!showEngine || (!isCustomWhisper && !isAppleSpeech)) {
      setSttDiagnostics(null)
      return
    }

    let cancelled = false
    getSttProviderDiagnostics(
      isAppleSpeech ? '' : apiKeyDraft,
      config.stt_provider,
      isCustomWhisper ? config.stt_custom_base_url : undefined,
      isCustomWhisper ? config.stt_custom_model : undefined,
    )
      .then((diagnostics) => {
        if (!cancelled) setSttDiagnostics(diagnostics)
      })
      .catch((error) => {
        console.error('[stt] failed to read provider diagnostics', error)
        if (!cancelled) setSttDiagnostics(null)
      })

    return () => {
      cancelled = true
    }
  }, [
    apiKeyDraft,
    config.stt_custom_base_url,
    config.stt_custom_model,
    config.stt_provider,
    isAppleSpeech,
    isCustomWhisper,
    showEngine,
  ])

  useEffect(() => {
    if (!showPreferences) return
    let cancelled = false
    setRecordingLimit(null)
    getSttRecordingCapability(
      config.stt_provider,
      config.recording_limit_mode,
      config.custom_recording_limit_seconds,
    )
      .then((resolved) => {
        if (!cancelled) setRecordingLimit(resolved)
      })
      .catch((error) => {
        console.error('[stt] failed to resolve recording limit', error)
        if (!cancelled) setRecordingLimit(null)
      })

    return () => {
      cancelled = true
    }
  }, [
    config.custom_recording_limit_seconds,
    config.max_recording_seconds,
    config.recording_limit_mode,
    config.stt_provider,
    showPreferences,
  ])

  useEffect(() => {
    setCustomDurationEntryRequested(false)
  }, [config.stt_provider])

  useEffect(() => {
    if (config.recording_limit_mode === 'auto') {
      setCustomDurationEntryRequested(false)
    }
  }, [config.recording_limit_mode])

  const persistSttCredential = useCallback(
    (value: string, delayMs = 350) => {
      if (isCloud || isAppleSpeech) return
      if (credentialSaveRef.current) clearTimeout(credentialSaveRef.current)
      credentialSaveRef.current = setTimeout(() => {
        credentialSaveRef.current = null
        setCredential('stt', credentialProvider, value)
          .then(() => setCredentialErrorMessage(null))
          .catch((error) => {
            const message = error instanceof Error ? error.message : String(error)
            setCredentialErrorMessage(message)
            console.error('[credentials] failed to save STT credential', error)
          })
      }, delayMs)
    },
    [credentialProvider, isAppleSpeech, isCloud],
  )

  const handleTest = async () => {
    setSttTestStatus('testing')
    setSttLatencyMs(null)
    setTestErrorMessage(null)
    try {
      let ms: number
      if (isVolcengineDoubao) {
        ms = await benchSttConnection(
          apiKeyDraft,
          config.stt_provider,
          undefined,
          undefined,
          volcengineResourceId,
        )
      } else if (isLocal) {
        // For the local provider the model argument names which local model to test.
        ms = await benchSttConnection(
          apiKeyDraft,
          config.stt_provider,
          undefined,
          selectedLocalModel,
        )
      } else {
        ms = await benchSttConnection(apiKeyDraft, config.stt_provider)
      }
      console.log('[STT Test] Received latency:', ms, 'type:', typeof ms)
      setSttLatencyMs(ms)
      setSttTestStatus('success')
    } catch (err) {
      console.error('[STT Test] Error:', err)
      setTestErrorMessage(err instanceof Error ? err.message : typeof err === 'string' ? err : null)
      setSttTestStatus('error')
    }
  }

  const availableRecordingPresets = recordingLimit
    ? RECORDING_LIMIT_PRESETS.filter(
        (seconds) => seconds <= recordingLimit.capability.hardMaxSeconds,
      )
    : []
  const savedDurationIsPreset =
    recordingLimit !== null &&
    availableRecordingPresets.includes(config.custom_recording_limit_seconds)
  const canEnterCustomDuration =
    recordingLimit !== null &&
    recordingLimit.capability.hardMaxSeconds > MIN_CUSTOM_RECORDING_SECONDS
  const recordingDurationValue =
    config.recording_limit_mode === 'auto'
      ? 'auto'
      : customDurationEntryRequested && canEnterCustomDuration
        ? 'custom'
        : savedDurationIsPreset
          ? String(config.custom_recording_limit_seconds)
          : canEnterCustomDuration
            ? 'custom'
            : String(recordingLimit?.effectiveMaxSeconds ?? MIN_CUSTOM_RECORDING_SECONDS)
  const showCustomDurationEntry =
    canEnterCustomDuration &&
    (customDurationEntryRequested ||
      (config.recording_limit_mode === 'custom' && !savedDurationIsPreset))
  const isManagedCapability =
    recordingLimit?.capability.explanationKey === 'recordingLimits.reasons.managedCapability'
  const isManagedFallback =
    recordingLimit?.capability.explanationKey === 'recordingLimits.reasons.managedFallback'
  const isProviderFixedLimit =
    !canEnterCustomDuration &&
    recordingLimit?.capability.explanationKey === 'recordingLimits.reasons.providerDuration'
  const recordingLimitHelper = recordingLimit
    ? showCustomDurationEntry
      ? t(
          isManagedCapability
            ? 'recordingLimits.allowedCloudRange'
            : 'recordingLimits.allowedRangeWithReason',
          {
            min: formatRecordingDuration(MIN_CUSTOM_RECORDING_SECONDS, t),
            max: formatRecordingDuration(recordingLimit.capability.hardMaxSeconds, t),
            reason: t(recordingLimit.capability.explanationKey),
          },
        )
      : config.recording_limit_mode === 'custom'
        ? isProviderFixedLimit
          ? t('recordingLimits.providerFixedLimit', {
              max: formatRecordingDuration(recordingLimit.capability.hardMaxSeconds, t),
            })
          : isManagedCapability
            ? t('recordingLimits.currentSelectionWithCloudMax', {
                current: formatRecordingDuration(recordingLimit.effectiveMaxSeconds, t),
                max: formatRecordingDuration(recordingLimit.capability.hardMaxSeconds, t),
              })
            : isManagedFallback
              ? t(recordingLimit.capability.explanationKey)
              : t('recordingLimits.currentSelectionWithLimit', {
                  current: formatRecordingDuration(recordingLimit.effectiveMaxSeconds, t),
                  max: formatRecordingDuration(recordingLimit.capability.hardMaxSeconds, t),
                  reason: t(recordingLimit.capability.explanationKey),
                })
        : t(recordingLimit.capability.explanationKey)
    : null

  const handleRecordingDurationChange = (value: string) => {
    if (value === 'auto') {
      setCustomDurationEntryRequested(false)
      commitPreference({ recording_limit_mode: 'auto' })
      return
    }
    if (value === 'custom') {
      setCustomDurationEntryRequested(true)
      commitPreference({ recording_limit_mode: 'custom' })
      return
    }

    const seconds = Number(value)
    if (!Number.isFinite(seconds)) return
    setCustomDurationEntryRequested(false)
    commitPreference({
      recording_limit_mode: 'custom',
      custom_recording_limit_seconds: seconds,
    })
  }

  return (
    <div className="space-y-5">
      {showEngine && (
        <>
          <FormField label={t('settings.provider')}>
            <select
              // Both Alibaba Cloud models sit under the single "Alibaba Cloud" entry.
              value={isAliyunQwenAudio ? 'aliyun-qwen3-asr' : config.stt_provider}
              onChange={(e) => {
                const provider = e.target.value as typeof config.stt_provider
                updateConfig({
                  stt_provider: provider,
                  ...(provider === CUSTOM_WHISPER_PROVIDER
                    ? {
                        stt_custom_preset: config.stt_custom_preset || CUSTOM_STT_DEFAULTS.preset,
                        stt_custom_base_url:
                          config.stt_custom_base_url || CUSTOM_STT_DEFAULTS.baseUrl,
                        stt_custom_model: config.stt_custom_model || CUSTOM_STT_DEFAULTS.model,
                      }
                    : provider === 'volcengine-doubao' && !config.stt_volcengine_resource_id
                      ? {
                          stt_volcengine_resource_id: VOLCENGINE_STT_RESOURCES[0].value,
                        }
                      : {}),
                })
                setSttTestStatus('idle')
                setSttLatencyMs(null)
                setTestErrorMessage(null)
              }}
              className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
            >
              {visibleSttProviders.map((p) => (
                <option key={p.value} value={p.value}>
                  {t(p.labelKey)}
                </option>
              ))}
            </select>
          </FormField>

          {isCloud ? (
            <div className="border border-border rounded-[10px] px-3 py-3 space-y-2">
              <div className="flex items-center gap-2 text-[13px]">
                <Crown size={14} className="text-accent" />
                <span className="text-text-primary font-medium">{t('settings.cloudSttPro')}</span>
              </div>
              {!user ? (
                <p className="text-[12px] text-text-secondary">{t('settings.sttSignInHint')}</p>
              ) : !hasCloudAccess ? (
                <div className="space-y-2">
                  <p className="text-[12px] text-text-secondary">{t('settings.sttUpgradeHint')}</p>
                  <button
                    type="button"
                    onClick={goUpgrade}
                    className="rounded-[8px] border border-accent bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
                  >
                    {t('nav.upgrade')}
                  </button>
                </div>
              ) : (
                <p className="text-[12px] text-text-primary">{t('settings.sttProActive')}</p>
              )}
            </div>
          ) : isLocal ? (
            <div className="space-y-3">
              <LocalModelCard
                model={qwen3Model}
                beforeStart={beforeLocalDownload}
                selected={selectedLocalModel === LOCAL_MODEL_QWEN3}
                onSelect={() => selectLocalModel(LOCAL_MODEL_QWEN3)}
              />
              <LocalModelCard
                variant="firered"
                model={fireRedModel}
                beforeStart={beforeLocalDownload}
                selected={selectedLocalModel === LOCAL_MODEL_FIRERED}
                onSelect={() => selectLocalModel(LOCAL_MODEL_FIRERED)}
              />
              <details className="text-[13px]">
                <summary className="cursor-pointer">{t('localModel.advanced')}</summary>
                <label className="block mt-2 space-y-1">
                  <span>{t('localModel.mirror')}</span>
                  <input
                    value={config.stt_local_model_mirror}
                    onChange={(e) => updateConfig({ stt_local_model_mirror: e.target.value })}
                    aria-invalid={mirrorInvalid}
                    className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                  />
                </label>
                {mirrorInvalid && (
                  <p role="alert" className="text-error">
                    {t('localModel.errors.invalidMirror')}
                  </p>
                )}
              </details>
              <button
                type="button"
                onClick={handleTest}
                disabled={!canTest || sttTestStatus === 'testing'}
                className="px-4 py-2.5 bg-accent text-on-accent rounded-[10px] disabled:opacity-40"
              >
                {t('settings.test')}
              </button>
              {sttTestStatus === 'success' && sttLatencyMs !== null && (
                <p role="status" className="text-success text-[12px]">
                  {t('localModel.testSuccess', { ms: sttLatencyMs })}
                </p>
              )}
              {(sttTestStatus === 'error' || testErrorMessage) && (
                <p role="alert" className="text-error text-[12px]">
                  {testErrorMessage || t('settings.connectionFailed')}
                </p>
              )}
            </div>
          ) : isAppleSpeech ? (
            <FormField label={t('providers.stt.appleSpeech')}>
              <div className="flex gap-2">
                <div className="flex-1 px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary">
                  <p
                    className={`flex items-center gap-1.5 ${
                      appleSpeechReady
                        ? 'text-success'
                        : appleSpeechUnavailable
                          ? 'text-text-tertiary'
                          : 'text-text-secondary'
                    }`}
                  >
                    {appleSpeechReady ? (
                      <CheckCircle2 size={13} className="flex-shrink-0" />
                    ) : appleSpeechUnavailable ? (
                      <XCircle size={13} className="flex-shrink-0" />
                    ) : (
                      <Loader2 size={13} className="flex-shrink-0 animate-spin" />
                    )}
                    <span>
                      {appleSpeechReady
                        ? t('settings.appleSpeechReady')
                        : appleSpeechUnavailable
                          ? t('settings.appleSpeechUnavailable')
                          : t('settings.healthChecking')}
                    </span>
                  </p>
                </div>
                <button
                  onClick={handleTest}
                  disabled={!canTest || sttTestStatus === 'testing'}
                  className="px-4 py-2.5 bg-accent text-on-accent rounded-[10px] text-[13px] border-none cursor-pointer hover:bg-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-1.5"
                >
                  {sttTestStatus === 'testing' && <Loader2 size={14} className="animate-spin" />}
                  {t('settings.test')}
                </button>
              </div>
              {sttTestStatus === 'success' && (
                <p className="flex items-center gap-1 text-[12px] text-success mt-2">
                  <CheckCircle2 size={13} />{' '}
                  {sttLatencyMs !== null ? `${sttLatencyMs}ms` : t('settings.connectionSuccess')}
                </p>
              )}
              {(sttTestStatus === 'error' || testErrorMessage) && (
                <div className="flex items-start gap-1 text-[12px] text-error mt-2">
                  <XCircle size={13} className="mt-[1px] flex-shrink-0" />
                  <span>{testErrorMessage || t('settings.connectionFailed')}</span>
                </div>
              )}
            </FormField>
          ) : (
            <>
              {isCustomWhisper && (
                <>
                  <FormField label={t('settings.customSttPreset')}>
                    <select
                      value={config.stt_custom_preset}
                      onChange={(e) => {
                        const preset = e.target.value as typeof config.stt_custom_preset
                        const selected = CUSTOM_STT_PRESETS.find((p) => p.value === preset)
                        const hasDefaults = selected && 'baseUrl' in selected && 'model' in selected
                        updateConfig({
                          stt_custom_preset: preset,
                          ...(hasDefaults
                            ? {
                                stt_custom_base_url: selected.baseUrl,
                                stt_custom_model: selected.model,
                              }
                            : {}),
                        })
                        setSttTestStatus('idle')
                        setSttLatencyMs(null)
                        setTestErrorMessage(null)
                      }}
                      className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                    >
                      {CUSTOM_STT_PRESETS.map((preset) => (
                        <option key={preset.value} value={preset.value}>
                          {t(preset.labelKey)}
                        </option>
                      ))}
                    </select>
                  </FormField>

                  <FormField label={t('settings.customSttBaseUrl')}>
                    <input
                      value={config.stt_custom_base_url}
                      onChange={(e) => {
                        updateConfig({ stt_custom_base_url: e.target.value })
                        setSttTestStatus('idle')
                        setSttLatencyMs(null)
                        setTestErrorMessage(null)
                      }}
                      placeholder={t('settings.customSttBaseUrlPlaceholder')}
                      className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                    />
                  </FormField>

                  {modelField}
                  <div>
                    {sttDiagnostics && (
                      <p
                        className={`flex items-center gap-1.5 text-[11px] mt-1.5 min-w-0 ${
                          sttDiagnostics.ready ? 'text-success' : 'text-text-tertiary'
                        }`}
                      >
                        {sttDiagnostics.ready ? (
                          <CheckCircle2 size={12} className="flex-shrink-0" />
                        ) : (
                          <XCircle size={12} className="flex-shrink-0" />
                        )}
                        <span className="flex-shrink-0">
                          {sttDiagnostics.ready
                            ? t('settings.localSttReady')
                            : t('settings.localSttNeedsSetup')}
                        </span>
                        {sttDiagnostics.endpoint && (
                          <>
                            <span className="text-text-tertiary">·</span>
                            <span className="truncate text-text-tertiary">
                              {sttDiagnostics.endpoint}
                            </span>
                          </>
                        )}
                      </p>
                    )}
                  </div>
                </>
              )}

              {!isCustomWhisper && !isAliyun && modelField}

              {isVolcengineDoubao && (
                <FormField label={t('settings.volcengineResourceId')}>
                  <select
                    aria-label={t('settings.volcengineResourceId')}
                    value={volcengineResourceId}
                    onChange={(e) => {
                      updateConfig({ stt_volcengine_resource_id: e.target.value })
                      setSttTestStatus('idle')
                      setSttLatencyMs(null)
                      setTestErrorMessage(null)
                      setCredentialErrorMessage(null)
                    }}
                    className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                  >
                    {VOLCENGINE_STT_RESOURCES.map((resource) => (
                      <option key={resource.value} value={resource.value}>
                        {t(resource.labelKey)}
                      </option>
                    ))}
                  </select>
                </FormField>
              )}

              {isAliyun && modelField}

              {isAliyun && (
                <FormField label={t('settings.aliyunQwenRegion')}>
                  <select
                    aria-label={t('settings.aliyunQwenRegion')}
                    value={config.stt_aliyun_qwen_region}
                    onChange={(e) => {
                      updateConfig({
                        stt_aliyun_qwen_region: e.target
                          .value as typeof config.stt_aliyun_qwen_region,
                      })
                      setSttTestStatus('idle')
                      setSttLatencyMs(null)
                      setTestErrorMessage(null)
                      setCredentialErrorMessage(null)
                    }}
                    className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                  >
                    <option value="china-mainland">{t('settings.aliyunQwenRegionChina')}</option>
                    <option value="international">
                      {t('settings.aliyunQwenRegionInternational')}
                    </option>
                  </select>
                  <p className="text-[11px] text-text-tertiary mt-1.5">
                    {t('settings.aliyunQwenRegionHint')}
                  </p>
                </FormField>
              )}

              {isAliyun && (
                <FormField label={t('settings.aliyunWorkspaceId')}>
                  <input
                    aria-label={t('settings.aliyunWorkspaceId')}
                    value={config.stt_aliyun_workspace_id}
                    onChange={(e) => {
                      updateConfig({ stt_aliyun_workspace_id: e.target.value })
                      setSttTestStatus('idle')
                      setSttLatencyMs(null)
                      setTestErrorMessage(null)
                    }}
                    spellCheck={false}
                    autoComplete="off"
                    placeholder="llm-xxxxxxxx"
                    className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                  />
                  <p className="text-[11px] text-text-tertiary mt-1.5">
                    {t('settings.aliyunWorkspaceIdHint')}
                  </p>
                </FormField>
              )}

              <FormField
                label={
                  isCustomWhisper ? t('settings.customSttApiKeyOptional') : t('settings.apiKey')
                }
              >
                <div className="flex gap-2">
                  <input
                    type="password"
                    value={apiKeyDraft}
                    onChange={(e) => {
                      setApiKeyDraft(e.target.value)
                      persistSttCredential(e.target.value)
                      setSttTestStatus('idle')
                      setSttLatencyMs(null)
                      setTestErrorMessage(null)
                    }}
                    onBlur={() => persistSttCredential(apiKeyDraft, 0)}
                    placeholder={t('settings.enterApiKey')}
                    className="flex-1 px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                  />
                  {!searchable && (
                    <button
                      onClick={handleTest}
                      disabled={!canTest || sttTestStatus === 'testing'}
                      className="px-4 py-2 bg-accent text-on-accent rounded-[8px] text-[12.5px] font-medium border-none cursor-pointer hover:bg-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-1.5"
                    >
                      {sttTestStatus === 'testing' && (
                        <Loader2 size={14} className="animate-spin" />
                      )}
                      {t('settings.test')}
                    </button>
                  )}
                </div>
                {searchable && sttTestStatus === 'testing' && (
                  <p
                    className="flex items-center gap-1 text-[12px] text-text-secondary mt-2"
                    role="status"
                  >
                    <Loader2 size={13} className="animate-spin" /> {t('settings.healthChecking')}
                  </p>
                )}
                {sttTestStatus === 'success' && (
                  <p className="flex items-center gap-1 text-[12px] text-success mt-2">
                    <CheckCircle2 size={13} />{' '}
                    {searchable && searchedModelCount !== null
                      ? t('settings.sttSearchTestSuccess', { count: searchedModelCount })
                      : sttLatencyMs !== null
                        ? `${sttLatencyMs}ms`
                        : t('settings.connectionSuccess')}
                  </p>
                )}
                {(sttTestStatus === 'error' || testErrorMessage) && (
                  <div className="flex items-start gap-1 text-[12px] text-error mt-2">
                    <XCircle size={13} className="mt-[1px] flex-shrink-0" />
                    <span>{testErrorMessage || t('settings.connectionFailed')}</span>
                  </div>
                )}
                {credentialErrorMessage ? (
                  <p className="text-[11px] text-error mt-1.5">
                    {t('settings.credentialSaveFailed', { details: credentialErrorMessage })}
                  </p>
                ) : (
                  <p className="text-[11px] text-text-tertiary mt-1.5">
                    {t('settings.storedLocally')}
                  </p>
                )}
                {isVolcengineDoubao && (
                  <p className="text-[11px] text-text-tertiary mt-1.5">
                    {t('settings.volcengineSttKeyHint')}
                  </p>
                )}
              </FormField>
            </>
          )}
        </>
      )}

      {showPreferences && section === 'preferences' && (
        <div className="space-y-0.5">
          <SettingRow title={t('settings.sttLanguage')} description={t('settings.sttLanguageDesc')}>
            <SelectMenu
              ariaLabel={t('settings.sttLanguage')}
              value={config.stt_language}
              options={LANGUAGES.map((l) => ({
                value: l.value,
                label: l.labelKey ? t(l.labelKey) : (l.label ?? l.value),
              }))}
              onChange={(value) => commitPreference({ stt_language: value })}
            />
          </SettingRow>

          <SettingRow
            title={t('settings.maxRecordingDuration')}
            description={
              recordingLimit ? (
                <>
                  {recordingLimitHelper}
                  {config.recording_limit_mode === 'custom' &&
                    recordingLimit.requestedSeconds !== recordingLimit.effectiveMaxSeconds && (
                      <span className="block text-text-primary mt-0.5">
                        {t('recordingLimits.corrected', {
                          duration: formatRecordingDuration(recordingLimit.effectiveMaxSeconds, t),
                        })}
                      </span>
                    )}
                </>
              ) : (
                t('recordingLimits.loading')
              )
            }
          >
            {recordingLimit && (
              <SelectMenu
                ariaLabel={t('settings.maxRecordingDuration')}
                value={recordingDurationValue}
                options={[
                  {
                    value: 'auto',
                    label: t('recordingLimits.auto', {
                      duration: formatRecordingDuration(
                        recordingLimit.capability.recommendedMaxSeconds,
                        t,
                      ),
                    }),
                  },
                  ...availableRecordingPresets.map((seconds) => ({
                    value: String(seconds),
                    label: formatRecordingDuration(seconds, t),
                  })),
                  ...(canEnterCustomDuration
                    ? [{ value: 'custom', label: t('recordingLimits.numericEntry') }]
                    : []),
                ]}
                onChange={handleRecordingDurationChange}
                minMenuWidth={184}
              />
            )}
          </SettingRow>

          {recordingLimit && showCustomDurationEntry && (
            <SettingRow
              title={
                <label htmlFor="custom-recording-duration">
                  {t('recordingLimits.customDuration')}
                </label>
              }
            >
              <div className="flex items-center rounded-[7px] bg-bg-secondary px-2.5 h-[28px] focus-within:ring-1 focus-within:ring-[var(--color-border-strong)]">
                <input
                  id="custom-recording-duration"
                  aria-label={t('recordingLimits.customDuration')}
                  type="number"
                  min={MIN_CUSTOM_RECORDING_SECONDS}
                  max={recordingLimit.capability.hardMaxSeconds}
                  step={1}
                  value={config.custom_recording_limit_seconds}
                  onChange={(event) => {
                    const seconds = Number(event.target.value)
                    if (Number.isFinite(seconds) && seconds >= 0) {
                      commitPreference({
                        custom_recording_limit_seconds: Math.floor(seconds),
                      })
                    }
                  }}
                  className="w-16 bg-transparent text-right text-[12.5px] text-text-primary outline-none tabular-nums"
                />
                <span className="pl-1.5 text-[11.5px] text-text-tertiary" aria-hidden="true">
                  {t('recordingLimits.secondsUnit')}
                </span>
              </div>
            </SettingRow>
          )}
        </div>
      )}

      {showPreferences && section !== 'preferences' && (
        <>
          <FormField label={t('settings.sttLanguage')}>
            <select
              aria-label={t('settings.sttLanguage')}
              value={config.stt_language}
              onChange={(e) => commitPreference({ stt_language: e.target.value })}
              className="w-full px-3 py-2.5 bg-bg-secondary border border-border rounded-[10px] text-[13px] text-text-primary outline-none focus:border-border-focus transition-colors"
            >
              {LANGUAGES.map((l) => (
                <option key={l.value} value={l.value}>
                  {l.labelKey ? t(l.labelKey) : l.label}
                </option>
              ))}
            </select>
          </FormField>

          <FormField label={t('settings.maxRecordingDuration')}>
            {recordingLimit ? (
              <div className="space-y-2">
                <select
                  aria-label={t('settings.maxRecordingDuration')}
                  value={recordingDurationValue}
                  onChange={(event) => handleRecordingDurationChange(event.target.value)}
                  className="w-full px-3 py-2.5 bg-bg-secondary border border-border rounded-[10px] text-[13px] text-text-primary outline-none focus:border-border-focus transition-colors"
                >
                  <option value="auto">
                    {t('recordingLimits.auto', {
                      duration: formatRecordingDuration(
                        recordingLimit.capability.recommendedMaxSeconds,
                        t,
                      ),
                    })}
                  </option>
                  {availableRecordingPresets.map((seconds) => (
                    <option key={seconds} value={seconds}>
                      {formatRecordingDuration(seconds, t)}
                    </option>
                  ))}
                  {canEnterCustomDuration && (
                    <option value="custom">{t('recordingLimits.numericEntry')}</option>
                  )}
                </select>

                {showCustomDurationEntry && (
                  <div className="space-y-1.5">
                    <label
                      htmlFor="custom-recording-duration"
                      className="block text-[12px] font-medium text-text-secondary"
                    >
                      {t('recordingLimits.customDuration')}
                    </label>
                    <div className="flex items-center rounded-[10px] border border-border bg-bg-secondary transition-colors focus-within:border-border-focus">
                      <input
                        id="custom-recording-duration"
                        aria-label={t('recordingLimits.customDuration')}
                        type="number"
                        min={MIN_CUSTOM_RECORDING_SECONDS}
                        max={recordingLimit.capability.hardMaxSeconds}
                        step={1}
                        value={config.custom_recording_limit_seconds}
                        onChange={(event) => {
                          const seconds = Number(event.target.value)
                          if (Number.isFinite(seconds) && seconds >= 0) {
                            commitPreference({
                              custom_recording_limit_seconds: Math.floor(seconds),
                            })
                          }
                        }}
                        className="min-w-0 flex-1 bg-transparent px-3 py-2.5 text-[13px] text-text-primary outline-none"
                      />
                      <span className="pr-3 text-[12px] text-text-secondary" aria-hidden="true">
                        {t('recordingLimits.secondsUnit')}
                      </span>
                    </div>
                  </div>
                )}

                {recordingLimitHelper && (
                  <p className="text-[12px] text-text-secondary">{recordingLimitHelper}</p>
                )}
                {config.recording_limit_mode === 'custom' &&
                  recordingLimit.requestedSeconds !== recordingLimit.effectiveMaxSeconds && (
                    <p className="text-[12px] text-text-primary">
                      {t('recordingLimits.corrected', {
                        duration: formatRecordingDuration(recordingLimit.effectiveMaxSeconds, t),
                      })}
                    </p>
                  )}
              </div>
            ) : (
              <p className="text-[12px] text-text-tertiary">{t('recordingLimits.loading')}</p>
            )}
          </FormField>
        </>
      )}
    </div>
  )
}
