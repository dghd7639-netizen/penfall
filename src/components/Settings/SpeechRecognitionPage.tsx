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
import { EngineConfigProvider } from './shared/EngineConfigContext'
import { SettingCard, StatusDot } from './shared/SettingPrimitives'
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
    <div className="space-y-6">
      {/* 1. 识别引擎状态摘要卡 + 可展开草稿抽屉 */}
      <SettingCard title={t('settings.engineSummaryTitle')}>
        <div className="px-4 py-3.5 flex items-center justify-between gap-4">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-[13.5px] font-semibold text-text-primary truncate">
                {modelSummary ? `${providerLabel} · ${modelSummary}` : providerLabel}
              </span>
              {engineReady !== null && (
                <span
                  className={`inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                    engineReady
                      ? 'bg-success/10 text-success'
                      : 'bg-warning/10 text-warning'
                  }`}
                >
                  <StatusDot tone={engineReady ? 'ok' : 'warning'} />
                  {sttLatencyMs !== null && engineReady
                    ? `${sttLatencyMs} ms`
                    : t(engineReady ? 'settings.engineReady' : 'settings.engineNeedsSetup')}
                </span>
              )}
            </div>
            {regionSubtitle && (
              <p className="text-[11.5px] text-text-tertiary mt-0.5 truncate">{regionSubtitle}</p>
            )}
          </div>

          <button
            type="button"
            onClick={() => (drawerOpen ? closeDrawer() : openDrawer())}
            className="shrink-0 rounded-[8px] border border-border bg-bg-secondary px-3 py-1.5 text-[12px] font-medium text-text-primary cursor-pointer hover:border-border-focus transition-colors"
          >
            {t(drawerOpen ? 'settings.collapseEngine' : 'settings.configureEngine')}
          </button>
        </div>

        {drawerOpen && (
          <div className="px-4 py-4 bg-bg-secondary/30 space-y-4">
            <EngineConfigProvider
              config={draftConfig}
              updateConfig={(partial) =>
                setDraftConfig((prev) => ({ ...prev, ...partial }))
              }
            >
              <SttPane section="engine" />
            </EngineConfigProvider>

            <div className="pt-3 border-t border-border flex items-center justify-end gap-2">
              <button
                type="button"
                onClick={closeDrawer}
                className="rounded-[8px] border border-border bg-bg-primary px-3 py-1.5 text-[12px] text-text-secondary cursor-pointer hover:text-text-primary hover:border-border-focus transition-colors"
              >
                {t('common.cancel')}
              </button>
              <button
                type="button"
                onClick={() => void applyDrawer()}
                className="rounded-[8px] border-none bg-accent px-3.5 py-1.5 text-[12px] font-medium text-on-accent cursor-pointer hover:bg-accent-hover transition-colors"
              >
                {t('settings.applyEngine')}
              </button>
            </div>
          </div>
        )}
      </SettingCard>

      {/* 2. 说话语种与单次录音时长卡（即改即存） */}
      <SettingCard>
        <div className="p-4">
          <SttPane
            section="preferences"
            onPreferenceCommit={(patch) => void saveImmediateConfigPatch(patch)}
          />
        </div>
      </SettingCard>
    </div>
  )
}
