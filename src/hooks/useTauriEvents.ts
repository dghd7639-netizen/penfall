import { useEffect } from 'react'
import { listen } from '@tauri-apps/api/event'
import { useTranslation } from 'react-i18next'
import i18n from '../i18n'
import { useAppStore } from '../stores/appStore'
import { useAuthStore } from '../stores/authStore'
import type {
  AppConfig,
  ContextProfileSummary,
  InsertResult,
  LearnedCorrection,
  PipelineState,
  RecordingDeadlineSnapshot,
  VaultPickerPayload,
  VoiceMode,
} from '../stores/appStore'
import { getCorrectionRules, getHistory } from '../lib/tauri'
import { toast } from '../components/toast-service'
import { capsuleErrorKeyFromPayload, type PipelineErrorPayload } from '../lib/capsuleError'
import { invalidateCloudSessionOnce } from '../lib/cloud-session'
import {
  managedCloudIncidentFromPipelineError,
  useCloudServiceStore,
} from '../stores/cloudServiceStore'

type Unlisten = () => void | Promise<void>

interface RecordingDeadlineNotice {
  sessionId: number
  recordingKind: 'dictation' | 'ask'
  secondsRemaining?: number
  effectiveMaxSeconds: number
  providerId: string
  explanationKey: string
}

function formatDeadlineDuration(seconds: number, t: ReturnType<typeof useTranslation>['t']) {
  if (seconds === 60) return t('recordingLimits.durationMinute', { count: 1 })
  if (seconds > 0 && seconds % 60 === 0) {
    return t('recordingLimits.durationMinutes', { count: seconds / 60 })
  }
  return t('recordingLimits.durationSeconds', { count: seconds })
}

function safeUnlisten(unlisten: Unlisten) {
  try {
    Promise.resolve(unlisten()).catch(() => {})
  } catch {
    // Dev HMR can leave Tauri listener handles stale.
  }
}

export function useTauriEvents() {
  const { t } = useTranslation()
  const {
    setAudioVolume,
    setPartialTranscript,
    setFinalTranscript,
    appendPolishedChunk,
    setPipelineState,
    setRecordingDeadline,
    setActiveVoiceMode,
    setTargetApp,
    setLastInsertResult,
    setLastContext,
    setPipelineError,
    setAccessibilityTrusted,
    setHistory,
    applyPersistedConfigPatch,
    setHotkeyRegistrationError,
  } = useAppStore()

  useEffect(() => {
    let cancelled = false
    let managedRunActive = false
    const unlisteners: Unlisten[] = []

    function addListener<T>(event: string, handler: (payload: T) => void) {
      listen<T>(event, (e) => handler(e.payload))
        .then((unlisten) => {
          if (cancelled) {
            safeUnlisten(unlisten)
          } else {
            unlisteners.push(unlisten)
          }
        })
        .catch((err) => {
          console.error(`Failed to register listener for "${event}":`, err)
        })
    }

    addListener<number>('audio:volume', setAudioVolume)
    addListener<string>('stt:partial', setPartialTranscript)
    addListener<string>('stt:final', setFinalTranscript)
    addListener<string>('llm:chunk', appendPolishedChunk)
    const refreshCorrectionRules = () => {
      getCorrectionRules()
        .then(useAppStore.getState().setCorrectionRules)
        .catch((err) => console.error('Failed to refresh correction rules:', err))
    }
    addListener<LearnedCorrection[]>('dictionary:learned', (corrections) => {
      // Queue behind any notice still showing; each correction gets its own capsule.
      const { learnedCorrections, setLearnedCorrections } = useAppStore.getState()
      const queued = new Set(learnedCorrections.map((c) => c.id))
      setLearnedCorrections([
        ...learnedCorrections,
        ...corrections.filter((c) => !queued.has(c.id)),
      ])
      refreshCorrectionRules()
    })
    addListener<null>('dictionary:changed', refreshCorrectionRules)
    addListener<{
      stt_ms: number
      llm_ms: number
      total_ms: number
      recording_ms: number | null
      polish_skipped?: boolean
    }>('pipeline:timing', (timing) => {
      useAppStore.getState().addTiming({
        sttMs: timing.stt_ms,
        llmMs: timing.llm_ms,
        outputMs: Math.max(0, timing.total_ms - timing.stt_ms - timing.llm_ms),
        totalMs: timing.total_ms,
        recordingMs: timing.recording_ms,
        polishSkipped: timing.polish_skipped ?? false,
        at: Date.now(),
      })
    })
    addListener<PipelineState>('pipeline:state', (state) => {
      setPipelineState(state)
      if (state === 'preparing' || state === 'recording' || state === 'ask_recording') {
        useAppStore.getState().setLearnedCorrections([])
        // The rescued text is still in History; a new run takes the capsule back.
        useAppStore.getState().setRescue(null)
        useAppStore.getState().setVaultPicker(null)
      }
      if (state === 'preparing' || state === 'recording' || state === 'ask_recording') {
        const config = useAppStore.getState().config
        managedRunActive =
          config.stt_provider === 'cloud' ||
          (config.polish_enabled && config.llm_provider === 'cloud')
      }
      if (state === 'preparing' || state === 'idle') {
        setRecordingDeadline(null)
      }
      if (state === 'preparing' || state === 'recording' || state === 'ask_recording') {
        // Clear any previous error when starting a new pipeline run
        setPipelineError(null)
        useCloudServiceStore.getState().clearIncident()
      }
      if (state === 'idle') {
        // Don't clear pipelineError here — CapsuleError auto-resets after 2.5s.
        // Clearing here would swallow errors from failed start() calls that
        // transition Recording → Idle in rapid succession.
        getHistory(200, 0)
          .then(setHistory)
          .catch((err) => {
            console.error('Failed to refresh history:', err)
          })
        if (managedRunActive && useAuthStore.getState().user) {
          // The managed request has already completed, so this read cannot add
          // stop-to-output latency and Neon is already awake from real usage.
          void useAuthStore.getState().refreshSubscription()
        }
        managedRunActive = false
      }
    })
    addListener<RecordingDeadlineSnapshot>('recording:deadline', setRecordingDeadline)
    addListener<RecordingDeadlineNotice>('recording:deadline-warning', (payload) => {
      toast(
        t('recordingLimits.deadlineWarning', {
          seconds: payload.secondsRemaining ?? 10,
        }),
        'info',
      )
    })
    addListener<RecordingDeadlineNotice>('recording:deadline-reached', (payload) => {
      toast(
        t('recordingLimits.deadlineReached', {
          duration: formatDeadlineDuration(payload.effectiveMaxSeconds, t),
          reason: t(payload.explanationKey),
        }),
        'info',
      )
    })
    addListener<VoiceMode | null>('pipeline:voice_mode', setActiveVoiceMode)
    addListener<string>('pipeline:target_app', setTargetApp)
    addListener<InsertResult>('pipeline:insert_result', setLastInsertResult)
    addListener<ContextProfileSummary>('pipeline:context', setLastContext)
    addListener<PipelineErrorPayload>('pipeline:error', (payload) => {
      const capsuleErrorKey = capsuleErrorKeyFromPayload(payload)
      setPipelineError(t(`capsule.errors.${capsuleErrorKey}`))
      if (capsuleErrorKey === 'accessibility_required') {
        setAccessibilityTrusted(false)
      }
      const incident = managedCloudIncidentFromPipelineError(payload, useAppStore.getState().config)
      if (incident) useCloudServiceStore.getState().setIncident(incident)
    })
    addListener<string>('pipeline:rescue', (text) => {
      // The rescue capsule replaces the error, keeping it as the reason.
      const { pipelineError, setRescue } = useAppStore.getState()
      setRescue({ text, reason: pipelineError })
      setPipelineError(null)
    })
    addListener<{
      durationMs: number
      reason?: string | null
      partialText?: string | null
      hasLocalFallback: boolean
    }>('pipeline:audio_recovery', (payload) => {
      const { pipelineError, setRescue } = useAppStore.getState()
      setRescue({
        text: payload.partialText ?? '',
        reason: payload.reason ?? pipelineError,
        audioRecovery: {
          durationMs: payload.durationMs,
          hasLocalFallback: payload.hasLocalFallback,
        },
      })
      setPipelineError(null)
    })
    addListener<void>('pipeline:audio_recovery_cleared', () => {
      const { rescue, setRescue } = useAppStore.getState()
      if (rescue?.audioRecovery) {
        setRescue(null)
      }
    })
    addListener<VaultPickerPayload>('vault:picker', (payload) => {
      const store = useAppStore.getState()
      store.setContextMenuOpen(false)
      store.setTranslationTargetMenuOpen(false)
      store.setRescue(null)
      store.setPipelineError(null)
      store.setVaultPicker(payload)
    })
    addListener<void>('vault:picker_closed', () => {
      useAppStore.getState().setVaultPicker(null)
    })
    addListener<{ code: string; details?: string }>('pipeline:warning', (payload) => {
      const message = t(`errors.${payload.code}`, { details: payload.details ?? '' })
      toast(message, 'info')
    })
    addListener<string>('hotkey:registration-failed', (payload) => {
      setHotkeyRegistrationError(payload)
    })
    addListener<void>('hotkey:registration-recovered', () => {
      setHotkeyRegistrationError(null)
    })
    addListener<void>('auth:session-invalid', () => {
      void invalidateCloudSessionOnce().catch((error) => {
        console.error('Failed to invalidate cloud session:', error)
      })
    })
    addListener<Partial<AppConfig>>('config:patch', (patch) => {
      applyPersistedConfigPatch(patch)
      if (patch.ui_language) {
        i18n.changeLanguage(patch.ui_language)
        localStorage.setItem('ui_language', patch.ui_language)
      }
    })

    addListener<void>('tray:settings', () => {
      window.location.hash = '#/settings'
    })
    addListener<void>('tray:history', () => {
      window.location.hash = '#/history'
    })
    addListener<string>('navigate', (hash) => {
      window.location.hash = hash
    })
    addListener<void>('tray:about', () => {
      window.location.hash = '#/settings?pane=about'
    })

    return () => {
      cancelled = true
      unlisteners.forEach(safeUnlisten)
    }
  }, [
    setAudioVolume,
    setPartialTranscript,
    setFinalTranscript,
    appendPolishedChunk,
    setPipelineState,
    setRecordingDeadline,
    setActiveVoiceMode,
    setTargetApp,
    setLastInsertResult,
    setLastContext,
    setPipelineError,
    setAccessibilityTrusted,
    setHistory,
    applyPersistedConfigPatch,
    setHotkeyRegistrationError,
    t,
  ])
}
