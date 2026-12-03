import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { reportAutoLearnedNoticeRendered, undoAutoLearned } from '../lib/ipc';
import type { AutoLearnedRecord } from '../lib/types';

export function AutoLearnedNotice({ records }: { records: AutoLearnedRecord[] }) {
  const { t } = useTranslation();
  const record = records[records.length - 1];
  const id = record?.dictionaryId;
  const expiresAt = record?.expiresAtMs;
  const [dismissed, setDismissed] = useState<string>();
  const [busy, setBusy] = useState<string>();
  const [failed, setFailed] = useState<string>();

  useEffect(() => {
    if (!id || !expiresAt || expiresAt <= Date.now()) return;
    const timer = window.setTimeout(() => setDismissed(id), expiresAt - Date.now());
    let painted: number | undefined;
    const scheduled = requestAnimationFrame(() => {
      painted = requestAnimationFrame(() => {
        void reportAutoLearnedNoticeRendered([id]).catch(() => undefined);
      });
    });
    return () => {
      window.clearTimeout(timer);
      cancelAnimationFrame(scheduled);
      if (painted !== undefined) cancelAnimationFrame(painted);
    };
  }, [id, expiresAt]);

  if (!record || dismissed === id || record.expiresAtMs <= Date.now()) return null;
  const undo = async () => {
    setBusy(record.dictionaryId);
    setFailed(undefined);
    try {
      if (await undoAutoLearned(record.dictionaryId)) setDismissed(record.dictionaryId);
      else setFailed(record.dictionaryId);
    } catch {
      setFailed(record.dictionaryId);
    } finally {
      setBusy((current) => (current === record.dictionaryId ? undefined : current));
    }
  };

  return (
    <div data-auto-learned style={{ height: '100%', boxSizing: 'border-box', padding: 7, pointerEvents: 'auto' }}>
      <div
        style={{
          height: '100%',
          boxSizing: 'border-box',
          display: 'flex',
          alignItems: 'center',
          gap: 10,
          padding: '0 10px',
          borderRadius: 12,
          background: 'var(--ol-capsule-pill-bg)',
          border: '1px solid var(--ol-capsule-pill-border)',
          boxShadow: 'var(--ol-capsule-pill-shadow)',
          backdropFilter: 'blur(20px)',
          WebkitBackdropFilter: 'blur(20px)',
          color: 'var(--ol-capsule-btn-ink)',
          font: '13px var(--ol-font-sans)',
        }}
      >
        <span role="status" title={record.phrase} style={{ flex: 1, overflow: 'hidden', whiteSpace: 'nowrap', textOverflow: 'ellipsis' }}>
          {t('autoLearned.title')} <strong>{record.phrase}</strong>
        </span>
        <button
          type="button"
          disabled={busy === id}
          title={failed === id ? t('autoLearned.retry') : undefined}
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => void undo()}
          style={{
            flexShrink: 0,
            border: '1px solid var(--ol-capsule-pill-border)',
            borderRadius: 7,
            padding: '4px 8px',
            background: 'transparent',
            color: 'inherit',
            cursor: 'pointer',
            fontSize: 12,
          }}
        >
          {failed === id ? t('autoLearned.retryShort') : t('autoLearned.undoLabel')}
        </button>
      </div>
    </div>
  );
}
