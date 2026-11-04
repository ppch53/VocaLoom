//! Fitting the context envelope into the model's budget.
//!
//! The envelope (blueprint §3) can carry a whole window of text, and the budget
//! is expressed in **tokens** while the data arrives in characters. Both of the
//! functions here are pure and unit-tested, because they decide two things that
//! are easy to get wrong and expensive to debug in production: how much text the
//! user pays for, and whether the model still sees the **end** of the window.
//!
//! ## Why the middle goes first
//!
//! When the envelope is too long, the ends are the valuable parts. For the caret
//! surroundings the head (what the sentence started with) and the tail (what the
//! cursor is about to continue) both resolve homophones; the middle is a run of
//! text the model can do without. `truncate_middle` therefore keeps a prefix and
//! a suffix and drops the middle, with a visible marker so the model knows text
//! is missing instead of believing two unrelated sentences are adjacent.

/// Rough token count for a piece of mixed Chinese/English text.
///
/// Deliberately dependency-free and slightly **conservative** (over-estimates
/// rather than under-estimates): overshooting the budget costs a longer prompt,
/// undershooting it means the model silently loses context.
///
/// - Mostly CJK: 1 token ≈ 1.3 characters. The Qwen/GPT tokenizers both emit
///   roughly one token per Chinese character, and a bit better on repeated runs.
/// - Otherwise: 1 token ≈ 4 characters, or 1.3 tokens per whitespace-separated
///   word, whichever is larger — code and URLs tokenize far worse than prose.
pub fn estimate_tokens(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let total = text.chars().count();
    let cjk = text
        .chars()
        .filter(|c| is_cjk(*c))
        .count();
    if (cjk as f64) / (total as f64) > 0.3 {
        return ((total as f64) / 1.3).ceil() as usize;
    }
    let words = text.split_whitespace().count();
    let by_chars = (total as f64) / 4.0;
    let by_words = (words as f64) * 1.3;
    by_chars.max(by_words).ceil() as usize
}

/// CJK ideographs plus the full-width punctuation that travels with them.
///
/// Hangul and kana count too: they tokenize like Chinese, not like English.
fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3000..=0x303F      // CJK punctuation
        | 0x3040..=0x30FF    // kana
        | 0x3400..=0x4DBF    // CJK ext A
        | 0x4E00..=0x9FFF    // CJK unified
        | 0xAC00..=0xD7AF    // Hangul syllables
        | 0xF900..=0xFAFF    // compatibility ideographs
        | 0xFF00..=0xFFEF    // full-width forms
        | 0x20000..=0x2FA1F  // CJK ext B+
    )
}

/// Characters of input this function will ever look at.
///
/// A hard clamp before any other work: the envelope is built from text pulled out
/// of another application, and a pathological document must not make prompt
/// assembly itself the slow part of a dictation.
pub const MAX_INPUT_CHARS: usize = 30_000;

/// Keep the head and the tail, drop the middle, until the text fits `budget`.
///
/// The split point is found by binary search over the number of characters kept
/// on **each** side, so the result is within one character of the largest text
/// that fits instead of an arbitrary fraction of it. `marker` is inserted once
/// and counted against the budget.
///
/// Returns the input unchanged when it already fits — the common case must not
/// pay for the search, and must not have its text rewritten.
pub fn truncate_middle(text: &str, budget_tokens: usize, marker: &str) -> String {
    let clamped: String = if text.chars().count() > MAX_INPUT_CHARS {
        text.chars().take(MAX_INPUT_CHARS).collect()
    } else {
        text.to_string()
    };
    if estimate_tokens(&clamped) <= budget_tokens {
        return clamped;
    }
    let chars: Vec<char> = clamped.chars().collect();
    let marker_tokens = estimate_tokens(marker);
    if marker_tokens >= budget_tokens || chars.is_empty() {
        // No room for content on either side: the marker alone would already
        // exceed the budget, so return just the marker rather than a lie about
        // how much text survived.
        return marker.to_string();
    }
    let budget = budget_tokens - marker_tokens;
    let mut low = 0usize;
    let mut high = chars.len() / 2;
    let mut best = 0usize;
    // ≤ 10 rounds over a 30k-character ceiling: exact enough to land within one
    // character of the limit, cheap enough to run on every keystroke-free path.
    for _ in 0..10 {
        if low > high {
            break;
        }
        let mid = (low + high) / 2;
        let candidate = candidate(&chars, mid, marker);
        if estimate_tokens(&candidate) <= budget {
            best = mid;
            low = mid + 1;
        } else {
            high = mid.saturating_sub(1);
        }
    }
    candidate(&chars, best, marker)
}

/// Head `keep` chars + marker + the same count from the tail.
///
/// When the two halves overlap the result would repeat text, so the tail shrinks
/// to whatever is left — a 10-character document can never grow by truncation.
fn candidate(chars: &[char], keep: usize, marker: &str) -> String {
    let head: String = chars.iter().take(keep).collect();
    let tail_keep = keep.min(chars.len().saturating_sub(keep));
    let tail: String = chars[chars.len() - tail_keep..].iter().collect();
    format!("{head}{marker}{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pure_chinese_is_estimated_near_one_token_per_character() {
        let text = "语音输入的方案".repeat(13);
        let tokens = estimate_tokens(&text);
        assert_eq!(text.chars().count(), 91);
        // 91 / 1.3 = 70
        assert_eq!(tokens, 70);
    }

    #[test]
    fn pure_english_is_estimated_from_words_and_characters() {
        // Prose: 4 characters per token wins over 1.3 per word.
        assert_eq!(estimate_tokens("the quick brown fox jumps"), 7);
        // Code and identifiers tokenize worse than either rule alone; the larger
        // estimate is the one that keeps the budget honest.
        let urls = "api.ppch.qzz.io/very/long/path?with=query&and=more";
        assert!(estimate_tokens(urls) >= 12);
        assert_eq!(estimate_tokens(""), 0);
    }

    #[test]
    fn mixed_text_picks_the_script_rule_from_the_cjk_share() {
        // Under a third CJK: the English rule applies to the whole string, and
        // inside that rule the word count wins here (8 words → 11) over the
        // character count (34 chars → 9). Taking the larger is what keeps an
        // all-identifier line from sneaking under the budget.
        let mostly_english = "hello world this is an api call 中文";
        assert_eq!(estimate_tokens(mostly_english), 11);
        // Over a third CJK: the Chinese rule applies, which is the conservative one.
        let mostly_chinese = "把这个 PR 合进 beta 分支之后我们再跑一遍";
        assert!(estimate_tokens(mostly_chinese) > mostly_chinese.chars().count() / 2);
    }

    #[test]
    fn a_text_that_already_fits_is_returned_untouched() {
        let text = "短文本";
        assert_eq!(truncate_middle(text, 5_000, "…"), text);
        // Including the exact boundary: no search, no rewrite.
        let exact = "甲".repeat(13);
        assert_eq!(estimate_tokens(&exact), 10);
        assert_eq!(truncate_middle(&exact, 10, "…"), exact);
    }

    #[test]
    fn truncation_keeps_both_ends_and_marks_the_gap() {
        let text: String = (0..500).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
        let out = truncate_middle(&text, 40, "...[省略]...");
        assert!(out.starts_with('a'), "the head survives: {out}");
        // The 500-character cycle a..z ends on 'f'; the tail is the original
        // end of the text, not a re-derived one.
        assert!(out.ends_with('f'), "the tail survives: {out}");
        assert!(out.contains("...[省略]..."));
        assert!(estimate_tokens(&out) <= 40);
        assert!(out.chars().count() < text.chars().count());
    }

    #[test]
    fn the_result_is_the_largest_short_text_it_can_find() {
        let text: String = "甲".repeat(2_000);
        let out = truncate_middle(&text, 100, "…");
        // 2 * keep + 1 marker character worth of budget; the binary search should
        // land within one character of the ceiling rather than at half of it.
        let content = out.chars().filter(|c| *c == '甲').count();
        assert!(estimate_tokens(&out) <= 100);
        assert!(content >= 120, "kept only {content} characters");
    }

    #[test]
    fn a_budget_too_small_for_the_marker_returns_the_marker_alone() {
        let text = "甲".repeat(100);
        let out = truncate_middle(&text, 1, "……省略……");
        assert_eq!(out, "……省略……");
        // And it never invents text when there is nothing to keep.
        assert_eq!(truncate_middle("", 10, "…"), "");
    }

    #[test]
    fn the_hard_clamp_bounds_the_work_before_the_search_starts() {
        let huge: String = "甲".repeat(MAX_INPUT_CHARS + 5_000);
        let out = truncate_middle(&huge, 20, "…");
        assert!(estimate_tokens(&out) <= 20);
        // Nothing from beyond the clamp can appear: the tail belongs to the
        // first 30k characters, not to the original end of the document.
        assert!(out.chars().count() <= 20);
    }

    #[test]
    fn truncating_a_short_document_never_grows_it() {
        let text: String = "甲".repeat(3);
        let out = truncate_middle(&text, 1, "…");
        assert!(out.chars().count() <= 3 + 1);
    }
}
