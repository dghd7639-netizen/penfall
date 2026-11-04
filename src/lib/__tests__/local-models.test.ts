import { describe, expect, it } from 'vitest'
import { LOCAL_MODEL_FIRERED, LOCAL_MODEL_QWEN3, resolveLocalModel } from '../local-models'

describe('resolveLocalModel', () => {
  it('uses FireRed only when it was chosen', () => {
    expect(resolveLocalModel(LOCAL_MODEL_FIRERED)).toBe(LOCAL_MODEL_FIRERED)
    expect(resolveLocalModel(LOCAL_MODEL_QWEN3)).toBe(LOCAL_MODEL_QWEN3)
  })
  it('falls back to Qwen3 for a missing or unknown name, as older installs have none', () => {
    expect(resolveLocalModel(undefined)).toBe(LOCAL_MODEL_QWEN3)
    expect(resolveLocalModel('')).toBe(LOCAL_MODEL_QWEN3)
    expect(resolveLocalModel('something-else')).toBe(LOCAL_MODEL_QWEN3)
  })
})
