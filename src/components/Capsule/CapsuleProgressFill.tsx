import { motion } from 'framer-motion'

// STT and polishing report no progress, so this is a time-based estimate that
// eases toward 90% and completes once output begins.
const ESTIMATE_SECONDS = 6
const ESTIMATE_CEILING = '90%'

export function CapsuleProgressFill({ done }: { done: boolean }) {
  return (
    <motion.div
      aria-hidden="true"
      data-testid="capsule-progress"
      className="absolute inset-y-0 left-0 z-0 pointer-events-none bg-gradient-to-r from-white/[0.04] via-white/[0.11] to-white/[0.16]"
      initial={{ width: '0%' }}
      animate={{ width: done ? '100%' : ESTIMATE_CEILING }}
      transition={
        done
          ? { duration: 0.2, ease: 'easeOut' }
          : { duration: ESTIMATE_SECONDS, ease: [0.15, 0.7, 0.3, 1] }
      }
    />
  )
}
