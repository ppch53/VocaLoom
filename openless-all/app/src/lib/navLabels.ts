import type { OS } from '../components/WindowChrome';
import type { AppTab } from '../state/useAppState';
import type { PlatformKind } from './types';

export const ANDROID_MAIN_TABS: ReadonlyArray<{ id: AppTab; icon: string }> = [
  { id: 'overview', icon: 'overview' },
  { id: 'history', icon: 'history' },
  { id: 'vocab', icon: 'vocab' },
  { id: 'style', icon: 'style' },
];

export function visibleShellTab(tab: AppTab, platform?: PlatformKind, os?: OS): AppTab {
  if (platform === 'desktop' && os === 'mac' && (tab === 'quickNote' || tab === 'localAsr')) {
    return 'overview';
  }
  if (
    platform === 'android' &&
    tab !== 'corrections' &&
    !ANDROID_MAIN_TABS.some((item) => item.id === tab)
  ) {
    return 'overview';
  }
  return tab;
}

/** i18n key for a group's sub-item title: style → nav.polishMode, everything else nav.<id>. */
export function subItemLabelKey(id: AppTab): string {
  if (id === 'style') return 'nav.polishMode';
  return `nav.${id}`;
}
