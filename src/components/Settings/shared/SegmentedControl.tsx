import { useId } from 'react'
import { motion } from 'framer-motion'

interface Props {
  options: { value: string; label: string }[]
  value: string
  onChange: (value: string) => void
  compact?: boolean
}

export function SegmentedControl({ options, value, onChange, compact = false }: Props) {
  const id = useId()

  return (
    <div className="flex bg-bg-secondary rounded-[8px] p-[2.5px] gap-0.5">
      {options.map((opt) => (
        <button
          key={opt.value}
          type="button"
          onClick={() => onChange(opt.value)}
          className={`relative flex-1 ${
            compact ? 'px-2.5 py-[4px] text-[12px]' : 'px-3 py-[5px] text-[12px]'
          } rounded-[6px] border-none cursor-pointer transition-colors whitespace-nowrap ${
            value === opt.value
              ? 'text-text-primary font-medium'
              : 'text-text-secondary hover:text-text-primary bg-transparent'
          }`}
        >
          {value === opt.value && (
            <motion.div
              layoutId={`segment-bg-${id}`}
              className="absolute inset-0 rounded-[6px] bg-bg-elevated shadow-[var(--shadow-segment)]"
              transition={{ type: 'spring', stiffness: 480, damping: 34 }}
            />
          )}
          <span className="relative z-10">{opt.label}</span>
        </button>
      ))}
    </div>
  )
}
