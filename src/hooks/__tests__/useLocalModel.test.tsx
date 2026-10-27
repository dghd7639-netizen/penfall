import { act, renderHook, waitFor } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { listen } from '@tauri-apps/api/event'
import * as tauri from '../../lib/tauri'
import { useLocalModel } from '../useLocalModel'

vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }))
vi.mock('../../lib/tauri', () => ({
  getLocalModelStatus: vi.fn(),
  startLocalModelDownload: vi.fn(),
  cancelLocalModelDownload: vi.fn(),
  deleteLocalModel: vi.fn(),
}))

describe('useLocalModel', () => {
  const unlisten = vi.fn()
  let progress: (event: { payload: tauri.LocalModelState }) => void
  beforeEach(() => {
    vi.resetAllMocks()
    vi.mocked(listen).mockImplementation((async (_name, callback) => {
      progress = callback as typeof progress
      return unlisten
    }) as typeof listen)
    vi.mocked(tauri.getLocalModelStatus).mockResolvedValue({ state: 'notDownloaded' })
  })

  it('loads status, receives progress, invokes actions, and unsubscribes', async () => {
    const { result, unmount } = renderHook(() => useLocalModel())
    await waitFor(() => expect(result.current.state).toEqual({ state: 'notDownloaded' }))
    act(() =>
      progress({ payload: { state: 'downloading', stage: 'model', downloaded: 12, total: 24 } }),
    )
    expect(result.current.state?.state).toBe('downloading')
    vi.mocked(tauri.startLocalModelDownload).mockResolvedValue({
      state: 'downloading',
      stage: 'model',
      downloaded: 0,
      total: 24,
    })
    vi.mocked(tauri.cancelLocalModelDownload).mockResolvedValue({ state: 'notDownloaded' })
    vi.mocked(tauri.deleteLocalModel).mockResolvedValue({ state: 'notDownloaded' })
    await act(() => result.current.start())
    await act(() => result.current.cancel())
    await act(() => result.current.remove())
    expect(tauri.startLocalModelDownload).toHaveBeenCalledOnce()
    expect(tauri.cancelLocalModelDownload).toHaveBeenCalledOnce()
    expect(tauri.deleteLocalModel).toHaveBeenCalledOnce()
    unmount()
    expect(unlisten).toHaveBeenCalledOnce()
  })
  it('reports errors and an unsupported platform', async () => {
    vi.mocked(tauri.getLocalModelStatus).mockRejectedValue('Local recognition is macOS-only')
    const { result } = renderHook(() => useLocalModel())
    await waitFor(() => expect(result.current.supported).toBe(false))
    vi.mocked(tauri.startLocalModelDownload).mockRejectedValue('already downloading')
    await act(() => result.current.start())
    expect(result.current.error).toBe('already downloading')
  })
  it('disposes a listener that resolves after unmount', async () => {
    let resolve!: (dispose: () => void) => void
    vi.mocked(listen).mockReturnValue(
      new Promise((r) => {
        resolve = r
      }),
    )
    const { unmount } = renderHook(() => useLocalModel())
    unmount()
    await act(async () => resolve(unlisten))
    expect(unlisten).toHaveBeenCalledOnce()
  })
})
