import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import { SelectMenu } from '../shared/SelectMenu'

afterEach(cleanup)

const OPTIONS = [
  { value: 'zh', label: '简体中文' },
  { value: 'en', label: 'English' },
  { value: 'ja', label: '日本語' },
]

describe('SelectMenu', () => {
  it('renders current label in combobox trigger and opens floating listbox on click', () => {
    const onChange = vi.fn()
    render(<SelectMenu ariaLabel="界面语言" value="zh" options={OPTIONS} onChange={onChange} />)

    const trigger = screen.getByRole('combobox', { name: '界面语言' })
    expect(trigger).toHaveTextContent('简体中文')
    expect(trigger).toHaveAttribute('aria-expanded', 'false')

    fireEvent.click(trigger)
    expect(trigger).toHaveAttribute('aria-expanded', 'true')
    expect(screen.getByRole('listbox', { name: '界面语言' })).toBeInTheDocument()
    expect(screen.getByRole('option', { name: '简体中文' })).toHaveAttribute(
      'aria-selected',
      'true',
    )

    fireEvent.click(screen.getByRole('option', { name: 'English' }))
    expect(onChange).toHaveBeenCalledWith('en')
    expect(screen.queryByRole('listbox')).toBeNull()
  })

  it('supports Escape dismissal and keyboard ArrowDown + Enter selection', () => {
    const onChange = vi.fn()
    render(<SelectMenu ariaLabel="界面语言" value="zh" options={OPTIONS} onChange={onChange} />)

    const trigger = screen.getByRole('combobox', { name: '界面语言' })
    fireEvent.click(trigger)
    fireEvent.keyDown(window, { key: 'Escape' })
    expect(screen.queryByRole('listbox')).toBeNull()

    fireEvent.click(trigger)
    fireEvent.keyDown(window, { key: 'ArrowDown' })
    fireEvent.keyDown(window, { key: 'Enter' })
    expect(onChange).toHaveBeenCalledWith('en')
  })
})
