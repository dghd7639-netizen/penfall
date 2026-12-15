import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  Check,
  ChevronRight,
  Copy,
  Eye,
  EyeOff,
  KeyRound,
  Pencil,
  Pin,
  Plus,
  Search,
  ShieldCheck,
  Trash2,
  X,
} from 'lucide-react'
import {
  isMacPlatform,
  useAppStore,
  type AppConfig,
  type VaultEntrySummary,
  type VaultPasswordAuth,
} from '../../stores/appStore'
import {
  createVaultEntry,
  deleteVaultEntry,
  listVaultEntries,
  revealVaultPassword,
  updateVaultEntry,
} from '../../lib/tauri'
import { FOCUS_SEARCH_EVENT } from '../MainLayout'
import { toast } from '../toast-service'
import { Collapsible } from './shared/Collapsible'
import { SegmentedControl } from './shared/SegmentedControl'
import { SettingCard, SettingRow } from './shared/SettingPrimitives'
import { Toggle } from './shared/Toggle'
import { saveImmediateConfigPatch } from './shared/useAutoSaveConfig'

interface FormState {
  mode: 'create' | 'edit'
  id: number | null
  label: string
  username: string
  password: string
  clearExistingPassword: boolean
  existingHasPassword: boolean
  domain: string
  aliases: string
  pinned: boolean
}

const EMPTY_FORM: FormState = {
  mode: 'create',
  id: null,
  label: '',
  username: '',
  password: '',
  clearExistingPassword: false,
  existingHasPassword: false,
  domain: '',
  aliases: '',
  pinned: false,
}

function parseTriggerText(raw: string): string[] {
  return raw
    .split(/[,，、;\n]+/)
    .map((item) => item.trim())
    .filter(Boolean)
}

function applyVaultConfigPatch(patch: Partial<AppConfig>) {
  void saveImmediateConfigPatch(patch)
}

export function VaultPane() {
  const { t } = useTranslation()
  const config = useAppStore((s) => s.config)
  const isMac = isMacPlatform()

  const [entries, setEntries] = useState<VaultEntrySummary[]>([])
  const [loading, setLoading] = useState(true)
  const [search, setSearch] = useState('')
  const [form, setForm] = useState<FormState | null>(null)
  const [showFormPassword, setShowFormPassword] = useState(false)
  const [saving, setSaving] = useState(false)
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null)
  const [copiedKey, setCopiedKey] = useState<string | null>(null)
  const [revealedPasswords, setRevealedPasswords] = useState<Record<number, string>>({})
  const [revealingId, setRevealingId] = useState<number | null>(null)
  const [triggersOpen, setTriggersOpen] = useState(false)
  const [accountTriggersText, setAccountTriggersText] = useState(() =>
    (config.vault_account_triggers ?? []).join('，'),
  )
  const [passwordTriggersText, setPasswordTriggersText] = useState(() =>
    (config.vault_password_triggers ?? []).join('，'),
  )
  const searchInputRef = useRef<HTMLInputElement | null>(null)
  const revealTimers = useRef<Record<number, number>>({})

  useEffect(() => {
    setAccountTriggersText((config.vault_account_triggers ?? []).join('，'))
  }, [config.vault_account_triggers])

  useEffect(() => {
    setPasswordTriggersText((config.vault_password_triggers ?? []).join('，'))
  }, [config.vault_password_triggers])

  const loadEntries = useCallback(async () => {
    try {
      const list = await listVaultEntries()
      setEntries(list)
    } catch (error) {
      console.error('Failed to load vault entries:', error)
      toast.error(t('vault.loadFailed'))
    } finally {
      setLoading(false)
    }
  }, [t])

  useEffect(() => {
    void loadEntries()
  }, [loadEntries])

  useEffect(() => {
    const timers = revealTimers.current
    return () => {
      Object.values(timers).forEach((timerId) => window.clearTimeout(timerId))
    }
  }, [])

  useEffect(() => {
    const onFocusSearch = () => {
      searchInputRef.current?.focus()
      searchInputRef.current?.select()
    }
    window.addEventListener(FOCUS_SEARCH_EVENT, onFocusSearch)
    return () => window.removeEventListener(FOCUS_SEARCH_EVENT, onFocusSearch)
  }, [])

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    if (!q) return entries
    return entries.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        item.username.toLowerCase().includes(q) ||
        item.domain.toLowerCase().includes(q) ||
        item.aliases.toLowerCase().includes(q),
    )
  }, [entries, search])

  const handleCopy = (key: string, value: string) => {
    navigator.clipboard
      .writeText(value)
      .then(() => {
        setCopiedKey(key)
        window.setTimeout(() => {
          setCopiedKey((current) => (current === key ? null : current))
        }, 1500)
      })
      .catch(() => {
        toast.error(t('vault.copyFailed'))
      })
  }

  const openCreateForm = () => {
    setShowFormPassword(false)
    setForm({ ...EMPTY_FORM })
  }

  const openEditForm = (entry: VaultEntrySummary) => {
    setShowFormPassword(false)
    setForm({
      mode: 'edit',
      id: entry.id,
      label: entry.label,
      username: entry.username,
      password: '',
      clearExistingPassword: false,
      existingHasPassword: entry.has_password,
      domain: entry.domain,
      aliases: entry.aliases,
      pinned: entry.pinned,
    })
  }

  const handleSubmitForm = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!form || saving) return
    const label = form.label.trim()
    const username = form.username.trim()
    if (!label) {
      toast.error(t('vault.labelRequired'))
      return
    }
    const willHavePassword =
      form.mode === 'create'
        ? form.password.length > 0
        : form.password.length > 0 || (form.existingHasPassword && !form.clearExistingPassword)
    if (!username && !willHavePassword) {
      toast.error(t('vault.entryEmpty'))
      return
    }

    setSaving(true)
    try {
      if (form.mode === 'create') {
        await createVaultEntry({
          label,
          username,
          password: form.password.length > 0 ? form.password : null,
          domain: form.domain.trim(),
          aliases: form.aliases.trim(),
          pinned: form.pinned,
        })
        toast.success(t('vault.created'))
      } else if (form.id !== null) {
        const passwordPayload =
          form.password.length > 0 ? form.password : form.clearExistingPassword ? '' : null
        await updateVaultEntry({
          id: form.id,
          label,
          username,
          password: passwordPayload,
          domain: form.domain.trim(),
          aliases: form.aliases.trim(),
          pinned: form.pinned,
        })
        // Clear any revealed cached password for this entry after edit.
        setRevealedPasswords((prev) => {
          if (!(form.id! in prev)) return prev
          const next = { ...prev }
          delete next[form.id!]
          return next
        })
        toast.success(t('vault.updated'))
      }
      setForm(null)
      await loadEntries()
    } catch (error) {
      console.error('Failed to save vault entry:', error)
      toast.error(t('vault.saveFailed'))
    } finally {
      setSaving(false)
    }
  }

  const handleTogglePin = async (entry: VaultEntrySummary) => {
    try {
      await updateVaultEntry({
        id: entry.id,
        label: entry.label,
        username: entry.username,
        password: null,
        domain: entry.domain,
        aliases: entry.aliases,
        pinned: !entry.pinned,
      })
      await loadEntries()
    } catch (error) {
      console.error('Failed to toggle pin:', error)
      toast.error(t('vault.saveFailed'))
    }
  }

  const handleDelete = async (id: number) => {
    try {
      await deleteVaultEntry(id)
      setConfirmDeleteId(null)
      setEntries((prev) => prev.filter((item) => item.id !== id))
      setRevealedPasswords((prev) => {
        if (!(id in prev)) return prev
        const next = { ...prev }
        delete next[id]
        return next
      })
      toast.success(t('vault.deleted'))
    } catch (error) {
      console.error('Failed to delete vault entry:', error)
      toast.error(t('vault.deleteFailed'))
    }
  }

  const handleToggleReveal = async (id: number) => {
    if (id in revealedPasswords) {
      if (revealTimers.current[id]) {
        window.clearTimeout(revealTimers.current[id])
        delete revealTimers.current[id]
      }
      setRevealedPasswords((prev) => {
        const next = { ...prev }
        delete next[id]
        return next
      })
      return
    }
    if (revealingId !== null) return
    setRevealingId(id)
    try {
      const secret = await revealVaultPassword(id)
      if (secret !== null) {
        setRevealedPasswords((prev) => ({ ...prev, [id]: secret }))
        // Auto-hide revealed password after 15 seconds.
        revealTimers.current[id] = window.setTimeout(() => {
          setRevealedPasswords((prev) => {
            if (!(id in prev)) return prev
            const next = { ...prev }
            delete next[id]
            return next
          })
          delete revealTimers.current[id]
        }, 15_000)
      }
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error)
      if (msg.includes('vault_auth_cancelled')) {
        toast(t('vault.picker.authCancelled'), 'info')
      } else {
        toast.error(t('vault.revealFailed'))
      }
    } finally {
      setRevealingId(null)
    }
  }

  const saveCustomTriggers = () => {
    applyVaultConfigPatch({
      vault_account_triggers: parseTriggerText(accountTriggersText),
      vault_password_triggers: parseTriggerText(passwordTriggersText),
    })
  }

  const authValue: VaultPasswordAuth =
    config.vault_password_auth === 'session_5m' || config.vault_password_auth === 'always'
      ? config.vault_password_auth
      : 'none'

  return (
    <div className="space-y-4">
      {/* 1. 语音触发与安全设置 */}
      <SettingCard title={t('vault.settingsSection')}>
        <SettingRow title={t('vault.enableVoiceTrigger')} description={t('vault.enableDesc')}>
          <Toggle
            checked={config.vault_enabled !== false}
            ariaLabel={t('vault.enableVoiceTrigger')}
            onChange={(checked) => applyVaultConfigPatch({ vault_enabled: checked })}
          />
        </SettingRow>

        {isMac && (
          <SettingRow title={t('vault.passwordAuth')} description={t('vault.passwordAuthDesc')}>
            <div className="min-w-[236px]">
              <SegmentedControl
                compact
                options={[
                  { value: 'none', label: t('vault.authNone') },
                  { value: 'session_5m', label: t('vault.authSession5m') },
                  { value: 'always', label: t('vault.authAlways') },
                ]}
                value={authValue}
                onChange={(v) =>
                  applyVaultConfigPatch({ vault_password_auth: v as VaultPasswordAuth })
                }
              />
            </div>
          </SettingRow>
        )}

        <button
          type="button"
          aria-expanded={triggersOpen}
          onClick={() => setTriggersOpen((open) => !open)}
          className="flex w-full items-center justify-between py-2 px-2.5 -mx-2.5 rounded-[8px] bg-transparent border-none cursor-pointer text-left text-[12.5px] font-[480] text-text-secondary hover:text-text-primary hover:bg-[var(--color-row-hover)] transition-colors"
        >
          <span>{t('vault.customTriggersTitle')}</span>
          <ChevronRight
            size={13.5}
            className={`text-text-tertiary transition-transform duration-200 ${
              triggersOpen ? 'rotate-90' : ''
            }`}
          />
        </button>

        <Collapsible open={triggersOpen}>
          <div className="mt-1 rounded-[10px] bg-bg-secondary px-3.5 py-3 space-y-2.5">
            <p className="text-[11.5px] leading-relaxed text-text-tertiary">
              {t('vault.defaultTriggersHint')}
            </p>
            <div className="space-y-1">
              <label className="block text-[11.5px] font-medium text-text-secondary">
                {t('vault.extraAccountTriggers')}
              </label>
              <input
                type="text"
                value={accountTriggersText}
                onChange={(e) => setAccountTriggersText(e.target.value)}
                onBlur={saveCustomTriggers}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') saveCustomTriggers()
                }}
                placeholder={t('vault.extraAccountTriggersPlaceholder')}
                className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus transition-colors"
              />
            </div>
            <div className="space-y-1">
              <label className="block text-[11.5px] font-medium text-text-secondary">
                {t('vault.extraPasswordTriggers')}
              </label>
              <input
                type="text"
                value={passwordTriggersText}
                onChange={(e) => setPasswordTriggersText(e.target.value)}
                onBlur={saveCustomTriggers}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') saveCustomTriggers()
                }}
                placeholder={t('vault.extraPasswordTriggersPlaceholder')}
                className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus transition-colors"
              />
            </div>
          </div>
        </Collapsible>
      </SettingCard>

      {/* 2. 账号与密码列表 */}
      <SettingCard
        title={t('vault.entriesSection')}
        action={
          <button
            type="button"
            onClick={openCreateForm}
            className="inline-flex h-7 items-center gap-1 rounded-[7px] border-none bg-accent px-2.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors"
          >
            <Plus size={13} />
            {t('vault.addEntry')}
          </button>
        }
      >
        {/* Add / Edit inline form */}
        {form && (
          <form
            onSubmit={(e) => void handleSubmitForm(e)}
            className="mb-3 rounded-[10px] border border-border bg-bg-secondary/60 p-3.5 space-y-2.5"
          >
            <div className="flex items-center justify-between">
              <span className="text-[12.5px] font-medium text-text-primary">
                {form.mode === 'create' ? t('vault.addEntryTitle') : t('vault.editEntryTitle')}
              </span>
              <button
                type="button"
                onClick={() => setForm(null)}
                aria-label={t('common.cancel')}
                className="flex h-6 w-6 items-center justify-center rounded-[6px] border-none bg-transparent text-text-tertiary hover:bg-bg-tertiary hover:text-text-primary cursor-pointer"
              >
                <X size={13} />
              </button>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              <div>
                <label className="block text-[11.5px] text-text-secondary mb-1">
                  {t('vault.fieldLabel')}
                </label>
                <input
                  type="text"
                  required
                  value={form.label}
                  onChange={(e) => setForm({ ...form, label: e.target.value })}
                  placeholder={t('vault.fieldLabelPlaceholder')}
                  className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus"
                />
              </div>
              <div>
                <label className="block text-[11.5px] text-text-secondary mb-1">
                  {t('vault.fieldDomain')}
                </label>
                <input
                  type="text"
                  value={form.domain}
                  onChange={(e) => setForm({ ...form, domain: e.target.value })}
                  placeholder={t('vault.fieldDomainPlaceholder')}
                  className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus"
                />
              </div>
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
              <div>
                <label className="block text-[11.5px] text-text-secondary mb-1">
                  {t('vault.fieldUsername')}
                </label>
                <input
                  type="text"
                  autoComplete="off"
                  autoCorrect="off"
                  autoCapitalize="off"
                  spellCheck={false}
                  value={form.username}
                  onChange={(e) => setForm({ ...form, username: e.target.value })}
                  placeholder={t('vault.fieldUsernamePlaceholder')}
                  className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus font-mono"
                />
              </div>
              <div>
                <div className="flex items-center justify-between mb-1">
                  <label className="text-[11.5px] text-text-secondary">
                    {t('vault.fieldPassword')}
                  </label>
                  {form.mode === 'edit' &&
                    form.existingHasPassword &&
                    !form.clearExistingPassword &&
                    !form.password && (
                      <button
                        type="button"
                        onClick={() => setForm({ ...form, clearExistingPassword: true })}
                        className="border-none bg-transparent p-0 text-[11px] text-error cursor-pointer hover:underline"
                      >
                        {t('vault.clearPassword')}
                      </button>
                    )}
                </div>
                <div className="relative">
                  <input
                    type={showFormPassword ? 'text' : 'password'}
                    autoComplete="new-password"
                    autoCorrect="off"
                    autoCapitalize="off"
                    spellCheck={false}
                    value={form.password}
                    onChange={(e) =>
                      setForm({
                        ...form,
                        password: e.target.value,
                        clearExistingPassword: false,
                      })
                    }
                    placeholder={
                      form.mode === 'edit' &&
                      form.existingHasPassword &&
                      !form.clearExistingPassword
                        ? t('vault.keepExistingPasswordPlaceholder')
                        : t('vault.fieldPasswordPlaceholder')
                    }
                    className="w-full h-8 rounded-[7px] border border-border bg-bg-primary pl-2.5 pr-8 text-[12.5px] text-text-primary outline-none focus:border-border-focus font-mono"
                  />
                  <button
                    type="button"
                    onClick={() => setShowFormPassword((v) => !v)}
                    aria-label={
                      showFormPassword ? t('vault.hidePassword') : t('vault.showPassword')
                    }
                    className="absolute right-1.5 top-1/2 -translate-y-1/2 flex h-6 w-6 items-center justify-center rounded-[5px] border-none bg-transparent text-text-tertiary hover:text-text-primary cursor-pointer"
                  >
                    {showFormPassword ? <EyeOff size={13} /> : <Eye size={13} />}
                  </button>
                </div>
              </div>
            </div>

            <div>
              <label className="block text-[11.5px] text-text-secondary mb-1">
                {t('vault.fieldAliases')}
              </label>
              <input
                type="text"
                value={form.aliases}
                onChange={(e) => setForm({ ...form, aliases: e.target.value })}
                placeholder={t('vault.fieldAliasesPlaceholder')}
                className="w-full h-8 rounded-[7px] border border-border bg-bg-primary px-2.5 text-[12.5px] text-text-primary outline-none focus:border-border-focus"
              />
            </div>

            <div className="flex items-center justify-between pt-1">
              <label className="inline-flex items-center gap-2 text-[12px] text-text-secondary cursor-pointer select-none">
                <input
                  type="checkbox"
                  checked={form.pinned}
                  onChange={(e) => setForm({ ...form, pinned: e.target.checked })}
                  className="rounded border-border"
                />
                {t('vault.pinEntry')}
              </label>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => setForm(null)}
                  className="h-7 rounded-[7px] border-none bg-bg-tertiary px-3 text-[12px] text-text-secondary cursor-pointer hover:text-text-primary"
                >
                  {t('common.cancel')}
                </button>
                <button
                  type="submit"
                  disabled={saving}
                  className="h-7 rounded-[7px] border-none bg-accent px-3 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover disabled:opacity-50"
                >
                  {t('common.save')}
                </button>
              </div>
            </div>
          </form>
        )}

        {/* Search bar */}
        {entries.length > 0 && (
          <div className="relative mb-2.5">
            <Search
              size={13.5}
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-text-tertiary"
            />
            <input
              ref={searchInputRef}
              type="text"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={t('vault.searchPlaceholder')}
              className="w-full h-8 rounded-[8px] border border-border bg-bg-secondary/60 pl-8 pr-7 text-[12.5px] text-text-primary outline-none focus:border-border-focus transition-colors"
            />
            {search && (
              <button
                type="button"
                onClick={() => setSearch('')}
                aria-label={t('vault.clearSearch')}
                className="absolute right-1.5 top-1/2 -translate-y-1/2 flex h-5 w-5 items-center justify-center rounded-full border-none bg-transparent text-text-tertiary hover:text-text-primary cursor-pointer"
              >
                <X size={12} />
              </button>
            )}
          </div>
        )}

        {/* Entry list */}
        {loading ? (
          <p className="py-6 text-center text-[12.5px] text-text-tertiary">{t('vault.loading')}</p>
        ) : filtered.length === 0 ? (
          <div className="py-7 text-center space-y-2">
            <KeyRound size={20} className="mx-auto text-text-tertiary/60" />
            <p className="text-[12.5px] text-text-secondary">
              {entries.length === 0 ? t('vault.emptyState') : t('vault.noSearchMatches')}
            </p>
            {entries.length === 0 && (
              <p className="text-[11.5px] text-text-tertiary max-w-[360px] mx-auto leading-relaxed">
                {t('vault.emptyHint')}
              </p>
            )}
          </div>
        ) : (
          <div className="divide-y divide-border">
            {filtered.map((entry) => {
              const revealed = revealedPasswords[entry.id]
              const isConfirmingDelete = confirmDeleteId === entry.id
              return (
                <div key={entry.id} className="py-2.5 first:pt-1 last:pb-1 flex flex-col gap-1.5">
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-1.5 min-w-0">
                      <span className="text-[13px] font-medium text-text-primary truncate">
                        {entry.label}
                      </span>
                      {entry.domain && (
                        <span className="shrink-0 rounded-[5px] bg-bg-secondary px-1.5 py-0.5 text-[10.5px] text-text-tertiary">
                          {entry.domain}
                        </span>
                      )}
                      {entry.aliases && (
                        <span className="hidden sm:inline truncate text-[11px] text-text-tertiary">
                          · {entry.aliases}
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-0.5 shrink-0">
                      <button
                        type="button"
                        onClick={() => void handleTogglePin(entry)}
                        title={entry.pinned ? t('vault.unpinEntry') : t('vault.pinEntry')}
                        aria-label={entry.pinned ? t('vault.unpinEntry') : t('vault.pinEntry')}
                        className={`flex h-6 w-6 items-center justify-center rounded-[6px] border-none bg-transparent cursor-pointer transition-colors ${
                          entry.pinned
                            ? 'text-text-primary'
                            : 'text-text-tertiary hover:bg-bg-secondary hover:text-text-primary'
                        }`}
                      >
                        <Pin size={12.5} className={entry.pinned ? 'fill-current' : ''} />
                      </button>
                      <button
                        type="button"
                        onClick={() => openEditForm(entry)}
                        title={t('vault.editEntryTitle')}
                        aria-label={`${t('vault.editEntryTitle')} ${entry.label}`}
                        className="flex h-6 w-6 items-center justify-center rounded-[6px] border-none bg-transparent text-text-tertiary hover:bg-bg-secondary hover:text-text-primary cursor-pointer transition-colors"
                      >
                        <Pencil size={12.5} />
                      </button>
                      {isConfirmingDelete ? (
                        <div className="flex items-center gap-1 ml-1">
                          <button
                            type="button"
                            onClick={() => void handleDelete(entry.id)}
                            className="h-6 rounded-[6px] border-none bg-error/15 px-2 text-[11px] font-medium text-error cursor-pointer hover:bg-error/25"
                          >
                            {t('vault.delete')}
                          </button>
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(null)}
                            className="h-6 rounded-[6px] border-none bg-bg-secondary px-1.5 text-[11px] text-text-secondary cursor-pointer"
                          >
                            {t('common.cancel')}
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          onClick={() => setConfirmDeleteId(entry.id)}
                          title={t('vault.delete')}
                          aria-label={`${t('vault.delete')} ${entry.label}`}
                          className="flex h-6 w-6 items-center justify-center rounded-[6px] border-none bg-transparent text-text-tertiary hover:bg-bg-secondary hover:text-error cursor-pointer transition-colors"
                        >
                          <Trash2 size={12.5} />
                        </button>
                      )}
                    </div>
                  </div>

                  {/* Account & Password chips */}
                  <div className="flex flex-wrap items-center gap-2 text-[12px]">
                    {entry.username && (
                      <div className="inline-flex items-center gap-1.5 rounded-[6px] bg-bg-secondary/75 px-2 py-0.5 max-w-full">
                        <span className="text-[11px] text-text-tertiary">
                          {t('vault.accountTag')}
                        </span>
                        <span className="font-mono text-text-primary truncate max-w-[220px]">
                          {entry.username}
                        </span>
                        <button
                          type="button"
                          onClick={() => handleCopy(`u-${entry.id}`, entry.username)}
                          aria-label={`${t('vault.copyUsername')} ${entry.label}`}
                          className="flex h-5 w-5 items-center justify-center rounded-[4px] border-none bg-transparent text-text-tertiary hover:text-text-primary cursor-pointer"
                        >
                          {copiedKey === `u-${entry.id}` ? (
                            <Check size={11.5} />
                          ) : (
                            <Copy size={11.5} />
                          )}
                        </button>
                      </div>
                    )}

                    {entry.has_password && (
                      <div className="inline-flex items-center gap-1.5 rounded-[6px] bg-bg-secondary/75 px-2 py-0.5 max-w-full">
                        <span className="text-[11px] text-text-tertiary">
                          {t('vault.passwordTag')}
                        </span>
                        <span className="font-mono text-text-primary truncate max-w-[180px]">
                          {revealed !== undefined ? revealed : '••••••••'}
                        </span>
                        <button
                          type="button"
                          disabled={revealingId === entry.id}
                          onClick={() => void handleToggleReveal(entry.id)}
                          aria-label={
                            revealed !== undefined
                              ? t('vault.hidePassword')
                              : t('vault.showPassword')
                          }
                          className="flex h-5 w-5 items-center justify-center rounded-[4px] border-none bg-transparent text-text-tertiary hover:text-text-primary cursor-pointer disabled:opacity-50"
                        >
                          {revealed !== undefined ? <EyeOff size={11.5} /> : <Eye size={11.5} />}
                        </button>
                        {revealed !== undefined && (
                          <button
                            type="button"
                            onClick={() => handleCopy(`p-${entry.id}`, revealed)}
                            aria-label={t('vault.copyPassword')}
                            className="flex h-5 w-5 items-center justify-center rounded-[4px] border-none bg-transparent text-text-tertiary hover:text-text-primary cursor-pointer"
                          >
                            {copiedKey === `p-${entry.id}` ? (
                              <Check size={11.5} />
                            ) : (
                              <Copy size={11.5} />
                            )}
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                </div>
              )
            })}
          </div>
        )}
      </SettingCard>

      {/* Local privacy note */}
      <div className="flex items-start gap-2 px-1 text-[11.5px] leading-relaxed text-text-tertiary">
        <ShieldCheck size={14} className="shrink-0 mt-0.5 text-text-tertiary/80" />
        <span>{t('vault.securityNote')}</span>
      </div>
    </div>
  )
}
