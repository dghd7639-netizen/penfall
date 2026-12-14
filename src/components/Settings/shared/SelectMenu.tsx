import { useCallback, useEffect, useId, useRef, useState } from 'react'
import { motion } from 'framer-motion'
import { Check, ChevronsUpDown } from 'lucide-react'

export interface SelectMenuOption {
  value: string
  label: string
}

interface SelectMenuProps {
  ariaLabel: string
  value: string
  options: SelectMenuOption[]
  onChange: (value: string) => void
  tonal?: boolean
  disabled?: boolean
  align?: 'left' | 'right'
  minMenuWidth?: number
  className?: string
}

export function SelectMenu({
  ariaLabel,
  value,
  options,
  onChange,
  tonal = false,
  disabled = false,
  align = 'right',
  minMenuWidth = 156,
  className = '',
}: SelectMenuProps) {
  const [open, setOpen] = useState(false)
  const [activeIndex, setActiveIndex] = useState(-1)
  const triggerRef = useRef<HTMLButtonElement>(null)
  const listboxId = useId()

  const selectedIndex = options.findIndex((opt) => opt.value === value)
  const selectedOption = selectedIndex >= 0 ? options[selectedIndex] : options[0]

  const close = useCallback((restoreFocus = false) => {
    setOpen(false)
    setActiveIndex(-1)
    if (restoreFocus) {
      window.setTimeout(() => triggerRef.current?.focus(), 0)
    }
  }, [])

  useEffect(() => {
    if (!open) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault()
        close(true)
      } else if (event.key === 'ArrowDown') {
        event.preventDefault()
        setActiveIndex((prev) => {
          const base = prev < 0 ? Math.max(0, selectedIndex) : prev
          return (base + 1) % Math.max(1, options.length)
        })
      } else if (event.key === 'ArrowUp') {
        event.preventDefault()
        setActiveIndex((prev) => {
          const base = prev < 0 ? Math.max(0, selectedIndex) : prev
          return (base - 1 + Math.max(1, options.length)) % Math.max(1, options.length)
        })
      } else if (event.key === 'Enter' && activeIndex >= 0 && options[activeIndex]) {
        event.preventDefault()
        onChange(options[activeIndex].value)
        close(true)
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [activeIndex, close, onChange, open, options, selectedIndex])

  return (
    <div className={`relative inline-block ${className}`}>
      <button
        ref={triggerRef}
        type="button"
        role="combobox"
        aria-label={ariaLabel}
        aria-expanded={open}
        aria-haspopup="listbox"
        aria-controls={open ? listboxId : undefined}
        disabled={disabled}
        onClick={() => {
          if (disabled) return
          setOpen((prev) => {
            const next = !prev
            setActiveIndex(next ? Math.max(0, selectedIndex) : -1)
            return next
          })
        }}
        className={`inline-flex h-[28px] items-center justify-between gap-1.5 rounded-[7px] border-none px-2.5 text-[12.5px] font-normal text-text-primary cursor-pointer transition-colors disabled:opacity-45 disabled:cursor-not-allowed ${
          tonal || open
            ? 'bg-bg-secondary hover:bg-bg-tertiary'
            : 'bg-transparent hover:bg-bg-secondary'
        }`}
      >
        <span className="truncate">{selectedOption?.label ?? value}</span>
        <ChevronsUpDown
          size={13}
          aria-hidden="true"
          className={`shrink-0 transition-opacity ${open ? 'opacity-85' : 'opacity-45'}`}
        />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-30" onClick={() => close(false)} />
          <motion.div
            id={listboxId}
            role="listbox"
            aria-label={ariaLabel}
            initial={{ opacity: 0, y: -4, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            transition={{ duration: 0.14, ease: [0.2, 0.9, 0.3, 1] }}
            style={{ minWidth: minMenuWidth }}
            className={`absolute ${
              align === 'left' ? 'left-0 origin-top-left' : 'right-0 origin-top-right'
            } top-[calc(100%+5px)] z-40 max-h-64 overflow-y-auto rounded-[10px] bg-[var(--color-popover)] p-1 backdrop-blur-xl shadow-[var(--shadow-popover)]`}
          >
            {options.map((opt, idx) => {
              const selected = opt.value === value
              const highlighted = idx === activeIndex
              return (
                <button
                  key={opt.value}
                  type="button"
                  role="option"
                  aria-selected={selected}
                  onMouseEnter={() => setActiveIndex(idx)}
                  onClick={() => {
                    onChange(opt.value)
                    close(true)
                  }}
                  className={`flex w-full items-center justify-between gap-3 rounded-[6px] border-none px-2 py-1.5 text-left text-[12px] cursor-pointer transition-colors ${
                    highlighted
                      ? 'bg-bg-secondary text-text-primary'
                      : 'bg-transparent text-text-secondary hover:bg-bg-secondary hover:text-text-primary'
                  } ${selected ? 'font-medium text-text-primary' : 'font-normal'}`}
                >
                  <span className="truncate">{opt.label}</span>
                  {selected && (
                    <Check size={12} aria-hidden="true" className="shrink-0 text-text-primary" />
                  )}
                </button>
              )
            })}
          </motion.div>
        </>
      )}
    </div>
  )
}
