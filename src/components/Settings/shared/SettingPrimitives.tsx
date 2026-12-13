import React from 'react'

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
    <div className="flex items-start justify-between gap-4 mb-5">
      <div className="min-w-0">
        <h2 className="text-[18px] font-semibold tracking-tight text-text-primary leading-snug">
          {title}
        </h2>
        {description && (
          <p className="text-[12px] text-text-secondary mt-1 leading-relaxed">{description}</p>
        )}
      </div>
      {right && <div className="shrink-0 pt-0.5">{right}</div>}
    </div>
  )
}

export function SettingCard({
  title,
  description,
  action,
  children,
  className = '',
}: {
  title?: string
  description?: string
  action?: React.ReactNode
  children: React.ReactNode
  className?: string
}) {
  return (
    <section className={`space-y-2 ${className}`}>
      {(title || action) && (
        <div className="flex items-center justify-between gap-3 px-0.5">
          <div>
            {title && (
              <h3 className="text-[11px] font-semibold text-text-tertiary uppercase tracking-wider">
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
      <div className="rounded-[12px] border border-border bg-bg-primary shadow-[0_1px_2px_rgba(0,0,0,0.03)] divide-y divide-border overflow-hidden">
        {children}
      </div>
    </section>
  )
}

export function SettingRow({
  title,
  description,
  children,
  alignTop = false,
  className = '',
}: {
  title: React.ReactNode
  description?: React.ReactNode
  children?: React.ReactNode
  alignTop?: boolean
  className?: string
}) {
  return (
    <div
      className={`flex ${alignTop ? 'items-start' : 'items-center'} justify-between gap-4 px-4 py-3 ${className}`}
    >
      <div className="min-w-0 flex-1">
        <div className="text-[13px] font-medium text-text-primary leading-snug">{title}</div>
        {description && (
          <div className="text-[11.5px] text-text-tertiary mt-0.5 leading-relaxed">
            {description}
          </div>
        )}
      </div>
      {children && <div className="shrink-0">{children}</div>}
    </div>
  )
}

export function Kbd({
  children,
  className = '',
}: {
  children: React.ReactNode
  className?: string
}) {
  return (
    <kbd
      className={`inline-flex items-center justify-center rounded-[6px] border border-[var(--color-border-strong)] bg-bg-secondary px-2 py-0.5 font-mono text-[11.5px] font-semibold text-text-primary shadow-[0_1px_0_var(--color-border-strong)] ${className}`}
    >
      {children}
    </kbd>
  )
}

export function StatusDot({ tone }: { tone: 'ok' | 'warning' | 'muted' }) {
  const toneClass =
    tone === 'ok' ? 'bg-success' : tone === 'warning' ? 'bg-warning' : 'bg-text-tertiary/40'
  return (
    <span aria-hidden="true" className={`inline-block h-1.5 w-1.5 rounded-full ${toneClass}`} />
  )
}
