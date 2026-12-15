import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { setActiveTranslationTarget, setCapsuleAutoHide, updateConfig } from '../../../lib/tauri'
import { useAppStore } from '../../../stores/appStore'
import { CapsuleContextMenu } from '../CapsuleContextMenu'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) =>
      (
        ({
          'capsule.menu.hideWhenIdle': 'Hide capsule when idle',
          'capsule.menu.keepVisible': 'Keep capsule visible',
          'capsule.menu.openMainWindow': 'Open Main Window',
          'capsule.menu.settings': 'Settings',
          'capsule.menu.history': 'History',
          'capsule.menu.account': 'Account',
          'capsule.menu.upgrade': 'Upgrade',
          'capsule.menu.exit': 'Exit',
          'capsule.menu.aiPolish': 'AI Polish',
          'capsule.menu.polishStyle': 'Polish style',
          'capsule.menu.translate': 'Translate',
          'capsule.menu.on': 'On',
          'capsule.menu.off': 'Off',
          'settings.polishStyleMinimal': 'Minimal',
          'settings.polishStyleClean': 'Clean',
          'settings.polishStyleStructured': 'Structured',
          'settings.polishStyleProfessional': 'Professional',
          'settings.targetLanguage': 'Target language',
          'languages.en': 'English',
          'languages.ja': 'Japanese',
        }) as Record<string, string>
      )[key] ?? key,
  }),
}))

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}))

vi.mock('../../../lib/tauri', () => ({
  setCapsuleAutoHide: vi.fn().mockResolvedValue(undefined),
  setCapsulePointerTracking: vi.fn().mockResolvedValue(undefined),
  updateConfig: vi.fn().mockResolvedValue(undefined),
  setActiveTranslationTarget: vi.fn().mockResolvedValue({
    targets: ['en', 'ja'],
    active_target: 'ja',
  }),
}))

afterEach(() => {
  cleanup()
  vi.clearAllMocks()
  useAppStore.setState(useAppStore.getInitialState())
})

describe('CapsuleContextMenu', () => {
  it('shows hide action when auto-hide is disabled', () => {
    useAppStore.getState().updateConfig({ capsule_auto_hide: false })

    render(<CapsuleContextMenu onClose={vi.fn()} />)

    expect(screen.getByRole('menuitem', { name: /hide capsule when idle/i })).toBeInTheDocument()
  })

  it('calls partial capsule visibility command', async () => {
    useAppStore.getState().updateConfig({ capsule_auto_hide: false })

    const onClose = vi.fn()
    render(<CapsuleContextMenu onClose={onClose} />)

    fireEvent.click(screen.getByRole('menuitem', { name: /hide capsule when idle/i }))

    await waitFor(() => expect(setCapsuleAutoHide).toHaveBeenCalledWith(true))
    expect(onClose).toHaveBeenCalled()
  })

  it('shows keep visible action when auto-hide is enabled', () => {
    useAppStore.getState().updateConfig({ capsule_auto_hide: true })

    render(<CapsuleContextMenu onClose={vi.fn()} />)

    expect(screen.getByRole('menuitem', { name: /keep capsule visible/i })).toBeInTheDocument()
  })

  it('toggles AI polish and switches polish style directly from the capsule menu', async () => {
    useAppStore.getState().updateConfig({ polish_enabled: true, polish_style: 'clean' })

    render(<CapsuleContextMenu onClose={vi.fn()} />)

    const polishToggle = screen.getByRole('menuitemcheckbox', { name: /AI Polish/i })
    expect(polishToggle).toHaveAttribute('aria-checked', 'true')

    fireEvent.click(screen.getByRole('radio', { name: 'Structured' }))
    await waitFor(() =>
      expect(updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ polish_style: 'structured' }),
      ),
    )

    fireEvent.click(polishToggle)
    await waitFor(() =>
      expect(updateConfig).toHaveBeenCalledWith(expect.objectContaining({ polish_enabled: false })),
    )
  })

  it('toggles translation and switches configured target language from the capsule menu', async () => {
    useAppStore.getState().updateConfig({
      translate_enabled: true,
      translation: { targets: ['en', 'ja'], active_target: 'en' },
    })

    render(<CapsuleContextMenu onClose={vi.fn()} />)

    fireEvent.click(screen.getByRole('radio', { name: /Japanese|日本語/i }))
    await waitFor(() => expect(setActiveTranslationTarget).toHaveBeenCalledWith('ja'))
  })
})
