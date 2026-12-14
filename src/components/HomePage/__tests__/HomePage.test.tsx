import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { listen } from '@tauri-apps/api/event'
import { HomePage } from '../index'
import { MAX_RECENT_TIMINGS, useAppStore } from '../../../stores/appStore'
import type { DictationTiming } from '../../../stores/appStore'
import { startMicLevelMonitor, stopMicLevelMonitor } from '../../../lib/tauri'

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn(),
}))

vi.mock('../../../lib/tauri', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/tauri')>()
  return {
    ...actual,
    startMicLevelMonitor: vi.fn().mockResolvedValue('USB PnP Sound Device'),
    stopMicLevelMonitor: vi.fn().mockResolvedValue(undefined),
  }
})

function timing(partial: Partial<DictationTiming>): DictationTiming {
  return {
    sttMs: 600,
    llmMs: 2000,
    outputMs: 700,
    totalMs: 3300,
    recordingMs: 5000,
    at: 0,
    ...partial,
  }
}

describe('HomePage dictation timing & pipeline overview', () => {
  beforeEach(() => {
    useAppStore.setState({ recentTimings: [], pipelineState: 'idle' })
    window.location.hash = ''
    vi.clearAllMocks()
    vi.mocked(listen).mockResolvedValue(() => {})
    vi.mocked(startMicLevelMonitor).mockResolvedValue('USB PnP Sound Device')
    vi.mocked(stopMicLevelMonitor).mockResolvedValue(undefined)
  })
  afterEach(() => {
    cleanup()
    window.location.hash = ''
  })

  it('explains that timings appear after the first dictation', () => {
    render(<HomePage />)
    expect(screen.getByText(/听写一次后/)).toBeInTheDocument()
  })

  it('shows each stage, proportional bar and points at polishing when it is the slowest', () => {
    useAppStore
      .getState()
      .addTiming(timing({ sttMs: 700, llmMs: 9000, outputMs: 800, totalMs: 10500 }))
    render(<HomePage />)

    expect(screen.getByText('0.7 秒')).toBeInTheDocument()
    expect(screen.getByText('9.0 秒')).toBeInTheDocument()
    expect(screen.getByText('0.8 秒')).toBeInTheDocument()
    expect(screen.getByText('10.5 秒')).toBeInTheDocument()
    expect(screen.getByTestId('timing-proportion-bar')).toBeInTheDocument()
    expect(screen.getByText(/润色最慢/)).toBeInTheDocument()
  })

  it('says polish was skipped for a clean short dictation', () => {
    useAppStore.getState().addTiming(timing({ llmMs: 0, totalMs: 1300, polishSkipped: true }))
    render(<HomePage />)
    expect(screen.getByText('已跳过')).toBeInTheDocument()
  })

  it('points at recognition when that stage is the slowest', () => {
    useAppStore.getState().addTiming(timing({ sttMs: 8000, llmMs: 1800, totalMs: 10500 }))
    render(<HomePage />)
    expect(screen.getByText(/识别变慢/)).toBeInTheDocument()
  })

  it('gives no hint for a fast dictation', () => {
    useAppStore.getState().addTiming(timing({ totalMs: 2500 }))
    render(<HomePage />)
    expect(screen.queryByText(/润色最慢|识别变慢|输出变慢/)).toBeNull()
  })

  it('keeps only the most recent timings, newest first', () => {
    for (let i = 1; i <= MAX_RECENT_TIMINGS + 2; i++) {
      useAppStore.getState().addTiming(timing({ totalMs: i * 1000 }))
    }
    const timings = useAppStore.getState().recentTimings
    expect(timings).toHaveLength(MAX_RECENT_TIMINGS)
    expect(timings[0].totalMs).toBe((MAX_RECENT_TIMINGS + 2) * 1000)
  })

  it('navigates directly to Speech Recognition and Polish & Translate from pipeline summary cards', () => {
    render(<HomePage />)
    fireEvent.click(screen.getByTestId('home-card-stt'))
    expect(window.location.hash).toBe('#/settings?pane=stt')

    fireEvent.click(screen.getByTestId('home-card-polish'))
    expect(window.location.hash).toBe('#/settings?pane=polish')
  })

  it('starts live microphone check, updates meter from mic:level, and stops on dictation', async () => {
    let levelHandler:
      | ((event: { payload: { level: number; dbfs: number; deviceName: string } }) => void)
      | null = null
    vi.mocked(listen).mockImplementation(async (_event, handler) => {
      levelHandler = handler as typeof levelHandler
      return () => {}
    })

    const { unmount } = render(<HomePage />)
    fireEvent.click(screen.getByRole('button', { name: /home\.micTestStart|测试麦克风|Test mic/ }))

    await waitFor(() => {
      expect(startMicLevelMonitor).toHaveBeenCalledTimes(1)
      expect(screen.getByText('USB PnP Sound Device')).toBeInTheDocument()
      expect(screen.getByRole('meter')).toBeInTheDocument()
    })

    act(() => {
      levelHandler?.({ payload: { level: 0.72, dbfs: -18, deviceName: 'USB PnP Sound Device' } })
    })
    expect(screen.getByRole('meter')).toHaveAttribute('aria-valuenow', '72')
    expect(screen.getByText('-18 dB')).toBeInTheDocument()

    act(() => {
      useAppStore.setState({ pipelineState: 'recording' })
    })
    await waitFor(() => {
      expect(stopMicLevelMonitor).toHaveBeenCalled()
      expect(screen.queryByRole('meter')).toBeNull()
    })
    unmount()
  })
})
