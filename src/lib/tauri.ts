import { invoke } from '@tauri-apps/api/core'
import type {
  AppConfig,
  HistoryEntry,
  DictionaryEntry,
  CorrectionRule,
  PlatformCapabilities,
  TranslationConfig,
  ContextFamily,
  FamilySceneAssignment,
  BrowserAccessStatus,
  BrowserTarget,
} from '../stores/appStore'

// Pipeline commands
export async function startRecording(): Promise<void> {
  return invoke('start_recording')
}

export async function stopRecording(): Promise<void> {
  return invoke('stop_recording')
}

export async function abortRecording(): Promise<void> {
  return invoke('abort_recording')
}

export async function retryLastAudio(useLocal = false): Promise<void> {
  return invoke('retry_last_audio', { useLocal })
}

export async function dismissLastAudio(): Promise<void> {
  return invoke('dismiss_last_audio')
}

export async function setActiveTranslationTarget(code: string): Promise<TranslationConfig> {
  return invoke('set_active_translation_target', { code })
}

export type AppMatcherType = 'native_bundle_id' | 'native_executable' | 'exact_web_host'

export interface MappingCandidateView {
  generation: number
  matcherType: AppMatcherType
  displayValue: string
  suggestedLabel: string
  currentFamily: ContextFamily
  iconKey: string
}

export interface CustomAppMappingView {
  id: string
  label: string
  matcherType: AppMatcherType
  displayValue: string
  family: ContextFamily
  sceneId: string | null
  enabled: boolean
  iconKey: string
}

export interface SaveCustomAppMappingInput {
  candidateGeneration: number
  label: string
  family: ContextFamily
  sceneId: string | null
}

export interface UpdateCustomAppMappingInput {
  id: string
  label: string
  family: ContextFamily
  sceneId: string | null
  enabled: boolean
}

export async function getLatestMappingCandidate(): Promise<MappingCandidateView | null> {
  return invoke('get_latest_mapping_candidate')
}

export async function listCustomAppMappings(): Promise<CustomAppMappingView[]> {
  return invoke('list_custom_app_mappings')
}

export async function saveCustomAppMapping(
  input: SaveCustomAppMappingInput,
): Promise<CustomAppMappingView> {
  return invoke('save_custom_app_mapping', { input })
}

export async function updateCustomAppMapping(
  input: UpdateCustomAppMappingInput,
): Promise<CustomAppMappingView> {
  return invoke('update_custom_app_mapping', { input })
}

export async function setCustomAppMappingEnabled(id: string, enabled: boolean): Promise<void> {
  return invoke('set_custom_app_mapping_enabled', { id, enabled })
}

export async function deleteCustomAppMapping(id: string): Promise<void> {
  return invoke('delete_custom_app_mapping', { id })
}

export async function resetCustomAppMappings(): Promise<void> {
  return invoke('reset_custom_app_mappings')
}

export async function setFamilySceneAssignment(
  family: ContextFamily,
  sceneId: string | null,
): Promise<FamilySceneAssignment[]> {
  return invoke('set_family_scene_assignment', { input: { family, sceneId } })
}

export async function requestBrowserAccess(target: BrowserTarget): Promise<BrowserAccessStatus> {
  return invoke('request_browser_access', { target })
}

// Config commands
export async function getConfig(): Promise<AppConfig> {
  return invoke('get_config')
}

export async function updateConfig(config: AppConfig): Promise<void> {
  return invoke('update_config', { config })
}

export type RecordingLimitMode = 'auto' | 'custom'
export type SttTransport = 'fileUpload' | 'streaming' | 'localBuffered' | 'managedUpload'
export type RecordingLimitSource =
  | 'provider'
  | 'managedProduct'
  | 'clientBuffer'
  | 'productSafety'
  | 'unknownUpstream'

export interface SttRecordingCapability {
  registryVersion: number
  providerId: string
  transport: SttTransport
  recommendedMaxSeconds: number
  hardMaxSeconds: number
  maxUploadBytes: number | null
  source: RecordingLimitSource
  explanationKey: string
}

export interface ResolvedSttRecordingLimit {
  capability: SttRecordingCapability
  mode: RecordingLimitMode
  requestedSeconds: number
  effectiveMaxSeconds: number
}

export async function getSttRecordingCapability(
  provider: string,
  mode: RecordingLimitMode,
  customSeconds: number,
): Promise<ResolvedSttRecordingLimit> {
  return invoke('get_stt_recording_capability', { provider, mode, customSeconds })
}

export type LlmModelCapability = 'certified' | 'best_effort' | 'unknown'

export async function getLlmModelCapability(
  provider: string,
  baseUrl: string,
  model: string,
): Promise<LlmModelCapability> {
  return invoke('get_llm_model_capability', { provider, baseUrl, model })
}

export interface CredentialStatus {
  namespace: string
  provider: string
  hasSecret: boolean
  updatedAt: string | null
  storage: 'unavailable' | 'os-vault' | 'session-only' | 'legacy-warning'
}

type CredentialNamespace = 'stt' | 'llm' | 'llm-fallback'

export async function getCredentialStatus(
  namespace: CredentialNamespace,
  provider: string,
): Promise<CredentialStatus> {
  return invoke('get_credential_status', { namespace, provider })
}

export async function readCredential(
  namespace: CredentialNamespace,
  provider: string,
): Promise<string | null> {
  return invoke('read_credential', { namespace, provider })
}

export async function readBackupCredential(
  provider: string,
): Promise<{ value: string; origin: string | null } | null> {
  return invoke('read_backup_credential', { provider })
}

export async function setCredential(
  namespace: CredentialNamespace,
  provider: string,
  value: string,
  origin?: string,
): Promise<void> {
  return invoke('set_credential', { namespace, provider, value, ...(origin && { origin }) })
}

export async function clearCredential(
  namespace: CredentialNamespace,
  provider: string,
): Promise<void> {
  return invoke('clear_credential', { namespace, provider })
}

export async function migrateLegacyCredentials(): Promise<void> {
  return invoke('migrate_legacy_credentials')
}

export async function setCapsuleAutoHide(enabled: boolean): Promise<void> {
  return invoke('set_capsule_auto_hide', { enabled })
}

export async function getPlatformCapabilities(): Promise<PlatformCapabilities> {
  return invoke('get_platform_capabilities')
}

export async function getHotkeyRegistrationError(): Promise<string | null> {
  return invoke('get_hotkey_registration_error')
}

export interface HotkeyBindingStatus {
  value: string
  valid: boolean
}

export type HotkeyAdapter = 'tauriGlobalShortcut' | 'nativeHook' | 'unavailable'
export type HotkeyInstallState = 'starting' | 'installed' | 'failed' | 'disabled'
export type HotkeyRole =
  | 'dictation'
  | 'ask'
  | 'translate'
  | 'editSelection'
  | 'switchScene'
  | 'openApp'

export interface HotkeyStatusError {
  code: string
  message: string
}

export interface HotkeyRoleStatus {
  role: HotkeyRole | string
  index: number
  display: string
  backend: HotkeyAdapter
  valid: boolean
  conflictWith: { role: HotkeyRole | string; index: number } | null
  adapter: HotkeyAdapter
  state: HotkeyInstallState
  message: string | null
  lastError: HotkeyStatusError | null
}

export interface HotkeyCapability {
  platform: 'macos' | 'windows' | 'linux' | 'unknown' | string
  sessionType: 'wayland' | 'x11' | 'unknown' | string
  supportsGlobalHotkey: boolean
  supportsHoldMode: boolean
  supportsReleasedEdge: boolean
  supportsSideSpecificModifiers: boolean
  requiresAccessibilityPermission: boolean
  statusHint: string | null
}

export interface HotkeyStatus {
  dictation: HotkeyBindingStatus
  ask: HotkeyBindingStatus
  conflict: boolean
  registration_error: string | null
  roles: HotkeyRoleStatus[]
  capability: HotkeyCapability
}

export async function getHotkeyStatus(): Promise<HotkeyStatus> {
  return invoke('get_hotkey_status')
}

export type DiagnosticStatus = 'ok' | 'warning' | 'error' | 'notApplicable' | 'checking'

export interface DiagnosticRow {
  id: 'microphone' | 'accessibility' | 'hotkey' | 'clipboard' | 'insertion' | 'platform' | string
  status: DiagnosticStatus
  message: string
  action: string | null
  lastCheckedAt: string
}

export interface SystemDiagnosticsReport {
  checkedAt: string
  rows: DiagnosticRow[]
}

export async function getSystemDiagnostics(): Promise<SystemDiagnosticsReport> {
  return invoke('get_system_diagnostics')
}

export interface SttProviderDiagnosticIssue {
  code: string
  message: string
}

export interface SttProviderDiagnostics {
  provider: string
  kind: 'localCompatible' | 'builtinLocal' | 'byokRemote' | 'cloudManaged' | 'unknown'
  endpoint: string | null
  model: string | null
  requiresApiKey: boolean
  apiKeyConfigured: boolean
  ready: boolean
  issues: SttProviderDiagnosticIssue[]
}

export async function getSttProviderDiagnostics(
  apiKey: string,
  provider: string,
  customBaseUrl?: string,
  customModel?: string,
  providerRegion?: string,
): Promise<SttProviderDiagnostics> {
  return invoke('get_stt_provider_diagnostics', {
    apiKey,
    provider,
    customBaseUrl,
    customModel,
    providerRegion,
  })
}

// Connection test
export async function testSttConnection(
  apiKey: string,
  provider: string,
  customBaseUrl?: string,
  customModel?: string,
  volcengineResourceId?: string,
  providerRegion?: string,
): Promise<boolean> {
  return invoke('test_stt_connection', {
    apiKey,
    provider,
    customBaseUrl,
    customModel,
    volcengineResourceId,
    providerRegion,
  })
}

export async function testLlmConnection(
  apiKey: string,
  provider: string,
  baseUrl: string,
  model: string,
): Promise<boolean> {
  return invoke('test_llm_connection', { apiKey, provider, baseUrl, model })
}

// Latency benchmark — returns round-trip time in milliseconds
export async function benchSttConnection(
  apiKey: string,
  provider: string,
  customBaseUrl?: string,
  customModel?: string,
  volcengineResourceId?: string,
  providerRegion?: string,
): Promise<number> {
  return invoke('bench_stt_connection', {
    apiKey,
    provider,
    customBaseUrl,
    customModel,
    volcengineResourceId,
    providerRegion,
  })
}

export async function benchLlmConnection(
  apiKey: string,
  provider: string,
  baseUrl: string,
  model: string,
): Promise<number> {
  return invoke('bench_llm_connection', { apiKey, provider, baseUrl, model })
}

export async function fetchSttModels(
  apiKey: string,
  provider: string,
  baseUrl?: string,
  region?: string,
  workspace?: string,
): Promise<string[]> {
  return invoke('fetch_stt_models', { apiKey, provider, baseUrl, region, workspace })
}

export interface AliyunSttModel {
  id: string
  supported: boolean
  provider: 'aliyun-qwen3-asr' | 'aliyun-qwen-audio' | null
  reason?: 'beijing_only' | null
}

export async function fetchAliyunSttModels(
  apiKey: string,
  provider: string,
  baseUrl?: string,
  region?: string,
  workspace?: string,
): Promise<AliyunSttModel[]> {
  return invoke('fetch_stt_models', { apiKey, provider, baseUrl, region, workspace })
}

export async function probeSttModel(
  apiKey: string,
  provider: string,
  model: string,
  baseUrl?: string,
  region?: string,
  workspace?: string,
): Promise<number> {
  return invoke('probe_stt_model', { apiKey, provider, model, baseUrl, region, workspace })
}

// LLM models
export async function fetchLlmModels(
  apiKey: string,
  provider: string,
  baseUrl: string,
): Promise<string[]> {
  return invoke('fetch_llm_models', { apiKey, provider, baseUrl })
}

// Hotkey
export async function updateHotkey(hotkey: string): Promise<void> {
  return invoke('update_hotkey', { hotkey })
}

export async function updateAskHotkey(hotkey: string): Promise<void> {
  return invoke('update_ask_hotkey', { hotkey })
}

export async function pauseHotkey(): Promise<void> {
  return invoke('pause_hotkey')
}

export async function resumeHotkey(): Promise<void> {
  return invoke('resume_hotkey')
}

// Ask Anything
export async function askAnything(question: string): Promise<string> {
  return invoke('ask_anything', { question: question.trim() })
}

export async function showAskWindow(): Promise<void> {
  return invoke('show_ask_window')
}

export async function startAskFlow(): Promise<void> {
  return invoke('start_ask_flow')
}

export type VoiceIntentKind =
  | 'dictate_insert'
  | 'draft_insert'
  | 'rewrite_selection'
  | 'translate_insert'
  | 'translate_selection'
  | 'ask_selection'
  | 'open_question'
  | 'search'

export type VoiceOutputPlacement =
  | 'insert_at_cursor'
  | 'replace_selection'
  | 'popup_answer'
  | 'open_url'

export type VoiceExecutionFallbackReason =
  | 'feature_disabled'
  | 'empty_output'
  | 'target_changed'
  | 'selection_lost'
  | 'focus_restore_failed'
  | 'output_failed'

export type AskResultOutput = 'popupAnswer' | 'openedSearch' | 'insertedText' | 'copiedFallback'

export interface AskDictationResult {
  question: string
  answer: string
  intent: VoiceIntentKind
  output: AskResultOutput
  usedSelectedText: boolean
  selectedTextTruncated: boolean
  searchProvider: string | null
  requestedPlacement: VoiceOutputPlacement
  actualPlacement: VoiceOutputPlacement | null
  fallbackReason: VoiceExecutionFallbackReason | null
}

export interface AskDictationStartResult {
  usedSelectedText: boolean
  selectedTextTruncated: boolean
}

export type PendingAskMessage =
  | { kind: 'result'; payload: AskDictationResult }
  | { kind: 'recordingStarted'; payload: AskDictationStartResult }
  | { kind: 'error'; payload: string }

export async function startAskDictation(): Promise<AskDictationStartResult> {
  return invoke('start_ask_dictation')
}

export async function stopAskDictation(): Promise<AskDictationResult> {
  return invoke('stop_ask_dictation')
}

export async function stopAskFlow(): Promise<void> {
  return invoke('stop_ask_flow')
}

export async function abortAskDictation(): Promise<void> {
  return invoke('abort_ask_dictation')
}

export async function takePendingAskMessage(): Promise<PendingAskMessage | null> {
  return invoke('take_pending_ask_message')
}

// History
export async function getHistory(limit: number, offset: number): Promise<HistoryEntry[]> {
  return invoke('get_history', { limit, offset })
}

export async function clearHistory(): Promise<void> {
  return invoke('clear_history')
}

export async function deleteHistoryEntry(id: number): Promise<boolean> {
  return invoke('delete_history_entry', { id })
}

// Microphone live level monitor
export interface MicLevelReading {
  level: number
  dbfs: number
  deviceName: string
}

export async function startMicLevelMonitor(): Promise<string> {
  return invoke('start_mic_level_monitor')
}

export async function stopMicLevelMonitor(): Promise<void> {
  return invoke('stop_mic_level_monitor')
}

export interface RestoreBackupResult {
  history: HistoryEntry[]
  dictionary: DictionaryEntry[]
  correctionRules: CorrectionRule[]
}

export async function restoreBackupData(
  history: unknown | null,
  dictionary: unknown | null,
): Promise<RestoreBackupResult> {
  return invoke('restore_backup_data', { history, dictionary })
}

// Dictionary
export async function getDictionary(): Promise<DictionaryEntry[]> {
  return invoke('get_dictionary')
}

export async function addDictionaryEntry(
  word: string,
  pronunciation: string | null,
): Promise<void> {
  return invoke('add_dictionary_entry', { word, pronunciation })
}

export async function removeDictionaryEntry(id: number): Promise<void> {
  return invoke('remove_dictionary_entry', { id })
}

export async function updateDictionaryEntry(
  id: number,
  word: string,
  pronunciation: string | null,
): Promise<void> {
  return invoke('update_dictionary_entry', { id, word, pronunciation })
}

export async function getCorrectionRules(): Promise<CorrectionRule[]> {
  return invoke('get_correction_rules')
}

export async function addCorrectionRule(pattern: string, replacement: string): Promise<void> {
  return invoke('add_correction_rule', { pattern, replacement })
}

export async function removeCorrectionRule(id: number): Promise<void> {
  return invoke('remove_correction_rule', { id })
}

export async function setCorrectionRuleEnabled(id: number, enabled: boolean): Promise<void> {
  return invoke('set_correction_rule_enabled', { id, enabled })
}

export async function updateCorrectionRule(
  id: number,
  pattern: string,
  replacement: string,
  enabled: boolean,
): Promise<void> {
  return invoke('update_correction_rule', { id, pattern, replacement, enabled })
}

export type DictionaryImportFormat = 'txt' | 'csv' | 'json'

export interface DictionaryImportRowError {
  row: number
  code: string
}

export interface DictionaryImportReport {
  accepted: number
  skippedDuplicates: number
  skippedInvalid: number
  errors: DictionaryImportRowError[]
}

export async function previewDictionaryImport(
  bytes: number[],
  format: DictionaryImportFormat,
): Promise<DictionaryImportReport> {
  return invoke('preview_dictionary_import', { bytes, format })
}

export async function commitDictionaryImport(
  bytes: number[],
  format: DictionaryImportFormat,
): Promise<DictionaryImportReport> {
  return invoke('commit_dictionary_import', { bytes, format })
}

export async function exportDictionaryJson(): Promise<string> {
  return invoke('export_dictionary_json')
}

export async function exportDictionaryCsv(): Promise<string> {
  return invoke('export_dictionary_csv')
}

// Auto-start
export async function setAutoStart(enabled: boolean): Promise<void> {
  return invoke('set_auto_start', { enabled })
}

// macOS Accessibility permission
export async function checkAccessibilityPermission(): Promise<boolean> {
  return invoke('check_accessibility_permission')
}

export async function requestAccessibilityPermission(): Promise<boolean> {
  return invoke('request_accessibility_permission')
}

export async function waitForAccessibilityPermission({
  timeoutMs = 60_000,
  intervalMs = 1_000,
}: {
  timeoutMs?: number
  intervalMs?: number
} = {}): Promise<boolean> {
  const deadline = Date.now() + timeoutMs

  while (true) {
    const trusted = await checkAccessibilityPermission()
    if (trusted || Date.now() >= deadline) return trusted
    await new Promise((resolve) => setTimeout(resolve, intervalMs))
  }
}

// Onboarding persistence via tauri-plugin-store
export async function loadOnboardingCompleted(): Promise<boolean> {
  try {
    const { load } = await import('@tauri-apps/plugin-store')
    const store = await load('settings.json')
    const val = await store.get<boolean>('onboarding_completed')
    return val === true
  } catch {
    return false
  }
}

export async function saveOnboardingCompleted(): Promise<void> {
  try {
    const { load } = await import('@tauri-apps/plugin-store')
    const store = await load('settings.json')
    await store.set('onboarding_completed', true)
  } catch (e) {
    console.error('Failed to persist onboarding state:', e)
  }
}

export function previewCueSound(preset: string): Promise<void> {
  return invoke('preview_cue_sound', { preset })
}

export function openRecordingsDir(): Promise<string> {
  return invoke('open_recordings_dir')
}

export function captureMouseButton(): Promise<number> {
  return invoke('capture_mouse_button')
}

export type LocalModelState =
  | { state: 'notDownloaded' }
  | { state: 'downloading'; stage: string; downloaded: number; total: number }
  | { state: 'ready' }
  | { state: 'failed'; reason: string }

/** Payload of `local-model:progress`: the model it belongs to, then its state. */
export type LocalModelProgress = LocalModelState & { model?: string }

// Without a model name the backend means the Qwen3 model, as it did before FireRed was added.
function invokeLocalModel(command: string, model?: string): Promise<LocalModelState> {
  return model ? invoke(command, { model }) : invoke(command)
}

export async function getLocalModelStatus(model?: string): Promise<LocalModelState> {
  return invokeLocalModel('get_local_model_status', model)
}

export async function startLocalModelDownload(model?: string): Promise<LocalModelState> {
  return invokeLocalModel('start_local_model_download', model)
}

export async function cancelLocalModelDownload(model?: string): Promise<LocalModelState> {
  return invokeLocalModel('cancel_local_model_download', model)
}

export async function deleteLocalModel(model?: string): Promise<LocalModelState> {
  return invokeLocalModel('delete_local_model', model)
}

export interface CreateVaultEntryInput {
  label: string
  username: string
  password?: string | null
  domain: string
  aliases: string
  pinned: boolean
}

export interface UpdateVaultEntryInput {
  id: number
  label: string
  username: string
  /** Omit or pass null to preserve existing encrypted password; pass '' to clear. */
  password?: string | null
  domain: string
  aliases: string
  pinned: boolean
}

export async function listVaultEntries(): Promise<
  import('../stores/appStore').VaultEntrySummary[]
> {
  return invoke('list_vault_entries')
}

export async function createVaultEntry(
  input: CreateVaultEntryInput,
): Promise<import('../stores/appStore').VaultEntrySummary> {
  return invoke('create_vault_entry', { input })
}

export async function updateVaultEntry(
  input: UpdateVaultEntryInput,
): Promise<import('../stores/appStore').VaultEntrySummary> {
  return invoke('update_vault_entry', { input })
}

export async function deleteVaultEntry(id: number): Promise<void> {
  return invoke('delete_vault_entry', { id })
}

export async function revealVaultPassword(id: number): Promise<string | null> {
  return invoke('reveal_vault_password', { id })
}

export async function fillVaultEntry(
  sessionId: number,
  entryId: number,
  field: import('../stores/appStore').VaultFieldKind,
): Promise<void> {
  return invoke('fill_vault_entry', {
    input: { session_id: sessionId, entry_id: entryId, field },
  })
}

export async function vaultTypeRawText(sessionId: number): Promise<void> {
  return invoke('vault_type_raw_text', { sessionId })
}

export async function dismissVaultPicker(sessionId?: number): Promise<void> {
  return invoke('dismiss_vault_picker', { sessionId: sessionId ?? null })
}

export async function setCapsuleBounds(
  x: number,
  y: number,
  width: number,
  height: number,
): Promise<void> {
  return invoke('set_capsule_bounds', { x, y, width, height })
}

export async function setCapsulePointerTracking(enabled: boolean): Promise<void> {
  return invoke('set_capsule_pointer_tracking', { enabled })
}
