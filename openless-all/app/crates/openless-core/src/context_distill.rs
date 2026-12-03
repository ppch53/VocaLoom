use std::collections::HashSet;

const RECENT_CHARS: usize = 300;
const MAX_CHARS: usize = 500;
const MAX_TERMS: usize = 40;
const TERMS_LABEL: &str = "页面专名：";
const RECENT_LABEL: &str = "近期正文：\n";
const STOP_WORDS: &str = concat!(
    "a an about after all also am and any are as at back be because been before ",
    "being between both but by can code could did do does down each for from get had has have how i ",
    "if in into is it its issues just like may me more most my new no not now of on one only or other ",
    "our out over page pull requests same see she should so some than that the their them then there ",
    "these they this those through to too under up us use very was we were what when where which who ",
    "will with would you your",
);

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
    let mut chars = raw.char_indices().rev().peekable();
    std::iter::from_fn(move || {
        while let Some((index, ch)) = chars.next() {
            let end = index + ch.len_utf8();
            let opening_quote = match ch {
                '\'' if !raw[end..].starts_with(word_char) => Some(ch),
                '`' | '"' => Some(ch),
                '”' => Some('“'),
                '’' if !raw[end..].starts_with(word_char) => Some('‘'),
                '」' => Some('「'),
                '』' => Some('『'),
                _ => None,
            };
            if let Some(open) = opening_quote {
                // Bound lookahead so unmatched quotes stay cheap and prose in long
                // quotes is still scanned for individual terms.
                if let Some((start, quote)) =
                    raw[..index]
                        .char_indices()
                        .rev()
                        .take(37)
                        .find(|&(start, quote)| {
                            matches!(quote, '\r' | '\n')
                                || (quote == open
                                    && (!matches!(quote, '\'' | '‘')
                                        || !raw[..start].ends_with(word_char)))
                        })
                {
                    if quote == open {
                        while chars.next_if(|&(index, _)| index >= start).is_some() {}
                        let term = raw[start + open.len_utf8()..index].trim();
                        if !is_stop_word(term) {
                            return Some(term);
                        }
                    }
                }
            } else if word_char(ch) {
                let mut start = index;
                while let Some((index, _)) = chars
                    .next_if(|&(_, next)| word_char(next) || matches!(next, '.' | '/' | ':' | '-'))
                {
                    start = index;
                }
                let term = raw[start..end].trim_start_matches(['.', '/', ':', '-']);
                if is_page_word(raw, end - term.len(), term) && !is_stop_word(term) {
                    return Some(term);
                }
            }
        }
        None
    })
}

fn is_stop_word(term: &str) -> bool {
    term.bytes().all(|byte| byte.is_ascii_alphabetic())
        && STOP_WORDS
            .split_ascii_whitespace()
            .any(|word| word.eq_ignore_ascii_case(term))
}

fn is_page_word(raw: &str, start: usize, term: &str) -> bool {
    if term.contains(['.', '_', '/', '-', ':']) {
        return term.bytes().any(|byte| byte.is_ascii_alphanumeric());
    }
    let mut bytes = term.bytes();
    let first = bytes.next().unwrap_or_default();
    if bytes.any(|byte| byte.is_ascii_uppercase())
        || (term.bytes().any(|byte| byte.is_ascii_digit())
            && term.bytes().any(|byte| byte.is_ascii_alphabetic()))
    {
        return true;
    }
    let preceding = raw[..start].trim_end_matches([' ', '\t', '\r']);
    first.is_ascii_uppercase()
        && !preceding.is_empty()
        && !preceding.ends_with(['\n', '.', '!', '?', '。', '！', '？'])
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
        assert!(text.starts_with("页面专名：项目代号, v1.2.3, AXUI, collect.rs, Antigravity\n"));
        assert!(text.ends_with(&format!("近期正文：\nAntigravity：{last}")));
    }

    #[test]
    fn terms_have_a_count_limit_and_a_long_last_line_keeps_its_tail() {
        let terms = (0..60)
            .map(|n| format!("{}{}", char::from(b'A' + n / 10), n % 10))
            .collect::<Vec<_>>()
            .join(" ");
        let raw = format!("{terms}\n{}尾巴", "字".repeat(400));
        let (text, _) = distill_window_visible(&raw);
        let (terms, recent) = text.split_once('\n').unwrap();
        assert_eq!(terms.split(", ").count(), 40);
        assert!(terms.starts_with("页面专名：F9, F8"));
        assert!(!terms.contains("B9"));
        assert!(recent.ends_with("尾巴"));
        assert_eq!(
            recent.strip_prefix(RECENT_LABEL).unwrap().chars().count(),
            300
        );
    }

    #[test]
    fn english_prose_and_navigation_leave_room_for_identifiers_and_quotes() {
        let terms: Vec<_> = page_terms(concat!(
            "The quick brown fox. Sentence begins here. Issues Pull Requests Code\n",
            "This uses Codex and OpenLess with HTTP2, src/app.rs, module::entry, foo_bar, ",
            "`run`, 'voice edit', and 「轻提示」。",
        ))
        .collect();
        assert_eq!(
            terms,
            [
                "轻提示",
                "voice edit",
                "run",
                "foo_bar",
                "module::entry",
                "src/app.rs",
                "HTTP2",
                "OpenLess",
                "Codex"
            ]
        );
    }
}
