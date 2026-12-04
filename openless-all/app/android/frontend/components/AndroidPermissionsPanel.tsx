import { useCallback, useEffect, useState, type CSSProperties } from 'react';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import { Icon } from '../../../src/components/Icon';
import { Btn, Pill } from '../../../src/pages/_atoms';
import { SettingRow } from '../../../src/pages/settings/shared';
import { useLayoutStack, useConservativeLayout } from '../../../src/lib/useMobileLayout';
import {
  getAndroidAccessibilityStatus,
  getAndroidShizukuStatus,
  openShizukuApp,
  recoverAndroidAccessibility,
  requestAndroidAccessibilityPermission,
  requestAndroidShizukuPermission,
} from '../lib/androidIpc';
import type { AndroidAccessibilityStatus, AndroidShizukuStatus } from '../lib/androidTypes';

export function AndroidPermissionsPanel({ mode }: { mode: 'accessibility' | 'shizuku' }) {
  const { t } = useTranslation();
  const baseLayoutStack = useLayoutStack();
  const conservative = useConservativeLayout();
  const layoutStack = baseLayoutStack || conservative;
  const [androidAccessibility, setAndroidAccessibility] =
    useState<AndroidAccessibilityStatus | null>(null);
  const [androidShizuku, setAndroidShizuku] = useState<AndroidShizukuStatus | null>(null);
  const [shizukuRecoveryMessageKey, setShizukuRecoveryMessageKey] = useState<string | null>(null);
  const [shizukuActionMessageKey, setShizukuActionMessageKey] = useState<string | null>(null);
  const [shizukuRecoveryPending, setShizukuRecoveryPending] = useState(false);
  const showAccessibility = mode === 'accessibility';

  const refreshAndroid = useCallback(async () => {
    if (showAccessibility) {
      await getAndroidAccessibilityStatus().then(setAndroidAccessibility).catch(() => {});
      return;
    }
    const shizuku = await getAndroidShizukuStatus().catch(() => null);
    if (!shizuku) return;
    setAndroidShizuku(shizuku);
    if (shizuku.accessibility.operational) setShizukuRecoveryMessageKey(null);
    if (shizuku.lastPermissionMessageKey) setShizukuActionMessageKey(null);
  }, [showAccessibility]);

  const handleRecoverAccessibility = async () => {
    if (shizukuRecoveryPending) return;
    const confirmed = window.confirm(t('settings.permissions.androidShizukuRecoverConfirm'));
    if (!confirmed) return;
    setShizukuActionMessageKey(null);
    setShizukuRecoveryPending(true);
    try {
      const result = await recoverAndroidAccessibility(true);
      setShizukuRecoveryMessageKey(result.messageKey);
      await refreshAndroid();
    } finally {
      setShizukuRecoveryPending(false);
    }
  };

  const shizukuDisplayMessageKey =
    androidShizuku?.lastPermissionMessageKey ??
    shizukuRecoveryMessageKey ??
    shizukuActionMessageKey ??
    androidShizuku?.messageKey ??
    null;

  useEffect(() => {
    void refreshAndroid();
    const onVisible = () => {
      if (document.visibilityState === 'visible') void refreshAndroid();
    };
    const timer = showAccessibility ? undefined : window.setInterval(onVisible, 3000);
    document.addEventListener('visibilitychange', onVisible);
    window.addEventListener('focus', onVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
      window.removeEventListener('focus', onVisible);
    };
  }, [refreshAndroid, showAccessibility]);

  const rowJustify = layoutStack ? 'flex-start' : 'flex-end';
  const colAlign = layoutStack ? 'stretch' : 'flex-end';
  const hintAlign = layoutStack ? 'left' : 'right';
  const hintMaxWidth = layoutStack ? undefined : 300;
  const hintMaxWidthSm = layoutStack ? undefined : 220;
  const actionRowStyle: CSSProperties = {
    display: 'flex',
    flexDirection: conservative ? 'column' : 'row',
    gap: 8,
    alignItems: conservative ? 'flex-start' : layoutStack ? 'flex-start' : 'center',
    justifyContent: rowJustify,
    width: '100%',
    flexWrap: conservative ? 'nowrap' : 'wrap',
    minWidth: 0,
  };

  return (
    <>
      {showAccessibility && (
        <SettingRow label={t('settings.permissions.androidAccessibilityLabel')}>
          <div
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 6,
              alignItems: colAlign,
              width: '100%',
              minWidth: 0,
            }}
          >
            <div className="ol-flex-row" style={actionRowStyle}>
              {resolveAccessibilityMessage(t, androidAccessibility?.messageKey) && (
                <span
                  style={{
                    fontSize: 11.5,
                    color: 'var(--ol-ink-4)',
                    maxWidth: hintMaxWidthSm,
                    textAlign: hintAlign,
                  }}
                >
                  {resolveAccessibilityMessage(t, androidAccessibility?.messageKey)}
                </span>
              )}
              <AndroidAccessibilityStatusPill status={androidAccessibility} />
              {(!androidAccessibility?.enabled || androidAccessibility?.operational === false) && (
                <Btn
                  variant="ghost"
                  style={{ minHeight: 44, whiteSpace: 'normal' }}
                  size="md"
                  onClick={() => {
                    void requestAndroidAccessibilityPermission().then(refreshAndroid);
                  }}
                >
                  {t('settings.permissions.openSystem')}
                </Btn>
              )}
            </div>
            <span
              style={{
                fontSize: 11,
                color: 'var(--ol-ink-4)',
                maxWidth: hintMaxWidth,
                textAlign: hintAlign,
              }}
            >
              {t('settings.permissions.androidVoiceKeyboardAccessibility')}
            </span>
          </div>
        </SettingRow>
      )}
      {!showAccessibility && (
        <SettingRow label={t('settings.permissions.androidShizukuLabel')}>
          <div
            style={{
              display: 'flex',
              flexDirection: 'column',
              gap: 6,
              alignItems: colAlign,
              width: '100%',
              minWidth: 0,
            }}
          >
            <div className="ol-flex-row" style={actionRowStyle}>
              {resolveShizukuMessage(t, shizukuDisplayMessageKey) && (
                <span
                  style={{
                    fontSize: 11.5,
                    color: 'var(--ol-ink-4)',
                    maxWidth: hintMaxWidthSm,
                    textAlign: hintAlign,
                  }}
                >
                  {resolveShizukuMessage(t, shizukuDisplayMessageKey)}
                </span>
              )}
              <AndroidShizukuStatusPill status={androidShizuku} />
              {(androidShizuku?.state === 'notInstalled' ||
                androidShizuku?.state === 'notRunning' ||
                androidShizuku?.state === 'binderDead') && (
                <Btn
                  variant="ghost"
                  style={{ minHeight: 44, whiteSpace: 'normal' }}
                  size="md"
                  onClick={() => {
                    setShizukuRecoveryMessageKey(null);
                    setShizukuActionMessageKey(null);
                    void openShizukuApp().then((result) => {
                      if (!result.launched) {
                        setShizukuActionMessageKey(result.messageKey);
                      }
                      return refreshAndroid();
                    });
                  }}
                >
                  {t('settings.permissions.androidShizukuOpenApp')}
                </Btn>
              )}
              {androidShizuku?.state === 'notAuthorized' && (
                <Btn
                  variant="ghost"
                  style={{ minHeight: 44, whiteSpace: 'normal' }}
                  size="md"
                  onClick={() => {
                    setShizukuRecoveryMessageKey(null);
                    setShizukuActionMessageKey(null);
                    void requestAndroidShizukuPermission().then((result) => {
                      if (!result.launched) {
                        setShizukuActionMessageKey(result.messageKey);
                      }
                      return refreshAndroid();
                    });
                  }}
                >
                  {t('settings.permissions.androidShizukuRequestPermission')}
                </Btn>
              )}
              {androidShizuku?.state === 'authorized' &&
                !androidShizuku.accessibility.operational && (
                  <Btn
                    variant="ghost"
                  style={{ minHeight: 44, whiteSpace: 'normal' }}
                    size="md"
                    disabled={shizukuRecoveryPending}
                    onClick={() => {
                      void handleRecoverAccessibility();
                    }}
                  >
                    {shizukuRecoveryPending
                      ? t('settings.permissions.checking')
                      : t('settings.permissions.androidShizukuRecover')}
                  </Btn>
                )}
              {shizukuRecoveryMessageKey &&
                androidShizuku?.state === 'authorized' &&
                !androidShizuku.accessibility.operational &&
                (shizukuRecoveryMessageKey === 'partial_rollback' ||
                  shizukuRecoveryMessageKey === 'manual_required' ||
                  shizukuRecoveryMessageKey === 'oem_rollback' ||
                  shizukuRecoveryMessageKey === 'concurrent_change') && (
                  <Btn
                    variant="ghost"
                  style={{ minHeight: 44, whiteSpace: 'normal' }}
                    size="md"
                    onClick={() => {
                      void requestAndroidAccessibilityPermission().then(refreshAndroid);
                    }}
                  >
                    {t('settings.permissions.openSystem')}
                  </Btn>
                )}
            </div>
            {androidShizuku?.state === 'authorized' && (
              <span
                style={{
                  fontSize: 11,
                  color: 'var(--ol-ink-4)',
                  maxWidth: hintMaxWidth,
                  textAlign: hintAlign,
                }}
              >
                {androidShizuku.accessibility.operational
                  ? t('settings.permissions.androidShizukuAccessibilityOperational')
                  : t('settings.permissions.androidShizukuAccessibilityRegistered', {
                      registered: androidShizuku.accessibility.registered
                        ? t('settings.permissions.androidShizukuYes')
                        : t('settings.permissions.androidShizukuNo'),
                      operational: androidShizuku.accessibility.operational
                        ? t('settings.permissions.androidShizukuYes')
                        : t('settings.permissions.androidShizukuNo'),
                    })}
              </span>
            )}
            <span
              style={{
                fontSize: 11,
                color: 'var(--ol-ink-4)',
                maxWidth: hintMaxWidth,
                textAlign: hintAlign,
              }}
            >
              {t('settings.permissions.androidShizukuHint')}
            </span>
          </div>
        </SettingRow>
      )}
    </>
  );
}

function AndroidAccessibilityStatusPill({ status }: { status: AndroidAccessibilityStatus | null }) {
  const { t } = useTranslation();
  if (!status) return <Pill tone="default">{t('settings.permissions.checking')}</Pill>;
  if (status.enabled && status.operational === false) {
    return <Pill tone="outline">{t('settings.permissions.androidAccessibilityGrantedStale')}</Pill>;
  }
  if (status.enabled) {
    return (
      <Pill tone="ok">
        <Icon name="check" size={11} />
        {t('settings.permissions.granted')}
      </Pill>
    );
  }
  return <Pill tone="outline">{t('settings.permissions.denied')}</Pill>;
}

function resolveShizukuMessage(t: TFunction, key: string | null | undefined): string {
  if (!key) return '';
  return t(`settings.permissions.androidShizukuMessages.${key}`, { defaultValue: key });
}

function resolveAccessibilityMessage(t: TFunction, key: string | null | undefined): string {
  if (!key) return '';
  return t(`settings.permissions.androidAccessibilityMessages.${key}`, { defaultValue: '' });
}

function AndroidShizukuStatusPill({ status }: { status: AndroidShizukuStatus | null }) {
  const { t } = useTranslation();
  if (!status) return <Pill tone="default">{t('settings.permissions.checking')}</Pill>;
  const labelKey = `settings.permissions.androidShizukuState.${status.state}` as const;
  if (status.state === 'authorized') {
    return (
      <Pill tone="ok">
        <Icon name="check" size={11} />
        {t(labelKey)}
      </Pill>
    );
  }
  if (status.state === 'notAndroid') {
    return <Pill tone="default">{t(labelKey)}</Pill>;
  }
  return <Pill tone="outline">{t(labelKey)}</Pill>;
}
