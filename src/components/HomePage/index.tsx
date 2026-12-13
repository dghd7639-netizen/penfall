import { ChevronRight, Mic, Sparkles } from 'lucide-react'
import { useTranslation } from 'react-i18next'
import { useAppStore } from '../../stores/appStore'
import type { DictationTiming } from '../../stores/appStore'
import { useRoute } from '../../lib/router'
import { LLM_PROVIDERS, STT_PROVIDERS } from '../../lib/constants'
import { Kbd, StatusDot } from '../Settings/shared/SettingPrimitives'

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

function TimingCard() {
  const timings = useAppStore((s) => s.recentTimings)
  if (timings.length === 0) {
    return (
      <section className="rounded-[12px] border border-border bg-bg-primary p-5 text-[13px] shadow-[0_1px_2px_rgba(0,0,0,0.03)] space-y-1.5">
        <h3 className="text-[13px] font-semibold text-text-primary">听写耗时</h3>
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
    <section className="rounded-[12px] border border-border bg-bg-primary p-5 text-[13px] shadow-[0_1px_2px_rgba(0,0,0,0.03)] space-y-3.5">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-[13px] font-semibold text-text-primary">听写耗时</h3>
        {timings.length > 1 && (
          <span className="text-[11.5px] text-text-tertiary tabular-nums">
            最近 {timings.length} 次：
            {timings.map((timing) => seconds(timing.totalMs)).join(' · ')}
          </span>
        )}
      </div>

      <div className="grid grid-cols-4 gap-3">
        {[
          { label: '识别', value: seconds(latest.sttMs) },
          { label: '润色', value: latest.polishSkipped ? '已跳过' : seconds(latest.llmMs) },
          { label: '输出', value: seconds(latest.outputMs) },
          { label: '合计', value: seconds(latest.totalMs) },
        ].map(({ label, value }) => (
          <div
            key={label}
            className="rounded-[9px] bg-bg-secondary/60 border border-border px-3 py-2.5"
          >
            <p className="text-text-tertiary text-[11px]">{label}</p>
            <p
              className={`text-[16px] font-semibold mt-0.5 tabular-nums ${
                label === slowest.label ? 'text-text-primary' : 'text-text-secondary'
              }`}
            >
              {value}
            </p>
          </div>
        ))}
      </div>

      <div
        data-testid="timing-proportion-bar"
        className="flex h-2 w-full overflow-hidden rounded-full bg-bg-secondary gap-0.5"
      >
        <div
          title={`识别 ${seconds(latest.sttMs)}`}
          className="h-full bg-accent transition-all"
          style={{ width: `${sttPct}%` }}
        />
        {llmPct > 0 && (
          <div
            title={`润色 ${seconds(latest.llmMs)}`}
            className="h-full bg-text-tertiary transition-all"
            style={{ width: `${llmPct}%` }}
          />
        )}
        <div
          title={`输出 ${seconds(latest.outputMs)}`}
          className="h-full bg-success transition-all"
          style={{ width: `${outPct}%` }}
        />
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
  const { navigateToSettings } = useRoute()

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
    <div className="max-w-[620px] mx-auto px-7 pt-2 pb-10 space-y-5">
      {/* Hero Card */}
      <section className="rounded-[12px] border border-border bg-bg-primary p-5 shadow-[0_1px_2px_rgba(0,0,0,0.03)] space-y-3">
        <div className="flex items-center justify-between gap-3">
          <span className="inline-flex items-center gap-1.5 text-[11.5px] font-medium text-text-secondary">
            <StatusDot tone={accessibilityTrusted ? 'ok' : 'warning'} />
            说出来，写下来
          </span>
          <button
            type="button"
            onClick={() => navigateToSettings('general')}
            className="rounded-[7px] border border-border bg-bg-secondary px-2.5 py-1 text-[11.5px] font-medium text-text-secondary cursor-pointer hover:border-border-focus hover:text-text-primary transition-colors"
          >
            改快捷键
          </button>
        </div>

        <h2 className="text-[20px] font-semibold tracking-tight text-text-primary flex flex-wrap items-center gap-2">
          <span>{config.hotkey_mode === 'hold' ? '按住' : '按下'}</span>
          <Kbd className="text-[14px] px-2.5 py-0.5">{config.hotkey}</Kbd>
          <span>开始说话</span>
        </h2>

        <p className="text-text-secondary text-[13px] leading-relaxed">
          {config.hotkey_mode === 'hold' ? '松开按键后' : '再按一次结束后'}，文字会完成转写
          {config.polish_enabled ? '和轻度整理' : ''}，直接输入到当前光标位置，不会自动按下发送键。
        </p>

        <p className="text-[11.5px] text-text-tertiary">
          适用于 AI 对话、微信、飞书、代码编辑器与浏览器输入框。
        </p>
      </section>

      <TimingCard />

      {/* Clickable Two-Column Pipeline Summary Cards */}
      <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
        <button
          type="button"
          data-testid="home-card-stt"
          onClick={() => navigateToSettings('stt')}
          className="group rounded-[12px] border border-border bg-bg-primary p-4 text-left shadow-[0_1px_2px_rgba(0,0,0,0.03)] cursor-pointer hover:border-[var(--color-border-strong)] transition-colors space-y-1.5"
        >
          <div className="flex items-center justify-between text-text-tertiary">
            <span className="inline-flex items-center gap-1.5 text-[11.5px] font-semibold">
              <Mic size={13.5} />
              语音识别
            </span>
            <ChevronRight size={14} className="transition-transform group-hover:translate-x-0.5" />
          </div>
          <p className="text-[13.5px] font-semibold text-text-primary truncate">{sttLabel}</p>
          <p className="text-[11.5px] text-text-tertiary truncate">
            {config.hotkey_mode === 'hold' ? '按住说话' : '切换式录音'} · 点击配置识别引擎
          </p>
        </button>

        <button
          type="button"
          data-testid="home-card-polish"
          onClick={() => navigateToSettings('polish')}
          className="group rounded-[12px] border border-border bg-bg-primary p-4 text-left shadow-[0_1px_2px_rgba(0,0,0,0.03)] cursor-pointer hover:border-[var(--color-border-strong)] transition-colors space-y-1.5"
        >
          <div className="flex items-center justify-between text-text-tertiary">
            <span className="inline-flex items-center gap-1.5 text-[11.5px] font-semibold">
              <Sparkles size={13.5} />
              润色与翻译
            </span>
            <ChevronRight size={14} className="transition-transform group-hover:translate-x-0.5" />
          </div>
          <p className="text-[13.5px] font-semibold text-text-primary truncate">
            {config.polish_enabled
              ? `${llmLabel ? t(llmLabel.labelKey) : config.llm_provider} · ${config.llm_model}`
              : '已关闭润色（直出原文）'}
          </p>
          <p className="text-[11.5px] text-text-tertiary truncate">
            {config.history_enabled
              ? `本机保留 ${config.history_retention_days || '不限'} 天 · 已加载 ${history.length} 条`
              : '历史记录已关闭'}
          </p>
        </button>
      </div>
    </div>
  )
}
