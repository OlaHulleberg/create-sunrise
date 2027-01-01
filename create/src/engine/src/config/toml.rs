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

/// A value of a file with its place in it.
struct Placed {
    /// The table whose own line it stands under.
    under: String,
    /// The table it is of, which its key may say with dots.
    section: String,
    name: String,
    value: Datum,
    /// The value itself, without the comment behind it.
    at: std::ops::Range<usize>,
    /// What is in it, if it is a table in braces.
    inside: Option<Inside>,
}

/// The values in a table in braces, and it and the tables in it, each behind those it stands in.
#[derive(Default)]
struct Inside {
    values: Vec<Placed>,
    tables: Vec<Braces>,
}

struct Braces {
    section: String,
    /// Behind its last value, or its opening brace when it has none.
    end: usize,
    empty: bool,
}

/// How deep tables in braces may stand in each other: a client sends such text too.
const MOST_BRACES: usize = 8;

/// What a line of a file is.
enum Line {
    /// Empty, a comment, or in a table whose own line can't be read.
    Nothing,
    Table(String),
    Value(Placed),
    /// A table's own line that can't be read.
    Lost,
    Unreadable,
}

/// Each line of `text` with where it starts, and where its text ends: for a value over several lines that of its last, and
/// nothing on the others.
fn lines(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, Line)> + '_ {
    let start = if text.starts_with('\u{feff}') { 3 } else { 0 };
    let mut next = start;
    // None in a table whose own line can't be read: what is in it belongs nowhere.
    let mut section = Some(String::new());
    let mut value_to = start;
    text[start..].split_inclusive('\n').map(move |whole| {
        let from = next;
        next += whole.len();
        let line = whole.trim_start();
        let starts = from + whole.len() - line.len();
        let line = line.trim_end();
        let mut span = from..starts + line.len();
        if from < value_to || line.is_empty() || line.starts_with('#') {
            return (span, Line::Nothing);
        }
        if line.starts_with('[') {
            section = header(line);
            return match &section {
                Some(s) => (span, Line::Table(s.clone())),
                None => (span, Line::Lost),
            };
        }
        let Some(table) = &section else {
            return (span, Line::Nothing);
        };
        let read = key(line).and_then(|(mut path, rest)| {
            let rest = rest.strip_prefix('=')?.trim_start();
            let at = starts + line.len() - rest.len();
            let (value, len) = match whole_value(&text[at..]) {
                Some(len) => (Datum::Other, len),
                None => datum(rest)?,
            };
            if !table.is_empty() {
                path.insert(0, table.clone());
            }
            let mut inside = Inside::default();
            let whole = braces(text, at, &path.join("."), table, &mut inside, MOST_BRACES);
            let name = path.pop()?;
            Some(Placed {
                under: table.clone(),
                section: path.join("."),
                name,
                value,
                at: at..at + len,
                inside: (whole == Some(at + len)).then_some(inside),
            })
        });
        if let Some(v) = &read {
            value_to = v.at.end;
            let behind = text[value_to..].lines().next().unwrap_or("");
            span.end = value_to + behind.trim_end().len();
        }
        (span, read.map_or(Line::Unreadable, Line::Value))
    })
}

/// Each value of `text` with its table and name, in order; the number of a line that can't be read, from 1.
pub fn read(text: &str) -> Vec<Result<(String, String, Datum), usize>> {
    let read = lines(text).enumerate().flat_map(|(i, (_, line))| {
        let one = |v: Placed| Ok((v.section, v.name, v.value));
        match line {
            Line::Nothing | Line::Table(_) => Vec::new(),
            Line::Value(Placed {
                inside: Some(inside),
                ..
            }) => inside.values.into_iter().map(one).collect(),
            Line::Value(v) => vec![one(v)],
            Line::Lost | Line::Unreadable => vec![Err(i + 1)],
        }
    });
    read.collect()
}

/// `text` with `e`'s value for the setting, and nothing else changed: in the line that has it (the last one, which is the
/// one that counts), else in a line of its own at the end of its table, else in a table of its own at the end. A table that
/// keys with dots have made can't have a line of its own as well: the setting goes behind them, with dots too. Nor can one
/// in braces: the setting goes into them, without its comment.
pub(super) fn set(text: &str, e: &Entry, default: &Datum) -> String {
    let mut there = None;
    let mut table = None;
    let mut dotted = None;
    let mut braces: Option<Braces> = None;
    let mut open = false;
    let of_it = |table: &str| {
        let inner = table.strip_prefix(e.section);
        inner.is_some_and(|more| more.is_empty() || more.starts_with('.'))
    };
    for (span, line) in lines(text) {
        match line {
            Line::Table(name) => {
                open = name == e.section;
                if open {
                    table = Some(span.end);
                }
            }
            Line::Value(v) => {
                if open {
                    table = Some(span.end);
                }
                let is_it = |v: &Placed| v.section == e.section && v.name == e.name;
                if is_it(&v) {
                    there = Some(v.at);
                }
                let inside = v.inside.unwrap_or_default();
                if let Some(v) = inside.values.into_iter().rfind(is_it) {
                    there = Some(v.at);
                }
                let around = |b: &Braces| {
                    let inner = e.section.strip_prefix(&*b.section);
                    inner.is_some_and(|more| more.is_empty() || more.starts_with('.'))
                };
                if let Some(b) = inside.tables.into_iter().rfind(around) {
                    braces = Some(b);
                }
                if of_it(&v.section) && !of_it(&v.under) {
                    let path = e.section[v.under.len()..].trim_start_matches('.');
                    dotted = Some((span.end, format!("{path}.")));
                }
            }
            Line::Unreadable if open => table = Some(span.end),
            Line::Lost => open = false,
            Line::Nothing | Line::Unreadable => {}
        }
    }
    let mut out = text.to_owned();
    if let Some(at) = there {
        out.replace_range(at, &e.value.to_string());
        return out;
    }
    if let Some(b) = braces {
        let path = e.section[b.section.len()..].trim_start_matches('.');
        let dot = if path.is_empty() { "" } else { "." };
        let new = format!("{path}{dot}{} = {}", e.name, e.value);
        let new = if b.empty {
            format!(" {new} ")
        } else {
            format!(", {new}")
        };
        out.insert_str(b.end, &new);
        return out;
    }
    let mut new = String::new();
    let (at, path) = match (table, dotted) {
        (Some(at), _) => (at, String::new()),
        (None, Some(behind)) => behind,
        (None, None) => (text.len(), String::new()),
    };
    let own_table = table.is_none() && path.is_empty();
    if own_table {
        if !text.is_empty() && !text.ends_with('\n') {
            new.push('\n');
        }
        new += &format!("\n[{}]", e.section);
    }
    new.push('\n');
    write_entry(&mut new, &path, e, default);
    if !own_table {
        new.pop();
    }
    if text.contains("\r\n") {
        new = new.replace('\n', "\r\n");
    }
    out.insert_str(at, &new);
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
            'u' | 'U' | 'b' | 'f' | 'r' => '\u{fffd}',
            _ => return None,
        });
    }
    None
}

/// Reads the table in braces at `at` of `text`, which is table `section`, into `out`: where it ends. None for anything else.
fn braces(
    text: &str,
    at: usize,
    section: &str,
    under: &str,
    out: &mut Inside,
    depth: usize,
) -> Option<usize> {
    let depth = depth.checked_sub(1)?;
    let behind = |rest: &str| text.len() - rest.len();
    let mut end = behind(text[at..].strip_prefix('{')?);
    let mut rest = gap(&text[end..])?;
    let (me, mut empty) = (out.tables.len(), true);
    out.tables.push(Braces {
        section: section.to_owned(),
        end,
        empty,
    });
    while !rest.starts_with('}') {
        let (mut path, value) = key(rest)?;
        let value = value.strip_prefix('=')?.trim_start();
        path.insert(0, section.to_owned());
        let from = behind(value);
        if value.starts_with('{') {
            end = braces(text, from, &path.join("."), under, out, depth)?;
        } else {
            let (value, len) = inner(value)?;
            end = from + len;
            out.values.push(Placed {
                under: under.to_owned(),
                name: path.pop()?,
                section: path.join("."),
                value,
                at: from..end,
                inside: None,
            });
        }
        empty = false;
        rest = gap(&text[end..])?;
        match rest.strip_prefix(',') {
            Some(more) => rest = gap(more)?,
            None if rest.starts_with('}') => {}
            None => return None,
        }
    }
    (out.tables[me].end, out.tables[me].empty) = (end, empty);
    Some(behind(rest) + 1)
}

/// `s` from its next character that is neither space nor comment.
fn gap(mut s: &str) -> Option<&str> {
    loop {
        s = s.trim_start();
        if !s.starts_with('#') {
            return Some(s);
        }
        s = &s[s.find('\n')?..];
    }
}

/// A value in braces but no table, and how long it is.
fn inner(s: &str) -> Option<(Datum, usize)> {
    if let Some(len) = long_value(s) {
        return Some((Datum::Other, len));
    }
    if s.starts_with(['"', '\'']) {
        let (text, rest) = string(s)?;
        return Some((Datum::Text(text), s.len() - rest.len()));
    }
    let word = s.split([',', '}', '#', '\n']).next()?.trim_end();
    (!word.is_empty()).then(|| (plain(word).unwrap_or(Datum::Other), word.len()))
}

/// How long the list, table or text over several lines at the start of `s` is, with nothing but a comment behind it.
/// None for any other value, and for one that doesn't end.
fn whole_value(s: &str) -> Option<usize> {
    let at = long_value(s)?;
    ends(s[at..].lines().next().unwrap_or("")).then_some(at)
}

/// How long the text in three quotes at the start of `s` is: a quote behind a `\\` is in it, unless the quotes are `'''`,
/// and so are one or two right before the last three.
fn long_text(s: &str, quote: &str) -> Option<usize> {
    let mut at = 3;
    while !s[at..].starts_with(quote) {
        let mut chars = s[at..].chars();
        at += match chars.next()? {
            '\\' if quote != "'''" => 1 + chars.next()?.len_utf8(),
            c => c.len_utf8(),
        };
    }
    let more = s[at + 3..].chars().take(2);
    Some(at + 3 + more.take_while(|c| quote.starts_with(*c)).count())
}

/// [`whole_value`], whatever is behind it.
fn long_value(s: &str) -> Option<usize> {
    let mut depth = 0;
    let mut at = 0;
    loop {
        let rest = &s[at..];
        let long = [r#"""""#, "'''"].into_iter().find(|q| rest.starts_with(q));
        at += match (long, rest.chars().next()?) {
            (Some(quote), _) => long_text(rest, quote)?,
            (_, '"' | '\'') if depth > 0 => {
                let line = rest.lines().next()?;
                line.len() - string(line)?.1.len()
            }
            (_, '#') if depth > 0 => rest.find('\n')?,
            (_, '[' | '{') => {
                depth += 1;
                1
            }
            (_, ']' | '}') if depth > 0 => {
                depth -= 1;
                1
            }
            (_, c) if depth > 0 => c.len_utf8(),
            _ => return None,
        };
        if depth == 0 {
            return Some(at);
        }
    }
}

/// A value at the start of `s`, and how long it is.
fn datum(s: &str) -> Option<(Datum, usize)> {
    if s.starts_with(['"', '\'']) {
        let (text, rest) = string(s)?;
        return ends(rest).then(|| (Datum::Text(text), s.len() - rest.len()));
    }
    if s.starts_with(['[', '{']) {
        return Some((Datum::Other, s.len()));
    }
    let word = s.split('#').next()?.trim_end();
    Some((plain(word)?, word.len()))
}

fn plain(word: &str) -> Option<Datum> {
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

/// `e` as a file has it, its name behind the dots of `path`.
pub(super) fn write_entry(out: &mut String, path: &str, e: &Entry, default: &Datum) {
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
    *out += &format!("{path}{} = {}\n", e.name, e.value);
}
