import { useEffect, useRef, useState } from 'react'
import { motion } from 'framer-motion'
import { useTranslation } from 'react-i18next'
import { useAppStore } from '../../stores/appStore'
import { useRoute, type SettingsPaneId } from '../../lib/router'
import { GeneralPane } from './GeneralPane'
import { SpeechRecognitionPage } from './SpeechRecognitionPage'
import { PolishAndTranslatePage } from './PolishAndTranslatePage'
import { DictionaryPane } from './DictionaryPane'
import { VaultPane } from './VaultPane'
import { AboutPane } from './AboutPane'
import { StatusDot, UnifiedTopBar } from './shared/SettingPrimitives'
import { AutoSaveBadge } from './shared/useAutoSaveConfig'

const paneTitleKey: Record<SettingsPaneId, string> = {
  general: 'settings.general',
  stt: 'settings.speechRecognition',
  polish: 'settings.polishAndTranslate',
  dictionary: 'settings.dictionaryAndHotwords',
  vault: 'settings.vaultAndPasswords',
  about: 'settings.about',
}

const polishStyleLabelKey: Record<string, string> = {
  minimal: 'settings.polishStyleMinimal',
  clean: 'settings.polishStyleClean',
  structured: 'settings.polishStyleStructured',
  professional: 'settings.polishStyleProfessional',
}

export function Settings() {
  const { settingsPane } = useRoute()
  const contentRef = useRef<HTMLDivElement | null>(null)
  const [scrolled, setScrolled] = useState(false)
  const config = useAppStore((s) => s.config)
  const setSavedConfig = useAppStore((s) => s.setSavedConfig)
  const { t } = useTranslation()

  // First-run onboarding may enter Settings before MainApp has established backend truth.
  useEffect(() => {
    if (useAppStore.getState().savedConfig === null) setSavedConfig(config)
  }, []) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    contentRef.current?.scrollTo?.({ top: 0 })
    setScrolled(false)
  }, [settingsPane])

  const topMeta =
    settingsPane === 'polish' && config.polish_enabled ? (
      <>
        <StatusDot tone="ok" />
        <span>{t(polishStyleLabelKey[config.polish_style] ?? 'settings.polishStyleClean')}</span>
      </>
    ) : null

  return (
    <div className="h-full min-h-0 flex flex-col text-text-primary">
      <UnifiedTopBar
        title={t(paneTitleKey[settingsPane])}
        meta={topMeta}
        scrolled={scrolled}
        right={
          settingsPane !== 'about' && settingsPane !== 'dictionary' && settingsPane !== 'vault' ? (
            <AutoSaveBadge />
          ) : null
        }
      />

      <div
        ref={contentRef}
        onScroll={(e) => setScrolled(e.currentTarget.scrollTop > 4)}
        className="flex-1 min-h-0 overflow-y-auto"
      >
        <div className="max-w-[580px] mx-auto px-6 pt-4 pb-6">
          <motion.div
            key={settingsPane}
            className="w-full"
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ duration: 0.16, ease: [0.2, 0.9, 0.3, 1] }}
          >
            {settingsPane === 'general' && <GeneralPane />}
            {settingsPane === 'stt' && <SpeechRecognitionPage />}
            {settingsPane === 'polish' && <PolishAndTranslatePage />}
            {settingsPane === 'dictionary' && <DictionaryPane />}
            {settingsPane === 'vault' && <VaultPane />}
            {settingsPane === 'about' && <AboutPane />}
          </motion.div>
        </div>
      </div>
    </div>
  )
}
