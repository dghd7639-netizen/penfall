import { useEffect, useRef } from 'react'
import { useAppStore, type PipelineState } from '../stores/appStore'

interface CapsuleSize {
  width: number
  height: number
}

/** Width shared by every dictation state so the capsule never changes length mid-run. */
export const DICTATION_WIDTH = 160
/** Wide enough to show the start of rescued text next to its copy and close buttons. */
export const RESCUE_WIDTH = 320
export const VAULT_PICKER_WIDTH = 304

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
      vaultPickerItemCount === 0 ? 176 : Math.min(316, 94 + Math.min(vaultPickerItemCount, 5) * 44)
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
  const initialized = useRef(false)
  const prevWindowSize = useRef<{ width: number; height: number } | null>(null)
  const restingAnchor = useRef<{ leftX: number; centerY: number } | null>(null)

  const hasError = pipelineError !== null
  const hasPopover = vaultPickerOpen || contextMenuOpen || translationTargetMenuOpen

  useEffect(() => {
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
    const windowWidth = size.width + 24
    const windowHeight = size.height + 24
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

    import('@tauri-apps/api/window')
      .then(async ({ getCurrentWindow, LogicalSize, LogicalPosition, currentMonitor }) => {
        const win = getCurrentWindow()
        await win.setFocusable(getCapsuleFocusable()).catch(() => {})

        if (!initialized.current) {
          // First mount: position at bottom-center of screen, then show
          await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
          try {
            const monitor = await currentMonitor()
            if (monitor) {
              const sw = monitor.size.width / monitor.scaleFactor
              const sh = monitor.size.height / monitor.scaleFactor
              const x = Math.round(sw / 2 - windowWidth / 2)
              const y = Math.round(sh - windowHeight - 80)
              await win.setPosition(new LogicalPosition(x, y)).catch(() => {})
            }
          } catch {
            /* ignore – monitor info unavailable */
          }
          if (shouldShow) {
            await win.show().catch(() => {})
          } else {
            await win.hide().catch(() => {})
          }
          initialized.current = true
          prevWindowSize.current = { width: windowWidth, height: windowHeight }
          return
        }

        // Subsequent resizes: left edge + vertical center stay fixed, clamping large
        // popovers (context menu, vault picker) inside the monitor bounds and restoring
        // the original resting anchor when the popover closes.
        const prev = prevWindowSize.current
        if (prev) {
          const pos = await win.outerPosition().catch(() => null)
          if (pos) {
            const monitor = await currentMonitor().catch(() => null)
            const scale = monitor?.scaleFactor ?? 1
            const oldLeftX = pos.x / scale
            const oldCenterY = pos.y / scale + prev.height / 2

            let targetLeftX = oldLeftX
            let targetCenterY = oldCenterY

            if (hasPopover) {
              if (!restingAnchor.current) {
                restingAnchor.current = { leftX: oldLeftX, centerY: oldCenterY }
              }
              targetLeftX = restingAnchor.current.leftX
              targetCenterY = restingAnchor.current.centerY
            } else if (restingAnchor.current) {
              targetLeftX = restingAnchor.current.leftX
              targetCenterY = restingAnchor.current.centerY
              restingAnchor.current = null
            }

            let newX = Math.round(targetLeftX)
            let newY = Math.round(targetCenterY - windowHeight / 2)
            if (monitor && hasPopover) {
              const monLeft = monitor.position.x / scale
              const monTop = monitor.position.y / scale
              const sw = monitor.size.width / scale
              const sh = monitor.size.height / scale
              const minX = Math.round(monLeft + 12)
              const maxX = Math.round(monLeft + sw - windowWidth - 12)
              const minY = Math.round(monTop + 36)
              const maxY = Math.round(monTop + sh - windowHeight - 16)
              newX = Math.max(minX, Math.min(newX, Math.max(minX, maxX)))
              newY = Math.max(minY, Math.min(newY, Math.max(minY, maxY)))
            }

            await win.setPosition(new LogicalPosition(newX, newY)).catch(() => {})
            await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
          } else {
            await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
          }
        } else {
          await win.setSize(new LogicalSize(windowWidth, windowHeight)).catch(() => {})
        }

        prevWindowSize.current = { width: windowWidth, height: windowHeight }

        // Signal that the window has finished resizing for context menu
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
    pipelineState,
    capsuleExpanded,
    hasError,
    contextMenuOpen,
    translationTargetMenuOpen,
    capsuleAutoHide,
    learnedNotice,
    rescue,
    vaultPickerOpen,
    vaultPickerItemCount,
    hasPopover,
    setContextMenuReady,
  ])

  return getSizeForState(
    pipelineState,
    capsuleExpanded,
    hasError,
    contextMenuOpen,
    translationTargetMenuOpen,
    learnedNotice,
    rescue,
    vaultPickerItemCount,
  )
}
