import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { VaultPane } from '../VaultPane'
import { useAppStore } from '../../../stores/appStore'
import {
  createVaultEntry,
  deleteVaultEntry,
  listVaultEntries,
  revealVaultPassword,
  updateConfig,
} from '../../../lib/tauri'

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}))

vi.mock('../../toast-service', () => ({
  toast: Object.assign(vi.fn(), {
    success: vi.fn(),
    error: vi.fn(),
    info: vi.fn(),
  }),
}))

vi.mock('../../../lib/tauri', () => ({
  listVaultEntries: vi.fn(),
  createVaultEntry: vi.fn(),
  updateVaultEntry: vi.fn(),
  deleteVaultEntry: vi.fn().mockResolvedValue(undefined),
  revealVaultPassword: vi.fn(),
  updateConfig: vi.fn().mockResolvedValue(undefined),
  getConfig: vi.fn(),
  getHotkeyRegistrationError: vi.fn().mockResolvedValue(null),
}))

describe('VaultPane', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    useAppStore.setState({
      config: {
        ...useAppStore.getState().config,
        vault_enabled: true,
        vault_password_auth: 'none',
        vault_account_triggers: [],
        vault_password_triggers: [],
      },
      savedConfig: {
        ...useAppStore.getState().config,
        vault_enabled: true,
        vault_password_auth: 'none',
        vault_account_triggers: [],
        vault_password_triggers: [],
      },
    })
  })

  afterEach(cleanup)

  it('lists entries, reveals password on demand, creates a new entry, and deletes', async () => {
    const initial = [
      {
        id: 1,
        label: 'GitHub 个人',
        username: 'dev@example.com',
        has_password: true,
        domain: 'github.com',
        aliases: 'git',
        pinned: true,
        last_used_at: null,
        updated_at: '2026-12-14 00:00:00',
      },
    ]
    vi.mocked(listVaultEntries).mockResolvedValue(initial)
    vi.mocked(revealVaultPassword).mockResolvedValue('TopSecret!99')
    vi.mocked(createVaultEntry).mockResolvedValue({
      id: 2,
      label: '阿里云',
      username: 'ali@example.com',
      has_password: true,
      domain: 'aliyun.com',
      aliases: '',
      pinned: false,
      last_used_at: null,
      updated_at: '2026-12-14 00:01:00',
    })

    render(<VaultPane />)

    expect(await screen.findByText('GitHub 个人')).toBeInTheDocument()
    expect(screen.getByText('dev@example.com')).toBeInTheDocument()
    expect(screen.getByText('••••••••')).toBeInTheDocument()
    expect(screen.queryByText('TopSecret!99')).toBeNull()

    // Reveal password on demand
    fireEvent.click(screen.getByRole('button', { name: 'vault.showPassword' }))
    expect(await screen.findByText('TopSecret!99')).toBeInTheDocument()
    expect(revealVaultPassword).toHaveBeenCalledWith(1)

    // Create a new entry
    fireEvent.click(screen.getByRole('button', { name: 'vault.addEntry' }))
    fireEvent.change(screen.getByPlaceholderText('vault.fieldLabelPlaceholder'), {
      target: { value: '阿里云' },
    })
    fireEvent.change(screen.getByPlaceholderText('vault.fieldUsernamePlaceholder'), {
      target: { value: 'ali@example.com' },
    })
    fireEvent.change(screen.getByPlaceholderText('vault.fieldPasswordPlaceholder'), {
      target: { value: 'AliPass#1' },
    })
    fireEvent.change(screen.getByPlaceholderText('vault.fieldDomainPlaceholder'), {
      target: { value: 'aliyun.com' },
    })
    fireEvent.click(screen.getByRole('button', { name: 'common.save' }))

    await waitFor(() => {
      expect(createVaultEntry).toHaveBeenCalledWith({
        label: '阿里云',
        username: 'ali@example.com',
        password: 'AliPass#1',
        domain: 'aliyun.com',
        aliases: '',
        pinned: false,
      })
    })

    // Delete entry with confirmation
    fireEvent.click(screen.getByRole('button', { name: 'vault.delete GitHub 个人' }))
    fireEvent.click(screen.getByRole('button', { name: 'vault.delete' }))
    await waitFor(() => {
      expect(deleteVaultEntry).toHaveBeenCalledWith(1)
    })
  })

  it('persists vault_enabled and macOS vault_password_auth preferences', async () => {
    const originalPlatform = window.navigator.platform
    Object.defineProperty(window.navigator, 'platform', {
      value: 'MacIntel',
      configurable: true,
    })
    vi.mocked(listVaultEntries).mockResolvedValue([])

    try {
      render(<VaultPane />)
      await screen.findByText('vault.emptyState')

      fireEvent.click(screen.getByRole('button', { name: 'vault.authSession5m' }))
      await waitFor(() => {
        expect(useAppStore.getState().config.vault_password_auth).toBe('session_5m')
      })
      expect(updateConfig).toHaveBeenCalledWith(
        expect.objectContaining({ vault_password_auth: 'session_5m' }),
      )

      fireEvent.click(screen.getByRole('switch', { name: 'vault.enableVoiceTrigger' }))
      await waitFor(() => {
        expect(useAppStore.getState().config.vault_enabled).toBe(false)
      })
    } finally {
      Object.defineProperty(window.navigator, 'platform', {
        value: originalPlatform,
        configurable: true,
      })
    }
  })
})
