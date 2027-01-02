//! Create's contraptions: mechanical, windmill and clockwork bearings, gantries, mechanical
//! pistons, rope and elevator pulleys, chassis, and what rides them (`actors`). Their structures
//! leave the world while they move and come back where they stop, as Create's
//! `ControlledContraptionEntity` does; the rules are the engine's (`bearing`, `contraption`,
//! `piston`, `gantry`, `pulley`, `elevator`, `clock`, `lifts`, `actors`, `glue`).
//!
//! A moving structure is not an entity here: the mod API's entity types are template copies
//! (no mod entity carrying blocks), so each structure is kept by the engine, keyed by its
//! anchor (a bearing, piston, pulley, or the shaft a gantry carriage started on), saved with
//! the anchor's block entity (a gantry's with its carriage's column), and drawn by the anchor's block entity (`draw`), which carries it to
//! clients in its data.
//!
//! The movement mode on a bearing's, piston's or pulley's value box (`RotationMode`,
//! `MovementMode`), a windmill's direction, a clock's hand arrangement and a roller's mode are
//! kept per block (`scroll_options`, saved as `modes`). A stopped piston or pulley its mode keeps
//! together waits for its speed to change (`waitingForSpeedChange`); pistons and gantries stop
//! against the world as `ContraptionCollider.collideBlocks` has them. Chests, barrels, shulker
//! boxes, dispensers, droppers, item vaults and toolboxes ride every contraption as mounted
//! storage (saved with it), bearings, windmills and clocks included; a dispenser's and dropper's
//! are internal (`AllMountedItemStorageTypeTags.INTERNAL`): no actor, interface or fuel reaches
//! them.
//!
//! Entities stand on moving structures, walk into their sides and ride along as they move and
//! turn (`colliders`, `ContraptionCollider.collideEntities`); their slime and beds bounce them,
//! their ice slides them off when tilted and their ladders lift them, and a body sprinting on
//! them kicks up their particles (`contacts`).
//!
//! What the API cannot do, left out (for API_GAPS.md's gaps):
//! - A moving structure's blocks have no step sounds (`contacts`).
//!
//! The blocks of a structure an anchor draws (piston, gantry, pulley, bearing, windmill, a
//! clock's hands, elevator) and of a cart's are clicked through the client's own raycast of what
//! it draws, turned back into the structure's frame (`ContraptionHandlerClient`: `draw::use_key`,
//! `draw::scroll`), and reach their `MovingInteractionBehaviour`: contraption controls, levers,
//! wooden doors, trapdoors and fence gates (`AllInteractionBehaviours`), a deployer (a wrench
//! turns its mode, anything else swaps the player's stack with its) and a depot (its stack and
//! the player's swap). A click on one of its seats seats the player, unless a wrench is in hand
//! (`moving_seats`). A click on a carried chest, barrel or shulker box opens a chest menu over
//! the items it carries, a dispenser or dropper its 3x3 (`mounted_menu`), on a train's carriage
//! too. A click on any other of its blocks does nothing.
//!
//! Block entities ride with what they hold (`actors::carry_storage`, Create's
//! `StructureBlockInfo.nbt`), on bearings, pistons, gantries, pulleys, elevators, carts and
//! trains: Create's item slots (a depot's stack), its block entity's own data (a copycat's
//! material, a sequenced gearshift's program, a valve handle's angle), a deployer's hand and
//! mode, a tank's fluid (tanks keep their shape), and other block entities' saved data (a
//! furnace's items); and what the engine keeps for the block, which each subsystem takes from
//! its tables and puts back where the block goes as a saved one loads (`Subsystem::carry_out`,
//! `carry_in`): a creative motor's or speed controller's speed, a blaze burner's fuel, a basin's
//! fluids, filter slots and their amounts (smart chutes, brass funnels, basins, saws,
//! deployers), brass tunnels' side filters and mode, a redstone link's frequency, brass diodes,
//! analog levers, smart observers and threshold switches, a nixie tube's text, a display link's
//! target (turned with the structure) and source, spouts', drains' and creative tanks' fluids,
//! smart pipes' filters, a saw's items, crafters' covers and joined inputs, an ejector's target,
//! an arm's points (turned), a backtank's air, brackets, placards, placed clipboards, crates'
//! supplies, hatches' filters, copycats' materials (turned), a contraption block's movement mode
//! and a chassis' range. Saved with the moving structure (`actors::storage_to_nbt`).
//!
//! What their block entities hold is drawn while they move (`renderBlockEntities` with the
//! contraption's update tags: `draw::draw_carried`, `Subsystem::draw_carried`): a depot's or
//! ejector's stacks, a basin's items and fluids, a tank's, spout's or drain's fluid, a crafter's
//! item, a nixie tube's text, a display board's lines, a belt (its segments, casing and items:
//! a belt moves whole, `moveBelt`), filter slots' items, a chute's stack, an arm at rest,
//! copycats' materials, placards' items, brackets. The game's and other mods' block entities
//! (a chest, a sign's text, a banner's patterns, another mod's machine) are drawn by their own
//! renderers (`draw::scene_entity`). Blocks whose movement draws them
//! (`disableBlockEntityRendering`:
//! deployers, whose held item Create does not draw riding either, drills, saws, harvesters,
//! rollers, interfaces, burners) are left to it. A part a riding block entity turns stands at its
//! phase. A crafter's grid mid-craft rides with it and goes on where it goes back.
//!
//! A sequenced gearshift's or valve handle's limit on a bearing, piston, pulley or gantry
//! (`sequencedAngleLimit`, `sequencedOffsetLimit`) is saved with the structure, a turning
//! bearing's turn as it follows from its last change; a moving gantry is saved with the column its
//! carriage started in, as its carriage is no block while it moves. A structure loaded moving waits for its network's first solve
//! rather than stopping at the speed 0 it loads with.
//!
//! Deployers work while moving and print from a schematic in their filter slot
//! (`DeployerMovementBehaviour`), redstone contacts power the
//! contacts they pass (`ContactMovementBehaviour`), elevators open their sliding doors at floors
//! on the sides the floor's contact's door control lets open (`SlidingDoorMovementBehaviour`,
//! `DoorControlBehaviour`), and portable fluid interfaces reach a contraption's tanks.
//!
//! Actors' moving parts are drawn as Create's actor visuals draw them (`actor_draw`): drill heads
//! turn, harvester blades and roller wheels roll, saw blades run, deployers stroke and punch,
//! interfaces reach out when they dock, from the structure's motion and what the server tells of
//! its stall, its actors turned off and its interfaces. What a carried mechanical bearing holds
//! is a structure of its own that stays upright, and the bearing's top turns back with it (`cabins`,
//! `StabilizedBearingMovementBehaviour`).
//!
//! Every structure takes the glue that holds it out of the world (`Contraption.superglue`) and
//! puts it back where its blocks land, turned with them, and carries its contraption controls'
//! settings: controls set off turn their kind of actor off as it starts (`disableActorOnStart`),
//! a click turns kinds off and on (`ContraptionControlsMovingInteraction`), and each block put
//! back is off as the contraption has its kind (`stopMoving`); all of it saved with the
//! structure (`actors::extras_to_nbt`). An elevator's controls instead show its column's floors
//! (`ElevatorFloorListPacket`): scrolling on their button picks one, a click calls it, and the
//! indicator turns toward the floor called (`ContraptionControlsMovement` elevator mode).

pub mod actor_draw;
pub(in crate::glue) use actor_draw::placed_button;
mod actor_state;
pub mod actors;
pub(crate) mod addon;
pub(super) mod bearings;
pub mod colliders;
pub mod contacts;
use crate::glue::config;
use crate::glue::names::Named as _;
pub(crate) use bearings::{Exception, LAST_EXCEPTION, exception, set_exception};

/// The key of a moving structure in its anchor's block entity data.
pub(crate) fn draw_key() -> &'static str {
    draw::KEY
}
mod blast;
pub(crate) mod cabins;
pub(crate) mod carried;
pub(crate) mod cart_log;
pub(crate) mod chassis;
pub mod controller;
pub(crate) mod dispensing;
pub mod draw;
pub mod footing;
pub(crate) mod hinge;
pub(crate) mod interface;
mod java;
pub(crate) use java::{CarriageOfJava, Missing, carriage_from_java, from_java, say_missing};
pub(crate) mod joined;
pub(crate) mod kept;
mod landed_on;
pub(super) mod lifts;
pub(crate) mod log;
pub(crate) mod lost_hands;
pub(crate) mod mounted_fluids;
pub(crate) mod mounted_items;
pub(crate) use lifts::hanging_rope;
pub(crate) mod mounted_menu;
pub(crate) use mounted_menu::closed as container_closed;
pub(crate) use mounted_menu::opened as container_opened;
pub(crate) use mounted_menu::tick_ended as container_tick_ended;
pub(crate) mod glue_client;
pub(crate) mod moving_seats;
pub(crate) mod poles;
pub(crate) mod recorded;
pub(crate) mod rejoin;
pub(crate) mod ropes;
mod seated_view;
pub mod seats;
pub(crate) mod stand_in;
mod stickers;
pub(crate) mod superglue;
mod working;

use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    BlockClick, BlockState, BlockUpdateFlags, Compound, Flow, Host, HostBlockStates, ItemStack,
    LevelRef, PlayerRef, Registrar, RegistrationContext, ServerHost,
};
use create_engine::Block;
use create_engine::cart_log::Place;
use create_engine::contraption::{Found, Part, Refused, Sticky};
use create_engine::kinetics::{Axis, Dir};
use create_engine::movement_checks::{self, Facts, PushReaction, Tags};
use create_engine::pos::saturating_add as add;
use std::collections::{HashMap, HashSet};
use std::sync::RwLock;

pub use super::kinetics::dir_name;
pub(crate) use bearings::bearing_wrenched;
pub(crate) use lifts::{contact_floor, contact_wrenched};

pub struct Contraptions;

/// What a moving structure carries for a contraption block on it (`Subsystem::carry_out`), and
/// the block entity keeps: the value box's option and the chassis range.
const CARRIED_OPTION: &str = "ScrollOption";
const CARRIED_RANGE: &str = "ChassisRange";

/// The column lists an older version kept and the block entity keys their entries are now.
const STRUCTURES: [(&str, &str); 3] = [
    ("windmills", "Bearing"),
    ("pistons", "Piston"),
    ("create_lifts", "Lift"),
];
const CONTACTS: [(&str, &str); 1] = [("create_contacts", "ElevatorContact")];
/// The packed column arrays (x, y, z, value) an older version kept, and their block entity keys.
const PACKED: [(&str, &str); 2] = [("modes", CARRIED_OPTION), ("chassis", CARRIED_RANGE)];
/// `assembleNextTick` of an anchor saved before its next turn: Create doesn't write it, and the
/// machine would stay as it is until its speed changes again.
const ASSEMBLE: &str = "AssembleNextTick";
const SAVED_KEYS: [&str; 7] = [
    ASSEMBLE,
    STRUCTURES[0].1,
    STRUCTURES[1].1,
    STRUCTURES[2].1,
    CONTACTS[0].1,
    CARRIED_OPTION,
    CARRIED_RANGE,
];
/// An elevator contact's, with those Create keeps them under.
const CONTACT_KEYS: [&str; 5] = [
    CONTACTS[0].1,
    lifts::GIVEN[0],
    lifts::GIVEN[1],
    lifts::GIVEN[2],
    lifts::GIVEN[3],
];

impl Subsystem for Contraptions {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        poles::clear();
        bearings::register(r);
        lifts::register(r);
        actors::register(r);
        stickers::register(r);
        superglue::register(r);
        mounted_menu::register(r);
        cart_log::register(r);
    }

    fn world_opened(&self, host: &mut dyn crate::platform::ServerHost) {
        poles::check(&*host);
        log::world_opened(&*host);
        ropes::world_opened(&*host);
    }

    fn world_closed(&self) {
        bearings::forget();
        lifts::forget();
        actors::forget();
        superglue::forget();
        mounted_menu::forget();
        carried::forget();
        kept::forget();
        hinge::forget();
        log::forget();
        lost_hands::forget();
        cabins::forget();
    }

    fn world_save_start(&self, overworld: &mut ServerLevel<'_>) {
        lost_hands::world_save_start(&*overworld.host);
        log::world_save_start(overworld.game_time());
    }

    fn level_turn_begins(&self, lv: &mut ServerLevel<'_>) {
        log::put_right(lv);
    }

    fn world_saved(&self, _overworld: &mut ServerLevel<'_>, flushed: bool) {
        log::world_saved(flushed);
    }

    fn chunk_left_ticking(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2]) {
        cart_log::chunk_left_ticking(lv, chunk);
    }

    fn entities_loaded(&self, dim: usize, chunk: [i32; 2]) {
        cart_log::looked_at(Place::Entities(dim, chunk));
    }

    fn entities_unloaded(&self, _dim: usize, _chunk: [i32; 2]) {
        cart_log::file_first();
    }

    fn player_saved(&self, _host: &mut dyn crate::platform::ServerHost, player: u128) {
        cart_log::player_saved(player);
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, chunk: [i32; 2], data: &Compound) {
        log::chunk_load(lv.dim, chunk, data);
        bearings::chunk_load(lv, data);
        lifts::chunk_load(lv, data);
        kept::chunk_load(lv, chunk, data);
        lifts::contacts_load(lv, data);
        for pos in actors::glue_chunk_load(&*lv.host, lv.dim, data) {
            super::entity_data::forget_saved(lv.level, pos, actors::settings_keys);
        }
        if actors::holds_old_settings(data) {
            super::persist::mark_unsaved(lv.dim, chunk);
        }
        actors::show_filters(lv, chunk);
    }

    /// Superglue and moving gantries are no block entity's: they stay with the column.
    fn chunk_data_save(&self, lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
        actors::glue_chunk_save(lv.dim, chunk, data);
        bearings::gantries_save(lv, chunk, data);
        kept::chunk_data_save(lv.dim, chunk, data);
        log::chunk_data_save(lv.dim, chunk, data);
    }

    /// The bearings', pistons', gantries', clocks', pulleys' and elevators' `write` (with the
    /// structures they hold), elevator contacts', and the value boxes' options and chassis
    /// ranges, of column `chunk`.
    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        actors::settings_save(&*lv.host, lv.dim, chunk, out);
        let mut data = Compound::new();
        bearings::chunk_save(lv, chunk, &mut data);
        lifts::chunk_save(lv, chunk, &mut data);
        lifts::contacts_save(lv, chunk, &mut data);
        super::entity_data::split(&data, "pos", &STRUCTURES, out);
        super::entity_data::split(&data, "Pos", &CONTACTS, out);
        for (list, key) in PACKED {
            let Some(crate::platform::Tag::IntArray(v)) = data.get(&list.into()) else {
                continue;
            };
            for c in v.as_chunks::<4>().0 {
                out.entry([c[0], c[1], c[2]])
                    .or_default()
                    .insert(key.into(), crate::platform::Tag::Int(c[3]));
            }
        }
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        actors::settings_load(lv, pos, block, tag);
        if tag.contains_key(&ASSEMBLE.into()) {
            with_world(|w| w.dims[lv.dim].request_assembly(block, pos));
        }
        let mut data = super::entity_data::join(tag, pos, "pos", &STRUCTURES);
        for (list, key) in PACKED {
            // A cart assembler's option is the carts' (`trains::carts`).
            if block == Block::CartAssembler {
                break;
            }
            if let Some(crate::platform::Tag::Int(v)) = tag.get(&key.into()) {
                let packed = crate::platform::Tag::IntArray(vec![pos[0], pos[1], pos[2], *v]);
                data.insert(list.into(), packed);
            }
        }
        if !data.is_empty() {
            bearings::chunk_load(lv, &data);
            lifts::chunk_load(lv, &data);
        }
        let contacts = super::entity_data::join(tag, pos, "Pos", &CONTACTS);
        if !contacts.is_empty() {
            lifts::contacts_load(lv, &contacts);
        }
        if block == Block::ElevatorContact {
            lifts::contact_given(lv, pos, tag);
        }
    }

    /// What a contact's column saved is all it has: an older version left what a command gave it
    /// beside that, unread.
    fn load_saved(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        let mut tag = tag.clone();
        if tag.contains_key(&CONTACTS[0].1.into()) {
            for key in lifts::GIVEN {
                tag.remove(&key.into());
            }
        }
        self.load_entity(lv, pos, block, &tag);
    }

    /// Where a bearing, moving piston, rope pulley or elevator is now, and what is left of its sequenced
    /// limit (the rest of its record is published now and then while it moves), and whether an
    /// anchor still has to answer `assembleNextTick`.
    fn live_fields(
        &self,
        dim: usize,
        _now: i64,
        pos: [i32; 3],
        block: Block,
        fields: &mut Compound,
    ) {
        let due = with_world(|w| w.dims[dim].assembles_next_tick(block, pos)) == Some(true);
        super::put_or_remove(
            fields,
            ASSEMBLE,
            due.then_some(crate::platform::Tag::Byte(1)),
        );
        let mut patch = |key: &str, live: fn(usize, [i32; 3], &mut Compound)| {
            if let Some(crate::platform::Tag::List(l)) = fields.get_mut(&key.into())
                && let [crate::platform::Tag::Compound(c)] = &mut l[..]
            {
                live(dim, pos, c);
            }
        };
        patch(STRUCTURES[0].1, bearings::live_turn);
        patch(STRUCTURES[1].1, bearings::live_piston);
        patch(STRUCTURES[2].1, lifts::live_lift);
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if block == Block::ElevatorContact {
            return &CONTACT_KEYS;
        }
        match actors::settings_keys(block) {
            [] => &SAVED_KEYS,
            keys => keys,
        }
    }

    /// A copy holds no structure: that one is its original's.
    fn copied(&self, block: Block, fields: &mut Compound) {
        if !actors::settings_keys(block).is_empty() {
            return;
        }
        fields.remove(&ASSEMBLE.into());
        for (_, key) in STRUCTURES {
            fields.remove(&key.into());
        }
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[chassis::RANGE]
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        actors::glue_chunk_unload(dim, chunk);
        hinge::chunk_unload(dim, chunk);
        with_world(|w| w.dims[dim].on_disk.column_unloaded(chunk));
    }

    /// The option on a contraption block's value box (`ScrollOptionBehaviour`: a bearing's or
    /// piston's movement mode, a windmill's direction, a clock's hands) and a chassis' range
    /// (`ChassisScrollValueBehaviour`) ride with it, and an elevator contact's names and doors.
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], b: Block, out: &mut Compound) {
        let dim = lv.dim;
        if b == Block::ElevatorContact
            && let Some(contact) = lifts::carry_contact(dim, pos)
        {
            out.insert(CONTACTS[0].1.into(), contact);
        }
        // `WindmillBearingBlockEntity.write`'s `QueueAssembly`.
        if b == Block::WindmillBearing
            && with_world(|w| w.dims[dim].answer_assembly(b, pos)) == Some(true)
        {
            out.insert(ASSEMBLE.into(), crate::platform::Tag::Byte(1));
        }
        let (option, range) = with_world(|w| {
            let d = &mut w.dims[dim];
            (d.scroll_options.remove(&pos), d.chassis_range.remove(&pos))
        })
        .unwrap_or_default();
        if let Some(o) = option {
            out.insert(
                CARRIED_OPTION.into(),
                crate::platform::Tag::Int(i32::from(o)),
            );
        }
        // One with no range kept is at Create's default. Said outright: put down again it would start
        // at half of a changed `maxChassisRange`.
        let default = create_engine::contraption::CHASSIS_RANGE;
        let range = range.or(create_engine::contraption::is_chassis(b).then_some(default));
        if let Some(r) = range {
            out.insert(CARRIED_RANGE.into(), crate::platform::Tag::Int(r));
        }
    }

    fn carry_saved(
        &self,
        _host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        let keep = |key: &str| Some((key.into(), own.get(&key.into())?.clone()));
        out.extend([CARRIED_OPTION, CARRIED_RANGE].into_iter().filter_map(keep));
        match block {
            Block::ElevatorContact => out.extend(keep(CONTACTS[0].1)),
            Block::WindmillBearing => out.extend(keep(ASSEMBLE)),
            b if create_engine::contraption::is_chassis(b) => {
                let default = create_engine::contraption::CHASSIS_RANGE;
                out.entry(CARRIED_RANGE.into())
                    .or_insert(crate::platform::Tag::Int(default));
            }
            _ => {}
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        b: Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        let dim = lv.dim;
        if b == Block::ElevatorContact && data.contains_key(&CONTACTS[0].1.into()) {
            lifts::contacts_load(lv, &super::entity_data::join(data, pos, "Pos", &CONTACTS));
            with_world(|w| w.dims[dim].lifts.contacts_changed.push(pos));
        }
        if data.contains_key(&ASSEMBLE.into()) {
            with_world(|w| w.dims[dim].request_assembly(b, pos));
        }
        let int = |k: &str| match data.get(&k.into()) {
            Some(crate::platform::Tag::Int(v)) => Some(*v),
            _ => None,
        };
        let (option, range) = (int(CARRIED_OPTION), int(CARRIED_RANGE));
        let most = config::rules().max_chassis_range;
        with_world(|w| {
            let d = &mut w.dims[dim];
            if let Some(o) = option {
                d.scroll_options.insert(pos, o.clamp(0, 255) as u8);
            }
            if let Some(r) = range {
                d.chassis_range.insert(pos, r.clamp(1, most));
                d.chassis_told.push(pos);
            }
        });
    }

    /// `GantryShaftBlockEntity.onSpeedChanged`: the carriages on it try to start, at the next
    /// level tick. (A bearing's `onSpeedChanged` is the engine's: `flush_kinetic_callbacks`.)
    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _speed: f32) {
        if lv.create_block(pos) == Some(Block::GantryShaft) {
            bearings::gantry_carriages_on(lv, pos);
        }
    }

    /// Before the kinetic solve, in this order: mechanical bearings and their actors,
    /// gantries, windmills, stickers, pistons' actors, mounted blocks, then elevators', pulleys'
    /// and clocks' actors, as Create's contraption entities tick before its block entities.
    /// Assemblies and stops, and the movement of bearings, pistons, pulleys, elevators and clocks,
    /// are the anchors'
    /// own turns in logistics' block-entity walk ([`anchor_turn`]).
    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        actors::settle_arriving_tanks(lv);
        actors::stop_turned(lv);
        hinge::level_tick(lv);
        bearings::tick_bearing_actors(lv);
        bearings::tick_gantries(lv);
        bearings::gantry_carriages_survive(lv);
        bearings::show_windmill_changes(lv);
        actors::tick_stickers(lv);
        bearings::tick_pistons(lv);
        actors::tick_mounted(lv);
        lifts::tick_lifts(lv);
        actors::show_changed(lv);
        superglue::tick(lv);
        mounted_menu::tick(lv);
        chassis::tell_clients(lv);
    }

    /// A click on a block of a moving structure (`CONTROLS_CHANNEL`) or of a cart's
    /// (`CART_CHANNEL`): `ContraptionInteractionPacket`.
    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == rejoin::PLACED {
            rejoin::answered(player.uuid());
            return true;
        }
        if channel == rejoin::STANDS {
            rejoin::said(&*host, player, data);
            return true;
        }
        if channel == superglue::CHANNEL {
            let _ = superglue::removed(host, player, data);
            return true;
        }
        if channel != draw::CONTROLS_CHANNEL && channel != draw::CART_CHANNEL {
            return false;
        }
        let Some(dimension) = player
            .level(&*host)
            .and_then(|l| l.dimension().id(&*host).map(str::to_owned))
        else {
            return true;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return true;
        };
        if channel == draw::CART_CHANNEL {
            if let Some((press, rider, local)) = draw::decode_cart_click(data) {
                actors::click_cart(&mut lv, player, press, rider, local);
            }
        } else if let Some(c) = draw::decode_click(data) {
            actors::click_moving_controls(&mut lv, player, c.press, c.anchor, c.local, c.target);
        }
        true
    }

    /// The attack key on a glue area, and the use key on contraption controls riding a moving
    /// structure (`ContraptionHandlerClient` raycasts the structures the client draws).
    fn interaction_key(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        if glue_client::attack_key(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        draw::use_key(host, event)
    }

    /// `ElevatorControlsHandler.onScroll`: scrolling on an elevator's contraption controls picks
    /// a floor.
    fn mouse_scrolling(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        event: &mut crate::platform::MouseScrollingEvent,
    ) -> Flow {
        if draw::scroll(host, event.scroll[1]) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn server_message(
        &self,
        host: &mut dyn crate::platform::ClientHost,
        channel: &str,
        data: &[u8],
    ) -> bool {
        if channel == actors::THROW_CHANNEL {
            actors::thrown(host, data);
            return true;
        }
        if channel == contacts::TELEPORT {
            contacts::teleported();
            return true;
        }
        if channel == rejoin::PLACE {
            contacts::comes_back(data);
            return true;
        }
        if channel == contacts::SEAT_LEFT {
            contacts::leaves_seat(data);
            return true;
        }
        if channel == superglue::EFFECT {
            let _ = glue_client::effect(host, data);
            return true;
        }
        if channel != superglue::CHANNEL {
            return false;
        }
        glue_client::from_server(data);
        true
    }

    fn client_tick(&self, host: &mut dyn crate::platform::ClientHost) {
        glue_client::client_tick(host);
        chassis::client_tick(host);
        seated_view::tick(host);
    }

    fn render_frame(&self, host: &mut dyn crate::platform::ClientHost, partial: f32) {
        seated_view::frame(host, partial);
    }

    fn camera_distance(&self, event: &mut crate::platform::CameraDistanceEvent<'_>) {
        seated_view::camera_distance(event);
    }

    fn register_client_commands(
        &self,
        commands: &mut Vec<crate::platform::ClientCommandRegistration>,
    ) {
        seated_view::client_commands(commands);
    }

    fn client_logging_out(&self) {
        seated_view::logged_out();
    }

    fn client_reset(&self) {
        glue_client::client_reset();
        chassis::client_reset();
        seated_view::client_reset();
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        glue_client::render(host, event);
        chassis::submit(host, event);
        draw::submit_carried_boards(host, event);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        glue_client::prepare_render_buffers(host, event);
        chassis::prepare(event);
    }

    /// A right click with super glue in hand picks a corner, not the block hit.
    fn right_click_block(
        &self,
        mut host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> Flow {
        superglue::right_click_block(&mut host, event)
    }

    /// Super glue in the off hand glues the block put down.
    fn entity_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::Placed,
    ) -> Flow {
        superglue::entity_place(host, event)
    }

    fn image_place(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::glue::subsystem::Placed,
    ) -> Flow {
        superglue::entity_place(host, event)
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        actors::register_commands(commands);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        actors::run_command(host, event)
    }
}

// ---------------------------------------------------------------------------------------------
// Value boxes

/// The anchor at `pos` at its turn in the block-entity walk
/// ([`create_engine::world::EntityTurn::Anchor`]): as Create's `tick` does, it answers its
/// `assembleNextTick` or else moves on.
pub fn anchor_turn(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let dim = lv.dim;
    let Some(block) = lv.create_block(pos) else {
        return;
    };
    let flagged = with_world(|w| w.dims[dim].answer_assembly(block, pos)) == Some(true);
    match (block, flagged) {
        (Block::MechanicalPiston | Block::StickyMechanicalPiston, _) => {
            bearings::piston_turn(lv, pos, flagged);
        }
        (Block::MechanicalBearing, true) => bearings::bearing_turn(lv, pos),
        (Block::WindmillBearing, true) => bearings::windmill_turn(lv, pos),
        (Block::GantryCarriage, true) => bearings::gantry_turn(lv, pos),
        (Block::ClockworkBearing, true) => lifts::clock_turn(lv, pos),
        (Block::ClockworkBearing, false) => lifts::turn_hands(lv, pos),
        (Block::RopePulley, true) => lifts::pulley_turn(lv, pos),
        (Block::RopePulley, false) => lifts::move_pulley(lv, pos),
        (Block::ElevatorPulley, true) => lifts::elevator_turn(lv, pos),
        (Block::ElevatorPulley, false) => lifts::move_elevator(lv, pos),
        _ => {}
    }
}

/// The option a contraption block's value box is on (`ScrollOptionBehaviour.get`): a bearing's,
/// piston's or pulley's movement mode, a windmill's direction, a clock's hands, a roller's mode.
pub fn scroll_option(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block) -> i32 {
    let dim = lv.dim;
    if block == Block::MechanicalRoller {
        return with_world(|w| w.dims[dim].rollers.get(&pos).map(|r| r.1 as i32))
            .flatten()
            .unwrap_or(0);
    }
    option_at(dim, pos)
}

/// The key a saved structure keeps what is left of its sequenced turn's limit under
/// (`SequencedAngleLimit`, `SequencedOffsetLimit`), when it has one.
const SEQUENCED_LIMIT: &str = "SequencedLimit";

/// What is left of a sequenced limit, into a saved structure's compound.
fn limit_to_nbt(c: &mut Compound, limit: Option<f32>) {
    let limit = limit.map(|l| crate::platform::Tag::Float(l.max(0.0).to_bits()));
    super::put_or_remove(c, SEQUENCED_LIMIT, limit);
}

/// The structure of the anchor at `pos` moved, or its actors worked, this tick: its chunk's next
/// save has where it is then (`live_fields`), as of the same tick as the gearshift turning it.
fn moved_on(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    if !super::entity_data::went_on(lv, pos) && !hinge::went_on(lv, pos) && lv.game_time() % 10 == 0
    {
        super::persist::mark_pos_unsaved(lv.dim, pos);
    }
}

/// A saved structure's sequenced limit, as [`limit_to_nbt`] wrote it. A limit below 0 is no
/// limit (`GantryContraptionEntity.readAdditional`, `LinearActuatorBlockEntity.read`: every use
/// tests `>= 0`), so a damaged save that holds a negative, NaN or infinite number reads as none.
fn saved_limit(c: &Compound) -> Option<f32> {
    match c.get(&SEQUENCED_LIMIT.into()) {
        Some(crate::platform::Tag::Float(bits)) => {
            Some(f32::from_bits(*bits)).filter(|l| l.is_finite() && *l >= 0.0)
        }
        _ => None,
    }
}

/// Whether the structure of the anchor at `pos` is out of the world ([`Dimension::anchor_moves`]).
///
/// [`Dimension::anchor_moves`]: create_engine::world::Dimension::anchor_moves
fn anchor_moves(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| w.dims[dim].anchor_moves(pos)).unwrap_or(false)
}

/// Whether the gantry shaft at `pos` was just placed or loaded and has no speed until its
/// network's first solve: a gantry on it waits for it (Create's block entity loads with its
/// speed, and goes on).
fn unsolved(dim: usize, pos: [i32; 3]) -> bool {
    with_world(|w| w.dims[dim].kinetics.unsolved(pos)).unwrap_or(false)
}

/// The option kept for the block at `pos` (0, the first, when none is).
pub(super) fn option_at(dim: usize, pos: [i32; 3]) -> i32 {
    with_world(|w| w.dims[dim].scroll_options.get(&pos).copied())
        .flatten()
        .map_or(0, i32::from)
}

/// A pick on a contraption block's value box (`ScrollOptionBehaviour.setValue` and its
/// callback): a running windmill turns the other way (`onDirectionChanged`), a running clock's
/// hands take their new targets, a roller shares its mode with the rollers in line
/// (`onModeChanged`).
pub fn set_scroll_option(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, value: i32) {
    let dim = lv.dim;
    if block == Block::MechanicalRoller {
        actors::set_roller_mode(lv, pos, value);
        return;
    }
    let value = value.clamp(0, 2) as u8;
    let changed = option_at(dim, pos) != i32::from(value);
    with_world(|w| {
        let d = &mut w.dims[dim];
        if value == 0 {
            d.scroll_options.remove(&pos);
        } else {
            d.scroll_options.insert(pos, value);
        }
    });
    super::persist::mark_pos_unsaved(dim, pos);
    match block {
        Block::WindmillBearing => {
            let state = lv.block(pos);
            with_world(|w| w.windmill_direction(dim, pos, state, value == 0));
        }
        Block::ClockworkBearing => lifts::clock_hands_set(lv, pos, value),
        // `LinearActuatorBlockEntity.addBehaviours`: one that waits looks at its new mode.
        Block::MechanicalPiston | Block::StickyMechanicalPiston | Block::RopePulley if changed => {
            with_world(|w| {
                let d = &mut w.dims[dim];
                if let Some(m) = d.pistons.get_mut(&pos) {
                    m.waiting = false;
                }
                if let Some(p) = d.lifts.pulleys.get_mut(&pos) {
                    p.waiting = false;
                }
            });
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------------------------
// Block states as the engine numbers them

/// The numbers of the states that are not Create's: the engine's structures hold a `u32` per
/// block, Create's states are `states::FIRST..`, and every other state a structure takes gets
/// the next number below that, for as long as the process runs (never saved: saves hold the
/// state's text).
#[derive(Default)]
struct Others {
    by_state: HashMap<BlockState, u32>,
    by_id: Vec<BlockState>,
}

static OTHERS: RwLock<Option<Others>> = RwLock::new(None);

/// The engine's number for `state`: Create's own id, or one given to any other state.
pub fn num(state: BlockState) -> u32 {
    if let Some(id) = states::id(state) {
        return id;
    }
    if let Some(id) = OTHERS
        .read()
        .ok()
        .and_then(|o| o.as_ref()?.by_state.get(&state).copied())
    {
        return id;
    }
    let mut o = OTHERS.write().unwrap_or_else(|e| e.into_inner());
    let o = o.get_or_insert_with(Others::default);
    if let Some(&id) = o.by_state.get(&state) {
        return id;
    }
    o.by_id.push(state);
    let id = o.by_id.len() as u32;
    o.by_state.insert(state, id);
    id
}

/// The state numbered `id`.
pub fn unnum(id: u32) -> Option<BlockState> {
    if id >= states::FIRST {
        return states::state(id);
    }
    let i = id.checked_sub(1)? as usize;
    OTHERS.read().ok()?.as_ref()?.by_id.get(i).copied()
}

/// The names a level's saved structures keep their blocks and items under.
pub(crate) trait Names {
    fn dim(&self) -> usize;
    fn state_text(&self, id: u32) -> Option<String>;
    fn item_nbt(&self, stack: &ItemStack) -> Option<Compound>;
}

impl Names for ServerLevel<'_> {
    fn dim(&self) -> usize {
        self.dim
    }
    fn state_text(&self, id: u32) -> Option<String> {
        state_text(&*self.host, id)
    }
    fn item_nbt(&self, stack: &ItemStack) -> Option<Compound> {
        stack.to_nbt(&*self.host)
    }
}

/// `minecraft:oak_log[axis=y]`: the text of state `id`, as saves keep it (`state_text`).
pub fn state_text(host: &dyn Host, id: u32) -> Option<String> {
    host.block_state_string(unnum(id)?)
}

/// The state of a saved text, numbered (`state_of_text`).
pub fn state_of_text(host: &dyn Host, text: &str) -> Option<u32> {
    host.block_state_id(text).map(num)
}

/// The name and properties of state `id`.
pub fn name_props(host: &dyn Host, id: u32) -> Option<(String, Vec<(String, String)>)> {
    state_name_props(host, unnum(id)?)
}

/// The name and properties of `state`.
pub fn state_name_props(
    host: &dyn Host,
    state: BlockState,
) -> Option<(String, Vec<(String, String)>)> {
    let text = host.block_state_string(state)?;
    let (name, props) = states::split(&text);
    Some((
        name.to_owned(),
        props
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    ))
}

fn prop<'a>(props: &'a [(String, String)], key: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn flag(props: &[(String, String)], key: &str) -> bool {
    prop(props, key) == Some("true")
}

pub fn dir_of(name: &str) -> Option<Dir> {
    Dir::ALL.into_iter().find(|d| dir_name(*d) == name)
}

fn axis_of(name: Option<&str>) -> Axis {
    match name {
        Some("x") => Axis::X,
        Some("z") => Axis::Z,
        _ => Axis::Y,
    }
}

/// `name[k=v,..]` as a state, numbered (`state_with`).
pub fn state_with(host: &dyn Host, name: &str, props: &[(&str, &str)]) -> Option<u32> {
    let text = if props.is_empty() {
        name.to_owned()
    } else {
        let p: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{name}[{}]", p.join(","))
    };
    host.block_state_id(&text).map(num)
}

/// The block and facts of a Create state.
pub fn create_info(id: u32) -> Option<(Block, create_engine::parts::StateInfo)> {
    create_engine::states::index(id)?;
    with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
}

/// The way the anchor at `pos` faces: an addon hinge's as it assembled, which it keeps with the
/// structure it holds, or its Create block's.
pub(super) fn anchor_facing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    hinge::facing_at(lv.dim, pos).or_else(|| create_info(lv.block(pos)).and_then(|(_, i)| i.facing))
}

/// Whether the block at `pos` holds a structure, or is a pole of a piston that is out.
pub(crate) fn holds(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    with_world(|w| w.dims[lv.dim].holds(pos)) == Some(true)
        || create_engine::piston::on_a_rod(pos, |p| poles::pole_cell(lv, p))
}

fn center(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

/// Where `p` lies for a structure's search: in a loaded chunk, in one that isn't, or above or
/// below the world, which `Level.isLoaded` also answers false for.
pub(super) fn reach(lv: &ServerLevel<'_>, p: [i32; 3]) -> create_engine::contraption::Reach {
    use create_engine::contraption::Reach;
    if lv.is_loaded(p) {
        return Reach::Loaded;
    }
    match lv.level.height(&*lv.host) {
        Some((min, height)) if p[1] < min || p[1] >= min.saturating_add(height) => Reach::Outside,
        _ => Reach::Unloaded,
    }
}

/// `AllSoundEvents.CONTRAPTION_ASSEMBLE` or `CONTRAPTION_DISASSEMBLE` as `playOnServer` plays
/// them: at the block, volume 1, pitch 1, to everyone near it (the source is blocks).
pub(crate) fn contraption_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], assembling: bool) {
    contraption_sound_v(lv, pos, assembling, 1.0, 1.0);
}

/// [`contraption_sound`] at another volume and pitch, as Create plays one at an elevator floor
/// (`.75` and `.8`).
pub(super) fn contraption_sound_v(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    assembling: bool,
    volume: f32,
    pitch: f32,
) {
    let entry = if assembling {
        &create_engine::sound::CONTRAPTION_ASSEMBLE[..]
    } else {
        &create_engine::sound::CONTRAPTION_DISASSEMBLE[..]
    };
    let source = crate::platform::SoundSource::Blocks;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        center(pos),
        source,
        entry,
        volume,
        pitch,
    );
}

fn is_passable_name(name: Option<&str>) -> bool {
    name.is_some_and(|name| {
        crate::glue::is_air(name) || matches!(name, "minecraft:water" | "minecraft:lava")
    })
}

/// `remove()` → `disassemble()` of the bearings, pistons, pulleys and elevators that went while
/// they moved, whatever took them: their structures go back, in the order the anchors went. One
/// whose anchor a landing breaks goes back with them.
pub(crate) fn put_back_removed(lv: &mut ServerLevel<'_>) {
    use create_engine::world::Structure;
    let dim = lv.dim;
    let Some(most) = with_world(|w| w.dims[dim].landings()).flatten() else {
        return;
    };
    for _ in 0..most {
        let removed = with_world(|w| std::mem::take(&mut w.dims[dim].removed_anchors));
        let removed = removed.unwrap_or_default();
        if removed.is_empty() {
            return;
        }
        for mut r in removed {
            if !kept::read_unread(lv, &mut r) {
                continue;
            }
            kept::landing(lv, &mut r);
            match r.structure {
                Structure::Piston(m) => bearings::land_removed_piston(lv, r.pos, m, &r.written),
                Structure::Bearing(facing, w) => {
                    bearings::land_removed(lv, r.pos, facing, w, &r.written);
                }
                Structure::Lift(held) => lifts::land_removed(lv, r.pos, held, &r.written),
                Structure::Unread => {}
            }
        }
    }
}

/// Before the world is saved: the structure of an anchor that went as it moved goes back, as it
/// is in no block entity any more, and the moving gantries are written where they started, in
/// columns that may have gone since.
pub(crate) fn save_moving(host: &mut dyn ServerHost) {
    let waiting = with_world(|w| {
        let dims = w.dims.iter().enumerate();
        dims.filter(|(_, d)| !d.removed_anchors.is_empty() || !d.gantries.is_empty())
            .map(|(dim, _)| dim)
            .collect::<Vec<_>>()
    });
    for dim in waiting.unwrap_or_default() {
        let Some(id) = super::world::level_id(dim) else {
            continue;
        };
        let Some(mut lv) = ServerLevel::new(host, &id) else {
            continue;
        };
        // No block can be written in another level than the server is in: there it waits on.
        if !lv.level.in_place(&*lv.host) {
            continue;
        }
        put_back_removed(&mut lv);
        bearings::keep_gantries(&mut lv);
        super::persist::publish(&mut lv);
    }
}

/// Whether a landing block takes the cell at `p` without breaking anything.
fn passable(lv: &ServerLevel<'_>, p: [i32; 3]) -> bool {
    is_passable_name(lv.block_name(p).as_deref())
}

impl create_engine::piston::Ahead for ServerLevel<'_> {
    fn loaded(&self, cell: [i32; 3]) -> bool {
        self.is_loaded(cell)
    }
    fn cocoa(&self, cell: [i32; 3]) -> bool {
        self.block_name(cell).as_deref() == Some("minecraft:cocoa")
    }
    fn replaceable(&self, cell: [i32; 3]) -> bool {
        ServerLevel::replaceable(self, cell)
    }
    fn hollow(&self, cell: [i32; 3]) -> bool {
        !self.blocked(cell)
    }
    fn magnet(&self, cell: [i32; 3]) -> bool {
        self.block_name(cell).as_deref() == Some("create:pulley_magnet")
    }
}

impl ServerLevel<'_> {
    /// The state at `pos`, numbered; None where nothing is loaded.
    pub fn state_num(&self, pos: [i32; 3]) -> Option<u32> {
        self.block_state(pos).map(num)
    }

    /// The Create block at `pos`.
    pub fn create_block(&self, pos: [i32; 3]) -> Option<Block> {
        create_info(self.block(pos)).map(|(b, _)| b)
    }

    /// Whether the block at `pos` is another mod's, acting as one of Create's.
    pub fn acts_as_create(&self, pos: [i32; 3]) -> bool {
        self.block_state(pos)
            .and_then(crate::glue::states::aliased)
            .is_some()
    }

    /// The name and properties of the block at `pos`.
    pub fn name_props(&self, pos: [i32; 3]) -> Option<(String, Vec<(String, String)>)> {
        name_props(&*self.host, self.state_num(pos)?)
    }

    /// Sets numbered state `id` at `pos`.
    pub fn set_num(&mut self, pos: [i32; 3], id: u32, flags: BlockUpdateFlags) -> bool {
        match unnum(id) {
            Some(s) => self.set_state(pos, s, flags),
            None => false,
        }
    }

    /// Drops the block of `state` at the middle of `pos` ([`Self::dropped_items`]).
    pub(crate) fn drop_block(&mut self, pos: [i32; 3], state: BlockState) {
        for stack in self.dropped_items(pos, state) {
            self.drop_stack(center(pos), [0.0; 3], stack, 10);
        }
    }

    /// What the block of `state` drops at `pos` without its block entity
    /// (`Block.dropResources(state, world, pos, null)`): the loot Create gives its block, else
    /// the block's own item. Another mod's block acting as Create's drops its own item, or
    /// Create's loot when it has none.
    pub(crate) fn dropped_items(&mut self, pos: [i32; 3], state: BlockState) -> Vec<ItemStack> {
        if state.block() == states::key(Block::Belt) {
            return crate::glue::logistics::skipped_segment_loot(self, pos);
        }
        let host = &*self.host;
        let (name, props) = state_name_props(host, state).unwrap_or_default();
        let prop = |key: &str| {
            let (_, value) = props.iter().find(|(k, _)| k == key)?;
            Some(value.as_str())
        };
        let own = own_item(host, state);
        let acts_as = states::aliased(state);
        // Written or not, it drops as what it holds (`decor::unlanded_clipboard`).
        if state.block() == states::key(Block::Clipboard) {
            return Vec::new();
        }
        if acts_as.is_none() || own.is_none() {
            let name = acts_as.map_or(name, |block| format!("create:{}", block.name()));
            if let Some(items) = create_engine::block_item::loot(&name, prop) {
                return items
                    .iter()
                    .filter_map(|item| crate::glue::packages::body::item_key(host, item))
                    .map(ItemStack::of)
                    .collect();
            }
        }
        own.and_then(|item| ItemStack::new(item, create_engine::block_item::own_count(prop)))
            .into_iter()
            .collect()
    }

    /// An item entity at `at` with `motion` (`new ItemEntity(..)`, `setDeltaMovement`), picked
    /// up after `delay` ticks; more than a full stack as several.
    pub fn drop_stack(&mut self, at: [f64; 3], motion: [f64; 3], stack: ItemStack, delay: u32) {
        for stack in crate::glue::logistics::items::full_stacks(&*self.host, &stack) {
            let _ = self.level.spawn_item_with_motion(
                &mut *self.host,
                at[0],
                at[1],
                at[2],
                stack,
                motion,
                delay as i32,
            );
        }
    }

    /// `world.random.nextFloat()`.
    pub fn random_float(&mut self) -> f32 {
        self.level
            .with_random(&mut *self.host, |r| r.next_float())
            .unwrap_or(0.5)
    }
}

/// The item of the block of `state`; the game answers air for a block with none (`Block.asItem`).
pub(crate) fn own_item(host: &dyn Host, state: BlockState) -> Option<crate::platform::ItemKey> {
    host.block_item(state.block())
        .filter(|i| i.name(host) != "minecraft:air")
}

/// Whether the block of state `id` is brittle (`BlockMovementChecks.isBrittle`): it hangs on to
/// another and breaks without it.
fn brittle_state(host: &dyn Host, id: u32) -> bool {
    let Some((name, props)) = name_props(host, id) else {
        return false;
    };
    unnum(id).is_some_and(|s| brittle(host, s, &name, &props))
}

/// `BlockMovementChecks.isBrittle` for the block at `p`.
pub(crate) fn brittle_at(lv: &ServerLevel<'_>, p: [i32; 3]) -> bool {
    let Some(state) = lv.block_state(p) else {
        return false;
    };
    name_props(&*lv.host, num(state))
        .is_some_and(|(name, props)| brittle(&*lv.host, state, &name, &props))
}

/// Whether `state`'s block is in the block tag `tag` (`BlockState.is`).
pub(crate) fn in_tag(host: &dyn Host, state: BlockState, tag: &str) -> bool {
    crate::glue::block_in_tag(host.tags(), state.block(), tag) == Some(true)
}

/// `BlockMovementChecks.isBrittle` for `state`, the block `name` with `props`.
pub(crate) fn brittle(
    host: &dyn Host,
    state: BlockState,
    name: &str,
    props: &impl movement_checks::Properties,
) -> bool {
    movement_checks::brittle(class_name(state, name), props, || {
        in_tag(host, state, "create:brittle")
    })
}

/// `state.getDestroySpeed(world, pos) == -1`: a block that can't be broken, so a structure
/// lands beside it as a drop (`Contraption.addBlocksToWorld`) and a pulley's rope skips it
/// (`PulleyBlockEntity.disassemble`).
pub(crate) fn unbreakable(host: &dyn Host, state: BlockState) -> bool {
    host.block_states().destroy_speed(state) == Some(-1.0)
}

/// The columns of `cells`, loaded: `Level.setBlock` loads the chunk it writes to.
pub(crate) fn load_columns(lv: &mut ServerLevel<'_>, cells: &[Cell]) {
    for (p, _) in cells {
        if !lv.is_loaded(*p) {
            let _ = lv.level.load_chunk(&mut *lv.host, [p[0] >> 4, p[2] >> 4]);
        }
    }
}

/// `cells` without those something stands in that was `written` since their structure's anchor
/// went: Java had them land before that write, so here they drop.
fn not_written_over(
    lv: &mut ServerLevel<'_>,
    cells: &[Cell],
    written: &HashSet<[i32; 3]>,
) -> Vec<Cell> {
    let mut rest = Vec::with_capacity(cells.len());
    for &(p, state) in cells {
        if !written.contains(&p) || passable(lv, p) {
            rest.push((p, state));
        } else if let Some(state) = unnum(state) {
            lv.drop_block(p, state);
        }
    }
    rest
}

/// [`put_back_blocks`] of a structure whose anchor went, or stopped it with nothing `written`
/// since, its columns loaded first.
fn put_back_over(
    lv: &mut ServerLevel<'_>,
    blocks: &[Cell],
    written: &HashSet<[i32; 3]>,
) -> HashSet<[i32; 3]> {
    load_columns(lv, blocks);
    let rest = not_written_over(lv, blocks, written);
    put_back_blocks(lv, &rest)
}

/// Puts `blocks` (world positions) back (`Contraption.addBlocksToWorld`) with the flags the
/// moving structures use (`UPDATE_MOVE_BY_PISTON | UPDATE_ALL`); see [`put_back_blocks_with_flags`].
pub(crate) fn put_back_blocks(
    lv: &mut ServerLevel<'_>,
    blocks: &[([i32; 3], u32)],
) -> std::collections::HashSet<[i32; 3]> {
    let flags = super::server::update_all() | BlockUpdateFlags::MOVE_BY_PISTON;
    put_back_blocks_with_flags(lv, blocks, flags)
}

/// Puts `blocks` (world positions) back (`Contraption.addBlocksToWorld`): the sturdy ones first,
/// each fitted to the blocks around it (`Contraption.java:1123-1126`), then the brittle ones that
/// hang on them. A passable cell takes a block without breaking anything; a block
/// that can't be broken there, or one with a collision shape in the way of a block with none,
/// drops the moving block (`Contraption.java:1130-1141` emits particles and drops, then `continue`s with no `setBlock`); anything else there is broken
/// (dropping) for it, and a refused break or placement drops the moving block instead of
/// losing it. Returns the cells that were written, the only ones whose carried contents go back.
pub(crate) fn put_back_blocks_with_flags(
    lv: &mut ServerLevel<'_>,
    blocks: &[([i32; 3], u32)],
    flags: BlockUpdateFlags,
) -> std::collections::HashSet<[i32; 3]> {
    log::touch(lv.dim, blocks.iter().map(|b| b.0));
    land_blocks(&mut Cells { lv, flags }, blocks)
}

/// [`put_back_blocks`], the moving blocks that drop handed back (their cells and states) for the
/// caller to deliver instead of dropped where they are.
pub(crate) fn put_back_blocks_keeping_drops(
    lv: &mut ServerLevel<'_>,
    blocks: &[Cell],
) -> (std::collections::HashSet<[i32; 3]>, Vec<Cell>) {
    log::touch(lv.dim, blocks.iter().map(|b| b.0));
    let flags = super::server::update_all() | BlockUpdateFlags::MOVE_BY_PISTON;
    let mut keeping = Keeping {
        cells: Cells { lv, flags },
        dropped: Vec::new(),
    };
    let written = land_blocks(&mut keeping, blocks);
    (written, keeping.dropped)
}

/// A level a structure lands in, keeping the moving blocks that drop.
struct Keeping<'a, 'b> {
    cells: Cells<'a, 'b>,
    dropped: Vec<Cell>,
}

impl Landing for Keeping<'_, '_> {
    fn brittle(&self, state: u32) -> bool {
        self.cells.brittle(state)
    }
    fn cell(&self, p: [i32; 3]) -> Dest {
        self.cells.cell(p)
    }
    fn gives_way(&self, p: [i32; 3], state: u32) -> bool {
        self.cells.gives_way(p, state)
    }
    fn fit(&mut self, p: [i32; 3], state: u32) -> u32 {
        self.cells.fit(p, state)
    }
    fn with_waterlogged(&self, state: u32, water: bool) -> u32 {
        self.cells.with_waterlogged(state, water)
    }
    fn shaft_type(&self, p: [i32; 3], state: u32) -> u32 {
        self.cells.shaft_type(p, state)
    }
    fn door(&self, state: u32) -> u32 {
        self.cells.door(state)
    }
    fn destroy(&mut self, p: [i32; 3], landing: u32) -> bool {
        self.cells.destroy(p, landing)
    }
    fn set(&mut self, p: [i32; 3], state: u32) -> bool {
        self.cells.set(p, state)
    }
    fn drop_block(&mut self, p: [i32; 3], state: u32) {
        self.dropped.push((p, state));
    }
}

/// What a destination cell holds before a moving block lands there, read once.
struct Dest {
    free: bool,
    unbreakable: bool,
    water_source: bool,
}

/// The world a structure lands in, cell by cell (what [`land_blocks`] asks of it).
trait Landing {
    /// Whether `state` is brittle (`BlockMovementChecks.isBrittle`).
    fn brittle(&self, state: u32) -> bool;
    fn cell(&self, p: [i32; 3]) -> Dest;
    /// Whether `state` has no collision shape at `p` and the block there has one.
    fn gives_way(&self, p: [i32; 3], state: u32) -> bool;
    /// `state.updateShape` from each side, against the blocks around `p`.
    fn fit(&mut self, p: [i32; 3], state: u32) -> u32;
    /// Set waterlogging from the destination snapshot without reading the world.
    fn with_waterlogged(&self, state: u32, water: bool) -> u32;
    /// `if (AllBlocks.SHAFT.has(state)) state = ShaftBlock.pickCorrectShaftType(..)`: Create's
    /// shaft landing in front of a steam engine lands as a powered shaft.
    fn shaft_type(&self, _p: [i32; 3], state: u32) -> u32 {
        state
    }
    /// `state.hasProperty(SlidingDoorBlock.VISIBLE)`: a door lands unpowered, its block shown
    /// when closed.
    fn door(&self, state: u32) -> u32 {
        state
    }
    /// `Level.destroyBlock(p, true)` for `landing` to take its place; false when the block was
    /// not broken.
    fn destroy(&mut self, p: [i32; 3], landing: u32) -> bool;
    /// `Level.setBlock(p, state, flags)`; false when nothing was placed.
    fn set(&mut self, p: [i32; 3], state: u32) -> bool;
    /// The moving block dropped as an item at `p`.
    fn drop_block(&mut self, p: [i32; 3], state: u32);
}

/// The sturdy blocks, then the brittle ones, each landing in its cell or dropping; the cells
/// written.
fn land_blocks(
    world: &mut impl Landing,
    blocks: &[([i32; 3], u32)],
) -> std::collections::HashSet<[i32; 3]> {
    let mut written = std::collections::HashSet::new();
    for brittles in [false, true] {
        for &(p, state) in blocks {
            if world.brittle(state) != brittles {
                continue;
            }
            let state = if brittles { state } else { world.fit(p, state) };
            let dest = world.cell(p);
            if !dest.free
                && (dest.unbreakable || world.gives_way(p, state) || !world.destroy(p, state))
            {
                world.drop_block(p, state);
                continue;
            }
            let placed = world.with_waterlogged(world.shaft_type(p, state), dest.water_source);
            let placed = world.door(placed);
            if world.set(p, placed) {
                written.insert(p);
            } else {
                world.drop_block(p, state);
            }
        }
    }
    written
}

/// Sliding door `state` as it lands; None for any other block.
fn landed_door(host: &dyn Host, state: BlockState) -> Option<BlockState> {
    let facts = host.block_states();
    state.property(&facts, "visible").ok()??;
    let open = state.property(&facts, "open").ok()?? == "true";
    let visible = if open { "false" } else { "true" };
    let state = state.with(&facts, "visible", visible).ok()?;
    state.with(&facts, "powered", "false").ok()
}

/// A level a structure lands in and the flags it places with.
struct Cells<'a, 'b> {
    lv: &'a mut ServerLevel<'b>,
    flags: BlockUpdateFlags,
}

impl Landing for Cells<'_, '_> {
    fn brittle(&self, state: u32) -> bool {
        brittle_state(&*self.lv.host, state)
    }

    fn cell(&self, p: [i32; 3]) -> Dest {
        let Some(s) = self.lv.block_state(p) else {
            return Dest {
                free: false,
                unbreakable: false,
                water_source: false,
            };
        };
        let text = self.lv.host.block_state_string(s);
        let name = text.as_deref().map(|t| states::split(t).0);
        let free = is_passable_name(name);
        let unbreakable = !free && unbreakable(&*self.lv.host, s);
        Dest {
            free,
            unbreakable,
            water_source: super::server::is_water_source(&*self.lv.host, s),
        }
    }

    fn gives_way(&self, p: [i32; 3], state: u32) -> bool {
        let bare = |s| no_collision(&*self.lv.host, self.lv.level, p, s);
        unnum(state).is_some_and(bare) && !self.lv.block_state(p).is_some_and(bare)
    }

    fn fit(&mut self, p: [i32; 3], state: u32) -> u32 {
        let Some(s) = unnum(state) else {
            return state;
        };
        self.lv
            .level
            .update_from_neighbour_shapes(&mut *self.lv.host, p, s)
            .map_or(state, num)
    }

    fn with_waterlogged(&self, state: u32, water: bool) -> u32 {
        let Some(s) = unnum(state) else {
            return state;
        };
        num(super::server::with_waterlogged(&*self.lv.host, s, water))
    }

    /// Only Create's own shaft (`AllBlocks.SHAFT.has`): another mod's shaft acting as it lands
    /// as itself. A structure an older version saved can still hold a powered shaft, which
    /// lands as the shaft [`captured`] makes it.
    fn shaft_type(&self, p: [i32; 3], state: u32) -> u32 {
        let Some(s) = unnum(state).map(|s| captured(&*self.lv.host, s)) else {
            return state;
        };
        let state = num(s);
        if s.block() != states::key(Block::Shaft) {
            return state;
        }
        let Some(axis) = create_info(state).and_then(|(_, info)| info.axis) else {
            return state;
        };
        let dim = self.lv.dim;
        let powered = with_world(|w| {
            crate::glue::transmission::goes_powered(s, p, axis, |q| w.engine_at(dim, q))
        })
        .unwrap_or(false);
        if !powered {
            return state;
        }
        num(as_block(&*self.lv.host, s, Block::PoweredShaft))
    }

    fn door(&self, state: u32) -> u32 {
        unnum(state)
            .and_then(|s| landed_door(&*self.lv.host, s))
            .map_or(state, num)
    }

    /// The engine hears now that a Create block went, as of one that lands ([`Self::set`]).
    fn destroy(&mut self, p: [i32; 3], landing: u32) -> bool {
        let held = match (self.lv.block_state(p), unnum(landing)) {
            (Some(old), Some(new)) => {
                let again = landed_on::stands_again(&*self.lv.host, old, new);
                landed_on::take(self.lv, p, again)
            }
            _ => None,
        };
        let drops = !config::rules().no_drop_when_contraption_replace_blocks;
        let gone = if self.lv.create_block(p).is_none() {
            self.lv.destroy_block(p, drops)
        } else {
            let old = self.lv.block(p);
            let gone =
                crate::glue::kinetics::write_now(self.lv, p, |lv| lv.destroy_block(p, drops));
            if gone {
                crate::glue::broken_for_landing(self.lv, p, old);
            }
            gone
        };
        match held {
            Some(held) if gone => held.drop(self.lv, p),
            Some(held) => held.put_back(self.lv, p),
            None => {}
        }
        gone
    }

    /// The engine hears of a Create block now: what it brings is given back, and saved, before
    /// the notice comes.
    fn set(&mut self, p: [i32; 3], state: u32) -> bool {
        let flags = self.flags;
        if create_info(state).is_none() && !crate::glue::kinetics::was_written_now(self.lv.dim, p) {
            return self.lv.set_num(p, state, flags);
        }
        crate::glue::kinetics::write_now(self.lv, p, |lv| lv.set_num(p, state, flags))
    }

    fn drop_block(&mut self, p: [i32; 3], state: u32) {
        if let Some(state) = unnum(state) {
            self.lv.drop_block(p, state);
        }
    }
}

type Cell = ([i32; 3], u32);

fn preflight_writes<S: Eq>(
    targets: impl IntoIterator<Item = ([i32; 3], S)>,
    (min_y, height): (i32, i32),
    mut is_loaded: impl FnMut([i32; 3]) -> bool,
    mut state_at: impl FnMut([i32; 3]) -> Option<S>,
) -> bool {
    let Some(max_y) = min_y.checked_add(height) else {
        return false;
    };
    let mut seen = HashSet::new();
    targets.into_iter().all(|(p, target)| {
        p[1] >= min_y
            && p[1] < max_y
            && is_loaded(p)
            && seen.insert(p)
            && state_at(p).is_some_and(|live| live != target)
    })
}

/// For a structure not yet started: whether its block at `local` (offsets from `anchor`) is a
/// breaker that can break the block at `cell`, as `breaker_clears` once it runs.
fn breaker_at(
    lv: &ServerLevel<'_>,
    blocks: &[([i32; 3], u32)],
    anchor: [i32; 3],
    local: [i32; 3],
    cell: [i32; 3],
) -> Option<bool> {
    use create_engine::actors::{Actor, Carried, Kind};
    let (_, state) = blocks.iter().find(|(o, _)| *o == local)?;
    let (block, info) = create_info(*state)?;
    let (kind, facing) = (Kind::of(block)?, info.facing?);
    let one = Carried {
        actors: vec![Actor::new(local, kind, facing, 0)],
        ..Carried::default()
    };
    actors::breaker_clears(lv, anchor, &one, local, cell)
}

/// `ContraptionCollider.isCollidingWithWorld` before a structure of `blocks` (offsets from
/// `anchor`) starts going `dir`: a cell its leading blocks would enter is unloaded, or holds a
/// block it can't pass that none of its breakers there can break. Cocoa never stops it.
pub(super) fn collides_at_start(
    lv: &ServerLevel<'_>,
    anchor: [i32; 3],
    dir: Dir,
    blocks: &[([i32; 3], u32)],
) -> bool {
    use create_engine::piston::{colliders, start_cells};
    start_cells(anchor, dir, &colliders(blocks, dir))
        .into_iter()
        .any(|met| blocked_at_start(lv, anchor, blocks, met, dir))
}

/// [`collides_at_start`] for a cell it would enter and the offset of the block that would.
fn blocked_at_start(
    lv: &ServerLevel<'_>,
    anchor: [i32; 3],
    blocks: &[([i32; 3], u32)],
    met: ([i32; 3], [i32; 3]),
    dir: Dir,
) -> bool {
    create_engine::piston::stopped(lv, met, dir, || {
        breaker_at(lv, blocks, anchor, met.1, met.0)
    })
}

pub(crate) fn preflight_cells(
    lv: &ServerLevel<'_>,
    cells: impl IntoIterator<Item = [i32; 3]>,
) -> Option<BlockState> {
    let air = lv.host.block_state_id("minecraft:air")?;
    let range = lv.level.height(&*lv.host)?;
    preflight_writes(
        cells.into_iter().map(|p| (p, air)),
        range,
        |p| lv.is_loaded(p),
        |p| lv.block_state(p),
    )
    .then_some(air)
}

pub(super) fn preflight_targets(
    lv: &ServerLevel<'_>,
    cells: &[([i32; 3], bool)],
) -> Option<(BlockState, Option<BlockState>)> {
    let air = lv.host.block_state_id("minecraft:air")?;
    let water = if cells.iter().any(|&(_, wet)| wet) {
        Some(lv.host.block_state_id("minecraft:water")?)
    } else {
        None
    };
    let range = lv.level.height(&*lv.host)?;
    preflight_writes(
        cells
            .iter()
            .map(|&(p, wet)| (p, if wet { water.unwrap_or(air) } else { air })),
        range,
        |p| lv.is_loaded(p),
        |p| lv.block_state(p),
    )
    .then_some((air, water))
}

/// Takes `blocks` (offsets from `base`) out of the world (`removeBlocksFromWorld`), except the
/// world positions in `standing`, which stay and count as refused.
fn take_blocks(
    lv: &mut ServerLevel<'_>,
    base: [i32; 3],
    blocks: &[Cell],
    air: BlockState,
    standing: &HashSet<[i32; 3]>,
) -> HashSet<[i32; 3]> {
    let cells: Vec<Cell> = blocks.iter().map(|(o, s)| (add(base, *o), *s)).collect();
    remove_cells(lv, &cells, air, standing)
}

/// `removeBlocksFromWorld` for blocks at world positions: brittle ones first, each left as air
/// or its water with no drops and no neighbour updates (nothing hanging on them breaks off), then their
/// neighbours hear of it, and a tank over one reads its boiler's heat again. The cells in
/// `standing` are not touched and count as refused.
pub(crate) fn remove_cells(
    lv: &mut ServerLevel<'_>,
    cells: &[Cell],
    air: BlockState,
    standing: &HashSet<[i32; 3]>,
) -> HashSet<[i32; 3]> {
    remove_cells_leaving(lv, cells, standing, |lv, p, _| emptied_at(lv, p, air))
}

/// What a structure leaves at `p`: the water a waterlogged block stood in, or `air`.
pub(crate) fn emptied_at(lv: &ServerLevel<'_>, p: [i32; 3], air: BlockState) -> BlockState {
    lv.block_state(p).map_or(air, |s| emptied(lv, s, air))
}

/// What a structure leaves in place of `state`.
pub(crate) fn emptied(lv: &ServerLevel<'_>, state: BlockState, air: BlockState) -> BlockState {
    let states = lv.host.block_states();
    let wet = state.property(&states, "waterlogged");
    matches!(wet, Ok(Some(v)) if v == "true")
        .then(|| lv.host.block_state_id("minecraft:water"))
        .flatten()
        .unwrap_or(air)
}

/// The flags of `removeBlocksFromWorld`. Create's `UPDATE_IMMEDIATE` has no API flag
/// (API_GAPS.md).
fn taking() -> BlockUpdateFlags {
    BlockUpdateFlags::MOVE_BY_PISTON
        | BlockUpdateFlags::SUPPRESS_DROPS
        | BlockUpdateFlags::KNOWN_SHAPE
        | BlockUpdateFlags::CLIENTS
}

/// Whether a write with `flags` is a structure taking the block: its block entity left before
/// (`removeBlockEntity`), so nothing of it is destroyed (`SmartBlockEntity.destroy`).
pub(crate) fn takes(flags: BlockUpdateFlags) -> bool {
    flags.contains(taking())
}

/// [`remove_cells`], each cell left as `left` says of it and the block taken.
fn remove_cells_leaving(
    lv: &mut ServerLevel<'_>,
    cells: &[Cell],
    standing: &HashSet<[i32; 3]>,
    left: impl Fn(&ServerLevel<'_>, [i32; 3], u32) -> BlockState,
) -> HashSet<[i32; 3]> {
    let flags = taking();
    let brittle: Vec<bool> = cells
        .iter()
        .map(|&(_, state)| brittle_state(&*lv.host, state))
        .collect();
    let left: HashMap<[i32; 3], BlockState> = cells
        .iter()
        .map(|&(p, state)| (p, left(lv, p, state)))
        .collect();
    let refused = remove_cells_with(
        cells,
        &brittle,
        standing,
        |p| lv.set_state(p, left[&p], flags),
        |p| {
            crate::create_log!(
                "[create] refused removing block at {p:?} during contraption assembly"
            )
        },
    );
    if refused.len() != cells.len() {
        let taken: Vec<[i32; 3]> = cells
            .iter()
            .map(|&(p, _)| p)
            .filter(|p| !refused.contains(p))
            .collect();
        log::touch(lv.dim, taken.iter().copied());
        for p in &taken {
            lv.update_signal_neighbors(*p);
        }
        crate::glue::chain_drives::cells_taken(lv, taken.iter().copied());
        crate::glue::fluids::pipes::cells_taken_under_tanks(lv, taken);
    }
    refused
}

pub(super) fn remove_cells_with(
    cells: &[Cell],
    brittle: &[bool],
    standing: &HashSet<[i32; 3]>,
    mut set: impl FnMut([i32; 3]) -> bool,
    mut on_refused: impl FnMut([i32; 3]),
) -> HashSet<[i32; 3]> {
    let mut refused = HashSet::new();
    for brittles in [true, false] {
        for (&(p, _), &is_brittle) in cells.iter().zip(brittle) {
            if standing.contains(&p) {
                refused.insert(p);
            } else if is_brittle == brittles && !set(p) {
                on_refused(p);
                refused.insert(p);
            }
        }
    }
    refused
}

pub(super) fn drop_refused(
    origin: [i32; 3],
    refused: &HashSet<[i32; 3]>,
    blocks: &mut Vec<Cell>,
    carried: Option<&mut create_engine::actors::Carried>,
) -> actors::RefusedSettings {
    let mut settings = actors::RefusedSettings::default();
    if refused.is_empty() {
        return settings;
    }
    blocks.retain(|(o, _)| !refused.contains(&add(origin, *o)));
    if let Some(carried) = carried {
        let refused_at = |o: [i32; 3]| refused.contains(&add(origin, o));
        let (pruned, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut carried.rollers)
            .into_iter()
            .partition(|(o, _)| refused_at(*o));
        carried.rollers = kept;
        settings.rollers = pruned
            .into_iter()
            .map(|(o, r)| (add(origin, o), r))
            .collect();
        carried.actors.retain(|a| !refused_at(a.local));
        let (pruned, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut carried.controls)
            .into_iter()
            .partition(|(o, _)| refused_at(*o));
        carried.controls = kept;
        settings.controls = pruned
            .into_iter()
            .map(|(o, c)| (add(origin, o), c))
            .collect();
        if !settings.controls.is_empty() {
            for a in &mut carried.actors {
                a.disabled = false;
            }
            let controls: Vec<_> = carried.controls.iter().map(|c| c.1.clone()).collect();
            create_engine::actors::start_moving(carried, &controls);
        }
    }
    settings
}

pub(super) fn drop_refused_for(
    lv: &mut ServerLevel<'_>,
    key: [i32; 3],
    origin: [i32; 3],
    refused: &HashSet<[i32; 3]>,
    taken_parts: &actors::TakenParts,
    blocks: &mut Vec<Cell>,
    carried: &mut create_engine::actors::Carried,
) {
    if refused.is_empty() {
        return;
    }
    let settings = drop_refused(origin, refused, blocks, Some(carried));
    actors::return_refused_cargo(lv, key, origin, blocks, taken_parts, refused);
    actors::return_refused_settings(lv, settings);
}

fn sail_facing(name: &str, props: &[(String, String)]) -> Option<Dir> {
    let sail =
        name == "create:sail_frame" || (name.starts_with("create:") && name.ends_with("_sail"));
    sail.then(|| prop(props, "facing").and_then(dir_of))
        .flatten()
}

/// `BearingContraption.addBlock`: whether the block `state` at `p` counts as a sail
/// (`create:windmill_sails`), a copycat panel by its material (`getSailBlock`).
fn is_sail(lv: &ServerLevel<'_>, p: [i32; 3], state: BlockState) -> bool {
    let sail = if state.block() == states::key(Block::CopycatPanel) {
        crate::glue::copycat::material_at(lv.dim, p)
    } else {
        Some(state)
    };
    sail.is_some_and(|s| in_tag(&*lv.host, s, "create:windmill_sails"))
}

/// How many of the cells `refused`, which stayed standing, are sails.
pub(super) fn sails_standing(lv: &ServerLevel<'_>, refused: &HashSet<[i32; 3]>) -> u32 {
    let sails = refused
        .iter()
        .filter(|p| lv.block_state(**p).is_some_and(|s| is_sail(lv, **p, s)));
    sails.count() as u32
}

/// What the game says of `state` where it stands at `p`, as `BlockMovementChecks` asks it
/// (`BlockMovementChecksImpl`'s fallbacks).
pub(crate) fn server_facts(lv: &ServerLevel<'_>, p: [i32; 3], state: BlockState) -> Facts {
    let block = states::id(state).and_then(create_info).map(|(b, _)| b);
    let running = with_world(|w| block.and_then(|b| w.dims[lv.dim].assembled(b, p))).flatten();
    Facts {
        holding_hinge: hinge::facing_at(lv.dim, p).is_some(),
        ..facts(&*lv.host, lv.level, p, state, running)
    }
}

/// [`server_facts`] in a level of either side, with what the server says of its running.
fn facts(
    host: &dyn Host,
    level: LevelRef,
    p: [i32; 3],
    state: BlockState,
    running: Option<bool>,
) -> Facts {
    let states = host.block_states();
    Facts {
        destroy_speed: states.destroy_speed(state),
        push_reaction: states
            .piston_push_reaction(state)
            .ok()
            .flatten()
            .map(push_reaction),
        collision_empty: no_collision(host, level, p, state),
        replaceable: states.replaceable(state) == Some(true),
        tags: Tags {
            brittle: in_tag(host, state, "create:brittle"),
            movable_empty_collider: in_tag(host, state, "create:movable_empty_collider"),
            non_movable: in_tag(host, state, "create:non_movable"),
            relocation_not_supported: host.tags().block_in_tag(
                state.block(),
                crate::platform::tags::c::blocks::RELOCATION_NOT_SUPPORTED,
            ) == Some(true),
        },
        running,
        holding_hinge: false,
    }
}

/// `state.getCollisionShape(world, p).isEmpty()`; false where the shape can't be read.
pub(super) fn no_collision(
    host: &dyn Host,
    level: LevelRef,
    p: [i32; 3],
    state: BlockState,
) -> bool {
    level
        .visit_block_shape(
            host,
            state,
            p,
            crate::platform::BlockShapeKind::Collision,
            &mut |_| std::ops::ControlFlow::Break(()),
        )
        .is_some_and(|walk| walk.is_continue())
}

/// The game's `PushReaction` as the engine's.
fn push_reaction(reaction: crate::platform::PushReaction) -> PushReaction {
    match reaction {
        crate::platform::PushReaction::PushPull => PushReaction::Normal,
        crate::platform::PushReaction::Push => PushReaction::PushOnly,
        crate::platform::PushReaction::Popped => PushReaction::Destroy,
        crate::platform::PushReaction::Immoveable => PushReaction::Block,
        crate::platform::PushReaction::IgnoreEntity => PushReaction::Ignore,
    }
}

/// `state` as a structure takes it (`Contraption.capture`): a powered shaft as a shaft.
pub(crate) fn captured(host: &dyn Host, state: BlockState) -> BlockState {
    let Some((block, _)) = states::id(state).and_then(create_info) else {
        return state;
    };
    let taken = create_engine::contraption::captured(block);
    if taken == block {
        return state;
    }
    as_block(host, state, taken)
}

/// `block` with the properties of `state` (`BlockHelper.copyProperties`), for a block with the
/// same ones; `state` when there is no such state.
fn as_block(host: &dyn Host, state: BlockState, block: Block) -> BlockState {
    let Some((_, props)) = state_name_props(host, state) else {
        return state;
    };
    let props: Vec<(&str, &str)> = props.iter().map(|(k, v)| (&**k, &**v)).collect();
    state_with(host, &format!("create:{}", block.name()), &props)
        .and_then(unnum)
        .unwrap_or(state)
}

/// What a structure search finds at `p` (`contraption_found`): None for air and fluids; what
/// needn't move (`BlockMovementChecks.isMovementNecessary`: a block with no collision shape) is
/// found, for a piston to ask whether it may move, and skipped where it stands; a block Create
/// can't move (`isMovementAllowed`) is unmovable; block entities ride with what they hold
/// (`actors::carry_storage`).
pub fn found(lv: &ServerLevel<'_>, p: [i32; 3]) -> Option<Found> {
    let state = lv.block_state(p)?;
    let (name, props) = name_props(&*lv.host, num(state))?;
    if is_passable_name(Some(&name)) {
        return None;
    }
    let class = class_name(state, &name);
    let facts = server_facts(lv, p, state);
    let sail_facing = sail_facing(&name, &props);
    let sticker = sticker_facing(lv, p, &name, &props);
    let chassis = chassis::chassis_of(&name, &props, || chassis::range_at(lv.dim, p));
    let pulley = ropes::part_of(state.block());
    let part = poles::encased_axis(&*lv.host, state)
        .map(Part::Pole)
        .or_else(|| movement_checks::part(&name, &props))
        .or_else(|| crate::glue::trains::bogeys::part(&name, &props));
    Some(Found {
        state: num(captured(&*lv.host, state)),
        sail: is_sail(lv, p, state),
        sail_facing,
        sticky: match name.as_str() {
            "minecraft:slime_block" => Some(Sticky::Slime),
            "minecraft:honey_block" => Some(Sticky::Honey),
            _ => None,
        },
        glued: actors::glued_at(lv.dim, p),
        sticker,
        necessary: movement_checks::necessary(&name, &props, &facts),
        movable: movement_checks::allowed(class, &props, &facts, &config::rules()),
        push_only: facts.push_reaction == Some(PushReaction::PushOnly),
        chassis,
        attached: movement_checks::attached(class, &props)
            | addon::attached(&name, &props)
            | joined_sides(lv.dim, p, &name, state),
        unsupportive: unsupportive(state, &name, &props, || facts.tags.brittle),
        brittle: movement_checks::brittle(class, &props, || facts.tags.brittle),
        carpet: movement_checks::wool_carpet(&name),
        belt: create_info(num(state)).and_then(|(_, i)| i.belt),
        pulley,
        part,
    })
}

/// What `gather` finds, with the sails of the windmills on it: each running one comes apart first
/// (`Contraption.moveBlock`), and assembles again where it lands or, on a structure that didn't
/// go, where it stands. `cells` are the blocks found.
pub(crate) fn gather_with_windmills<T>(
    lv: &mut ServerLevel<'_>,
    gather: impl Fn(&ServerLevel<'_>) -> Result<T, Refused>,
    cells: impl Fn(&T) -> Vec<[i32; 3]>,
) -> Result<T, Refused> {
    loop {
        let found = gather(lv)?;
        let running = with_world(|w| {
            let turning = &w.dims[lv.dim].windmills;
            let mut cells = cells(&found);
            cells.retain(|p| {
                let on_it = turning.get(p);
                on_it.is_some_and(|m| m.kind == create_engine::world::BearingKind::Windmill)
            });
            cells
        });
        let running = running.unwrap_or_default();
        let mut apart = false;
        for pos in running {
            apart |= bearings::disassemble_for_movement(lv, pos);
        }
        if !apart {
            return Ok(found);
        }
    }
}

/// What a client reads of [`found`] for its outlines: whether the block at `p` must move, is brittle,
/// what it hangs on to and the faces that push nothing.
pub(super) fn shown(host: &dyn Host, level: LevelRef, p: [i32; 3]) -> Option<Found> {
    let state = level.block_state(host, p)?;
    let (name, props) = name_props(host, num(state))?;
    if is_passable_name(Some(&name)) {
        return None;
    }
    let facts = facts(host, level, p, state, None);
    let class = class_name(state, &name);
    Some(Found {
        state: num(state),
        sail_facing: sail_facing(&name, &props),
        necessary: movement_checks::necessary(&name, &props, &facts),
        attached: movement_checks::attached(class, &props) | addon::attached(&name, &props),
        unsupportive: unsupportive(state, &name, &props, || facts.tags.brittle),
        brittle: movement_checks::brittle(class, &props, || facts.tags.brittle),
        ..Found::default()
    })
}

/// The name `BlockMovementChecks`' class rules read for the block of `state` named `name`.
/// Another mod's harvester, plough or roller is an `AttachedActorBlock`, its whistle is a
/// `WhistleBlock` and its rope pulley is a `RopePulleyBlock`, as upstream's subclasses are
/// (`instanceof`). The rules that take Create's block alone (`AllBlocks.MECHANICAL_DRILL.has` in
/// `isNotSupportiveFallback`) read its own name, so another mod's drill pushes what it faces, as
/// upstream. Only Create's own roller is exempt (`AllBlocks.MECHANICAL_ROLLER.has`), so another
/// mod's roller reads as a harvester here.
pub(crate) fn class_name(state: BlockState, name: &str) -> &str {
    match states::aliased(state) {
        Some(Block::MechanicalHarvester | Block::MechanicalRoller) => "create:mechanical_harvester",
        Some(Block::MechanicalPlough) => "create:mechanical_plough",
        Some(Block::SteamWhistle) => "create:steam_whistle",
        Some(Block::RopePulley) => "create:rope_pulley",
        _ => name,
    }
}

/// `BlockMovementChecks.isNotSupportive`: the faces of the block of `state` that push nothing in
/// front of them, a `Dir::bit` each, those another mod registered too. `brittle` is whether it is
/// in `create:brittle`.
pub(crate) fn unsupportive(
    state: BlockState,
    name: &str,
    props: &[(String, String)],
    brittle: impl FnOnce() -> bool,
) -> u8 {
    movement_checks::unsupportive(class_name(state, name), props, brittle)
        | addon::unsupportive(name, props)
}

/// An extended sticker's facing (`StickerBlock.EXTENDED`): the block it takes, unless that
/// pushes nothing toward it (`Contraption.moveBlock`).
pub(crate) fn sticker_facing(
    lv: &ServerLevel<'_>,
    p: [i32; 3],
    name: &str,
    props: &[(String, String)],
) -> Option<Dir> {
    (name == "create:sticker" && flag(props, "extended"))
        .then(|| prop(props, "facing").and_then(dir_of))
        .flatten()
        .filter(|f| !pushes_nothing_toward(lv, add(p, f.offset()), f.opposite()))
}

/// `BlockMovementChecks.isNotSupportive` for the block at `p` toward `facing`: its own faces, or
/// a sail's flat sides.
pub(crate) fn pushes_nothing_toward(lv: &ServerLevel<'_>, p: [i32; 3], facing: Dir) -> bool {
    let Some(state) = lv.block_state(p) else {
        return false;
    };
    name_props(&*lv.host, num(state)).is_some_and(|(name, props)| {
        unsupportive(state, &name, &props, || {
            in_tag(&*lv.host, state, "create:brittle")
        }) & facing.bit()
            != 0
            || sail_facing(&name, &props).is_some_and(|d| d.axis() == facing.axis())
    })
}

/// `BlockMovementChecksImpl.isBlockAttachedTowardsFallback` for fluid tanks, creative ones too
/// (`CreativeFluidTankBlock` is a `FluidTankBlock`), and item vaults
/// (`ConnectivityHandler.isConnected`): the sides where the block beside is part of the same
/// tank or vault, a `Dir::bit` each.
pub(crate) fn joined_sides(dim: usize, p: [i32; 3], name: &str, state: BlockState) -> u8 {
    let alias = states::aliased(state);
    let tank = matches!(name, "create:fluid_tank" | "create:creative_fluid_tank")
        || alias == Some(Block::FluidTank);
    if !tank && name != "create:item_vault" && alias != Some(Block::ItemVault) {
        return 0;
    }
    with_world(|w| {
        let d = &w.dims[dim];
        let of = |q: [i32; 3]| {
            if tank {
                let part = d.tanks.parts.get(&q);
                part.or_else(|| d.creative_tanks.parts.get(&q))
                    .map(|part| part.controller)
            } else {
                d.vaults.controller_of(q)
            }
        };
        let Some(own) = of(p) else {
            return 0;
        };
        Dir::ALL.into_iter().fold(0, |acc, dir| {
            if of(add(p, dir.offset())) == Some(own) {
                acc | dir.bit()
            } else {
                acc
            }
        })
    })
    .unwrap_or(0)
}

/// `SuperGlueEntity.isSideSticky` for the block `name` with `props`: its sides already
/// sticky, a `Dir::bit` each.
fn sticky_sides(name: &str, props: &[(String, String)]) -> u8 {
    let facing = || prop(props, "facing").and_then(dir_of).map_or(0, Dir::bit);
    match name {
        "minecraft:slime_block" | "minecraft:honey_block" => 0x3f,
        "create:sticky_mechanical_piston"
        | "create:sticker"
        | "create:gantry_carriage"
        | "create:mechanical_bearing"
        | "create:windmill_bearing"
        | "create:clockwork_bearing" => facing(),
        "create:cart_assembler" => Dir::Up.bit(),
        "create:linear_chassis" | "create:secondary_linear_chassis" => {
            let (top, bottom) = match prop(props, "axis").unwrap_or("y") {
                "x" => (Dir::East, Dir::West),
                "z" => (Dir::South, Dir::North),
                _ => (Dir::Up, Dir::Down),
            };
            (if flag(props, "sticky_top") {
                top.bit()
            } else {
                0
            }) | (if flag(props, "sticky_bottom") {
                bottom.bit()
            } else {
                0
            })
        }
        _ => 0,
    }
}

/// A block state turned `quarter`° about `axis` (`StructureTransform.apply`): its `facing` or
/// `axis` turned with it (`rotateFacing`: `getClockWise(axis)`, `rotation.ordinal()` times; a
/// belt by `BeltBlock.transform`, what hangs on a face by
/// [`create_engine::contraption::turned_face`]), its sides and what it says of its axis' ends; a
/// half turn about a level axis flips slabs and top or bottom halves. About the vertical it is the
/// block's own `rotate`, [`create_engine::schematic::rotate_state`]. A state that has no such turned
/// form stays as it was.
pub(crate) fn turned_state(host: &dyn Host, state: u32, quarter: i32, axis: Axis) -> u32 {
    let turns = create_engine::contraption::clockwise_turns(quarter);
    if turns == 0 {
        return state;
    }
    let Some((name, mut props)) = name_props(host, state) else {
        return state;
    };
    if axis == Axis::Y {
        // `ITransformableBlock.transform` about the vertical is each block's own `rotate`.
        let mut turned: std::collections::BTreeMap<String, String> =
            props.iter().cloned().collect();
        let quarters = create_engine::schematic::Rotation::ALL[usize::from(turns % 4)];
        create_engine::schematic::rotate_state(&name, &mut turned, quarters);
        let p: Vec<(&str, &str)> = turned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        return state_with(host, &name, &p).unwrap_or(state);
    }
    let turn_dir = |d: Dir| (0..turns).fold(d, |d, _| create_engine::wrench::clockwise(d, axis));
    let axis_name = |a: Axis| match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    };
    let old_axis = prop(&props, "axis").map(|a| axis_of(Some(a)));
    let positive_end = |a: Axis| match a {
        Axis::X => Dir::East,
        Axis::Y => Dir::Up,
        Axis::Z => Dir::South,
    };
    let turned_axis = old_axis.map(|a| turn_dir(positive_end(a)).axis());
    // Create's vault has no `facing`: it is the template's, which points nowhere.
    let vault = create_info(state).is_some_and(|(b, _)| b == Block::ItemVault);
    let mut changed = Vec::<(String, String)>::new();
    if let Some((_, info)) = create_info(state)
        && let Some(belt) = info.belt
    {
        // `BeltBlock.transform`: its slope and ends turn with its facing.
        let t = belt.turned(axis, turns);
        changed.push(("facing".into(), dir_name(t.facing).into()));
        changed.push(("slope".into(), t.slope.name().into()));
        changed.push(("part".into(), t.part.name().into()));
    } else if let Some(face) = prop(&props, "face").and_then(create_engine::steam::Face::read)
        && let Some(facing) = prop(&props, "facing").and_then(dir_of)
    {
        let (face, facing) = create_engine::contraption::turned_face(face, facing, axis, turns);
        changed.push(("face".into(), face.name().into()));
        changed.push(("facing".into(), dir_name(facing).into()));
    } else if let Some(d) = prop(&props, "facing").and_then(dir_of).filter(|_| !vault) {
        changed.push(("facing".into(), dir_name(turn_dir(d)).into()));
        // `DirectionalAxisKineticBlock.transform`: its shaft turns with it.
        if turns % 2 == 1
            && turn_dir(d).axis() == axis
            && let Some(first) = prop(&props, "axis_along_first")
        {
            changed.push(("axis_along_first".into(), (first != "true").to_string()));
        }
    } else if let Some(a) = turned_axis {
        changed.push(("axis".into(), axis_name(a).into()));
    }
    // Sides named for directions (fences, walls, panes, vines, glass, chassis glue under
    // their own names below): each takes the value of the side turned into its place.
    let sides: Vec<(Dir, String)> = props
        .iter()
        .filter_map(|(k, v)| dir_of(k).map(|d| (d, v.clone())))
        .collect();
    if !sides.is_empty()
        && sides
            .iter()
            .all(|(d, _)| sides.iter().any(|(e, _)| *e == turn_dir(*d)))
    {
        for (d, v) in &sides {
            changed.push((dir_name(turn_dir(*d)).into(), v.clone()));
        }
    }
    if turns == 2 {
        let flip = |v: &str| match v {
            "top" => Some("bottom"),
            "bottom" => Some("top"),
            _ => None,
        };
        for key in ["type", "half"] {
            if let Some(f) = prop(&props, key).and_then(flip) {
                changed.push((key.into(), f.into()));
            }
        }
    }
    // `RadialChassisBlock.transform`: the glued sides go where they turn.
    if name == "create:radial_chassis"
        && let (Some(from), Some(to)) = (old_axis, turned_axis)
    {
        for d in Dir::ALL {
            if let Some(k) = create_engine::contraption::radial_side(to, d) {
                changed.push((k.into(), "false".into()));
            }
        }
        for d in Dir::ALL {
            let Some(k) = create_engine::contraption::radial_side(from, d) else {
                continue;
            };
            if flag(&props, k)
                && let Some(n) = create_engine::contraption::radial_side(to, turn_dir(d))
            {
                changed.push((n.into(), "true".into()));
            }
        }
    }
    // A linear chassis' glue and an encased cogwheel's shafts (`swapShaftsForRotation`).
    if let Some(from) = old_axis
        && !turn_dir(positive_end(from)).positive()
    {
        for (a, b) in [
            ("sticky_top", "sticky_bottom"),
            ("top_shaft", "bottom_shaft"),
        ] {
            if let (Some(x), Some(y)) = (prop(&props, a), prop(&props, b)) {
                changed.push((a.into(), y.to_owned()));
                changed.push((b.into(), x.to_owned()));
            }
        }
    }
    // `ChainDriveBlock.rotate`: its chain's axis turns too. A gauge has an `axis` as well, which is
    // the template's.
    if prop(&props, "part").is_some()
        && let (Some(from), Some(to)) = (old_axis, turned_axis)
        && let Some(first) = prop(&props, "axis_along_first")
    {
        use create_engine::chain::connection_axis;
        let chain = turn_dir(positive_end(connection_axis(from, first == "true")));
        let first = connection_axis(to, true) == chain.axis();
        changed.push(("axis_along_first".into(), first.to_string()));
        let other = match prop(&props, "part") {
            Some("start") => Some("end"),
            Some("end") => Some("start"),
            _ => None,
        };
        if let Some(other) = other.filter(|_| !chain.positive()) {
            changed.push(("part".into(), other.into()));
        }
    }
    if changed.is_empty() {
        return state;
    }
    for (k, v) in changed {
        set_prop(&mut props, &k, &v);
    }
    let p: Vec<(&str, &str)> = props
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    state_with(host, &name, &p).unwrap_or(state)
}

fn set_prop(props: &mut [(String, String)], key: &str, value: &str) {
    if let Some(e) = props.iter_mut().find(|(k, _)| k == key) {
        e.1 = value.to_owned();
    }
}

/// The player clicking, whether it is a fake one (a deployer's), sneaking (`isShiftKeyDown`),
/// and what their hand holds.
struct Clicker {
    player: Option<PlayerRef>,
    fake: bool,
    sneaking: bool,
    held: Option<String>,
}

fn clicker(host: &dyn ServerHost, click: &BlockClick<'_>) -> Clicker {
    let player = crate::glue::clicker(host, click);
    let fake = player.is_some_and(|p| crate::glue::is_fake(host, p));
    let sneaking = player
        .and_then(|p| p.entity().is_shift_key_down(host))
        .unwrap_or(false);
    let held = click.stack.map(|s| s.item().name(host));
    Clicker {
        player,
        fake,
        sneaking,
        held,
    }
}

/// Runs `f` in the level a click was in, and publishes what a structure took or set down.
fn in_click_level<R>(
    host: &mut dyn ServerHost,
    click: &BlockClick<'_>,
    f: impl FnOnce(&mut ServerLevel<'_>) -> R,
) -> Option<R> {
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let done = f(&mut lv);
    log::publish_landed(&mut lv);
    Some(done)
}

#[cfg(test)]
mod belt_landing;
#[cfg(test)]
mod call_tests;
#[cfg(test)]
mod carried_parts_tests;
#[cfg(test)]
mod carried_tests;
#[cfg(test)]
mod filter_tests;
#[cfg(test)]
mod glue_tests;
#[cfg(test)]
mod hinge_tests;
#[cfg(test)]
mod log_tests;
#[cfg(test)]
mod printing_tests;
#[cfg(test)]
mod removed_tests;
#[cfg(test)]
mod stacked_tests;
#[cfg(test)]
mod working_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// A level of cells: which are free, unbreakable, refuse breaking or placing, and which
    /// states are brittle or have no collision shape; mutations are logged.
    #[derive(Default)]
    struct Fake {
        brittle: HashSet<u32>,
        bare: HashSet<u32>,
        free: HashSet<[i32; 3]>,
        names: HashMap<[i32; 3], &'static str>,
        water_sources: HashSet<[i32; 3]>,
        unbreakable: HashSet<[i32; 3]>,
        keeps: HashSet<[i32; 3]>,
        refuses: HashSet<[i32; 3]>,
        fits: HashMap<u32, u32>,
        fitted: Vec<[i32; 3]>,
        log: Vec<String>,
    }

    impl Landing for Fake {
        fn brittle(&self, state: u32) -> bool {
            self.brittle.contains(&state)
        }
        fn cell(&self, p: [i32; 3]) -> Dest {
            Dest {
                free: self.free.contains(&p) || is_passable_name(self.names.get(&p).copied()),
                unbreakable: self.unbreakable.contains(&p),
                water_source: self.water_sources.contains(&p),
            }
        }
        fn gives_way(&self, _: [i32; 3], state: u32) -> bool {
            self.bare.contains(&state)
        }
        fn fit(&mut self, p: [i32; 3], state: u32) -> u32 {
            self.fitted.push(p);
            self.fits.get(&state).copied().unwrap_or(state)
        }
        fn with_waterlogged(&self, state: u32, water: bool) -> u32 {
            match super::super::server::waterlogged_value(matches!(state, DRY | WET), water) {
                Some("true") => WET,
                Some("false") => DRY,
                _ => state,
            }
        }
        fn destroy(&mut self, p: [i32; 3], _: u32) -> bool {
            self.log.push(format!("destroy {p:?}"));
            if self.keeps.contains(&p) {
                return false;
            }
            self.water_sources.remove(&p);
            true
        }
        fn set(&mut self, p: [i32; 3], state: u32) -> bool {
            self.log.push(format!("set {p:?} {state}"));
            !self.refuses.contains(&p)
        }
        fn drop_block(&mut self, p: [i32; 3], state: u32) {
            self.log.push(format!("drop {p:?} {state}"));
        }
    }

    const A: [i32; 3] = [0, 0, 0];
    const B: [i32; 3] = [1, 0, 0];

    #[test]
    fn a_damaged_saved_limit_reads_as_no_limit() {
        let read = |limit: f32| {
            let mut c = Compound::new();
            c.insert(
                SEQUENCED_LIMIT.into(),
                crate::platform::Tag::Float(limit.to_bits()),
            );
            saved_limit(&c)
        };
        for damaged in [f32::NAN, -1.0, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(read(damaged), None, "{damaged}");
        }
        assert_eq!(read(0.0), Some(0.0));
        assert_eq!(read(2.5), Some(2.5));
        assert_eq!(saved_limit(&Compound::new()), None);
    }

    fn copper_shaft(r: &mut dyn crate::platform::Registrar) {
        assert_eq!(
            states::add_alias(r, "mymod:copper_shaft", Block::Shaft),
            Ok(())
        );
    }

    /// Another mod's block acting as Create's drops its own item where it can't land, and only
    /// without one what Create's loot gives.
    #[test]
    fn another_mods_block_drops_its_own_item_before_creates_loot() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::another_mods_block_drops_its_own_item_before_creates_loot",
            || {
                const COPPER: &str = "mymod:copper_gearbox[axis=x]";
                let (mut s, world) = TestServer::with_extra_states(
                    &[],
                    &[("create:gearbox[axis=x]", 0), (COPPER, 0)],
                    |r| {
                        states::add_alias(r, "mymod:copper_gearbox", Block::Gearbox).unwrap();
                    },
                );
                with_test_world(world, || {
                    let copper = s.state(COPPER);
                    s.level().drop_block([0, 64, 0], copper);
                    // The diamond stands in for the other mod's gearbox item.
                    let own = s.stack_of("minecraft:diamond", 1).item();
                    s.block_items.push((copper.block(), own));
                    s.level().drop_block([0, 64, 0], copper);
                    let dropped: Vec<_> = s.dropped_items.iter().map(|(_, id)| &**id).collect();
                    assert_eq!(dropped, ["create:vertical_gearbox", "minecraft:diamond"]);
                });
            },
        );
    }

    /// A door's two halves drop one door, a double slab two slabs.
    #[test]
    fn a_state_of_more_or_less_than_one_item_drops_that_many() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_state_of_more_or_less_than_one_item_drops_that_many",
            || {
                const DOOR: [&str; 2] = [
                    "minecraft:oak_door[facing=east,half=lower,hinge=left,open=false,powered=false]",
                    "minecraft:oak_door[facing=east,half=upper,hinge=left,open=false,powered=false]",
                ];
                const SLAB: &str = "minecraft:oak_slab[type=double,waterlogged=false]";
                let extra = [(DOOR[0], 0), (DOOR[1], 1), (SLAB, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("minecraft:oak_door");
                    r.block_key("minecraft:oak_slab");
                });
                let item = s.stack_of("minecraft:diamond", 1).item();
                for name in [DOOR[0], SLAB] {
                    let block = s.state(name).block();
                    s.block_items.push((block, item));
                }
                with_test_world(world, || {
                    let mut counts = |name| {
                        let state = s.state(name);
                        let stacks = s.level().dropped_items([0, 64, 0], state);
                        stacks.iter().map(ItemStack::count).collect::<Vec<_>>()
                    };
                    assert_eq!(counts(DOOR[0]), [1]);
                    assert!(counts(DOOR[1]).is_empty());
                    assert_eq!(counts(SLAB), [2]);
                });
            },
        );
    }

    /// `Contraption.addBlocksToWorld`: `if (AllBlocks.SHAFT.has(state))` the shaft lands through
    /// `pickCorrectShaftType`, a powered shaft in front of a steam engine. Another mod's shaft
    /// acting as Create's lands as itself.
    #[test]
    fn a_landing_shaft_is_powered_in_front_of_an_engine_only_if_it_is_creates() {
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_landing_shaft_is_powered_in_front_of_an_engine_only_if_it_is_creates",
            || {
                const ENGINE: &str =
                    "create:steam_engine[face=wall,facing=south,waterlogged=false]";
                const POWERED: &str = "create:powered_shaft[axis=x,waterlogged=false]";
                const COPPER: &str = "mymod:copper_shaft[axis=x,oxidation=bare,waterlogged=false]";
                let extra = [(ENGINE, 0), (POWERED, 0), (COPPER, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, copper_shaft);
                with_test_world(world, || {
                    // Each engine on a south wall drives the cell two blocks south of it.
                    let engine = s.state(ENGINE);
                    for at in [[0, 64, 1], [4, 64, 1]] {
                        assert!(s.level().set_state(at, engine, update_all()));
                    }
                    let (create_at, copper_at) = ([0, 64, 3], [4, 64, 3]);
                    let (create, copper) = (s.state(SHAFT_X), s.state(COPPER));
                    let landed = put_back_blocks_with_flags(
                        &mut s.level(),
                        &[(create_at, num(create)), (copper_at, num(copper))],
                        update_all(),
                    );
                    assert_eq!(landed.len(), 2);
                    assert_eq!(s.blocks[&create_at], s.state(POWERED));
                    assert_eq!(s.blocks[&copper_at], copper);
                    // Away from an engine, Create's shaft lands as it is.
                    let away = [8, 64, 3];
                    put_back_blocks_with_flags(
                        &mut s.level(),
                        &[(away, num(create))],
                        update_all(),
                    );
                    assert_eq!(s.blocks[&away], create);
                });
            },
        );
    }

    /// `Contraption.addBlocksToWorld`: a sliding door lands unpowered, its block hidden while it
    /// is open.
    #[test]
    fn a_sliding_door_lands_shown_only_when_closed() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_sliding_door_lands_shown_only_when_closed",
            || {
                let states = crate::glue::states::tests::every_state(
                    "create:train_door",
                    &[
                        ("open", &["true", "false"]),
                        ("powered", &["true", "false"]),
                        ("visible", &["true", "false"]),
                    ],
                    &[],
                );
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |_| {});
                with_test_world(world, || {
                    for (open, shown) in [("true", "false"), ("false", "true")] {
                        let door = |powered: &str, visible: &str| {
                            format!(
                                "create:train_door[open={open},powered={powered},visible={visible}]"
                            )
                        };
                        for visible in ["true", "false"] {
                            let state = s.state(&door("true", visible));
                            let landed = landed_door(&s, state);
                            assert_eq!(landed, Some(s.state(&door("false", shown))));
                        }
                    }
                    let stone = s.state("minecraft:stone");
                    assert_eq!(landed_door(&s, stone), None);
                    let at = [0, 64, 0];
                    let state = s.state("create:train_door[open=true,powered=true,visible=true]");
                    put_back_blocks(&mut s.level(), &[(at, num(state))]);
                    let landed =
                        s.state("create:train_door[open=true,powered=false,visible=false]");
                    assert_eq!(s.blocks[&at], landed);
                });
            },
        );
    }

    /// `Contraption.capture`: the search takes a powered shaft as a shaft, its axis and
    /// waterlogging kept, and one an older version's structure still holds lands as that.
    #[test]
    fn a_powered_shaft_rides_and_lands_as_a_shaft() {
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_powered_shaft_rides_and_lands_as_a_shaft",
            || {
                const ENGINE: &str = "create:steam_engine[face=wall,facing=east,waterlogged=false]";
                const POWERED: &str = "create:powered_shaft[axis=z,waterlogged=true]";
                const POWERED_DRY: &str = "create:powered_shaft[axis=z,waterlogged=false]";
                const SHAFT: &str = "create:shaft[axis=z,waterlogged=true]";
                const SHAFT_DRY: &str = "create:shaft[axis=z,waterlogged=false]";
                let extra = [
                    (ENGINE, 0),
                    (POWERED, 0),
                    (POWERED_DRY, 1),
                    (SHAFT, 1),
                    (SHAFT_DRY, 2),
                ];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                let at = [0, 64, 0];
                s.place(at, POWERED);
                with_test_world(world, || {
                    let (powered, shaft) = (s.state(POWERED_DRY), s.state(SHAFT));
                    assert_eq!(found(&s.level(), at).unwrap().state, num(shaft));
                    let engine = s.state(ENGINE);
                    assert!(s.level().set_state([4, 64, 0], engine, update_all()));
                    let (away, front) = ([2, 64, 4], [6, 64, 0]);
                    let cells = [(away, num(powered)), (front, num(powered))];
                    put_back_blocks_with_flags(&mut s.level(), &cells, update_all());
                    assert_eq!(s.blocks[&away], s.state(SHAFT_DRY));
                    assert_eq!(s.blocks[&front], powered);
                });
            },
        );
    }

    /// `Contraption.removeBlocksFromWorld`: a heater glued to a structure without the boiler
    /// over it leaves the world, and the tank's shape is updated from below as `markAndNotifyBlock`
    /// does: the boiler reads its heat again. A cell the world refused is no change.
    #[test]
    fn a_structure_taking_the_block_under_a_boiler_makes_it_read_its_heat() {
        use crate::glue::fluids::pipes::tests::{TANK_AT, boiler_rig, build_boiler};
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::{with_test_world, with_world};
        isolated_assembly(
            "glue::contraptions::tests::a_structure_taking_the_block_under_a_boiler_makes_it_read_its_heat",
            || {
                let (mut s, world) = boiler_rig();
                with_test_world(world, || {
                    build_boiler(&mut s);
                    let (air, stone) = (s.state("minecraft:air"), s.state("minecraft:stone"));
                    let below = [TANK_AT[0], TANK_AT[1] - 1, TANK_AT[2]];
                    let cells = [(below, num(stone))];
                    s.refuse.insert(below);
                    let refused = remove_cells(&mut s.level(), &cells, air, &HashSet::new());
                    assert_eq!(refused, HashSet::from([below]));
                    assert_eq!(with_world(|w| w.take_heat_checks(0)), Some(vec![]));
                    s.refuse.clear();
                    let refused = remove_cells(&mut s.level(), &cells, air, &HashSet::new());
                    assert!(refused.is_empty());
                    assert_eq!(s.blocks[&below], air);
                    assert_eq!(
                        with_world(|w| w.take_heat_checks(0)),
                        Some(vec![(TANK_AT, 1)])
                    );
                });
            },
        );
    }

    #[test]
    fn a_carried_chassis_range_is_held_to_one_to_sixteen() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_carried_chassis_range_is_held_to_one_to_sixteen",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                with_test_world(world, || {
                    let mut lv = s.level();
                    for (carried, range) in [(0, 1), (-5, 1), (9, 9), (17, 16), (i32::MAX, 16)] {
                        let mut data = Compound::new();
                        data.insert(CARRIED_RANGE.into(), crate::platform::Tag::Int(carried));
                        Contraptions.carry_in(
                            &mut lv,
                            [1, 64, 1],
                            Block::LinearChassis,
                            &data,
                            create_engine::contraption::Transform::NONE,
                        );
                        assert_eq!(chassis::range_at(0, [1, 64, 1]), range, "{carried}");
                    }
                });
            },
        );
    }

    #[test]
    fn a_block_in_the_brittle_tag_is_brittle() {
        use crate::glue::trains::test_server::{BARREL, STONE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::a_block_in_the_brittle_tag_is_brittle",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place([0, 64, 0], STONE);
                s.place([1, 64, 0], BARREL);
                with_test_world(world, || {
                    assert!(!brittle_at(&s.level(), [0, 64, 0]));
                    s.tag_block("create:brittle", STONE);
                    assert!(brittle_at(&s.level(), [0, 64, 0]));
                    assert!(!brittle_at(&s.level(), [1, 64, 0]));
                });
            },
        );
    }

    #[test]
    fn preflight_writes_checks_height_loaded_distinct_and_state() {
        const AIR: u32 = 0;
        const WATER: u32 = 1;
        const BLOCK: u32 = 2;
        let check = |targets: &[Cell], range, unloaded, live_a, live_b| {
            preflight_writes(
                targets.iter().copied(),
                range,
                |p| unloaded != Some(p),
                |p| if p == A { live_a } else { live_b },
            )
        };
        let range = (0, 2);
        let block = Some(BLOCK);
        let mixed = [(A, AIR), (B, WATER)];
        assert!(check(&mixed, range, None, block, block));
        assert!(!check(&[([0, -1, 0], AIR)], range, None, block, block));
        assert!(!check(&[([0, 2, 0], AIR)], range, None, block, block));
        assert!(!check(&[], (i32::MAX, 1), None, block, block));
        assert!(!check(&mixed, range, Some(B), block, block));
        assert!(!check(&[(A, AIR), (A, WATER)], range, None, block, block));
        assert!(!check(&mixed, range, None, block, None));
        assert!(!check(&mixed, range, None, Some(AIR), block));
        assert!(!check(&mixed, range, None, block, Some(WATER)));
    }

    #[test]
    fn remove_cells_with_logs_and_drops_refused_cells() {
        use create_engine::actors::{Actor, Carried, Controls, Kind};

        let origin = [10, 20, 30];
        let kept = add(origin, A);
        let blocked = add(origin, B);
        let mut blocks = vec![(A, 2), (B, 1)];
        let saw_off = Controls {
            filter: Some("create:mechanical_saw".into()),
            disabled: true,
            powered: false,
        };
        let all_off = Controls {
            filter: None,
            disabled: true,
            powered: true,
        };
        let mut carried = Carried {
            actors: vec![
                Actor::new(A, Kind::Drill, Dir::Up, 0),
                Actor::new(B, Kind::Drill, Dir::Up, 1),
            ],
            controls: vec![(A, saw_off.clone()), (B, all_off.clone())],
            ..Default::default()
        };
        create_engine::actors::start_moving(&mut carried, &[saw_off.clone(), all_off.clone()]);
        assert_eq!(
            carried.disabled,
            [Some("create:mechanical_saw".into()), None]
        );
        assert!(carried.actors[0].disabled);
        let mut attempted = Vec::new();
        let mut logged = Vec::new();
        let refused = remove_cells_with(
            &[(kept, 2), (blocked, 1)],
            &[false, true],
            &HashSet::new(),
            |p| {
                attempted.push(p);
                p != blocked
            },
            |p| logged.push(p),
        );
        assert_eq!(attempted, [blocked, kept]);
        assert_eq!(logged, [blocked]);
        assert_eq!(refused, HashSet::from([blocked]));
        let settings = drop_refused(origin, &refused, &mut blocks, Some(&mut carried));
        assert_eq!(settings.controls, [(blocked, all_off)]);
        assert_eq!(blocks, [(A, 2)]);
        assert_eq!(carried.actors, [Actor::new(A, Kind::Drill, Dir::Up, 0)]);
        assert_eq!(carried.controls, [(A, saw_off)]);
        assert_eq!(carried.disabled, [Some("create:mechanical_saw".into())]);
    }

    #[test]
    fn air_and_fluids_accept_landing_without_breaking() {
        for name in [
            "minecraft:water",
            "minecraft:lava",
            "minecraft:void_air",
            "minecraft:stone",
        ] {
            let mut w = Fake {
                names: HashMap::from([(A, name)]),
                ..Fake::default()
            };
            assert_eq!(land_blocks(&mut w, &[(A, 2)]), HashSet::from([A]));
            let mut expected = Vec::new();
            if name == "minecraft:stone" {
                expected.push(format!("destroy {A:?}"));
            }
            expected.push(format!("set {A:?} 2"));
            assert_eq!(w.log, expected, "{name}");
        }
        assert!(!is_passable_name(None));
    }

    const DRY: u32 = 10;
    const WET: u32 = 11;

    #[test]
    fn landing_sets_waterlogging_from_the_original_destination() {
        for (name, source, carried, placed) in [
            ("minecraft:water", true, DRY, WET),
            ("minecraft:oak_stairs", true, DRY, WET),
            ("minecraft:air", false, WET, DRY),
            ("minecraft:lava", false, WET, DRY),
            ("minecraft:water", false, WET, DRY), // Flowing water.
            ("minecraft:water", true, 2, 2),
        ] {
            let mut w = Fake {
                names: HashMap::from([(A, name)]),
                water_sources: if source {
                    HashSet::from([A])
                } else {
                    HashSet::new()
                },
                ..Fake::default()
            };
            assert_eq!(land_blocks(&mut w, &[(A, carried)]), HashSet::from([A]));
            let mut expected = Vec::new();
            // Breaking the stairs clears the source: the new block must already be wet.
            if name == "minecraft:oak_stairs" {
                expected.push(format!("destroy {A:?}"));
            }
            expected.push(format!("set {A:?} {placed}"));
            assert_eq!(
                w.log, expected,
                "{name}, source={source}, carried={carried}"
            );
        }
    }

    #[test]
    fn sturdy_blocks_land_before_brittle_ones() {
        let mut w = Fake {
            brittle: HashSet::from([1]),
            free: HashSet::from([A, B]),
            ..Fake::default()
        };
        // The brittle block is listed first, the sturdy one it hangs on second.
        let written = land_blocks(&mut w, &[(A, 1), (B, 2)]);
        assert_eq!(w.log, vec![format!("set {B:?} 2"), format!("set {A:?} 1")]);
        assert_eq!(written, HashSet::from([A, B]));
    }

    #[test]
    fn only_sturdy_blocks_are_fitted_to_their_neighbours() {
        let mut w = Fake {
            brittle: HashSet::from([1]),
            free: HashSet::from([A, B]),
            fits: HashMap::from([(2, 3), (1, 4)]),
            ..Fake::default()
        };
        land_blocks(&mut w, &[(A, 1), (B, 2)]);
        assert_eq!(w.fitted, [B]);
        assert_eq!(w.log, vec![format!("set {B:?} 3"), format!("set {A:?} 1")]);
    }

    #[test]
    fn a_brittle_block_with_a_shape_breaks_what_is_in_its_way() {
        let mut w = Fake {
            brittle: HashSet::from([1]),
            ..Fake::default()
        };
        assert_eq!(land_blocks(&mut w, &[(A, 1)]), HashSet::from([A]));
        assert_eq!(w.log, [format!("destroy {A:?}"), format!("set {A:?} 1")]);
    }

    #[test]
    fn onto_an_unbreakable_or_a_bare_one_onto_occupied_the_moving_block_drops() {
        let mut w = Fake {
            brittle: HashSet::from([1]),
            bare: HashSet::from([1]),
            unbreakable: HashSet::from([B]),
            ..Fake::default()
        };
        let written = land_blocks(&mut w, &[(A, 1), (B, 2)]);
        assert_eq!(
            w.log,
            vec![format!("drop {B:?} 2"), format!("drop {A:?} 1")]
        );
        assert!(written.is_empty());
    }

    #[test]
    fn a_refused_break_drops_the_block_and_places_nothing() {
        let mut w = Fake {
            keeps: HashSet::from([A]),
            ..Fake::default()
        };
        let written = land_blocks(&mut w, &[(A, 2)]);
        assert_eq!(
            w.log,
            vec![format!("destroy {A:?}"), format!("drop {A:?} 2")]
        );
        assert!(written.is_empty());
    }

    #[test]
    fn a_refused_placement_drops_the_block() {
        let mut w = Fake {
            free: HashSet::from([A]),
            refuses: HashSet::from([A]),
            ..Fake::default()
        };
        let written = land_blocks(&mut w, &[(A, 2)]);
        assert_eq!(w.log, vec![format!("set {A:?} 2"), format!("drop {A:?} 2")]);
        assert!(written.is_empty());
    }

    #[test]
    fn a_broken_block_is_replaced_and_written() {
        let mut w = Fake::default();
        let written = land_blocks(&mut w, &[(A, 2)]);
        assert_eq!(
            w.log,
            vec![format!("destroy {A:?}"), format!("set {A:?} 2")]
        );
        assert_eq!(written, HashSet::from([A]));
    }

    #[test]
    fn refused_controls_go_back_to_the_world() {
        use crate::glue::trains::test_server::{CONTROLS, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::actors::Controls;

        isolated_assembly(
            "glue::contraptions::tests::refused_controls_go_back_to_the_world",
            || {
                let (key, origin) = ([10, 64, 20], [10, 64, 20]);
                let (cleared_at, refused_at) = (origin, [11, 64, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let cleared = Controls {
                    filter: Some("create:mechanical_saw".into()),
                    disabled: true,
                    powered: false,
                };
                let refused = Controls {
                    filter: Some("create:mechanical_drill".into()),
                    disabled: true,
                    powered: true,
                };
                for (p, c) in [(cleared_at, &cleared), (refused_at, &refused)] {
                    s.place(p, CONTROLS);
                    world.dims[0].controls.insert(p, c.clone());
                }
                let id = num(s.state(CONTROLS));
                let mut blocks = vec![([0, 0, 0], id), ([1, 0, 0], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (mut carried, _) =
                        actors::carry_extras(&mut lv, origin, &blocks, |_| false);
                    assert!(with_world(|w| w.dims[0].controls.is_empty()).unwrap());
                    assert_eq!(carried.disabled.len(), 2);

                    drop_refused_for(
                        &mut lv,
                        key,
                        origin,
                        &HashSet::from([refused_at]),
                        &actors::TakenParts::new(),
                        &mut blocks,
                        &mut carried,
                    );
                    assert_eq!(blocks, [([0, 0, 0], id)]);
                    assert_eq!(carried.controls, [([0, 0, 0], cleared.clone())]);
                    assert_eq!(carried.disabled, [Some("create:mechanical_saw".into())]);
                    with_world(|w| {
                        assert_eq!(w.dims[0].controls.get(&refused_at), Some(&refused));
                        assert!(!w.dims[0].controls.contains_key(&cleared_at));
                    })
                    .unwrap();
                });
            },
        );
    }

    #[test]
    fn an_assembly_leaves_a_storage_block_that_kept_its_items_standing() {
        use crate::glue::trains::test_server::{AIR, BARREL, STONE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::contraptions::tests::an_assembly_leaves_a_storage_block_that_kept_its_items_standing",
            || {
                let (key, origin) = ([10, 64, 20], [10, 64, 20]);
                let (stone_at, barrel_at) = (origin, [11, 64, 20]);
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                s.place(stone_at, STONE);
                s.handlerless_barrel(barrel_at);
                let (stone, barrel) = (num(s.state(STONE)), num(s.state(BARREL)));
                let mut blocks = vec![([0, 0, 0], stone), ([1, 0, 0], barrel)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let air = lv.host.block_state_id(AIR).unwrap();
                    let (
                        mut carried,
                        actors::AssemblyRollback {
                            taken_parts,
                            failed_storage,
                            ..
                        },
                    ) = actors::carry(&mut lv, key, origin, &blocks, |_| false);
                    assert_eq!(failed_storage, HashSet::from([barrel_at]));

                    let refused = take_blocks(&mut lv, origin, &blocks, air, &failed_storage);
                    assert_eq!(refused, HashSet::from([barrel_at]));
                    drop_refused_for(
                        &mut lv,
                        key,
                        origin,
                        &refused,
                        &taken_parts,
                        &mut blocks,
                        &mut carried,
                    );
                    assert_eq!(blocks, [([0, 0, 0], stone)]);
                    assert_eq!(lv.block_name(stone_at).as_deref(), Some(AIR));
                    assert_eq!(lv.block_name(barrel_at).as_deref(), Some(BARREL));
                });
            },
        );
    }

    /// `Contraption.moveBlock` and a client's outlines read the same of a block of the world: what is
    /// brittle, a carpet, what it hangs on to and the faces that push nothing.
    #[test]
    fn a_block_of_the_world_is_found_brittle_by_the_search_and_by_the_client() {
        use crate::api::contraptions::{register_attachment, register_unsupportive};
        use crate::glue::trains::test_server::{BARREL, STONE, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::Direction;
        const CARPET: &str = "minecraft:white_carpet";
        const TORCH: &str = "minecraft:torch";
        const PANEL: &str = "mymod:panel";

        isolated_assembly(
            "glue::contraptions::tests::a_block_of_the_world_is_found_brittle_by_the_search_and_by_the_client",
            || {
                let states = [(CARPET, 0), (TORCH, 0), (PANEL, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &states, |r| {
                    for name in [CARPET, TORCH, BARREL, PANEL] {
                        r.block_key(name);
                    }
                    register_attachment(r, PANEL, |_, d| d == Direction::Down).unwrap();
                    register_unsupportive(r, PANEL, |_, d| d == Direction::East).unwrap();
                });
                s.tag_block("create:brittle", BARREL);
                let (up, down, all) = (Dir::Up.bit(), Dir::Down.bit(), 0x3F);
                let blocks = [
                    (STONE, false, false, 0, 0),
                    (CARPET, true, true, down, up),
                    (TORCH, true, false, down, all),
                    (BARREL, true, false, 0, all),
                    (PANEL, false, false, down, Dir::East.bit()),
                ];
                for (x, (name, ..)) in (0..).zip(blocks) {
                    s.place([x, 64, 0], name);
                }
                with_test_world(world, || {
                    let lv = s.level();
                    for (x, (name, brittle, carpet, attached, unsupportive)) in (0..).zip(blocks) {
                        let f = found(&lv, [x, 64, 0]).unwrap();
                        assert_eq!((f.brittle, f.carpet), (brittle, carpet), "{name}");
                        assert_eq!(
                            (f.attached, f.unsupportive),
                            (attached, unsupportive),
                            "{name}"
                        );
                        let c = shown(&*lv.host, lv.level, [x, 64, 0]).unwrap();
                        assert_eq!(c.brittle, brittle, "{name}");
                        assert_eq!(
                            (c.attached, c.unsupportive),
                            (attached, unsupportive),
                            "{name}"
                        );
                    }
                });
            },
        );
    }

    /// `BearingContraption.addBlock`: the tag decides, a copycat panel's material for the panel.
    #[test]
    fn wool_and_a_panel_holding_wool_count_as_sails() {
        use crate::glue::trains::test_server::{STONE, TestServer, WOOL, isolated_assembly};
        use crate::glue::world::with_test_world;
        const PANEL: &str = "create:copycat_panel[facing=up,waterlogged=false]";

        isolated_assembly(
            "glue::contraptions::tests::wool_and_a_panel_holding_wool_count_as_sails",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &[(WOOL, 0), (PANEL, 0)], |_| {});
                s.tag_block("create:windmill_sails", WOOL);
                let [wool, held, empty, stone] = [0, 1, 2, 3].map(|x| [10 + x, 64, 20]);
                for (p, name) in [(wool, WOOL), (held, PANEL), (empty, PANEL), (stone, STONE)] {
                    s.place(p, name);
                }
                let material = s.state(WOOL);
                with_test_world(world, || {
                    let mut lv = s.level();
                    crate::glue::copycat::set_material(&mut lv, held, material);
                    for (p, sail) in [(wool, true), (held, true), (empty, false), (stone, false)] {
                        let f = found(&lv, p).unwrap();
                        assert_eq!((f.sail, f.sail_facing), (sail, None), "{p:?}");
                    }
                    let refused = HashSet::from([held, stone]);
                    assert_eq!(sails_standing(&lv, &refused), 1);
                });
            },
        );
    }

    #[test]
    fn refused_rollers_go_back_to_the_world() {
        use crate::glue::trains::test_server::{ROLLER, TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::actors::RollingMode;

        isolated_assembly(
            "glue::contraptions::tests::refused_rollers_go_back_to_the_world",
            || {
                let (key, origin) = ([10, 64, 20], [10, 64, 20]);
                let (cleared_at, refused_at) = (origin, [11, 64, 20]);
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                let cleared = (Some("minecraft:stone".into()), RollingMode::WideFill);
                let refused = (Some("minecraft:dirt".into()), RollingMode::StraightFill);
                for (p, v) in [(cleared_at, &cleared), (refused_at, &refused)] {
                    s.place(p, ROLLER);
                    world.dims[0].rollers.insert(p, v.clone());
                }
                let id = num(s.state(ROLLER));
                let mut blocks = vec![([0, 0, 0], id), ([1, 0, 0], id)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (mut carried, actors::AssemblyRollback { taken_parts, .. }) =
                        actors::carry(&mut lv, key, origin, &blocks, |_| false);
                    assert!(with_world(|w| w.dims[0].rollers.is_empty()).unwrap());
                    assert_eq!(carried.actors.len(), 2);

                    drop_refused_for(
                        &mut lv,
                        key,
                        origin,
                        &HashSet::from([refused_at]),
                        &taken_parts,
                        &mut blocks,
                        &mut carried,
                    );
                    assert_eq!(blocks, [([0, 0, 0], id)]);
                    assert_eq!(carried.actors.len(), 1);
                    assert_eq!(carried.actors[0].local, [0, 0, 0]);
                    assert_eq!(carried.actors[0].filter, cleared.0);
                    with_world(|w| {
                        assert_eq!(w.dims[0].rollers.get(&refused_at), Some(&refused));
                        assert!(!w.dims[0].rollers.contains_key(&cleared_at));
                    })
                    .unwrap();
                });
            },
        );
    }

    #[test]
    fn glue_taken_by_an_assembly_that_cleared_nothing_goes_back_whole() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::glue::Glue;

        isolated_assembly(
            "glue::contraptions::tests::glue_taken_by_an_assembly_that_cleared_nothing_goes_back_whole",
            || {
                let origin = [10, 64, 20];
                let (mut s, mut world) = TestServer::with_carts(&[], |_| {});
                // One area reaching past the blocks, one holding only one of them (and an air
                // cell), and two the assembly never touches: one between them, one after.
                let past = Glue::span(origin, [14, 64, 20]);
                let apart = Glue::span([30, 64, 30], [31, 64, 30]);
                let one = Glue::span([11, 64, 20], [12, 64, 20]);
                let last = Glue::span([40, 64, 40], [41, 64, 40]);
                let standing = vec![past, apart, one, last];
                world.dims[0].glue.clone_from(&standing);
                let blocks = [([0, 0, 0], 0), ([1, 0, 0], 0)];
                with_test_world(world, || {
                    let mut lv = s.level();
                    let (mut carried, original_glue) =
                        actors::carry_extras(&mut lv, origin, &blocks, |_| false);
                    assert_eq!(
                        with_world(|w| w.dims[0].glue.clone()),
                        Some(vec![apart, last])
                    );
                    // What it would carry is shrunk to its blocks, or gone.
                    assert_eq!(carried.glue, [Glue::span([0, 0, 0], [1, 0, 0])]);
                    assert_eq!(original_glue, [(0, past), (2, one)]);

                    actors::return_original_glue(&mut lv, &mut carried, original_glue);
                    assert!(carried.glue.is_empty());
                    // Back in the places they left, not after the ones that stayed.
                    assert_eq!(with_world(|w| w.dims[0].glue.clone()), Some(standing));
                });
            },
        );
    }
}
