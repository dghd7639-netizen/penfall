import React, { createContext, useContext } from 'react'
import { useAppStore, type AppConfig } from '../../../stores/appStore'

interface EngineConfigScope {
  config: AppConfig
  updateConfig: (partial: Partial<AppConfig>) => void
}

const EngineConfigContext = createContext<EngineConfigScope | null>(null)

export function EngineConfigProvider({
  config,
  updateConfig,
  children,
}: EngineConfigScope & { children: React.ReactNode }) {
  return (
    <EngineConfigContext.Provider value={{ config, updateConfig }}>
      {children}
    </EngineConfigContext.Provider>
  )
}

// eslint-disable-next-line react-refresh/only-export-components
export function useEngineConfig(): EngineConfigScope & { isStaged: boolean } {
  const scoped = useContext(EngineConfigContext)
  const storeConfig = useAppStore((s) => s.config)
  const storeUpdateConfig = useAppStore((s) => s.updateConfig)
  if (scoped) {
    return { ...scoped, isStaged: true }
  }
  return { config: storeConfig, updateConfig: storeUpdateConfig, isStaged: false }
}
