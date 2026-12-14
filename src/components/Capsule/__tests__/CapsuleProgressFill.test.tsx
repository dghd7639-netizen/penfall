import React from 'react'
import { cleanup, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { CapsuleProgressFill } from '../CapsuleProgressFill'

let mockReducedMotion = false

vi.mock('framer-motion', () => {
  const components = new Map<string, React.FC<Record<string, unknown>>>()
  return {
    motion: new Proxy(
      {},
      {
        get: (_target, tag: string) => {
          if (!components.has(tag)) {
            components.set(tag, ({ children, animate, initial, transition, ...rest }) =>
              React.createElement(
                tag,
                {
                  ...rest,
                  'data-animate': animate ? JSON.stringify(animate) : undefined,
                  'data-initial': initial ? JSON.stringify(initial) : undefined,
                  'data-transition': transition ? JSON.stringify(transition) : undefined,
                },
                children as React.ReactNode,
              ),
            )
          }
          return components.get(tag)
        },
      },
    ),
    useReducedMotion: () => mockReducedMotion,
  }
})

afterEach(() => {
  cleanup()
  mockReducedMotion = false
})

describe('CapsuleProgressFill', () => {
  it('advances stage width monotonically from transcribing through polishing to outputting', () => {
    const { rerender } = render(<CapsuleProgressFill stage="transcribing" />)
    const root = screen.getByTestId('capsule-progress')
    const bar = screen.getByTestId('capsule-progress-bar')

    expect(root).toHaveAttribute('data-stage', 'transcribing')
    expect(JSON.parse(bar.getAttribute('data-animate') || '{}')).toEqual({ width: '54%' })
    expect(screen.getByTestId('capsule-progress-sheen')).toBeInTheDocument()

    rerender(<CapsuleProgressFill stage="polishing" />)
    expect(screen.getByTestId('capsule-progress')).toBe(root)
    expect(root).toHaveAttribute('data-stage', 'polishing')
    expect(JSON.parse(bar.getAttribute('data-animate') || '{}')).toEqual({ width: '93%' })
    expect(screen.getByTestId('capsule-progress-sheen')).toBeInTheDocument()

    rerender(<CapsuleProgressFill stage="outputting" />)
    expect(screen.getByTestId('capsule-progress')).toBe(root)
    expect(root).toHaveAttribute('data-stage', 'outputting')
    expect(JSON.parse(bar.getAttribute('data-animate') || '{}')).toEqual({ width: '100%' })
    expect(screen.queryByTestId('capsule-progress-sheen')).not.toBeInTheDocument()
  })

  it('omits continuous sheen animation when reduced motion is enabled', () => {
    mockReducedMotion = true
    render(<CapsuleProgressFill stage="polishing" />)

    expect(screen.getByTestId('capsule-progress')).toHaveAttribute('data-stage', 'polishing')
    expect(screen.queryByTestId('capsule-progress-sheen')).not.toBeInTheDocument()
    const transition = JSON.parse(
      screen.getByTestId('capsule-progress-bar').getAttribute('data-transition') || '{}',
    )
    expect(transition.duration).toBeLessThanOrEqual(0.2)
  })
})
