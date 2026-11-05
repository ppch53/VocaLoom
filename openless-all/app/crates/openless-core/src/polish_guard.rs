//! Bounded validation of ordinary dictation output, before it may reach input.

use std::collections::HashMap;

use crate::errors::{BackendError, BackendErrorCode};

const MIN_PERIOD: usize = 2;
const MAX_PERIOD: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rejection {
    Repetition,
    Length,
    Duration,
}

impl Rejection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Repetition => "repetition",
            Self::Length => "length",
            Self::Duration => "duration",
        }
    }

    pub(crate) fn error(self) -> BackendError {
        let mut error = BackendError::new(BackendErrorCode::Provider, "polish output rejected");
        error.details =
            Some(serde_json::json!({"kind":"polish_output_guard", "reason":self.as_str()}));
        error
    }
}

pub(crate) fn is_rejection(error: &BackendError) -> bool {
    error.code == BackendErrorCode::Provider
        && error.details.as_ref().is_some_and(|details| {
            details["kind"] == "polish_output_guard"
                && matches!(
                    details["reason"].as_str(),
                    Some("repetition" | "length" | "duration")
                )
        })
}

pub(crate) struct OutputGuard {
    source: Vec<char>,
    source_counts: HashMap<Vec<char>, usize>,
    output: Vec<char>,
    output_chars: usize,
    limit: usize,
}

impl OutputGuard {
    pub(crate) fn new(source: &str, translation: bool) -> Self {
        let input_chars = source.trim().chars().count();
        let limit = if translation {
            320.max(input_chars.saturating_mul(8).saturating_add(128))
        } else {
            64.max(input_chars.saturating_mul(3).saturating_add(32))
        };
        Self {
            source: normalize(source),
            source_counts: HashMap::new(),
            output: Vec::new(),
            output_chars: 0,
            limit,
        }
    }

    pub(crate) fn push(&mut self, text: &str) -> Result<(), Rejection> {
        // Inspect characters, not SSE chunks: a single oversized event and
        // arbitrarily split phrases must obey the same boundary.
        for character in text.chars() {
            self.output_chars += 1;
            if self.output_chars > self.limit {
                return Err(Rejection::Length);
            }
            if !character.is_alphanumeric() {
                continue;
            }
            self.output.push(character.to_ascii_lowercase());
            let len = self.output.len();
            for period in MIN_PERIOD..=MAX_PERIOD.min(len / 3) {
                let tail = &self.output[len - period..];
                if !tail.iter().any(|c| c.is_alphabetic())
                    || tail != &self.output[len - period * 2..len - period]
                    || tail != &self.output[len - period * 3..len - period * 2]
                {
                    continue;
                }
                let permitted = *self.source_counts.entry(tail.to_vec()).or_insert_with(|| {
                    self.source
                        .windows(period)
                        .filter(|window| *window == tail)
                        .count()
                });
                let mut repeats = 3;
                while repeats <= permitted
                    && len >= period * (repeats + 1)
                    && &self.output[len - period * (repeats + 1)..len - period * repeats] == tail
                {
                    repeats += 1;
                }
                if repeats > permitted {
                    return Err(Rejection::Repetition);
                }
            }
        }
        Ok(())
    }

    pub(crate) fn validate(source: &str, output: &str, translation: bool) -> Result<(), Rejection> {
        Self::new(source, translation).push(output)
    }
}

fn normalize(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_output_has_the_requested_limit_and_counts_unicode_characters() {
        let mut guard = OutputGuard::new("十个字以内", false);
        assert_eq!(guard.limit, 64);
        assert_eq!(guard.push(&"。".repeat(64)), Ok(()));
        assert_eq!(guard.push("。"), Err(Rejection::Length));
        assert_eq!(OutputGuard::new(&"字".repeat(100), false).limit, 332);
    }

    #[test]
    fn phrase_loops_are_rejected_by_the_third_repetition_with_any_separator() {
        for separator in [", ", "，", " ", "\n", ""] {
            let two = format!("Claude Opus 5.5{separator}Claude Opus 5.5{separator}");
            let mut guard = OutputGuard::new("克莱奥的飞豹五零一。", false);
            assert_eq!(guard.push(&two), Ok(()));
            assert_eq!(guard.push("Claude Opus 5.5"), Err(Rejection::Repetition));
            assert_eq!(
                OutputGuard::validate("这个品牌", &format!("苹果{separator}").repeat(3), false),
                Err(Rejection::Repetition)
            );
        }
    }

    #[test]
    fn event_chunking_does_not_change_the_rejection() {
        let text = "Claude Opus 5.5, Claude Opus 5.5, Claude Opus 5.5";
        let mut guard = OutputGuard::new("模型名", false);
        let mut result = Ok(());
        for character in text.chars() {
            result = guard.push(&character.to_string());
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, OutputGuard::validate("模型名", text, false));
        assert_eq!(result, Err(Rejection::Repetition));
    }

    #[test]
    fn source_authorized_repeats_emphasis_lists_and_numbers_survive() {
        let repeated = "请检查 Please check。请检查 Please check。请检查 Please check。";
        assert_eq!(OutputGuard::validate(repeated, repeated, false), Ok(()));
        assert_eq!(
            OutputGuard::validate("非常非常重要", "非常非常重要！", false),
            Ok(())
        );
        assert_eq!(
            OutputGuard::validate("列出一二三", "一、Claude；二、Gemini；三、GPT。", false),
            Ok(())
        );
        assert_eq!(
            OutputGuard::validate("很多个零", "000000000000000000000000000000", false),
            Ok(())
        );
        assert_eq!(
            OutputGuard::validate(repeated, &format!("{repeated}请检查 Please check。"), false),
            Err(Rejection::Repetition)
        );
    }

    #[test]
    fn translation_has_its_own_larger_budget() {
        let text = "A useful translated sentence with detailed terminology. ";
        assert!(text.chars().count() > 32);
        assert_eq!(
            OutputGuard::validate("测试", &format!("{text}More information follows."), true),
            Ok(())
        );
        assert_eq!(
            OutputGuard::validate("测试", &format!("{text}More information follows."), false),
            Err(Rejection::Length)
        );
    }
}
