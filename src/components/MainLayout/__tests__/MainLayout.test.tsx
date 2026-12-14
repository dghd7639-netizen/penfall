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

  it('supports Cmd+1..6 and Cmd+, keyboard navigation while respecting editable inputs', () => {
    render(
      <MainLayout>
        <input aria-label="Sample input" />
      </MainLayout>,
    )

    fireEvent.keyDown(window, { key: '2', metaKey: true })
    expect(window.location.hash).toBe('#/history')

    fireEvent.keyDown(window, { key: '5', metaKey: true })
    expect(window.location.hash).toBe('#/settings?pane=polish')

    fireEvent.keyDown(window, { key: ',', metaKey: true })
    expect(window.location.hash).toBe('#/settings')

    fireEvent.keyDown(window, { key: '1', metaKey: true })
    expect(window.location.hash).toBe('#/')

    const input = screen.getByLabelText('Sample input')
    fireEvent.keyDown(input, { key: '4', metaKey: true })
    expect(window.location.hash).toBe('#/')
  })

  it('tracks window focus state for subtle inactive dimming', () => {
    const { container } = render(
      <MainLayout>
        <div>content</div>
      </MainLayout>,
    )
    const root = container.firstElementChild as HTMLElement
    fireEvent.blur(window)
    expect(root.dataset.windowFocused).toBe('false')
    fireEvent.focus(window)
    expect(root.dataset.windowFocused).toBe('true')
  })
})
