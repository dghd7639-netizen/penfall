/// <reference types="vitest/jsdom" />

import '@testing-library/jest-dom/vitest'

// Node's Web Storage globals can shadow jsdom's per-window storage in Vitest workers.
Object.defineProperties(globalThis, {
  localStorage: { configurable: true, get: () => jsdom.window.localStorage },
  sessionStorage: { configurable: true, get: () => jsdom.window.sessionStorage },
})
