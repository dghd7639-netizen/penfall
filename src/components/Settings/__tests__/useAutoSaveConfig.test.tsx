import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'
import React from 'react'
import { useAppStore } from '../../../stores/appStore'
import {
  getConfig,
  getHotkeyRegistrationError,
  setAutoStart,
  updateConfig,
} from '../../../lib/tauri'
import { toast } from '../../toast-service'
import { saveImmediateConfigPatch, useAutoSaveConfig } from '../shared/useAutoSaveConfig'
import { EngineConfigProvider, useEngineConfig } from '../shared/EngineConfigContext'

vi.mock('../../../lib/tauri', () => ({
  updateConfig: vi.fn().mockResolvedValue(undefined),
  setAutoStart: vi.fn().mockResolvedValue(undefined),
  getConfig: vi.fn(),
  getHotkeyRegistrationError: vi.fn().mockResolvedValue(null),
}))

vi.mock('../../toast-service', () => ({
  toast: Object.assign(vi.fn(), { error: vi.fn(), success: vi.fn() }),
}))

describe('useAutoSaveConfig & EngineConfigContext', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useAppStore.setState(useAppStore.getInitialState())
    useAppStore.getState().setSavedConfig(useAppStore.getState().config)
  })
  afterEach(cleanup)

  it('persists an immediate preference patch onto savedConfig without touching unstaged fields', async () => {
    useAppStore.getState().updateConfig({ llm_model: 'unstaged-draft-model' })

    const ok = await saveImmediateConfigPatch({ polish_style: 'structured' })
    expect(ok).toBe(true)
    expect(updateConfig).toHaveBeenCalledWith(
      expect.objectContaining({
        polish_style: 'structured',
        llm_model: 'qwen-flash',
      }),
    )
    expect(useAppStore.getState().savedConfig?.polish_style).toBe('structured')
    expect(useAppStore.getState().config.polish_style).toBe('structured')
  })

  it('rolls back auto_start when updateConfig fails', async () => {
    const baseline = useAppStore.getState().config
    vi.mocked(updateConfig).mockRejectedValueOnce(new Error('Save failed'))
    vi.mocked(getConfig).mockResolvedValueOnce(baseline)

    const ok = await saveImmediateConfigPatch({ auto_start: true })
    expect(ok).toBe(false)
    expect(setAutoStart).toHaveBeenNthCalledWith(1, true)
    expect(setAutoStart).toHaveBeenNthCalledWith(2, false)
    expect(useAppStore.getState().config.auto_start).toBe(false)
    expect(toast).toHaveBeenCalledWith('Save failed', 'error')
  })

  it('does not call updateConfig when setAutoStart fails', async () => {
    const baseline = useAppStore.getState().config
    vi.mocked(setAutoStart).mockRejectedValueOnce(new Error('Login item denied'))
    vi.mocked(getConfig).mockResolvedValueOnce(baseline)

    const ok = await saveImmediateConfigPatch({ auto_start: true })
    expect(ok).toBe(false)
    expect(updateConfig).not.toHaveBeenCalled()
    expect(useAppStore.getState().config.auto_start).toBe(false)
    expect(toast).toHaveBeenCalledWith('Login item denied', 'error')
  })

  it('refreshes hotkeyRegistrationError when shortcut save fails', async () => {
    const baseline = useAppStore.getState().config
    vi.mocked(updateConfig).mockRejectedValueOnce(new Error('Shortcut registration failed'))
    vi.mocked(getConfig).mockResolvedValueOnce(baseline)
    vi.mocked(getHotkeyRegistrationError).mockResolvedValueOnce('Shortcut registration failed')

    const { result } = renderHook(() => useAutoSaveConfig())
    await act(async () => {
      await result.current.savePatch({ hotkey_mode: 'toggle' })
    })
    expect(useAppStore.getState().hotkeyRegistrationError).toBe('Shortcut registration failed')
    expect(result.current.status).toBe('error')
  })

  it('isolates EngineConfigProvider draft updates from global store', () => {
    const draft = { ...useAppStore.getState().config, llm_model: 'draft-1' }
    const onDraft = vi.fn()
    const wrapper = ({ children }: { children: React.ReactNode }) => (
      <EngineConfigProvider config={draft} updateConfig={onDraft}>
        {children}
      </EngineConfigProvider>
    )
    const { result } = renderHook(() => useEngineConfig(), { wrapper })
    expect(result.current.isStaged).toBe(true)
    expect(result.current.config.llm_model).toBe('draft-1')
    result.current.updateConfig({ llm_model: 'draft-2' })
    expect(onDraft).toHaveBeenCalledWith({ llm_model: 'draft-2' })
    expect(useAppStore.getState().config.llm_model).toBe('qwen-flash')
  })
})
