//! Create's item drain (`ItemDrainBlockEntity`, `GenericItemEmptying`): a stack put on it
//! travels across it the way it came in, an eighth of a block a tick; an item that holds a fluid
//! stops in the middle, is emptied into the 1,500 mB tank over a 20-tick cycle (waiting while
//! the tank has no room) and goes on as what is left of it; at the far side the stack is handed
//! on (`DirectBeltInputBehaviour`) or thrown off.

use crate::kinetics::{Axis, Dir};
use crate::processing::Output;
use crate::spout::FILLING_TIME;
use crate::tank::{BUCKET, Fluid};

/// `SmartFluidTankBehaviour.single(this, 1500)`.
pub const CAPACITY: u32 = 1500;

/// `itemMovementPerTick`.
pub const SPEED: f32 = 1.0 / 8.0;

/// How an upright stack on a drain turns about the vertical, in degrees, to face the camera
/// (`ItemDrainRenderer`): `from_eye` is the stack less the camera, `angle` how far it has rolled on
/// its way along `along`.
pub fn facing_turn(from_eye: [f32; 3], along: Axis, angle: f32) -> f32 {
    let [mut x, mut y, mut z] = from_eye;
    if along != Axis::X {
        let (s, c) = angle.to_radians().sin_cos();
        (y, z) = (y * c - z * s, z * c + y * s);
    }
    if along != Axis::Z {
        let (s, c) = (-angle).to_radians().sin_cos();
        x = x * c - y * s;
    }
    z.atan2(-x).to_degrees() - 90.0
}

/// The stack on a drain (`heldItem`, a `TransportedItemStack`).
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub item: String,
    pub count: u8,
    /// How far across it is (`beltPosition`), 0 to 1, and where it was a tick ago.
    pub position: f32,
    pub prev: f32,
    /// The way it travels (`insertedFrom`): it leaves by that side.
    pub from: Dir,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drain {
    pub held: Option<Held>,
    /// `processingTicks`: counting down while an item is emptied.
    pub processing: i32,
    pub fluid: Option<(Fluid, u32)>,
    /// The fluid running out of the held item, while one is emptied.
    pub pouring: Option<Fluid>,
}

impl Drain {
    /// The held item, when the next [`tick`] asks what emptying it gives, and whether that tick
    /// empties it.
    pub fn asks(&self) -> Option<(&str, bool)> {
        let held = self.held.as_ref()?;
        let asks = if self.processing > 0 {
            self.processing > 5
        } else {
            held.position < 0.5 && held.position + SPEED >= 0.5
        };
        asks.then_some((held.item.as_str(), self.processing == 6))
    }
}

/// What emptying an item gives (`GenericItemEmptying`): a fluid and how much, and what is left
/// of the item, if anything, its count and chance not rolled yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Emptying {
    pub fluid: Fluid,
    pub amount: u32,
    pub leftover: Option<Output>,
}

/// `GenericItemEmptying.emptyItem`: a potion's quarter bucket leaving its glass bottle
/// (`PotionFluidHandler.emptyPotion`), a `create:emptying` recipe for the item (`recipes`, by
/// item, or by the stack's whole name), else a filled bucket's worth leaving the bucket. `item`
/// is a stack's name.
pub fn contents(item: &str, recipes: &[(String, Emptying)]) -> Option<Emptying> {
    if let Some(fluid) = crate::tank::potion_fluid(item) {
        return Some(Emptying {
            fluid,
            amount: crate::spout::BOTTLE,
            leftover: Some(Output::one("minecraft:glass_bottle")),
        });
    }
    let whole = item;
    let item = crate::arm::item_id(item);
    if let Some((_, e)) = recipes.iter().find(|(i, _)| i == item || i == whole) {
        return Some(e.clone());
    }
    Fluid::of_bucket(item).map(|fluid| Emptying {
        fluid,
        amount: BUCKET,
        leftover: Some(Output::one("minecraft:bucket")),
    })
}

/// `tryInsertingFromSide`: `count` of `item` coming in travelling toward `side`. Only while the
/// drain holds nothing; of a stack that can be emptied it takes one. How many it took.
pub fn insert(
    d: &mut Drain,
    item: &str,
    count: u8,
    side: Dir,
    recipes: &[(String, Emptying)],
) -> u8 {
    if d.held.is_some() || count == 0 {
        return 0;
    }
    let taken = if count > 1 && contents(item, recipes).is_some() {
        1
    } else {
        count
    };
    let position = if side.axis() == crate::kinetics::Axis::Y {
        0.5
    } else {
        0.0
    };
    d.held = Some(Held {
        item: item.to_owned(),
        count: taken,
        position,
        prev: position,
        from: side,
    });
    taken
}

/// `ItemDrainItemHandler.extractItem`: up to `amount` of the held stack, wherever it is on its way.
/// How many came out.
pub fn extract(d: &mut Drain, amount: u32) -> u32 {
    let Some(held) = d.held.as_mut() else {
        return 0;
    };
    let taken = amount.min(u32::from(held.count)) as u8;
    held.count -= taken;
    if held.count == 0 {
        d.held = None;
    }
    u32::from(taken)
}

/// What a tick did that the world must know of.
#[derive(Clone, Debug, PartialEq)]
pub enum Tick {
    /// Nothing to tell (it moved, or waits).
    Idle,
    /// The held item was emptied into the tank (`notifyUpdate`).
    Emptied,
    /// The stack reached the far side: hand it on that way, or throw it off.
    Out(Dir),
}

/// `tick` and `continueProcessing` on the server. `next` is a random number in 0..1, asked for
/// what is left of an emptied item (`EmptyingRecipe.rollResults`).
pub fn tick(d: &mut Drain, recipes: &[(String, Emptying)], next: impl FnMut() -> f32) -> Tick {
    let Some(held) = d.held.as_mut() else {
        d.processing = 0;
        return Tick::Idle;
    };
    if d.processing > 0 {
        held.prev = 0.5;
        d.processing -= 1;
        if d.processing < 5 {
            return Tick::Idle;
        }
        let Some(e) = contents(&held.item, recipes) else {
            d.processing = 0;
            return Tick::Idle;
        };
        d.pouring = Some(e.fluid);
        let room = d
            .fluid
            .is_none_or(|(f, n)| f == e.fluid && n + e.amount <= CAPACITY);
        if d.processing > 5 {
            if !room {
                d.processing = FILLING_TIME;
            }
            return Tick::Idle;
        }
        // continueProcessing only simulates capacity while processingTicks > 5.
        // At 5 it consumes the item and executes a (possibly partial) tank fill.
        match d.fluid {
            None => d.fluid = Some((e.fluid, e.amount.min(CAPACITY))),
            Some((fluid, amount)) if fluid == e.fluid => {
                d.fluid = Some((fluid, amount.saturating_add(e.amount).min(CAPACITY)));
            }
            Some(_) => {}
        }
        match e.leftover.and_then(|left| left.rolled(next)) {
            Some((left, count)) => {
                held.item = left;
                held.count = count;
            }
            None => d.held = None,
        }
        return Tick::Emptied;
    }
    held.prev = held.position;
    held.position += SPEED;
    if held.position > 1.0 {
        held.position = 1.0;
        return Tick::Out(held.from);
    }
    if held.prev < 0.5 && held.position >= 0.5 {
        if contents(&held.item, recipes).is_none() {
            return Tick::Idle;
        }
        held.position = 0.5;
        d.processing = FILLING_TIME;
    }
    Tick::Idle
}

/// The fluid running out of the held item and how many ticks of its cycle are left, while the
/// cycle counts down to the item's change (`ItemDrainRenderer`).
pub fn running_out(d: &Drain) -> Option<(Fluid, i32)> {
    d.held.as_ref()?;
    if !(6..FILLING_TIME).contains(&d.processing) {
        return None;
    }
    Some((d.pouring?, d.processing))
}

/// Drained by a pump: up to `amount`.
pub fn drain(d: &mut Drain, amount: u32) -> Option<(Fluid, u32)> {
    crate::fluid_handler::drain_tank(&mut d.fluid, None, amount)
}

/// Whether the drain's stack moves this tick (clients draw it each frame).
pub fn moving(d: &Drain) -> bool {
    d.held
        .as_ref()
        .is_some_and(|h| h.position != h.prev || d.processing > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upright_stack_on_a_drain_faces_the_camera() {
        // Unrolled, its front (+z turned by the angle) points at a camera on each side.
        let near = |a: f32, b: f32| ((a - b).rem_euclid(360.0) - 180.0).abs() > 179.99;
        assert!(near(facing_turn([0.0, 0.0, -2.0], Axis::X, 0.0), 180.0));
        assert!(near(facing_turn([0.0, 0.0, 2.0], Axis::X, 0.0), 0.0));
        assert!(near(facing_turn([2.0, 0.0, 0.0], Axis::Z, 0.0), 90.0));
        // In the middle it is upside down, and its pose mirrors z or x with it.
        assert!(near(facing_turn([0.0, 0.0, 2.0], Axis::Z, 180.0), 180.0));
        assert!(near(facing_turn([2.0, 0.0, 0.0], Axis::X, 180.0), -90.0));
    }

    #[test]
    fn the_stream_runs_while_the_cycle_counts_down_and_not_while_it_waits() {
        let mut d = Drain::default();
        assert_eq!(insert(&mut d, "minecraft:water_bucket", 1, Dir::Up, &[]), 1);
        d.processing = FILLING_TIME;
        assert_eq!(running_out(&d), None);
        tick(&mut d, &[], || 0.0);
        assert_eq!(running_out(&d), Some((Fluid::Water, FILLING_TIME - 1)));
        // No room: the cycle starts over, tick after tick.
        d.fluid = Some((Fluid::Lava, 1));
        tick(&mut d, &[], || 0.0);
        assert_eq!(running_out(&d), None);
        d.fluid = None;
        while d.processing > 5 {
            tick(&mut d, &[], || 0.0);
        }
        assert_eq!(running_out(&d), None);
    }

    fn run(d: &mut Drain, recipes: &[(String, Emptying)], ticks: usize) -> Vec<Tick> {
        (0..ticks)
            .map(|_| tick(d, recipes, || 0.0))
            .filter(|t| *t != Tick::Idle)
            .collect()
    }

    #[test]
    fn drain_and_pump_turns_match_java_capacity_boundary() {
        // Native seed 147: the drain precedes the pump. First emptying is at 79;
        // first transfer at 101, capacity admission at 133, second emptying at 147.
        use crate::fluids::{
            Cell,
            runtime::{Face, Host, Transport},
            transport::Source,
        };
        struct World {
            drain: Drain,
            tank: u32,
            clock: i64,
            kept: u32,
        }
        impl Host for World {
            fn cell(&mut self, p: [i32; 3], _: Dir) -> Cell {
                match p {
                    [0, 0, 0] | [4, 0, 0] => Cell::Tank,
                    [1, 0, 0] | [3, 0, 0] => Cell::Pipe(Dir::East.bit() | Dir::West.bit()),
                    [2, 0, 0] => Cell::Pump(Dir::East),
                    _ => Cell::Solid,
                }
            }
            fn speed(&self, _: [i32; 3]) -> f32 {
                32.
            }
            fn time(&self) -> i64 {
                self.clock
            }
            fn tank_fluids(&mut self, f: Face) -> Vec<Fluid> {
                if f.connected() == [0, 0, 0] {
                    self.drain.fluid.map(|(f, _)| vec![f]).unwrap_or_default()
                } else {
                    Vec::new()
                }
            }
            fn offer(
                &mut self,
                f: Face,
                _: &mut Source,
                n: u32,
                only: Option<Fluid>,
            ) -> Option<(Fluid, u32)> {
                if f.connected() != [0, 0, 0] {
                    return None;
                }
                self.drain
                    .fluid
                    .filter(|(f, _)| only.is_none_or(|wanted| wanted == *f))
                    .map(|(f, k)| (f, k.min(n)))
            }
            fn drain(&mut self, f: Face, _: &mut Source, _: Fluid, n: u32) -> u32 {
                if f.connected() == [0, 0, 0] {
                    super::drain(&mut self.drain, n).map_or(0, |(_, n)| n)
                } else {
                    0
                }
            }
            fn fill(&mut self, f: Face, _: &mut Source, _: Fluid, n: u32, execute: bool) -> u32 {
                if f.connected() != [4, 0, 0] {
                    return 0;
                }
                let n = n.min(8000 - self.tank);
                if execute {
                    self.tank += n;
                }
                n
            }
            fn keep_alive(&mut self, _: Face) {
                self.kept += 1;
            }
            fn filter_passes(&mut self, _: [i32; 3], _: Fluid) -> bool {
                true
            }
        }
        let mut world = World {
            drain: Drain::default(),
            tank: 0,
            clock: 0,
            kept: 0,
        };
        let mut transport = Transport::default();
        for x in 1..=3 {
            transport.register(
                [x, 0, 0],
                world.cell([x, 0, 0], Dir::Down),
                world.speed([x, 0, 0]),
            );
        }
        for clock in 0..225 {
            if clock == 60 || clock == 110 {
                assert_eq!(
                    insert(
                        &mut world.drain,
                        "minecraft:water_bucket",
                        1,
                        Dir::North,
                        &[]
                    ),
                    1
                );
            }
            if let Tick::Out(_) = tick(&mut world.drain, &[], || 0.0) {
                world.drain.held = None;
            }
            world.clock = clock;
            transport.prepare(&mut world);
            for x in 1..=3 {
                transport.tick_pipe(&mut world, [x, 0, 0]);
            }
            let tank = world.tank;
            let amount = world.drain.fluid.map_or(0, |(_, n)| n);
            let completed = clock + 1;
            match completed {
                79 | 100 => assert_eq!((amount, tank), (1000, 0)),
                101 => assert_eq!((amount, tank), (984, 16)),
                132 => assert_eq!((amount, tank, world.drain.processing), (488, 512, 20)),
                133 => assert_eq!((amount, tank, world.drain.processing), (472, 528, 19)),
                147 => {
                    assert_eq!((amount, tank, world.drain.processing), (1248, 752, 5));
                    assert_eq!(world.drain.held.as_ref().unwrap().item, "minecraft:bucket");
                }
                _ => {}
            }
        }
    }

    #[test]
    fn final_emptying_turn_consumes_item_even_if_capacity_changed() {
        let mut d = Drain::default();
        insert(&mut d, "minecraft:water_bucket", 1, Dir::North, &[]);
        d.processing = 6;
        d.fluid = Some((Fluid::Water, 1490));
        assert_eq!(tick(&mut d, &[], || 0.0), Tick::Emptied);
        assert_eq!(d.processing, 5);
        assert_eq!(d.fluid, Some((Fluid::Water, 1500)));
        assert_eq!(d.held.unwrap().item, "minecraft:bucket");
    }

    #[test]
    fn a_bucket_crosses_is_emptied_in_the_middle_and_leaves() {
        let mut d = Drain::default();
        assert_eq!(
            insert(&mut d, "minecraft:water_bucket", 2, Dir::East, &[]),
            1
        );
        assert_eq!(insert(&mut d, "minecraft:stone", 1, Dir::East, &[]), 0);
        // Four ticks to the middle, the 20-tick cycle emptying at its 5th-last.
        let events = run(&mut d, &[], 4 + 15);
        assert_eq!(events, vec![Tick::Emptied]);
        assert_eq!(d.fluid, Some((Fluid::Water, 1000)));
        assert_eq!(d.held.as_ref().unwrap().item, "minecraft:bucket");
        assert_eq!(d.held.as_ref().unwrap().position, 0.5);
        // The cycle's end, then four more ticks to the far side.
        let events = run(&mut d, &[], 5 + 5);
        assert_eq!(events, vec![Tick::Out(Dir::East)]);
    }

    #[test]
    fn it_waits_for_room_and_passes_other_items() {
        let mut d = Drain {
            fluid: Some((Fluid::Water, 1000)),
            ..Drain::default()
        };
        insert(&mut d, "minecraft:water_bucket", 1, Dir::North, &[]);
        assert!(run(&mut d, &[], 200).is_empty(), "no room: it waits");
        assert_eq!(drain(&mut d, 600), Some((Fluid::Water, 600)));
        assert_eq!(run(&mut d, &[], 40)[0], Tick::Emptied);
        let mut d = Drain::default();
        insert(&mut d, "minecraft:stone", 5, Dir::West, &[]);
        assert_eq!(d.held.as_ref().unwrap().count, 5);
        assert_eq!(run(&mut d, &[], 9), vec![Tick::Out(Dir::West)]);
    }

    #[test]
    fn an_item_is_asked_for_only_as_it_is_emptied() {
        let mut d = Drain::default();
        assert_eq!(d.asks(), None);
        insert(&mut d, "minecraft:water_bucket", 1, Dir::East, &[]);
        let mut asked = Vec::new();
        for t in 0..40 {
            if let Some((item, empties)) = d.asks() {
                asked.push((t, item.to_owned(), empties));
            }
            if tick(&mut d, &[], || 0.0) == Tick::Emptied {
                break;
            }
        }
        // As it comes to the middle, then every tick of the cycle, the last of which empties it.
        let ticks: Vec<_> = asked.iter().map(|(t, _, _)| *t).collect();
        assert_eq!(ticks, (3..=18).collect::<Vec<_>>());
        assert!(asked.iter().all(|(t, _, empties)| *empties == (*t == 18)));
        assert!(asked.iter().all(|(_, i, _)| i == "minecraft:water_bucket"));
    }

    #[test]
    fn honey_bottles_empty_by_their_recipe() {
        // data/create/recipe/emptying/honey_bottle.json
        let recipes = vec![(
            "minecraft:honey_bottle".to_owned(),
            Emptying {
                fluid: Fluid::Honey,
                amount: 250,
                leftover: Some(Output::one("minecraft:glass_bottle")),
            },
        )];
        let mut d = Drain::default();
        assert_eq!(
            insert(&mut d, "minecraft:honey_bottle", 7, Dir::South, &recipes),
            1
        );
        assert_eq!(run(&mut d, &recipes, 30)[0], Tick::Emptied);
        assert_eq!(d.fluid, Some((Fluid::Honey, 250)));
        assert_eq!(d.held.as_ref().unwrap().item, "minecraft:glass_bottle");
    }

    /// `ItemDrainBlockEntity.continueProcessing` keeps what `EmptyingRecipe.rollResults` gives,
    /// its whole count, and nothing when it gives nothing.
    #[test]
    fn what_is_left_of_an_emptied_item_is_rolled() {
        for (roll, left) in [(0.5, Some(4)), (0.51, None)] {
            let recipes = vec![(
                "a".to_owned(),
                Emptying {
                    fluid: Fluid::Honey,
                    amount: 250,
                    leftover: Some(Output {
                        count: 4,
                        chance: 0.5,
                        ..Output::one("b")
                    }),
                },
            )];
            let mut d = Drain::default();
            insert(&mut d, "a", 1, Dir::South, &recipes);
            while tick(&mut d, &recipes, || roll) != Tick::Emptied {}
            assert_eq!(d.fluid, Some((Fluid::Honey, 250)));
            let held = d.held.map(|h| (h.item, h.count));
            assert_eq!(held, left.map(|n| ("b".to_owned(), n)));
        }
    }
}
