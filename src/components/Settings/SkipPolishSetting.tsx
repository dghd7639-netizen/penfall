import { useState } from 'react'
import { useTranslation } from 'react-i18next'
import { useAppStore, type AppConfig } from '../../stores/appStore'
import { SettingRow } from './shared/SettingPrimitives'
import { Toggle } from './shared/Toggle'

const MIN_CHARS = 4
const MAX_CHARS = 100

/** Lets clean short dictations skip AI polish, up to a length the user picks. */
export function SkipPolishSetting({
  onCommit,
}: {
  onCommit?: (patch: Partial<AppConfig>) => void
} = {}) {
  const { t } = useTranslation()
  const polishEnabled = useAppStore((s) => s.config.polish_enabled)
  const enabled = useAppStore((s) => s.config.skip_polish_when_clean)
  const maxChars = useAppStore((s) => s.config.skip_polish_max_chars)
  const updateConfig = useAppStore((s) => s.updateConfig)
  const [draft, setDraft] = useState<string | null>(null)

  const applyPatch = (patch: Partial<AppConfig>) => {
    if (onCommit) {
      onCommit(patch)
    } else {
      updateConfig(patch)
    }
  }

  const handleChange = (value: string) => {
    setDraft(value)
    const parsed = Number.parseInt(value, 10)
    if (parsed >= MIN_CHARS && parsed <= MAX_CHARS) {
      applyPatch({ skip_polish_max_chars: parsed })
    }
  }

  // Out-of-range input is clamped when the field loses focus.
  const commit = () => {
    if (draft === null) return
    const parsed = Number.parseInt(draft, 10)
    if (Number.isFinite(parsed)) {
      applyPatch({
        skip_polish_max_chars: Math.min(MAX_CHARS, Math.max(MIN_CHARS, parsed)),
      })
    }
    setDraft(null)
  }

  const disabled = !polishEnabled || !enabled
  return (
    <SettingRow
      title={t('settings.skipPolishWhenClean')}
      description={t('settings.skipPolishWhenCleanHint')}
    >
      <label
        className={`inline-flex items-center gap-1.5 text-[11.5px] text-text-tertiary ${
          disabled ? 'opacity-45' : ''
        }`}
      >
        <span>{t('settings.skipPolishMaxChars')}</span>
        <input
          type="number"
          inputMode="numeric"
          min={MIN_CHARS}
          max={MAX_CHARS}
          disabled={disabled}
          value={draft ?? String(maxChars)}
          onChange={(e) => handleChange(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => {
            if (e.key === 'Enter') e.currentTarget.blur()
          }}
          className="w-14 h-[26px] px-2 bg-bg-secondary border-none rounded-[7px] text-center text-[12px] text-text-primary tabular-nums outline-none focus:ring-1 focus:ring-[var(--color-border-strong)] disabled:cursor-not-allowed"
        />
      </label>
      <Toggle
        checked={enabled}
        disabled={!polishEnabled}
        ariaLabel={t('settings.skipPolishWhenClean')}
        onChange={(checked) => applyPatch({ skip_polish_when_clean: checked })}
      />
    </SettingRow>
  )
}
