//! Create's copycat panel and step (`content/decoration/copycat`); the rules are
//! `create_engine::copycat`'s. A copycat's material (a block state) and the item it consumed for
//! it (`CopycatBlockEntity`: `material`, `consumedItem`) are kept per level, saved with their
//! column as `create_copycat`. Its block moments are Parts on its blocks
//! (`parts.rs`: `useItemOn`, `getStateForPlacement`, `setPlacedBy` on the copycat items); its
//! block entity (`create:copycat`) carries what clients draw, the material cut to the copycat's
//! box (`CopycatModel`), the copycat base when it holds none. Nothing runs per tick: the level's
//! tick looks only when a copycat was placed, changed or broken, or its material changed.
//!
//! It breaks as its material too (`CopycatBlock.canHarvestBlock`, `getDestroyProgress`): the
//! material's tool rule and its speed for the player.
//!
//! A copycat item clicked on its kind places the next one beside it (`CopycatPanelBlock` and
//! `CopycatStepBlock`'s placement helpers). A copycat sounds as its material (`sound.rs`).
//!
//! It glows and slides as its material (`CopycatBlock.getLightEmission`, `getFriction`), on
//! either side: its light from what its block entity shows, its friction from what each side
//! shows (`shown.rs`). The light is asked again when the material changes, on the server and on
//! a client as the material reaches it (`CopycatBlockEntity.updateLight`, `check_light`), so it
//! glows at once.
//!
//! It presents no material to its neighbours' connected textures (`CopycatBlock.getAppearance`):
//! the appearance mask can't pick the face being drawn (`API_GAPS.md`).
//!
//! A copycat's block model is not drawn (`render_shape` `ENTITYBLOCK_ANIMATED` in its
//! declaration): its block entity draws the material cut to its box, or the copycat base when it
//! holds none. The wrench takes the material off with its break particles and sound (rebuilt as
//! `levelEvent(2001)` shows them, `ServerLevel::destroy_effect`), the item it consumed going back to the player
//! outside creative (`onWrenched`), and a sneaking wrench does so before it picks the copycat up.

mod body;
pub(super) mod parts;
mod sound;
pub(crate) use parts::{helper_target, placed};

use super::persist;
use super::server::ServerLevel;
use super::states;
use super::subsystem::Subsystem;
use super::world::level_index;
use crate::glue::names::Named as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    BlockEntityTypeKey, BlockState, BreakBlockEvent, ClientHost, Command, CommandArgumentValue,
    Compound, Flow, HostBlockStates, ItemStack, LevelRef, Registrar, RegistrationContext,
    ServerHost, Tag, Text,
};
use create_engine::Block;
use create_engine::copycat::{self as cc, Shape, Special};
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// The key of a column's copycats in its saved data.
const KEY: &str = "create_copycat";

/// The block entity type of the copycat panel and step.
pub const TYPE: &str = "create:copycat";

/// The block entity data clients draw from: the material's state text (empty for the base) and
/// its `CopycatSpecialCases` (0 none, 1 bars, 2 trapdoor), and a bars panel's `HIDDEN` sides.
const MATERIAL: &str = "Material";
const SPECIAL: &str = "Special";
/// A bars panel's sides whose culled faces it leaves out (`create_engine::copycat::side_bit`),
/// worked out on the server so that a neighbour's change gives its block entity new data.
const HIDDEN: &str = "Hidden";

static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

/// A copycat's block entity (`CopycatBlockEntity`): its material (None: the copycat base) and
/// the item it consumed for it (`consumedItem`, one, kept with its components).
#[derive(Clone, Default)]
struct Copycat {
    material: Option<BlockState>,
    item: Option<ItemStack>,
}

#[derive(Default)]
struct Dim {
    copycats: HashMap<[i32; 3], Copycat>,
    /// Copycats placed, changed or broken: position, engine state now, and the item of the
    /// copycat that was there and is another block now.
    changes: Vec<([i32; 3], u32, Option<ItemStack>)>,
    /// Copycats whose block entity must show its material again.
    shown: Vec<[i32; 3]>,
    /// The bars panels a structure is taking: their sides toward bars panels riding with them.
    carried_hidden: HashMap<[i32; 3], u8>,
}

thread_local! {
    static COPYCATS: RefCell<HashMap<usize, Dim>> = RefCell::new(HashMap::new());
    /// A client's copycats and tanks whose block entity data just arrived: their light is asked
    /// again at the next client tick (`CopycatBlockEntity.read` -> `redraw` -> `updateLight`,
    /// `FluidTankBlockEntity.read`).
    static RELIGHT: RefCell<Vec<(LevelRef, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// A client's block at `pos` may shine differently: ask its light again once the client level is
/// writable.
pub(in crate::glue) fn relight(level: LevelRef, pos: [i32; 3]) {
    RELIGHT.with_borrow_mut(|q| q.push((level, pos)));
}

fn with<R>(dim: usize, f: impl FnOnce(&mut Dim) -> R) -> R {
    COPYCATS.with_borrow_mut(|d| f(d.entry(dim).or_default()))
}

/// `CopycatBlockEntity.getMaterial` of the copycat at `pos`; None for the copycat base.
pub(crate) fn material_at(dim: usize, pos: [i32; 3]) -> Option<BlockState> {
    with(dim, |d| d.copycats.get(&pos).and_then(|c| c.material))
}

fn shown(dim: usize, pos: [i32; 3]) {
    with(dim, |d| d.shown.push(pos));
}

/// The copycat block `block` is, if it is one.
fn copycat_block(block: crate::platform::BlockKey) -> Option<Block> {
    [Block::CopycatPanel, Block::CopycatStep]
        .into_iter()
        .find(|b| states::key(*b) == block)
}

fn is_copycat_id(id: u32) -> bool {
    states::state(id).is_some_and(|s| copycat_block(s.block()).is_some())
}

/// A copycat's shape from its block state (`facing`, a step's `half`).
fn shape_of(host: &dyn crate::platform::Host, state: BlockState) -> Option<Shape> {
    let block = copycat_block(state.block())?;
    let facts = host.block_states();
    let prop = |k: &str| state.property(&facts, k).ok().flatten().map(str::to_owned);
    let facing = prop("facing").as_deref().and_then(cc::dir_named);
    Some(match block {
        Block::CopycatPanel => Shape::Panel(facing.unwrap_or(Dir::Up)),
        _ => Shape::Step {
            facing: facing.unwrap_or(Dir::South),
            top: prop("half").as_deref() == Some("top"),
        },
    })
}

fn center(pos: [i32; 3]) -> [f64; 3] {
    pos.map(|v| f64::from(v) + 0.5)
}

/// `state` with `key` set to `value`, when it has that property and allows the value.
fn with_prop(
    host: &dyn crate::platform::Host,
    state: BlockState,
    key: &str,
    value: &str,
) -> Option<BlockState> {
    state.with(&host.block_states(), key, value).ok()
}

pub struct Copycats;

/// What a moving structure carries for a copycat (`Subsystem::carry_out`), and its block entity
/// keeps.
const CARRIED_MATERIAL: &str = "CopycatMaterial";
const CARRIED_ITEM: &str = "CopycatItem";
/// A carried bars panel's sides toward a carried bars panel facing the same way: the `HIDDEN`
/// of the structure it rides.
pub(super) const CARRIED_HIDDEN: &str = "CopycatHidden";

/// `CopycatBlockEntity.writeSafe`: the material and consumed item without its component patch.
/// Use the same field names that `save_entities` and `load_entity` own.
pub(crate) fn schematic_safe_data(
    block: crate::platform::BlockKey,
    mut data: Compound,
) -> Option<Compound> {
    copycat_block(block)?;
    data.retain(|key, _| key == &CARRIED_MATERIAL.into() || key == &CARRIED_ITEM.into());
    if let Some(Tag::Compound(item)) = data.get_mut(&CARRIED_ITEM.into()) {
        item.remove(&"components".into());
    }
    Some(data)
}

impl Subsystem for Copycats {
    fn draw_carried(
        &self,
        host: &dyn crate::platform::ClientHost,
        block: Block,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        if matches!(block, Block::CopycatPanel | Block::CopycatStep) {
            parts::draw_carried(host, event);
        }
        false
    }

    /// The bars panels about to ride: the sides each hides toward one that rides with it
    /// (`hidesNeighborFace` in the structure's own world), kept for its `carry_out`.
    fn carry_begin(&self, lv: &mut ServerLevel<'_>, positions: &HashSet<[i32; 3]>) {
        let hidden: Vec<([i32; 3], u8)> = positions
            .iter()
            .filter_map(|&p| {
                let f = bars_panel(lv, p)?;
                let mask = bars_hidden(lv, p, f, |n| positions.contains(&n));
                (mask != 0).then_some((p, mask))
            })
            .collect();
        with(lv.dim, |d| d.carried_hidden = hidden.into_iter().collect());
    }

    /// A copycat's material and the item it took ride with it (`CopycatBlockEntity.write`), the
    /// material turned with the structure (`CopycatBlockEntity.transform`), and a bars panel's
    /// sides toward the bars panels riding with it.
    fn carry_out(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], _b: Block, out: &mut Compound) {
        let (c, hidden) = with(lv.dim, |d| {
            (d.copycats.remove(&pos), d.carried_hidden.remove(&pos))
        });
        let Some(c) = c else {
            return;
        };
        if let Some(mask) = hidden {
            out.insert(CARRIED_HIDDEN.into(), Tag::Byte(mask as i8));
        }
        let host = &*lv.host;
        if let Some(m) = c.material.and_then(|m| host.block_state_string(m)) {
            out.insert(CARRIED_MATERIAL.into(), Tag::String(m.as_str().into()));
        }
        if let Some(item) = c.item.and_then(|i| i.to_nbt(host)) {
            out.insert(CARRIED_ITEM.into(), Tag::Compound(item));
        }
    }

    fn carry_saved(
        &self,
        host: &dyn crate::platform::Host,
        _state: crate::platform::BlockState,
        block: Block,
        own: &Compound,
        out: &mut Compound,
    ) {
        if !matches!(block, Block::CopycatPanel | Block::CopycatStep) {
            return;
        }
        if let Some(Tag::Compound(item)) = own.get(&CARRIED_ITEM.into())
            && !item.is_empty()
        {
            out.insert(CARRIED_ITEM.into(), Tag::Compound(item.clone()));
        }
        if let Some(Tag::String(m)) = own.get(&CARRIED_MATERIAL.into())
            && host.block_state_id(&m.to_string_lossy()).is_some()
        {
            out.insert(CARRIED_MATERIAL.into(), Tag::String(m.clone()));
        }
    }

    fn carry_in(
        &self,
        lv: &mut ServerLevel<'_>,
        pos: [i32; 3],
        b: Block,
        data: &Compound,
        turn: create_engine::contraption::Transform,
    ) {
        if !matches!(b, Block::CopycatPanel | Block::CopycatStep) {
            return;
        }
        let host = &*lv.host;
        let material = match data.get(&CARRIED_MATERIAL.into()) {
            Some(Tag::String(m)) => host.block_state_id(&m.to_string_lossy()),
            _ => None,
        };
        let material = match (material, turn.quarter_axis()) {
            (Some(m), Some((quarter, axis))) => {
                Some(crate::glue::trains::turned_state(host, m, quarter, axis))
            }
            (m, _) => m,
        };
        let item = match data.get(&CARRIED_ITEM.into()) {
            Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
            _ => None,
        };
        if material.is_none() && item.is_none() {
            return;
        }
        with(lv.dim, |d| {
            d.copycats.insert(pos, Copycat { material, item });
            d.shown.push(pos);
        });
    }

    /// The item of a copycat that could not go back.
    fn carry_drops(&self, lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
        match data.get(&CARRIED_ITEM.into()) {
            Some(Tag::Compound(c)) => ItemStack::from_nbt(&*lv.host, c).into_iter().collect(),
            _ => Vec::new(),
        }
    }

    /// The wrench on a copycat: `CopycatBlock.onWrenched`
    /// takes its material off and it never turns; `onSneakWrenched` takes it off before the
    /// wrench picks the block up.
    fn wrench_used(
        &self,
        lv: &mut ServerLevel<'_>,
        player: crate::platform::PlayerRef,
        pos: [i32; 3],
        block: Block,
        _clicked: create_engine::kinetics::Dir,
        _point: [f64; 3],
        sneaking: bool,
    ) -> bool {
        if !matches!(block, Block::CopycatPanel | Block::CopycatStep) {
            return false;
        }
        parts::wrench(lv, pos, player);
        !sneaking
    }

    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        for block in [Block::CopycatPanel, Block::CopycatStep] {
            states::block_part(r, block, parts::CopycatBlock);
            states::block_part(r, block, sound::CopycatSound);
            let item = r.item_key(&format!("create:{}", block.name()));
            r.item_part(item, parts::CopycatItem);
        }
        let kind = r
            .block_entity_type(TYPE)
            .blocks(&["create:copycat_panel", "create:copycat_step"])
            .build();
        let _ = KIND.set(kind);
        super::entity_data::attach(r, &kind);
        if let Err(e) = r.block_entity_part(&kind, parts::CopycatEntity) {
            crate::create_log!("[create] the copycat block entity's part was refused: {e:?}");
        }
    }

    fn world_closed(&self) {
        COPYCATS.with_borrow_mut(HashMap::clear);
    }

    fn client_reset(&self) {
        RELIGHT.with_borrow_mut(Vec::clear);
    }

    /// A client re-asks the light of each copycat and tank whose data just reached it.
    fn client_tick(&self, host: &mut dyn ClientHost) {
        let pending = RELIGHT.with_borrow_mut(std::mem::take);
        for (level, pos) in pending {
            let _ = level.check_light(&mut *host, pos);
        }
    }

    fn broken_for_landing(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], old: u32) -> bool {
        if is_copycat_id(old)
            && let Some(item) = with(lv.dim, |d| d.copycats.remove(&pos)?.item)
        {
            drop_item(lv, pos, item);
        }
        true
    }

    /// One state lookup for each Create block changed. A copycat replaced by another block goes
    /// at once (`onRemove`), so data given to the new one is not taken for its own.
    fn block_changed(
        &self,
        dim: usize,
        pos: [i32; 3],
        old: u32,
        new: u32,
        flags: crate::platform::BlockUpdateFlags,
    ) {
        if is_copycat_id(old) || is_copycat_id(new) {
            let block = |id: u32| states::state(id).and_then(|s| copycat_block(s.block()));
            let was = block(old);
            with(dim, |d| {
                let gone = (was.is_some() && was != block(new))
                    .then(|| d.copycats.remove(&pos)?.item)
                    .flatten()
                    .filter(|_| !crate::glue::keeps_contents(old, new, flags));
                d.changes.push((pos, new, gone));
            });
        }
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        tick(lv);
    }

    fn chunk_load(&self, lv: &mut ServerLevel<'_>, _chunk: [i32; 2], data: &Compound) {
        load(lv, data);
    }

    fn save_entities(
        &self,
        lv: &ServerLevel<'_>,
        chunk: [i32; 2],
        out: &mut super::entity_data::Entities,
    ) {
        save_entities(lv, chunk, out);
    }

    fn reads_gone(&self) -> bool {
        true
    }

    fn load_entity(&self, lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
        if matches!(block, Block::CopycatPanel | Block::CopycatStep) {
            load_entity(lv, pos, block, tag);
        }
    }

    fn forget_held(&self, dim: usize, pos: [i32; 3], _block: Block) {
        with(dim, |d| d.copycats.remove(&pos));
    }

    fn saved_keys(&self, block: Block) -> &'static [&'static str] {
        if matches!(block, Block::CopycatPanel | Block::CopycatStep) {
            &[CARRIED_ITEM, CARRIED_MATERIAL]
        } else {
            &[]
        }
    }

    fn chunk_unload(&self, dim: usize, chunk: [i32; 2]) {
        let outside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] != chunk;
        with(dim, |d| {
            d.copycats.retain(|p, _| outside(p));
            d.shown.retain(outside);
        });
    }

    /// `playerWillDestroy`: a creative player breaking a copycat keeps its item from dropping.
    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        if event.cancelled
            || super::items::wrench::asking()
            || copycat_block(event.state.block()).is_none()
        {
            return Flow::Continue;
        }
        let Some(player) = host.players().acting_player() else {
            return Flow::Continue;
        };
        if player.is_creative(&*host) != Some(true) {
            return Flow::Continue;
        }
        let dim = player
            .dimension(&*host)
            .and_then(|d| level_index(&d.to_string()));
        if let Some(dim) = dim {
            with(dim, |d| {
                if let Some(c) = d.copycats.get_mut(&event.pos) {
                    c.item = None;
                }
            });
        }
        Flow::Continue
    }

    /// `create_debug copycat <x> <y> <z>`: what a copycat holds, for a headless proof.
    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        commands.push(Command::op("create_debug copycat <pos:block_pos>", 2));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let c = event.command;
        if c.literals
            .iter()
            .map(String::as_str)
            .ne(["create_debug", "copycat"])
        {
            return Flow::Continue;
        }
        let Some(&CommandArgumentValue::BlockPos(pos)) = c.argument("pos") else {
            return Flow::Continue;
        };
        let dim = c
            .dimension
            .id(&*host)
            .map(str::to_owned)
            .and_then(|d| level_index(&d));
        let line = match dim.and_then(|dim| with(dim, |d| d.copycats.get(&pos).cloned())) {
            Some(cat) => format!(
                "copycat at {} {} {}: {} ({})",
                pos[0],
                pos[1],
                pos[2],
                cat.material
                    .and_then(|m| host.block_state_string(m))
                    .unwrap_or_else(|| cc::BASE.to_owned()),
                cat.item
                    .map_or_else(|| "no item".to_owned(), |s| s.item().name(&*host))
            ),
            None => format!("no copycat at {} {} {}", pos[0], pos[1], pos[2]),
        };
        let _ = host.commands().feedback(Text::literal(line), false);
        Flow::Cancel
    }
}

#[cfg(test)]
pub(super) fn fill_copycat(pos: [i32; 3], item: ItemStack) {
    with(0, |d| {
        let item = Some(item);
        let material = None;
        d.copycats.insert(pos, Copycat { material, item });
    });
}

#[cfg(test)]
pub(super) fn copycat_item(pos: [i32; 3]) -> Option<ItemStack> {
    with(0, |d| d.copycats.get(&pos)?.item.clone())
}

fn drop_item(lv: &mut ServerLevel<'_>, pos: [i32; 3], item: ItemStack) {
    let [x, y, z] = center(pos);
    let _ = lv
        .level
        .spawn_item_with_motion(&mut *lv.host, x, y, z, item, [0.0; 3], 10);
    persist::mark_pos_unsaved(lv.dim, pos);
}

/// The items of copycats that are gone drop.
fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let gone: Vec<([i32; 3], ItemStack)> = COPYCATS.with_borrow_mut(|d| {
        let changes = d.get_mut(&lv.dim).map(|d| d.changes.iter_mut());
        let items = changes.into_iter().flatten();
        items
            .filter_map(|(p, _, i)| Some((*p, i.take()?)))
            .collect()
    });
    let any = !gone.is_empty();
    for (pos, item) in gone {
        drop_item(lv, pos, item);
    }
    any
}

/// Copycats placed (an empty one, unless the placement gave it a material), changed or broken
/// (`onRemove` with another block: its item drops); then each block entity whose copycat
/// changed shows its material. Nothing runs without a change.
fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    drop_gone(lv);
    let (changes, list) = COPYCATS.with_borrow_mut(|d| match d.get_mut(&dim) {
        Some(d) if !d.changes.is_empty() || !d.shown.is_empty() => {
            (std::mem::take(&mut d.changes), std::mem::take(&mut d.shown))
        }
        _ => (Vec::new(), Vec::new()),
    });
    if changes.is_empty() && list.is_empty() {
        return;
    }
    let mut list = list;
    for (pos, new, _) in changes {
        if is_copycat_id(new) && lv.block(pos) == new {
            with(dim, |d| {
                d.copycats.entry(pos).or_default();
            });
        }
        list.push(pos);
    }
    // A bars panel hides its face toward a neighbouring one: each bars panel beside a change
    // shows again.
    let near: Vec<[i32; 3]> = with(dim, |d| {
        list.iter()
            .flat_map(|p| {
                Dir::ALL.map(|side| {
                    let o = side.offset();
                    [p[0] + o[0], p[1] + o[1], p[2] + o[2]]
                })
            })
            .filter(|n| d.copycats.contains_key(n))
            .collect()
    });
    let near: Vec<[i32; 3]> = near
        .into_iter()
        .filter(|&n| bars_panel(lv, n).is_some())
        .collect();
    list.extend(near);
    list.sort_unstable();
    list.dedup();
    for pos in list {
        show(lv, pos);
    }
}

/// The `CopycatSpecialCases` of the copycat material at `pos`, if it holds one.
fn special_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Special> {
    let material = material_at(lv.dim, pos)?;
    body::candidate(&*lv.host, lv.level, material, pos)
        .as_ref()
        .map(Special::of)
}

/// What clients draw a copycat of the material `saved` (its state's text) from.
pub(crate) fn shown_material(
    host: &dyn crate::platform::Host,
    level: LevelRef,
    saved: &str,
) -> Compound {
    let special = host
        .block_state_id(saved)
        .and_then(|material| body::candidate(host, level, material, [0; 3]))
        .map_or(Special::None, |c| Special::of(&c));
    Compound::from([
        (MATERIAL.into(), Tag::String(saved.into())),
        (SPECIAL.into(), Tag::Byte(special_code(special))),
    ])
}

fn special_code(special: Special) -> i8 {
    match special {
        Special::None => 0,
        Special::Bars => 1,
        Special::Trapdoor => 2,
    }
}

/// The facing of the copycat panel at `pos` if its material is bars.
fn bars_panel(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Dir> {
    if special_at(lv, pos) != Some(Special::Bars) {
        return None;
    }
    match lv.block_state(pos).and_then(|st| shape_of(&*lv.host, st)) {
        Some(Shape::Panel(f)) => Some(f),
        _ => None,
    }
}

/// The sides a bars panel at `pos` facing `facing` leaves out: those toward a bars panel facing
/// the same way (`CopycatPanelBlock.hidesNeighborFace`), of the neighbours `counts` takes in.
fn bars_hidden(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    facing: Dir,
    counts: impl Fn([i32; 3]) -> bool,
) -> u8 {
    let beside = Dir::ALL.map(|side| {
        let o = side.offset();
        let n = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
        counts(n).then(|| bars_panel(lv, n)).flatten()
    });
    cc::bars_hidden_sides(facing, beside)
}

/// What the copycat at `pos` shows, put in its block entity for its clients, and its light
/// checked again (`CopycatBlockEntity.redraw`, `updateLight`).
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let material = material_at(lv.dim, pos);
    let special = special_at(lv, pos);
    let text = material
        .and_then(|m| lv.host.block_state_string(m))
        .unwrap_or_default();
    let hidden = match (
        special,
        lv.block_state(pos).and_then(|st| shape_of(&*lv.host, st)),
    ) {
        (Some(Special::Bars), Some(Shape::Panel(f))) => bars_hidden(lv, pos, f, |_| true),
        _ => 0,
    };
    let special = special_code(special.unwrap_or_default());
    let data = Compound::from([
        (MATERIAL.into(), Tag::String(text.as_str().into())),
        (SPECIAL.into(), Tag::Byte(special)),
        (HIDDEN.into(), Tag::Byte(hidden as i8)),
    ]);
    let _ = entity.merge_data(&mut *lv.host, data);
    let _ = lv.level.check_light(&mut *lv.host, pos);
}

/// `CopycatBlockEntity.setMaterial`: a new block takes the orientation of a neighbour copycat
/// of the same state already showing that block; then clients are told.
pub(crate) fn set_material(lv: &mut ServerLevel<'_>, pos: [i32; 3], material: BlockState) {
    let dim = lv.dim;
    let own = lv.block_state(pos);
    let current = material_at(dim, pos);
    let mut material = material;
    if current.map(BlockState::block) != Some(material.block()) {
        for side in Dir::ALL {
            let o = side.offset();
            let n = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
            if lv.block_state(n) != own {
                continue;
            }
            let other = material_at(dim, n);
            if let Some(other) = other
                && other.block() == material.block()
            {
                material = other;
                break;
            }
        }
    }
    with(dim, |d| {
        d.copycats.entry(pos).or_default().material = Some(material);
        d.shown.push(pos);
    });
}

/// A column's copycats (`CopycatBlockEntity.write`: `Material` and `Item`), as `create_copycat`:
/// `Pos` (three ints each), `Materials` (state text, empty for none) and `Items` (one compound
/// each, empty for none).
/// `CopycatBlockEntity.write` of column `chunk`'s copycats: its `Item` and `Material` (its
/// state's text), under the keys a moving structure carries them by.
fn save_entities(lv: &ServerLevel<'_>, chunk: [i32; 2], out: &mut super::entity_data::Entities) {
    let inside = |p: &[i32; 3]| [p[0] >> 4, p[2] >> 4] == chunk;
    let host = &*lv.host;
    COPYCATS.with_borrow(|d| {
        let Some(d) = d.get(&lv.dim) else {
            return;
        };
        for (p, c) in d.copycats.iter().filter(|(p, _)| inside(p)) {
            let material = c
                .material
                .and_then(|m| host.block_state_string(m))
                .unwrap_or_default();
            let item = c.item.as_ref().and_then(|s| s.to_nbt(host));
            out.entry(*p).or_default().extend([
                (CARRIED_ITEM.into(), Tag::Compound(item.unwrap_or_default())),
                (
                    CARRIED_MATERIAL.into(),
                    Tag::String(material.as_str().into()),
                ),
            ]);
        }
    });
}

/// `CopycatBlockEntity.read`.
fn load_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let material = match tag.get(&CARRIED_MATERIAL.into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    let item = match tag.get(&CARRIED_ITEM.into()) {
        Some(Tag::Compound(c)) if !c.is_empty() => ItemStack::from_nbt(&*lv.host, c),
        _ => None,
    };
    let here = lv.block_state(pos).map(|s| copycat_block(s.block()));
    if here.is_some_and(|b| b != Some(block)) {
        // A copy broken before its data was read.
        if let Some(item) = item {
            drop_item(lv, pos, item);
        }
        return;
    }
    restore(lv, pos, &material, item);
}

/// The `create_copycat` an older version saved with the column, back.
fn load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::Compound(data)) = data.get(&KEY.into()) else {
        return;
    };
    let Some(Tag::IntArray(pos)) = data.get(&"Pos".into()) else {
        return;
    };
    let list = |key: &str| match data.get(&key.into()) {
        Some(Tag::List(l)) => l.to_vec(),
        _ => Vec::new(),
    };
    let materials: Vec<String> = list("Materials")
        .iter()
        .map(|t| match t {
            Tag::String(s) => s.to_string_lossy(),
            _ => String::new(),
        })
        .collect();
    let items = list("Items");
    for (i, saved) in cc::load(pos, &materials).into_iter().enumerate() {
        let item = match items.get(i) {
            Some(Tag::Compound(c)) if !c.is_empty() => ItemStack::from_nbt(&*lv.host, c),
            _ => None,
        };
        restore(lv, saved.pos, &saved.material, item);
    }
}

/// `CopycatBlockEntity.read`'s check: whether `item` gives a copycat of `state` at `pos` its
/// saved `material`.
pub(crate) fn gives(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    state: BlockState,
    item: &ItemStack,
    material: BlockState,
) -> bool {
    let host = &*lv.host;
    let given = shape_of(host, state)
        .and_then(|shape| body::accepted(host, lv.level, pos, shape, item, None));
    let name = |s: BlockState| s.block().name(host);
    cc::keeps_material(
        given.map(|g| name(g.0)).as_deref(),
        given.is_some(),
        &name(material),
    )
}

/// A copycat read back (`read`, a server's: a material stays only while its saved item still
/// gives it), shown again.
fn restore(lv: &mut ServerLevel<'_>, pos: [i32; 3], material: &str, item: Option<ItemStack>) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    if shape_of(&*lv.host, state).is_none() {
        return;
    }
    let material = lv.host.block_state_id(material);
    let keep = match (material, &item) {
        (Some(m), Some(it)) => gives(lv, pos, state, it, m),
        _ => false,
    };
    let c = if keep {
        Copycat { material, item }
    } else {
        Copycat::default()
    };
    with(lv.dim, |d| {
        d.copycats.insert(pos, c);
        d.shown.push(pos);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::deployer_clicks::{PLAYER, POS, place, run};
    use crate::platform::{GameMode, prelude::ServicesServerHost as _};

    /// `playerWillDestroy` runs for a creative player's own break, not for the wrench's question,
    /// after which another mod may keep the block.
    #[test]
    fn a_wrench_s_question_leaves_a_copycat_its_item() {
        const PANEL: &str = "create:copycat_panel[facing=up,waterlogged=false]";
        run(
            "glue::copycat::tests::a_wrench_s_question_leaves_a_copycat_its_item",
            &[(PANEL, 0)],
            &[],
            |s| {
                place(s, POS, PANEL);
                let copycat = Copycat {
                    material: None,
                    item: Some(s.stack("minecraft:stone", 1)),
                };
                with(0, |d| d.copycats.insert(POS, copycat));
                s.act(PLAYER, None);
                s.set_game_mode(PLAYER, GameMode::Creative);
                let player = s.players().acting_player().unwrap();
                let has_item = || with(0, |d| d.copycats[&POS].item.is_some());
                assert!(!crate::glue::items::wrench::refused(
                    &mut s.level(),
                    player,
                    POS
                ));
                assert!(has_item());
                assert_eq!(player.break_canceled(s, POS), Some(false));
                assert!(!has_item(), "broken by hand");
            },
        );
    }
}
