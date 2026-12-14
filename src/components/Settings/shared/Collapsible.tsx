import React from 'react'

export function Collapsible({
  open,
  children,
  className = '',
}: {
  open: boolean
  children: React.ReactNode
  className?: string
}) {
  if (!open) return null
  return (
    <div className={`collapsible-open ${className}`}>
      <div className="min-h-0 overflow-hidden">{children}</div>
    </div>
  )
}
