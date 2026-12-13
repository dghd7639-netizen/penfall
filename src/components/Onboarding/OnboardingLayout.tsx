import { X } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { StepIndicator } from './StepIndicator'

interface Props {
  step: number
  totalSteps: number
  title: string
  subtitle?: string
  canNext: boolean
  canBack: boolean
  nextLabel?: string
  onNext: () => void
  onBack: () => void
  onSkip?: () => void
  children: React.ReactNode
}

export function OnboardingLayout({
  step,
  totalSteps,
  title,
  subtitle,
  canNext,
  canBack,
  nextLabel,
  onNext,
  onBack,
  onSkip,
  children,
}: Props) {
  const { t } = useTranslation()
  const handleClose = () => {
    import('@tauri-apps/api/core')
      .then(({ invoke }) => invoke('plugin:process|exit', { code: 0 }))
      .catch(() => {})
  }

  return (
    <div className="w-full h-full bg-[var(--color-bg-canvas)] text-text-primary flex flex-col">
      {/* macOS overlay traffic-light clearance + drag region */}
      <div className="h-9 flex items-center justify-end px-3 shrink-0" data-tauri-drag-region>
        <button
          type="button"
          onClick={handleClose}
          className="p-1.5 rounded-[6px] hover:bg-bg-tertiary transition-colors bg-transparent border-none cursor-pointer text-text-tertiary hover:text-text-primary"
          aria-label={t('onboarding.layout.close')}
        >
          <X size={14} />
        </button>
      </div>

      {/* Step Indicator */}
      <div className="flex items-center justify-between pt-1 px-8 shrink-0">
        <div className="w-16" />
        <StepIndicator total={totalSteps} current={step} />
        {onSkip ? (
          <button
            type="button"
            onClick={onSkip}
            className="w-16 text-right text-[12px] text-text-tertiary hover:text-text-primary bg-transparent border-none cursor-pointer transition-colors"
          >
            {t('onboarding.layout.skip')}
          </button>
        ) : (
          <div className="w-16" />
        )}
      </div>

      {/* Title */}
      <div className="text-center px-8 pt-4 pb-4 shrink-0">
        <h1 className="text-[20px] font-semibold tracking-tight text-text-primary">{title}</h1>
        {subtitle && <p className="text-[12.5px] text-text-secondary mt-1">{subtitle}</p>}
      </div>

      {/* Content inside widened Swiss native card */}
      <div className="flex-1 overflow-y-auto px-8">
        <div className="max-w-[460px] mx-auto pb-6">
          <div className="rounded-[12px] border border-border bg-bg-primary p-5 shadow-[0_1px_2px_rgba(0,0,0,0.03)]">
            {children}
          </div>
        </div>
      </div>

      {/* Footer Navigation */}
      <div className="max-w-[524px] w-full mx-auto flex items-center justify-between px-8 py-4 shrink-0">
        <button
          type="button"
          onClick={onBack}
          disabled={!canBack}
          className="px-3.5 py-2 rounded-[8px] text-[13px] text-text-secondary hover:text-text-primary hover:bg-bg-tertiary/60 bg-transparent border-none cursor-pointer disabled:opacity-0 disabled:cursor-default transition-colors"
        >
          {t('onboarding.layout.back')}
        </button>
        <button
          type="button"
          onClick={onNext}
          disabled={!canNext}
          className="px-5 py-2 text-[13px] font-medium text-on-accent bg-accent rounded-[9px] border-none cursor-pointer hover:bg-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors"
        >
          {nextLabel}
        </button>
      </div>
    </div>
  )
}
