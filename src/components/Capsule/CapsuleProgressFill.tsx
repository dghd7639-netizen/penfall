import { motion, useReducedMotion } from 'framer-motion'

export type CapsuleProgressStage = 'transcribing' | 'polishing' | 'outputting' | 'ask_thinking'

interface StageMotion {
  targetWidth: string
  duration: number
  ease: [number, number, number, number]
}

// STT and LLM polish do not stream granular percentages, so each stage glides
// smoothly toward a realistic ceiling while a continuous specular sheen keeps
// longer runs feeling alive, then snaps cleanly to 100% once output starts.
const STAGE_MOTION: Record<CapsuleProgressStage, StageMotion> = {
  transcribing: {
    targetWidth: '54%',
    duration: 2.6,
    ease: [0.16, 0.85, 0.3, 1],
  },
  polishing: {
    targetWidth: '93%',
    duration: 8.5,
    ease: [0.12, 0.78, 0.24, 1],
  },
  ask_thinking: {
    targetWidth: '92%',
    duration: 8.5,
    ease: [0.12, 0.78, 0.24, 1],
  },
  outputting: {
    targetWidth: '100%',
    duration: 0.24,
    ease: [0.22, 1, 0.36, 1],
  },
}

const AURA_VERTICAL_MASK =
  'linear-gradient(to top, rgba(0, 0, 0, 1) 0%, rgba(0, 0, 0, 0.45) 45%, transparent 100%)'

export function CapsuleProgressFill({ stage }: { stage: CapsuleProgressStage }) {
  const reduced = useReducedMotion()
  const isDone = stage === 'outputting'
  const isThinking = stage === 'polishing' || stage === 'ask_thinking'
  const motionSpec = STAGE_MOTION[stage]

  const widthTransition = reduced
    ? { duration: 0.12, ease: 'easeOut' as const }
    : { duration: motionSpec.duration, ease: motionSpec.ease }

  const emeraldOpacity = isDone ? 1 : isThinking ? 0.55 : 0

  return (
    <motion.div
      aria-hidden="true"
      data-testid="capsule-progress"
      data-stage={stage}
      className="absolute inset-0 z-0 pointer-events-none overflow-hidden rounded-full"
      initial={{ opacity: isDone ? 1 : 0 }}
      animate={{ opacity: isDone ? 0 : 1 }}
      transition={
        isDone
          ? { duration: reduced ? 0.15 : 0.42, delay: reduced ? 0.2 : 0.42, ease: 'easeOut' }
          : { duration: 0.14, ease: 'easeOut' }
      }
    >
      {/* Feathered bottom ambient light — diffuses upward without slicing across text */}
      <div
        className="absolute inset-x-[12px] bottom-0 h-[14px]"
        style={{
          WebkitMaskImage: AURA_VERTICAL_MASK,
          maskImage: AURA_VERTICAL_MASK,
        }}
      >
        <motion.div
          className="relative h-full"
          initial={{ width: '8%' }}
          animate={{ width: motionSpec.targetWidth }}
          transition={widthTransition}
        >
          <div
            className="absolute inset-0"
            style={{
              background:
                'linear-gradient(90deg, transparent 0%, rgba(255, 255, 255, 0.03) 35%, rgba(255, 255, 255, 0.12) 82%, transparent 100%)',
            }}
          />
          <div
            className="absolute inset-0 transition-opacity duration-300"
            style={{
              opacity: emeraldOpacity,
              background: isDone
                ? 'linear-gradient(90deg, rgba(16, 185, 129, 0.06) 0%, rgba(16, 185, 129, 0.18) 72%, rgba(52, 211, 153, 0.14) 100%)'
                : 'linear-gradient(90deg, transparent 0%, rgba(167, 243, 208, 0.04) 35%, rgba(110, 231, 183, 0.16) 82%, transparent 100%)',
            }}
          />
        </motion.div>
      </div>

      {/* Precision recessed track + luminous filament along the straight inner bottom rim */}
      <div className="absolute left-[16px] right-[16px] bottom-[3px] h-[2.5px]">
        <div className="absolute inset-0 rounded-full bg-white/[0.11]" />

        <motion.div
          data-testid="capsule-progress-bar"
          className="relative h-full rounded-full"
          initial={{ width: '8%' }}
          animate={{ width: motionSpec.targetWidth }}
          transition={widthTransition}
        >
          {/* Clipped gradient fill + continuous specular sheen */}
          <div className="absolute inset-0 overflow-hidden rounded-full">
            <div
              className="absolute inset-0"
              style={{
                background:
                  'linear-gradient(90deg, rgba(255, 255, 255, 0.28) 0%, rgba(255, 255, 255, 0.72) 66%, rgba(255, 255, 255, 0.96) 100%)',
              }}
            />
            <div
              className="absolute inset-0 transition-opacity duration-300"
              style={{
                opacity: emeraldOpacity,
                background:
                  'linear-gradient(90deg, rgba(16, 163, 127, 0.52) 0%, #10a37f 56%, #6ee7b7 100%)',
              }}
            />
            {!reduced && !isDone && (
              <div data-testid="capsule-progress-sheen" className="capsule-progress-sheen" />
            )}
          </div>

          {/* Pinpoint specular leading tip — unclipped so its glow blooms gently into the glass */}
          <div
            className="absolute right-0 top-1/2 -translate-y-1/2 w-[7px] h-[2.5px] rounded-full transition-[background-color,box-shadow,opacity] duration-300"
            style={{
              opacity: isDone ? 0 : 1,
              backgroundColor: isThinking ? '#ecfdf5' : '#ffffff',
              boxShadow: isThinking
                ? '0 0 8px 1.5px rgba(110, 231, 183, 0.68)'
                : '0 0 7px 1.5px rgba(255, 255, 255, 0.58)',
            }}
          />
        </motion.div>
      </div>
    </motion.div>
  )
}
