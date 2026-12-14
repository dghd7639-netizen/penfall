import { useEffect } from 'react'
import { useTranslation } from 'react-i18next'
import type { DictionaryImportReport } from '../../lib/tauri'

interface DictionaryImportDialogProps {
  fileName: string
  report: DictionaryImportReport
  committing: boolean
  onCancel: () => void
  onConfirm: () => void
}

export function DictionaryImportDialog({
  fileName,
  report,
  committing,
  onCancel,
  onConfirm,
}: DictionaryImportDialogProps) {
  const { t } = useTranslation()

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || committing) return
      event.preventDefault()
      onCancel()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [committing, onCancel])

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/25 dark:bg-black/45 backdrop-blur-[2px] px-5">
      <div className="fixed inset-0" onClick={committing ? undefined : onCancel} />
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t('dictionary.importTitle')}
        className="relative z-10 w-full max-w-[420px] rounded-[14px] bg-[var(--color-popover)] backdrop-blur-xl shadow-[var(--shadow-popover)]"
      >
        <div className="border-b border-border px-4 py-3.5">
          <h3 className="text-[14px] font-semibold tracking-tight text-text-primary">
            {t('dictionary.importTitle')}
          </h3>
          <p className="mt-0.5 truncate text-[11px] text-text-tertiary">{fileName}</p>
        </div>
        <div className="grid grid-cols-3 gap-2.5 px-4 py-3.5 text-center">
          <div className="rounded-[8px] bg-bg-secondary/75 py-2.5">
            <p className="text-[16px] font-semibold tabular-nums text-text-primary">
              {report.accepted}
            </p>
            <p className="text-[11px] text-text-tertiary mt-0.5">
              {t('dictionary.importAccepted')}
            </p>
          </div>
          <div className="rounded-[8px] bg-bg-secondary/75 py-2.5">
            <p className="text-[16px] font-semibold tabular-nums text-text-primary">
              {report.skippedDuplicates}
            </p>
            <p className="text-[11px] text-text-tertiary mt-0.5">
              {t('dictionary.importDuplicates')}
            </p>
          </div>
          <div className="rounded-[8px] bg-bg-secondary/75 py-2.5">
            <p className="text-[16px] font-semibold tabular-nums text-text-primary">
              {report.skippedInvalid}
            </p>
            <p className="text-[11px] text-text-tertiary mt-0.5">{t('dictionary.importInvalid')}</p>
          </div>
        </div>
        {report.errors.length > 0 && (
          <div className="mx-4 max-h-28 overflow-y-auto border-y border-border py-1.5">
            {report.errors.slice(0, 20).map((error) => (
              <p
                key={`${error.row}-${error.code}`}
                className="py-0.5 text-[11px] text-text-secondary"
              >
                {t('dictionary.importRowError', { row: error.row, code: error.code })}
              </p>
            ))}
          </div>
        )}
        <div className="flex justify-end gap-2 border-t border-border px-4 py-3">
          <button
            type="button"
            onClick={onCancel}
            disabled={committing}
            className="rounded-[8px] border-none bg-bg-secondary px-3 py-1.5 text-[12px] font-medium text-text-secondary cursor-pointer hover:bg-bg-tertiary hover:text-text-primary transition-colors disabled:opacity-50"
          >
            {t('common.cancel')}
          </button>
          <button
            type="button"
            autoFocus
            onClick={onConfirm}
            disabled={report.accepted === 0 || committing}
            className="rounded-[8px] border-none bg-accent px-3.5 py-1.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors disabled:opacity-40"
          >
            {t('dictionary.confirmImport')}
          </button>
        </div>
      </div>
    </div>
  )
}
