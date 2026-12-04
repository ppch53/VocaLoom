import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '../../components/Icon';
import { SelectLite } from '../../components/ui/SelectLite';
import {
  listDecisionModels,
  previewDecisionEndpoint,
  testDecisionConnection,
  type DecisionModel,
} from '../../lib/ipc/decision';
import { emitSaved } from '../../lib/savedEvent';
import type { DecisionProtocol, DecisionSettings } from '../../lib/types';
import { useHotkeySettings } from '../../state/HotkeySettingsContext';
import { ProviderFormContext, useProviderForm } from './ProviderForm';
import { ChannelFormRow, CredentialField, miniBtnStyle } from './ProvidersSection';

const presets = {
  gemini: {
    label: 'Gemini Decisions',
    baseUrl: 'https://generativelanguage.googleapis.com',
    model: 'gemini-decision-1',
  },
  openrouter: {
    label: 'OpenRouter Decisions',
    baseUrl: 'https://openrouter.ai/api/alpha/decisions',
    model: 'typesafe/jev-1.14',
  },
  typesafe: {
    label: 'TypeSafe (Jev)',
    baseUrl: 'https://api.typesafe.ai',
    model: 'jev-latest',
  },
  openai: {
    label: 'OpenAI Decisions',
    baseUrl: 'https://api.openai.com',
    model: 'gpt-6-luna',
  },
  openai_chat: {
    label: 'OpenAI-compatible Chat Completions',
    baseUrl: 'https://api.openai.com/v1',
    model: '',
  },
};
const defaults: DecisionSettings = {
  protocol: 'gemini',
  baseUrl: '',
  model: '',
  supportsAudio: null,
};

function isTextOnly(protocol: DecisionProtocol) {
  return protocol === 'openai' || protocol === 'openai_chat';
}

function supportsAudio(protocol: DecisionProtocol, id: string, capability: boolean | null) {
  if (isTextOnly(protocol)) return false;
  const model = id.trim() || presets[protocol].model;
  return (
    capability ??
    ((protocol === 'gemini' && model.replace(/^models\//, '') === presets.gemini.model) ||
      (protocol === 'openrouter' && model === 'google/gemini-decision-1'))
  );
}

type Tool = 'models' | 'test';
interface ToolStatus {
  tool: Tool;
  state: 'loading' | 'success' | 'error';
  message: string;
}

export function DecisionProviderSettings() {
  const { t } = useTranslation();
  const protocolOptions = Object.entries(presets).map(([value, { label }]) => ({
    value,
    label: value === 'openai_chat' ? t('settings.vocabularyLearning.decisionOpenaiChat') : label,
  }));
  const { prefs, updatePrefs } = useHotkeySettings();
  const decision = prefs?.decisionSettings ?? defaults;
  const { protocol } = decision;
  const preset = presets[protocol];
  const form = useProviderForm();
  const [baseUrl, setBaseUrl] = useState(decision.baseUrl);
  const [model, setModel] = useState(decision.model);
  const [preview, setPreview] = useState<{ decisionUrl?: string; error?: string }>({});
  const [models, setModels] = useState<DecisionModel[]>([]);
  const [status, setStatus] = useState<ToolStatus | null>(null);
  const [saveError, setSaveError] = useState(false);
  const requestId = useRef(0);

  useEffect(() => {
    let current = true;
    setPreview({});
    const timer = window.setTimeout(() => {
      void previewDecisionEndpoint(protocol, baseUrl).then(
        (result) => {
          if (current)
            setPreview(
              result.error ? { error: t('settings.vocabularyLearning.decisionUrlError') } : result,
            );
        },
        (error: unknown) => {
          if (current) setPreview({ error: String(error) });
        },
      );
    }, 200);
    return () => {
      current = false;
      window.clearTimeout(timer);
    };
  }, [baseUrl, protocol, t]);

  const catalogCapability = (id: string) =>
    models.find((item) => item.id === id)?.supportsAudio ?? null;
  const audio = supportsAudio(
    protocol,
    model,
    model.trim() === decision.model ? decision.supportsAudio : catalogCapability(model.trim()),
  );
  const audioLabel = t(
    audio
      ? 'settings.vocabularyLearning.decisionAudio'
      : 'settings.vocabularyLearning.decisionText',
  );

  const persist = (edit: (current: DecisionSettings) => DecisionSettings) =>
    updatePrefs((current) => ({
      ...current,
      decisionSettings: edit(current.decisionSettings ?? defaults),
    }));
  const commit = async (edit: (current: DecisionSettings) => DecisionSettings) => {
    setSaveError(false);
    const saved = await form.finish(async () => {
      emitSaved('saving', t('common.saving'));
      try {
        await persist(edit);
        emitSaved('saved', t('common.saved'));
      } catch {
        setSaveError(true);
      }
    });
    if (!saved) setSaveError(true);
  };
  const invalidateTools = (clearModels: boolean) => {
    requestId.current += 1;
    setStatus(null);
    if (clearModels) setModels([]);
  };
  const runTool = async (tool: Tool) => {
    const id = ++requestId.current;
    setStatus({
      tool,
      state: 'loading',
      message: t(
        tool === 'models' ? 'settings.providers.loadingModels' : 'settings.channels.verifying',
      ),
    });
    try {
      const ready = await form.finish(() => undefined);
      if (id !== requestId.current) return;
      if (!ready) throw new Error(t('settings.vocabularyLearning.saveError'));
      if (tool === 'models') {
        const result = await listDecisionModels(protocol, baseUrl);
        if (id !== requestId.current) return;
        setModels(result.models);
        setStatus({
          tool,
          state: 'success',
          message: t('settings.vocabularyLearning.decisionModelsLoaded', {
            count: result.models.length,
          }),
        });
      } else {
        const result = await testDecisionConnection(protocol, baseUrl, model);
        if (id !== requestId.current) return;
        setStatus({
          tool,
          state: result.ok ? 'success' : 'error',
          message: result.ok
            ? t('settings.vocabularyLearning.decisionConnected', { ms: result.latencyMs })
            : (result.message ?? t('common.operationFailed')),
        });
      }
    } catch (error) {
      if (id !== requestId.current) return;
      if (tool === 'models') setModels([]);
      setStatus({
        tool,
        state: 'error',
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };
  const toolStatus = (tool: Tool) =>
    status?.tool === tool && (
      <span
        className="ol-provider-result ol-provider-result-inline"
        data-status={status.state}
        role="status"
        title={status.message}
      >
        <Icon
          name={
            status.state === 'success' ? 'check' : status.state === 'loading' ? 'refresh' : 'info'
          }
          size={14}
          className={status.state === 'loading' ? 'ol-loading-spinner' : undefined}
        />
        <span>{status.message}</span>
      </span>
    );
  const toolsDisabled = form.leaving || status?.state === 'loading';

  return (
    <ProviderFormContext.Provider value={form}>
      <ChannelFormRow label={t('settings.vocabularyLearning.decisionProvider')}>
        <SelectLite
          ariaLabel={t('settings.vocabularyLearning.decisionProvider')}
          value={protocol}
          options={protocolOptions}
          disabled={form.leaving}
          style={{ width: '100%', height: 38, minWidth: 0 }}
          onChange={(value) => {
            const next = value as DecisionProtocol;
            invalidateTools(true);
            void commit((current) =>
              !current.model.trim() || current.model === presets[current.protocol].model
                ? { ...current, protocol: next, model: presets[next].model, supportsAudio: null }
                : { ...current, protocol: next },
            );
          }}
        />
      </ChannelFormRow>
      <CredentialField
        label={t('settings.providers.baseUrlLabel')}
        account="decision.base_url"
        placeholder={preset.baseUrl}
        preference={{
          value: decision.baseUrl,
          save: (value) => persist((current) => ({ ...current, baseUrl: value.trim() })),
        }}
        mono
        onValueChange={setBaseUrl}
        onUserMutation={() => invalidateTools(true)}
        trailing={
          (preview.error || preview.decisionUrl) && (
            <span
              role={preview.error ? 'status' : undefined}
              title={preview.decisionUrl}
              style={{
                fontSize: 11,
                color: preview.error ? 'var(--ol-warn)' : 'var(--ol-ink-3)',
                fontFamily: preview.error ? undefined : 'var(--ol-font-mono)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {preview.error || 'POST ' + preview.decisionUrl}
            </span>
          )
        }
      />
      <CredentialField
        label={t('settings.providers.apiKeyLabel')}
        account="decision.api_key"
        mono
        mask
        onUserMutation={() => invalidateTools(true)}
      />
      <CredentialField
        label={t('settings.vocabularyLearning.decisionModelId')}
        account="decision.model"
        placeholder={preset.model || t('settings.vocabularyLearning.decisionModelId')}
        preference={{
          value: decision.model,
          save: (value) =>
            persist((current) => {
              const id = value.trim();
              return id === current.model
                ? current
                : { ...current, model: id, supportsAudio: catalogCapability(id) };
            }),
        }}
        mono
        onValueChange={setModel}
        onUserMutation={() => invalidateTools(false)}
        inlineAction={
          <button
            type="button"
            aria-pressed={audio}
            disabled={form.leaving || isTextOnly(protocol)}
            style={{
              ...miniBtnStyle,
              height: 28,
              padding: '0 8px',
              fontSize: 11,
              borderRadius: 999,
              whiteSpace: 'nowrap',
              color: audio ? 'var(--ol-ok)' : 'var(--ol-ink-3)',
            }}
            onClick={() =>
              void commit((current) => ({
                ...current,
                supportsAudio: !supportsAudio(
                  current.protocol,
                  current.model,
                  current.supportsAudio,
                ),
              }))
            }
          >
            {audioLabel}
          </button>
        }
      />
      <ChannelFormRow label={t('settings.channels.availableModels')}>
        <div className="ol-channel-model-tools">
          <div className="ol-channel-model-fetch">
            <button
              className="ol-channel-fetch-models"
              type="button"
              style={miniBtnStyle}
              disabled={toolsDisabled}
              onClick={() => void runTool('models')}
            >
              <Icon name="refresh" size={14} />
              {t('settings.providers.fetchModels')}
            </button>
            <div className="ol-provider-status-slot">{toolStatus('models')}</div>
          </div>
          {models.length > 0 && (
            <SelectLite
              value=""
              options={models.map(({ id }) => ({ value: id, label: id }))}
              placeholder={t('settings.providers.selectModel')}
              ariaLabel={t('settings.providers.selectModel')}
              disabled={form.leaving}
              searchable
              searchPlaceholder={t('settings.providers.searchModels')}
              emptyMessage={t('settings.providers.noMatchingModels')}
              style={{ width: '100%', minWidth: 0, height: 36 }}
              onChange={(id) =>
                void commit((current) => ({
                  ...current,
                  model: id,
                  supportsAudio: catalogCapability(id),
                }))
              }
            />
          )}
          <div className="ol-channel-model-fetch">
            <button
              className="ol-channel-verify"
              type="button"
              style={{ ...miniBtnStyle, color: 'var(--ol-blue)', borderColor: 'var(--ol-blue)' }}
              disabled={toolsDisabled}
              onClick={() => void runTool('test')}
            >
              <Icon name="play" size={13} />
              {t('settings.vocabularyLearning.decisionTest')}
            </button>
            <div className="ol-provider-status-slot">{toolStatus('test')}</div>
          </div>
        </div>
      </ChannelFormRow>
      <p style={{ margin: '0 0 8px', fontSize: 12, color: 'var(--ol-ink-3)' }}>
        {t(
          audio
            ? 'settings.vocabularyLearning.decisionAudioPrivacy'
            : 'settings.vocabularyLearning.decisionTextPrivacy',
        )}
      </p>
      {saveError && <p role="alert">{t('settings.vocabularyLearning.saveError')}</p>}
    </ProviderFormContext.Provider>
  );
}
