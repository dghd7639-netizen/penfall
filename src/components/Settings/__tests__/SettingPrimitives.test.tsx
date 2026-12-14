import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import {
  Kbd,
  PageHeader,
  SettingCard,
  SettingRow,
  StatusDot,
  UnifiedTopBar,
} from '../shared/SettingPrimitives'
import { Toggle } from '../shared/Toggle'

afterEach(cleanup)

describe('SettingPrimitives & Toggle', () => {
  it('renders UnifiedTopBar with title, meta and right slot', () => {
    render(
      <UnifiedTopBar
        title="首页"
        meta={<span>本地听写就绪</span>}
        right={<button type="button">改快捷键</button>}
      />,
    )
    expect(screen.getByRole('heading', { name: '首页' })).toBeInTheDocument()
    expect(screen.getByText('本地听写就绪')).toBeInTheDocument()
    expect(screen.getByRole('button', { name: '改快捷键' })).toBeInTheDocument()
  })

  it('toggles UnifiedTopBar bottom hairline based on scrolled prop', () => {
    const { rerender } = render(<UnifiedTopBar title="首页" scrolled={false} />)
    const header = screen.getByRole('banner')
    expect(header.className).toContain('border-transparent')

    rerender(<UnifiedTopBar title="首页" scrolled={true} />)
    expect(header.className).toContain('border-border')
  })

  it('renders PageHeader with title, description and right slot', () => {
    render(
      <PageHeader
        title="润色与翻译"
        description="决定识别出的口语如何整理"
        right={<span>已自动保存</span>}
      />,
    )
    expect(screen.getByRole('heading', { name: '润色与翻译' })).toBeInTheDocument()
    expect(screen.getByText('决定识别出的口语如何整理')).toBeInTheDocument()
    expect(screen.getByText('已自动保存')).toBeInTheDocument()
  })

  it('renders SettingCard with multiple SettingRows and Kbd', () => {
    render(
      <SettingCard title="快捷键">
        <SettingRow title="开始听写" description="按下开始说话">
          <Kbd>Fn</Kbd>
        </SettingRow>
      </SettingCard>,
    )
    expect(screen.getByText('快捷键')).toBeInTheDocument()
    expect(screen.getByText('开始听写')).toBeInTheDocument()
    expect(screen.getByText('Fn').tagName).toBe('KBD')
  })

  it('renders high-contrast Toggle using accent surface when checked', () => {
    const onChange = vi.fn()
    render(<Toggle checked={true} onChange={onChange} label="AI 整理听写" />)
    const sw = screen.getByRole('switch', { name: 'AI 整理听写' })
    expect(sw).toHaveAttribute('aria-checked', 'true')
    expect(sw.className).toContain('bg-accent')
    fireEvent.click(sw)
    expect(onChange).toHaveBeenCalledWith(false)
  })

  it('renders StatusDot tones', () => {
    const { container } = render(<StatusDot tone="ok" />)
    expect(container.firstElementChild?.className).toContain('bg-success')
  })
})
