//! Create's logistics: belts, depots, chutes and smart chutes, item vaults, funnels, andesite
//! and brass tunnels (`Logistics`), and mechanical arms and weighted ejectors (`Arms`).
//!
//! Their state is the engine's (`create_engine::world`); their stacks live in their block
//! entities' slots (depots, ejectors, vaults, chutes: `block_container`), which they give and
//! take through `ITEMS` (`handlers`), and they reach every other inventory through `ITEMS` in
//! transactions (`items`). Clients get their contents on Create's channels (`create:depot`,
//! `create:belt`, `create:arm`, `create:ejector`), or as synced block entity keys (belts' dye
//! and casing, funnels' and tunnels' flaps, filters, a windowed chute's stack), and draw them
//! from the kinetic block entity's renderer (`client`): again each frame while they move, else
//! when they change. Belts' segments scroll their texture and wear their casing through standalone
//! models drawn with the terrain's sprites (`standalone_models`, `terrain_model` with a UV shift).
//!
//! Left out, for want of an API or because another subsystem owns it:
//! - The machines above a belt or depot (presses, deployers, spouts: `Subsystem::belt_process`),
//!   and items landing on basins, saws and item drains are the processing and fluids
//!   subsystems'. A sequenced assembly's progress on a stack (processing's `stacks`) goes with
//!   it onto and off a belt (`belt_stack`).
//! - Containers that are not Create's (vanilla's, other mods') are watched
//!   (`block_entity_watch_contents`): a chute under one looks again as soon as its contents
//!   change, and every `RETRY` ticks for storage whose writes give no notice.
//! - An arm's points and an ejector's target are chosen with their items as in Create
//!   (`arms::select_point`, `arms::select_ejector_target`), outlined on their chooser's client,
//!   and dropped by left-clicking them (`arms::left_click`).
//! - Belts outline as Create's `BeltShapes` and collide as `BeltBlock.getCollisionShape`: the
//!   shape cut at 19 px is declared by `tools/create-data`, and `belt_collision` gives the whole
//!   outline to no entity and to the passengers of the belt's controller, which clients are told
//!   of (`create:belt_passengers`). A belt's casing is drawn by its block entity (its block is
//!   never a terrain model, `ENTITYBLOCK_ANIMATED` in every state), as `BeltModel` would draw it.
//! - On flat belts, the local player gets a SELF move after travel. The existing velocity
//!   pushes on slopes and for other entities stay until the mod API can express their contact
//!   and movement (see `API_GAPS.md`).
//! - Item vaults' connected textures (`ItemVaultCTBehaviour`) are the connected-texture rules
//!   `create-data prepare` writes: a vault joins any vault block of its axis and size beside it,
//!   not only its own vault's.
//! - A filter slot's amount board (`amount`) is opened by a held use as Create's; a smart chute's
//!   client takes its stacks to fall when it decides whether to hold (the server decides by the
//!   fans' real pull), and a portable storage interface gives up to the amount, never exactly.
//! - A brass tunnel's mode value box and the comparators beside a vault's other blocks are the
//!   interaction and redstone subsystems'.
//!
//! The kinetic block entity type is declared by `Kinetics`; `Entities`, after it, adds the
//! handlers and the renderer to it. Belts' segments and pulleys are posed partials that
//! `kinetics::draw_part` leaves to this renderer.

pub(crate) mod amount;
pub mod arms;
mod belt;
mod belt_collision;
pub(crate) mod belt_inputs;
pub(crate) mod carried;
mod casing;
pub(crate) mod chute;
pub(crate) mod client;
pub(crate) mod depot;
pub(crate) mod flaps;
pub(crate) mod funnel;
pub(in crate::glue) mod handlers;
pub(crate) mod items;
pub(crate) mod names;
pub(crate) mod placement;
pub(crate) mod shadow;
mod slicer;
pub(crate) mod tunnel;

pub use arms::Arms;
pub(crate) use arms::take_transported;
// What the processing machines hand their results to beside them: a belt or depot taking a stack
// from a side, and the two facts every stack placed on one needs.
#[cfg(test)]
pub(crate) use belt::handle_insertion;
pub(crate) use belt::{
    belt_name, belt_segment, belt_stack, direct_input_accepts, direct_input_at, insert_into_from,
    put_on_from_above, set_casing, skipped_segment_loot,
};
pub(crate) use casing::{Taken as CasingTaken, add as add_casing};
#[cfg(test)]
pub(in crate::glue) use handlers::provide as item_handler;
// `BeltBlock.getDrops`, wherever a segment drops.
pub(crate) use belt::{register_drops as register_belt_drops, shaft_item};
pub(crate) use funnel::{export_up, exports_up, funnel_at, funnel_passes};
pub(crate) use items::{random_angle, upright};
pub(crate) use tunnel::set_brass_mode;

use super::items::filters;
use super::kinetics;
use super::nearby;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::with_world;
use crate::glue::names::Named as _;
use crate::platform::{
    BlockPart, ClientHost, Compound, ContentsChangedEvent, Flow, Hand, HostBlockStates, HostSide,
    ITEMS, InteractionResult, ItemAfterVerticalCollisionEvent, ModContainer, PlayerRef,
    PlayerTickPostEvent, Registrar, RegistrationContext, ServerHost, Tag, UseItemOnEvent,
    UseWithoutItemEvent,
};
use create_engine::Block;
use create_engine::kinetics::{Axis, Dir};
use create_engine::parts::StateInfo;

pub struct Logistics;

/// The blocks whose stacks are their block entity's slots, with the slot count (a brass
/// tunnel's: the stack it hands out).
const CONTAINERS: [(Block, usize); 7] = [
    (Block::Depot, create_engine::depot::SLOTS),
    (Block::TrackStation, create_engine::depot::SLOTS),
    (Block::WeightedEjector, create_engine::depot::SLOTS),
    (Block::ItemVault, create_engine::vault::SLOTS),
    (Block::Chute, 1),
    (Block::SmartChute, 1),
    (Block::BrassTunnel, 1),
];

pub(super) fn register_alias_container(
    r: &mut dyn Registrar,
    key: crate::platform::BlockKey,
    block: Block,
) {
    if let Some((_, slots)) = CONTAINERS.into_iter().find(|&(kind, _)| kind == block) {
        register_container(r, key, block, slots);
    }
}

fn register_container(
    r: &mut dyn Registrar,
    key: crate::platform::BlockKey,
    block: Block,
    slots: usize,
) {
    let all: Vec<usize> = (0..slots).collect();
    // The game's own handler (hoppers below a chute) reads these; Create's rules are
    // `handlers`', asked first.
    let inputs = if matches!(
        block,
        Block::Depot | Block::TrackStation | Block::WeightedEjector
    ) {
        vec![0]
    } else if block == Block::BrassTunnel {
        // Only through its handler (`BrassTunnelItemHandler`, `handlers`).
        Vec::new()
    } else {
        all.clone()
    };
    r.block_container(
        &key,
        ModContainer {
            insert_rules: Vec::new(),
            slots,
            faces: std::array::from_fn(|_| all.clone()),
            inputs,
            outputs: if block == Block::BrassTunnel {
                Vec::new()
            } else {
                all
            },
            menu: None,
        },
    );
}

/// The blocks a player uses, items land on, or whose contents a hopper changes.
const PARTS: [Block; 12] = [
    Block::Depot,
    Block::WeightedEjector,
    Block::Belt,
    Block::MechanicalArm,
    Block::Chute,
    Block::SmartChute,
    Block::ItemVault,
    Block::AndesiteFunnel,
    Block::BrassFunnel,
    Block::AndesiteBeltFunnel,
    Block::BrassBeltFunnel,
    Block::BrassTunnel,
];

impl Subsystem for Logistics {
    fn speed_changed(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _speed: f32) {
        belt::speed_changed(lv.dim, pos);
    }

    fn write_entities(&self, lv: &mut ServerLevel<'_>) {
        depot::save_depots(lv);
        belt::save_belts(lv);
    }

    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: create_engine::Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        client::draw_carried(host, block, event);
        false
    }

    fn passing_keys(&self) -> &'static [&'static str] {
        &[flaps::KEY]
    }

    fn carry_out(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        out: &mut Compound,
    ) {
        carried::carry_out(lv, pos, block, out);
    }

    fn carry_saved(
        &self,
        host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        carried::carry_saved(host, block, own, out);
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: create_engine::Block,
        data: &Compound,
        _turn: create_engine::contraption::Transform,
    ) {
        carried::carry_in(lv, pos, block, data);
    }

    fn carry_drops(
        &self,
        lv: &ServerLevel<'_>,
        data: &Compound,
    ) -> Vec<crate::platform::ItemStack> {
        carried::carry_drops(lv, data)
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        register_belt_drops(r);
        for (block, slots) in CONTAINERS {
            register_container(r, states::key(block), block, slots);
        }
        placement::register(r);
        for item in ["create:andesite_tunnel", "create:brass_tunnel"] {
            let key = r.item_key(item);
            r.item_part(key, tunnel::TunnelItem);
        }
        for block in PARTS {
            states::block_part(r, block, LogisticsBlock);
        }
        states::block_part(r, Block::Belt, belt_collision::BeltCollision);
    }

    fn world_opened(&self, host: &mut dyn ServerHost) {
        belt_collision::ready(&*host);
        casing::world_opened(&*host);
    }

    /// What an older version kept in the column: `vaults`, `chute_filters`, `tunnel_filters`,
    /// `filter_amounts`, `belts`, `brass`, `chutes` and `funnels`.
    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        let (vaults, filters) = vaults_from_nbt(&*lv.host, data);
        let side_filters = tunnel_filters_from_nbt(&*lv.host, data);
        let belts = belts_from_nbt(data);
        let cuts = belt::cuts_from_nbt(data);
        let brass = brass_from_nbt(data);
        let chutes = chutes_from_nbt(data);
        let funnels = funnels_from_nbt(data);
        let amounts: Vec<([i32; 3], create_engine::board::FilterAmount)> =
            match data.get(&FILTER_AMOUNTS.into()) {
                Some(Tag::IntArray(v)) => v
                    .as_chunks::<5>()
                    .0
                    .iter()
                    .map(|a| ([a[0], a[1], a[2]], filter_amount(a[3], a[4] != 0)))
                    .collect(),
                _ => Vec::new(),
            };
        let dim = lv.dim;
        let now = lv.game_time().max(0) as u64;
        with_world(|w| {
            w.dims[dim].vaults.load(vaults.into_iter());
            w.dims[dim].filter_amounts.extend(amounts);
            w.dims[dim].chute_filters.extend(filters);
            w.dims[dim].tunnel_filters.extend(side_filters);
            w.load_belt_items(dim, belts.into_iter());
            w.load_belt_cuts(dim, cuts.into_iter());
            w.load_brass(dim, brass.into_iter());
            w.load_chutes(dim, chutes.into_iter());
            w.load_funnels(dim, now, funnels.into_iter());
        });
    }

    /// Belts cut here whose other part was not loaded.
    fn chunk_data_save(&self, lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
        belt::cuts_to_nbt(lv.dim, chunk, data);
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        save_entities(lv, chunk, out);
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        load_entity(lv, pos, block, tag);
    }

    fn forget_held(&self, dim: usize, pos: [i32; 3], _block: Block) {
        with_world(|w| w.forget_filters(dim, pos));
    }

    fn read_leaving(&self, dim: usize, pos: [i32; 3], block: Block, tag: &Compound) {
        if block == Block::Belt {
            read_belt(dim, pos, tag);
        }
    }

    /// Every filter kept under these keys drops alike (`FilteringBehaviour.destroy`): the
    /// tunnels', and those of the blocks of other subsystems.
    fn drop_unread(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        block: Block,
        tag: &Compound,
        cleared: bool,
    ) {
        // `DeployerBlockEntity.clearContent` clears its filter alone.
        if cleared && block == Block::Deployer {
            return;
        }
        let sides = match tag.get(&SIDE_FILTERS.into()) {
            Some(Tag::List(sides)) => sides.as_slice(),
            _ => &[],
        };
        let sides = sides.iter().filter_map(|t| match t {
            Tag::Compound(side) => side.get(&FILTER.into()),
            _ => None,
        });
        for saved in tag.get(&FILTER.into()).into_iter().chain(sides) {
            let filter = filters::filter_from_nbt(&*lv.host, saved);
            filters::drop_filter(lv.dim, pos, filter);
        }
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        saved_keys(block)
    }

    /// `ItemVaultBlockEntity.onPositionChanged`'s `removeController`: a copy looks for a vault of
    /// its own.
    fn copied(&self, block: Block, fields: &mut Compound) {
        if block == Block::ItemVault && fields.contains_key(&VAULT_KEYS[1].into()) {
            fields.remove(&CONTROLLER.into());
            fields.extend([
                (VAULT_KEYS[1].into(), Tag::Int(1)),
                (VAULT_KEYS[2].into(), Tag::Int(1)),
                (VAULT_KEYS[3].into(), Tag::Byte(1)),
            ]);
        }
    }

    /// Where a belt's items and a chute's stack are, a funnel's cooldown and a tunnel's progress.
    fn steady(&self, block: Block, fields: &mut Compound) {
        use super::entity_data::{strip, zero};
        match block {
            Block::Belt => zero(fields, [INVENTORY, "items"], |i| i % 5 < 3),
            Block::Chute | Block::SmartChute => strip(fields, &[ITEM_POSITION]),
            Block::BrassTunnel => strip(fields, &[BRASS_TUNNEL, "DistributionProgress"]),
            Block::AndesiteFunnel
            | Block::AndesiteBeltFunnel
            | Block::BrassFunnel
            | Block::BrassBeltFunnel => strip(fields, &[TRANSFER_COOLDOWN]),
            _ => {}
        }
    }

    fn live_fields(
        &self,
        dim: usize,
        now: i64,
        pos: [i32; 3],
        block: Block,
        fields: &mut Compound,
    ) {
        if block == Block::Belt
            && let Some(Tag::Compound(inventory)) = fields.get_mut(&INVENTORY.into())
        {
            belt::live_places(dim, pos, inventory);
        }
        if !matches!(
            block,
            Block::AndesiteFunnel
                | Block::AndesiteBeltFunnel
                | Block::BrassFunnel
                | Block::BrassBeltFunnel
        ) {
            return;
        }
        let now = now.max(0) as u64;
        match with_world(|w| w.saved_funnel_cooldown(dim, pos, now)).flatten() {
            Some(0) => {
                fields.remove(&TRANSFER_COOLDOWN.into());
            }
            Some(c) => {
                fields.insert(TRANSFER_COOLDOWN.into(), Tag::Int(c as i32));
            }
            None => {}
        }
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        belt::break_belts(lv) | depot::drop_incoming(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        // The belt break cascade first: `BeltBlock.onRemove` runs at block-change time in
        // Java, before every block entity tick, and `BeltTunnelBlock.neighborChanged` breaks
        // a tunnel over a segment it removes in the same tick.
        belt::break_pass(lv);
        // Ejectors placed this tick turn to face their target, and read their redstone
        // (`updateSignal`, Java's `neighborChanged`), before the walk ticks them.
        arms::turn_placed_ejectors(lv);
        arms::ejector_signals(lv);
        placement::tick_vault_layers(lv);
        placement::tick_refused(lv);
        chute::tick_vaults(lv);
        chute::tick_chute_shapes(lv);
        chute::tick_chutes(lv);
        funnel::tick_funnel_shapes(lv);
        tunnel::tick_tunnels(lv);
        belt::tick_covers(lv);
        belt::join_passengers(lv);
        belt::tick_transport(lv);
        depot::send_changed_depots(lv);
        funnel::collect_inside(lv);
        flaps::send(lv);
    }

    /// `onWrenched` of Create's logistics blocks (sneaking, they are picked up as any block):
    /// a funnel toggles extracting, a belt funnel its shape, a chute its window or casing, a
    /// tunnel its window; a belt loses its casing or pulley (`belt::wrench_belt`). Each of them
    /// is never turned.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: PlayerRef,
        pos: [i32; 3],
        block: Block,
        clicked: Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if sneaking {
            return false;
        }
        let prop = |lv: &ServerLevel<'_>, key: &str| -> Option<String> {
            let state = lv.block_state(pos)?;
            let facts = lv.host.block_states();
            state
                .property(&facts, key)
                .ok()
                .flatten()
                .map(str::to_owned)
        };
        let set = |lv: &mut ServerLevel<'_>, key: &str, value: &str| {
            lv.set_property(pos, key, value, super::server::update_all());
        };
        // `BeltTunnelBlock.onWrenched` sets the toggled window with `UPDATE_CLIENTS` alone:
        // no neighbour hears of it, so nothing runs a shape update on the tunnel.
        let set_clients = |lv: &mut ServerLevel<'_>, key: &str, value: &str| {
            lv.set_property(pos, key, value, super::server::UPDATE_CLIENTS);
        };
        match block {
            Block::Belt => {
                belt::wrench_belt(lv, pos, player, clicked);
            }
            // FunnelBlock.onWrenched: `cycle(EXTRACTING)`.
            Block::AndesiteFunnel | Block::BrassFunnel => {
                let extracting = prop(lv, "extracting").as_deref() == Some("true");
                set(lv, "extracting", if extracting { "false" } else { "true" });
            }
            // BeltFunnelBlock.onWrenched: pulling and pushing swap, extended and retracted
            // swap (a funnel over a sloped belt stays retracted).
            Block::AndesiteBeltFunnel | Block::BrassBeltFunnel => {
                let sloped = belt::belt_segment(lv, [pos[0], pos[1] - 1, pos[2]])
                    .is_some_and(|(_, _, s)| s.slope != create_engine::belt::Slope::Horizontal);
                let next = match prop(lv, "shape").as_deref() {
                    Some("pulling") => "pushing",
                    Some("pushing") => "pulling",
                    Some("extended") => "retracted",
                    Some("retracted") if !sloped => "extended",
                    _ => return true,
                };
                set(lv, "shape", next);
                crate::glue::advancements::funnel_kiss(lv, player, pos);
            }
            // ChuteBlock.onWrenched: an encased chute loses its casing; a vertical one swaps
            // its window; an intersection passes.
            Block::Chute => {
                let down = prop(lv, "facing").as_deref() == Some("down");
                match prop(lv, "shape").as_deref() {
                    Some("intersection") => {}
                    Some("encased") => {
                        set(lv, "shape", "normal");
                        // The casing's particles: the industrial iron block's.
                        if let Some(iron) = lv.host.block_state_id("create:industrial_iron_block") {
                            lv.destroy_effect(pos, iron);
                        }
                    }
                    Some("normal") if down => set(lv, "shape", "window"),
                    Some(_) if down => set(lv, "shape", "normal"),
                    _ => {}
                }
            }
            // BeltTunnelBlock.onWrenched: a straight tunnel's window opens or closes.
            Block::AndesiteTunnel | Block::BrassTunnel => match prop(lv, "shape").as_deref() {
                Some("window") => set_clients(lv, "shape", "closed"),
                Some("closed") => set_clients(lv, "shape", "window"),
                _ => {}
            },
            _ => return false,
        }
        true
    }

    fn show_columns(&self, lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
        show_belts(lv, player, columns);
    }

    fn forget_columns(&self, columns: &nearby::Columns) {
        client::forget_columns(columns);
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        client::logistics_message(host, channel, data)
    }

    /// `ArmInteractionPointHandler` and `EjectorTargetHandler.leftClickingBlocksDeselectsThem`.
    fn left_click_block(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::LeftClickBlockEvent,
    ) -> crate::platform::Flow {
        match host.players().acting_player() {
            Some(player) => arms::left_click(host, player, event.pos),
            None => crate::platform::Flow::Continue,
        }
    }

    fn right_click_block(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::RightClickBlockEvent<'_>,
    ) -> crate::platform::Flow {
        // `FunnelItem.funnelItemAlwaysPlacesWhenUsed`: a funnel is placed, never the clicked
        // block used (a chest opened).
        let id = match &host {
            crate::platform::HostSide::Client(h) => event.click.stack.map(|s| s.item().name(&**h)),
            crate::platform::HostSide::Server(h) => event.click.stack.map(|s| s.item().name(&**h)),
        };
        if matches!(
            id.as_deref(),
            Some("create:andesite_funnel" | "create:brass_funnel")
        ) {
            *event.use_block = crate::platform::TriState::False;
        }
        crate::platform::Flow::Continue
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        belt_collision::ready(&*host);
        client::tick_client_depots(host);
        client::tick_client_belts(host);
        client::tick_client_flaps();
    }

    fn player_tick_pre(&self, host: HostSide, player: crate::platform::PlayerRef) {
        if let HostSide::Client(host) = host {
            client::deploy_elytra(host, player);
        }
    }

    fn player_tick(&self, host: HostSide, event: &mut PlayerTickPostEvent) {
        if let HostSide::Client(host) = host {
            belt::carry_local_player(host, event.player);
        }
    }

    fn client_reset(&self) {
        client::reset_logistics();
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        client::models_baked(&*host);
        shadow::models_baked(host);
    }

    /// `BeltBlock.RenderProperties.getExtraPositions`: the belt's whole chain.
    fn crack_parts(
        &self,
        host: &dyn ClientHost,
        level: crate::platform::LevelRef,
        block: Block,
        pos: [i32; 3],
        _info: &StateInfo,
    ) -> Option<Vec<[i32; 3]>> {
        if block != Block::Belt {
            return None;
        }
        Some(create_engine::cracks::belt_chain(pos, &|p| {
            crate::glue::cracks::block_at(host, level, p).and_then(|(_, i)| i.belt)
        }))
    }

    /// The belt partials, drawn with their texture scrolling, and the model naming the
    /// scrolling sprites (so the block sprites hold them).
    fn standalone_models(&self, models: &mut Vec<String>) {
        models.extend(
            create_engine::belt::PARTIAL_MODELS
                .iter()
                .map(|m| (*m).to_owned()),
        );
        models.extend(
            create_engine::belt::CASING_MODELS
                .iter()
                .map(|m| (*m).to_owned()),
        );
        models.extend(
            create_engine::belt::COVER_MODELS
                .iter()
                .map(|m| (*m).to_owned()),
        );
        // Addons' casings' covers (`register_belt_casing`), by the ids they gave.
        models.extend(casing::cover_models().into_iter().map(str::to_owned));
        models.push("create:block/belt_scroll_sprites".to_owned());
        models.extend(client::FLAP_MODELS.iter().map(|m| (*m).to_owned()));
        models.extend(client::ARM_BODY.iter().map(|m| (*m).to_owned()));
    }
}

/// The depots and belts in `columns`, to `player` who came to see them.
fn show_belts(lv: &mut ServerLevel<'_>, player: PlayerRef, columns: &nearby::Columns) {
    let dim = lv.dim;
    let Some((depots, belts, carrying)) = with_world(|w| {
        let d = &w.dims[dim];
        let carrying = d.belts.iter().filter(|(_, b)| !b.passengers.is_empty());
        (
            nearby::within(columns, d.depots.keys()),
            nearby::within(columns, d.belts.keys()),
            nearby::within(columns, carrying.map(|(c, _)| c)),
        )
    }) else {
        return;
    };
    depot::send_depots(lv, &[player], &depots);
    belt::send_belts(lv, &[player], &belts);
    belt::send_passengers(lv, &[player], &carrying);
}

/// What logistics adds to the kinetic block entity type: its `ITEMS` handlers and its
/// renderer. Registered after `Kinetics`, which declares the type; it takes part in nothing
/// else.
pub struct Entities;

/// A block entity key holding the item a brass funnel's or smart chute's filter slot shows
/// (an empty string: none), synced for its clients to draw.
pub(crate) const FILTER_SHOWN: &str = "FilterShown";

/// A block entity key holding the stack size of the filter [`FILTER_SHOWN`] names, where it has one
/// of its own: the most its amount can be set to.
pub(crate) const FILTER_MAX: &str = "FilterMax";

/// A block entity key holding a belt segment's dye (`BeltBlockEntity.color`: a `DyeColor` name,
/// an empty string or none for an undyed belt), synced for its clients to draw.
pub(crate) const BELT_COLOR: &str = "Dye";

/// Block entity keys of a cased belt segment: its casing (`andesite` or `brass`, or an addon's
/// casing block id, `casing::saved_on_server`), and 1 while a block covers it
/// (`BeltBlockEntity.casing`, `covered`), synced for its clients to draw.
pub(crate) const BELT_CASING: &str = "Casing";
pub(crate) const BELT_COVERED: &str = "Covered";

/// The key of the filter slots' amounts an older version saved with the column.
const FILTER_AMOUNTS: &str = "filter_amounts";

/// Chutes' stack positions an older version saved with a column (`ItemPosition`): x, y, z and
/// the position's float bits of each.
const CHUTES: &str = "chutes";

/// The `chutes` an older version saved (`ChuteBlockEntity.read`'s `ItemPosition`).
fn chutes_from_nbt(data: &Compound) -> Vec<([i32; 3], f32)> {
    match data.get(&CHUTES.into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| ([c[0], c[1], c[2]], crate::glue::f32_from_int_bits(c[3])))
            .collect(),
        _ => Vec::new(),
    }
}

/// Funnels' `TransferCooldown` an older version saved with a column: x, y, z, cooldown.
const FUNNELS: &str = "funnels";

fn funnels_from_nbt(data: &Compound) -> Vec<([i32; 3], u32)> {
    match data.get(&FUNNELS.into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<4>()
            .0
            .iter()
            .map(|f| ([f[0], f[1], f[2]], f[3].max(0) as u32))
            .collect(),
        _ => Vec::new(),
    }
}

/// Shows filter `filter` in the slot of the block at `pos` (`FILTER_SHOWN`).
pub(crate) fn show_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    filter: Option<&create_engine::filter::Filter>,
) {
    let (id, max) = filter_shown(&*lv.host, filter);
    write_filter(lv, pos, &id, max);
}

/// What clients are told of `filter`: its item's id (empty: none), and the stack's own size where
/// it isn't its item's (0: it is).
fn filter_shown(
    host: &dyn crate::platform::Host,
    filter: Option<&create_engine::filter::Filter>,
) -> (String, u32) {
    let Some(stack) = filter.and_then(|f| filters::filter_stack(host, f)) else {
        return Default::default();
    };
    let id = items::id_of(host, &stack);
    let max = items::slot_limit(host, &stack);
    let own = max != u32::from(items::stack_limit(host, &id));
    (id, if own { max } else { 0 })
}

/// The filter a content observer, threshold switch or creative crate keeps in its saved
/// `fields`, as it is shown (an empty id: none); None for any other block (whose filter the world
/// holds: [`show_held_filter`]).
pub(crate) fn saved_filter(block: create_engine::Block, fields: &Compound) -> Option<String> {
    use create_engine::Block;
    let key = match block {
        Block::CreativeCrate => "Supply",
        Block::ContentObserver | Block::StockpileSwitch => FILTER,
        _ => return None,
    };
    // An older version's crate had its supply's name alone.
    let id = match fields.get(&key.into()) {
        Some(Tag::Compound(c)) => c.get(&"id".into()),
        name => name,
    };
    Some(match id {
        Some(Tag::String(s)) => s.to_string_lossy().to_string(),
        _ => String::new(),
    })
}

/// What clients draw in the filter slots of a `block` with the saved fields `own`, as
/// [`show_slot_filter`], [`show_held_filter`] and [`tunnel::show_tunnel_filters`] write it.
pub(crate) fn slots_shown(
    host: &dyn crate::platform::Host,
    block: create_engine::Block,
    own: &Compound,
) -> Vec<(crate::platform::JavaString, Tag)> {
    use create_engine::Block;
    let text = |id: String| Tag::String(id.as_str().into());
    if filter_slot(block) || block == Block::TrackObserver {
        let (id, max) = filter_shown(host, saved_filter_slot(host, own).0.as_ref());
        let max = (max > 0).then(|| (FILTER_MAX.into(), Tag::Int(max as i32)));
        let id = (!id.is_empty()).then(|| (FILTER_SHOWN.into(), text(id)));
        return id.into_iter().chain(max).collect();
    }
    if block != Block::BrassTunnel {
        return Vec::new();
    }
    let sides = saved_sides(host, own);
    let id = |side: &Dir| {
        let filter = sides.iter().find(|(s, _)| s == side).map(|(_, f)| f);
        text(filter_shown(host, filter).0)
    };
    let ids = Dir::ALL.iter().map(id).collect();
    vec![(tunnel::SIDE_FILTERS.into(), Tag::List(ids))]
}

/// Shows the filter the block at `pos` keeps in its saved `fields` ([`saved_filter`]).
pub(crate) fn show_saved_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: create_engine::Block,
    fields: &Compound,
) {
    if let Some(id) = saved_filter(block, fields) {
        show_changed_filter(lv, pos, &id, 0);
    }
}

/// Whether the world holds the filter `block` shows, not its block entity's data.
pub(crate) fn holds_filter(block: create_engine::Block) -> bool {
    use create_engine::Block;
    matches!(
        block,
        Block::MechanicalRoller | Block::ContraptionControls | Block::TrackObserver
    )
}

/// Shows the filter of the roller, contraption controls or track observer at `pos`, which the
/// world holds.
pub(crate) fn show_held_filter(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    use create_engine::Block;
    let Some(block) = lv.create_block(pos).filter(|b| holds_filter(*b)) else {
        return;
    };
    let dim = lv.dim;
    let filter = with_world(|w| {
        let d = &w.dims[dim];
        match block {
            Block::MechanicalRoller => d.rollers.get(&pos)?.0.clone(),
            Block::ContraptionControls => d.controls.get(&pos)?.filter.clone(),
            _ => d.observer_filters.get(&pos).cloned(),
        }
    });
    let id = filter.flatten().map(|f| f.id().to_owned());
    show_changed_filter(lv, pos, &id.unwrap_or_default(), 0);
}

/// Shows the filter the world holds in the filter slot of the `block` at `pos` (a brass funnel's,
/// a smart chute's, a deployer's...) once its data is read: data printed from a schematic holds
/// the filter but not what its clients draw.
pub(crate) fn show_slot_filter(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: create_engine::Block,
) {
    if !filter_slot(block) {
        return;
    }
    let dim = lv.dim;
    let filter = with_world(|w| w.dims[dim].chute_filters.get(&pos).cloned()).flatten();
    let (id, max) = filter_shown(&*lv.host, filter.as_ref());
    show_changed_filter(lv, pos, &id, max);
}

fn show_changed_filter(lv: &mut ServerLevel<'_>, pos: [i32; 3], id: &str, max: u32) {
    let shown = lv
        .host
        .block_entity(lv.level, pos)
        .and_then(|e| e.data(&*lv.host));
    let same = match shown.as_ref().and_then(|d| d.get(&FILTER_SHOWN.into())) {
        Some(Tag::String(s)) => s.to_string_lossy() == id,
        _ => id.is_empty(),
    };
    if !same || shown.as_ref().map_or(0, filter_max_shown) != max {
        write_filter(lv, pos, id, max);
    }
}

/// The filter's own stack size `data` tells of ([`FILTER_MAX`]); 0 for its item's.
pub(crate) fn filter_max_shown(data: &Compound) -> u32 {
    match data.get(&FILTER_MAX.into()) {
        Some(Tag::Int(n)) => u32::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

fn write_filter(lv: &mut ServerLevel<'_>, pos: [i32; 3], id: &str, max: u32) {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let mut data = Compound::from([(FILTER_SHOWN.into(), Tag::String(id.into()))]);
    let shown = entity.data(&*lv.host).as_ref().map_or(0, filter_max_shown);
    if shown != max {
        data.insert(FILTER_MAX.into(), Tag::Int(max as i32));
    }
    let _ = entity.merge_data(&mut *lv.host, data);
}

impl Subsystem for Entities {
    fn world_closed(&self) {
        chute::forget();
        names::forget_read();
    }

    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        _old: u32,
        _new: u32,
        _: crate::platform::BlockUpdateFlags,
    ) {
        chute::forget_at(dim, pos);
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        chute::forget_column(dim, chunk);
    }

    /// Arms and ejectors move their own parts every frame, sliding stacks and belts' items
    /// move (`client::animated`).
    fn animated(
        &self,
        block: create_engine::Block,
        pos: [i32; 3],
        entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        client::animated(block, pos, entity)
    }

    fn synced_keys(&self) -> &'static [&'static str] {
        &[
            super::drawn::SHOWN,
            FILTER_SHOWN,
            FILTER_MAX,
            BELT_COLOR,
            BELT_CASING,
            BELT_COVERED,
            flaps::KEY,
            tunnel::SIDE_FILTERS,
            chute::CHUTE_ITEM,
            chute::CHUTE_POSITION,
            chute::CHUTE_MOTION,
        ]
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        if kinetics::kind().is_none() {
            crate::create_log!("[create] no kinetic block entity type: logistics has no renderer");
            return;
        }
        kinetics::on_kind(r, |r, kind| {
            r.block_entity_capability_before_game(&ITEMS, kind, handlers::offer);
            if let Err(e) = r.block_entity_part(kind, client::LogisticsEntity) {
                crate::create_log!("[create] the logistics block entity part was refused: {e:?}");
            }
        });
    }
}

/// The Create block at `pos` of `lv` and its state's facts.
/// `BeltBlock.updateEntityAfterFallOn`: an entity other than an item on the ground over a belt
/// is noted to be carried (`belt::stepped_on`).
/// `updateEntityAfterFallOn` of a belt or an ejector, from the server's `step_on` of the block
/// under a grounded entity.
fn step_on(event: &crate::platform::StepOnEvent<'_>) {
    // A package lands as a stack does, from its own tick (`packages::entity`).
    if matches!(
        event.kind,
        "minecraft:item" | crate::glue::packages::entity::KIND
    ) {
        return;
    }
    let block = states::id(event.state)
        .and_then(|id| with_world(|w| w.table.get(id).map(|(b, _)| b)))
        .flatten();
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    match block {
        Some(Block::Belt) => belt::stepped_on(pos, event.entity as u32),
        // `EjectorBlock.updateEntityAfterFallOn`: a player's own client triggers it.
        Some(Block::WeightedEjector)
            if !matches!(event.kind, "minecraft:player" | "minecraft:experience_orb") =>
        {
            arms::ejector_stepped_on(pos, event.entity as u32)
        }
        _ => {}
    }
}

/// Whether an entity noted in level `dim` (or, for None, wherever it is now) belongs to `lv`:
/// None once a note without a level names no entity.
fn noted_here(lv: &ServerLevel<'_>, dim: Option<usize>, entity: u32) -> Option<bool> {
    match dim {
        Some(dim) => Some(dim == lv.dim),
        None => {
            let e = lv.host.entity(entity)?;
            Some(e.level(&*lv.host) == Some(lv.level))
        }
    }
}

pub fn info_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<(Block, StateInfo)> {
    let id = lv.block(pos);
    if id == 0 {
        return None;
    }
    with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()
}

/// Whether the block at `pos` has a collision shape (`BeltProcessingBehaviour.isBlocked`,
/// an ejector's flight path).
pub fn has_collision(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let cell = [
        f64::from(pos[0]) + 1e-4,
        f64::from(pos[1]) + 1e-4,
        f64::from(pos[2]) + 1e-4,
        f64::from(pos[0]) + 1.0 - 1e-4,
        f64::from(pos[1]) + 1.0 - 1e-4,
        f64::from(pos[2]) + 1.0 - 1e-4,
    ];
    crate::glue::collision_boxes(lv.level, &*lv.host, cell).is_some_and(|b| !b.is_empty())
}

/// Arms using the point `pos` look again.
fn mark_touched(dim: usize, pos: [i32; 3]) {
    with_world(|w| w.dims[dim].arms.touched(pos));
}

/// The level of a server-side event.
fn level_of<'a>(host: &'a mut dyn ServerHost, dimension: &'a str) -> Option<ServerLevel<'a>> {
    ServerLevel::new(host, dimension)
}

/// The block part of Create's logistics blocks: used by players, landed on by items, its slots
/// changed by hoppers.
struct LogisticsBlock;

/// A player's click on the logistics block `state` at `click.pos`, with or without an item
/// (Create handles both in `useItemOn`).
pub(super) fn use_block(
    host: &mut dyn ServerHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let id = states::id(state)?;
    let (block, _) = with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten()?;
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = level_of(host, &dimension)?;
    let pos = click.pos;
    let face = crate::platform::Direction::ALL
        .into_iter()
        .find(|d| Dir::ALL[*d as usize].offset() == click.hit.face)?;
    let main = click.hand == Hand::Main;
    let held = click.stack.map(|s| items::id_of(&*lv.host, s));
    let used = match block {
        Block::Depot => depot::use_depot(&mut lv, pos, face, click.player, main),
        // EjectorBlock.useItemOn: as a depot's (a wrench passes on to the wrench).
        Block::WeightedEjector if !crate::glue::items::is_wrench_opt(held.as_deref()) => {
            depot::use_depot(&mut lv, pos, face, click.player, main)
        }
        Block::MechanicalArm => arms::use_arm(&mut lv, pos, click.player),
        Block::SmartChute => {
            chute::use_smart_chute(&mut lv, pos, click) || chute::use_chute(&mut lv, pos, click)
        }
        Block::Chute => chute::use_chute(&mut lv, pos, click),
        Block::BrassFunnel | Block::BrassBeltFunnel => {
            funnel::use_funnel_filter(&mut lv, pos, click)
        }
        // `BrassTunnelBlock` has no `useItemOn`, so a held item reaches `useWithoutItem`.
        Block::BrassTunnel => {
            tunnel::use_tunnel_filter(&mut lv, pos, click)
                || main && tunnel::grab_stacks(&mut lv, pos, click.player)
        }
        Block::Belt => {
            let key = click.stack.map(|s| items::key_of(&*lv.host, s));
            let hit = (Dir::ALL[face as usize], click.hit.point);
            let (player, hand) = (click.player, click.hand);
            return belt::use_belt_with(&mut lv, pos, player, hand, key.as_deref(), hit)
                .map(crate::glue::click_result);
        }
        _ => false,
    };
    used.then_some(InteractionResult::Success)
}

/// The client's answer to a click on a depot, ejector, chute or belt, where Create's use does not wait
/// for the server (`item_hook` for `useItemOn`, else `useWithoutItem`, which they have none of):
/// - a depot's or ejector's top is `SUCCESS`, its sides pass (`SharedDepotBlockMethods.onUse`; an
///   ejector's wrench passes too, `EjectorBlock.useItemOn`);
/// - an industrial iron block on a chute not yet encased or at an intersection encases it
///   (`ChuteBlock.useItemOn`); else an empty hand is `SUCCESS` and a held item passes
///   (`AbstractChuteBlock.useItemOn`), a smart chute's too;
/// - an arm holding something gives it (`ArmBlock.useItemOn`);
/// - a belt answers from its blocks, its colour and the held item (`belt::predict_belt`).
///
/// A funnel's and a brass tunnel's depend on their block entity's contents, which a
/// client does not have, and are left to the template.
fn predict_use(
    host: &mut dyn ClientHost,
    state: crate::platform::BlockState,
    click: &crate::platform::BlockClick<'_>,
    item_hook: bool,
) -> Option<InteractionResult> {
    let (block, info) = crate::glue::client_state(&*host, state)?;
    if !matches!(
        block,
        Block::Depot
            | Block::WeightedEjector
            | Block::Chute
            | Block::SmartChute
            | Block::Belt
            | Block::MechanicalArm
    ) {
        return None;
    }
    if !item_hook {
        return Some(InteractionResult::Pass);
    }
    if block == Block::MechanicalArm {
        return Some(if client::arm_holds(click.pos) {
            InteractionResult::Success
        } else {
            InteractionResult::TryWithEmptyHand
        });
    }
    if block == Block::Belt {
        let answer = info.belt.and_then(|b| belt::predict_belt(&*host, b, click));
        return Some(answer.map_or(
            InteractionResult::TryWithEmptyHand,
            crate::glue::click_result,
        ));
    }
    let held = click.stack.map(|s| items::id_of(&*host, s));
    let held = held.as_deref();
    Some(match block {
        Block::Depot | Block::WeightedEjector => {
            let wrench = block == Block::WeightedEjector && crate::glue::items::is_wrench_opt(held);
            if click.hit.face == Dir::Up.offset() && !wrench {
                InteractionResult::Success
            } else {
                InteractionResult::TryWithEmptyHand
            }
        }
        _ => {
            let shape = || {
                let facts = crate::platform::HostBlockStates::block_states(&*host);
                state
                    .property(&facts, "shape")
                    .ok()
                    .flatten()
                    .and_then(create_engine::chute::Shape::read)
            };
            let encases = block == Block::Chute
                && held == Some("create:industrial_iron_block")
                && !matches!(
                    shape(),
                    Some(
                        create_engine::chute::Shape::Intersection
                            | create_engine::chute::Shape::Encased
                    )
                );
            if encases || held.is_none() {
                InteractionResult::Success
            } else {
                InteractionResult::TryWithEmptyHand
            }
        }
    })
}

#[crate::platform::sunrise_part]
impl BlockPart for LogisticsBlock {
    /// Hot: an entity on the ground over a belt or ejector, each tick it moves.
    fn step_on(
        &self,
        level: crate::platform::LevelRandomSide<'_>,
        event: &mut crate::platform::StepOnEvent<'_>,
    ) {
        if let crate::platform::LevelRandomSide::Server(_) = level {
            step_on(event);
        }
    }

    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict_use(host, event.state, event.click, true),
        };
        use_block(host, event.state, event.click)
    }

    fn use_without_item(
        &self,
        host: HostSide<'_>,
        event: &mut UseWithoutItemEvent<'_>,
    ) -> Option<InteractionResult> {
        let host = match host {
            HostSide::Server(host) => host,
            HostSide::Client(host) => return predict_use(host, event.state, event.click, false),
        };
        // Create's blocks open no menu: an unused click passes, so the held item is used (a
        // block placed against a depot's side), never the barrel template's menu.
        Some(use_block(host, event.state, event.click).unwrap_or(InteractionResult::Pass))
    }

    /// `BeltBlock.updateEntityAfterFallOn` / `entityInside` for an item, and
    /// `SharedDepotBlockMethods.onLanded`: a belt takes a landing stack onto its segment (when
    /// nothing just put there is in the way), a depot takes it when it holds nothing, a chute
    /// while empty, an inserting funnel into its inventory.
    fn item_after_vertical_collision(
        &self,
        host: HostSide,
        event: &mut ItemAfterVerticalCollisionEvent<'_>,
    ) -> Flow {
        let HostSide::Server(host) = host else {
            return Flow::Continue;
        };
        if event.client {
            return Flow::Continue;
        }
        let Some(mut lv) = level_of(host, event.dimension) else {
            return Flow::Continue;
        };
        lv.land(event, item_landed);
        Flow::Continue
    }

    /// `updateShape` from above: a cased belt looks at its cover again (`BeltBlock`), a chute
    /// at its shape (`AbstractChuteBlock`).
    fn update_shape(
        &self,
        _level: &mut dyn crate::platform::LevelTicksHost,
        event: &mut crate::platform::UpdateShapeEvent,
    ) -> Option<crate::platform::BlockState> {
        if event.direction != crate::platform::Direction::Up {
            return None;
        }
        let block = states::id(event.state)
            .and_then(|id| with_world(|w| w.table.get(id).map(|(b, _)| b)))
            .flatten();
        let dim = super::world::level_index(event.dimension.key().id())?;
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        match block {
            Some(Block::Belt) => {
                belt::cover_check(dim, pos);
                // A tunnel over it keeps arms off.
                mark_touched(dim, pos);
            }
            Some(Block::Chute) => {
                with_world(|w| w.dims[dim].chute_shapes.push(pos));
            }
            _ => {}
        }
        None
    }

    /// `BeltBlock.entityInside`: what stands on a belt joins its controller's passengers before
    /// the belts turn.
    fn entity_inside(
        &self,
        _level: &mut dyn crate::platform::LevelRandomHost,
        event: &mut crate::platform::EntityInsideEvent<'_>,
    ) {
        let Some(id) = states::id(event.state) else {
            return;
        };
        if event.kind == "minecraft:item" {
            // `FunnelBlock.entityInside`: an item inside a funnel, taken at the level's tick.
            let funnel = with_world(|w| {
                w.table
                    .get(id)
                    .map(|(b, _)| matches!(b, Block::AndesiteFunnel | Block::BrassFunnel))
            })
            .flatten();
            if funnel == Some(true)
                && let Some(dim) = super::world::level_index(event.dimension)
            {
                let pos = [event.pos.x, event.pos.y, event.pos.z];
                funnel::item_inside(dim, pos, event.entity as u32);
            }
            return;
        }
        let belt = with_world(|w| w.table.get(id).map(|(b, _)| b == Block::Belt)).flatten();
        if belt != Some(true) || event.kind == crate::glue::packages::entity::KIND {
            return;
        }
        let Some(dim) = super::world::level_index(event.dimension) else {
            return;
        };
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        belt::passenger_inside(dim, pos, event.entity as u32);
    }

    fn contents_changed(&self, host: &mut dyn ServerHost, event: &mut ContentsChangedEvent) {
        let Some(dimension) = event.level.dimension().id(&*host).map(str::to_owned) else {
            return;
        };
        let Some(lv) = level_of(host, &dimension) else {
            return;
        };
        // A chute watching the container above it (`watch_contents`) looks into it again; the
        // container's own parts heard the notice already.
        if let Some(observer) = event.observer {
            if let Some(at) = observer.position(&*lv.host)
                && chute::chute_at(&lv, at).is_some()
            {
                let dim = lv.dim;
                with_world(|w| w.dims[dim].chute_pulls.wake(at));
            }
            return;
        }
        contents_changed(&lv, [event.pos.x, event.pos.y, event.pos.z]);
    }
}

/// A container of Create's at `pos` changed (a hopper, a pipe, any handler's commit): chutes
/// asleep under it (or under its vault) look into it again; arms using it as a point, and an
/// ejector it is, look again; so do smart observers and threshold switches looking at it; a
/// chute given a stack lets it fall from the top; a depot's held stack arrives or leaves.
pub(super) fn contents_changed(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    let Some((block, _)) = info_at(lv, pos) else {
        return;
    };
    let dim = lv.dim;
    with_world(|w| {
        w.container_changed(dim, pos);
        w.detectors_contents_changed(dim, pos);
        w.dims[dim].arms.touched(pos);
    });
    match block {
        Block::Chute | Block::SmartChute => {
            if chute::chute_stack(lv, pos).is_some() {
                with_world(|w| {
                    if !w.dims[dim].chutes.contains_key(&pos) {
                        w.set_chute_position(dim, pos, 1.0);
                    }
                });
            }
        }
        Block::Depot | Block::TrackStation | Block::WeightedEjector => {
            depot::depot_contents_changed(lv, pos)
        }
        Block::BrassTunnel => tunnel::slot_changed(lv, pos),
        _ => {}
    }
}

/// An item entity landed at `at` on the block at `pos`: Create's belts, depots, ejectors,
/// chutes and inserting funnels take what they take of `stack`.
pub(crate) fn item_landed(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    at: [f64; 3],
    stack: &mut Option<crate::platform::ItemStack>,
) {
    let Some(s) = stack.clone() else {
        return;
    };
    // The entity's own block, else the one under it.
    let own = [
        at[0].floor() as i32,
        at[1].floor() as i32,
        at[2].floor() as i32,
    ];
    let kind = |lv: &ServerLevel<'_>, p| info_at(lv, p).map(|(b, _)| b);
    let (spot, block) = match (kind(lv, own), kind(lv, pos)) {
        (Some(b @ Block::Belt), _) => (own, b),
        (_, Some(b @ Block::Belt)) => (pos, b),
        (_, Some(Block::Depot | Block::TrackStation)) => (pos, Block::Depot),
        // EjectorBlock.updateEntityAfterFallOn: an item stack lands as on a depot.
        (_, Some(Block::WeightedEjector)) => (pos, Block::Depot),
        (_, Some(b @ (Block::Chute | Block::SmartChute))) => (pos, b),
        (_, Some(b @ (Block::AndesiteFunnel | Block::BrassFunnel))) => (pos, b),
        _ => return,
    };
    match block {
        Block::Chute | Block::SmartChute => {
            if chute::chute_take(lv, spot, &s) {
                *stack = None;
            }
        }
        Block::AndesiteFunnel | Block::BrassFunnel => {
            // FunnelBlock.entityInside, inserting: into the inventory it is on, as much as fits.
            let Some(f) = funnel::funnel_at(lv, spot) else {
                return;
            };
            if f.extracting
                || f.powered
                || with_world(|w| w.funnel_inv_ready(lv.dim, spot)) != Some(true)
                || !funnel::funnel_passes(lv, spot, &s)
            {
                return;
            }
            let behind = create_engine::funnel::behind(spot, f.facing);
            let count = s.count();
            let moved = s.clone();
            *stack = items::insert_item(lv, behind, items::face(f.facing), s);
            if stack.as_ref().is_none_or(|l| l.count() != count) {
                flaps::funnel(lv, spot, true);
                crate::glue::redstone::detectors::funnel_transfer(lv, spot, &moved);
            }
        }
        Block::Depot => {
            // DirectBeltInputBehaviour from above: only into an empty depot (an ejector's while
            // charged).
            let dim = lv.dim;
            // An ejector merges it onto what it holds, up to its stack size (`enableMerging`),
            // arriving from above at the centre (`tryInsertingFromSide(DOWN)`).
            if arms::is_ejector(dim, spot) {
                let key = items::key_of(&*lv.host, &s);
                let count = s.count().min(255) as u8;
                let motion = create_engine::depot::Held::new(
                    items::random_angle(lv, spot),
                    items::upright(&*lv.host, &key),
                );
                let left = arms::depot_insert(lv, spot, &key, count, motion, false);
                if left < count {
                    *stack = s.shrink(u32::from(count - left));
                }
                return;
            }
            if !depot::depot_is_empty(lv, spot) || !arms::ejector_accepts(dim, spot) {
                return;
            }
            let id = items::id_of(&*lv.host, &s);
            if !depot::accepts(dim, spot, &id) {
                return;
            }
            let count = s.count().min(items::slot_limit(&*lv.host, &s));
            let Some(put) = items::with_count(&s, count) else {
                return;
            };
            if !items::set_slot(lv, spot, 0, Some(put)) {
                return;
            }
            *stack = s.shrink(count);
            let held = create_engine::depot::Held::new(
                items::random_angle(lv, spot),
                items::upright(&*lv.host, &id),
            );
            with_world(|w| w.depot_put(dim, spot, Some(held)));
            depot::arrival_sound(lv, spot, &held);
            // Before a hopper under it takes it out again.
            if depot::is_station(dim, spot) {
                crate::glue::trains::conductor::slot_changed(lv, spot);
            }
        }
        _ => {
            // A belt carries the stack by its name, components and all (a sequenced
            // assembly's progress apart).
            let (id, progress) = belt::belt_name(&*lv.host, &s);
            let count = s.count().min(u32::from(items::stack_limit(&*lv.host, &id))) as u8;
            if let Some(left) = belt::put_on_from_above(lv, spot, &id, count, progress, false)
                && left < count
            {
                *stack = s.shrink(u32::from(count - left));
            }
        }
    }
}

const INVENTORY: &str = "Inventory";
const BRASS_TUNNEL: &str = "BrassTunnel";
const SIDE_FILTERS: &str = "Filters";
const ITEM_POSITION: &str = "ItemPosition";
const TRANSFER_COOLDOWN: &str = "TransferCooldown";
const FILTER: &str = "Filter";
const FILTER_AMOUNT: &str = "FilterAmount";
const UP_TO: &str = "UpTo";
const CONTROLLER: &str = "Controller";
const VAULT_KEYS: [&str; 4] = [CONTROLLER, "Size", "Length", "Uninitialized"];

/// A `FilteringBehaviour`'s amount as saved or carried (the one decoder: the save loader, the
/// carry path and the older column): `count` is 0 to 255, `up_to` whether it is an upper limit.
fn filter_amount(count: i32, up_to: bool) -> create_engine::board::FilterAmount {
    create_engine::board::FilterAmount::new(count.clamp(0, 255) as u8, up_to)
}

/// The blocks whose `FilteringBehaviour` the engine keeps in `chute_filters` and
/// `filter_amounts`.
fn filter_slot(block: Block) -> bool {
    matches!(
        block,
        Block::Chute
            | Block::SmartChute
            | Block::BrassFunnel
            | Block::BrassBeltFunnel
            | Block::Basin
            | Block::MechanicalSaw
            | Block::Deployer
    )
}

fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::Belt => &[INVENTORY],
        Block::BrassTunnel => &[BRASS_TUNNEL, SIDE_FILTERS],
        Block::Chute => &[ITEM_POSITION, FILTER, FILTER_AMOUNT, UP_TO],
        Block::SmartChute => &[ITEM_POSITION, FILTER, FILTER_AMOUNT, UP_TO],
        Block::AndesiteFunnel | Block::AndesiteBeltFunnel => &[TRANSFER_COOLDOWN],
        Block::BrassFunnel | Block::BrassBeltFunnel => {
            &[TRANSFER_COOLDOWN, FILTER, FILTER_AMOUNT, UP_TO]
        }
        Block::ItemVault => &VAULT_KEYS,
        b if filter_slot(b) => &[FILTER, FILTER_AMOUNT, UP_TO],
        _ => &[],
    }
}

/// `BeltBlockEntity.write`'s `Inventory`, `BrassTunnelBlockEntity.write` and its
/// `SidedFilteringBehaviour`'s `Filters`, `ChuteBlockEntity.write`'s `ItemPosition`,
/// `FunnelBlockEntity.write`'s `TransferCooldown`, `ItemVaultBlockEntity.write` and
/// `FilteringBehaviour.write` of column `chunk`'s block entities.
fn save_entities(lv: &ServerLevel<'_>, chunk: [i32; 2], out: &mut super::entity_data::Entities) {
    let dim = lv.dim;
    let (cx, cz) = (chunk[0], chunk[1]);
    let inside = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
    let now = lv.game_time().max(0) as u64;
    type Filters = Vec<([i32; 3], create_engine::filter::Filter)>;
    type SideFilters = Vec<(([i32; 3], Dir), create_engine::filter::Filter)>;
    type Amounts = Vec<([i32; 3], create_engine::board::FilterAmount)>;
    let Some((vaults, filters, sides, amounts, belts, brass, chutes, funnels)) = with_world(|w| {
        let d = &w.dims[dim];
        let filters: Filters = d
            .chute_filters
            .iter()
            .filter(|(p, _)| inside(p))
            .map(|(p, f)| (*p, f.clone()))
            .collect();
        let mut sides: SideFilters = d
            .tunnel_filters
            .iter()
            .filter(|((p, _), _)| inside(p))
            .map(|(k, f)| (*k, f.clone()))
            .collect();
        sides.sort_by_key(|e| (e.0.0, e.0.1 as u8));
        let amounts: Amounts = d
            .filter_amounts
            .iter()
            .filter(|(p, _)| inside(p))
            .map(|(p, a)| (*p, *a))
            .collect();
        (
            d.vaults.column(cx, cz),
            filters,
            sides,
            amounts,
            w.column_belts(dim, cx, cz),
            w.column_brass(dim, cx, cz),
            w.column_chutes(dim, cx, cz),
            w.column_funnels(dim, cx, cz, now),
        )
    }) else {
        return;
    };
    for (p, x) in vaults {
        let e = out.entry(p).or_default();
        if let Some(c) = x.controller {
            e.insert(CONTROLLER.into(), Tag::IntArray(c.to_vec()));
        }
        e.insert(VAULT_KEYS[1].into(), Tag::Int(x.width));
        e.insert(VAULT_KEYS[2].into(), Tag::Int(x.length));
        if x.dirty {
            e.insert(VAULT_KEYS[3].into(), Tag::Byte(1));
        }
    }
    for (p, f) in filters {
        let stack = filters::filter_to_nbt(&*lv.host, &f).unwrap_or_else(|| Tag::String("".into()));
        out.entry(p).or_default().insert(FILTER.into(), stack);
    }
    for (p, a) in amounts {
        out.entry(p).or_default().extend([
            (FILTER_AMOUNT.into(), Tag::Int(i32::from(a.count))),
            (UP_TO.into(), Tag::Byte(i8::from(a.up_to))),
        ]);
    }
    let mut by_tunnel: std::collections::BTreeMap<[i32; 3], Vec<Tag>> = Default::default();
    for ((p, side), f) in sides {
        let Some(stack) = filters::filter_to_nbt(&*lv.host, &f) else {
            continue;
        };
        by_tunnel
            .entry(p)
            .or_default()
            .push(Tag::Compound(Compound::from([
                ("Side".into(), Tag::Int(side.index())),
                (FILTER.into(), stack),
            ])));
    }
    for (p, list) in by_tunnel {
        out.entry(p)
            .or_default()
            .insert(SIDE_FILTERS.into(), Tag::List(list));
    }
    for (c, inv) in belts {
        out.entry(c)
            .or_default()
            .insert(INVENTORY.into(), Tag::Compound(belt_to_tag(&inv)));
    }
    for (p, b) in brass {
        out.entry(p)
            .or_default()
            .insert(BRASS_TUNNEL.into(), Tag::Compound(brass_entry_to_tag(&b)));
    }
    for (p, at) in chutes {
        out.entry(p)
            .or_default()
            .insert(ITEM_POSITION.into(), Tag::Float(at.to_bits()));
    }
    for (p, cooldown) in funnels {
        out.entry(p)
            .or_default()
            .insert(TRANSFER_COOLDOWN.into(), Tag::Int(cooldown as i32));
    }
}

/// `BrassTunnelBlockEntity.writeSafe` of a saved tunnel: its mode (`ScrollValue`) alone.
pub(crate) fn printed_tunnel(saved: &Compound) -> Compound {
    let mode = saved.get(&SELECTION_MODE.into());
    mode.map(|m| (SELECTION_MODE.into(), m.clone()))
        .into_iter()
        .collect()
}

const SELECTION_MODE: &str = "SelectionMode";

/// The `read` of a belt's fields in `tag`.
fn read_belt(dim: usize, pos: [i32; 3], tag: &Compound) {
    if let Some(inv) = saved_belt(tag) {
        with_world(|w| w.read_belt_items(dim, pos, inv));
    }
}

fn saved_belt(tag: &Compound) -> Option<create_engine::belt::Inventory> {
    match tag.get(&INVENTORY.into()) {
        Some(Tag::Compound(c)) => belt_from_tag(c),
        _ => None,
    }
}

/// The filter and its amount a block with a [`filter_slot`] saved.
fn saved_filter_slot(
    host: &dyn crate::platform::Host,
    tag: &Compound,
) -> (
    Option<create_engine::filter::Filter>,
    Option<create_engine::board::FilterAmount>,
) {
    let filter = (tag.get(&FILTER.into())).and_then(|t| filters::filter_from_nbt(host, t));
    let amount = match tag.get(&FILTER_AMOUNT.into()) {
        Some(Tag::Int(n)) => Some(filter_amount(
            *n,
            matches!(tag.get(&UP_TO.into()), Some(Tag::Byte(b)) if *b != 0),
        )),
        _ => None,
    };
    (filter, amount)
}

/// The filters a brass tunnel saved, by side.
fn saved_sides(
    host: &dyn crate::platform::Host,
    tag: &Compound,
) -> Vec<(Dir, create_engine::filter::Filter)> {
    let Some(Tag::List(list)) = tag.get(&SIDE_FILTERS.into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let Some(Tag::Int(side)) = c.get(&"Side".into()) else {
                return None;
            };
            let side = Dir::from_index(*side)?;
            let f = filters::filter_from_nbt(host, c.get(&FILTER.into())?)?;
            Some((side, f))
        })
        .collect()
}

fn saved_brass(tag: &Compound) -> Option<create_engine::tunnel::SavedBrass> {
    match tag.get(&BRASS_TUNNEL.into()) {
        Some(Tag::Compound(c)) => Some(brass_entry_from_tag(c)),
        _ => None,
    }
}

/// The `read`s of the fields [`save_entities`] writes.
fn load_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let dim = lv.dim;
    let now = lv.game_time().max(0) as u64;
    if filter_slot(block) {
        let (filter, amount) = saved_filter_slot(&*lv.host, tag);
        with_world(|w| {
            let d = &mut w.dims[dim];
            match filter {
                Some(f) => d.chute_filters.insert(pos, f),
                None => d.chute_filters.remove(&pos),
            };
            match amount {
                Some(a) => d.filter_amounts.insert(pos, a),
                None => d.filter_amounts.remove(&pos),
            };
        });
    }
    match block {
        Block::Belt => read_belt(dim, pos, tag),
        Block::BrassTunnel => {
            let sides = saved_sides(&*lv.host, tag);
            let saved = saved_brass(tag);
            with_world(|w| {
                let d = &mut w.dims[dim];
                d.tunnel_filters.retain(|(p, _), _| *p != pos);
                d.tunnel_filters
                    .extend(sides.into_iter().map(|(side, f)| ((pos, side), f)));
                if let Some(b) = saved {
                    w.read_brass(dim, pos, b);
                }
                // Printed data holds no connections: it looks for them (`initialize`).
                w.dims[dim].brass_initialize.push(pos);
            });
            tunnel::show_tunnel_filters(lv, pos);
        }
        Block::Chute | Block::SmartChute => {
            if let Some(Tag::Float(bits)) = tag.get(&ITEM_POSITION.into()) {
                let at = crate::glue::finite_f32(f32::from_bits(*bits));
                with_world(|w| w.read_chute(dim, pos, at));
            }
        }
        Block::AndesiteFunnel
        | Block::AndesiteBeltFunnel
        | Block::BrassFunnel
        | Block::BrassBeltFunnel => {
            if let Some(Tag::Int(cooldown)) = tag.get(&TRANSFER_COOLDOWN.into()) {
                let cooldown = (*cooldown).max(0) as u32;
                with_world(|w| w.read_funnel(dim, pos, cooldown, now));
            }
        }
        Block::ItemVault => {
            let int = |k: &str| match tag.get(&k.into()) {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            };
            let controller = match tag.get(&CONTROLLER.into()) {
                Some(Tag::IntArray(v)) if v.len() == 3 => Some([v[0], v[1], v[2]]),
                _ => None,
            };
            let part = create_engine::vault::Part {
                axis: Axis::X,
                controller: controller.filter(|c| *c != pos),
                width: int(VAULT_KEYS[1]).clamp(1, create_engine::vault::MAX_WIDTH),
                length: int(VAULT_KEYS[2]).clamp(1, create_engine::vault::max_length(3)),
                dirty: matches!(tag.get(&VAULT_KEYS[3].into()), Some(Tag::Byte(b)) if *b != 0),
                large: false,
            };
            with_world(|w| w.dims[dim].vaults.read(pos, part));
        }
        _ => {}
    }
}

/// Brass tunnels' side filters as a moving structure carries them: `tunnel_filters` holds x, y,
/// z and the side of each, and its filter.
pub(super) fn tunnel_filters_to_nbt(
    host: &dyn crate::platform::Host,
    own: &mut Compound,
    filters: &[(([i32; 3], Dir), create_engine::filter::Filter)],
) {
    if filters.is_empty() {
        return;
    }
    let mut c = Compound::new();
    let pos = filters
        .iter()
        .flat_map(|((p, d), _)| [p[0], p[1], p[2], d.index()])
        .collect();
    let items = filters
        .iter()
        .map(|(_, f)| filters::filter_to_nbt(host, f).unwrap_or_else(|| Tag::String("".into())))
        .collect();
    c.insert("pos".into(), Tag::IntArray(pos));
    c.insert("items".into(), Tag::List(items));
    own.insert("tunnel_filters".into(), Tag::Compound(c));
}

/// What `tunnel_filters_to_nbt` wrote.
pub(super) fn tunnel_filters_from_nbt(
    host: &dyn crate::platform::Host,
    data: &Compound,
) -> Vec<(([i32; 3], Dir), create_engine::filter::Filter)> {
    let Some(Tag::Compound(c)) = data.get(&"tunnel_filters".into()) else {
        return Vec::new();
    };
    let (Some(Tag::IntArray(pos)), Some(Tag::List(items))) =
        (c.get(&"pos".into()), c.get(&"items".into()))
    else {
        return Vec::new();
    };
    pos.as_chunks::<4>()
        .0
        .iter()
        .zip(items)
        .filter_map(|(p, i)| {
            let side = Dir::from_index(p[3])?;
            Some((
                ([p[0], p[1], p[2]], side),
                filters::filter_from_nbt(host, i)?,
            ))
        })
        .collect()
}

/// The `vaults` (x, y, z, the controller's x, y, z, width, length and 1 when it still looks for
/// its vault, for each block) and `chute_filters` (positions and filter stacks, or item ids in
/// saves from before filter items) an older version saved with a column.
#[allow(clippy::type_complexity)]
fn vaults_from_nbt(
    host: &dyn crate::platform::Host,
    data: &Compound,
) -> (
    Vec<([i32; 3], create_engine::vault::Part)>,
    Vec<([i32; 3], create_engine::filter::Filter)>,
) {
    let vaults = match data.get(&"vaults".into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<9>()
            .0
            .iter()
            .map(|c| {
                let pos = [c[0], c[1], c[2]];
                let controller = [c[3], c[4], c[5]];
                let part = create_engine::vault::Part {
                    // The block's own state gives its axis and `large` when it is found.
                    axis: Axis::X,
                    controller: (controller != pos).then_some(controller),
                    width: c[6].clamp(1, create_engine::vault::MAX_WIDTH),
                    length: c[7].clamp(1, create_engine::vault::max_length(3)),
                    dirty: c[8] != 0,
                    large: false,
                };
                (pos, part)
            })
            .collect(),
        _ => Vec::new(),
    };
    let filters = match data.get(&"chute_filters".into()) {
        Some(Tag::Compound(c)) => match (c.get(&"pos".into()), c.get(&"items".into())) {
            (Some(Tag::IntArray(pos)), Some(Tag::List(items))) => pos
                .as_chunks::<3>()
                .0
                .iter()
                .zip(items)
                .filter_map(|(p, i)| Some(([p[0], p[1], p[2]], filters::filter_from_nbt(host, i)?)))
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    };
    (vaults, filters)
}

/// Belts' items as saved (`BeltInventory.write`): for each belt its controller (`pos`), each
/// item's numbers (position and side offset as float bits, angle, count, locked) and its id.
pub(super) fn belts_to_nbt(belts: &[([i32; 3], create_engine::belt::Inventory)]) -> Tag {
    Tag::List(
        belts
            .iter()
            .map(|(c, inv)| {
                let mut b = belt_to_tag(inv);
                b.insert("pos".into(), Tag::IntArray(c.to_vec()));
                Tag::Compound(b)
            })
            .collect(),
    )
}

/// One belt's items as [`belts_to_nbt`] writes them, without its controller.
fn belt_to_tag(inv: &create_engine::belt::Inventory) -> Compound {
    let mut b = Compound::new();
    let numbers = inv
        .items
        .iter()
        .flat_map(|i| {
            let [position, side_offset, angle] = belt::places(i);
            [
                position,
                side_offset,
                angle,
                i32::from(i.count),
                i32::from(i.locked),
            ]
        })
        .collect();
    b.insert("items".into(), Tag::IntArray(numbers));
    b.insert(
        "ids".into(),
        Tag::List(
            inv.items
                .iter()
                .map(|i| {
                    let id = if i.count == 0 {
                        "minecraft:air"
                    } else {
                        i.item.as_str()
                    };
                    names::saved(id)
                })
                .collect(),
        ),
    );
    b.insert(
        "positive".into(),
        Tag::IntArray(vec![i32::from(inv.positive)]),
    );
    // TransportedItemStack.serializeNBT: insertion context survives a reload.
    b.insert(
        "insertion".into(),
        Tag::IntArray(
            inv.items
                .iter()
                .flat_map(|i| [i.inserted_at, i.inserted_from.map_or(6, Dir::index)])
                .collect(),
        ),
    );
    // Items in a sequenced assembly: their index and step, and the recipe.
    let assembly: Vec<Tag> = inv
        .items
        .iter()
        .enumerate()
        .filter_map(|(n, i)| {
            let p = i.progress.as_ref()?;
            let mut a = Compound::new();
            a.insert("at".into(), Tag::IntArray(vec![n as i32, p.step as i32]));
            a.insert("id".into(), Tag::String(p.id.as_str().into()));
            Some(Tag::Compound(a))
        })
        .collect();
    if !assembly.is_empty() {
        b.insert("assembly".into(), Tag::List(assembly));
    }
    let fan: Vec<_> = inv
        .items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let id = item.fan.by?.id();
            Some(Tag::Compound(Compound::from([
                ("index".into(), Tag::Int(index as i32)),
                ("FanProcessingType".into(), Tag::String(id.into())),
                ("FanProcessingTime".into(), Tag::Int(item.fan.time)),
            ])))
        })
        .collect();
    if !fan.is_empty() {
        b.insert("fan".into(), Tag::List(fan));
    }
    b
}

/// What `belts_to_nbt` wrote.
pub(super) fn belts_from_nbt(data: &Compound) -> Vec<([i32; 3], create_engine::belt::Inventory)> {
    match data.get(&"belts".into()) {
        Some(Tag::List(list)) => belts_from_list(list),
        _ => Vec::new(),
    }
}

/// What `belts_to_nbt` wrote, as the list it keeps under `belts`.
pub(super) fn belts_from_list(list: &[Tag]) -> Vec<([i32; 3], create_engine::belt::Inventory)> {
    list.iter()
        .filter_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::IntArray(pos)) = b.get(&"pos".into()) else {
                return None;
            };
            let c = [*pos.first()?, *pos.get(1)?, *pos.get(2)?];
            Some((c, belt_from_tag(b)?))
        })
        .collect()
}

/// What [`belt_to_tag`] wrote.
fn belt_from_tag(b: &Compound) -> Option<create_engine::belt::Inventory> {
    let Some(Tag::IntArray(numbers)) = b.get(&"items".into()) else {
        return None;
    };
    let Some(Tag::List(ids)) = b.get(&"ids".into()) else {
        return None;
    };
    let positive =
        matches!(b.get(&"positive".into()), Some(Tag::IntArray(v)) if v.first() == Some(&1));
    // Insertion and assembly metadata refer to the original slots, even if an ID is invalid.
    let mut items: Vec<Option<create_engine::belt::Item>> = numbers
        .as_chunks::<5>()
        .0
        .iter()
        .zip(ids)
        .map(|(n, id)| {
            let mut item = create_engine::belt::Item::from_saved(
                names::read(Some(id))?,
                n[3],
                n[2],
                false,
                [
                    crate::glue::f32_from_int_bits(n[0]),
                    crate::glue::f32_from_int_bits(n[1]),
                ],
            );
            item.locked = n[4] != 0;
            Some(item)
        })
        .collect();
    if let Some(Tag::IntArray(context)) = b.get(&"insertion".into()) {
        for (item, pair) in items.iter_mut().zip(context.as_chunks::<2>().0) {
            let Some(item) = item else { continue };
            item.inserted_at = pair[0];
            item.inserted_from = Dir::from_index(pair[1]);
        }
    }
    if let Some(Tag::List(fan)) = b.get(&"fan".into()) {
        for entry in fan {
            let Tag::Compound(saved) = entry else {
                continue;
            };
            let Some(Tag::Int(index)) = saved.get(&"index".into()) else {
                continue;
            };
            let Some(Some(item)) = usize::try_from(*index)
                .ok()
                .and_then(|idx| items.get_mut(idx))
            else {
                continue;
            };
            let Some(Tag::String(id)) = saved.get(&"FanProcessingType".into()) else {
                continue;
            };
            let Some(Tag::Int(time)) = saved.get(&"FanProcessingTime".into()) else {
                continue;
            };
            if let Some(kind) = crate::api::fan::resolve(&id.to_string_lossy()) {
                item.fan = create_engine::fan::Progress {
                    by: Some(kind),
                    time: *time,
                };
            }
        }
    }
    if let Some(Tag::List(assembly)) = b.get(&"assembly".into()) {
        for a in assembly {
            let Tag::Compound(a) = a else { continue };
            let (Some(Tag::IntArray(at)), Some(Tag::String(id))) =
                (a.get(&"at".into()), a.get(&"id".into()))
            else {
                continue;
            };
            let (Some(n), Some(step)) = (at.first(), at.get(1)) else {
                continue;
            };
            if let Some(item) = usize::try_from(*n)
                .ok()
                .and_then(|idx| items.get_mut(idx))
                .and_then(Option::as_mut)
            {
                item.progress = Some(create_engine::sequenced::Progress {
                    id: id.to_string_lossy().to_string(),
                    step: (*step).max(0) as u32,
                });
            }
        }
    }
    let items = items.into_iter().flatten().collect();
    Some(create_engine::belt::Inventory::from_saved(items, positive))
}

/// Brass tunnels' saved state (`BrassTunnelBlockEntity.write`: `SyncedOutput`, `ConnectedLeft`,
/// `ConnectedRight`, `StackToDistribute`, `StackEnteredFrom`, `DistributionProgress`,
/// `PreviousIndex`, and `SelectionMode`).
pub(super) fn brass_to_nbt(brass: &[([i32; 3], create_engine::tunnel::SavedBrass)]) -> Tag {
    Tag::List(
        brass
            .iter()
            .map(|(p, b)| {
                let mut c = brass_entry_to_tag(b);
                c.insert("Pos".into(), Tag::IntArray(p.to_vec()));
                Tag::Compound(c)
            })
            .collect(),
    )
}

/// One brass tunnel's state as [`brass_to_nbt`] writes it, without its position.
fn brass_entry_to_tag(b: &create_engine::tunnel::SavedBrass) -> Compound {
    let mut c = Compound::from([
        ("SelectionMode".into(), Tag::Int(b.mode.index() as i32)),
        ("DistributionProgress".into(), Tag::Int(b.progress)),
        ("PreviousIndex".into(), Tag::Int(b.previous_output as i32)),
        ("SyncedOutput".into(), Tag::Byte(i8::from(b.synced))),
        (
            "ConnectedLeft".into(),
            Tag::Byte(i8::from(b.connected_left)),
        ),
        (
            "ConnectedRight".into(),
            Tag::Byte(i8::from(b.connected_right)),
        ),
    ]);
    if let Some(d) = b.entered_from {
        c.insert("StackEnteredFrom".into(), Tag::Int(d.index()));
    }
    for (key, list) in [
        ("FilteredTargets", &b.targets.filtered),
        ("Targets", &b.targets.plain),
    ] {
        if !list.is_empty() {
            let v = list
                .iter()
                .flat_map(|(p, d)| [p[0], p[1], p[2], d.index()])
                .collect();
            c.insert(key.into(), Tag::IntArray(v));
        }
    }
    if let Some((item, n)) = &b.stack {
        c.insert("Item".into(), names::saved(item));
        c.insert("Count".into(), Tag::Int(i32::from(*n)));
    }
    c
}

/// What `brass_to_nbt` wrote, plus the legacy packed-int format.
pub(super) fn brass_from_nbt(
    data: &Compound,
) -> Vec<([i32; 3], create_engine::tunnel::SavedBrass)> {
    data.get(&"brass".into())
        .map_or_else(Vec::new, brass_from_tag)
}

/// What `brass_to_nbt` wrote as the tag it keeps under `brass`, plus the legacy packed-int
/// format.
pub(super) fn brass_from_tag(tag: &Tag) -> Vec<([i32; 3], create_engine::tunnel::SavedBrass)> {
    match tag {
        Tag::List(list) => list
            .iter()
            .filter_map(|tag| {
                let Tag::Compound(c) = tag else { return None };
                let Some(Tag::IntArray(pos)) = c.get(&"Pos".into()) else {
                    return None;
                };
                let p = [*pos.first()?, *pos.get(1)?, *pos.get(2)?];
                Some((p, brass_entry_from_tag(c)))
            })
            .collect(),
        Tag::Compound(c) => brass_from_packed(c),
        _ => Vec::new(),
    }
}

/// What [`brass_entry_to_tag`] wrote.
fn brass_entry_from_tag(c: &Compound) -> create_engine::tunnel::SavedBrass {
    let int = |k: &str, default: i32| match c.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => default,
    };
    let flag = |k: &str| matches!(c.get(&k.into()), Some(Tag::Byte(v)) if *v != 0);
    let item = names::read(c.get(&"Item".into())).unwrap_or_default();
    let n = int("Count", 0).clamp(0, 64) as u8;
    let entered_from = match c.get(&"StackEnteredFrom".into()) {
        Some(Tag::Int(v)) => Dir::from_index(*v),
        _ => None,
    };
    let mode_idx = int("SelectionMode", 0).clamp(0, 6) as usize;
    let targets = |k: &str| match c.get(&k.into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<4>()
            .0
            .iter()
            .filter_map(|t| Some(([t[0], t[1], t[2]], Dir::from_index(t[3])?)))
            .collect(),
        _ => Vec::new(),
    };
    create_engine::tunnel::SavedBrass {
        stack: (!item.is_empty() && n > 0).then_some((item, n)),
        entered_from,
        progress: int("DistributionProgress", -1),
        previous_output: int("PreviousIndex", 0).max(0) as usize,
        mode: create_engine::tunnel::Mode::ALL[mode_idx],
        synced: flag("SyncedOutput"),
        connected_left: flag("ConnectedLeft"),
        connected_right: flag("ConnectedRight"),
        targets: create_engine::tunnel::Targets {
            filtered: targets("FilteredTargets"),
            plain: targets("Targets"),
        },
    }
}

/// The packed-int brass format of the oldest saves.
fn brass_from_packed(c: &Compound) -> Vec<([i32; 3], create_engine::tunnel::SavedBrass)> {
    let (Some(Tag::IntArray(nums)), Some(Tag::List(items))) =
        (c.get(&"nums".into()), c.get(&"items".into()))
    else {
        return Vec::new();
    };
    nums.as_chunks::<6>()
        .0
        .iter()
        .zip(items)
        .map(|(v, item)| {
            let item = match item {
                Tag::String(s) => s.to_string_lossy(),
                _ => String::new(),
            };
            let n = v[5].clamp(0, 64) as u8;
            (
                [v[0], v[1], v[2]],
                create_engine::tunnel::SavedBrass {
                    stack: (!item.is_empty() && n > 0).then_some((item, n)),
                    entered_from: Dir::from_index(v[4].clamp(0, 6)),
                    mode: create_engine::tunnel::Mode::ALL[v[3].clamp(0, 6) as usize],
                    ..Default::default()
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod filter_tests;

#[cfg(test)]
mod refused_tests;

#[cfg(test)]
mod stack_size_tests;

#[cfg(test)]
mod belt_save_tests {
    use super::*;
    use create_engine::belt::{Inventory, Item};
    use create_engine::sequenced::Progress;

    fn assembly_entry(index: i32, step: i32, recipe: &str) -> Tag {
        Tag::Compound(Compound::from([
            ("at".into(), Tag::IntArray(vec![index, step])),
            ("id".into(), Tag::String(recipe.into())),
        ]))
    }

    #[test]
    fn malformed_belt_id_does_not_shift_item_metadata() {
        let tag = Compound::from([
            (
                "items".into(),
                Tag::IntArray(vec![0, 0, 180, 1, 0, 0, 0, 180, 2, 0]),
            ),
            (
                "ids".into(),
                Tag::List(vec![
                    Tag::Int(0),
                    Tag::String("minecraft:iron_ingot".into()),
                ]),
            ),
            (
                "insertion".into(),
                Tag::IntArray(vec![3, Dir::Up.index(), 7, Dir::East.index()]),
            ),
            (
                "assembly".into(),
                Tag::List(vec![
                    assembly_entry(0, 1, "create:first"),
                    assembly_entry(1, 4, "create:second"),
                ]),
            ),
        ]);
        let inv = belt_from_tag(&tag).unwrap();
        let [item] = inv.items.as_slice() else {
            panic!("expected one surviving belt item");
        };
        assert_eq!(item.item, "minecraft:iron_ingot");
        assert_eq!(item.count, 2);
        assert_eq!(item.inserted_at, 7);
        assert_eq!(item.inserted_from, Some(Dir::East));
        assert_eq!(
            item.progress,
            Some(Progress {
                id: "create:second".into(),
                step: 4,
            })
        );
    }

    #[test]
    fn negative_belt_assembly_index_is_ignored() {
        let inv =
            Inventory::from_saved(vec![Item::new("minecraft:iron_ingot", 1, 180, false)], true);
        let mut tag = belt_to_tag(&inv);
        tag.insert(
            "assembly".into(),
            Tag::List(vec![assembly_entry(-1, 4, "create:invalid")]),
        );
        assert_eq!(belt_from_tag(&tag), Some(inv));
    }

    #[test]
    fn unknown_custom_fan_type_and_negative_fan_index_are_ignored_on_belt_load() {
        let inv =
            Inventory::from_saved(vec![Item::new("minecraft:iron_ingot", 1, 180, false)], true);
        let mut tag = belt_to_tag(&inv);
        tag.insert(
            "fan".into(),
            Tag::List(vec![
                Tag::Compound(Compound::from([
                    ("index".into(), Tag::Int(-1)),
                    (
                        "FanProcessingType".into(),
                        Tag::String("create:haunting".into()),
                    ),
                    ("FanProcessingTime".into(), Tag::Int(23)),
                ])),
                Tag::Compound(Compound::from([
                    ("index".into(), Tag::Int(0)),
                    (
                        "FanProcessingType".into(),
                        Tag::String("missing:custom".into()),
                    ),
                    ("FanProcessingTime".into(), Tag::Int(42)),
                ])),
            ]),
        );
        assert_eq!(belt_from_tag(&tag), Some(inv));
    }

    #[test]
    fn a_long_item_on_a_belt_or_in_a_tunnel_is_saved_whole() {
        use crate::glue::logistics::names::testing::{book, written};
        let items = vec![
            Item::new(book(), 1, 0, false),
            Item::new("minecraft:iron_ingot", 3, 90, false),
        ];
        let inv = Inventory::from_saved(items, true);
        assert_eq!(belt_from_tag(&written(&belt_to_tag(&inv))), Some(inv));
        let brass = create_engine::tunnel::SavedBrass {
            stack: Some((book(), 1)),
            ..brass_entry_from_tag(&Compound::new())
        };
        let back = brass_entry_from_tag(&written(&brass_entry_to_tag(&brass)));
        assert_eq!(back.stack, brass.stack);
    }

    #[test]
    fn a_belt_saved_without_fan_progress_loads() {
        let mut item = Item::new("minecraft:iron_ingot", 3, 90, false);
        item.fan = create_engine::fan::Progress {
            by: Some(create_engine::fan::Kind::Haunting),
            time: 23,
        };
        let inv = Inventory::from_saved(vec![item], true);
        let mut bare = inv.clone();
        bare.items[0].fan = create_engine::fan::Progress::default();
        let saved = belt_to_tag(&inv);
        assert_eq!(belt_from_tag(&saved), Some(inv.clone()));
        // An older save: the fan entry without its type and time.
        let mut older = saved.clone();
        let Some(Tag::List(fan)) = older.get_mut(&"fan".into()) else {
            panic!("the progress is saved under `fan`");
        };
        for entry in fan.iter_mut() {
            let Tag::Compound(entry) = entry else {
                panic!("a fan entry is a compound");
            };
            assert!(entry.remove(&"FanProcessingType".into()).is_some());
            assert!(entry.remove(&"FanProcessingTime".into()).is_some());
        }
        assert_eq!(belt_from_tag(&older), Some(bare.clone()));
        // A save from before belts kept fan progress at all.
        let mut oldest = saved;
        assert!(oldest.remove(&"fan".into()).is_some());
        assert_eq!(belt_from_tag(&oldest), Some(bare));
    }

    #[test]
    fn belt_inventory_round_trips_multiple_items() {
        let mut first = Item::new("minecraft:iron_ingot", 3, 90, false);
        first.position = 2.75;
        first.side_offset = -0.125;
        first.locked = true;
        first.inserted_at = 2;
        first.inserted_from = Some(Dir::West);
        first.fan = create_engine::fan::Progress {
            by: Some(create_engine::fan::Kind::Haunting),
            time: 23,
        };
        first.progress = Some(Progress {
            id: "create:first".into(),
            step: 3,
        });
        let mut second = Item::new("minecraft:gold_ingot", 7, 270, false);
        second.position = 1.25;
        second.side_offset = 0.25;
        second.inserted_at = 1;
        let inv = Inventory::from_saved(vec![first, second], true);
        let mut advanced = inv.clone();
        advanced.items[0].fan.time -= 1;
        assert!(!inv.saved_eq(&advanced));
        assert_eq!(belt_from_tag(&belt_to_tag(&inv)), Some(inv));
    }

    #[test]
    fn belt_inventory_keeps_insertion_context() {
        let mut item = create_engine::belt::Item::new("minecraft:iron_ingot", 16, 180, false);
        item.position = 1.4375;
        item.inserted_at = 1;
        item.inserted_from = Some(Dir::Up);
        let inv = create_engine::belt::Inventory::from_saved(vec![item.clone()], true);
        let data = Compound::from([("belts".into(), belts_to_nbt(&[([0, 8, 0], inv)]))]);
        let saved = belts_from_nbt(&data);
        assert_eq!(saved[0].1.items[0], item);
    }

    #[test]
    fn emptied_belt_stack_round_trips_empty() {
        let mut item = create_engine::belt::Item::new("minecraft:iron_ingot", 0, 180, false);
        item.position = 1.9708341;
        let inv = create_engine::belt::Inventory::from_saved(vec![item], true);
        let data = Compound::from([("belts".into(), belts_to_nbt(&[([0, 8, 0], inv)]))]);
        let saved = belts_from_nbt(&data);
        assert_eq!(saved[0].1.items[0].item, "minecraft:air");
        assert_eq!(saved[0].1.items[0].count, 0);
    }

    #[test]
    fn brass_save_round_trips_index_progress_and_synced() {
        let saved = create_engine::tunnel::SavedBrass {
            stack: Some(("minecraft:gold_ingot".into(), 2)),
            entered_from: Some(Dir::South),
            progress: 7,
            previous_output: 1,
            mode: create_engine::tunnel::Mode::RoundRobin,
            synced: true,
            connected_left: true,
            connected_right: false,
            targets: create_engine::tunnel::Targets {
                filtered: vec![([1, 8, 2], Dir::East)],
                plain: vec![([0, 9, 2], Dir::South), ([0, 9, 2], Dir::West)],
            },
        };
        let data = Compound::from([("brass".into(), brass_to_nbt(&[([0, 9, 2], saved.clone())]))]);
        assert_eq!(brass_from_nbt(&data), vec![([0, 9, 2], saved)]);
    }
}

#[cfg(test)]
mod package_click_tests {
    use super::*;
    use crate::glue::trains::test_server::{
        BELT, BELT_END, BELT_MIDDLE, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;
    use crate::platform::{BlockHit, Hand, InteractionResult, LevelDimension, LogicalSide};

    const PLAYER: u128 = 0xA11CE;
    const FAKE: u128 = create_engine::deployer::FAKE_UUID;
    const PACKAGE: &str = "create:cardboard_package_12x12";

    fn carried() -> usize {
        with_world(|w| {
            let belts = w.dims[0].belts.values();
            belts.map(|b| b.items.items.len()).sum()
        })
        .unwrap()
    }

    /// `BeltBlock.useItemOn` with a package: it goes onto the segment from above, one used, by a
    /// player and by a deployer.
    #[test]
    fn a_package_used_on_a_belt_goes_onto_it() {
        isolated_assembly(
            "glue::logistics::package_click_tests::a_package_used_on_a_belt_goes_onto_it",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], |_| {});
                with_test_world(world, || {
                    s.join(PLAYER);
                    s.standing = vec![(PLAYER, [0.5, 64.0, 1.5])];
                    let cells = [[0, 64, 0], [0, 64, 1], [0, 64, 2]];
                    for (pos, name) in cells.iter().zip([BELT, BELT_MIDDLE, BELT_END]) {
                        let state = s.state(name);
                        assert!(s.level().set_state(
                            *pos,
                            state,
                            crate::glue::server::update_all()
                        ));
                    }
                    crate::glue::logistics::Logistics.level_tick(&mut s.level());
                    assert_eq!(
                        with_world(|w| w.dims[0].belt_of.contains_key(&cells[1])),
                        Some(true),
                        "the three segments are one belt"
                    );

                    let lv = s.level();
                    lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                    let package = s.stack_of(PACKAGE, 2);
                    for (uuid, cell) in [(PLAYER, cells[1]), (FAKE, cells[2])] {
                        let before = carried();
                        s.act(uuid, Some(&package));
                        let player = crate::glue::player_of(&s, uuid).unwrap();
                        let click = crate::platform::__private::parts_installation::block_click(
                            LogicalSide::Server,
                            LevelDimension::Overworld,
                            cell,
                            BlockHit::new([0.5, 64.5, 1.5], [0, 1, 0], false),
                            Hand::Main,
                            Some(&package),
                            (uuid, 0),
                        );
                        let state = s.level().block_state(cell).unwrap();
                        assert_eq!(
                            use_block(&mut s, state, &click),
                            Some(InteractionResult::Success)
                        );
                        // The belt takes what it is given at its own turn (`Inventory.to_insert`).
                        crate::glue::logistics::Logistics.level_tick(&mut s.level());
                        assert_eq!(carried(), before + 1, "the package is on the belt");
                        assert_eq!(
                            crate::glue::items::held(&s, player, Hand::Main).map(|s| s.count()),
                            Some(1),
                            "one package is used"
                        );
                    }
                });
            },
        );
    }
}

#[cfg(test)]
mod click_prediction_tests {
    use super::*;
    use crate::glue::interaction::TestClient;
    use crate::glue::trains::test_server::{
        BELT, BELT_END, BELT_MIDDLE, TestServer, isolated_assembly,
    };
    use crate::glue::world::with_test_world;
    use crate::platform::{BlockHit, Hand, InteractionResult, LevelDimension, LogicalSide};

    const PLAYER: u128 = 0xA11CE;
    const STEEL: &str = "addon:steel_casing";
    const PULLEY: &str = "create:belt[facing=south,part=pulley,slope=horizontal]";

    /// The client's answer to a click on a belt, then the server's: the same for every item, so
    /// the client uses neither the stack nor the other hand where the belt takes the click.
    #[test]
    fn the_client_answers_a_belt_click_as_the_server_does() {
        isolated_assembly(
            "glue::logistics::click_prediction_tests::the_client_answers_a_belt_click_as_the_server_does",
            || {
                casing::add(STEEL, STEEL, "addon:block/steel", ["addon:x", "addon:z"])
                    .ok()
                    .unwrap();
                let items = [
                    "create:andesite_casing",
                    "create:brass_casing",
                    "create:copper_casing",
                    "create:belt_connector",
                    "create:shaft",
                    "create:wrench",
                    "minecraft:red_dye",
                    "minecraft:water_bucket",
                    "minecraft:stone",
                    STEEL,
                ];
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(STEEL, 0), (PULLEY, 8)],
                    &items,
                    |r| {
                        r.block_key(STEEL);
                    },
                );
                with_test_world(world, || {
                    s.join(PLAYER);
                    s.standing = vec![(PLAYER, [0.5, 64.0, 1.5])];
                    for (z, name) in [BELT, BELT_MIDDLE, BELT_MIDDLE, BELT_MIDDLE, BELT_END]
                        .iter()
                        .enumerate()
                    {
                        let state = s.state(name);
                        let pos = [0, 64, z as i32];
                        assert!(
                            s.level()
                                .set_state(pos, state, crate::glue::server::update_all())
                        );
                    }
                    Logistics.level_tick(&mut s.level());
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let mut client = TestClient {
                        server: s,
                        player,
                        head: None,
                        main_hand: None,
                        target: None,
                    };
                    let taken = Some(InteractionResult::Success);
                    let passed = None;
                    let end = ([0, 64, 4], 4.8);
                    let middle = ([0, 64, 2], 2.5);
                    for (held, (pos, z), want) in [
                        (Some("create:andesite_casing"), middle, taken),
                        (Some("create:brass_casing"), middle, taken),
                        (Some(STEEL), middle, taken),
                        (Some("create:copper_casing"), middle, passed),
                        (Some("minecraft:water_bucket"), middle, passed),
                        (Some("minecraft:red_dye"), middle, taken),
                        (Some("minecraft:red_dye"), middle, passed),
                        (Some("minecraft:water_bucket"), middle, taken),
                        (Some("minecraft:stone"), middle, passed),
                        (Some("create:shaft"), end, passed),
                        (Some("create:shaft"), middle, taken),
                        (Some("create:belt_connector"), middle, passed),
                    ] {
                        let stack = held.map(|h| client.server.stack_of(h, 4));
                        let click = |side| {
                            crate::platform::__private::parts_installation::block_click(
                                side,
                                LevelDimension::Overworld,
                                pos,
                                BlockHit::new([0.5, 64.8, z], [0, 1, 0], false),
                                Hand::Main,
                                stack.as_ref(),
                                (PLAYER, 0),
                            )
                        };
                        client.main_hand = stack.clone();
                        client.server.act(PLAYER, stack.as_ref());
                        let state = client.server.level().block_state(pos).unwrap();
                        let answer =
                            predict_use(&mut client, state, &click(LogicalSide::Client), true);
                        assert_eq!(
                            answer,
                            want.or(Some(InteractionResult::TryWithEmptyHand)),
                            "client {held:?}"
                        );
                        let server = &mut client.server;
                        let used = use_block(server, state, &click(LogicalSide::Server));
                        assert_eq!(used, want, "server {held:?}");
                    }
                });
            },
        );
    }
}
