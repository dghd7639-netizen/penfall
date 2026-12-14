import { useEffect, useRef, useState } from 'react'
import { useTranslation } from 'react-i18next'
import {
  APPLE_SPEECH_PROVIDER,
  CUSTOM_WHISPER_PROVIDER,
  LOCAL_SENSEVOICE_PROVIDER,
  STT_PROVIDERS,
} from '../../lib/constants'
import { LOCAL_MODEL_FIRERED, resolveLocalModel } from '../../lib/local-models'
import { getLocalModelStatus, readCredential } from '../../lib/tauri'
import { useAppStore, type AppConfig } from '../../stores/appStore'
import { SttPane } from './SttPane'
import { Collapsible } from './shared/Collapsible'
import { EngineConfigProvider } from './shared/EngineConfigContext'
import { SettingCard, SettingRow, StatusDot } from './shared/SettingPrimitives'
import { saveImmediateConfigPatch } from './shared/useAutoSaveConfig'

const DEFAULT_STT_MODELS: Record<string, string> = {
  'openai-whisper': 'whisper-1',
  'groq-whisper': 'whisper-large-v3-turbo',
  siliconflow: 'FunAudioLLM/SenseVoiceSmall',
  'aliyun-qwen3-asr': 'qwen3-asr-flash-realtime',
  'aliyun-qwen-audio': 'qwen-audio-3.0-asr-flash-streaming',
}

function pickSttEngineFields(source: AppConfig): Partial<AppConfig> {
  return {
    stt_provider: source.stt_provider,
    stt_models: source.stt_models,
    stt_aliyun_qwen_region: source.stt_aliyun_qwen_region,
    stt_aliyun_workspace_id: source.stt_aliyun_workspace_id,
    stt_volcengine_resource_id: source.stt_volcengine_resource_id,
    stt_custom_preset: source.stt_custom_preset,
    stt_custom_base_url: source.stt_custom_base_url,
    stt_custom_model: source.stt_custom_model,
    stt_local_model_mirror: source.stt_local_model_mirror,
  }
}

export function SpeechRecognitionPage() {
  const { t } = useTranslation()
  const config = useAppStore((s) => s.config)
  const sttLatencyMs = useAppStore((s) => s.sttLatencyMs)

  const [engineReady, setEngineReady] = useState<boolean | null>(null)
  const [drawerOpen, setDrawerOpen] = useState(false)
  const [draftConfig, setDraftConfig] = useState<AppConfig>(config)
  const userToggledRef = useRef(false)

  useEffect(() => {
    if (!drawerOpen) {
      setDraftConfig(config)
    }
  }, [config, drawerOpen])

  useEffect(() => {
    let cancelled = false
    const provider = config.stt_provider

    async function checkReady() {
      if (provider === 'cloud' || provider === APPLE_SPEECH_PROVIDER) {
        return true
      }
      if (provider === CUSTOM_WHISPER_PROVIDER) {
        return Boolean(config.stt_custom_base_url.trim() && config.stt_custom_model.trim())
      }
      if (provider === LOCAL_SENSEVOICE_PROVIDER) {
        try {
          const selected = resolveLocalModel(config.stt_models?.[LOCAL_SENSEVOICE_PROVIDER])
          const status = await getLocalModelStatus(selected)
          return status?.state === 'ready'
        } catch {
          return false
        }
      }
      if (config.stt_api_key.trim()) return true
      try {
        const secret = await readCredential('stt', provider)
        return Boolean(secret && secret.trim())
      } catch {
        return false
      }
    }

    void checkReady().then((ready) => {
      if (cancelled) return
      setEngineReady(ready)
      if (!ready && !userToggledRef.current) {
        setDraftConfig(useAppStore.getState().config)
        setDrawerOpen(true)
      }
    })

    return () => {
      cancelled = true
    }
  }, [
    config.stt_api_key,
    config.stt_custom_base_url,
    config.stt_custom_model,
    config.stt_models,
    config.stt_provider,
  ])

  const isAliyun =
    config.stt_provider === 'aliyun-qwen3-asr' || config.stt_provider === 'aliyun-qwen-audio'
  const providerLabel = isAliyun
    ? t('providers.stt.aliyun')
    : t(
        STT_PROVIDERS.find((item) => item.value === config.stt_provider)?.labelKey ??
          'providers.stt.aliyun',
      )

  const modelSummary =
    config.stt_provider === LOCAL_SENSEVOICE_PROVIDER
      ? resolveLocalModel(config.stt_models?.[LOCAL_SENSEVOICE_PROVIDER]) === LOCAL_MODEL_FIRERED
        ? 'FireRedASR2-AED'
        : 'Qwen3-ASR-0.6B'
      : config.stt_provider === CUSTOM_WHISPER_PROVIDER
        ? config.stt_custom_model
        : (config.stt_models?.[config.stt_provider] ??
          DEFAULT_STT_MODELS[config.stt_provider] ??
          '')

  const regionSubtitle = isAliyun
    ? t(
        config.stt_aliyun_qwen_region === 'international'
          ? 'settings.aliyunQwenRegionInternational'
          : 'settings.aliyunQwenRegionChina',
      )
    : config.stt_provider === CUSTOM_WHISPER_PROVIDER
      ? config.stt_custom_base_url
      : null

  const openDrawer = () => {
    userToggledRef.current = true
    setDraftConfig(config)
    setDrawerOpen(true)
  }

  const closeDrawer = () => {
    userToggledRef.current = true
    setDraftConfig(config)
    setDrawerOpen(false)
  }

  const applyDrawer = async () => {
    userToggledRef.current = true
    const ok = await saveImmediateConfigPatch(pickSttEngineFields(draftConfig))
    if (ok) {
      setDrawerOpen(false)
    }
  }

  return (
    <div className="space-y-4">
      {/* 1. 说话语种与单次录音时长（即改即存） */}
      <SettingCard>
        <SttPane
          section="preferences"
          onPreferenceCommit={(patch) => void saveImmediateConfigPatch(patch)}
        />
      </SettingCard>

      {/* 2. 识别引擎状态摘要 + 可展开草稿抽屉 */}
      <SettingCard title={t('settings.engineSummaryTitle')}>
        <SettingRow
          interactive
          onClick={() => (drawerOpen ? closeDrawer() : openDrawer())}
          title={modelSummary ? `${providerLabel} · ${modelSummary}` : providerLabel}
          description={
            <span className="inline-flex flex-wrap items-center gap-1.5">
              {engineReady !== null && (
                <span
                  className={`inline-flex items-center gap-1.5 font-medium ${
                    engineReady ? 'text-text-secondary' : 'text-warning'
                  }`}
                >
                  <StatusDot tone={engineReady ? 'ok' : 'warning'} />
                  {sttLatencyMs !== null && engineReady
                    ? `${sttLatencyMs} ms`
                    : t(engineReady ? 'settings.engineReady' : 'settings.engineNeedsSetup')}
                </span>
              )}
              {regionSubtitle && (
                <>
                  <span>·</span>
                  <span>{regionSubtitle}</span>
                </>
              )}
            </span>
          }
        >
          <button
            type="button"
            onClick={(e) => {
              e.stopPropagation()
              if (drawerOpen) closeDrawer()
              else openDrawer()
            }}
            className="h-[26px] shrink-0 rounded-[7px] border-none bg-bg-secondary px-2.5 text-[12px] font-medium text-text-primary cursor-pointer hover:bg-bg-tertiary transition-colors"
          >
            {t(drawerOpen ? 'settings.collapseEngine' : 'settings.configureEngine')}
          </button>
        </SettingRow>

        <Collapsible open={drawerOpen}>
          <div className="mt-1.5 rounded-[10px] bg-bg-secondary p-3.5 space-y-4">
            <EngineConfigProvider
              config={draftConfig}
              updateConfig={(partial) => setDraftConfig((prev) => ({ ...prev, ...partial }))}
            >
              <SttPane section="engine" />
            </EngineConfigProvider>

            <div className="pt-3 border-t border-border flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={closeDrawer}
                className="h-[27px] rounded-[7px] border-none bg-bg-elevated px-3 text-[12px] text-text-secondary cursor-pointer hover:text-text-primary transition-colors shadow-[var(--shadow-segment)]"
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                onClick={() => void applyDrawer()}
                className="h-[27px] rounded-[7px] border-none bg-accent px-3.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors"
              >
                {t('settings.applyEngine')}
              </button>
            </div>
          </div>
        </Collapsible>
      </SettingCard>
    </div>
  )
}
