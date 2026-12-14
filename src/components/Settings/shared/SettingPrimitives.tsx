import React from 'react'

/**
 * Flush 44px macOS top bar aligned horizontally with the sidebar traffic-light row.
 * Empty space drags the window via `data-tauri-drag-region`; buttons/inputs remain interactive.
 */
export function UnifiedTopBar({
  title,
  meta,
  right,
  scrolled = false,
}: {
  title: string
  meta?: React.ReactNode
  right?: React.ReactNode
  scrolled?: boolean
}) {
  return (
    <header
      data-tauri-drag-region
      data-scrolled={scrolled ? 'true' : 'false'}
      className={`h-[44px] shrink-0 border-b px-6 flex items-center justify-between gap-3 bg-[var(--color-bg-canvas)] transition-colors duration-150 ${
        scrolled ? 'border-border' : 'border-transparent'
      }`}
    >
      <div className="flex items-center gap-2 min-w-0 pointer-events-none">
        <h2 className="text-[13.5px] font-semibold tracking-tight text-text-primary truncate">
          {title}
        </h2>
        {meta && (
          <span className="inline-flex items-center gap-1.5 text-[11.5px] text-text-tertiary shrink-0">
            {meta}
          </span>
        )}
      </div>
      {right && <div className="flex items-center gap-2 shrink-0">{right}</div>}
    </header>
  )
}

export function PageHeader({
  title,
  description,
  right,
}: {
  title: string
  description?: string
  right?: React.ReactNode
}) {
  return (
    <div className="flex items-start justify-between gap-4 mb-4">
      <div className="min-w-0">
        <h2 className="text-[16px] font-semibold tracking-tight text-text-primary leading-snug">
          {title}
        </h2>
        {description && (
          <p className="text-[12px] text-text-tertiary mt-0.5 leading-relaxed">{description}</p>
        )}
      </div>
      {right && <div className="shrink-0 pt-0.5">{right}</div>}
    </div>
  )
}

/**
 * ChatGPT macOS hairline-divided borderless section.
 * Eliminates thick outer card boxes in favor of crisp vertical rhythm and whisper-thin dividers.
 */
export function SettingCard({
  title,
  description,
  action,
  children,
  surface = 'flat',
  className = '',
}: {
  title?: string
  description?: string
  action?: React.ReactNode
  children: React.ReactNode
  surface?: 'flat' | 'tonal'
  className?: string
}) {
  return (
    <section className={`pt-4 first:pt-0 border-t border-border first:border-t-0 ${className}`}>
      {(title || action) && (
        <div className="flex items-center justify-between gap-3 mb-1.5">
          <div className="min-w-0">
            {title && (
              <h3 className="text-[11px] font-medium text-text-tertiary tracking-[0.01em]">
                {title}
              </h3>
            )}
            {description && (
              <p className="text-[11.5px] text-text-tertiary mt-0.5">{description}</p>
            )}
          </div>
          {action}
        </div>
      )}
      {surface === 'tonal' ? (
        <div className="rounded-[10px] bg-bg-secondary overflow-hidden">{children}</div>
      ) : (
        <div className="space-y-0.5">{children}</div>
      )}
    </section>
  )
}

export function SettingRow({
  title,
  description,
  children,
  alignTop = false,
  interactive = false,
  onClick,
  className = '',
}: {
  title: React.ReactNode
  description?: React.ReactNode
  children?: React.ReactNode
  alignTop?: boolean
  interactive?: boolean
  onClick?: () => void
  className?: string
}) {
  const isClickable = Boolean(onClick) || interactive
  return (
    <div
      onClick={onClick}
      className={`flex ${alignTop ? 'items-start' : 'items-center'} justify-between gap-4 py-2 px-2.5 -mx-2.5 rounded-[8px] transition-colors ${
        isClickable ? 'cursor-pointer hover:bg-[var(--color-row-hover)]' : ''
      } ${className}`}
    >
      <div className="min-w-0 flex-1">
        <div className="text-[13px] font-[480] text-text-primary leading-snug">{title}</div>
        {description && (
          <div className="text-[11.5px] text-text-tertiary mt-0.5 leading-relaxed">
            {description}
          </div>
        )}
      </div>
      {children && <div className="shrink-0 flex items-center gap-2">{children}</div>}
    </div>
  )
}

/** Flat matte keycap pill — no heavy border or 3D toy bottom lip. */
export function Kbd({
  children,
  className = '',
}: {
  children: React.ReactNode
  className?: string
}) {
  return (
    <kbd
      className={`inline-flex items-center justify-center h-[23px] rounded-[6px] bg-bg-secondary px-2 font-mono text-[11.5px] font-medium text-text-primary ${className}`}
    >
      {children}
    </kbd>
  )
}

export function StatusDot({ tone }: { tone: 'ok' | 'warning' | 'muted' }) {
  const toneClass =
    tone === 'ok' ? 'bg-success' : tone === 'warning' ? 'bg-warning' : 'bg-text-tertiary/40'
  return (
    <span aria-hidden="true" className={`inline-block h-[5px] w-[5px] rounded-full ${toneClass}`} />
  )
}
