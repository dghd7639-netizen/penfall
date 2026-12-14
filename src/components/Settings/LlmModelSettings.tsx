import { useState, useEffect, useLayoutEffect, useCallback, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { CheckCircle2, XCircle, Loader2, Search, Crown, ChevronDown } from 'lucide-react'
import { useAppStore } from '../../stores/appStore'
import type { LlmProvider } from '../../stores/appStore'
import { hasManagedCloudAccess, useAuthStore } from '../../stores/authStore'
import { useEngineConfig } from './shared/EngineConfigContext'
import {
  LLM_DEFAULT_CONFIG,
  ONBOARDING_LLM_PROVIDERS,
  llmProviderRequiresApiKey,
} from '../../lib/constants'
import { scheduleCredentialSave } from '../../lib/credential-saves'
import { httpOrigin } from '../../lib/http-origin'
import {
  benchLlmConnection,
  fetchLlmModels,
  readBackupCredential,
  readCredential,
  setCredential,
} from '../../lib/tauri'
import { FormField } from './shared/FormField'

/** How many models are tested at once after a search. */
const MODEL_PROBE_CONCURRENCY = 4

type ModelProbe =
  | { status: 'queued' }
  | { status: 'testing' }
  | { status: 'ok'; ms: number }
  | { status: 'error'; message: string }

export function LlmModelSettings({
  backup = false,
  preparingKey = false,
}: {
  backup?: boolean
  preparingKey?: boolean
}) {
  const { config, updateConfig } = useEngineConfig()
  const llmTestStatus = useAppStore((s) => s.llmTestStatus)
  const setLlmTestStatus = useAppStore((s) => s.setLlmTestStatus)
  const llmLatencyMs = useAppStore((s) => s.llmLatencyMs)
  const setLlmLatencyMs = useAppStore((s) => s.setLlmLatencyMs)
  const { user } = useAuthStore()
  const hasCloudAccess = useAuthStore(hasManagedCloudAccess)
  const { t } = useTranslation()

  const provider = backup ? config.llm_fallback_provider : config.llm_provider
  const baseUrl = backup ? config.llm_fallback_base_url : config.llm_base_url
  const model = backup ? config.llm_fallback_model : config.llm_model
  const legacyApiKey = backup ? '' : config.llm_api_key
  const namespace = backup ? 'llm-fallback' : 'llm'
  const isCloud = provider === 'cloud'
  const requiresApiKey = Boolean(provider) && llmProviderRequiresApiKey(provider)
  const goUpgrade = () => {
    window.location.hash = '#/upgrade'
  }

  const primaryModels = useAppStore((s) => s.llmModels)
  const setPrimaryModels = useAppStore((s) => s.setLlmModels)
  const [backupModels, setBackupModels] = useState<string[]>([])
  const models = backup ? backupModels : primaryModels
  const setModels = backup ? setBackupModels : setPrimaryModels
  const [fetchingModels, setFetchingModels] = useState(false)
  const [modelsError, setModelsError] = useState<string | null>(null)
  const [modelMenuOpen, setModelMenuOpen] = useState(false)
  const [modelProbes, setModelProbes] = useState<Record<string, ModelProbe>>({})
  const [probingModels, setProbingModels] = useState(false)
  // Bumped to abandon a running batch of model tests (a new search, or new credentials).
  const probeRunRef = useRef(0)
  const [testErrorMessage, setTestErrorMessage] = useState<string | null>(null)
  const [credentialErrorMessage, setCredentialErrorMessage] = useState<string | null>(null)
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const cancelCredentialSave = useRef<(() => void) | null>(null)
  const [credential, setCredentialState] = useState<{
    provider: string
    value: string
    origin: string | null
  } | null>(null)
  const credentialEdited = useRef(false)
  const searchRunRef = useRef(0)
  const manualSearchRunning = useRef(false)
  const activeConnectionTest = useRef<symbol | null>(null)
  // No key is sent to a keyless or Cloud service, not even a legacy key from the config.
  const keyless = preparingKey || isCloud || !requiresApiKey
  const currentCredential = keyless || credential?.provider !== provider ? null : credential
  const copiedKeyMismatch =
    currentCredential?.origin != null && currentCredential.origin !== httpOrigin(baseUrl)
  const llmApiKey = keyless || copiedKeyMismatch ? '' : (currentCredential?.value ?? legacyApiKey)
  const serviceKey = !keyless && (currentCredential || legacyApiKey) ? llmApiKey : undefined
  const previousService = useRef({ provider, baseUrl, key: serviceKey })

  useEffect(() => {
    credentialEdited.current = false
    if (preparingKey || isCloud || !requiresApiKey) {
      setCredentialState(null)
      setCredentialErrorMessage(null)
      return
    }

    let cancelled = false
    setCredentialState(null)
    setCredentialErrorMessage(null)
    const read = backup
      ? readBackupCredential(provider)
      : readCredential(namespace, provider).then((value) => ({ value, origin: null }))
    read
      .then((stored) => {
        if (!cancelled && !credentialEdited.current) {
          setCredentialState({
            provider,
            value: legacyApiKey || stored?.value || '',
            origin: stored?.origin ?? null,
          })
        }
      })
      .catch(() => console.error('[credentials] failed to read LLM credential'))

    return () => {
      cancelled = true
    }
  }, [backup, legacyApiKey, namespace, provider, isCloud, requiresApiKey, preparingKey])

  const persistLlmCredential = useCallback(
    (value: string, delayMs = 350) => {
      if (isCloud || !requiresApiKey) return
      cancelCredentialSave.current?.()
      cancelCredentialSave.current = scheduleCredentialSave(namespace, provider, delayMs, () =>
        setCredential(namespace, provider, value)
          .then(() => setCredentialErrorMessage(null))
          .catch((error) => {
            const message = error instanceof Error ? error.message : String(error)
            setCredentialErrorMessage(message)
            console.error('[credentials] failed to save LLM credential')
          }),
      )
    },
    [namespace, provider, isCloud, requiresApiKey],
  )

  const doFetchModels = useCallback(
    async (apiKey: string, provider: string, baseUrl: string, manual = false) => {
      if (!baseUrl) return null
      const run = ++searchRunRef.current
      setFetchingModels(true)
      if (manual) setModelsError(null)
      try {
        const list = await fetchLlmModels(apiKey, provider, baseUrl)
        if (run !== searchRunRef.current) return null
        setModels(list)
        setModelsError(null)
        if (manual) setModelMenuOpen(true)
        return list
      } catch (error) {
        // Keep any cached list: clearing it would re-trigger the auto-fetch effect below.
        if (manual && run === searchRunRef.current) {
          setModelsError(
            error instanceof Error ? error.message : typeof error === 'string' ? error : '',
          )
        }
        return null
      } finally {
        if (run === searchRunRef.current) setFetchingModels(false)
      }
    },
    [setModels],
  )

  const cancelModelProbes = useCallback(() => {
    probeRunRef.current += 1
    setModelProbes({})
    setProbingModels(false)
  }, [])

  // Sends the one-token connection test to every listed model, a few at a time.
  const probeModels = useCallback(
    async (list: string[], apiKey: string, provider: string, baseUrl: string) => {
      const run = ++probeRunRef.current
      const isCurrent = () => probeRunRef.current === run
      setModelProbes(Object.fromEntries(list.map((m) => [m, { status: 'queued' } as ModelProbe])))
      setProbingModels(list.length > 0)

      let next = 0
      const worker = async () => {
        while (isCurrent() && next < list.length) {
          const model = list[next++]
          setModelProbes((probes) => ({ ...probes, [model]: { status: 'testing' } }))
          let result: ModelProbe
          try {
            result = {
              status: 'ok',
              ms: await benchLlmConnection(apiKey, provider, baseUrl, model),
            }
          } catch (error) {
            result = {
              status: 'error',
              message: error instanceof Error ? error.message : String(error ?? ''),
            }
          }
          if (!isCurrent()) return
          setModelProbes((probes) => ({ ...probes, [model]: result }))
        }
      }
      await Promise.all(
        Array.from({ length: Math.min(MODEL_PROBE_CONCURRENCY, list.length) }, worker),
      )
      if (isCurrent()) setProbingModels(false)
    },
    [],
  )

  const handleSearchModels = async () => {
    if (requiresApiKey && !llmApiKey.trim()) return
    // A pending automatic search would start later and discard this one's result.
    if (debounceRef.current) {
      clearTimeout(debounceRef.current)
      debounceRef.current = null
    }
    cancelModelProbes()
    manualSearchRunning.current = true
    let list: string[] | null
    try {
      list = await doFetchModels(llmApiKey, provider, baseUrl, true)
    } finally {
      manualSearchRunning.current = false
    }
    if (list && list.length > 0) {
      await probeModels(list, llmApiKey, provider, baseUrl)
    }
  }

  // Discard in-flight results when this service changes or the pane closes.
  useLayoutEffect(() => {
    const previous = previousService.current
    previousService.current = { provider, baseUrl, key: serviceKey }
    if (
      previous.provider !== provider ||
      previous.baseUrl !== baseUrl ||
      (previous.key !== serviceKey && (previous.key !== undefined || credentialEdited.current))
    ) {
      setModels([])
      setModelMenuOpen(false)
      setModelsError(null)
    }
    cancelModelProbes()
    setFetchingModels(false)
    return () => {
      if (activeConnectionTest.current) {
        activeConnectionTest.current = null
        setLlmTestStatus('idle')
      }
      searchRunRef.current += 1
      probeRunRef.current += 1
    }
  }, [cancelModelProbes, provider, baseUrl, serviceKey, setLlmTestStatus, setModels])

  // Preserve automatic discovery for the main service when its list is empty.
  useEffect(() => {
    if (backup || isCloud) return
    if ((requiresApiKey && !llmApiKey) || !baseUrl) return
    if (models.length > 0) return
    if (debounceRef.current) clearTimeout(debounceRef.current)
    debounceRef.current = setTimeout(() => {
      debounceRef.current = null
      if (!manualSearchRunning.current) void doFetchModels(llmApiKey, provider, baseUrl)
    }, 500)
    return () => {
      if (debounceRef.current) {
        clearTimeout(debounceRef.current)
        debounceRef.current = null
      }
    }
  }, [backup, baseUrl, provider, doFetchModels, isCloud, llmApiKey, models.length, requiresApiKey])

  const handleTest = async () => {
    const run = Symbol()
    activeConnectionTest.current = run
    setLlmTestStatus('testing')
    setLlmLatencyMs(null)
    setTestErrorMessage(null)
    try {
      const ms = await benchLlmConnection(llmApiKey, provider, baseUrl, model)
      if (activeConnectionTest.current !== run) return
      setLlmLatencyMs(ms)
      setLlmTestStatus('success')
      // A working connection is the moment to offer the provider's models.
      if (models.length === 0) {
        void doFetchModels(llmApiKey, provider, baseUrl, true)
      }
    } catch (err) {
      if (activeConnectionTest.current !== run) return
      setTestErrorMessage(err instanceof Error ? err.message : typeof err === 'string' ? err : null)
      setLlmTestStatus('error')
    } finally {
      if (activeConnectionTest.current === run) activeConnectionTest.current = null
    }
  }

  // The test sends a one-token request to the chosen model, so it needs all three.
  const canTestConnection =
    baseUrl.trim() !== '' && model.trim() !== '' && (!requiresApiKey || llmApiKey.trim() !== '')

  const modelProbeCount = Object.keys(modelProbes).length
  const modelProbeResults = Object.values(modelProbes)
  const modelProbeOk = modelProbeResults.filter((p) => p.status === 'ok').length
  const modelProbeDone = modelProbeOk + modelProbeResults.filter((p) => p.status === 'error').length

  const connectionFeedback = (
    <>
      {llmTestStatus === 'success' && (
        <p className="flex items-center gap-1 text-[12px] text-success mt-2">
          <CheckCircle2 size={13} />{' '}
          {llmLatencyMs !== null
            ? t('settings.connectionTestSuccess', { ms: llmLatencyMs })
            : t('settings.connectionSuccess')}
        </p>
      )}
      {(llmTestStatus === 'error' || testErrorMessage) && (
        <div className="flex items-start gap-1 text-[12px] text-error mt-2">
          <XCircle size={13} className="mt-[1px] flex-shrink-0" />
          <span>{testErrorMessage || t('settings.connectionFailed')}</span>
        </div>
      )}
    </>
  )

  const resetConnectionTest = () => {
    if (backup) return
    setLlmTestStatus('idle')
    setLlmLatencyMs(null)
    setTestErrorMessage(null)
  }

  const updateModel = (value: string) => {
    updateConfig(backup ? { llm_fallback_model: value } : { llm_model: value })
    // A test still running belongs to the previous model.
    activeConnectionTest.current = null
    resetConnectionTest()
  }

  return (
    <>
      <FormField label={t('settings.provider')}>
        <select
          value={provider}
          aria-label={t('settings.provider')}
          onChange={(e) => {
            const nextProvider = e.target.value as LlmProvider
            const defaults = LLM_DEFAULT_CONFIG[nextProvider]
            if (backup) {
              if (nextProvider === 'cloud') return
              updateConfig({
                llm_fallback_provider: nextProvider,
                llm_fallback_base_url: defaults?.baseUrl ?? baseUrl,
                llm_fallback_model: '',
              })
            } else {
              updateConfig({
                llm_provider: nextProvider,
                llm_base_url: defaults?.baseUrl ?? baseUrl,
                llm_model: defaults?.model ?? model,
              })
            }
            resetConnectionTest()
            setModels([])
            setModelMenuOpen(false)
            setModelsError(null)
          }}
          className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
        >
          {backup && provider === '' && (
            <option value="" disabled>
              {t('settings.llmFallbackSelectProvider')}
            </option>
          )}
          {ONBOARDING_LLM_PROVIDERS.map((p) => (
            <option key={p.value} value={p.value}>
              {t(p.labelKey)}
            </option>
          ))}
        </select>
      </FormField>

      {isCloud && (
        <div className="border border-border rounded-[10px] px-3 py-3 space-y-2">
          <div className="flex items-center gap-2 text-[13px]">
            <Crown size={14} className="text-accent" />
            <span className="text-text-primary font-medium">{t('settings.cloudLlmPro')}</span>
          </div>
          {!user ? (
            <p className="text-[12px] text-text-secondary">{t('settings.llmSignInHint')}</p>
          ) : !hasCloudAccess ? (
            <div className="space-y-2">
              <p className="text-[12px] text-text-secondary">{t('settings.llmUpgradeHint')}</p>
              <button
                type="button"
                onClick={goUpgrade}
                className="rounded-[8px] border border-accent bg-accent px-3 py-1.5 text-[12px] font-medium text-on-accent hover:bg-accent-hover"
              >
                {t('nav.upgrade')}
              </button>
            </div>
          ) : (
            <p className="text-[12px] text-text-primary">{t('settings.llmProActive')}</p>
          )}
        </div>
      )}

      {!isCloud && (
        <>
          {requiresApiKey && (
            <FormField label={t('settings.apiKey')}>
              <div className="flex gap-2">
                <input
                  type="password"
                  aria-label={t('settings.apiKey')}
                  disabled={preparingKey}
                  value={llmApiKey}
                  onChange={(e) => {
                    credentialEdited.current = true
                    setCredentialState({ provider, value: e.target.value, origin: null })
                    persistLlmCredential(e.target.value)
                    resetConnectionTest()
                    setCredentialErrorMessage(null)
                  }}
                  onBlur={() => {
                    if (credentialEdited.current) persistLlmCredential(llmApiKey, 0)
                  }}
                  placeholder={t('settings.enterApiKey')}
                  className="flex-1 px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                />
              </div>
              {credentialErrorMessage ? (
                <p className="text-[11px] text-error mt-1.5">
                  {t('settings.credentialSaveFailed', { details: credentialErrorMessage })}
                </p>
              ) : copiedKeyMismatch ? (
                <p className="text-[11px] text-text-secondary mt-1.5">
                  {t('settings.llmFallbackKeyNeededForAddress')}
                </p>
              ) : (
                <p className="text-[11px] text-text-tertiary mt-1.5">
                  {t('settings.storedLocally')}
                </p>
              )}
            </FormField>
          )}

          <FormField label={t('settings.model')}>
            <div className="flex gap-2">
              <div className="relative flex-1">
                <input
                  aria-label={t('settings.model')}
                  value={model}
                  onChange={(e) => updateModel(e.target.value)}
                  placeholder={t('settings.llmModelPlaceholder')}
                  className="w-full px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
                />
              </div>
              {models.length > 0 && (
                <button
                  type="button"
                  aria-expanded={modelMenuOpen}
                  onClick={() => setModelMenuOpen((open) => !open)}
                  className="px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[12.5px] text-text-secondary cursor-pointer hover:border-[var(--color-border-strong)] hover:text-text-primary transition-colors flex items-center gap-1.5"
                >
                  {t('settings.modelsAvailable', { count: models.length })}
                  <ChevronDown
                    size={14}
                    className={`transition-transform ${modelMenuOpen ? 'rotate-180' : ''}`}
                  />
                </button>
              )}
              <button
                type="button"
                onClick={() => void handleSearchModels()}
                disabled={
                  fetchingModels ||
                  probingModels ||
                  !provider ||
                  !baseUrl ||
                  (requiresApiKey && !llmApiKey.trim())
                }
                className="px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[12.5px] text-text-secondary cursor-pointer hover:border-[var(--color-border-strong)] hover:text-text-primary disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-1.5 whitespace-nowrap"
                title={t('settings.fetchModels')}
              >
                {fetchingModels || probingModels ? (
                  <Loader2 size={14} className="animate-spin" />
                ) : (
                  <Search size={14} />
                )}
                {t('settings.searchModels')}
              </button>
            </div>
            {modelMenuOpen && models.length > 0 && (
              <ul
                role="listbox"
                className="mt-2 max-h-60 overflow-y-auto rounded-[10px] bg-[var(--color-popover)] p-1 shadow-[var(--shadow-popover)]"
              >
                {models.map((m) => {
                  const probe = modelProbes[m]
                  return (
                    <li key={m} role="option" aria-selected={m === model}>
                      <button
                        type="button"
                        onClick={() => {
                          updateModel(m)
                          setModelMenuOpen(false)
                        }}
                        className={`flex w-full items-center justify-between gap-3 text-left px-3 py-1.5 text-[13px] cursor-pointer border-none bg-transparent hover:bg-bg-tertiary ${
                          m === model ? 'text-text-primary font-medium' : 'text-text-secondary'
                        }`}
                      >
                        <span className="min-w-0 truncate">{m}</span>
                        {probe?.status === 'testing' && (
                          <Loader2 size={12} className="flex-shrink-0 animate-spin" />
                        )}
                        {probe?.status === 'ok' && (
                          <span className="flex flex-shrink-0 items-center gap-1 text-[11px] text-success">
                            <CheckCircle2 size={12} />
                            {probe.ms} ms
                          </span>
                        )}
                        {probe?.status === 'error' && (
                          <span
                            title={probe.message}
                            className="flex flex-shrink-0 items-center gap-1 text-[11px] text-error"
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
            {modelProbeCount > 0 && (
              <p className="mt-1.5 text-[11px] text-text-tertiary">
                {probingModels
                  ? t('settings.modelProbeProgress', {
                      done: modelProbeDone,
                      total: modelProbeCount,
                    })
                  : t('settings.modelProbeSummary', {
                      ok: modelProbeOk,
                      total: modelProbeCount,
                    })}
              </p>
            )}
            <p className="mt-1.5 text-[11px] text-text-tertiary">
              {t('settings.searchModelsHint')}
            </p>
            {backup && (
              <p className="mt-1.5 text-[11px] text-text-tertiary">
                {t('settings.llmFallbackModelHint')}
              </p>
            )}
            {modelsError !== null && (
              <div className="flex items-start gap-1 text-[12px] text-error mt-2">
                <XCircle size={13} className="mt-[1px] flex-shrink-0" />
                <span>{modelsError || t('settings.connectionFailed')}</span>
              </div>
            )}
          </FormField>

          <FormField label={t('settings.baseUrl')}>
            <div className="flex gap-2">
              <input
                aria-label={t('settings.baseUrl')}
                value={baseUrl}
                onChange={(e) => {
                  const value = e.target.value
                  updateConfig(backup ? { llm_fallback_base_url: value } : { llm_base_url: value })
                  resetConnectionTest()
                }}
                placeholder={LLM_DEFAULT_CONFIG[provider]?.baseUrl ?? 'https://api.openai.com/v1'}
                className="min-w-0 flex-1 px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[13px] text-text-primary outline-none focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08] transition-all"
              />
            </div>
          </FormField>

          {!backup && (
            <div>
              <button
                type="button"
                onClick={handleTest}
                disabled={!canTestConnection || llmTestStatus === 'testing'}
                className="px-4 py-2 bg-accent text-on-accent rounded-[8px] text-[12.5px] font-medium border-none cursor-pointer hover:bg-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-1.5"
              >
                {llmTestStatus === 'testing' && <Loader2 size={14} className="animate-spin" />}
                {t('settings.connectionTest')}
              </button>
              {!canTestConnection && (
                <p className="text-[11px] text-text-tertiary mt-1.5">
                  {t('settings.connectionTestNeedsSetup')}
                </p>
              )}
              {connectionFeedback}
            </div>
          )}
        </>
      )}
    </>
  )
}
