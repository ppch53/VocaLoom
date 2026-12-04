// Services → Network: global system proxy toggle (issue #869).
// When off, all reqwest requests connect directly — suited to lower-latency direct access for domestic models;
// realtime voice streams (WebSocket) and Less Computer subprocesses are unaffected by this toggle.
import { useTranslation } from 'react-i18next';
import { useHotkeySettings } from '../../state/HotkeySettingsContext';
import { Card } from '../_atoms';
import { SectionTitle, SettingRow, Toggle } from './shared';

export function NetworkSection({ mac = false }: { mac?: boolean } = {}) {
  const { t, i18n } = useTranslation();
  const { prefs, updatePrefs } = useHotkeySettings();
  if (!prefs) return null;

  return (
    <Card>
      <SectionTitle>{t('settings.network.title')}</SectionTitle>
      <SettingRow
        label={t('settings.network.useSystemProxyLabel')}
        desc={mac
          ? (i18n.resolvedLanguage?.startsWith('zh')
              ? '开启时请求跟随系统代理。关闭后请求直连，可能影响 GitHub 登录和更新。实时语音流不受影响。'
              : 'Requests use the system proxy when enabled and connect directly otherwise. Turning it off can affect GitHub sign-in and updates. Real-time voice streams are unaffected.')
          : t('settings.network.useSystemProxyDesc')}
      >
        <Toggle
          on={prefs.useSystemProxy}
          onToggle={(next) => void updatePrefs((current) => ({ ...current, useSystemProxy: next }))}
        />
      </SettingRow>
    </Card>
  );
}
