import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import { Search, Copy, Trash2, MoreHorizontal } from 'lucide-react'
import { useAppStore, type HistoryEntry } from '../../stores/appStore'
import {
  addCorrectionRule,
  clearHistory,
  deleteHistoryEntry,
  getCorrectionRules,
} from '../../lib/tauri'
import { toast } from '../toast-service'
import { FOCUS_SEARCH_EVENT } from '../MainLayout'
import { UnifiedTopBar } from '../Settings/shared/SettingPrimitives'
import { SelectMenu } from '../Settings/shared/SelectMenu'
import { AppContextMeta } from './AppContextMeta'
import { CreateCorrectionDialog } from './CreateCorrectionDialog'

type HistoryFilter = 'all' | 'polished' | 'issues'

export function History() {
  const history = useAppStore((s) => s.history)
  const setHistory = useAppStore((s) => s.setHistory)
  const setCorrectionRules = useAppStore((s) => s.setCorrectionRules)
  const { t } = useTranslation()
  const [search, setSearch] = useState('')
  const [filter, setFilter] = useState<HistoryFilter>('all')
  const [appFilter, setAppFilter] = useState<string>('all')
  const [scrolled, setScrolled] = useState(false)
  const [copiedId, setCopiedId] = useState<number | null>(null)
  const [menuEntryId, setMenuEntryId] = useState<number | null>(null)
  const [correctionEntry, setCorrectionEntry] = useState<HistoryEntry | null>(null)
  const [confirmingClear, setConfirmingClear] = useState(false)
  const menuTriggerEntryId = useRef<number | null>(null)
  const searchInputRef = useRef<HTMLInputElement>(null)

  useEffect(() => {
    const onFocusSearch = () => {
      searchInputRef.current?.focus()
      searchInputRef.current?.select()
    }
    window.addEventListener(FOCUS_SEARCH_EVENT, onFocusSearch)
    return () => window.removeEventListener(FOCUS_SEARCH_EVENT, onFocusSearch)
  }, [])

  const closeEntryMenu = useCallback(() => {
    setMenuEntryId(null)
    const entryId = menuTriggerEntryId.current
    window.setTimeout(() => {
      if (entryId === null) return
      document.querySelector<HTMLButtonElement>(`[data-history-menu-trigger="${entryId}"]`)?.focus()
    }, 0)
  }, [])

  useEffect(() => {
    if (menuEntryId === null) return
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return
      event.preventDefault()
      closeEntryMenu()
    }
    window.addEventListener('keydown', onKeyDown)
    return () => window.removeEventListener('keydown', onKeyDown)
  }, [closeEntryMenu, menuEntryId])

  const filterCounts = useMemo(() => {
    let polished = 0
    let issues = 0
    for (const entry of history) {
      if (entry.raw_text.trim() !== '' && entry.raw_text !== entry.polished_text) {
        polished += 1
      }
      if (entry.output_status) {
        issues += 1
      }
    }
    return { all: history.length, polished, issues }
  }, [history])

  const distinctApps = useMemo(() => {
    const counts = new Map<string, number>()
    for (const entry of history) {
      const label = entry.context_label.trim()
      if (!label) continue
      counts.set(label, (counts.get(label) ?? 0) + 1)
    }
    return Array.from(counts.entries())
      .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
      .map(([label, count]) => ({ label, count }))
  }, [history])

  const effectiveAppFilter = useMemo(
    () =>
      appFilter === 'all' || distinctApps.some((item) => item.label === appFilter)
        ? appFilter
        : 'all',
    [appFilter, distinctApps],
  )

  const filtered = useMemo(() => {
    const byFilter = history.filter((entry) => {
      if (effectiveAppFilter !== 'all' && entry.context_label !== effectiveAppFilter) {
        return false
      }
      if (filter === 'polished') {
        return entry.raw_text.trim() !== '' && entry.raw_text !== entry.polished_text
      }
      if (filter === 'issues') {
        return Boolean(entry.output_status)
      }
      return true
    })
    if (!search) return byFilter
    const q = search.toLocaleLowerCase()
    return byFilter.filter(
      (h) =>
        h.polished_text.toLocaleLowerCase().includes(q) ||
        h.raw_text.toLocaleLowerCase().includes(q) ||
        h.context_label.toLocaleLowerCase().includes(q),
    )
  }, [effectiveAppFilter, filter, history, search])

  const handleDeleteEntry = async (id: number) => {
    const previous = useAppStore.getState().history
    setHistory(previous.filter((item) => item.id !== id))
    setMenuEntryId(null)
    try {
      await deleteHistoryEntry(id)
    } catch (error) {
      console.error('Failed to delete history entry:', error)
      setHistory(previous)
      toast.error(t('history.failedToDeleteEntry'))
    }
  }

  const handleCopy = (id: number, text: string) => {
    navigator.clipboard
      .writeText(text)
      .then(() => {
        setCopiedId(id)
        setTimeout(() => setCopiedId(null), 1500)
      })
      .catch(() => {
        toast.error(t('history.failedToCopy'))
      })
  }

  const handleClear = async () => {
    try {
      await clearHistory()
      setHistory([])
      setConfirmingClear(false)
    } catch (e) {
      console.error('Failed to clear history:', e)
      toast.error(t('history.failedToClear'))
    }
  }

  const handleCreateCorrection = async (pattern: string, replacement: string) => {
    try {
      await addCorrectionRule(pattern, replacement)
      setCorrectionRules(await getCorrectionRules())
      setCorrectionEntry(null)
      toast.success(t('history.correctionCreated'))
    } catch (error) {
      console.error('Failed to create correction from history:', error)
      toast.error(t('history.failedToCreateCorrection'))
      throw error
    }
  }

  const outputStatusLabel = (status: string | null) => {
    switch (status) {
      case 'partial':
        return t('history.outputStatus.partial')
      case 'fallback':
        return t('history.outputStatus.fallback')
      case 'clipboard_fallback':
        return t('history.outputStatus.clipboardFallback')
      default:
        return null
    }
  }

  const grouped = useMemo(() => {
    const map = new Map<string, typeof filtered>()
    for (const entry of filtered) {
      const date = entry.created_at.split('T')[0] || entry.created_at.split(' ')[0]
      const today = new Date().toISOString().split('T')[0]
      const yesterday = new Date(Date.now() - 86400000).toISOString().split('T')[0]
      const label =
        date === today ? t('history.today') : date === yesterday ? t('history.yesterday') : date
      if (!map.has(label)) map.set(label, [])
      map.get(label)!.push(entry)
    }
    return map
  }, [filtered, t])

  return (
    <div className="h-full min-h-0 flex flex-col text-text-primary">
      <UnifiedTopBar
        title={t('history.title')}
        scrolled={scrolled}
        right={
          <>
            <label className="flex items-center gap-1.5 h-[28px] w-[196px] px-2.5 rounded-[7px] bg-bg-secondary text-text-tertiary focus-within:bg-bg-primary focus-within:ring-1 focus-within:ring-[var(--color-border-strong)] focus-within:text-text-primary transition-all">
              <Search size={13} className="shrink-0" />
              <input
                ref={searchInputRef}
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder={t('history.searchPlaceholder')}
                className="w-full min-w-0 border-none bg-transparent text-[12px] text-text-primary placeholder:text-text-tertiary outline-none"
              />
            </label>
            {history.length > 0 && (
              <button
                type="button"
                onClick={() => setConfirmingClear(true)}
                className="inline-flex h-[28px] items-center gap-1.5 rounded-[7px] border-none bg-bg-secondary px-2.5 text-[12px] text-text-secondary cursor-pointer transition-colors hover:bg-bg-tertiary hover:text-error"
              >
                <Trash2 size={12.5} />
                {t('history.clearAll')}
              </button>
            )}
          </>
        }
      />

      <div
        onScroll={(e) => setScrolled(e.currentTarget.scrollTop > 4)}
        className="flex-1 min-h-0 overflow-y-auto"
      >
        <div className="max-w-[580px] mx-auto px-6 pt-4 pb-6 space-y-3">
          {history.length > 0 && (
            <div className="flex items-center justify-between gap-2">
              <div
                role="tablist"
                aria-label={t('history.filterLabel')}
                className="flex items-center gap-1.5"
              >
                {(
                  [
                    { id: 'all', label: t('history.filterAll'), count: filterCounts.all },
                    {
                      id: 'polished',
                      label: t('history.filterPolished'),
                      count: filterCounts.polished,
                    },
                    { id: 'issues', label: t('history.filterIssues'), count: filterCounts.issues },
                  ] as const
                ).map((tab) => {
                  const active = filter === tab.id
                  return (
                    <button
                      key={tab.id}
                      type="button"
                      role="tab"
                      aria-selected={active}
                      onClick={() => setFilter(tab.id)}
                      className={`inline-flex items-center gap-1.5 h-[26px] rounded-[7px] border-none px-2.5 text-[12px] cursor-pointer transition-colors ${
                        active
                          ? 'bg-[var(--color-sidebar-active)] text-text-primary font-medium'
                          : 'bg-transparent text-text-secondary hover:bg-[var(--color-row-hover)] hover:text-text-primary'
                      }`}
                    >
                      <span>{tab.label}</span>
                      <span className="text-[11px] text-text-tertiary tabular-nums">
                        {tab.count}
                      </span>
                    </button>
                  )
                })}
              </div>
              {distinctApps.length > 1 && (
                <SelectMenu
                  ariaLabel={t('history.filterByApp')}
                  value={effectiveAppFilter}
                  onChange={setAppFilter}
                  align="right"
                  options={[
                    { value: 'all', label: t('history.allApps') },
                    ...distinctApps.map((app) => ({
                      value: app.label,
                      label: `${app.label} (${app.count})`,
                    })),
                  ]}
                />
              )}
            </div>
          )}
          {confirmingClear && history.length > 0 && (
            <div className="rounded-[10px] bg-error/10 px-3.5 py-2.5">
              <p className="text-[12.5px] leading-relaxed text-text-primary">
                {t('history.clearConfirm')}
              </p>
              <div className="mt-2 flex justify-end gap-2">
                <button
                  type="button"
                  onClick={() => setConfirmingClear(false)}
                  className="rounded-[7px] border-none bg-bg-secondary px-2.5 py-1 text-[11.5px] text-text-secondary cursor-pointer hover:bg-bg-tertiary hover:text-text-primary"
                >
                  {t('common.cancel')}
                </button>
                <button
                  type="button"
                  onClick={() => void handleClear()}
                  className="rounded-[7px] border-none bg-error/15 px-2.5 py-1 text-[11.5px] font-medium text-error cursor-pointer hover:bg-error/25"
                >
                  {t('history.confirmClear')}
                </button>
              </div>
            </div>
          )}

          {/* Borderless chronological stream grouped by day */}
          {filtered.length === 0 ? (
            <div className="py-16 px-4 text-center">
              <p className="text-text-tertiary text-[12.5px]">
                {search || filter !== 'all' || effectiveAppFilter !== 'all' ? (
                  t('history.noResults')
                ) : (
                  <>
                    {t('history.noHistory')}
                    <br />
                    <span className="text-[12px]">{t('history.noHistoryHint')}</span>
                  </>
                )}
              </p>
            </div>
          ) : (
            <div className="space-y-4">
              {Array.from(grouped.entries()).map(([label, entries]) => (
                <section key={label}>
                  <h3 className="text-[11px] font-medium text-text-tertiary mb-1">{label}</h3>
                  <div className="divide-y divide-border">
                    {entries.map((entry) => (
                      <div
                        key={entry.id}
                        className="group flex items-start gap-3 py-2.5 px-2.5 -mx-2.5 rounded-[9px] hover:bg-[var(--color-row-hover)] transition-colors"
                      >
                        <div className="flex-1 min-w-0">
                          <p className="whitespace-pre-wrap break-words text-[13px] text-text-primary leading-relaxed select-text">
                            {entry.polished_text}
                          </p>
                          <AppContextMeta
                            iconKey={entry.context_icon_key}
                            family={entry.context_family}
                            label={entry.context_label}
                            time={entry.created_at.split('T')[1]?.slice(0, 5) || ''}
                            providerKind={entry.provider_kind}
                            browserAccessStatus={entry.browser_access_status}
                          />
                          {entry.raw_text.trim() !== '' &&
                            entry.raw_text !== entry.polished_text && (
                              <details className="mt-1.5 text-[12px]">
                                <summary className="w-fit cursor-pointer text-text-tertiary hover:text-text-primary transition-colors">
                                  {t('history.viewOriginal')}
                                </summary>
                                <div className="mt-1.5 rounded-[7px] bg-bg-secondary px-2.5 py-2">
                                  <p className="whitespace-pre-wrap break-words leading-relaxed text-text-secondary select-text">
                                    {entry.raw_text}
                                  </p>
                                  <button
                                    type="button"
                                    onClick={() => handleCopy(entry.id, entry.raw_text)}
                                    className="mt-1.5 inline-flex items-center gap-1 bg-transparent border-none p-0 text-[11.5px] text-text-secondary cursor-pointer hover:text-text-primary"
                                  >
                                    <Copy size={11.5} aria-hidden="true" />
                                    {t('history.copyOriginal')}
                                  </button>
                                </div>
                              </details>
                            )}
                          {entry.output_status && outputStatusLabel(entry.output_status) && (
                            <p className="text-[11px] text-warning mt-1 leading-snug break-words">
                              {outputStatusLabel(entry.output_status)}
                              {entry.output_error ? ` · ${entry.output_error}` : ''}
                            </p>
                          )}
                        </div>

                        <div className="flex flex-shrink-0 items-center gap-0.5">
                          <button
                            type="button"
                            onClick={() => handleCopy(entry.id, entry.polished_text)}
                            className="opacity-0 group-hover:opacity-100 focus:opacity-100 p-1.5 rounded-[6px] hover:bg-bg-tertiary transition-opacity bg-transparent border-none cursor-pointer text-text-tertiary hover:text-text-primary flex-shrink-0"
                            aria-label={`Copy text: ${entry.polished_text.slice(0, 30)}`}
                          >
                            <Copy size={13} />
                          </button>
                          <div className="relative">
                            <button
                              type="button"
                              onClick={() => {
                                menuTriggerEntryId.current = entry.id
                                setMenuEntryId((current) =>
                                  current === entry.id ? null : entry.id,
                                )
                              }}
                              data-history-menu-trigger={entry.id}
                              aria-label={t('history.moreActions')}
                              aria-haspopup="menu"
                              aria-expanded={menuEntryId === entry.id}
                              className="opacity-0 group-hover:opacity-100 focus:opacity-100 aria-expanded:opacity-100 p-1.5 rounded-[6px] hover:bg-bg-tertiary transition-opacity bg-transparent border-none cursor-pointer text-text-tertiary hover:text-text-primary flex-shrink-0"
                            >
                              <MoreHorizontal size={13} />
                            </button>
                            {menuEntryId === entry.id && (
                              <>
                                <div className="fixed inset-0 z-30" onClick={closeEntryMenu} />
                                <div
                                  role="menu"
                                  className="absolute right-0 top-7 z-40 min-w-40 rounded-[10px] bg-[var(--color-popover)] p-1 backdrop-blur-xl shadow-[var(--shadow-popover)]"
                                >
                                  <button
                                    type="button"
                                    role="menuitem"
                                    onClick={() => {
                                      setMenuEntryId(null)
                                      setCorrectionEntry(entry)
                                    }}
                                    className="h-7 w-full rounded-[6px] bg-transparent border-none px-2.5 text-left text-[12px] text-text-primary cursor-pointer hover:bg-bg-secondary"
                                  >
                                    {t('history.createCorrection')}
                                  </button>
                                  <button
                                    type="button"
                                    role="menuitem"
                                    onClick={() => void handleDeleteEntry(entry.id)}
                                    className="h-7 w-full rounded-[6px] bg-transparent border-none px-2.5 text-left text-[12px] text-error cursor-pointer hover:bg-error/10"
                                  >
                                    {t('history.deleteEntry')}
                                  </button>
                                </div>
                              </>
                            )}
                          </div>
                        </div>

                        {copiedId === entry.id && (
                          <span className="text-[11px] font-medium text-success flex-shrink-0 self-center">
                            {t('history.copied')}
                          </span>
                        )}
                      </div>
                    ))}
                  </div>
                </section>
              ))}
            </div>
          )}
        </div>
      </div>

      {correctionEntry && (
        <CreateCorrectionDialog
          entry={correctionEntry}
          onCancel={() => {
            setCorrectionEntry(null)
            const entryId = menuTriggerEntryId.current
            window.setTimeout(() => {
              if (entryId === null) return
              document
                .querySelector<HTMLButtonElement>(`[data-history-menu-trigger="${entryId}"]`)
                ?.focus()
            }, 0)
          }}
          onSave={handleCreateCorrection}
        />
      )}
    </div>
  )
}
