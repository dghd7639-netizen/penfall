import { useCallback, useEffect, useRef, useState, type RefObject } from 'react'
import { listen } from '@tauri-apps/api/event'
import { setCapsulePointerTracking } from '../lib/tauri'

export interface CapsulePointerPayload {
  x: number
  y: number
  inside: boolean
}

let activeTrackers = 0
let trackingQueue: Promise<void> = Promise.resolve()

function enqueueTrackingSync(targetEnabled: boolean) {
  trackingQueue = trackingQueue.then(async () => {
    // If another popover mounted before a queued disable ran, keep tracking active.
    if (!targetEnabled && activeTrackers > 0) return
    if (typeof setCapsulePointerTracking !== 'function') return
    try {
      await setCapsulePointerTracking(targetEnabled)
    } catch {
      /* ignore outside Tauri runtime */
    }
  })
}

function resolveHoverIdAt(container: HTMLElement | null, x: number, y: number): string | null {
  if (!container || typeof document.elementFromPoint !== 'function') return null
  const el = document.elementFromPoint(x, y)
  if (!el || !container.contains(el)) return null
  const target = el.closest<HTMLElement>('[data-hover-id]')
  if (!target || !container.contains(target)) return null
  if (target instanceof HTMLButtonElement && target.disabled) return null
  if (target.getAttribute('aria-disabled') === 'true') return null
  return target.getAttribute('data-hover-id')
}

interface Options {
  active: boolean
  containerRef: RefObject<HTMLElement | null>
  resetKey?: string | number
}

/**
 * Tracks hovered and pressed interactive items inside non-activating macOS capsule popovers.
 *
 * On macOS, `WKWebView` inside a non-key, non-activating `NSWindow` (`focusable: false`,
 * `_setPreventsActivation: YES`) drops `mouseMoved:` events when another app is frontmost,
 * which breaks CSS `:hover` transitions. This hook subscribes to backend `capsule:pointer`
 * coordinates while active and also handles standard DOM pointer events for non-macOS and tests.
 */
export function useCapsulePointerHover({ active, containerRef, resetKey }: Options) {
  const [hoveredId, setHoveredId] = useState<string | null>(null)
  const [pressedId, setPressedId] = useState<string | null>(null)
  const lastPointerRef = useRef<CapsulePointerPayload | null>(null)

  const applyPointer = useCallback(
    (payload: CapsulePointerPayload | null) => {
      if (!payload || !payload.inside) {
        setHoveredId(null)
        return
      }
      const next = resolveHoverIdAt(containerRef.current, payload.x, payload.y)
      setHoveredId(next)
    },
    [containerRef],
  )

  const recheckHover = useCallback(() => {
    applyPointer(lastPointerRef.current)
  }, [applyPointer])

  useEffect(() => {
    if (!active) {
      setHoveredId(null)
      setPressedId(null)
      lastPointerRef.current = null
      return
    }

    setHoveredId(null)
    setPressedId(null)

    let cancelled = false
    let unlisten: (() => void) | null = null

    activeTrackers += 1
    enqueueTrackingSync(true)

    if (typeof listen === 'function') {
      Promise.resolve(
        listen<CapsulePointerPayload>('capsule:pointer', (event) => {
          if (cancelled) return
          lastPointerRef.current = event.payload
          applyPointer(event.payload)
        }),
      )
        .then((fn) => {
          if (cancelled) {
            try {
              fn()
            } catch {
              /* ignore */
            }
          } else {
            unlisten = fn
          }
        })
        .catch(() => {
          /* ignore outside Tauri runtime */
        })
    }

    const clearPressed = () => setPressedId(null)
    window.addEventListener('pointerup', clearPressed, true)
    window.addEventListener('pointercancel', clearPressed, true)

    return () => {
      cancelled = true
      if (unlisten) {
        try {
          unlisten()
        } catch {
          /* ignore */
        }
      }
      window.removeEventListener('pointerup', clearPressed, true)
      window.removeEventListener('pointercancel', clearPressed, true)
      activeTrackers = Math.max(0, activeTrackers - 1)
      if (activeTrackers === 0) {
        enqueueTrackingSync(false)
      }
    }
  }, [active, resetKey, applyPointer])

  const getItemHandlers = useCallback(
    (id: string) => ({
      'data-hover-id': id,
      onPointerEnter: () => setHoveredId(id),
      onPointerLeave: () => {
        setHoveredId((current) => (current === id ? null : current))
        setPressedId((current) => (current === id ? null : current))
      },
      onPointerDown: (e: React.PointerEvent) => {
        if (typeof e.button === 'number' && e.button !== 0) return
        setHoveredId(id)
        setPressedId(id)
      },
      onPointerUp: () => {
        setPressedId((current) => (current === id ? null : current))
      },
      onPointerCancel: () => {
        setPressedId((current) => (current === id ? null : current))
      },
    }),
    [],
  )

  return {
    hoveredId,
    pressedId,
    getItemHandlers,
    recheckHover,
  }
}
