import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import type { useLocalModel } from '../../hooks/useLocalModel'

export function LocalModelCard({
  model,
  beforeStart,
  variant = 'qwen3',
  selected,
  onSelect,
}: {
  model: ReturnType<typeof useLocalModel>
  beforeStart?: () => Promise<void>
  /** Which model the card describes; the texts differ, the download controls do not. */
  variant?: 'qwen3' | 'firered'
  /** Whether the dictation uses this model. Leave unset to hide the choice. */
  selected?: boolean
  onSelect?: () => void
}) {
  const { t } = useTranslation()
  // The Qwen3 texts keep their original keys; FireRed's live under `localModel.firered`.
  const text = (key: string) =>
    t(variant === 'firered' ? `localModel.firered.${key}` : `localModel.${key}`)
  const [confirming, setConfirming] = useState(false)
  const { state, supported, busy, error } = model
  const reason = error || (state?.state === 'failed' ? state.reason : '')
  const lower = reason.toLowerCase()
  const errorKey = /checksum|size mismatch/.test(lower)
    ? 'incomplete'
    : /disk space|no space|out of space/.test(lower)
      ? 'space'
      : /mirror|https/.test(lower)
        ? 'invalidMirror'
        : /network|timeout|timed out|http|connection/.test(lower)
          ? 'network'
          : /already downloading/.test(lower)
            ? 'alreadyDownloading'
            : 'failed'
  const stages: Record<string, string> = {
    model: 'model',
    verifying: 'verifying',
    vad: 'vad',
    installing: 'installing',
  }
  const status = state?.state ?? 'loading'
  return (
    <section className="border border-border rounded-[10px] px-3 py-3 space-y-2 text-[13px]">
      <h3 className="font-medium text-text-primary">{text('title')}</h3>
      <p className="text-text-secondary">{text('description')}</p>
      <p className="text-text-tertiary text-[12px]">{text('size')}</p>
      <p className="text-text-tertiary text-[12px]">{text('source')}</p>
      <p role="status">{t(`localModel.status.${supported ? status : 'unsupported'}`)}</p>
      {state?.state === 'downloading' && (
        <div className="space-y-1">
          <p>{t(`localModel.stages.${stages[state.stage] ?? 'model'}`)}</p>
          <div
            role="progressbar"
            aria-label={t('localModel.status.downloading')}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={
              state.total ? Math.min(100, Math.round((state.downloaded / state.total) * 100)) : 0
            }
            className="h-2 rounded-full bg-bg-tertiary overflow-hidden"
          >
            <div
              className="h-full bg-accent"
              style={{
                width: `${state.total ? Math.min(100, (state.downloaded / state.total) * 100) : 0}%`,
              }}
            />
          </div>
          <p className="text-text-secondary text-[12px]">
            {t('localModel.downloaded', {
              downloaded: (state.downloaded / 1000000).toFixed(1),
              total: (state.total / 1000000).toFixed(1),
            })}
          </p>
        </div>
      )}
      {reason && (
        <div role="alert" className="text-error text-[12px]">
          {t(`localModel.errors.${errorKey}`)}
          {errorKey === 'failed' && <p className="text-text-tertiary">{reason}</p>}
        </div>
      )}
      {supported && state && (state.state === 'notDownloaded' || state.state === 'failed') && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void model.start(beforeStart)}
          className="px-3 py-1.5 rounded-[8px] bg-accent text-on-accent disabled:opacity-50"
        >
          {t(state.state === 'failed' ? 'localModel.retry' : 'localModel.download')}
        </button>
      )}
      {state?.state === 'downloading' && (
        <button
          type="button"
          disabled={busy}
          onClick={() => void model.cancel()}
          className="px-3 py-1.5 rounded-[8px] border border-border disabled:opacity-50"
        >
          {t('localModel.cancel')}
        </button>
      )}
      {state?.state === 'ready' && onSelect && (
        <div>
          {selected ? (
            <p role="status" className="text-success">
              {t('localModel.inUse')}
            </p>
          ) : (
            <button
              type="button"
              disabled={busy}
              onClick={onSelect}
              className="px-3 py-1.5 rounded-[8px] bg-accent text-on-accent disabled:opacity-50"
            >
              {t('localModel.use')}
            </button>
          )}
        </div>
      )}
      {state?.state === 'ready' && (
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              if (!confirming) setConfirming(true)
              else {
                setConfirming(false)
                void model.remove()
              }
            }}
            className="px-3 py-1.5 rounded-[8px] border border-border disabled:opacity-50"
          >
            {confirming ? text('confirmDelete') : t('localModel.delete')}
          </button>
          {confirming && (
            <button
              type="button"
              onClick={() => setConfirming(false)}
              className="text-text-secondary underline"
            >
              {t('localModel.cancel')}
            </button>
          )}
        </div>
      )}
    </section>
  )
}
