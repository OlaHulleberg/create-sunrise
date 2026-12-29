//! Create's movement behaviours ("actors") on moving contraptions (`MovementBehaviour`,
//! `MovementContext`, `AbstractContraptionEntity.tickActors`): drills and saws breaking what
//! they pass (`BlockBreakingMovementBehaviour`, `DrillMovementBehaviour`,
//! `SawMovementBehaviour`), harvesters (`HarvesterMovementBehaviour`), ploughs
//! (`PloughMovementBehaviour`), rollers (`RollerMovementBehaviour`), deployers
//! (`DeployerMovementBehaviour`, the glue's fake player), redstone contacts
//! (`ContactMovementBehaviour`), portable storage
//! interfaces (`PortableStorageInterfaceMovement`, with `crate::psi`), lit campfires
//! (`CampfireMovementBehaviour`), bells, dispensers and droppers (with
//! `crate::mounted_dispense`), funnels, basins, blaze burners and sliding doors; a contraption's storage
//! taking what they collect (`MovementBehaviour.collectOrDropItem`,
//! `ItemHandlerHelper.insertItem`); and contraption controls turning kinds of actor off
//! (`ContraptionControlsBlockEntity`, `ContraptionControlsMovement`,
//! `ContraptionControlsMovingInteraction`). Actors tick only while their contraption moves: a
//! stopped contraption has none.

use crate::config::Server;
use crate::kinetics::Dir;

/// The movement behaviours ported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Addon {
        state: u32,
    },
    Drill,
    Saw,
    Harvester,
    Plough,
    Roller,
    /// A deployer (`DeployerMovementBehaviour`): its fake player uses what it holds on, or
    /// punches, each block two ahead of it.
    Deployer,
    /// A redstone contact (`ContactMovementBehaviour`): it powers a stationary contact facing
    /// it as it passes.
    Contact,
    /// A portable storage interface (`fluid`: the fluid one; `identity`: the interface block's
    /// pairing identity, 0 for Create's and its plain aliases, nonzero for a registered one;
    /// `kind`: the storage kind it reaches, [`crate::mounted_fluids::DEFAULT_KIND`] for Create's own).
    Interface {
        fluid: bool,
        identity: u32,
        kind: u32,
    },
    /// A lit campfire (`CampfireMovementBehaviour`): it smokes where it is.
    Campfire {
        soul: bool,
        signal: bool,
    },
    /// A bell (`BellMovementBehaviour`, `HauntedBellMovementBehaviour`): it tolls as it starts,
    /// turns round and stops.
    Bell(Bell),
    /// A dispenser, or a dropper (`DispenserMovementBehaviour`, `DropperMovementBehaviour`): it
    /// fires in each block it reaches.
    Dispenser {
        dropper: bool,
    },
    /// A funnel (`FunnelMovementBehaviour`), but for one on a belt: in each block it reaches it
    /// puts an item down (`extracting`), or picks up those that lie there.
    Funnel {
        brass: bool,
        extracting: bool,
    },
    /// A basin (`BasinMovementBehaviour`): it loses its items once it is upside down.
    Basin,
    /// A blaze burner (`BlazeBurnerMovementBehaviour`), and whether it holds a blaze: it smokes at
    /// rest. No controls turn it off.
    Burner {
        lit: bool,
    },
    /// A sliding door (`SlidingDoorMovementBehaviour`) of a structure without a door control: it
    /// shuts as the structure starts. An elevator's and a train's are not run as actors.
    Door,
    /// A mechanical bearing (`StabilizedBearingMovementBehaviour`): what it does is the cabin's on it
    /// ([`crate::cabin`]). No controls turn it off.
    Bearing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bell {
    Vanilla,
    Desk,
    Peculiar,
    /// It also wakes the souls around each block it reaches, once its recharge is over.
    Haunted,
}

impl Kind {
    /// The actor of a Create block, if it has one (`MovementBehaviour.REGISTRY`).
    pub fn of(block: crate::Block) -> Option<Kind> {
        Some(match block {
            crate::Block::MechanicalDrill => Kind::Drill,
            crate::Block::MechanicalSaw => Kind::Saw,
            crate::Block::MechanicalHarvester => Kind::Harvester,
            crate::Block::MechanicalPlough => Kind::Plough,
            crate::Block::MechanicalRoller => Kind::Roller,
            crate::Block::Deployer => Kind::Deployer,
            crate::Block::RedstoneContact => Kind::Contact,
            crate::Block::PortableStorageInterface => Kind::Interface {
                fluid: false,
                identity: 0,
                kind: crate::mounted_fluids::DEFAULT_KIND,
            },
            crate::Block::PortableFluidInterface => Kind::Interface {
                fluid: true,
                identity: 0,
                kind: crate::mounted_fluids::DEFAULT_KIND,
            },
            crate::Block::DeskBell => Kind::Bell(Bell::Desk),
            crate::Block::PeculiarBell => Kind::Bell(Bell::Peculiar),
            crate::Block::HauntedBell => Kind::Bell(Bell::Haunted),
            crate::Block::AndesiteFunnel => Kind::Funnel {
                brass: false,
                extracting: false,
            },
            crate::Block::BrassFunnel => Kind::Funnel {
                brass: true,
                extracting: false,
            },
            crate::Block::Basin => Kind::Basin,
            crate::Block::BlazeBurner => Kind::Burner { lit: false },
            crate::Block::MechanicalBearing => Kind::Bearing,
            b if crate::dye::is_sliding_door(b) => Kind::Door,
            _ => return None,
        })
    }

    /// The actor of a vanilla block's state (`AllMovementBehaviours`): a lit campfire's, a bell's,
    /// a dispenser's or a dropper's.
    pub fn of_vanilla(name: &str, props: &[(&str, &str)]) -> Option<Kind> {
        let prop = |k: &str| props.iter().any(|(n, v)| *n == k && *v == "true");
        let soul = match name {
            "minecraft:campfire" => false,
            "minecraft:soul_campfire" => true,
            "minecraft:bell" => return Some(Kind::Bell(Bell::Vanilla)),
            "minecraft:dispenser" => return Some(Kind::Dispenser { dropper: false }),
            "minecraft:dropper" => return Some(Kind::Dispenser { dropper: true }),
            _ => return None,
        };
        prop("lit").then_some(Kind::Campfire {
            soul,
            signal: prop("signal_fire"),
        })
    }

    /// `getActiveAreaOffset`: how far ahead of the block's centre along `facing`, its own, it acts.
    pub fn reach(self, facing: Dir) -> f64 {
        match self {
            Kind::Drill | Kind::Saw => 0.65,
            Kind::Harvester | Kind::Plough | Kind::Roller => 0.45,
            Kind::Deployer => 2.0,
            Kind::Contact => 0.65,
            Kind::Interface { .. } => crate::psi::REACH,
            Kind::Funnel { extracting, .. } if extracting && facing != Dir::Up => 0.15,
            Kind::Funnel { .. } => 0.65,
            Kind::Campfire { .. }
            | Kind::Bell(_)
            | Kind::Addon { .. }
            | Kind::Dispenser { .. }
            | Kind::Basin
            | Kind::Burner { .. }
            | Kind::Door
            | Kind::Bearing => 0.0,
        }
    }

    /// The item that turns it off on contraption controls (`canBeDisabledVia`: its block).
    pub fn item(self) -> &'static str {
        match self {
            Kind::Drill => "create:mechanical_drill",
            Kind::Addon { .. } => "",
            Kind::Saw => "create:mechanical_saw",
            Kind::Harvester => "create:mechanical_harvester",
            Kind::Plough => "create:mechanical_plough",
            Kind::Roller => "create:mechanical_roller",
            Kind::Deployer => "create:deployer",
            Kind::Contact => "create:redstone_contact",
            Kind::Interface { fluid: false, .. } => "create:portable_storage_interface",
            Kind::Interface { fluid: true, .. } => "create:portable_fluid_interface",
            Kind::Campfire { soul: false, .. } => "minecraft:campfire",
            Kind::Campfire { soul: true, .. } => "minecraft:soul_campfire",
            Kind::Bell(Bell::Vanilla) => "minecraft:bell",
            Kind::Bell(Bell::Desk) => "create:desk_bell",
            Kind::Bell(Bell::Peculiar) => "create:peculiar_bell",
            Kind::Bell(Bell::Haunted) => "create:haunted_bell",
            Kind::Dispenser { dropper: false } => "minecraft:dispenser",
            Kind::Dispenser { dropper: true } => "minecraft:dropper",
            Kind::Funnel { brass: false, .. } => "create:andesite_funnel",
            Kind::Funnel { brass: true, .. } => "create:brass_funnel",
            Kind::Basin => "create:basin",
            Kind::Burner { .. } => "create:blaze_burner",
            Kind::Door | Kind::Bearing => "",
        }
    }

    /// A `BlockBreakingMovementBehaviour`'s (`ContraptionCollider.isCollidingWithWorld` lets it
    /// into a block it can break).
    pub fn breaks(self) -> bool {
        matches!(self, Kind::Drill | Kind::Saw | Kind::Plough | Kind::Roller)
    }
}

/// `RollerBlockEntity.RollingMode`, its scroll value's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RollingMode {
    #[default]
    TunnelPave,
    StraightFill,
    WideFill,
}

impl RollingMode {
    pub const ALL: [RollingMode; 3] = [
        RollingMode::TunnelPave,
        RollingMode::StraightFill,
        RollingMode::WideFill,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RollingMode::TunnelPave => "tunnel_pave",
            RollingMode::StraightFill => "straight_fill",
            RollingMode::WideFill => "wide_fill",
        }
    }

    pub fn read(v: &str) -> Option<RollingMode> {
        RollingMode::ALL.into_iter().find(|m| m.name() == v)
    }
}

/// What a roller finds where it would pave (`tryFill`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    /// Already its block (`PASS`).
    Same,
    /// May be filled: replaceable, leaves, or without collision and not a portal.
    Open,
    /// Solid, a portal, or not loaded (`FAIL`).
    Blocked,
}

/// `RollerMovementBehaviour.PaveResult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pave {
    Fail,
    Pass,
    Success,
}

/// A roller's block entity settings: its filter (the pave material) and its mode.
pub type RollerSettings = (Filter, RollingMode);

/// What a moving contraption carries besides its blocks (`Contraption.actors`, `superglue`,
/// `disabledActors`, `stalled`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Carried {
    pub actors: Vec<Actor>,
    /// The settings of the rollers it carries, by their block's offset; their actors take them.
    pub rollers: Vec<([i32; 3], RollerSettings)>,
    /// The glue it took, offsets as its blocks.
    pub glue: Vec<crate::glue::Glue>,
    /// The contraption controls blocks it carries, by their block's offset.
    pub controls: Vec<([i32; 3], Controls)>,
    pub disabled: Vec<Filter>,
    pub stalled: bool,
    /// The turn a bearing's actors last ticked at (`ControlledContraptionEntity.prevAngle`).
    pub angle: Option<f64>,
    /// What a save said its actors were in the middle of, by offset, until they are found again
    /// from its blocks.
    pub contexts: Vec<([i32; 3], Context)>,
    /// The ticks for which it hurts nobody yet (`OrientedContraptionEntity.nonDamageTicks`).
    pub spare_ticks: u8,
}

/// `OrientedContraptionEntity.nonDamageTicks` of a structure on a cart or a train as it comes into
/// the world.
pub const SPARE_TICKS: u8 = 10;

impl Carried {
    /// Whether it still hurts nobody in this tick of its own, which counts.
    pub fn spares(&mut self) -> bool {
        self.spare_ticks = self.spare_ticks.saturating_sub(1);
        self.spare_ticks > 0
    }

    /// Its actors, found again, go on where their save left them.
    pub fn resume(&mut self, contexts: &[([i32; 3], Context)]) {
        for (o, c) in contexts {
            if let Some(a) = self.actors.iter_mut().find(|a| a.local == *o) {
                a.resume(c.clone());
            }
        }
    }
}

/// The block a breaker works on (`BreakingPos`, `Progress`, `TicksUntilNextProgress`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Breaking {
    pub pos: [i32; 3],
    pub progress: i32,
    pub ticks_until: i32,
}

/// An actor on a contraption and its `MovementContext`.
#[derive(Clone, Debug, PartialEq)]
pub struct Actor {
    /// Its block in the contraption (as the contraption's blocks are kept).
    pub local: [i32; 3],
    pub kind: Kind,
    pub facing: Dir,
    pub position: Option<[f64; 3]>,
    pub motion: [f64; 3],
    pub relative_motion: [f64; 3],
    /// A turning contraption's rotation this tick (up to three turns about an axis, in degrees,
    /// applied in order, as clients turn its parts; none for a translating one): the relative
    /// motion is the motion turned back (`relativeMotion`).
    pub turns: Turns,
    pub stall: bool,
    pub first_movement: bool,
    pub disabled: bool,
    pub breaking: Option<Breaking>,
    /// `WaitingTicks`, `LastPos`: a falling block broke; it looks there again after 10 ticks.
    pub waiting: Option<(i32, [i32; 3])>,
    /// `BreakerId` (`-NEXT_BREAKER_ID.incrementAndGet()`), for its cracks.
    pub breaker_id: i32,
    /// Its block entity's filter as it started moving (a roller's pave material), and a roller's
    /// mode.
    pub filter: Filter,
    pub mode: RollingMode,
    /// A roller's `ReferencePos`: the block it visited while it breaks what is above it.
    pub reference: Option<[i32; 3]>,
    /// An interface's `WorkingPos`.
    pub interface: crate::psi::Moving,
    /// A deployer's `Timer`: the ticks it has waited, stalled on a block it breaks, since its
    /// last punch.
    pub timer: i32,
    /// The item that turns it off on contraption controls when its block is another mod's,
    /// acting as one of Create's (`canBeDisabledVia`: `new ItemStack(block)`, its own block's
    /// item; empty for a block with no item, which only controls without a filter turn off);
    /// None for Create's own, whose item is its kind's ([`Actor::disabled_via`]).
    pub item: Option<String>,
    /// Another mod's `getActiveAreaOffset`, in the contraption's frame; none for Create's own,
    /// whose offset is its kind's ([`Kind::reach`]).
    pub area: [f64; 3],
    /// On a bearing's structure, the bearing's facing and the degrees turned since the last tick
    /// (`ControlledContraptionEntity.angleDelta`).
    pub axle: Option<(Dir, f64)>,
    /// `StationaryTimer`: the ticks until an actor on the bearing's axis works again.
    pub stationary: i32,
    /// On an elevator, whether it stands at a floor (`ElevatorContraption.arrived`), and whether
    /// this bell has moved since it last tolled.
    pub lift: Option<bool>,
    pub moved: bool,
    /// On a train's carriage, whose actors reach their first block standing still too
    /// (`ignoreMotionForFirstMovement`).
    pub carriage: bool,
    /// An addon's that no controls turn off (`canBeDisabledVia` is null).
    pub always_on: bool,
    /// A basin that has tipped out, or a sliding door that has shut (its data's `Open`): not again.
    pub done: bool,
}

/// A deployer's `Timer` before it punches again.
const PUNCH: i32 = 20;
/// `StationaryTimer` as an actor on the axis worked.
const STATIONARY: i32 = 20;
/// `HauntedBellBlockEntity.RECHARGE_TICKS`.
const RECHARGE: i32 = 65;
/// The most ticks any breaker waits between two hits: beyond the hardest block at the lowest
/// speed. A bound on saved data only.
const LONGEST_WAIT: i32 = 100_000;

/// `MovementContext.writeToNBT`: what an actor is in the middle of, as a save keeps it beside its
/// block, from which the rest is found again.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub position: Option<[f64; 3]>,
    pub motion: [f64; 3],
    pub relative_motion: [f64; 3],
    pub stall: bool,
    pub first_movement: bool,
    pub breaking: Option<Breaking>,
    pub waiting: Option<(i32, [i32; 3])>,
    pub reference: Option<[i32; 3]>,
    pub working: Option<[i32; 3]>,
    pub timer: i32,
    pub stationary: i32,
    pub done: bool,
}

impl Default for Context {
    fn default() -> Self {
        Actor::new([0; 3], Kind::Drill, Dir::North, 0).context()
    }
}

impl Context {
    /// What a save said, held to what an actor can be.
    fn sound(mut self) -> Context {
        let finite = |v: [f64; 3]| v.iter().all(|c| c.is_finite());
        self.position = self.position.filter(|p| finite(*p));
        for v in [&mut self.motion, &mut self.relative_motion] {
            if !finite(*v) {
                *v = [0.0; 3];
            }
        }
        if let Some(b) = &mut self.breaking {
            b.progress = b.progress.clamp(0, 9);
            b.ticks_until = b.ticks_until.clamp(0, LONGEST_WAIT);
        }
        if let Some(w) = &mut self.waiting {
            w.0 = w.0.clamp(0, 10);
        }
        self.timer = self.timer.clamp(0, RECHARGE);
        self.stationary = self.stationary.clamp(0, STATIONARY);
        self
    }
}

impl Actor {
    pub fn context(&self) -> Context {
        Context {
            position: self.position,
            motion: self.motion,
            relative_motion: self.relative_motion,
            stall: self.stall,
            first_movement: self.first_movement,
            breaking: self.breaking,
            waiting: self.waiting,
            reference: self.reference,
            working: self.interface.working,
            timer: self.timer,
            stationary: self.stationary,
            done: self.done,
        }
    }

    /// `MovementContext.readNBT`: it goes on where a save left it. A deployer doesn't: its fake
    /// player isn't saved, and one that comes back breaks nothing.
    pub fn resume(&mut self, saved: Context) {
        let c = saved.sound();
        self.position = c.position;
        self.motion = c.motion;
        self.relative_motion = c.relative_motion;
        self.stall = c.stall && self.kind != Kind::Deployer;
        self.first_movement = c.first_movement;
        self.breaking = c.breaking.filter(|_| self.kind.breaks());
        self.waiting = c.waiting.filter(|_| self.kind.breaks());
        self.reference = c.reference;
        self.interface.working = c.working;
        self.timer = c.timer;
        self.stationary = c.stationary;
        self.done = c.done;
    }

    /// `startMoving` (and `MovementContext`'s defaults: `firstMovement`).
    pub fn new(local: [i32; 3], kind: Kind, facing: Dir, breaker_id: i32) -> Actor {
        Actor {
            local,
            kind,
            facing,
            position: None,
            motion: [0.0; 3],
            relative_motion: [0.0; 3],
            turns: NO_TURNS,
            stall: false,
            first_movement: true,
            disabled: false,
            breaking: None,
            waiting: None,
            breaker_id,
            filter: None,
            mode: RollingMode::TunnelPave,
            reference: None,
            interface: crate::psi::Moving::default(),
            timer: 0,
            item: None,
            area: [0.0; 3],
            axle: None,
            stationary: 0,
            lift: None,
            moved: false,
            carriage: false,
            always_on: false,
            done: false,
        }
    }

    /// The item that turns it off on contraption controls (`canBeDisabledVia`): its block's,
    /// empty when its block has none (an empty `ItemStack`).
    pub fn disabled_via(&self) -> &str {
        self.item.as_deref().unwrap_or(self.kind.item())
    }
}

/// What an actor's tick asks of the world, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    /// `destroyBlockProgress`: the breaker's cracks at a block (0..=9), or none (-1).
    Crack([i32; 3], i32),
    /// The block's hit sound at a quarter volume.
    Hit([i32; 3]),
    /// `destroyBlock`: the block breaks; its drops are collected or dropped.
    Destroy([i32; 3]),
    /// `SawMovementBehaviour.onBlockBroken`: what stood on the block a saw cut at `at` falls
    /// (`TreeCutter.findTree`), `broken` being the block it broke.
    Fell {
        at: [i32; 3],
        broken: crate::tree::Cell,
    },
    /// `HarvesterMovementBehaviour.visitNewPosition` at a block.
    Harvest([i32; 3]),
    /// A roller's `tryFill`: one item its filter passes out of the contraption's storage, and
    /// its block (a slab doubled; air with no filter) set there.
    Pave([i32; 3]),
    /// The plough's hoe used on the top of the block (`useOn`).
    Till([i32; 3]),
    /// A deployer's `visitNewPosition` at a block (`activate`, then `stall` while its fake
    /// player breaks a block).
    Deploy([i32; 3]),
    /// A stalled deployer's `tick`, 20 ticks after its last punch: it punches the block it
    /// breaks again.
    Redeploy,
    /// A moving contact reaches a block (`visitNewPosition`): a redstone contact there facing it
    /// is powered.
    Contact([i32; 3]),
    /// `BellMovementBehaviour.playSound`: the bell tolls in the block it is in.
    Toll([i32; 3], Bell),
    /// `HauntedBellPulser.sendPulse` around a block a haunted bell reached.
    Pulse([i32; 3]),
    /// A stationary contact a moving one powered is left (`deactivateLastVisitedContact`): it
    /// looks at what it faces again a tick later.
    ContactLeft([i32; 3]),
    /// `CampfireMovementBehaviour.tick`: a campfire's smoke (signal smoke for a signal fire)
    /// rising from where it is now.
    Smoke { at: [f64; 3], signal: bool },
    /// `DropperMovementBehaviour.visitNewPosition` in a block.
    Dispense([i32; 3]),
    /// `FunnelMovementBehaviour.extract` in a block.
    PutDown([i32; 3]),
    /// `FunnelMovementBehaviour.succ` in a block.
    PickUp([i32; 3]),
    /// `BasinMovementBehaviour.dump`.
    TipOut,
    /// `BlazeBurnerMovementBehaviour.tick`'s smoke from a burner here.
    BurnerSmoke([f64; 3]),
    /// `SlidingDoorMovementBehaviour.tickOpen` for a door that is to be shut.
    Shut,
    /// `BlockBreakingMovementBehaviour.damageEntities` in the block at `pos`: each entity there
    /// (but items and the contraption's own) is hurt by `damage` (drills, saws, rollers; none
    /// for a plough) and thrown by `boost` (`throwEntity`).
    Entities {
        pos: [i32; 3],
        damage: Option<f32>,
        boost: [f64; 3],
    },
}

/// `damageEntities`' damage at a relative motion of `relative_motion`:
/// `clamp(6 * |motion|^0.4 + 1, 2, 10)`.
pub fn entity_damage(relative_motion: [f64; 3]) -> f32 {
    (6.0 * length(relative_motion).powf(0.4) + 1.0).clamp(2.0, 10.0) as f32
}

/// `throwEntity`'s boost for a contraption moving by `motion`: the motion and a quarter of its
/// length up, shortened to at most 4.
pub fn throw_boost(motion: [f64; 3]) -> [f64; 3] {
    let up = length(motion) / 4.0;
    let b = [motion[0], motion[1] + up, motion[2]];
    let l = length(b);
    if l > 4.0 {
        let k = (l - 4.0) / l;
        return b.map(|v| v - v * k);
    }
    b
}

/// What an actor reads of the world.
pub trait Probe {
    /// `rollerFillDepth`
    fn fill_depth(&self) -> i32 {
        12
    }
    /// `isRedstoneConductor` of the block at `pos`: entities in such a block are not reached.
    fn conductor(&self, pos: [i32; 3]) -> bool {
        let _ = pos;
        false
    }
    /// `canBreak` for this kind of breaker, and the block's hardness when it may.
    fn breakable(&self, kind: Kind, pos: [i32; 3]) -> Option<f32>;
    /// Whether the block is a `FallingBlock` (sand, gravel, concrete powder, anvils...).
    fn falling(&self, pos: [i32; 3]) -> bool;
    /// A saw: what `TreeCutter` reads of the block at `pos`.
    fn tree_cell(&self, pos: [i32; 3]) -> crate::tree::Cell {
        let _ = pos;
        crate::tree::Cell::default()
    }
    /// A saw: whether the block at `pos` is in `minecraft:leaves`.
    fn leaves(&self, pos: [i32; 3]) -> bool {
        let _ = pos;
        false
    }
    /// A roller: how many items the contraption's storage holds that `filter` passes (any item
    /// for none).
    fn material(&self, filter: Option<&crate::filter::Filter>) -> u32 {
        let _ = filter;
        0
    }
    /// A roller: whether `item` is a block's (`BlockItem`); it paves with air for any other.
    fn paves(&self, item: &str) -> bool {
        let _ = item;
        true
    }
    /// A roller: what it finds filling `pos` with `item`'s block (air for none).
    fn fill(&self, pos: [i32; 3], item: Option<&str>) -> Fill {
        let _ = (pos, item);
        Fill::Blocked
    }
    /// A roller: whether `pos` holds `item`'s block, or (`slab`) its slab
    /// (`getStateToPaveWithAsSlab`).
    fn is_pave(&self, pos: [i32; 3], item: &str, slab: bool) -> bool {
        let _ = (pos, item, slab);
        false
    }
    /// A roller: whether `item`'s block is a `FallingBlock`.
    fn pave_falls(&self, item: &str) -> bool {
        let _ = item;
        false
    }
}

fn length(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// `VecHelper.isVecPointingTowards`: the normalized vector within .75 of the direction.
pub fn pointing_towards(v: [f64; 3], d: Dir) -> bool {
    let l = length(v);
    let n = if l < 1.0e-4 {
        [0.0; 3]
    } else {
        v.map(|c| c / l)
    };
    let o = d.offset().map(f64::from);
    length([n[0] - o[0], n[1] - o[1], n[2] - o[2]]) < 0.75
}

/// `MovementContext.getAnimationSpeed` on the server.
pub fn animation_speed(motion: [f64; 3], disabled: bool) -> f32 {
    if disabled {
        return 0.0;
    }
    let length = -length(motion);
    if length.abs() < 1.0 / 512.0 {
        return 0.0;
    }
    (((length * 1000.0 + 100.0 * length.signum()) as i32) / 100 * 100) as f32
}

/// `getBlockBreakingSpeed`: `lower` is 1/128 on a piston, gantry or bearing (1 on a minecart,
/// 2 on a train).
pub fn break_speed(motion: [f64; 3], disabled: bool, lower: f32) -> f32 {
    (animation_speed(motion, disabled).abs() / 500.0).clamp(lower, 16.0)
}

/// The lowest breaking speed of a contraption a block entity controls.
pub const CONTROLLED_LOWER: f32 = 1.0 / 128.0;

/// The lowest breaking speed of the actors `carrier` carries (`getBlockBreakingSpeed`).
pub fn lowest_speed(carrier: crate::deployer::Carrier) -> f32 {
    use crate::deployer::Carrier;
    match carrier {
        Carrier::Controlled => CONTROLLED_LOWER,
        Carrier::Cart { .. } => 1.0,
        Carrier::Carriage { .. } => 2.0,
    }
}

/// Where an actor acts: its block's centre plus its reach along its facing, in the contraption,
/// moved by `translation` (blocks).
pub fn translated_position(a: &Actor, translation: [f64; 3]) -> [f64; 3] {
    let o = a.facing.offset();
    let mut p = [0, 1, 2].map(|i| {
        f64::from(a.local[i]) + 0.5 + f64::from(o[i]) * a.kind.reach(a.facing) + translation[i]
    });
    p = [0, 1, 2].map(|i| p[i] + a.area[i]);
    // The roller's drum works the block two below its own (`subtract(0, 2, 0)`).
    if a.kind == Kind::Roller {
        p[1] -= 2.0;
    }
    p
}

/// `v` turned `deg` degrees about `axis`, counterclockwise looking down the positive axis, as
/// clients turn a contraption's parts.
pub fn turn_vec(v: [f64; 3], axis: crate::kinetics::Axis, deg: f64) -> [f64; 3] {
    use crate::kinetics::Axis;
    let (s, c) = deg.to_radians().sin_cos();
    match axis {
        Axis::X => [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c],
        Axis::Y => [v[0] * c + v[2] * s, v[1], -v[0] * s + v[2] * c],
        Axis::Z => [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]],
    }
}

/// Up to three turns about an axis (degrees), applied first to last.
pub type Turns = [(crate::kinetics::Axis, f64); 3];
/// No turn at all.
pub const NO_TURNS: Turns = [(crate::kinetics::Axis::Y, 0.0); 3];

/// `v` turned by `turns`, first to last.
pub fn turn_all(v: [f64; 3], turns: &Turns) -> [f64; 3] {
    turns
        .iter()
        .fold(v, |v, &(axis, deg)| turn_vec(v, axis, deg))
}

/// `v` turned back from `turns`, last to first.
pub fn unturn(v: [f64; 3], turns: &Turns) -> [f64; 3] {
    turns
        .iter()
        .rev()
        .fold(v, |v, &(axis, deg)| turn_vec(v, axis, -deg))
}

/// `toGlobalVector` for an actor of a turning structure whose block offsets are from its anchor
/// block, that block's centre at `pivot` in the world, turned by `turns` about that centre:
/// where it works.
pub fn posed_position(a: &Actor, pivot: [f64; 3], turns: &Turns) -> [f64; 3] {
    let at = translated_position(a, [0.0; 3]);
    let turned = turn_all([at[0] - 0.5, at[1] - 0.5, at[2] - 0.5], turns);
    [0, 1, 2].map(|i| pivot[i] + turned[i])
}

/// The way `facing` points turned by `turns`: the nearest direction.
pub fn posed_facing(facing: Dir, turns: &Turns) -> Dir {
    let v = turn_all(facing.offset().map(f64::from), turns);
    let k = (0..3)
        .max_by(|&a, &b| v[a].abs().total_cmp(&v[b].abs()))
        .unwrap_or(0);
    let mut n = [0, 0, 0];
    n[k] = if v[k] < 0.0 { -1 } else { 1 };
    Dir::from_offset(n).unwrap_or(facing)
}

/// `SlidingDoorMovementBehaviour.getDoorFacing` of a door facing `facing` at offset `local`,
/// before its structure turned: along its facing's axis, away from the middle of the structure's
/// `blocks`; from its anchor on the axes its bounds are `swept` over
/// (`Contraption.expandBoundsAroundAxis`).
pub fn door_outward(
    facing: Dir,
    local: [i32; 3],
    blocks: &[[i32; 3]],
    swept: Option<crate::kinetics::Axis>,
) -> Dir {
    let axis = facing.axis();
    let k = Dir::ALL
        .into_iter()
        .find(|d| d.axis() == axis && d.positive())
        .and_then(|d| d.offset().iter().position(|v| *v != 0))
        .unwrap_or(0);
    let middle = if swept.is_some_and(|s| s != axis) {
        0.5
    } else {
        let lo = blocks.iter().map(|o| o[k]).min().unwrap_or(local[k]);
        let hi = blocks.iter().map(|o| o[k]).max().unwrap_or(local[k]);
        (f64::from(lo) + f64::from(hi) + 1.0) / 2.0
    };
    let at = f64::from(local[k]) + 0.5 - f64::from(facing.offset()[k]) * 0.45;
    if facing.positive() == (at >= middle) {
        facing
    } else {
        facing.opposite()
    }
}

/// `PortableStorageInterfaceMovement.getCurrentFacingIfValid`: the direction `facing` points
/// turned by `turns`, none when it is more than half a block from the nearest direction.
pub fn facing_if_valid(facing: Dir, turns: &Turns) -> Option<Dir> {
    let v = turn_all(facing.offset().map(f64::from), turns);
    let nearest = posed_facing(facing, turns);
    let n = nearest.offset();
    let off = (0..3)
        .map(|i| (v[i] - f64::from(n[i])).powi(2))
        .sum::<f64>();
    (off <= 0.25).then_some(nearest)
}

/// One turn of `deg` about `axis`.
pub fn one_turn(axis: crate::kinetics::Axis, deg: f64) -> Turns {
    [(axis, deg), NO_TURNS[1], NO_TURNS[2]]
}

/// `toGlobalVector` for an actor of a bearing's structure (its block offset from the bearing at
/// `bearing`) turned `deg` about `axis` through the bearing's centre: where it works.
pub fn turned_position(
    a: &Actor,
    bearing: [i32; 3],
    axis: crate::kinetics::Axis,
    deg: f64,
) -> [f64; 3] {
    posed_position(a, bearing.map(|v| f64::from(v) + 0.5), &one_turn(axis, deg))
}

/// The way `facing` points turned `deg` about `axis`: the nearest direction.
pub fn turned_facing(facing: Dir, axis: crate::kinetics::Axis, deg: f64) -> Dir {
    posed_facing(facing, &one_turn(axis, deg))
}

impl Actor {
    /// Whether contraption controls can turn it off (`canBeDisabledVia` is not null).
    pub fn controllable(&self) -> bool {
        !self.always_on && !matches!(self.kind, Kind::Burner { .. } | Kind::Bearing)
    }

    /// `shouldActorTrigger`: the motion since the last tick; a new block reached, or the first
    /// movement. `AbstractContraptionEntity.shouldActorTrigger` takes the first movement of a
    /// `PortableStorageInterfaceMovement` whatever the motion, so an interface at rest connects.
    fn trigger(&mut self, position: [f64; 3], grid: [i32; 3]) -> bool {
        let Some(previous) = self.position else {
            return false;
        };
        self.motion = [0, 1, 2].map(|i| position[i] - previous[i]);
        // A translating contraption doesn't turn: the relative motion is the motion; a turning
        // one's is turned back into its own frame.
        self.relative_motion = unturn(self.motion, &self.turns);
        previous.map(|v| v.floor() as i32) != grid
            || (self.first_movement
                && (self.carriage
                    || matches!(self.kind, Kind::Interface { .. })
                    || length(self.relative_motion) > 0.0))
            || self.axle_trigger()
    }

    /// `ControlledContraptionEntity.shouldActorTrigger` for an actor on a bearing's axis working
    /// along it, which reaches no new block: it works every 21st tick, as if it moved along the
    /// axis by the share of a turn made.
    fn axle_trigger(&mut self) -> bool {
        let Some((facing, delta)) = self.axle else {
            return false;
        };
        let axis = facing.axis();
        let along = [
            crate::kinetics::Axis::X,
            crate::kinetics::Axis::Y,
            crate::kinetics::Axis::Z,
        ];
        let off_axis =
            (0..3).any(|i| along[i] != axis && (self.local[i] != 0 || self.area[i] != 0.0));
        if off_axis || (self.kind.reach(self.facing) != 0.0 && self.facing.axis() != axis) {
            return false;
        }
        self.motion = facing.offset().map(|o| f64::from(o) * (delta / 360.0));
        self.relative_motion = self.motion;
        if self.stationary > 0 {
            self.stationary -= 1;
            return false;
        }
        self.stationary = STATIONARY;
        true
    }

    /// `isActive`: not turned off; a drill, saw, plough or harvester not moving away from its
    /// facing either, a roller only while it moves the way it faces.
    pub fn active(&self) -> bool {
        match self.kind {
            Kind::Roller => !self.disabled && pointing_towards(self.relative_motion, self.facing),
            Kind::Drill | Kind::Saw | Kind::Plough | Kind::Harvester => {
                !self.disabled && !pointing_towards(self.relative_motion, self.facing.opposite())
            }
            Kind::Deployer
            | Kind::Contact
            | Kind::Interface { .. }
            | Kind::Campfire { .. }
            | Kind::Bell(_)
            | Kind::Addon { .. }
            | Kind::Dispenser { .. }
            | Kind::Funnel { .. }
            | Kind::Basin => !self.disabled,
            // `mustTickWhileDisabled`; a burner is never turned off.
            Kind::Door | Kind::Burner { .. } | Kind::Bearing => true,
        }
    }

    /// An addon actor's first active tick, and the cell it visits before ticking, if any (none
    /// while it stalls its contraption).
    pub fn tick_addon(&mut self, position: [f64; 3]) -> Option<(bool, Option<[i32; 3]>)> {
        if !self.active() {
            return None;
        }
        let start = self.position.is_none();
        let cell = position.map(|value| value.floor() as i32);
        let visit = !self.stall && self.trigger(position, cell);
        self.position = Some(position);
        if visit {
            self.first_movement = false;
        }
        Some((start, visit.then_some(cell)))
    }

    /// An interface's tick (`PortableStorageInterfaceMovement`): `visitNewPosition` when it
    /// reaches a block, then `tick`, against the stationary interfaces of `world`; `contraption`
    /// is its contraption's key. Returns whether it stalls the contraption.
    pub fn tick_interface(
        &mut self,
        position: [f64; 3],
        world: &mut impl crate::psi::World,
        contraption: [i32; 3],
    ) -> bool {
        let grid = position.map(|v| v.floor() as i32);
        let visit = self.trigger(position, grid);
        self.position = Some(position);
        if !self.active() {
            return false;
        }
        let facing = facing_if_valid(self.facing, &self.turns);
        let Kind::Interface {
            fluid,
            identity,
            kind,
        } = self.kind
        else {
            return false;
        };
        let interface = crate::mounted_fluids::Interface::scoped(fluid, identity, kind);
        if visit {
            self.interface
                .visit(world, contraption, grid, position, facing, interface);
            self.first_movement = false;
        }
        self.stall = self.interface.tick(
            world,
            contraption,
            position,
            self.motion,
            facing,
            interface,
            self.stall,
        );
        self.stall
    }

    /// The item whose block a roller paves with (`getStateToPaveWith`): none for air, as with an
    /// empty filter or a filter item.
    fn pave_item(&self, probe: &impl Probe) -> Option<&str> {
        self.filter
            .as_ref()
            .map(crate::filter::Filter::id)
            .filter(|item| probe.paves(item))
    }

    /// `RollerMovementBehaviour.getPositionsToBreak` (no train under it): in tunnel mode, the
    /// blocks it may break from the one under its drum (only with material to pave it again) to
    /// its own level, not its pave block nor at drum level its slab. `cleared` were broken this
    /// tick.
    fn roller_breaks(
        &self,
        visited: [i32; 3],
        probe: &impl Probe,
        cleared: &[[i32; 3]],
    ) -> Vec<[i32; 3]> {
        let mut out = Vec::new();
        if self.mode != RollingMode::TunnelPave {
            return out;
        }
        let block = self.pave_item(probe);
        let start = if block.is_some() && probe.material(self.filter.as_ref()) > 0 {
            0
        } else {
            1
        };
        for i in start..=2 {
            let target = [visited[0], visited[1] + i, visited[2]];
            if cleared.contains(&target) {
                continue;
            }
            if let Some(item) = block
                && ((i == 0 && probe.is_pave(target, item, false))
                    || (i == 1 && probe.is_pave(target, item, true)))
            {
                continue;
            }
            if probe.breakable(Kind::Roller, target).is_some() {
                out.push(target);
            }
        }
        out
    }

    /// `RollerMovementBehaviour.visitNewPosition`: the hardest block to break holds it (the last
    /// of equals), else it paves.
    fn roller_visit(&mut self, pos: [i32; 3], probe: &impl Probe, effects: &mut Vec<Effect>) {
        let breaks = self.roller_breaks(pos, probe, &[]);
        let mut best: Option<[i32; 3]> = None;
        let mut max = -1.0f32;
        for p in breaks {
            let h = probe.breakable(Kind::Roller, p).unwrap_or(0.0);
            if h < max {
                continue;
            }
            max = h;
            best = Some(p);
        }
        let Some(target) = best else {
            self.pave(pos, probe, effects, &[]);
            return;
        };
        self.reference = Some(pos);
        self.breaking = Some(Breaking {
            pos: target,
            ..Default::default()
        });
        self.stall = true;
    }

    /// `triggerPaver`: in tunnel mode the visited block alone; filling, layer by layer down to
    /// `rollerFillDepth` (the wide fill spreading a diamond of radius `(depth + 1) / 2`) until
    /// one is placed or all are blocked; each place takes an item from the storage. A placed
    /// block holds it 2 ticks (a falling block lets it fill on).
    fn pave(
        &mut self,
        pos: [i32; 3],
        probe: &impl Probe,
        effects: &mut Vec<Effect>,
        cleared: &[[i32; 3]],
    ) {
        let block = self.pave_item(probe);
        if self.mode != RollingMode::TunnelPave && block.is_none() {
            return;
        }
        let mut material = probe.material(self.filter.as_ref());
        let falls = block.is_some_and(|b| probe.pave_falls(b));
        let mut result = Pave::Pass;
        let mut y = 0;
        while result == Pave::Pass {
            if y > probe.fill_depth() {
                break;
            }
            let mut layer: Vec<[i32; 3]> = Vec::new();
            if self.mode == RollingMode::WideFill {
                let radius = (y + 1) / 2;
                for i in -radius..=radius {
                    for j in -radius..=radius {
                        if i.abs() + j.abs() <= radius {
                            layer.push([pos[0] + i, pos[1] - y, pos[2] + j]);
                        }
                    }
                }
            } else {
                layer.push([pos[0], pos[1] - y, pos[2]]);
            }
            let mut blocked = true;
            let mut placed = false;
            for p in layer {
                let found = if cleared.contains(&p) {
                    if block.is_none() {
                        Fill::Same
                    } else {
                        Fill::Open
                    }
                } else {
                    probe.fill(p, block)
                };
                result = match found {
                    Fill::Same => Pave::Pass,
                    Fill::Blocked => Pave::Fail,
                    Fill::Open if material == 0 => Pave::Fail,
                    Fill::Open => {
                        material -= 1;
                        effects.push(Effect::Pave(p));
                        Pave::Success
                    }
                };
                if result != Pave::Fail {
                    blocked = false;
                }
                if result == Pave::Success {
                    placed = true;
                }
            }
            if placed {
                result = Pave::Success;
            } else if !blocked || y == 0 {
                result = Pave::Pass;
            }
            if result == Pave::Success && falls {
                result = Pave::Pass;
            }
            if result != Pave::Pass || self.mode == RollingMode::TunnelPave {
                break;
            }
            y += 1;
        }
        if result == Pave::Success {
            self.waiting = Some((2, pos));
            self.stall = true;
        }
    }

    /// One tick of `tickActors` for this actor at `position` (the contraption's motion done);
    /// `facing_now` is its facing in the world. Returns whether it stalls the contraption.
    pub fn tick(
        &mut self,
        position: [f64; 3],
        facing_now: Dir,
        lower: f32,
        probe: &impl Probe,
        effects: &mut Vec<Effect>,
    ) -> bool {
        if self.kind == Kind::Bearing {
            return false;
        }
        let grid = position.map(|v| v.floor() as i32);
        let before = self.motion;
        let visit = !self.stall && self.trigger(position, grid);
        self.position = Some(position);
        if !self.active() {
            return false;
        }
        if let Kind::Bell(bell) = self.kind {
            self.tick_bell(bell, grid, before, visit, effects);
            return false;
        }
        if let Kind::Campfire { signal, .. } = self.kind {
            effects.push(Effect::Smoke {
                at: position,
                signal,
            });
            return false;
        }
        if visit && !self.stall {
            self.visit(grid, facing_now, probe, effects);
            self.first_movement = false;
        }
        match self.kind {
            Kind::Basin if facing_now == Dir::Down && !self.done => {
                self.done = true;
                effects.push(Effect::TipOut);
            }
            Kind::Burner { lit: true } if length(self.motion) < 1.0 / 64.0 => {
                effects.push(Effect::BurnerSmoke(position));
            }
            Kind::Door if !self.done && self.lift.is_none() => {
                self.done = true;
                effects.push(Effect::Shut);
            }
            _ => {}
        }
        if self.kind.breaks() {
            self.tick_breaking(facing_now, lower, probe, effects);
        }
        if self.kind == Kind::Deployer {
            self.tick_deployer(effects);
        }
        self.stall
    }

    /// `DeployerMovementBehaviour.tick`: stalled on a block its fake player breaks, it punches
    /// it again every 21st tick (its caller sets `stall` from what the punch left).
    fn tick_deployer(&mut self, effects: &mut Vec<Effect>) {
        if !self.stall {
            return;
        }
        if self.timer < PUNCH {
            self.timer += 1;
            return;
        }
        self.timer = 0;
        effects.push(Effect::Redeploy);
    }

    /// `visitNewPosition`, `onSpeedChanged` and `tick` of a bell.
    fn tick_bell(
        &mut self,
        bell: Bell,
        grid: [i32; 3],
        before: [f64; 3],
        visit: bool,
        effects: &mut Vec<Effect>,
    ) {
        if visit {
            if bell == Bell::Haunted && self.timer == 0 {
                self.timer = RECHARGE;
                effects.extend([Effect::Pulse(grid), Effect::Toll(grid, bell)]);
            }
            self.first_movement = false;
        }
        if before != self.motion && self.lift.is_none() {
            let dot: f64 = (0..3).map(|i| before[i] * self.motion[i]).sum();
            if dot <= 0.0 && length(self.relative_motion) != 0.0 || self.first_movement {
                effects.push(Effect::Toll(grid, bell));
            }
        }
        if bell == Bell::Haunted {
            self.timer = (self.timer - 1).max(0);
        } else if self.lift == Some(false) {
            self.moved = true;
        } else if std::mem::take(&mut self.moved) {
            effects.push(Effect::Toll(grid, bell));
        }
    }

    /// `visitNewPosition`.
    fn visit(
        &mut self,
        pos: [i32; 3],
        facing_now: Dir,
        probe: &impl Probe,
        effects: &mut Vec<Effect>,
    ) {
        if self.kind == Kind::Harvester {
            effects.push(Effect::Harvest(pos));
            return;
        }
        if self.kind == Kind::Deployer {
            effects.push(Effect::Deploy(pos));
            return;
        }
        match self.kind {
            Kind::Dispenser { .. } => {
                effects.push(Effect::Dispense(pos));
                return;
            }
            Kind::Funnel { extracting, .. } => {
                effects.push(if extracting {
                    Effect::PutDown(pos)
                } else {
                    Effect::PickUp(pos)
                });
                return;
            }
            Kind::Basin | Kind::Burner { .. } | Kind::Door | Kind::Bearing => return,
            _ => {}
        }
        if self.kind == Kind::Contact {
            // Not where it started moving from.
            if self.first_movement {
                return;
            }
            if let Some(last) = self.reference.take() {
                effects.push(Effect::ContactLeft(last));
            }
            effects.push(Effect::Contact(pos));
            self.reference = Some(pos);
            return;
        }
        // `damageEntities`, unless the block is a redstone conductor.
        if matches!(
            self.kind,
            Kind::Drill | Kind::Saw | Kind::Plough | Kind::Roller
        ) && !probe.conductor(pos)
        {
            effects.push(Effect::Entities {
                pos,
                damage: (self.kind != Kind::Plough).then(|| entity_damage(self.relative_motion)),
                boost: throw_boost(self.motion),
            });
        }
        if self.kind == Kind::Roller {
            self.roller_visit(pos, probe, effects);
            return;
        }
        // BlockBreakingMovementBehaviour: a block it may break holds the contraption.
        if probe.breakable(self.kind, pos).is_some() {
            self.breaking = Some(Breaking {
                pos,
                ..Default::default()
            });
            self.stall = true;
        }
        // A saw facing up or down cuts nothing.
        if self.kind == Kind::Saw
            && facing_now.axis() == crate::kinetics::Axis::Y
            && self.breaking.is_some()
        {
            self.breaking = None;
            self.stall = false;
        }
        if self.kind == Kind::Plough {
            effects.push(Effect::Till([pos[0], pos[1] - 1, pos[2]]));
        }
    }

    /// `BlockBreakingMovementBehaviour.tick`: the breaker, then the wait after a falling block.
    fn tick_breaking(
        &mut self,
        facing_now: Dir,
        lower: f32,
        probe: &impl Probe,
        effects: &mut Vec<Effect>,
    ) {
        self.tick_breaker(lower, probe, effects);
        let Some((ticks, pos)) = self.waiting else {
            return;
        };
        if ticks > 0 {
            self.waiting = Some((ticks - 1, pos));
            self.stall = true;
            return;
        }
        self.waiting = None;
        self.stall = false;
        self.visit(pos, facing_now, probe, effects);
    }

    /// `tickBreaker`.
    fn tick_breaker(&mut self, lower: f32, probe: &impl Probe, effects: &mut Vec<Effect>) {
        let Some(mut b) = self.breaking else {
            self.stall = false;
            return;
        };
        if self.relative_motion == [0.0; 3] {
            self.stall = false;
            return;
        }
        if b.ticks_until > 0 {
            b.ticks_until -= 1;
            self.breaking = Some(b);
            return;
        }
        let Some(hardness) = probe.breakable(self.kind, b.pos) else {
            if b.progress != 0 {
                self.breaking = None;
                effects.push(Effect::Crack(b.pos, -1));
            }
            self.stall = false;
            return;
        };
        let mut speed = break_speed(self.motion, self.disabled, lower);
        if self.kind == Kind::Roller {
            speed = (speed * 1.5).clamp(1.0 / 128.0, 16.0);
        }
        b.progress += ((speed / hardness) as i32).clamp(1, 10 - b.progress);
        effects.push(Effect::Hit(b.pos));
        if b.progress >= 10 {
            effects.push(Effect::Crack(b.pos, -1));
            // Falling blocks break from the top down.
            let origin = b.pos;
            let mut top = b.pos;
            while probe.falling([top[0], top[1] + 1, top[2]]) {
                top[1] += 1;
            }
            let fell = probe.falling(top);
            self.stall = false;
            effects.push(Effect::Destroy(top));
            // Leaves fell nothing.
            if self.kind == Kind::Saw && !probe.leaves(top) {
                effects.push(Effect::Fell {
                    at: origin,
                    broken: probe.tree_cell(top),
                });
            }
            self.breaking = None;
            // `onBlockBroken`: a falling block broke; look again in 10 ticks (the saw doesn't).
            if fell && self.kind != Kind::Saw {
                self.waiting = Some((10, origin));
                self.stall = true;
            }
            // The roller breaks the rest of what it found at once, then paves there.
            if let Some(reference) = self.reference.take() {
                let mut cleared = vec![top];
                for other in self.roller_breaks(reference, probe, &cleared) {
                    if other != origin {
                        effects.push(Effect::Destroy(other));
                        cleared.push(other);
                    }
                }
                self.pave(reference, probe, effects, &cleared);
            }
            return;
        }
        b.ticks_until = (hardness / speed) as i32;
        effects.push(Effect::Crack(b.pos, b.progress));
        self.breaking = Some(b);
    }

    /// `cancelStall` (turned off by controls): its cracks go.
    pub fn cancel(&mut self, effects: &mut Vec<Effect>) {
        if let Some(b) = self.breaking.take() {
            effects.push(Effect::Crack(b.pos, -1));
        }
        // A contact's `stopMoving`.
        if self.kind == Kind::Contact
            && let Some(last) = self.reference.take()
        {
            effects.push(Effect::ContactLeft(last));
        }
        // An interface's `reset`.
        self.interface.working = None;
        if self.kind == Kind::Deployer {
            self.timer = 0;
        }
        self.stall = false;
    }

    /// `MovementBehaviour.cancelStall`: it holds its structure no more. A block breaker leaves
    /// what it was breaking, an interface its connection, a contact the one it powered.
    pub fn cancel_stall(&mut self, effects: &mut Vec<Effect>) {
        self.stall = false;
        if let Some(b) = self.breaking.take() {
            effects.push(Effect::Crack(b.pos, -1));
        }
        self.interface.working = None;
        if self.kind == Kind::Contact
            && let Some(last) = self.reference.take()
        {
            effects.push(Effect::ContactLeft(last));
        }
    }

    /// `Contraption.stop` for this actor: its `stopMoving`, then its context forgets where it was
    /// and how it moved, so it works on nothing until it moves again. A block breaker and a
    /// deployer leave what they were breaking, a contact the one it powered; an interface keeps
    /// its connection (`PortableStorageInterfaceMovement.stopMoving` does nothing).
    pub fn stop(&mut self, effects: &mut Vec<Effect>) {
        if let Some(b) = self.breaking.take() {
            effects.push(Effect::Crack(b.pos, -1));
            self.stall = false;
        }
        match self.kind {
            Kind::Addon { .. } => self.first_movement = true,
            Kind::Deployer => self.stall = false,
            Kind::Contact => {
                if let Some(last) = self.reference.take() {
                    effects.push(Effect::ContactLeft(last));
                }
            }
            Kind::Bell(bell) if self.active() => {
                if let Some(at) = self.position {
                    effects.push(Effect::Toll(at.map(|v| v.floor() as i32), bell));
                }
            }
            _ => {}
        }
        self.position = None;
        self.motion = [0.0; 3];
        self.relative_motion = [0.0; 3];
        self.turns = NO_TURNS;
    }
}

/// A plant as the harvester reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plant {
    /// A `CropBlock` and its maximum age.
    Crop {
        max_age: u8,
    },
    SweetBerryBush,
    Cocoa,
    SugarCane,
    /// `GrowingPlantBlock`: kelp, cave vines, twisting and weeping vines.
    GrowingPlant,
    /// Another `BushBlock` (flowers, grass, ferns, saplings, mushrooms, nether wart...).
    Bush,
    Other,
}

/// The plant class of a vanilla block (`bush` when it is in `minecraft:flowers` or
/// `minecraft:saplings`, the `BushBlock`s tags name).
pub fn plant_of(name: &str, bush: bool) -> Plant {
    match name {
        "minecraft:wheat" | "minecraft:carrots" | "minecraft:potatoes" => {
            Plant::Crop { max_age: 7 }
        }
        "minecraft:beetroots" => Plant::Crop { max_age: 3 },
        // TorchflowerCropBlock: `MAX_AGE` 2 over an `age` of 0..=1, so never ripe here.
        "minecraft:torchflower_crop" => Plant::Crop { max_age: 2 },
        "minecraft:sweet_berry_bush" => Plant::SweetBerryBush,
        "minecraft:cocoa" => Plant::Cocoa,
        "minecraft:sugar_cane" => Plant::SugarCane,
        "minecraft:kelp"
        | "minecraft:kelp_plant"
        | "minecraft:cave_vines"
        | "minecraft:cave_vines_plant"
        | "minecraft:twisting_vines"
        | "minecraft:twisting_vines_plant"
        | "minecraft:weeping_vines"
        | "minecraft:weeping_vines_plant" => Plant::GrowingPlant,
        "minecraft:short_grass"
        | "minecraft:tall_grass"
        | "minecraft:fern"
        | "minecraft:large_fern"
        | "minecraft:dead_bush"
        | "minecraft:brown_mushroom"
        | "minecraft:red_mushroom"
        | "minecraft:nether_wart"
        | "minecraft:crimson_fungus"
        | "minecraft:warped_fungus"
        | "minecraft:crimson_roots"
        | "minecraft:warped_roots"
        | "minecraft:nether_sprouts"
        | "minecraft:seagrass"
        | "minecraft:tall_seagrass"
        | "minecraft:melon_stem"
        | "minecraft:pumpkin_stem"
        | "minecraft:attached_melon_stem"
        | "minecraft:attached_pumpkin_stem"
        | "minecraft:pink_petals"
        | "minecraft:lily_pad" => Plant::Bush,
        _ if bush => Plant::Bush,
        _ => Plant::Other,
    }
}

/// The highest value of a vanilla block's `age` property.
pub fn age_max(name: &str) -> Option<u8> {
    Some(match name {
        "minecraft:wheat"
        | "minecraft:carrots"
        | "minecraft:potatoes"
        | "minecraft:melon_stem"
        | "minecraft:pumpkin_stem" => 7,
        "minecraft:beetroots" | "minecraft:sweet_berry_bush" | "minecraft:nether_wart" => 3,
        "minecraft:cocoa" | "minecraft:frosted_ice" => 2,
        "minecraft:torchflower_crop" | "minecraft:bamboo" => 1,
        "minecraft:sugar_cane" | "minecraft:cactus" | "minecraft:fire" => 15,
        "minecraft:chorus_flower" => 5,
        "minecraft:kelp"
        | "minecraft:cave_vines"
        | "minecraft:twisting_vines"
        | "minecraft:weeping_vines" => 25,
        _ => return None,
    })
}

/// A block the harvester reaches: its plant class, `age` (value, maximum), whether its collision
/// shape is empty and whether it is in `minecraft:leaves`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reached {
    pub plant: Plant,
    pub age: Option<(u8, u8)>,
    pub no_collision: bool,
    pub leaves: bool,
}

/// `isValidCrop`.
pub fn valid_crop(r: &Reached, rules: &Server) -> bool {
    let (partial, replants) = (rules.harvest_partially_grown, rules.harvester_replants);
    if let Plant::Crop { max_age } = r.plant {
        let age = r.age.map_or(0, |a| a.0);
        if partial {
            return age != 0 || !replants;
        }
        return age == max_age;
    }
    if (r.no_collision || r.plant == Plant::Cocoa)
        && let Some((age, max)) = r.age
    {
        if r.plant == Plant::SweetBerryBush && age <= 1 && replants {
            return false;
        }
        return !(age == 0 && replants || !partial && max != age);
    }
    false
}

/// `isValidOther`.
pub fn valid_other(r: &Reached) -> bool {
    match r.plant {
        Plant::Crop { .. } => return false,
        Plant::SugarCane => return true,
        _ => {}
    }
    if r.leaves {
        return true;
    }
    if r.plant == Plant::Cocoa {
        return r.age.is_some_and(|(a, m)| a == m);
    }
    if r.no_collision {
        if r.plant == Plant::GrowingPlant {
            return true;
        }
        if r.age.is_some() {
            return false;
        }
        return matches!(r.plant, Plant::Bush | Plant::SweetBerryBush);
    }
    false
}

/// What `cutCrop` leaves in a harvested block's place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    /// The same block at this age.
    Age(u8),
    /// Air, or the block's fluid.
    Gone,
}

/// `cutCrop`, `replants` being `harvesterReplants`.
pub fn cut(r: &Reached, replants: bool) -> Cut {
    match r.plant {
        _ if !replants => Cut::Gone,
        Plant::Crop { .. } => Cut::Age(0),
        Plant::SweetBerryBush => Cut::Age(1),
        Plant::SugarCane | Plant::GrowingPlant => Cut::Gone,
        _ if (r.no_collision || r.plant == Plant::Cocoa) && r.age.is_some() => Cut::Age(0),
        _ => Cut::Gone,
    }
}

/// What a harvester does at a block (`visitNewPosition`): None when it leaves it; else whether
/// the block's own item comes out of the drops once (the replanted seed), and the tool and
/// effect chance it breaks with (shears at .45 for leaves).
pub fn harvest(r: &Reached, non_harvestable: bool, rules: &Server) -> Option<(bool, bool, f32)> {
    if non_harvestable {
        return None;
    }
    let crop = valid_crop(r, rules);
    if !crop && !valid_other(r) {
        return None;
    }
    let shears = r.leaves;
    Some((
        rules.harvester_replants && crop,
        shears,
        if shears { 0.45 } else { 1.0 },
    ))
}

/// A block as the plough's `canBreak` reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ploughed {
    pub air: bool,
    pub farmland_below: bool,
    /// A `LiquidBlock` or a bubble column.
    pub liquid: bool,
    /// Create's track (`ITrackBlock`).
    pub track: bool,
    pub blacklisted: bool,
    pub whitelisted: bool,
    pub no_collision: bool,
}

/// `PloughMovementBehaviour.canBreak`.
pub fn plough_breaks(p: &Ploughed) -> bool {
    if p.air || p.farmland_below || p.liquid {
        return false;
    }
    if p.track {
        return true;
    }
    if p.blacklisted {
        return false;
    }
    p.whitelisted || p.no_collision
}

/// The vanilla item a crop or plant comes from (`new ItemStack(state.getBlock())`), for the seed
/// a harvester keeps back.
pub fn planted_by(block: &str) -> Option<&'static str> {
    Some(match block {
        "minecraft:wheat" => "minecraft:wheat_seeds",
        "minecraft:carrots" => "minecraft:carrot",
        "minecraft:potatoes" => "minecraft:potato",
        "minecraft:beetroots" => "minecraft:beetroot_seeds",
        "minecraft:torchflower_crop" => "minecraft:torchflower_seeds",
        "minecraft:sweet_berry_bush" => "minecraft:sweet_berries",
        "minecraft:cocoa" => "minecraft:cocoa_beans",
        "minecraft:nether_wart" => "minecraft:nether_wart",
        "minecraft:melon_stem" => "minecraft:melon_seeds",
        "minecraft:pumpkin_stem" => "minecraft:pumpkin_seeds",
        _ => return None,
    })
}

/// `IItemHandler.insertItem` slot by slot (`ItemHandlerHelper.insertItem`, not stacked first)
/// over a contraption's storages in order: what is left of `stack`. `max` is a slot's limit
/// for the stack (`min(64, maxStackSize)`).
pub fn insert<S>(
    slots: &mut [Option<S>],
    mut stack: S,
    count: impl Fn(&S) -> u32,
    set: impl Fn(&mut S, u32),
    same: impl Fn(&S, &S) -> bool,
    max: impl Fn(&S) -> u32,
) -> Option<S>
where
    S: Clone,
{
    for slot in slots.iter_mut() {
        let n = count(&stack);
        if n == 0 {
            return None;
        }
        let limit = max(&stack);
        match slot {
            None => {
                let put = n.min(limit);
                let mut s = stack.clone();
                set(&mut s, put);
                *slot = Some(s);
                set(&mut stack, n - put);
            }
            Some(s) if same(s, &stack) => {
                let room = limit.saturating_sub(count(s));
                let put = n.min(room);
                let c = count(s);
                set(s, c + put);
                set(&mut stack, n - put);
            }
            _ => {}
        }
    }
    (count(&stack) > 0).then_some(stack)
}

/// The filter of contraption controls (none: every actor) or a roller.
pub type Filter = Option<crate::filter::Filter>;

/// A contraption controls block (`ContraptionControlsBlockEntity`): its filter, `disabled`
/// (`Disabled`) and `powered` (`Powered`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Controls {
    pub filter: Filter,
    pub disabled: bool,
    pub powered: bool,
}

impl Controls {
    /// `useWithoutItem`: a click turns it off or on; whether it is now on.
    pub fn click(&mut self) -> bool {
        self.disabled = !self.disabled;
        !self.disabled
    }

    /// `updatePoweredState`: a change of signal turns it off while powered, on again after;
    /// whether anything changed.
    pub fn powered(&mut self, powered: bool) -> bool {
        if self.powered == powered {
            return false;
        }
        self.powered = powered;
        self.disabled = powered;
        true
    }
}

/// `AngleHelper.horizontalAngle`: south 0, north 180, and x facings turned back.
fn horizontal_angle(facing: Dir) -> f64 {
    match facing {
        Dir::South => 0.0,
        Dir::West => -90.0,
        Dir::North => 180.0,
        Dir::East => -270.0,
        _ => 0.0,
    }
}

/// `VecHelper.rotateCentered(voxelSpace(x, y, z), deg, Y)`: a point in pixels turned about the
/// block's centre (`x cos + z sin`, `z cos - x sin`, with `Mth`'s float sine).
fn rotate_centred(px: [f64; 3], deg: f64) -> [f64; 3] {
    let angle = (deg / 180.0 * std::f64::consts::PI) as f32;
    let (s, c) = (f64::from(angle.sin()), f64::from(angle.cos()));
    let (x, y, z) = (px[0] / 16.0 - 0.5, px[1] / 16.0, px[2] / 16.0 - 0.5);
    [x * c + z * s + 0.5, y, z * c - x * s + 0.5]
}

/// `ContraptionControlsBlockEntity.ControlsSlot`: the filter slot on top of the controls, and
/// the distance a click on it is within (`scale / 2`, scale .508).
pub fn controls_slot(facing: Dir) -> ([f64; 3], f64) {
    (
        rotate_centred([8.0, 14.0, 5.5], horizontal_angle(facing)),
        0.508 / 2.0,
    )
}

/// `RollerBlockEntity.RollerValueBox`: the filter (`filter`, 3 px one way) or mode slot on top of
/// a roller, and the distance a click on it is within (`scale / 3`).
pub fn roller_slot(facing: Dir, filter: bool) -> ([f64; 3], f64) {
    let h = if filter { 3.0 } else { -3.0 };
    (
        rotate_centred([8.0 + h, 15.5, 11.0], horizontal_angle(facing) + 180.0),
        0.5 / 3.0,
    )
}

/// `Contraption.startMoving` with `disableActorOnStart`: the actor kinds turned off as a
/// contraption starts, from its controls set off (each filter once), applied to its actors.
pub fn start_moving<'a>(carried: &mut Carried, controls: impl IntoIterator<Item = &'a Controls>) {
    carried.disabled.clear();
    for c in controls.into_iter().filter(|c| c.disabled) {
        if !carried.disabled.contains(&c.filter) {
            carried.disabled.push(c.filter.clone());
        }
    }
    let mut effects = Vec::new();
    for f in carried.disabled.clone() {
        set_active(&mut carried.actors, &f, false, &mut effects);
    }
}

/// `ContraptionControlsMovement.stopMoving`: a controls block put back is off when its filter's
/// kind, or everything, is off on the contraption.
pub fn stays_disabled(disabled: &[Filter], filter: &Filter) -> bool {
    disabled.contains(filter) || disabled.contains(&None)
}

/// `ContraptionControlsMovingInteraction.handlePlayerInteraction` (not an elevator): the list
/// of turned-off actor kinds changes for a click on controls with `filter`; `kinds` are the
/// items of the contraption's actors (`canBeDisabledVia`; an empty one, a block with no item,
/// is the empty stack, which `isSameFilter` takes for no filter). Returns whether `filter` is now
/// off, and the actors' items whose `disabled` follows (`setActorsActive`): every one for no
/// filter.
pub fn toggle(disabled: &mut Vec<Filter>, filter: &Filter, kinds: &[&str]) -> bool {
    let mut disable = true;
    let mut invert = false;
    let mut i = 0;
    while i < disabled.len() {
        let present = disabled[i].clone();
        let same = present == *filter;
        if present.is_none() {
            disabled.remove(i);
            disable = false;
            if !same {
                invert = true;
            }
            continue;
        }
        if !same {
            i += 1;
            continue;
        }
        disabled.remove(i);
        disable = false;
        break;
    }
    if invert {
        for k in kinds {
            let item = (!k.is_empty()).then(|| crate::filter::Filter::item(k));
            if item == *filter || disabled.contains(&item) {
                continue;
            }
            disabled.push(item);
        }
    }
    if filter.is_none() {
        disabled.clear();
    }
    if disable {
        disabled.push(filter.clone());
    }
    disable
}

/// `Contraption.setActorsActive`: the actors a filter names (all for none;
/// `ContraptionControlsMovement.isSameFilter` compares components too) turn on or off; those
/// turned off stop breaking (`onDisabledByControls`).
pub fn set_active(actors: &mut [Actor], filter: &Filter, enable: bool, effects: &mut Vec<Effect>) {
    for a in actors.iter_mut() {
        if !a.controllable()
            || filter
                .as_ref()
                .is_some_and(|f| !f.is_plain(a.disabled_via()))
        {
            continue;
        }
        a.disabled = !enable;
        if !enable {
            a.cancel(effects);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// The effects of `actor` moved along x to each of `xs`, turned to face `now`.
    fn ride(actor: &mut Actor, now: Dir, xs: &[f64]) -> Vec<Effect> {
        let mut effects = Vec::new();
        for x in xs {
            let world = World(HashMap::new());
            actor.tick([*x, 0.5, 0.5], now, CONTROLLED_LOWER, &world, &mut effects);
        }
        effects
    }

    #[test]
    fn dispensers_and_funnels_work_once_in_each_block_until_controls_turn_them_off() {
        let funnel = |extracting| Kind::Funnel {
            brass: false,
            extracting,
        };
        type At = fn([i32; 3]) -> Effect;
        let kinds: [(Kind, At); 3] = [
            (Kind::Dispenser { dropper: true }, Effect::Dispense),
            (funnel(true), Effect::PutDown),
            (funnel(false), Effect::PickUp),
        ];
        for (kind, effect) in kinds {
            let mut a = Actor::new([0; 3], kind, Dir::South, -1);
            let seen = ride(&mut a, Dir::South, &[0.5, 0.9, 1.1, 1.5, 1.9, 2.2]);
            assert_eq!(seen, [[0; 3], [1, 0, 0], [2, 0, 0]].map(effect), "{kind:?}");
            set_active(std::slice::from_mut(&mut a), &None, false, &mut Vec::new());
            assert_eq!(ride(&mut a, Dir::South, &[3.5, 4.5]), [], "{kind:?}");
        }
        assert_eq!(funnel(true).reach(Dir::South), 0.15);
        assert_eq!(funnel(true).reach(Dir::Up), 0.65);
        assert_eq!(funnel(false).reach(Dir::Down), 0.65);
    }

    #[test]
    fn a_basin_tips_out_once_when_it_is_upside_down() {
        let mut a = Actor::new([0; 3], Kind::Basin, Dir::Up, -1);
        assert_eq!(ride(&mut a, Dir::Up, &[0.5, 1.5]), []);
        assert_eq!(ride(&mut a, Dir::East, &[2.5]), []);
        assert_eq!(ride(&mut a, Dir::Down, &[3.5, 4.5]), [Effect::TipOut]);
        assert!(a.context().done, "it is saved");
    }

    #[test]
    fn a_burner_smokes_at_rest_and_no_controls_turn_it_off() {
        let mut a = Actor::new([0; 3], Kind::Burner { lit: true }, Dir::Up, -1);
        set_active(std::slice::from_mut(&mut a), &None, false, &mut Vec::new());
        assert!(a.active() && !a.controllable());
        ride(&mut a, Dir::Up, &[0.5, 1.5]);
        assert_eq!(ride(&mut a, Dir::Up, &[2.5]), [], "it moves");
        let smoke = Effect::BurnerSmoke([2.5, 0.5, 0.5]);
        assert_eq!(ride(&mut a, Dir::Up, &[2.5]), [smoke]);
        let mut cold = Actor::new([0; 3], Kind::Burner { lit: false }, Dir::Up, -1);
        assert_eq!(ride(&mut cold, Dir::Up, &[0.5, 0.5, 0.5]), []);
    }

    #[test]
    fn a_sliding_door_shuts_once_as_it_starts_but_not_on_an_elevator() {
        let mut a = Actor::new([0; 3], Kind::Door, Dir::South, -1);
        a.item = Some("create:andesite_door".into());
        set_active(std::slice::from_mut(&mut a), &None, false, &mut Vec::new());
        assert_eq!(ride(&mut a, Dir::South, &[0.5, 1.5, 2.5]), [Effect::Shut]);
        // A cabin's doors are its own (`ElevatorContraption`).
        for lift in [true, false] {
            let mut a = Actor::new([0; 3], Kind::Door, Dir::South, -1);
            a.lift = Some(lift);
            assert_eq!(ride(&mut a, Dir::South, &[0.5, 1.5, 2.5]), []);
        }
    }

    #[test]
    fn a_door_faces_out_of_its_structure() {
        use crate::kinetics::Axis;
        let deck: Vec<_> = (0..5).map(|z| [0, 0, z]).collect();
        // At either end of the deck, whichever way it was put in.
        for facing in [Dir::North, Dir::South] {
            assert_eq!(door_outward(facing, [0, 1, 4], &deck, None), Dir::South);
            assert_eq!(door_outward(facing, [0, 1, 0], &deck, None), Dir::North);
        }
        // A bearing's bounds reach as far to the other side of its axis.
        let out = |swept| door_outward(Dir::South, [0, 1, 1], &deck, swept);
        assert_eq!(out(None), Dir::North);
        assert_eq!(out(Some(Axis::Y)), Dir::South);
    }

    #[test]
    fn addon_actor_visits_in_either_direction_and_obeys_controls() {
        let mut actor = Actor::new([0; 3], Kind::Addon { state: 42 }, Dir::Up, 0);
        actor.item = Some("example:bench".into());
        assert_eq!(actor.tick_addon([0.5; 3]), Some((true, None)));
        assert_eq!(
            actor.tick_addon([0.5, 0.4, 0.5]),
            Some((false, Some([0; 3])))
        );
        assert_eq!(
            actor.tick_addon([0.5, -0.1, 0.5]),
            Some((false, Some([0, -1, 0])))
        );
        let mut actors = [actor];
        set_active(
            &mut actors,
            &Some("example:other".into()),
            false,
            &mut Vec::new(),
        );
        assert!(actors[0].active());
        set_active(
            &mut actors,
            &Some("example:bench".into()),
            false,
            &mut Vec::new(),
        );
        assert_eq!(actors[0].tick_addon([2.5; 3]), None);
    }

    #[test]
    fn a_stalling_addon_actor_visits_nothing_and_keeps_its_stall_through_a_stop() {
        let mut actor = Actor::new([0; 3], Kind::Addon { state: 42 }, Dir::Up, 0);
        actor.tick_addon([0.5; 3]);
        actor.stall = true;
        assert_eq!(actor.tick_addon([1.5, 0.5, 0.5]), Some((false, None)));
        assert_eq!(
            actor.motion, [0.0; 3],
            "Create reads no motion while it stalls"
        );
        actor.stall = false;
        assert_eq!(
            actor.tick_addon([2.5, 0.5, 0.5]),
            Some((false, Some([2, 0, 0])))
        );
        actor.stall = true;
        actor.stop(&mut Vec::new());
        assert!(actor.stall, "`stopMoving` alone cancels no stall");
        actor.cancel(&mut Vec::new());
        assert!(!actor.stall);
    }

    #[test]
    fn an_addon_actors_active_area_turns_with_its_contraption() {
        use crate::kinetics::Axis;
        let mut actor = Actor::new([1, 0, 0], Kind::Addon { state: 42 }, Dir::Up, 0);
        actor.area = [2.0, 0.0, 0.0];
        assert_eq!(translated_position(&actor, [10.0; 3]), [13.5, 10.5, 10.5]);
        let turned = posed_position(&actor, [0.5; 3], &one_turn(Axis::Y, 90.0));
        let expected = [0.5, 0.5, -2.5];
        assert!(
            (0..3).all(|i| (turned[i] - expected[i]).abs() < 1e-9),
            "{turned:?}"
        );
    }

    /// `ControlledContraptionEntity.shouldActorTrigger`: on the bearing's axis, only an actor
    /// whose active area is on it too works as if it moved along it.
    #[test]
    fn an_addon_actor_on_the_axis_works_there_only_with_its_active_area_on_it() {
        for (area, visits) in [([0.0, 1.0, 0.0], true), ([1.0, 0.0, 0.0], false)] {
            let mut actor = Actor::new([0, 1, 0], Kind::Addon { state: 42 }, Dir::Up, 0);
            actor.area = area;
            actor.axle = Some((Dir::Up, 9.0));
            actor.first_movement = false;
            actor.tick_addon([0.5; 3]);
            let visit = actor.tick_addon([0.5; 3]).unwrap().1;
            assert_eq!(visit.is_some(), visits, "{area:?}");
        }
    }

    /// Stone (hardness 1.5) and sand (0.5, falling) by position; drills break both.
    struct World(HashMap<[i32; 3], (f32, bool)>);
    impl Probe for World {
        fn breakable(&self, _: Kind, pos: [i32; 3]) -> Option<f32> {
            self.0.get(&pos).map(|b| b.0)
        }
        fn falling(&self, pos: [i32; 3]) -> bool {
            self.0.get(&pos).is_some_and(|b| b.1)
        }
    }

    /// A piston pushing a drill east at `per_tick` blocks a tick until `ticks` pass, as
    /// `LinearActuatorBlockEntity` does: the offset holds while the actors stall. Returns each
    /// broken block with the tick it broke, and the offset reached.
    fn drive(world: &mut World, per_tick: f64, ticks: usize) -> (Vec<([i32; 3], usize)>, f64) {
        let mut a = Actor::new([0, 0, 0], Kind::Drill, Dir::East, -1);
        let mut offset = 0.0;
        let mut stalled = false;
        let mut broken = Vec::new();
        for t in 0..ticks {
            // The contraption moves first (unless stalled), then its actors tick.
            if !stalled {
                offset += per_tick;
            }
            let mut effects = Vec::new();
            let pos = translated_position(&a, [offset, 0.0, 0.0]);
            stalled = a.tick(pos, Dir::East, CONTROLLED_LOWER, world, &mut effects);
            for e in effects {
                if let Effect::Destroy(p) = e {
                    world.0.remove(&p);
                    broken.push((p, t));
                }
            }
        }
        (broken, offset)
    }

    #[test]
    fn a_drill_on_a_piston_breaks_each_block_in_its_path_and_holds_the_piston() {
        // 64 rpm: 0.125 blocks a tick; the actor's motion length 0.125 gives an animation speed
        // of 200 and a break speed of 0.4: stone takes 10 steps 3 ticks apart.
        assert_eq!(animation_speed([0.125, 0.0, 0.0], false), -200.0);
        assert_eq!(break_speed([0.125, 0.0, 0.0], false, CONTROLLED_LOWER), 0.4);
        let mut world = World(HashMap::from([
            ([1, 0, 0], (1.5, false)),
            ([2, 0, 0], (1.5, false)),
        ]));
        let (broken, offset) = drive(&mut world, 0.125, 120);
        assert_eq!(
            broken.iter().map(|b| b.0).collect::<Vec<_>>(),
            vec![[1, 0, 0], [2, 0, 0]]
        );
        // The first block is reached on the drill's first move (`firstMovement`) and holds the
        // piston for its 10 steps (every 4th tick: 3 waiting, then a step).
        assert_eq!(broken[0].1, 37);
        // The second is reached at offset 0.875 (0.5 + 0.65 + 0.875 = 2.025).
        assert!(broken[1].1 > broken[0].1 + 37);
        assert!(offset > 2.0, "it moves on once the way is clear: {offset}");
        // An unbreakable block is never held for: the contraption moves on (the collision
        // with it is the contraption's, not ported).
        let mut world = World(HashMap::new());
        let (broken, offset) = drive(&mut world, 0.125, 8);
        assert!(broken.is_empty());
        assert_eq!(offset, 1.0);
    }

    #[test]
    fn falling_blocks_break_from_the_top_and_the_drill_waits() {
        // Stone at x 1, sand stacked on it at y 1 and 2: the sand on top breaks first, then the
        // drill waits 10 ticks and looks at x 1 again.
        let mut world = World(HashMap::from([
            ([1, 0, 0], (0.5, true)),
            ([1, 1, 0], (0.5, true)),
            ([1, 2, 0], (0.5, true)),
        ]));
        let (broken, _) = drive(&mut world, 0.125, 200);
        let order: Vec<[i32; 3]> = broken.iter().map(|b| b.0).collect();
        assert_eq!(order, vec![[1, 2, 0], [1, 1, 0], [1, 0, 0]]);
    }

    /// Logs, leaves and sand by position, as a saw reads them.
    struct Wood(HashMap<[i32; 3], &'static str>);
    impl Probe for Wood {
        fn breakable(&self, _: Kind, pos: [i32; 3]) -> Option<f32> {
            self.0.get(&pos).map(|_| 2.0)
        }
        fn falling(&self, pos: [i32; 3]) -> bool {
            self.0.get(&pos) == Some(&"sand")
        }
        fn tree_cell(&self, pos: [i32; 3]) -> crate::tree::Cell {
            crate::tree::Cell {
                log: self.0.get(&pos) == Some(&"log"),
                ..Default::default()
            }
        }
        fn leaves(&self, pos: [i32; 3]) -> bool {
            self.0.get(&pos) == Some(&"leaves")
        }
    }

    /// What a `kind` pushed east into the blocks `at` breaks and fells first.
    fn cut_first(kind: Kind, at: &[([i32; 3], &'static str)]) -> Vec<Effect> {
        let world = Wood(at.iter().copied().collect());
        let mut a = Actor::new([0, 0, 0], kind, Dir::East, -1);
        for t in 0..400 {
            let mut effects = Vec::new();
            let moved = if a.stall { 0.125 } else { 0.125 * f64::from(t) };
            let pos = translated_position(&a, [moved, 0.0, 0.0]);
            a.tick(pos, Dir::East, CONTROLLED_LOWER, &world, &mut effects);
            effects.retain(|e| matches!(e, Effect::Destroy(_) | Effect::Fell { .. }));
            if !effects.is_empty() {
                return effects;
            }
        }
        panic!("nothing broke");
    }

    #[test]
    fn a_saw_fells_what_stood_on_the_block_it_broke() {
        let log = crate::tree::Cell {
            log: true,
            ..Default::default()
        };
        let at = [1, 0, 0];
        let broke = Effect::Destroy(at);
        assert_eq!(
            cut_first(Kind::Saw, &[(at, "log")]),
            [broke, Effect::Fell { at, broken: log }]
        );
        assert_eq!(cut_first(Kind::Saw, &[(at, "leaves")]), [broke]);
        assert_eq!(cut_first(Kind::Drill, &[(at, "log")]), [broke]);
        // Sand on the log breaks first; the tree is still looked for where the saw cut.
        assert_eq!(
            cut_first(Kind::Saw, &[(at, "log"), ([1, 1, 0], "sand")]),
            [
                Effect::Destroy([1, 1, 0]),
                Effect::Fell {
                    at,
                    broken: Default::default()
                }
            ]
        );
    }

    #[test]
    fn a_breaker_on_a_cart_or_a_train_is_never_slower_than_its_kind_allows() {
        use crate::deployer::Carrier;
        let slow = [0.01, 0.0, 0.0];
        let speed = |c| break_speed(slow, false, lowest_speed(c));
        assert!(speed(Carrier::Controlled) < 0.3);
        assert_eq!(speed(Carrier::Cart { initial: Dir::East }), 1.0);
        assert_eq!(speed(Carrier::Carriage { heading: [1, 0] }), 2.0);
    }

    #[test]
    fn a_drill_moving_backwards_does_nothing() {
        let mut a = Actor::new([0, 0, 0], Kind::Drill, Dir::East, -1);
        let world = World(HashMap::from([([0, 0, 0], (1.5, false))]));
        let mut effects = Vec::new();
        a.tick(
            [1.15, 0.5, 0.5],
            Dir::East,
            CONTROLLED_LOWER,
            &world,
            &mut effects,
        );
        a.tick(
            [1.0, 0.5, 0.5],
            Dir::East,
            CONTROLLED_LOWER,
            &world,
            &mut effects,
        );
        assert!(!a.active() && effects.is_empty());
    }

    #[test]
    fn harvesters_take_ripe_crops_and_replant() {
        let wheat = |age| Reached {
            plant: Plant::Crop { max_age: 7 },
            age: Some((age, 7)),
            no_collision: true,
            leaves: false,
        };
        assert_eq!(
            harvest(&wheat(7), false, &crate::config::Server::default()),
            Some((true, false, 1.0))
        );
        assert_eq!(cut(&wheat(7), true), Cut::Age(0));
        assert_eq!(
            harvest(&wheat(3), false, &crate::config::Server::default()),
            None
        );
        assert_eq!(
            harvest(&wheat(7), true, &crate::config::Server::default()),
            None,
            "create:non_harvestable"
        );
        let berries = |age| Reached {
            plant: Plant::SweetBerryBush,
            age: Some((age, 3)),
            no_collision: true,
            leaves: false,
        };
        assert_eq!(
            harvest(&berries(1), false, &crate::config::Server::default()),
            None
        );
        assert_eq!(
            harvest(&berries(3), false, &crate::config::Server::default()),
            Some((true, false, 1.0))
        );
        assert_eq!(cut(&berries(3), true), Cut::Age(1));
        let cane = Reached {
            plant: Plant::SugarCane,
            age: Some((0, 15)),
            no_collision: true,
            leaves: false,
        };
        assert_eq!(
            harvest(&cane, false, &crate::config::Server::default()),
            Some((false, false, 1.0))
        );
        assert_eq!(cut(&cane, true), Cut::Gone);
        let leaves = Reached {
            plant: Plant::Other,
            age: None,
            no_collision: false,
            leaves: true,
        };
        assert_eq!(
            harvest(&leaves, false, &crate::config::Server::default()),
            Some((false, true, 0.45))
        );
        let grass = Reached {
            plant: Plant::Bush,
            age: None,
            no_collision: true,
            leaves: false,
        };
        assert_eq!(
            harvest(&grass, false, &crate::config::Server::default()),
            Some((false, false, 1.0))
        );
        let stone = Reached {
            plant: Plant::Other,
            age: None,
            no_collision: false,
            leaves: false,
        };
        assert_eq!(
            harvest(&stone, false, &crate::config::Server::default()),
            None
        );
        assert_eq!(planted_by("minecraft:wheat"), Some("minecraft:wheat_seeds"));
    }

    #[test]
    fn a_harvester_visits_each_block_it_reaches() {
        struct Nothing;
        impl Probe for Nothing {
            fn breakable(&self, _: Kind, _: [i32; 3]) -> Option<f32> {
                None
            }
            fn falling(&self, _: [i32; 3]) -> bool {
                false
            }
        }
        let mut a = Actor::new([0, 0, 0], Kind::Harvester, Dir::East, 0);
        let mut seen = Vec::new();
        for t in 0..20 {
            let mut effects = Vec::new();
            let pos = translated_position(&a, [f64::from(t) * 0.25, 0.0, 0.0]);
            assert!(!a.tick(pos, Dir::East, CONTROLLED_LOWER, &Nothing, &mut effects));
            seen.extend(effects);
        }
        // At rest it reaches x 0.95, its own block: the first move into x 1 is its first visit.
        assert_eq!(
            seen,
            vec![
                Effect::Harvest([1, 0, 0]),
                Effect::Harvest([2, 0, 0]),
                Effect::Harvest([3, 0, 0]),
                Effect::Harvest([4, 0, 0]),
                Effect::Harvest([5, 0, 0]),
            ]
        );
    }

    #[test]
    fn ploughs_break_what_has_no_collision_and_till_below() {
        let grass = Ploughed {
            no_collision: true,
            ..Default::default()
        };
        assert!(plough_breaks(&grass));
        assert!(!plough_breaks(&Ploughed {
            farmland_below: true,
            ..grass
        }));
        assert!(!plough_breaks(&Ploughed::default()));
        assert!(plough_breaks(&Ploughed {
            track: true,
            ..Default::default()
        }));
    }

    #[test]
    fn storage_fills_slot_by_slot() {
        let mut slots: Vec<Option<(&str, u32)>> =
            vec![Some(("stone", 60)), None, Some(("dirt", 1))];
        let left = insert(
            &mut slots,
            ("dirt", 70),
            |s| s.1,
            |s, n| s.1 = n,
            |a, b| a.0 == b.0,
            |_| 64,
        );
        // Slot 0 holds stone; slot 1 takes 64; slot 2 takes 6 more.
        assert_eq!(left, None);
        assert_eq!(
            slots,
            vec![Some(("stone", 60)), Some(("dirt", 64)), Some(("dirt", 7))]
        );
        let left = insert(
            &mut slots,
            ("stone", 10),
            |s| s.1,
            |s, n| s.1 = n,
            |a, b| a.0 == b.0,
            |_| 64,
        );
        assert_eq!(left, Some(("stone", 6)));
    }

    #[test]
    fn controls_turn_kinds_of_actor_off_and_on() {
        let kinds = ["create:mechanical_drill", "create:mechanical_saw"];
        let drill: Filter = Some("create:mechanical_drill".into());
        let mut off = Vec::new();
        assert!(toggle(&mut off, &drill, &kinds));
        assert_eq!(off, vec![drill.clone()]);
        assert!(!toggle(&mut off, &drill, &kinds));
        assert!(off.is_empty());
        // No filter: everything off, then everything on.
        assert!(toggle(&mut off, &None, &kinds));
        assert_eq!(off, vec![None]);
        // A drill filter while everything is off: the others stay off, the drill comes on.
        assert!(!toggle(&mut off, &drill, &kinds));
        assert_eq!(off, vec![Some("create:mechanical_saw".into())]);
        let mut actors = vec![
            Actor::new([0, 0, 0], Kind::Drill, Dir::East, 0),
            Actor::new([1, 0, 0], Kind::Saw, Dir::East, 0),
        ];
        let mut effects = Vec::new();
        set_active(&mut actors, &drill, false, &mut effects);
        assert!(actors[0].disabled && !actors[1].disabled);
        set_active(&mut actors, &None, true, &mut effects);
        assert!(!actors[0].disabled);
    }

    /// Another mod's drill acting as Create's is turned off by its own block's item, not by
    /// Create's drill (`MovementBehaviour.canBeDisabledVia`: `new ItemStack(block)`).
    #[test]
    fn another_mods_actor_is_turned_off_by_its_own_item() {
        let (drill, copper): (Filter, Filter) = (
            Some("create:mechanical_drill".into()),
            Some("mymod:copper_drill".into()),
        );
        let mut theirs = Actor::new([1, 0, 0], Kind::Drill, Dir::East, 0);
        theirs.item = Some("mymod:copper_drill".into());
        assert_eq!(theirs.disabled_via(), "mymod:copper_drill");
        let mut actors = vec![Actor::new([0, 0, 0], Kind::Drill, Dir::East, 0), theirs];
        assert_eq!(actors[0].disabled_via(), "create:mechanical_drill");
        let mut effects = Vec::new();
        set_active(&mut actors, &drill, false, &mut effects);
        assert!(actors[0].disabled && !actors[1].disabled);
        set_active(&mut actors, &None, true, &mut effects);
        set_active(&mut actors, &copper, false, &mut effects);
        assert!(!actors[0].disabled && actors[1].disabled);
        // With everything off, a click on Create's drill leaves the other mod's drill off.
        let mut off = vec![None];
        let kinds: Vec<&str> = actors.iter().map(Actor::disabled_via).collect();
        assert!(!toggle(&mut off, &drill, &kinds));
        assert_eq!(off, vec![copper]);
    }

    /// Another mod's drill with no item has the empty stack (`new ItemStack(block)`): a filter
    /// never names it (`isSameFilter`), so only controls without a filter turn it off, and with
    /// everything off a click on another kind puts the empty stack back, which reads as all.
    #[test]
    fn another_mods_actor_with_no_item_is_turned_off_only_by_all() {
        let drill: Filter = Some("create:mechanical_drill".into());
        let mut theirs = Actor::new([1, 0, 0], Kind::Drill, Dir::East, 0);
        theirs.item = Some(String::new());
        assert_eq!(theirs.disabled_via(), "");
        let mut actors = vec![Actor::new([0, 0, 0], Kind::Drill, Dir::East, 0), theirs];
        let mut effects = Vec::new();
        set_active(&mut actors, &drill, false, &mut effects);
        assert!(actors[0].disabled && !actors[1].disabled);
        set_active(&mut actors, &None, false, &mut effects);
        assert!(actors[0].disabled && actors[1].disabled);
        let mut off = vec![None];
        let kinds: Vec<&str> = actors.iter().map(Actor::disabled_via).collect();
        assert!(!toggle(&mut off, &drill, &kinds));
        assert_eq!(off, vec![None]);
    }

    #[test]
    fn controls_set_off_turn_their_kind_off_as_the_contraption_starts() {
        let drill: Filter = Some("create:mechanical_drill".into());
        let mut carried = Carried {
            actors: vec![
                Actor::new([0, 0, 0], Kind::Drill, Dir::East, 0),
                Actor::new([0, 1, 0], Kind::Roller, Dir::East, 0),
            ],
            ..Default::default()
        };
        let mut c = Controls {
            filter: drill.clone(),
            ..Default::default()
        };
        // A click turns it off, redstone keeps it off while powered and turns it on after.
        assert!(!c.click());
        assert!(!c.powered(false));
        assert!(c.powered(true) && c.disabled);
        assert!(c.powered(false) && !c.disabled);
        c.click();
        let on = Controls::default();
        start_moving(&mut carried, &[c.clone(), c.clone(), on]);
        assert_eq!(carried.disabled, vec![drill.clone()]);
        assert!(carried.actors[0].disabled && !carried.actors[1].disabled);
        // Put back: off while its kind, or everything, is off.
        assert!(stays_disabled(&carried.disabled, &drill));
        assert!(!stays_disabled(&carried.disabled, &None));
        assert!(stays_disabled(&[None], &drill));
    }

    /// `isSameFilter` is `isSameItemSameComponents`: a drill with a name names no drill, as the
    /// actor's own item (`canBeDisabledVia`) is a new stack; everything off still holds it.
    #[test]
    fn controls_compare_the_whole_item() {
        use crate::filter::Spec;
        let named: Filter = Some(crate::filter::Filter::compile(&Spec {
            components: "named".into(),
            ..Spec::item("create:mechanical_drill")
        }));
        let mut actors = vec![Actor::new([0, 0, 0], Kind::Drill, Dir::East, 0)];
        set_active(&mut actors, &named, false, &mut Vec::new());
        assert!(!actors[0].disabled);
        let drill: Filter = Some("create:mechanical_drill".into());
        let mut off = Vec::new();
        assert!(toggle(&mut off, &drill, &[]) && toggle(&mut off, &named, &[]));
        assert_eq!(off, [drill.clone(), named.clone()]);
        assert!(!toggle(&mut off, &named, &[]));
        assert_eq!(off, std::slice::from_ref(&drill));
        assert!(stays_disabled(&off, &drill) && !stays_disabled(&off, &named));
    }

    #[test]
    fn value_slots_turn_with_the_block() {
        let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6);
        assert!(near(
            controls_slot(Dir::South).0,
            [0.5, 14.0 / 16.0, 5.5 / 16.0]
        ));
        assert!(near(
            controls_slot(Dir::North).0,
            [0.5, 14.0 / 16.0, 10.5 / 16.0]
        ));
        assert!(near(
            controls_slot(Dir::East).0,
            [5.5 / 16.0, 14.0 / 16.0, 0.5]
        ));
        assert!(near(
            controls_slot(Dir::West).0,
            [10.5 / 16.0, 14.0 / 16.0, 0.5]
        ));
        // A roller facing north: turned 0 from (11, 15.5, 11); its mode box 6 px to the west.
        assert!(near(
            roller_slot(Dir::North, true).0,
            [11.0 / 16.0, 15.5 / 16.0, 11.0 / 16.0]
        ));
        assert!(near(
            roller_slot(Dir::North, false).0,
            [5.0 / 16.0, 15.5 / 16.0, 11.0 / 16.0]
        ));
        assert!(near(
            roller_slot(Dir::South, true).0,
            [5.0 / 16.0, 15.5 / 16.0, 5.0 / 16.0]
        ));
    }

    /// A roller's world: blocks by position (hardness, falling), the pave block's positions,
    /// and the storage's material.
    struct Ground {
        solid: HashMap<[i32; 3], f32>,
        paved: std::cell::RefCell<Vec<[i32; 3]>>,
        material: u32,
        loaded_below: i32,
    }

    impl Probe for Ground {
        fn breakable(&self, kind: Kind, pos: [i32; 3]) -> Option<f32> {
            assert_eq!(kind, Kind::Roller);
            if self.paved.borrow().contains(&pos) {
                return Some(1.5);
            }
            self.solid.get(&pos).copied()
        }
        fn falling(&self, _: [i32; 3]) -> bool {
            false
        }
        fn material(&self, filter: Option<&crate::filter::Filter>) -> u32 {
            assert!(filter.unwrap().is_plain("minecraft:cobblestone"));
            self.material - self.paved.borrow().len() as u32
        }
        fn fill(&self, pos: [i32; 3], _: Option<&str>) -> Fill {
            if pos[1] < self.loaded_below {
                Fill::Blocked
            } else if self.paved.borrow().contains(&pos) {
                Fill::Same
            } else if self.solid.contains_key(&pos) {
                Fill::Blocked
            } else {
                Fill::Open
            }
        }
        fn is_pave(&self, pos: [i32; 3], _: &str, slab: bool) -> bool {
            !slab && self.paved.borrow().contains(&pos)
        }
    }

    /// A roller facing east pushed east at 0.125 a tick, its block at y 2 (paving y 0); the
    /// world takes each effect.
    fn roll(ground: &mut Ground, mode: RollingMode, ticks: usize) -> Vec<Effect> {
        let mut a = Actor::new([0, 2, 0], Kind::Roller, Dir::East, -1);
        a.filter = Some("minecraft:cobblestone".into());
        a.mode = mode;
        let mut offset = 0.0;
        let mut stalled = false;
        let mut all = Vec::new();
        for _ in 0..ticks {
            if !stalled {
                offset += 0.125;
            }
            let mut effects = Vec::new();
            let pos = translated_position(&a, [offset, 0.0, 0.0]);
            stalled = a.tick(pos, Dir::East, CONTROLLED_LOWER, ground, &mut effects);
            for e in &effects {
                match *e {
                    Effect::Destroy(p) => {
                        ground.solid.remove(&p);
                        ground.paved.borrow_mut().retain(|q| *q != p);
                    }
                    Effect::Pave(p) => ground.paved.borrow_mut().push(p),
                    _ => {}
                }
            }
            all.extend(effects);
        }
        all
    }

    #[test]
    fn a_roller_paves_under_its_drum_and_clears_its_tunnel() {
        // Tunnel mode over a gap at x 2 and stone in the way at x 4 (drum level y 1) and y 2.
        let mut ground = Ground {
            solid: HashMap::from([([4, 1, 0], 1.5), ([4, 2, 0], 1.5)]),
            paved: Default::default(),
            material: 64,
            loaded_below: -100,
        };
        // The ground of x 1..5 is solid except x 2.
        for x in [1, 3, 4, 5, 6] {
            ground.solid.insert([x, 0, 0], 0.6);
        }
        let effects = roll(&mut ground, RollingMode::TunnelPave, 300);
        let paved: Vec<[i32; 3]> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Pave(p) => Some(*p),
                _ => None,
            })
            .collect();
        let destroyed: Vec<[i32; 3]> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Destroy(p) => Some(*p),
                _ => None,
            })
            .collect();
        // With material, each ground block is broken and paved again; the gap is paved; the
        // stone at drum level and its own level is broken.
        assert!(paved.contains(&[2, 0, 0]), "{paved:?}");
        assert!(destroyed.contains(&[4, 1, 0]) && destroyed.contains(&[4, 2, 0]));
        assert!(destroyed.contains(&[3, 0, 0]) && paved.contains(&[3, 0, 0]));
        assert!(ground.paved.borrow().contains(&[4, 0, 0]));
    }

    /// `getStateToPaveWith`: a filter item is no `BlockItem`, so the roller has air to pave with:
    /// it leaves the ground, clears its tunnel, and fills nothing in the other modes, however much
    /// the filter would pass.
    #[test]
    fn a_roller_with_a_filter_item_paves_with_air() {
        struct Listed(HashMap<[i32; 3], f32>);
        impl Probe for Listed {
            fn breakable(&self, _: Kind, pos: [i32; 3]) -> Option<f32> {
                self.0.get(&pos).copied()
            }
            fn falling(&self, _: [i32; 3]) -> bool {
                false
            }
            fn material(&self, filter: Option<&crate::filter::Filter>) -> u32 {
                assert!(filter.unwrap().is_filter_item());
                64
            }
            fn paves(&self, item: &str) -> bool {
                item != crate::filter::FILTER
            }
            fn fill(&self, _: [i32; 3], item: Option<&str>) -> Fill {
                assert_eq!(item, None);
                Fill::Open
            }
        }
        let ground = Listed(HashMap::from([([1, 0, 0], 0.6), ([1, 1, 0], 1.5)]));
        for (mode, broken) in [
            (RollingMode::TunnelPave, vec![[1, 1, 0]]),
            (RollingMode::StraightFill, vec![]),
            (RollingMode::WideFill, vec![]),
        ] {
            let mut a = Actor::new([0, 2, 0], Kind::Roller, Dir::East, -1);
            a.filter = Some(crate::filter::FILTER.into());
            a.mode = mode;
            assert_eq!(a.roller_breaks([1, 0, 0], &ground, &[]), broken);
            let mut effects = Vec::new();
            a.pave([1, 0, 0], &ground, &mut effects, &[]);
            let tunnel = mode == RollingMode::TunnelPave;
            let air = tunnel.then_some(Effect::Pave([1, 0, 0]));
            assert_eq!(effects, Vec::from_iter(air));
        }
    }

    #[test]
    fn rollers_fill_down_straight_or_wide() {
        // Nothing under it down to y -3 (solid below, at y -4).
        let mut ground = Ground {
            solid: HashMap::new(),
            paved: Default::default(),
            material: 1000,
            loaded_below: -3,
        };
        let effects = roll(&mut ground, RollingMode::StraightFill, 40);
        let at_x1: Vec<[i32; 3]> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Pave(p) if p[0] == 1 => Some(*p),
                _ => None,
            })
            .collect();
        // One layer a visit from the top down (filled layers pass), each placing holding it 2
        // ticks and visiting again, down to the blocked one.
        assert_eq!(at_x1, vec![[1, 0, 0], [1, -1, 0], [1, -2, 0], [1, -3, 0]]);
        // Wide: the layers below the first spread a plus of five (radius `(depth + 1) / 2`).
        let mut ground = Ground {
            solid: HashMap::new(),
            paved: Default::default(),
            material: 1000,
            loaded_below: -2,
        };
        let effects = roll(&mut ground, RollingMode::WideFill, 20);
        let at_x1: Vec<[i32; 3]> = effects
            .iter()
            .filter_map(|e| match e {
                Effect::Pave(p) if p[1] < 0 || p[0] == 1 => Some(*p),
                _ => None,
            })
            .take(11)
            .collect();
        assert_eq!(
            at_x1,
            vec![
                [1, 0, 0],
                [0, -1, 0],
                [1, -1, -1],
                [1, -1, 0],
                [1, -1, 1],
                [2, -1, 0],
                [0, -2, 0],
                [1, -2, -1],
                [1, -2, 0],
                [1, -2, 1],
                [2, -2, 0]
            ]
        );
        // No material: nothing.
        let mut ground = Ground {
            solid: HashMap::new(),
            paved: Default::default(),
            material: 0,
            loaded_below: -2,
        };
        assert!(
            roll(&mut ground, RollingMode::StraightFill, 40)
                .iter()
                .all(|e| matches!(e, Effect::Entities { .. }))
        );
    }

    #[test]
    fn a_bearing_s_actors_turn_with_it() {
        use crate::kinetics::Axis;
        // A drill one block up from a bearing facing up, pointing east, turned a quarter about y.
        let d = Actor::new([1, 1, 0], Kind::Drill, Dir::East, -1);
        let at = turned_position(&d, [0, 0, 0], Axis::Y, 90.0);
        // Its working point (0.65 past its block's centre, east) goes from x 2.15 to z -1.15.
        assert!((at[0] - 0.5).abs() < 1e-9 && (at[1] - 1.5).abs() < 1e-9);
        assert!(
            (at[2] - (0.5 - 1.0 - d.kind.reach(d.facing))).abs() < 1e-9,
            "{at:?}"
        );
        assert_eq!(turned_facing(Dir::East, Axis::Y, 90.0), Dir::North);
        assert_eq!(turned_facing(Dir::East, Axis::Y, 30.0), Dir::East);
        assert_eq!(turned_facing(Dir::Up, Axis::Y, 90.0), Dir::Up);
        // The relative motion is turned back: moving north at 90°, it moves east in its frame.
        let back = turn_vec([0.0, 0.0, -1.0], Axis::Y, -90.0);
        assert!((back[0] - 1.0).abs() < 1e-9 && back[2].abs() < 1e-9);
    }

    #[test]
    fn a_cart_s_actors_turn_and_pitch_with_it() {
        use crate::kinetics::Axis;
        // A drill a block east of a cart's anchor, facing east; the contraption turned a quarter
        // (no initial turn) and pitched 45°: `Y(angle - base) · Z(pitch) · Y(base)`.
        let d = Actor::new([1, 0, 0], Kind::Drill, Dir::East, -1);
        let flat = posed_position(&d, [10.5, 64.5, 20.5], &one_turn(Axis::Y, 90.0));
        assert!((flat[0] - 10.5).abs() < 1e-9 && (flat[2] - (20.5 - 1.65)).abs() < 1e-9);
        let turns = [(Axis::Y, 0.0), (Axis::Z, 45.0), (Axis::Y, 0.0)];
        let up = posed_position(&d, [0.5, 0.5, 0.5], &turns);
        let r = 1.65 / 2f64.sqrt();
        assert!(
            (up[0] - (0.5 + r)).abs() < 1e-9 && (up[1] - (0.5 + r)).abs() < 1e-9,
            "{up:?}"
        );
        // Back again: a motion turned by the turns comes back as it was.
        let v = [0.3, -0.2, 0.7];
        let w = unturn(turn_all(v, &turns), &turns);
        assert!((0..3).all(|i| (w[i] - v[i]).abs() < 1e-12));
    }

    #[test]
    fn a_stalled_deployer_punches_again_every_21st_tick() {
        let world = World(HashMap::new());
        let mut a = Actor::new([0; 3], Kind::Deployer, Dir::East, -1);
        let mut effects = Vec::new();
        a.tick([0.5, 0.5, 0.5], Dir::East, 0.0, &world, &mut effects);
        // Its first move visits where it is.
        a.tick([0.6, 0.5, 0.5], Dir::East, 0.0, &world, &mut effects);
        assert_eq!(effects, vec![Effect::Deploy([0, 0, 0])]);
        // Its fake player breaks a block: the glue stalls it.
        a.stall = true;
        let mut punches = Vec::new();
        for tick in 1..=42 {
            let mut e = Vec::new();
            a.tick([0.6, 0.5, 0.5], Dir::East, 0.0, &world, &mut e);
            if e.contains(&Effect::Redeploy) {
                punches.push(tick);
            }
        }
        assert_eq!(punches, vec![21, 42]);
    }

    /// The effects of an actor facing `facing` as it moves one block at a time along `way`.
    fn along(kind: Kind, facing: Dir, way: Dir, steps: i32) -> Vec<Vec<Effect>> {
        let world = World(HashMap::new());
        let mut a = Actor::new([0; 3], kind, facing, -1);
        (0..=steps)
            .map(|k| {
                let at = way.offset().map(|o| f64::from(o * k));
                let mut effects = Vec::new();
                let position = translated_position(&a, at);
                a.tick(position, facing, CONTROLLED_LOWER, &world, &mut effects);
                effects
            })
            .collect()
    }

    #[test]
    fn deployers_and_contacts_work_whichever_way_they_move() {
        for facing in Dir::ALL {
            for way in Dir::ALL {
                let cell = |reach: i32, k: i32| {
                    let (f, w) = (facing.offset(), way.offset());
                    [0, 1, 2].map(|i| f[i] * reach + w[i] * k)
                };
                let deployed: Vec<Vec<Effect>> = (0..=3)
                    .map(|k| {
                        (k > 0)
                            .then(|| Effect::Deploy(cell(2, k)))
                            .into_iter()
                            .collect()
                    })
                    .collect();
                assert_eq!(
                    along(Kind::Deployer, facing, way, 3),
                    deployed,
                    "a deployer facing {facing:?} moving {way:?}"
                );
                assert_eq!(
                    along(Kind::Contact, facing, way, 3),
                    [
                        vec![],
                        vec![],
                        vec![Effect::Contact(cell(1, 2))],
                        vec![Effect::ContactLeft(cell(1, 2)), Effect::Contact(cell(1, 3))],
                    ],
                    "a contact facing {facing:?} moving {way:?}"
                );
            }
        }
    }

    #[test]
    fn deployers_and_contacts_turned_off_do_nothing() {
        for kind in [Kind::Deployer, Kind::Contact] {
            for way in [Dir::East, Dir::West] {
                let world = World(HashMap::new());
                let mut a = Actor::new([0; 3], kind, Dir::East, -1);
                a.disabled = true;
                let mut effects = Vec::new();
                for k in 0..4 {
                    let at = way.offset().map(|o| f64::from(o * k));
                    let position = translated_position(&a, at);
                    a.tick(position, Dir::East, CONTROLLED_LOWER, &world, &mut effects);
                }
                assert!(!a.active() && effects.is_empty(), "{kind:?} {way:?}");
            }
        }
    }

    #[test]
    fn a_deployer_holding_its_structure_as_it_moves_away_punches_on_and_lets_go() {
        let world = World(HashMap::new());
        let mut a = Actor::new([0; 3], Kind::Deployer, Dir::East, -1);
        let tick = |a: &mut Actor, x: f64| {
            let mut e = Vec::new();
            let held = a.tick([x, 0.5, 0.5], Dir::East, 0.0, &world, &mut e);
            (held, e)
        };
        tick(&mut a, 2.5);
        assert_eq!(tick(&mut a, 1.5).1, [Effect::Deploy([1, 0, 0])]);
        a.stall = true;
        for k in 1..=20 {
            assert_eq!(tick(&mut a, 1.5), (true, vec![]), "tick {k}");
        }
        assert_eq!(tick(&mut a, 1.5), (true, vec![Effect::Redeploy]));
        a.stall = false;
        assert_eq!(tick(&mut a, 1.4), (false, vec![]));
        assert_eq!(tick(&mut a, 0.9), (false, vec![Effect::Deploy([0, 0, 0])]));
    }

    #[test]
    fn a_contact_turned_round_lets_go_of_what_it_powered() {
        let world = World(HashMap::new());
        let mut a = Actor::new([0; 3], Kind::Contact, Dir::East, -1);
        let mut tick = |x: f64| {
            let mut e = Vec::new();
            a.tick([x, 0.5, 0.5], Dir::East, 0.0, &world, &mut e);
            e
        };
        tick(1.15);
        tick(1.4);
        assert_eq!(tick(2.1), [Effect::Contact([2, 0, 0])]);
        assert_eq!(
            tick(1.9),
            [Effect::ContactLeft([2, 0, 0]), Effect::Contact([1, 0, 0])]
        );
    }

    #[test]
    fn breakers_hurt_and_throw_what_they_pass() {
        assert!((entity_damage([0.0, 0.0, 0.125]) - 3.612).abs() < 1e-3);
        assert_eq!(entity_damage([0.0; 3]), 2.0);
        assert_eq!(entity_damage([0.0, 0.0, 10.0]), 10.0);
        assert_eq!(throw_boost([0.0, 0.0, 1.0]), [0.0, 0.25, 1.0]);
        let b = throw_boost([8.0, 0.0, 0.0]);
        assert!((length(b) - 4.0).abs() < 1e-9 && (b[1] / b[0] - 0.25).abs() < 1e-9);
    }

    #[test]
    fn a_moving_contact_powers_what_it_passes_and_lets_go_after() {
        let world = World(HashMap::new());
        let mut a = Actor::new([0; 3], Kind::Contact, Dir::South, -1);
        let mut e = Vec::new();
        // Not where it started from.
        a.tick([0.5, 0.5, 1.15], Dir::South, 0.0, &world, &mut e);
        a.tick([0.6, 0.5, 1.15], Dir::South, 0.0, &world, &mut e);
        assert!(e.is_empty());
        a.tick([1.5, 0.5, 1.15], Dir::South, 0.0, &world, &mut e);
        assert_eq!(e, vec![Effect::Contact([1, 0, 1])]);
        e.clear();
        a.tick([2.5, 0.5, 1.15], Dir::South, 0.0, &world, &mut e);
        assert_eq!(
            e,
            vec![Effect::ContactLeft([1, 0, 1]), Effect::Contact([2, 0, 1])]
        );
        e.clear();
        a.cancel(&mut e);
        assert_eq!(e, vec![Effect::ContactLeft([2, 0, 1])]);
    }

    #[test]
    fn an_interface_points_somewhere_only_near_a_direction() {
        use crate::kinetics::Axis;
        let at = |deg| facing_if_valid(Dir::East, &one_turn(Axis::Y, deg));
        assert_eq!(at(0.0), Some(Dir::East));
        assert_eq!(at(28.0), Some(Dir::East));
        assert_eq!(at(30.0), None);
        assert_eq!(at(90.0), Some(Dir::North));
        assert_eq!(at(-90.0), Some(Dir::South));
        assert_eq!(at(135.0), None);
    }

    /// A stationary interface at `[3, 0, 0]` facing west.
    struct Interfaces(crate::psi::Stationary);
    impl crate::psi::World for Interfaces {
        fn interface_at(
            &self,
            pos: [i32; 3],
            facing: Dir,
            interface: crate::mounted_fluids::Interface,
        ) -> bool {
            interface == crate::mounted_fluids::Interface::ITEM
                && pos == [3, 0, 0]
                && facing == Dir::East
                && !self.0.powered
        }
        fn stationary(&mut self, pos: [i32; 3]) -> Option<&mut crate::psi::Stationary> {
            (pos == [3, 0, 0]).then_some(&mut self.0)
        }
    }

    #[test]
    fn an_interface_on_a_turning_structure_stops_it_facing_a_stationary_one() {
        use crate::kinetics::Axis;
        let key = [7, 7, 7];
        let mut world = Interfaces(crate::psi::Stationary::default());
        let mut a = Actor::new(
            [1, 0, 0],
            Kind::Interface {
                fluid: false,
                identity: 0,
                kind: 0,
            },
            Dir::East,
            -1,
        );
        let mut deg = 300.0f64;
        let mut stalled_at = None;
        let mut connected = false;
        let mut released = false;
        for _ in 0..200 {
            a.turns = one_turn(Axis::Y, deg);
            let position = posed_position(&a, [0.5; 3], &a.turns);
            let stall = a.tick_interface(position, &mut world, key);
            connected |= world.0.can_transfer() == Some(key);
            if stall && stalled_at.is_none() {
                stalled_at = Some(deg);
            }
            if stalled_at.is_some() && !stall {
                released = true;
            }
            world.0.tick();
            if !stall {
                deg += 4.8;
            }
        }
        let stalled_at = stalled_at.expect("it never stopped");
        assert!((stalled_at - 360.0).abs() <= 4.8, "stopped at {stalled_at}");
        assert!(connected && released);
        assert_eq!(world.0.connected, None, "let go once it turned away");
    }

    #[test]
    fn an_interface_at_rest_connects_on_its_first_movement() {
        let key = [7, 7, 7];
        let mut world = Interfaces(crate::psi::Stationary::default());
        let mut a = Actor::new(
            [1, 0, 0],
            Kind::Interface {
                fluid: false,
                identity: 0,
                kind: 0,
            },
            Dir::East,
            -1,
        );
        let rest = [2.5, 0.5, 0.5];
        // The first tick only notes where it is; the second has no motion and still visits.
        a.tick_interface(rest, &mut world, key);
        a.tick_interface(rest, &mut world, key);
        assert!(
            world.0.is_connected(),
            "an interface at rest never connected"
        );
        let mut still = Actor::new([1, 0, 0], Kind::Roller, Dir::East, -1);
        assert!(!still.trigger(rest, [2, 0, 0]));
        assert!(
            !still.trigger(rest, [2, 0, 0]),
            "only an interface ignores motion"
        );
    }

    #[test]
    fn an_interface_meets_only_its_own_block_identity() {
        struct Fuel(crate::psi::Stationary);
        impl crate::psi::World for Fuel {
            fn interface_at(
                &self,
                pos: [i32; 3],
                facing: Dir,
                interface: crate::mounted_fluids::Interface,
            ) -> bool {
                interface == crate::mounted_fluids::Interface::new(true, 5)
                    && pos == [3, 0, 0]
                    && facing == Dir::East
                    && !self.0.powered
            }
            fn stationary(&mut self, pos: [i32; 3]) -> Option<&mut crate::psi::Stationary> {
                (pos == [3, 0, 0]).then_some(&mut self.0)
            }
        }
        let mut world = Fuel(crate::psi::Stationary::default());
        let key = [7, 7, 7];
        let rest = [2.5, 0.5, 0.5];
        let mut fuel = Actor::new(
            [1, 0, 0],
            Kind::Interface {
                fluid: true,
                identity: 5,
                kind: 0,
            },
            Dir::East,
            -1,
        );
        fuel.tick_interface(rest, &mut world, key);
        fuel.tick_interface(rest, &mut world, key);
        assert_eq!(world.0.connected, Some(key));
        let mut other = Actor::new(
            [1, 0, 0],
            Kind::Interface {
                fluid: true,
                identity: 6,
                kind: 0,
            },
            Dir::East,
            -1,
        );
        other.tick_interface(rest, &mut world, key);
        assert_eq!(other.interface.working, None);
        assert_eq!(world.0.connected, Some(key));
    }

    #[test]
    fn a_lit_campfire_smokes_where_it_is_and_never_stalls() {
        assert_eq!(
            Kind::of_vanilla("minecraft:campfire", &[("lit", "false")]),
            None
        );
        let kind = Kind::of_vanilla(
            "minecraft:soul_campfire",
            &[("lit", "true"), ("signal_fire", "true")],
        );
        assert_eq!(
            kind,
            Some(Kind::Campfire {
                soul: true,
                signal: true
            })
        );
        let world = World(HashMap::from([([1, 0, 0], (1.5, false))]));
        let mut a = Actor::new([0, 0, 0], kind.unwrap(), Dir::Up, -1);
        let mut effects = Vec::new();
        for x in [0.5, 1.5] {
            assert!(!a.tick(
                [x, 0.5, 0.5],
                Dir::Up,
                CONTROLLED_LOWER,
                &world,
                &mut effects
            ));
        }
        let at: Vec<_> = effects
            .iter()
            .map(|e| match e {
                Effect::Smoke { at, signal: true } => at[0],
                e => panic!("{e:?}"),
            })
            .collect();
        assert_eq!(at, vec![0.5, 1.5]);
        a.disabled = true;
        a.tick(
            [2.5, 0.5, 0.5],
            Dir::Up,
            CONTROLLED_LOWER,
            &world,
            &mut effects,
        );
        assert_eq!(effects.len(), 2);
    }

    /// `Contraption.stop`: the context forgets where it was and how it moved. A breaker leaves its
    /// block and works on none until it moves again; an interface keeps its connection.
    #[test]
    fn a_stopped_structures_actors_work_on_nothing_until_it_moves() {
        let world = World(HashMap::from([([1, 0, 0], (1.5, false))]));
        let mut a = Actor::new([0, 0, 0], Kind::Drill, Dir::East, -1);
        let mut effects = Vec::new();
        let mut tick = |a: &mut Actor, x: f64| {
            let at = [x, 0.5, 0.5];
            let stall = a.tick(at, Dir::East, CONTROLLED_LOWER, &world, &mut effects);
            (stall, std::mem::take(&mut effects))
        };
        tick(&mut a, 0.9);
        assert!(tick(&mut a, 1.0).0);
        let mut stopped = Vec::new();
        a.stop(&mut stopped);
        assert_eq!(stopped, [Effect::Crack([1, 0, 0], -1)]);
        assert_eq!((a.breaking, a.stall, a.position), (None, false, None));
        assert_eq!((a.motion, a.relative_motion), ([0.0; 3], [0.0; 3]));
        for _ in 0..300 {
            assert_eq!(tick(&mut a, 1.0), (false, vec![]));
        }
        // Moving on inside the block visits nothing new; reaching it again does.
        assert!(!tick(&mut a, 1.1).0);
        assert!(!tick(&mut a, 0.9).0);
        assert!(tick(&mut a, 1.0).0);

        let mut held = Actor::new(
            [0, 0, 0],
            Kind::Interface {
                fluid: false,
                identity: 0,
                kind: 0,
            },
            Dir::East,
            -1,
        );
        held.interface.working = Some([1, 0, 0]);
        held.stall = true;
        let mut contact = Actor::new([0, 0, 0], Kind::Contact, Dir::East, -1);
        contact.reference = Some([2, 0, 0]);
        let mut effects = Vec::new();
        held.stop(&mut effects);
        contact.stop(&mut effects);
        assert_eq!(
            (held.interface.working, held.stall),
            (Some([1, 0, 0]), true)
        );
        assert_eq!(effects, [Effect::ContactLeft([2, 0, 0])]);
    }
}
