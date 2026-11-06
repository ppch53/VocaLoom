import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { reportAutoLearnedNoticeRendered, undoAutoLearned } from '../lib/ipc';
import type { AutoLearnedRecord } from '../lib/types';

/** Uses the capsule's nonactivating card surface, with Core-owned deadlines. */
export function AutoLearnedNotice({ records }: { records: AutoLearnedRecord[] }) {
  const { t } = useTranslation();
  const [now, setNow] = useState(Date.now);
  const [resolved, setResolved] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState<Set<string>>(new Set());
  const [failed, setFailed] = useState<string | null>(null);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 100);
    return () => window.clearInterval(timer);
  }, []);
  const isAnalyzing = (record: AutoLearnedRecord) =>
    Boolean(record.analyzing) || record.ruleId === '__analyzing__';
  const visible = records.filter(
    (record) => record.expiresAtMs > now && !resolved.has(record.ruleId),
  );
  const visibleIds = visible
    .filter((record) => !isAnalyzing(record))
    .map((record) => record.ruleId)
    .join(',');
  const onlyAnalyzing = visible.length > 0 && visible.every(isAnalyzing);
  useEffect(() => {
    if (!visibleIds) return;
    let painted: number | undefined;
    const scheduled = requestAnimationFrame(() => {
      painted = requestAnimationFrame(() => {
        void reportAutoLearnedNoticeRendered(visibleIds.split(',')).catch((error) =>
          console.warn('[learn-ui] paint acknowledgment failed', error),
        );
      });
    });
    return () => {
      cancelAnimationFrame(scheduled);
      if (painted !== undefined) cancelAnimationFrame(painted);
    };
  }, [visibleIds]);
  const undo = async (id: string) => {
    setBusy((previous) => new Set(previous).add(id));
    setFailed(null);
    try {
      const undone = await undoAutoLearned(id);
      if (!undone) {
        setFailed(id);
        setNow(Date.now());
        return;
      }
      setResolved((previous) => new Set(previous).add(id));
    } catch {
      setFailed(id);
    } finally {
      setBusy((previous) => {
        const next = new Set(previous);
        next.delete(id);
        return next;
      });
    }
  };
  if (visible.length === 0) return null;
  return (
    <div
      data-auto-learned
      style={{
        width: '100%',
        height: '100%',
        display: 'flex',
        flexDirection: 'column',
        justifyContent: 'flex-end',
        padding: 12,
        boxSizing: 'border-box',
        pointerEvents: 'auto',
      }}
    >
      <div
        style={{
          borderRadius: 16,
          padding: 12,
          background: 'var(--ol-capsule-pill-bg)',
          backdropFilter: 'blur(20px)',
          WebkitBackdropFilter: 'blur(20px)',
          border: '1px solid var(--ol-capsule-pill-border)',
          boxShadow: 'var(--ol-capsule-pill-shadow), var(--ol-capsule-pill-inset)',
          color: 'var(--ol-capsule-btn-ink)',
          fontFamily: 'var(--ol-font-sans)',
          overflow: 'hidden',
        }}
      >
        {!onlyAnalyzing && (
          <div
            role="status"
            style={{ fontSize: 11, lineHeight: '12px', opacity: 0.65, marginBottom: 10 }}
          >
            {t('autoLearned.title')}
          </div>
        )}
        {visible.map((record) =>
          isAnalyzing(record) ? (
            <div
              key={record.ruleId}
              role="status"
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                height: 36,
                fontSize: 13,
                opacity: 0.85,
              }}
            >
              <span
                aria-hidden="true"
                style={{
                  width: 8,
                  height: 8,
                  borderRadius: '50%',
                  background: 'currentColor',
                  opacity: 0.7,
                  flexShrink: 0,
                }}
              />
              <span
                style={{
                  flex: 1,
                  minWidth: 0,
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                {t('autoLearned.analyzing')}
              </span>
            </div>
          ) : (
            <div
              key={record.ruleId}
              style={{ display: 'flex', alignItems: 'center', gap: 8, height: 36, fontSize: 13 }}
            >
              <span
                title={`${record.pattern} → ${record.replacement}`}
                style={{
                  flex: 1,
                  minWidth: 0,
                  overflow: 'hidden',
                  textOverflow: 'ellipsis',
                  whiteSpace: 'nowrap',
                }}
              >
                <span style={{ opacity: 0.55 }}>{record.pattern}</span> →{' '}
                <strong>{record.replacement}</strong>
              </span>
              <button
                type="button"
                disabled={busy.has(record.ruleId)}
                aria-label={t('autoLearned.undo', {
                  pattern: record.pattern,
                  replacement: record.replacement,
                })}
                title={failed === record.ruleId ? t('autoLearned.retry') : undefined}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => void undo(record.ruleId)}
                style={{
                  flexShrink: 0,
                  border: '1px solid var(--ol-capsule-pill-border)',
                  borderRadius: 8,
                  padding: '5px 8px',
                  background: 'transparent',
                  color: failed === record.ruleId ? '#ff8278' : 'inherit',
                  cursor: 'pointer',
                  fontSize: 12,
                }}
              >
                {failed === record.ruleId ? t('autoLearned.retryShort') : t('autoLearned.undoLabel')}
                <span aria-hidden="true">
                  {' '}
                  {Math.max(0, Math.ceil((record.expiresAtMs - now) / 1000))}s
                </span>
              </button>
            </div>
          ),
        )}
      </div>
    </div>
  );
}
