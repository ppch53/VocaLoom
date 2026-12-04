import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { setLocalePreference, SUPPORTED_LOCALES, type SupportedLocale } from '../i18n';
import {
  deferPostGuidePrompts,
  newGuideProgress,
  readGuideProgress,
  saveGuideProgress,
  setDesktopOnboardingFinished,
} from '../lib/desktopOnboarding';
import {
  checkAccessibilityPermission,
  checkMicrophonePermission,
  getCredentials,
  isTauri,
  openSystemSettings,
  requestAccessibilityPermission,
  requestMicrophonePermission,
  setDictationHotkey,
} from '../lib/ipc';
import type { CredentialsStatus, PermissionStatus } from '../lib/types';
import { useHotkeySettings } from '../state/HotkeySettingsContext';
import { ModelSetupDialog } from './ModelSetupDialog';
import { ShortcutRecorder } from './ShortcutRecorder';
import '../styles/mac-onboarding.css';

const steps = ['microphone', 'shortcut', 'recognition'] as const;
const permissions = ['microphone', 'accessibility'] as const;
const providerKinds = ['asr', 'llm', 'omni'] as const;
const permissionLabels = {
  microphone: 'onboarding.micTitle',
  accessibility: 'onboarding.accessibilityTitle',
} as const;
const copy = {
  en: {
    title: ['System permissions', 'Global dictation shortcut', 'Cloud models'],
    body: [
      'Microphone access records your voice. Accessibility lets VocaLoom respond to global shortcuts, read the text around the cursor and the visible window, work with selections, and learn from your edits.',
      'Record or keep the dictation shortcut. You can customize shortcuts for selection and translation later in Settings.',
      'Configure cloud ASR and LLM separately, or choose an Omni model for both. You can also enter VocaLoom and set these up later.',
    ],
    skip: 'Skip and enter VocaLoom',
  },
  zh: {
    title: ['系统权限', '全局听写快捷键', '云端模型'],
    body: [
      '麦克风用于录音。辅助功能让 VocaLoom 响应全局快捷键、读取光标附近与可见窗口的双层上下文、处理划词，以及从你的实时编辑中自动学词。',
      '录制或保留语音听写快捷键。划词与翻译快捷键可稍后在设置中调整。',
      '分别配置云端 ASR 和 LLM，或选择 Omni 一体模型。也可以先进入 VocaLoom，稍后再配置。',
    ],
    skip: '跳过并进入 VocaLoom',
  },
};

export function MacOnboarding({ onComplete }: { onComplete: () => void | Promise<void> }) {
  const { t, i18n } = useTranslation();
  const text = i18n.language.startsWith('zh') ? copy.zh : copy.en;
  const { prefs, refresh, updatePrefs } = useHotkeySettings();
  const [progress, setProgress] = useState(() => readGuideProgress() ?? newGuideProgress());
  const index = progress.step === 'shortcut' ? 1
    : ['mode', 'recognition', 'polish', 'finish'].includes(progress.step) ? 2 : 0;
  const [statuses, setStatuses] = useState<Partial<Record<(typeof permissions)[number], PermissionStatus>>>({});
  const [credentials, setCredentials] = useState<CredentialsStatus | null>(null);
  const [model, setModel] = useState<(typeof providerKinds)[number] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const title = useRef<HTMLHeadingElement>(null);
  const pending = useRef(false);
  const permissionRevision = useRef(0);

  const refreshPermissions = useCallback(async () => {
    if (!isTauri) return;
    const revision = ++permissionRevision.current;
    const results = await Promise.allSettled([checkMicrophonePermission(), checkAccessibilityPermission()]);
    if (revision !== permissionRevision.current) return;
    setStatuses((current) => {
      const next = { ...current };
      permissions.forEach((kind, i) => {
        if (results[i].status === 'fulfilled') next[kind] = results[i].value;
      });
      return next;
    });
  }, []);
  useEffect(() => {
    void refreshPermissions();
    const onVisible = () => {
      if (document.visibilityState === 'visible') void refreshPermissions();
    };
    window.addEventListener('focus', refreshPermissions);
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      permissionRevision.current++;
      window.removeEventListener('focus', refreshPermissions);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [refreshPermissions]);
  useEffect(() => {
    title.current?.focus({ preventScroll: true });
    title.current?.closest('.ol-mac-guide-main')?.scrollTo(0, 0);
    if (index !== 2) return;
    let active = true;
    void getCredentials().then((next) => {
      if (active) setCredentials(next);
    }).catch(() => {
      if (active) setError(true);
    });
    return () => { active = false; };
  }, [index]);

  const run = async (action: () => unknown | Promise<unknown>) => {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError(false);
    try {
      await action();
    } catch {
      setError(true);
    } finally {
      pending.current = false;
      setBusy(false);
    }
  };
  const authorize = (kind: (typeof permissions)[number]) => run(async () => {
    if (!isTauri) {
      setStatuses((current) => ({ ...current, [kind]: 'granted' }));
      return;
    }
    const result = await (kind === 'microphone' ? requestMicrophonePermission() : requestAccessibilityPermission());
    setStatuses((current) => ({ ...current, [kind]: result }));
    if (result !== 'granted') await openSystemSettings(kind);
    await refreshPermissions();
  });
  const go = (step: (typeof steps)[number]) => {
    const next = { ...progress, step };
    if (isTauri && !saveGuideProgress(next)) setError(true);
    setProgress(next);
  };
  const finish = () => run(async () => {
    if (isTauri) {
      await setDesktopOnboardingFinished(true);
      saveGuideProgress({ ...progress, finished: true });
    }
    deferPostGuidePrompts();
    await onComplete();
  });
  const configure = (kind: (typeof providerKinds)[number]) => run(async () => {
    if (prefs) {
      const pipelineMode = kind === 'omni' ? 'multimodal' : 'traditional';
      if (prefs.pipelineMode !== pipelineMode || (kind === 'omni' && !prefs.multimodalPipelineEnabled)) {
        await updatePrefs((current) => ({
          ...current,
          pipelineMode,
          multimodalPipelineEnabled: kind === 'omni' || current.multimodalPipelineEnabled,
        }));
      }
    }
    setModel(kind);
  });
  const configured = prefs?.pipelineMode === 'multimodal' && prefs.multimodalPipelineEnabled
    ? credentials?.omniConfigured : credentials?.asrConfigured && credentials?.llmConfigured;

  return (
    <div className="ol-guide ol-mac-guide" data-os="mac">
      <header className="ol-guide-header" data-tauri-drag-region>
        <div className="ol-guide-brand">
          <img src="/AppIcon.png" width="25" height="25" alt="" />
          <span>VocaLoom</span>
        </div>
        <select
          aria-label={t('desktopGuide.language')}
          value={i18n.resolvedLanguage}
          onChange={(event) => void run(() => setLocalePreference(event.target.value as SupportedLocale))}
        >
          {SUPPORTED_LOCALES.map((locale) => (
            <option key={locale} value={locale}>{new Intl.DisplayNames([locale], { type: 'language' }).of(locale)}</option>
          ))}
        </select>
      </header>
      <main className="ol-mac-guide-main ol-thinscroll">
        <div className="ol-mac-guide-card">
          <p className="ol-guide-hint">{t('desktopGuide.step', { current: index + 1, total: steps.length })}</p>
          <h1 ref={title} tabIndex={-1}>{text.title[index]}</h1>
          <p className="ol-guide-description">{text.body[index]}</p>
          {index === 0 && permissions.map((kind) => {
            const granted = statuses[kind] === 'granted' || statuses[kind] === 'notApplicable';
            return (
              <div className="ol-mac-guide-option" key={kind}>
                <strong>{t(permissionLabels[kind])}</strong>
                {granted ? <span className="ol-guide-success">{t('desktopGuide.allowed')}</span> : (
                  <button className="ol-guide-secondary" type="button" disabled={busy} onClick={() => void authorize(kind)}>
                    {t(kind === 'microphone' ? 'onboarding.actionRequestMic' : 'onboarding.actionGrant')}
                  </button>
                )}
              </div>
            );
          })}
          {index === 1 && prefs && (
            <div className="ol-mac-guide-option">
              <ShortcutRecorder
                value={prefs.dictationHotkey}
                sideSpecificModifiers
                onSave={async (binding) => {
                  await setDictationHotkey(binding);
                  await refresh();
                }}
              />
            </div>
          )}
          {index === 2 && (
            <div className="ol-mac-guide-models">
              {providerKinds.map((kind) => (
                <button
                  key={kind}
                  className="ol-guide-secondary"
                  type="button"
                  disabled={busy || !prefs}
                  onClick={() => void configure(kind)}
                >
                  {kind.toUpperCase()}
                </button>
              ))}
            </div>
          )}
          {error && <p className="ol-guide-error" role="alert">{t('desktopGuide.saveError')}</p>}
          <div className="ol-mac-guide-actions">
            {index > 0 && <button className="ol-guide-secondary" type="button" disabled={busy} onClick={() => go(steps[index - 1])}>{t('desktopGuide.back')}</button>}
            {index < 2 ? (
              <button className="ol-guide-primary" type="button" disabled={busy} onClick={() => go(steps[index + 1])}>{t('desktopGuide.next')}</button>
            ) : (
              <button className="ol-guide-primary" type="button" disabled={busy} onClick={() => void finish()}>{configured ? t('desktopGuide.enter') : text.skip}</button>
            )}
          </div>
        </div>
      </main>
      <ModelSetupDialog open={model !== null} kind={model ?? 'asr'} onClose={async () => {
        setModel(null);
        setCredentials(await getCredentials());
      }} />
    </div>
  );
}
