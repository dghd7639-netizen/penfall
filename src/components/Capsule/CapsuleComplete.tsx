import { useTranslation } from 'react-i18next'
import { motion } from 'framer-motion'
import { Check } from 'lucide-react'
import { useEffect } from 'react'
import { useAppStore } from '../../stores/appStore'
import { spring } from '../../lib/animations'

export function CapsuleComplete() {
  const { t } = useTranslation()
  const resetRecording = useAppStore((s) => s.resetRecording)
  const setPipelineState = useAppStore((s) => s.setPipelineState)

  useEffect(() => {
    const timer = setTimeout(() => {
      resetRecording()
      setPipelineState('idle')
    }, 1200)
    return () => clearTimeout(timer)
  }, [resetRecording, setPipelineState])

  return (
    <motion.div className="relative z-10 flex items-center justify-center gap-1.5 h-9 px-3">
      <motion.div
        initial={{ scale: 0.5, opacity: 0 }}
        animate={{ scale: 1, opacity: 1 }}
        transition={spring.smooth}
        className="flex items-center justify-center"
      >
        <Check size={14} strokeWidth={2.5} className="text-success" />
      </motion.div>
      <span className="text-[11.5px] text-white/95 font-medium tracking-tight">
        {t('capsule.done')}
      </span>
    </motion.div>
  )
}
