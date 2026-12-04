import { createInstance } from 'i18next';
import { androidSettingsCopy } from '../../../android/frontend/lib/androidSettingsCopy';
import { zhCN } from '../../i18n/zh-CN';
import { zhTW } from '../../i18n/zh-TW';
import { en } from '../../i18n/en';
import { ja } from '../../i18n/ja';
import { ko } from '../../i18n/ko';
import { de } from '../../i18n/de';
import { fr } from '../../i18n/fr';
import { es } from '../../i18n/es';
import { ADVANCED_PAGES, SETTINGS_SECTIONS, searchSettingsSections, visibleSettingsSections } from './navigation';
import { macSettingsCopy } from './macSettingsCopy';

// Resources must resolve where the dialog actually reads them, not in a nested
// feature's unrelated "modal" object. Type-shape parity alone cannot detect this.
for (const [locale, translation] of Object.entries({
  'zh-CN': zhCN,
  'zh-TW': zhTW,
  en,
  ja,
  ko,
  de,
  fr,
  es,
})) {
  const i18n = createInstance();
  await i18n.init({ lng: locale, fallbackLng: false, resources: { [locale]: { translation } } });
  for (const key of [
    'modal.backToAdvanced',
    'modal.backToTestingFeatures',
    ...['title', 'enable', 'description', 'unavailable'].map(
      (key) => `settings.testingFeatures.${key}`,
    ),
    ...ADVANCED_PAGES.flatMap((page) => [page.titleKey, `modal.advancedPages.${page.id}`]),
  ]) {
    if (!i18n.exists(key)) throw new Error(`${locale}: missing advanced navigation label ${key}`);
  }
  for (const key of [
    'modal.searchPlaceholder',
    'modal.searchResults',
    'modal.clearSearch',
    'modal.noResults',
    'startup.failed',
    'startup.retry',
    ...['label', 'llm', 'asr', 'omni', 'models', 'connections', 'inactive', 'inactiveDetail'].map(
      (view) => `modal.serviceViews.${view}`,
    ),
  ]) {
    if (!i18n.exists(key)) throw new Error(`${locale}: missing visible label ${key}`);
  }
  const sections = SETTINGS_SECTIONS.map((item) => {
    for (const prefix of ['sections', 'descriptions', 'searchKeywords']) {
      if (!i18n.exists(`modal.${prefix}.${item.id}`))
        throw new Error(`${locale}: missing ${prefix} for ${item.id}`);
    }
    return {
      ...item,
      title: i18n.t(`modal.sections.${item.id}`),
      description: i18n.t(`modal.descriptions.${item.id}`),
      keywords: i18n.t(`modal.searchKeywords.${item.id}`),
    };
  });
  if (searchSettingsSections(sections, 'API')[0]?.id !== 'services')
    throw new Error(`${locale}: API search cannot reach service configuration`);
  if (!i18n.t('modal.searchCount', { count: 2 }).includes('2'))
    throw new Error(`${locale}: result count is not rendered`);
  const macSections = visibleSettingsSections(true, 'desktop').map((item) => ({
    ...item,
    ...macSettingsCopy(i18n.t, item.id),
  }));
  for (const term of ['local', 'offline', 'remote', 'Less Computer', 'Claude', 'debug', 'Quick Note', 'Beta']) {
    if (searchSettingsSections(macSections, term).length)
      throw new Error(`${locale}: Mac search exposes ${term}`);
  }
  for (const [term, id] of [
    ['划词', 'general'], ['翻译', 'services'], ['市场', 'services'], ['同步', 'privacy'],
    ['Decision', 'advanced'], ['openai_chat', 'advanced'],
  ]) {
    if (searchSettingsSections(macSections, term)[0]?.id !== id)
      throw new Error(`${locale}: Mac search cannot reach ${term}`);
  }
}
console.log('settings localization and search routing passed in eight languages');

for (const [locale, translation] of [['en', en], ['zh-CN', zhCN]] as const) {
  const i18n = createInstance();
  await i18n.init({ lng: locale, fallbackLng: false, resources: { [locale]: { translation } } });
  const copy = androidSettingsCopy(locale);
  const sections = visibleSettingsSections(true, 'android').flatMap((item) => item.id === 'shortcuts' ? [] : [{
    ...item,
    title: item.id === 'advanced' ? copy.advancedTitle : i18n.t(`modal.sections.${item.id}`),
    description: copy.androidDescriptions[item.id],
    keywords: copy.androidSearchKeywords[item.id],
  }]);
  for (const term of [
    'overlay', 'shortcut', 'offline', 'local models', 'Sherpa', 'Rime', 'remote input',
    'selection', 'Less Computer', 'Claude Agent', '悬浮', '快捷键', '本地模型', '划词', '远程输入',
  ]) {
    if (searchSettingsSections(sections, term).length)
      throw new Error(`${locale}: Android search exposes ${term}`);
  }
  for (const [term, id] of [
    ['Shizuku', 'inputMethod'], ['API', 'services'], ['E2EE', 'privacy'], ['openai_chat', 'advanced'],
  ]) {
    if (searchSettingsSections(sections, term)[0]?.id !== id)
      throw new Error(`${locale}: Android search cannot reach ${term}`);
  }
}
