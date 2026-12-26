//! The part of TOML that Create's settings files are written in: tables, comments, and one plain value a key.

use super::{Entry, Range};
use std::fmt;

/// A value as a file has it.
#[derive(Clone, Debug, PartialEq)]
pub enum Datum {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    /// A list, a date or a table in a line, which no setting of Create's is.
    Other,
}

impl fmt::Display for Datum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Datum::Bool(v) => write!(f, "{v}"),
            Datum::Int(v) => write!(f, "{v}"),
            Datum::Float(v) => write!(f, "{v:?}"),
            Datum::Text(v) => write!(f, "{v:?}"),
            Datum::Other => write!(f, "[]"),
        }
    }
}

/// Each value of `text` with its table and name, in order; the number of a line that can't be read, from 1.
pub fn read(text: &str) -> Vec<Result<(String, String, Datum), usize>> {
    let mut out = Vec::new();
    // None in a table whose own line can't be read: what is in it belongs nowhere.
    let mut section = Some(String::new());
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = header(line);
            if section.is_none() {
                out.push(Err(i + 1));
            }
            continue;
        }
        let Some(table) = &section else { continue };
        let read = key(line).and_then(|(mut path, rest)| {
            let value = datum(rest.strip_prefix('=')?.trim_start())?;
            let name = path.pop()?;
            if !table.is_empty() {
                path.insert(0, table.clone());
            }
            Some((path.join("."), name, value))
        });
        out.push(read.ok_or(i + 1));
    }
    out
}

/// `[a.b."c"]`.
fn header(line: &str) -> Option<String> {
    let (path, rest) = key(line.strip_prefix('[')?.trim_start())?;
    ends(rest.strip_prefix(']')?).then(|| path.join("."))
}

/// Whether nothing but a comment is left of a line.
fn ends(rest: &str) -> bool {
    let rest = rest.trim_start();
    rest.is_empty() || rest.starts_with('#')
}

/// A key with its dots, and what follows it.
fn key(mut s: &str) -> Option<(Vec<String>, &str)> {
    let mut path = Vec::new();
    loop {
        let (part, rest) = if s.starts_with(['"', '\'']) {
            string(s)?
        } else {
            let bare = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            let end = s.find(|c| !bare(c)).unwrap_or(s.len());
            if end == 0 {
                return None;
            }
            (s[..end].to_owned(), &s[end..])
        };
        path.push(part);
        let rest = rest.trim_start();
        match rest.strip_prefix('.') {
            Some(more) => s = more.trim_start(),
            None => return Some((path, rest)),
        }
    }
}

/// A string in quotes, and what follows it.
fn string(s: &str) -> Option<(String, &str)> {
    let quote = s.chars().next()?;
    let mut out = String::new();
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        if c == quote {
            return Some((out, &s[i + 1..]));
        }
        if c != '\\' || quote == '\'' {
            out.push(c);
            continue;
        }
        out.push(match chars.next()?.1 {
            'n' => '\n',
            't' => '\t',
            c @ ('"' | '\\') => c,
            _ => return None,
        });
    }
    None
}

fn datum(s: &str) -> Option<Datum> {
    if s.starts_with(['"', '\'']) {
        let (text, rest) = string(s)?;
        return ends(rest).then_some(Datum::Text(text));
    }
    if s.starts_with(['[', '{']) {
        return Some(Datum::Other);
    }
    let word = s.split('#').next()?.trim_end();
    match word {
        "" => return None,
        "true" => return Some(Datum::Bool(true)),
        "false" => return Some(Datum::Bool(false)),
        _ => {}
    }
    let digits = word.replace('_', "");
    if let Some(hex) = digits.strip_prefix("0x") {
        return i64::from_str_radix(hex, 16).ok().map(Datum::Int);
    }
    if let Ok(v) = digits.parse() {
        return Some(Datum::Int(v));
    }
    digits.parse().ok().map(Datum::Float)
}

fn indent(out: &mut String, depth: usize) {
    out.extend(std::iter::repeat_n('\t', depth));
}

fn comment(out: &mut String, depth: usize, lines: &[&str]) {
    for line in [&["."], lines].concat() {
        indent(out, depth);
        *out += &format!("#{line}\n");
    }
}

fn depth(section: &str) -> usize {
    section.split('.').count()
}

/// Opens table `to` after `from`, and each one it stands in that isn't open yet.
pub(super) fn open_section(
    out: &mut String,
    from: &str,
    to: &'static str,
    comment_of: impl Fn(&str) -> &'static [&'static str],
) {
    let ends = to.match_indices('.').map(|(i, _)| i).chain([to.len()]);
    for end in ends {
        let table = &to[..end];
        let open = from == table || from.strip_prefix(table).is_some_and(|r| r.starts_with('.'));
        if open {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let above = depth(table) - 1;
        let lines = comment_of(table);
        if !lines.is_empty() {
            comment(out, above, lines);
        }
        indent(out, above);
        *out += &format!("[{table}]\n");
    }
}

fn range(e: &Entry) -> Option<String> {
    let Range { min, max } = e.range;
    let number = |v: f64| match e.value {
        Datum::Int(_) => format!("{v}"),
        _ => format!("{v:?}"),
    };
    let least = min == f64::from(i32::MIN);
    let most = max == f64::from(i32::MAX) || max == f64::from(f32::MAX);
    match (&e.value, least, most) {
        (Datum::Bool(_) | Datum::Text(_), ..) | (_, true, true) => None,
        (_, _, true) => Some(format!("> {}", number(min))),
        _ => Some(format!("{} ~ {}", number(min), number(max))),
    }
}

pub(super) fn write_entry(out: &mut String, e: &Entry, default: &Datum) {
    let depth = depth(e.section);
    if !e.comment.is_empty() {
        comment(out, depth, e.comment);
        let mut line = |text: String| {
            indent(out, depth);
            *out += &format!("#{text}\n");
        };
        line(format!("Default: {default}").replace('"', ""));
        if let Some(range) = range(e) {
            line(format!("Range: {range}"));
        }
        if !e.names.is_empty() {
            line(format!("Allowed Values: {}", e.names.join(", ")));
        }
    }
    indent(out, depth);
    *out += &format!("{} = {}\n", e.name, e.value);
}
