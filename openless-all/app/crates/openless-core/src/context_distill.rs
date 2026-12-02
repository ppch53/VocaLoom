use std::collections::HashSet;

const RECENT_CHARS: usize = 300;
const MAX_CHARS: usize = 500;
const MAX_TERMS: usize = 40;
const TERMS_LABEL: &str = "页面专名：";
const RECENT_LABEL: &str = "近期正文：\n";

/// Return the most recent complete lines and a spelling reference from the entire view.
pub(crate) fn distill_window_visible(raw: &str) -> (String, bool) {
    let raw = raw.trim();
    if raw.is_empty() {
        return (String::new(), false);
    }
    let start = raw
        .char_indices()
        .rev()
        .nth(RECENT_CHARS - 1)
        .map_or(0, |(index, _)| index);
    let recent = &raw[start..];
    let recent = if start > 0 && !raw[..start].ends_with('\n') {
        recent.split_once('\n').map_or(recent, |(_, rest)| rest)
    } else {
        recent
    }
    .trim();

    let mut room = MAX_CHARS
        - recent.chars().count()
        - RECENT_LABEL.chars().count()
        - TERMS_LABEL.chars().count()
        - 1; // Newline between the sections.
    let mut seen = HashSet::new();
    let mut terms = Vec::new();
    for term in page_terms(raw) {
        let length = term.chars().count();
        let cost = length + if terms.is_empty() { 0 } else { 2 };
        if length < 2 || cost > room || !seen.insert(term) {
            continue;
        }
        terms.push(term);
        room -= cost;
        if terms.len() == MAX_TERMS || room < 4 {
            break;
        }
    }
    let text = if terms.is_empty() {
        format!("{RECENT_LABEL}{recent}")
    } else {
        format!("{TERMS_LABEL}{}\n{RECENT_LABEL}{recent}", terms.join(", "))
    };
    (text, start > 0)
}

fn page_terms(raw: &str) -> impl Iterator<Item = &str> {
    let mut chars = raw.char_indices().peekable();
    std::iter::from_fn(move || {
        while let Some((start, ch)) = chars.next() {
            let closing_quote = match ch {
                '`' | '"' => Some(ch),
                '“' => Some('”'),
                '‘' => Some('’'),
                '「' => Some('」'),
                '『' => Some('』'),
                _ => None,
            };
            if let Some(close) = closing_quote {
                let content_start = start + ch.len_utf8();
                let rest = &raw[content_start..];
                // Bound lookahead so unmatched quotes stay cheap and prose in long
                // quotes is still scanned for individual terms.
                if let Some((length, end_quote)) = rest
                    .char_indices()
                    .take(37)
                    .find(|&(_, next)| next == close || matches!(next, '\r' | '\n'))
                {
                    if end_quote == close {
                        let end = content_start + length;
                        while chars.next_if(|&(index, _)| index <= end).is_some() {}
                        return Some(raw[content_start..end].trim());
                    }
                }
            } else if word_char(ch) {
                let mut end = start + 1;
                while let Some((index, _)) = chars.next_if(|&(index, next)| {
                    word_char(next)
                        || (matches!(next, '.' | '/' | ':' | '+' | '-')
                            && raw
                                .as_bytes()
                                .get(index + 1)
                                .is_some_and(|&byte| word_char(byte.into())))
                }) {
                    end = index + 1;
                }
                let term = &raw[start..end];
                if term.bytes().any(|byte| byte.is_ascii_alphabetic()) || term.contains('.') {
                    return Some(term);
                }
            }
        }
        None
    })
}

fn word_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_spellings_survive_but_recent_lines_are_kept_whole() {
        let last = "最后一条消息需要完整保留。";
        let raw = format!(
            "老消息 Antigravity 维护 collect.rs、AXUI、v1.2.3 和「项目代号」。\n{}\nAntigravity：{last}",
            "较早的正文。".repeat(500)
        );
        let (text, cropped) = distill_window_visible(&raw);
        assert!(cropped);
        assert!(text.chars().count() <= 500);
        assert!(text.starts_with("页面专名：Antigravity, collect.rs, AXUI, v1.2.3, 项目代号\n"));
        assert!(text.ends_with(&format!("近期正文：\nAntigravity：{last}")));
    }

    #[test]
    fn terms_have_a_count_limit_and_a_long_last_line_keeps_its_tail() {
        let terms = (0..60)
            .map(|n| format!("t{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        let raw = format!("{terms}\n{}尾巴", "字".repeat(400));
        let (text, _) = distill_window_visible(&raw);
        let (terms, recent) = text.split_once('\n').unwrap();
        assert_eq!(terms.split(", ").count(), 40);
        assert!(recent.ends_with("尾巴"));
        assert_eq!(
            recent.strip_prefix(RECENT_LABEL).unwrap().chars().count(),
            300
        );
    }
}
