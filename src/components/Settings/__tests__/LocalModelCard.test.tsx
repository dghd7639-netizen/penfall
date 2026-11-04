import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'
import zh from '../../../i18n/locales/zh.json'
import { LocalModelCard } from '../LocalModelCard'
import type { useLocalModel } from '../../../hooks/useLocalModel'
import type { LocalModelState } from '../../../lib/tauri'

afterEach(cleanup)

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) => {
      const value = key
        .split('.')
        .reduce<unknown>((obj, part) => (obj as Record<string, unknown>)?.[part], zh)
      return Object.entries(values ?? {}).reduce(
        (s, [k, v]) => s.replace(`{{${k}}}`, String(v)),
        String(value),
      )
    },
  }),
}))
function model(state: LocalModelState, error = ''): ReturnType<typeof useLocalModel> {
  return {
    state,
    error,
    supported: true,
    busy: false,
    start: vi.fn(),
    cancel: vi.fn(),
    remove: vi.fn(),
  }
}

describe('LocalModelCard', () => {
  it('tells the user where the model comes from and under which license', () => {
    render(<LocalModelCard model={model({ state: 'notDownloaded' })} />)
    expect(screen.getByText(zh.localModel.source)).toBeTruthy()
    expect(zh.localModel.source).toContain('Apache-2.0')
    expect(zh.localModel.source).toContain('Silero VAD')
  })
  it('shows download, progress and stages', () => {
    const m = model({ state: 'notDownloaded' })
    const view = render(<LocalModelCard model={m} />)
    fireEvent.click(screen.getByRole('button', { name: '下载' }))
    expect(m.start).toHaveBeenCalledOnce()
    view.rerender(
      <LocalModelCard
        model={model({
          state: 'downloading',
          stage: 'vad',
          downloaded: 50000000,
          total: 100000000,
        })}
      />,
    )
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '50')
    expect(screen.getByText('下载语音检测')).toBeInTheDocument()
    expect(screen.getByText('已下载 50.0 / 100.0 MB')).toBeInTheDocument()
  })
  it('requires two clicks to delete and lets the user cancel', () => {
    const m = model({ state: 'ready' })
    render(<LocalModelCard model={m} />)
    fireEvent.click(screen.getByRole('button', { name: '删除' }))
    expect(m.remove).not.toHaveBeenCalled()
    fireEvent.click(screen.getByRole('button', { name: '取消' }))
    fireEvent.click(screen.getByRole('button', { name: '删除' }))
    fireEvent.click(screen.getByRole('button', { name: '确认删除（需重新下载 880 MB）' }))
    expect(m.remove).toHaveBeenCalledOnce()
  })
  it.each([
    ['checksum mismatch', '下载的文件不完整或被改动，请重新下载'],
    ['not enough disk space', '磁盘空间不足'],
    ['HTTP 500', '网络连接失败，请检查网络后重试'],
    ['already downloading', '已经在下载中'],
    ['mirror must be HTTPS', '备用下载地址必须是 https:// 开头的地址'],
    ['unexpected reason', '下载失败'],
  ])('maps %s to a short message', (reason, message) => {
    render(<LocalModelCard model={model({ state: 'failed', reason })} />)
    expect(screen.getByRole('alert')).toHaveTextContent(message)
    if (reason === 'unexpected reason') expect(screen.getByRole('alert')).toHaveTextContent(reason)
    expect(screen.getByRole('button', { name: '重新下载' })).toBeInTheDocument()
  })

  it('describes FireRedASR2 with its own texts, including the missing punctuation', () => {
    render(<LocalModelCard variant="firered" model={model({ state: 'notDownloaded' })} />)
    expect(screen.getByText(zh.localModel.firered.title)).toBeTruthy()
    expect(screen.queryByText(zh.localModel.title)).toBeNull()
    expect(zh.localModel.firered.description).toContain('标点')
    expect(zh.localModel.firered.source).toContain('Apache-2.0')
    expect(zh.localModel.firered.source).toContain('Silero VAD')
  })

  it('offers a downloaded model for use, and marks the one in use', () => {
    const onSelect = vi.fn()
    const { rerender } = render(
      <LocalModelCard
        variant="firered"
        model={model({ state: 'ready' })}
        selected={false}
        onSelect={onSelect}
      />,
    )
    fireEvent.click(screen.getByRole('button', { name: zh.localModel.use }))
    expect(onSelect).toHaveBeenCalledOnce()
    rerender(
      <LocalModelCard
        variant="firered"
        model={model({ state: 'ready' })}
        selected
        onSelect={onSelect}
      />,
    )
    expect(screen.queryByRole('button', { name: zh.localModel.use })).toBeNull()
    expect(screen.getByText(zh.localModel.inUse)).toBeTruthy()
  })

  it('does not offer a model that is not downloaded', () => {
    render(
      <LocalModelCard
        model={model({ state: 'notDownloaded' })}
        selected={false}
        onSelect={vi.fn()}
      />,
    )
    expect(screen.queryByRole('button', { name: zh.localModel.use })).toBeNull()
  })
})
