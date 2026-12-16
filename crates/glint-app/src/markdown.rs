//! Just enough Markdown for chat answers, as styled spans. AppKit's own
//! Markdown importer drops block structure (paragraphs, lists, code fences)
//! when shown in an NSTextView, so we style it ourselves.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Body,
    Bold,
    Italic,
    Code,
    CodeBlock,
    Heading,
}

pub fn spans(md: &str) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut in_fence = false;
    for line in md.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            push(&mut out, line, Style::CodeBlock);
            continue;
        }
        if let Some(h) = heading(trimmed) {
            push(&mut out, h, Style::Heading);
            continue;
        }
        let (prefix, rest) = bullet(line);
        if !prefix.is_empty() {
            push(&mut out, &prefix, Style::Body);
        }
        inline(rest, &mut out);
    }
    out
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    (1..=6).contains(&hashes).then(|| line[hashes..].strip_prefix(' ')).flatten()
}

/// `- item` / `* item` → `• item`, keeping indentation.
fn bullet(line: &str) -> (String, &str) {
    let indent = line.len() - line.trim_start().len();
    let t = &line[indent..];
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(marker) {
            return (format!("{}• ", &line[..indent]), rest);
        }
    }
    (String::new(), line)
}

fn inline(text: &str, out: &mut Vec<(String, Style)>) {
    let mut rest = text;
    while !rest.is_empty() {
        let next = [("`", Style::Code), ("**", Style::Bold), ("__", Style::Bold), ("*", Style::Italic), ("_", Style::Italic)]
            .into_iter()
            .filter_map(|(m, s)| {
                let start = rest.find(m)?;
                // `_` inside words (snake_case) is not emphasis.
                if m.starts_with('_') && start > 0 && rest.as_bytes()[start - 1].is_ascii_alphanumeric() {
                    return None;
                }
                let end = rest[start + m.len()..].find(m)? + start + m.len();
                (end > start + m.len()).then_some((start, end, m, s))
            })
            .min_by_key(|&(start, _, m, _)| (start, std::cmp::Reverse(m.len())));
        match next {
            Some((start, end, m, style)) => {
                push(out, &rest[..start], Style::Body);
                push(out, &rest[start + m.len()..end], style);
                rest = &rest[end + m.len()..];
            }
            None => {
                push(out, rest, Style::Body);
                break;
            }
        }
    }
}

fn push(out: &mut Vec<(String, Style)>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    match out.last_mut() {
        Some((t, s)) if *s == style => t.push_str(text),
        _ => out.push((text.to_string(), style)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Style::*;

    #[test]
    fn styles() {
        let s = spans("# Title\nUse `ls -la` and **care**, my_var_name.\n- one\n```sh\necho hi\n```\ndone");
        assert_eq!(
            s,
            vec![
                ("Title\n".into(), Heading),
                ("Use ".into(), Body),
                ("ls -la".into(), Code),
                (" and ".into(), Body),
                ("care".into(), Bold),
                (", my_var_name.\n• one\n".into(), Body),
                ("echo hi\n".into(), CodeBlock),
                ("done".into(), Body),
            ]
        );
    }
}
