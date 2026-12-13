import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { MainLayout } from '../index'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) =>
      ({
        'nav.home': 'Home',
        'nav.history': 'History',
        'nav.mainNavigation': 'Main navigation',
        'nav.workspaceGroup': 'Workspace',
        'nav.preferencesGroup': 'Preferences',
        'nav.localOnlyFooter': 'Stored locally',
        'settings.general': 'General',
        'settings.speechRecognition': 'Speech Recognition',
        'settings.polishAndTranslate': 'Polish & Translate',
        'settings.dictionaryAndHotwords': 'Dictionary & Hotwords',
        'settings.about': 'About',
      })[key] ?? key,
  }),
}))

vi.mock('../AccessibilityBanner', () => ({
  AccessibilityBanner: () => <div>Accessibility status</div>,
}))

afterEach(() => {
  cleanup()
  window.location.hash = ''
})

describe('unified single-sidebar navigation', () => {
  it('shows workspace and flattened preference items plus the local permission banner', () => {
    render(
      <MainLayout>
        <div>content</div>
      </MainLayout>,
    )
    expect(screen.getByRole('button', { name: 'Home' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /History/ })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'General' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /Speech Recognition/ })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: /Polish & Translate/ })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'Dictionary & Hotwords' })).toBeInTheDocument()
    expect(screen.getByRole('button', { name: 'About' })).toBeInTheDocument()
    expect(screen.getByText('Accessibility status')).toBeInTheDocument()
  })

  it('navigates directly to preference panes via hash query', () => {
    render(
      <MainLayout>
        <div>content</div>
      </MainLayout>,
    )
    fireEvent.click(screen.getByRole('button', { name: /Polish & Translate/ }))
    expect(window.location.hash).toBe('#/settings?pane=polish')

    fireEvent.click(screen.getByRole('button', { name: /Speech Recognition/ }))
    expect(window.location.hash).toBe('#/settings?pane=stt')

    fireEvent.click(screen.getByRole('button', { name: 'General' }))
    expect(window.location.hash).toBe('#/settings')
  })

  it('does not expose account, upgrade or hosted-cloud recovery', () => {
    render(
      <MainLayout>
        <div>content</div>
      </MainLayout>,
    )
    for (const name of ['Ask', 'Account', 'Upgrade']) {
      expect(screen.queryByRole('button', { name })).not.toBeInTheDocument()
    }
    expect(screen.queryByTestId('cloud-service-banner')).not.toBeInTheDocument()
  })
})
