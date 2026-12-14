import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { HistoryEntry } from '../../stores/appStore'

interface CreateCorrectionDialogProps {
  entry: HistoryEntry
  onCancel: () => void
  onSave: (pattern: string, replacement: string) => Promise<void>
}

function canPrefill(value: string) {
  const length = Array.from(value.trim()).length
  return length > 0 && length <= 120
}

function clampCorrectionText(value: string) {
  return Array.from(value).slice(0, 120).join('')
}

export function CreateCorrectionDialog({ entry, onCancel, onSave }: CreateCorrectionDialogProps) {
  const { t } = useTranslation()
  const canUseSource = canPrefill(entry.raw_text) && canPrefill(entry.polished_text)
  const [pattern, setPattern] = useState(canUseSource ? entry.raw_text.trim() : '')
  const [replacement, setReplacement] = useState(canUseSource ? entry.polished_text.trim() : '')
  const [saving, setSaving] = useState(false)
  const patternRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    patternRef.current?.focus()
  }, [])

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || saving) return
      event.preventDefault()
      onCancel()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [onCancel, saving])

  const save = async () => {
    const nextPattern = pattern.trim()
    const nextReplacement = replacement.trim()
    if (!nextPattern || !nextReplacement) return
    setSaving(true)
    try {
      await onSave(nextPattern, nextReplacement)
    } finally {
      setSaving(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/25 dark:bg-black/45 backdrop-blur-[2px] px-5">
      <div className="fixed inset-0" onClick={saving ? undefined : onCancel} />
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t('history.createCorrection')}
        className="relative z-10 w-full max-w-[420px] rounded-[14px] bg-[var(--color-popover)] backdrop-blur-xl shadow-[var(--shadow-popover)]"
      >
        <div className="border-b border-border px-4 py-3.5">
          <h3 className="text-[14px] font-semibold tracking-tight text-text-primary">
            {t('history.createCorrection')}
          </h3>
        </div>
        <div className="space-y-3 px-4 py-3.5">
          <label className="block text-[11.5px] font-medium text-text-secondary">
            {t('dictionary.wrongPhrase')}
            <input
              ref={patternRef}
              value={pattern}
              onChange={(event) => setPattern(clampCorrectionText(event.target.value))}
              className="mt-1.5 w-full rounded-[8px] border border-border bg-bg-secondary/75 px-3 py-2 text-[13px] text-text-primary outline-none transition-all focus:bg-bg-primary focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08]"
            />
          </label>
          <label className="block text-[11.5px] font-medium text-text-secondary">
            {t('dictionary.correctPhrase')}
            <input
              value={replacement}
              onChange={(event) => setReplacement(clampCorrectionText(event.target.value))}
              className="mt-1.5 w-full rounded-[8px] border border-border bg-bg-secondary/75 px-3 py-2 text-[13px] text-text-primary outline-none transition-all focus:bg-bg-primary focus:border-[var(--color-border-strong)] focus:ring-2 focus:ring-black/[0.05] dark:focus:ring-white/[0.08]"
            />
          </label>
        </div>
        <div className="flex justify-end gap-2 border-t border-border px-4 py-3">
          <button
            type="button"
            onClick={onCancel}
            disabled={saving}
            className="rounded-[8px] border-none bg-bg-secondary px-3 py-1.5 text-[12px] font-medium text-text-secondary cursor-pointer hover:bg-bg-tertiary hover:text-text-primary transition-colors disabled:opacity-50"
          >
            {t('common.cancel')}
          </button>
          <button
            type="button"
            onClick={() => void save()}
            disabled={!pattern.trim() || !replacement.trim() || saving}
            className="rounded-[8px] border-none bg-accent px-3.5 py-1.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors disabled:opacity-40"
          >
            {t('history.saveCorrection')}
          </button>
        </div>
      </div>
    </div>
  )
}
