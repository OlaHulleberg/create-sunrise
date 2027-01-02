//! What a scene does, a line for each thing: `create-data ponder` writes it from Create's source,
//! the mod reads it.

use super::select::Selection;
use super::{Point, Pos};
use crate::kinetics::Dir;
use std::fmt::{self, Write as _};
use std::str::FromStr;

/// The name of a section that moves by itself.
pub type Link = u32;

/// `PonderPalette`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    White,
    Black,
    Red,
    Green,
    Blue,
    Slow,
    Medium,
    Fast,
    Input,
    Output,
}

const COLORS: [(&str, Color, u32); 10] = [
    ("white", Color::White, 0xEE_EEEE),
    ("black", Color::Black, 0x22_1111),
    ("red", Color::Red, 0xFF_5D6C),
    ("green", Color::Green, 0x8C_BA51),
    ("blue", Color::Blue, 0x5F_6CAF),
    ("slow", Color::Slow, 0x22_FF22),
    ("medium", Color::Medium, 0x00_84FF),
    ("fast", Color::Fast, 0xFF_55FF),
    ("input", Color::Input, 0x7F_CDE0),
    ("output", Color::Output, 0xDD_C166),
];

impl Color {
    pub fn rgb(self) -> u32 {
        COLORS[self as usize].2
    }
}

/// The mouse button a hint shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Scroll,
}

const BUTTONS: [(&str, Button); 3] = [
    ("left", Button::Left),
    ("right", Button::Right),
    ("scroll", Button::Scroll),
];

/// Where a hint's arrow points (`Pointing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointing {
    Up,
    Left,
    Down,
    Right,
}

const POINTINGS: [(&str, Pointing); 4] = [
    ("up", Pointing::Up),
    ("left", Pointing::Left),
    ("down", Pointing::Down),
    ("right", Pointing::Right),
];

/// Which text a window shows: one of the scene's, or one scenes share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Words {
    Own(u32),
    Shared(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Text {
    pub ticks: u32,
    pub words: Words,
    /// The place in the scene it is about.
    pub at: Option<Point>,
    /// Near that place, not at the screen's side.
    pub near: bool,
    pub color: Color,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub ticks: u32,
    pub at: Point,
    pub pointing: Pointing,
    pub button: Option<Button>,
    /// The shared text of a key held with it.
    pub held: Option<String>,
    pub item: Option<String>,
}

/// A number or a word a block entity keeps.
#[derive(Clone, Debug, PartialEq)]
pub enum Datum {
    Number(f32),
    Word(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Idle(u32),
    /// A mark on the progress bar; a `late` one stands a little after what it is for.
    Keyframe {
        late: bool,
    },
    /// The next scene may start: what follows isn't counted.
    Finish,
    /// Turns the camera around the scene, in degrees.
    Camera(f32),
    /// Fades in blocks that come from a side; into the scene, or as a section of its own.
    Show {
        what: Selection,
        from: Dir,
        link: Option<Link>,
    },
    /// Takes blocks out of the scene as a section of its own.
    Free {
        what: Selection,
        link: Link,
    },
    Hide {
        what: Selection,
        to: Dir,
    },
    HideLink {
        link: Link,
        to: Dir,
    },
    Move {
        link: Link,
        by: Point,
        ticks: u32,
    },
    Turn {
        link: Link,
        by: Point,
        ticks: u32,
    },
    Text(Text),
    Input(Input),
    /// An outline that eases from the box its slot had before.
    Box {
        ticks: u32,
        slot: String,
        bounds: [f64; 6],
        color: Color,
    },
    /// A box that opens from a point to `reach` around it.
    ValueBox {
        ticks: u32,
        at: Point,
        reach: Point,
    },
    Line {
        ticks: u32,
        from: Point,
        to: Point,
        color: Color,
    },
    /// Dust in a block's space.
    Dust {
        at: Pos,
        rgb: u32,
    },
    /// The ring around a turning block, in the colour of its direction or of its speed.
    Ring {
        at: Pos,
        direction: bool,
    },
    /// Puts a block there. `over` only where there is one already.
    Put {
        what: Selection,
        state: String,
        over: bool,
        debris: bool,
    },
    /// Gives the blocks there other properties.
    Change {
        what: Selection,
        properties: Vec<(String, String)>,
        debris: bool,
    },
    /// Turns a yes or no property over.
    Flip {
        what: Selection,
        property: String,
    },
    /// Turns redstone on or off.
    Power {
        what: Selection,
    },
    /// Sets the speed of what turns, or makes it `by` times as fast.
    Speed {
        what: Selection,
        set: bool,
        by: f32,
    },
    Angle {
        at: Pos,
        by: f32,
        ticks: u32,
    },
    Data {
        what: Selection,
        key: String,
        value: Datum,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// What its texts go by.
    pub id: String,
    /// The structure it plays in.
    pub structure: String,
    /// The base plate's corner, and its size.
    pub plate: [i32; 3],
    /// How far the scene is moved up, in blocks.
    pub lift: f32,
    pub steps: Vec<Step>,
}

/// Items with the scenes they show, in order, and the scenes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub items: Vec<(String, Vec<String>)>,
    pub scenes: Vec<Program>,
}

impl Book {
    pub fn scene(&self, id: &str) -> Option<&Program> {
        self.scenes.iter().find(|s| s.id == id)
    }

    /// The scenes of an item.
    pub fn of(&self, item: &str) -> Vec<&Program> {
        let scenes = self.items.iter().find(|(i, _)| i == item);
        let ids = scenes.into_iter().flat_map(|(_, ids)| ids);
        ids.filter_map(|id| self.scene(id)).collect()
    }
}

struct List<'a, T>(&'a [T]);

impl<T: fmt::Display> fmt::Display for List<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, v) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_char(',')?;
            }
            write!(f, "{v}")?;
        }
        Ok(())
    }
}

fn name_of<'a, T: PartialEq>(all: &[(&'a str, T)], v: &T) -> &'a str {
    all.iter().find(|(_, t)| t == v).map_or("", |(n, _)| n)
}

fn dir_name(d: Dir) -> &'static str {
    ["down", "up", "north", "south", "west", "east"][d as usize]
}

fn dir(s: &str) -> Option<Dir> {
    Dir::ALL.into_iter().find(|d| dir_name(*d) == s)
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let color = |c: Color| COLORS[c as usize].0;
        let debris = |on: bool| if on { " debris" } else { "" };
        match self {
            Step::Idle(t) => write!(f, "idle {t}"),
            Step::Keyframe { late } => write!(f, "keyframe{}", if *late { " late" } else { "" }),
            Step::Finish => f.write_str("finish"),
            Step::Camera(by) => write!(f, "camera {by}"),
            Step::Show { what, from, link } => {
                write!(f, "show {what} {}", dir_name(*from))?;
                match link {
                    Some(link) => write!(f, " {link}"),
                    None => Ok(()),
                }
            }
            Step::Free { what, link } => write!(f, "free {what} {link}"),
            Step::Hide { what, to } => write!(f, "hide {what} {}", dir_name(*to)),
            Step::HideLink { link, to } => write!(f, "hide-link {link} {}", dir_name(*to)),
            Step::Move { link, by, ticks } => write!(f, "move {link} {} {ticks}", List(by)),
            Step::Turn { link, by, ticks } => write!(f, "turn {link} {} {ticks}", List(by)),
            Step::Text(t) => {
                match &t.words {
                    Words::Own(n) => write!(f, "text {} {n}", t.ticks)?,
                    Words::Shared(key) => write!(f, "text {} {key}", t.ticks)?,
                }
                if let Some(at) = &t.at {
                    write!(f, " at={}", List(at))?;
                }
                if t.near {
                    f.write_str(" near")?;
                }
                match t.color {
                    Color::White => Ok(()),
                    c => write!(f, " color={}", color(c)),
                }
            }
            Step::Input(i) => {
                let pointing = name_of(&POINTINGS, &i.pointing);
                write!(f, "input {} {} {pointing}", i.ticks, List(&i.at))?;
                if let Some(b) = &i.button {
                    write!(f, " button={}", name_of(&BUTTONS, b))?;
                }
                if let Some(held) = &i.held {
                    write!(f, " held={held}")?;
                }
                match &i.item {
                    Some(item) => write!(f, " item={item}"),
                    None => Ok(()),
                }
            }
            Step::Box {
                ticks,
                slot,
                bounds,
                color: c,
            } => write!(f, "box {ticks} {slot} {} {}", List(bounds), color(*c)),
            Step::ValueBox { ticks, at, reach } => {
                write!(f, "value-box {ticks} {} {}", List(at), List(reach))
            }
            Step::Line {
                ticks,
                from,
                to,
                color: c,
            } => write!(f, "line {ticks} {} {} {}", List(from), List(to), color(*c)),
            Step::Dust { at, rgb } => write!(f, "dust {} {rgb:06x}", List(at)),
            Step::Ring { at, direction } => {
                let by = if *direction { "direction" } else { "speed" };
                write!(f, "ring {} {by}", List(at))
            }
            Step::Put {
                what,
                state,
                over,
                debris: d,
            } => {
                let over = if *over { " over" } else { "" };
                write!(f, "put {what} {state}{over}{}", debris(*d))
            }
            Step::Change {
                what,
                properties,
                debris: d,
            } => {
                let all: Vec<String> = properties.iter().map(|(k, v)| format!("{k}={v}")).collect();
                write!(f, "change {what} {}{}", all.join(","), debris(*d))
            }
            Step::Flip { what, property } => write!(f, "flip {what} {property}"),
            Step::Power { what } => write!(f, "power {what}"),
            Step::Speed { what, set, by } => {
                write!(f, "speed {what} {}{by}", if *set { "=" } else { "*" })
            }
            Step::Angle { at, by, ticks } => write!(f, "angle {} {by} {ticks}", List(at)),
            Step::Data { what, key, value } => match value {
                Datum::Number(n) => write!(f, "data {what} {key} {n}"),
                Datum::Word(w) => write!(f, "data {what} {key} \"{w}"),
            },
        }
    }
}

/// The words of a line, taken from its front.
struct Line<'a>(std::iter::Peekable<std::str::SplitWhitespace<'a>>);

impl<'a> Line<'a> {
    fn word(&mut self) -> Option<&'a str> {
        self.0.next()
    }

    fn read<T: FromStr>(&mut self) -> Option<T> {
        self.word()?.parse().ok()
    }

    fn numbers<T: FromStr, const N: usize>(&mut self) -> Option<[T; N]> {
        numbers(self.word()?)
    }

    fn dir(&mut self) -> Option<Dir> {
        dir(self.word()?)
    }

    fn color(&mut self) -> Option<Color> {
        color(self.word()?)
    }

    /// Whether the next word is `flag`, which it then takes.
    fn flag(&mut self, flag: &str) -> bool {
        self.0.next_if_eq(&flag).is_some()
    }

    fn option(&mut self, key: &str) -> Option<&'a str> {
        let value = |w: &'a str| w.strip_prefix(key)?.strip_prefix('=');
        value(self.0.next_if(|w| value(w).is_some())?)
    }
}

fn numbers<T: FromStr, const N: usize>(s: &str) -> Option<[T; N]> {
    let all: Vec<T> = s
        .split(',')
        .map(|v| v.parse().ok())
        .collect::<Option<_>>()?;
    all.try_into().ok()
}

fn color(s: &str) -> Option<Color> {
    COLORS.iter().find(|c| c.0 == s).map(|c| c.1)
}

fn named<T: Copy>(all: &[(&str, T)], s: &str) -> Option<T> {
    all.iter().find(|(n, _)| *n == s).map(|(_, t)| *t)
}

/// An optional word, None when it is there and can't be read.
fn maybe<T>(word: Option<&str>, read: impl Fn(&str) -> Option<T>) -> Option<Option<T>> {
    match word {
        Some(w) => read(w).map(Some),
        None => Some(None),
    }
}

fn step(l: &mut Line<'_>) -> Option<Step> {
    Some(match l.word()? {
        "idle" => Step::Idle(l.read()?),
        "keyframe" => Step::Keyframe {
            late: l.flag("late"),
        },
        "finish" => Step::Finish,
        "camera" => Step::Camera(l.read()?),
        "show" => Step::Show {
            what: l.read()?,
            from: l.dir()?,
            link: maybe(l.word(), |w| w.parse().ok())?,
        },
        "free" => Step::Free {
            what: l.read()?,
            link: l.read()?,
        },
        "hide" => Step::Hide {
            what: l.read()?,
            to: l.dir()?,
        },
        "hide-link" => Step::HideLink {
            link: l.read()?,
            to: l.dir()?,
        },
        "move" => Step::Move {
            link: l.read()?,
            by: l.numbers()?,
            ticks: l.read()?,
        },
        "turn" => Step::Turn {
            link: l.read()?,
            by: l.numbers()?,
            ticks: l.read()?,
        },
        "text" => Step::Text(Text {
            ticks: l.read()?,
            words: l.word().map(|w| match w.parse() {
                Ok(n) => Words::Own(n),
                Err(_) => Words::Shared(w.to_owned()),
            })?,
            at: maybe(l.option("at"), numbers)?,
            near: l.flag("near"),
            color: maybe(l.option("color"), color)?.unwrap_or_default(),
        }),
        "input" => Step::Input(Input {
            ticks: l.read()?,
            at: l.numbers()?,
            pointing: named(&POINTINGS, l.word()?)?,
            button: maybe(l.option("button"), |w| named(&BUTTONS, w))?,
            held: l.option("held").map(str::to_owned),
            item: l.option("item").map(str::to_owned),
        }),
        "box" => Step::Box {
            ticks: l.read()?,
            slot: l.read()?,
            bounds: l.numbers()?,
            color: l.color()?,
        },
        "value-box" => Step::ValueBox {
            ticks: l.read()?,
            at: l.numbers()?,
            reach: l.numbers()?,
        },
        "line" => Step::Line {
            ticks: l.read()?,
            from: l.numbers()?,
            to: l.numbers()?,
            color: l.color()?,
        },
        "dust" => Step::Dust {
            at: l.numbers()?,
            rgb: u32::from_str_radix(l.word()?, 16).ok()?,
        },
        "ring" => Step::Ring {
            at: l.numbers()?,
            direction: match l.word()? {
                "direction" => true,
                "speed" => false,
                _ => return None,
            },
        },
        "put" => Step::Put {
            what: l.read()?,
            state: l.read()?,
            over: l.flag("over"),
            debris: l.flag("debris"),
        },
        "change" => Step::Change {
            what: l.read()?,
            properties: l
                .word()?
                .split(',')
                .map(|p| p.split_once('=').map(|(k, v)| (k.into(), v.into())))
                .collect::<Option<_>>()?,
            debris: l.flag("debris"),
        },
        "flip" => Step::Flip {
            what: l.read()?,
            property: l.read()?,
        },
        "power" => Step::Power { what: l.read()? },
        "speed" => {
            let what = l.read()?;
            let by = l.word()?;
            let set = by.starts_with('=');
            let by = by.strip_prefix(['=', '*'])?.parse().ok()?;
            Step::Speed { what, set, by }
        }
        "angle" => Step::Angle {
            at: l.numbers()?,
            by: l.read()?,
            ticks: l.read()?,
        },
        "data" => Step::Data {
            what: l.read()?,
            key: l.read()?,
            value: match l.word()? {
                w if w.starts_with('"') => Datum::Word(w[1..].to_owned()),
                w => Datum::Number(w.parse().ok()?),
            },
        },
        _ => return None,
    })
}

impl fmt::Display for Program {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "scene {} {}", self.id, self.structure)?;
        writeln!(f, "plate {}", List(&self.plate))?;
        if self.lift != 0.0 {
            writeln!(f, "lift {}", self.lift)?;
        }
        self.steps.iter().try_for_each(|s| writeln!(f, "{s}"))
    }
}

impl fmt::Display for Book {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (item, scenes) in &self.items {
            writeln!(f, "item {item} {}", scenes.join(" "))?;
        }
        self.scenes.iter().try_for_each(|s| s.fmt(f))
    }
}

/// Whether a line was read, all of it.
fn read(text: &str, book: &mut Book) -> Option<()> {
    let mut line = Line(text.split_whitespace().peekable());
    if line.flag("item") {
        let item = line.read()?;
        book.items.push((item, line.0.map(str::to_owned).collect()));
        return Some(());
    }
    if line.flag("scene") {
        book.scenes.push(Program {
            id: line.read()?,
            structure: line.read()?,
            ..Program::default()
        });
    } else {
        let scene = book.scenes.last_mut()?;
        if line.flag("plate") {
            scene.plate = line.numbers()?;
        } else if line.flag("lift") {
            scene.lift = line.read()?;
        } else {
            scene.steps.push(step(&mut line)?);
        }
    }
    line.word().is_none().then_some(())
}

impl FromStr for Book {
    /// The line that can't be read.
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let mut book = Book::default();
        for line in s.lines() {
            read(line, &mut book).ok_or(line)?;
        }
        Ok(book)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A scene of these steps.
    pub fn program(steps: &str) -> Program {
        let book: Book = format!("scene a b\n{steps}").parse().unwrap();
        book.scenes.into_iter().next().unwrap()
    }

    const ALL: &str = "item a:b some_id
scene some_id some/where
plate 1,0,5
lift -0.5
idle 20
keyframe
keyframe late
finish
camera 70
show *,0,*..*,0,* up
show 1,1,1 down 3
free 1,1,1..2,2,2 4
hide 2,2,2..4,2,4~3,2,3 north
hide-link 3 up
move 3 0,0.001953125,-2 10
turn 3 0,0,-25 5
text 60 1
text 60 2 at=1.5,2,2.5 near color=red
text 60 rpm8 at=1.5,2,2.5
input 40 1,2,3 down button=right held=sneak_and item=a:b
input 40 1,2,3 left
box 20 #1 0,0,0,1,1,1.5 green
value-box 80 3.5,1.5,2.25 0.1,0.1,0
line 40 0,0,0 1,2,3 red
dust 1,2,3 ff0000
ring 1,2,3 direction
ring 1,2,3 speed
put 1,1,1 a:b[c=d] debris
put 1,1,1 a:b over
change 1,1,1 axis=x,part=middle debris
flip 1,1,1 top
power 1,1,1
speed 1,1,1 =-32
speed 1,1,1 *-0.5
angle 1,1,1 45 15
data 1,1,1 Value 0.9
data 1,1,1 Dye \"blue
";

    #[test]
    fn every_kind_of_line_is_read_as_it_was_written() {
        let book: Book = ALL.parse().unwrap();
        assert_eq!(book.to_string(), ALL);
        assert!(book.of("a:c").is_empty());
        let [program] = book.of("a:b")[..] else {
            panic!("{:?}", book.items)
        };
        assert_eq!((program.plate, program.lift), ([1, 0, 5], -0.5));
        assert_eq!(program.steps.len(), ALL.lines().count() - 4);
    }

    #[test]
    fn a_line_that_cant_be_read_is_named() {
        for bad in [
            "dance 3",
            "idle",
            "idle 3 4",
            "text 60 1 color=pink",
            "input 40 1,2,3 down item",
            "ring 1,2,3 both",
            "speed 1,1,1 32",
            "",
        ] {
            let text = format!("scene a b\nidle 1\n{bad}\n");
            assert_eq!(text.parse::<Book>(), Err(bad.to_owned()));
        }
    }

    #[test]
    fn a_colour_is_the_palettes() {
        for (i, (name, c, rgb)) in COLORS.into_iter().enumerate() {
            assert_eq!((c as usize, c.rgb(), color(name)), (i, rgb, Some(c)));
        }
    }
}
