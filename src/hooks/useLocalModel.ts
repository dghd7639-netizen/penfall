import { useCallback, useEffect, useRef, useState } from 'react'
import { listen } from '@tauri-apps/api/event'
import {
  cancelLocalModelDownload,
  deleteLocalModel,
  getLocalModelStatus,
  startLocalModelDownload,
  type LocalModelState,
} from '../lib/tauri'

type Unlisten = () => void | Promise<void>
function safeUnlisten(unlisten: Unlisten) {
  try {
    Promise.resolve(unlisten()).catch(() => {})
  } catch {
    // A listener may already have been disposed during development reloads.
  }
}

export function useLocalModel() {
  const [state, setState] = useState<LocalModelState | null>(null)
  const [supported, setSupported] = useState(true)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState('')
  const active = useRef(false)
  const version = useRef(0)

  useEffect(() => {
    active.current = true
    let cancelled = false
    let unlisten: Unlisten | undefined
    async function subscribeAndLoad() {
      try {
        const dispose = await listen<LocalModelState>('local-model:progress', (event) => {
          if (!cancelled) {
            version.current += 1
            setState(event.payload)
          }
        })
        if (cancelled) {
          safeUnlisten(dispose)
          return
        }
        unlisten = dispose
      } catch (e) {
        if (!cancelled) setError(String(e))
      }
      if (cancelled) return
      const initialVersion = version.current
      try {
        const value = await getLocalModelStatus()
        if (!cancelled && initialVersion === version.current) setState(value)
      } catch (e) {
        if (!cancelled) {
          const reason = e instanceof Error ? e.message : String(e)
          if (reason.includes('Local recognition is macOS-only')) setSupported(false)
          else setError(reason)
        }
      }
    }
    void subscribeAndLoad()
    return () => {
      cancelled = true
      active.current = false
      if (unlisten) safeUnlisten(unlisten)
    }
  }, [])

  const run = useCallback(async (action: () => Promise<LocalModelState>) => {
    setBusy(true)
    setError('')
    const startVersion = version.current
    try {
      const result = await action()
      if (active.current && version.current === startVersion) setState(result)
      return result
    } catch (e) {
      if (active.current) setError(e instanceof Error ? e.message : String(e))
      return null
    } finally {
      if (active.current) setBusy(false)
    }
  }, [])

  return {
    state,
    supported,
    busy,
    error,
    start: (beforeStart?: () => Promise<void>) =>
      run(async () => {
        await beforeStart?.()
        return startLocalModelDownload()
      }),
    cancel: () => run(cancelLocalModelDownload),
    remove: () => run(deleteLocalModel),
  }
}
