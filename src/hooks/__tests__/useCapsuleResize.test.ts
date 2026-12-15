import { describe, expect, it } from 'vitest'
import {
  VAULT_PICKER_EMPTY_HEIGHT,
  VAULT_PICKER_MAX_HEIGHT,
  VAULT_PICKER_WIDTH,
  computeCapsuleWindowFrame,
  getCapsuleFocusable,
  getCapsuleVisibility,
  getMonitorWorkArea,
  getSizeForState,
  type WorkAreaBounds,
} from '../useCapsuleResize'

const MACBOOK_WORK_AREA: WorkAreaBounds = {
  left: 0,
  top: 37,
  width: 1512,
  height: 870, // bottom = 907 (excludes 37px Menu Bar and 75px Dock on a 1512x982 display)
}

describe('getCapsuleVisibility', () => {
  it('hides idle capsule when auto-hide is enabled', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'idle',
      }),
    ).toBe(false)
  })

  it('shows idle capsule when an error appears', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: true,
        pipelineState: 'idle',
      }),
    ).toBe(true)
  })

  it('shows idle capsule while a learned correction notice is up', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'idle',
        learnedNotice: true,
      }),
    ).toBe(true)
  })

  it('shows idle capsule while rescued text is waiting to be copied', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'idle',
        rescue: true,
      }),
    ).toBe(true)
  })

  it('shows idle capsule while the vault picker is open', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'idle',
        vaultPickerOpen: true,
      }),
    ).toBe(true)
  })

  it('shows active capsule while recording', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'recording',
      }),
    ).toBe(true)
  })

  it('keeps capsule visible while preparing even when auto-hide is enabled', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'preparing',
      }),
    ).toBe(true)
  })

  it('keeps capsule visible while Ask is recording', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: false,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'ask_recording',
      }),
    ).toBe(true)
  })

  it('shows idle capsule while the context menu is open', () => {
    expect(
      getCapsuleVisibility({
        capsuleAutoHide: true,
        contextMenuOpen: true,
        capsuleExpanded: false,
        hasError: false,
        pipelineState: 'idle',
      }),
    ).toBe(true)
  })

  it('keeps the capsule overlay from stealing keyboard output focus', () => {
    expect(getCapsuleFocusable()).toBe(false)
  })

  it('allocates enough window area for the expanded context menu quick controls', () => {
    const size = getSizeForState('idle', false, false, true)
    expect(size.width).toBeGreaterThanOrEqual(280)
    expect(size.height).toBeGreaterThanOrEqual(340)
  })

  it('sizes the vault picker generously for empty, small, and scrollable lists', () => {
    expect(getSizeForState('idle', false, false, false, false, false, false, 0)).toEqual({
      width: VAULT_PICKER_WIDTH,
      height: VAULT_PICKER_EMPTY_HEIGHT,
    })
    expect(getSizeForState('idle', false, false, false, false, false, false, 1)).toEqual({
      width: VAULT_PICKER_WIDTH,
      height: 168,
    })
    expect(getSizeForState('idle', false, false, false, false, false, false, 3)).toEqual({
      width: VAULT_PICKER_WIDTH,
      height: 280,
    })
    expect(getSizeForState('idle', false, false, false, false, false, false, 10)).toEqual({
      width: VAULT_PICKER_WIDTH,
      height: VAULT_PICKER_MAX_HEIGHT,
    })
  })
})

describe('getMonitorWorkArea', () => {
  it('converts physical workArea into logical bounds excluding menu bar and Dock', () => {
    const area = getMonitorWorkArea({
      scaleFactor: 2,
      position: { x: 0, y: 0 },
      size: { width: 3024, height: 1964 },
      workArea: {
        position: { x: 0, y: 74 },
        size: { width: 3024, height: 1740 },
      },
    })
    expect(area).toEqual({ left: 0, top: 37, width: 1512, height: 870 })
  })

  it('falls back to conservative menu bar and Dock insets when workArea is absent', () => {
    const area = getMonitorWorkArea({
      scaleFactor: 2,
      position: { x: 0, y: 0 },
      size: { width: 2880, height: 1800 },
    })
    expect(area.left).toBe(0)
    expect(area.top).toBeGreaterThanOrEqual(24)
    expect(area.top + area.height).toBeLessThanOrEqual(900 - 60)
  })
})

describe('computeCapsuleWindowFrame', () => {
  it('expands VaultPicker strictly upward and rightward from a bottom-center capsule without entering the Dock', () => {
    const anchor = { leftX: 726, topY: 823, width: 184, height: 60 } // bottom = 883
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-up',
      anchor,
      windowWidth: 344,
      windowHeight: 360,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame.horizontal).toBe('right')
    expect(frame.x).toBe(726)
    // Bottom edge stays pinned at capsule bottom (883); never expands downward!
    expect(frame.y + frame.height).toBe(883)
    expect(frame.y).toBe(523)
    expect(frame.y + frame.height).toBeLessThanOrEqual(
      MACBOOK_WORK_AREA.top + MACBOOK_WORK_AREA.height,
    )
  })

  it('flips leftward and still expands strictly upward when the capsule is near the right edge', () => {
    const anchor = { leftX: 1380, topY: 823, width: 60, height: 60 } // right = 1440, bottom = 883
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-up',
      anchor,
      windowWidth: 344,
      windowHeight: 304,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame.horizontal).toBe('left')
    // Right edge aligns with capsule right edge (1440), extending leftward
    expect(frame.x + frame.width).toBe(1440)
    expect(frame.x).toBe(1096)
    // Bottom edge aligns with capsule bottom (883), extending upward
    expect(frame.y + frame.height).toBe(883)
    expect(frame.y).toBe(579)
  })

  it('lifts the popover above the Dock if the capsule was dragged over the Dock area', () => {
    const anchor = { leftX: 726, topY: 910, width: 60, height: 60 } // bottom = 970 (inside Dock!)
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-up',
      anchor,
      windowWidth: 344,
      windowHeight: 360,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame.y + frame.height).toBe(MACBOOK_WORK_AREA.top + MACBOOK_WORK_AREA.height)
    expect(frame.y).toBe(547)
  })

  it('clamps below the menu bar when the capsule sits near the top of the screen', () => {
    const anchor = { leftX: 120, topY: 45, width: 60, height: 60 }
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-up',
      anchor,
      windowWidth: 344,
      windowHeight: 360,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame.horizontal).toBe('right')
    expect(frame.y).toBe(MACBOOK_WORK_AREA.top)
    expect(frame.y + frame.height).toBeLessThanOrEqual(
      MACBOOK_WORK_AREA.top + MACBOOK_WORK_AREA.height,
    )
  })

  it('caps popover height on short displays so header and footer never clip off-screen', () => {
    const shortWorkArea: WorkAreaBounds = { left: 0, top: 25, width: 1024, height: 300 }
    const anchor = { leftX: 400, topY: 250, width: 60, height: 60 }
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-up',
      anchor,
      windowWidth: 344,
      windowHeight: 404,
      workArea: shortWorkArea,
    })

    expect(frame.height).toBe(300)
    expect(frame.y).toBe(25)
  })

  it('restores the exact resting anchor when returning to normal capsule mode', () => {
    const anchor = { leftX: 726, topY: 823, width: 184, height: 60 }
    const frame = computeCapsuleWindowFrame({
      mode: 'capsule',
      anchor,
      windowWidth: 60,
      windowHeight: 60,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame).toEqual({
      x: 726,
      y: 823,
      width: 60,
      height: 60,
      horizontal: 'right',
    })
  })

  it('clamps side-attached popovers (TranslateTargetMenu) inside workArea above the Dock', () => {
    const anchor = { leftX: 726, topY: 840, width: 184, height: 60 }
    const frame = computeCapsuleWindowFrame({
      mode: 'popover-side',
      anchor,
      windowWidth: 384,
      windowHeight: 204,
      workArea: MACBOOK_WORK_AREA,
    })

    expect(frame.y + frame.height).toBeLessThanOrEqual(
      MACBOOK_WORK_AREA.top + MACBOOK_WORK_AREA.height,
    )
    expect(frame.y).toBeGreaterThanOrEqual(MACBOOK_WORK_AREA.top)
  })
})
