import { useState, useEffect, useCallback } from 'react'
import { AnimatePresence, motion } from 'framer-motion'
import { CheckCircle2, XCircle, Info } from 'lucide-react'
import { spring } from '../lib/animations'
import { registerToastHandler, type ToastType } from './toast-service'

interface ToastMessage {
  id: number
  text: string
  type: ToastType
}

const icons: Record<ToastType, typeof Info> = {
  success: CheckCircle2,
  error: XCircle,
  info: Info,
}

const colors: Record<ToastType, string> = {
  success: 'text-success',
  error: 'text-error',
  info: 'text-accent',
}

export function ToastContainer() {
  const [toasts, setToasts] = useState<ToastMessage[]>([])

  const remove = useCallback((id: number) => {
    setToasts((prev) => prev.filter((t) => t.id !== id))
  }, [])

  useEffect(() => {
    return registerToastHandler((text: string, type: ToastType = 'info') => {
      const id = Date.now()
      setToasts((prev) => [...prev, { id, text, type }])
      setTimeout(() => remove(id), 3000)
    })
  }, [remove])

  return (
    <div className="fixed top-[54px] right-4 z-[9999] flex flex-col gap-2 pointer-events-none">
      <AnimatePresence>
        {toasts.map((t) => {
          const Icon = icons[t.type]
          return (
            <motion.div
              key={t.id}
              initial={{ opacity: 0, y: -8, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: -6, scale: 0.96 }}
              transition={spring.smooth}
              className="pointer-events-auto flex items-center gap-2 px-3.5 py-2.5 bg-[var(--color-popover)] backdrop-blur-xl rounded-[10px] shadow-[var(--shadow-popover)] text-[12.5px] font-medium text-text-primary max-w-[320px]"
              role="alert"
            >
              <Icon size={14} className={`flex-shrink-0 ${colors[t.type]}`} />
              <span>{t.text}</span>
            </motion.div>
          )
        })}
      </AnimatePresence>
    </div>
  )
}
