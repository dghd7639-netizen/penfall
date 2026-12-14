import { useCallback, useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { ChevronRight, MoreHorizontal } from 'lucide-react'
import { LLM_PROVIDERS, llmProviderRequiresApiKey } from '../../lib/constants'
import { flushCredentialSave } from '../../lib/credential-saves'
import { httpOrigin } from '../../lib/http-origin'
import { useRoute } from '../../lib/router'
import {
  getLatestMappingCandidate,
  listCustomAppMappings,
  readCredential,
  setCredential,
  type CustomAppMappingView,
  type MappingCandidateView,
} from '../../lib/tauri'
import {
  useAppStore,
  type AppConfig,
  type LlmProvider,
  type ShortcutBinding,
} from '../../stores/appStore'
import { AppLogo } from '../AppLogo'
import { AppStyleMappingDialog } from './AppStyleMappingDialog'
import { ContextAdaptationApps } from './ContextAdaptationApps'
import { LlmModelSettings } from './LlmModelSettings'
import { ManageAppMappingsDialog } from './ManageAppMappingsDialog'
import { PolishStylePicker } from './PolishStylePicker'
import { ScenesPane } from './ScenesPane'
import { SkipPolishSetting } from './SkipPolishSetting'
import { TranslationTargets } from './TranslationTargets'
import { Collapsible } from './shared/Collapsible'
import { EngineConfigProvider } from './shared/EngineConfigContext'
import { FormField } from './shared/FormField'
import { Kbd, SettingCard, SettingRow, StatusDot } from './shared/SettingPrimitives'
import { Toggle } from './shared/Toggle'
import { saveImmediateConfigPatch } from './shared/useAutoSaveConfig'

function pickLlmEngineFields(source: AppConfig): Partial<AppConfig> {
  return {
    llm_provider: source.llm_provider,
    llm_model: source.llm_model,
    llm_base_url: source.llm_base_url,
    llm_fallback_enabled: source.llm_fallback_enabled,
    llm_fallback_provider: source.llm_fallback_provider,
    llm_fallback_model: source.llm_fallback_model,
    llm_fallback_base_url: source.llm_fallback_base_url,
  }
}

function formatShortcutBinding(binding: ShortcutBinding): string {
  return [...binding.modifiers, binding.primary].filter(Boolean).join(' + ')
}

export function PolishAndTranslatePage() {
  const { t } = useTranslation()
  const { navigateToSettings } = useRoute()
  const config = useAppStore((s) => s.config)
  const lastContext = useAppStore((s) => s.lastContext)
  const llmLatencyMs = useAppStore((s) => s.llmLatencyMs)

  // Advanced polish prompt draft (debounced auto-save)
  const hasCustomPolishConfig = config.polish_custom_prompt.trim().length > 0
  const [polishAdvancedOpen, setPolishAdvancedOpen] = useState(hasCustomPolishConfig)
  const [promptDraft, setPromptDraft] = useState(config.polish_custom_prompt)
  const promptDebounceRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  // Inline Scenes disclosure & app mapping menus
  const [scenesOpen, setScenesOpen] = useState(false)
  const [mappingCandidate, setMappingCandidate] = useState<MappingCandidateView | null>(null)
  const [appMappings, setAppMappings] = useState<CustomAppMappingView[]>([])
  const [appStyleMenuOpen, setAppStyleMenuOpen] = useState(false)
  const [appStyleDialogOpen, setAppStyleDialogOpen] = useState(false)
  const [manageMappingsOpen, setManageMappingsOpen] = useState(false)
  const [editingMapping, setEditingMapping] = useState<CustomAppMappingView | null>(null)
  const appStyleMenuButtonRef = useRef<HTMLButtonElement>(null)

  // Staged LLM engine drawer state
  const [engineReady, setEngineReady] = useState<boolean | null>(null)
  const [drawerOpen, setDrawerOpen] = useState(false)
  const [draftConfig, setDraftConfig] = useState<AppConfig>(config)
  const [copyingBackupKeyFor, setCopyingBackupKeyFor] = useState<LlmProvider | null>(null)
  const userToggledDrawerRef = useRef(false)

  useEffect(() => {
    setPromptDraft(config.polish_custom_prompt)
  }, [config.polish_custom_prompt])

  useEffect(() => {
    if (hasCustomPolishConfig) setPolishAdvancedOpen(true)
  }, [hasCustomPolishConfig])

  useEffect(() => {
    return () => {
      if (promptDebounceRef.current) clearTimeout(promptDebounceRef.current)
    }
  }, [])

  useEffect(() => {
    if (!drawerOpen) {
      setDraftConfig(config)
    }
  }, [config, drawerOpen])

  // Check primary LLM credential readiness
  useEffect(() => {
    let cancelled = false
    const provider = config.llm_provider

    async function checkReady() {
      if (provider === 'cloud' || !llmProviderRequiresApiKey(provider)) {
        return Boolean(config.llm_model.trim())
      }
      if (config.llm_api_key.trim()) return true
      try {
        const secret = await readCredential('llm', provider)
        return Boolean(secret && secret.trim())
      } catch {
        return false
      }
    }

    void checkReady().then((ready) => {
      if (cancelled) return
      setEngineReady(ready)
      if (!ready && !userToggledDrawerRef.current) {
        setDraftConfig(useAppStore.getState().config)
        setDrawerOpen(true)
      }
    })

    return () => {
      cancelled = true
    }
  }, [config.llm_api_key, config.llm_model, config.llm_provider])

  const refreshAppMappings = useCallback(async () => {
    const [candidate, mappings] = await Promise.all([
      getLatestMappingCandidate(),
      listCustomAppMappings(),
    ])
    setMappingCandidate(candidate)
    setAppMappings(mappings)
  }, [])

  useEffect(() => {
    if (!lastContext) {
      setMappingCandidate(null)
      setAppMappings([])
      return
    }
    let cancelled = false
    Promise.all([getLatestMappingCandidate(), listCustomAppMappings()])
      .then(([candidate, mappings]) => {
        if (cancelled) return
        setMappingCandidate(candidate)
        setAppMappings(mappings)
      })
      .catch(() => {
        if (cancelled) return
        setMappingCandidate(null)
        setAppMappings([])
      })
    return () => {
      cancelled = true
    }
  }, [lastContext])

  const closeAppStyleMenu = useCallback((restoreFocus = false) => {
    setAppStyleMenuOpen(false)
    if (restoreFocus) requestAnimationFrame(() => appStyleMenuButtonRef.current?.focus())
  }, [])

  useEffect(() => {
    if (!appStyleMenuOpen) return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      closeAppStyleMenu(true)
    }
    window.addEventListener('keydown', handleKeyDown)
    return () => window.removeEventListener('keydown', handleKeyDown)
  }, [appStyleMenuOpen, closeAppStyleMenu])

  const handlePromptChange = (nextValue: string) => {
    setPromptDraft(nextValue)
    if (promptDebounceRef.current) clearTimeout(promptDebounceRef.current)
    promptDebounceRef.current = setTimeout(() => {
      promptDebounceRef.current = null
      void saveImmediateConfigPatch({ polish_custom_prompt: nextValue })
    }, 600)
  }

  const flushPromptChange = () => {
    if (promptDebounceRef.current) {
      clearTimeout(promptDebounceRef.current)
      promptDebounceRef.current = null
    }
    if (promptDraft !== config.polish_custom_prompt) {
      void saveImmediateConfigPatch({ polish_custom_prompt: promptDraft })
    }
  }

  const copyBackupKey = async (provider: LlmProvider, origin: string) => {
    setCopyingBackupKeyFor(provider)
    try {
      await flushCredentialSave('llm', provider)
      const secret = await readCredential('llm', provider)
      if (secret?.trim() && !(await readCredential('llm-fallback', provider))?.trim()) {
        await setCredential('llm-fallback', provider, secret, origin)
      }
    } catch {
      console.warn('[credentials] failed to copy LLM credential to backup')
    } finally {
      setCopyingBackupKeyFor((current) => (current === provider ? null : current))
    }
  }

  const handleDraftBackupToggle = (checked: boolean) => {
    const provider = draftConfig.llm_provider
    if (!checked || draftConfig.llm_fallback_provider || provider === 'cloud') {
      setDraftConfig((prev) => ({ ...prev, llm_fallback_enabled: checked }))
      return
    }
    const origin = httpOrigin(draftConfig.llm_base_url)
    if (origin && llmProviderRequiresApiKey(provider) && copyingBackupKeyFor !== provider) {
      void copyBackupKey(provider, origin)
    }
    setDraftConfig((prev) => ({
      ...prev,
      llm_fallback_enabled: true,
      llm_fallback_provider: provider,
      llm_fallback_base_url: draftConfig.llm_base_url,
      llm_fallback_model: '',
    }))
  }

  const openDrawer = () => {
    userToggledDrawerRef.current = true
    setDraftConfig(config)
    setDrawerOpen(true)
  }

  const closeDrawer = () => {
    userToggledDrawerRef.current = true
    setDraftConfig(config)
    setDrawerOpen(false)
  }

  const applyDrawer = async () => {
    userToggledDrawerRef.current = true
    await flushCredentialSave('llm', draftConfig.llm_provider)
    if (draftConfig.llm_fallback_provider) {
      await flushCredentialSave('llm-fallback', draftConfig.llm_fallback_provider)
    }
    const ok = await saveImmediateConfigPatch(pickLlmEngineFields(draftConfig))
    if (ok) {
      setDrawerOpen(false)
    }
  }

  const showBrowserAccessHint = Boolean(
    config.polish_enabled &&
    config.context_adaptation_enabled &&
    lastContext?.profileId === 'general.browser' &&
    lastContext.browserAccessStatus === 'needs_permission',
  )

  const translateBindings =
    config.hotkeys.translateBindings ?? (config.hotkeys.translate ? [config.hotkeys.translate] : [])
  const primaryTranslateShortcut =
    translateBindings.length > 0 ? formatShortcutBinding(translateBindings[0]) : null

  const mainLlmLabel = LLM_PROVIDERS.find((item) => item.value === config.llm_provider)?.labelKey
  const mainProviderName = mainLlmLabel ? t(mainLlmLabel) : config.llm_provider
  const fallbackLlmLabel = config.llm_fallback_provider
    ? LLM_PROVIDERS.find((item) => item.value === config.llm_fallback_provider)?.labelKey
    : undefined
  const fallbackProviderName = fallbackLlmLabel ? t(fallbackLlmLabel) : config.llm_fallback_provider

  return (
    <div className="space-y-4">
      {/* 1. 意图置顶：听写整理方式与实时风格预览 */}
      <SettingCard>
        <SettingRow
          interactive
          onClick={() => void saveImmediateConfigPatch({ polish_enabled: !config.polish_enabled })}
          title={t('settings.enableAiPolish')}
          description={t('settings.enableAiPolishDesc')}
        >
          <Toggle
            checked={config.polish_enabled}
            onChange={(checked) => void saveImmediateConfigPatch({ polish_enabled: checked })}
            ariaLabel={t('settings.enableAiPolish')}
          />
        </SettingRow>

        {!config.polish_enabled ? (
          <div className="mt-1 rounded-[9px] bg-bg-secondary px-3.5 py-2.5 text-[12px] text-text-secondary">
            {t('settings.polishDisabledHint')}
          </div>
        ) : (
          <Collapsible open={config.polish_enabled}>
            <div className="space-y-0.5">
              <PolishStylePicker
                value={config.polish_style}
                onChange={(style) => void saveImmediateConfigPatch({ polish_style: style })}
              />

              <SkipPolishSetting onCommit={(patch) => void saveImmediateConfigPatch(patch)} />

              <button
                type="button"
                aria-expanded={polishAdvancedOpen}
                onClick={() => setPolishAdvancedOpen((open) => !open)}
                className="flex w-full items-center justify-between py-2 px-2.5 -mx-2.5 rounded-[8px] bg-transparent border-none cursor-pointer text-left text-[12.5px] font-[480] text-text-secondary hover:text-text-primary hover:bg-[var(--color-row-hover)] transition-colors"
              >
                <span>{t('settings.advancedPolishSettings')}</span>
                <ChevronRight
                  size={13.5}
                  className={`text-text-tertiary transition-transform duration-200 ${
                    polishAdvancedOpen ? 'rotate-90' : ''
                  }`}
                />
              </button>

              <Collapsible open={polishAdvancedOpen}>
                <div className="mt-1 rounded-[10px] bg-bg-secondary p-3.5 space-y-3">
                  <div
                    onClick={() =>
                      void saveImmediateConfigPatch({
                        selected_text_enabled: !config.selected_text_enabled,
                      })
                    }
                    className="flex items-start justify-between gap-4 cursor-pointer"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-[12.5px] font-[480] text-text-primary">
                        {t('settings.selectedTextContext')}
                      </div>
                      <p className="mt-0.5 text-[11.5px] leading-relaxed text-text-tertiary">
                        {t('settings.selectedTextContextDesc')}
                      </p>
                    </div>
                    <Toggle
                      checked={config.selected_text_enabled}
                      ariaLabel={t('settings.selectedTextContext')}
                      onChange={(checked) =>
                        void saveImmediateConfigPatch({ selected_text_enabled: checked })
                      }
                    />
                  </div>

                  <FormField label={t('settings.customPolishInstructions')}>
                    <textarea
                      value={promptDraft}
                      onChange={(e) => handlePromptChange(e.target.value)}
                      onBlur={flushPromptChange}
                      maxLength={2000}
                      rows={3}
                      placeholder={t('settings.customPolishInstructionsPlaceholder')}
                      className="w-full resize-y px-3 py-2 bg-bg-primary border border-border rounded-[8px] text-[12.5px] text-text-primary outline-none transition-all focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08]"
                    />
                    <p className="text-[11px] text-text-tertiary mt-1">
                      {t('settings.customPolishInstructionsCount', { count: promptDraft.length })}
                    </p>
                  </FormField>
                </div>
              </Collapsible>
            </div>
          </Collapsible>
        )}
      </SettingCard>

      {/* 2. 按应用自适应写法（整合原「场景」页，消除跨页跳转） */}
      <SettingCard>
        <SettingRow
          interactive={config.polish_enabled}
          onClick={
            config.polish_enabled
              ? () =>
                  void saveImmediateConfigPatch({
                    context_adaptation_enabled: !config.context_adaptation_enabled,
                  })
              : undefined
          }
          title={t('settings.contextAdaptation')}
        >
          <Toggle
            checked={config.context_adaptation_enabled}
            disabled={!config.polish_enabled}
            ariaLabel={t('settings.contextAdaptation')}
            onChange={(checked) =>
              void saveImmediateConfigPatch({ context_adaptation_enabled: checked })
            }
          />
        </SettingRow>

        <div className="pb-1">
          <ContextAdaptationApps
            disabled={!config.polish_enabled || !config.context_adaptation_enabled}
          />
        </div>

        {lastContext && (
          <div className="py-1.5 min-w-0">
            <p className="text-[11px] leading-relaxed text-text-tertiary">
              {t('settings.lastDictationContext')}
            </p>
            <div className="mt-1 flex min-w-0 items-center gap-1.5 text-[12px] text-text-secondary">
              <AppLogo iconKey={lastContext.iconKey} family={lastContext.family} />
              <span className="min-w-0 truncate">{lastContext.appLabel}</span>
              {(mappingCandidate || appMappings.length > 0) && (
                <div className="relative ml-auto flex-none">
                  <button
                    ref={appStyleMenuButtonRef}
                    type="button"
                    aria-label={t('settings.appStyleMenu')}
                    title={t('settings.appStyleMenu')}
                    aria-expanded={appStyleMenuOpen}
                    onClick={() => setAppStyleMenuOpen((open) => !open)}
                    className="grid h-7 w-7 place-items-center rounded-[6px] border-none bg-transparent text-text-tertiary cursor-pointer hover:bg-bg-secondary hover:text-text-primary"
                  >
                    <MoreHorizontal size={15} />
                  </button>
                  {appStyleMenuOpen && (
                    <>
                      <div className="fixed inset-0 z-30" onClick={() => closeAppStyleMenu(true)} />
                      <div className="absolute right-0 top-8 z-40 min-w-[210px] rounded-[10px] bg-[var(--color-popover)] p-1 backdrop-blur-xl shadow-[var(--shadow-popover)]">
                        {mappingCandidate && (
                          <button
                            type="button"
                            onClick={() => {
                              closeAppStyleMenu()
                              setEditingMapping(null)
                              setAppStyleDialogOpen(true)
                            }}
                            className="block w-full rounded-[6px] px-2.5 py-1.5 text-left text-[12px] text-text-secondary bg-transparent border-none cursor-pointer hover:bg-bg-secondary hover:text-text-primary"
                          >
                            {t('settings.useDifferentWritingStyle')}
                          </button>
                        )}
                        {appMappings.length > 0 && (
                          <button
                            type="button"
                            onClick={() => {
                              closeAppStyleMenu()
                              setManageMappingsOpen(true)
                            }}
                            className="block w-full rounded-[6px] px-2.5 py-1.5 text-left text-[12px] text-text-secondary bg-transparent border-none cursor-pointer hover:bg-bg-secondary hover:text-text-primary"
                          >
                            {t('settings.manageAppMappings')}
                          </button>
                        )}
                      </div>
                    </>
                  )}
                </div>
              )}
            </div>
            {showBrowserAccessHint && (
              <p className="mt-1 text-[11px] leading-relaxed text-text-primary">
                {t('settings.browserAccessHint')}
              </p>
            )}
          </div>
        )}

        <button
          type="button"
          aria-expanded={scenesOpen}
          onClick={() => setScenesOpen((open) => !open)}
          className="flex w-full items-center justify-between py-2 px-2.5 -mx-2.5 rounded-[8px] bg-transparent border-none cursor-pointer text-left text-[12.5px] font-[480] text-text-secondary hover:text-text-primary hover:bg-[var(--color-row-hover)] transition-colors"
        >
          <span>{t('settings.manageScenesInline')}</span>
          <ChevronRight
            size={13.5}
            className={`text-text-tertiary transition-transform duration-200 ${
              scenesOpen ? 'rotate-90' : ''
            }`}
          />
        </button>

        <Collapsible open={scenesOpen}>
          <div className="mt-1 rounded-[10px] bg-bg-secondary p-3.5">
            <ScenesPane />
          </div>
        </Collapsible>
      </SettingCard>

      {/* 3. 翻译输出（独立成组并关联翻译快捷键） */}
      <SettingCard>
        <SettingRow
          interactive
          onClick={() =>
            void saveImmediateConfigPatch({ translate_enabled: !config.translate_enabled })
          }
          title={t('settings.translationMode')}
          description={t('settings.translationModeDesc')}
        >
          <Toggle
            checked={config.translate_enabled}
            ariaLabel={t('settings.translationMode')}
            onChange={(checked) => void saveImmediateConfigPatch({ translate_enabled: checked })}
          />
        </SettingRow>

        <Collapsible open={config.translate_enabled}>
          <div className="my-1 rounded-[10px] bg-bg-secondary px-3.5 py-3 min-w-0">
            <TranslationTargets
              value={config.translation}
              onChange={(translation) =>
                void saveImmediateConfigPatch({
                  translation,
                  target_lang: translation.active_target,
                })
              }
            />
          </div>
        </Collapsible>

        <SettingRow
          title={
            primaryTranslateShortcut
              ? t('settings.translateShortcutHint')
              : t('settings.translateShortcutUnset')
          }
        >
          {primaryTranslateShortcut && <Kbd>{primaryTranslateShortcut}</Kbd>}
          <button
            type="button"
            onClick={() => navigateToSettings('general')}
            className="h-[26px] rounded-[7px] border-none bg-transparent px-2 text-[12px] font-medium text-text-secondary hover:bg-bg-secondary hover:text-text-primary cursor-pointer transition-colors"
          >
            {t('settings.editShortcutInGeneral')}
          </button>
        </SettingRow>
      </SettingCard>

      {/* 4. 底层服务引擎 · 润色模型（默认收折为状态摘要） */}
      <SettingCard title={t('settings.engineSummaryTitle')}>
        <SettingRow
          interactive
          onClick={() => (drawerOpen ? closeDrawer() : openDrawer())}
          title={config.llm_model ? `${mainProviderName} · ${config.llm_model}` : mainProviderName}
          description={
            <span className="inline-flex flex-wrap items-center gap-1.5">
              {engineReady !== null && (
                <span
                  className={`inline-flex items-center gap-1.5 font-medium ${
                    engineReady ? 'text-text-secondary' : 'text-warning'
                  }`}
                >
                  <StatusDot tone={engineReady ? 'ok' : 'warning'} />
                  {llmLatencyMs !== null && engineReady
                    ? `${llmLatencyMs} ms`
                    : t(engineReady ? 'settings.engineReady' : 'settings.engineNeedsSetup')}
                </span>
              )}
              <span>·</span>
              <span>
                {config.llm_fallback_enabled && fallbackProviderName
                  ? t('settings.backupEnabledSummary', {
                      provider: fallbackProviderName,
                      model: config.llm_fallback_model || '—',
                    })
                  : t('settings.backupDisabledSummary')}
              </span>
            </span>
          }
        >
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation()
              if (drawerOpen) closeDrawer()
              else openDrawer()
            }}
            className="h-[26px] shrink-0 rounded-[7px] border-none bg-bg-secondary px-2.5 text-[12px] font-medium text-text-primary cursor-pointer hover:bg-bg-tertiary transition-colors"
          >
            {t(drawerOpen ? 'settings.collapseEngine' : 'settings.configureEngine')}
          </button>
        </SettingRow>

        <Collapsible open={drawerOpen}>
          <div className="mt-1.5 rounded-[10px] bg-bg-secondary p-3.5 space-y-4">
            <EngineConfigProvider
              config={draftConfig}
              updateConfig={(partial) => setDraftConfig((prev) => ({ ...prev, ...partial }))}
            >
              <div className="space-y-4">
                <LlmModelSettings />

                <div className="pt-3 border-t border-border space-y-3">
                  <div
                    onClick={() => handleDraftBackupToggle(!draftConfig.llm_fallback_enabled)}
                    className="flex items-start justify-between gap-4 cursor-pointer"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="text-[12.5px] font-[480] text-text-primary">
                        {t('settings.llmFallback')}
                      </div>
                      <p className="mt-0.5 text-[11.5px] leading-relaxed text-text-tertiary">
                        {t('settings.llmFallbackDesc')}
                      </p>
                    </div>
                    <Toggle
                      checked={draftConfig.llm_fallback_enabled}
                      ariaLabel={t('settings.llmFallback')}
                      onChange={handleDraftBackupToggle}
                    />
                  </div>
                  {draftConfig.llm_fallback_enabled && (
                    <div role="group" aria-label={t('settings.llmFallback')} className="space-y-4">
                      <LlmModelSettings
                        backup
                        preparingKey={copyingBackupKeyFor === draftConfig.llm_fallback_provider}
                      />
                    </div>
                  )}
                </div>
              </div>
            </EngineConfigProvider>

            <div className="pt-3 border-t border-border flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={closeDrawer}
                className="h-[27px] rounded-[7px] border-none bg-bg-elevated px-3 text-[12px] text-text-secondary cursor-pointer hover:text-text-primary transition-colors shadow-[var(--shadow-segment)]"
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                onClick={() => void applyDrawer()}
                className="h-[27px] rounded-[7px] border-none bg-accent px-3.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors"
              >
                {t('settings.applyEngine')}
              </button>
            </div>
          </div>
        </Collapsible>
      </SettingCard>

      {appStyleDialogOpen && lastContext && (
        <AppStyleMappingDialog
          candidate={editingMapping ? null : mappingCandidate}
          mapping={editingMapping}
          context={lastContext}
          config={config}
          onCancel={() => {
            setAppStyleDialogOpen(false)
            setEditingMapping(null)
          }}
          onSaved={async () => {
            await refreshAppMappings()
            setAppStyleDialogOpen(false)
            setEditingMapping(null)
          }}
        />
      )}

      {manageMappingsOpen && (
        <ManageAppMappingsDialog
          mappings={appMappings}
          onCancel={() => setManageMappingsOpen(false)}
          onChanged={refreshAppMappings}
          onEdit={(mapping) => {
            setManageMappingsOpen(false)
            setEditingMapping(mapping)
            setAppStyleDialogOpen(true)
          }}
        />
      )}
    </div>
  )
}
