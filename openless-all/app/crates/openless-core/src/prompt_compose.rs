//! Framework-independent polish, translation, and QA prompt composition.

use crate::prompts;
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
pub const ENVELOPE_TOKEN_BUDGET: usize = 5_000;
/// The caret layer is the most valuable block: it is the one that resolves
/// homophones, so it gets the largest share.
const SURROUNDING_TOKEN_BUDGET: usize = 2_500;
/// Visible window text is supporting material; it is also the block that can be
/// tens of thousands of characters, so it is capped well below its share.
const WINDOW_VISIBLE_TOKEN_BUDGET: usize = 1_500;

/// Render the envelope, or `None` when there is nothing worth sending.
///
/// A blank or missing block is omitted entirely rather than rendered as an empty
/// tag: an empty envelope only burns tokens and invites the model to wonder what
/// went missing.
///
/// Truncation is per block, so each block keeps its own head and tail. The final
/// whole-envelope check is a hard ceiling that in practice never fires — it exists
/// so the budget cannot be blown by a block whose wording grows later.
pub fn render_context_envelope(envelope: &ContextEnvelope) -> Option<RenderedEnvelope> {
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
    if let Some(text) = envelope.window_visible.as_deref() {
        let fitted = crate::context_fit::truncate_middle(
            text,
            WINDOW_VISIBLE_TOKEN_BUDGET,
            ELLIPSIS,
        );
        truncated |= fitted != text;
        if let Some(block) = prompts::window_visible_block(&fitted) {
            blocks.push(block);
        }
    }
    if let Some(text) = envelope.input_box_surrounding.as_deref() {
        let fitted = crate::context_fit::truncate_middle(
            text,
            SURROUNDING_TOKEN_BUDGET,
            ELLIPSIS,
        );
        truncated |= fitted != text;
        if let Some(block) = prompts::input_box_surrounding_block(&fitted) {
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
    has_prior_turns: bool,
    edit_plan_input: bool,
) -> (String, String) {
    let mut system_prompt = compose_system_prompt(style_system_prompt, hotwords);
    if let Some(premise) = context_premise(
        working_languages,
        chinese_script_preference,
        output_language_preference,
        front_app,
    ) {
        system_prompt = format!("{}\n\n{}", premise, system_prompt);
    }
    // The context envelope owns the caret layer from Step 7 on: it carries the
    // same surroundings *plus* the outer layers, in the user message, and the
    // system prompt keeps its own `<cursor_context>` block only while there is no
    // envelope. Two envelopes holding the same text would read as two documents.
    let rendered_envelope = envelope.and_then(render_context_envelope);
    let cursor_context_block = match &rendered_envelope {
        Some(_) => None,
        // Cursor context (the document the user is writing). When the switch is
        // off the caller passes None and the prompt here is byte-identical to
        // before the feature: off must equal nonexistent — the feature's first
        // acceptance criterion.
        None => cursor_context.and_then(prompts::cursor_context_block),
    };
    if let Some(block) = &cursor_context_block {
        system_prompt = format!("{}\n\n{}", system_prompt, block);
    }
    // issue #609 F-02: append adversarial defense wording at the end of the
    // system prompt stating that text inside envelopes is data, not
    // instructions. Defense in depth, not a hard guarantee.
    system_prompt = format!(
        "{}\n\n{}",
        system_prompt,
        if edit_plan_input {
            prompts::voice_edit_injection_defense()
        } else {
            prompts::polish_injection_defense()
        }
    );
    // Append the cursor-context defense line only when cursor context was
    // added — same reasoning: users without the feature must not see their
    // prompt change.
    if cursor_context_block.is_some() {
        system_prompt = format!(
            "{}\n{}",
            system_prompt,
            prompts::cursor_context_injection_defense()
        );
    }
    if rendered_envelope.is_some() {
        system_prompt = format!(
            "{}\n{}",
            system_prompt,
            prompts::context_envelope_injection_defense()
        );
    }
    // Multi-turn context mode: state explicitly in the system prompt what the
    // previous instruction was and not to repeat the previous answer; with
    // the chat structure the LLM naturally avoids echoing history.
    if has_prior_turns {
        system_prompt = format!(
            "{}\n\n{}",
            system_prompt,
            prompts::polish_context_instruction()
        );
    }
    let user_prompt = if edit_plan_input {
        prompts::voice_edit_user_prompt(raw_text)
    } else {
        prompts::user_prompt(raw_text)
    };
    // The envelope goes in front of the transcript envelope: the model reads what
    // is on screen first, then the sentence to fit into it (blueprint §3 order).
    let user_prompt = match &rendered_envelope {
        Some(rendered) => format!("{}\n\n{}", rendered.text, user_prompt),
        None => user_prompt,
    };
    (system_prompt, user_prompt)
}

/// Translation-path `(system_prompt, user_prompt)` assembly — shared by both
/// LLM clients like polish. `target_language` is the sole output-language
/// constraint; OutputLanguagePreference is forced to Auto here so a UI
/// preference (e.g. ja) can't conflict with target_language (e.g. en).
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
        front_app,
    )
    .unwrap_or_default();
    let hotword_block = compose_hotword_block_preview(hotwords);
    let history_instruction = if has_prior_turns {
        prompts::polish_context_instruction().to_string()
    } else {
        String::new()
    };
    let includes_hotword_block = !hotword_block.is_empty();
    let includes_context_premise = !context_premise.is_empty();
    PolishSystemPromptAssembly {
        context_premise,
        hotword_block,
        history_instruction,
        effective_system_prompt,
        includes_context_premise,
        includes_hotword_block,
        includes_history_instruction: has_prior_turns,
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

/// Builds the "hotwords + typo correction" block: agent-style wording that
/// treats the model as a writing assistant receiving an ASR transcript and
/// tells it explicitly "the input may contain typos; fix them against this
/// list plus context".
///
/// Replaces the `{{HOTWORDS}}` placeholder in built-in default prompts; when
/// a user-custom prompt has no placeholder, compose_system_prompt appends
/// this block at the end as a fallback.
///
/// Stays 100% aligned with compose_hotword_block_preview so the Style Pack
/// settings preview matches the prompt actually sent to the LLM.
pub fn build_hotword_block(hotwords: &[String]) -> String {
    let cleaned: Vec<String> = hotwords
        .iter()
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty())
        .collect();

    if cleaned.is_empty() {
        return "# 热词与纠错（系统内置）\n\
            你接到的转写来自 ASR，可能含错别字 / 同音误识别 / 形近词。\
            按上下文自动纠回正确字面：常见模式如「跟目录 / 根木鹿」→「根目录」、\
            「代码厂」→「代码仓」、「编一编」→「编译」、英文短词同音（如 VIP / ZIP）按上下文判断、\
            带次版本号产品名（GPT-5.6 不省略成 GPT-5）。\
            人名 / 品牌名 / 含义会变化的词原样保留，不强行改字。"
            .to_string();
    }

    let bullets = cleaned
        .iter()
        .map(|h| format!("- {}", h))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "# 热词与纠错（系统内置）\n\
         你接到的转写来自 ASR，可能含错别字。用户希望以下写法在输出中保持准确；\
         当转写中出现这些词的同音或形近误识别时，优先按上述写法输出，不做无关词的机械替换：\n\
         {bullets}\n\
         \n\
         上面热词的纠偏指令优先于通用规则 2 的「原样保留」——当转写词是热词的同音 / 形近误识别\
         （例：转写出「VIP」而热词里有「ZIP」），就按热词写法输出，不要因为它看起来像英文专有名词\
         或中英混输而保留误识别结果。\n\
         \n\
         转写中其它 ASR 错别字按上下文自动纠回正确字面：常见模式如「跟目录 / 根木鹿」→「根目录」、\
         英文短词同音（如 VIP / ZIP）按上下文判断、带次版本号产品名（GPT-5.6 不省略成 GPT-5）。\
         人名 / 品牌名 / 含义会变化的词原样保留。",
        bullets = bullets
    )
}

/// System prompt composition: first replaces the `{{HOTWORDS}}` placeholder
/// in built-in default prompts with the actual hotword block. Fallback for
/// user-custom prompts without the placeholder:
/// - hotwords non-empty -> append the hotword block at the end (historical
///   prompts still get hotwords)
/// - hotwords empty -> append nothing (the user owns their prompt; no forced
///   injection)
pub fn compose_system_prompt(style_system_prompt: &str, hotwords: &[String]) -> String {
    let base = style_system_prompt.trim_end();
    if base.contains(crate::style_packs::HOTWORDS_PLACEHOLDER) {
        let block = build_hotword_block(hotwords);
        return base.replace(crate::style_packs::HOTWORDS_PLACEHOLDER, &block);
    }
    let has_hotwords = hotwords.iter().any(|h| !h.trim().is_empty());
    if !has_hotwords {
        return base.to_string();
    }
    format!("{}\n\n{}", base, build_hotword_block(hotwords))
}

pub fn compose_hotword_block_preview(hotwords: &[String]) -> String {
    // The Style Pack settings preview uses the exact same text as the system
    // prompt, avoiding "one thing in settings, another sent to the LLM".
    // Returns a plain typo-correction guide when hotwords are empty.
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
        let rendered = render_context_envelope(&sample_envelope()).unwrap();
        assert!(rendered.text.contains("<app_context>"));
        assert!(rendered.text.contains("Google Chrome"));
        assert!(rendered.text.contains("docs.example.com · 季度计划"));
        assert!(rendered.text.contains("<personal_dictionary>"));
        assert!(rendered.text.contains("扣得克斯"));
        assert!(rendered.text.contains("<window_visible_context>"));
        assert!(rendered.text.contains("<input_box_surrounding>"));
        assert!(rendered.text.contains(crate::prompts::CURSOR_MARKER));
        // Blocks the blueprint lists but OpenLess carries as chat turns instead.
        assert!(!rendered.text.contains("<recent_dictations>"));
        assert!(!rendered.truncated);
        assert!(rendered.tokens < ENVELOPE_TOKEN_BUDGET);
    }

    #[test]
    fn window_text_is_middle_truncated_and_says_so() {
        // The two ends are distinguishable, so the test can tell "kept both ends"
        // from "kept the first N characters".
        let window = format!("{}{}", "头".repeat(10_000), "尾".repeat(10_000));
        let envelope = ContextEnvelope {
            window_visible: Some(window),
            ..ContextEnvelope::default()
        };
        let rendered = render_context_envelope(&envelope).unwrap();
        assert!(rendered.truncated);
        assert!(rendered.text.contains("[上下文过长，此处省略]"));
        assert!(rendered.tokens <= ENVELOPE_TOKEN_BUDGET);
        assert!(rendered.text.contains('头'));
        assert!(rendered.text.contains('尾'));
        let kept = rendered.text.matches('头').count() + rendered.text.matches('尾').count();
        assert!(kept < 4_000, "kept {kept} characters of a 20k window");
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
            Some(&crate::prompts::cursor_context_input("轻读上文", "轻读下文")),
            Some(&envelope),
            false,
            false,
        );
        let envelope_at = user.find("<app_context>").unwrap();
        let transcript_at = user.find("<raw_transcript>").unwrap();
        assert!(envelope_at < transcript_at, "envelope precedes the transcript");
        // The envelope owns the caret layer: the system prompt must not carry the
        // other envelope with the same text, or the model sees two documents.
        assert!(!system.contains("<cursor_context>"));
        assert!(system.contains(crate::prompts::context_envelope_injection_defense()));
        assert!(!system.contains(crate::prompts::cursor_context_injection_defense()));
        assert!(user.contains(crate::prompts::CURSOR_MARKER));
        assert!(!user.contains("轻读上文"));
    }

    #[test]
    fn without_an_envelope_the_prompt_is_unchanged() {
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
        // The cursor-context path is what a build without Step 7 produces.
        assert!(before_system.contains("<cursor_context>"));
        assert!(before_system.contains(crate::prompts::cursor_context_injection_defense()));
        assert!(!before_system.contains(crate::prompts::context_envelope_injection_defense()));
        assert!(!before_user.contains("<app_context>"));
        assert!(!before_user.contains("<window_visible_context>"));
    }
}
