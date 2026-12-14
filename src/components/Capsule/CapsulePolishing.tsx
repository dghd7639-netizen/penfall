import { useTranslation } from 'react-i18next'
import { motion } from 'framer-motion'
import { X } from 'lucide-react'
import { abortRecording } from '../../lib/tauri'
import { CapsuleWorkIndicator } from './CapsuleWorkIndicator'

export function CapsulePolishing() {
  const { t } = useTranslation()

  const handleCancel = async (e: React.MouseEvent) => {
    e.stopPropagation()
    try {
      await abortRecording()
    } catch (err) {
      console.error('Failed to abort polishing:', err)
    }
  }

  const stopPointerPropagation = (e: React.PointerEvent) => {
    e.stopPropagation()
  }

  return (
    <motion.div className="relative z-10 flex items-center gap-2 h-9 px-3 pb-[2px]">
      <CapsuleWorkIndicator tone="thinking" />
      <p className="text-[11.5px] text-white/95 font-medium leading-snug truncate flex-1 min-w-0">
        {t('capsule.thinking')}
      </p>
      <button
        onPointerDown={stopPointerPropagation}
        onPointerUp={stopPointerPropagation}
        onClick={handleCancel}
        aria-label={t('capsule.cancelPolishing')}
        className="flex-shrink-0 p-1 rounded-full text-white/65 hover:text-white hover:bg-white/15 active:scale-90 transition-all bg-transparent border-none cursor-pointer"
      >
        <X size={12} />
      </button>
    </motion.div>
  )
}
