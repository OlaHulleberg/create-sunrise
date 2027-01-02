//! The one fake server the trains' tests share. Its container, item and attachment journal is
//! the SDK fake's; this adapter supplies the level's block reads and writes, and, for the cart
//! assembly tests, the carts and the rider's lifecycle.

use crate::glue::{server::ServerLevel, states, temp_dir::TempDir, world::with_world};
use crate::platform::__private::game::Fields as _;
use crate::platform::__private::game::{BackendMutRefOf, BackendRefOf};
use crate::platform::prelude::*;
use crate::platform::testing::{FakeHost, FakeJournal, FakeTank};
use crate::platform::{
    AttachmentError, AttachmentStore, BackendMutRef, BackendRef, BlockCapabilitySite,
    BlockEntityRef, BlockKey, BlockShapeKind, BlockSide, BlockState, BlockStateError,
    BlockStateRange, BlockUpdateFlags, Compound, CreativeModeTabs, CreativeTabReadError,
    CriterionTest, DimensionKey, EntityRef, EntitySpawn, EntityTypeKey, EntityUuid, FluidKey,
    FluidStack, FluidState, Hand, Hooks, Host, HostSide, Identifier, ItemKey, ItemStack,
    ItemStackView, LevelHost, LevelReadError, LevelRef, LevelWriteError, MinecartRef, ModEntry,
    MoveWriteError, NbtDataType, NbtUpgradeError, NeighbourUpdate, PlayerRef, PushReaction,
    Registrar, RegistrationContext, RegistryEntry, RegistryName, RemovalReason, ServerHost,
    ServerTickPhase, SpawnBody, StackWriteError, StartRidingRefusal, StateConstraint, Tag, TagKey,
    TagMembers, Tags, Text, TextFormError, TransactionContext, TransactionScopeError,
    TriggerCriterionError,
};
use create_engine::glue::Glue;
use create_engine::world::CreateWorld;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

pub(super) const MIN_Y: i32 = -64;
pub(super) const HEIGHT: i32 = 384;
/// The highest block of the fake level.
pub(in crate::glue) const TOP_Y: i32 = MIN_Y + HEIGHT - 1;

pub(in crate::glue) const AIR: &str = "minecraft:air";
pub(in crate::glue) const BARREL: &str = "minecraft:barrel";
pub(in crate::glue) const DISPENSER: &str = "minecraft:dispenser";
pub(in crate::glue) const STONE: &str = "minecraft:stone";
pub(in crate::glue) const SLIME: &str = "minecraft:slime_block";
pub(in crate::glue) const WOOL: &str = "minecraft:red_wool";
pub(in crate::glue) const SPAWNER: &str = "minecraft:spawner";
pub(in crate::glue) const ASSEMBLER: &str = "create:cart_assembler";
/// Assemblers on a regular rail: along x, along z, and along x pointing the other way.
pub(in crate::glue) const ASSEMBLER_EAST_WEST: &str =
    "create:cart_assembler[backwards=false,powered=false,rail_type=regular,shape=east_west]";
pub(in crate::glue) const ASSEMBLER_NORTH_SOUTH: &str =
    "create:cart_assembler[backwards=false,powered=false,rail_type=regular,shape=north_south]";
pub(super) const ASSEMBLER_EAST_WEST_BACKWARDS: &str =
    "create:cart_assembler[backwards=true,powered=false,rail_type=regular,shape=east_west]";
/// A controller rail along z, the same along x (the wrench turns the shape before `backwards`),
/// and the one a clockwise wrench makes of it.
pub(super) const CONTROLLER_RAIL: &str =
    "create:controller_rail[backwards=false,power=0,shape=north_south,waterlogged=false]";
const CONTROLLER_RAIL_EAST_WEST: &str =
    "create:controller_rail[backwards=false,power=0,shape=east_west,waterlogged=false]";
pub(super) const CONTROLLER_RAIL_TURNED: &str =
    "create:controller_rail[backwards=true,power=0,shape=east_west,waterlogged=false]";
const ANCHOR: &str = "create:minecart_anchor[axis=x]";
pub(in crate::glue) const BELT: &str = "create:belt[facing=south,part=start,slope=horizontal]";
pub(in crate::glue) const BELT_END: &str = "create:belt[facing=south,part=end,slope=horizontal]";
pub(in crate::glue) const BELT_EAST: &str = "create:belt[facing=east,part=start,slope=horizontal]";
pub(in crate::glue) const BELT_MIDDLE_EAST: &str =
    "create:belt[facing=east,part=middle,slope=horizontal]";
pub(in crate::glue) const BELT_END_EAST: &str =
    "create:belt[facing=east,part=end,slope=horizontal]";
pub(in crate::glue) const BELT_MIDDLE: &str =
    "create:belt[facing=south,part=middle,slope=horizontal]";
pub(in crate::glue) const BELT_VERTICAL: &str =
    "create:belt[facing=south,part=start,slope=vertical]";
pub(in crate::glue) const BELT_VERTICAL_TURNED: &str =
    "create:belt[facing=west,part=end,slope=vertical]";
pub(in crate::glue) const SHAFT_X: &str = "create:shaft[axis=x,waterlogged=false]";
pub(super) const MINECART: &str = "minecraft:minecart";
pub(super) const VILLAGER: &str = "minecraft:villager";
pub(super) const ITEM_DISPLAY: &str = "minecraft:item_display";
const ITEM: &str = "minecraft:item";
/// The first id of the seat tests' entities, past any cart's.
const SEAT_KINDS_FROM: u32 = 900;
/// The id of the item entity that declares the kind, and past it those spawned with
/// [`TestServer::item_entities`] set.
const ITEM_ENTITIES_FROM: u32 = 7000;
/// The kinds of mobs that hunt ([`TestServer::hunts`]), and the first id they are declared by.
const HUNTERS: [&str; 3] = ["minecraft:zombie", "minecraft:wolf", "minecraft:bee"];
const HUNTER_KINDS_FROM: u32 = 9_000_000;
/// The first id of the fake players' entities.
/// A block's own answer to a click on the server.
pub(in crate::glue) type BlockUse = fn(
    &mut dyn crate::platform::ServerHost,
    BlockState,
    &crate::platform::BlockClick<'_>,
) -> Option<crate::platform::InteractionResult>;
const FAKE_PLAYERS_FROM: u32 = 5000;
const DIAMOND: &str = "minecraft:diamond";
pub(super) const COAL: &str = "minecraft:coal";
const SAND_PAPER: &str = "create:sand_paper";
const PACKAGE: &str = "create:cardboard_package_12x12";
pub(in crate::glue) const CONTROLS: &str = "create:contraption_controls";
pub(in crate::glue) const ROLLER: &str = "create:mechanical_roller[facing=north]";
pub(in crate::glue) const FLUID_TANK: &str = "create:fluid_tank";
pub(in crate::glue) const BASIN: &str = "create:basin";
pub(in crate::glue) const PORTABLE_FLUID_INTERFACE: &str =
    "create:portable_fluid_interface[facing=north,powered=false]";
pub(in crate::glue) const PORTABLE_STORAGE_INTERFACE: &str =
    "create:portable_storage_interface[facing=north,powered=false]";
pub(in crate::glue) const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
pub(in crate::glue) const MOTOR: &str = "create:creative_motor[facing=east]";
/// A motor under a mechanical bearing, both facing up at the block above them.
pub(in crate::glue) const MOTOR_UP: &str = "create:creative_motor[facing=up]";
pub(in crate::glue) const BEARING_UP: &str = "create:mechanical_bearing[facing=up]";
/// A small cogwheel on y: between the motor and the bearing, with room for a second one beside.
pub(in crate::glue) const COG_Y: &str = "create:cogwheel[axis=y]";
/// A gantry along +x: the shaft line's states by place in it, and a carriage on its middle one.
pub(in crate::glue) const GANTRY_START: &str =
    "create:gantry_shaft[facing=east,part=start,powered=false]";
pub(in crate::glue) const GANTRY_MIDDLE: &str =
    "create:gantry_shaft[facing=east,part=middle,powered=false]";
pub(in crate::glue) const GANTRY_END: &str =
    "create:gantry_shaft[facing=east,part=end,powered=false]";
pub(in crate::glue) const GANTRY_CARRIAGE: &str =
    "create:gantry_carriage[facing=up,axis_along_first=false]";
/// A mechanical piston facing east turned by a motor below it (`axis_along_first`: about y),
/// retracted, moving and extended; the pole behind it and the head it pushes out.
pub(in crate::glue) const PISTON_EAST: &str =
    "create:mechanical_piston[axis_along_first=true,facing=east,state=retracted]";
pub(in crate::glue) const PISTON_EAST_MOVING: &str =
    "create:mechanical_piston[axis_along_first=true,facing=east,state=moving]";
pub(in crate::glue) const PISTON_EAST_EXTENDED: &str =
    "create:mechanical_piston[axis_along_first=true,facing=east,state=extended]";
pub(in crate::glue) const POLE_EAST: &str = "create:piston_extension_pole[facing=east]";
pub(in crate::glue) const HEAD_EAST: &str =
    "create:mechanical_piston_head[facing=east,type=normal]";
/// A plant with no collision shape, which a moving structure passes through.
pub(in crate::glue) const GRASS: &str = "minecraft:short_grass";
/// A rope pulley turned about x, and what it lets down.
pub(in crate::glue) const ROPE_PULLEY_X: &str = "create:rope_pulley[axis=x]";
pub(in crate::glue) const ROPE: &str = "create:rope[waterlogged=false]";
pub(in crate::glue) const MAGNET: &str = "create:pulley_magnet[waterlogged=false]";
/// A linear chassis along x.
pub(in crate::glue) const LINEAR_CHASSIS_X: &str =
    "create:linear_chassis[axis=x,sticky_bottom=false,sticky_top=false]";
/// Create's track in each shape a portal track uses, without and with its block entity (`turn`).
pub(super) const TRACK_XO: &str = "create:track[shape=xo,turn=false,waterlogged=false]";
pub(super) const TRACK_XO_TURN: &str = "create:track[shape=xo,turn=true,waterlogged=false]";
pub(super) const TRACK_ZO: &str = "create:track[shape=zo,turn=false,waterlogged=false]";
pub(super) const TRACK_ZO_TURN: &str = "create:track[shape=zo,turn=true,waterlogged=false]";
pub(super) const TRACK_TE: &str = "create:track[shape=te,turn=false,waterlogged=false]";
pub(super) const TRACK_TE_TURN: &str = "create:track[shape=te,turn=true,waterlogged=false]";
pub(super) const TRACK_TN: &str = "create:track[shape=tn,turn=false,waterlogged=false]";
pub(super) const TRACK_TN_TURN: &str = "create:track[shape=tn,turn=true,waterlogged=false]";
pub(super) const TRACK_TS: &str = "create:track[shape=ts,turn=false,waterlogged=false]";
pub(super) const TRACK_TS_TURN: &str = "create:track[shape=ts,turn=true,waterlogged=false]";
pub(super) const TRACK_TW: &str = "create:track[shape=tw,turn=false,waterlogged=false]";
pub(super) const TRACK_TW_TURN: &str = "create:track[shape=tw,turn=true,waterlogged=false]";
/// A nether portal block in the plane of x, and in the plane of z.
pub(super) const PORTAL_X: &str = "minecraft:nether_portal[axis=x]";
pub(super) const PORTAL_Z: &str = "minecraft:nether_portal[axis=z]";
const CART_STATES: [(&str, u16); 61] = [
    (AIR, 0),
    (BARREL, 0),
    (STONE, 0),
    (SLIME, 0),
    (ASSEMBLER, 0),
    (ASSEMBLER_EAST_WEST, 1),
    (ASSEMBLER_NORTH_SOUTH, 2),
    (ASSEMBLER_EAST_WEST_BACKWARDS, 3),
    (CONTROLLER_RAIL, 0),
    (CONTROLLER_RAIL_EAST_WEST, 1),
    (CONTROLLER_RAIL_TURNED, 2),
    (ANCHOR, 0),
    (BELT, 0),
    (BELT_END, 1),
    (CONTROLS, 0),
    (ROLLER, 0),
    (FLUID_TANK, 0),
    (BASIN, 0),
    (PORTABLE_FLUID_INTERFACE, 0),
    (PORTABLE_STORAGE_INTERFACE, 0),
    (DEPLOYER, 0),
    (MOTOR, 0),
    (GANTRY_START, 0),
    (GANTRY_MIDDLE, 1),
    (GANTRY_END, 2),
    (GANTRY_CARRIAGE, 0),
    (BELT_EAST, 2),
    (BELT_MIDDLE_EAST, 3),
    (BELT_END_EAST, 4),
    (BELT_MIDDLE, 5),
    (BELT_VERTICAL, 6),
    (BELT_VERTICAL_TURNED, 7),
    (SHAFT_X, 0),
    (MOTOR_UP, 1),
    (BEARING_UP, 0),
    (PISTON_EAST, 0),
    (PISTON_EAST_MOVING, 1),
    (PISTON_EAST_EXTENDED, 2),
    (POLE_EAST, 0),
    (HEAD_EAST, 0),
    (GRASS, 0),
    (ROPE_PULLEY_X, 0),
    (ROPE, 0),
    (MAGNET, 0),
    (COG_Y, 0),
    (LINEAR_CHASSIS_X, 0),
    (TRACK_XO, 0),
    (TRACK_XO_TURN, 1),
    (TRACK_ZO, 2),
    (TRACK_ZO_TURN, 3),
    (TRACK_TE, 4),
    (TRACK_TE_TURN, 5),
    (TRACK_TN, 6),
    (TRACK_TN_TURN, 7),
    (TRACK_TS, 8),
    (TRACK_TS_TURN, 9),
    (TRACK_TW, 10),
    (TRACK_TW_TURN, 11),
    (PORTAL_X, 0),
    (PORTAL_Z, 1),
    (DISPENSER, 0),
];

/// The keys of the plain blocks the tests place.
fn plain_blocks(r: &mut dyn Registrar) {
    for name in [
        AIR,
        BARREL,
        STONE,
        SLIME,
        WOOL,
        SPAWNER,
        GRASS,
        DISPENSER,
        "minecraft:lectern",
        "minecraft:nether_portal",
        "minecraft:iron_chain",
        "minecraft:snow",
    ] {
        r.block_key(name);
    }
}

/// Beside the whole mod, the plain blocks the tests place.
struct PlainBlocks;

#[crate::platform::__subscriptions]
impl Hooks for PlainBlocks {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        plain_blocks(r);
    }
}

/// The mod's registration for the cart tests: Create's block states, the cart module's own
/// attachments (`attachments`) and the plain blocks the cart tests place.
struct CartRegistration {
    attachments: fn(&mut dyn Registrar),
}

#[crate::platform::__subscriptions]
impl Hooks for CartRegistration {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        states::register(r);
        crate::glue::contraptions::actors::reset_controlled();
        crate::api::arms::reset();
        crate::api::contraptions::reset();
        (self.attachments)(r);
        plain_blocks(r);
        let kind = r
            .block_entity_type(crate::glue::kinetics::TYPE)
            .blocks(&["create:belt"])
            .build();
        let _ = KINETIC.set(kind);
        crate::glue::logistics::register_belt_drops(r);
    }
}

/// The kinetic block entity type the cart tests register, which a Create block entity placed
/// in the fake level is.
static KINETIC: std::sync::OnceLock<crate::platform::BlockEntityTypeKey> =
    std::sync::OnceLock::new();

thread_local! {
    /// The types of the game's own block entities a test's level holds.
    static GAME_KINDS: std::cell::RefCell<Vec<(&'static str, crate::platform::BlockEntityTypeKey)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Names the types of the game's own block entities a test places
/// ([`TestServer::game_entity`]), at registration.
pub(in crate::glue) fn game_kinds(r: &mut dyn Registrar, ids: &[&'static str]) {
    let keys: Vec<_> = ids
        .iter()
        .map(|&id| (id, r.block_entity_type_key(id)))
        .collect();
    GAME_KINDS.with_borrow_mut(|k| k.extend(keys));
}

/// A mob or seat stand-in of a seat test: its UUID, what it rides, its saved data
/// (`EntityRef::nbt`), whether it was taken away, and whether it is saved with its chunk
/// (`EntityRef::set_persistent`).
pub(super) struct FakeMob {
    pub(super) entity: EntityRef,
    pub(super) uuid: u128,
    pub(super) vehicle: Option<EntityRef>,
    pub(super) nbt: Compound,
    pub(super) gone: bool,
    pub(super) persistent: bool,
    /// Where a summoned one stands.
    pub(super) at: Option<[f64; 3]>,
}

/// What a mob is after.
#[derive(Clone, Copy, Default)]
pub(in crate::glue) struct Hunt {
    pub(in crate::glue) target: Option<EntityRef>,
    /// Who hurt it last.
    pub(in crate::glue) attacker: Option<EntityRef>,
    /// Whether its revenge goal runs.
    pub(in crate::glue) avenging: bool,
}

/// A minecart the fake level holds: what the cart tests' own cart records are made from.
#[derive(Clone)]
pub(super) struct FakeCart {
    pub(super) entity: EntityRef,
    pub(super) uuid: u128,
    pub(super) pos: [f64; 3],
}

/// A recorded level teleport: who, to which level, where, and with what rotation.
type Teleport = (EntityRef, String, [f64; 3], Option<[f32; 2]>);

/// A mod menu a test opened through `PlayerRef::open_mod_menu`.
#[derive(Clone)]
pub(in crate::glue) struct OpenedModMenu {
    pub(in crate::glue) player: PlayerRef,
    pub(in crate::glue) menu: String,
    pub(in crate::glue) title: Text,
    pub(in crate::glue) extra: Vec<u8>,
    pub(in crate::glue) data: Vec<i32>,
    pub(in crate::glue) opening_hand: Option<Hand>,
    pub(in crate::glue) replace: crate::platform::MenuReplace,
}

pub(in crate::glue) struct TestServer {
    /// The world's folder; `None`: no world is open.
    pub(in crate::glue) world: Option<TempDir>,
    pub(in crate::glue) fake: FakeHost,
    item_keys: Vec<ItemKey>,
    recipes: HashMap<String, Arc<[crate::platform::Recipe]>>,
    states: Vec<(&'static str, BlockState)>,
    /// What a position nothing was placed at reads as; `None`: no block there to read.
    fill: Option<BlockState>,
    pub(in crate::glue) blocks: HashMap<[i32; 3], BlockState>,
    pub(in crate::glue) unloaded: HashSet<[i32; 2]>,
    /// The chunk tickets held, and of whom.
    pub(in crate::glue) tickets: Vec<(crate::platform::TicketOwner, DimensionKey, [i32; 2])>,
    /// Whether columns still load: the last save of a server that stops loads none.
    pub(in crate::glue) loads: bool,
    pub(in crate::glue) refuse: HashSet<[i32; 3]>,
    /// The block entities whose item slots refuse writes, so a transaction on them aborts.
    pub(in crate::glue) refuse_slots: HashSet<[i32; 3]>,
    /// Slots holding an item of a mod that is gone: they can't be read, and a write erases it.
    pub(in crate::glue) unknown_slots: HashSet<([i32; 3], u32)>,
    /// Writes here answer `Unavailable`, as a level that is not ticking does.
    pub(in crate::glue) unavailable: HashSet<[i32; 3]>,
    /// The swings asked for: the hand, and whether the swinger is told.
    pub(in crate::glue) swings: Vec<(Hand, bool)>,
    /// A write that lands at the first position also replaces the block at the second with the
    /// state, as a neighbour update would, while still reporting its own success.
    pub(super) replaces: Vec<([i32; 3], [i32; 3], BlockState)>,
    /// The item each block is, for the blocks a test needs one of (`Block.asItem`).
    pub(in crate::glue) block_items: Vec<(BlockKey, ItemKey)>,
    /// Items a test makes absent from the game (`ItemsHost::item_key`), even though their keys
    /// were requested at registration.
    pub(in crate::glue) missing_items: HashSet<String>,
    /// What a state becomes beside its neighbours; one not listed fits as it is.
    pub(in crate::glue) fitted: Vec<(BlockState, BlockState)>,
    pub(in crate::glue) writes: Vec<([i32; 3], BlockState, BlockUpdateFlags)>,
    /// The blocks broken with `destroy_block`, in order: where, and whether it dropped.
    pub(in crate::glue) destroyed: Vec<([i32; 3], bool)>,
    /// Who broke each of them.
    pub(in crate::glue) broken_by: Vec<Option<EntityRef>>,
    /// The states with no collision shape; every other state is a full cube.
    pub(in crate::glue) hollow: HashSet<BlockState>,
    /// The states that are full, occluding cubes.
    pub(in crate::glue) solid: HashSet<BlockState>,
    /// The destroy speed of the states a test gave one (`getDestroySpeed`); every other state
    /// breaks as stone does.
    pub(in crate::glue) destroy_speeds: HashMap<BlockState, f32>,
    /// The cracks the clients see now (`destroyBlockProgress`), and their stage.
    pub(in crate::glue) cracks: HashMap<[i32; 3], i32>,
    /// The piston push reaction of the states a test gave one (`getPistonPushReaction`); every
    /// other state's is vanilla's default.
    pub(in crate::glue) push_reactions: HashMap<BlockState, PushReaction>,
    /// The world's glue before each attempted write, or `None` if no world was open.
    pub(super) glue_at_write: Vec<Option<Vec<Glue>>>,
    /// Each item spawned in the level: where, and its count.
    pub(in crate::glue) dropped: Vec<([f64; 3], u32)>,
    /// Each item spawned in the level, and the loot of each block broken with its drops: where,
    /// and the item's id.
    pub(in crate::glue) dropped_items: Vec<([f64; 3], String)>,
    /// The motion of each item in `dropped`.
    pub(in crate::glue) dropped_motions: Vec<[f64; 3]>,
    /// What `destroy_block` hands back for a state broken with its drops.
    pub(in crate::glue) block_loot: HashMap<BlockState, ItemStack>,
    /// Each stack spawned as an item entity, whole (components and all).
    pub(in crate::glue) dropped_stacks: Vec<ItemStack>,
    /// The ticks for which nobody picks each of them up.
    pub(in crate::glue) pickup_delays: Vec<i32>,
    /// A mod cancels every toss: the player has the stack back (`player_drop_stack`).
    pub(in crate::glue) tosses_cancelled: bool,
    /// When set, each item spawned in the level is also an entity of the fake level, handed
    /// back to the spawner and listed here; otherwise the spawn hands back none.
    pub(in crate::glue) item_entities: Option<Vec<EntityRef>>,
    /// Item entities a test put in the fake level: the entity, where it stands, its stack.
    pub(in crate::glue) loose_items: Vec<(EntityRef, [f64; 3], ItemStack)>,
    /// The player with a menu open, and what its cursor carries.
    pub(in crate::glue) menu: Option<(PlayerRef, Option<ItemStack>)>,
    /// That menu's kind.
    pub(in crate::glue) menu_kind: &'static str,
    /// The mod menus a test opened, in order.
    pub(in crate::glue) mod_menu_opens: Vec<OpenedModMenu>,
    /// Every `MenuRef::back_slots` call's places, in order.
    pub(in crate::glue) menu_backed: Vec<Vec<crate::platform::MenuSlotPlace>>,
    /// When set, a `back_slots` call with more places than this is refused
    /// (`MenuSlotBackRefusal::TooManyPlaces`), as for a menu type declaring fewer container slots.
    pub(in crate::glue) menu_back_limit: Option<usize>,
    /// What every `back_slots` call answers instead of backing.
    pub(in crate::glue) menu_back_refusal: Option<crate::platform::MenuSlotBackRefusal>,
    /// What every `open_mod_menu` call answers instead of opening.
    pub(in crate::glue) menu_open_refusal: Option<crate::platform::OpenMenuError>,
    /// What the menu saves in an inventory slot once its cursor is given back.
    pub(in crate::glue) menu_saves: Option<fn(&mut ItemStack)>,
    /// A closed menu's cursor is given back later, as in a projectile's tick: it waits here.
    pub(in crate::glue) returned_late: Option<Vec<ItemStack>>,
    /// Where the client's open menu shows its slots.
    pub(in crate::glue) screen_slots: std::cell::RefCell<HashMap<usize, [f32; 2]>>,
    /// Whether its client shows the mod's own screen.
    pub(in crate::glue) own_screen: bool,
    /// The sounds its client heard alone, with their pitch.
    pub(in crate::glue) heard: std::cell::RefCell<Vec<(String, f32)>>,
    pub(in crate::glue) heard_volume: std::cell::RefCell<Vec<f32>>,
    /// The players who died and have not respawned.
    pub(in crate::glue) dead: Vec<EntityRef>,
    pub(super) carts: Vec<FakeCart>,
    /// The one level a cart is found in by its UUID; `None`: any.
    pub(super) carts_in: Option<DimensionKey>,
    /// What the Nether finds by this UUID, besides the carts.
    pub(super) in_nether: Option<(u128, EntityRef)>,
    /// What a chest minecart itself holds.
    pub(super) own_items: Option<(EntityRef, Vec<Option<ItemStack>>)>,
    /// The portal cooldowns that were set.
    pub(super) portal_waits: Vec<(EntityRef, i32)>,
    /// The players waiting on an item, and how long: until a test takes them out.
    pub(in crate::glue) item_waits: Vec<(u128, i32)>,
    /// The fuel carts were given.
    pub(super) fuelled: Vec<(EntityRef, i32)>,
    /// The mobs and stand-ins of seat tests ([`TestServer::mob`], [`LevelRef::summon`]).
    pub(super) mobs: Vec<FakeMob>,
    /// What was summoned: the kind, where, and the data it was given.
    pub(in crate::glue) summons: Vec<(String, [f64; 3], Compound)>,
    /// Loaded chunks that do not tick entities (`isPositionEntityTicking`).
    pub(in crate::glue) not_ticking: HashSet<[i32; 2]>,
    /// `EntityRef::set_persistent` answers `Ok(false)`, as for a handle that does not resolve.
    pub(super) refuse_persistent: bool,
    /// What every crafting grid matches: the recipe's id and the item it makes, one.
    pub(in crate::glue) crafting: Option<(&'static str, &'static str)>,
    /// The level is parked while another is in place, as every level but the overworld is at a
    /// world save: it is not in place, and its entities' passengers and data cannot be read.
    pub(in crate::glue) parked: bool,
    /// The Nether is there too, its blocks the one level's, and in place while that is parked.
    pub(in crate::glue) nether: bool,
    pub(in crate::glue) frozen: bool,
    /// `EntityRef::nbt` answers nothing, as for an entity whose data cannot be read.
    pub(super) unreadable: bool,
    /// Whether the game refuses to spawn what a mod summons.
    pub(super) refuses_summons: bool,
    /// The level's game time.
    pub(in crate::glue) game_time: i64,
    /// The level's day time (`getDayTime`).
    pub(in crate::glue) day_time: i64,
    pub(in crate::glue) spawned: Vec<String>,
    /// Whether the one entity is what a structure is stood on by.
    pub(in crate::glue) structure_stands: bool,
    pub(in crate::glue) dedicated: bool,
    pub(in crate::glue) rider: Option<EntityRef>,
    pub(in crate::glue) mounted: Option<(EntityRef, EntityRef)>,
    pub(super) removed: Vec<(EntityRef, RemovalReason)>,
    /// The motion each entity was given, in order.
    pub(in crate::glue) motions: Vec<(EntityRef, [f64; 3])>,
    /// The entities whose fall was reset.
    pub landed: Vec<EntityRef>,
    pub(in crate::glue) teleports: Vec<EntityRef>,
    /// The entities sent to another level: which, the level's id, where and the look they were given.
    pub(in crate::glue) level_teleports: Vec<Teleport>,
    /// Where a player respawns; none while the chunks there load.
    pub(in crate::glue) respawn: Option<[f64; 3]>,
    /// The yaw and pitch of the entities a test gave one.
    pub(in crate::glue) rotations: Vec<(EntityRef, [f32; 2])>,
    /// The mod criteria triggers fired, in order: the player and the trigger's id.
    pub(in crate::glue) criteria: Vec<(u128, String)>,
    /// The saved data of each Create block entity in the fake level.
    pub(in crate::glue) entity_data: HashMap<[i32; 3], Compound>,
    /// The data packs' copies of a file by its identifier, lowest first.
    pub(in crate::glue) data_files: HashMap<String, Vec<Vec<u8>>>,
    /// The files of its client's resource packs by their identifiers.
    pub(in crate::glue) client_files: HashMap<String, Vec<u8>>,
    /// The models its client has by id.
    pub(in crate::glue) models: Vec<String>,
    /// The outline of each state that is no full cube.
    pub(in crate::glue) outlines: HashMap<BlockState, [f64; 6]>,
    /// The block light of the places a test lit.
    pub(in crate::glue) lamps: HashMap<[i32; 3], i32>,
    /// Tank capacities of each block state whose writes bring a mod block entity's tanks.
    tank_capacities: HashMap<BlockKey, Vec<u32>>,
    /// What a block entity waiting for its loot table (`LootTable`) is given.
    pub(in crate::glue) loot: Compound,
    /// Where block entity data was replaced and sent to clients, in order.
    pub(in crate::glue) data_sent: Vec<[i32; 3]>,
    entity_kinds: HashMap<[i32; 3], crate::platform::BlockEntityTypeKey>,
    /// The blocks that stand with a block entity of their own, as they are written too
    /// ([`Self::with_entity`]).
    pub(in crate::glue) entity_blocks: HashMap<BlockKey, crate::platform::BlockEntityTypeKey>,
    /// The block entities whose own item slots read as their container's ([`Self::container`]).
    containers: HashSet<[i32; 3]>,
    /// The containers whose block takes no item (`Container.canPlaceItem`): their handler offers
    /// the room all the same.
    pub(in crate::glue) closed: HashSet<[i32; 3]>,
    /// Cells whose block entity the host doesn't show ([`Self::pot`]).
    hidden_entities: HashSet<[i32; 3]>,
    /// The sections its client was asked to build anew.
    pub(in crate::glue) dirtied: Vec<[i32; 3]>,
    /// The one face of every block's model.
    pub(in crate::glue) face: TestFace,
    /// The block entities marked for their chunk's next save.
    pub(in crate::glue) set_changed: Vec<[i32; 3]>,
    /// The columns sent whole again.
    pub(in crate::glue) resent: Vec<[i32; 2]>,
    /// A transaction is handed this server instead of the SDK fake, and puts back the fake's
    /// players, level and attachments and [`Self::entity_data`] when it aborts.
    pub(in crate::glue) whole_transactions: bool,
    /// Items are named by a key, and a client reads each key as itself.
    pub(in crate::glue) keyed_names: bool,
    /// The fuel of the furnace carts; None refuses a new one.
    pub(in crate::glue) furnace_fuel: Option<i32>,
    /// A write of another state of the same block keeps its block entity and data, as the game
    /// does (`LevelChunk.setBlockState`); off, every write gives the new state a fresh one.
    pub(in crate::glue) keep_entities_of_same_block: bool,
    /// A barrel written brings a new, empty block entity.
    pub(in crate::glue) barrels_bring_entities: bool,
    /// The states whose break particles the level showed, where (`levelEvent(2001)`).
    pub(in crate::glue) break_effects: Vec<([i32; 3], BlockState)>,
    pub(in crate::glue) game_events: Vec<(String, [f64; 3])>,
    /// While held, the mod's `block_changed` notices wait here, as the game holds those of the
    /// mod's own writes until after the block-entity walk ([`TestServer::release_notices`]).
    pub(in crate::glue) held_notices: Option<Vec<Notice>>,
    /// The fluids a test resolved, which have their names.
    pub(in crate::glue) fluids: Vec<String>,
    /// Every subsystem is told of a write as it is made, as the game does in a player's action;
    /// otherwise only `Kinetics` is.
    pub(in crate::glue) tells_all: bool,
    /// As in the game, a column's saved data is its own, and a block entity the mod itself gives
    /// data loads nothing.
    pub(in crate::glue) saves_apart: bool,
    /// Each column's saved data, with [`Self::saves_apart`]: the SDK's fake has one for all.
    columns: ColumnData,
    /// What the level's random draws from; nothing without one.
    pub(in crate::glue) random: Option<crate::platform::LegacyRandomSource>,
    /// What every entity looks at.
    pub(in crate::glue) picked: Option<crate::platform::ClipHit>,
    /// What each player wears on the chest.
    pub(in crate::glue) chests: HashMap<u128, ItemStack>,
    /// What each placed player wears in the other armour slots.
    pub(in crate::glue) worn: Vec<(u128, crate::platform::EquipmentSlot, ItemStack)>,
    /// What every player may do, none told by default.
    pub(in crate::glue) abilities: Option<crate::platform::PlayerAbilities>,
    /// The mobs with a target selector, and what it does.
    pub(in crate::glue) hunts: HashMap<EntityRef, Hunt>,
    /// Who holds the lead of a mob, by the mob.
    pub(in crate::glue) leads: HashMap<EntityRef, EntityRef>,
    /// How many messages the client tried to send.
    pub(in crate::glue) asked_to_send: Vec<(String, Vec<u8>)>,
    /// The ticks each entity has lived.
    pub(in crate::glue) ticks: i32,
    /// The states that can't stand where they are asked about (`canSurvive`).
    pub(in crate::glue) falls: Vec<BlockState>,
    /// The writes whose neighbours are asked for their shape (`BlockPart::update_shape`) once the
    /// held notices are out: the game asks then of the mod's own writes, not inside them.
    held_shapes: Vec<([i32; 3], BlockState)>,
    /// How many blocks the game's question gave another shape.
    pub(in crate::glue) reshaped: usize,
    /// The players a test placed, by UUID, and where they stand: living entities with hands.
    pub(in crate::glue) standing: Vec<(u128, [f64; 3])>,
    /// Whose client it is, by UUID.
    pub(in crate::glue) me: Option<u128>,
    /// Placed players the level's entity searches find too, with a player's box.
    pub(in crate::glue) in_reach: Vec<EntityRef>,
    /// Where `entity_set_pos` took these from: the level goes on looking for them in that section.
    pub(in crate::glue) left: Vec<(EntityRef, [f64; 3])>,
    /// The velocity of the entities `in_reach`, and whether they were put on the ground.
    pub(in crate::glue) velocity: [f64; 3],
    pub(in crate::glue) grounded: bool,
    /// Who was taken off the ground.
    pub(in crate::glue) airborne: Vec<EntityRef>,
    /// Who was hurt, by which damage type and by how much, in order.
    pub(in crate::glue) hurts: Vec<(EntityRef, String, f32)>,
    /// What hurt them last: the direct entity and the attacker.
    pub(in crate::glue) hurt_by: [Option<EntityRef>; 2],
    /// The names given to entities, in order.
    pub(in crate::glue) named: Vec<(EntityRef, Option<crate::platform::Text>)>,
    /// Where an entity stands in the way of a block.
    pub(in crate::glue) in_the_way: HashSet<[i32; 3]>,
    /// As `in_the_way`, for one block alone.
    pub(in crate::glue) in_the_way_of: Vec<([i32; 3], BlockState)>,
    /// Where a listener refuses a player's placement.
    pub(in crate::glue) protected: HashSet<[i32; 3]>,
    /// The placements the listeners were asked about.
    pub(in crate::glue) asked_to_place: Vec<([i32; 3], BlockState)>,
    /// Another mod's handler panics when asked about a placement.
    pub(in crate::glue) placing_panics: bool,
    /// The connection groups published.
    pub(in crate::glue) groups: HashMap<[i32; 3], u64>,
    /// The statistics counted for players, in order: the key and by how much.
    pub(in crate::glue) stats: Vec<(String, i32)>,
    /// The players a test made spectators.
    pub(in crate::glue) spectators: Vec<EntityRef>,
    /// The blocks a test put in a block tag; every other tag is the SDK fake's, with no block.
    block_tags: HashMap<TagKey<BlockKey>, HashSet<BlockKey>>,
    /// The items a test put in an item tag, beside the SDK fake's.
    item_tags: HashMap<TagKey<ItemKey>, HashSet<ItemKey>>,
    /// The positions a test powers, as a redstone signal there.
    pub(in crate::glue) signals: HashSet<[i32; 3]>,
    /// The engine's index of the level the fake one stands for: where the mod is told of writes.
    dim: usize,
    /// The fake players made, by UUID, and the name each was first made with.
    fakes: HashMap<u128, String>,
    /// Permission levels; 0 for who isn't here.
    pub(in crate::glue) levels: HashMap<u128, u8>,
    /// Whose single-player world this is.
    pub(in crate::glue) owner: Option<u128>,
    /// The blocks an adventure player's item can be placed on (`can_place_on`).
    pub(in crate::glue) places_on: Vec<[i32; 3]>,
    /// Every player sneaks (`isShiftKeyDown`).
    pub(in crate::glue) sneaking: bool,
    /// Its client holds shift, or whatever Create's modifiers are bound to.
    pub(in crate::glue) shift: bool,
    pub(in crate::glue) sprint: bool,
    /// The world border: its least and greatest x and z.
    pub(in crate::glue) border: Option<[f64; 4]>,
    /// What a ray meets in the level (`BlockGetter.clip`); None: unreadable.
    pub(in crate::glue) clip: Option<crate::platform::ClipOutcome>,
    /// The fake players told to act and who each acted for, in order.
    pub(in crate::glue) acted: Vec<(u128, u128)>,
    /// Where a block's neighbours were told of it (`update_neighbors`), in order.
    pub(in crate::glue) neighbors_told: Vec<[i32; 3]>,
    /// The players the level has (`online_players`).
    pub(in crate::glue) online: Vec<u128>,
    /// The chunks a player has in view, for those a test gave some; the others see every chunk.
    pub(in crate::glue) views: HashMap<u128, Vec<[i32; 2]>>,
    /// The particles added on it as a client: which, and where.
    pub(in crate::glue) thrown: Vec<(crate::platform::ParticleOptions, [f64; 3])>,
    /// What `create:net` sent: to whom, the channel and the bytes.
    pub(in crate::glue) sent: Vec<(u128, String, Vec<u8>)>,
    /// Every player's persistent data.
    pub(in crate::glue) player_data: Compound,
    /// The action bar messages shown, in order: to whom and the text.
    pub(in crate::glue) action_bars: Vec<(u128, crate::platform::Text)>,
    /// The chat lines told, each with whom.
    pub(in crate::glue) told: Vec<(u128, crate::platform::Text)>,
    /// The sounds played in the level, in order.
    pub(in crate::glue) sounds: Vec<String>,
    /// The sounds played to one player alone, in order.
    pub(in crate::glue) player_sounds: Vec<(u128, String)>,
    /// The sounds of every block, None until a test sets them.
    pub(in crate::glue) block_sound: Option<crate::platform::BlockSoundType>,
    /// Where each of `sounds` played.
    pub(in crate::glue) sounds_at: Vec<[f64; 3]>,
    /// The volume and pitch each of `sounds` played at.
    pub(in crate::glue) sounds_volume: Vec<(f32, f32)>,
    /// The player each of `sounds` left out.
    pub(in crate::glue) sounds_except: Vec<Option<u128>>,
    /// The particles sent to the level: the position of each burst and its count.
    pub(in crate::glue) particles: Vec<([f64; 3], i32)>,
    /// The spread of each burst of `particles` sent alone, which carries a spark's data.
    pub(in crate::glue) spreads: Vec<[f64; 3]>,
}

/// A held `block_changed`: where, the old and new states, and the write's flags.
pub(in crate::glue) struct Notice {
    pos: [i32; 3],
    old: u32,
    new: u32,
    flags: BlockUpdateFlags,
    /// The old state for another mod's part hooks; `None` when the cell had no readable state.
    old_state: Option<BlockState>,
    new_state: BlockState,
}

/// Block/attachment registration in the mod is process-wide. Run one exact test per child so
/// those keys, the engine range, and the thread-local assemblies cannot leak into other tests.
pub(in crate::glue) fn isolated_assembly(test: &str, run: impl FnOnce()) {
    const CHILD: &str = "CREATE_CART_ASSEMBLY_TEST_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        run();
    } else {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CHILD, test)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("running 1 test"),
            "isolated {test} failed ({}):\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
    }
}

/// The parts the mods attached to blocks, as `<part's type> to block <id>`. A game publishes its
/// blocks' definitions before it asks those parts of a state, which a mod's tests can't: this reads
/// the table itself, by having the game refuse every block.
pub(in crate::glue) fn block_parts() -> Vec<String> {
    use crate::platform::__private::{KnownIds, ResolvePartsError, prepare_parts};
    let none = HashMap::new();
    let known = KnownIds {
        block: &|_| false,
        item: &|_| true,
    };
    let Err(ResolvePartsError::Parts(lines)) = prepare_parts(&none, &none, known) else {
        return Vec::new();
    };
    let part = |line: &String| {
        let line = line.split_once(" attached ")?.1;
        Some(line.split_once(", which")?.0.to_owned())
    };
    lines.iter().filter_map(part).collect()
}

impl TestServer {
    fn blank(fake: FakeHost, states: Vec<(&'static str, BlockState)>) -> Self {
        Self {
            world: Some(TempDir::new("create-world")),
            fake,
            item_keys: Vec::new(),
            recipes: HashMap::new(),
            states,
            fill: None,
            blocks: HashMap::new(),
            unloaded: HashSet::new(),
            tickets: Vec::new(),
            loads: true,
            refuse: HashSet::new(),
            refuse_slots: HashSet::new(),
            unknown_slots: HashSet::new(),
            unavailable: HashSet::new(),
            swings: Vec::new(),
            replaces: Vec::new(),
            block_items: Vec::new(),
            missing_items: HashSet::new(),
            fitted: Vec::new(),
            writes: Vec::new(),
            destroyed: Vec::new(),
            broken_by: Vec::new(),
            hollow: HashSet::new(),
            solid: HashSet::new(),
            destroy_speeds: HashMap::new(),
            cracks: HashMap::new(),
            push_reactions: HashMap::new(),
            glue_at_write: Vec::new(),
            dropped: Vec::new(),
            dropped_items: Vec::new(),
            dropped_motions: Vec::new(),
            block_loot: HashMap::new(),
            dropped_stacks: Vec::new(),
            pickup_delays: Vec::new(),
            tosses_cancelled: false,
            item_entities: None,
            loose_items: Vec::new(),
            menu: None,
            menu_kind: "create:filter",
            mod_menu_opens: Vec::new(),
            menu_backed: Vec::new(),
            menu_back_limit: None,
            menu_back_refusal: None,
            menu_open_refusal: None,
            menu_saves: None,
            returned_late: None,
            screen_slots: std::cell::RefCell::default(),
            own_screen: false,
            heard: std::cell::RefCell::default(),
            heard_volume: std::cell::RefCell::default(),
            dead: Vec::new(),
            carts: Vec::new(),
            portal_waits: Vec::new(),
            item_waits: Vec::new(),
            fuelled: Vec::new(),
            mobs: Vec::new(),
            summons: Vec::new(),
            not_ticking: HashSet::new(),
            carts_in: None,
            in_nether: None,
            own_items: None,
            refuse_persistent: false,
            crafting: None,
            parked: false,
            nether: false,
            frozen: false,
            unreadable: false,
            refuses_summons: false,
            structure_stands: false,
            dedicated: false,
            game_time: 0,
            day_time: 0,
            spawned: Vec::new(),
            rider: None,
            mounted: None,
            removed: Vec::new(),
            motions: Vec::new(),
            landed: Vec::new(),
            teleports: Vec::new(),
            level_teleports: Vec::new(),
            respawn: None,
            rotations: Vec::new(),
            criteria: Vec::new(),
            entity_data: HashMap::new(),
            data_files: HashMap::new(),
            client_files: HashMap::new(),
            models: Vec::new(),
            outlines: HashMap::new(),
            lamps: HashMap::new(),
            tank_capacities: HashMap::new(),
            loot: Compound::new(),
            data_sent: Vec::new(),
            entity_kinds: HashMap::new(),
            entity_blocks: HashMap::new(),
            containers: HashSet::new(),
            closed: HashSet::new(),
            hidden_entities: HashSet::new(),
            dirtied: Vec::new(),
            face: TestFace::default(),
            set_changed: Vec::new(),
            resent: Vec::new(),
            keyed_names: false,
            whole_transactions: false,
            furnace_fuel: None,
            keep_entities_of_same_block: false,
            barrels_bring_entities: false,
            break_effects: Vec::new(),
            game_events: Vec::new(),
            held_notices: None,
            fluids: Vec::new(),
            tells_all: false,
            saves_apart: false,
            columns: ColumnData::default(),
            random: None,
            picked: None,
            chests: HashMap::new(),
            worn: Vec::new(),
            abilities: None,
            hunts: HashMap::new(),
            leads: HashMap::new(),
            asked_to_send: Vec::new(),
            sprint: false,
            ticks: 0,
            falls: Vec::new(),
            held_shapes: Vec::new(),
            reshaped: 0,
            standing: Vec::new(),
            me: None,
            in_reach: Vec::new(),
            left: Vec::new(),
            velocity: [0.0; 3],
            grounded: false,
            airborne: Vec::new(),
            hurts: Vec::new(),
            hurt_by: [None; 2],
            named: Vec::new(),
            in_the_way: HashSet::new(),
            in_the_way_of: Vec::new(),
            protected: HashSet::new(),
            asked_to_place: Vec::new(),
            placing_panics: false,
            groups: HashMap::new(),
            stats: Vec::new(),
            spectators: Vec::new(),
            block_tags: HashMap::new(),
            item_tags: HashMap::new(),
            signals: HashSet::new(),
            dim: 0,
            fakes: HashMap::new(),
            levels: HashMap::new(),
            owner: None,
            places_on: Vec::new(),
            sneaking: false,
            shift: false,
            border: None,
            clip: None,
            acted: Vec::new(),
            neighbors_told: Vec::new(),
            online: Vec::new(),
            views: HashMap::new(),
            thrown: Vec::new(),
            sent: Vec::new(),
            player_data: Compound::new(),
            action_bars: Vec::new(),
            told: Vec::new(),
            sounds: Vec::new(),
            player_sounds: Vec::new(),
            block_sound: None,
            sounds_at: Vec::new(),
            sounds_volume: Vec::new(),
            sounds_except: Vec::new(),
            particles: Vec::new(),
            spreads: Vec::new(),
        }
    }

    /// A server whose block states are `table`: a name and its ordinal each, all of one block.
    pub(in crate::glue) fn with_states(table: &[(&'static str, u16)]) -> Self {
        let fake = FakeHost::new();
        let key = crate::platform::LevelHost::block_state(&fake, [0, 0, 0])
            .unwrap()
            .block();
        let states = table
            .iter()
            .map(|&(n, ord)| {
                (
                    n,
                    crate::platform::__private::block_state_from_ordinal(key, ord),
                )
            })
            .collect();
        Self::blank(fake, states)
    }

    /// A server with the mod registered (`attachments` registers the cart module's own), a
    /// minecart at each of `cart_positions`, and air wherever nothing is placed.
    pub(in crate::glue) fn with_carts(
        cart_positions: &[[f64; 3]],
        attachments: fn(&mut dyn Registrar),
    ) -> (Self, CreateWorld) {
        Self::with_extra_states(cart_positions, &[], attachments)
    }

    /// [`Self::with_carts`], in a game with the items `items` too.
    pub(in crate::glue) fn with_carts_and_items(
        cart_positions: &[[f64; 3]],
        items: &[&str],
        attachments: fn(&mut dyn Registrar),
    ) -> (Self, CreateWorld) {
        Self::with_mods(
            cart_positions,
            &[],
            items,
            vec![ModEntry::new(
                "create",
                Box::new(CartRegistration { attachments }),
            )],
        )
    }

    /// [`Self::with_carts`] whose game has the states `extra` too: each a name and its ordinal
    /// in its block, a block's listed in ordinal order from 0.
    pub(in crate::glue) fn with_extra_states(
        cart_positions: &[[f64; 3]],
        extra: &[(&'static str, u16)],
        attachments: fn(&mut dyn Registrar),
    ) -> (Self, CreateWorld) {
        Self::with_mods(
            cart_positions,
            extra,
            &[],
            vec![ModEntry::new(
                "create",
                Box::new(CartRegistration { attachments }),
            )],
        )
    }

    /// [`Self::with_extra_states`], in a game with the items `items` too.
    pub(in crate::glue) fn with_extra_states_and_items(
        extra: &[(&'static str, u16)],
        items: &[&str],
        attachments: fn(&mut dyn Registrar),
    ) -> (Self, CreateWorld) {
        Self::with_mods(
            &[],
            extra,
            items,
            vec![ModEntry::new(
                "create",
                Box::new(CartRegistration { attachments }),
            )],
        )
    }

    /// The whole mod registered, its hooks and parts answering [`Self::click`], in a game with
    /// the states `extra` ([`Self::with_extra_states`]) and the items `items` too.
    pub(in crate::glue) fn with_create(
        extra: &[(&'static str, u16)],
        items: &[&str],
    ) -> (Self, CreateWorld) {
        Self::with_create_and_addon(extra, items, None)
    }

    pub(in crate::glue) fn with_create_and_addon(
        extra: &[(&'static str, u16)],
        items: &[&str],
        addon: Option<ModEntry>,
    ) -> (Self, CreateWorld) {
        Self::with_create_and_addon_carts(&[], extra, items, addon)
    }

    /// [`Self::with_create_and_addon`] with a game that has the carts at `cart_positions`.
    pub(in crate::glue) fn with_create_and_addon_carts(
        cart_positions: &[[f64; 3]],
        extra: &[(&'static str, u16)],
        items: &[&str],
        addon: Option<ModEntry>,
    ) -> (Self, CreateWorld) {
        let mut mods = vec![
            ModEntry::new("create", Box::new(crate::Create)),
            ModEntry::new("blocks", Box::new(PlainBlocks)),
        ];
        mods.extend(addon);
        Self::with_mods(cart_positions, extra, items, mods)
    }

    fn with_mods(
        cart_positions: &[[f64; 3]],
        extra: &[(&'static str, u16)],
        more_items: &[&str],
        mods: Vec<ModEntry>,
    ) -> (Self, CreateWorld) {
        let mods: crate::platform::Mods = mods.into();
        crate::platform::__private::install(mods.clone());
        crate::platform::__private::part_tests::install_parts_fixture(&mods).unwrap();
        let overrides: std::collections::HashSet<_> = extra
            .iter()
            .map(|(text, ordinal)| (states::split(text).0, *ordinal))
            .collect();
        let states = CART_STATES
            .into_iter()
            .filter(|(text, ordinal)| !overrides.contains(&(states::split(text).0, *ordinal)))
            .chain(extra.iter().copied())
            .map(|(text, ordinal)| {
                let key = crate::platform::__private::part_tests::block_key(states::split(text).0);
                (
                    text,
                    crate::platform::__private::block_state_from_ordinal(key, ordinal),
                )
            })
            .collect();
        let mut server = Self::blank(FakeHost::default(), states);
        server.fill = Some(server.state(AIR));
        // Create's data: a barrel rides as simple mounted storage.
        server.tag_block(create_engine::mounted_menu::SIMPLE_TAG, BARREL);
        let items = [
            DIAMOND,
            COAL,
            AIR,
            "create:shaft",
            "create:cogwheel",
            "create:large_cogwheel",
            "create:belt_connector",
            "create:vertical_gearbox",
            "create:filter",
            "create:package_filter",
            "create:clipboard",
            "create:goggles",
            "minecraft:water_bucket",
            "minecraft:lava_bucket",
            "create:minecart_coupling",
            "create:minecart_contraption",
            "minecraft:slime_ball",
            "minecraft:lectern",
            STONE,
            PACKAGE,
        ]
        .into_iter()
        .chain(more_items.iter().copied())
        .map(|id| Identifier::parse(id).unwrap());
        let mut items: Vec<_> = items.collect();
        // The whole mod asks for more items than a test names; the error lists them.
        if let Err(missing) = server.fake.registries.resolve_items(items.iter().cloned()) {
            items.extend(
                missing
                    .into_iter()
                    .map(|e| Identifier::parse(&e.id).unwrap()),
            );
            server
                .fake
                .registries
                .resolve_items(items.iter().cloned())
                .unwrap();
        }
        server.item_keys = items.iter().filter_map(|id| server.item_key(id)).collect();
        for (i, &pos) in cart_positions.iter().enumerate() {
            let id = (i + 1) as u32;
            server.fake.level.entity(id, MINECART);
            server.carts.push(FakeCart {
                entity: server.fake.entity(id).unwrap(),
                uuid: u128::from(id),
                pos,
            });
        }
        // A spawned cart contraption's kind, and the kinds seat tests put in the level, declared
        // before the table is frozen.
        server.fake.level.entity(10, super::carts::CONTRAPTION);
        server.fake.level.entity(SEAT_KINDS_FROM, VILLAGER);
        server.fake.level.entity(SEAT_KINDS_FROM + 1, ITEM_DISPLAY);
        // And the kind of the item entities spawned with `item_entities` set.
        server.fake.level.entity(ITEM_ENTITIES_FROM, ITEM);
        server.fake.level.entity(
            SEAT_KINDS_FROM + 2,
            crate::glue::contraptions::seats::ENTITY_TYPE,
        );
        for (i, kind) in HUNTERS.into_iter().enumerate() {
            server.fake.level.entity(HUNTER_KINDS_FROM + i as u32, kind);
        }
        server.fake.resolve_entity_types().unwrap();
        let mut world = CreateWorld::new(states::open(&server).unwrap());
        // `chunk_load` tells of every column; these are loaded (`level_is_loaded`).
        for cx in -8..8 {
            for cz in -8..8 {
                world.column_loaded(0, cx, cz);
            }
        }
        (server, world)
    }

    /// A mob of kind `kind` with UUID `uuid` and data `nbt` in the level, riding nothing.
    pub(in crate::glue) fn mob(&mut self, kind: &str, uuid: u128, nbt: Compound) -> EntityRef {
        let id = SEAT_KINDS_FROM + 3 + self.mobs.len() as u32;
        self.fake.level.entity(id, kind).uuid = uuid;
        let entity = self.fake.entity(id).unwrap();
        self.mobs.push(FakeMob {
            entity,
            uuid,
            vehicle: None,
            nbt,
            gone: false,
            persistent: true,
            at: None,
        });
        entity
    }

    /// Stands the mob `entity` at `at`.
    pub(in crate::glue) fn place_mob(&mut self, entity: EntityRef, at: [f64; 3]) {
        let mob = self.mobs.iter_mut().find(|m| m.entity == entity);
        mob.unwrap().at = Some(at);
    }

    /// The mob `entity` is gone from the level.
    pub(in crate::glue) fn take_mob(&mut self, entity: EntityRef) {
        let mob = self.mobs.iter_mut().find(|m| m.entity == entity);
        mob.unwrap().gone = true;
    }

    /// A villager on `vehicle`.
    pub(in crate::glue) fn rider(&mut self, vehicle: EntityRef) -> EntityRef {
        let rider = self.mob(VILLAGER, 900, Compound::new());
        self.mobs.last_mut().unwrap().vehicle = Some(vehicle);
        rider
    }

    /// How many mobs have UUID `uuid`.
    pub(super) fn mobs_of(&self, uuid: u128) -> usize {
        let of = |m: &&FakeMob| m.uuid == uuid && !m.gone;
        self.mobs.iter().filter(of).count()
    }

    fn live_mob(&self, entity: EntityRef) -> Option<&FakeMob> {
        self.mobs.iter().find(|m| m.entity == entity && !m.gone)
    }

    pub(in crate::glue) fn state(&self, name: &str) -> BlockState {
        self.block_state_id(name).unwrap()
    }

    /// Its client has Create's own rules of joined textures, and of their `sheets` these.
    pub(in crate::glue) fn ship_joined(&mut self, sheets: &[&str]) {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/create");
        for dir in ["sunrise/connected_tables", "sunrise/connected"] {
            for file in std::fs::read_dir(assets.join(dir)).unwrap() {
                let path = file.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap();
                let bytes = std::fs::read(&path).unwrap();
                self.client_files
                    .insert(format!("create:{dir}/{name}"), bytes);
            }
        }
        for sheet in sheets {
            let (space, path) = sheet.split_once(':').unwrap();
            let image = format!("{space}:textures/{path}.png");
            self.client_files.insert(image, Vec::new());
        }
    }

    pub(in crate::glue) fn set_recipes(
        &mut self,
        kind: &str,
        entries: &[(&str, crate::platform::serde_json::Value)],
    ) {
        let recipes = entries
            .iter()
            .map(|(id, json)| crate::platform::Recipe::new(*id, kind, json.clone().into()))
            .collect();
        self.recipes.insert(kind.to_owned(), recipes);
    }

    /// Puts `more` in the fluid registry with the fluids the whole mod asks for, which the error
    /// lists.
    pub(in crate::glue) fn resolve_fluids(&mut self, more: &[&str]) {
        let mut ids: Vec<String> = more.iter().map(|id| (*id).to_owned()).collect();
        let registries = &mut self.fake.registries;
        if let Err(unknown) = registries.resolve_fluids(ids.iter().map(String::as_str)) {
            ids.extend(unknown.into_iter().map(|e| e.id));
            registries
                .resolve_fluids(ids.iter().map(String::as_str))
                .unwrap();
        }
        self.fluids = ids;
    }

    /// Puts the block of state `name` in the block tag `tag`.
    pub(in crate::glue) fn tag_block(&mut self, tag: &str, name: &str) {
        let key = TagsHost::tags(&self.fake)
            .key(&Identifier::parse(tag).unwrap())
            .unwrap()
            .typed();
        let block = self.state(name).block();
        self.block_tags.entry(key).or_default().insert(block);
    }

    /// Puts the item `id` in the item tag `tag`.
    pub(in crate::glue) fn tag_item(&mut self, tag: &str, id: &str) {
        let key = TagsHost::tags(&self.fake)
            .key(&Identifier::parse(tag).unwrap())
            .unwrap()
            .typed();
        let item = self.item_key(&Identifier::parse(id).unwrap()).unwrap();
        self.item_tags.entry(key).or_default().insert(item);
    }

    pub(in crate::glue) fn place(&mut self, pos: [i32; 3], name: &str) {
        self.blocks.insert(pos, self.state(name));
        self.fake.level.set_block(pos, states::split(name).0);
    }

    /// A stack of `count` of one of the items [`Self::with_extra_states`] resolved.
    pub(in crate::glue) fn stack_of(&self, id: &str, count: u32) -> ItemStack {
        let key = self.item_key(&Identifier::parse(id).unwrap()).unwrap();
        ItemStack::new(key, count).unwrap()
    }

    /// A written book of 45 pages whose NBT is over 65,535 bytes, no string of it near that.
    pub(in crate::glue) fn long_book(&self) -> ItemStack {
        let page = |n: usize| {
            let text = format!("{n:02} {}", "a line of a long story ".repeat(70));
            Tag::Compound(Compound::from([(
                "raw".into(),
                Tag::String(text.as_str().into()),
            )]))
        };
        let content = Compound::from([("pages".into(), Tag::List((0..45).map(page).collect()))]);
        let mut book = self.stack("minecraft:written_book", 1);
        book.set_components(Compound::from([(
            "minecraft:written_book_content".into(),
            Tag::Compound(content),
        )]))
        .unwrap();
        book
    }

    /// An allow list of `items`.
    pub(in crate::glue) fn filter_of_items(&self, items: &[ItemStack]) -> ItemStack {
        let saved = items.iter().enumerate().map(|(slot, item)| {
            let mut c = item.to_nbt(self).unwrap();
            c.insert("Slot".into(), Tag::Byte(slot as i8));
            Tag::Compound(c)
        });
        let mut list = self.stack("create:filter", 1);
        let key = create_engine::filter::ITEMS_KEY;
        crate::glue::items::set_custom(&mut list, &[(key, Some(Tag::List(saved.collect())))]);
        list
    }

    /// The level a hook is handed: this test's states and tables as the game's level view.
    pub(in crate::glue) fn level_view(&self) -> LevelView<'_> {
        LevelView(self)
    }

    /// Powers `pos` with a redstone signal of 15 (`hasNeighborSignal`) until told otherwise.
    pub(in crate::glue) fn power(&mut self, pos: [i32; 3], on: bool) {
        if on {
            self.signals.insert(pos);
        } else {
            self.signals.remove(&pos);
        }
    }

    /// A block entity at `pos`, of no kind.
    pub(in crate::glue) fn stand_entity(&mut self, pos: [i32; 3]) {
        self.fake.level.block_entity(pos);
    }

    pub(in crate::glue) fn set_entity_kind(
        &mut self,
        pos: [i32; 3],
        kind: crate::platform::BlockEntityTypeKey,
    ) {
        self.fake.level.block_entity(pos);
        self.entity_kinds.insert(pos, kind);
    }

    pub(in crate::glue) fn set_entity_data(&mut self, pos: [i32; 3], data: Compound) {
        self.entity_data.insert(pos, data);
    }

    /// Removes the block entity at `pos` (its kind and saved data), as breaking it does.
    pub(in crate::glue) fn remove_entity(&mut self, pos: [i32; 3]) {
        self.fake.level.remove_block_entity(pos);
        self.entity_kinds.remove(&pos);
        self.entity_data.remove(&pos);
    }

    /// The block of state `name` at `pos` with a block entity of kind `kind` holding `data`; one
    /// written into the level later stands with an empty one.
    pub(in crate::glue) fn with_entity(
        &mut self,
        pos: [i32; 3],
        name: &str,
        kind: crate::platform::BlockEntityTypeKey,
        data: Compound,
    ) {
        self.place(pos, name);
        self.set_entity_kind(pos, kind);
        self.entity_data.insert(pos, data);
        self.entity_blocks.insert(self.state(name).block(), kind);
    }

    /// Blocks of state `name` written into the level from now on stand with an empty block
    /// entity of kind `kind`, as [`Self::with_entity`] leaves its block.
    pub(in crate::glue) fn entity_block(
        &mut self,
        name: &str,
        kind: crate::platform::BlockEntityTypeKey,
    ) {
        self.entity_blocks.insert(self.state(name).block(), kind);
    }

    /// Blocks of state `name` written from now on stand with an empty block entity of kind
    /// `kind` and `ModFluidTanks` of `capacities` (as `Registrar::block_fluids` declares).
    pub(in crate::glue) fn tank_block(
        &mut self,
        name: &str,
        kind: crate::platform::BlockEntityTypeKey,
        capacities: &[u32],
    ) {
        self.entity_block(name, kind);
        self.tank_capacities
            .insert(self.state(name).block(), capacities.to_vec());
    }

    /// Gives the block entity at `pos` empty `FLUIDS` tanks of `capacities`, as a block entity
    /// created with `Registrar::block_fluids` has.
    pub(in crate::glue) fn give_tanks(&mut self, pos: [i32; 3], capacities: &[u32]) {
        self.fake.level.block_entity(pos).tanks =
            capacities.iter().map(|&c| FakeTank::new(c)).collect();
    }

    /// The block of state `name` at `pos` with one of the game's block entities, of type `kind`,
    /// saving `data`. The type is one [`game_kinds`] named.
    pub(in crate::glue) fn game_entity(
        &mut self,
        pos: [i32; 3],
        name: &str,
        kind: &str,
        data: Compound,
    ) {
        self.place(pos, name);
        let key = GAME_KINDS.with_borrow(|k| k.iter().find(|(id, _)| *id == kind).unwrap().1);
        self.set_entity_kind(pos, key);
        self.entity_data.insert(pos, data);
    }

    /// A barrel block with a block entity that exposes no item handler.
    pub(in crate::glue) fn handlerless_barrel(&mut self, pos: [i32; 3]) {
        self.place(pos, BARREL);
        self.fake.level.block_entity(pos);
    }

    /// A package box with no address.
    pub(in crate::glue) fn package(&self) -> ItemStack {
        ItemStack::of(self.item_key(&Identifier::parse(PACKAGE).unwrap()).unwrap())
    }

    pub(in crate::glue) fn barrel(&mut self, pos: [i32; 3], count: u32) -> ItemStack {
        self.place(pos, BARREL);
        let item = self.item_key(&Identifier::parse(DIAMOND).unwrap()).unwrap();
        let stack = ItemStack::new(item, count).unwrap();
        self.fake
            .level
            .block_entity(pos)
            .with_items(1)
            .items
            .as_mut()
            .unwrap()
            .slots[0] = Some(stack.clone());
        stack
    }

    /// A dispenser holding `count` diamonds in its first of 9 slots.
    pub(in crate::glue) fn dispenser(&mut self, pos: [i32; 3], count: u32) -> ItemStack {
        self.place(pos, DISPENSER);
        let item = self.item_key(&Identifier::parse(DIAMOND).unwrap()).unwrap();
        let stack = ItemStack::new(item, count).unwrap();
        self.fake
            .level
            .block_entity(pos)
            .with_items(9)
            .items
            .as_mut()
            .unwrap()
            .slots[0] = Some(stack.clone());
        stack
    }

    /// A decorated pot with `count` diamonds, which has an item handler but shows no block entity.
    pub(in crate::glue) fn pot(&mut self, pos: [i32; 3], count: u32) -> Option<ItemStack> {
        self.place(pos, "minecraft:decorated_pot");
        let item = self.item_key(&Identifier::parse(DIAMOND).unwrap()).unwrap();
        let stack = ItemStack::new(item, count);
        let entity = self.fake.level.block_entity(pos).with_items(1);
        entity.items.as_mut().unwrap().slots[0] = stack.clone();
        self.hidden_entities.insert(pos);
        stack
    }

    /// A barrel whose handler has more slots than a saved container is read with
    /// (`STORAGE_SLOTS_MAX`), holding a stack in its last slot.
    pub(in crate::glue) fn wide_barrel(&mut self, pos: [i32; 3], count: u32) -> ItemStack {
        self.place(pos, BARREL);
        let item = self.item_key(&Identifier::parse(DIAMOND).unwrap()).unwrap();
        let stack = ItemStack::new(item, count).unwrap();
        self.fake
            .level
            .block_entity(pos)
            .with_items(300)
            .items
            .as_mut()
            .unwrap()
            .slots[299] = Some(stack.clone());
        stack
    }

    /// The block of state `name` at `pos`, its block entity's own `slots` item slots empty
    /// (read, not written, through the block entity: the fake's transactions don't write them).
    pub(in crate::glue) fn container(&mut self, pos: [i32; 3], name: &str, slots: usize) {
        self.place(pos, name);
        self.fake.level.block_entity(pos).with_items(slots);
        self.containers.insert(pos);
    }

    /// Puts `stack` in slot `slot` of the block entity at `pos`.
    pub(in crate::glue) fn put_slot(
        &mut self,
        pos: [i32; 3],
        slot: usize,
        stack: Option<ItemStack>,
    ) {
        self.fake
            .level
            .block_entity(pos)
            .items
            .as_mut()
            .unwrap()
            .slots[slot] = stack;
    }

    /// Refuses a stack over its own size, as the game does.
    fn in_stack_size(&self, stack: &ItemStack) -> Result<(), StackWriteError> {
        let maximum = crate::glue::logistics::items::max_stack(self, stack);
        if stack.count() > maximum {
            return Err(StackWriteError::CountExceeded { maximum });
        }
        Ok(())
    }

    /// `count` of the item `id`, one of the items the fake game knows.
    pub(in crate::glue) fn stack(&self, id: &str, count: u32) -> ItemStack {
        let item = self.item_key(&Identifier::parse(id).unwrap()).unwrap();
        ItemStack::new(item, count).unwrap()
    }

    pub(in crate::glue) fn barrel_slot(&self, pos: [i32; 3]) -> Option<&ItemStack> {
        self.fake.level.block_entity_at(pos)?.items.as_ref()?.slots[0].as_ref()
    }

    /// Player `uuid` online in the level.
    pub(in crate::glue) fn join(&mut self, uuid: u128) {
        self.fake.join(uuid, 100);
    }

    pub(in crate::glue) fn everyone_leaves(&mut self) {
        self.fake.players = Default::default();
    }

    pub(in crate::glue) fn set_game_mode(&mut self, uuid: u128, mode: crate::platform::GameMode) {
        self.fake.players.get_mut(uuid).unwrap().set_game_mode(mode);
    }

    /// Player `uuid`'s action with `stack` in hand is under way (`Players::acting_player`).
    pub(in crate::glue) fn act(&mut self, uuid: u128, stack: Option<&ItemStack>) {
        self.fake.players.acting = Some(uuid);
        if self.standing.iter().all(|(u, _)| *u != uuid) {
            self.standing.push((uuid, [0.0; 3]));
        }
        let player = self
            .player(uuid)
            .or_else(|| self.fake.player(uuid))
            .unwrap();
        assert!(crate::glue::items::set_held(
            self,
            player,
            Hand::Main,
            stack.cloned()
        ));
    }

    /// A click of player `uuid`, holding `stack`, at `point` on `face` of the block at `pos`, as
    /// `ServerPlayerGameMode.useItemOn` runs it: the mod's hooks, then each of `uses`, the
    /// block's own (`useItemOn`, `useWithoutItem`). `Pass` when the item's use would follow.
    pub(in crate::glue) fn click(
        &mut self,
        uuid: u128,
        stack: Option<&ItemStack>,
        (pos, face, point): ([i32; 3], create_engine::kinetics::Dir, [f64; 3]),
        uses: &[BlockUse],
    ) -> crate::platform::InteractionResult {
        use crate::platform::{HostSide, InteractionResult, TriState};
        self.act(uuid, stack);
        let state = self.blocks[&pos];
        let click = crate::platform::__private::parts_installation::block_click(
            crate::platform::LogicalSide::Server,
            crate::platform::LevelDimension::Overworld,
            pos,
            crate::platform::BlockHit::new(point, face.offset(), false),
            Hand::Main,
            stack,
            (uuid, 0),
        );
        let (mut use_block, mut use_item) = (TriState::Default, TriState::Default);
        let (mut result, mut cancelled) = (InteractionResult::Pass, false);
        crate::platform::dispatch_right_click_block(
            HostSide::Server(self),
            &click,
            &mut use_block,
            &mut use_item,
            &mut result,
            &mut cancelled,
        );
        if cancelled {
            return result;
        }
        if use_block == TriState::False
            || create_engine::block_use::skipped(self.sneaking, stack.is_none())
        {
            return InteractionResult::Pass;
        }
        uses.iter()
            .filter_map(|f| f(self, state, &click))
            .find(|r| *r != InteractionResult::TryWithEmptyHand)
            .unwrap_or(InteractionResult::Pass)
    }

    /// A left click of player `uuid`, holding `stack`, on `face` of the block at `pos`
    /// (`Hooks::left_click_block`): whether the mod took it.
    pub(in crate::glue) fn left_click(
        &mut self,
        uuid: u128,
        stack: Option<&ItemStack>,
        (pos, face): ([i32; 3], create_engine::kinetics::Dir),
    ) -> bool {
        self.act(uuid, stack);
        let (state, mut cancelled) = (self.blocks[&pos], false);
        crate::platform::dispatch_left_click_block(self, pos, face.offset(), state, &mut cancelled);
        cancelled
    }

    /// Player `uuid` drops all they carry.
    pub(in crate::glue) fn empty(&mut self, uuid: u128) {
        self.fake.players.get_mut(uuid).unwrap().slots.clear();
    }

    /// What player `uuid` has: each stack's item and count, the one in hand first.
    pub(in crate::glue) fn carried(&self, uuid: u128) -> Vec<(String, u32)> {
        use crate::glue::names::Named as _;
        let Some(player) = self.fake.players.get(uuid) else {
            return Vec::new();
        };
        let held = player.selected_slot as i32;
        let mut slots: Vec<_> = player.slots.iter().collect();
        slots.sort_by_key(|(slot, _)| (**slot != held, **slot));
        slots
            .into_iter()
            .map(|(_, s)| (s.item().name(self), s.count()))
            .collect()
    }

    /// The chain drives beside `pos`, where `state` was written, are asked for their shape
    /// (`BlockPart::update_shape`).
    fn reshape_chains(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
    ) -> Result<(), LevelWriteError> {
        for d in create_engine::chain::UPDATE_SHAPE_ORDER {
            let o = d.offset();
            let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            let next = self.blocks.get(&at).and_then(|&now| {
                crate::glue::chain_drives::updated(&self.level_view(), at, now, d.opposite(), state)
            });
            if let Some(next) = next {
                self.reshaped += 1;
                self.level_set_block(level, at, next, crate::glue::server::update_all())?;
            }
        }
        Ok(())
    }

    /// [`Self::reshape_chains`], now or once the held notices are out.
    fn ask_neighbours(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
    ) -> Result<(), LevelWriteError> {
        if self.held_notices.is_some() {
            self.held_shapes.push((pos, state));
            return Ok(());
        }
        self.reshape_chains(level, pos, state)
    }

    /// A player's write: the game tells the mod and asks the neighbours within it.
    pub(in crate::glue) fn player_sets(&mut self, pos: [i32; 3], state: BlockState) {
        assert!(self.held_notices.is_none());
        let level = self.fake.level.level();
        let written = self.level_set_block(level, pos, state, crate::glue::server::update_all());
        assert!(matches!(written, Ok(true)));
    }

    /// The mod's `block_changed` of a committed write, now or once the held notices go out.
    fn notify(
        &mut self,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: BlockUpdateFlags,
        old_state: Option<BlockState>,
        new_state: BlockState,
    ) {
        if crate::glue::contraptions::log::was_put_right(self.dim, pos, new_state) {
            return;
        }
        match &mut self.held_notices {
            // One for a cell, from what stood there before the first write to what does now.
            Some(held) => match held.iter_mut().find(|n| n.pos == pos) {
                Some(n) => {
                    n.new = new;
                    n.flags = flags;
                    n.new_state = new_state;
                }
                None => held.push(Notice {
                    pos,
                    old,
                    new,
                    flags,
                    old_state,
                    new_state,
                }),
            },
            None => {
                if let Some(old_state) = old_state {
                    let view = LevelView(self);
                    crate::glue::contraptions::hinge::block_changed(
                        &view, self.dim, pos, old_state, new_state,
                    );
                }
                if self.tells_all {
                    crate::glue::block_changed(self.dim, pos, old, new, flags);
                } else {
                    use crate::glue::subsystem::Subsystem as _;
                    crate::glue::kinetics::Kinetics.block_changed(self.dim, pos, old, new, flags);
                }
            }
        }
    }

    /// The held `block_changed` notices go out, in the order of their writes, with another
    /// mod's part hooks around them, and the neighbours are asked for their shape after them.
    pub(in crate::glue) fn release_notices(&mut self) {
        let held = self.held_notices.take().unwrap_or_default();
        for n in held {
            let addon = n.old_state.map(|old| (old, n.new_state));
            if let Some((old_state, new_state)) = addon {
                let view = LevelView(self);
                crate::glue::addon_parts::removed(
                    &view, self.dim, n.pos, old_state, new_state, n.flags,
                );
                crate::glue::contraptions::ropes::changed(
                    &view, self.dim, n.pos, old_state, new_state, n.flags,
                );
            }
            if let Some((old_state, new_state)) = addon {
                let view = LevelView(self);
                crate::glue::contraptions::hinge::block_changed(
                    &view, self.dim, n.pos, old_state, new_state,
                );
            }
            if n.old != n.new {
                crate::glue::block_changed(self.dim, n.pos, n.old, n.new, n.flags);
            }
            if let Some((old_state, new_state)) = addon {
                let view = LevelView(self);
                crate::glue::addon_parts::placed(
                    &view, self.dim, n.pos, old_state, new_state, n.flags,
                );
                crate::glue::own_speed::placed(&view, self.dim, n.pos, new_state);
            }
        }
        let level = self.fake.level.level();
        for (pos, written) in std::mem::take(&mut self.held_shapes) {
            let state = self.blocks.get(&pos).copied().unwrap_or(written);
            let _ = self.reshape_chains(level, pos, state);
        }
    }

    /// The fake `FLUIDS` tanks at `pos` re-read the saved `fluids` list, as `ModFluidTanks`
    /// does when the game loads a block entity's data over a replacement.
    fn load_saved_tanks(&mut self, pos: [i32; 3], data: &Compound) {
        let Some(count) = self
            .fake
            .level
            .block_entity_at(pos)
            .map(|entity| entity.tanks.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let list: &[Tag] = match data.get(&"fluids".into()) {
            Some(Tag::List(list)) => list,
            _ => &[],
        };
        let held: Vec<Option<FluidStack>> = (0..count)
            .map(|i| {
                let Some(Tag::Compound(entry)) = list.get(i) else {
                    return None;
                };
                let Some(Tag::String(fluid)) = entry.get(&"Fluid".into()) else {
                    return None;
                };
                let id = fluid.to_string_lossy();
                if id.is_empty() || id == "minecraft:empty" {
                    return None;
                }
                let Some(Tag::Int(amount)) = entry.get(&"Amount".into()) else {
                    return None;
                };
                let amount = u32::try_from(*amount).ok().filter(|&n| n > 0)?;
                let identity = crate::platform::FluidIdentity::of_name(&id)?;
                Some(FluidStack {
                    fluid: identity,
                    amount,
                    components: None,
                })
            })
            .collect();
        let entity = self.fake.level.block_entity(pos);
        for (tank, held) in entity.tanks.iter_mut().zip(held) {
            tank.held = held;
        }
    }

    /// The block entity at `pos` loads `data` (`BlockEntity.loadWithComponents`): the engine
    /// reads it as the mod's `block_entity_on_load` does. For another mod's part this only
    /// restores its saved kinetic state (`restore_addon_state`), not the rest of
    /// `AddonKinetics::block_entity_on_load` (the told state, part placement, propagation and
    /// generator changes).
    fn load_entity(&mut self, pos: [i32; 3], data: &Compound) {
        let Some(state) = self.blocks.get(&pos).copied().and_then(states::id) else {
            // Another mod's part reads its save as its `block_entity_on_load` does.
            if self
                .entity_kinds
                .get(&pos)
                .is_some_and(crate::glue::addon_parts::has_type)
            {
                with_world(|w| {
                    if w.dims[0].kinetics.part(pos).is_some() {
                        crate::glue::kinetics::restore_addon_state(w, 0, pos, data);
                    }
                });
            }
            return;
        };
        with_world(|w| crate::glue::kinetics::read_entity(w, 0, pos, state, data));
    }

    /// A server tick through the mod's hooks, in which the game ticks `levels` (with the Nether
    /// there, [`Self::nether`]).
    pub(in crate::glue) fn server_tick(&mut self, world_running: bool, levels: &[&str]) {
        let context = crate::platform::__private::built::LifecycleContext {
            authority: crate::platform::Authority::DedicatedServer,
            epoch: self.fake.level.level().epoch(),
            tick: crate::platform::TickId::new(0),
        };
        let context = context.into();
        let start = ServerTickPhase::ServerTickStart { world_running };
        (self.whole_transactions, self.parked) = (true, true);
        self.frozen = !world_running;
        self.game_time += 1;
        crate::platform::dispatch_server_tick(self, &context, start);
        for dimension in levels {
            let level = EntitiesHost::level(self, dimension).unwrap();
            self.parked = level.dimension() == DimensionKey::NETHER;
            crate::platform::dispatch_level_tick_pre(HostSide::Server(self), level);
            crate::platform::dispatch_level_tick_post(HostSide::Server(self), level);
        }
        let end = ServerTickPhase::ServerTickEnd { world_running };
        crate::platform::dispatch_server_tick(self, &context, end);
    }

    pub(in crate::glue) fn level(&mut self) -> ServerLevel<'_> {
        self.level_as(0, "minecraft:overworld")
    }

    /// The fake level as level `dim` of the engine, named `dimension`: the writes the mod is
    /// told of are that level's, for tests of a link between two levels the one fake stands in
    /// for (their positions must not meet).
    pub(in crate::glue) fn level_as<'a>(
        &'a mut self,
        dim: usize,
        dimension: &'a str,
    ) -> ServerLevel<'a> {
        self.dim = dim;
        let level = self.fake.level.level();
        ServerLevel {
            host: self,
            level,
            dim,
            dimension,
        }
    }
}

crate::platform::__mod_api_impl_host_areas!(
    TestServer,
    except(
        entities,
        block_entities,
        block_states,
        config,
        datafix,
        item_entities,
        items,
        keys,
        living,
        mobs,
        mod_state,
        players,
        recipes,
        resources,
        tags,
        text
    )
);
crate::platform::__mod_api_impl_server_host_areas!(
    TestServer,
    except(config, minecarts, players, projectiles, services)
);
crate::platform::__mod_api_impl_backend_areas!(
    TestServer,
    except(
        client_input,
        entity_air_fluids,
        block_entities,
        block_states,
        entity_damage,
        entity_identity,
        entity_leash,
        entity_lifetime,
        entity_physics,
        entity_position,
        entity_riding,
        entity_sight,
        entity_stance,
        fluids_energy,
        item_entities,
        items,
        keys,
        menus,
        level_blocks,
        level_chunks,
        level_collision,
        level_datapacks,
        level_dimension,
        level_entities,
        level_fluids,
        level_light,
        level_rules,
        level_signals,
        level_ticking,
        level_time,
        level_world_border,
        living,
        minecarts,
        mobs,
        player_cooldowns,
        player_fakes,
        player_interaction,
        player_inventory,
        player_menus,
        player_modes,
        player_session,
        player_world
    )
);
crate::platform::__mod_api_impl_backend_mut_areas!(
    TestServer,
    except(
        level_dimension,
        player_session,
        player_world,
        block_entities,
        fluids_energy,
        item_entities,
        items,
        level_chunks,
        level_datapacks,
        entity_damage,
        entity_data,
        entity_identity,
        entity_lifetime,
        entity_physics,
        entity_position,
        entity_riding,
        menus,
        level_block_updates,
        level_blocks,
        level_effects,
        level_entities,
        level_light,
        level_spawning,
        level_tickets,
        level_ticking,
        living,
        minecarts,
        mobs,
        payloads,
        player_cooldowns,
        player_fakes,
        player_interaction,
        player_inventory,
        player_menus,
        player_messages,
        player_progress
    )
);

impl FluidsEnergyBackend for TestServer {
    fn fluid_tank_count(&self, at: BlockSide) -> Option<usize> {
        FluidsEnergyBackend::fluid_tank_count(&self.fake, at)
    }
    fn fluid_tank(&self, at: BlockSide, tank: usize) -> Option<FluidStack> {
        FluidsEnergyBackend::fluid_tank(&self.fake, at, tank)
    }
    fn fluid_tank_capacity(&self, at: BlockSide, tank: usize, fluid: Option<&FluidStack>) -> u32 {
        FluidsEnergyBackend::fluid_tank_capacity(&self.fake, at, tank, fluid)
    }
    fn energy_amount(&self, at: BlockSide) -> Option<u32> {
        FluidsEnergyBackend::energy_amount(&self.fake, at)
    }
    fn energy_capacity(&self, at: BlockSide) -> u32 {
        FluidsEnergyBackend::energy_capacity(&self.fake, at)
    }
}

impl FluidsEnergyBackendMut for TestServer {
    fn fluid_tank_insert(
        &mut self,
        at: BlockSide,
        tank: usize,
        fluid: FluidStack,
        tx: &TransactionContext,
    ) -> Option<FluidStack> {
        FluidsEnergyBackendMut::fluid_tank_insert(&mut self.fake, at, tank, fluid, tx)
    }
    fn fluid_tank_extract(
        &mut self,
        at: BlockSide,
        tank: usize,
        max: u32,
        tx: &TransactionContext,
    ) -> Option<FluidStack> {
        FluidsEnergyBackendMut::fluid_tank_extract(&mut self.fake, at, tank, max, tx)
    }
    fn energy_insert(&mut self, at: BlockSide, amount: u32, tx: &TransactionContext) -> u32 {
        FluidsEnergyBackendMut::energy_insert(&mut self.fake, at, amount, tx)
    }
    fn energy_extract(&mut self, at: BlockSide, amount: u32, tx: &TransactionContext) -> u32 {
        FluidsEnergyBackendMut::energy_extract(&mut self.fake, at, amount, tx)
    }
    fn level_pickup_fluid(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        player: Option<PlayerRef>,
        tx: &TransactionContext,
    ) -> Result<Option<FluidStack>, crate::platform::TransactionError<()>> {
        FluidsEnergyBackendMut::level_pickup_fluid(&mut self.fake, level, pos, player, tx)
    }
    fn level_place_fluid(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        fluid: FluidKey,
        player: Option<PlayerRef>,
        validate: bool,
        tx: &TransactionContext,
    ) -> Result<bool, crate::platform::TransactionError<()>> {
        FluidsEnergyBackendMut::level_place_fluid(
            &mut self.fake,
            level,
            pos,
            fluid,
            player,
            validate,
            tx,
        )
    }
    fn level_play_fluid_effects(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        fluid: FluidKey,
        pickup: bool,
        player: Option<PlayerRef>,
        tx: &TransactionContext,
    ) -> Result<bool, crate::platform::TransactionError<()>> {
        FluidsEnergyBackendMut::level_play_fluid_effects(
            &mut self.fake,
            level,
            pos,
            fluid,
            pickup,
            player,
            tx,
        )
    }
}

impl LevelRulesBackend for TestServer {
    /// The fake level drops blocks unless a test asks otherwise.
    fn level_game_rule(
        &self,
        _level: LevelRef,
        rule: &str,
    ) -> Result<Option<crate::platform::GameRuleValue>, LevelReadError> {
        let name = rule.strip_prefix("minecraft:").unwrap_or(rule);
        Ok((name == "block_drops").then_some(crate::platform::GameRuleValue::Bool(true)))
    }
}

impl crate::platform::prelude::LevelWorldBorderBackend for TestServer {
    fn level_world_border(&self, _: LevelRef) -> Option<[f64; 4]> {
        self.border
    }
}

impl Host for TestServer {
    fn backend(&self) -> Option<BackendRef<'_>> {
        Some(BackendRef::of(self))
    }
}

impl crate::platform::ReloadContext for TestServer {
    fn item_key_id(&self, item: ItemKey) -> Option<&str> {
        KeysBackend::item_key_id(self, item)
    }
}

impl RecipesHost for TestServer {
    fn recipes_of_type(&self, kind: &str) -> Arc<[crate::platform::Recipe]> {
        self.recipes.get(kind).cloned().unwrap_or_default()
    }

    fn recipe_ingredient(
        &self,
        json: &str,
    ) -> Result<Option<crate::platform::Ingredient>, crate::platform::RecipeJsonError> {
        let json: crate::platform::serde_json::Value =
            crate::platform::serde_json::from_str(json).unwrap();
        // The game reads an item id or list of them; older test fixtures write `{"item": id}`.
        let items: Vec<String> = match &json {
            crate::platform::serde_json::Value::String(item) => vec![item.clone()],
            crate::platform::serde_json::Value::Array(list) => list
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
            _ => json["item"]
                .as_str()
                .map(|item| vec![item.to_owned()])
                .unwrap_or_default(),
        };
        Ok((!items.is_empty()).then(|| crate::platform::Ingredient::of(items)))
    }

    fn recipe_result(
        &self,
        json: &str,
    ) -> Result<Option<ItemStack>, crate::platform::RecipeJsonError> {
        let json: crate::platform::serde_json::Value =
            crate::platform::serde_json::from_str(json).unwrap();
        let id = json["id"].as_str().unwrap();
        // An item the game doesn't have makes no stack.
        let known = self.item_key(&Identifier::parse(id).unwrap()).is_some();
        let count = json["count"].as_u64().unwrap_or(1) as u32;
        let Tag::Compound(components) = tag_of(&json["components"]) else {
            return Ok(known.then(|| self.stack(id, count)));
        };
        let mut nbt = Compound::new();
        nbt.insert("id".into(), Tag::String(id.into()));
        nbt.insert("count".into(), Tag::Int(count as i32));
        nbt.insert("components".into(), Tag::Compound(components));
        Ok(known.then(|| ItemStack::from_nbt(self, &nbt).unwrap()))
    }
}

/// Recipe-file JSON as the game's data, its whole numbers ints; nothing is an empty string.
fn tag_of(json: &crate::platform::serde_json::Value) -> Tag {
    use crate::platform::serde_json::Value;
    match json {
        Value::Object(o) => {
            let entries = o.iter().map(|(k, v)| (k.as_str().into(), tag_of(v)));
            Tag::Compound(entries.collect())
        }
        Value::Array(l) => Tag::List(l.iter().map(tag_of).collect()),
        Value::Number(n) => Tag::Int(n.as_i64().unwrap() as i32),
        Value::Bool(b) => Tag::Byte(i8::from(*b)),
        Value::String(s) => Tag::String(s.as_str().into()),
        Value::Null => Tag::String("".into()),
    }
}

/// The data packs' and the resource packs' files a test set.
impl ResourcesHost for TestServer {
    fn open_resource(
        &self,
        kind: crate::platform::PackType,
        file: &Identifier,
    ) -> Result<Option<Box<dyn std::io::Read + '_>>, crate::platform::ResourceOpenError> {
        let client = kind == crate::platform::PackType::ClientResources;
        let bytes = self.client_files.get(&file.to_string());
        let open = |b| Box::new(std::io::Cursor::new(b)) as Box<dyn std::io::Read>;
        Ok(bytes.filter(|_| client).map(open))
    }

    fn resource_stack(
        &self,
        _: crate::platform::PackType,
        file: &crate::platform::Identifier,
    ) -> Vec<Vec<u8>> {
        self.data_files
            .get(&file.to_string())
            .cloned()
            .unwrap_or_default()
    }

    /// The client's alone: nothing is joined unless a test set its files.
    fn list_resources(
        &self,
        _: crate::platform::PackType,
        dir: &str,
        end: &str,
    ) -> Vec<Identifier> {
        let ids = self.client_files.keys().map(|k| Identifier::parse(k));
        let listed = |id: &Identifier| {
            let rest = id.path().strip_prefix(dir);
            rest.is_some_and(|r| r.starts_with('/') && r.ends_with(end))
        };
        ids.map(Result::unwrap).filter(listed).collect()
    }
}

/// The fake level's tags are the SDK fake's, with the blocks a test tagged.
impl ConfigHost for TestServer {
    /// The world's own folder: nothing else is on the fake's disk.
    fn instance_dir(&self) -> std::path::PathBuf {
        self.world.as_ref().unwrap().path().to_owned()
    }
    fn dist(&self) -> crate::platform::Dist {
        if self.dedicated {
            crate::platform::Dist::DedicatedServer
        } else {
            crate::platform::Dist::Client
        }
    }

    fn dimension(&self) -> &'static str {
        "minecraft:overworld"
    }
}

impl TagsHost for TestServer {
    fn tags(&self) -> &dyn Tags {
        self
    }
}

impl Tags for TestServer {
    fn key(&self, id: &Identifier) -> Option<TagKey> {
        TagsHost::tags(&self.fake).key(id)
    }
    fn is_in_tag(&self, item: ItemKey, tag: TagKey<ItemKey>) -> Option<bool> {
        if self.item_tags.get(&tag).is_some_and(|i| i.contains(&item)) {
            return Some(true);
        }
        TagsHost::tags(&self.fake).is_in_tag(item, tag)
    }
    fn item_tags(&self, item: ItemKey) -> Option<Vec<Identifier>> {
        TagsHost::tags(&self.fake).item_tags(item)
    }
    fn item_tag_names(&self) -> Option<Vec<Identifier>> {
        TagsHost::tags(&self.fake).item_tag_names()
    }
    fn block_in_tag(&self, block: BlockKey, tag: TagKey<BlockKey>) -> Option<bool> {
        if self
            .block_tags
            .get(&tag)
            .is_some_and(|b| b.contains(&block))
        {
            return Some(true);
        }
        TagsHost::tags(&self.fake).block_in_tag(block, tag)
    }
    fn fluid_in_tag(&self, fluid: FluidKey, tag: TagKey<FluidKey>) -> Option<bool> {
        TagsHost::tags(&self.fake).fluid_in_tag(fluid, tag)
    }
    fn items(&self, tag: TagKey<ItemKey>) -> TagMembers<ItemKey> {
        TagsHost::tags(&self.fake).items(tag)
    }
    fn fluids(&self, tag: TagKey<FluidKey>) -> TagMembers<FluidKey> {
        TagsHost::tags(&self.fake).fluids(tag)
    }
    fn blocks(&self, tag: TagKey<BlockKey>) -> TagMembers<BlockKey> {
        TagsHost::tags(&self.fake).blocks(tag)
    }
}

impl ServerHost for TestServer {
    fn backend_mut(&mut self) -> Option<BackendMutRef<'_>> {
        Some(BackendMutRef::of(self))
    }

    fn with_transaction_scope(
        &mut self,
        callback: &mut dyn for<'loan> FnMut(
            &'loan mut dyn ServerHost,
            &'loan TransactionContext,
        ) -> bool,
    ) -> Result<bool, TransactionScopeError> {
        if self.whole_transactions {
            let data = self.entity_data.clone();
            let done = FakeJournal::with_scope(
                self,
                |s| &mut s.fake.journal,
                |s| {
                    let fake = &s.fake;
                    (
                        fake.players.clone(),
                        fake.level.clone(),
                        fake.attachments.clone(),
                    )
                },
                |s, (players, level, attachments)| {
                    s.fake.players = players;
                    s.fake.level = level;
                    s.fake.attachments = attachments;
                },
                callback,
            )?;
            if !done {
                self.entity_data = data;
            }
            return Ok(done);
        }
        // Assembly's transactions only move container slots or save rider attachments, both
        // owned by the SDK fake. Give the callback that host and its matching journal.
        self.fake.with_transaction_scope(callback)
    }

    fn transaction_matches(&self, tx: Option<&TransactionContext>) -> bool {
        self.fake.transaction_matches(tx)
    }

    /// A scratch stack is the SDK fake's: its check of the stack, and its loan.
    fn with_scratch_stack_scope(
        &mut self,
        stack: ItemStack,
        callback: &mut dyn for<'loan> FnMut(
            &'loan mut dyn ServerHost,
            &'loan TransactionContext,
            &'loan crate::platform::ItemPlace,
        ) -> bool,
    ) -> Result<Option<Option<ItemStack>>, crate::platform::ScratchScopeError> {
        self.fake.with_scratch_stack_scope(stack, callback)
    }

    fn with_scratch_slots_scope(
        &mut self,
        stack: ItemStack,
        callback: &mut dyn for<'loan> FnMut(
            &'loan mut dyn ServerHost,
            &'loan TransactionContext,
            &'loan crate::platform::ItemPlace,
        ) -> bool,
    ) -> Result<Option<(Option<ItemStack>, Option<ItemStack>)>, crate::platform::ScratchScopeError>
    {
        self.fake.with_scratch_slots_scope(stack, callback)
    }

    fn enlist_snapshot_journal(
        &mut self,
        tx: &TransactionContext,
        id: crate::platform::__private::SnapshotJournalId,
        capture: &mut dyn FnMut() -> crate::platform::__private::SnapshotEntry,
    ) -> Result<(), crate::platform::InvalidTransactionContext> {
        self.fake.enlist_snapshot_journal(tx, id, capture)
    }
}

/// The fake level holds no fluid.
impl crate::platform::prelude::LevelFluidsBackend for TestServer {
    fn level_fluid_state(
        &self,
        _level: LevelRef,
        _pos: [i32; 3],
    ) -> Option<crate::platform::FluidState> {
        None
    }
}

impl crate::platform::Backend for TestServer {}
impl crate::platform::BackendMut for TestServer {}

/// The fake level has no entity but the players': an entity by id is the SDK fake's.
impl EntitiesHost for TestServer {
    /// The one fake level is the overworld.
    fn level(&self, dimension: &str) -> Option<LevelRef> {
        let level = self.fake.level.level();
        match dimension {
            "minecraft:overworld" => Some(level),
            "minecraft:the_nether" if self.nether => {
                Some(LevelRef::new(level.epoch(), DimensionKey::NETHER))
            }
            _ => None,
        }
    }

    /// A mob or stand-in taken away no longer resolves, as a removed entity's ID does not.
    fn entity(&self, id: u32) -> Option<EntityRef> {
        self.fake
            .entity(id)
            .filter(|&e| !self.mobs.iter().any(|m| m.entity == e && m.gone))
    }
}

/// The fake level holds no item entities: what it drops is only recorded.
impl ItemEntitiesHost for TestServer {
    fn item_entity(&self, entity: EntityRef) -> Option<crate::platform::ItemEntityRef> {
        self.loose(entity)
            .map(|_| crate::platform::ItemEntityRef::new(entity))
    }
}

impl ItemEntitiesBackend for TestServer {
    fn item_entity_stack(
        &self,
        item: crate::platform::ItemEntityRef,
        read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
    ) -> Option<()> {
        let (_, stack) = self.loose(item.entity())?;
        read(ItemStackView::from_stack(stack));
        Some(())
    }

    fn item_entity_pickup_delay(&self, _: crate::platform::ItemEntityRef) -> Option<i32> {
        None
    }

    fn item_entity_age(&self, _: crate::platform::ItemEntityRef) -> Option<i32> {
        None
    }

    fn item_entity_target(&self, _: crate::platform::ItemEntityRef) -> Option<u128> {
        None
    }

    fn item_entity_owner(&self, _: crate::platform::ItemEntityRef) -> Option<EntityRef> {
        None
    }
}

impl ItemEntitiesBackendMut for TestServer {
    fn item_entity_set_stack(
        &mut self,
        item: crate::platform::ItemEntityRef,
        stack: Option<ItemStack>,
    ) -> Result<bool, StackWriteError> {
        let Some(loose) = self.loose_items.iter_mut().find(|l| l.0 == item.entity()) else {
            return Ok(false);
        };
        let Some(stack) = stack else {
            return Ok(false);
        };
        loose.2 = stack;
        Ok(true)
    }

    fn item_entity_set_pickup_delay(
        &mut self,
        item: crate::platform::ItemEntityRef,
        _: i32,
    ) -> bool {
        self.loose(item.entity()).is_some()
    }

    fn item_entity_set_default_pickup_delay(
        &mut self,
        item: crate::platform::ItemEntityRef,
    ) -> bool {
        self.loose(item.entity()).is_some()
    }

    fn item_entity_set_no_pickup_delay(&mut self, item: crate::platform::ItemEntityRef) -> bool {
        self.loose(item.entity()).is_some()
    }

    fn item_entity_set_never_pickup(&mut self, item: crate::platform::ItemEntityRef) -> bool {
        self.loose(item.entity()).is_some()
    }

    fn item_entity_set_target(
        &mut self,
        item: crate::platform::ItemEntityRef,
        _: Option<u128>,
    ) -> bool {
        self.loose(item.entity()).is_some()
    }

    fn player_touch_item(
        &mut self,
        _: PlayerRef,
        _: crate::platform::ItemEntityRef,
    ) -> Result<u32, crate::platform::PickupError> {
        Ok(0)
    }

    fn player_touch_orb(
        &mut self,
        _: PlayerRef,
        _: crate::platform::ExperienceOrbRef,
    ) -> Result<bool, crate::platform::PickupError> {
        Ok(false)
    }
}

/// The fake level holds no projectiles.
impl ProjectilesServerHost for TestServer {
    fn projectile(&self, _: EntityRef) -> Option<crate::platform::ProjectileRef> {
        None
    }
}

/// The seat tests' mobs have no vanilla `Mob` side here (no sitting pose to set).
impl MobsHost for TestServer {
    fn mob(&self, entity: EntityRef) -> Option<crate::platform::MobRef> {
        (self.hunts.contains_key(&entity) || self.leads.contains_key(&entity))
            .then(|| crate::platform::MobRef::new(entity))
    }
}

impl crate::platform::prelude::EntityLeashBackend for TestServer {
    fn entity_leash_holder(&self, entity: EntityRef) -> Option<crate::platform::LeashHolder> {
        use crate::platform::LeashHolder;
        let holder = self.leads.get(&entity);
        Some(holder.map_or(LeashHolder::Unleashed, |h| LeashHolder::Entity(*h)))
    }
}

impl crate::platform::prelude::MobsBackend for TestServer {
    fn mob_target(&self, mob: crate::platform::MobRef) -> Option<crate::platform::LivingRef> {
        let target = self.hunts.get(&mob.entity())?.target?;
        Some(crate::platform::LivingRef::new(target))
    }

    fn mob_target_goals(
        &self,
        mob: crate::platform::MobRef,
    ) -> Option<Vec<crate::platform::MobGoalEntry>> {
        Some(vec![crate::platform::MobGoalEntry {
            priority: 1,
            id: "minecraft:hurt_by_target",
            running: self.hunts.get(&mob.entity())?.avenging,
        }])
    }
}

impl crate::platform::prelude::MobsBackendMut for TestServer {
    fn mob_set_in_sitting_pose(&mut self, _: crate::platform::MobRef, _: bool) -> bool {
        true
    }

    fn mob_set_target(
        &mut self,
        mob: crate::platform::MobRef,
        target: Option<crate::platform::LivingRef>,
    ) -> bool {
        let hunt = self.hunts.get_mut(&mob.entity());
        hunt.map(|h| h.target = target.map(|t| t.entity()))
            .is_some()
    }
}

/// The placed players and the hunting mobs are the fake level's only living entities.
impl LivingHost for TestServer {
    fn living(&self, entity: EntityRef) -> Option<crate::platform::LivingRef> {
        (self.standing(entity).is_some() || self.hunts.contains_key(&entity))
            .then(|| crate::platform::LivingRef::new(entity))
    }
}

impl PlayersHost for TestServer {
    fn player(&self, uuid: u128) -> Option<PlayerRef> {
        self.fake
            .player(uuid)
            .filter(|_| !self.fakes.contains_key(&uuid))
    }
}

/// Refuses what the game refuses: an online player's UUID, and a second name for a UUID.
impl PlayersServerHost for TestServer {
    fn fake_player(&mut self, _: LevelRef, uuid: u128, name: &str) -> Option<PlayerRef> {
        if let Some(first) = self.fakes.get(&uuid) {
            return self.fake.player(uuid).filter(|_| first == name);
        }
        if self.fake.player(uuid).is_some() {
            return None;
        }
        let entity = FAKE_PLAYERS_FROM + self.fakes.len() as u32;
        self.fakes.insert(uuid, name.to_owned());
        self.standing.push((uuid, [0.0; 3]));
        self.fake.join(uuid, entity);
        self.fake.player(uuid)
    }
}

impl ConfigServerHost for TestServer {
    fn tick_rate_is_frozen(&self) -> Option<bool> {
        Some(self.frozen)
    }

    fn world_dir(&self) -> Option<std::path::PathBuf> {
        self.world.as_ref().map(|dir| dir.path().to_owned())
    }
}

impl ServicesServerHost for TestServer {
    fn commands(&mut self) -> &mut dyn crate::platform::Commands {
        self.fake.commands()
    }

    fn players(&self) -> &dyn crate::platform::Players {
        &self.fake.players
    }
}

impl crate::platform::prelude::EntityAirFluidsBackend for TestServer {
    fn entity_is_in_water(&self, _: EntityRef) -> Option<bool> {
        Some(false)
    }

    fn entity_is_in_lava(&self, _: EntityRef) -> Option<bool> {
        Some(false)
    }
}

impl EntityStanceBackend for TestServer {
    fn entity_spectator(&self, entity: EntityRef) -> Option<bool> {
        Some(self.spectators.contains(&entity))
    }

    fn entity_is_shift_key_down(&self, _: EntityRef) -> Option<bool> {
        Some(self.sneaking)
    }

    fn entity_is_crouching(&self, _: EntityRef) -> Option<bool> {
        Some(self.sneaking)
    }

    fn entity_is_sprinting(&self, _: EntityRef) -> Option<bool> {
        Some(false)
    }
}

impl PlayerSessionBackend for TestServer {
    fn player_persistent_data(&self, _: PlayerRef) -> Option<&Compound> {
        Some(&self.player_data)
    }

    fn player_permission_level(&self, player: PlayerRef) -> Option<u8> {
        Some(self.levels.get(&player.uuid()).copied().unwrap_or(0))
    }

    fn player_is_singleplayer_owner(&self, player: PlayerRef) -> bool {
        self.owner == Some(player.uuid())
    }

    fn player_name(&self, _: PlayerRef) -> Option<&str> {
        Some("Tester")
    }
}

impl PlayerSessionBackendMut for TestServer {
    fn player_set_persistent_data_key(
        &mut self,
        _: PlayerRef,
        key: &crate::platform::JavaString,
        value: Option<&crate::platform::Tag>,
    ) -> Result<(), crate::platform::PlayerPersistentDataError> {
        match value {
            Some(value) => self.player_data.insert(key.clone(), value.clone()),
            None => self.player_data.remove(key),
        };
        Ok(())
    }
}

impl PlayerFakesBackend for TestServer {
    fn player_is_fake(&self, player: PlayerRef) -> Option<bool> {
        Some(self.fakes.contains_key(&player.uuid()))
    }
}

impl crate::platform::prelude::PlayerWorldBackendMut for TestServer {
    fn player_respawn_target(
        &mut self,
        _: PlayerRef,
    ) -> Result<crate::platform::RespawnTarget, crate::platform::RespawnTargetUnavailable> {
        let position = self
            .respawn
            .ok_or(crate::platform::RespawnTargetUnavailable::Loading)?;
        Ok(crate::platform::__private::built::RespawnTarget {
            level: self.fake.level.level(),
            position,
            yaw: 0.0,
            pitch: 0.0,
            missing_respawn_block: false,
        }
        .into())
    }
}

impl PlayerWorldBackend for TestServer {
    fn player_level(&self, player: PlayerRef) -> Option<LevelRef> {
        PlayerWorldBackend::player_level(&self.fake, player)
    }

    fn player_dimension(&self, player: PlayerRef) -> Option<Identifier> {
        PlayerWorldBackend::player_dimension(&self.fake, player)
    }
}

impl PlayerMenusBackend for TestServer {
    fn player_container_menu(&self, player: PlayerRef) -> Option<crate::platform::MenuRef> {
        let (owner, _) = self.menu.as_ref()?;
        (*owner == player).then(|| crate::platform::__private::game::menu_ref(player, 1, 1))
    }
}

impl PlayerMenusBackendMut for TestServer {
    fn player_open_mod_menu(
        &mut self,
        player: PlayerRef,
        request: crate::platform::ModMenuOpen,
    ) -> Result<Option<crate::platform::MenuRef>, crate::platform::OpenMenuError> {
        if let Some(refusal) = self.menu_open_refusal.clone() {
            return Err(refusal);
        }
        let id = request
            .menu
            .id(&*self)
            .ok_or(crate::platform::OpenMenuError::NotModMenu)?;
        let known = crate::platform::__private::menu_keys()
            .into_iter()
            .any(|key| {
                crate::platform::__private::menu_key_id(key)
                    .is_some_and(|name| name.as_str() == id.as_str())
            });
        if !known {
            return Err(crate::platform::OpenMenuError::NotModMenu);
        }
        self.mod_menu_opens.push(OpenedModMenu {
            player,
            menu: id.as_str().to_owned(),
            title: request.title,
            extra: request.extra,
            data: request.data,
            opening_hand: request.opening_hand,
            replace: request.replace,
        });
        self.menu = Some((player, None));
        self.menu_backed.clear();
        Ok(Some(crate::platform::__private::game::menu_ref(
            player, 1, 1,
        )))
    }
}

impl MenusBackend for TestServer {
    fn menu_container_id(&self, _: crate::platform::MenuRef) -> Option<i32> {
        self.menu.as_ref().map(|_| 1)
    }

    fn menu_carried(&self, _: crate::platform::MenuRef) -> Option<Option<ItemStack>> {
        Some(self.menu.as_ref()?.1.clone())
    }

    fn menu_kind(&self, _: crate::platform::MenuRef) -> Option<Option<String>> {
        Some(Some(self.menu_kind.into()))
    }
}

impl MenusClientBackend for TestServer {}

impl MenusBackendMut for TestServer {
    fn menu_back_slots(
        &mut self,
        _: crate::platform::MenuRef,
        places: Vec<crate::platform::MenuSlotPlace>,
    ) -> Result<(), crate::platform::MenuSlotBackRefusal> {
        if self.menu.is_none() {
            return Err(crate::platform::MenuSlotBackRefusal::NoPlayerOrWindow);
        }
        if let Some(refusal) = self.menu_back_refusal {
            return Err(refusal);
        }
        if self
            .menu_back_limit
            .is_some_and(|limit| places.len() > limit)
        {
            return Err(crate::platform::MenuSlotBackRefusal::TooManyPlaces);
        }
        self.menu_backed.push(places);
        Ok(())
    }

    /// The carried stack goes to the inventory, a dead player's too, as the game does: into the
    /// stacks like it, then an empty slot.
    fn menu_close_container(&mut self, _: crate::platform::MenuRef) -> bool {
        let Some((player, carried)) = self.menu.take() else {
            return false;
        };
        let carried = match &mut self.returned_late {
            Some(late) => {
                late.extend(carried);
                None
            }
            None => carried,
        };
        let slots = &mut self.fake.players.get_mut(player.uuid()).unwrap().slots;
        if let Some(mut carried) = carried {
            let mut left = carried.count();
            for slot in 0..36 {
                let like = slots.get_mut(&slot);
                let Some(stack) = like.filter(|s| s.is_stackable_with(&carried)) else {
                    continue;
                };
                let moved = left.min(64 - stack.count());
                stack.set_count(stack.count() + moved).unwrap();
                left -= moved;
            }
            if carried.set_count(left).is_ok() {
                let empty = (0..36).find(|i| !slots.contains_key(i)).unwrap();
                slots.insert(empty, carried);
            }
        }
        if let Some(save) = self.menu_saves {
            save(slots.get_mut(&0).unwrap());
        }
        true
    }
}

/// The fake level runs no action: every one is refused, so a deployer acts on nothing.
impl PlayerFakesBackendMut for TestServer {
    fn player_perform_action_scoped(
        &mut self,
        player: PlayerRef,
        _: crate::platform::PlayerAction,
        _: crate::platform::PlayerActionSetup,
    ) -> Result<crate::platform::ScopedActionResult, crate::platform::ActionRefused> {
        let uuid = player.uuid();
        self.acted
            .push((uuid, crate::glue::processing::acting_for(uuid)));
        Err(crate::platform::ActionRefused::OutOfReach)
    }
}

impl PayloadsBackendMut for TestServer {
    fn player_send_payload(
        &mut self,
        player: PlayerRef,
        _: &crate::platform::PayloadId,
        bytes: crate::platform::PayloadBytes,
    ) -> Result<crate::platform::PayloadAccepted, crate::platform::PayloadSendError> {
        let (channel, data) = crate::glue::net::decode(&bytes.0).unwrap();
        self.sent.push((player.uuid(), channel, data));
        Ok(crate::platform::PayloadAccepted::Queued)
    }

    fn player_send_bundled_payloads(
        &mut self,
        _: PlayerRef,
        _: &crate::platform::PayloadBundle,
    ) -> Result<crate::platform::PayloadAccepted, crate::platform::PayloadSendError> {
        Err(crate::platform::PayloadSendError::Disconnected)
    }
}

impl PlayerMessagesBackendMut for TestServer {
    fn player_play_sound(
        &mut self,
        player: PlayerRef,
        sound: &str,
        _: crate::platform::SoundSource,
        _: f32,
        _: f32,
    ) -> bool {
        self.player_sounds.push((player.uuid(), sound.to_owned()));
        true
    }

    fn player_action_bar(
        &mut self,
        player: PlayerRef,
        text: crate::platform::Text,
    ) -> Result<bool, crate::platform::TextFormError> {
        self.action_bars.push((player.uuid(), text));
        Ok(true)
    }

    fn player_tell(
        &mut self,
        player: PlayerRef,
        text: crate::platform::Text,
    ) -> Result<bool, crate::platform::TextFormError> {
        self.told.push((player.uuid(), text));
        Ok(true)
    }
}

/// Records the trigger fired, as a game that has the mod's advancements would test and award it.
impl PlayerProgressBackendMut for TestServer {
    fn player_trigger_criterion(
        &mut self,
        player: PlayerRef,
        trigger: &Identifier,
        _: &mut dyn CriterionTest,
    ) -> Result<(), TriggerCriterionError> {
        self.criteria.push((player.uuid(), trigger.to_string()));
        Ok(())
    }

    fn player_award_stat(
        &mut self,
        _: PlayerRef,
        _: crate::platform::StatType,
        key: &str,
        amount: i32,
    ) -> bool {
        self.stats.push((key.to_owned(), amount));
        true
    }
}

/// A fake level has no clients to show a break to; its sounds are recorded by id.
impl LevelEffectsBackendMut for TestServer {
    fn level_level_event(&mut self, _: LevelRef, _: i32, _: [i32; 3], _: i32) -> bool {
        true
    }

    fn level_play_sound(
        &mut self,
        _: LevelRef,
        sound: &str,
        at: [f64; 3],
        _: crate::platform::SoundSource,
        volume: f32,
        pitch: f32,
        except: Option<PlayerRef>,
    ) -> bool {
        self.sounds_except.push(except.map(|p| p.uuid()));
        self.sounds.push(sound.to_owned());
        self.sounds_at.push(at);
        self.sounds_volume.push((volume, pitch));
        true
    }

    fn level_game_event(
        &mut self,
        _: LevelRef,
        event: &str,
        at: [f64; 3],
        _: crate::platform::GameEventContext,
    ) -> bool {
        self.game_events.push((event.to_owned(), at));
        true
    }

    fn level_block_break_effect(&mut self, _: LevelRef, pos: [i32; 3], state: BlockState) -> bool {
        self.break_effects.push((pos, state));
        true
    }

    /// A fake level has no clients; its particles are recorded by position.
    fn level_send_particles(
        &mut self,
        _: LevelRef,
        _: &crate::platform::ParticleOptions,
        _: Option<BlockState>,
        at: [f64; 3],
        spread: [f64; 3],
        _: f64,
        count: i32,
    ) -> bool {
        self.particles.push((at, count));
        self.spreads.push(spread);
        true
    }

    fn level_send_particles_batch(
        &mut self,
        _: LevelRef,
        _: &crate::platform::ParticleOptions,
        _: Option<BlockState>,
        positions: &[[f64; 3]],
        _: [f64; 3],
        _: f64,
        _: i32,
    ) -> bool {
        self.particles.extend(positions.iter().map(|at| (*at, 0)));
        true
    }
}

/// Any block with a collision shape conducts redstone; only the positions a test powers give a
/// signal, of 15.
impl LevelSignalsBackend for TestServer {
    fn level_is_redstone_conductor(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        let state = self.level_block_state(level, pos)?;
        Some(Some(state) != self.block_state_id(AIR) && !self.hollow.contains(&state))
    }

    fn level_signal(
        &self,
        _: LevelRef,
        pos: [i32; 3],
        _: crate::platform::Direction,
    ) -> Option<i32> {
        Some(if self.signals.contains(&pos) { 15 } else { 0 })
    }

    fn level_direct_signal(
        &self,
        _: LevelRef,
        pos: [i32; 3],
        _: crate::platform::Direction,
    ) -> Option<i32> {
        Some(if self.signals.contains(&pos) { 15 } else { 0 })
    }

    fn level_direct_signal_to(&self, _: LevelRef, pos: [i32; 3]) -> Option<i32> {
        Some(if self.signals.contains(&pos) { 15 } else { 0 })
    }

    fn level_best_neighbor_signal(&self, _: LevelRef, pos: [i32; 3]) -> Option<i32> {
        Some(if self.signals.contains(&pos) { 15 } else { 0 })
    }

    fn level_has_neighbor_signal(&self, _: LevelRef, pos: [i32; 3]) -> bool {
        self.signals.contains(&pos)
    }
}

/// A fake level has no neighbours to tell.
impl LevelBlockUpdatesBackendMut for TestServer {
    fn level_set_break_progress(
        &mut self,
        _: LevelRef,
        _: i32,
        pos: [i32; 3],
        progress: i32,
    ) -> bool {
        if (0..10).contains(&progress) {
            self.cracks.insert(pos, progress);
        } else {
            self.cracks.remove(&pos);
        }
        true
    }

    fn level_neighbor_changed(
        &mut self,
        _: LevelRef,
        _: [i32; 3],
        _: BlockState,
    ) -> Result<bool, LevelWriteError> {
        Ok(true)
    }

    fn level_update_neighbors(
        &mut self,
        _: LevelRef,
        pos: [i32; 3],
        _: BlockState,
        _: NeighbourUpdate,
    ) -> Result<bool, LevelWriteError> {
        self.neighbors_told.push(pos);
        Ok(true)
    }
}

#[derive(Default)]
struct ColumnData(HashMap<Option<[i32; 2]>, crate::platform::Attachments>);

/// An entity that isn't there any more, for `saves_apart`.
pub(super) const GONE: u32 = 9998;

impl crate::platform::AttachmentHost for ColumnData {
    fn validate_attachment(&self, _: &str, _: &str, _: bool) -> Result<(), AttachmentError> {
        Ok(())
    }

    fn attachments(
        &mut self,
        holder: crate::platform::Holder,
        _: crate::platform::AttachmentAccess,
    ) -> Result<&mut crate::platform::Attachments, AttachmentError> {
        let column = match holder {
            crate::platform::Holder::Chunk(at) => Some(at),
            crate::platform::Holder::Entity(GONE) => return Err(AttachmentError::MissingHolder),
            _ => None,
        };
        Ok(self.0.entry(column).or_default())
    }
}

impl ModStateHost for TestServer {
    fn attachments(&mut self) -> &mut dyn AttachmentStore {
        if self.saves_apart {
            return &mut self.columns;
        }
        self.fake.attachments()
    }

    /// The fake keeps no index of what holds an attachment.
    fn attachment_query(
        &self,
        _: &crate::platform::AttachmentCaptureKey<'_>,
    ) -> Result<crate::platform::AttachmentBatch, crate::platform::AttachmentError> {
        Err(crate::platform::AttachmentError::TypeMismatch)
    }
}

impl BlockStatesHost for TestServer {
    fn fluid_key(&self, id: &str) -> Option<FluidKey> {
        self.fake.fluid_key(id)
    }

    fn item_crafting_remainder(&self, _: &ItemStack) -> Option<ItemStack> {
        None
    }

    fn block_state_id(&self, name: &str) -> Option<BlockState> {
        self.states
            .iter()
            .find_map(|&(text, state)| (text == name).then_some(state))
            .or_else(|| {
                let mut all = self.states.iter();
                all.find_map(|&(text, state)| (states::split(text).0 == name).then_some(state))
            })
    }

    fn block_state_string(&self, state: BlockState) -> Option<String> {
        self.states
            .iter()
            .find_map(|&(text, s)| (s == state).then(|| text.to_owned()))
    }

    fn block_state_default(&self, block: BlockKey) -> Option<BlockState> {
        self.states
            .iter()
            .find_map(|&(_, state)| (state.block() == block).then_some(state))
    }

    /// The item a test gave the block (`block_items`), else air, as the game answers for a block
    /// with none (`Block.asItem`).
    fn block_item(&self, block: BlockKey) -> Option<ItemKey> {
        self.block_items
            .iter()
            .find_map(|&(b, item)| (b == block).then_some(item))
            .or_else(|| self.item_key(&Identifier::parse(AIR).ok()?))
    }

    /// The block a test gave an item (`block_items`); an item with none places no block.
    fn item_block(&self, item: ItemKey) -> Option<BlockKey> {
        self.block_items
            .iter()
            .find_map(|&(block, i)| (i == item).then_some(block))
    }
}

impl BlockStatesBackend for TestServer {
    fn bucket_fluid(&self, bucket: ItemKey) -> Result<Option<FluidKey>, LevelReadError> {
        BlockStatesBackend::bucket_fluid(&self.fake, bucket)
    }

    fn fluid_bucket(&self, fluid: FluidKey) -> Result<Option<ItemKey>, LevelReadError> {
        BlockStatesBackend::fluid_bucket(&self.fake, fluid)
    }

    fn block_state_sound(&self, _: BlockState) -> Option<crate::platform::BlockSoundType> {
        self.block_sound.clone()
    }

    fn block_state_friction(&self, _: BlockState) -> Option<f32> {
        Some(0.6)
    }

    /// The game knows of none on a mod's block.
    fn block_state_has_block_entity(&self, _: BlockState) -> Option<bool> {
        Some(false)
    }

    fn block_state_is_solid_render(&self, state: BlockState) -> Option<bool> {
        Some(self.solid.contains(&state))
    }

    /// Every state but air and the hollow ones conducts redstone.
    fn block_state_is_redstone_conductor(&self, state: BlockState) -> Option<bool> {
        let text = self.block_state_string(state)?;
        Some(text != AIR && !self.hollow.contains(&state))
    }

    fn block_state_is_solid(&self, state: BlockState) -> Option<bool> {
        self.block_state_is_redstone_conductor(state)
    }

    /// Every state but air and the hollow ones is a full cube.
    fn block_state_collision_is_full_block(&self, state: BlockState) -> Option<bool> {
        self.block_state_is_redstone_conductor(state)
    }

    /// Only air, water and snow can be built over in the fake level.
    fn block_state_replaceable(&self, state: BlockState) -> Option<bool> {
        let text = self.block_state_string(state)?;
        let name = states::split(&text).0;
        Some(crate::glue::is_air(name) || matches!(name, "minecraft:water" | "minecraft:snow"))
    }

    /// A state a test gave a destroy speed breaks at it; every other as stone does.
    fn block_state_destroy_speed(&self, state: BlockState) -> Option<f32> {
        self.block_state_string(state)
            .map(|_| self.destroy_speeds.get(&state).copied().unwrap_or(1.5))
    }

    /// A state a test gave a piston push reaction answers it; every other vanilla's default.
    fn block_state_piston_push_reaction(
        &self,
        state: BlockState,
    ) -> Result<Option<PushReaction>, LevelReadError> {
        Ok(Some(
            self.push_reactions
                .get(&state)
                .copied()
                .unwrap_or(PushReaction::PushPull),
        ))
    }

    /// The fake level holds no fluid.
    fn block_state_fluid_state(&self, _: BlockState) -> Result<Option<FluidState>, LevelReadError> {
        Err(LevelReadError::Unavailable)
    }

    /// No block of the fake level is of a class asked about.
    fn block_state_class(
        &self,
        _: BlockState,
        _: crate::platform::BlockClass,
    ) -> Result<Option<bool>, LevelReadError> {
        Ok(Some(false))
    }

    /// Every block of the fake level but air is a full cube.
    fn block_state_outline(
        &self,
        state: BlockState,
    ) -> Result<Option<&[[f64; 6]]>, LevelReadError> {
        const CUBE: &[[f64; 6]] = &[[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]];
        let text = self.block_state_string(state);
        Ok(text.map(|text| if text == AIR { &[] } else { CUBE }))
    }

    /// A state's property, as its text names it.
    fn block_metadata_property(
        &self,
        state: BlockState,
        name: &str,
    ) -> Result<Option<&str>, BlockStateError> {
        let Some(text) = self
            .states
            .iter()
            .find_map(|&(text, s)| (s == state).then_some(text))
        else {
            return Err(BlockStateError::UnknownState);
        };
        let (_, props) = states::split(text);
        Ok(props.into_iter().find(|(k, _)| *k == name).map(|(_, v)| v))
    }

    fn block_metadata_visit_properties(
        &self,
        state: BlockState,
        visit: &mut dyn FnMut(&str, &str),
    ) -> Result<(), BlockStateError> {
        let Some(text) = self
            .states
            .iter()
            .find_map(|&(text, s)| (s == state).then_some(text))
        else {
            return Err(BlockStateError::UnknownState);
        };
        let (_, props) = states::split(text);
        for (k, v) in props {
            visit(k, v);
        }
        Ok(())
    }

    fn block_metadata_name(&self, block: BlockKey) -> Result<&str, BlockStateError> {
        self.states
            .iter()
            .find(|(_, s)| s.block() == block)
            .map(|(text, _)| states::split(text).0)
            .ok_or(BlockStateError::UnknownBlock)
    }

    /// The properties of the states of `block` a test names.
    fn block_metadata_state_definition(
        &self,
        block: BlockKey,
    ) -> Result<crate::platform::StateProperties<'_>, BlockStateError> {
        let mut found = std::collections::BTreeMap::<String, Vec<String>>::new();
        for (text, _) in self.states.iter().filter(|(_, s)| s.block() == block) {
            for (k, v) in states::split(text).1 {
                let values = found.entry(k.to_owned()).or_default();
                if !values.iter().any(|x| x == v) {
                    values.push(v.to_owned());
                }
            }
        }
        let found: Vec<_> = found.into_iter().collect();
        Ok(crate::platform::StateProperties::of(found.leak()))
    }

    fn block_states_of(&self, block: BlockKey) -> Option<BlockStateRange> {
        let first = self.block_state_default(block)?;
        let len = self
            .states
            .iter()
            .filter(|(_, state)| state.block() == block)
            .count()
            .try_into()
            .ok()?;
        BlockStateRange::new(first, len).ok()
    }

    /// The first state of `block` whose properties take every one of `properties`.
    fn block_metadata_of(
        &self,
        block: BlockKey,
        properties: &[StateConstraint],
    ) -> Result<BlockState, BlockStateError> {
        self.states
            .iter()
            .find(|&&(text, state)| {
                let (_, props) = states::split(text);
                state.block() == block
                    && properties
                        .iter()
                        .all(|c| props.iter().any(|(k, v)| *k == c.name && *v == c.value))
            })
            .map(|&(_, state)| state)
            .ok_or(BlockStateError::UnknownState)
    }

    fn block_metadata_with(
        &self,
        state: BlockState,
        name: &str,
        value: &str,
    ) -> Result<BlockState, BlockStateError> {
        if self.block_state_id(ANCHOR) == Some(state) && (name, value) == ("axis", "x") {
            return Ok(state);
        }
        let text = self
            .block_state_string(state)
            .ok_or(BlockStateError::UnknownState)?;
        let (block, props) = states::split(&text);
        let want: Vec<(&str, &str)> = props
            .iter()
            .map(|&(k, v)| if k == name { (k, value) } else { (k, v) })
            .collect();
        if !props.iter().any(|(k, _)| *k == name) {
            return Err(BlockStateError::UnknownState);
        }
        self.states
            .iter()
            .find(|&&(t, _)| {
                let (b, p) = states::split(t);
                b == block && p == want
            })
            .map(|&(_, s)| s)
            .ok_or(BlockStateError::UnknownState)
    }
}

impl BlockEntitiesHost for TestServer {
    fn block_entity(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockEntityRef> {
        if self.hidden_entities.contains(&pos) {
            return None;
        }
        BlockEntitiesHost::block_entity(&self.fake, level, pos)
    }
}

/// The level a hook is handed in these tests: the states a test placed, and its tables, as the
/// game's level view answers them. A wrapper, since [`TestServer`] answers the block-state facts
/// itself ([`BlockStatesHost`]).
pub(in crate::glue) struct LevelView<'a>(pub(in crate::glue) &'a TestServer);

impl crate::platform::LevelRandomHost for LevelView<'_> {}

impl crate::platform::HitHost for LevelView<'_> {}

impl LevelHost for LevelView<'_> {
    fn min_y(&self) -> i32 {
        MIN_Y
    }

    fn height(&self) -> i32 {
        HEIGHT
    }

    fn tags(&self) -> &dyn Tags {
        self.0
    }

    fn block_entity_data(&self, entity: BlockEntityRef) -> Option<Compound> {
        self.0.entity_data.get(&entity.fields().position).cloned()
    }

    fn block_entity(&self, pos: [i32; 3]) -> Option<BlockEntityRef> {
        BlockEntitiesHost::block_entity(self.0, self.0.fake.level.level(), pos)
    }

    fn block_state(&self, pos: [i32; 3]) -> Option<BlockState> {
        self.0.blocks.get(&pos).copied().or(self.0.fill)
    }

    fn state_block(&self, state: BlockState) -> Option<&str> {
        let text = self
            .0
            .states
            .iter()
            .find_map(|&(text, s)| (s == state).then_some(text))?;
        Some(states::split(text).0)
    }

    fn state_string(&self, state: BlockState) -> Option<String> {
        BlockStatesHost::block_state_string(self.0, state)
    }

    fn state_with_property(&self, state: BlockState, key: &str, value: &str) -> Option<BlockState> {
        state.with(&self.block_states(), key, value).ok()
    }

    fn block_states(&self) -> crate::platform::BlockStates<'_> {
        crate::platform::HostBlockStates::block_states(self.0)
    }

    fn has_neighbor_signal(&self, pos: [i32; 3]) -> Option<bool> {
        Some(self.0.signals.contains(&pos))
    }

    fn block_face_sturdy(
        &self,
        pos: [i32; 3],
        face: crate::platform::BlockFace,
        support: crate::platform::SupportType,
    ) -> Option<bool> {
        let level = self.0.fake.level.level();
        self.0.level_block_face_sturdy(level, pos, face, support)
    }

    fn collision_shape(&self, pos: [i32; 3]) -> Option<crate::platform::VoxelShape> {
        let level = self.0.fake.level.level();
        let mut boxes = Vec::new();
        let _ = self.0.level_visit_block_shape(
            level,
            self.block_state(pos)?,
            pos,
            BlockShapeKind::Collision,
            &mut |b| {
                boxes.push(b);
                ControlFlow::Continue(())
            },
        )?;
        crate::platform::VoxelShape::try_from_boxes(&boxes).ok()
    }
}

impl ItemsHost for TestServer {
    fn hover_name(
        &self,
        stack: &ItemStack,
    ) -> Result<crate::platform::Text, crate::platform::TextFormError> {
        use crate::glue::names::Named as _;
        let id = stack.item().name(self);
        if self.keyed_names {
            let key = format!("item.{}", id.replace(':', "."));
            return Ok(crate::platform::Text::translate(key, Vec::new()));
        }
        Ok(crate::platform::Text::literal(id))
    }

    fn creative_tabs(
        &mut self,
        _: crate::platform::CreativeTabPermissions,
    ) -> Result<std::sync::Arc<CreativeModeTabs>, CreativeTabReadError> {
        Err(CreativeTabReadError::Unavailable)
    }

    fn item_key(&self, id: &Identifier) -> Option<ItemKey> {
        if self.missing_items.contains(id.as_str()) {
            return None;
        }
        self.fake.item_key(id)
    }

    fn max_damage(&self, item: ItemKey) -> Option<u32> {
        match self.item_key_id(item)? {
            SAND_PAPER => Some(8),
            "create:potato_cannon" => Some(100),
            "create:super_glue" => Some(99),
            _ => None,
        }
    }

    fn item_default_component(&self, _: ItemKey, _: &str) -> Option<crate::platform::Tag> {
        None
    }

    fn item_burn_time(&self, item: ItemKey) -> Option<i32> {
        (self.item_key_id(item) == Some(COAL)).then_some(1600)
    }

    fn item_compost_chance(&self, _: ItemKey) -> Option<f32> {
        None
    }

    fn max_stack_size(&self, item: ItemKey) -> Option<u32> {
        self.fake.max_stack_size(item)
    }

    fn built_creative_tabs(
        &self,
    ) -> Result<
        Option<std::sync::Arc<crate::platform::CreativeModeTabs>>,
        crate::platform::CreativeTabReadError,
    > {
        Ok(None)
    }
}

/// Unstyled text alone.
impl TextHost for TestServer {
    fn text_string(&self, text: &Text) -> String {
        use crate::platform::text::TextContent;
        let mut out = match &text.content {
            TextContent::Literal(s) => s.clone(),
            TextContent::Translatable { key, fallback, .. } => {
                fallback.clone().unwrap_or_else(|| key.clone())
            }
            _ => String::new(),
        };
        for child in &text.children {
            out.push_str(&self.text_string(child));
        }
        out
    }

    fn text_from_json(&self, json: &str) -> Result<Option<Text>, TextFormError> {
        use crate::platform::serde_json::{Value, from_str};
        let json: Value = from_str(json).unwrap_or_default();
        let text = json.as_str().or_else(|| json.get("text")?.as_str());
        Ok(text.map(Text::literal))
    }

    fn text_from_nbt(&self, tag: &Tag) -> Result<Option<Text>, TextFormError> {
        Ok(match tag {
            Tag::String(text) => Some(Text::literal(text.to_string_lossy())),
            Tag::Int(_) => return Err(TextFormError::Malformed),
            _ => None,
        })
    }

    fn text_to_nbt(&self, text: &Text) -> Result<Tag, TextFormError> {
        match &text.content {
            crate::platform::text::TextContent::Literal(text) => {
                Ok(Tag::String(text.as_str().into()))
            }
            other => panic!("{other:?}"),
        }
    }
}

/// The fixers read a banner's name as the JSON it was, and nothing else.
impl DatafixHost for TestServer {
    fn upgrade_nbt(
        &self,
        _kind: NbtDataType,
        _version: i32,
        mut nbt: Compound,
    ) -> Result<Compound, NbtUpgradeError> {
        if let Some(name) = nbt.get_mut(&"CustomName".into())
            && let Tag::String(json) = &*name
        {
            let json = json.to_string_lossy();
            *name = match json.parse() {
                Ok(number) => Tag::Int(number),
                Err(_) => Tag::String(json.trim_matches('"').into()),
            };
        }
        Ok(nbt)
    }
}

/// The blocks of the states the test server has, by name.
impl KeysHost for TestServer {
    fn registry_entry(&self, registry: &str, id: &str) -> Option<RegistryEntry> {
        let entry = RegistryEntry::new(
            Identifier::parse(registry).ok()?,
            Identifier::parse(id).ok()?,
        );
        let gone = id == "minecraft:hide_additional_tooltip"
            || registry == "minecraft:data_component_type" && id.starts_with("create:");
        (!gone && !id.starts_with("made:")).then_some(entry)
    }
    fn item_keys(&self) -> Vec<ItemKey> {
        self.item_keys.clone()
    }

    fn entity_type_keys(&self) -> Vec<EntityTypeKey> {
        Vec::new()
    }

    fn menu_keys(&self) -> Vec<crate::platform::MenuKey> {
        crate::platform::__private::menu_keys()
    }

    fn block_key(&self, id: &str) -> Option<BlockKey> {
        self.states
            .iter()
            .find_map(|&(text, state)| (states::split(text).0 == id).then(|| state.block()))
    }
}

impl KeysBackend for TestServer {
    fn menu_key_id(&self, key: crate::platform::MenuKey) -> Option<RegistryName> {
        crate::platform::__private::menu_key_id(key)
    }

    fn block_key_id(&self, block: BlockKey) -> Option<&str> {
        self.states
            .iter()
            .find_map(|&(text, state)| (state.block() == block).then(|| states::split(text).0))
    }

    fn item_key_id(&self, key: ItemKey) -> Option<&str> {
        self.fake.item_key_id(key)
    }

    fn fluid_key_id(&self, key: FluidKey) -> Option<&str> {
        let named = |id: &&String| self.fake.fluid_key(id) == Some(key);
        self.fluids.iter().find(named).map(String::as_str)
    }

    fn entity_type_key_id(&self, key: EntityTypeKey) -> Option<RegistryName> {
        self.fake.entity_type_key_id(key)
    }

    fn block_entity_type_key_id(&self, key: crate::platform::BlockEntityTypeKey) -> Option<&str> {
        (KINETIC.get() == Some(&key))
            .then_some(crate::glue::kinetics::TYPE)
            .or_else(|| {
                GAME_KINDS
                    .with_borrow(|kinds| kinds.iter().find(|(_, k)| *k == key).map(|(id, _)| *id))
            })
    }
}

impl BlockEntitiesBackend for TestServer {
    fn block_entity_kind(
        &self,
        entity: BlockEntityRef,
    ) -> Option<crate::platform::BlockEntityTypeKey> {
        self.entity_kinds
            .get(&entity.fields().position)
            .copied()
            .or_else(|| self.fake.block_entity_kind(entity))
    }

    fn block_entity_level(&self, entity: BlockEntityRef) -> Option<LevelRef> {
        Some(entity.fields().level)
    }

    /// The block entities a test gave a kind ([`TestServer::set_entity_kind`]) in the box.
    fn level_block_entities(
        &self,
        _level: LevelRef,
        min: [i32; 3],
        max: [i32; 3],
    ) -> Option<Vec<crate::platform::BlockEntityAt>> {
        let inside = |p: &[i32; 3]| (0..3).all(|i| min[i] <= p[i] && p[i] < max[i]);
        Some(
            self.entity_kinds
                .iter()
                .filter(|(p, _)| inside(p))
                .map(|(&p, &kind)| crate::platform::BlockEntityAt::new(p, kind))
                .collect(),
        )
    }

    fn block_entity_position(&self, entity: BlockEntityRef) -> Option<[i32; 3]> {
        Some(entity.fields().position)
    }

    /// Nobody has a menu open.
    fn block_entity_viewers(&self, _: BlockEntityRef) -> Option<Vec<PlayerRef>> {
        Some(Vec::new())
    }

    fn block_entity_data(&self, entity: BlockEntityRef) -> Option<Compound> {
        let pos = entity.fields().position;
        self.entity_data.get(&pos).cloned()
    }

    /// A Create block entity of the fake level declares no item slots, but those a test made
    /// with [`TestServer::container`], whose slots are its container's.
    fn block_entity_item_slot(
        &self,
        entity: BlockEntityRef,
        slot: u32,
    ) -> Result<Option<ItemStack>, crate::platform::BlockEntityItemError> {
        use crate::platform::BlockEntityItemError;
        let pos = entity.fields().position;
        if !self.containers.contains(&pos) {
            return Err(BlockEntityItemError::Unavailable);
        }
        if self.unknown_slots.contains(&(pos, slot)) {
            return Err(StackWriteError::UnknownItem.into());
        }
        let slots = &self
            .fake
            .level
            .block_entity_at(pos)
            .and_then(|e| e.items.as_ref())
            .ok_or(BlockEntityItemError::Stale)?
            .slots;
        slots
            .get(slot as usize)
            .cloned()
            .ok_or(BlockEntityItemError::SlotOutOfBounds {
                slot,
                slots: slots.len() as u32,
            })
    }
}

impl LevelDatapacksBackend for TestServer {
    fn level_visit_datapack_entries(
        &self,
        _: LevelRef,
        _: &str,
        _: &mut dyn FnMut(&str) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, crate::platform::DatapackReadError> {
        Err(crate::platform::DatapackReadError::Unavailable)
    }

    fn level_datapack_read(
        &self,
        _: LevelRef,
        _: &str,
        _: &str,
        _: &mut dyn FnMut(&crate::platform::DatapackEntry),
    ) -> Result<(), crate::platform::DatapackReadError> {
        Err(crate::platform::DatapackReadError::Unavailable)
    }

    fn datapack_int_provider_sample(
        &self,
        _: crate::platform::IntProviderValue,
        _: &mut dyn crate::platform::RandomSource,
    ) -> Result<i32, crate::platform::DatapackValueError> {
        Err(crate::platform::DatapackValueError::Unavailable)
    }

    fn datapack_block_state_provider_state(
        &self,
        _: crate::platform::BlockStateProviderValue,
        _: LevelRef,
        _: &mut dyn crate::platform::RandomSource,
        _: [i32; 3],
    ) -> Result<BlockState, crate::platform::DatapackValueError> {
        Err(crate::platform::DatapackValueError::Unavailable)
    }

    fn datapack_block_predicate_test(
        &self,
        _: crate::platform::BlockPredicateValue,
        _: LevelRef,
        _: [i32; 3],
    ) -> Result<bool, crate::platform::DatapackValueError> {
        Err(crate::platform::DatapackValueError::Unavailable)
    }

    fn datapack_holder_set_contains(
        &self,
        _: crate::platform::HolderSetValue,
        _: BlockKey,
    ) -> Result<bool, crate::platform::DatapackValueError> {
        Err(crate::platform::DatapackValueError::Unavailable)
    }

    fn level_recipe_for(
        &self,
        _: LevelRef,
        kind: &Identifier,
        _: &crate::platform::RecipeInput,
    ) -> Result<Option<crate::platform::RecipeMatch>, crate::platform::RecipeLookupError> {
        let made = self
            .crafting
            .filter(|_| kind.as_str() == "minecraft:crafting");
        Ok(made.map(|(id, item)| {
            let id = Identifier::parse(id).unwrap();
            crate::platform::RecipeMatch::new(id, self.stack(item, 1), Vec::new(), 0.0, 0)
        }))
    }
}

impl LevelDatapacksBackendMut for TestServer {
    /// A cloth's loot table drops its item, the belt's its connector.
    fn level_roll_loot(
        &mut self,
        _: LevelRef,
        table: &str,
        _: [f64; 3],
        _: Option<&ItemStack>,
        entity: Option<EntityRef>,
    ) -> Result<Option<Vec<ItemStack>>, StackWriteError> {
        let item = match table {
            "minecraft:blocks/snow" if entity.is_some() => "minecraft:snowball",
            "create:blocks/belt" => "create:belt_connector",
            "create:blocks/red_table_cloth" => "create:red_table_cloth",
            _ => return Ok(None),
        };
        let stack = self
            .item_key(&Identifier::parse(item).unwrap())
            .and_then(|key| ItemStack::new(key, 1));
        Ok(Some(stack.into_iter().collect()))
    }
}

impl BlockEntitiesBackendMut for TestServer {
    fn block_entity_set_item_slot(
        &mut self,
        entity: BlockEntityRef,
        _: &TransactionContext,
        slot: u32,
        stack: Option<ItemStack>,
    ) -> Result<bool, crate::platform::BlockEntityItemError> {
        if let Some(stack) = &stack {
            self.in_stack_size(stack)
                .map_err(crate::platform::BlockEntityItemError::StackRejected)?;
        }
        if self.refuse_slots.contains(&entity.fields().position) {
            return Err(crate::platform::BlockEntityItemError::Unavailable);
        }
        let pos = entity.fields().position;
        let erased = self.unknown_slots.remove(&(pos, slot));
        let changed = erased || self.block_entity_item_slot(entity, slot)? != stack;
        self.put_slot(entity.fields().position, slot as usize, stack);
        Ok(changed)
    }

    /// Merges `data` into the Create block entity's and loads it as the game does
    /// (`loadWithComponents`, the mod's `block_entity_on_load`), recursing into compounds as
    /// `/data merge block` does.
    fn block_entity_merge_data(
        &mut self,
        entity: BlockEntityRef,
        data: Compound,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        let pos = entity.fields().position;
        let Some(saved) = self.entity_data.get_mut(&pos) else {
            return Err(crate::platform::BlockEntityError::Stale);
        };
        merge_compound(saved, data);
        let saved = saved.clone();
        // A merge sends no load notice: it only brings in a block set down without one.
        if with_world(|w| w.block_at(0, pos)).flatten().is_none() {
            self.load_entity(pos, &saved);
        }
        Ok(true)
    }

    /// No client follows the fake level, so it is the merge alone.
    fn block_entity_merge_data_quiet(
        &mut self,
        entity: BlockEntityRef,
        data: Compound,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        self.block_entity_merge_data(entity, data)
    }

    /// Whatever the table, it gives [`Self::loot`].
    fn block_entity_unpack_loot_table(
        &mut self,
        entity: BlockEntityRef,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        let Some(data) = self.entity_data.get_mut(&entity.fields().position) else {
            return Ok(false);
        };
        if data.remove(&"LootTable".into()).is_none() {
            return Ok(false);
        }
        data.extend(self.loot.clone());
        Ok(true)
    }

    fn block_entity_sync(
        &mut self,
        entity: BlockEntityRef,
    ) -> Result<(), crate::platform::LevelWriteError> {
        self.data_sent.push(entity.fields().position);
        Ok(())
    }

    fn block_entity_set_changed(
        &mut self,
        entity: BlockEntityRef,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        self.set_changed.push(entity.fields().position);
        Ok(true)
    }

    fn block_entity_replace_data(
        &mut self,
        entity: BlockEntityRef,
        data: Compound,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        let replaced = self.block_entity_replace_data_quiet(entity, data);
        if replaced.is_ok() {
            self.data_sent.push(entity.fields().position);
        }
        replaced
    }

    fn block_entity_replace_data_quiet(
        &mut self,
        entity: BlockEntityRef,
        data: Compound,
    ) -> Result<bool, crate::platform::BlockEntityError> {
        let pos = entity.fields().position;
        let Some(saved) = self.entity_data.get_mut(&pos) else {
            return Err(crate::platform::BlockEntityError::Stale);
        };
        *saved = data.clone();
        self.load_saved_tanks(pos, &data);
        // A game's container reads its items anew: none without them.
        if !data.contains_key(&"Items".into())
            && self.blocks.get(&pos) == Some(&self.state(BARREL))
            && let Some(items) = &mut self.fake.level.block_entity(pos).items
        {
            items.slots.fill(None);
        }
        // The game tells the mod of no data the mod itself puts in.
        if !self.saves_apart {
            self.load_entity(pos, &data);
        }
        Ok(true)
    }
}

/// `/data merge block`'s nested-compound merge: compounds merge key by key, other values replace.
fn merge_compound(into: &mut Compound, from: Compound) {
    for (key, value) in from {
        match (into.get_mut(&key), value) {
            (Some(crate::platform::Tag::Compound(old)), crate::platform::Tag::Compound(new)) => {
                merge_compound(old, new)
            }
            (_, value) => {
                into.insert(key, value);
            }
        }
    }
}

impl ItemsBackend for TestServer {
    fn item_resource_use_duration(&self, _: &ItemStack) -> Option<i32> {
        Some(0)
    }

    fn item_equippable_slot(&self, _: &ItemStack) -> Option<String> {
        None
    }

    fn container_size(&self, at: BlockSide) -> Option<usize> {
        // No provider is asked in a level not in place.
        if !self.level_in_place(at.level) {
            return None;
        }
        ItemsBackend::container_size(&self.fake, at)
    }

    fn lend_container_stack(
        &self,
        at: BlockSide,
        slot: usize,
        read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
    ) {
        ItemsBackend::lend_container_stack(&self.fake, at, slot, read);
    }

    fn container_slot_backing(
        &self,
        at: BlockSide,
        slot: usize,
    ) -> Option<crate::platform::StorageSlot> {
        ItemsBackend::container_slot_backing(&self.fake, at, slot)
    }

    fn container_capacity(&self, at: BlockSide, slot: usize, stack: Option<&ItemStack>) -> u32 {
        ItemsBackend::container_capacity(&self.fake, at, slot, stack)
    }

    fn creative_stack_key(&self, stack: &ItemStack) -> Option<ItemStack> {
        Some(stack.clone())
    }

    fn entity_container_size(&self, entity: u32) -> Option<usize> {
        let items = self.own_items.as_ref().filter(|(e, _)| e.id() == entity);
        items.map(|(_, items)| items.len())
    }

    fn entity_equipment_size(&self, entity: u32) -> Option<usize> {
        ItemsBackend::entity_equipment_size(&self.fake, entity)
    }
}

/// An enchanted stack is spared, as if by Unbreaking every time.
impl ItemsBackendMut for TestServer {
    fn game_stack(
        &mut self,
        place: &crate::platform::ItemPlace,
        read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
    ) -> Option<()> {
        let crate::platform::ItemPlace::EntitySlot { slot, .. } = place else {
            return self.fake.game_stack(place, read);
        };
        let held = self.own_items.as_ref()?.1.get(*slot)?;
        read(ItemStackView::from_stack(held.as_ref()?));
        Some(())
    }

    fn game_extract(
        &mut self,
        place: &crate::platform::ItemPlace,
        resource: &crate::platform::ItemResource,
        amount: u32,
        tx: &TransactionContext,
    ) -> Result<u32, StackWriteError> {
        let crate::platform::ItemPlace::EntitySlot { slot, .. } = place else {
            return self.fake.game_extract(place, resource, amount, tx);
        };
        let held = self.own_items.as_mut().and_then(|(_, i)| i.get_mut(*slot));
        let whole = |s: &mut ItemStack| resource.matches(s) && s.count() == amount;
        Ok(held.and_then(|s| s.take_if(whole)).map_or(0, |s| s.count()))
    }

    /// Through the block's own rule of what goes where (`Container.canPlaceItem`): a basin's.
    fn container_insert(
        &mut self,
        at: BlockSide,
        slot: usize,
        resource: &crate::platform::ItemResource,
        amount: u32,
        tx: &TransactionContext,
    ) -> Result<Option<ItemStack>, StackWriteError> {
        let stack = resource.to_stack(amount);
        if self.closed.contains(&at.pos) {
            return Ok(stack);
        }
        let block = self.level_block_state(at.level, at.pos).map(|s| s.block());
        let items = self.fake.level.block_entity_at(at.pos);
        if block == Some(states::key(create_engine::Block::Basin))
            && let Some(items) = items.and_then(|e| e.items.as_ref())
            && let Some(stack) = &stack
            && !crate::glue::processing::basin::admits(&items.slots, slot, stack)
        {
            return Ok(Some(stack.clone()));
        }
        self.fake.container_insert(at, slot, resource, amount, tx)
    }

    fn container_extract(
        &mut self,
        at: BlockSide,
        slot: usize,
        amount: u32,
        tx: &TransactionContext,
    ) -> Option<ItemStack> {
        self.fake.container_extract(at, slot, amount, tx)
    }

    fn item_stack_hurt_and_break(
        &mut self,
        stack: &ItemStack,
        level: LevelRef,
        amount: i32,
        _: Option<PlayerRef>,
    ) -> Result<Option<ItemStack>, StackWriteError> {
        assert_eq!(level, self.fake.level.level());
        let enchanted = stack
            .components()
            .is_some_and(|c| c.as_nbt().get(&"minecraft:enchantments".into()).is_some());
        let Some(most) = self.max_damage(stack.item()).filter(|_| !enchanted) else {
            return Ok(Some(stack.clone()));
        };
        let mut worn = stack.clone();
        worn.set_damage(stack.damage() + amount as u32);
        Ok((worn.damage() < most).then_some(worn))
    }
}

/// The fake level is the one in place, unless a test parked it.
impl LevelTickingBackend for TestServer {
    fn level_in_place(&self, level: LevelRef) -> bool {
        if level.dimension() == DimensionKey::NETHER {
            return self.nether && self.parked;
        }
        !self.parked && LevelTickingBackend::level_in_place(&self.fake, level)
    }

    fn level_entity_ticking(&self, level: LevelRef, pos: [i32; 3]) -> Option<bool> {
        self.level_in_place(level).then(|| {
            self.level_is_loaded(level, pos)
                && !self.not_ticking.contains(&[pos[0] >> 4, pos[2] >> 4])
        })
    }
}

impl crate::platform::prelude::LevelTickingBackendMut for TestServer {
    fn with_level_random(&mut self, _: LevelRef, draw: crate::platform::RandomDraw<'_>) {
        if let Some(random) = &mut self.random {
            draw.run(random);
        }
    }
}

impl LevelDimensionBackend for TestServer {
    fn level_height(&self, _: LevelRef) -> Option<(i32, i32)> {
        Some((MIN_Y, HEIGHT))
    }

    fn level_in_world_bounds(&self, _: LevelRef, pos: [i32; 3]) -> Option<bool> {
        Some((MIN_Y..MIN_Y + HEIGHT).contains(&pos[1]))
    }

    fn dimension_key_id(&self, key: DimensionKey) -> Option<&str> {
        match key {
            DimensionKey::OVERWORLD => Some("minecraft:overworld"),
            DimensionKey::NETHER if self.nether => Some("minecraft:the_nether"),
            _ => None,
        }
    }
}

impl LevelChunksBackend for TestServer {
    fn level_chunk_ref(&self, level: LevelRef, pos: [i32; 2]) -> Option<crate::platform::ChunkRef> {
        Some(crate::platform::ChunkRef::new(level, pos))
    }

    fn chunk_loaded(&self, chunk: crate::platform::ChunkRef) -> bool {
        !self.unloaded.contains(&chunk.pos())
    }

    fn chunk_sections_with_block(
        &self,
        chunk: crate::platform::ChunkRef,
        block: BlockKey,
    ) -> Option<Vec<i32>> {
        let of = self
            .blocks
            .iter()
            .filter(|(p, state)| [p[0] >> 4, p[2] >> 4] == chunk.pos() && state.block() == block);
        let sections: std::collections::BTreeSet<i32> = of.map(|(p, _)| p[1] >> 4).collect();
        Some(sections.into_iter().collect())
    }

    fn level_is_loaded(&self, _: LevelRef, pos: [i32; 3]) -> bool {
        (MIN_Y..MIN_Y + HEIGHT).contains(&pos[1])
            && !self.unloaded.contains(&[pos[0] >> 4, pos[2] >> 4])
    }

    fn chunk_visit_watchers(
        &self,
        chunk: crate::platform::ChunkRef,
        visit: &mut dyn FnMut(PlayerRef) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, LevelReadError> {
        let sees = |uuid| {
            self.views
                .get(uuid)
                .is_none_or(|v| v.contains(&chunk.pos()))
        };
        Ok(self
            .online
            .iter()
            .filter(|uuid| sees(uuid))
            .filter_map(|uuid| PlayersHost::player(self, *uuid))
            .try_for_each(visit))
    }
}

/// Its client's player is `me`.
impl crate::platform::prelude::MenusClientHost for TestServer {
    fn local_player(&self) -> Option<PlayerRef> {
        PlayersHost::player(self, self.me?)
    }
}

/// Its client runs.
impl crate::platform::prelude::ClientViewClientHost for TestServer {
    fn tick_rate(&self) -> Option<crate::platform::ClientTickRate> {
        None
    }

    fn is_paused(&self) -> bool {
        false
    }

    fn crosshair_target(&self) -> Option<crate::platform::CrosshairTarget> {
        None
    }

    fn camera(&self) -> Option<crate::platform::Camera> {
        Some(crate::platform::Camera {
            position: [0.0; 3],
            eye_height: 0.0,
            partial_tick: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            fov_degrees: 70.0,
            near: 0.05,
            far: 1000.0,
            view: [0.0; 16],
            projection: [0.0; 16],
            dimension: String::new(),
        })
    }
}

crate::platform::__mod_api_impl_client_backend_mut_areas!(
    TestServer,
    except(entity_physics, entity_position)
);
impl crate::platform::ClientBackendMut for TestServer {}

impl EntityPositionClientBackendMut for TestServer {
    fn entity_set_pos(&mut self, entity: EntityRef, pos: [f64; 3]) -> Result<(), MoveWriteError> {
        EntityPositionBackendMut::entity_set_pos(self, entity, pos)
    }

    fn entity_set_on_ground(&mut self, e: EntityRef, on: bool) -> Result<(), MoveWriteError> {
        EntityPositionBackendMut::entity_set_on_ground(self, e, on)
    }
}

impl EntityPhysicsClientBackendMut for TestServer {
    fn entity_set_delta_movement(
        &mut self,
        entity: EntityRef,
        velocity: [f64; 3],
    ) -> Result<(), MoveWriteError> {
        EntityPhysicsBackendMut::entity_set_delta_movement(self, entity, velocity)
    }

    fn entity_reset_fall_distance(&mut self, entity: EntityRef) -> Result<(), MoveWriteError> {
        EntityPhysicsBackendMut::entity_reset_fall_distance(self, entity)
    }
}

/// Its client is on no server.
impl crate::platform::prelude::PayloadsClientHost for TestServer {
    fn send_payload_to_server(
        &mut self,
        _: &crate::platform::PayloadId,
        bytes: crate::platform::PayloadBytes,
    ) -> Result<crate::platform::PayloadAccepted, crate::platform::PayloadSendError> {
        self.asked_to_send
            .extend(crate::glue::net::decode(&bytes.0));
        Err(crate::platform::PayloadSendError::Disconnected)
    }
}

/// Its client's models all have this one face, on a sprite of the one alpha.
pub(in crate::glue) struct TestFace {
    pub(in crate::glue) uvs: [[f32; 2]; 4],
    pub(in crate::glue) tint: i32,
    pub(in crate::glue) alpha: u8,
}

impl Default for TestFace {
    fn default() -> Self {
        TestFace {
            uvs: [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]],
            tint: -1,
            alpha: 255,
        }
    }
}

impl crate::platform::__private::game::BakedQuadSource for TestFace {
    fn quad(&self, index: usize) -> Option<crate::platform::BakedQuad<'_>> {
        const CORNERS: [[f32; 3]; 4] = [[0., 1., 0.], [0., 1., 1.], [1., 1., 1.], [1., 1., 0.]];
        (index == 0).then(|| {
            crate::platform::__private::built::baked_quad(
                &CORNERS,
                &self.uvs,
                STONE,
                crate::platform::Direction::Up,
                None,
                self.tint,
                None,
                true,
                0,
            )
        })
    }

    fn len(&self) -> usize {
        1
    }
}

impl crate::platform::RenderAssets for TestServer {
    fn model(
        &self,
        id: &Identifier,
    ) -> Result<crate::platform::ModelRef, crate::platform::ModelError> {
        let at = self.models.iter().position(|m| *m == id.to_string());
        at.map(|slot| crate::platform::__private::built::model_ref(1, slot as u32))
            .ok_or(crate::platform::ModelError::UnknownModel)
    }

    fn block_state_models(
        &self,
        _: BlockState,
    ) -> Result<crate::platform::BakedModelKeys<'_>, crate::platform::ModelError> {
        Ok(crate::platform::__private::built::baked_model_keys(1, &[0]))
    }

    fn baked_model(
        &self,
        _: crate::platform::BakedModelKey,
    ) -> Result<crate::platform::BakedModelView<'_>, crate::platform::ModelError> {
        Ok(crate::platform::__private::built::baked_model_view(
            true, None, &self.face,
        ))
    }

    fn atlas_sprite_pixels(
        &self,
        _: crate::platform::SpriteRef,
    ) -> Result<crate::platform::AtlasSpritePixels, crate::platform::AtlasSpriteError> {
        let texels = [255, 255, 255, self.face.alpha].repeat(256);
        Ok(crate::platform::__private::built::atlas_sprite_pixels(
            16, 16, texels,
        ))
    }
}

impl crate::platform::prelude::ServicesClientHost for TestServer {
    fn render_assets(&self) -> &dyn crate::platform::RenderAssets {
        self
    }
}

impl crate::platform::prelude::ClientRenderClientHost for TestServer {
    fn set_section_dirty(&mut self, section: [i32; 3], _: bool) -> bool {
        self.dirtied.push(section);
        true
    }

    fn create_mesh(
        &self,
        _: &crate::platform::MeshDescriptor<'_>,
    ) -> Result<crate::platform::MeshRef, crate::platform::MeshError> {
        Err(crate::platform::MeshError::Unavailable)
    }

    fn texture_sprites(&self, textures: &[&str]) -> Vec<Option<crate::platform::SpriteRef>> {
        let sprite = crate::platform::SpriteRef {
            array: 0,
            layer: 0,
            animated: false,
            cutout: false,
        };
        vec![Some(sprite); textures.len()]
    }
}

/// Its client has no language: a text shows its key.
impl crate::platform::prelude::ConfigClientHost for TestServer {
    fn translate(&self, key: &str) -> Option<String> {
        self.keyed_names.then(|| key.to_owned())
    }
}

/// Its client's screen shows the slots a test put there.
impl crate::platform::prelude::ScreensClientHost for TestServer {
    fn screen_slot(&self, _: &str, slot: usize) -> Option<[f32; 2]> {
        self.screen_slots.borrow().get(&slot).copied()
    }

    fn set_screen_slot(
        &self,
        _: &str,
        slot: usize,
        at: Option<[f32; 2]>,
    ) -> Result<(), crate::platform::ScreenSlotRefusal> {
        let mut slots = self.screen_slots.borrow_mut();
        match at {
            Some(at) => slots.insert(slot, at),
            None => slots.remove(&slot),
        };
        Ok(())
    }

    fn mod_screen(&self) -> Option<&str> {
        self.own_screen.then_some("create")
    }

    fn mod_screen_open(&mut self, _: &str) -> bool {
        self.own_screen = true;
        true
    }

    fn mod_screen_close(&mut self, _: &str) {
        self.own_screen = false;
    }

    fn is_key_down(&self, _: &str) -> bool {
        self.shift
    }
}

/// Create's own keys, all bound to one, and the game's, down with `sprint`.
impl crate::platform::prelude::ClientInputClientHost for TestServer {
    fn modifiers(&self) -> crate::platform::ClientModifiers {
        crate::platform::ClientModifiers::default()
    }
    fn vanilla_key_mapping(
        &self,
        _: &str,
    ) -> Result<crate::platform::VanillaKeyMappingRef, crate::platform::MappingError> {
        let one = std::num::NonZeroU64::MIN;
        Ok(crate::platform::__private::vanilla_key_mapping_ref(one, 0))
    }

    fn mod_key_mapping(
        &self,
        _: &str,
        _: &str,
    ) -> Result<crate::platform::ModKeyMappingRef, crate::platform::ModKeyRefusal> {
        let one = std::num::NonZeroU64::MIN;
        Ok(crate::platform::__private::mod_key_mapping_ref(one, 0))
    }
}

impl crate::platform::prelude::ClientInputClientBackend for TestServer {
    fn vanilla_key_mapping_is_down(
        &self,
        _: crate::platform::VanillaKeyMappingRef,
    ) -> Result<bool, crate::platform::MappingError> {
        Ok(self.sprint)
    }

    fn vanilla_key_mapping_translated_key_message(
        &self,
        _: crate::platform::VanillaKeyMappingRef,
    ) -> Result<crate::platform::Text, crate::platform::MappingError> {
        Err(crate::platform::MappingError::Unavailable)
    }

    fn mod_key_mapping_binding(
        &self,
        _: crate::platform::ModKeyMappingRef,
    ) -> Result<(&str, crate::platform::ClientModifiers), crate::platform::ModKeyRefusal> {
        Ok(("key.keyboard.left.shift", Default::default()))
    }

    fn mod_key_mapping_translated_key_message(
        &self,
        _: crate::platform::ModKeyMappingRef,
    ) -> Result<crate::platform::Text, crate::platform::MappingError> {
        Ok(crate::platform::Text::literal("Button 4"))
    }
}

/// Its client's particles are kept for the test; the rest of its effects do nothing.
/// A fluid is called by its id.
impl crate::platform::prelude::ClientTextClientHost for TestServer {
    /// Every letter is six pixels wide.
    fn text_width(&self, text: &crate::platform::Text) -> i32 {
        match &text.content {
            crate::platform::text::TextContent::Literal(s) => s.chars().count() as i32 * 6,
            _ => 60,
        }
    }
}

impl crate::platform::prelude::DrawClientHost for TestServer {
    fn fluid_name(&self, fluid: &str) -> String {
        fluid.to_owned()
    }
}

impl crate::platform::prelude::EffectsClientHost for TestServer {
    fn add_particle(
        &mut self,
        options: &crate::platform::ParticleOptions,
        at: [f64; 3],
        _: [f64; 3],
    ) -> bool {
        self.thrown.push((options.clone(), at));
        true
    }

    fn play_local_sound(
        &self,
        sound: &crate::platform::SoundPlay,
        _: u32,
    ) -> Option<crate::platform::SoundRef> {
        let heard = (sound.identifier.to_string(), sound.pitch);
        self.heard.borrow_mut().push(heard);
        self.heard_volume.borrow_mut().push(sound.volume);
        None
    }
}

/// The fake level's portal lookup answers a fixed exit: the Overworld's exit portal of the
/// portal track tests.
impl LevelDimensionBackendMut for TestServer {
    fn level_find_or_create_portal_exit(
        &mut self,
        level: LevelRef,
        _: [i32; 3],
        _: [f64; 2],
    ) -> Result<crate::platform::PortalExit, crate::platform::PortalError> {
        let exit = crate::platform::PortalExit::new(
            level,
            [100.5, 64.0, 100.5],
            crate::platform::PortalRotation::new(
                crate::platform::PortalAngle::Set(0.0),
                crate::platform::PortalAngle::Set(0.0),
            ),
            None,
        );
        Ok(exit)
    }
}

impl LevelChunksBackendMut for TestServer {
    fn chunk_resend(
        &mut self,
        chunk: crate::platform::ChunkRef,
    ) -> Result<(), crate::platform::ChunkRefusal> {
        self.resent.push(chunk.pos());
        Ok(())
    }

    fn level_load_chunk(
        &mut self,
        _: LevelRef,
        chunk: [i32; 2],
    ) -> Result<(), crate::platform::ChunkLoadError> {
        if !self.loads {
            return Err(crate::platform::ChunkLoadError::Unloaded);
        }
        self.unloaded.remove(&chunk);
        Ok(())
    }
}

impl crate::platform::prelude::LevelTicketsBackendMut for TestServer {
    fn chunk_set_mod_forced(
        &mut self,
        chunk: crate::platform::ChunkRef,
        _: crate::platform::TicketController,
        owner: crate::platform::TicketOwner,
        on: bool,
        _: bool,
    ) -> bool {
        let ticket = (owner, chunk.level().dimension(), chunk.pos());
        let before = self.tickets.len();
        self.tickets.retain(|t| *t != ticket);
        let had = self.tickets.len() != before;
        if on {
            self.tickets.push(ticket);
        }
        had != on
    }
}

impl LevelBlocksBackend for TestServer {
    fn level_can_survive(
        &self,
        _: LevelRef,
        _: [i32; 3],
        state: BlockState,
    ) -> Result<bool, crate::platform::LevelReadError> {
        Ok(!self.falls.contains(&state))
    }

    fn level_block(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockKey> {
        self.level_block_state(level, pos).map(|s| s.block())
    }

    fn level_block_state(&self, _: LevelRef, pos: [i32; 3]) -> Option<BlockState> {
        self.blocks.get(&pos).copied().or(self.fill)
    }

    fn level_block_property(&self, level: LevelRef, pos: [i32; 3], key: &str) -> Option<&str> {
        let state = self.level_block_state(level, pos)?;
        let text = self.states.iter().find(|(_, s)| *s == state)?.0;
        states::split(text)
            .1
            .into_iter()
            .find_map(|(k, v)| (k == key).then_some(v))
    }

    fn level_with_capability_site(
        &self,
        at: BlockSide,
        visit: &mut dyn FnMut(&dyn LevelHost, BlockCapabilitySite),
    ) -> Result<(), LevelReadError> {
        // A block entity a test gave a kind answers with that kind's providers, a container of the
        // game's as the fake does.
        let games = |kind| {
            let id = self.block_entity_type_key_id(kind);
            id.is_some_and(|id| id.starts_with("minecraft:")) && self.containers.contains(&at.pos)
        };
        let Some(kind) = (self.entity_kinds.get(&at.pos).copied()).filter(|kind| !games(*kind))
        else {
            return self.fake.level_with_capability_site(at, visit);
        };
        let state = self
            .level_block_state(at.level, at.pos)
            .ok_or(LevelReadError::Unavailable)?;
        let resident = self
            .block_entity(at.level, at.pos)
            .map(|entity| (entity, Some(kind)));
        visit(
            &self.level_view(),
            BlockCapabilitySite::new(at, state, resident, false),
        );
        Ok(())
    }
}

impl LevelBlocksBackendMut for TestServer {
    fn level_set_placed_by(
        &mut self,
        _: LevelRef,
        _: [i32; 3],
        _: Option<&ItemStack>,
    ) -> Result<bool, crate::platform::LevelWriteError> {
        Ok(true)
    }

    fn level_dispense_default(
        &mut self,
        _: LevelRef,
        _: [i32; 3],
        _: crate::platform::Direction,
        mut stack: ItemStack,
    ) -> Result<Option<ItemStack>, LevelWriteError> {
        let left = stack.count() - 1;
        Ok((left > 0 && stack.set_count(left).is_ok()).then_some(stack))
    }

    /// The test level has no block shapes: a state fits unless a test says otherwise (`fitted`).
    fn level_update_from_neighbour_shapes(
        &mut self,
        _: LevelRef,
        _: [i32; 3],
        state: BlockState,
    ) -> Result<BlockState, LevelWriteError> {
        let becomes = self.fitted.iter().find(|(from, _)| *from == state);
        Ok(becomes.map_or(state, |&(_, to)| to))
    }

    /// Breaks what is at `pos` into air, as `Level.destroyBlock` does; nothing breaks where
    /// there is air or the write is refused.
    fn level_destroy_block(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        drop: bool,
        _: Option<&ItemStack>,
        by: Option<EntityRef>,
        _: bool,
    ) -> Result<Option<Vec<ItemStack>>, StackWriteError> {
        let (Some(old), Some(air)) = (self.level_block_state(level, pos), self.block_state_id(AIR))
        else {
            return Ok(None);
        };
        if old == air || self.refuse.contains(&pos) {
            return Ok(None);
        }
        self.destroyed.push((pos, drop));
        self.broken_by.push(by);
        if drop
            && let Some(name) = self.block_state_string(old)
            && let Some(block) = states::split(&name).0.strip_prefix("create:")
            && let Ok(Some(loot)) = self.level_roll_loot(
                level,
                &format!("create:blocks/{block}"),
                [0.0; 3],
                None,
                None,
            )
        {
            let at = pos.map(|v| f64::from(v) + 0.5);
            for stack in loot {
                let id = self
                    .fake
                    .item_key_id(stack.item())
                    .unwrap_or("?")
                    .to_owned();
                self.dropped_items.push((at, id));
            }
        }
        self.blocks.insert(pos, air);
        self.fake.level.set_block(pos, states::split(AIR).0);
        self.fake.level.remove_block_entity(pos);
        self.entity_data.remove(&pos);
        self.notify(
            pos,
            states::id_or_none(old),
            states::id_or_none(air),
            crate::glue::server::update_all(),
            Some(old),
            air,
        );
        let _ = self.ask_neighbours(level, pos, air);
        let loot = self.block_loot.get(&old).filter(|_| drop);
        Ok(Some(loot.cloned().into_iter().collect()))
    }

    /// `Block.getDrops`: the loot alone, with the pools the mod adds to the table, as no hook hears
    /// it.
    fn level_block_drops(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        tool: Option<&ItemStack>,
        entity: Option<EntityRef>,
    ) -> Result<Option<Vec<ItemStack>>, StackWriteError> {
        let Some(name) = self
            .level_block_state(level, pos)
            .and_then(|state| self.block_state_string(state))
        else {
            return Ok(None);
        };
        let (block, props) = states::split(&name);
        let table = block.replacen(':', ":blocks/", 1);
        let own = self.level_roll_loot(level, &table, pos.map(f64::from), tool, entity)?;
        let mut added = crate::platform::serde_json::json!({ "pools": [] });
        crate::glue::drops::add_pools(&table, &mut added);
        let items: Vec<ItemStack> = added["pools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|pool| {
                pool["condition"]["state"].as_object().is_none_or(|state| {
                    state.iter().all(|(k, v)| {
                        let has = props.iter().find(|(p, _)| *p == k.as_str());
                        has.is_some_and(|(_, has)| v.as_str() == Some(&has[..]))
                    })
                })
            })
            .filter_map(|pool| {
                let entry = &pool["entries"][0];
                let item = entry["name"].as_str().or(entry["value"].as_str())?;
                let item = Identifier::parse(&item.replace(":blocks/", ":")).unwrap();
                ItemStack::new(self.item_key(&item)?, 1)
            })
            .collect();
        if own.is_none() && items.is_empty() {
            return Ok(None);
        }
        Ok(Some(own.into_iter().flatten().chain(items).collect()))
    }

    /// `Block.dropResources`: the block stays, its resources drop as `destroy_block`'s would.
    /// The fake drops the block's own id where it stands, with no break effect.
    fn level_drop_resources(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        _: Option<&ItemStack>,
        _: Option<EntityRef>,
        _: bool,
    ) -> Result<Option<Vec<ItemStack>>, StackWriteError> {
        let Some(state) = self.level_block_state(level, pos) else {
            return Ok(None);
        };
        if self.block_state_id(AIR) == Some(state) || self.refuse.contains(&pos) {
            return Ok(None);
        }
        if let Some(name) = self.block_state_string(state) {
            let at = pos.map(|v| f64::from(v) + 0.5);
            self.dropped_items.push((at, name));
        }
        Ok(Some(Vec::new()))
    }

    /// A tank's group joins its blocks' textures, which the fake does not draw.
    fn level_set_connection_group(
        &mut self,
        _: LevelRef,
        pos: [i32; 3],
        group: Option<u64>,
    ) -> Result<bool, crate::platform::LevelWriteError> {
        let old = match group {
            Some(g) => self.groups.insert(pos, g),
            None => self.groups.remove(&pos),
        };
        Ok(old != group)
    }

    fn level_set_block(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
        flags: BlockUpdateFlags,
    ) -> Result<bool, LevelWriteError> {
        if self.unavailable.contains(&pos) || !self.level_in_place(level) {
            return Err(LevelWriteError::Unavailable);
        }
        self.writes.push((pos, state, flags));
        self.glue_at_write
            .push(with_world(|w| w.dims[0].glue.clone()));
        if self.refuse.contains(&pos) || self.level_block_state(level, pos) == Some(state) {
            return Ok(false);
        }
        let mut landed = vec![(pos, state)];
        landed.extend(
            self.replaces
                .iter()
                .filter(|(at, ..)| *at == pos)
                .map(|&(_, victim, state)| (victim, state)),
        );
        for (pos, state) in landed {
            let old = self
                .level_block_state(level, pos)
                .or_else(|| self.block_state_id(AIR));
            self.blocks.insert(pos, state);
            let kept = self.keep_entities_of_same_block
                && old.is_some_and(|o| o.block() == state.block())
                && self.entity_data.contains_key(&pos);
            if !kept {
                if let Some(name) = self.block_state_string(state) {
                    self.fake.level.set_block(pos, states::split(&name).0);
                }
                self.fake.level.remove_block_entity(pos);
                self.entity_data.remove(&pos);
                if let Some(&kind) = self.entity_blocks.get(&state.block()) {
                    self.set_entity_kind(pos, kind);
                    self.entity_data.insert(pos, Compound::new());
                    if let Some(caps) = self.tank_capacities.get(&state.block()).cloned() {
                        self.give_tanks(pos, &caps);
                    }
                }
                if self.barrels_bring_entities && state == self.state(BARREL) {
                    self.fake.level.block_entity(pos).with_items(1);
                    self.entity_data.insert(pos, Compound::new());
                }
                if let Some(id) = states::id(state)
                    && with_world(|w| w.table.belt_segment(id).is_some()) == Some(true)
                {
                    self.fake
                        .level
                        .block_entity(pos)
                        .of_type(crate::glue::kinetics::TYPE);
                    self.entity_data.insert(pos, Compound::new());
                }
            }
            // `Create::block_changed`: another mod's part goes before Create's subsystems hear
            // the change and comes after them.
            let addon = self.held_notices.is_none().then_some(old).flatten();
            if let Some(was) = addon {
                let view = LevelView(self);
                crate::glue::addon_parts::removed(&view, self.dim, pos, was, state, flags);
                crate::glue::contraptions::ropes::changed(&view, self.dim, pos, was, state, flags);
            }
            self.notify(
                pos,
                old.map_or(0, states::id_or_none),
                states::id_or_none(state),
                flags,
                old,
                state,
            );
            if let Some(was) = addon {
                let view = LevelView(self);
                crate::glue::addon_parts::placed(&view, self.dim, pos, was, state, flags);
                crate::glue::own_speed::placed(&view, self.dim, pos, state);
            }
            if !flags.contains(BlockUpdateFlags::KNOWN_SHAPE) {
                self.ask_neighbours(level, pos, state)?;
            }
        }
        Ok(true)
    }
}

/// The fake level's shapes: a full cube, none for air or a `hollow` state's collision.
impl LevelCollisionBackend for TestServer {
    fn level_clip(
        &self,
        _: LevelRef,
        _: [f64; 3],
        _: [f64; 3],
        _: crate::platform::ClipBlock,
        _: crate::platform::ClipFluid,
        _: crate::platform::CollisionContext,
    ) -> Result<crate::platform::ClipOutcome, crate::platform::ClipError> {
        self.clip.ok_or_else(crate::platform::NoBackend::no_backend)
    }

    fn level_is_unobstructed(
        &self,
        _: LevelRef,
        pos: [i32; 3],
        state: BlockState,
    ) -> Result<bool, LevelReadError> {
        match self.me {
            Some(_) => Err(LevelReadError::Unavailable),
            None => {
                Ok(!self.in_the_way.contains(&pos) && !self.in_the_way_of.contains(&(pos, state)))
            }
        }
    }

    /// The fake level answers no sight line: nothing is known to block it.
    fn level_line_of_sight(&self, _: LevelRef, _: [f64; 3], _: [f64; 3]) -> Option<bool> {
        None
    }

    /// Every face of a full cube is sturdy.
    fn level_block_face_sturdy(
        &self,
        level: LevelRef,
        pos: [i32; 3],
        _: crate::platform::BlockFace,
        _: crate::platform::SupportType,
    ) -> Option<bool> {
        let state = self.level_block_state(level, pos)?;
        Some(Some(state) != self.block_state_id(AIR) && !self.hollow.contains(&state))
    }

    /// The blocks placed are full cubes, but for air and the hollow ones.
    fn level_visit_block_collisions(
        &self,
        _: LevelRef,
        within: [f64; 6],
        visit: &mut dyn FnMut(&crate::platform::VoxelShape) -> ControlFlow<()>,
    ) -> Option<ControlFlow<()>> {
        let air = self.block_state_id(AIR);
        for (pos, state) in &self.blocks {
            let [x, y, z] = pos.map(f64::from);
            let cube = [x, y, z, x + 1.0, y + 1.0, z + 1.0];
            if Some(*state) != air
                && !self.hollow.contains(state)
                && (0..3).all(|i| cube[i] < within[i + 3] && cube[i + 3] > within[i])
                && visit(&crate::platform::VoxelShape::try_from_boxes(&[cube]).ok()?).is_break()
            {
                return Some(ControlFlow::Break(()));
            }
        }
        Some(ControlFlow::Continue(()))
    }

    fn level_visit_block_shape(
        &self,
        _: LevelRef,
        state: BlockState,
        _: [i32; 3],
        kind: BlockShapeKind,
        visit: &mut dyn FnMut([f64; 6]) -> ControlFlow<()>,
    ) -> Option<ControlFlow<()>> {
        let air = Some(state) == self.block_state_id(AIR);
        let hollow = kind == BlockShapeKind::Collision && self.hollow.contains(&state);
        if air || hollow {
            return Some(ControlFlow::Continue(()));
        }
        let outline = self.outlines.get(&state).copied();
        Some(visit(outline.unwrap_or([0.0, 0.0, 0.0, 1.0, 1.0, 1.0])))
    }
}

impl LevelEntitiesBackend for TestServer {
    fn level_visit_online_players(
        &self,
        _: LevelRef,
        visit: &mut dyn FnMut(PlayerRef) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, LevelReadError> {
        Ok(self
            .online
            .iter()
            .filter_map(|uuid| PlayersHost::player(self, *uuid))
            .try_for_each(visit))
    }

    fn level_entity_by_uuid(&self, level: LevelRef, uuid: EntityUuid) -> Option<EntityRef> {
        let in_it = self.carts_in.is_none_or(|key| key == level.dimension());
        if let Some((_, entity)) = self.in_nether.filter(|(id, _)| *id == uuid.0)
            && level.dimension() == DimensionKey::NETHER
        {
            return Some(entity);
        }
        self.carts
            .iter()
            .filter(|_| in_it)
            .find(|cart| cart.uuid == uuid.0)
            .map(|cart| cart.entity)
            .or_else(|| {
                self.mobs
                    .iter()
                    .find(|m| m.uuid == uuid.0 && !m.gone)
                    .map(|m| m.entity)
            })
            .or_else(|| {
                let mut items = self.item_entities.iter().flatten();
                items.find(|e| u128::from(e.id()) == uuid.0).copied()
            })
            .or_else(|| PlayersHost::player(self, uuid.0).map(|p| p.entity()))
    }

    fn level_visit_entities_in(
        &self,
        _: LevelRef,
        min: [f64; 3],
        max: [f64; 3],
        visit: &mut dyn FnMut(EntityRef) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, LevelReadError> {
        for cart in &self.carts {
            if (0..3).all(|i| (min[i]..max[i]).contains(&cart.pos[i]))
                && visit(cart.entity).is_break()
            {
                return Ok(ControlFlow::Break(()));
            }
        }
        for (e, at, _) in &self.loose_items {
            if (0..3).all(|i| (min[i]..max[i]).contains(&at[i])) && visit(*e).is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        for &e in &self.in_reach {
            let at = EntityPositionBackend::entity_position(self, e).unwrap();
            let filed = self.left.iter().find(|(l, _)| *l == e).map_or(at, |l| l.1);
            let section = |v: f64| (v / 16.0).floor();
            let searched = |i: usize| section(min[i])..=section(max[i]);
            if (0..3).any(|i| !searched(i).contains(&section(filed[i]))) {
                continue;
            }
            if (0..3).all(|i| (min[i]..max[i]).contains(&at[i])) && visit(e).is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(ControlFlow::Continue(()))
    }
}

impl EntityDamageBackend for TestServer {
    fn entity_damage_cooldown_time(&self, _: EntityRef) -> Option<i32> {
        None
    }
}

impl EntityDamageBackendMut for TestServer {
    fn entity_hurt(
        &mut self,
        entity: EntityRef,
        damage_type: &str,
        amount: f32,
        direct: Option<EntityRef>,
        attacker: Option<EntityRef>,
    ) -> Option<bool> {
        self.hurt_by = [direct, attacker];
        self.hurts.push((entity, damage_type.to_owned(), amount));
        Some(true)
    }
}

impl LevelEntitiesBackendMut for TestServer {
    /// `Block.popResource`: recorded at the middle of `pos` as a spawned item is.
    fn level_pop_resource(
        &mut self,
        level: LevelRef,
        pos: [i32; 3],
        stack: ItemStack,
    ) -> Result<Option<EntityRef>, StackWriteError> {
        let [x, y, z] = pos.map(|v| f64::from(v) + 0.5);
        self.level_spawn_item(level, x, y, z, stack, 10)
    }

    fn level_spawn_item(
        &mut self,
        level: LevelRef,
        x: f64,
        y: f64,
        z: f64,
        stack: ItemStack,
        pickup_delay: i32,
    ) -> Result<Option<EntityRef>, StackWriteError> {
        self.level_spawn_item_with_motion(level, x, y, z, stack, [0.0; 3], pickup_delay)
    }

    fn level_spawn_item_with_motion(
        &mut self,
        _: LevelRef,
        x: f64,
        y: f64,
        z: f64,
        stack: ItemStack,
        motion: [f64; 3],
        pickup_delay: i32,
    ) -> Result<Option<EntityRef>, StackWriteError> {
        self.in_stack_size(&stack)?;
        self.pickup_delays.push(pickup_delay);
        self.dropped.push(([x, y, z], stack.count()));
        self.dropped_motions.push(motion);
        self.dropped_stacks.push(stack.clone());
        let id = self
            .fake
            .item_key_id(stack.item())
            .unwrap_or("?")
            .to_owned();
        self.dropped_items.push(([x, y, z], id));
        let Some(spawned) = self.item_entities.as_mut() else {
            return Ok(None);
        };
        let id = ITEM_ENTITIES_FROM + 1 + spawned.len() as u32;
        self.fake.level.entity(id, ITEM);
        let entity = self.fake.entity(id);
        spawned.extend(entity);
        Ok(entity)
    }
}

impl crate::platform::prelude::LevelLightBackend for TestServer {
    fn level_brightness(
        &self,
        _: LevelRef,
        layer: crate::platform::LightLayer,
        pos: [i32; 3],
    ) -> Option<i32> {
        let lit = self.lamps.get(&pos).copied();
        lit.filter(|_| layer == crate::platform::LightLayer::Block)
    }
}

impl LevelLightBackendMut for TestServer {
    fn level_check_light(&mut self, _: LevelRef, _: [i32; 3]) -> bool {
        true
    }
}

impl LevelSpawningBackendMut for TestServer {
    /// A summoned mob joins the seat tests' mobs; one whose UUID is in the level already is
    /// refused, as the game refuses it.
    fn level_summon(
        &mut self,
        _: LevelRef,
        kind: &str,
        pos: [f64; 3],
        nbt: Compound,
    ) -> Result<Option<EntityRef>, LevelWriteError> {
        if self.refuses_summons {
            return Ok(None);
        }
        self.summons.push((kind.to_owned(), pos, nbt.clone()));
        let uuid = match nbt.get(&"UUID".into()) {
            Some(crate::platform::Tag::IntArray(v)) if v.len() == 4 => v
                .iter()
                .fold(0u128, |u, &i| (u << 32) | u128::from(i as u32)),
            _ => 0xF000 + self.summons.len() as u128,
        };
        if self.mobs.iter().any(|m| m.uuid == uuid && !m.gone) {
            return Ok(None);
        }
        let entity = self.mob(kind, uuid, nbt);
        self.mobs.last_mut().unwrap().at = Some(pos);
        if kind == MINECART {
            self.carts.push(FakeCart { entity, uuid, pos });
        }
        Ok(Some(entity))
    }

    fn level_spawn_entity(
        &mut self,
        level: LevelRef,
        kind: &str,
        _: [f64; 3],
        spawn: &EntitySpawn,
    ) -> Option<EntityRef> {
        assert_eq!(spawn.body, SpawnBody::General);
        // The one entity it has room for is a cart's rider, unless a test wants what a structure is
        // stood on by.
        if kind == "create:stationary_contraption" && !self.structure_stands {
            return None;
        }
        // Nor for the footing of each of several players.
        if self.dedicated {
            return None;
        }
        self.spawned.push(kind.to_owned());
        let rider = EntityRef::new(level.epoch(), 10);
        let last = self.rider.replace(rider);
        assert!(last.is_none_or(|last| self.removed.iter().any(|(e, _)| *e == last)));
        Some(rider)
    }
}

impl MinecartsServerHost for TestServer {
    fn minecart(&self, entity: EntityRef) -> Option<MinecartRef> {
        self.carts
            .iter()
            .any(|cart| cart.entity == entity)
            .then(|| MinecartRef::new(entity))
    }
}

/// The fake level's carts are all plain minecarts: they have no furnace push or fuel to read
/// (`None`, as the API answers for another kind of cart).
impl MinecartsBackend for TestServer {
    fn minecart_push(&self, _: MinecartRef) -> Option<[f64; 3]> {
        None
    }

    fn minecart_fuel(&self, _: MinecartRef) -> Option<i32> {
        None
    }
}

impl MinecartsBackendMut for TestServer {
    fn minecart_set_fuel(&mut self, cart: MinecartRef, fuel: i32) -> bool {
        let burns = self.furnace_fuel.is_some();
        if burns {
            self.fuelled.push((cart.entity(), fuel));
            self.furnace_fuel = Some(fuel);
        }
        burns
    }

    fn minecart_set_push(&mut self, _: MinecartRef, _: [f64; 3]) -> bool {
        false
    }

    fn minecart_set_flipped(&mut self, _: MinecartRef, _: bool) -> bool {
        false
    }
    fn minecart_set_damage(&mut self, _: MinecartRef, _: f32) -> bool {
        false
    }
    fn minecart_set_hurt_time(&mut self, _: MinecartRef, _: i32) -> bool {
        false
    }
    fn minecart_set_custom_display_block(&mut self, _: MinecartRef, _: Option<BlockState>) -> bool {
        false
    }
    fn minecart_set_display_offset(&mut self, _: MinecartRef, _: i32) -> bool {
        false
    }
    fn minecart_prime_fuse(&mut self, _: MinecartRef) -> bool {
        false
    }
    fn minecart_set_hopper_enabled(&mut self, _: MinecartRef, _: bool) -> bool {
        false
    }
    fn minecart_set_command(&mut self, _: MinecartRef, _: &str) -> bool {
        false
    }
}

/// The fake level stays at the game time a test gave it, 0 unless set: the contraption blocks'
/// carried state is stamped at tick 0.
impl LevelTimeBackend for TestServer {
    fn level_game_time(&self, _: LevelRef) -> Option<i64> {
        Some(self.game_time)
    }

    fn level_day_time(&self, _: LevelRef) -> Option<i64> {
        Some(self.day_time)
    }
}

/// The fake level's carts stand still.
impl EntityPhysicsBackend for TestServer {
    fn entity_delta_movement(&self, _: EntityRef) -> Option<[f64; 3]> {
        Some(self.velocity)
    }

    fn entity_bounding_box(&self, entity: EntityRef) -> Option<[[f64; 3]; 2]> {
        if let Some(([x, y, z], _)) = self.loose(entity) {
            return Some([[x - 0.125, y, z - 0.125], [x + 0.125, y + 0.25, z + 0.125]]);
        }
        if let Some(cart) = self.carts.iter().find(|c| c.entity == entity) {
            let [x, y, z] = cart.pos;
            return Some([[x - 0.49, y, z - 0.49], [x + 0.49, y + 0.7, z + 0.49]]);
        }
        let [x, y, z] = self.standing_at(entity)?;
        Some([[x - 0.3, y, z - 0.3], [x + 0.3, y + 1.8, z + 0.3]])
    }

    fn entity_no_physics(&self, _: EntityRef) -> Option<bool> {
        Some(false)
    }

    fn entity_is_hanging(&self, _: EntityRef) -> Result<Option<bool>, LevelReadError> {
        Ok(Some(false))
    }

    fn entity_piston_push_reaction(
        &self,
        _: EntityRef,
    ) -> Result<Option<crate::platform::PushReaction>, LevelReadError> {
        Ok(Some(crate::platform::PushReaction::PushPull))
    }
}

impl EntityIdentityBackend for TestServer {
    fn entity_custom_name(
        &self,
        _: EntityRef,
    ) -> Result<Option<crate::platform::Text>, crate::platform::TextFormError> {
        Ok(None)
    }

    /// No monster is in the fake level.
    fn entity_classification(&self, _: EntityRef) -> Option<crate::platform::MobCategory> {
        None
    }

    fn entity_kind(&self, entity: EntityRef) -> Option<EntityTypeKey> {
        EntityIdentityBackend::entity_kind(&self.fake, entity)
    }

    fn entity_level(&self, entity: EntityRef) -> Option<LevelRef> {
        EntityIdentityBackend::entity_level(&self.fake, entity)
    }
}

impl EntityIdentityBackendMut for TestServer {
    fn entity_set_custom_name(
        &mut self,
        entity: EntityRef,
        name: Option<crate::platform::Text>,
    ) -> Result<bool, crate::platform::TextFormError> {
        self.named.push((entity, name));
        Ok(true)
    }

    fn entity_uuid(&mut self, entity: EntityRef) -> Option<u128> {
        self.carts
            .iter()
            .find(|cart| cart.entity == entity)
            .map(|cart| cart.uuid)
            .or_else(|| self.live_mob(entity).map(|m| m.uuid))
            .or_else(|| self.standing(entity).map(|(uuid, _)| uuid))
            .or_else(|| {
                let items = self.item_entities.as_ref()?;
                items.contains(&entity).then(|| u128::from(entity.id()))
            })
    }
}

/// A seat test's mob saves its data with its UUID, as `saveWithoutId` does.
impl EntityDataBackendMut for TestServer {
    fn entity_nbt(&mut self, entity: EntityRef) -> Option<Compound> {
        if self.parked || self.unreadable {
            return None;
        }
        let cart = self.carts.iter().find(|c| c.entity == entity);
        let (mut nbt, u) = match (self.live_mob(entity), cart) {
            (Some(m), _) => (m.nbt.clone(), m.uuid),
            (None, cart) => (Compound::new(), cart?.uuid),
        };
        if let Some(cart) = cart {
            let pos = cart.pos.map(|v| crate::platform::Tag::Double(v.to_bits()));
            nbt.insert("Pos".into(), crate::platform::Tag::List(pos.to_vec()));
        }
        nbt.insert(
            "UUID".into(),
            crate::platform::Tag::IntArray(vec![
                (u >> 96) as i32,
                (u >> 64) as i32,
                (u >> 32) as i32,
                u as i32,
            ]),
        );
        Some(nbt)
    }

    fn entity_merge_nbt(&mut self, entity: EntityRef, nbt: Compound) -> bool {
        let mob = self.mobs.iter_mut().find(|m| m.entity == entity && !m.gone);
        mob.map(|m| m.nbt.extend(nbt)).is_some()
    }
}

impl EntityPositionBackend for TestServer {
    fn entity_block_position(&self, entity: EntityRef) -> Option<[i32; 3]> {
        self.entity_position(entity)
            .map(|p| p.map(|v| v.floor() as i32))
    }

    fn entity_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
        self.carts
            .iter()
            .find(|cart| cart.entity == entity)
            .map(|cart| cart.pos)
            .or_else(|| self.standing_at(entity))
            .or_else(|| self.loose(entity).map(|(at, _)| at))
            .or_else(|| self.live_mob(entity)?.at)
    }

    fn entity_on_ground(&self, entity: EntityRef) -> Option<bool> {
        self.standing_at(entity)
            .map(|_| !self.airborne.contains(&entity))
    }

    fn entity_rotation(&self, entity: EntityRef) -> Option<[f32; 2]> {
        self.rotations
            .iter()
            .find(|(e, _)| *e == entity)
            .map(|(_, r)| *r)
    }
}

impl TestServer {
    /// The placed player who is `entity`, and where they stand.
    fn standing(&self, entity: EntityRef) -> Option<(u128, [f64; 3])> {
        self.standing
            .iter()
            .find(|(uuid, _)| {
                self.fake
                    .player(*uuid)
                    .is_some_and(|p| p.entity() == entity)
            })
            .copied()
    }

    fn loose(&self, entity: EntityRef) -> Option<([f64; 3], &ItemStack)> {
        self.loose_items
            .iter()
            .find(|(e, _, _)| *e == entity)
            .map(|(_, at, stack)| (*at, stack))
    }

    fn standing_at(&self, entity: EntityRef) -> Option<[f64; 3]> {
        self.standing(entity).map(|(_, at)| at)
    }

    fn stand_at(&mut self, entity: EntityRef, pos: [f64; 3]) {
        if let Some((uuid, _)) = self.standing(entity)
            && let Some(s) = self.standing.iter_mut().find(|s| s.0 == uuid)
        {
            s.1 = pos;
        }
    }

    /// The inventory slot of a placed player's `hand`.
    fn hand_slot(&self, uuid: u128, hand: Hand) -> Option<i32> {
        let player = self.fake.players.get(uuid)?;
        Some(match hand {
            Hand::Main => player.selected_slot as i32,
            Hand::Off => -106,
        })
    }
}

/// A placed player's hands are their fake inventory's slots; their attributes are the
/// defaults.
impl LivingBackend for TestServer {
    fn living_equipment(
        &self,
        living: crate::platform::LivingRef,
        slot: crate::platform::EquipmentSlot,
        read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
    ) -> Option<()> {
        let (uuid, _) = self.standing(living.entity())?;
        if slot == crate::platform::EquipmentSlot::Chest
            && let Some(stack) = self.chests.get(&uuid)
        {
            read(ItemStackView::from_stack(stack));
        } else if let Some((_, _, stack)) =
            (self.worn.iter()).find(|(u, s, _)| (*u, *s) == (uuid, slot))
        {
            read(ItemStackView::from_stack(stack));
        }
        Some(())
    }

    fn living_last_attacker(&self, living: crate::platform::LivingRef) -> Option<EntityRef> {
        self.hunts.get(&living.entity())?.attacker
    }

    /// The game's client answers none, for its own player either.
    fn living_player(&self, living: crate::platform::LivingRef) -> Option<PlayerRef> {
        if self.me.is_some() {
            return None;
        }
        let (uuid, _) = self.standing(living.entity())?;
        self.fake.player(uuid)
    }

    fn living_alive(&self, _: crate::platform::LivingRef) -> Option<bool> {
        Some(true)
    }

    fn living_attribute_value(&self, _: crate::platform::LivingRef, id: &str) -> Option<f64> {
        match id {
            "minecraft:step_height" => Some(0.6),
            "minecraft:block_interaction_range" => Some(4.5),
            _ => None,
        }
    }

    fn living_hand_item(
        &self,
        living: crate::platform::LivingRef,
        hand: Hand,
        read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
    ) -> Option<()> {
        let (uuid, _) = self.standing(living.entity())?;
        let slot = self.hand_slot(uuid, hand)?;
        if let Some(stack) = self.fake.players.get(uuid)?.slots.get(&slot) {
            read(ItemStackView::from_stack(stack));
        }
        Some(())
    }
}

impl LivingClientBackend for TestServer {}

impl LivingBackendMut for TestServer {
    fn living_set_equipment(
        &mut self,
        living: crate::platform::LivingRef,
        slot: crate::platform::EquipmentSlot,
        stack: Option<ItemStack>,
    ) -> Result<bool, StackWriteError> {
        let Some((uuid, _)) = self.standing(living.entity()) else {
            return Ok(false);
        };
        assert_eq!(slot, crate::platform::EquipmentSlot::Chest);
        match stack {
            Some(stack) => self.chests.insert(uuid, stack),
            None => self.chests.remove(&uuid),
        };
        Ok(true)
    }

    /// Spares the stack in Creative too, as the game does.
    fn living_hurt_and_break(
        &mut self,
        living: crate::platform::LivingRef,
        slot: crate::platform::EquipmentSlot,
        amount: i32,
    ) -> Option<ItemStack> {
        let (uuid, _) = self.standing(living.entity())?;
        let hand = match slot {
            crate::platform::EquipmentSlot::MainHand => Hand::Main,
            crate::platform::EquipmentSlot::OffHand => Hand::Off,
            _ => panic!("{slot:?}"),
        };
        let at = self.hand_slot(uuid, hand)?;
        let held = self.fake.players.get(uuid)?.slots.get(&at)?.clone();
        let creative = self
            .player(uuid)
            .is_some_and(|p| crate::glue::items::creative(self, p));
        if creative {
            return Some(held);
        }
        let level = self.fake.level.level();
        let left = self
            .item_stack_hurt_and_break(&held, level, amount, None)
            .ok()?;
        self.living_set_hand_item(living, hand, left.clone()).ok()?;
        left
    }

    fn living_swing(
        &mut self,
        _: crate::platform::LivingRef,
        hand: Hand,
        send_to_self: bool,
    ) -> bool {
        self.swings.push((hand, send_to_self));
        true
    }

    fn living_set_hand_item(
        &mut self,
        living: crate::platform::LivingRef,
        hand: Hand,
        stack: Option<ItemStack>,
    ) -> Result<bool, StackWriteError> {
        let Some((uuid, _)) = self.standing(living.entity()) else {
            return Ok(false);
        };
        let Some(slot) = self.hand_slot(uuid, hand) else {
            return Ok(false);
        };
        let slots = &mut self.fake.players.get_mut(uuid).unwrap().slots;
        match stack.filter(|s| s.count() > 0) {
            Some(stack) => slots.insert(slot, stack),
            None => slots.remove(&slot),
        };
        Ok(true)
    }
}

impl PlayerCooldownsBackend for TestServer {
    fn player_has_item_cooldown(&self, player: PlayerRef, _: &str) -> Option<bool> {
        Some(self.item_waits.iter().any(|(p, _)| *p == player.uuid()))
    }
}

impl PlayerCooldownsBackendMut for TestServer {
    fn player_set_item_cooldown(&mut self, player: PlayerRef, _: &str, ticks: i32) -> bool {
        self.item_waits.push((player.uuid(), ticks));
        true
    }
}

/// A player's eyes are 1.62 above their feet (`Player.STANDING_DIMENSIONS`).
impl EntitySightBackend for TestServer {
    fn entity_view_vector(&self, _: EntityRef) -> Option<[f64; 3]> {
        Some([0.0, 0.0, 1.0])
    }

    fn entity_eye_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
        self.standing_at(entity).map(|[x, y, z]| [x, y + 1.62, z])
    }

    fn entity_pick(&self, _: EntityRef, _: f64, _: bool) -> Option<crate::platform::ClipHit> {
        self.picked
    }
}

impl PlayerModesBackend for TestServer {
    fn player_is_spectator(&self, player: PlayerRef) -> Option<bool> {
        Some(self.spectators.contains(&player.entity()))
    }

    fn player_is_creative(&self, player: PlayerRef) -> Option<bool> {
        PlayerModesBackend::player_is_creative(&self.fake, player)
    }

    fn player_game_mode(&self, player: PlayerRef) -> Option<crate::platform::GameMode> {
        PlayerModesBackend::player_game_mode(&self.fake, player)
    }

    fn player_may_build(&self, player: PlayerRef) -> Option<bool> {
        let mode = PlayerModesBackend::player_game_mode(&self.fake, player);
        Some(mode != Some(crate::platform::GameMode::Adventure))
    }

    fn player_can_use_game_master_blocks(&self, _: PlayerRef) -> Option<bool> {
        Some(false)
    }

    fn player_is_secondary_use_active(&self, _: PlayerRef) -> Option<bool> {
        Some(self.sneaking)
    }

    fn player_abilities(&self, _: PlayerRef) -> Option<crate::platform::PlayerAbilities> {
        self.abilities
    }
}

/// The block that what goes at `pos` on `face` is put against.
fn placed_on(pos: [i32; 3], face: crate::platform::BlockFace) -> Option<[i32; 3]> {
    let back = match face {
        crate::platform::BlockFace::Down => [0, 1, 0],
        crate::platform::BlockFace::Up => [0, -1, 0],
        crate::platform::BlockFace::North => [0, 0, 1],
        crate::platform::BlockFace::South => [0, 0, -1],
        crate::platform::BlockFace::West => [1, 0, 0],
        crate::platform::BlockFace::East => [-1, 0, 0],
        _ => return None,
    };
    Some([0, 1, 2].map(|i| pos[i] + back[i]))
}

impl crate::platform::prelude::PlayerInteractionBackend for TestServer {
    /// An adventure player's item goes on the blocks `places_on` has.
    fn player_may_use_item_at(
        &self,
        player: PlayerRef,
        pos: [i32; 3],
        face: crate::platform::BlockFace,
        _: &ItemStack,
    ) -> Option<bool> {
        let on = placed_on(pos, face)?;
        Some(PlayerModesBackend::player_may_build(self, player)? || self.places_on.contains(&on))
    }
}

impl crate::platform::prelude::PlayerInteractionBackendMut for TestServer {
    /// The `break_block` listeners say, then the world's own refusal.
    fn player_break_canceled(&mut self, _: PlayerRef, pos: [i32; 3]) -> Option<bool> {
        let state = self.blocks.get(&pos).copied()?;
        let (mut exp, mut cancelled) = (None, false);
        crate::platform::dispatch_break_block(self, pos, state, &mut exp, &mut cancelled);
        Some(cancelled || self.refuse.contains(&pos))
    }

    fn player_place_canceled(
        &mut self,
        _: PlayerRef,
        pos: [i32; 3],
        _: crate::platform::BlockFace,
        state: BlockState,
    ) -> Option<bool> {
        self.asked_to_place.push((pos, state));
        assert!(!self.placing_panics, "a handler's own");
        Some(self.protected.contains(&pos))
    }

    /// The `entity_place` listeners say, then `protected`.
    fn player_place_block(
        &mut self,
        player: PlayerRef,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
        face: crate::platform::BlockFace,
        _: bool,
    ) -> Result<(), crate::platform::PlayerWorldRefusal> {
        use crate::platform::PlayerWorldRefusal::{Canceled, OutOfWorld, Unchanged};
        let against = placed_on(pos, face)
            .and_then(|on| self.level_block_state(level, on))
            .unwrap_or(state);
        let mut cancelled = self.protected.contains(&pos);
        crate::platform::dispatch_entity_place(
            self,
            Some(player.entity()),
            crate::platform::BlockPos::new(pos[0], pos[1], pos[2]),
            state,
            against,
            crate::platform::Placement::Single,
            &mut cancelled,
        );
        if cancelled {
            return Err(Canceled);
        }
        match self.level_set_block(level, pos, state, crate::glue::server::update_all()) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Unchanged),
            Err(_) => Err(OutOfWorld { pos }),
        }
    }
}

impl PlayerInventoryBackend for TestServer {
    fn player_selected_slot(&self, player: PlayerRef) -> Option<usize> {
        self.fake.player_selected_slot(player)
    }

    fn player_inventory_slots(
        &self,
        player: PlayerRef,
        read: &mut dyn for<'a> FnMut(crate::platform::InventoryView<'a>),
    ) -> Option<()> {
        self.fake.player_inventory_slots(player, read)
    }
}

/// The main slots only, where a given stack joins one like it or takes an empty one.
impl PlayerInventoryBackendMut for TestServer {
    fn player_drop_stack(
        &mut self,
        _: PlayerRef,
        stack: ItemStack,
        _: bool,
    ) -> Result<Option<ItemStack>, crate::platform::StackWriteError> {
        if self.tosses_cancelled {
            return Ok(Some(stack));
        }
        self.dropped.push(([0.0; 3], stack.count()));
        Ok(None)
    }

    fn player_set_inventory_slot(
        &mut self,
        player: PlayerRef,
        slot: u32,
        stack: Option<ItemStack>,
    ) -> Result<(), crate::platform::PlayerDataRefusal> {
        if slot > 42 {
            return Err(crate::platform::PlayerDataRefusal::SlotOutOfRange { slot, last: 42 });
        }
        // The fake keeps `ItemPlace`'s numbers.
        let slot = match slot {
            36..=39 => slot as i32 + 64,
            40 => -106,
            _ => slot as i32,
        };
        let slots = &mut self.fake.players.get_mut(player.uuid()).unwrap().slots;
        match stack {
            Some(stack) => slots.insert(slot, stack),
            None => slots.remove(&slot),
        };
        Ok(())
    }

    fn player_give_stack(
        &mut self,
        player: PlayerRef,
        stack: ItemStack,
    ) -> Result<Option<ItemStack>, crate::platform::PlayerDataRefusal> {
        self.in_stack_size(&stack)?;
        let player = self.fake.players.get_mut(player.uuid()).unwrap();
        let selected = player.selected_slot as i32;
        let slots = &mut player.slots;
        let like = slots
            .iter()
            .find(|(_, s)| s.is_stackable_with(&stack) && s.count() + stack.count() <= 64)
            .map(|(slot, s)| (*slot, s.count()));
        if let Some((slot, count)) = like {
            let _ = slots
                .get_mut(&slot)
                .unwrap()
                .set_count(count + stack.count());
            return Ok(None);
        }
        let free = [selected]
            .into_iter()
            .chain(0..36)
            .find(|slot| !slots.contains_key(slot));
        match free {
            Some(slot) => {
                slots.insert(slot, stack);
                Ok(None)
            }
            None => Ok(Some(stack)),
        }
    }
}

impl EntityPositionBackendMut for TestServer {
    fn entity_teleport_to(
        &mut self,
        entity: EntityRef,
        pos: [f64; 3],
        _: Option<[f32; 2]>,
    ) -> bool {
        self.teleports.push(entity);
        if let Some(mob) = self.mobs.iter_mut().find(|m| m.entity == entity) {
            mob.at = mob.at.map(|_| pos);
        }
        if let Some(cart) = self.carts.iter_mut().find(|cart| cart.entity == entity) {
            cart.pos = pos;
        }
        let section = |at: [f64; 3]| at.map(|v| (v / 16.0).floor());
        if self
            .standing_at(entity)
            .is_some_and(|at| section(at) != section(pos))
        {
            self.left.retain(|(e, _)| *e != entity);
        }
        self.stand_at(entity, pos);
        true
    }

    fn entity_set_pos(&mut self, entity: EntityRef, pos: [f64; 3]) -> Result<(), MoveWriteError> {
        if let Some(at) = self.standing_at(entity)
            && self.left.iter().all(|(e, _)| *e != entity)
        {
            self.left.push((entity, at));
        }
        self.stand_at(entity, pos);
        Ok(())
    }

    fn entity_set_on_ground(&mut self, e: EntityRef, on: bool) -> Result<(), MoveWriteError> {
        self.grounded = on;
        self.airborne.retain(|a| *a != e);
        if !on {
            self.airborne.push(e);
        }
        Ok(())
    }

    fn entity_teleport_to_level(
        &mut self,
        entity: EntityRef,
        dimension: &str,
        pos: [f64; 3],
        rotation: Option<[f32; 2]>,
    ) -> bool {
        self.level_teleports
            .push((entity, dimension.to_owned(), pos, rotation));
        true
    }
}

impl EntityPhysicsBackendMut for TestServer {
    fn entity_set_collider(
        &mut self,
        _: EntityRef,
        _: Option<crate::platform::Collider>,
    ) -> Result<(), crate::platform::ColliderError> {
        Ok(())
    }

    fn entity_set_collider_pose(
        &mut self,
        _: EntityRef,
        _: crate::platform::ColliderPose,
    ) -> Result<(), crate::platform::ColliderError> {
        Ok(())
    }

    fn entity_set_delta_movement(
        &mut self,
        entity: EntityRef,
        velocity: [f64; 3],
    ) -> Result<(), MoveWriteError> {
        if self.in_reach.contains(&entity) {
            self.velocity = velocity;
        }
        self.motions.push((entity, velocity));
        Ok(())
    }

    fn entity_sync_velocity(&mut self, _: EntityRef) -> Result<(), MoveWriteError> {
        Ok(())
    }

    fn entity_reset_fall_distance(&mut self, entity: EntityRef) -> Result<(), MoveWriteError> {
        self.landed.push(entity);
        Ok(())
    }
}

impl EntityRidingBackend for TestServer {
    fn entity_is_vehicle(&self, entity: EntityRef) -> Option<bool> {
        Some(self.mounted.is_some_and(|(_, cart)| cart == entity))
    }

    fn entity_is_passenger(&self, entity: EntityRef) -> Option<bool> {
        Some(self.entity_vehicle(entity).is_some())
    }

    fn entity_vehicle(&self, entity: EntityRef) -> Option<EntityRef> {
        self.mounted
            .and_then(|(rider, cart)| (rider == entity).then_some(cart))
            .or_else(|| self.live_mob(entity)?.vehicle)
    }

    fn entity_root_vehicle(&self, entity: EntityRef) -> Option<EntityRef> {
        let under = |e: &EntityRef| self.entity_vehicle(*e);
        std::iter::successors(Some(entity), under).last()
    }

    fn entity_visit_passengers(
        &self,
        entity: EntityRef,
        visit: &mut dyn FnMut(EntityRef) -> ControlFlow<()>,
    ) -> Result<ControlFlow<()>, crate::platform::EntityReadError> {
        if self.parked {
            return Err(crate::platform::EntityReadError::Unavailable);
        }
        for m in &self.mobs {
            if !m.gone && m.vehicle == Some(entity) && visit(m.entity).is_break() {
                return Ok(ControlFlow::Break(()));
            }
        }
        Ok(match self.mounted {
            Some((rider, on))
                if on == entity
                    && (self.standing(rider).is_some() || self.rider == Some(rider)) =>
            {
                visit(rider)
            }
            _ => ControlFlow::Continue(()),
        })
    }
}

impl EntityRidingBackendMut for TestServer {
    /// Everyone riding `entity` gets off. False when none rode it.
    fn entity_eject_passengers(&mut self, entity: EntityRef) -> bool {
        let mut any = false;
        for m in self
            .mobs
            .iter_mut()
            .filter(|m| m.vehicle == Some(entity) && !m.gone)
        {
            m.vehicle = None;
            any = true;
        }
        if self.mounted.is_some_and(|(_, on)| on == entity) {
            self.mounted = None;
            any = true;
        }
        any
    }

    fn entity_start_riding(
        &mut self,
        entity: EntityRef,
        vehicle: EntityRef,
        force: bool,
    ) -> Result<(), StartRidingRefusal> {
        if let Some(m) = self.mobs.iter_mut().find(|m| m.entity == entity && !m.gone) {
            m.vehicle = Some(vehicle);
            return Ok(());
        }
        if force && self.standing(entity).is_some() {
            self.mounted = Some((entity, vehicle));
            return Ok(());
        }
        assert_eq!(self.rider, Some(entity));
        assert!(!force);
        assert_eq!(self.mounted.replace((entity, vehicle)), None);
        Ok(())
    }

    fn entity_stop_riding(&mut self, entity: EntityRef) -> bool {
        if let Some(m) = self.mobs.iter_mut().find(|m| m.entity == entity && !m.gone) {
            return m.vehicle.take().is_some();
        }
        if self.mounted.is_some_and(|(rider, _)| rider == entity) {
            self.mounted = None;
            return true;
        }
        false
    }
}

impl EntityLifetimeBackend for TestServer {
    fn entity_tick_count(&self, _: EntityRef) -> Option<i32> {
        Some(self.ticks)
    }

    fn entity_is_alive(&self, entity: EntityRef) -> Option<bool> {
        if self.dead.contains(&entity) || self.removed.iter().any(|(e, _)| *e == entity) {
            return Some(false);
        }
        Some(
            self.rider == Some(entity)
                || self.carts.iter().any(|c| c.entity == entity)
                || self.mobs.iter().any(|m| m.entity == entity && !m.gone)
                || self.standing_at(entity).is_some()
                || self.loose(entity).is_some(),
        )
    }
}

impl EntityLifetimeBackendMut for TestServer {
    fn entity_set_portal_cooldown(&mut self, entity: EntityRef, ticks: i32) -> bool {
        self.portal_waits.push((entity, ticks));
        true
    }

    fn entity_discard(&mut self, entity: EntityRef) -> bool {
        if let Some(m) = self.mobs.iter_mut().find(|m| m.entity == entity && !m.gone) {
            m.gone = true;
            for r in self.mobs.iter_mut().filter(|r| r.vehicle == Some(entity)) {
                r.vehicle = None;
            }
            return true;
        }
        self.entity_remove(entity, RemovalReason::Discarded)
    }

    fn entity_set_persistent(
        &mut self,
        entity: EntityRef,
        persistent: bool,
    ) -> Result<bool, LevelWriteError> {
        match self.mobs.iter_mut().find(|m| m.entity == entity && !m.gone) {
            Some(_) if self.refuse_persistent => Ok(false),
            Some(m) => {
                m.persistent = persistent;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    fn entity_remove(&mut self, entity: EntityRef, reason: RemovalReason) -> bool {
        if let Some(i) = self.carts.iter().position(|c| c.entity == entity) {
            self.carts.remove(i);
            self.removed.push((entity, reason));
            return true;
        }
        if let Some(i) = self.loose_items.iter().position(|l| l.0 == entity) {
            self.loose_items.remove(i);
            self.removed.push((entity, reason));
            return true;
        }
        assert_eq!(self.rider, Some(entity));
        if self.mounted.is_some_and(|(rider, _)| rider == entity) {
            self.mounted = None;
        }
        self.removed.push((entity, reason));
        true
    }
}

mod tests {
    use super::*;

    #[test]
    fn unchanged_writes_preserve_blocks_and_block_entities() {
        let mut server = TestServer::with_states(&[(AIR, 0), (BARREL, 1), (STONE, 2)]);
        server
            .fake
            .registries
            .resolve_items([Identifier::parse(DIAMOND).unwrap()])
            .unwrap();
        let (air, barrel, stone) = (server.state(AIR), server.state(BARREL), server.state(STONE));
        server.fill = Some(air);
        let (occupied, untouched) = ([0, 64, 0], [1, 64, 0]);
        let stack = server.barrel(occupied, 3);
        let level = server.fake.level.level();
        let flags = BlockUpdateFlags::CLIENTS;

        assert!(matches!(
            server.level_set_block(level, occupied, barrel, flags),
            Ok(false)
        ));
        assert_eq!(server.writes, [(occupied, barrel, flags)]);
        assert_eq!(server.level_block_state(level, occupied), Some(barrel));
        assert_eq!(server.barrel_slot(occupied), Some(&stack));

        assert!(matches!(
            server.level_set_block(level, untouched, air, flags),
            Ok(false)
        ));
        assert_eq!(
            server.writes,
            [(occupied, barrel, flags), (untouched, air, flags)]
        );
        assert!(!server.blocks.contains_key(&untouched));

        assert!(matches!(
            server.level_set_block(level, occupied, stone, flags),
            Ok(true)
        ));
        assert_eq!(server.level_block_state(level, occupied), Some(stone));
        assert!(server.fake.level.block_entity_at(occupied).is_none());
    }
}
