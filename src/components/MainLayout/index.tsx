import { useEffect, useState } from 'react'
import { Home, History, SlidersHorizontal, Mic, Sparkles, BookOpen, KeyRound } from 'lucide-react'
import { motion } from 'framer-motion'
import { useTranslation } from 'react-i18next'
import { useRoute, type SettingsPaneId } from '../../lib/router'
import { useAppStore } from '../../stores/appStore'
import { APP_NAME, APP_VERSION } from '../../lib/constants'
import { AccessibilityBanner } from './AccessibilityBanner'
import { BrandMark } from '../BrandMark'
import { StatusDot } from '../Settings/shared/SettingPrimitives'

const SIDEBAR_PILL_TRANSITION = { type: 'spring' as const, stiffness: 520, damping: 38 }
export const FOCUS_SEARCH_EVENT = 'penfall:focus-search'

function isEditableElement(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  const tag = target.tagName
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || target.isContentEditable
}

export function MainLayout({ children }: { children: React.ReactNode }) {
  const { route, settingsPane, navigate, navigateToSettings } = useRoute()
  const { t } = useTranslation()
  const historyCount = useAppStore((s) => s.history.length)
  const polishEnabled = useAppStore((s) => s.config.polish_enabled)
  const translateEnabled = useAppStore((s) => s.config.translate_enabled)
  const [windowFocused, setWindowFocused] = useState(
    () => typeof document === 'undefined' || document.hasFocus(),
  )

  useEffect(() => {
    const onFocus = () => setWindowFocused(true)
    const onBlur = () => setWindowFocused(false)
    window.addEventListener('focus', onFocus)
    window.addEventListener('blur', onBlur)
    return () => {
      window.removeEventListener('focus', onFocus)
      window.removeEventListener('blur', onBlur)
    }
  }, [])

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.shiftKey) return
      if (!(event.metaKey || event.ctrlKey)) return
      if (document.querySelector('[data-hotkey-recording="true"]')) return
      if (document.querySelector('[role="dialog"]')) return

      const key = event.key.toLowerCase()
      if (key === 'k' || key === 'f') {
        event.preventDefault()
        if (
          route === 'history' ||
          (route === 'settings' && (settingsPane === 'dictionary' || settingsPane === 'vault'))
        ) {
          window.dispatchEvent(new CustomEvent(FOCUS_SEARCH_EVENT))
        } else {
          navigate('history')
          window.setTimeout(() => {
            window.dispatchEvent(new CustomEvent(FOCUS_SEARCH_EVENT))
          }, 0)
        }
        return
      }

      if (isEditableElement(event.target)) return

      switch (key) {
        case '1':
          event.preventDefault()
          navigate('home')
          break
        case '2':
          event.preventDefault()
          navigate('history')
          break
        case '3':
        case ',':
          event.preventDefault()
          navigateToSettings('general')
          break
        case '4':
          event.preventDefault()
          navigateToSettings('stt')
          break
        case '5':
          event.preventDefault()
          navigateToSettings('polish')
          break
        case '6':
          event.preventDefault()
          navigateToSettings('dictionary')
          break
        case '7':
          event.preventDefault()
          navigateToSettings('vault')
          break
        default:
          break
      }
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [navigate, navigateToSettings, route, settingsPane])

  const preferenceItems: Array<{
    pane: SettingsPaneId
    labelKey: string
    icon: typeof SlidersHorizontal
    dot?: 'ok' | 'muted'
  }> = [
    { pane: 'general', labelKey: 'settings.general', icon: SlidersHorizontal },
    { pane: 'stt', labelKey: 'settings.speechRecognition', icon: Mic, dot: 'ok' },
    {
      pane: 'polish',
      labelKey: 'settings.polishAndTranslate',
      icon: Sparkles,
      dot: polishEnabled || translateEnabled ? 'ok' : 'muted',
    },
    { pane: 'dictionary', labelKey: 'settings.dictionaryAndHotwords', icon: BookOpen },
    { pane: 'vault', labelKey: 'settings.vaultAndPasswords', icon: KeyRound },
  ]

  const navBtnClass = (active: boolean) =>
    `relative flex items-center justify-between gap-2 w-full h-[28px] px-2.5 rounded-[7px] text-[12.5px] border-none cursor-pointer transition-colors text-left bg-transparent ${
      active
        ? 'text-text-primary font-medium'
        : 'text-text-secondary hover:bg-[var(--color-sidebar-hover)] hover:text-text-primary font-normal'
    }`

  return (
    <div
      data-window-focused={windowFocused ? 'true' : 'false'}
      className="w-full h-full flex bg-transparent text-text-primary"
    >
      <aside
        className={`w-[196px] flex flex-col border-r border-border bg-[var(--color-bg-sidebar)] shrink-0 transition-opacity duration-200 ${
          windowFocused ? 'opacity-100' : 'opacity-75'
        }`}
      >
        {/* Aligned 44px strip matching right UnifiedTopBar; leaves left clearance for macOS traffic lights */}
        <div
          className="h-[44px] px-3.5 flex items-center justify-end gap-1.5 shrink-0"
          data-tauri-drag-region
        >
          <div className="inline-flex items-center gap-1.5 pointer-events-none text-text-secondary">
            <BrandMark size={18} className="shrink-0" />
            <span className="text-[12px] font-semibold leading-none tracking-tight">
              {APP_NAME}
            </span>
          </div>
        </div>

        <nav
          className="flex-1 px-2 pt-1 pb-2.5 overflow-y-auto"
          aria-label={t('nav.mainNavigation')}
        >
          <div className="space-y-[2px]">
            <p className="px-2.5 pt-1 pb-1 text-[11px] font-medium text-text-tertiary">
              {t('nav.workspaceGroup')}
            </p>
            <button
              type="button"
              onClick={() => navigate('home')}
              aria-current={route === 'home' ? 'page' : undefined}
              className={navBtnClass(route === 'home')}
            >
              {route === 'home' && (
                <motion.span
                  layoutId="main-sidebar-active"
                  aria-hidden="true"
                  transition={SIDEBAR_PILL_TRANSITION}
                  className="absolute inset-0 rounded-[7px] bg-[var(--color-sidebar-active)]"
                />
              )}
              <span className="relative z-10 flex items-center gap-2 min-w-0">
                <Home
                  size={14}
                  className={`shrink-0 transition-opacity ${
                    route === 'home' ? 'opacity-100' : 'opacity-65'
                  }`}
                />
                <span className="truncate">{t('nav.home')}</span>
              </span>
            </button>
            <button
              type="button"
              onClick={() => navigate('history')}
              aria-current={route === 'history' ? 'page' : undefined}
              className={navBtnClass(route === 'history')}
            >
              {route === 'history' && (
                <motion.span
                  layoutId="main-sidebar-active"
                  aria-hidden="true"
                  transition={SIDEBAR_PILL_TRANSITION}
                  className="absolute inset-0 rounded-[7px] bg-[var(--color-sidebar-active)]"
                />
              )}
              <span className="relative z-10 flex items-center gap-2 min-w-0">
                <History
                  size={14}
                  className={`shrink-0 transition-opacity ${
                    route === 'history' ? 'opacity-100' : 'opacity-65'
                  }`}
                />
                <span className="truncate">{t('nav.history')}</span>
              </span>
              {historyCount > 0 && (
                <span className="relative z-10 text-[11px] font-normal text-text-tertiary tabular-nums">
                  {historyCount}
                </span>
              )}
            </button>
          </div>

          <div className="mt-3 space-y-[2px]">
            <p className="px-2.5 pt-1 pb-1 text-[11px] font-medium text-text-tertiary">
              {t('nav.preferencesGroup')}
            </p>
            {preferenceItems.map(({ pane, labelKey, icon: Icon, dot }) => {
              const active = route === 'settings' && settingsPane === pane
              return (
                <button
                  key={pane}
                  type="button"
                  onClick={() => navigateToSettings(pane)}
                  aria-current={active ? 'page' : undefined}
                  className={navBtnClass(active)}
                >
                  {active && (
                    <motion.span
                      layoutId="main-sidebar-active"
                      aria-hidden="true"
                      transition={SIDEBAR_PILL_TRANSITION}
                      className="absolute inset-0 rounded-[7px] bg-[var(--color-sidebar-active)]"
                    />
                  )}
                  <span className="relative z-10 flex items-center gap-2 min-w-0">
                    <Icon
                      size={14}
                      className={`shrink-0 transition-opacity ${
                        active ? 'opacity-100' : 'opacity-65'
                      }`}
                    />
                    <span className="truncate">{t(labelKey)}</span>
                  </span>
                  {dot && (
                    <span className="relative z-10 flex items-center">
                      <StatusDot tone={dot} />
                    </span>
                  )}
                </button>
              )
            })}
          </div>
        </nav>

        <div className="px-2.5 py-2 border-t border-border flex items-center justify-between gap-2 text-[11px] text-text-tertiary">
          <button
            type="button"
            onClick={() => navigateToSettings('about')}
            aria-current={route === 'settings' && settingsPane === 'about' ? 'page' : undefined}
            className={`border-none rounded-[6px] px-1.5 py-0.5 text-[11.5px] cursor-pointer transition-colors ${
              route === 'settings' && settingsPane === 'about'
                ? 'bg-[var(--color-sidebar-active)] text-text-primary font-medium'
                : 'bg-transparent text-text-tertiary hover:bg-[var(--color-sidebar-hover)] hover:text-text-primary'
            }`}
          >
            {t('settings.about')}
          </button>
          <span className="px-1 font-mono text-[11px] text-text-tertiary">{APP_VERSION}</span>
        </div>
      </aside>

      <main className="flex-1 min-w-0 flex flex-col bg-[var(--color-bg-canvas)] overflow-hidden">
        <AccessibilityBanner />
        <div className="flex-1 min-h-0 flex flex-col overflow-hidden">{children}</div>
      </main>
    </div>
  )
}
