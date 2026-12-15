import { useRef } from 'react'
import { useTranslation } from 'react-i18next'
import {
  Settings,
  History,
  LogOut,
  AppWindow,
  Eye,
  EyeOff,
  Sparkles,
  Languages,
  Check,
} from 'lucide-react'
import { setActiveTranslationTarget, setCapsuleAutoHide, updateConfig } from '../../lib/tauri'
import { TARGET_LANGUAGES } from '../../lib/constants'
import { useCapsulePointerHover } from '../../hooks/useCapsulePointerHover'
import { useAppStore, type PolishStyle } from '../../stores/appStore'

interface Props {
  onClose: () => void
}

const POLISH_STYLES: Array<{ value: PolishStyle; labelKey: string }> = [
  { value: 'minimal', labelKey: 'settings.polishStyleMinimal' },
  { value: 'clean', labelKey: 'settings.polishStyleClean' },
  { value: 'structured', labelKey: 'settings.polishStyleStructured' },
  { value: 'professional', labelKey: 'settings.polishStyleProfessional' },
]

export function CapsuleContextMenu({ onClose }: Props) {
  const { t } = useTranslation()
  const config = useAppStore((s) => s.config)
  const updateStoreConfig = useAppStore((s) => s.updateConfig)
  const capsuleAutoHide = config.capsule_auto_hide
  const targets = config.translation.targets
  const menuRef = useRef<HTMLDivElement | null>(null)

  const { hoveredId, pressedId, getItemHandlers } = useCapsulePointerHover({
    active: true,
    containerRef: menuRef,
  })

  const menuItemClass = (id: string) =>
    `flex items-center gap-2.5 w-full px-2.5 py-1.5 rounded-[7px] text-[12.5px] text-text-primary transition-[background-color,transform] duration-100 border-none cursor-pointer text-left ${
      pressedId === id
        ? 'bg-[var(--color-popover-item-active)] scale-[0.985]'
        : hoveredId === id
          ? 'bg-[var(--color-popover-item-hover)]'
          : 'bg-transparent hover:bg-[var(--color-popover-item-hover)] active:bg-[var(--color-popover-item-active)] active:scale-[0.985]'
    }`

  const toggleItemClass = (id: string) =>
    `flex items-center justify-between gap-2 w-full px-2.5 py-1.5 rounded-[7px] text-[12.5px] text-text-primary transition-[background-color,transform] duration-100 border-none cursor-pointer text-left ${
      pressedId === id
        ? 'bg-[var(--color-popover-item-active)] scale-[0.985]'
        : hoveredId === id
          ? 'bg-[var(--color-popover-item-hover)]'
          : 'bg-transparent hover:bg-[var(--color-popover-item-hover)] active:bg-[var(--color-popover-item-active)] active:scale-[0.985]'
    }`

  const persistPatch = async (patch: Partial<typeof config>) => {
    const nextConfig = { ...useAppStore.getState().config, ...patch }
    updateStoreConfig(patch)
    try {
      await updateConfig(nextConfig)
    } catch (error) {
      console.error('Failed to persist capsule quick toggle:', error)
    }
  }

  const handleSelectTranslationTarget = async (code: string) => {
    if (code === config.translation.active_target) return
    try {
      const updated = await setActiveTranslationTarget(code)
      updateStoreConfig({ translation: updated, target_lang: updated.active_target })
    } catch (error) {
      console.error('Failed to switch translation target from capsule menu:', error)
    }
  }

  const openMainWindow = async (hash: string) => {
    try {
      const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow')
      const { emitTo } = await import('@tauri-apps/api/event')
      const mainWin = await WebviewWindow.getByLabel('main')
      if (mainWin) {
        await mainWin.show()
        await mainWin.setFocus()
        await emitTo('main', 'navigate', hash)
      }
    } catch {
      /* ignore – window may not exist */
    }
  }

  const targetLabel = (code: string) => {
    const entry = TARGET_LANGUAGES.find((item) => item.value === code)
    if (!entry) return code.toUpperCase()
    return entry.labelKey ? t(entry.labelKey) : (entry.label ?? code.toUpperCase())
  }

  return (
    <>
      <div className="fixed inset-0 z-40" onClick={onClose} />
      <div ref={menuRef} className="relative z-50 w-[232px] p-1.5 capsule-popover" role="menu">
        <button
          type="button"
          {...getItemHandlers('open-main')}
          onClick={() => {
            void openMainWindow('#/')
            onClose()
          }}
          role="menuitem"
          className={menuItemClass('open-main')}
        >
          <AppWindow size={13.5} className="text-text-secondary shrink-0" />
          {t('capsule.menu.openMainWindow')}
        </button>

        <div className="my-1.5 border-t border-border" />

        {/* Quick AI Polish Toggle & Style Strip */}
        <button
          type="button"
          role="menuitemcheckbox"
          aria-checked={config.polish_enabled}
          {...getItemHandlers('polish')}
          onClick={() => void persistPatch({ polish_enabled: !config.polish_enabled })}
          className={toggleItemClass('polish')}
        >
          <span className="flex items-center gap-2.5 min-w-0">
            <Sparkles size={13.5} className="text-text-secondary shrink-0" />
            <span className="truncate">{t('capsule.menu.aiPolish')}</span>
          </span>
          <span
            aria-hidden="true"
            className={`text-[11px] font-medium shrink-0 ${
              config.polish_enabled ? 'text-success' : 'text-text-tertiary'
            }`}
          >
            {config.polish_enabled ? t('capsule.menu.on') : t('capsule.menu.off')}
          </span>
        </button>

        {config.polish_enabled && (
          <div
            role="radiogroup"
            aria-label={t('capsule.menu.polishStyle')}
            className="grid grid-cols-4 gap-1 px-1.5 pt-1 pb-1.5"
          >
            {POLISH_STYLES.map((style) => {
              const active = config.polish_style === style.value
              const id = `style:${style.value}`
              const hovered = hoveredId === id
              const pressed = pressedId === id
              return (
                <button
                  key={style.value}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  {...getItemHandlers(id)}
                  onClick={() => void persistPatch({ polish_style: style.value })}
                  className={`h-[24px] rounded-[6px] border-none px-1 text-[11px] cursor-pointer transition-colors truncate ${
                    active
                      ? 'bg-accent text-on-accent font-medium'
                      : pressed
                        ? 'bg-[var(--color-popover-item-active)] text-text-primary'
                        : hovered
                          ? 'bg-[var(--color-popover-item-hover)] text-text-primary'
                          : 'bg-bg-secondary text-text-secondary hover:bg-[var(--color-popover-item-hover)] hover:text-text-primary'
                  }`}
                >
                  {t(style.labelKey)}
                </button>
              )
            })}
          </div>
        )}

        {/* Quick Translation Toggle & Active Target */}
        <button
          type="button"
          role="menuitemcheckbox"
          aria-checked={config.translate_enabled}
          {...getItemHandlers('translate')}
          onClick={() => void persistPatch({ translate_enabled: !config.translate_enabled })}
          className={toggleItemClass('translate')}
        >
          <span className="flex items-center gap-2.5 min-w-0">
            <Languages size={13.5} className="text-text-secondary shrink-0" />
            <span className="truncate">{t('capsule.menu.translate')}</span>
          </span>
          <span
            aria-hidden="true"
            className={`text-[11px] font-medium shrink-0 ${
              config.translate_enabled ? 'text-success' : 'text-text-tertiary'
            }`}
          >
            {config.translate_enabled ? t('capsule.menu.on') : t('capsule.menu.off')}
          </span>
        </button>

        {config.translate_enabled && targets.length > 0 && (
          <div
            role="radiogroup"
            aria-label={t('settings.targetLanguage')}
            className="flex flex-wrap gap-1 px-1.5 pt-1 pb-1"
          >
            {targets.map((code) => {
              const active = config.translation.active_target === code
              const id = `target:${code}`
              const hovered = hoveredId === id
              const pressed = pressedId === id
              return (
                <button
                  key={code}
                  type="button"
                  role="radio"
                  aria-checked={active}
                  {...getItemHandlers(id)}
                  onClick={() => void handleSelectTranslationTarget(code)}
                  className={`inline-flex items-center gap-1 h-[22px] rounded-[6px] border-none px-2 text-[11px] cursor-pointer transition-colors ${
                    active
                      ? 'bg-accent text-on-accent font-medium'
                      : pressed
                        ? 'bg-[var(--color-popover-item-active)] text-text-primary'
                        : hovered
                          ? 'bg-[var(--color-popover-item-hover)] text-text-primary'
                          : 'bg-bg-secondary text-text-secondary hover:bg-[var(--color-popover-item-hover)] hover:text-text-primary'
                  }`}
                >
                  {active && <Check size={10} />}
                  {targetLabel(code)}
                </button>
              )
            })}
          </div>
        )}

        <div className="my-1.5 border-t border-border" />

        <button
          type="button"
          {...getItemHandlers('auto-hide')}
          onClick={async () => {
            await setCapsuleAutoHide(!capsuleAutoHide)
            onClose()
          }}
          role="menuitem"
          className={menuItemClass('auto-hide')}
        >
          {capsuleAutoHide ? (
            <Eye size={13.5} className="text-text-secondary shrink-0" />
          ) : (
            <EyeOff size={13.5} className="text-text-secondary shrink-0" />
          )}
          {capsuleAutoHide ? t('capsule.menu.keepVisible') : t('capsule.menu.hideWhenIdle')}
        </button>

        <button
          type="button"
          {...getItemHandlers('settings')}
          onClick={() => {
            void openMainWindow('#/settings')
            onClose()
          }}
          role="menuitem"
          className={menuItemClass('settings')}
        >
          <Settings size={13.5} className="text-text-secondary shrink-0" />
          {t('capsule.menu.settings')}
        </button>

        <button
          type="button"
          {...getItemHandlers('history')}
          onClick={() => {
            void openMainWindow('#/history')
            onClose()
          }}
          role="menuitem"
          className={menuItemClass('history')}
        >
          <History size={13.5} className="text-text-secondary shrink-0" />
          {t('capsule.menu.history')}
        </button>

        <div className="my-1.5 border-t border-border" />

        <button
          type="button"
          {...getItemHandlers('exit')}
          onClick={() => {
            import('@tauri-apps/api/core')
              .then(({ invoke }) => invoke('plugin:process|exit', { code: 0 }))
              .catch(() => {})
            onClose()
          }}
          role="menuitem"
          className={menuItemClass('exit')}
        >
          <LogOut size={13.5} className="text-text-secondary shrink-0" />
          {t('capsule.menu.exit')}
        </button>
      </div>
    </>
  )
}
