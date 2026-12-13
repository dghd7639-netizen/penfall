import { useEffect, useRef } from 'react'
import { motion } from 'framer-motion'
import { useTranslation } from 'react-i18next'
import { useAppStore } from '../../stores/appStore'
import { useRoute, type SettingsPaneId } from '../../lib/router'
import { GeneralPane } from './GeneralPane'
import { SpeechRecognitionPage } from './SpeechRecognitionPage'
import { PolishAndTranslatePage } from './PolishAndTranslatePage'
import { DictionaryPane } from './DictionaryPane'
import { AboutPane } from './AboutPane'
import { PageHeader } from './shared/SettingPrimitives'
import { AutoSaveBadge } from './shared/useAutoSaveConfig'

const paneMeta: Record<SettingsPaneId, { titleKey: string; descKey: string }> = {
  general: {
    titleKey: 'settings.general',
    descKey: 'settings.generalDesc',
  },
  stt: {
    titleKey: 'settings.speechRecognition',
    descKey: 'settings.speechRecognitionDesc',
  },
  polish: {
    titleKey: 'settings.polishAndTranslate',
    descKey: 'settings.polishAndTranslateDesc',
  },
  dictionary: {
    titleKey: 'settings.dictionaryAndHotwords',
    descKey: 'settings.dictionaryDesc',
  },
  about: {
    titleKey: 'settings.about',
    descKey: 'settings.aboutDesc',
  },
}

export function Settings() {
  const { settingsPane } = useRoute()
  const contentRef = useRef<HTMLDivElement | null>(null)
  const config = useAppStore((s) => s.config)
  const setSavedConfig = useAppStore((s) => s.setSavedConfig)
  const { t } = useTranslation()

  // First-run onboarding may enter Settings before MainApp has established backend truth.
  useEffect(() => {
    if (useAppStore.getState().savedConfig === null) setSavedConfig(config)
  }, []) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    contentRef.current?.scrollTo?.({ top: 0 })
  }, [settingsPane])

  const meta = paneMeta[settingsPane]

  return (
    <div ref={contentRef} className="w-full min-h-full text-text-primary">
      <div className="max-w-[620px] mx-auto px-7 pt-2 pb-10">
        <PageHeader
          title={t(meta.titleKey)}
          description={t(meta.descKey)}
          right={
            settingsPane !== 'about' && settingsPane !== 'dictionary' ? <AutoSaveBadge /> : null
          }
        />

        <motion.div
          key={settingsPane}
          className="w-full"
          initial={{ opacity: 0, y: 5 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.12, ease: 'easeOut' }}
        >
          {settingsPane === 'general' && <GeneralPane />}
          {settingsPane === 'stt' && <SpeechRecognitionPage />}
          {settingsPane === 'polish' && <PolishAndTranslatePage />}
          {settingsPane === 'dictionary' && <DictionaryPane />}
          {settingsPane === 'about' && <AboutPane />}
        </motion.div>
      </div>
    </div>
  )
}
