import { motion } from 'framer-motion'

interface Props {
  checked: boolean
  onChange: (checked: boolean) => void
  label?: string
  ariaLabel?: string
  disabled?: boolean
}

export function Toggle({ checked, onChange, label, ariaLabel, disabled = false }: Props) {
  return (
    <label
      className={`inline-flex items-center gap-2.5 ${disabled ? 'cursor-not-allowed opacity-45' : 'cursor-pointer'}`}
    >
      <button
        type="button"
        role="switch"
        aria-label={ariaLabel}
        aria-checked={checked}
        disabled={disabled}
        onClick={(e) => {
          e.stopPropagation()
          onChange(!checked)
        }}
        className={`relative h-[18px] w-[32px] shrink-0 rounded-full border-none p-0 transition-colors duration-200 ${
          disabled ? 'cursor-not-allowed' : 'cursor-pointer'
        } ${checked ? 'bg-accent' : 'bg-[var(--color-switch-off)]'}`}
      >
        <motion.div
          className={`absolute top-[2px] w-[14px] h-[14px] rounded-full shadow-[0_1px_2px_rgba(0,0,0,0.22)] ${
            checked ? 'bg-on-accent' : 'bg-white'
          }`}
          animate={{ left: checked ? 16 : 2 }}
          transition={{ type: 'spring', stiffness: 540, damping: 34 }}
        />
      </button>
      {label && <span className="text-[13px] font-[480] text-text-primary">{label}</span>}
    </label>
  )
}
