//! Playing a scene tick by tick (`PonderScene` and its instructions).

use super::outline::Outliner;
use super::program::{Color, Datum, Link, Program, Step};
use super::select::{Bounds, Selection};
use super::{Chase, Lerp, Point, Pos};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const SECTION_FADE: u32 = 15;
const WINDOW_FADE: u32 = 5;
const DUST_TICKS: u32 = 2;
const HIDE_ALL: u32 = 10;
const LATE: u32 = 6;
const CAMERA: Chase = Chase {
    value: Lerp {
        last: 145.0,
        now: 145.0,
    },
    target: 145.0,
    speed: 0.1,
};

/// What the scene needs of the blocks in it, and what happens to them.
pub trait Blocks {
    /// The kind of block entity a block has: it lives on while the block's kind stays the same.
    fn entity(&self, state: &str) -> Option<String>;
    /// The scene starts over.
    fn clear(&mut self) {}
    /// A tick of the scene begins.
    fn start(&mut self) {}
    /// A tick of a block entity in a section that is there.
    fn tick(&mut self, _at: Pos, _cell: &Cell) {}
    /// A tick of dust around a block.
    fn dust(&mut self, _at: Pos, _rgb: u32) {}
    fn ring(&mut self, _at: Pos, _direction: bool, _cell: &Cell) {}
    fn debris(&mut self, _at: Pos, _state: &str) {}
}

/// A block entity, as far as a scene changes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entity {
    pub kind: String,
    /// It is the structure's, with what the structure says of it.
    pub kept: bool,
    pub speed: f32,
    pub angle: Lerp<f32>,
    pub data: BTreeMap<String, Datum>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub state: String,
    pub entity: Option<Entity>,
}

/// Blocks that fade and move as one (`WorldSectionElementImpl`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    pub visible: bool,
    pub fade: Lerp<f32>,
    /// Where it stands when it isn't there yet.
    from: Point,
    pub cells: BTreeSet<Pos>,
    pub offset: Lerp<Point>,
    /// Degrees about x, then y, then z, around `center`.
    pub turn: Lerp<Point>,
    pub center: Point,
}

impl Section {
    fn of(cells: BTreeSet<Pos>, center: Point) -> Self {
        Section {
            cells,
            center,
            ..Section::default()
        }
    }

    pub fn shown(&self) -> bool {
        self.visible && !self.cells.is_empty()
    }

    /// How far it is moved, its fading counted.
    pub fn moved(&self, partial: f32) -> Point {
        let left = f64::from(self.fade.at(partial) - 1.0);
        super::add(self.offset.at(partial), self.from.map(|v| v * left))
    }
}

/// A text or a hint that shows: the step it comes from and how much of it is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub step: usize,
    pub fade: Lerp<f32>,
}

/// A step that isn't over.
#[derive(Clone, Debug)]
struct Running {
    step: usize,
    total: u32,
    left: u32,
    /// The section it moves, as an index.
    section: Option<usize>,
    target: Point,
}

impl Running {
    fn first(&self) -> bool {
        self.left == self.total
    }
}

/// How long a step takes, and whether what follows waits for it.
fn length(step: &Step) -> (u32, bool) {
    match step {
        Step::Idle(t) => (*t, true),
        Step::Show { .. } | Step::Hide { .. } | Step::HideLink { .. } => (SECTION_FADE, false),
        Step::Move { ticks, .. }
        | Step::Turn { ticks, .. }
        | Step::Box { ticks, .. }
        | Step::ValueBox { ticks, .. }
        | Step::Line { ticks, .. }
        | Step::Angle { ticks, .. } => (*ticks, false),
        Step::Text(t) => (t.ticks + 2 * WINDOW_FADE, false),
        Step::Input(i) => (i.ticks + 2 * WINDOW_FADE, false),
        Step::Dust { .. } => (DUST_TICKS, false),
        _ => (0, false),
    }
}

/// The blocks a scene starts with.
pub type World = BTreeMap<Pos, Cell>;

#[derive(Clone, Debug)]
pub struct Stage {
    program: Rc<Program>,
    start: World,
    bounds: Bounds,
    pub world: World,
    /// The first is the scene itself, which others join.
    pub sections: Vec<Section>,
    links: BTreeMap<Link, usize>,
    pub windows: Vec<Window>,
    pub outlines: Outliner,
    /// How far the scene is turned, in degrees.
    pub camera: Chase,
    running: Vec<Running>,
    /// Ticks left until everything is hidden.
    hiding: Option<u32>,
    pub finished: bool,
    pub time: u32,
    pub total: u32,
    pub keyframes: Vec<u32>,
    /// Another number each time a block changes or goes to another section.
    pub revision: u32,
}

impl Stage {
    pub fn new(program: Program, start: World, bounds: Bounds) -> Stage {
        let mut stage = Stage {
            program: Rc::new(program),
            start,
            bounds,
            world: World::new(),
            sections: Vec::new(),
            links: BTreeMap::new(),
            windows: Vec::new(),
            outlines: Outliner::default(),
            camera: CAMERA,
            running: Vec::new(),
            hiding: None,
            finished: false,
            time: 0,
            total: 0,
            keyframes: Vec::new(),
            revision: 0,
        };
        stage.begin();
        stage
    }

    pub fn program(&self) -> &Program {
        &self.program
    }

    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    /// Starts the scene over.
    pub fn begin(&mut self) {
        self.world = self.start.clone();
        self.revision += 1;
        self.sections = vec![Section {
            visible: true,
            fade: Lerp::still(1.0),
            ..Section::default()
        }];
        self.links.clear();
        self.windows.clear();
        self.camera = CAMERA;
        self.hiding = None;
        self.finished = false;
        self.time = 0;
        self.total = 0;
        self.keyframes.clear();
        self.running.clear();
        let mut counting = true;
        for (step, s) in self.program.steps.iter().enumerate() {
            let (total, waits) = length(s);
            match s {
                Step::Finish => counting = false,
                Step::Keyframe { late } if counting => {
                    self.keyframes
                        .push(self.total + if *late { LATE } else { 0 });
                }
                _ if waits && counting => self.total += total,
                _ => {}
            }
            self.running.push(Running {
                step,
                total,
                left: total,
                section: None,
                target: [0.0; 3],
            });
        }
    }

    /// Hides all there is, for another scene to come.
    pub fn fade_out(&mut self) {
        self.time = 0;
        self.running.clear();
        self.hiding = Some(HIDE_ALL);
    }

    pub fn progress(&self) -> f32 {
        if self.total == 0 {
            return 0.0;
        }
        self.time as f32 / self.total as f32
    }

    /// Whether playing on leads to `time`.
    pub fn before(&self, time: u32) -> bool {
        self.time < time && !self.finished
    }

    pub fn tick(&mut self, blocks: &mut impl Blocks) {
        self.outlines.tick();
        blocks.start();
        self.camera.tick();
        for s in &mut self.sections {
            s.offset.last = s.offset.now;
            s.turn.last = s.turn.now;
            if !s.shown() {
                continue;
            }
            for at in &s.cells {
                let Some(cell) = self.world.get_mut(at) else {
                    continue;
                };
                if let Some(e) = &mut cell.entity {
                    e.angle.last = e.angle.now;
                    blocks.tick(*at, cell);
                }
            }
        }
        self.time += u32::from(self.time < self.total);
        self.hide_all();
        let program = Rc::clone(&self.program);
        let mut i = 0;
        while i < self.running.len() {
            let mut run = self.running[i].clone();
            let step = &program.steps[run.step];
            self.play(step, &mut run, blocks);
            let over = run.left == 0;
            if over {
                self.running.remove(i);
            } else {
                self.running[i] = run;
                i += 1;
            }
            if length(step).1 {
                break;
            }
        }
        self.finished |= self.running.is_empty() && self.hiding.is_none();
    }

    /// `HideAllInstruction`.
    fn hide_all(&mut self) {
        let Some(left) = self.hiding else {
            return;
        };
        let fades = self.sections.iter_mut().map(|s| &mut s.fade);
        let all = fades.chain(self.windows.iter_mut().map(|w| &mut w.fade));
        let now = (left - 1) as f32 / HIDE_ALL as f32;
        for fade in all {
            if left == HIDE_ALL {
                fade.set(1.0);
            }
            fade.set(now * now);
            if left == 1 {
                fade.set(0.0);
            }
        }
        if left == HIDE_ALL {
            self.sections.iter_mut().for_each(|s| s.from = [0.0; 3]);
        }
        self.hiding = Some(left - 1).filter(|l| *l > 0);
    }

    fn cells(&self, what: &Selection) -> BTreeSet<Pos> {
        let mut cells = what.cells(&self.bounds);
        cells.retain(|p| self.bounds.has(*p));
        cells
    }

    fn add_section(&mut self, what: &Selection) -> usize {
        let section = Section::of(self.cells(what), what.center(&self.bounds));
        self.sections.push(section);
        self.revision += 1;
        self.sections.len() - 1
    }

    /// Takes blocks out of the scene itself, into a section.
    fn take(&mut self, what: &Selection) -> usize {
        let section = self.add_section(what);
        let (base, rest) = self.sections.split_at_mut(1);
        let taken = &rest[section - 1].cells;
        base[0].cells.retain(|p| !taken.contains(p));
        section
    }

    fn play(&mut self, step: &Step, run: &mut Running, blocks: &mut impl Blocks) {
        let first = run.first();
        run.left = run.left.saturating_sub(1);
        let part = if run.total == 0 {
            1.0
        } else {
            run.left as f32 / run.total as f32
        };
        match step {
            Step::Idle(_) | Step::Keyframe { .. } => {}
            Step::Finish => self.finished = true,
            Step::Camera(by) => self.camera.target += by,
            Step::Show { what, from, link } => {
                if first {
                    let section = self.add_section(what);
                    let s = &mut self.sections[section];
                    s.visible = true;
                    s.from = from.offset().map(|v| f64::from(v) * 0.5);
                    run.section = Some(section);
                    if let Some(link) = link {
                        self.links.insert(*link, section);
                    }
                }
                let section = run.section.unwrap_or_default();
                let s = &mut self.sections[section];
                s.fade.set(1.0 - part * part);
                if run.left == 0 {
                    s.fade.set(1.0);
                    if link.is_none() {
                        s.visible = false;
                        let cells = s.cells.clone();
                        self.sections[0].cells.extend(cells);
                        self.revision += 1;
                    }
                }
            }
            Step::Free { what, link } => {
                let section = self.take(what);
                self.links.insert(*link, section);
                self.sections[section].visible = true;
                self.sections[section].fade = Lerp::still(1.0);
            }
            Step::Hide { to, .. } | Step::HideLink { to, .. } => {
                if first {
                    run.section = match step {
                        Step::Hide { what, .. } => Some(self.take(what)),
                        Step::HideLink { link, .. } => self.links.get(link).copied(),
                        _ => None,
                    };
                }
                let Some(section) = run.section else {
                    return;
                };
                let s = &mut self.sections[section];
                if first {
                    s.visible = true;
                    s.fade.set(1.0);
                    s.from = to.offset().map(|v| f64::from(-v) * 0.5);
                }
                s.fade.set(1.0 - (1.0 - part) * (1.0 - part));
                if run.left == 0 {
                    s.visible = false;
                    s.fade.set(0.0);
                }
            }
            Step::Move { link, by, .. } | Step::Turn { link, by, .. } => {
                if first {
                    run.section = self.links.get(link).copied();
                }
                let Some(section) = run.section else {
                    return;
                };
                let s = &mut self.sections[section];
                let value = match step {
                    Step::Move { .. } => &mut s.offset,
                    _ => &mut s.turn,
                };
                if first {
                    run.target = super::add(value.now, *by);
                }
                if run.left == 0 {
                    value.now = run.target;
                } else {
                    value.now = super::add(value.now, by.map(|v| v / f64::from(run.total)));
                }
                if run.total == 0 {
                    value.last = value.now;
                }
            }
            Step::Text(_) | Step::Input(_) => {
                if first {
                    self.windows.push(Window {
                        step: run.step,
                        fade: Lerp::default(),
                    });
                }
                let gone = run.total - run.left;
                let near_end = gone.min(run.left).min(WINDOW_FADE) as f32 / WINDOW_FADE as f32;
                if run.left == 0 {
                    self.windows.retain(|w| w.step != run.step);
                } else if let Some(w) = self.windows.iter_mut().find(|w| w.step == run.step) {
                    w.fade.set(near_end * near_end);
                }
            }
            Step::Box {
                slot,
                bounds,
                color,
                ..
            } => self.outlines.chase(slot, *bounds, 1.0 / 16.0, color.rgb()),
            Step::ValueBox { at, reach, .. } => {
                let reach = if first { [0.0; 3] } else { *reach };
                let bounds = std::array::from_fn(|i| match i {
                    0..3 => at[i] - reach[i],
                    _ => at[i - 3] + reach[i - 3],
                });
                let rgb = Color::White.rgb();
                self.outlines.chase(&slot_at(*at), bounds, 1.0 / 15.0, rgb);
            }
            Step::Line {
                from, to, color, ..
            } => {
                let slot = slot_at(*from);
                let rgb = color.rgb();
                self.outlines.line(&slot, *from, *to, 1.0 / 16.0, rgb);
            }
            Step::Dust { at, rgb } => blocks.dust(*at, *rgb),
            Step::Ring { at, direction } => {
                if let Some(cell) = self.world.get(at).filter(|c| c.entity.is_some()) {
                    blocks.ring(*at, *direction, cell);
                }
            }
            Step::Put {
                what,
                state,
                over,
                debris,
            } => {
                for at in self.cells(what) {
                    if !over || self.world.contains_key(&at) {
                        self.put(at, state.clone(), *debris, blocks);
                    }
                }
            }
            Step::Change {
                what,
                properties,
                debris,
            } => self.change(what, *debris, blocks, |state| {
                properties
                    .iter()
                    .fold(state.to_owned(), |s, (k, v)| with(&s, k, v))
            }),
            Step::Flip { what, property } => {
                self.change(what, false, blocks, |state| flipped(state, property));
            }
            Step::Power { what } => self.change(what, false, blocks, |state| {
                let on = match property(state, "power") {
                    Some("0") => with(state, "power", "15"),
                    Some(_) => with(state, "power", "0"),
                    None => state.to_owned(),
                };
                flipped(&flipped(&on, "powered"), "lit")
            }),
            Step::Speed { what, set, by } => self.entities(what, |e| {
                e.speed = if *set { *by } else { e.speed * by };
            }),
            Step::Data { what, key, value } => self.entities(what, |e| {
                e.data.insert(key.clone(), value.clone());
            }),
            Step::Angle { at, by, .. } => {
                let Some(e) = self.world.get_mut(at).and_then(|c| c.entity.as_mut()) else {
                    return;
                };
                let now = e.angle.at(0.5);
                if first {
                    run.target[0] = f64::from(now + by);
                }
                e.angle.now = match run.left {
                    0 => run.target[0] as f32,
                    _ => now + by / run.total as f32,
                };
            }
        }
    }

    fn entities(&mut self, what: &Selection, change: impl Fn(&mut Entity)) {
        for at in self.cells(what) {
            if let Some(e) = self.world.get_mut(&at).and_then(|c| c.entity.as_mut()) {
                change(e);
            }
        }
    }

    fn change(
        &mut self,
        what: &Selection,
        debris: bool,
        blocks: &mut impl Blocks,
        to: impl Fn(&str) -> String,
    ) {
        for at in self.cells(what) {
            if let Some(state) = self.world.get(&at).map(|c| to(&c.state)) {
                self.put(at, state, debris, blocks);
            }
        }
    }

    fn put(&mut self, at: Pos, state: String, debris: bool, blocks: &mut impl Blocks) {
        let before = self.world.remove(&at);
        self.revision += 1;
        if debris && let Some(before) = &before {
            blocks.debris(at, &before.state);
        }
        if state == "minecraft:air" {
            return;
        }
        let kind = blocks.entity(&state);
        let kept = before
            .and_then(|c| c.entity)
            .filter(|e| Some(&e.kind) == kind.as_ref());
        let entity = kept.or_else(|| {
            kind.map(|kind| Entity {
                kind,
                ..Entity::default()
            })
        });
        self.world.insert(at, Cell { state, entity });
    }
}

/// Catnip names an outline by the point it stands at.
fn slot_at(at: Point) -> String {
    format!("{},{},{}", at[0], at[1], at[2])
}

/// The value of a property in a state's text.
pub fn property<'a>(state: &'a str, name: &str) -> Option<&'a str> {
    let all = state.split_once('[')?.1.strip_suffix(']')?;
    let of = |p: &'a str| p.split_once('=').filter(|(k, _)| *k == name);
    all.split(',').find_map(of).map(|(_, v)| v)
}

/// A state's text with one property changed.
pub fn with(state: &str, name: &str, value: &str) -> String {
    let (block, rest) = state.split_once('[').unwrap_or((state, ""));
    let mut all: BTreeMap<&str, &str> = rest
        .trim_end_matches(']')
        .split(',')
        .filter_map(|p| p.split_once('='))
        .collect();
    all.insert(name, value);
    let all: Vec<String> = all.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{block}[{}]", all.join(","))
}

fn flipped(state: &str, name: &str) -> String {
    match property(state, name) {
        Some("true") => with(state, name, "false"),
        Some("false") => with(state, name, "true"),
        _ => state.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::program::tests::program;
    use super::*;

    /// Names of blocks are their kinds; a stone has no block entity.
    #[derive(Default)]
    struct Log(Vec<String>, u32);

    impl Blocks for Log {
        fn entity(&self, state: &str) -> Option<String> {
            let kind = state.split('[').next().unwrap_or_default();
            (kind != "stone").then(|| kind.to_owned())
        }
        fn tick(&mut self, _: Pos, _: &Cell) {
            self.1 += 1;
        }
        fn dust(&mut self, at: Pos, rgb: u32) {
            self.0.push(format!("dust {at:?} {rgb:x}"));
        }
        fn ring(&mut self, at: Pos, direction: bool, cell: &Cell) {
            let speed = cell.entity.as_ref().unwrap().speed;
            self.0.push(format!("ring {at:?} {direction} {speed}"));
        }
        fn debris(&mut self, at: Pos, state: &str) {
            self.0.push(format!("debris {at:?} {state}"));
        }
    }

    /// Nine blocks in a row along x, all shafts but the first.
    fn stage(steps: &str) -> Stage {
        let blocks = Log::default();
        let world: World = (0..9)
            .map(|x| {
                let state = if x == 0 {
                    "stone"
                } else {
                    "shaft[axis=x,powered=false]"
                };
                let entity = blocks.entity(state).map(|kind| Entity {
                    kind,
                    kept: true,
                    speed: 8.0,
                    ..Entity::default()
                });
                let state = state.to_owned();
                ([x, 0, 0], Cell { state, entity })
            })
            .collect();
        let bounds = Bounds::of(world.keys().copied().chain([[8, 2, 2]]));
        Stage::new(program(steps), world, bounds)
    }

    fn play(stage: &mut Stage, ticks: u32) -> Log {
        let mut log = Log::default();
        (0..ticks).for_each(|_| stage.tick(&mut log));
        log
    }

    #[test]
    fn a_scene_counts_what_it_waits_for_until_it_is_finished() {
        let mut s =
            stage("idle 10\nkeyframe\ntext 60 1\nkeyframe late\nidle 20\nfinish\nkeyframe\nidle 5");
        assert_eq!((s.total, s.keyframes.clone()), (30, vec![10, 16]));
        play(&mut s, 30);
        assert_eq!((s.time, s.progress(), s.finished), (30, 1.0, false));
        play(&mut s, 1);
        assert!(s.finished);
        play(&mut s, 20);
        assert_eq!(s.time, 30);
    }

    #[test]
    fn what_follows_a_wait_starts_the_tick_after_it() {
        let mut s = stage("text 20 1\nidle 3\ntext 20 2\ntext 20 3\nidle 9");
        let shown = |s: &Stage| s.windows.iter().map(|w| w.step).collect::<Vec<_>>();
        play(&mut s, 3);
        assert_eq!(shown(&s), [0]);
        play(&mut s, 1);
        assert_eq!(shown(&s), [0, 2, 3]);
    }

    #[test]
    fn a_window_fades_in_stays_and_fades_out() {
        let mut s = stage("text 2 1\nidle 30");
        let fades: Vec<Option<f32>> = (0..12)
            .map(|_| {
                play(&mut s, 1);
                s.windows.first().map(|w| (w.fade.now * 25.0).round())
            })
            .collect();
        let some = [1.0, 4.0, 9.0, 16.0, 25.0, 25.0, 25.0, 16.0, 9.0, 4.0, 1.0].map(Some);
        assert_eq!(fades[..11], some);
        assert_eq!(fades[11], None);
        let mut s = stage("text 2 1\nidle 30");
        play(&mut s, 1);
        assert_eq!(s.windows[0].fade.last, 0.0);
    }

    #[test]
    fn a_section_comes_from_its_side_and_joins_the_scene() {
        let mut s = stage("show 1,0,0..2,0,0 down\nidle 20\nshow 3,0,0 up\nidle 20");
        play(&mut s, 1);
        let part = &s.sections[1];
        let fade = 1.0 - (14.0f32 / 15.0).powi(2);
        assert!((part.fade.now - fade).abs() < 1e-6 && part.fade.last == 0.0);
        assert_eq!(part.moved(0.0), [0.0, 0.5, 0.0]);
        assert!(part.shown() && !s.sections[0].shown());
        play(&mut s, 14);
        assert!(!s.sections[1].shown());
        assert_eq!(
            Vec::from_iter(&s.sections[0].cells),
            [&[1, 0, 0], &[2, 0, 0]]
        );
        play(&mut s, 25);
        assert_eq!(s.sections[0].cells.len(), 3);
    }

    #[test]
    fn a_linked_section_stays_its_own_moves_turns_and_goes() {
        let mut s = stage(
            "show 1,0,0..3,0,0 down 7\nidle 20\nmove 7 1,0,-2 4\nturn 7 0,90,0 0\nidle 10\nhide-link 7 up\nidle 20",
        );
        play(&mut s, 20);
        assert!(s.sections[1].shown() && s.sections[0].cells.is_empty());
        assert_eq!(s.sections[1].center, [2.5, 0.5, 0.5]);
        play(&mut s, 1);
        let part = &s.sections[1];
        assert_eq!(part.turn, Lerp::still([0.0, 90.0, 0.0]));
        assert_eq!(part.offset.at(0.5), [0.125, 0.0, -0.25]);
        play(&mut s, 3);
        assert_eq!(s.sections[1].offset.now, [1.0, 0.0, -2.0]);
        assert_eq!(s.sections[1].offset.last, [0.75, 0.0, -1.5]);
        play(&mut s, 1);
        assert_eq!(s.sections[1].offset, Lerp::still([1.0, 0.0, -2.0]));
        play(&mut s, 7);
        let part = &s.sections[1];
        let fade = 1.0 - (2.0f32 / 15.0).powi(2);
        assert!((part.fade.now - fade).abs() < 1e-6);
        let up = part.moved(1.0)[1];
        assert!((up - 0.5 * f64::from(1.0 - fade)).abs() < 1e-6);
        play(&mut s, 13);
        assert!(!s.sections[1].shown());
    }

    #[test]
    fn blocks_are_hidden_or_freed_from_the_scene() {
        let mut s = stage("show 0,0,0..8,0,0 up\nidle 20\nhide 1,0,0 west\nfree 2,0,0 4\nidle 20");
        play(&mut s, 21);
        assert_eq!(s.sections[0].cells.len(), 7);
        let [hidden, free] = &s.sections[2..] else {
            panic!("{}", s.sections.len())
        };
        assert!(hidden.shown() && free.shown());
        assert_eq!(free.fade, Lerp::still(1.0));
        play(&mut s, 14);
        assert!(!s.sections[2].shown() && s.sections[3].shown());
    }

    #[test]
    fn only_what_is_there_ticks() {
        let mut s = stage("idle 3\nshow 0,0,0..2,0,0 up\nidle 20");
        assert_eq!(play(&mut s, 4).1, 0);
        assert_eq!(play(&mut s, 5).1, 10);
    }

    #[test]
    fn blocks_change_and_keep_what_they_are() {
        let mut s = stage(
            "put 1,0,0..2,2,0 shaft[axis=y] over debris\nput 3,0,0 gear\nput 4,0,0 minecraft:air\nput 4,1,0..99,1,0 stone\nchange 5,0,0 axis=z\nflip 6,0,0 powered\nidle 5",
        );
        let log = play(&mut s, 1);
        assert_eq!(log.0.len(), 2);
        let cell = |x: i32| &s.world[&[x, 0, 0]];
        let kept = |x: i32| cell(x).entity.as_ref().map(|e| (e.kept, e.speed));
        assert_eq!(
            (cell(1).state.as_str(), kept(1)),
            ("shaft[axis=y]", Some((true, 8.0)))
        );
        assert_eq!(
            (cell(3).state.as_str(), kept(3)),
            ("gear", Some((false, 0.0)))
        );
        assert!(!s.world.contains_key(&[4, 0, 0]) && !s.world.contains_key(&[1, 1, 0]));
        assert!(s.world.contains_key(&[8, 1, 0]) && !s.world.contains_key(&[9, 1, 0]));
        assert_eq!(cell(5).state, "shaft[axis=z,powered=false]");
        assert_eq!(cell(6).state, "shaft[axis=x,powered=true]");
        s.begin();
        assert_eq!(s.world, s.start);
    }

    #[test]
    fn redstone_is_turned_on_and_off() {
        let mut s =
            stage("put 1,0,0 wire[power=0]\npower 0,0,0..2,0,0\nidle 1\npower 1,0,0\nidle 5");
        play(&mut s, 1);
        assert_eq!(s.world[&[1, 0, 0]].state, "wire[power=15]");
        assert_eq!(s.world[&[2, 0, 0]].state, "shaft[axis=x,powered=true]");
        play(&mut s, 1);
        assert_eq!(s.world[&[1, 0, 0]].state, "wire[power=0]");
    }

    #[test]
    fn speeds_angles_and_data_reach_the_block_entities() {
        let mut s = stage(
            "show *,0,*..*,0,* up\nspeed 0,0,0..2,0,0 =-16\nspeed 2,0,0 *0.5\nring 2,0,0 true\n"
                .replace("true", "direction")
                .as_str(),
        );
        let log = play(&mut s, 1);
        assert_eq!(log.0, ["ring [2, 0, 0] true -8"]);
        let mut s = stage("show *,0,*..*,0,* up\ndata 1,0,0 Value 0.5\nangle 1,0,0 30 3\nidle 9");
        let angles: Vec<[f32; 2]> = (0..5)
            .map(|_| {
                play(&mut s, 1);
                let a = s.world[&[1, 0, 0]].entity.as_ref().unwrap().angle;
                [a.last, a.now]
            })
            .collect();
        assert_eq!(
            angles,
            [
                [0.0, 10.0],
                [10.0, 20.0],
                [20.0, 30.0],
                [30.0, 30.0],
                [30.0, 30.0]
            ]
        );
        let data = &s.world[&[1, 0, 0]].entity.as_ref().unwrap().data;
        assert_eq!(data["Value"], Datum::Number(0.5));
    }

    #[test]
    fn dust_rises_for_two_ticks() {
        let mut s = stage("dust 2,1,2 ff0000\nidle 9");
        let dust = "dust [2, 1, 2] ff0000";
        assert_eq!(play(&mut s, 5).0, [dust; 2]);
    }

    #[test]
    fn a_value_box_opens_after_a_tick() {
        let mut s = stage("value-box 30 1,1,1 0.5,0.5,0\nidle 40");
        let widest = |s: &Stage| {
            let bars = s.outlines.bars(1.0);
            bars.iter().map(|b| b.to[0]).fold(0.0, f64::max) - 1.0 / 128.0
        };
        play(&mut s, 2);
        assert_eq!(widest(&s), 1.0);
        play(&mut s, 1);
        assert_eq!(widest(&s), 1.25);
    }

    #[test]
    fn the_camera_eases_to_where_it_is_turned() {
        let mut s = stage("camera 90\ncamera -30\nidle 300");
        play(&mut s, 2);
        assert_eq!(
            s.camera.value,
            Lerp {
                last: 145.0,
                now: 151.0
            }
        );
        play(&mut s, 250);
        assert!((s.camera.value.now - 205.0).abs() < 1e-3);
    }

    #[test]
    fn all_fades_for_the_next_scene() {
        let mut s = stage("show 0,0,0 up\ntext 90 1\nidle 100");
        play(&mut s, 20);
        s.fade_out();
        play(&mut s, 5);
        assert_eq!(
            (s.sections[0].fade.now, s.windows[0].fade.now),
            (0.25, 0.25)
        );
        assert!(!s.finished);
        play(&mut s, 5);
        assert!(s.finished && s.sections[0].fade.now == 0.0);
        s.begin();
        assert!(!s.finished && s.windows.is_empty());
    }

    #[test]
    fn playing_on_to_a_time_ends_there() {
        let mut s = stage("idle 50\nfinish");
        let mut log = Log::default();
        while s.before(20) {
            s.tick(&mut log);
        }
        assert_eq!((s.time, s.finished), (20, false));
        while s.before(900) {
            s.tick(&mut log);
        }
        assert_eq!(s.time, 50);
    }
}
