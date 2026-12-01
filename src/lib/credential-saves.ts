/**
 * Key saves still waiting on the typing delay or still running, by keychain account.
 * Turning on the backup copies the main key, so it must read the key the user just typed,
 * not the one saved before it.
 */
const pendingSaves = new Map<string, () => Promise<void>>()

const account = (namespace: string, provider: string) => `${namespace}:${provider}`

/** Registers a save that runs after `delayMs`, or right away when flushed. */
export function scheduleCredentialSave(
  namespace: string,
  provider: string,
  delayMs: number,
  save: () => Promise<void>,
): () => void {
  const key = account(namespace, provider)
  let running: Promise<void> | null = null
  const run = () => {
    if (!running) {
      clearTimeout(timer)
      running = save().finally(() => {
        if (pendingSaves.get(key) === run) pendingSaves.delete(key)
      })
    }
    return running
  }
  const timer = setTimeout(() => void run(), delayMs)
  pendingSaves.set(key, run)
  return () => {
    clearTimeout(timer)
    if (!running && pendingSaves.get(key) === run) pendingSaves.delete(key)
  }
}

/** Runs a waiting save now and resolves once the latest save for this account has finished. */
export function flushCredentialSave(namespace: string, provider: string): Promise<void> {
  return pendingSaves.get(account(namespace, provider))?.() ?? Promise.resolve()
}
