import { useEffect, useRef } from 'react'
import { useReducedMotion } from 'framer-motion'
import { useAppStore } from '../../stores/appStore'

// Center-weighted Gaussian silhouette (9 bars) inspired by native macOS / Dynamic Island voice meters.
const BAR_WEIGHTS = [0.34, 0.56, 0.78, 0.94, 1.0, 0.94, 0.78, 0.56, 0.34]
const BAR_PHASES = [0.0, 1.15, 2.35, 0.65, 1.8, 3.05, 1.35, 2.55, 0.45]
const MIN_HEIGHT = 3
const MAX_HEIGHT = 17
const ATTACK = 0.42
const RELEASE = 0.18
const NOISE_GATE = 0.012

/** Map linear RMS volume to a lively, non-clipping perceptual energy (0..1). */
// eslint-disable-next-line react-refresh/only-export-components
export function perceptualWaveEnergy(rawVolume: number): number {
  if (!Number.isFinite(rawVolume) || rawVolume <= NOISE_GATE) return 0
  const scaled = Math.min(1, (rawVolume - NOISE_GATE) * 2.6)
  return Math.pow(scaled, 0.62)
}

export function Waveform() {
  const barsRef = useRef<(HTMLDivElement | null)[]>([])
  const smoothedBars = useRef<number[]>(BAR_WEIGHTS.map(() => 0))
  const rafRef = useRef<number>(0)
  const reduced = useReducedMotion()

  useEffect(() => {
    if (reduced) {
      barsRef.current.forEach((bar, i) => {
        if (!bar) return
        const height = MIN_HEIGHT + (MAX_HEIGHT - MIN_HEIGHT) * BAR_WEIGHTS[i] * 0.45
        bar.style.height = `${height.toFixed(1)}px`
        bar.style.opacity = '0.72'
      })
      return
    }

    const animate = (now: number) => {
      const energy = perceptualWaveEnergy(useAppStore.getState().audioVolume)
      const t = now / 170

      barsRef.current.forEach((bar, i) => {
        if (!bar) return
        const weight = BAR_WEIGHTS[i]
        // Subtle calm breath when silent; responsive organic ripple when speaking.
        const idleBreath = 0.045 + 0.03 * Math.sin(t * 0.55 + BAR_PHASES[i])
        const activeRipple = 0.78 + 0.22 * Math.sin(t * 1.45 + BAR_PHASES[i] * 1.3)
        const target =
          energy > 0 ? Math.min(1, energy * weight * activeRipple) : idleBreath * weight

        const prev = smoothedBars.current[i]
        const coeff = target > prev ? ATTACK : RELEASE
        const next = prev + (target - prev) * coeff
        smoothedBars.current[i] = next

        const height = MIN_HEIGHT + (MAX_HEIGHT - MIN_HEIGHT) * next
        const opacity = 0.44 + Math.min(0.54, next * 0.68)
        bar.style.height = `${height.toFixed(1)}px`
        bar.style.opacity = opacity.toFixed(2)
      })
      rafRef.current = requestAnimationFrame(animate)
    }

    rafRef.current = requestAnimationFrame(animate)
    return () => cancelAnimationFrame(rafRef.current)
  }, [reduced])

  return (
    <div className="flex items-center justify-center gap-[2.5px] h-[18px]">
      {BAR_WEIGHTS.map((_, i) => (
        <div
          key={i}
          ref={(el) => {
            barsRef.current[i] = el
          }}
          className="w-[2px] rounded-full bg-white will-change-[height,opacity]"
          style={{
            height: `${MIN_HEIGHT}px`,
            opacity: 0.44,
          }}
        />
      ))}
    </div>
  )
}
