import { useTranslation } from 'react-i18next'
import type { PolishStyle } from '../../stores/appStore'

const STYLE_OPTIONS: Array<{
  id: PolishStyle
  nameKey: string
  tagKey: string
  previewKey: string
}> = [
  {
    id: 'minimal',
    nameKey: 'settings.polishStyleMinimal',
    tagKey: 'settings.styleMinimalTag',
    previewKey: 'settings.stylePreviewMinimal',
  },
  {
    id: 'clean',
    nameKey: 'settings.polishStyleClean',
    tagKey: 'settings.styleCleanTag',
    previewKey: 'settings.stylePreviewClean',
  },
  {
    id: 'structured',
    nameKey: 'settings.polishStyleStructured',
    tagKey: 'settings.styleStructuredTag',
    previewKey: 'settings.stylePreviewStructured',
  },
  {
    id: 'professional',
    nameKey: 'settings.polishStyleProfessional',
    tagKey: 'settings.styleProfessionalTag',
    previewKey: 'settings.stylePreviewProfessional',
  },
]

export function PolishStylePicker({
  value,
  onChange,
}: {
  value: PolishStyle
  onChange: (style: PolishStyle) => void
}) {
  const { t } = useTranslation()
  const activeOption = STYLE_OPTIONS.find((opt) => opt.id === value) ?? STYLE_OPTIONS[1]

  return (
    <div className="space-y-3">
      <div
        role="radiogroup"
        aria-label={t('settings.polishStyle')}
        className="grid grid-cols-2 sm:grid-cols-4 gap-2"
      >
        {STYLE_OPTIONS.map((opt) => {
          const selected = value === opt.id
          return (
            <button
              key={opt.id}
              type="button"
              role="radio"
              aria-checked={selected}
              onClick={() => onChange(opt.id)}
              className={`rounded-[9px] border px-3 py-2.5 text-left cursor-pointer transition-all ${
                selected
                  ? 'border-[1.5px] border-border-focus bg-bg-primary shadow-[0_2px_8px_rgba(0,0,0,0.05)]'
                  : 'border-border bg-bg-secondary/60 hover:border-[var(--color-border-strong)] hover:bg-bg-secondary'
              }`}
            >
              <span className="block text-[12.5px] font-semibold text-text-primary leading-snug">
                {t(opt.nameKey)}
              </span>
              <span className="block text-[11px] text-text-tertiary mt-0.5 leading-snug">
                {t(opt.tagKey)}
              </span>
            </button>
          )
        })}
      </div>

      <div className="rounded-[9px] border border-dashed border-[var(--color-border-strong)] bg-bg-secondary/50 px-3 py-2.5 text-[12px] space-y-1">
        <p className="text-text-tertiary line-through leading-relaxed">
          {t('settings.stylePreviewRaw')}
        </p>
        <p className="font-medium text-text-primary leading-relaxed">
          {t(activeOption.previewKey)}
        </p>
      </div>
    </div>
  )
}
