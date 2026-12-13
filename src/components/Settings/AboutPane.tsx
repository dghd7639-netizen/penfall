import { useTranslation } from 'react-i18next'
import { ExternalLink } from 'lucide-react'
import { openUrl } from '@tauri-apps/plugin-opener'
import { APP_NAME, APP_VERSION, APP_REPO_URL } from '../../lib/constants'
import { BrandMark } from '../BrandMark'
import { SettingCard, SettingRow } from './shared/SettingPrimitives'

export function AboutPane() {
  const { t } = useTranslation()

  return (
    <div className="space-y-5 text-[13px]">
      <SettingCard>
        <div className="px-5 py-6 flex items-center gap-4">
          <BrandMark size={52} className="shrink-0" />
          <div className="min-w-0">
            <div className="flex items-baseline gap-2">
              <h3 className="text-[18px] font-semibold text-text-primary tracking-tight">
                {APP_NAME}
              </h3>
              <span className="text-[12px] font-mono text-text-tertiary">{APP_VERSION}</span>
            </div>
            <p className="text-[12.5px] text-text-secondary mt-1 leading-relaxed">
              {t('settings.aboutDescription')}
            </p>
          </div>
        </div>
        <div className="px-5 py-3 bg-bg-secondary/35 text-[12px] text-text-tertiary leading-relaxed">
          基于 OpenTypeless（MIT）二次开发。原作者版权声明和第三方许可请参阅随应用附带的许可文件。
        </div>
      </SettingCard>

      <SettingCard title={t('settings.openSource')}>
        <SettingRow title={t('settings.license')}>
          <span className="text-[12.5px] text-text-secondary">{t('settings.mit')}</span>
        </SettingRow>
        <SettingRow title={t('settings.github')}>
          <button
            type="button"
            onClick={() => openUrl(APP_REPO_URL)}
            className="inline-flex items-center gap-1 border-none bg-transparent p-0 text-[12.5px] font-medium text-text-primary hover:underline cursor-pointer"
          >
            {t('settings.view')} <ExternalLink size={12} />
          </button>
        </SettingRow>
        <SettingRow title={t('settings.framework')}>
          <span className="text-[12.5px] text-text-secondary">{t('settings.tauriReact')}</span>
        </SettingRow>
      </SettingCard>
    </div>
  )
}
