import { Home, History, SlidersHorizontal, Mic, Sparkles, BookOpen } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useRoute, type SettingsPaneId } from '../../lib/router'
import { useAppStore } from '../../stores/appStore'
import { APP_NAME, APP_VERSION } from '../../lib/constants'
import { AccessibilityBanner } from './AccessibilityBanner'
import { BrandMark } from '../BrandMark'
import { StatusDot } from '../Settings/shared/SettingPrimitives'

export function MainLayout({ children }: { children: React.ReactNode }) {
  const { route, settingsPane, navigate, navigateToSettings } = useRoute()
  const { t } = useTranslation()
  const historyCount = useAppStore((s) => s.history.length)
  const polishEnabled = useAppStore((s) => s.config.polish_enabled)
  const translateEnabled = useAppStore((s) => s.config.translate_enabled)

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
  ]

  const navBtnClass = (active: boolean) =>
    `flex items-center justify-between gap-2 w-full px-2.5 py-[7px] rounded-[8px] text-[12.5px] border-none cursor-pointer transition-all text-left ${
      active
        ? 'bg-bg-primary text-text-primary font-semibold shadow-[0_1px_2px_rgba(0,0,0,0.04),0_0_0_1px_var(--color-border)]'
        : 'bg-transparent text-text-secondary hover:bg-black/[0.04] dark:hover:bg-white/[0.06] hover:text-text-primary font-medium'
    }`

  return (
    <div className="w-full h-full flex bg-[var(--color-bg-canvas)] text-text-primary">
      <aside className="w-[196px] flex flex-col border-r border-border bg-[var(--color-bg-sidebar)] shrink-0">
        {/* macOS overlay traffic-light clearance & window drag strip */}
        <div className="h-9 shrink-0" data-tauri-drag-region />

        <div className="px-4 pb-3.5 flex items-center gap-2.5" data-tauri-drag-region>
          <BrandMark size={26} className="shrink-0 pointer-events-none" />
          <div className="min-w-0 pointer-events-none">
            <h1 className="text-[14px] font-semibold leading-tight tracking-tight">{APP_NAME}</h1>
            <p className="text-[11px] text-text-tertiary mt-0.5 truncate">{t('app.tagline')}</p>
          </div>
        </div>

        <nav
          className="flex-1 px-2.5 space-y-4 overflow-y-auto"
          aria-label={t('nav.mainNavigation')}
        >
          <div className="space-y-0.5">
            <p className="px-2.5 pb-1 text-[10.5px] font-semibold uppercase tracking-wider text-text-tertiary">
              {t('nav.workspaceGroup')}
            </p>
            <button
              type="button"
              onClick={() => navigate('home')}
              aria-current={route === 'home' ? 'page' : undefined}
              className={navBtnClass(route === 'home')}
            >
              <span className="flex items-center gap-2 min-w-0">
                <Home size={15} className="shrink-0" />
                <span className="truncate">{t('nav.home')}</span>
              </span>
            </button>
            <button
              type="button"
              onClick={() => navigate('history')}
              aria-current={route === 'history' ? 'page' : undefined}
              className={navBtnClass(route === 'history')}
            >
              <span className="flex items-center gap-2 min-w-0">
                <History size={15} className="shrink-0" />
                <span className="truncate">{t('nav.history')}</span>
              </span>
              {historyCount > 0 && (
                <span className="text-[11px] font-normal text-text-tertiary tabular-nums">
                  {historyCount}
                </span>
              )}
            </button>
          </div>

          <div className="space-y-0.5">
            <p className="px-2.5 pb-1 text-[10.5px] font-semibold uppercase tracking-wider text-text-tertiary">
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
                  <span className="flex items-center gap-2 min-w-0">
                    <Icon size={15} className="shrink-0" />
                    <span className="truncate">{t(labelKey)}</span>
                  </span>
                  {dot && <StatusDot tone={dot} />}
                </button>
              )
            })}
          </div>
        </nav>

        <div className="mx-3 py-2.5 border-t border-border flex items-center justify-between gap-2 text-[11px] text-text-tertiary">
          <span className="truncate">
            {APP_VERSION} · {t('nav.localOnlyFooter')}
          </span>
          <button
            type="button"
            onClick={() => navigateToSettings('about')}
            aria-current={route === 'settings' && settingsPane === 'about' ? 'page' : undefined}
            className={`shrink-0 border-none bg-transparent p-0 text-[11px] cursor-pointer transition-colors ${
              route === 'settings' && settingsPane === 'about'
                ? 'text-text-primary font-semibold'
                : 'text-text-tertiary hover:text-text-primary underline underline-offset-2'
            }`}
          >
            {t('settings.about')}
          </button>
        </div>
      </aside>

      <main className="flex-1 min-w-0 flex flex-col bg-[var(--color-bg-canvas)]">
        <div className="h-7 shrink-0" data-tauri-drag-region />
        <AccessibilityBanner />
        <div className="flex-1 overflow-y-auto">{children}</div>
      </main>
    </div>
  )
}
