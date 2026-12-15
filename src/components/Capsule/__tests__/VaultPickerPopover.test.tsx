import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { VaultPickerPopover } from '../VaultPickerPopover'
import { useAppStore } from '../../../stores/appStore'
import {
  dismissVaultPicker,
  fillVaultEntry,
  setCapsulePointerTracking,
  vaultTypeRawText,
} from '../../../lib/tauri'

type PointerEventHandler = (event: { payload: { x: number; y: number; inside: boolean } }) => void
let pointerListener: PointerEventHandler | null = null

vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((eventName: string, handler: PointerEventHandler) => {
    if (eventName === 'capsule:pointer') {
      pointerListener = handler
    }
    return Promise.resolve(() => {
      if (eventName === 'capsule:pointer' && pointerListener === handler) {
        pointerListener = null
      }
    })
  }),
}))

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
  setCapsulePointerTracking: vi.fn().mockResolvedValue(undefined),
}))

describe('VaultPickerPopover', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    pointerListener = null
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

  it('tracks macOS capsule:pointer hover and press highlights repeatedly across sessions', async () => {
    const items = [
      {
        id: 1,
        label: '主账号',
        username: 'main@example.com',
        has_password: true,
        domain: '',
        pinned: false,
        match_reason: null,
      },
      {
        id: 2,
        label: '副账号',
        username: 'alt@example.com',
        has_password: true,
        domain: '',
        pinned: false,
        match_reason: null,
      },
    ]

    const originalElementFromPoint = document.elementFromPoint
    try {
      // Session 1
      useAppStore.setState({
        vaultPicker: {
          session_id: 21,
          kind: 'username',
          raw_text: '我的账号',
          query: null,
          items,
        },
      })
      const view1 = render(<VaultPickerPopover key={21} />)
      await waitFor(() => {
        expect(setCapsulePointerTracking).toHaveBeenCalledWith(true)
        expect(pointerListener).not.toBeNull()
      })

      const row1 = screen.getByRole('button', { name: /主账号/ })
      const row2 = screen.getByRole('button', { name: /副账号/ })
      document.elementFromPoint = vi.fn((x: number, y: number) =>
        x === 80 && y === 60 ? row1 : x === 80 && y === 120 ? row2 : null,
      )

      act(() => {
        pointerListener?.({ payload: { x: 80, y: 60, inside: true } })
      })
      expect(row1).toHaveAttribute('data-hovered', 'true')
      expect(row2).not.toHaveAttribute('data-hovered')

      act(() => {
        pointerListener?.({ payload: { x: 80, y: 120, inside: true } })
      })
      expect(row1).not.toHaveAttribute('data-hovered')
      expect(row2).toHaveAttribute('data-hovered', 'true')

      fireEvent.pointerDown(row2, { button: 0 })
      expect(row2).toHaveAttribute('data-pressed', 'true')
      fireEvent.pointerUp(window)
      expect(row2).not.toHaveAttribute('data-pressed')

      act(() => {
        pointerListener?.({ payload: { x: -1, y: -1, inside: false } })
      })
      expect(row2).not.toHaveAttribute('data-hovered')

      view1.unmount()
      await waitFor(() => {
        expect(setCapsulePointerTracking).toHaveBeenCalledWith(false)
      })

      // Session 2 (must work identically on subsequent popups!)
      vi.mocked(setCapsulePointerTracking).mockClear()
      useAppStore.setState({
        vaultPicker: {
          session_id: 22,
          kind: 'password',
          raw_text: '我的密码',
          query: null,
          items,
        },
      })
      render(<VaultPickerPopover key={22} />)
      await waitFor(() => {
        expect(setCapsulePointerTracking).toHaveBeenCalledWith(true)
        expect(pointerListener).not.toBeNull()
      })

      const secondRow1 = screen.getByRole('button', { name: /主账号/ })
      const secondRow2 = screen.getByRole('button', { name: /副账号/ })
      document.elementFromPoint = vi.fn((x: number, y: number) =>
        x === 80 && y === 60 ? secondRow1 : x === 80 && y === 120 ? secondRow2 : null,
      )

      act(() => {
        pointerListener?.({ payload: { x: 80, y: 120, inside: true } })
      })
      expect(secondRow2).toHaveAttribute('data-hovered', 'true')
      expect(secondRow1).not.toHaveAttribute('data-hovered')
    } finally {
      document.elementFromPoint = originalElementFromPoint
    }
  })
})
