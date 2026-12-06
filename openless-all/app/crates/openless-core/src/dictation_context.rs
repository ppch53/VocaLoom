//! Immutable configuration captured for one dictation session.
//!
//! Hosts and provider adapters receive this snapshot instead of re-reading
//! mutable preferences while recording, transcribing, polishing or inserting.

use std::sync::Arc;

use crate::audio::AudioProcessingConfig;
use crate::shared_types::{
    AndroidInsertStrategy, ChineseScriptPreference, MacosNewlineMode, OutputLanguagePreference,
    PasteShortcut, PipelineMode, UserPreferences, WindowsInsertionMode,
    WindowsSendInputNewlineMode,
};
use crate::style_packs::{translation_effective, StylePack};
use crate::types::{DictationSession, PolishMode};

pub const ASR_PROMPT_CHAR_BUDGET: usize = 240;

fn select_polish_model<'a>(
    raw_transcript: &str,
    primary_model: Option<&'a str>,
    fast_model: Option<&'a str>,
) -> (Option<&'a str>, &'static str, &'static str) {
    let Some(fast_model) = fast_model.map(str::trim).filter(|model| !model.is_empty()) else {
        return (primary_model, "primary", "fast_not_configured");
    };
    let transcript = raw_transcript.trim();
    let chars = transcript.chars().take(75).count();
    if chars >= 75 {
        (primary_model, "primary", "long")
    } else if chars >= 35
        && ["不对", "呸", "重来", "不是，", "不是,", "改成"]
            .iter()
            .any(|cue| transcript.contains(cue))
    {
        (primary_model, "primary", "self_correction")
    } else {
        (Some(fast_model), "fast", "short")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DictationAudioSource {
    #[default]
    Microphone,
    External,
}

/// Output intent for the current capture.
///
/// Android starts a capture before the user has decided whether it is an
/// ordinary dictation or a quick note. The terminal gesture resolves the
/// `Undecided` value without losing the already captured audio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DictationOutputTarget {
    #[default]
    ForegroundApp,
    /// Polished text delivered to a webhook without local history or audio retention.
    CloudNote,
    QuickNote,
    Undecided,
    /// Finish the current recording as a question without dictation insertion or polish.
    Qa,
    /// Keep a polished draft for explicit Voice Edit confirmation, without insertion or history.
    VoiceEdit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictationStartOptions {
    pub translation_requested: bool,
    pub audio_source: DictationAudioSource,
    pub insert_text: bool,
    /// The host commits the returned text itself, outside Core's TextInserter.
    pub external_insertion: bool,
    pub output_target: DictationOutputTarget,
    pub style_pack_id: Option<String>,
    pub front_app: Option<String>,
    pub cursor_context: Option<String>,
    /// Opaque identity of the window the caret is in, supplied by the host.
    /// Decides which recent dictations are eligible context (see
    /// [`eligible_polish_context_turns`]).
    pub window_key: Option<String>,
    pub learning_window_key: Option<String>,
}

impl Default for DictationStartOptions {
    fn default() -> Self {
        Self {
            translation_requested: false,
            audio_source: DictationAudioSource::Microphone,
            insert_text: true,
            external_insertion: false,
            output_target: DictationOutputTarget::ForegroundApp,
            style_pack_id: None,
            front_app: None,
            cursor_context: None,
            window_key: None,
            learning_window_key: None,
        }
    }
}

/// User intent that is only known when a recording is stopped.
///
/// Android's overlay keeps the existing gesture contract where a left swipe
/// while recording means "finish and translate". All mutable settings remain
/// frozen at start; this option may only select between the already captured
/// normal and translation polish paths. `raw_requested` follows the same
/// contract for the IME keyboard's own swipe-up-on-mic gesture: `Some(true)`
/// switches the already-captured context to PolishMode::Raw ("原文") instead
/// of whatever style pack/mode the session actually started with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DictationStopOptions {
    pub translation_requested: Option<bool>,
    pub raw_requested: Option<bool>,
    /// `Some(true)` finishes the active capture as a quick note;
    /// `Some(false)` explicitly finishes it as ordinary dictation.
    /// `None` preserves the current target, resolving Android's undecided
    /// capture to ordinary dictation.
    pub quick_note: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInvocation {
    /// Stable channel identifier used to read channel-scoped credentials.
    /// This is deliberately distinct from `provider_type`: users may configure
    /// multiple channels backed by the same provider protocol.
    pub provider_id: String,
    /// Protocol/implementation routing key such as `volcengine`, `deepseek`,
    /// or `openai-compatible`.
    pub provider_type: String,
    pub model: Option<String>,
    pub language: Option<String>,
    pub prompt: Option<String>,
    /// Optional native runtime selector frozen with the session (for example
    /// Foundry `auto`/`gpu`/`cpu`). Cloud providers normally leave it empty.
    pub runtime: Option<String>,
    /// Native model retention policy captured at session start.
    pub keep_loaded_secs: Option<u32>,
}

pub(crate) struct DictationProviderInvocations {
    pub asr: ProviderInvocation,
    pub llm: ProviderInvocation,
    pub omni: ProviderInvocation,
}

impl DictationProviderInvocations {
    pub(crate) fn new(
        asr: ProviderInvocation,
        llm: ProviderInvocation,
        omni: ProviderInvocation,
    ) -> Self {
        Self { asr, llm, omni }
    }
}

/// How much of the three-layer context this capture is allowed to read.
///
/// The hard gate (`evaluate_gate`) decides *whether* anything may be read at
/// all; the scope only decides how far out the read goes. Denylisted apps and
/// URL prefixes keep the pre-existing cursor layer and skip the outer layers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CaptureScope {
    /// Cursor layer only.
    CursorOnly,
    /// Cursor layer, surrounding input box, visible window text and browser metadata.
    #[default]
    Full,
}

/// Browser metadata for the window the caret lives in.
///
/// `url`/`domain` are read from the nearest `AXWebArea` ancestor; `title` is
/// best-effort (`AXTitle` of the same element, then of the window).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserContext {
    pub url: String,
    pub domain: String,
    pub title: Option<String>,
}

/// Layers collected **concurrently with the recording** by the host capture
/// thread, attached to the session just before finalization.
///
/// Every field is optional and every layer has its own budget: a short
/// utterance (released before the thread finished) still finalizes, with
/// `partial = true` and whatever layers made it in time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnrichedContext {
    /// Caret neighbourhood re-read on the capture thread (after Enhanced UI was
    /// written); replaces the millisecond-scale read taken at key-down.
    pub cursor_before: Option<String>,
    pub cursor_after: Option<String>,
    /// Text around the input box, up to the outer budget.
    pub surrounding_before: Option<String>,
    pub surrounding_after: Option<String>,
    /// Visible text of the frontmost window, cleaned and capped.
    pub window_visible: Option<String>,
    pub browser: Option<BrowserContext>,
    /// Which layers were permitted for this app/URL.
    pub scope: CaptureScope,
    pub elapsed_ms: u64,
    /// Some layer ran out of budget or time; the snapshot is short, not wrong.
    pub partial: bool,
    /// Per-layer summary for the structured log, e.g. `cursor=1 outer=1 window=1 browser=0`.
    pub layers: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictationPolishContext {
    pub mode: PolishMode,
    pub style_pack_id: String,
    pub style_system_prompt: String,
    pub hotwords: Vec<String>,
    pub working_languages: Vec<String>,
    pub translation_target_language: String,
    pub translation_active: bool,
    pub edit_plan_input: bool,
    /// Selected text uses its own prompt envelope, separate from voice transcripts.
    pub selection_input: bool,
    pub chinese_script_preference: ChineseScriptPreference,
    pub output_language_preference: OutputLanguagePreference,
    pub llm_thinking_enabled: bool,
    pub fast_polish_model: Option<String>,
    pub recent_session_terms: Vec<String>,
    pub context_window_minutes: u32,
    /// Transcripts with at most this many non-whitespace characters skip
    /// polish (0 = off). See `DictationContext::skips_polish_for_short_text`.
    pub polish_skip_max_chars: u32,
    pub front_app: Option<String>,
    pub cursor_context: Option<String>,
    /// Identity of the input window, for the same-window history filter. Opaque:
    /// the host hashes the app and the window title so no title is ever stored.
    pub window_key: Option<String>,
    /// Outer layers collected while recording; `None` when the switch is off or
    /// the capture thread had nothing to add (the prompt is then unchanged).
    pub enriched: Option<EnrichedContext>,
    /// Newest-first turns captured when the session starts.
    pub prior_turns: Vec<PolishHistoryTurn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolishHistoryTurn {
    pub raw_text: String,
    pub polished_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictationInsertionContext {
    pub enabled: bool,
    pub external_insertion: bool,
    pub observe_edits: bool,
    pub learning_window_key: Option<String>,
    pub streaming: bool,
    pub save_streamed_text_to_clipboard: bool,
    /// Show the live transcript as an underlined composition in the target (Windows TSF).
    pub composition_input: bool,
    pub restore_clipboard_after_paste: bool,
    pub paste_shortcut: PasteShortcut,
    pub windows_insertion_mode: WindowsInsertionMode,
    pub windows_sendinput_newline_mode: WindowsSendInputNewlineMode,
    pub macos_newline_mode: MacosNewlineMode,
    pub allow_non_tsf_fallback: bool,
    pub android_insert_strategy: AndroidInsertStrategy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingPlan {
    pub microphone_device_name: Option<String>,
    /// AEC 的扬声器参考源：空字符串 = 自动选默认监听源，`"off"` = 不采集参考。
    pub aec_reference_device_name: String,
    /// The physical hotkey generation that owns a provisional capture, when
    /// this context is promoted from the native staging path.
    pub capture_generation: Option<u64>,
    pub mute_during_recording: bool,
    /// Buffer the whole recording and start ASR only after the recorder stops.
    pub transcribe_after_stop: bool,
    /// Whether the Host may create an audio archive at all. QA/Selection Voice
    /// keep PCM in memory; successful-recording retention is a separate policy.
    pub archive_enabled: bool,
    pub archive_successful_recording: bool,
    /// 主档案（`<session>.wav`）写「处理后」的 PCM。调试录音两个开关都关时为
    /// false；quick note / undecided 这类功能必需档案永远为 true。
    pub archive_processed: bool,
    /// 额外再写一份「处理前」的 `<session>.raw.wav` 供 A/B 对照。
    pub archive_raw: bool,
    /// A quick-note or undecided Android capture must not silently continue
    /// without a disk archive when its path cannot be created.
    pub archive_required: bool,
    pub retention_days: u32,
    pub max_entries: Option<u32>,
    pub silence_after_ms: Option<u64>,
    pub audio_processing: AudioProcessingConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictationContext {
    pub audio_source: DictationAudioSource,
    pub output_target: DictationOutputTarget,
    pub(crate) normal_archive_successful_recording: bool,
    pub(crate) external_insertion_requested: bool,
    pub recording: RecordingPlan,
    pub pipeline_mode: PipelineMode,
    pub correction_rules: Vec<crate::types::CorrectionRule>,
    /// Runtime-only commands, captured only for voice-started dictation.
    pub voice_activation: Option<crate::voice_activation::VoiceActivationTextPolicy>,
    pub asr: ProviderInvocation,
    /// Local model a failed cloud ASR call is retried with, frozen at session
    /// start (see local_asr_fallback()); None when the fallback doesn't apply.
    pub asr_fallback: Option<ProviderInvocation>,
    pub llm: ProviderInvocation,
    /// Raw may start without an LLM. If translation is requested at stop,
    /// preserve the start-time resolution failure instead of using a disabled
    /// channel or silently selecting a newly configured provider.
    pub deferred_llm_error: Option<crate::errors::BackendError>,
    /// Preserve the selected polish style while plain dictation temporarily
    /// uses Raw because its LLM channel is not configured. The capture can be
    /// retargeted to a destination that still requires polish before stopping.
    pub(crate) unconfigured_llm_raw: Option<(PolishMode, String)>,
    pub omni: ProviderInvocation,
    pub polish: DictationPolishContext,
    pub insertion: DictationInsertionContext,
    /// Diagnostic-log source hint set by the host that started the session
    /// (iOS: "compatibility" for keyboard commands, "mainApp" otherwise).
    /// `None` falls back to the platform default at persist time.
    pub diagnostic_source: Option<&'static str>,
}

impl Default for DictationContext {
    fn default() -> Self {
        let preferences = UserPreferences::default();
        let style_pack = crate::style_packs::builtin_style_pack_for_mode(preferences.default_mode);
        Self::capture(
            &preferences,
            &style_pack,
            DictationProviderInvocations::new(
                ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_omni_provider.clone()),
            ),
            Vec::new(),
            Vec::new(),
            &DictationStartOptions::default(),
        )
    }
}

impl DictationContext {
    pub(crate) fn capture(
        preferences: &UserPreferences,
        style_pack: &StylePack,
        providers: DictationProviderInvocations,
        hotwords: Vec<String>,
        recent_history: Vec<DictationSession>,
        options: &DictationStartOptions,
    ) -> Self {
        let DictationProviderInvocations {
            mut asr,
            mut llm,
            omni,
        } = providers;
        let hotwords = normalize_hotwords(hotwords);
        let translation_target_language =
            preferences.translation_target_language.trim().to_string();
        let translation_active = translation_effective(
            options.translation_requested,
            &translation_target_language,
            &preferences.working_languages,
        );
        // Keep network streaming independent from target insertion. Generated
        // text must pass the output guard before the first target write, even
        // when an older installation still has streamingInsert enabled.
        let generated_output = translation_active
            || style_pack.base_mode != PolishMode::Raw
            || style_pack.prompt
                != crate::style_packs::default_style_system_prompt_for_mode(PolishMode::Raw);
        let (fallback_asr_model, fallback_asr_language) =
            selected_asr_details(preferences, &asr.provider_type);
        if asr.model.is_none() {
            asr.model = fallback_asr_model;
        }
        if asr.language.is_none() {
            asr.language = fallback_asr_language;
        }
        if matches!(
            asr.provider_type.as_str(),
            "foundry-local" | "foundry-whisper" | "foundry-local-whisper"
        ) {
            if asr.runtime.is_none() {
                asr.runtime = non_blank(&preferences.foundry_local_runtime_source);
            }
            if asr.keep_loaded_secs.is_none() {
                asr.keep_loaded_secs = Some(preferences.foundry_local_asr_keep_loaded_secs);
            }
        } else if matches!(
            asr.provider_type.as_str(),
            "sherpa-onnx" | "sherpa-onnx-local"
        ) {
            if asr.keep_loaded_secs.is_none() {
                asr.keep_loaded_secs = Some(preferences.sherpa_onnx_keep_loaded_secs);
            }
        } else if matches!(
            asr.provider_type.as_str(),
            "local-qwen3" | "local-qwen3-mlx" | "local-qwen3-c" | "local-whisper" | "apple-whisper"
        ) && asr.keep_loaded_secs.is_none()
        {
            asr.keep_loaded_secs = Some(preferences.local_asr_keep_loaded_secs);
        }
        asr.prompt = build_asr_prompt(&hotwords);
        if llm.model.is_none() {
            llm.model = style_pack
                .recommended_model
                .clone()
                .and_then(non_blank_owned);
        }
        let prior_turns =
            eligible_polish_context_turns(
                recent_history,
                &style_pack.id,
                translation_active,
                options.window_key.as_deref(),
            );
        let asr_fallback = local_asr_fallback(
            preferences,
            &asr,
            crate::shared_types::PlatformCapabilities::current().supports_local_asr,
        );
        // 老版本只有总开关 `recordAudioForDebug`，两个子开关是后加的。升级后这两个
        // 字段都是 false，如果直接按「两个都没开就不落盘」处理，已经打开调试录音的
        // 用户会突然一段都录不到。所以两个子开关都没开时按「保存处理后」算。
        let debug_both_off =
            !preferences.debug_archive_processed && !preferences.debug_archive_raw;
        let debug_keep_processed =
            preferences.record_audio_for_debug && (preferences.debug_archive_processed || debug_both_off);
        let debug_keep_raw = preferences.record_audio_for_debug && preferences.debug_archive_raw;
        Self {
            audio_source: options.audio_source,
            output_target: options.output_target,
            diagnostic_source: None,
            normal_archive_successful_recording: preferences.record_audio_for_debug,
            external_insertion_requested: options.external_insertion,
            recording: RecordingPlan {
                microphone_device_name: non_blank(&preferences.microphone_device_name),
                aec_reference_device_name: preferences.aec_reference_device_name.clone(),
                capture_generation: None,
                mute_during_recording: preferences.mute_during_recording,
                // TextStream is explicitly a live ASR module; do not let an old
                // batch-mode preference silently buffer its entire recording.
                transcribe_after_stop: preferences.stable_transcription_enabled
                    && asr.provider_type != "experimental-textstream",
                archive_enabled: true,
                archive_successful_recording: matches!(
                    options.output_target,
                    DictationOutputTarget::QuickNote | DictationOutputTarget::Undecided
                ) || debug_keep_processed
                    || debug_keep_raw,
                // 功能必需档案（quick note / undecided）始终存处理后的 PCM；
                // 调试录音则由两个开关决定，见上面 `debug_keep_*` 的迁移说明。
                archive_processed: matches!(
                    options.output_target,
                    DictationOutputTarget::QuickNote | DictationOutputTarget::Undecided
                ) || debug_keep_processed,
                archive_raw: debug_keep_raw,
                archive_required: matches!(
                    options.output_target,
                    DictationOutputTarget::QuickNote | DictationOutputTarget::Undecided
                ),
                retention_days: preferences.history_retention_days,
                // Recordings and transcript history have independent caps in
                // the UI; only the age limit is shared with history.
                max_entries: preferences.audio_recording_max_entries,
                silence_after_ms: (preferences.silence_auto_stop_enabled
                    && preferences.hotkey.mode == crate::shared_types::HotkeyMode::Toggle)
                    .then(|| (preferences.silence_auto_stop_seconds * 1_000.0).round() as u64),
                audio_processing: AudioProcessingConfig {
                    enhancement_enabled: preferences.audio_enhancement_enabled,
                    echo_cancellation_enabled: preferences.echo_cancellation_enabled,
                    dsp: preferences.audio_dsp,
                },
            },
            pipeline_mode: crate::shared_types::effective_pipeline_mode(
                preferences.multimodal_pipeline_enabled,
                preferences.pipeline_mode,
            ),
            correction_rules: Vec::new(),
            voice_activation: None,
            asr,
            asr_fallback,
            llm,
            deferred_llm_error: None,
            unconfigured_llm_raw: None,
            omni,
            polish: DictationPolishContext {
                mode: style_pack.base_mode,
                style_pack_id: style_pack.id.clone(),
                style_system_prompt: style_pack.prompt.clone(),
                hotwords,
                working_languages: preferences.working_languages.clone(),
                translation_target_language,
                translation_active,
                edit_plan_input: false,
                selection_input: false,
                chinese_script_preference: preferences.chinese_script_preference,
                output_language_preference: preferences.output_language_preference,
                llm_thinking_enabled: preferences.llm_thinking_enabled,
                fast_polish_model: None,
                recent_session_terms: Vec::new(),
                context_window_minutes: preferences.polish_context_window_minutes,
                polish_skip_max_chars: preferences.polish_skip_max_chars,
                front_app: options.front_app.clone().and_then(non_blank_owned),
                cursor_context: options.cursor_context.clone().and_then(non_blank_owned),
                window_key: options.window_key.clone().and_then(non_blank_owned),
                enriched: None,
                prior_turns,
            },
            insertion: DictationInsertionContext {
                enabled: options.insert_text
                    && !matches!(
                        options.output_target,
                        DictationOutputTarget::QuickNote
                            | DictationOutputTarget::Qa
                            | DictationOutputTarget::VoiceEdit
                    ),
                external_insertion: options.external_insertion
                    && options.output_target == DictationOutputTarget::ForegroundApp,
                observe_edits: preferences.vocabulary_learning_enabled,
                learning_window_key: options
                    .learning_window_key
                    .clone()
                    .and_then(non_blank_owned),
                // An undecided Android capture must not stream text into the
                // foreground app before the terminal gesture classifies it.
                streaming: !matches!(
                    options.output_target,
                    DictationOutputTarget::Undecided
                        | DictationOutputTarget::QuickNote
                        | DictationOutputTarget::Qa
                        | DictationOutputTarget::VoiceEdit
                ) && preferences.streaming_insert
                    && !generated_output,
                save_streamed_text_to_clipboard: preferences.streaming_insert_save_clipboard,
                // Composition display is a TSF text-service feature; other insertion
                // modes have no underlined preedit channel.
                composition_input: cfg!(target_os = "windows")
                    && !generated_output
                    && preferences.windows_composition_input
                    && preferences.windows_insertion_mode == WindowsInsertionMode::Tsf,
                restore_clipboard_after_paste: preferences.restore_clipboard_after_paste,
                paste_shortcut: preferences.paste_shortcut,
                windows_insertion_mode: preferences.windows_insertion_mode,
                windows_sendinput_newline_mode: preferences.windows_sendinput_newline_mode,
                macos_newline_mode: crate::streaming_insert::resolve_macos_newline_mode(
                    preferences.macos_newline_mode,
                    options.front_app.as_deref(),
                ),
                allow_non_tsf_fallback: preferences.allow_non_tsf_insertion_fallback,
                android_insert_strategy: preferences.android_insert_strategy,
            },
        }
    }

    /// Assemble the context envelope (Step 7) from what the host collected.
    ///
    /// Returns `None` — leaving the prompt byte-identical to the build without an
    /// envelope — when there is no enriched snapshot at all. That is deliberate:
    /// the envelope exists to carry the outer layers, and a user whose capture is
    /// switched off must not suddenly get an `<app_context>` block duplicating the
    /// front-app line the system prompt already has.
    ///
    /// Blocks that came back empty are dropped rather than rendered empty.
    pub fn context_envelope(
        &self,
        raw_text: &str,
    ) -> Option<crate::prompt_compose::ContextEnvelope> {
        let Some(enriched) = self.polish.enriched.as_ref() else {
            return (!self.polish.recent_session_terms.is_empty()).then(|| {
                crate::prompt_compose::ContextEnvelope {
                    recent_session_terms: self.polish.recent_session_terms.clone(),
                    ..Default::default()
                }
            });
        };
        let browser = enriched.browser.as_ref().map(|browser| {
            // The domain identifies the page; the title names the document. The
            // title is another app's text, so it gets the same treatment as any
            // other untrusted field: newlines stripped, length capped.
            let title: String = browser
                .title
                .as_deref()
                .unwrap_or_default()
                .chars()
                .filter(|c| *c != '\n' && *c != '\r' && *c != '<' && *c != '>')
                .take(120)
                .collect();
            let title = title.trim();
            if title.is_empty() {
                browser.domain.clone()
            } else {
                format!("{} · {title}", browser.domain)
            }
        });
        // Full captures can use the wider 1000-character surroundings. Resolve
        // each side separately: a partial outer read must not erase a caret side
        // that was available. CursorOnly captures keep the 600-character layer,
        // even when the shared host read also populated wider surroundings.
        let full_capture = enriched.scope == CaptureScope::Full;
        let before = enriched
            .surrounding_before
            .as_deref()
            .filter(|text| full_capture && !text.trim().is_empty())
            .or(enriched.cursor_before.as_deref());
        let after = enriched
            .surrounding_after
            .as_deref()
            .filter(|text| full_capture && !text.trim().is_empty())
            .or(enriched.cursor_after.as_deref());
        let surrounding = match (before, after) {
            (before, after)
                if before.is_some_and(|text| !text.trim().is_empty())
                    || after.is_some_and(|text| !text.trim().is_empty()) =>
            {
                Some(crate::prompts::cursor_context_input(
                    before.unwrap_or_default(),
                    after.unwrap_or_default(),
                ))
            }
            // An empty/failed re-read must preserve the marked key-down context.
            _ => self.polish.cursor_context.clone(),
        };
        Some(crate::prompt_compose::ContextEnvelope {
            front_app: self.polish.front_app.clone(),
            browser: browser.filter(|value| !value.trim().is_empty()),
            personal_dictionary: self.dictionary_hits(raw_text),
            recent_session_terms: self.polish.recent_session_terms.clone(),
            window_visible: if full_capture {
                enriched.window_visible.clone()
            } else {
                None
            },
            input_box_surrounding: surrounding,
        })
    }

    /// Correction rules that actually fire on this transcript, as
    /// `(what was heard, what the user wants)`.
    ///
    /// Only the rules that hit: an untouched dictionary dumped into the prompt is
    /// noise the model has to read every time, and the enabled phrases already ride
    /// in the system prompt's hotword block. The match itself reuses the tested
    /// literal matcher, so the prompt and the post-polish rewrite agree on what
    /// counts as a hit.
    fn dictionary_hits(&self, raw_text: &str) -> Vec<(String, String)> {
        const MAX_HITS: usize = 20;
        let mut hits: Vec<(String, String)> = Vec::new();
        for rule in &self.correction_rules {
            if hits.len() >= MAX_HITS {
                break;
            }
            if !rule.enabled || rule.source != crate::types::RuleSource::Manual {
                continue;
            }
            let pattern = rule.pattern.trim();
            if pattern.is_empty() || hits.iter().any(|(heard, _)| heard == pattern) {
                continue;
            }
            if rule_matches_transcript(raw_text, pattern, &rule.replacement) {
                hits.push((pattern.to_string(), rule.replacement.clone()));
            }
        }
        hits
    }

    pub fn with_capture_generation(&self, generation: Option<u64>) -> Self {
        let mut next = self.clone();
        next.recording.capture_generation = generation;
        next
    }

    /// Attach the layers the host collected while the user was speaking.
    ///
    /// A re-read caret neighbourhood wins over the read taken at key-down (it
    /// is the one Enhanced UI was enabled for). `None` leaves the context
    /// byte-identical to the original build, so the switch being off is
    /// observable in the prompt, not just in a log line.
    pub fn with_enriched(&self, enriched: Option<EnrichedContext>) -> Self {
        let Some(enriched) = enriched else {
            return self.clone();
        };
        let mut next = self.clone();
        if let (Some(before), Some(after)) = (&enriched.cursor_before, &enriched.cursor_after) {
            if !before.trim().is_empty() || !after.trim().is_empty() {
                next.polish.cursor_context =
                    Some(crate::prompts::cursor_context_input(before, after));
            }
        }
        next.polish.enriched = Some(enriched);
        next
    }

    pub fn with_output_target(&self, target: DictationOutputTarget) -> Self {
        let mut next = self.clone();
        next.output_target = target;
        next.insertion.external_insertion =
            self.external_insertion_requested && target == DictationOutputTarget::ForegroundApp;
        let normal_archive_processed = self.normal_archive_successful_recording
            && (self.recording.archive_processed || !self.recording.archive_raw);
        let normal_archive_raw =
            self.normal_archive_successful_recording && self.recording.archive_raw;
        match target {
            DictationOutputTarget::CloudNote => {
                next.insertion.enabled = false;
                next.insertion.streaming = false;
                next.recording.archive_successful_recording = false;
                next.recording.archive_processed = false;
                next.recording.archive_raw = false;
                next.recording.archive_required = false;
            }
            DictationOutputTarget::Qa => {
                next.polish.translation_active = false;
                next.insertion.enabled = false;
                next.insertion.streaming = false;
                next.recording.archive_successful_recording =
                    self.normal_archive_successful_recording;
                next.recording.archive_processed = normal_archive_processed;
                next.recording.archive_raw = normal_archive_raw;
                next.recording.archive_required = false;
            }
            DictationOutputTarget::VoiceEdit => {
                next.insertion.enabled = false;
                next.insertion.streaming = false;
                next.recording.archive_successful_recording =
                    self.normal_archive_successful_recording;
                next.recording.archive_processed = normal_archive_processed;
                next.recording.archive_raw = normal_archive_raw;
                next.recording.archive_required = false;
            }
            DictationOutputTarget::QuickNote => {
                next.insertion.enabled = false;
                next.insertion.streaming = false;
                next.recording.archive_successful_recording = true;
                next.recording.archive_processed = true;
                next.recording.archive_required = true;
            }
            DictationOutputTarget::ForegroundApp => {
                if self.output_target == DictationOutputTarget::Undecided {
                    next.insertion.enabled = true;
                    next.insertion.streaming = false;
                }
                next.recording.archive_successful_recording =
                    next.normal_archive_successful_recording();
                next.recording.archive_processed = normal_archive_processed;
                next.recording.archive_raw = normal_archive_raw;
                next.recording.archive_required = false;
            }
            DictationOutputTarget::Undecided => {
                next.insertion.enabled = true;
                next.insertion.streaming = false;
                next.recording.archive_successful_recording = true;
                next.recording.archive_processed = true;
                next.recording.archive_required = true;
            }
        }
        next.restore_or_apply_unconfigured_llm_raw();
        next
    }

    fn normal_archive_successful_recording(&self) -> bool {
        self.normal_archive_successful_recording
    }

    fn restore_or_apply_unconfigured_llm_raw(&mut self) {
        let Some((mode, prompt)) = self.unconfigured_llm_raw.clone() else {
            return;
        };
        if self.is_plain_dictation_output() && !self.polish.translation_active {
            self.polish.mode = PolishMode::Raw;
            self.polish.style_system_prompt =
                crate::style_packs::default_style_system_prompt_for_mode(PolishMode::Raw);
        } else {
            self.polish.mode = mode;
            self.polish.style_system_prompt = prompt;
        }
    }

    pub fn effective_polish_prompts(&self, raw_text: &str) -> (String, String) {
        let style_system_prompt = if self.polish.translation_active {
            crate::prompt_compose::build_polish_translate_system_prompt(
                &self.polish.style_system_prompt,
                &self.polish.translation_target_language,
            )
        } else {
            self.polish.style_system_prompt.clone()
        };
        let envelope = self.context_envelope(raw_text);
        let (system, user) = crate::prompt_compose::compose_polish_prompts_for_input(
            raw_text,
            self.polish.mode,
            &self.polish.hotwords,
            &style_system_prompt,
            &self.polish.working_languages,
            self.polish.chinese_script_preference,
            self.polish.output_language_preference,
            self.polish.front_app.as_deref(),
            self.polish.cursor_context.as_deref(),
            envelope.as_ref(),
            !self.polish.prior_turns.is_empty(),
            self.polish.edit_plan_input,
        );
        let user = if self.polish.selection_input && !self.polish.edit_plan_input {
            crate::prompts::selection_user_prompt(raw_text)
        } else {
            user
        };
        (system, user)
    }

    /// Build the exact system prompt captured for this session.
    pub fn effective_polish_system_prompt(&self) -> String {
        self.effective_polish_prompts("").0
    }

    /// Match the legacy dictation rule: the untouched built-in Raw style is a
    /// true passthrough and must not require an LLM channel or open an LLM request.
    /// A custom Raw prompt and every translation request still use the
    /// polisher.
    pub fn uses_llm_polisher(&self) -> bool {
        self.output_target != DictationOutputTarget::Qa
            && (self.polish.translation_active
                || self.polish.mode != PolishMode::Raw
                || self.polish.style_system_prompt
                    != crate::style_packs::default_style_system_prompt_for_mode(PolishMode::Raw))
    }

    pub(crate) fn guards_polish_output(&self) -> bool {
        !self.polish.edit_plan_input
            && !self.polish.selection_input
            && !matches!(
                self.output_target,
                DictationOutputTarget::Qa | DictationOutputTarget::VoiceEdit
            )
    }

    /// Plain dictation whose polished text is simply inserted or saved. Voice Edit
    /// needs the LLM's draft, Cloud Note delivers polished output, and Q&A never
    /// polishes; those keep their existing LLM semantics (issue #1032).
    pub(crate) fn is_plain_dictation_output(&self) -> bool {
        matches!(
            self.output_target,
            DictationOutputTarget::ForegroundApp
                | DictationOutputTarget::QuickNote
                | DictationOutputTarget::Undecided
        ) && !self.polish.edit_plan_input
            && !self.polish.selection_input
    }

    pub(crate) fn route_polish_model(
        mut self: Arc<Self>,
        raw_transcript: &str,
    ) -> (Arc<Self>, bool) {
        if !self.is_plain_dictation_output() {
            return (self, false);
        }
        let primary = self
            .llm
            .model
            .as_deref()
            .or_else(|| crate::provider_rules::default_llm_model(&self.llm.provider_type));
        let fast = self.polish.fast_polish_model.as_deref().map(str::trim);
        let (model, route, reason) = select_polish_model(
            raw_transcript,
            primary,
            fast.filter(|fast| Some(*fast) != primary),
        );
        log::info!(
            "[polish-route] route={route} reason={reason} model={}",
            model.unwrap_or("(provider default)")
        );
        if route == "fast" {
            let selected = model.map(str::to_owned);
            Arc::make_mut(&mut self).llm.model = selected;
        }
        (self, route == "fast")
    }

    /// Issue #1032: a short transcript (at most `polish_skip_max_chars`
    /// non-whitespace characters) is inserted as raw ASR text without an LLM
    /// call. Translation is never skipped because its output language differs
    /// from the transcript. A threshold of 0 disables the rule.
    pub fn skips_polish_for_short_text(&self, transcript: &str) -> bool {
        if self.polish.polish_skip_max_chars == 0
            || self.polish.translation_active
            || !self.is_plain_dictation_output()
        {
            return false;
        }
        let chars = transcript.chars().filter(|c| !c.is_whitespace()).count();
        chars <= self.polish.polish_skip_max_chars as usize
    }

    pub(crate) fn with_translation_requested(&self, requested: bool) -> Self {
        let mut updated = self.clone();
        updated.polish.translation_active = translation_effective(
            requested,
            &updated.polish.translation_target_language,
            &updated.polish.working_languages,
        );
        updated.restore_or_apply_unconfigured_llm_raw();
        updated
    }

    /// Mark this session as using Raw only because its LLM channel is not
    /// configured. Keep the original style so a later destination change can
    /// restore the polish path.
    pub(crate) fn with_unconfigured_llm_raw(&self) -> Self {
        let mut updated = self.clone();
        if updated.unconfigured_llm_raw.is_none() {
            updated.unconfigured_llm_raw = Some((
                updated.polish.mode,
                updated.polish.style_system_prompt.clone(),
            ));
        }
        updated.restore_or_apply_unconfigured_llm_raw();
        updated
    }

    /// Switches to the built-in Raw ("原文") style at stop time, the same
    /// way with_translation_requested() switches translation on — matches
    /// the exact mode+prompt pair uses_llm_polisher() checks for the
    /// "untouched built-in Raw style" passthrough case, so this genuinely
    /// skips the LLM polish step (not just prompts it to pass the text
    /// through unchanged).
    pub(crate) fn with_raw_requested(&self, requested: bool) -> Self {
        if !requested {
            return self.clone();
        }
        let mut updated = self.clone();
        updated.polish.mode = PolishMode::Raw;
        updated.polish.style_system_prompt =
            crate::style_packs::default_style_system_prompt_for_mode(PolishMode::Raw);
        updated
    }
}

impl ProviderInvocation {
    pub fn new(provider_id: impl Into<String>, provider_type: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            provider_type: provider_type.into(),
            model: None,
            language: None,
            prompt: None,
            runtime: None,
            keep_loaded_secs: None,
        }
    }

    pub fn for_provider(provider_id: impl Into<String>) -> Self {
        let provider_id = provider_id.into();
        Self::new(provider_id.clone(), provider_id)
    }
}

pub fn build_asr_prompt(phrases: &[String]) -> Option<String> {
    let mut included = Vec::new();
    let mut used_chars = 0_usize;
    for phrase in phrases {
        let phrase = phrase.trim();
        if phrase.is_empty() {
            continue;
        }
        let added = phrase.chars().count() + usize::from(!included.is_empty()) * 2;
        if used_chars + added + 1 > ASR_PROMPT_CHAR_BUDGET {
            continue;
        }
        included.push(phrase);
        used_chars += added;
    }
    if included.is_empty() {
        return None;
    }
    Some(format!("{}.", included.join(", ")))
}

/// Keep only recent successful turns from the same style pack. The input and
/// output are newest-first so providers can reverse them when building chat
/// messages.
/// Which recent dictations may be sent as context.
///
/// ## Two budgets, and why the key changes them
///
/// Without a window key this falls back to the pre-Step-7 rule: the two newest
/// turns of the same style pack, whatever app they came from. That is what every
/// existing installation gets, and the reason the unkeyed path is byte-identical.
///
/// With a key, only turns from **that** window qualify, and the budget rises to
/// three: the turns now genuinely continue the same text, so a third one is
/// context instead of noise. Turns whose key is missing do not qualify — a session
/// with no key is not known to be the same window, and sending the wrong window's
/// text is worse than sending less.
pub fn eligible_polish_context_turns(
    sessions: Vec<DictationSession>,
    active_style_pack_id: &str,
    current_translation_active: bool,
    window_key: Option<&str>,
) -> Vec<PolishHistoryTurn> {
    const MAX_UNKEYED_TURNS: usize = 2;
    const MAX_SAME_WINDOW_TURNS: usize = 3;

    let (max_turns, window_key) = match window_key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => (MAX_SAME_WINDOW_TURNS, Some(key)),
        None => (MAX_UNKEYED_TURNS, None),
    };

    sessions
        .into_iter()
        .filter(|session| session.error_code.is_none() && !session.final_text.trim().is_empty())
        .filter(|session| session.style_pack_id.as_deref() == Some(active_style_pack_id))
        .filter(|session| match window_key {
            Some(key) => session.window_key.as_deref() == Some(key),
            None => true,
        })
        .filter_map(|session| {
            let polished_text = if session.translation_active && !current_translation_active {
                session
                    .polish_source
                    .filter(|source| !source.trim().is_empty())?
            } else {
                session.final_text
            };
            Some(PolishHistoryTurn {
                raw_text: session.raw_transcript,
                polished_text,
            })
        })
        .take(max_turns)
        .collect()
}

/// Providers that recognize on this device: no network is involved, so a
/// session on one of them treats polish as optional (see dictation_engine).
pub(crate) fn is_local_asr_provider(provider: &str) -> bool {
    matches!(
        provider,
        "apple-speech"
            | "local-qwen3"
            | "local-qwen3-mlx"
            | "local-qwen3-c"
            | "local-whisper"
            | "apple-whisper"
            | "foundry-local"
            | "foundry-whisper"
            | "foundry-local-whisper"
            | "sherpa-onnx"
            | "sherpa-onnx-local"
    ) || crate::experimental_asr::ExperimentalAsrModel::from_provider(provider).is_some()
}

/// The sherpa-onnx model a failed cloud ASR call falls back to: only when the
/// user enabled it, this platform has local ASR, the session uses one of the
/// shared cloud providers (a local provider has nothing to fall back to) and a
/// model is selected. Built from the same preferences a manual switch to the
/// local model would use; whether the model is actually installed is left to
/// the native engine, which refuses to start without it.
pub(crate) fn local_asr_fallback(
    preferences: &UserPreferences,
    asr: &ProviderInvocation,
    local_asr_supported: bool,
) -> Option<ProviderInvocation> {
    if !preferences.local_asr_fallback_enabled
        || !local_asr_supported
        || !crate::cloud_providers::SHARED_CLOUD_ASR_PROVIDER_TYPES
            .contains(&asr.provider_type.as_str())
    {
        return None;
    }
    let provider = crate::local_asr_catalog::LocalAsrRuntime::SherpaOnnx.provider_id();
    let mut invocation = ProviderInvocation::new(provider, provider);
    invocation.model = Some(non_blank(&preferences.sherpa_onnx_model)?);
    invocation.language = non_blank(&preferences.sherpa_onnx_language_hint);
    invocation.keep_loaded_secs = Some(preferences.sherpa_onnx_keep_loaded_secs);
    invocation.prompt = asr.prompt.clone();
    Some(invocation)
}

fn selected_asr_details(
    preferences: &UserPreferences,
    provider: &str,
) -> (Option<String>, Option<String>) {
    match provider {
        "local-qwen3" | "local-qwen3-mlx" | "local-qwen3-c" => {
            (non_blank(&preferences.local_asr_active_model), None)
        }
        "local-whisper" | "apple-whisper" => {
            (non_blank(&preferences.local_whisper_active_model), None)
        }
        "foundry-local" | "foundry-whisper" | "foundry-local-whisper" => (
            non_blank(&preferences.foundry_local_asr_model),
            non_blank(&preferences.foundry_local_asr_language_hint),
        ),
        "sherpa-onnx" | "sherpa-onnx-local" => (
            non_blank(&preferences.sherpa_onnx_model),
            non_blank(&preferences.sherpa_onnx_language_hint),
        ),
        _ => (None, None),
    }
}

fn normalize_hotwords(hotwords: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for hotword in hotwords {
        let hotword = hotword.trim();
        if !hotword.is_empty() && !normalized.iter().any(|current| current == hotword) {
            normalized.push(hotword.to_string());
        }
    }
    normalized
}

fn non_blank(value: &str) -> Option<String> {
    non_blank_owned(value.to_string())
}

fn non_blank_owned(value: String) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// Whether either spelling of a rule occurs in the text that reaches polish.
///
/// The literal rules run **before** polish — `apply_correction_rules` rewrites the
/// ASR transcript in the engine — so by the time the envelope is assembled the
/// misheard spelling is normally gone, and "would rewriting the pattern change the
/// text?" then answers no for every rule. That is why `<personal_dictionary>`
/// arrived empty on real machines while the same rules worked in the transcript
/// itself. A rule counts as a hit when either:
///
/// * rewriting the pattern still changes the text — nothing rewrote it yet, or
/// * the corrected spelling is there — either the pre-pass rewrote it or the
///   recognizer already got it right. Both are useful dictionary context; this
///   fallback does not claim to prove which rules the pre-pass applied.
///
/// Both tests go through the same matcher, so ASCII case folding and the
/// script-aware boundaries agree with what actually happened to the transcript.
fn rule_matches_transcript(raw_text: &str, pattern: &str, replacement: &str) -> bool {
    if crate::correction::apply_rule(raw_text, pattern, replacement) != raw_text {
        return true;
    }
    // Deleting the correction changes the text exactly when it occurs in it.
    crate::correction::apply_rule(raw_text, replacement, "") != raw_text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style_packs::builtin_style_pack_for_mode;

    #[test]
    fn model_routing_obeys_unicode_length_and_self_correction_thresholds() {
        let primary = Some("sol");
        let fast = Some("luna");
        for unconfigured in [None, Some(" ")] {
            assert_eq!(
                select_polish_model("短句", primary, unconfigured),
                (primary, "primary", "fast_not_configured")
            );
        }
        assert_eq!(
            select_polish_model(&"字".repeat(74), primary, fast),
            (fast, "fast", "short")
        );
        assert_eq!(
            select_polish_model(&"字".repeat(75), primary, fast),
            (primary, "primary", "long")
        );
        assert_eq!(
            select_polish_model(&format!("{}不对", "字".repeat(32)), primary, fast),
            (fast, "fast", "short")
        );
        assert_eq!(
            select_polish_model(&format!("{}不对", "字".repeat(33)), primary, fast),
            (primary, "primary", "self_correction")
        );
    }

    fn fallback_preferences() -> UserPreferences {
        UserPreferences {
            local_asr_fallback_enabled: true,
            sherpa_onnx_model: "sense-voice-small-zh".into(),
            sherpa_onnx_language_hint: "zh".into(),
            sherpa_onnx_keep_loaded_secs: 300,
            ..UserPreferences::default()
        }
    }

    fn cloud_asr() -> ProviderInvocation {
        let cloud = crate::cloud_providers::SHARED_CLOUD_ASR_PROVIDER_TYPES[0];
        let mut asr = ProviderInvocation::new("my-cloud-channel", cloud);
        asr.prompt = Some("OpenLess.".into());
        asr
    }

    #[test]
    fn local_fallback_uses_the_selected_sherpa_model_and_its_settings() {
        let fallback = local_asr_fallback(&fallback_preferences(), &cloud_asr(), true).unwrap();
        assert_eq!(fallback.provider_type, "sherpa-onnx-local");
        assert_eq!(fallback.provider_id, "sherpa-onnx-local");
        assert_eq!(fallback.model.as_deref(), Some("sense-voice-small-zh"));
        assert_eq!(fallback.language.as_deref(), Some("zh"));
        assert_eq!(fallback.keep_loaded_secs, Some(300));
        // Hotwords carry over from the session's ASR prompt.
        assert_eq!(fallback.prompt.as_deref(), Some("OpenLess."));
    }

    #[test]
    fn local_fallback_needs_the_switch_local_asr_a_cloud_provider_and_a_model() {
        let preferences = fallback_preferences();
        let mut off = preferences.clone();
        off.local_asr_fallback_enabled = false;
        assert_eq!(local_asr_fallback(&off, &cloud_asr(), true), None);
        // Platforms without local ASR.
        assert_eq!(local_asr_fallback(&preferences, &cloud_asr(), false), None);
        // A local (or unknown) provider has nothing to fall back to.
        let local = ProviderInvocation::for_provider("sherpa-onnx-local");
        assert_eq!(local_asr_fallback(&preferences, &local, true), None);
        let unknown = ProviderInvocation::for_provider("experimental-textstream");
        assert_eq!(local_asr_fallback(&preferences, &unknown, true), None);
        let mut no_model = preferences.clone();
        no_model.sherpa_onnx_model = "  ".into();
        assert_eq!(local_asr_fallback(&no_model, &cloud_asr(), true), None);
    }

    #[test]
    fn selection_polish_uses_the_selected_text_envelope() {
        let mut context = DictationContext::default();
        context.polish.selection_input = true;
        let (_, user) = context.effective_polish_prompts("selected body");
        assert_eq!(user, crate::prompts::selection_user_prompt("selected body"));
        assert!(!user.contains("raw_transcript"));
    }

    #[test]
    fn textstream_stays_live_without_changing_the_users_batch_preference() {
        let preferences = UserPreferences {
            stable_transcription_enabled: true,
            ..UserPreferences::default()
        };
        let pack = builtin_style_pack_for_mode(PolishMode::Structured);
        for (provider, buffered) in [("experimental-textstream", false), ("volcengine", true)] {
            let context = DictationContext::capture(
                &preferences,
                &pack,
                DictationProviderInvocations::new(
                    ProviderInvocation::for_provider(provider),
                    ProviderInvocation::for_provider("openai"),
                    ProviderInvocation::for_provider("omni"),
                ),
                Vec::new(),
                Vec::new(),
                &DictationStartOptions::default(),
            );
            assert_eq!(context.recording.transcribe_after_stop, buffered);
        }
        assert!(preferences.stable_transcription_enabled);
    }

    #[test]
    fn context_is_an_owned_snapshot_of_session_preferences() {
        let mut preferences = UserPreferences {
            microphone_device_name: "USB microphone".to_string(),
            active_asr_provider: "local-qwen3".to_string(),
            active_llm_provider: "openai".to_string(),
            local_asr_active_model: "qwen3-asr-1.7b".to_string(),
            stable_transcription_enabled: true,
            audio_enhancement_enabled: true,
            audio_dsp: crate::AudioDspConfig {
                noise_reduction: crate::NoiseReduction::Purevox,
                noise_strength: 33,
                ..Default::default()
            },
            history_max_entries: Some(100),
            audio_recording_max_entries: Some(7),
            working_languages: vec!["简体中文".to_string(), "English".to_string()],
            translation_target_language: "English".to_string(),
            ..UserPreferences::default()
        };
        let pack = builtin_style_pack_for_mode(PolishMode::Structured);
        let context = DictationContext::capture(
            &preferences,
            &pack,
            DictationProviderInvocations::new(
                ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                ProviderInvocation::for_provider("omni"),
            ),
            vec!["OpenLess".to_string()],
            Vec::new(),
            &DictationStartOptions {
                translation_requested: true,
                style_pack_id: None,
                ..DictationStartOptions::default()
            },
        );

        preferences.microphone_device_name = "changed".to_string();
        preferences.active_asr_provider = "changed".to_string();
        preferences.stable_transcription_enabled = false;
        preferences.audio_dsp.noise_strength = 99;
        assert_eq!(
            context.recording.microphone_device_name.as_deref(),
            Some("USB microphone")
        );
        assert_eq!(context.asr.provider_id, "local-qwen3");
        assert!(context.recording.transcribe_after_stop);
        assert!(context.recording.audio_processing.enhancement_enabled);
        assert_eq!(
            context.recording.audio_processing.dsp.noise_reduction,
            crate::NoiseReduction::Purevox
        );
        assert_eq!(context.recording.audio_processing.dsp.noise_strength, 33);
        assert_eq!(context.asr.model.as_deref(), Some("qwen3-asr-1.7b"));
        // Audio archives have their own user-visible limit. History retention
        // may be much larger and must not silently override the recording cap.
        assert_eq!(context.recording.max_entries, Some(7));
        assert_eq!(
            context.insertion.windows_sendinput_newline_mode,
            preferences.windows_sendinput_newline_mode
        );
        assert_eq!(
            context.insertion.android_insert_strategy,
            preferences.android_insert_strategy
        );
        assert!(context.polish.translation_active);
        let prompt = context.effective_polish_system_prompt();
        assert!(prompt.contains("按当前风格润色并翻译"));
        assert!(prompt.contains("English"));
        assert!(prompt.contains(crate::prompt_compose::POLISH_TRANSLATE_TGT_MARKER));
    }

    #[test]
    fn asr_prompt_skips_entries_that_do_not_fit_without_dropping_later_ones() {
        let over_budget = "x".repeat(ASR_PROMPT_CHAR_BUDGET);
        let prompt = build_asr_prompt(&[over_budget, "OpenLess".to_string()]).unwrap();
        assert_eq!(prompt, "OpenLess.");
        assert!(prompt.chars().count() <= ASR_PROMPT_CHAR_BUDGET);
    }

    // 调试录音的两个开关独立生效：
    // - 总开关关 → 不落盘
    // - 总开关开、子开关都关（老版本只有总开关的配置）→ 主档案存处理后
    // - 只开处理后 → 主档案存处理后
    // - 只开处理前 → 主档案存原始（功能不减），不额外多一份
    // - 都开 → 主档案 + `<session>.raw.wav`
    // quick note 这类功能必需档案不受开关影响。
    #[test]
    fn debug_archive_switches_decide_what_the_host_writes() {
        fn plan(processed: bool, raw: bool) -> (bool, bool, bool) {
            let preferences = UserPreferences {
                record_audio_for_debug: true,
                debug_archive_processed: processed,
                debug_archive_raw: raw,
                ..UserPreferences::default()
            };
            let pack = builtin_style_pack_for_mode(preferences.default_mode);
            let context = DictationContext::capture(
                &preferences,
                &pack,
                DictationProviderInvocations::new(
                    ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                    ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                    ProviderInvocation::for_provider("omni"),
                ),
                Vec::new(),
                Vec::new(),
                &DictationStartOptions::default(),
            );
            (
                context.recording.archive_successful_recording,
                context.recording.archive_processed,
                context.recording.archive_raw,
            )
        }

        // 老配置迁移：只有总开关，两个子开关都没开 → 仍然保存处理后。
        assert_eq!(plan(false, false), (true, true, false));
        assert_eq!(plan(true, false), (true, true, false));
        assert_eq!(plan(false, true), (true, false, true));
        assert_eq!(plan(true, true), (true, true, true));

        // quick note 必须始终有处理后档案，否则播放与本地回退会失去 PCM。
        let preferences = UserPreferences {
            record_audio_for_debug: false,
            debug_archive_processed: false,
            debug_archive_raw: false,
            ..UserPreferences::default()
        };
        let pack = builtin_style_pack_for_mode(preferences.default_mode);
        let context = DictationContext::capture(
            &preferences,
            &pack,
            DictationProviderInvocations::new(
                ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                ProviderInvocation::for_provider("omni"),
            ),
            Vec::new(),
            Vec::new(),
            &DictationStartOptions {
                insert_text: false,
                output_target: DictationOutputTarget::QuickNote,
                ..DictationStartOptions::default()
            },
        );
        assert!(context.recording.archive_processed);
        assert!(!context.recording.archive_raw);
    }

    #[test]
    fn quick_note_target_forces_permanent_archive_and_skips_insertion() {
        let preferences = UserPreferences::default();
        let pack = builtin_style_pack_for_mode(preferences.default_mode);
        let context = DictationContext::capture(
            &preferences,
            &pack,
            DictationProviderInvocations::new(
                ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                ProviderInvocation::for_provider("omni"),
            ),
            Vec::new(),
            Vec::new(),
            &DictationStartOptions {
                insert_text: false,
                output_target: DictationOutputTarget::QuickNote,
                ..DictationStartOptions::default()
            },
        );

        assert_eq!(context.output_target, DictationOutputTarget::QuickNote);
        assert!(context.recording.archive_required);
        assert!(context.recording.archive_successful_recording);
        assert!(!context.insertion.enabled);
        assert!(!context.insertion.streaming);
    }

    #[test]
    fn undecided_capture_can_resolve_to_quick_note_at_stop() {
        let preferences = UserPreferences::default();
        let pack = builtin_style_pack_for_mode(preferences.default_mode);
        let context = DictationContext::capture(
            &preferences,
            &pack,
            DictationProviderInvocations::new(
                ProviderInvocation::for_provider(preferences.active_asr_provider.clone()),
                ProviderInvocation::for_provider(preferences.active_llm_provider.clone()),
                ProviderInvocation::for_provider("omni"),
            ),
            Vec::new(),
            Vec::new(),
            &DictationStartOptions {
                output_target: DictationOutputTarget::Undecided,
                ..DictationStartOptions::default()
            },
        );
        let quick_note = context.with_output_target(DictationOutputTarget::QuickNote);
        let ordinary = context.with_output_target(DictationOutputTarget::ForegroundApp);

        assert!(context.recording.archive_required);
        assert!(!context.insertion.streaming);
        assert!(!quick_note.insertion.enabled);
        assert!(quick_note.recording.archive_successful_recording);
        assert!(ordinary.insertion.enabled);
        assert_eq!(ordinary.output_target, DictationOutputTarget::ForegroundApp);
    }

    #[test]
    fn missing_llm_raw_fallback_restores_polish_for_retargeted_cloud_note() {
        let context = DictationContext::default();
        let original_mode = context.polish.mode;
        let original_prompt = context.polish.style_system_prompt.clone();

        let raw = context.with_unconfigured_llm_raw();
        assert_eq!(raw.polish.mode, PolishMode::Raw);
        assert!(!raw.uses_llm_polisher());

        let cloud_note = raw.with_output_target(DictationOutputTarget::CloudNote);
        assert_eq!(cloud_note.polish.mode, original_mode);
        assert_eq!(cloud_note.polish.style_system_prompt, original_prompt);
        assert!(cloud_note.uses_llm_polisher());

        let ordinary = cloud_note.with_output_target(DictationOutputTarget::ForegroundApp);
        assert_eq!(ordinary.polish.mode, PolishMode::Raw);
        assert!(!ordinary.uses_llm_polisher());
    }

    #[test]
    fn missing_llm_raw_fallback_restores_polish_for_translation() {
        let mut context = DictationContext::default();
        context.polish.translation_target_language = "English".to_string();
        context.polish.working_languages = vec!["中文".to_string(), "English".to_string()];
        let original_mode = context.polish.mode;
        let raw = context.with_unconfigured_llm_raw();

        let translated = raw.with_translation_requested(true);
        assert!(translated.polish.translation_active);
        assert_eq!(translated.polish.mode, original_mode);
        assert!(translated.uses_llm_polisher());

        let ordinary = translated.with_translation_requested(false);
        assert!(!ordinary.polish.translation_active);
        assert_eq!(ordinary.polish.mode, PolishMode::Raw);
        assert!(!ordinary.uses_llm_polisher());
    }

    #[test]
    fn native_and_experimental_asr_providers_are_local() {
        for provider in [
            "apple-speech",
            "experimental-sensevoice",
            "experimental-embedding-gemma",
            "experimental-textstream",
            "experimental-qwen3-gguf",
        ] {
            assert!(is_local_asr_provider(provider), "{provider}");
        }
        assert!(!is_local_asr_provider("volcengine"));
    }

    #[test]
    fn short_text_polish_skip_respects_threshold_and_translation() {
        let mut context = DictationContext::default();

        // 0 disables the rule entirely.
        context.polish.polish_skip_max_chars = 0;
        assert!(!context.skips_polish_for_short_text("确定"));

        context.polish.polish_skip_max_chars = 4;
        // Whitespace is not counted: "a b c d" is 4 characters.
        assert!(context.skips_polish_for_short_text("a b c d"));
        // Exactly at the limit skips; one over does not.
        assert!(context.skips_polish_for_short_text("确定重试"));
        assert!(!context.skips_polish_for_short_text("确定重试好"));

        // Translation output differs from the transcript, so it is never skipped.
        context.polish.translation_active = true;
        assert!(!context.skips_polish_for_short_text("确定"));

        // Voice Edit and Cloud Note depend on the LLM output; only plain dictation skips.
        context.polish.translation_active = false;
        context.output_target = DictationOutputTarget::VoiceEdit;
        assert!(!context.skips_polish_for_short_text("确定"));
        context.output_target = DictationOutputTarget::CloudNote;
        assert!(!context.skips_polish_for_short_text("确定"));
        context.output_target = DictationOutputTarget::ForegroundApp;
        assert!(context.skips_polish_for_short_text("确定"));
    }

    #[test]
    fn no_enriched_layers_leave_the_context_byte_identical() {
        let mut context = DictationContext::default();
        context.polish.cursor_context = Some("轻读的光标上下文".into());
        let before = context.effective_polish_prompts("测试");
        let after = context.with_enriched(None).effective_polish_prompts("测试");
        assert_eq!(before, after);
        assert_eq!(context.with_enriched(None), context);
    }

    #[test]
    fn the_reread_caret_neighbourhood_replaces_the_light_read() {
        let mut context = DictationContext::default();
        context.polish.cursor_context = Some("old".into());
        let enriched = EnrichedContext {
            cursor_before: Some("前面".into()),
            cursor_after: Some("后面".into()),
            elapsed_ms: 123,
            layers: "cursor=1 outer=0 window=0 browser=0".into(),
            ..EnrichedContext::default()
        };
        let merged = context.with_enriched(Some(enriched.clone()));
        let expected = crate::prompts::cursor_context_input("前面", "后面");
        assert_eq!(merged.polish.cursor_context.as_deref(), Some(expected.as_str()));
        assert_eq!(merged.polish.enriched.as_ref(), Some(&enriched));
        // The original snapshot is immutable; merging never edits it in place.
        assert_eq!(context.polish.cursor_context.as_deref(), Some("old"));
        assert!(context.polish.enriched.is_none());
    }

    #[test]
    fn an_empty_reread_keeps_the_light_caret_read() {
        let mut context = DictationContext::default();
        context.polish.cursor_context = Some("light".into());
        let enriched = EnrichedContext {
            cursor_before: Some("   ".into()),
            cursor_after: Some(String::new()),
            scope: CaptureScope::CursorOnly,
            partial: true,
            ..EnrichedContext::default()
        };
        let merged = context.with_enriched(Some(enriched));
        assert_eq!(merged.polish.cursor_context.as_deref(), Some("light"));
        // The layers still ride along for the log even when they are empty.
        assert!(merged.polish.enriched.is_some());
    }

    fn history_session(id: &str, window_key: Option<&str>) -> DictationSession {
        DictationSession {
            id: id.to_string(),
            created_at: format!("2026-11-04T0{id}:00:00Z"),
            source: crate::types::HistorySource::Voice,
            raw_transcript: format!("raw-{id}"),
            asr_transcript: None,
            final_text: format!("final-{id}"),
            mode: PolishMode::Structured,
            style_pack_id: Some("builtin.structured".to_string()),
            translation_active: false,
            polish_source: None,
            app_bundle_id: Some("com.apple.Notes".to_string()),
            app_name: Some("Notes".to_string()),
            window_key: window_key.map(str::to_string),
            insert_status: crate::types::HistoryInsertStatus::Inserted,
            error_code: None,
            duration_ms: None,
            dictionary_entry_count: None,
            has_audio_recording: None,
            asr_provider: None,
            asr_model: None,
            llm_provider: None,
            llm_model: None,
            pipeline_mode: None,
            asr_ms: None,
            polish_ms: None,
        }
    }

    #[test]
    fn without_a_window_key_the_history_rule_is_unchanged() {
        let sessions = vec![
            history_session("1", Some("window-a")),
            history_session("2", Some("window-b")),
            history_session("3", None),
        ];
        let turns = eligible_polish_context_turns(
            sessions,
            "builtin.structured",
            false,
            None,
        );
        // The pre-Step-7 rule: the newest two turns, whatever window they came from.
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].polished_text, "final-1");
        assert_eq!(turns[1].polished_text, "final-2");
    }

    #[test]
    fn a_window_key_keeps_three_turns_of_that_window_only() {
        let sessions = vec![
            history_session("1", Some("window-a")),
            history_session("2", Some("window-b")),
            history_session("3", Some("window-a")),
            history_session("4", Some("window-a")),
            history_session("5", Some("window-a")),
            history_session("6", None),
        ];
        let turns =
            eligible_polish_context_turns(sessions, "builtin.structured", false, Some("window-a"));
        assert_eq!(turns.len(), 3, "three turns of the same window");
        assert_eq!(turns[0].polished_text, "final-1");
        assert_eq!(turns[1].polished_text, "final-3");
        assert_eq!(turns[2].polished_text, "final-4");
        // Nothing from the other window, and nothing from the key-less row.
        assert!(turns.iter().all(|turn| turn.polished_text != "final-2"));
        assert!(turns.iter().all(|turn| turn.polished_text != "final-6"));
    }

    #[test]
    fn a_window_key_with_no_history_sends_no_history_rather_than_another_windows() {
        let sessions = vec![
            history_session("1", Some("window-b")),
            history_session("2", None),
        ];
        let turns =
            eligible_polish_context_turns(sessions, "builtin.structured", false, Some("window-a"));
        assert!(turns.is_empty());
    }

    fn manual_rule(pattern: &str, replacement: &str) -> crate::types::CorrectionRule {
        crate::types::CorrectionRule {
            id: format!("{pattern}->{replacement}"),
            pattern: pattern.into(),
            replacement: replacement.into(),
            enabled: true,
            created_at: String::new(),
            source: crate::types::RuleSource::Manual,
        }
    }

    /// The engine applies the literal rules **before** polish, so the envelope is
    /// assembled from text the rules already rewrote. The hit test has to see that,
    /// otherwise `<personal_dictionary>` is always empty in the field — the bug this
    /// test pins.
    #[test]
    fn rules_that_already_rewrote_the_transcript_still_reach_the_dictionary_block() {
        let mut context = DictationContext::default();
        context.polish.enriched = Some(EnrichedContext::default());
        context.correction_rules = vec![
            manual_rule("扣得克斯", "Codex"),
            manual_rule("识别车", "识别出来"),
        ];

        // Post-rewrite text: the misheard spellings are gone, the corrections are in.
        let envelope = context.context_envelope("让 Codex 重构一下").unwrap();
        assert_eq!(
            envelope.personal_dictionary,
            vec![("扣得克斯".to_string(), "Codex".to_string())],
            "the rule that rewrote the transcript must be reported"
        );

        // Pre-rewrite text keeps working (the selection edit-plan path still calls
        // this with the untouched transcript).
        let envelope = context.context_envelope("让扣得克斯重构一下").unwrap();
        assert_eq!(
            envelope.personal_dictionary,
            vec![("扣得克斯".to_string(), "Codex".to_string())]
        );

        // A rule that neither fired nor appears stays out.
        context.correction_rules.push(manual_rule("从来没说过", "Nope"));
        let envelope = context.context_envelope("让 Codex 重构一下").unwrap();
        assert_eq!(envelope.personal_dictionary.len(), 1);
    }

    /// Step 6 collects up to 1000 characters per side around the input box; the
    /// caret layer only holds the 600-char window from the key-down read. The
    /// envelope used to render the narrow one, so the extra characters were paid
    /// for and thrown away.
    #[test]
    fn the_envelope_prefers_the_wide_surroundings_and_falls_back_to_the_caret_window() {
        let mut context = DictationContext::default();
        context.polish.cursor_context = Some(format!(
            "键按下时的上{}{}下{}",
            crate::prompts::CURSOR_MARKER,
            "",
            "尾"
        ));
        context.polish.enriched = Some(EnrichedContext {
            cursor_before: Some("窄上文".into()),
            cursor_after: Some("窄下文".into()),
            surrounding_before: Some("宽上文".into()),
            surrounding_after: Some("宽下文".into()),
            ..EnrichedContext::default()
        });
        let envelope = context.context_envelope("测试").unwrap();
        let surrounding = envelope.input_box_surrounding.unwrap();
        assert!(surrounding.starts_with("宽上文"));
        assert!(surrounding.ends_with("宽下文"));

        // The outer layer off (or empty): the caret window is what we have.
        context.polish.enriched = Some(EnrichedContext {
            cursor_before: Some("窄上文".into()),
            cursor_after: Some("窄下文".into()),
            surrounding_before: Some("   ".into()),
            surrounding_after: None,
            ..EnrichedContext::default()
        });
        let envelope = context.context_envelope("测试").unwrap();
        let surrounding = envelope.input_box_surrounding.unwrap();
        assert!(surrounding.starts_with("窄上文"));
        assert!(surrounding.ends_with("窄下文"));

        // Neither: the marked text captured at key-down.
        context.polish.enriched = Some(EnrichedContext::default());
        let envelope = context.context_envelope("测试").unwrap();
        assert_eq!(
            envelope.input_box_surrounding,
            context.polish.cursor_context.clone()
        );
    }

    #[test]
    fn partial_surroundings_keep_the_other_caret_side_and_respect_cursor_only_scope() {
        let mut context = DictationContext::default();
        context.polish.cursor_context = Some("轻读上下文".into());
        context.polish.enriched = Some(EnrichedContext {
            cursor_before: Some("窄上文".into()),
            cursor_after: Some("窄下文".into()),
            surrounding_before: Some("宽上文".into()),
            surrounding_after: Some("   ".into()),
            window_visible: Some("窗口正文".into()),
            partial: true,
            ..EnrichedContext::default()
        });
        let envelope = context.context_envelope("测试").unwrap();
        assert_eq!(
            envelope.input_box_surrounding,
            Some(crate::prompts::cursor_context_input("宽上文", "窄下文"))
        );

        let enriched = context.polish.enriched.as_mut().unwrap();
        enriched.scope = CaptureScope::CursorOnly;
        enriched.surrounding_after = Some("宽下文".into());
        let envelope = context.context_envelope("测试").unwrap();
        assert_eq!(
            envelope.input_box_surrounding,
            Some(crate::prompts::cursor_context_input("窄上文", "窄下文"))
        );
        assert!(envelope.window_visible.is_none());

        let enriched = context.polish.enriched.as_mut().unwrap();
        enriched.cursor_before = Some("   ".into());
        enriched.cursor_after = Some(String::new());
        assert_eq!(
            context.context_envelope("测试").unwrap().input_box_surrounding,
            context.polish.cursor_context
        );
    }

    #[test]
    fn post_correction_dictionary_hits_keep_word_boundaries_and_disabled_rules_out() {
        let mut context = DictationContext::default();
        context.polish.enriched = Some(EnrichedContext::default());
        context.correction_rules = vec![manual_rule("扣得克斯", "Codex")];
        assert!(context
            .context_envelope("Codexish 是另一个名字")
            .unwrap()
            .personal_dictionary
            .is_empty());
        assert_eq!(
            context
                .context_envelope("用 CODEX 重构")
                .unwrap()
                .personal_dictionary
                .len(),
            1
        );
        context.correction_rules[0].enabled = false;
        assert!(context
            .context_envelope("用 Codex 重构")
            .unwrap()
            .personal_dictionary
            .is_empty());
    }

    #[test]
    fn an_envelope_needs_an_enriched_snapshot() {
        let context = DictationContext::default();
        assert!(context.polish.enriched.is_none());
        assert!(context.context_envelope("测试").is_none());
        // The prompt is then the one a build without Step 7 produces.
        assert!(!context.effective_polish_prompts("测试").1.contains("<app_context>"));
    }

    #[test]
    fn the_envelope_carries_the_layers_and_only_the_rules_that_fire() {
        let mut context = DictationContext::default();
        context.polish.front_app = Some("Google Chrome".to_string());
        context.polish.enriched = Some(EnrichedContext {
            cursor_before: Some("上文".into()),
            cursor_after: Some("下文".into()),
            window_visible: Some("窗口正文".into()),
            browser: Some(BrowserContext {
                url: "https://docs.example.com/d/1".into(),
                domain: "docs.example.com".into(),
                title: Some("季度计划 <evil>".into()),
            }),
            scope: CaptureScope::Full,
            layers: "browser=1 cursor=1 outer=1 window=1".into(),
            ..EnrichedContext::default()
        });
        context.correction_rules = vec![
            crate::types::CorrectionRule {
                id: "r1".into(),
                pattern: "扣得克斯".into(),
                replacement: "Codex".into(),
                enabled: true,
                created_at: String::new(),
                source: crate::types::RuleSource::Manual,
            },
            crate::types::CorrectionRule {
                id: "r2".into(),
                pattern: "根本没说的词".into(),
                replacement: "X".into(),
                enabled: true,
                created_at: String::new(),
                source: crate::types::RuleSource::Manual,
            },
        ];
        let envelope = context.context_envelope("让扣得克斯重构一下").unwrap();
        assert_eq!(envelope.front_app.as_deref(), Some("Google Chrome"));
        assert_eq!(
            envelope.browser.as_deref(),
            Some("docs.example.com · 季度计划 evil")
        );
        assert_eq!(
            envelope.personal_dictionary,
            vec![("扣得克斯".to_string(), "Codex".to_string())]
        );
        assert_eq!(envelope.window_visible.as_deref(), Some("窗口正文"));
        let surroundings = envelope.input_box_surrounding.unwrap();
        assert!(surroundings.contains(crate::prompts::CURSOR_MARKER));
        assert!(surroundings.starts_with("上文"));
        assert!(surroundings.ends_with("下文"));

        // End to end: the blocks reach the user message, not the system prompt.
        let (system, user) = context.effective_polish_prompts("让扣得克斯重构一下");
        assert!(user.contains("<window_visible_context>"));
        assert!(user.contains("<personal_dictionary>"));
        assert!(system.contains(crate::prompts::context_envelope_injection_defense()));
        assert!(!system.contains("<cursor_context>"));
    }
}
