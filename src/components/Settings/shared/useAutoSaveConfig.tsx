import { useSyncExternalStore } from 'react'
import { useTranslation } from 'react-i18next'
import { Check, Loader2 } from 'lucide-react'
import { useAppStore, type AppConfig } from '../../../stores/appStore'
import {
  getConfig,
  getHotkeyRegistrationError,
  setAutoStart,
  updateConfig,
} from '../../../lib/tauri'
import { toast } from '../../toast-service'

export type AutoSaveStatus = 'idle' | 'saving' | 'saved' | 'error'

let currentStatus: AutoSaveStatus = 'idle'
let resetTimer: ReturnType<typeof setTimeout> | null = null
let saveQueue: Promise<unknown> = Promise.resolve()
const listeners = new Set<() => void>()

function setStatus(next: AutoSaveStatus) {
  currentStatus = next
  listeners.forEach((fn) => fn())
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function getSnapshot(): AutoSaveStatus {
  return currentStatus
}

async function refreshHotkeyRegistrationError() {
  if (
    typeof useAppStore.getState !== 'function' ||
    typeof getHotkeyRegistrationError !== 'function'
  ) {
    return
  }
  try {
    const err = await getHotkeyRegistrationError()
    useAppStore.getState().setHotkeyRegistrationError?.(err)
  } catch (error) {
    console.error('[settings] failed to refresh hotkey registration error', error)
  }
}

// eslint-disable-next-line react-refresh/only-export-components
export function saveImmediateConfigPatch(patch: Partial<AppConfig>): Promise<boolean> {
  if (typeof useAppStore.getState !== 'function') {
    return Promise.resolve(false)
  }

  const prePatchState = useAppStore.getState()
  const prePatchBase = prePatchState.savedConfig ?? prePatchState.config

  // Optimistically update live UI state right away
  prePatchState.updateConfig?.(patch)

  const job = saveQueue.then(async () => {
    if (resetTimer) {
      clearTimeout(resetTimer)
      resetTimer = null
    }
    setStatus('saving')

    const state = useAppStore.getState()
    const baseSaved = state.savedConfig ?? prePatchBase
    const nextSaved: AppConfig = { ...baseSaved, ...patch }
    const previousAutoStart = baseSaved.auto_start
    const autoStartChanged =
      Object.prototype.hasOwnProperty.call(patch, 'auto_start') &&
      previousAutoStart !== nextSaved.auto_start
    let autoStartApplied = false

    try {
      if (autoStartChanged && typeof setAutoStart === 'function') {
        await setAutoStart(nextSaved.auto_start)
        autoStartApplied = true
      }
      if (typeof updateConfig === 'function') {
        await updateConfig(nextSaved)
      }
      await refreshHotkeyRegistrationError()
      useAppStore.getState().setSavedConfig?.(nextSaved)
      setStatus('saved')
      resetTimer = setTimeout(() => {
        resetTimer = null
        if (currentStatus === 'saved') setStatus('idle')
      }, 1600)
      return true
    } catch (e) {
      const msg = e instanceof Error ? e.message : 'Failed to save settings'
      if (autoStartApplied && typeof setAutoStart === 'function') {
        await setAutoStart(previousAutoStart).catch((rollbackError) => {
          console.error('[settings] failed to roll back auto-start', rollbackError)
        })
      }
      toast(msg, 'error')
      try {
        if (typeof getConfig === 'function') {
          const backendConfig = await getConfig()
          if (backendConfig) {
            useAppStore.getState().setConfig?.(backendConfig)
            useAppStore.getState().setSavedConfig?.(backendConfig)
          }
        }
      } catch {
        // Ignore reload errors; keep UI responsive
      }
      await refreshHotkeyRegistrationError()
      setStatus('error')
      return false
    }
  })

  saveQueue = job.catch(() => false)
  return job
}

// eslint-disable-next-line react-refresh/only-export-components
export function useAutoSaveConfig() {
  const status = useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
  return {
    status,
    savePatch: saveImmediateConfigPatch,
  }
}

export function AutoSaveBadge() {
  const { t } = useTranslation()
  const { status } = useAutoSaveConfig()

  if (status === 'saving') {
    return (
      <span
        role="status"
        className="inline-flex items-center gap-1.5 rounded-full bg-bg-secondary border border-border px-2.5 py-1 text-[11px] text-text-secondary"
      >
        <Loader2 size={11} className="animate-spin" />
        {t('common.saving')}
      </span>
    )
  }

  if (status === 'saved') {
    return (
      <span
        role="status"
        className="inline-flex items-center gap-1 rounded-full bg-success/10 border border-success/20 px-2.5 py-1 text-[11px] font-medium text-success"
      >
        <Check size={11} />
        {t('settings.autoSaved')}
      </span>
    )
  }

  return null
}
