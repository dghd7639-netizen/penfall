import { cleanup, render } from '@testing-library/react'
import { afterEach, describe, expect, it } from 'vitest'
import { perceptualWaveEnergy, Waveform } from '../Waveform'

afterEach(cleanup)

describe('Waveform', () => {
  it('gates silence and maps speech energy smoothly into [0, 1]', () => {
    expect(perceptualWaveEnergy(0)).toBe(0)
    expect(perceptualWaveEnergy(0.01)).toBe(0)
    expect(perceptualWaveEnergy(Number.NaN)).toBe(0)
    expect(perceptualWaveEnergy(0.15)).toBeGreaterThan(0.45)
    expect(perceptualWaveEnergy(0.15)).toBeLessThan(0.8)
    expect(perceptualWaveEnergy(1.5)).toBe(1)
  })

  it('renders 9 center-weighted bars', () => {
    const { container } = render(<Waveform />)
    const bars = container.firstElementChild?.children ?? []
    expect(bars).toHaveLength(9)
  })
})
