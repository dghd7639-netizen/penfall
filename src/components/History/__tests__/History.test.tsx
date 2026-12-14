import React from 'react'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useAppStore, type HistoryEntry } from '../../../stores/appStore'
import {
  addCorrectionRule,
  clearHistory,
  deleteHistoryEntry,
  getCorrectionRules,
} from '../../../lib/tauri'
import { FOCUS_SEARCH_EVENT } from '../../MainLayout'
import { History } from '../index'

vi.mock('framer-motion', () => ({
  AnimatePresence: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  motion: new Proxy(
    {},
    {
      get:
        (_target, tag: string) =>
        ({ children, ...props }: React.HTMLAttributes<HTMLElement>) =>
          React.createElement(tag, props, children),
    },
  ),
}))

vi.mock('react-i18next', () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}))

vi.mock('../../../lib/tauri', () => ({
  addCorrectionRule: vi.fn().mockResolvedValue(undefined),
  clearHistory: vi.fn().mockResolvedValue(undefined),
  deleteHistoryEntry: vi.fn().mockResolvedValue(true),
  getCorrectionRules: vi.fn().mockResolvedValue([]),
}))

const entry: HistoryEntry = {
  id: 1,
  created_at: new Date().toISOString(),
  context_profile_id: 'chat.slack',
  context_label: 'Slack',
  context_icon_key: 'slack',
  context_family: 'work_chat',
  browser_access_status: 'not_applicable',
  provider_kind: 'local',
  raw_text: 'open type less',
  polished_text: 'OpenTypeless',
  language: 'en',
  duration_ms: 1000,
  active_scene_id: null,
  active_scene_source: null,
  active_scene_name: null,
  active_scene_prompt_chars: null,
  active_scene_prompt_truncated: false,
  output_status: null,
  output_error: null,
}

describe('History', () => {
  beforeEach(() => {
    useAppStore.setState({ history: [entry], correctionRules: [] })
    vi.clearAllMocks()
    vi.mocked(addCorrectionRule).mockResolvedValue(undefined)
    vi.mocked(getCorrectionRules).mockResolvedValue([
      { id: 2, pattern: 'open type less', replacement: 'OpenTypeless', enabled: true },
    ])
  })

  afterEach(() => {
    cleanup()
    vi.unstubAllGlobals()
    useAppStore.setState(useAppStore.getInitialState())
  })

  it('can reveal and copy the original transcript while keeping the usual copy action', async () => {
    const raw = '嗯，周四。\n不对，是周五。'
    const result = '是周五。'
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    useAppStore.setState({ history: [{ ...entry, raw_text: raw, polished_text: result }] })
    render(<History />)

    const toggle = screen.getByText('history.viewOriginal')
    const original = screen.getByText(raw, { normalizer: (text) => text })
    expect(original).not.toBeVisible()
    fireEvent.click(toggle)
    expect(original).toBeVisible()
    expect(screen.getByText(result)).toBeVisible()
    fireEvent.click(toggle)
    expect(original).not.toBeVisible()
    fireEvent.click(toggle)
    fireEvent.click(screen.getByRole('button', { name: 'history.copyOriginal' }))
    expect(writeText).toHaveBeenLastCalledWith(raw)
    expect(await screen.findByText('history.copied')).toBeVisible()
    fireEvent.click(screen.getByRole('button', { name: `Copy text: ${result}` }))
    expect(writeText).toHaveBeenLastCalledWith(result)
  })

  it.each([entry.polished_text, '', '  '])('omits the original control for %j', (raw) => {
    useAppStore.setState({ history: [{ ...entry, raw_text: raw }] })
    render(<History />)
    expect(screen.queryByText('history.viewOriginal')).toBeNull()
    expect(screen.queryByText('history.copyOriginal')).toBeNull()
  })

  it('does not infer a correction until the user explicitly opens and saves it', async () => {
    render(<History />)
    expect(addCorrectionRule).not.toHaveBeenCalled()

    const menuButton = screen.getByRole('button', { name: 'history.moreActions' })
    fireEvent.click(menuButton)
    fireEvent.click(screen.getByRole('menuitem', { name: 'history.createCorrection' }))

    const dialog = screen.getByRole('dialog', { name: 'history.createCorrection' })
    expect(dialog).toBeInTheDocument()
    expect(screen.getByLabelText('dictionary.wrongPhrase')).toHaveValue('open type less')
    expect(screen.getByLabelText('dictionary.correctPhrase')).toHaveValue('OpenTypeless')
    expect(addCorrectionRule).not.toHaveBeenCalled()

    fireEvent.click(screen.getByRole('button', { name: 'history.saveCorrection' }))
    await waitFor(() => {
      expect(addCorrectionRule).toHaveBeenCalledWith('open type less', 'OpenTypeless')
      expect(getCorrectionRules).toHaveBeenCalled()
      expect(useAppStore.getState().correctionRules).toHaveLength(1)
    })
  })

  it('leaves fields empty instead of truncating an overlong history source', () => {
    useAppStore.setState({
      history: [{ ...entry, raw_text: 'x'.repeat(121), polished_text: 'y'.repeat(121) }],
    })
    render(<History />)

    fireEvent.click(screen.getByRole('button', { name: 'history.moreActions' }))
    fireEvent.click(screen.getByRole('menuitem', { name: 'history.createCorrection' }))

    expect(screen.getByLabelText('dictionary.wrongPhrase')).toHaveValue('')
    expect(screen.getByLabelText('dictionary.correctPhrase')).toHaveValue('')
    expect(screen.getByLabelText('dictionary.wrongPhrase')).toHaveFocus()
  })

  it('closes the row menu on Escape and restores its trigger focus', async () => {
    render(<History />)
    const menuButton = screen.getByRole('button', { name: 'history.moreActions' })

    fireEvent.click(menuButton)
    expect(screen.getByRole('menu')).toBeInTheDocument()
    fireEvent.keyDown(window, { key: 'Escape' })

    expect(screen.queryByRole('menu')).toBeNull()
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'history.moreActions' })).toHaveFocus(),
    )
  })

  it('clears history through an in-app confirmation instead of window.confirm', async () => {
    const confirmSpy = vi.spyOn(window, 'confirm')
    render(<History />)

    fireEvent.click(screen.getByRole('button', { name: 'history.clearAll' }))
    expect(confirmSpy).not.toHaveBeenCalled()
    expect(screen.getByText('history.clearConfirm')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: 'history.confirmClear' }))

    await waitFor(() => {
      expect(clearHistory).toHaveBeenCalled()
      expect(useAppStore.getState().history).toEqual([])
    })
    confirmSpy.mockRestore()
  })

  it('filters entries by polished and issues tabs and deletes a single entry', async () => {
    const plainEntry: HistoryEntry = {
      ...entry,
      id: 2,
      raw_text: 'plain sentence',
      polished_text: 'plain sentence',
      output_status: null,
    }
    const issueEntry: HistoryEntry = {
      ...entry,
      id: 3,
      raw_text: 'raw issue',
      polished_text: 'issue sentence',
      output_status: 'clipboard_fallback',
      output_error: 'Accessibility unavailable',
    }
    useAppStore.setState({ history: [entry, plainEntry, issueEntry] })
    render(<History />)

    fireEvent.click(screen.getByRole('tab', { name: /history\.filterPolished/ }))
    expect(screen.getByText('OpenTypeless')).toBeInTheDocument()
    expect(screen.getByText('issue sentence')).toBeInTheDocument()
    expect(screen.queryByText('plain sentence')).toBeNull()

    fireEvent.click(screen.getByRole('tab', { name: /history\.filterIssues/ }))
    expect(screen.getByText('issue sentence')).toBeInTheDocument()
    expect(screen.queryByText('OpenTypeless')).toBeNull()

    fireEvent.click(screen.getByRole('button', { name: 'history.moreActions' }))
    fireEvent.click(screen.getByRole('menuitem', { name: 'history.deleteEntry' }))

    await waitFor(() => {
      expect(deleteHistoryEntry).toHaveBeenCalledWith(3)
      expect(useAppStore.getState().history.map((item) => item.id)).toEqual([1, 2])
    })
  })

  it('focuses the search input when receiving the global focus-search event', () => {
    render(<History />)
    window.dispatchEvent(new CustomEvent(FOCUS_SEARCH_EVENT))
    expect(screen.getByPlaceholderText('history.searchPlaceholder')).toHaveFocus()
  })

  it('filters history entries by recognized application when multiple apps exist', () => {
    const orcaEntry: HistoryEntry = {
      ...entry,
      id: 2,
      context_profile_id: 'prompt.orca',
      context_label: 'Orca',
      context_icon_key: 'prompt-code',
      context_family: 'prompt_or_code',
      raw_text: 'fix the tests',
      polished_text: 'Fix the unit tests',
    }
    useAppStore.setState({ history: [entry, orcaEntry] })
    render(<History />)

    const appSelect = screen.getByRole('combobox', { name: 'history.filterByApp' })
    fireEvent.click(appSelect)
    fireEvent.click(screen.getByRole('option', { name: 'Orca (1)' }))

    expect(screen.getByText('Fix the unit tests')).toBeInTheDocument()
    expect(screen.queryByText('OpenTypeless')).toBeNull()
  })
})
