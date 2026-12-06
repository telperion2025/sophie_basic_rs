use std::path::{Path, PathBuf};

use crate::error::{BasicError, Result};

pub fn expand_library_source(
    source: &str,
    base: &Path,
    stack: &mut Vec<PathBuf>,
) -> Result<String> {
    let mut out = String::new();
    for line in source.lines() {
        let (_, body) = split_line_number(line);
        let trimmed = body.trim();
        if let Some(rest) = strip_keyword(trimmed, "LIBRARY") {
            let raw = rest.trim();
            let name = unquote(raw);
            if name.is_empty() {
                return Err(BasicError::new("Mistake"));
            }
            let path = if Path::new(&name).is_absolute() {
                PathBuf::from(&name)
            } else {
                base.join(&name)
            };
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            if stack.contains(&canonical) {
                return Err(BasicError::new(format!("LIBRARY cycle: {:?}", path)));
            }
            let text = std::fs::read_to_string(&path).map_err(|error| {
                BasicError::new(format!("Cannot load library {:?}: {}", path, error))
            })?;
            stack.push(canonical);
            let parent = path.parent().unwrap_or_else(|| Path::new("."));
            let expanded = expand_library_source(&text, parent, stack)?;
            stack.pop();
            out.push_str(&expanded);
            if !expanded.ends_with('\n') {
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    Ok(out)
}

fn split_line_number(text: &str) -> (Option<u32>, &str) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || (i < bytes.len() && !bytes[i].is_ascii_whitespace()) {
        return (None, text);
    }
    (text[..i].parse().ok(), text[i..].trim_start())
}

fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    let end = keyword.len();
    if text.len() >= end
        && text[..end].eq_ignore_ascii_case(keyword)
        && text[end..].starts_with(char::is_whitespace)
    {
        Some(&text[end..])
    } else {
        None
    }
}

fn unquote(text: &str) -> String {
    let text = text.trim();
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        text[1..text.len() - 1].to_string()
    } else {
        text.to_string()
    }
}
