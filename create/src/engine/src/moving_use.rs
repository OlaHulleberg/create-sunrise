//! A player's click on a block of a moving structure (`MovingInteractionBehaviour`) for the
//! blocks `AllInteractionBehaviours` registers a `SimpleBlockMovingInteraction` on: a lever
//! (`LeverMovingInteraction`), the wooden doors (`DoorMovingInteraction`: Create's sliding doors
//! are in the tag), and the wooden trapdoors and fence gates (both `TrapdoorMovingInteraction`).
//! The click cycles the block's `powered` or `open` in the structure and plays the sound at the
//! player; doors and trapdoors change the structure's collision (`updateColliders`).
//!
//! The other behaviours Create registers on its own blocks are here too: contraption controls
//! (`ContraptionControlsMovingInteraction`), a deployer's (`DeployerMovingInteraction`) and a
//! depot's (`MountedDepotInteractionBehaviour`). A seat takes the click before any of them
//! (`AbstractContraptionEntity.handlePlayerInteraction`), unless a wrench is in hand.

/// A block of the structure as the rule reads it: its id and its state's properties.
#[derive(Clone, Copy, Debug)]
pub struct Moving<'a> {
    pub name: &'a str,
    pub props: &'a [(String, String)],
}

impl Moving<'_> {
    fn prop(&self, key: &str) -> Option<&str> {
        self.props
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn flag(&self, key: &str) -> Option<bool> {
        self.prop(key).map(|v| v == "true")
    }
}

/// The behaviour a block has (`MovingInteractionBehaviour.REGISTRY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Simple {
    Lever,
    Door,
    Trapdoor,
}

/// `AllInteractionBehaviours.registerDefaults`: the lever by its block, then the
/// `#minecraft:wooden_doors`, `#minecraft:wooden_trapdoors` and `#minecraft:fence_gates` tags.
pub fn simple(name: &str, in_tag: impl Fn(&str) -> bool) -> Option<Simple> {
    if name == "minecraft:lever" {
        return Some(Simple::Lever);
    }
    if in_tag("minecraft:wooden_doors") {
        return Some(Simple::Door);
    }
    if in_tag("minecraft:wooden_trapdoors") || in_tag("minecraft:fence_gates") {
        return Some(Simple::Trapdoor);
    }
    None
}

/// A block's `MovingInteractionBehaviour` (`Contraption.interactors`), which
/// `AbstractContraptionEntity.handlePlayerInteraction` asks before its mounted storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interactor {
    Simple(Simple),
    Controls,
    Deployer,
    Depot,
}

/// The behaviour of the block `name` (`block` when it is Create's): Create's own blocks by their
/// registration (`AllBlocks`: `interactionBehaviour`), then [`simple`]'s.
pub fn interactor(
    name: &str,
    block: Option<crate::Block>,
    in_tag: impl Fn(&str) -> bool,
) -> Option<Interactor> {
    match block {
        Some(crate::Block::ContraptionControls) => Some(Interactor::Controls),
        Some(crate::Block::Deployer) => Some(Interactor::Deployer),
        Some(crate::Block::Depot) => Some(Interactor::Depot),
        _ => simple(name, in_tag).map(Interactor::Simple),
    }
}

/// What `DeployerMovingInteraction` does with a click on a riding deployer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeployerClick {
    /// A wrench: its mode turns over (`Mode` in its data).
    Mode(crate::deployer::Mode),
    /// Anything else, an empty hand too: the player's stack and the deployer's swap.
    Swap,
}

/// `DeployerMovingInteraction.handlePlayerInteraction` for a deployer in `mode`.
pub fn deployer_click(wrench: bool, mode: crate::deployer::Mode) -> DeployerClick {
    use crate::deployer::Mode;
    if wrench {
        DeployerClick::Mode(if mode == Mode::Punch {
            Mode::Use
        } else {
            Mode::Punch
        })
    } else {
        DeployerClick::Swap
    }
}

/// `MountedDepotInteractionBehaviour`: the depot's stack and the player's swap, unless both are
/// empty (a click that changes nothing, still handled).
pub fn depot_swaps(depot_empty: bool, hand_empty: bool) -> bool {
    !(depot_empty && hand_empty)
}

/// `AllSoundEvents.DEPOT_PLOP` (`ITEM_FRAME_ADD_ITEM` at .25 and 1.25), played at the depot's
/// block where it is now.
pub const DEPOT_PLOP: (&str, f32, f32) = ("minecraft:entity.item_frame.add_item", 0.25, 1.25);

/// A sound's pitch: as given, or `random.nextFloat() * 0.1 + 0.9`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pitch {
    Fixed(f32),
    Random,
}

impl Pitch {
    /// The pitch with `roll` the side's `nextFloat()` (0 to 1).
    pub fn value(self, roll: f32) -> f32 {
        match self {
            Pitch::Fixed(p) => p,
            Pitch::Random => roll * 0.1 + 0.9,
        }
    }
}

/// A client's click on a block of a moving structure other than contraption controls, whose
/// button it presses itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClientClick {
    /// The item in hand has a use of its own on moving structures.
    pub item_use: bool,
    pub seat: bool,
    pub wrench: bool,
    /// The player rides something.
    pub rides: bool,
    /// Another mod's interaction is on the block.
    pub addon: bool,
    pub kind: Option<Interactor>,
    /// The block's [`Simple`] click changes it.
    pub changes: bool,
    /// It is carried storage that takes a click.
    pub opens: bool,
}

/// A click a client sends to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sent {
    /// As it is.
    Plain,
    /// The client plays the block's own sound at once.
    Heard,
    /// The item's use may take the click, so the server plays the block's sound to this player
    /// too should it not.
    Unheard,
}

impl ClientClick {
    /// `AbstractContraptionEntity.handlePlayerInteraction` on the client: how the click goes to
    /// the server, None for one that does nothing.
    pub fn sent(self) -> Option<Sent> {
        if self.item_use {
            return Some(Sent::Unheard);
        }
        if seat_takes(self.seat, self.wrench) {
            return (!self.rides).then_some(Sent::Plain);
        }
        if self.addon {
            return Some(Sent::Plain);
        }
        match self.kind {
            Some(Interactor::Simple(_)) => self.changes.then_some(Sent::Heard),
            Some(Interactor::Deployer | Interactor::Depot) => Some(Sent::Plain),
            Some(Interactor::Controls) => None,
            None => self.opens.then_some(Sent::Plain),
        }
    }
}

/// `SimpleBlockMovingInteraction.playSound`'s volume, at the player's block.
pub const VOLUME: f32 = 0.3;

/// A block's flag set anew, by its offset in the structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flip {
    pub at: [i32; 3],
    pub property: &'static str,
    pub value: bool,
}

/// What a click does: the flags it sets, the sound it plays and whether the structure's
/// collision changes. None when the block stays as it was (`handlePlayerInteraction` false).
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub flips: Vec<Flip>,
    pub sound: Option<(&'static str, Pitch)>,
    pub colliders: bool,
}

/// Create's sliding doors (`SlidingDoorBlock`, which `DoorMovingInteraction` calls train doors).
const SLIDING: [&str; 5] = [
    "create:andesite_door",
    "create:brass_door",
    "create:copper_door",
    "create:train_door",
    "create:framed_glass_door",
];

fn add(a: [i32; 3], b: [i32; 3]) -> [i32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// `SimpleBlockMovingInteraction.handlePlayerInteraction` for `kind` on the block at `at`,
/// reading the structure's blocks with `block`, which is asked only for blocks next to `at`.
pub fn click<'a>(
    kind: Simple,
    at: [i32; 3],
    block: &dyn Fn([i32; 3]) -> Option<Moving<'a>>,
) -> Option<Outcome> {
    let this = block(at)?;
    match kind {
        Simple::Lever => {
            // `LeverMovingInteraction`.
            let powered = this.flag("powered")?;
            Some(Outcome {
                flips: vec![Flip {
                    at,
                    property: "powered",
                    value: !powered,
                }],
                sound: Some((
                    "minecraft:block.lever.click",
                    Pitch::Fixed(if powered { 0.5 } else { 0.6 }),
                )),
                colliders: false,
            })
        }
        Simple::Trapdoor => {
            // `TrapdoorMovingInteraction`.
            let open = this.flag("open")?;
            let sound = if open {
                "minecraft:block.wooden_trapdoor.close"
            } else {
                "minecraft:block.wooden_trapdoor.open"
            };
            Some(Outcome {
                flips: vec![Flip {
                    at,
                    property: "open",
                    value: !open,
                }],
                sound: Some((sound, Pitch::Random)),
                colliders: true,
            })
        }
        Simple::Door => {
            let mut flips = Vec::new();
            let sound = door(at, true, block, &mut flips)?;
            Some(Outcome {
                flips,
                sound: sound.map(|s| (s, Pitch::Random)),
                colliders: true,
            })
        }
    }
}

/// `DoorMovingInteraction.handle`: the door and its other half open or close; a sliding door's
/// double door goes with it (`handlePlayerInteraction(null, ...)`: no sound, no further double).
/// None for a block that isn't a door; else the sound, when the player's click plays one.
fn door<'a>(
    at: [i32; 3],
    player: bool,
    block: &dyn Fn([i32; 3]) -> Option<Moving<'a>>,
    flips: &mut Vec<Flip>,
) -> Option<Option<&'static str>> {
    let this = block(at)?;
    let open = this.flag("open")?;
    let upper = this.prop("half")? == "upper";
    let train = SLIDING.contains(&this.name);
    let sound = match (open, train) {
        (true, true) => None,
        (true, false) => Some("minecraft:block.wooden_door.close"),
        (false, true) => Some("minecraft:block.iron_door.open"),
        (false, false) => Some("minecraft:block.wooden_door.open"),
    };
    let other = add(at, [0, if upper { -1 } else { 1 }, 0]);
    if let Some(o) = block(other)
        && let Some(v) = o.flag("open")
    {
        flips.push(Flip {
            at: other,
            property: "open",
            value: !v,
        });
    }
    flips.push(Flip {
        at,
        property: "open",
        value: !open,
    });
    if !player {
        return Some(None);
    }
    if train && let (Some(facing), Some(hinge)) = (this.prop("facing"), this.prop("hinge")) {
        // `pos.relative(hinge == LEFT ? facing.getClockWise() : facing.getCounterClockWise())`.
        let side = horizontal_turn(facing, hinge == "left");
        let pair = side.map(|o| add(at, o));
        if let Some(pair) = pair
            && let Some(d) = block(pair)
            && is_double(&this, !open, &d)
        {
            door(pair, false, block, flips);
        }
    }
    Some(sound)
}

/// `SlidingDoorBlock.isDoubleDoor(state, hinge, facing, other)` with this door already turned to
/// `open`: the same block, the other hinge, the same facing and half, and not as open.
fn is_double(this: &Moving<'_>, open: bool, other: &Moving<'_>) -> bool {
    other.name == this.name
        && other.prop("hinge") != this.prop("hinge")
        && other.prop("facing") == this.prop("facing")
        && other.flag("open") != Some(open)
        && other.prop("half") == this.prop("half")
}

/// The offset clockwise (or counterclockwise) of a horizontal facing, seen from above.
fn horizontal_turn(facing: &str, clockwise: bool) -> Option<[i32; 3]> {
    const ORDER: [(&str, [i32; 3]); 4] = [
        ("north", [0, 0, -1]),
        ("east", [1, 0, 0]),
        ("south", [0, 0, 1]),
        ("west", [-1, 0, 0]),
    ];
    let i = ORDER.iter().position(|(n, _)| *n == facing)?;
    let j = (if clockwise { i + 1 } else { i + 3 }) % 4;
    Some(ORDER[j].1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Blocks = HashMap<[i32; 3], (&'static str, Vec<(String, String)>)>;

    fn props(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn run(kind: Simple, at: [i32; 3], blocks: &Blocks) -> Option<Outcome> {
        let read = |p: [i32; 3]| {
            blocks.get(&p).map(|(n, pr)| Moving {
                name: n,
                props: pr.as_slice(),
            })
        };
        click(kind, at, &read)
    }

    #[test]
    fn a_client_sends_every_click_of_an_item_with_a_use_and_leaves_the_sound() {
        let lever = ClientClick {
            kind: Some(Interactor::Simple(Simple::Lever)),
            changes: true,
            ..ClientClick::default()
        };
        let seat = ClientClick {
            seat: true,
            ..ClientClick::default()
        };
        let blocks = [
            (ClientClick::default(), None),
            (lever, Some(Sent::Heard)),
            (
                ClientClick {
                    changes: false,
                    ..lever
                },
                None,
            ),
            (seat, Some(Sent::Plain)),
            (
                ClientClick {
                    rides: true,
                    ..seat
                },
                None,
            ),
            (
                ClientClick {
                    wrench: true,
                    ..seat
                },
                None,
            ),
            (
                ClientClick {
                    addon: true,
                    ..lever
                },
                Some(Sent::Plain),
            ),
            (
                ClientClick {
                    kind: Some(Interactor::Deployer),
                    ..ClientClick::default()
                },
                Some(Sent::Plain),
            ),
            (
                ClientClick {
                    opens: true,
                    ..ClientClick::default()
                },
                Some(Sent::Plain),
            ),
        ];
        for (click, sent) in blocks {
            assert_eq!(click.sent(), sent, "{click:?}");
            let with_item = ClientClick {
                item_use: true,
                ..click
            };
            assert_eq!(with_item.sent(), Some(Sent::Unheard), "{click:?}");
        }
    }

    #[test]
    fn create_blocks_take_their_own_behaviours_first() {
        use crate::Block;
        let none = |_: &str| false;
        assert_eq!(
            interactor("create:deployer", Some(Block::Deployer), none),
            Some(Interactor::Deployer)
        );
        assert_eq!(
            interactor("create:depot", Some(Block::Depot), none),
            Some(Interactor::Depot)
        );
        assert_eq!(
            interactor(
                "create:contraption_controls",
                Some(Block::ContraptionControls),
                none
            ),
            Some(Interactor::Controls)
        );
        assert_eq!(
            interactor("minecraft:lever", None, none),
            Some(Interactor::Simple(Simple::Lever))
        );
        assert_eq!(interactor("minecraft:chest", None, none), None);
    }

    #[test]
    fn a_wrench_turns_a_deployer_over_and_anything_else_swaps() {
        use crate::deployer::Mode;
        assert_eq!(
            deployer_click(true, Mode::Use),
            DeployerClick::Mode(Mode::Punch)
        );
        assert_eq!(
            deployer_click(true, Mode::Punch),
            DeployerClick::Mode(Mode::Use)
        );
        assert_eq!(deployer_click(false, Mode::Punch), DeployerClick::Swap);
    }

    #[test]
    fn a_depot_swaps_unless_both_are_empty() {
        assert!(!depot_swaps(true, true));
        assert!(depot_swaps(false, true));
        assert!(depot_swaps(true, false));
        assert!(depot_swaps(false, false));
    }

    #[test]
    fn registry_follows_all_interaction_behaviours() {
        assert_eq!(simple("minecraft:lever", |_| false), Some(Simple::Lever));
        assert_eq!(
            simple("create:train_door", |t| t == "minecraft:wooden_doors"),
            Some(Simple::Door)
        );
        assert_eq!(
            simple("minecraft:oak_fence_gate", |t| t == "minecraft:fence_gates"),
            Some(Simple::Trapdoor)
        );
        assert_eq!(simple("minecraft:iron_door", |_| false), None);
    }

    #[test]
    fn a_lever_clicks_lower_when_powered() {
        let mut b = HashMap::new();
        b.insert(
            [0, 0, 0],
            ("minecraft:lever", props(&[("powered", "true")])),
        );
        let o = run(Simple::Lever, [0, 0, 0], &b).unwrap();
        assert_eq!(
            o.flips,
            vec![Flip {
                at: [0, 0, 0],
                property: "powered",
                value: false
            }]
        );
        assert_eq!(
            o.sound,
            Some(("minecraft:block.lever.click", Pitch::Fixed(0.5)))
        );
        assert!(!o.colliders);
        b.insert(
            [0, 0, 0],
            ("minecraft:lever", props(&[("powered", "false")])),
        );
        let o = run(Simple::Lever, [0, 0, 0], &b).unwrap();
        assert_eq!(o.sound.unwrap().1, Pitch::Fixed(0.6));
    }

    #[test]
    fn a_door_opens_with_its_other_half() {
        let mut b = HashMap::new();
        let door = |half: &str| {
            props(&[
                ("facing", "north"),
                ("half", half),
                ("hinge", "left"),
                ("open", "false"),
            ])
        };
        b.insert([0, 0, 0], ("minecraft:oak_door", door("lower")));
        b.insert([0, 1, 0], ("minecraft:oak_door", door("upper")));
        let o = run(Simple::Door, [0, 1, 0], &b).unwrap();
        assert_eq!(o.flips.len(), 2);
        assert!(o.flips.iter().all(|f| f.value && f.property == "open"));
        assert_eq!(
            o.sound,
            Some(("minecraft:block.wooden_door.open", Pitch::Random))
        );
        assert!(o.colliders);
    }

    #[test]
    fn a_sliding_door_takes_its_double_and_closes_silently() {
        let mut b = HashMap::new();
        let door = |half: &str, hinge: &str, open: &str| {
            props(&[
                ("facing", "north"),
                ("half", half),
                ("hinge", hinge),
                ("open", open),
            ])
        };
        // Facing north with a left hinge, the double stands clockwise: east.
        for (x, hinge) in [(0, "left"), (1, "right")] {
            b.insert(
                [x, 0, 0],
                ("create:train_door", door("lower", hinge, "false")),
            );
            b.insert(
                [x, 1, 0],
                ("create:train_door", door("upper", hinge, "false")),
            );
        }
        let o = run(Simple::Door, [0, 0, 0], &b).unwrap();
        let mut at: Vec<[i32; 3]> = o.flips.iter().map(|f| f.at).collect();
        at.sort_unstable();
        assert_eq!(at, vec![[0, 0, 0], [0, 1, 0], [1, 0, 0], [1, 1, 0]]);
        assert_eq!(
            o.sound,
            Some(("minecraft:block.iron_door.open", Pitch::Random))
        );
        for p in [[0, 0, 0], [0, 1, 0], [1, 0, 0], [1, 1, 0]] {
            b.get_mut(&p).unwrap().1 = door(
                if p[1] == 0 { "lower" } else { "upper" },
                if p[0] == 0 { "left" } else { "right" },
                "true",
            );
        }
        let o = run(Simple::Door, [0, 0, 0], &b).unwrap();
        assert_eq!(o.sound, None);
        assert_eq!(o.flips.len(), 4);
    }

    /// The glue gives `click` only the 3×3×3 blocks around the clicked one: every block a click
    /// reads is among them, and the outcome is the same as with the whole structure.
    #[test]
    fn a_click_reads_only_the_blocks_next_to_it() {
        let door = |half: &str, hinge: &str| {
            props(&[
                ("facing", "north"),
                ("half", half),
                ("hinge", hinge),
                ("open", "false"),
            ])
        };
        let mut b: Blocks = HashMap::new();
        for x in -3..=3 {
            for z in -3..=3 {
                b.insert([x, -1, z], ("minecraft:oak_planks", Vec::new()));
            }
        }
        for (x, hinge) in [(0, "left"), (1, "right")] {
            b.insert([x, 0, 0], ("create:train_door", door("lower", hinge)));
            b.insert([x, 1, 0], ("create:train_door", door("upper", hinge)));
        }
        b.insert(
            [0, 0, 2],
            ("minecraft:lever", props(&[("powered", "false")])),
        );
        let trapdoor = props(&[("open", "false")]);
        b.insert([2, 0, 2], ("minecraft:oak_trapdoor", trapdoor));
        let cases = [
            (Simple::Door, [0, 0, 0]),
            (Simple::Door, [1, 1, 0]),
            (Simple::Lever, [0, 0, 2]),
            (Simple::Trapdoor, [2, 0, 2]),
        ];
        for (kind, at) in cases {
            let near = |p: [i32; 3]| (0..3).all(|i| (p[i] - at[i]).abs() <= 1);
            let asked = std::cell::RefCell::new(Vec::new());
            let read = |p: [i32; 3]| {
                asked.borrow_mut().push(p);
                b.get(&p).map(|(n, pr)| Moving {
                    name: n,
                    props: pr.as_slice(),
                })
            };
            let whole = click(kind, at, &read);
            assert!(asked.borrow().iter().all(|&p| near(p)), "{at:?}: {asked:?}");
            let window: Blocks = b
                .iter()
                .filter(|(p, _)| near(**p))
                .map(|(p, v)| (*p, v.clone()))
                .collect();
            assert!(whole.is_some());
            assert_eq!(run(kind, at, &window), whole);
        }
    }

    #[test]
    fn a_trapdoor_or_gate_cycles_open() {
        let mut b = HashMap::new();
        b.insert(
            [0, 0, 0],
            ("minecraft:oak_fence_gate", props(&[("open", "true")])),
        );
        let o = run(Simple::Trapdoor, [0, 0, 0], &b).unwrap();
        assert!(!o.flips[0].value);
        assert_eq!(
            o.sound,
            Some(("minecraft:block.wooden_trapdoor.close", Pitch::Random))
        );
        assert!(o.colliders);
    }

    #[test]
    fn random_pitch_spans_point_nine_to_one() {
        assert_eq!(Pitch::Random.value(0.0), 0.9);
        assert!((Pitch::Random.value(1.0) - 1.0).abs() < 1e-6);
    }
}

/// `ContraptionHandlerClient.getRayInputs`: where a use click from `eye` along `look` (yaw and
/// pitch, degrees) ends: at `reach`, or as far off as what the crosshair is on (`hit`), a block or
/// an entity. A structure's block before that entity is clicked, one behind it is not.
pub fn ray_target(
    eye: [f64; 3],
    (yaw, pitch): (f32, f32),
    reach: f64,
    hit: Option<[f64; 3]>,
) -> [f64; 3] {
    let (yaw, pitch) = (yaw.to_radians(), pitch.to_radians());
    let look = [
        -yaw.sin() * pitch.cos(),
        -pitch.sin(),
        yaw.cos() * pitch.cos(),
    ];
    let reach = hit.map_or(reach, |p| {
        let d: f64 = (0..3).map(|i| (p[i] - eye[i]).powi(2)).sum();
        d.sqrt().min(reach)
    });
    std::array::from_fn(|i| eye[i] + f64::from(look[i]) * reach)
}

/// `handlePlayerInteraction`: a click on one of the structure's seats (`Contraption.seats`) is the
/// seat's, unless the hand holds a wrench; then the block's behaviour and storage take it.
pub fn seat_takes(seat: bool, wrench: bool) -> bool {
    seat && !wrench
}

/// What a click on a moving seat does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeatClick {
    /// Nothing: the player rides something already, or a player sits there.
    Refused,
    /// The player (or the mob they lead) sits down.
    Sit,
    /// The mob sitting there is let off first (at its passenger position), then the player sits.
    EjectThenSit,
}

/// `handlePlayerInteraction`'s seat branch for a player who `rides` something already, on a seat
/// whose rider is `occupant` (`Some(true)` for a player).
pub fn seat_click(rides: bool, occupant: Option<bool>) -> SeatClick {
    match (rides, occupant) {
        (true, _) | (_, Some(true)) => SeatClick::Refused,
        (false, Some(false)) => SeatClick::EjectThenSit,
        (false, None) => SeatClick::Sit,
    }
}

#[cfg(test)]
mod seat_tests {
    use super::*;

    #[test]
    fn a_click_reaches_as_far_as_what_the_crosshair_is_on() {
        let eye = [1.0, 2.0, 3.0];
        let z = |hit| ray_target(eye, (0.0, 0.0), 4.5, hit)[2];
        assert_eq!(z(None), 7.5);
        assert_eq!(z(Some([1.0, 2.0, 5.0])), 5.0);
        assert_eq!(z(Some([1.0, 2.0, 9.0])), 7.5);
    }

    #[test]
    fn a_wrench_passes_a_seat_click_on_to_the_block() {
        assert!(seat_takes(true, false));
        assert!(!seat_takes(true, true));
        assert!(!seat_takes(false, false));
    }

    #[test]
    fn a_rider_or_a_seated_player_refuses_and_a_seated_mob_gets_off() {
        assert_eq!(seat_click(true, None), SeatClick::Refused);
        assert_eq!(seat_click(false, Some(true)), SeatClick::Refused);
        assert_eq!(seat_click(false, Some(false)), SeatClick::EjectThenSit);
        assert_eq!(seat_click(false, None), SeatClick::Sit);
    }
}
