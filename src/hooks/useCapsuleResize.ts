import { useEffect, useRef, useState } from 'react'
import { setCapsuleBounds } from '../lib/tauri'
import { useAppStore, type PipelineState } from '../stores/appStore'

interface CapsuleSize {
  width: number
  height: number
}

export interface WorkAreaBounds {
  left: number
  top: number
  width: number
  height: number
}

export interface CapsuleAnchor {
  leftX: number
  topY: number
  width: number
  height: number
}

export type CapsulePopoverMode = 'capsule' | 'popover-up' | 'popover-side'
export type PopoverHorizontal = 'right' | 'left'

export interface ComputedWindowFrame {
  x: number
  y: number
  width: number
  height: number
  horizontal: PopoverHorizontal
}

export interface MonitorLike {
  scaleFactor: number
  position: { x: number; y: number }
  size: { width: number; height: number }
  workArea?: {
    position: { x: number; y: number }
    size: { width: number; height: number }
  }
}

export const WINDOW_MARGIN = 12
/** Width shared by every dictation state so the capsule never changes length mid-run. */
export const DICTATION_WIDTH = 160
/** Wide enough to show the start of rescued text next to its copy and close buttons. */
export const RESCUE_WIDTH = 320
export const VAULT_PICKER_WIDTH = 320
export const VAULT_PICKER_EMPTY_HEIGHT = 196
export const VAULT_PICKER_MAX_HEIGHT = 380

export interface CapsuleVisibilityInput {
  capsuleAutoHide: boolean
  contextMenuOpen: boolean
  translationTargetMenuOpen?: boolean
  capsuleExpanded: boolean
  hasError: boolean
  pipelineState: PipelineState
  learnedNotice?: boolean
  rescue?: boolean
  vaultPickerOpen?: boolean
}

export function getCapsuleVisibility({
  capsuleAutoHide,
  contextMenuOpen,
  translationTargetMenuOpen = false,
  capsuleExpanded,
  hasError,
  pipelineState,
  learnedNotice = false,
  rescue = false,
  vaultPickerOpen = false,
}: CapsuleVisibilityInput): boolean {
  return (
    !capsuleAutoHide ||
    rescue ||
    vaultPickerOpen ||
    contextMenuOpen ||
    translationTargetMenuOpen ||
    capsuleExpanded ||
    hasError ||
    learnedNotice ||
    pipelineState !== 'idle'
  )
}

export function getCapsuleFocusable(): boolean {
  return false
}

export function getSizeForState(
  state: PipelineState,
  expanded: boolean,
  hasError: boolean,
  contextMenuOpen: boolean,
  translationTargetMenuOpen = false,
  learnedNotice = false,
  rescue = false,
  vaultPickerItemCount: number | null = null,
): CapsuleSize {
  if (vaultPickerItemCount !== null) {
    const height =
      vaultPickerItemCount === 0
        ? VAULT_PICKER_EMPTY_HEIGHT
        : Math.min(VAULT_PICKER_MAX_HEIGHT, 112 + Math.min(vaultPickerItemCount, 5) * 56)
    return { width: VAULT_PICKER_WIDTH, height }
  }
  if (translationTargetMenuOpen) return { width: 360, height: 180 }
  if (contextMenuOpen) return { width: 300, height: 360 }
  if (rescue) return { width: RESCUE_WIDTH, height: 36 }
  if (hasError) return { width: DICTATION_WIDTH, height: 36 }
  if (expanded) return { width: 220, height: 90 }
  if (learnedNotice && state === 'idle') return { width: 220, height: 36 }
  switch (state) {
    case 'idle':
      return { width: 36, height: 36 }
    case 'preparing':
    case 'recording':
    case 'transcribing':
    case 'polishing':
    case 'outputting':
      return { width: DICTATION_WIDTH, height: 36 }
    case 'ask_recording':
    case 'ask_thinking':
      return { width: 168, height: 36 }
    default:
      return { width: 36, height: 36 }
  }
}

export function getMonitorWorkArea(monitor: MonitorLike): WorkAreaBounds {
  const scale = monitor.scaleFactor > 0 ? monitor.scaleFactor : 1
  if (monitor.workArea && monitor.workArea.size.width > 0 && monitor.workArea.size.height > 0) {
    return {
      left: monitor.workArea.position.x / scale,
      top: monitor.workArea.position.y / scale,
      width: monitor.workArea.size.width / scale,
      height: monitor.workArea.size.height / scale,
    }
  }
  const fullLeft = monitor.position.x / scale
  const fullTop = monitor.position.y / scale
  const fullWidth = monitor.size.width / scale
  const fullHeight = monitor.size.height / scale
  // Conservative fallback when workArea is absent: reserve space for macOS Menu Bar + Dock.
  const topInset = 32
  const bottomInset = 76
  return {
    left: fullLeft,
    top: fullTop + topInset,
    width: fullWidth,
    height: Math.max(160, fullHeight - topInset - bottomInset),
  }
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(value, Math.max(min, max)))
}

export function computeCapsuleWindowFrame({
  mode,
  anchor,
  windowWidth,
  windowHeight,
  workArea,
}: {
  mode: CapsulePopoverMode
  anchor: CapsuleAnchor
  windowWidth: number
  windowHeight: number
  workArea: WorkAreaBounds | null
}): ComputedWindowFrame {
  if (mode === 'capsule') {
    const centerY = anchor.topY + anchor.height / 2
    return {
      x: Math.round(anchor.leftX),
      y: Math.round(centerY - windowHeight / 2),
      width: windowWidth,
      height: windowHeight,
      horizontal: 'right',
    }
  }

  const width = workArea
    ? Math.min(windowWidth, Math.max(240, Math.floor(workArea.width)))
    : windowWidth
  const height = workArea
    ? Math.min(windowHeight, Math.max(160, Math.floor(workArea.height)))
    : windowHeight

  if (mode === 'popover-side') {
    const centerY = anchor.topY + anchor.height / 2
    let x = Math.round(anchor.leftX)
    let y = Math.round(centerY - height / 2)
    if (workArea) {
      x = clamp(x, Math.round(workArea.left), Math.round(workArea.left + workArea.width - width))
      y = clamp(y, Math.round(workArea.top), Math.round(workArea.top + workArea.height - height))
    }
    return { x, y, width, height, horizontal: 'right' }
  }

  // mode === 'popover-up' (VaultPicker & ContextMenu):
  // Expand strictly UPWARD from the capsule's bottom edge (never downward into the Dock),
  // extending rightward by default or flipping leftward when near the right screen edge.
  let horizontal: PopoverHorizontal = 'right'
  let x = Math.round(anchor.leftX)
  const anchorBottomY = anchor.topY + anchor.height
  let y = Math.round(anchorBottomY - height)

  if (workArea) {
    const workRight = workArea.left + workArea.width
    const workBottom = workArea.top + workArea.height
    const minX = Math.round(workArea.left)
    const maxX = Math.round(workRight - width)

    if (anchor.leftX + width <= workRight) {
      horizontal = 'right'
      x = clamp(Math.round(anchor.leftX), minX, maxX)
    } else {
      horizontal = 'left'
      const effectiveAnchorRight = Math.min(anchor.leftX + anchor.width, workRight)
      x = clamp(Math.round(effectiveAnchorRight - width), minX, maxX)
    }

    const effectiveBottom = Math.min(anchorBottomY, workBottom)
    const minY = Math.round(workArea.top)
    const maxY = Math.round(workBottom - height)
    y = clamp(Math.round(effectiveBottom - height), minY, maxY)
  }

  return { x, y, width, height, horizontal }
}

async function applyWindowBounds(
  win: {
    setSize: (size: never) => Promise<void>
    setPosition: (pos: never) => Promise<void>
  },
  LogicalSizeCtor: new (w: number, h: number) => unknown,
  LogicalPositionCtor: new (x: number, y: number) => unknown,
  x: number,
  y: number,
  width: number,
  height: number,
) {
  try {
    await setCapsuleBounds(x, y, width, height)
  } catch {
    // Fallback when running outside full Tauri backend: setSize BEFORE setPosition so
    // macOS AppKit `setContentSize:` does not shift the top-left edge afterward.
    await win.setSize(new LogicalSizeCtor(width, height) as never).catch(() => {})
    await win.setPosition(new LogicalPositionCtor(x, y) as never).catch(() => {})
  }
}

export function useCapsuleResize() {
  const pipelineState = useAppStore((s) => s.pipelineState)
  const capsuleExpanded = useAppStore((s) => s.capsuleExpanded)
  const pipelineError = useAppStore((s) => s.pipelineError)
  const contextMenuOpen = useAppStore((s) => s.contextMenuOpen)
  const translationTargetMenuOpen = useAppStore((s) => s.translationTargetMenuOpen)
  const setContextMenuReady = useAppStore((s) => s.setContextMenuReady)
  const capsuleAutoHide = useAppStore((s) => s.config.capsule_auto_hide)
  const learnedNotice = useAppStore((s) => s.learnedCorrections.length > 0)
  const rescue = useAppStore((s) => s.rescue !== null)
  const vaultPickerItemCount = useAppStore((s) =>
    s.vaultPicker ? s.vaultPicker.items.length : null,
  )
  const vaultPickerOpen = vaultPickerItemCount !== null

  const [popoverHorizontal, setPopoverHorizontal] = useState<PopoverHorizontal>('right')
  const initialized = useRef(false)
  const prevWindowSize = useRef<{ width: number; height: number } | null>(null)
  const restingAnchor = useRef<CapsuleAnchor | null>(null)
  const resizeQueue = useRef<Promise<void>>(Promise.resolve())
  const latestSeq = useRef(0)
  const lastApplied = useRef<{
    width: number
    height: number
    popoverMode: CapsulePopoverMode
    shouldShow: boolean
    contextMenuOpen: boolean
  } | null>(null)

  const hasError = pipelineError !== null
  const popoverMode: CapsulePopoverMode =
    vaultPickerOpen || contextMenuOpen
      ? 'popover-up'
      : translationTargetMenuOpen
        ? 'popover-side'
        : 'capsule'

  const size = getSizeForState(
    pipelineState,
    capsuleExpanded,
    hasError,
    contextMenuOpen,
    translationTargetMenuOpen,
    learnedNotice,
    rescue,
    vaultPickerItemCount,
  )

  useEffect(() => {
    const windowWidth = size.width + WINDOW_MARGIN * 2
    const windowHeight = size.height + WINDOW_MARGIN * 2
    const shouldShow = getCapsuleVisibility({
      capsuleAutoHide,
      contextMenuOpen,
      translationTargetMenuOpen,
      capsuleExpanded,
      hasError,
      pipelineState,
      learnedNotice,
      rescue,
      vaultPickerOpen,
    })

    const seq = ++latestSeq.current

    resizeQueue.current = resizeQueue.current
      .then(async () => {
        // If a newer state arrived while queued, let the newer step apply the frame once.
        if (seq !== latestSeq.current) return

        const prevApplied = lastApplied.current
        if (
          initialized.current &&
          prevApplied &&
          prevApplied.width === windowWidth &&
          prevApplied.height === windowHeight &&
          prevApplied.popoverMode === popoverMode &&
          prevApplied.shouldShow === shouldShow &&
          prevApplied.contextMenuOpen === contextMenuOpen
        ) {
          return
        }

        const { getCurrentWindow, LogicalSize, LogicalPosition, currentMonitor } =
          await import('@tauri-apps/api/window')
        if (seq !== latestSeq.current) return

        const win = getCurrentWindow()
        await win.setFocusable(getCapsuleFocusable()).catch(() => {})

        if (!initialized.current) {
          // First mount: position at bottom-center inside the monitor workArea (above Dock).
          let x: number | null = null
          let y: number | null = null
          try {
            const monitor = await currentMonitor()
            if (monitor) {
              const work = getMonitorWorkArea(monitor)
              x = Math.round(work.left + work.width / 2 - windowWidth / 2)
              y = Math.round(work.top + work.height - windowHeight - 24)
            }
          } catch {
            /* ignore – monitor info unavailable */
          }
          if (x !== null && y !== null) {
            await applyWindowBounds(
              win,
              LogicalSize,
              LogicalPosition,
              x,
              y,
              windowWidth,
              windowHeight,
            )
          } else {
            await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
          }
          if (shouldShow) {
            await win.show().catch(() => {})
          } else {
            await win.hide().catch(() => {})
          }
          initialized.current = true
          prevWindowSize.current = { width: windowWidth, height: windowHeight }
          lastApplied.current = {
            width: windowWidth,
            height: windowHeight,
            popoverMode,
            shouldShow,
            contextMenuOpen,
          }
          return
        }

        const prev = prevWindowSize.current
        const pos = prev ? await win.outerPosition().catch(() => null) : null

        if (prev && pos) {
          const [monitor, windowScale] = await Promise.all([
            currentMonitor().catch(() => null),
            win.scaleFactor().catch(() => null),
          ])
          const posScale = windowScale ?? monitor?.scaleFactor ?? 1
          const currentAnchor: CapsuleAnchor = {
            leftX: pos.x / posScale,
            topY: pos.y / posScale,
            width: prev.width,
            height: prev.height,
          }

          let anchor = currentAnchor
          if (popoverMode !== 'capsule') {
            if (!restingAnchor.current) {
              restingAnchor.current = currentAnchor
            }
            anchor = restingAnchor.current
          } else if (restingAnchor.current) {
            anchor = restingAnchor.current
            restingAnchor.current = null
          }

          const workArea = monitor ? getMonitorWorkArea(monitor) : null
          const frame = computeCapsuleWindowFrame({
            mode: popoverMode,
            anchor,
            windowWidth,
            windowHeight,
            workArea,
          })

          setPopoverHorizontal(frame.horizontal)
          await applyWindowBounds(
            win,
            LogicalSize,
            LogicalPosition,
            frame.x,
            frame.y,
            frame.width,
            frame.height,
          )
          prevWindowSize.current = { width: frame.width, height: frame.height }
        } else {
          await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
          prevWindowSize.current = { width: windowWidth, height: windowHeight }
        }

        lastApplied.current = {
          width: windowWidth,
          height: windowHeight,
          popoverMode,
          shouldShow,
          contextMenuOpen,
        }

        if (contextMenuOpen) {
          setContextMenuReady(true)
        }

        if (shouldShow) {
          await win.show().catch(() => {})
        } else {
          await win.hide().catch(() => {})
        }
      })
      .catch(() => {})
  }, [
    size.width,
    size.height,
    pipelineState,
    capsuleExpanded,
    hasError,
    contextMenuOpen,
    translationTargetMenuOpen,
    capsuleAutoHide,
    learnedNotice,
    rescue,
    vaultPickerOpen,
    popoverMode,
    setContextMenuReady,
  ])

  return {
    ...size,
    popoverHorizontal,
  }
}
