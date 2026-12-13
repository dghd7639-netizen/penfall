import { afterEach, describe, expect, it } from 'vitest'
import { parseHash, parseSettingsPane } from '../router'

afterEach(() => {
  window.location.hash = ''
})

describe('desktop route parsing', () => {
  it('keeps direct recovery links inside Settings', () => {
    window.location.hash = '#/settings?pane=stt'
    expect(parseHash()).toBe('settings')
    expect(parseSettingsPane()).toBe('stt')

    window.location.hash = '#/settings?pane=llm'
    expect(parseHash()).toBe('settings')
    expect(parseSettingsPane()).toBe('polish')
  })

  it('maps legacy scenes pane to polish and defaults bare settings to general', () => {
    window.location.hash = '#/settings?pane=scenes'
    expect(parseSettingsPane()).toBe('polish')

    window.location.hash = '#/settings?pane=dictionary'
    expect(parseSettingsPane()).toBe('dictionary')

    window.location.hash = '#/settings?pane=about'
    expect(parseSettingsPane()).toBe('about')

    window.location.hash = '#/settings'
    expect(parseSettingsPane()).toBe('general')
  })
})
