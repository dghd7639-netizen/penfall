import { useId } from 'react'
import { motion } from 'framer-motion'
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
  const gliderId = useId()
  const activeOption = STYLE_OPTIONS.find((opt) => opt.id === value) ?? STYLE_OPTIONS[1]

  return (
    <div className="space-y-2.5 pt-1 pb-2">
      <div
        role="radiogroup"
        aria-label={t('settings.polishStyle')}
        className="grid grid-cols-2 sm:grid-cols-4 gap-0.5 rounded-[9px] bg-bg-secondary p-[2.5px]"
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
              className={`relative rounded-[7px] border-none bg-transparent px-2.5 py-2 text-center cursor-pointer transition-colors ${
                selected ? 'text-text-primary' : 'text-text-secondary hover:text-text-primary'
              }`}
            >
              {selected && (
                <motion.span
                  layoutId={`polish-style-glider-${gliderId}`}
                  aria-hidden="true"
                  transition={{ type: 'spring', stiffness: 480, damping: 34 }}
                  className="absolute inset-0 rounded-[7px] bg-bg-elevated shadow-[var(--shadow-segment)]"
                />
              )}
              <span className="relative z-10 block text-[12px] font-medium leading-snug">
                {t(opt.nameKey)}
              </span>
              <span className="relative z-10 block text-[10.5px] text-text-tertiary mt-0.5 leading-snug">
                {t(opt.tagKey)}
              </span>
            </button>
          )
        })}
      </div>

      <div className="rounded-[10px] bg-bg-secondary px-3.5 py-2.5 text-[12px] space-y-1">
        <p className="text-[11.5px] text-text-tertiary leading-relaxed">
          {t('settings.stylePreviewRaw')}
        </p>
        <motion.p
          key={activeOption.id}
          initial={{ opacity: 0, y: 2 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.16, ease: 'easeOut' }}
          className="text-[12.5px] font-[480] text-text-primary leading-relaxed"
        >
          {t(activeOption.previewKey)}
        </motion.p>
      </div>
    </div>
  )
}
