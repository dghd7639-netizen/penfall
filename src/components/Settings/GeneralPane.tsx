import { useState, useEffect, useRef } from 'react'
import { useTranslation } from 'react-i18next'
import { invoke } from '@tauri-apps/api/core'
import { ChevronDown, Play } from 'lucide-react'
import i18n from '../../i18n'
import { isMacPlatform, useAppStore } from '../../stores/appStore'
import type { AppConfig, HotkeyMode, OutputMode, ShortcutBinding } from '../../stores/appStore'
import {
  captureMouseButton,
  previewCueSound,
  openRecordingsDir,
  getPlatformCapabilities,
  getHotkeyStatus,
  resumeHotkey,
} from '../../lib/tauri'
import type { HotkeyStatus } from '../../lib/tauri'
import { CUE_SOUNDS, UI_LANGUAGES } from '../../lib/constants'
import { SegmentedControl } from './shared/SegmentedControl'
import { Toggle } from './shared/Toggle'
import { SettingCard, SettingRow } from './shared/SettingPrimitives'
import { saveImmediateConfigPatch } from './shared/useAutoSaveConfig'
import { ShortcutBindingList } from './ShortcutBindingList'

const MAC_ACCESSIBILITY_HOTKEY_ERROR = 'Accessibility permission may be denied'

function applyPreferencePatch(patch: Partial<AppConfig>) {
  void saveImmediateConfigPatch(patch)
}

export function GeneralPane() {
  const config = useAppStore((s) => s.config)
  const platformCapabilities = useAppStore((s) => s.platformCapabilities)
  const setPlatformCapabilities = useAppStore((s) => s.setPlatformCapabilities)
  const hotkeyRegistrationError = useAppStore((s) => s.hotkeyRegistrationError)
  const setHotkeyRegistrationError = useAppStore((s) => s.setHotkeyRegistrationError)
  const accessibilityTrusted = useAppStore((s) => s.accessibilityTrusted)
  const { t } = useTranslation()
  const isMac = isMacPlatform()
  const [hotkeyStatus, setHotkeyStatus] = useState<HotkeyStatus | null>(null)
  const [advancedOpen, setAdvancedOpen] = useState(false)
  const accessibilityRecoveryAttemptedRef = useRef(false)

  useEffect(() => {
    if (platformCapabilities) return
    getPlatformCapabilities()
      .then(setPlatformCapabilities)
      .catch((err) => {
        console.error('Failed to load platform capabilities:', err)
      })
  }, [platformCapabilities, setPlatformCapabilities])

  useEffect(() => {
    let cancelled = false
    getHotkeyStatus()
      .then((status) => {
        if (!cancelled && status) {
          setHotkeyStatus(status)
          setHotkeyRegistrationError(status.registration_error)
        }
      })
      .catch((err) => {
        console.error('Failed to load hotkey status:', err)
      })
    return () => {
      cancelled = true
    }
  }, [config.hotkeys, hotkeyRegistrationError, setHotkeyRegistrationError])

  useEffect(() => {
    if (
      !isMac ||
      !accessibilityTrusted ||
      !hotkeyRegistrationError?.includes(MAC_ACCESSIBILITY_HOTKEY_ERROR)
    ) {
      if (!hotkeyRegistrationError) {
        accessibilityRecoveryAttemptedRef.current = false
      }
      return
    }
    if (accessibilityRecoveryAttemptedRef.current) return
    accessibilityRecoveryAttemptedRef.current = true

    resumeHotkey()
      .then(() => {
        setHotkeyRegistrationError(null)
      })
      .catch((err) => {
        const message = err instanceof Error ? err.message : String(err)
        setHotkeyRegistrationError(message)
      })
  }, [accessibilityTrusted, hotkeyRegistrationError, isMac, setHotkeyRegistrationError])

  const hotkeyStatusMessage = hotkeyStatus?.conflict
    ? t('settings.hotkeyConflict')
    : hotkeyStatus && (!hotkeyStatus.dictation.valid || !hotkeyStatus.ask.valid)
      ? t('settings.hotkeyInvalid')
      : null
  const registrationErrorCoveredByAccessibilityBanner = Boolean(
    isMac &&
    !accessibilityTrusted &&
    hotkeyRegistrationError?.includes('Accessibility permission may be denied'),
  )
  const dictationSpecialOptions = isMac ? [{ value: 'Fn', label: 'Fn' }] : []
  const translateSpecialOptions = isMac ? [{ value: 'Fn+LeftShift', label: 'Fn + Left Shift' }] : []
  const dictationBindings = config.hotkeys.dictationBindings?.length
    ? config.hotkeys.dictationBindings
    : [config.hotkeys.dictation]
  const askBindings = config.hotkeys.askBindings ?? (config.hotkeys.ask ? [config.hotkeys.ask] : [])
  const translateBindings =
    config.hotkeys.translateBindings ?? (config.hotkeys.translate ? [config.hotkeys.translate] : [])
  const secondaryBindings = [
    config.hotkeys.editSelection,
    config.hotkeys.switchScene,
    config.hotkeys.openApp,
  ].filter((binding): binding is ShortcutBinding => Boolean(binding))
  const otherBindingsFor = (role: 'dictation' | 'ask' | 'translate') => [
    ...(role === 'dictation' ? [] : dictationBindings),
    ...(role === 'ask' ? [] : askBindings),
    ...(role === 'translate' ? [] : translateBindings),
    ...secondaryBindings,
  ]
  const updateCoreBindings = (
    role: 'dictation' | 'ask' | 'translate',
    bindings: ShortcutBinding[],
  ) => {
    const nextHotkeys = { ...config.hotkeys }
    if (role === 'dictation') {
      if (bindings.length === 0) return
      nextHotkeys.dictationBindings = bindings
      nextHotkeys.dictation = bindings[0]
    } else if (role === 'ask') {
      nextHotkeys.askBindings = bindings
      nextHotkeys.ask = bindings[0] ?? null
    } else {
      nextHotkeys.translateBindings = bindings
      nextHotkeys.translate = bindings[0] ?? null
    }
    applyPreferencePatch({ hotkeys: nextHotkeys })
  }

  const currentUiLang = config.ui_language || i18n.language || 'zh'
  const handleSelectUiLanguage = (value: string) => {
    void i18n.changeLanguage?.(value)
    if (typeof localStorage !== 'undefined' && typeof localStorage.setItem === 'function') {
      localStorage.setItem('ui_language', value)
    }
    applyPreferencePatch({ ui_language: value })
    Promise.resolve(invoke('refresh_tray_labels')).catch(() => {})
  }

  return (
    <div className="space-y-6">
      {/* 1. 快捷键与触发手势 */}
      <SettingCard title={t('settings.hotkey')}>
        <div className="px-4 py-3.5 space-y-3">
          <ShortcutBindingList
            role="dictation"
            label={t('settings.dictationHotkey')}
            bindings={dictationBindings}
            otherBindings={otherBindingsFor('dictation')}
            required
            specialOptions={dictationSpecialOptions}
            onChange={(bindings) => updateCoreBindings('dictation', bindings)}
          />
          <ShortcutBindingList
            role="translate"
            label={t('settings.translateHotkey')}
            bindings={translateBindings}
            otherBindings={otherBindingsFor('translate')}
            required={false}
            specialOptions={translateSpecialOptions}
            onChange={(bindings) => updateCoreBindings('translate', bindings)}
          />
          {platformCapabilities && !platformCapabilities.globalHotkeyReliable && (
            <p className="rounded-[8px] border border-border bg-bg-secondary px-3 py-2 text-[12px] leading-relaxed text-text-secondary">
              {t('settings.waylandHotkeyLimited')}
            </p>
          )}
          {hotkeyRegistrationError && !registrationErrorCoveredByAccessibilityBanner && (
            <p className="rounded-[8px] border border-error/30 bg-error/10 px-3 py-2 text-[12px] leading-relaxed text-error">
              {t('settings.hotkeyRegistrationFailed')}
            </p>
          )}
          {hotkeyStatusMessage && (
            <p className="rounded-[8px] border border-border bg-bg-secondary px-3 py-2 text-[12px] leading-relaxed text-text-secondary">
              {hotkeyStatusMessage}
            </p>
          )}
        </div>

        <SettingRow title={t('settings.dictationMode')}>
          <div className="w-[230px]">
            <SegmentedControl
              options={[
                { value: 'hold', label: t('settings.holdToTalk') },
                { value: 'toggle', label: t('settings.toggleOnOff') },
              ]}
              value={config.hotkey_mode}
              onChange={(v) => applyPreferencePatch({ hotkey_mode: v as HotkeyMode })}
            />
          </div>
        </SettingRow>

        <MouseButtonRow />
      </SettingCard>

      {/* 2. 文字写入与提示音 */}
      <SettingCard title={t('settings.outputMode')}>
        <div className="px-4 py-3 space-y-2">
          <SegmentedControl
            options={[
              { value: 'keyboard', label: t('settings.keyboardSimulation') },
              { value: 'clipboard', label: t('settings.clipboardPaste') },
            ]}
            value={config.output_mode}
            onChange={(v) => {
              const outputMode = v as OutputMode
              applyPreferencePatch({
                output_mode: outputMode,
                insertion_strategy: outputMode === 'clipboard' ? 'clipboardPaste' : 'auto',
              })
            }}
          />
          {config.output_mode === 'clipboard' &&
            platformCapabilities &&
            !platformCapabilities.clipboardAutoPasteReliable && (
              <p className="rounded-[8px] border border-border bg-bg-secondary px-3 py-2 text-[12px] leading-relaxed text-text-secondary">
                {t('settings.waylandClipboardCopyOnly')}
              </p>
            )}
        </div>

        <div className="px-4 py-3.5">
          <CueSoundSection embedded />
        </div>
      </SettingCard>

      {/* 3. 界面语言与桌面行为（从「关于」归位） */}
      <SettingCard title={t('settings.other')}>
        <SettingRow title={t('settings.uiLanguage')} description={t('settings.uiLanguageDesc')}>
          <select
            aria-label={t('settings.uiLanguage')}
            value={currentUiLang}
            onChange={(e) => handleSelectUiLanguage(e.target.value)}
            className="rounded-[8px] border border-border bg-bg-secondary px-3 py-1.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus transition-colors"
          >
            {UI_LANGUAGES.map((lang) => (
              <option key={lang.value} value={lang.value}>
                {lang.label}
              </option>
            ))}
          </select>
        </SettingRow>

        <div>
          <button
            type="button"
            aria-expanded={advancedOpen}
            onClick={() => setAdvancedOpen((open) => !open)}
            className="flex w-full items-center justify-between px-4 py-2.5 bg-transparent border-none cursor-pointer text-left text-[12.5px] font-medium text-text-secondary hover:text-text-primary hover:bg-bg-secondary/40 transition-colors"
          >
            <span>{t('settings.advancedGeneral')}</span>
            <ChevronDown
              size={14}
              className={`text-text-tertiary transition-transform ${advancedOpen ? 'rotate-180' : ''}`}
            />
          </button>

          {advancedOpen && (
            <div className="border-t border-border divide-y divide-border bg-bg-secondary/25">
              <div className="px-4 py-2.5">
                <Toggle
                  checked={config.auto_start}
                  onChange={(checked) => applyPreferencePatch({ auto_start: checked })}
                  label={t('settings.launchAtStartup')}
                />
              </div>
              <div className="px-4 py-2.5">
                <Toggle
                  checked={config.capsule_auto_hide}
                  onChange={(checked) => applyPreferencePatch({ capsule_auto_hide: checked })}
                  label={t('settings.hideCapsuleWhenIdle')}
                />
              </div>
            </div>
          )}
        </div>
      </SettingCard>

      {/* 4. 历史记录与本机隐私 */}
      <SettingCard title="历史记录与隐私">
        <div className="px-4 py-3.5 space-y-2.5">
          <div className="flex items-center justify-between gap-4">
            <Toggle
              checked={config.history_enabled}
              onChange={(checked) => applyPreferencePatch({ history_enabled: checked })}
              label="在本机保存文字历史"
            />
            <label className="flex items-center gap-2 text-[12.5px] text-text-secondary">
              保留时间
              <select
                className="rounded-[8px] border border-border bg-bg-secondary px-2.5 py-1 text-[12.5px] text-text-primary outline-none focus:border-border-focus"
                value={config.history_retention_days}
                onChange={(e) =>
                  applyPreferencePatch({ history_retention_days: Number(e.target.value) })
                }
              >
                <option value={7}>7 天</option>
                <option value={30}>30 天</option>
                <option value={90}>90 天</option>
                <option value={0}>不限时间</option>
              </select>
            </label>
          </div>
          <p className="text-[11.5px] text-text-tertiary leading-relaxed">
            关闭后不再保存新记录。历史页可清空已有记录；到期记录在读取或新增历史时清理。
          </p>
        </div>

        <div className="px-4 py-3.5 space-y-2">
          <div className="flex items-center justify-between gap-3">
            <Toggle
              checked={config.save_raw_audio}
              onChange={(checked) => applyPreferencePatch({ save_raw_audio: checked })}
              label="在本机保存原始录音"
            />
            <button
              type="button"
              onClick={() => void openRecordingsDir().catch(() => {})}
              className="shrink-0 rounded-[8px] border border-border bg-bg-secondary px-2.5 py-1 text-[12px] text-text-secondary cursor-pointer transition-colors hover:border-border-focus hover:text-text-primary"
            >
              打开录音文件夹
            </button>
          </div>
          <p className="text-[11.5px] text-text-tertiary leading-relaxed">
            开启后每次听写保存原始 WAV 音频（最多保留最近 50 条），方便排查识别效果。
          </p>
        </div>
      </SettingCard>
    </div>
  )
}

export function CueSoundSection({ embedded = false }: { embedded?: boolean }) {
  const config = useAppStore((s) => s.config)
  const selected = CUE_SOUNDS.some((sound) => sound.id === config.cue_sound)
    ? config.cue_sound
    : 'water-drop'

  const content = (
    <>
      <div className="mb-2 flex items-center justify-between">
        <span className="text-[12.5px] font-medium text-text-primary">提示音</span>
        <span className="text-[11px] text-text-tertiary">开始与结束录音时播放，点选即试听</span>
      </div>
      <div
        role="radiogroup"
        aria-label="提示音"
        className="grid grid-cols-1 sm:grid-cols-2 gap-1.5"
      >
        {CUE_SOUNDS.map((sound) => (
          <div
            key={sound.id}
            className={`flex items-center gap-2.5 rounded-[9px] border px-3 py-2 text-[12.5px] transition-colors ${
              selected === sound.id
                ? 'border-border-focus bg-bg-secondary'
                : 'border-border bg-bg-primary hover:bg-bg-secondary/50'
            }`}
          >
            <label className="flex flex-1 min-w-0 items-center gap-2.5 cursor-pointer">
              <input
                type="radio"
                name="cue-sound"
                value={sound.id}
                checked={selected === sound.id}
                onChange={() => {
                  applyPreferencePatch({ cue_sound: sound.id })
                  if (sound.id !== 'off') void previewCueSound(sound.id).catch(() => {})
                }}
                className="accent-accent"
              />
              <span className="min-w-0">
                <span className="block font-medium text-text-primary">{sound.label}</span>
                <span className="block text-[11px] text-text-tertiary truncate">
                  {sound.description}
                </span>
              </span>
            </label>
            {sound.id !== 'off' && (
              <button
                type="button"
                aria-label={`试听${sound.label}`}
                title={`试听${sound.label}`}
                onClick={() => void previewCueSound(sound.id).catch(() => {})}
                className="shrink-0 flex items-center justify-center w-6 h-6 rounded-full border border-border bg-transparent text-text-secondary cursor-pointer hover:border-border-focus hover:text-text-primary"
              >
                <Play size={11} />
              </button>
            )}
          </div>
        ))}
      </div>
    </>
  )

  if (embedded) return content
  return (
    <SettingCard title="提示音">
      <div className="p-4">{content}</div>
    </SettingCard>
  )
}

function mouseButtonLabel(button: number) {
  if (button === 2) return '鼠标中键'
  if (button === 3) return '鼠标侧键（后退）'
  if (button === 4) return '鼠标侧键（前进）'
  return `鼠标按键 ${button + 1}`
}

function MouseButtonRow() {
  const config = useAppStore((s) => s.config)
  const [capturing, setCapturing] = useState(false)
  const [error, setError] = useState('')

  async function capture() {
    setCapturing(true)
    setError('')
    try {
      const btn = await captureMouseButton()
      applyPreferencePatch({ dictation_mouse_button: btn })
    } catch {
      setError('没有检测到鼠标按键。请授予辅助功能权限后，在 10 秒内按下鼠标中键或侧键。')
    } finally {
      setCapturing(false)
    }
  }

  return (
    <div className="px-4 py-3 space-y-2">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="text-[13px] font-medium text-text-primary">鼠标按键触发</p>
          <p className="text-[11.5px] text-text-tertiary mt-0.5">
            用鼠标中键或侧键开始 / 结束听写，启用后会接管该按键原功能
          </p>
        </div>
        <div className="flex items-center gap-1.5 text-[12.5px]">
          <span className="rounded-[7px] border border-border bg-bg-secondary px-2.5 py-1 text-text-primary">
            {capturing
              ? '请按下鼠标按键…'
              : config.dictation_mouse_button
                ? mouseButtonLabel(config.dictation_mouse_button)
                : '未设置'}
          </span>
          <button
            type="button"
            disabled={capturing}
            onClick={() => void capture()}
            className="rounded-[7px] border border-border bg-bg-primary px-2.5 py-1 text-text-secondary cursor-pointer hover:border-border-focus hover:text-text-primary disabled:opacity-50"
          >
            {config.dictation_mouse_button ? '重录' : '录制按键'}
          </button>
          {config.dictation_mouse_button > 0 && (
            <button
              type="button"
              onClick={() => applyPreferencePatch({ dictation_mouse_button: 0 })}
              className="rounded-[7px] border border-border bg-bg-primary px-2 py-1 text-text-tertiary cursor-pointer hover:border-border-focus hover:text-text-primary"
            >
              清除
            </button>
          )}
        </div>
      </div>
      {error && <p className="text-[12px] text-error">{error}</p>}
    </div>
  )
}
