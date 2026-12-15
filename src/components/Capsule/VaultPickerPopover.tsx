import { useRef, useState } from 'react'
import { motion, useReducedMotion } from 'framer-motion'
import { useTranslation } from 'react-i18next'
import { KeyRound, User, X, CornerDownLeft, Settings2, Lock } from 'lucide-react'
import type { PopoverHorizontal } from '../../hooks/useCapsuleResize'
import { useCapsulePointerHover } from '../../hooks/useCapsulePointerHover'
import { useAppStore, type VaultMatchReason } from '../../stores/appStore'
import { dismissVaultPicker, fillVaultEntry, vaultTypeRawText } from '../../lib/tauri'

interface Props {
  align?: PopoverHorizontal
}

function matchReasonBadgeKey(reason: VaultMatchReason | null): string | null {
  switch (reason) {
    case 'query':
      return 'vault.picker.matchQuery'
    case 'recent_account':
      return 'vault.picker.matchRecentAccount'
    case 'current_app':
      return 'vault.picker.matchCurrentApp'
    default:
      return null
  }
}

function errorKeyForFillFailure(error: unknown): string {
  const msg = error instanceof Error ? error.message : String(error)
  if (msg.includes('vault_auth_cancelled')) return 'vault.picker.authCancelled'
  if (msg.includes('vault_auth_unavailable')) return 'vault.picker.authUnavailable'
  if (msg.includes('vault_target_lost')) return 'vault.picker.targetLost'
  return 'vault.picker.fillFailed'
}

export function VaultPickerPopover({ align = 'right' }: Props) {
  const { t } = useTranslation()
  const reduceMotion = useReducedMotion()
  const vaultPicker = useAppStore((s) => s.vaultPicker)
  const setVaultPicker = useAppStore((s) => s.setVaultPicker)
  const [busyId, setBusyId] = useState<number | 'raw' | null>(null)
  const [errorMessage, setErrorMessage] = useState<string | null>(null)
  const containerRef = useRef<HTMLDivElement | null>(null)

  const { hoveredId, pressedId, getItemHandlers, recheckHover } = useCapsulePointerHover({
    active: vaultPicker !== null,
    containerRef,
    resetKey: vaultPicker?.session_id,
  })

  if (!vaultPicker) return null

  const isPassword = vaultPicker.kind === 'password'

  const stopPointer = (e: React.PointerEvent) => {
    e.stopPropagation()
  }

  const handleClose = async () => {
    setVaultPicker(null)
    await dismissVaultPicker(vaultPicker.session_id).catch(() => {})
  }

  const openVaultSettings = async () => {
    await handleClose()
    try {
      const { WebviewWindow } = await import('@tauri-apps/api/webviewWindow')
      const { emitTo } = await import('@tauri-apps/api/event')
      const mainWin = await WebviewWindow.getByLabel('main')
      if (mainWin) {
        await mainWin.show()
        await mainWin.setFocus()
        await emitTo('main', 'navigate', '#/settings?pane=vault')
      }
    } catch {
      /* ignore – main window may not exist in tests */
    }
  }

  const handleSelect = async (entryId: number) => {
    if (busyId !== null) return
    setBusyId(entryId)
    setErrorMessage(null)
    try {
      await fillVaultEntry(vaultPicker.session_id, entryId, vaultPicker.kind)
      setVaultPicker(null)
    } catch (error) {
      setErrorMessage(t(errorKeyForFillFailure(error)))
    } finally {
      setBusyId(null)
    }
  }

  const handleTypeRaw = async () => {
    if (busyId !== null) return
    setBusyId('raw')
    setErrorMessage(null)
    try {
      await vaultTypeRawText(vaultPicker.session_id)
      setVaultPicker(null)
    } catch {
      setErrorMessage(t('vault.picker.fillFailed'))
    } finally {
      setBusyId(null)
    }
  }

  const closeHovered = hoveredId === 'close'
  const closePressed = pressedId === 'close'
  const rawHovered = hoveredId === 'raw'
  const rawPressed = pressedId === 'raw'
  const manageHovered = hoveredId === 'manage'
  const managePressed = pressedId === 'manage'

  return (
    <motion.div
      ref={containerRef}
      role="dialog"
      aria-label={isPassword ? t('vault.picker.passwordTitle') : t('vault.picker.accountTitle')}
      data-align={align}
      onPointerDown={stopPointer}
      onPointerUp={stopPointer}
      onAnimationComplete={recheckHover}
      initial={reduceMotion ? false : { opacity: 0, y: 8, scale: 0.97 }}
      animate={{ opacity: 1, y: 0, scale: 1 }}
      transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
      style={{ transformOrigin: align === 'left' ? 'bottom right' : 'bottom left' }}
      className="relative z-50 w-[320px] max-h-full flex flex-col overflow-hidden pointer-events-auto capsule-popover"
    >
      {/* Header */}
      <div className="flex items-center justify-between gap-2 px-3 py-2.5 border-b border-border shrink-0">
        <div className="flex items-center gap-1.5 min-w-0">
          {isPassword ? (
            <KeyRound size={13} className="text-text-secondary shrink-0" />
          ) : (
            <User size={13} className="text-text-secondary shrink-0" />
          )}
          <span className="text-[12px] font-medium text-text-primary truncate">
            {isPassword ? t('vault.picker.passwordTitle') : t('vault.picker.accountTitle')}
          </span>
          {vaultPicker.query && (
            <span className="px-1.5 py-0.5 rounded-[5px] bg-bg-secondary text-[10.5px] text-text-secondary truncate max-w-[96px]">
              {vaultPicker.query}
            </span>
          )}
        </div>
        <button
          type="button"
          {...getItemHandlers('close')}
          data-hovered={closeHovered ? 'true' : undefined}
          data-pressed={closePressed ? 'true' : undefined}
          onClick={() => void handleClose()}
          aria-label={t('common.close')}
          className={`flex h-5 w-5 items-center justify-center rounded-[5px] border-none cursor-pointer transition-colors shrink-0 ${
            closePressed
              ? 'bg-[var(--color-popover-item-active)] text-text-primary'
              : closeHovered
                ? 'bg-[var(--color-popover-item-hover)] text-text-primary'
                : 'bg-transparent text-text-tertiary hover:bg-[var(--color-popover-item-hover)] hover:text-text-primary active:bg-[var(--color-popover-item-active)]'
          }`}
        >
          <X size={12.5} />
        </button>
      </div>

      {/* Inline error feedback */}
      {errorMessage && (
        <div className="px-3 py-1.5 bg-error/10 text-error text-[11px] leading-snug shrink-0">
          {errorMessage}
        </div>
      )}

      {/* Entry list or empty state */}
      {vaultPicker.items.length === 0 ? (
        <div className="px-4 py-5 text-center space-y-2.5">
          <p className="text-[12px] text-text-secondary">
            {isPassword ? t('vault.picker.emptyPasswords') : t('vault.picker.emptyAccounts')}
          </p>
          <button
            type="button"
            {...getItemHandlers('empty-add')}
            data-hovered={hoveredId === 'empty-add' ? 'true' : undefined}
            data-pressed={pressedId === 'empty-add' ? 'true' : undefined}
            onClick={() => void openVaultSettings()}
            className={`inline-flex items-center justify-center gap-1.5 h-7 px-3 rounded-[7px] border-none text-on-accent text-[11.5px] font-medium cursor-pointer transition-[background-color,transform] duration-100 ${
              pressedId === 'empty-add'
                ? 'bg-accent-hover scale-[0.985]'
                : hoveredId === 'empty-add'
                  ? 'bg-accent-hover'
                  : 'bg-accent hover:bg-accent-hover active:scale-[0.985]'
            }`}
          >
            {t('vault.picker.openVaultToAdd')}
          </button>
        </div>
      ) : (
        <div onScroll={recheckHover} className="flex-1 min-h-0 overflow-y-auto p-1.5 space-y-0.5">
          {vaultPicker.items.map((item) => {
            const hoverKey = `item:${item.id}`
            const badgeKey = matchReasonBadgeKey(item.match_reason)
            const isFilling = busyId === item.id
            const isHovered = hoveredId === hoverKey
            const isPressed = pressedId === hoverKey
            return (
              <button
                key={item.id}
                type="button"
                disabled={busyId !== null}
                {...getItemHandlers(hoverKey)}
                data-hovered={isHovered ? 'true' : undefined}
                data-pressed={isPressed ? 'true' : undefined}
                onClick={() => void handleSelect(item.id)}
                className={`group w-full flex items-center justify-between gap-2 px-2.5 py-2 rounded-[8px] border-none disabled:opacity-60 cursor-pointer text-left transition-[background-color,transform] duration-100 ${
                  isPressed
                    ? 'bg-[var(--color-popover-item-active)] scale-[0.985]'
                    : isHovered
                      ? 'bg-[var(--color-popover-item-hover)]'
                      : 'bg-transparent hover:bg-[var(--color-popover-item-hover)] active:bg-[var(--color-popover-item-active)] active:scale-[0.985]'
                }`}
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 min-w-0">
                    <span className="text-[12.5px] leading-[18px] font-medium text-text-primary truncate">
                      {item.label}
                    </span>
                    {badgeKey && (
                      <span className="shrink-0 px-1.5 py-[1px] rounded-[4px] bg-bg-secondary text-[10px] font-medium text-text-secondary">
                        {t(badgeKey)}
                      </span>
                    )}
                  </div>
                  <div
                    className={`text-[11px] leading-[16px] truncate mt-0.5 font-mono transition-colors ${
                      isHovered || isPressed ? 'text-text-secondary' : 'text-text-tertiary'
                    }`}
                  >
                    {isPassword
                      ? item.username
                        ? `${item.username} · ••••••••`
                        : '••••••••'
                      : item.username}
                  </div>
                </div>
                <div className="shrink-0 flex items-center gap-1 text-text-tertiary">
                  {isPassword && (
                    <Lock
                      size={11}
                      className={isHovered || isPressed ? 'opacity-90' : 'opacity-60'}
                    />
                  )}
                  {isFilling ? (
                    <span className="text-[10.5px] text-text-secondary">
                      {t('vault.picker.filling')}
                    </span>
                  ) : (
                    <CornerDownLeft
                      size={12}
                      className={`transition-opacity ${
                        isHovered || isPressed
                          ? 'opacity-90 text-text-primary'
                          : 'opacity-0 group-hover:opacity-90'
                      }`}
                    />
                  )}
                </div>
              </button>
            )
          })}
        </div>
      )}

      {/* Footer: escape hatch + manage */}
      <div className="flex items-center justify-between gap-2 px-2.5 py-2 border-t border-border bg-bg-secondary/40 shrink-0">
        <button
          type="button"
          disabled={busyId !== null}
          {...getItemHandlers('raw')}
          data-hovered={rawHovered ? 'true' : undefined}
          data-pressed={rawPressed ? 'true' : undefined}
          onClick={() => void handleTypeRaw()}
          className={`min-w-0 truncate rounded-[5px] border-none px-1.5 py-0.5 text-[11px] cursor-pointer transition-colors disabled:opacity-50 ${
            rawPressed
              ? 'bg-[var(--color-popover-item-active)] text-text-primary'
              : rawHovered
                ? 'bg-[var(--color-popover-item-hover)] text-text-primary'
                : 'bg-transparent text-text-tertiary hover:bg-[var(--color-popover-item-hover)] hover:text-text-primary active:bg-[var(--color-popover-item-active)]'
          }`}
          title={t('vault.picker.typeOriginal', { text: vaultPicker.raw_text })}
        >
          {t('vault.picker.typeOriginal', { text: vaultPicker.raw_text })}
        </button>
        <button
          type="button"
          {...getItemHandlers('manage')}
          data-hovered={manageHovered ? 'true' : undefined}
          data-pressed={managePressed ? 'true' : undefined}
          onClick={() => void openVaultSettings()}
          className={`shrink-0 inline-flex items-center gap-1 rounded-[5px] border-none px-1.5 py-0.5 text-[11px] cursor-pointer transition-colors ${
            managePressed
              ? 'bg-[var(--color-popover-item-active)] text-text-primary'
              : manageHovered
                ? 'bg-[var(--color-popover-item-hover)] text-text-primary'
                : 'bg-transparent text-text-tertiary hover:bg-[var(--color-popover-item-hover)] hover:text-text-primary active:bg-[var(--color-popover-item-active)]'
          }`}
        >
          <Settings2 size={11} />
          {t('vault.picker.manage')}
        </button>
      </div>
    </motion.div>
  )
}
