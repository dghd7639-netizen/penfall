import { ChevronRight, Mic } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useAppStore } from '../../stores/appStore'
import type { DictationTiming } from '../../stores/appStore'
import { useRoute } from '../../lib/router'
import { LLM_PROVIDERS, STT_PROVIDERS } from '../../lib/constants'
import { Kbd, StatusDot, UnifiedTopBar } from '../Settings/shared/SettingPrimitives'

const ALIYUN_STT = new Set(['aliyun-qwen3-asr', 'aliyun-qwen-audio'])

function seconds(ms: number) {
  return `${(ms / 1000).toFixed(1)} 秒`
}

/** The stage that took longest, so the user knows what to change. */
function slowestStage(timing: DictationTiming): { label: string; hint: string } {
  const stages = [
    { label: '识别', ms: timing.sttMs, hint: '识别变慢通常是网络或代理的问题。' },
    {
      label: '润色',
      ms: timing.polishSkipped ? 0 : timing.llmMs,
      hint: '润色最慢：换成不带推理的轻量模型，或关闭润色，可以明显变快。',
    },
    { label: '输出', ms: timing.outputMs, hint: '输出变慢通常是目标应用接收文字较慢。' },
  ]
  const slowest = stages.reduce((a, b) => (b.ms > a.ms ? b : a))
  return { label: slowest.label, hint: slowest.hint }
}

function TimingSection() {
  const timings = useAppStore((s) => s.recentTimings)

  if (timings.length === 0) {
    return (
      <section className="pt-4 mt-4 border-t border-border space-y-1">
        <h3 className="text-[11px] font-medium text-text-tertiary">听写耗时</h3>
        <p className="text-[12.5px] text-text-tertiary leading-relaxed">
          听写一次后，这里会显示识别、润色、输出各花了多少时间。
        </p>
      </section>
    )
  }

  const latest = timings[0]
  const slowest = slowestStage(latest)
  const effectiveLlmMs = latest.polishSkipped ? 0 : latest.llmMs
  const sumMs = Math.max(1, latest.sttMs + effectiveLlmMs + latest.outputMs)
  const sttPct = Math.max(4, Math.round((latest.sttMs / sumMs) * 100))
  const llmPct = effectiveLlmMs > 0 ? Math.max(4, Math.round((effectiveLlmMs / sumMs) * 100)) : 0
  const outPct = Math.max(4, 100 - sttPct - llmPct)

  return (
    <section className="pt-4 mt-4 border-t border-border space-y-2.5">
      <div className="flex items-baseline justify-between gap-2">
        <div className="flex items-baseline gap-2.5 min-w-0">
          <h3 className="text-[11px] font-medium text-text-tertiary shrink-0">听写耗时</h3>
          {timings.length > 1 && (
            <span className="text-[11px] text-text-tertiary tabular-nums truncate">
              最近 {timings.length} 次：
              {timings.map((timing) => seconds(timing.totalMs)).join(' · ')}
            </span>
          )}
        </div>
        <span className="text-[17px] font-semibold tracking-tight text-text-primary tabular-nums shrink-0">
          {seconds(latest.totalMs)}
        </span>
      </div>

      <div
        data-testid="timing-proportion-bar"
        className="flex h-[6px] w-full overflow-hidden rounded-full bg-bg-secondary gap-[2px]"
      >
        <div
          title={`识别 ${seconds(latest.sttMs)}`}
          className="h-full rounded-full bg-success transition-all"
          style={{ width: `${sttPct}%` }}
        />
        {llmPct > 0 && (
          <div
            title={`润色 ${seconds(latest.llmMs)}`}
            className="h-full rounded-full bg-accent transition-all"
            style={{ width: `${llmPct}%` }}
          />
        )}
        <div
          title={`输出 ${seconds(latest.outputMs)}`}
          className="h-full rounded-full bg-text-tertiary/45 transition-all"
          style={{ width: `${outPct}%` }}
        />
      </div>

      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11.5px] text-text-secondary tabular-nums">
        <span className="inline-flex items-center gap-1.5">
          <span aria-hidden="true" className="h-[6px] w-[6px] rounded-full bg-success" />
          <span className="text-text-tertiary">识别</span>
          <span className={slowest.label === '识别' ? 'font-medium text-text-primary' : ''}>
            {seconds(latest.sttMs)}
          </span>
        </span>
        <span className="inline-flex items-center gap-1.5">
          <span aria-hidden="true" className="h-[6px] w-[6px] rounded-full bg-accent" />
          <span className="text-text-tertiary">润色</span>
          <span className={slowest.label === '润色' ? 'font-medium text-text-primary' : ''}>
            {latest.polishSkipped ? '已跳过' : seconds(latest.llmMs)}
          </span>
        </span>
        <span className="inline-flex items-center gap-1.5">
          <span aria-hidden="true" className="h-[6px] w-[6px] rounded-full bg-text-tertiary/45" />
          <span className="text-text-tertiary">输出</span>
          <span className={slowest.label === '输出' ? 'font-medium text-text-primary' : ''}>
            {seconds(latest.outputMs)}
          </span>
        </span>
      </div>

      {latest.totalMs > 3000 && (
        <p className="text-[12px] text-text-secondary leading-relaxed">{slowest.hint}</p>
      )}
    </section>
  )
}

export function HomePage() {
  const { t } = useTranslation()
  const config = useAppStore((s) => s.config)
  const history = useAppStore((s) => s.history)
  const accessibilityTrusted = useAppStore((s) => s.accessibilityTrusted)
  const { navigate, navigateToSettings } = useRoute()

  const sttLabel = ALIYUN_STT.has(config.stt_provider)
    ? `${t('providers.stt.aliyun')} · ${
        config.stt_provider === 'aliyun-qwen-audio' ? 'Qwen-Audio 3.x' : 'Qwen3'
      }`
    : t(
        STT_PROVIDERS.find((provider) => provider.value === config.stt_provider)?.labelKey ??
          'providers.stt.aliyun',
      )
  const llmLabel = LLM_PROVIDERS.find((provider) => provider.value === config.llm_provider)

  return (
    <div className="h-full min-h-0 flex flex-col text-text-primary">
      <UnifiedTopBar
        title={t('nav.home')}
        meta={
          <>
            <StatusDot tone={accessibilityTrusted ? 'ok' : 'warning'} />
            <span>说出来，写下来</span>
          </>
        }
        right={
          <button
            type="button"
            onClick={() => navigateToSettings('general')}
            className="h-[26px] rounded-[7px] border-none bg-bg-secondary px-2.5 text-[12px] font-medium text-text-primary cursor-pointer hover:bg-bg-tertiary transition-colors"
          >
            改快捷键
          </button>
        }
      />

      <div className="flex-1 min-h-0 overflow-y-auto">
        <div className="max-w-[580px] mx-auto px-6 pt-4 pb-6">
          {/* Borderless Tonal Hero Strip */}
          <section className="rounded-[10px] bg-bg-secondary px-4 py-3.5 flex items-center justify-between gap-4">
            <div className="flex items-center gap-3 min-w-0">
              <div className="w-[34px] h-[34px] rounded-[9px] bg-bg-elevated shadow-[var(--shadow-segment)] grid place-items-center text-text-primary shrink-0">
                <Mic size={16} />
              </div>
              <div className="min-w-0">
                <h3 className="text-[13.5px] font-semibold tracking-tight text-text-primary leading-snug">
                  {config.hotkey_mode === 'hold' ? '按住' : '按下'}快捷键在任意应用开始说话
                </h3>
                <p className="text-[11.5px] text-text-tertiary mt-0.5 leading-relaxed">
                  {config.hotkey_mode === 'hold' ? '松开按键后' : '再按一次结束后'}完成转写
                  {config.polish_enabled ? '和轻度整理' : ''}
                  ，直接输入到光标位置，不会自动发送。
                </p>
              </div>
            </div>

            <button
              type="button"
              onClick={() => navigateToSettings('general')}
              className="shrink-0 border-none bg-transparent p-0 cursor-pointer"
              title="修改快捷键"
            >
              <Kbd className="bg-bg-elevated shadow-[var(--shadow-segment)] h-[25px] px-2.5 text-[12px] hover:bg-bg-tertiary transition-colors">
                {config.hotkey}
              </Kbd>
            </button>
          </section>

          {/* Clickable Two-Column Borderless Tonal Pipeline Tiles */}
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-2 mt-2.5">
            <button
              type="button"
              data-testid="home-card-stt"
              onClick={() => navigateToSettings('stt')}
              className="group flex items-center justify-between gap-2 rounded-[10px] border-none bg-bg-secondary px-3.5 py-3 text-left cursor-pointer hover:bg-bg-tertiary transition-colors"
            >
              <div className="min-w-0">
                <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-text-tertiary">
                  <StatusDot tone="ok" />
                  语音识别
                </span>
                <p className="text-[12.5px] font-semibold text-text-primary mt-0.5 truncate">
                  {sttLabel}
                </p>
                <p className="text-[11px] text-text-tertiary mt-0.5 truncate">
                  {config.hotkey_mode === 'hold' ? '按住说话' : '切换式录音'} · 点击配置识别引擎
                </p>
              </div>
              <ChevronRight
                size={14}
                className="shrink-0 text-text-tertiary transition-transform group-hover:translate-x-0.5"
              />
            </button>

            <button
              type="button"
              data-testid="home-card-polish"
              onClick={() => navigateToSettings('polish')}
              className="group flex items-center justify-between gap-2 rounded-[10px] border-none bg-bg-secondary px-3.5 py-3 text-left cursor-pointer hover:bg-bg-tertiary transition-colors"
            >
              <div className="min-w-0">
                <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-text-tertiary">
                  <StatusDot tone={config.polish_enabled ? 'ok' : 'muted'} />
                  润色与翻译
                </span>
                <p className="text-[12.5px] font-semibold text-text-primary mt-0.5 truncate">
                  {config.polish_enabled
                    ? `${llmLabel ? t(llmLabel.labelKey) : config.llm_provider} · ${config.llm_model}`
                    : '已关闭润色（直出原文）'}
                </p>
                <p className="text-[11px] text-text-tertiary mt-0.5 truncate">
                  {config.history_enabled
                    ? `本机保留 ${config.history_retention_days || '不限'} 天 · 已加载 ${history.length} 条`
                    : '历史记录已关闭'}
                </p>
              </div>
              <ChevronRight
                size={14}
                className="shrink-0 text-text-tertiary transition-transform group-hover:translate-x-0.5"
              />
            </button>
          </div>

          <TimingSection />

          {history.length > 0 && (
            <section className="pt-4 mt-4 border-t border-border">
              <div className="flex items-center justify-between mb-1">
                <h3 className="text-[11px] font-medium text-text-tertiary">最近听写</h3>
                <button
                  type="button"
                  onClick={() => navigate('history')}
                  className="border-none bg-transparent p-0 text-[11px] text-text-tertiary hover:text-text-primary cursor-pointer transition-colors"
                >
                  查看全部
                </button>
              </div>
              <div className="space-y-0.5">
                {history.slice(0, 3).map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => navigate('history')}
                    className="flex w-full items-center justify-between gap-3 py-1.5 px-2.5 -mx-2.5 rounded-[7px] border-none bg-transparent text-left text-[12px] text-text-secondary hover:bg-[var(--color-row-hover)] hover:text-text-primary cursor-pointer transition-colors"
                  >
                    <span className="min-w-0 truncate">{item.polished_text}</span>
                    <span className="text-[11px] text-text-tertiary tabular-nums shrink-0">
                      {item.created_at.split('T')[1]?.slice(0, 5) || ''}
                    </span>
                  </button>
                ))}
              </div>
            </section>
          )}
        </div>
      </div>
    </div>
  )
}
