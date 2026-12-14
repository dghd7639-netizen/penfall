import { useEffect, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { RotateCcw } from 'lucide-react'
import { writeText } from '@tauri-apps/plugin-clipboard-manager'
import { dismissLastAudio, retryLastAudio } from '../../lib/tauri'
import { useAppStore } from '../../stores/appStore'
import type { DictationRescue } from '../../stores/appStore'

export const RESCUE_COPIED_MS = 1200

function dismissRescue(clearAudioRecovery = false) {
  const { setRescue, setPipelineError } = useAppStore.getState()
  setRescue(null)
  // An error that arrived while the rescue was showing is stale by now.
  setPipelineError(null)
  if (clearAudioRecovery) {
    void dismissLastAudio().catch(() => {})
  }
}

/**
 * Shown when a dictation did not make it into the target app or when speech
 * recognition failed while the captured audio was preserved for one-click retry.
 */
export function CapsuleRescue() {
  const rescue = useAppStore((s) => s.rescue)
  if (!rescue) return null
  const key = `${rescue.text}|${rescue.audioRecovery?.durationMs ?? ''}`
  // Keyed so a newer rescue starts with a fresh copy/retry state.
  return <RescueNotice key={key} rescue={rescue} />
}

function RescueNotice({ rescue }: { rescue: DictationRescue }) {
  const { t } = useTranslation()
  const [copied, setCopied] = useState(false)
  const [copyFailed, setCopyFailed] = useState(false)
  const [retrying, setRetrying] = useState(false)

  const audioRecovery = rescue.audioRecovery
  const hasText = rescue.text.trim().length > 0

  useEffect(() => {
    if (!copied) return
    const timer = setTimeout(() => dismissRescue(false), RESCUE_COPIED_MS)
    return () => clearTimeout(timer)
  }, [copied])

  const handleCopy = async (e: React.MouseEvent) => {
    e.stopPropagation()
    try {
      await writeText(rescue.text)
      setCopied(true)
    } catch (err) {
      console.error('Failed to copy rescued dictation:', err)
      setCopyFailed(true)
    }
  }

  const handleRetry = async (e: React.MouseEvent) => {
    e.stopPropagation()
    if (retrying) return
    setRetrying(true)
    // Clear rescue banner immediately so the capsule transitions into the
    // transcribing progress state while retry runs.
    const { setRescue, setPipelineError } = useAppStore.getState()
    setRescue(null)
    setPipelineError(null)
    try {
      await retryLastAudio(false)
    } catch (err) {
      console.error('Failed to retry rescued audio:', err)
      setPipelineError(t('capsule.errors.stt_failed'))
    }
  }

  const handleDismiss = (e: React.MouseEvent) => {
    e.stopPropagation()
    dismissRescue(Boolean(audioRecovery))
  }

  const stopPointerPropagation = (e: React.PointerEvent) => {
    e.stopPropagation()
  }

  if (copied) {
    return (
      <div className="relative z-10 flex items-center justify-center h-9 px-3.5">
        <p className="text-[12px] text-white/90">{t('capsule.rescueCopied')}</p>
      </div>
    )
  }

  const savedSeconds = audioRecovery ? Math.max(1, Math.round(audioRecovery.durationMs / 1000)) : 0
  const labelText = hasText
    ? rescue.text.replace(/\s+/g, ' ')
    : t('capsule.rescueAudioSaved', { seconds: savedSeconds })

  return (
    <div
      className="relative z-10 flex items-center gap-1.5 h-9 pl-3.5 pr-1"
      title={
        rescue.reason ?? (audioRecovery ? t('capsule.rescueAudioHint') : t('capsule.rescueHint'))
      }
    >
      <span
        className={`w-2 h-2 rounded-full flex-shrink-0 ${
          audioRecovery
            ? 'bg-amber-400 shadow-[0_0_6px_rgba(251,191,36,0.55)]'
            : 'bg-[var(--color-error)]'
        }`}
      />
      <p className="flex-1 min-w-0 truncate text-[12px] text-white/90">{labelText}</p>
      {audioRecovery && (
        <button
          onPointerDown={stopPointerPropagation}
          onPointerUp={stopPointerPropagation}
          onClick={(e) => void handleRetry(e)}
          disabled={retrying}
          className="inline-flex items-center gap-1 shrink-0 h-7 px-2.5 rounded-full text-[11.5px] font-medium text-white bg-white/18 hover:bg-white/28 active:scale-95 transition-all border-none cursor-pointer disabled:opacity-50 focus-visible:outline-2 focus-visible:outline-white"
        >
          <RotateCcw size={11} aria-hidden="true" />
          {t('capsule.rescueRetry')}
        </button>
      )}
      {hasText && (
        <button
          onPointerDown={stopPointerPropagation}
          onPointerUp={stopPointerPropagation}
          onClick={(e) => void handleCopy(e)}
          className="shrink-0 h-7 px-2.5 rounded-full text-[11.5px] text-white bg-white/14 hover:bg-white/24 active:scale-95 transition-all border-none cursor-pointer focus-visible:outline-2 focus-visible:outline-white"
        >
          {copyFailed ? t('capsule.rescueCopyFailed') : t('capsule.rescueCopy')}
        </button>
      )}
      <button
        onPointerDown={stopPointerPropagation}
        onPointerUp={stopPointerPropagation}
        onClick={handleDismiss}
        aria-label={t('capsule.rescueDismiss')}
        className="shrink-0 w-7 h-7 rounded-full text-[14px] leading-none text-white/70 hover:text-white hover:bg-white/15 bg-transparent border-none cursor-pointer focus-visible:outline-2 focus-visible:outline-white"
      >
        ×
      </button>
    </div>
  )
}
