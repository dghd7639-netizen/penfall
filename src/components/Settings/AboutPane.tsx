import { useTranslation } from 'react-i18next'
import { ExternalLink } from 'lucide-react'
import { openUrl } from '@tauri-apps/plugin-opener'
import { APP_NAME, APP_VERSION, APP_REPO_URL } from '../../lib/constants'
import { BrandMark } from '../BrandMark'
import { SettingCard, SettingRow } from './shared/SettingPrimitives'

export function AboutPane() {
  const { t } = useTranslation()

  return (
    <div className="space-y-4 text-[13px]">
      <SettingCard surface="tonal">
        <div className="px-4 py-4 flex items-center gap-3.5">
          <BrandMark size={44} className="shrink-0" />
          <div className="min-w-0">
            <div className="flex items-baseline gap-2">
              <h3 className="text-[16px] font-semibold text-text-primary tracking-tight">
                {APP_NAME}
              </h3>
              <span className="text-[11.5px] font-mono text-text-tertiary">{APP_VERSION}</span>
            </div>
            <p className="text-[12px] text-text-secondary mt-0.5 leading-relaxed">
              {t('settings.aboutDescription')}
            </p>
          </div>
        </div>
        <div className="px-4 py-2.5 border-t border-border text-[11.5px] text-text-tertiary leading-relaxed">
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
