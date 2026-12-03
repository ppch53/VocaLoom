import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { isTauri } from '../lib/ipc';
import type { VocabularyCleanupSummary } from '../lib/ipc/vocab';
import { SavedToast } from './SavedToast';

export function VocabularyCleanupToast() {
  const { t } = useTranslation();
  const [notice, setNotice] = useState<{ id: number; summary: VocabularyCleanupSummary } | null>(
    null,
  );

  useEffect(() => {
    if (!isTauri) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void (async () => {
      const { listen } = await import('@tauri-apps/api/event');
      const handle = await listen<VocabularyCleanupSummary>('vocab:cleanup-completed', (event) => {
        if (!cancelled) {
          setNotice((current) => ({ id: (current?.id ?? 0) + 1, summary: event.payload }));
        }
      });
      if (cancelled) handle();
      else unlisten = handle;
    })().catch((error) => console.error('[vocab] cleanup event subscription failed', error));
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  return (
    notice && (
      <SavedToast
        key={notice.id}
        saveState="saved"
        message={t('vocab.cleanupSummary', { ...notice.summary })}
        durationMs={1800}
      />
    )
  );
}
