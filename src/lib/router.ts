import { useState, useEffect, useCallback } from 'react'

export type Route = 'home' | 'settings' | 'history' | 'upgrade' | 'account'
export type SettingsPaneId = 'general' | 'stt' | 'polish' | 'dictionary' | 'vault' | 'about'

export function parseHash(): Route {
  const hash = window.location.hash.replace('#/', '')
  if (hash === 'history') return hash
  if (hash === 'settings' || hash.startsWith('settings?')) return 'settings'
  return 'home'
}

export function parseSettingsPane(hash: string = window.location.hash): SettingsPaneId {
  const query = hash.split('?')[1]
  if (!query) return 'general'
  const pane = new URLSearchParams(query).get('pane')
  switch (pane) {
    case 'stt':
      return 'stt'
    case 'polish':
    case 'llm':
    case 'scenes':
      return 'polish'
    case 'dictionary':
      return 'dictionary'
    case 'vault':
      return 'vault'
    case 'about':
      return 'about'
    default:
      return 'general'
  }
}

export function useRoute() {
  const [route, setRoute] = useState<Route>(parseHash)
  const [settingsPane, setSettingsPane] = useState<SettingsPaneId>(() => parseSettingsPane())

  useEffect(() => {
    const onHashChange = () => {
      setRoute(parseHash())
      setSettingsPane(parseSettingsPane())
    }
    window.addEventListener('hashchange', onHashChange)
    return () => window.removeEventListener('hashchange', onHashChange)
  }, [])

  const navigate = useCallback((r: Route) => {
    const nextHash = r === 'home' ? '#/' : `#/${r}`
    window.location.hash = nextHash
    setRoute(parseHash())
    setSettingsPane(parseSettingsPane(nextHash))
  }, [])

  const navigateToSettings = useCallback((pane: SettingsPaneId = 'general') => {
    const nextHash = pane === 'general' ? '#/settings' : `#/settings?pane=${pane}`
    window.location.hash = nextHash
    setRoute('settings')
    setSettingsPane(pane)
  }, [])

  return { route, settingsPane, navigate, navigateToSettings }
}
