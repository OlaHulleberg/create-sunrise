//! Lines over chunk borders whose columns leave and come back while the rest of them changes.
use super::*;
use std::collections::BTreeMap;

type Pos = [i32; 3];

/// A world the game keeps: its blocks, and what the columns that left have on disk.
#[derive(Default)]
struct Away {
    k: Kinetics,
    world: BTreeMap<Pos, Part>,
    chains: Vec<(Pos, Pos)>,
    disk: BTreeMap<Pos, SavedKineticState>,
    up: Vec<bool>,
    /// The line runs along z instead of x.
    turned: bool,
    broke: Vec<Pos>,
    reattach: Vec<Pos>,
}

impl Away {
    fn new(columns: usize, turned: bool) -> Self {
        let mut a = Away {
            up: vec![true; columns],
            turned,
            ..Away::default()
        };
        (0..columns).for_each(|c| a.column(c, true));
        a
    }

    fn column(&mut self, c: usize, loaded: bool) {
        let (cx, cz) = if self.turned {
            (0, c as i32)
        } else {
            (c as i32, 0)
        };
        if loaded {
            self.k.column_loaded(cx, cz);
        } else {
            self.k.column_unloaded(cx, cz);
        }
    }

    fn column_of(&self, p: Pos) -> usize {
        (p[if self.turned { 2 } else { 0 }] >> 4) as usize
    }

    fn loaded(&self, p: Pos) -> bool {
        self.up[self.column_of(p)]
    }

    fn drain(&mut self, events: Vec<Event>) {
        for e in events {
            if let Event::Break { pos } = e {
                self.broke.push(pos);
                self.world.remove(&pos);
                self.chains.retain(|(a, b)| *a != pos && *b != pos);
            }
        }
    }

    fn told(&mut self) {
        let events = self.k.take_pending_events();
        self.drain(events);
    }

    fn put(&mut self, p: Pos, part: Part) {
        self.world.insert(p, part);
        self.k.set(p, part);
        self.told();
    }

    fn remove(&mut self, p: Pos) {
        self.world.remove(&p);
        self.k.gone_unread(p);
        self.k.remove(p);
        self.told();
    }

    /// A clutch's or gearshift's power changes ([`crate::world::CreateWorld`]'s order).
    fn transmission(&mut self, p: Pos, modifier: f32) {
        let part = Part {
            rotation: ShaftRotation::Split(modifier),
            ..self.world[&p]
        };
        let reattach = modifier != 0.0;
        if modifier == 0.0 || self.world[&p].rotation == ShaftRotation::Split(0.0) {
            self.k.change_block_state(p, part, true);
            self.k.detach_transmission(p);
        } else {
            self.k.detach_transmission(p);
            self.k.change_block_state(p, part, true);
        }
        self.world.insert(p, part);
        if reattach {
            self.reattach.push(p);
        }
        self.told();
    }

    fn chain(&mut self, a: Pos, b: Pos, joined: bool) {
        self.chains.retain(|c| *c != (a, b));
        if joined {
            self.chains.push((a, b));
        }
        for p in [a, b] {
            self.sync_chains(p);
        }
        self.told();
    }

    fn sync_chains(&mut self, p: Pos) {
        let ends = self.chains.iter().flat_map(|&(a, b)| [(a, b), (b, a)]);
        let to = ends.filter(|(a, _)| *a == p).map(|(_, b)| b).collect();
        self.k.set_far(p, to);
    }

    fn tick(&mut self, ticks: usize) {
        for _ in 0..ticks {
            let mut events = Vec::new();
            for p in std::mem::take(&mut self.reattach) {
                if self.k.has_part(p) {
                    self.k.reattach_transmission(p, &mut events);
                }
            }
            self.k.advance();
            self.k.solve(&mut events);
            self.drain(events);
            self.told();
        }
    }

    fn inside(&self, c: usize) -> Vec<Pos> {
        let all = self.world.keys().copied();
        all.filter(|p| self.column_of(*p) == c).collect()
    }

    fn unload(&mut self, c: usize) {
        if !std::mem::replace(&mut self.up[c], false) {
            return;
        }
        let inside = self.inside(c);
        self.save(c);
        inside.iter().for_each(|&p| self.k.unload(p));
        self.column(c, false);
        for &p in &inside {
            if self.chains.iter().any(|(a, b)| *a == p || *b == p) {
                self.k.set_far(p, Vec::new());
            }
        }
    }

    fn save(&mut self, c: usize) {
        for p in self.inside(c) {
            self.disk.insert(p, self.k.saved_state(p).unwrap());
        }
    }

    fn load(&mut self, c: usize) {
        if std::mem::replace(&mut self.up[c], true) {
            return;
        }
        self.column(c, true);
        let inside = self.inside(c);
        for &p in &inside {
            self.k.set(p, self.world[&p]);
            assert!(self.k.restore_state(p, self.disk.remove(&p).unwrap()));
        }
        for &p in &inside {
            if self.chains.iter().any(|(a, b)| *a == p || *b == p) {
                self.sync_chains(p);
            }
        }
        self.told();
    }

    /// The world is closed and opened again: what isn't on disk is forgotten.
    fn restart(&mut self) {
        let up: Vec<usize> = (0..self.up.len()).filter(|&c| self.up[c]).collect();
        up.iter().for_each(|&c| self.save(c));
        self.up.fill(false);
        self.k = Kinetics::default();
        self.reattach.clear();
        for c in 0..self.up.len() {
            self.column(c, false);
        }
        up.iter().for_each(|&c| self.load(c));
    }

    /// What each part does: its speed, whether it is shown, and its network's stress and capacity.
    fn state(&self) -> BTreeMap<Pos, [f32; 4]> {
        let of = |p: &Pos| {
            let (speed, stress, capacity, _) = self.k.network(*p).unwrap();
            [speed, self.k.speed(*p).unwrap(), stress, capacity]
        };
        self.world.keys().map(|p| (*p, of(p))).collect()
    }

    /// The same blocks, all placed at once, the motors in their order or the other way round.
    fn fresh(&self, last_first: bool) -> Away {
        let mut a = Away::new(self.up.len(), self.turned);
        let motor = |part: &Part| part.generated != 0.0;
        for (p, part) in self.world.iter().filter(|(_, part)| !motor(part)) {
            a.put(*p, *part);
        }
        for &(p, q) in &self.chains {
            a.chain(p, q, true);
        }
        a.tick(5);
        let mut motors: Vec<_> = self.world.iter().filter(|(_, part)| motor(part)).collect();
        if last_first {
            motors.reverse();
        }
        for (p, part) in motors {
            a.put(*p, *part);
            a.tick(5);
        }
        a.tick(400);
        a
    }
}

fn turned(p: Pos, z: bool) -> Pos {
    if z { [p[2], p[1], p[0]] } else { p }
}

fn axis(a: Axis, z: bool) -> Axis {
    match a {
        Axis::X if z => Axis::Z,
        Axis::Z if z => Axis::X,
        a => a,
    }
}

fn motor(rpm: f32) -> Part {
    Part {
        generated: rpm,
        capacity: 128.0,
        initialization: GeneratorInitialization::EveryLoad,
        ..Part::half(Dir::Up)
    }
}

fn loaded(part: Part) -> Part {
    Part {
        impact: 1.0,
        ..part
    }
}

/// What a line can be cut or changed at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Motor,
    Dry,
    Clutch,
    Gearshift,
    Shaft,
    Belt,
    ChainDrive,
    Conveyor,
    LargeCog,
    Controller,
}
const CUTS: [Cut; 10] = [
    Cut::Motor,
    Cut::Dry,
    Cut::Clutch,
    Cut::Gearshift,
    Cut::Shaft,
    Cut::Belt,
    Cut::ChainDrive,
    Cut::Conveyor,
    Cut::LargeCog,
    Cut::Controller,
];

/// A line being laid along the columns of a world.
struct Layer<'a> {
    a: &'a mut Away,
    backwards: bool,
}

impl Layer<'_> {
    fn last(&self) -> i32 {
        self.a.up.len() as i32 * 16 - 1
    }

    fn at(&self, x: i32, y: i32, side: i32) -> Pos {
        let x = if self.backwards { self.last() - x } else { x };
        turned([x, y, side + 8], self.a.turned)
    }

    fn along(&self) -> Axis {
        axis(Axis::X, self.a.turned)
    }

    fn across(&self) -> Axis {
        axis(Axis::Z, self.a.turned)
    }

    fn shafts(&mut self) {
        for i in 2..=self.last() - 2 {
            self.a
                .put(self.at(i, 0, 0), loaded(Part::shaft(self.along())));
        }
    }

    /// The place of a motor under the line at `x`.
    fn motor(&mut self, x: i32) -> Pos {
        let gearbox = loaded(Part::gearbox(self.across()));
        self.a.put(self.at(x, 0, 0), gearbox);
        self.at(x, -1, 0)
    }

    /// The line goes from `x` to `end` by a row of `part` beside (`y` 0) or under it (-1).
    fn row(&mut self, x: i32, end: i32, y: i32, part: impl Fn(i32) -> Option<(i32, Part)>) {
        for i in x + 1..end {
            self.a.remove(self.at(i, 0, 0));
        }
        let turn = if y == 0 { Axis::Y } else { self.across() };
        for i in [x, end] {
            self.a.put(self.at(i, 0, 0), loaded(Part::gearbox(turn)));
        }
        for i in x..=end {
            if let Some((side, part)) = part(i) {
                self.a.put(self.at(i, y, side), loaded(part));
            }
        }
    }

    /// What `cut` cuts, at `x`, over the next six blocks: its place, and a new one for a motor.
    fn cut(&mut self, cut: Cut, x: i32) -> (Pos, Option<Pos>) {
        let end = x + 6;
        let (along, across) = (self.along(), self.across());
        let middle = self.at(x + 3, 0, 1);
        match cut {
            Cut::Motor | Cut::Dry | Cut::Shaft => {}
            Cut::Clutch | Cut::Gearshift => {
                let split = loaded(Part::split_shaft(along, 1.0));
                self.a.put(self.at(x, 0, 0), split);
            }
            Cut::Belt => {
                let controller = Some(self.at(x, 0, 1));
                self.row(x, end, 0, |i| {
                    let mut part = Part::shaft(across);
                    if i != x && i != end {
                        part.shafts = 0;
                    }
                    (part.belt, part.pulley) = (controller, true);
                    Some((1, part))
                });
                return (middle, None);
            }
            Cut::ChainDrive => {
                let (first, last) = if self.backwards { (end, x) } else { (x, end) };
                self.row(x, end, 0, |i| {
                    let chain = Some(Chain {
                        along,
                        positive: i != last,
                        negative: i != first,
                        modifier: 1.0,
                    });
                    let part = Part::shaft(across);
                    Some((1, Part { chain, ..part }))
                });
                return (middle, None);
            }
            Cut::Conveyor => {
                self.row(x, end, -1, |i| {
                    (i == x || i == end).then(|| (0, Part::shaft(Axis::Y)))
                });
                let (a, b) = (self.at(x, -1, 0), self.at(end, -1, 0));
                self.a.chain(a, b, true);
                return (a, None);
            }
            // A zigzag of large and small cogs under the line.
            Cut::LargeCog => {
                self.row(x, end, -1, |i| {
                    let large = (i - x) % 2 == 0;
                    Some((i32::from(!large), Part::cog(Axis::Y, large)))
                });
                return (self.at(x + 2, -1, 0), None);
            }
            Cut::Controller => {
                self.a.put(self.at(x, 0, 0), loaded(Part::cog(along, true)));
                let couple = Some(Couple::Controller(32.0));
                let shaft = Part::shaft(across);
                let controller = self.at(x, -1, 0);
                self.a.put(controller, loaded(Part { couple, ..shaft }));
                let gearbox = loaded(Part::gearbox(along));
                self.a.put(self.at(x, -1, 1), gearbox);
                return (controller, Some(self.at(x, -2, 1)));
            }
        }
        (self.at(x, 0, 0), None)
    }
}

/// A line over the columns of `a`, driven at one end, that `cut` cuts at `x`. The cut's own place.
fn line(a: &mut Away, cut: Cut, x: i32, backwards: bool) -> Pos {
    let mut l = Layer { a, backwards };
    l.shafts();
    let mut motor_at = l.motor(2);
    let x = if cut == Cut::Controller { 3 } else { x };
    let (mut place, motor_there) = l.cut(cut, x);
    if let Some(there) = motor_there {
        l.a.remove(l.at(2, 0, 0));
        motor_at = there;
    }
    if matches!(cut, Cut::Motor | Cut::Dry) {
        place = motor_at;
    }
    a.tick(3);
    a.put(motor_at, motor(32.0));
    a.tick(100);
    place
}

/// Cuts or changes the line, or puts it back as it was in `whole`.
fn change(a: &mut Away, cut: Cut, p: Pos, whole: Option<Part>) {
    let part = a.world.get(&p).copied();
    match (cut, whole) {
        (Cut::Dry, None) => a.put(p, motor(0.0)),
        (Cut::Dry, Some(was)) => a.put(p, was),
        (Cut::Clutch, None) => a.transmission(p, 0.0),
        (Cut::Gearshift, None) => a.transmission(p, -1.0),
        (Cut::Clutch | Cut::Gearshift, Some(_)) => a.transmission(p, 1.0),
        (Cut::Controller, None) => a.put(
            p,
            Part {
                couple: Some(Couple::Controller(0.0)),
                ..part.unwrap()
            },
        ),
        (_, None) => {
            let joined = a.chains.clone();
            for (q, r) in joined.into_iter().filter(|(q, r)| *q == p || *r == p) {
                a.chain(q, r, false);
            }
            a.remove(p);
        }
        (_, Some(was)) => a.put(p, was),
    }
}

/// A line is cut while its far end is away, and stands however that comes back.
#[test]
fn a_line_cut_while_its_far_end_is_away_stands_when_it_comes_back() {
    let mut wrong = Vec::new();
    let mut tried = 0;
    for cut in CUTS {
        for (z, backwards) in [(false, false), (false, true), (true, false), (true, true)] {
            for x in [6, 9, 14, 15] {
                for order in [&[1, 2, 3][..], &[3, 2, 1], &[2, 3, 1], &[3, 1, 2]] {
                    for (reload, stay, restart) in [
                        (false, false, false),
                        (true, false, false),
                        (false, true, false),
                        (true, true, false),
                        (false, false, true),
                        (false, true, true),
                    ] {
                        let mut a = Away::new(4, z);
                        let col = |c: usize| if backwards { 3 - c } else { c };
                        let p = line(&mut a, cut, x, backwards);
                        assert!(a.broke.is_empty(), "{cut:?} {:?}", a.broke);
                        let far = |x: i32| turned([if backwards { 63 - x } else { x }, 0, 8], z);
                        assert!(a.k.speed(far(60)).unwrap() != 0.0, "{cut:?} {x}");
                        if reload {
                            (0..4).for_each(|c| a.unload(c));
                            a.tick(1);
                            (0..4).for_each(|c| a.load(c));
                            a.tick(100);
                        }
                        let first = if matches!(
                            cut,
                            Cut::Belt | Cut::ChainDrive | Cut::Conveyor | Cut::LargeCog
                        ) && x > 9
                        {
                            2
                        } else {
                            1
                        };
                        (first..4).for_each(|c| a.unload(col(c)));
                        a.tick(5);
                        change(&mut a, cut, p, None);
                        a.tick(70);
                        if restart {
                            a.restart();
                            a.tick(5);
                        }
                        // The way there and back, home is away too.
                        if !stay {
                            a.unload(col(0));
                        }
                        for &c in order {
                            a.load(col(c));
                            a.tick(2);
                        }
                        a.load(col(0));
                        a.tick(200);
                        tried += 1;
                        let (is, fresh) = (a.state(), a.fresh(false).state());
                        if is != fresh {
                            let off = is.iter().filter(|(p, s)| fresh.get(*p) != Some(*s));
                            let speeds = off
                                .clone()
                                .filter(|(p, s)| fresh.get(*p).is_none_or(|f| f[..2] != s[..2]))
                                .count();
                            wrong.push((
                                format!("{cut:?}"),
                                format!("z {z} back {backwards} x {x} {order:?} reload {reload} stay {stay} restart {restart}: {speeds} speeds, {:?}, broke {:?}", off.map(|(p, s)| (p, s, fresh.get(p))).take(2).collect::<Vec<_>>(), a.broke),
                            ));
                        }
                    }
                }
            }
        }
    }
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for (cut, _) in &wrong {
        *kinds.entry(cut).or_default() += 1;
    }
    let first = &wrong[..wrong.len().min(8)];
    assert!(
        wrong.is_empty(),
        "{} of {tried}: {kinds:?} {first:#?}",
        wrong.len()
    );
}

/// Whichever half of a line is there, it counts what the other half had when it left.
#[test]
fn a_line_counts_the_stress_and_the_motor_that_are_away() {
    for (capacity, runs) in [(40.0, false), (128.0, true)] {
        let mut a = Away::new(4, false);
        let at = line(&mut a, Cut::Motor, 9, false);
        let part = Part {
            capacity,
            ..motor(32.0)
        };
        a.put(at, part);
        a.tick(5);
        let far = [60, 0, 8];
        let shown = |a: &Away, p| a.k.speed(p).map(|v| v != 0.0);
        assert_eq!(shown(&a, far), Some(runs));
        for _ in 0..3 {
            for (home, there) in [(false, far), (true, [9, 0, 8])] {
                let half = |home| if home { [0, 1] } else { [2, 3] };
                half(home).into_iter().for_each(|c| a.load(c));
                a.tick(1);
                half(!home).into_iter().for_each(|c| a.unload(c));
                a.tick(130);
                assert_eq!(shown(&a, there), Some(runs), "{capacity} home {home}");
                a.restart();
                a.tick(130);
                assert_eq!(
                    shown(&a, there),
                    Some(runs),
                    "{capacity} home {home} reopened"
                );
            }
        }
    }
}

/// An overloaded line whose load is away turns again as its owner cuts it off or slows it at home,
/// with the figures it has when all is loaded.
#[test]
fn a_line_changed_at_home_counts_the_load_that_is_away_anew() {
    let home = [8, 0, 8];
    let weak = |a: &mut Away, at: Pos, rpm: f32| {
        a.remove(at);
        a.tick(5);
        let capacity = 40.0;
        a.put(
            at,
            Part {
                capacity,
                ..motor(rpm)
            },
        );
        a.tick(100);
    };
    for restart in [false, true] {
        for cut in [Cut::Clutch, Cut::Shaft, Cut::Belt, Cut::Conveyor] {
            let mut a = Away::new(4, false);
            let p = line(&mut a, cut, 6, false);
            weak(&mut a, [2, -1, 8], 32.0);
            (1..4).for_each(|c| a.unload(c));
            a.tick(5);
            if restart {
                a.restart();
                a.tick(5);
            }
            assert_eq!(a.k.speed([3, 0, 8]), Some(0.0), "{cut:?}");
            change(&mut a, cut, p, None);
            a.tick(5);
            assert_eq!(a.k.speed([3, 0, 8]), Some(32.0), "{cut:?} {restart}");
        }
        for rpm in [8.0, 16.0, 64.0] {
            let mut a = Away::new(4, false);
            let controller = line(&mut a, Cut::Controller, 3, false);
            weak(&mut a, [3, -2, 9], 32.0);
            (1..4).for_each(|c| a.unload(c));
            a.tick(5);
            if restart {
                a.restart();
                a.tick(5);
            }
            assert_eq!(a.k.speed(home), Some(0.0));
            let couple = Some(Couple::Controller(rpm));
            let part = a.world[&controller];
            a.put(controller, Part { couple, ..part });
            a.tick(5);
            let away = a.k.network(home);
            let turns = a.k.speed(home) != Some(0.0);
            assert_eq!(turns, rpm < 32.0, "{rpm} {restart}");
            (1..4).for_each(|c| a.load(c));
            a.tick(100);
            assert_eq!(a.k.network(home), away, "{rpm} {restart}");
        }
    }
}

/// The motor goes while the middle is away: the far end, turned by it through there, stands too and
/// isn't left overloaded.
#[test]
fn a_far_end_stands_as_the_motor_goes_while_the_middle_is_away() {
    let still = Some((0.0, 0.0, 0.0, false));
    for cut in [Cut::Motor, Cut::Dry] {
        let mut a = Away::new(4, false);
        let p = line(&mut a, cut, 6, false);
        a.unload(1);
        a.tick(5);
        assert_eq!(a.k.speed([40, 0, 8]), Some(32.0), "{cut:?}");
        change(&mut a, cut, p, None);
        a.tick(5);
        assert_eq!(a.k.network([40, 0, 8]), still, "{cut:?}");
    }
}

/// The motor is replaced before the first tick of a world opened again: the line's own stress is
/// counted once, not as saved and as it is, and the far end stands until it is reached again.
#[test]
fn a_motor_replaced_as_the_world_opens_counts_the_stress_once() {
    let home = [12, 0, 8];
    let mut a = Away::new(3, false);
    let p = line(&mut a, Cut::Motor, 6, false);
    let part = a.world[&p];
    let (_, whole, ..) = a.k.network(home).unwrap();
    a.unload(1);
    a.tick(5);
    a.restart();
    a.remove(p);
    a.put(p, part);
    a.tick(5);
    let (_, stress, ..) = a.k.network(home).unwrap();
    assert!(stress <= whole, "{stress} of {whole}");
    assert_eq!(a.k.speed([40, 0, 8]), Some(0.0));
    a.load(1);
    a.tick(5);
    assert_eq!(a.k.network(home).unwrap().1, whole);
}

/// A cog that would pass the speed limit once the far end is back: the large cog that drives it
/// breaks, as with all of it loaded, and the shafts behind it stay.
#[test]
fn only_the_cog_at_the_speed_limit_breaks() {
    let run = |away: &[usize], back: &[usize], ticks: usize, rpm: f32| {
        let mut a = Away::new(4, false);
        let mut l = Layer {
            a: &mut a,
            backwards: false,
        };
        l.shafts();
        let at = l.motor(2);
        a.put([31, 0, 8], loaded(Part::cog(Axis::X, true)));
        a.put([31, 1, 9], loaded(Part::cog(Axis::X, false)));
        for x in 32..37 {
            a.put([x, 1, 9], loaded(Part::shaft(Axis::X)));
        }
        a.put(at, motor(64.0));
        a.tick(100);
        away.iter().for_each(|&c| a.unload(c));
        a.remove(at);
        a.put(at, motor(rpm));
        a.tick(20);
        for &c in back {
            a.load(c);
            a.tick(ticks);
        }
        a.tick(200);
        a.broke.sort();
        a.broke
    };
    for rpm in [256.0, -256.0] {
        assert_eq!(run(&[], &[], 0, rpm), [[31, 0, 8]]);
        let ways: [&[usize]; 6] = [&[1], &[2], &[1, 2], &[2, 1], &[1, 2, 3], &[3, 2, 1]];
        for back in ways {
            for ticks in [0, 1, 5, 70] {
                let broke = run(back, back, ticks, rpm);
                assert_eq!(broke, [[31, 0, 8]], "{rpm} {back:?} {ticks}");
            }
        }
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len() as u64) as usize]
    }
}

/// A place of a random world that changes.
struct Spot {
    cut: Cut,
    at: Pos,
    /// The part that goes back where it was taken away.
    part: Part,
    /// Its other end of a chain between conveyors.
    chain: Option<(Pos, Pos)>,
}

impl Spot {
    fn change(&self, a: &mut Away, r: &mut Rng) {
        let there = a.world.get(&self.at).copied();
        let sign = self.part.generated.signum();
        let Some(part) = there else {
            a.put(self.at, self.part);
            if let Some((p, q)) = self.chain {
                a.chain(p, q, true);
            }
            return;
        };
        match self.cut {
            Cut::Motor | Cut::Dry => {
                let rpm = sign * r.of(&[0.0, 16.0, 32.0, 64.0]);
                if r.one_in(3) {
                    a.remove(self.at);
                } else {
                    let generated = rpm;
                    a.put(self.at, Part { generated, ..part });
                }
            }
            Cut::Clutch | Cut::Gearshift => {
                let other = if self.cut == Cut::Clutch { 0.0 } else { -1.0 };
                let whole = part.rotation == ShaftRotation::Split(1.0);
                a.transmission(self.at, if whole { other } else { 1.0 });
            }
            Cut::Controller => {
                let couple = Some(Couple::Controller(r.of(&[0.0, 16.0, 32.0, 64.0])));
                a.put(self.at, Part { couple, ..part });
            }
            _ => {
                if let Some((p, q)) = self.chain {
                    a.chain(p, q, false);
                }
                a.remove(self.at);
            }
        }
    }
}

/// A line with up to three things to cut, a loop, and one motor or two that turn it the same way.
fn random_line(a: &mut Away, r: &mut Rng) -> Vec<Spot> {
    let backwards = r.one_in(2);
    let weak = r.one_in(4);
    let two = r.one_in(2);
    let mut l = Layer { a, backwards };
    l.shafts();
    let mut motors = vec![];
    let mut spots = vec![];
    let mut x = 4;
    if !two && r.one_in(4) {
        l.a.remove(l.at(2, 0, 0));
        let (at, motor) = l.cut(Cut::Controller, 3);
        motors.extend(motor);
        let part = l.a.world[&at];
        let (cut, chain) = (Cut::Controller, None);
        spots.push(Spot {
            cut,
            at,
            part,
            chain,
        });
    } else {
        motors.push(l.motor(2));
    }
    let room = l.last() - 16;
    for _ in 0..1 + r.below(3) {
        x += r.below(12) as i32;
        if x > room {
            break;
        }
        let cut = loop {
            let cut = r.of(&CUTS[2..9]);
            if !(two && cut == Cut::Gearshift) {
                break cut;
            }
        };
        let (at, _) = l.cut(cut, x);
        let part = l.a.world[&at];
        let chain = l.a.chains.iter().copied().find(|c| c.0 == at);
        spots.push(Spot {
            cut,
            at,
            part,
            chain,
        });
        x += 7;
    }
    if r.one_in(2) {
        // A second line beside it, joined by cogs at both ends.
        let end = (x + 4 + r.below(14) as i32).min(l.last() - 5);
        if end > x + 2 {
            let along = l.along();
            for i in x..=end {
                let joins = i == x || i == end;
                let part = if joins {
                    Part::cog(along, false)
                } else {
                    Part::shaft(along)
                };
                l.a.put(l.at(i, 0, -1), loaded(part));
                if joins {
                    l.a.put(l.at(i, 0, 0), loaded(part));
                }
            }
            for side in [0, -1] {
                let at = l.at(x + 1 + r.below((end - x - 1) as u64) as i32, 0, side);
                let part = l.a.world[&at];
                let (cut, chain) = (Cut::Shaft, None);
                spots.push(Spot {
                    cut,
                    at,
                    part,
                    chain,
                });
            }
        }
    }
    let last = l.last() - 3;
    if two {
        motors.push(l.motor(last));
    }
    for at in motors {
        a.tick(5);
        // The way the line already turns it.
        let above = add(at, [0, 1, 0]);
        let turning = a.k.face_speed(above, Dir::Down).filter(|v| *v != 0.0);
        let sign = turning.map_or(1.0, f32::signum);
        let mut part = motor(sign * r.of(&[16.0, 32.0, 64.0]));
        if r.one_in(2) {
            part.initialization = GeneratorInitialization::Placement;
        }
        a.put(at, part);
        let (cut, chain) = (Cut::Motor, None);
        spots.push(Spot {
            cut,
            at,
            part,
            chain,
        });
    }
    a.tick(100);
    for spot in spots.iter_mut().filter(|s| weak && s.cut == Cut::Motor) {
        spot.part.capacity = 40.0;
        a.put(spot.at, spot.part);
    }
    a.tick(100);
    spots
}

/// What was done to a random world.
enum Step {
    Unload(usize),
    Load(usize),
    /// A place changes, as the numbers from this seed say.
    Change(usize, u64),
    Tick(usize),
    Restart,
}

/// World `seed`, at its start.
fn random_start(r: &mut Rng) -> (Away, Vec<Spot>) {
    let mut a = Away::new(2 + r.below(4) as usize, r.one_in(2));
    let spots = random_line(&mut a, r);
    assert!(a.broke.is_empty(), "{:?}", a.broke);
    (a, spots)
}

fn do_step(a: &mut Away, spots: &[Spot], step: &Step) {
    match *step {
        Step::Unload(c) => a.unload(c),
        Step::Load(c) => a.load(c),
        Step::Change(i, seed) => spots[i].change(a, &mut Rng(seed | 1)),
        Step::Tick(ticks) => a.tick(ticks),
        Step::Restart => a.restart(),
    }
}

/// How the end of `a` differs from the same blocks built fresh, or whether something broke. What
/// lies between two motors, as a clutch that is off, is turned by the one that came first.
fn difference(a: &Away) -> Option<String> {
    if !a.broke.is_empty() {
        return Some("broke".into());
    }
    let first = differs_from(a, &a.fresh(false));
    first.and_then(|first| differs_from(a, &a.fresh(true)).and(Some(first)))
}

fn differs_from(a: &Away, fresh: &Away) -> Option<String> {
    let (is, fresh) = (a.state(), fresh.state());
    let turns = |p: &Pos, mut s: [f32; 4]| {
        // A gearbox counts its speed from whichever side turns it.
        if a.world[p].rotation != ShaftRotation::Straight {
            (s[0], s[1]) = (s[0].abs(), s[1].abs());
        }
        s
    };
    let both = is.iter().map(|(p, s)| (p, turns(p, *s), fresh.get(p)));
    let mut off = both.filter_map(|(p, s, f)| {
        let f = turns(p, *f?);
        (s != f).then_some((p, s, f))
    });
    let (_, s, f) = off.next()?;
    let i = (0..4).find(|&i| s[i] != f[i]).unwrap();
    let kind = match (s[i] == 0.0, f[i] == 0.0) {
        (true, _) => "none",
        (_, true) => "for free",
        _ if s[i].abs() > f[i].abs() => "too high",
        _ => "too low",
    };
    Some(format!(
        "{} {kind}",
        ["speed", "shown", "stress", "capacity"][i]
    ))
}

/// How world `seed` differs at the end from the same blocks built fresh, and how it does with the
/// same changes while all of it stays loaded.
fn random_world(seed: u64, restarts: bool) -> [Option<String>; 2] {
    let start = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut r = Rng(start);
    let (mut a, spots) = random_start(&mut r);
    let columns = a.up.len();
    let mut steps = Vec::new();
    let mut take = |a: &mut Away, step: Step| {
        // Nothing changes in the tick that a column comes in.
        if matches!(
            (steps.last(), &step),
            (Some(Step::Tick(0)), Step::Change(..))
        ) {
            a.tick(1);
            steps.push(Step::Tick(1));
        }
        do_step(a, &spots, &step);
        steps.push(step);
    };
    let waits = [0, 1, 5, 130];
    for _ in 0..16 {
        let c = r.below(columns as u64) as usize;
        let i = r.below(spots.len() as u64) as usize;
        let spot = &spots[i];
        match r.below(10) {
            0..=2 => take(&mut a, Step::Unload(c)),
            3..=5 => take(&mut a, Step::Load(c)),
            _ => {
                let chained = spot.chain.is_none_or(|(p, q)| a.loaded(p) && a.loaded(q));
                if a.loaded(spot.at) && chained {
                    take(&mut a, Step::Change(i, r.0));
                }
            }
        }
        take(&mut a, Step::Tick(r.of(&waits)));
        if restarts && Rng(r.0 ^ 0x5DEE_CE66).one_in(4) {
            take(&mut a, Step::Tick(1));
            take(&mut a, Step::Restart);
            take(&mut a, Step::Tick(5));
        }
    }
    let mut order: Vec<usize> = (0..columns).collect();
    for i in (1..columns).rev() {
        order.swap(i, r.below(i as u64 + 1) as usize);
    }
    for c in order {
        take(&mut a, Step::Load(c));
        take(&mut a, Step::Tick(r.of(&waits[..3])));
    }
    take(&mut a, Step::Tick(400));
    let away = difference(&a);
    let (mut stayed, _) = random_start(&mut Rng(start));
    let started = away.as_ref().and_then(|_| difference(&stayed));
    if started.is_some() {
        return [away, started];
    }
    let loaded = |s: &&Step| matches!(s, Step::Change(..) | Step::Tick(_));
    for step in steps.iter().filter(loaded) {
        do_step(&mut stayed, &spots, step);
    }
    [away, difference(&stayed)]
}

/// Lines whose columns come and go while they are cut and changed end as if built anew.
#[test]
fn random_lines_end_as_if_built_anew() {
    let number = |name: &str, or: u64| std::env::var(name).map_or(or, |v| v.parse().unwrap());
    let (first, worlds) = (number("AWAY_FIRST", 1), number("AWAY_WORLDS", 400));
    let mut kinds: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut create = 0;
    // A border shaft that broke while what turned by it was away, and columns that came and went
    // before their first tick.
    let rare = [95697, 203241, 299791, 251317, 253238];
    for seed in (first..first + worlds).chain(rare) {
        let restarts = std::env::var("AWAY_RESTART").is_ok();
        let [away, stayed] = random_world(seed, restarts);
        // Create's own rules can end otherwise than a fresh line: which motor came first counts.
        if stayed.is_some() {
            create += 1;
        } else if let Some(kind) = away {
            kinds.entry(kind).or_default().push(seed);
        }
    }
    let short: Vec<_> = kinds
        .iter()
        .map(|(kind, seeds)| (kind, seeds.len(), &seeds[..seeds.len().min(4)]))
        .collect();
    assert!(
        kinds.is_empty(),
        "of {worlds}: {short:?}; {create} differ with all loaded too"
    );
}

/// Loops of which a part is away as the world is closed and opened again.
#[test]
fn random_lines_go_on_after_a_restart() {
    for seed in (1..400).chain([476, 910, 4094, 5864]) {
        let [away, stayed] = random_world(seed, true);
        assert!(away.is_none() || stayed.is_some(), "{seed}: {away:?}");
    }
}

/// Two lines joined by cogs at both ends, the far ones away as the world is opened again: a speed
/// controller that is turned up then stays.
#[test]
fn a_controller_of_a_loop_that_is_partly_away_stays_after_a_restart() {
    for restart in [false, true] {
        let mut a = Away::new(2, false);
        let (controller, motor_at) = ([2, -1, 8], [2, -1, 9]);
        let at = |rpm| Part {
            couple: Some(Couple::Controller(rpm)),
            ..loaded(Part::shaft(Axis::Z))
        };
        for z in [8, 9] {
            (4..=28).for_each(|x| a.put([x, 0, z], loaded(Part::shaft(Axis::X))));
            for x in [4, 28] {
                a.put([x, 0, z], loaded(Part::cog(Axis::X, false)));
            }
        }
        a.put([3, 0, 8], loaded(Part::shaft(Axis::X)));
        a.put([2, 0, 8], loaded(Part::cog(Axis::X, true)));
        a.put(controller, at(32.0));
        let shaft = Part::shaft(Axis::Z);
        a.put(
            motor_at,
            Part {
                axis: shaft.axis,
                shafts: shaft.shafts,
                ..motor(32.0)
            },
        );
        a.tick(5);
        a.unload(1);
        a.tick(1);
        if restart {
            a.restart();
            a.tick(5);
        }
        let before = a.k.speed([14, 0, 8]).unwrap();
        assert_ne!(before, 0.0);
        a.put(controller, at(64.0));
        a.tick(5);
        a.load(1);
        a.tick(100);
        assert_eq!(a.broke, Vec::<Pos>::new(), "restart {restart}");
        for x in [14, 20] {
            assert_eq!(
                a.k.speed([x, 0, 8]),
                Some(before * 2.0),
                "restart {restart}"
            );
        }
    }
}
