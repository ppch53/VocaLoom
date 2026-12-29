//! Freeze routing in the host. Only the Swift Keychain writer receives request credentials.
use super::*;
use openless_core::asr::volcengine::{
    VolcengineAuthMode, VolcengineCredentials, VolcengineService,
};
use openless_core::credentials::*;
use openless_core::domains::ProviderKind;
use openless_core::llm_protocol::LlmProtocolConfig;
use openless_core::provider_rules::{
    self, ActiveAsrProviderKind, AsrRequestFormat, BailianProtocol,
};
use openless_core::shared_types::{effective_pipeline_mode, PipelineMode};
use openless_core::style_packs::{style_pack_prompt, StylePromptKind};
use openless_core::types::{DictationSession, HistoryInsertStatus, HistorySource};
use std::collections::BTreeMap;

struct Route {
    endpoint: String,
    provider: String,
    model: String,
    format: &'static str,
    headers: BTreeMap<String, String>,
    max_tokens: Option<u32>,
    temperature: Option<f32>,
}

fn encode_route(route: Route) -> Option<(Value, BTreeMap<String, String>, Option<String>)> {
    let scheme = if matches!(route.format, "volcengine" | "openAIRealtime") {
        "wss://"
    } else {
        "https://"
    };
    let (endpoint, query) = route
        .endpoint
        .split_once('?')
        .map_or((route.endpoint.as_str(), None), |(base, query)| {
            (base, Some(query.to_owned()))
        });
    let Some(authority) = endpoint
        .strip_prefix(scheme)
        .and_then(|url| url.split('/').next())
    else {
        return None;
    };
    if authority.is_empty() || authority.contains('@') || route.endpoint.contains('#') {
        return None;
    }
    Some((
        json!({
            "endpoint": endpoint, "provider": route.provider, "model": route.model,
            "format": route.format, "maxTokens": route.max_tokens, "temperature": route.temperature
        }),
        route.headers,
        query,
    ))
}

fn pack_route(
    route: Result<Route, &'static str>,
) -> (Value, Value, BTreeMap<String, String>, Option<String>) {
    match route {
        Ok(route) => match encode_route(route) {
            Some((value, headers, query)) => (value, Value::Null, headers, query),
            None => (
                Value::Null,
                json!("invalidEndpoint"),
                BTreeMap::new(),
                None,
            ),
        },
        Err(reason) => (
            Value::Null,
            json!(reason),
            BTreeMap::new(),
            None,
        ),
    }
}

/// OpenAI Realtime endpoints are TLS-only for the keyboard; `http`/`ws` is
/// never upgraded silently.
fn openai_realtime_endpoint(endpoint: &str) -> Option<String> {
    let mut url = openless_core::asr::openai_realtime::endpoint(endpoint).ok()?;
    if url.scheme() != "https" {
        return None;
    }
    url.set_scheme("wss").ok()?;
    Some(url.to_string())
}

fn nonblank(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn bearer(key: &str) -> BTreeMap<String, String> {
    if key.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([("Authorization".into(), format!("Bearer {key}"))])
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct KeyboardHistory {
    id: Uuid,
    created_at: String,
    raw_transcript: String,
    final_text: String,
    mode: PolishMode,
    #[serde(rename = "stylePackID")]
    style_pack_id: String,
    translated: bool,
    duration_ms: u64,
    asr_provider: String,
    asr_model: String,
    llm_provider: Option<String>,
    llm_model: Option<String>,
    developer_mode: bool,
    #[serde(rename = "editAnchorID")]
    edit_anchor_id: Option<Uuid>,
}

impl Host {
    async fn keyboard_channel(
        &self,
        slot: ProviderSlot,
        kind: ChannelKind,
    ) -> Result<Option<ChannelSummary>, BackendError> {
        let active = self.backend.active_provider(slot).await?;
        Ok(self
            .backend
            .list_channels(kind)
            .await?
            .into_iter()
            .find(|channel| channel.id == active && channel.enabled))
    }

    async fn keyboard_asr(&self) -> Result<Result<Route, &'static str>, BackendError> {
        let Some(channel) = self
            .keyboard_channel(ProviderSlot::Asr, ChannelKind::Asr)
            .await?
        else {
            return Ok(Err("noActiveChannel"));
        };
        let provider = channel.provider_type;
        let setting = |account| self.read_field(ProviderKind::Asr, &channel.id, account);
        let model = nonblank(setting(ASR_MODEL_ACCOUNT).await?)
            .or_else(|| provider_rules::default_asr_model(&provider).map(str::to_owned))
            .unwrap_or_default();
        let advanced = setting(ASR_ADVANCED_CONFIG_ACCOUNT).await?;
        let Ok(bailian) = BailianProtocol::from_config(&provider, advanced.as_deref()) else {
            return Ok(Err("invalidConfiguration"));
        };
        let Ok(effective) = bailian.resolve_provider(&provider, &model) else {
            return Ok(Err("invalidConfiguration"));
        };
        if effective == "volcengine" {
            use VolcengineAuthMode::{ApiKey, AppIdToken};
            let service = setting(VOLCENGINE_SERVICE_ACCOUNT)
                .await?
                .unwrap_or_default();
            let Ok(service) = VolcengineService::parse(&service) else {
                return Ok(Err("invalidConfiguration"));
            };
            let auth = setting(VOLCENGINE_AUTH_MODE_ACCOUNT)
                .await?
                .unwrap_or_default();
            let auth = service.auth_mode(VolcengineAuthMode::parse(&auth));
            let app_id = nonblank(setting(VOLCENGINE_APP_KEY_ACCOUNT).await?).unwrap_or_default();
            let token_account = if auth == ApiKey {
                VOLCENGINE_API_KEY_ACCOUNT
            } else {
                VOLCENGINE_ACCESS_KEY_ACCOUNT
            };
            let token = nonblank(setting(token_account).await?).unwrap_or_default();
            if !auth.auth_ok(&app_id, &token) {
                return Ok(Err("invalidCredentials"));
            }
            let resource = VolcengineCredentials::resolve_resource_id(
                setting(VOLCENGINE_RESOURCE_ID_ACCOUNT).await?,
            );
            let mut headers = match auth {
                ApiKey => BTreeMap::from([("X-Api-Key".into(), token)]),
                AppIdToken => BTreeMap::from([
                    ("X-Api-App-Key".into(), app_id),
                    ("X-Api-Access-Key".into(), token),
                ]),
            };
            headers.insert("X-Api-Resource-Id".into(), resource);
            let endpoint = match service {
                VolcengineService::Standard => {
                    "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async"
                }
                VolcengineService::AgentPlan => {
                    "wss://openspeech.bytedance.com/api/v3/plan/sauc/bigmodel_async"
                }
            };
            return Ok(Ok(Route {
                endpoint: endpoint.into(),
                provider,
                model: "bigmodel".into(),
                headers,
                format: "volcengine",
                max_tokens: None,
                temperature: None,
            }));
        }

        let endpoint = nonblank(setting(ASR_ENDPOINT_ACCOUNT).await?)
            .or_else(|| provider_rules::default_asr_endpoint(&effective).map(str::to_owned));
        let Some(endpoint) = endpoint else {
            return Ok(Err("missingEndpoint"));
        };
        let key = nonblank(setting(ASR_API_KEY_ACCOUNT).await?).unwrap_or_default();
        if model.is_empty() {
            return Ok(Err("missingModel"));
        }
        if key.is_empty()
            && provider_rules::api_key_required(ProviderKind::Asr, &provider, Some(&endpoint))
        {
            return Ok(Err("missingAPIKey"));
        }
        let mut headers = bearer(&key);
        let route = match provider_rules::active_asr_provider_kind(&effective) {
            ActiveAsrProviderKind::WhisperCompatible => {
                let (model, realtime) = match provider_rules::whisper_asr_route(
                    &effective, &model, &endpoint,
                ) {
                    Ok(route) => route,
                    Err(_) => return Ok(Err("invalidConfiguration")),
                };
                if realtime {
                    match openai_realtime_endpoint(&endpoint) {
                        Some(endpoint) => Route {
                            endpoint,
                            provider,
                            model: model.to_owned(),
                            format: "openAIRealtime",
                            headers,
                            max_tokens: None,
                            temperature: None,
                        },
                        None => return Ok(Err("invalidEndpoint")),
                    }
                } else {
                    let format = match provider_rules::whisper_request_format(&effective) {
                        AsrRequestFormat::Multipart => "whisper",
                        AsrRequestFormat::OpenRouterJson | AsrRequestFormat::ZenMuxJson => {
                            "whisperJSON"
                        }
                    };
                    Route {
                        endpoint,
                        provider,
                        model: model.to_owned(),
                        format,
                        headers,
                        max_tokens: None,
                        temperature: None,
                    }
                }
            }
            ActiveAsrProviderKind::ElevenLabs => {
                headers = BTreeMap::from([("xi-api-key".into(), key)]);
                match openless_core::asr::elevenlabs::speech_to_text_url(&endpoint) {
                    Ok(endpoint) => Route {
                        endpoint,
                        provider,
                        model,
                        format: "elevenLabs",
                        headers,
                        max_tokens: None,
                        temperature: None,
                    },
                    Err(_) => return Ok(Err("invalidEndpoint")),
                }
            }
            ActiveAsrProviderKind::Mimo => {
                match openless_core::asr::mimo::mimo_chat_completions_url(&endpoint) {
                    Ok(endpoint) => Route {
                        endpoint,
                        provider,
                        model,
                        format: "audioChat",
                        headers,
                        max_tokens: None,
                        temperature: None,
                    },
                    Err(_) => return Ok(Err("invalidEndpoint")),
                }
            }
            ActiveAsrProviderKind::DashScopeMultimodal => {
                let format = if bailian.uses_qwen_envelope(&model) {
                    "dashScopeQwen"
                } else {
                    "dashScope"
                };
                match openless_core::asr::dashscope_multimodal::generation_url(&endpoint) {
                    Ok(endpoint) => Route {
                        endpoint,
                        provider,
                        model,
                        format,
                        headers,
                        max_tokens: None,
                        temperature: None,
                    },
                    Err(_) => return Ok(Err("invalidEndpoint")),
                }
            }
            ActiveAsrProviderKind::Gemini if !model.contains("-live") => {
                headers = BTreeMap::from([("x-goog-api-key".into(), key)]);
                match openless_core::asr::gemini::interactions_url(&endpoint) {
                    Ok(endpoint) => Route {
                        endpoint,
                        provider,
                        model,
                        format: "geminiAudio",
                        headers,
                        max_tokens: None,
                        temperature: None,
                    },
                    Err(_) => return Ok(Err("invalidEndpoint")),
                }
            }
            // The host remains available for streaming-only protocols.
            _ => return Ok(Err("streamingOnly")),
        };
        Ok(Ok(route))
    }

    async fn keyboard_llm(&self) -> Result<Result<Route, &'static str>, BackendError> {
        let Some(channel) = self
            .keyboard_channel(ProviderSlot::Llm, ChannelKind::Llm)
            .await?
        else {
            return Ok(Err("noActiveChannel"));
        };
        let provider = channel.provider_type;
        let kind = ProviderKind::Llm;
        if !control::supported(kind, &provider) || provider == openless_core::siwc::PROVIDER_ID {
            return Ok(Err("unsupportedProvider"));
        }
        let setting = |account| self.read_field(kind, &channel.id, account);
        let key = nonblank(setting(LLM_API_KEY_ACCOUNT).await?).unwrap_or_default();
        let endpoint = nonblank(setting(LLM_ENDPOINT_ACCOUNT).await?)
            .or_else(|| provider_rules::default_llm_endpoint(&provider).map(str::to_owned));
        let model = nonblank(setting(LLM_MODEL_ACCOUNT).await?)
            .or_else(|| provider_rules::default_llm_model(&provider).map(str::to_owned));
        let Some(endpoint) = endpoint else {
            return Ok(Err("missingEndpoint"));
        };
        let Some(model) = model else {
            return Ok(Err("missingModel"));
        };
        if key.is_empty() && provider_rules::api_key_required(kind, &provider, Some(&endpoint)) {
            return Ok(Err("missingAPIKey"));
        }
        if provider == "gemini" {
            return Ok(Ok(Route {
                endpoint,
                model,
                provider,
                format: "geminiText",
                headers: BTreeMap::from([("x-goog-api-key".into(), key)]),
                max_tokens: None,
                temperature: None,
            }));
        }

        use openless_core::llm_protocol::{LlmRequestFormat, CONFIG_ACCOUNTS};
        let mut protocol = LlmProtocolConfig {
            format: LlmRequestFormat::default_for(&provider),
            ..Default::default()
        };
        if LlmRequestFormat::selectable(&provider) {
            for account in CONFIG_ACCOUNTS {
                if let Some(value) = setting(account).await? {
                    if protocol.apply(account, &value).is_err() {
                        return Ok(Err("invalidConfiguration"));
                    }
                }
            }
            if protocol.validate().is_err() {
                return Ok(Err("invalidConfiguration"));
            }
        }
        let Ok(endpoint) = protocol.format.url(&endpoint) else {
            return Ok(Err("invalidConfiguration"));
        };
        let mut headers: BTreeMap<_, _> = protocol.format.headers(&key).into_iter().collect();
        let extra = setting(LLM_EXTRA_HEADERS_ACCOUNT)
            .await?
            .unwrap_or_default();
        // The entire header map belongs in Keychain; custom headers can be credentials.
        let Ok(extra) = provider_rules::parse_extra_headers(&extra) else {
            return Ok(Err("invalidConfiguration"));
        };
        if protocol.validate_headers(&extra).is_err() {
            return Ok(Err("invalidConfiguration"));
        }
        for (name, value) in extra {
            headers.retain(|existing, _| !existing.eq_ignore_ascii_case(&name));
            headers.insert(name, value);
        }
        use openless_core::llm_protocol::LlmRequestFormat::*;
        let format = match protocol.format {
            ChatCompletions => "chatCompletions",
            Responses => "responses",
            Messages => "messages",
        };
        let temperature = match setting(LLM_TEMPERATURE_ACCOUNT)
            .await?
            .as_deref()
            .map(openless_core::parse_temperature)
            .transpose()
        {
            Ok(temperature) => temperature.flatten(),
            Err(_) => return Ok(Err("invalidConfiguration")),
        };
        Ok(Ok(Route {
            endpoint,
            model,
            provider,
            headers,
            format,
            max_tokens: Some(protocol.max_tokens),
            temperature,
        }))
    }

    pub(super) async fn keyboard_dictation_snapshot(&self) -> Result<Value, BackendError> {
        let revision = Uuid::new_v4();
        let prefs = self.backend.get_preferences();
        let traditional =
            effective_pipeline_mode(prefs.multimodal_pipeline_enabled, prefs.pipeline_mode)
                == PipelineMode::Traditional;
        let (asr, llm) = if traditional {
            (self.keyboard_asr().await?, self.keyboard_llm().await?)
        } else {
            (
                Err("pipelineNotTraditional"),
                Err("pipelineNotTraditional"),
            )
        };
        let (asr, asr_reason, asr_headers, asr_query) = pack_route(asr);
        let (llm, llm_reason, llm_headers, llm_query) = pack_route(llm);

        let active_style = self.runtime_style_id();
        let mut catalog = self.backend.list_style_packs(&active_style)?;
        catalog.sort_by_key(|style| match style.id.as_str() {
            id if id == active_style => 0,
            "builtin.raw" => 1,
            _ => 2,
        });
        let mut budget = 128 * 1024;
        let mut styles = Vec::new();
        for style in catalog.into_iter().filter(|style| style.enabled).take(128) {
            // A single unreadable pack must not take down the whole snapshot.
            let Ok(pack) = self.backend.get_style_pack(&style.id) else {
                continue;
            };
            let prompt = style_pack_prompt(&pack, StylePromptKind::DictationAsr);
            let size = serde_json::to_string(&prompt).map_or(budget, |encoded| encoded.len()) + 256;
            if size > budget {
                continue;
            }
            budget -= size;
            styles.push(json!({ "id": pack.id, "mode": pack.base_mode, "prompt": prompt }));
        }
        let dictionary: Vec<_> = self
            .backend
            .list_vocabulary()?
            .into_iter()
            .filter(|word| word.enabled && !word.phrase.is_empty() && word.phrase.len() <= 192)
            .take(128)
            .map(|word| word.phrase)
            .collect();
        let language = match prefs.working_languages.as_slice() {
            [language] => language.as_str(),
            _ => "auto",
        };
        let translation = self.translation_configuration()?;
        Ok(json!({
            "configuration": { "version": 1, "revision": revision,
                "asr": asr, "llm": llm, "activeStyleID": active_style, "styles": styles,
                "asrUnavailableReason": asr_reason, "llmUnavailableReason": llm_reason,
                "dictionary": dictionary, "sourceLanguage": language, "translationTarget":translation["targetLanguage"],
                "developerMode": self.developer_mode,
                "polishSkipMaxChars": prefs.polish_skip_max_chars },
            "credentials": { "revision": revision, "asrHeaders": asr_headers, "llmHeaders": llm_headers,
                "asrQuery": asr_query, "llmQuery": llm_query }
        }))
    }

    pub(super) fn archive_keyboard_history(
        &self,
        item: KeyboardHistory,
    ) -> Result<Value, BackendError> {
        let id = format!("ios-keyboard:{}", item.id);
        if item.id.get_version_num() != 4
            || item.developer_mode != self.developer_mode
            || item.edit_anchor_id.is_some_and(|anchor| anchor != item.id)
            || item.created_at.len() > 48
            || !item.created_at.ends_with('Z')
            || item.raw_transcript.trim().is_empty()
            || item.raw_transcript.len() > 128 * 1024
            || item.final_text.trim().is_empty()
            || item.final_text.len() > 128 * 1024
            || item.style_pack_id.is_empty()
            || item.style_pack_id.len() > 128
            || !(1..=300_000).contains(&item.duration_ms)
        {
            return Err(error(
                BackendErrorCode::InvalidArgument,
                "invalid direct keyboard history",
            ));
        }
        if self
            .backend
            .list_history()?
            .iter()
            .any(|entry| entry.id == id)
        {
            return Ok(json!({ "archived": true }));
        }
        let prefs = self.backend.get_preferences();
        self.backend.upsert_history(
            DictationSession {
                id,
                created_at: item.created_at,
                source: HistorySource::Voice,
                raw_transcript: item.raw_transcript,
                asr_transcript: None,
                final_text: item.final_text,
                mode: item.mode,
                style_pack_id: Some(item.style_pack_id),
                translation_active: item.translated,
                polish_source: None,
                app_bundle_id: None,
                app_name: None,
                window_key: item.edit_anchor_id.map(|anchor| format!("ios-keyboard-anchor:{anchor}")),
                insert_status: HistoryInsertStatus::Inserted,
                error_code: None,
                duration_ms: Some(item.duration_ms),
                dictionary_entry_count: None,
                has_audio_recording: Some(false),
                asr_provider: Some(item.asr_provider),
                asr_model: Some(item.asr_model),
                llm_provider: item.llm_provider,
                llm_model: item.llm_model,
                pipeline_mode: Some("traditional".into()),
                asr_ms: None,
                polish_ms: None,
            },
            prefs.history_retention_days,
            prefs.history_max_entries,
        )?;
        Ok(json!({ "archived": true }))
    }
}
