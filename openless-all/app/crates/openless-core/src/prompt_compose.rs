//! Framework-independent polish, translation, and QA prompt composition.

use crate::{context_distill::distill_window_visible, prompts};
use crate::shared_types::{ChineseScriptPreference, OutputLanguagePreference};
use crate::types::PolishMode;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolishSystemPromptAssembly {
    pub context_premise: String,
    pub hotword_block: String,
    pub history_instruction: String,
    pub effective_system_prompt: String,
    pub includes_context_premise: bool,
    pub includes_hotword_block: bool,
    pub includes_history_instruction: bool,
}

/// Stable markers used by the one-call "polish source, then translate" flow.
pub const POLISH_TRANSLATE_SRC_MARKER: &str = "[[OPENLESS_POLISHED_SOURCE]]";
pub const POLISH_TRANSLATE_TGT_MARKER: &str = "[[OPENLESS_TRANSLATION]]";

pub fn build_polish_translate_system_prompt(
    style_system_prompt: &str,
    target_language: &str,
) -> String {
    let translation_rules = prompts::translate_system_prompt_rules(target_language);
    format!(
        "# 任务（按当前风格润色并翻译）\n\
         先完整执行下方的当前风格包规则，把原始 ASR 转写整理为同语言的风格化源文；\
         再把该风格化源文翻译成\u{300C}{lang}\u{300D}。翻译对象是风格化源文，不是原始转写。\n\n\
         # 当前风格包规则\n\
         {style}\n\n\
         # 翻译规则\n\
         {translation_rules}\n\n\
         # 两阶段约束\n\
         - 风格包决定内容的组织方式、语气和信息密度；翻译不得把它还原成普通连续段落。\n\
         - 译文必须保留风格化源文的列表、编号、段落和 Markdown 结构，并忠实保留原意。\n\
         - 风格化源文保持原语言；最终译文只使用\u{300C}{lang}\u{300D}表达需要翻译的正文。\n\n\
         # 输出格式（优先级最高，覆盖上面所有\u{201C}只输出正文\u{201D}的说明）\n\
         严格按下面两段输出，两个标记必须原样出现、各占一行，标记之外不要有任何多余文字：\n\
         {src}\n\
         （这里放按当前风格包完整润色后的源文，保持原语言）\n\
         {tgt}\n\
         （这里放保留相同风格与结构的\u{300C}{lang}\u{300D}译文）",
        style = style_system_prompt.trim(),
        translation_rules = translation_rules,
        src = POLISH_TRANSLATE_SRC_MARKER,
        tgt = POLISH_TRANSLATE_TGT_MARKER,
        lang = target_language,
    )
}

pub fn split_polish_translate_output(raw: &str) -> Option<(Option<String>, String)> {
    let target_index = raw.find(POLISH_TRANSLATE_TGT_MARKER)?;
    let translation = raw[target_index + POLISH_TRANSLATE_TGT_MARKER.len()..]
        .trim()
        .to_string();
    if translation.is_empty() {
        return None;
    }
    let before_target = &raw[..target_index];
    let source = before_target
        .find(POLISH_TRANSLATE_SRC_MARKER)
        .map(|index| {
            before_target[index + POLISH_TRANSLATE_SRC_MARKER.len()..]
                .trim()
                .to_string()
        })
        .filter(|source| !source.is_empty());
    Some((source, translation))
}

/// Publishes only the target section of the combined polish/translate response.
/// Keep incomplete markers and trailing whitespace until the next delta so the
/// concatenated output matches the final target text after whitespace trimming.
#[derive(Default)]
pub(crate) struct PolishTranslationStream {
    marker_tail: String,
    in_translation: bool,
    started: bool,
    pending_whitespace: String,
}

impl PolishTranslationStream {
    pub(crate) fn plain() -> Self {
        Self {
            in_translation: true,
            ..Self::default()
        }
    }

    pub(crate) fn push(&mut self, delta: &str) -> String {
        let target = if self.in_translation {
            delta.to_owned()
        } else {
            self.marker_tail.push_str(delta);
            let Some(index) = self.marker_tail.find(POLISH_TRANSLATE_TGT_MARKER) else {
                // Source text is retained by the provider's final response. This
                // parser only needs a possible prefix of the target marker.
                let keep = (1..POLISH_TRANSLATE_TGT_MARKER.len())
                    .rev()
                    .find(|length| {
                        self.marker_tail
                            .ends_with(&POLISH_TRANSLATE_TGT_MARKER[..*length])
                    })
                    .unwrap_or(0);
                self.marker_tail.drain(..self.marker_tail.len() - keep);
                return String::new();
            };
            self.in_translation = true;
            let target = self
                .marker_tail
                .split_off(index + POLISH_TRANSLATE_TGT_MARKER.len());
            self.marker_tail.clear();
            target
        };
        let target = if self.started {
            target.as_str()
        } else {
            target.trim_start()
        };
        if target.is_empty() {
            return String::new();
        }
        self.started = true;
        self.pending_whitespace.push_str(target);
        let ready_length = self.pending_whitespace.trim_end().len();
        let trailing = self.pending_whitespace.split_off(ready_length);
        std::mem::replace(&mut self.pending_whitespace, trailing)
    }
}

/// Builds the working_languages + front_app premise at the head of the
/// system prompt: a context heading followed by the working-languages line
/// and the front-app line (asking the model to match that app's typical
/// communication tone).
///
/// Returns None when both fields are empty so callers skip the prefix.
/// See issue #4 / #116.
pub fn context_premise(
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
) -> Option<String> {
    let langs: Vec<&str> = working_languages
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    // Safety: the window title is attacker-controlled and must be sanitized
    // before embedding. Strip newlines (blocks multi-line instruction
    // injection) and Markdown/XML delimiters (blocks structural prompt
    // injection); truncate to 100 chars (far beyond any real app name).
    let app = front_app
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let sanitized: String = s
                .chars()
                .filter(|c| *c != '\n' && *c != '\r' && *c != '#' && *c != '<' && *c != '>')
                .take(100)
                .collect();
            sanitized
        })
        .filter(|s| !s.is_empty());

    let script_line = match chinese_script_preference {
        ChineseScriptPreference::Simplified => Some(
            "中文输出偏好：简体中文。若最终输出包含中文，请统一使用简体字形（不要混用繁体）。"
                .to_string(),
        ),
        ChineseScriptPreference::Traditional => Some(
            "中文输出偏好：繁体中文。若最终输出包含中文，请统一使用繁体字形（不要混用简体）。"
                .to_string(),
        ),
        ChineseScriptPreference::Auto => None,
    };

    let output_language_line = match output_language_preference {
        OutputLanguagePreference::ZhCn => {
            Some("最终输出语言偏好：简体中文。若回答可用中文表达，请优先使用简体中文。".to_string())
        }
        OutputLanguagePreference::ZhTw => {
            Some("最終輸出語言偏好：繁體中文。若回答可用中文表達，請優先使用繁體中文。".to_string())
        }
        OutputLanguagePreference::En => Some(
            "Output language preference: English. Prefer English when producing the final answer."
                .to_string(),
        ),
        OutputLanguagePreference::Ja => Some(
            "出力言語の優先設定：日本語。最終回答は可能な限り日本語で出力してください。"
                .to_string(),
        ),
        OutputLanguagePreference::Ko => {
            Some("출력 언어 선호: 한국어. 최종 답변은 가능하면 한국어로 작성해 주세요.".to_string())
        }
        OutputLanguagePreference::Auto => None,
    };

    if langs.is_empty() && app.is_none() && script_line.is_none() && output_language_line.is_none()
    {
        return None;
    }

    let mut lines = vec!["# 上下文".to_string()];
    if !langs.is_empty() {
        lines.push(format!(
            "用户的工作语言：{}。处理任何文本时请把这一前提带进考虑（识别专名、判定语气、决定写法）。",
            langs.join("、")
        ));
    }
    if let Some(name) = app {
        lines.push(format!(
            "当前前台应用：{name}。请按这个应用的常见沟通风格调整语气——例如邮件类 app 偏正式、聊天类 app 偏口语、IDE / 文档类 app 偏技术或结构化。\u{4E0D}主动加入与用户原意无关的客套话。"
        ));
    }
    if let Some(line) = script_line {
        lines.push(line);
    }
    if let Some(line) = output_language_line {
        lines.push(line);
    }
    Some(lines.join("\n"))
}

/// The context envelope (blueprint §3): what the three collection layers found,
/// assembled for the **user** message rather than the system prompt.
///
/// ## Why a struct instead of one long string
///
/// Every block has its own budget and its own wording, and the caller must be able
/// to tell "no context at all" (`None`) from "context that turned out to be blank".
/// Only the first may leave the prompt untouched.
///
/// ## Why `<recent_dictations>` is absent
///
/// The blueprint puts the recent turns in this envelope because Typeless sends a
/// single prompt. OpenLess already sends them as real chat turns (`prior_turns`),
/// which is strictly better: the model sees its own previous answers as assistant
/// turns and the "do not repeat yourself" instruction has something to bind to.
/// Rendering the same text twice would read as two separate histories, so the chat
/// channel stays the only one — the envelope's contribution to that layer is the
/// **window filter** over which turns are eligible.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextEnvelope {
    /// Foreground application name, for tone and proper-noun spelling.
    pub front_app: Option<String>,
    /// Browser page identity (`domain` plus path when available).
    pub browser: Option<String>,
    /// `(what the transcript says, what the user wants)` — Step 4 rule hits only.
    pub personal_dictionary: Vec<(String, String)>,
    /// Recent terms from the current window only.
    pub recent_session_terms: Vec<String>,
    /// Visible text of the window the caret is in.
    pub window_visible: Option<String>,
    /// The caret surroundings, already carrying [`crate::prompts::CURSOR_MARKER`].
    pub input_box_surrounding: Option<String>,
}

/// A rendered envelope plus what it cost, for the log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedEnvelope {
    pub text: String,
    pub tokens: usize,
    /// A block was cut to fit its budget; the model sees less than the collector found.
    pub truncated: bool,
}

/// Token budget for the whole envelope. The plan's ceiling: the envelope rides in
/// the user message, so it shares the model's context window with the style pack
/// and the chat history.
pub const ENVELOPE_TOKEN_BUDGET: usize = 1_500;
/// The caret layer is the most valuable block: it is the one that resolves
/// homophones, so it gets the largest share.
const SURROUNDING_TOKEN_BUDGET: usize = 400;
const SURROUNDING_BEFORE_CHARS: usize = 250;
const SURROUNDING_AFTER_CHARS: usize = 100;
/// Visible window text is supporting material; it is also the block that can be
/// tens of thousands of characters, so it is capped well below its share.
const WINDOW_VISIBLE_TOKEN_BUDGET: usize = 450;

/// Render the envelope, or `None` when there is nothing worth sending.
///
/// A blank or missing block is omitted entirely rather than rendered as an empty
/// tag: an empty envelope only burns tokens and invites the model to wonder what
/// went missing.
///
/// Window text keeps recent lines and the caret block keeps text nearest the cursor.
pub fn render_context_envelope(envelope: &ContextEnvelope) -> Option<RenderedEnvelope> {
    render_context_envelope_for_host(envelope, cfg!(target_os = "android"))
}

fn render_context_envelope_for_host(
    envelope: &ContextEnvelope,
    android: bool,
) -> Option<RenderedEnvelope> {
    let mut blocks = Vec::new();
    let mut truncated = false;

    if let Some(block) = prompts::app_context_block(
        envelope.front_app.as_deref(),
        envelope.browser.as_deref(),
    ) {
        if envelope.front_app.is_some() || envelope.browser.is_some() {
            blocks.push(block);
        }
    }
    if let Some(block) = prompts::personal_dictionary_block(&envelope.personal_dictionary) {
        blocks.push(block);
    }
    if !envelope.recent_session_terms.is_empty() {
        let terms = envelope.recent_session_terms.join(", ");
        let escaped = prompts::sanitize_for_xml_envelope(&terms, "recent_session_terms");
        blocks.push(format!(
            "<recent_session_terms>\n{escaped}\n</recent_session_terms>"
        ));
    }
    if let Some(text) = envelope.window_visible.as_deref() {
        let (distilled, cropped) = distill_window_visible(text);
        let fitted =
            crate::context_fit::truncate_middle(&distilled, WINDOW_VISIBLE_TOKEN_BUDGET, ELLIPSIS);
        truncated |= cropped || fitted != distilled;
        if let Some(block) = prompts::window_visible_block(&fitted) {
            blocks.push(block);
        }
    }
    if let Some(text) = envelope.input_box_surrounding.as_deref() {
        let nearby = if let Some((before, after)) = text.split_once(prompts::CURSOR_MARKER) {
            let start = before
                .char_indices()
                .rev()
                .nth(SURROUNDING_BEFORE_CHARS - 1)
                .map_or(0, |(index, _)| index);
            let end = after
                .char_indices()
                .nth(SURROUNDING_AFTER_CHARS)
                .map_or(after.len(), |(index, _)| index);
            prompts::cursor_context_input(&before[start..], &after[..end])
        } else {
            text.to_owned()
        };
        let fitted =
            crate::context_fit::truncate_middle(&nearby, SURROUNDING_TOKEN_BUDGET, ELLIPSIS);
        truncated |= fitted != text;
        let caret_block = if android && envelope.window_visible.is_some() {
            // The IME supplies the original caret read alongside the screen-only capture.
            prompts::cursor_context_block(&fitted)
        } else {
            prompts::input_box_surrounding_block(&fitted)
        };
        if let Some(block) = caret_block {
            blocks.push(block);
        }
    }
    if blocks.is_empty() {
        return None;
    }

    let text = blocks.join("\n\n");
    let mut tokens = crate::context_fit::estimate_tokens(&text);
    if tokens > ENVELOPE_TOKEN_BUDGET {
        let fitted = crate::context_fit::truncate_middle(&text, ENVELOPE_TOKEN_BUDGET, ELLIPSIS);
        truncated |= fitted != text;
        tokens = crate::context_fit::estimate_tokens(&fitted);
        return Some(RenderedEnvelope {
            text: fitted,
            tokens,
            truncated,
        });
    }
    Some(RenderedEnvelope {
        text,
        tokens,
        truncated,
    })
}

/// Marker inserted where text was dropped.
const ELLIPSIS: &str = "\n…[上下文过长，此处省略]…\n";

/// Assembles the polish inputs into a `(system_prompt, user_prompt)` pair.
///
/// Extracted so the OpenAI-compatible client (this file) and Google's native
/// Gemini client (`llm_gemini.rs`) share one prompt-assembly rule set — the
/// two LLM paths can no longer drift on `system_prompt` concatenation order,
/// context_premise injection timing, or polish_context_instruction
/// append conditions.
#[allow(clippy::too_many_arguments)]
pub fn compose_polish_prompts(
    raw_text: &str,
    _mode: PolishMode,
    hotwords: &[String],
    style_system_prompt: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    envelope: Option<&ContextEnvelope>,
    has_prior_turns: bool,
) -> (String, String) {
    compose_polish_prompts_for_input(
        raw_text,
        _mode,
        hotwords,
        style_system_prompt,
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
        cursor_context,
        envelope,
        has_prior_turns,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn compose_polish_prompts_for_input(
    raw_text: &str,
    _mode: PolishMode,
    hotwords: &[String],
    style_system_prompt: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    envelope: Option<&ContextEnvelope>,
    _has_prior_turns: bool,
    edit_plan_input: bool,
) -> (String, String) {
    let mut system_prompt = compose_system_prompt(style_system_prompt, hotwords);
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        None,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    // Keep all per-request data in the user message, including the legacy
    // cursor-only path. The system prefix depends only on style/preferences.
    let mut envelope = envelope.cloned().unwrap_or_default();
    let app_context = prompts::app_context_block(
        envelope.front_app.as_deref().or(front_app),
        envelope.browser.as_deref(),
    );
    envelope.front_app = None;
    envelope.browser = None;
    if envelope.input_box_surrounding.is_none() {
        envelope.input_box_surrounding = cursor_context.map(str::to_owned);
    }
    let rendered_envelope = render_context_envelope(&envelope);
    // Include reference/history rules even when those optional inputs are absent,
    // so toggling context or adding a prior turn does not invalidate the prefix.
    system_prompt = format!(
        "{}\n\n{}\n{}\n\n{}",
        system_prompt,
        if edit_plan_input {
            prompts::voice_edit_injection_defense()
        } else {
            prompts::polish_injection_defense()
        },
        prompts::context_envelope_injection_defense(),
        prompts::polish_context_instruction(),
    );
    if cfg!(target_os = "android") {
        system_prompt.push_str("\n\n");
        system_prompt.push_str(prompts::cursor_context_injection_defense());
    }
    let user_prompt = if edit_plan_input {
        prompts::voice_edit_user_prompt(raw_text)
    } else {
        prompts::user_prompt(raw_text)
    };
    let mut user_blocks = Vec::new();
    if let Some(block) = app_context {
        user_blocks.push(block);
    }
    let vocabulary = build_hotword_block(hotwords);
    if !vocabulary.is_empty() {
        user_blocks.push(vocabulary);
    }
    if let Some(rendered) = rendered_envelope {
        user_blocks.push(rendered.text);
    }
    user_blocks.push(user_prompt);
    (system_prompt, user_blocks.join("\n\n"))
}

/// Preview the same static system message used by both polish clients.
#[allow(clippy::too_many_arguments)]
pub fn assemble_polish_system_prompt(
    style_system_prompt: &str,
    hotwords: &[String],
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
    cursor_context: Option<&str>,
    has_prior_turns: bool,
) -> PolishSystemPromptAssembly {
    let (effective_system_prompt, _) = compose_polish_prompts(
        "",
        PolishMode::Light,
        hotwords,
        style_system_prompt,
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
        cursor_context,
        // The preview shows the style pack's own prompt: the envelope belongs to a
        // specific dictation, and inventing one here would show the user a prompt
        // that no real request ever sends.
        None,
        has_prior_turns,
    );
    let context_premise = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        None,
    )
    .unwrap_or_default();
    // These diagnostics describe the system message; vocabulary lives in user.
    let hotword_block = String::new();
    let history_instruction = prompts::polish_context_instruction().to_string();
    let includes_hotword_block = !hotword_block.is_empty();
    let includes_context_premise = !context_premise.is_empty();
    PolishSystemPromptAssembly {
        context_premise,
        hotword_block,
        history_instruction,
        effective_system_prompt,
        includes_context_premise,
        includes_hotword_block,
        includes_history_instruction: true,
    }
}

pub fn compose_translate_prompts(
    raw_text: &str,
    target_language: &str,
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    front_app: Option<&str>,
) -> (String, String) {
    let mut system_prompt = prompts::translate_system_prompt(target_language);
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        OutputLanguagePreference::Auto,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    let user_prompt = prompts::user_prompt(raw_text);
    (system_prompt, user_prompt)
}

/// System prompt assembly for selection voice QA. Shared by both LLM clients.
pub fn compose_qa_system_prompt(
    working_languages: &[String],
    chinese_script_preference: ChineseScriptPreference,
    output_language_preference: OutputLanguagePreference,
    front_app: Option<&str>,
) -> String {
    let mut system_prompt = prompts::qa_system_prompt();
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    system_prompt
}

/// Render personal vocabulary as read-only data for the user message.
pub fn build_hotword_block(hotwords: &[String]) -> String {
    let cleaned: Vec<_> = hotwords
        .iter()
        .map(|word| word.trim())
        .filter(|word| !word.is_empty())
        .map(|word| prompts::sanitize_for_xml_envelope(word, "vocabulary"))
        .collect();
    if cleaned.is_empty() {
        return String::new();
    }
    format!("<vocabulary>\n{}\n</vocabulary>", cleaned.join(", "))
}

/// Legacy placeholders keep a static reference; vocabulary is sent in user.
pub fn compose_system_prompt(style_system_prompt: &str, _hotwords: &[String]) -> String {
    style_system_prompt.trim_end().replace(
        crate::style_packs::HOTWORDS_PLACEHOLDER,
        "个人专名词典见 user 消息中的 `<vocabulary>`。仅在同音/近音误识别且符合语境时参考；合理原词必须保留，不强行套词。",
    )
}

pub fn compose_hotword_block_preview(hotwords: &[String]) -> String {
    build_hotword_block(hotwords)
}

#[cfg(test)]
mod tests {
    //! Prompt assembly and the translation stream: the envelope, the injection
    //! defenses and the streaming source/target splitter all decide what the model
    //! is shown, so they are tested together in one place.
    use super::*;

    #[test]
    fn translation_stream_filters_source_and_split_markers() {
        let mut stream = PolishTranslationStream::default();
        assert_eq!(stream.push(POLISH_TRANSLATE_SRC_MARKER), "");
        assert_eq!(stream.push("\n风格化源文\n[[OPENLESS_TRANS"), "");
        assert_eq!(stream.push("LATION]]\n \t你好"), "你好");
        assert_eq!(stream.push(" \n"), "");
        assert_eq!(stream.push("  world🙂\n"), " \n  world🙂");
        assert_eq!(stream.push(" \t"), "");
    }

    #[test]
    fn translation_stream_matches_final_text_at_every_character_boundary() {
        let raw = format!("{POLISH_TRANSLATE_SRC_MARKER}\n源文🙂\n{POLISH_TRANSLATE_TGT_MARKER}\n  Hello 🌍\n- 第二行\n\t");
        let expected = split_polish_translate_output(&raw).unwrap().1;
        for boundary in raw.char_indices().map(|(index, _)| index) {
            let mut stream = PolishTranslationStream::default();
            let mut output = stream.push(&raw[..boundary]);
            output.push_str(&stream.push(&raw[boundary..]));
            assert_eq!(output, expected, "split at byte {boundary}");
        }
        let mut stream = PolishTranslationStream::default();
        let output: String = raw.chars().map(|ch| stream.push(&ch.to_string())).collect();
        assert_eq!(output, expected);
    }

    #[test]
    fn translation_stream_without_target_marker_never_publishes_source() {
        let mut stream = PolishTranslationStream::default();
        assert!(stream.push("源文正文").is_empty());
        assert!(stream.push("[[OPENLESS_TRANSLATIO").is_empty());
    }

    #[test]
    fn voice_edit_input_uses_editplan_user_framing() {
        let input = "<draft>\nhello\n</draft>\n\n<instruction>\n改成列表\n</instruction>";
        let (_system, user) = compose_polish_prompts_for_input(
            input,
            PolishMode::Light,
            &[],
            "EDITPLAN SYSTEM",
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            None,
            None,
            None,
            false,
            true,
        );
        assert!(user.contains("EditPlan"));
        assert!(!user.contains("只输出整理后的文本正文"));
        assert!(user.contains("<draft>"));
        assert!(user.contains("<instruction>"));
        assert!(user.contains(prompts::voice_edit_injection_defense()));
    }

    fn sample_envelope() -> ContextEnvelope {
        ContextEnvelope {
            front_app: Some("Google Chrome".to_string()),
            browser: Some("docs.example.com · 季度计划".to_string()),
            personal_dictionary: vec![("扣得克斯".to_string(), "Codex".to_string())],
            recent_session_terms: vec!["Antigravity".to_string()],
            window_visible: Some("第一段正文".to_string()),
            input_box_surrounding: Some(crate::prompts::cursor_context_input("上文", "下文")),
        }
    }

    #[test]
    fn an_empty_envelope_renders_nothing() {
        // Every block blank: `None`, not an envelope full of empty tags.
        assert!(render_context_envelope(&ContextEnvelope::default()).is_none());
        let blank = ContextEnvelope {
            window_visible: Some("   \n  ".to_string()),
            input_box_surrounding: Some("  ".to_string()),
            ..ContextEnvelope::default()
        };
        assert!(render_context_envelope(&blank).is_none());
    }

    #[test]
    fn the_envelope_carries_every_non_empty_block() {
        let rendered = render_context_envelope_for_host(&sample_envelope(), false).unwrap();
        assert!(rendered.text.contains("<app_context>"));
        assert!(rendered.text.contains("Google Chrome"));
        assert!(rendered.text.contains("docs.example.com · 季度计划"));
        assert!(rendered.text.contains("<personal_dictionary>"));
        assert!(rendered.text.contains("扣得克斯"));
        assert!(rendered
            .text
            .contains("<recent_session_terms>\nAntigravity\n</recent_session_terms>"));
        assert!(rendered.text.contains("<window_visible_context>"));
        assert!(rendered.text.contains("<input_box_surrounding>"));
        assert!(rendered.text.contains(crate::prompts::CURSOR_MARKER));
        // Blocks the blueprint lists but OpenLess carries as chat turns instead.
        assert!(!rendered.text.contains("<recent_dictations>"));
        assert!(!rendered.truncated);
        assert!(rendered.tokens < ENVELOPE_TOKEN_BUDGET);
    }

    #[test]
    fn the_envelope_keeps_recent_window_and_caret_text() {
        let window = format!(
            "项目 Antigravity，{}\n{}",
            "头".repeat(3_000),
            "尾".repeat(300)
        );
        let before = format!("{}{}", "远".repeat(100), "前".repeat(250));
        let after = format!("{}{}", "后".repeat(100), "远".repeat(100));
        let envelope = ContextEnvelope {
            window_visible: Some(window),
            input_box_surrounding: Some(prompts::cursor_context_input(&before, &after)),
            ..ContextEnvelope::default()
        };
        let rendered = render_context_envelope(&envelope).unwrap();
        assert!(rendered.truncated);
        assert!(rendered.tokens <= ENVELOPE_TOKEN_BUDGET);
        assert!(rendered.text.contains("页面专名：Antigravity"));
        assert!(!rendered.text.contains('头'));
        assert_eq!(rendered.text.matches('尾').count(), 300);
        assert!(rendered.text.contains(&prompts::cursor_context_input(
            &"前".repeat(250),
            &"后".repeat(100)
        )));
        assert!(!rendered.text.contains('远'));
    }

    #[test]
    fn android_window_snapshot_is_distilled_alongside_the_independent_caret() {
        use crate::dictation_context::{CaptureScope, DictationContext, EnrichedContext};

        let visible = EnrichedContext {
            scope: CaptureScope::Full,
            window_visible: Some("VocaLoom 与 HyperOS 联调\n这条可见消息讨论验收进度。".into()),
            layers: "window=1".into(),
            ..Default::default()
        };
        let mut context = DictationContext::default();
        context.polish.cursor_context =
            Some(prompts::cursor_context_input("光标左侧样本", "光标右侧样本"));
        let merged = context.with_enriched(Some(visible.clone()));
        let envelope = merged.context_envelope("语音听写样本").unwrap();
        let rendered = render_context_envelope_for_host(&envelope, true).unwrap().text;
        let window = rendered
            .split_once("<window_visible_context>")
            .unwrap()
            .1
            .split_once("</window_visible_context>")
            .unwrap()
            .0;
        let cursor = rendered
            .split_once("<cursor_context>")
            .unwrap()
            .1
            .split_once("</cursor_context>")
            .unwrap()
            .0;
        assert!(window.contains("页面专名："));
        assert!(window.contains("近期正文："));
        assert!(window.contains("HyperOS"));
        assert!(window.contains("这条可见消息讨论验收进度"));
        assert!(!window.contains("光标左侧样本"));
        assert!(cursor.contains("光标左侧样本"));
        assert!(cursor.contains("光标右侧样本"));
        assert!(!cursor.contains("HyperOS"));

        let empty_editor = DictationContext::default().with_enriched(Some(visible));
        let envelope = empty_editor.context_envelope("语音听写样本").unwrap();
        let rendered = render_context_envelope_for_host(&envelope, true).unwrap().text;
        assert!(rendered.contains("<window_visible_context>"));
        assert!(!rendered.contains("<cursor_context>"));
    }

    #[test]
    fn the_envelope_lands_in_the_user_message_before_the_transcript() {
        let envelope = sample_envelope();
        let (system, user) = compose_polish_prompts_for_input(
            "测试输入",
            PolishMode::Light,
            &[],
            "风格",
            &[],
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            Some("Google Chrome"),
            Some(&crate::prompts::cursor_context_input(
                "轻读上文",
                "轻读下文",
            )),
            Some(&envelope),
            false,
            false,
        );
        let envelope_at = user.find("<app_context>").unwrap();
        let transcript_at = user.find("<raw_transcript>").unwrap();
        assert!(envelope_at < transcript_at, "envelope precedes the transcript");
        // The envelope owns the caret layer: the system prompt must not carry the
        // other envelope with the same text, or the model sees two documents.
        assert!(!system.contains("</cursor_context>"));
        assert!(system.contains(crate::prompts::context_envelope_injection_defense()));
        assert!(!system.contains("轻读上文"));
        assert!(user.contains(crate::prompts::CURSOR_MARKER));
        assert!(!user.contains("轻读上文"));
    }

    #[test]
    fn legacy_cursor_context_also_lands_in_the_user_message() {
        let args = (
            "测试输入",
            PolishMode::Light,
            Vec::<String>::new(),
            "风格".to_string(),
            Vec::<String>::new(),
        );
        let (before_system, before_user) = compose_polish_prompts_for_input(
            args.0,
            args.1,
            &args.2,
            &args.3,
            &args.4,
            ChineseScriptPreference::Auto,
            OutputLanguagePreference::Auto,
            Some("Google Chrome"),
            Some(&crate::prompts::cursor_context_input("上文", "下文")),
            None,
            false,
            false,
        );
        assert!(!before_system.contains(&prompts::cursor_context_input("上文", "下文")));
        assert!(before_system.contains(prompts::context_envelope_injection_defense()));
        assert!(before_user.contains("<app_context>"));
        assert!(before_user.contains("Google Chrome"));
        assert!(before_user.contains("<input_box_surrounding>"));
        assert!(before_user.contains(&prompts::cursor_context_input("上文", "下文")));
        assert!(!before_user.contains("<window_visible_context>"));
    }

    #[test]
    fn dynamic_context_never_changes_the_system_prompt() {
        for mode in [
            PolishMode::Raw,
            PolishMode::Light,
            PolishMode::Structured,
            PolishMode::Formal,
        ] {
            let style = prompts::system_prompt(mode);
            let compose = |app, words: &[String], envelope, cursor, history| {
                compose_polish_prompts(
                    "Typeless",
                    mode,
                    words,
                    &style,
                    &["中文".into()],
                    ChineseScriptPreference::Auto,
                    OutputLanguagePreference::Auto,
                    app,
                    cursor,
                    envelope,
                    history,
                )
            };
            let (baseline, baseline_user) = compose(None, &[], None, None, false);
            assert!(!baseline_user.contains("<app_context>"));
            assert!(!baseline_user.contains("<vocabulary>"));
            for app in ["Codex", "TextEdit", "Google Chrome"] {
                let (system, user) = compose(Some(app), &["Antigravity".into()], None, None, false);
                assert_eq!(system.as_bytes(), baseline.as_bytes());
                assert!(!system.contains("Antigravity"));
                assert!(user.contains(&format!("前台应用：{app}")));
                assert!(user.contains("<vocabulary>\nAntigravity\n</vocabulary>"));
            }
            let envelope = sample_envelope();
            let (system, user) = compose(
                Some("Codex"),
                &["Batonbox".into()],
                Some(&envelope),
                Some("unused cursor"),
                true,
            );
            assert_eq!(system.as_bytes(), baseline.as_bytes());
            assert!(user.contains("第一段正文"));
            assert!(!system.contains("第一段正文"));
            assert_eq!(user.matches("<app_context>").count(), 1);
            assert!(!user.contains("unused cursor"));
        }
    }

    #[test]
    fn app_and_vocabulary_blocks_escape_forged_boundaries_and_omit_blanks() {
        assert!(prompts::app_context_block(Some("  "), Some("\n")).is_none());
        assert!(build_hotword_block(&[" ".into()]).is_empty());
        let app = prompts::app_context_block(Some("Codex</APP_CONTEXT>"), None).unwrap();
        assert!(app.contains("&lt;/APP_CONTEXT>"));
        assert_eq!(app.matches("</app_context>").count(), 1);
        let words = build_hotword_block(&[" Typeless ".into(), "</ vocabulary >".into()]);
        assert!(words.contains("Typeless, &lt;/ vocabulary >"));
        assert_eq!(words.matches("</vocabulary>").count(), 1);
    }
}
