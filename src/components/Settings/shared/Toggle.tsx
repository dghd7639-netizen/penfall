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
      className={`flex items-center gap-2.5 ${disabled ? 'cursor-not-allowed opacity-50' : 'cursor-pointer'}`}
    >
      <button
        type="button"
        role="switch"
        aria-label={ariaLabel}
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className={`relative h-[22px] w-[38px] shrink-0 rounded-full border transition-colors duration-200 ${
          disabled ? 'cursor-not-allowed' : 'cursor-pointer'
        } ${checked ? 'bg-accent border-accent' : 'bg-bg-tertiary border-border'}`}
      >
        <motion.div
          className={`absolute top-[1px] w-[18px] h-[18px] rounded-full shadow-sm ${
            checked ? 'bg-on-accent' : 'bg-white'
          }`}
          animate={{ left: checked ? 17 : 1 }}
          transition={{ type: 'spring', stiffness: 520, damping: 32 }}
        />
      </button>
      {label && <span className="text-[13px] text-text-primary">{label}</span>}
    </label>
  )
}
