import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Btn } from '../../../src/pages/_atoms';
import { openAndroidKeyboardSettings } from '../lib/androidIpc';

export function AndroidVoiceKeyboardSettings() {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);
  return (
    <div style={{ display: 'grid', gap: 8, justifyItems: 'start' }}>
      <Btn
        size="sm"
        icon="keyboard"
        style={{ minHeight: 44 }}
        onClick={() => {
          setFailed(false);
          void openAndroidKeyboardSettings().catch(() => setFailed(true));
        }}
      >
        {t('settings.inputMethod.openVoiceKeyboard')}
      </Btn>
      {failed && <p role="alert">{t('common.operationFailed')}</p>}
    </div>
  );
}
