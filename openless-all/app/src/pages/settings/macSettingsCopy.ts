import type { TFunction } from 'i18next';
import type { SupportedLocale } from '../../i18n';
import type { SettingsSectionId } from './navigation';

const searchPlaceholders: Record<SupportedLocale, string> = {
  'zh-CN': '搜索设置',
  'zh-TW': '搜尋設定',
  en: 'Search settings',
  ja: '設定を検索',
  ko: '설정 검색',
  es: 'Buscar ajustes',
  fr: 'Rechercher',
  de: 'Einstellungen suchen',
};

export function macSettingsSearchPlaceholder(locale?: string) {
  return searchPlaceholders[locale as SupportedLocale] ?? searchPlaceholders.en;
}

const aliases: Partial<Record<SettingsSectionId, string>> = {
  general: 'microphone recording dictation selection rewrite 划词 劃詞 润色 潤色',
  shortcuts: 'hotkey shortcut',
  services: 'ASR LLM Omni API cloud translation marketplace 翻译 翻譯 市场 市場',
  privacy: 'E2EE sync migration cursor_context window_visible_context 同步',
  advanced: 'Decision openai_chat custom sync server 自定义同步 自訂同步',
  about: 'VocaLoom update release 更新',
};

export function macSettingsCopy(t: TFunction, id: SettingsSectionId) {
  const localized: Partial<Record<SettingsSectionId, string[]>> = {
    general: [t('modal.sections.general'), t('settings.selectionWorkspace.title')],
    services: ['ASR · LLM · Omni', t('modal.serviceViews.connections'), t('nav.marketplace'), t('nav.translation')],
    privacy: [t('modal.sections.privacy'), t('cloudSyncE2ee.title')],
    advanced: [t('settings.vocabularyLearning.title'), t('cloudSyncE2ee.customServerTitle')],
    about: [t('modal.about.checkUpdate')],
  };

  return {
    title: id === 'advanced' ? t('settings.vocabularyLearning.title') : t(`modal.sections.${id}`),
    description: localized[id]?.join(' · ') ?? t(`modal.descriptions.${id}`),
    keywords: [aliases[id], id === 'appearance' ? t('modal.searchKeywords.appearance') : ''].filter(Boolean).join(' '),
  };
}
