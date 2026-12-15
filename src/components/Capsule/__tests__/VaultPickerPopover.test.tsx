import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { VaultPickerPopover } from '../VaultPickerPopover'
import { useAppStore } from '../../../stores/appStore'
import { dismissVaultPicker, fillVaultEntry, vaultTypeRawText } from '../../../lib/tauri'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, string>) =>
      params?.text ? `${key}:${params.text}` : key,
  }),
}))

vi.mock('../../../lib/tauri', () => ({
  fillVaultEntry: vi.fn().mockResolvedValue(undefined),
  vaultTypeRawText: vi.fn().mockResolvedValue(undefined),
  dismissVaultPicker: vi.fn().mockResolvedValue(undefined),
}))

describe('VaultPickerPopover', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useAppStore.setState({ vaultPicker: null })
  })

  afterEach(cleanup)

  it('renders account entries and fills the chosen username on click', async () => {
    useAppStore.setState({
      vaultPicker: {
        session_id: 11,
        kind: 'username',
        raw_text: '我的账号',
        query: null,
        items: [
          {
            id: 1,
            label: 'GitHub 个人',
            username: 'me@example.com',
            has_password: true,
            domain: 'github.com',
            pinned: true,
            match_reason: 'current_app',
          },
          {
            id: 2,
            label: '公司邮箱',
            username: 'work@corp.example',
            has_password: true,
            domain: 'mail.corp.example',
            pinned: false,
            match_reason: null,
          },
        ],
      },
    })

    render(<VaultPickerPopover />)
    expect(screen.getByText('vault.picker.accountTitle')).toBeInTheDocument()
    expect(screen.getByText('vault.picker.matchCurrentApp')).toBeInTheDocument()
    expect(screen.getByText('me@example.com')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /GitHub 个人/ }))

    await waitFor(() => {
      expect(fillVaultEntry).toHaveBeenCalledWith(11, 1, 'username')
    })
    expect(useAppStore.getState().vaultPicker).toBeNull()
  })

  it('masks passwords in password mode and triggers password fill on click', async () => {
    useAppStore.setState({
      vaultPicker: {
        session_id: 12,
        kind: 'password',
        raw_text: '我的密码',
        query: 'github',
        items: [
          {
            id: 1,
            label: 'GitHub 个人',
            username: 'me@example.com',
            has_password: true,
            domain: 'github.com',
            pinned: false,
            match_reason: 'recent_account',
          },
        ],
      },
    })

    render(<VaultPickerPopover />)
    expect(screen.getByText('vault.picker.passwordTitle')).toBeInTheDocument()
    expect(screen.getByText('vault.picker.matchRecentAccount')).toBeInTheDocument()
    expect(screen.getByText('me@example.com · ••••••••')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: /GitHub 个人/ }))
    await waitFor(() => {
      expect(fillVaultEntry).toHaveBeenCalledWith(12, 1, 'password')
    })
  })

  it('supports typing the literal spoken phrase via the escape hatch', async () => {
    useAppStore.setState({
      vaultPicker: {
        session_id: 13,
        kind: 'username',
        raw_text: '我的账号',
        query: null,
        items: [],
      },
    })

    render(<VaultPickerPopover />)
    expect(screen.getByText('vault.picker.emptyAccounts')).toBeInTheDocument()

    fireEvent.click(screen.getByRole('button', { name: 'vault.picker.typeOriginal:我的账号' }))
    await waitFor(() => {
      expect(vaultTypeRawText).toHaveBeenCalledWith(13)
    })
    expect(useAppStore.getState().vaultPicker).toBeNull()
  })

  it('dismisses cleanly when the close button is clicked', async () => {
    useAppStore.setState({
      vaultPicker: {
        session_id: 14,
        kind: 'username',
        raw_text: '我的账号',
        query: null,
        items: [],
      },
    })

    render(<VaultPickerPopover />)
    fireEvent.click(screen.getByRole('button', { name: 'common.close' }))
    await waitFor(() => {
      expect(dismissVaultPicker).toHaveBeenCalledWith(14)
    })
    expect(useAppStore.getState().vaultPicker).toBeNull()
  })

  it('anchors its upward reveal transform origin to bottom-left or bottom-right by alignment', () => {
    useAppStore.setState({
      vaultPicker: {
        session_id: 15,
        kind: 'username',
        raw_text: '我的账号',
        query: null,
        items: [],
      },
    })

    const { rerender } = render(<VaultPickerPopover align="right" />)
    const dialogRight = screen.getByRole('dialog')
    expect(dialogRight).toHaveAttribute('data-align', 'right')
    expect(dialogRight.style.transformOrigin).toBe('bottom left')
    expect(dialogRight.className).toContain('max-h-full')

    rerender(<VaultPickerPopover align="left" />)
    const dialogLeft = screen.getByRole('dialog')
    expect(dialogLeft).toHaveAttribute('data-align', 'left')
    expect(dialogLeft.style.transformOrigin).toBe('bottom right')
  })
})
