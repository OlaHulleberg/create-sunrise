//! A display board's data as Create's own `FlapDisplayBlockEntity` saves it: worlds, structures
//! and commands made with Create bring it.

use crate::platform::{Compound, Host, Tag};
use create_engine::display::{Board, Cycle, Layout, Section};
use create_engine::dye::DyeColor;
use std::sync::LazyLock;

const CONTROLLER: &str = "Controller";
const X_SIZE: &str = "XSize";
const Y_SIZE: &str = "YSize";
/// Two lines a block of a board 32 high.
const LINES: usize = 64;

struct LineKeys {
    display: &'static str,
    dye: &'static str,
    glowing: &'static str,
    custom: &'static str,
}

static LINE_KEYS: LazyLock<Vec<LineKeys>> = LazyLock::new(|| {
    let key = |name: &str, line: usize| -> &'static str { format!("{name}{line}").leak() };
    (0..LINES)
        .map(|i| LineKeys {
            display: key("Display", i),
            dye: key("Dye", i),
            glowing: key("GlowingLine", i),
            custom: key("CustomLine", i),
        })
        .collect()
});

/// The port's own key and every one of Create's.
pub(super) fn keys() -> &'static [&'static str] {
    static KEYS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
        let lines = LINE_KEYS
            .iter()
            .flat_map(|k| [k.display, k.dye, k.glowing, k.custom]);
        [super::BOARD, CONTROLLER, X_SIZE, Y_SIZE]
            .into_iter()
            .chain(lines)
            .collect()
    });
    &KEYS
}

/// `FlapDisplayBlockEntity.read` of a controlling board; the others hold nothing.
pub(super) fn read(host: &dyn Host, tag: &Compound) -> Option<Board> {
    let size = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Int(v)) => (*v).clamp(1, 32),
        _ => 1,
    };
    if !matches!(tag.get(&CONTROLLER.into()), Some(Tag::Byte(v)) if *v != 0) {
        return None;
    }
    let mut board = Board::default();
    board.set_status(true, size(X_SIZE), size(Y_SIZE));
    let count = (board.y_size * 2) as usize;
    for (i, keys) in LINE_KEYS.iter().enumerate().take(count) {
        board.manual[i] = tag.contains_key(&keys.custom.into());
        if let Some(Tag::String(name)) = tag.get(&keys.dye.into()) {
            let name = name.to_string_lossy().to_ascii_lowercase();
            if let Some(dye) = DyeColor::ALL.into_iter().find(|d| d.name() == name) {
                board.set_colour(i, dye);
            }
        }
        if tag.contains_key(&keys.glowing.into()) {
            board.set_glowing(i);
        }
        if let Some(Tag::Compound(line)) = tag.get(&keys.display.into()) {
            board.lines()[i] = layout(host, line);
        }
    }
    Some(board)
}

/// `FlapDisplayLayout.read`.
fn layout(host: &dyn Host, line: &Compound) -> Layout {
    let sections = match line.get(&"Sections".into()) {
        Some(Tag::List(l)) => l
            .iter()
            .filter_map(|s| match s {
                Tag::Compound(s) => Some(section(host, s)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    Layout {
        key: string(line, "Key").unwrap_or_default(),
        sections,
    }
}

/// `FlapDisplaySection.load`.
fn section(host: &dyn Host, saved: &Compound) -> Section {
    let has = |k: &str| saved.contains_key(&k.into());
    let width = match saved.get(&"Width".into()) {
        Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
        _ => 0.0,
    };
    let cycle = string(saved, "Cycle").and_then(|k| Cycle::from_key(&k));
    let mut section = Section::new(
        width,
        cycle.unwrap_or(Cycle::Alphabet),
        has("SingleFlap"),
        has("Gap"),
    );
    section.right_aligned = has("RightAligned");
    section.wide = has("Wide");
    section.text = string(saved, "Text").and_then(|json| {
        let text = host.text_from_json(&json).ok().flatten()?;
        Some(super::names_in(host, &text))
    });
    section
}

fn string(c: &Compound, k: &str) -> Option<String> {
    match c.get(&k.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    }
}
