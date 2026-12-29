//! Belts on the server: their items moving (`BeltInventory.tick`) with what lies past their
//! end, the funnels and tunnels over them and the machines above (`BeltSide`); items put on
//! from beside, above or another belt (`DirectBeltInputBehaviour.handleInsertion`); what is
//! thrown off the end; the items clients draw (`create:belt`).

use super::super::server::{ServerLevel, is_water_source, update_all, with_waterlogged};
use super::super::states;
use super::super::world::with_world;
use super::super::{nearby, net};
use super::arms::{arms_touched, ejector_accepts};
use super::depot::depot_is_empty;
use super::funnel::funnel_at;
use super::items::{self, face};
use super::names;
use super::tunnel::tunnel_state;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::processing::stacks;
use crate::platform::{
    BlockFace, Compound, HostBlockStates, ItemStack, PlayerRef, StateConstraint, SupportType, Tag,
};
use create_engine::belt;
use create_engine::block_use::{Answer, BeltUse};
use create_engine::kinetics::{Axis, Dir};

/// The belt segment `state` is, from the engine's table.
fn segment_of(state: crate::platform::BlockState) -> Option<belt::Segment> {
    let id = states::id(state)?;
    with_world(|w| w.table.belt_segment(id)).flatten()
}

/// The segment state of the belt block at `pos`.
pub(super) fn segment_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<belt::Segment> {
    lv.block_state(pos).and_then(segment_of)
}

/// Whether a belt block's `state` has its casing on.
fn is_cased(lv: &ServerLevel<'_>, state: crate::platform::BlockState) -> bool {
    state
        .property(&lv.host.block_states(), "casing")
        .ok()
        .flatten()
        == Some("true")
}

/// The controller of the belt segment at `pos` and its index along the chain.
fn chain_slot(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<([i32; 3], i32)> {
    let dim = lv.dim;
    with_world(|w| {
        let d = &w.dims[dim];
        let c = *d.belt_of.get(&pos)?;
        let index = d.belts.get(&c)?.chain.iter().position(|p| *p == pos)? as i32;
        Some((c, index))
    })
    .flatten()
}

/// The belt segment at `pos`: its controller, its index along the chain, and its state.
pub fn belt_segment(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<([i32; 3], i32, belt::Segment)> {
    let seg = segment_at(lv, pos)?;
    let (c, index) = chain_slot(lv, pos)?;
    Some((c, index, seg))
}

/// `BeltBlock.useItemOn` (`block_use::belt`) with the stack `held` (`items::key_of`), clicked on
/// `hit` (the face and the point). None where the click passes.
pub fn use_belt_with(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: u128,
    hand: crate::platform::Hand,
    held: Option<&str>,
    hit: (Dir, [f64; 3]),
) -> Option<Answer> {
    let p = crate::glue::player_of(&*lv.host, player)?;
    let part = segment_at(lv, pos)?.part;
    let used = belt_use(&*lv.host, p, hand, held, part)?;
    let done = match used {
        BeltUse::Wrench => {
            return super::slicer::use_wrench(lv, pos, p, hit.0, centred(pos, hit.1));
        }
        BeltUse::Connector => {
            return super::slicer::use_connector(lv, pos, p, centred(pos, hit.1));
        }
        // A dye colours the whole belt, water washes it (`applyColor`); neither is used up.
        BeltUse::Color(dye) => apply_color(lv, pos, dye.map(|d| d.name())),
        BeltUse::Package => use_belt_package(lv, pos, p, hand, held?),
        BeltUse::Take => use_belt(lv, pos, player),
        BeltUse::Shaft => {
            belt_segment(lv, pos).is_some()
                && crate::glue::items::wrench::switch_property(lv, pos, "part", "pulley")
                && crate::glue::items::use_one(&mut *lv.host, p, hand)
        }
        BeltUse::Case(casing) => {
            set_casing(lv, pos, Some(casing));
            update_cover(lv, pos);
            // The casing block's place sound, at 0.8 of its pitch, whether or not it changed.
            casing_sound(lv, pos, casing.block);
            true
        }
    };
    done.then_some(Answer::Success)
}

/// `BeltBlock.useItemOn`'s answer on the client, where nothing changes yet: what a belt carries
/// is the server's, so an empty hand always takes the click and a package never does.
pub(super) fn predict_belt(
    host: &dyn crate::platform::ClientHost,
    segment: belt::Segment,
    click: &crate::platform::BlockClick<'_>,
) -> Option<Answer> {
    let player = host.player(click.player)?;
    let level = host.level(host.dimension())?;
    let held = click.stack.map(|s| items::key_of(host, s));
    let pos = click.pos;
    let shown = super::slicer::ShownBelt {
        host,
        level,
        pos,
        segment,
    };
    let taken = match belt_use(host, player, click.hand, held.as_deref(), segment.part)? {
        BeltUse::Wrench => {
            let face = Dir::from_offset(click.hit.face)?;
            return shown.wrench(player, face, centred(pos, click.hit.point));
        }
        BeltUse::Connector => return shown.connector(centred(pos, click.hit.point)),
        BeltUse::Color(dye) => {
            let data = host.block_entity(level, pos)?.data(host)?;
            color_in(&data).as_deref() != dye.map(|d| d.name())
        }
        BeltUse::Package => false,
        BeltUse::Take => !shown.chain(pos).is_empty(),
        BeltUse::Shaft | BeltUse::Case(_) => true,
    };
    taken.then_some(Answer::Success)
}

/// `block_use::belt` for `player`'s click with `held` (`items::key_of`) on a segment that is
/// `part` of its belt.
fn belt_use(
    host: &dyn crate::platform::Host,
    player: PlayerRef,
    hand: crate::platform::Hand,
    held: Option<&str>,
    part: belt::Part,
) -> Option<BeltUse> {
    let held = held.map(create_engine::arm::item_id);
    let engine_held = crate::glue::items::wrench::engine_held(held);
    create_engine::block_use::belt(
        player.may_build(host) == Some(true),
        crate::glue::items::sneaking(host, player),
        engine_held,
        held.is_some_and(crate::glue::fluids::empties_water),
        hand == crate::platform::Hand::Main,
        part,
        &super::casing::usable(),
    )
}

/// `point` from the centre of the block at `pos`.
fn centred(pos: [i32; 3], point: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| point[i] - f64::from(pos[i]) - 0.5)
}

/// `BeltBlock.useItemOn` with a package: it goes onto the belt's segment from above
/// (`ItemHandlerBeltSegment.insertItem`), one of the stack used. False where the click passes:
/// a belt that carries no items, or no room at that segment.
fn use_belt_package(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    hand: crate::platform::Hand,
    key: &str,
) -> bool {
    if put_on_from_above(lv, pos, key, 1, None, false) != Some(0) {
        return false;
    }
    // `stack.shrink(1)`, creative included.
    let _ = crate::glue::items::shrink_held(&mut *lv.host, player, hand, 1);
    true
}

/// The dye of the belt segment at `pos` (`BeltBlockEntity.color`), None when undyed.
pub fn belt_color(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let e = lv.host.block_entity(lv.level, pos)?;
    color_in(&e.data(&*lv.host)?)
}

/// `BeltBlockEntity.color` in a segment's block entity data.
pub(super) fn color_in(data: &crate::platform::Compound) -> Option<String> {
    match data.get(&super::BELT_COLOR.into()) {
        Some(crate::platform::Tag::String(c)) => {
            Some(c.to_string_lossy().to_string()).filter(|c| !c.is_empty())
        }
        _ => None,
    }
}

/// Dyes the belt segment at `pos` `color` (None: undyed), for its clients to draw.
fn set_segment_color(lv: &mut ServerLevel<'_>, pos: [i32; 3], color: Option<&str>) {
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        let tag = crate::platform::Tag::String(color.unwrap_or("").into());
        let _ = e.merge_data(
            &mut *lv.host,
            crate::platform::Compound::from([(super::BELT_COLOR.into(), tag)]),
        );
    }
}

/// `BeltBlockEntity.applyColor`: every segment of the belt at `pos` takes dye `color` (None:
/// washed clean). False when it already has it (the click passes on).
fn apply_color(lv: &mut ServerLevel<'_>, pos: [i32; 3], color: Option<&str>) -> bool {
    if belt_color(lv, pos).as_deref() == color {
        return false;
    }
    let dim = lv.dim;
    let Some(chain) = with_world(|w| {
        let d = &w.dims[dim];
        Some(d.belts.get(d.belt_of.get(&pos)?)?.chain.clone())
    })
    .flatten() else {
        return false;
    };
    for p in chain {
        set_segment_color(lv, p, color);
    }
    true
}

/// `BeltBlock.useItemOn`'s sound for a casing: the place sound of `block`'s sound type, at
/// `(volume + 1) / 2` and `pitch * 0.8`.
fn casing_sound(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: &str) {
    let Some(state) = lv.host.block_state_id(block) else {
        return;
    };
    let Some(sound) = lv.host.block_states().sound(state) else {
        return;
    };
    let at = pos.map(|v| f64::from(v) + 0.5);
    let _ = lv.level.play_sound(
        &mut *lv.host,
        sound.place.as_str(),
        at,
        crate::platform::SoundSource::Blocks,
        (sound.volume + 1.0) / 2.0,
        sound.pitch * 0.8,
        None,
    );
}

/// The casing the belt segment at `pos` keeps, as its block entity saved it (empty for none).
pub(super) fn saved_casing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<String> {
    let e = lv.host.block_entity(lv.level, pos)?;
    match e.data(&*lv.host)?.get(&super::BELT_CASING.into()) {
        Some(crate::platform::Tag::String(k)) => Some(k.to_string_lossy().to_string()),
        _ => Some(String::new()),
    }
}

/// `BeltBlockEntity.setCasingType`: cases the segment at `pos` in `casing` or takes its casing
/// off (None). The block entity keeps the casing's name (`belt::saved_name`: `andesite`,
/// `brass` or an addon's casing block id) for its clients, who draw the casing (`client`, as
/// `BeltModel` would). A casing it had breaks with its block's particles
/// (`levelEvent(PARTICLES_DESTROY_BLOCK)`), an unknown one's too where the game has its block.
/// Nothing happens where no belt is or the segment already has that casing.
pub fn set_casing(lv: &mut ServerLevel<'_>, pos: [i32; 3], casing: Option<belt::CasingMaterial>) {
    if segment_at(lv, pos).is_none() {
        return;
    }
    let flag = if casing.is_some() { "true" } else { "false" };
    let had = saved_casing(lv, pos).unwrap_or_default();
    let before = super::casing::saved_on_server(&had);
    if before == casing.map_or(belt::SavedCasing::None, belt::SavedCasing::Known) {
        return;
    }
    if let Some(block) = belt::casing_block(&before)
        && let Some(state) = lv.host.block_state_id(block)
    {
        lv.destroy_effect(pos, state);
    }
    if let Some(e) = lv.host.block_entity(lv.level, pos) {
        let name = casing.as_ref().map_or("", belt::saved_name);
        let tag = crate::platform::Tag::String(name.into());
        let _ = e.merge_data(
            &mut *lv.host,
            crate::platform::Compound::from([(super::BELT_CASING.into(), tag)]),
        );
    }
    let _ = crate::glue::items::wrench::switch_property(lv, pos, "casing", flag);
}

/// `BeltBlock.updateCoverProperty`: a cased horizontal segment at `pos` is covered while a block
/// stands on it whose collision box (`isBlockCoveringBelt`) is at least half a block wide each
/// way and starts at its bottom, but for funnels not facing up and tunnels.
pub fn update_cover(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(state) = lv.block_state(pos) else {
        return;
    };
    let Some(seg) = segment_of(state) else {
        return;
    };
    if !is_cased(lv, state) || seg.slope != belt::Slope::Horizontal {
        return;
    }
    let above = [pos[0], pos[1] + 1, pos[2]];
    let excluded = super::info_at(lv, above).is_some_and(|(b, i)| cover_excluded(b, i.facing));
    let covered = !excluded && {
        let cell = [
            f64::from(above[0]),
            f64::from(above[1]),
            f64::from(above[2]),
            f64::from(above[0]) + 1.0,
            f64::from(above[1]) + 1.0,
            f64::from(above[2]) + 1.0,
        ];
        let boxes = crate::glue::collision_boxes(lv.level, &*lv.host, cell).unwrap_or_default();
        boxes_cover_belt(&boxes, cell[1])
    };
    let Some(e) = lv.host.block_entity(lv.level, pos) else {
        return;
    };
    let was = e.data(&*lv.host).is_some_and(|d| {
        matches!(
            d.get(&super::BELT_COVERED.into()),
            Some(crate::platform::Tag::Byte(1))
        )
    });
    if was != covered {
        let tag = crate::platform::Tag::Byte(i8::from(covered));
        let _ = e.merge_data(
            &mut *lv.host,
            crate::platform::Compound::from([(super::BELT_COVERED.into(), tag)]),
        );
    }
}

/// Whether the block `above` a cased belt, facing `facing`, never covers it: tunnels, and
/// funnels not facing up.
fn cover_excluded(above: create_engine::Block, facing: Option<Dir>) -> bool {
    matches!(
        above,
        create_engine::Block::AndesiteTunnel | create_engine::Block::BrassTunnel
    ) || create_engine::funnel::is_funnel(above) && facing != Some(Dir::Up)
}

/// `isBlockCoveringBelt`: whether collision `boxes` above a belt, whose cell starts at height
/// `floor`, are at least half a block wide each way and start at the bottom.
fn boxes_cover_belt(boxes: &[[f64; 6]], floor: f64) -> bool {
    if boxes.is_empty() {
        return false;
    }
    let lo = |k: usize| boxes.iter().map(|b| b[k]).fold(f64::MAX, f64::min);
    let hi = |k: usize| boxes.iter().map(|b| b[k + 3]).fold(f64::MIN, f64::max);
    hi(0) - lo(0) >= 0.5 && hi(2) - lo(2) >= 0.5 && lo(1) <= floor + 1e-6
}

/// `BeltBlock.onWrenched` after `BeltSlicer.useWrench` passed it on: a casing comes off when a
/// side or the bottom is clicked; a pulley clicked on a side becomes a middle segment again, its
/// shaft back to the player outside creative. True when the wrench did something.
pub fn wrench_belt(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: crate::platform::PlayerRef,
    clicked: Dir,
) -> bool {
    let Some(state) = lv.block_state(pos) else {
        return false;
    };
    let Some(seg) = segment_of(state) else {
        return false;
    };
    if chain_slot(lv, pos).is_none() {
        return false;
    }
    if is_cased(lv, state) && clicked != Dir::Up {
        set_casing(lv, pos, None);
        return true;
    }
    if seg.part == belt::Part::Pulley && clicked.axis() != Axis::Y {
        if crate::glue::items::wrench::switch_property(lv, pos, "part", "middle")
            && !crate::glue::items::creative(&*lv.host, player)
            && let Some(shaft) = items::stack_of(&*lv.host, "create:shaft", 1)
        {
            crate::glue::items::give_back(&mut *lv.host, player, shaft);
        }
        return true;
    }
    false
}

/// `BeltBlock.useItemOn` with an empty main hand: every item within reach of the segment's
/// centre goes to the player. True when the click was the belt's.
pub fn use_belt(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: u128) -> bool {
    let Some((c, index, _)) = belt_segment(lv, pos) else {
        return false;
    };
    let dim = lv.dim;
    let taken = with_world(|w| {
        let b = w.dims[dim].belts.get_mut(&c)?;
        let taken = b.items.take_within(index as f32 + 0.5, 0.55);
        if !taken.is_empty() {
            w.belt_mutated(dim, c);
        }
        Some(taken)
    })
    .flatten()
    .unwrap_or_default();
    if taken.is_empty() {
        return true;
    }
    for i in taken {
        if let Some(s) = belt_stack(lv, &i) {
            items::give(&mut *lv.host, player, s);
        }
    }
    let pitch = 1.0 + items::random_angle(lv, pos) as f32 / 360.0;
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item.pickup",
        pos.map(|v| f64::from(v) + 0.5),
        crate::platform::SoundSource::Players,
        0.2,
        pitch,
        None,
    );
    true
}

/// How a belt names `stack` (`belt_stack` turns it back): by `items::key_of`, its components kept
/// (a package, a potion, a named or damaged item), a sequenced assembly's progress apart.
pub fn belt_name(
    host: &dyn crate::platform::Host,
    stack: &ItemStack,
) -> (String, Option<create_engine::sequenced::Progress>) {
    crate::glue::processing::name_of(host, stack)
}

/// A belt item as a stack, its sequenced assembly progress with it.
pub fn belt_stack(lv: &ServerLevel<'_>, item: &belt::Item) -> Option<ItemStack> {
    let mut stack = items::stack_of(&*lv.host, &item.item, u32::from(item.count))?;
    if let Some(p) = &item.progress {
        stacks::mark(&mut stack, p);
    }
    Some(stack)
}

/// `item` as a belt keeps it: a sequenced assembly's progress its name holds beside it.
fn apart(item: &belt::Item) -> belt::Item {
    let mut item = item.clone();
    if item.progress.is_none()
        && let Some((name, progress)) = stacks::split_name(&item.item)
    {
        item.item = name.into();
        item.progress = Some(progress);
    }
    item
}

/// As much of `item` as one of the game's slots holds, for a depot, chute or brass tunnel to
/// take: Create's own hold a stack of any size.
pub fn slot_part(host: &dyn crate::platform::Host, item: &belt::Item) -> belt::Item {
    belt::Item {
        count: item.count.min(items::stack_limit(host, &item.item)),
        ..item.clone()
    }
}

/// Puts `count` of item `id` (an angle drawn for it, a sequenced assembly's `progress` with it)
/// onto belt segment `pos` from above (`ItemHandlerBeltSegment.insertItem`:
/// `canInsertAt(segment)`). The count left; None when no belt that carries items is there.
/// `simulate`: only how much it would take.
pub fn put_on_from_above(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    id: &str,
    count: u8,
    progress: Option<create_engine::sequenced::Progress>,
    simulate: bool,
) -> Option<u8> {
    if !belt_segment(lv, pos)?.2.transports() {
        return None;
    }
    let Some(put) = from_above(lv, pos, id, count, progress) else {
        return Some(count);
    };
    let dim = lv.dim;
    let n = put.item.count;
    let added = with_world(|w| {
        if !w.belt_can_insert(dim, put.controller, put.index, Dir::Up, put.movement)? {
            return None;
        }
        if simulate {
            return Some(());
        }
        w.dims[dim]
            .belts
            .get_mut(&put.controller)?
            .items
            .add(put.item);
        w.belt_mutated(dim, put.controller);
        Some(())
    })
    .flatten();
    Some(if added.is_some() { count - n } else { count })
}

/// What `insertItem` puts onto the belt at `pos` from above.
pub struct FromAbove {
    pub controller: [i32; 3],
    pub index: i32,
    pub movement: Dir,
    pub item: belt::Item,
}

/// The `TransportedItemStack` `insertItem` makes of `count` of `id` for segment `pos`: limited
/// to one stack, half a segment in, a sixteenth back against the belt's movement. None when no
/// belt that carries items is there.
pub fn from_above(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    id: &str,
    count: u8,
    progress: Option<create_engine::sequenced::Progress>,
) -> Option<FromAbove> {
    let (c, index, seg) = belt_segment(lv, pos)?;
    if !seg.transports() {
        return None;
    }
    let dim = lv.dim;
    let n = count.min(items::stack_limit(&*lv.host, id));
    let rpm = with_world(|w| w.speed(dim, c)).flatten().unwrap_or(0.0);
    let angle = items::random_angle(lv, pos);
    let up = items::upright(&*lv.host, id);
    with_world(|w| {
        let positive = w.belt_positive(dim, c)?;
        let b = w.dims[dim].belts.get(&c)?;
        let mut i = belt::Item::new(id, n, angle, up);
        i.progress = progress;
        i.inserted_at = index;
        i.inserted_from = Some(Dir::Up);
        i.position = index as f32 + 0.5 + if positive { -1.0 } else { 1.0 } / 16.0;
        Some(FromAbove {
            controller: c,
            index,
            movement: belt::movement_facing(rpm, b.segment.facing),
            item: apart(&i),
        })
    })
    .flatten()
}

/// `DirectBeltInputBehaviour.handleInsertion` at `next`, the item moving toward `side`: a
/// depot or a belt there. What is left of it, None when nothing there takes items.
pub fn insert_into(
    lv: &mut ServerLevel<'_>,
    next: [i32; 3],
    side: Dir,
    item: &belt::Item,
) -> Option<u8> {
    insert_into_from(lv, next, side, item, true)
}

/// `insert_into` for a stack that comes from a belt behind (`from_belt`: Create's smoother
/// hand-over starts it a quarter block back) or from elsewhere (a funnel).
pub fn insert_into_from(
    lv: &mut ServerLevel<'_>,
    next: [i32; 3],
    side: Dir,
    item: &belt::Item,
    from_belt: bool,
) -> Option<u8> {
    handle_insertion(lv, next, side, item, from_belt, false)
}

/// `DirectBeltInputBehaviour.handleInsertion(stack, side, simulate)` at `next`: what is left of
/// `item` (moving toward `side`) after what takes items there takes it, or (`simulate`) would;
/// None when nothing there takes items.
pub fn handle_insertion(
    lv: &mut ServerLevel<'_>,
    next: [i32; 3],
    side: Dir,
    item: &belt::Item,
    from_belt: bool,
    simulate: bool,
) -> Option<u8> {
    let dim = lv.dim;
    // An item drain takes it as a depot would (the fluids subsystem's).
    if with_world(|w| w.dims[dim].drains.contains_key(&next)) == Some(true) {
        let name = stacks::whole_name(&*lv.host, &item.item, item.progress.as_ref());
        return super::super::fluids::insert_into_drain_sim(
            lv, next, side, &name, item.count, simulate,
        );
    }
    // So do upward saws, basins, millstones and crushing wheels (processing's).
    if let Some(left) = super::super::processing::belt_input_sim(lv, next, side, item, simulate) {
        return Some(left);
    }
    if let Some(f) = funnel_at(lv, next) {
        return Some(funnel_direct_input(lv, next, f, item, simulate));
    }
    if let Some((block, powered)) = super::chute::chute_at(lv, next) {
        return Some(chute_direct_input(lv, next, block, powered, item, simulate));
    }
    let is_depot = with_world(|w| w.dims[dim].depots.contains_key(&next)) == Some(true);
    if is_depot {
        // DepotBehaviour.tryInsertingFromSide: the stack comes in at the edge it crossed (at
        // the centre from above or below), its angle, side offset and fan progress kept.
        let held = create_engine::depot::Held {
            position: if side.axis() == Axis::Y { 0.5 } else { 0.0 },
            from: create_engine::depot::Side::from_dir(side),
            angle: item.angle,
            side_offset: item.side_offset,
            locked: false,
            fan: item.fan,
        };
        // An ejector merges onto what it holds, up to its stack size (`enableMerging`): onto a
        // held stack it slides in on its own (`incoming`).
        let mut item = item.clone();
        let mut rest = 0;
        let empty = depot_is_empty(lv, next);
        let ejector = super::arms::is_ejector(dim, next);
        if ejector {
            let name = stacks::whole_name(&*lv.host, &item.item, item.progress.as_ref());
            let left = super::arms::depot_insert(lv, next, &name, item.count, held, true);
            if left == item.count || simulate {
                return Some(left);
            }
            if !empty {
                return Some(super::arms::depot_insert(
                    lv, next, &name, item.count, held, false,
                ));
            }
            item.count -= left;
            rest = left;
        }
        let item = &item;
        // DepotBehaviour.tryInsertingFromSide: only into an empty depot (an ejector's only
        // while charged, `canAcceptItems`).
        if !empty || !ejector_accepts(dim, next) || !super::depot::accepts(dim, next, &item.item) {
            return Some(item.count);
        }
        // `DepotBehaviour.insert` (`stackTooLarge`): one full stack, the rest given back.
        let put = slot_part(&*lv.host, item);
        if simulate {
            return Some(item.count - put.count);
        }
        let stack = belt_stack(lv, &put)?;
        if !items::set_slot(lv, next, 0, Some(stack)) {
            return None;
        }
        with_world(|w| w.depot_put(dim, next, Some(held)));
        if !ejector {
            super::depot::arrival_sound(lv, next, &held);
        }
        return Some(rest + item.count - put.count);
    }
    // BeltBlockEntity.tryInsertingFromSide on the next belt.
    let Some((c2, index, seg2)) = belt_segment(lv, next) else {
        // A belt segment whose chain has not formed has no controller to insert into: the
        // behaviour gives the stack back untouched.
        if with_world(|w| w.block_at(lv.dim, next)) == Some(Some(create_engine::Block::Belt)) {
            return Some(item.count);
        }
        // Another mod's block (`create::api::belt_input`).
        let input = super::belt_inputs::at(lv, next)?;
        return Some(input.insert(lv, side, item, simulate));
    };
    if !seg2.transports() {
        return Some(item.count);
    }
    // A brass tunnel over it that distributes takes the whole stack while it holds none and
    // its flap filter on that side passes it.
    let above = [next[0], next[1] + 1, next[2]];
    if super::tunnel::has_distribution(lv, above) {
        let from = side.opposite();
        if !super::tunnel::holds_nothing(lv, above)
            || !super::tunnel::flap_filter_passes(lv, above, from, &item.item)
        {
            return Some(item.count);
        }
        if simulate {
            return Some(item.count - slot_part(&*lv.host, item).count);
        }
        super::flaps::tunnel(lv, next, from, true);
        return Some(super::tunnel::take_stack(lv, above, &apart(item), from));
    }
    let rpm2 = with_world(|w| w.speed(dim, c2)).flatten().unwrap_or(0.0);
    let speed2 = belt::direction_aware_speed(rpm2, seg2.facing);
    with_world(|w| {
        let movement2 = belt::movement_facing(rpm2, w.dims[dim].belts.get(&c2)?.segment.facing);
        if rpm2 == 0.0
            || movement2 == side.opposite()
            || !w.belt_can_insert(dim, c2, index, side, movement2)?
        {
            return Some(item.count);
        }
        let b = w.dims[dim].belts.get_mut(&c2)?;
        if simulate {
            return Some(0);
        }
        let mut moved = apart(item);
        moved.locked = false;
        moved.position = index as f32 + 0.5 - speed2.signum() / 16.0;
        // From above or below: in the segment's middle.
        if side.axis() != Axis::Y {
            if movement2 != side {
                moved.side_offset = if side.positive() { 0.675 } else { -0.675 };
                if side.axis() == Axis::X {
                    moved.side_offset = -moved.side_offset;
                }
            } else {
                // A smoother hand-over from the belt behind it.
                let extra = if from_belt { belt::HANDOFF_EXTRA } else { 0.0 };
                moved.position = if speed2 > 0.0 {
                    index as f32 - extra
                } else {
                    index as f32 + 1.0 + extra
                };
            }
        }
        moved.inserted_at = index;
        moved.inserted_from = Some(side);
        b.items.add(moved);
        w.belt_mutated(dim, c2);
        Some(0)
    })
    .flatten()
}

/// Whether something at `pos` takes items straight from a belt's end
/// (`DirectBeltInputBehaviour`, `resolveEnding`'s `INSERT`): a depot, a belt, an item drain, a
/// funnel, a chute or another mod's registered block. Only a floor funnel and a chute that may take items accept them; at the
/// others the items wait.
pub fn direct_input_at(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    let dim = lv.dim;
    let kept = with_world(|w| {
        let d = &w.dims[dim];
        // Every belt block entity is a `DirectBeltInputBehaviour`, whether or not its chain has
        // formed yet (`BeltBlockEntity.addBehaviours`).
        d.depots.contains_key(&pos)
            || w.block_at(dim, pos) == Some(create_engine::Block::Belt)
            || d.drains.contains_key(&pos)
    });
    kept == Some(true)
        || funnel_at(lv, pos).is_some()
        || super::chute::chute_at(lv, pos).is_some()
        || super::super::processing::belt_input_side(lv, pos).is_some()
        || super::belt_inputs::at(lv, pos).is_some()
}

/// `DirectBeltInputBehaviour.canInsertFromSide` of what takes items at `pos`, for an item moving
/// toward `side`: a belt turning, not against it; a floor funnel inserting; a chute that may take
/// items (`canDirectlyInsert`); another mod's block as it says; a depot or drain always.
pub fn direct_input_accepts(lv: &ServerLevel<'_>, pos: [i32; 3], side: Dir) -> bool {
    if let Some(f) = funnel_at(lv, pos) {
        return f.belt.is_none() && !f.extracting && f.facing == Dir::Up;
    }
    if super::chute::chute_at(lv, pos).is_some() {
        return super::chute::can_directly_insert(lv, pos);
    }
    if let Some((c, _, seg)) = belt_segment(lv, pos) {
        let dim = lv.dim;
        let rpm = with_world(|w| w.speed(dim, c)).flatten().unwrap_or(0.0);
        // BeltBlockEntity.canInsertFrom: a running belt, not sideways or vertical, not moving
        // toward the side.
        return rpm != 0.0
            && !matches!(seg.slope, belt::Slope::Sideways | belt::Slope::Vertical)
            && belt::movement_facing(rpm, seg.facing) != side.opposite();
    }
    if with_world(|w| w.block_at(lv.dim, pos)) == Some(Some(create_engine::Block::Belt)) {
        // A segment whose chain has not formed: `getControllerBE` finds nothing and
        // `tryInsertingFromSide` refuses.
        return false;
    }
    if let Some(only) = super::super::processing::belt_input_side(lv, pos) {
        return only.is_none_or(|d| d == side);
    }
    super::belt_inputs::at(lv, pos).is_none_or(|input| input.can_insert(lv, side))
}

/// `FunnelBlockEntity`'s `DirectBeltInputBehaviour`: only an inserting floor funnel
/// (`supportsDirectBeltInput`) takes what its filter passes while unpowered
/// (`handleDirectBeltInput`), into the inventory under it. The count left.
fn funnel_direct_input(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    f: super::funnel::FunnelState,
    item: &belt::Item,
    simulate: bool,
) -> u8 {
    if f.belt.is_some() || f.extracting || f.facing != Dir::Up || f.powered {
        return item.count;
    }
    if with_world(|w| w.funnel_inv_ready(lv.dim, pos)) != Some(true) {
        return item.count;
    }
    let Some(stack) = belt_stack(lv, item) else {
        return item.count;
    };
    if !super::funnel::funnel_passes(lv, pos, &stack) {
        return item.count;
    }
    let behind = create_engine::funnel::behind(pos, f.facing);
    if simulate {
        let room = items::insert_room(lv, behind, face(f.facing), &stack).unwrap_or(0);
        return item.count.saturating_sub(room.min(255) as u8);
    }
    let moved = stack.clone();
    let left = items::insert_item(lv, behind, face(f.facing), stack);
    let left = left.map_or(0, |l| l.count().min(255) as u8);
    if left != item.count {
        super::flaps::funnel(lv, pos, true);
        crate::glue::redstone::detectors::funnel_transfer(lv, pos, &moved);
    }
    left
}

/// `ChuteBlockEntity`'s `DirectBeltInputBehaviour`: its handler takes the whole stack when empty
/// (`ChuteItemHandler.insertItem`), of a larger one as much as its slot holds. Whether it may
/// (`canDirectlyInsert`) is for the caller to ask, as in Create. The count left.
fn chute_direct_input(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    block: create_engine::Block,
    powered: bool,
    item: &belt::Item,
    simulate: bool,
) -> u8 {
    let part = slot_part(&*lv.host, item);
    let Some(stack) = belt_stack(lv, &part) else {
        return item.count;
    };
    if !super::chute::chute_accepts(lv, pos, block, powered, &stack) {
        return item.count;
    }
    if simulate {
        return if super::chute::chute_is_empty(lv, pos) {
            item.count - part.count
        } else {
            item.count
        };
    }
    if super::chute::chute_take(lv, pos, &stack) {
        // `setItem`: from the bottom unless it leads down.
        if super::chute::chute_motion(lv, pos) >= 0.0 {
            with_world(|w| w.set_chute_position(lv.dim, pos, 0.0));
        }
        item.count - part.count
    } else {
        item.count
    }
}

/// `BeltInventory.eject`: an item thrown off the end, forward and a little up.
pub(super) fn eject_item(
    lv: &mut ServerLevel<'_>,
    controller: [i32; 3],
    seg: &belt::Segment,
    length: i32,
    rpm: f32,
    item: &belt::Item,
) {
    let (at, motion) = belt::eject(controller, seg, length, rpm, item.position);
    if let Some(stack) = belt_stack(lv, item) {
        items::drop_stack(lv, at, motion, stack, 10);
    }
}

/// `create:shaft`, which a belt's pulley drops.
static SHAFT_ITEM: std::sync::OnceLock<crate::platform::ItemKey> = std::sync::OnceLock::new();

pub(crate) fn register_drops(r: &mut dyn crate::platform::Registrar) {
    let _ = SHAFT_ITEM.set(r.item_key("create:shaft"));
}

/// The shaft a broken pulley drops.
pub(crate) fn shaft_item() -> Option<ItemStack> {
    SHAFT_ITEM.get().copied().map(ItemStack::of)
}

/// `Block.dropResources(state, level, pos, null)` of a belt segment the host would not write
/// (`Contraption.addBlocksToWorld`, `Contraption.java:1130-1141`): `BeltBlock.getDrops` with no
/// block entity, its loot table alone.
pub(crate) fn skipped_segment_loot(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Vec<ItemStack> {
    let center = pos.map(|v| f64::from(v) + 0.5);
    lv.level
        .roll_loot(&mut *lv.host, "create:blocks/belt", center, None, None)
        .ok()
        .flatten()
        .unwrap_or_default()
}

/// `BeltBlock.onRemove`'s replacement of the segment at `b.pos`: the shaft of a segment with a
/// pulley, else air, either one in water where the segment was waterlogged
/// (`ProperWaterloggedBlock.withWater`), with the break particles and sound
/// (`BeltBlock.java:503-507`).
pub(super) fn replace_belt(lv: &mut ServerLevel<'_>, b: create_engine::world::BeltBreak) {
    let Some(old) = lv.block_state(b.pos) else {
        return;
    };
    let water = is_water_source(&*lv.host, old);
    let state = match b.shaft {
        Some(a) => {
            let facts = lv.host.block_states();
            crate::platform::BlockState::of(
                &facts,
                states::key(create_engine::Block::Shaft),
                &[StateConstraint::new("axis", axis_name(a))],
            )
            .ok()
            .map(|shaft| with_waterlogged(&*lv.host, shaft, water))
        }
        None if water => lv.host.block_state_id("minecraft:water"),
        None => lv.host.block_state_id("minecraft:air"),
    };
    if let Some(state) = state {
        // `world.setBlock` inside `onRemove`: the next segment's removal, and every block
        // entity's later turn, see it.
        let written = crate::glue::kinetics::write_now(lv, b.pos, |lv| {
            lv.set_state(b.pos, state, update_all())
        });
        if written {
            lv.destroy_effect(b.pos, old);
        }
    }
}

/// World writes for the engine's `BeltBlock.onRemove` cascade.
struct BeltBreakWorld<'a, 'l>(&'a mut ServerLevel<'l>);

impl belt::BreakWorld for BeltBreakWorld<'_, '_> {
    fn take_breaks(&mut self) -> Vec<[i32; 3]> {
        with_world(|w| std::mem::take(&mut w.dims[self.0.dim].belt_breaks)).unwrap_or_default()
    }

    fn segment(&self, pos: [i32; 3]) -> Option<belt::Segment> {
        segment_at(self.0, pos)
    }

    fn replace(&mut self, b: create_engine::world::BeltBreak) {
        replace_belt(self.0, b);
    }
}

/// Publish only changed inventories after every subsystem has finished mutating them.
/// The column codec writes the current `BeltInventory.write` snapshot. Where only the items' places
/// changed, the chunk's save takes them from the belt ([`live_places`]).
pub fn save_belts(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let (changed, moved) = with_world(|w| (w.take_belt_saved_changes(dim), w.take_belt_moves(dim)))
        .unwrap_or_default();
    for &c in &changed {
        crate::glue::persist::mark_pos_unsaved(dim, c);
    }
    for c in moved {
        if !changed.contains(&c) && !crate::glue::entity_data::went_on(lv, c) {
            crate::glue::persist::mark_pos_unsaved(dim, c);
        }
    }
}

/// Where the items of the belt at `pos` are now, in its saved `inventory`.
pub(super) fn live_places(dim: usize, pos: [i32; 3], inventory: &mut Compound) {
    let Some(Tag::IntArray(numbers)) = inventory.get_mut(&"items".into()) else {
        return;
    };
    let Some(now) = with_world(|w| w.belt_to_save(dim, pos)).flatten() else {
        return;
    };
    let (saved, []) = numbers.as_chunks_mut::<5>() else {
        return;
    };
    if saved.len() == now.items.len() {
        for (saved, item) in saved.iter_mut().zip(&now.items) {
            saved[..3].copy_from_slice(&places(item));
        }
    }
}

/// Where an item is on its belt, as saved.
pub(super) fn places(item: &belt::Item) -> [i32; 3] {
    [
        item.position.to_bits() as i32,
        item.side_offset.to_bits() as i32,
        item.angle,
    ]
}

/// Belts: segments broken next to a broken one become shafts or air (water where they were
/// waterlogged), with the break particles and sound, and a broken belt's items drop.
/// `BeltBlock.onRemove`'s break cascade: it runs at block-change time in Java, before any
/// block entity ticks, so the whole chain (and the tunnels the removals notify) is gone within
/// the same tick. The port commits the breaks where its hosts tell it of them, so this pass
/// leads the logistics tick.
pub fn break_pass(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    with_world(|w| {
        w.cut_belts_came(dim, |p| {
            (crate::glue::column_told(dim, [p[0] >> 4, p[2] >> 4]) && lv.is_loaded(p))
                .then(|| lv.block(p))
        });
    });
    break_belts(lv);
    with_world(|w| w.settle_belt_copies(dim));
}

/// The part of [`break_pass`] that belts broken since call for: the rest of them goes, and their
/// items drop. Whether there were any.
pub(super) fn break_belts(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let broken = with_world(|w| {
        let d = &w.dims[dim];
        !d.belt_breaks.is_empty() || !d.belt_drops.is_empty()
    })
    .unwrap_or(false);
    belt::break_cascade(&mut BeltBreakWorld(lv));
    with_world(|w| w.settle_moves());
    flush_belt_drops(lv);
    broken
}

/// The column's key for the belts cut in it ([`create_engine::world::BeltCut`]), six numbers each.
const BELT_CUTS: &str = "belt_cuts";

pub(super) fn cuts_to_nbt(dim: usize, chunk: [i32; 2], data: &mut Compound) {
    let cuts: Vec<i32> = with_world(|w| {
        let cuts = w.belt_cuts(dim, chunk);
        cuts.flat_map(|(cut, next)| [cut, next].concat()).collect()
    })
    .unwrap_or_default();
    if !cuts.is_empty() {
        data.insert(BELT_CUTS.into(), Tag::IntArray(cuts));
    }
}

pub(super) fn cuts_from_nbt(data: &Compound) -> Vec<create_engine::world::BeltCut> {
    let Some(Tag::IntArray(v)) = data.get(&BELT_CUTS.into()) else {
        return Vec::new();
    };
    let cuts = crate::glue::records::<6, _>(v).unwrap_or_default();
    cuts.iter()
        .map(|&[a, b, c, x, y, z]| ([a, b, c], [x, y, z]))
        .collect()
}

/// What broken belts held, thrown off them (`BeltInventory.ejectAll`).
fn flush_belt_drops(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let drops = with_world(|w| std::mem::take(&mut w.dims[dim].belt_drops)).unwrap_or_default();
    for (c, seg, length, item, rpm) in drops {
        eject_item(lv, c, &seg, length, rpm, &item);
    }
}

/// The level's block entities in `Level.blockEntityTickers` order, each at its turn after its
/// `KineticBlockEntity.tick` ([`create_engine::world::BlockEntityTicks`]): pipes, tanks, spouts,
/// drains, depots, ejectors, tunnels, funnels, belts, the processing machines, the
/// contraption anchors and the cart assemblers, each applied before the next entity's turn
/// (`BeltBlockEntity.tick`, `DepotBehaviour.tick`), including empty inventories' direction
/// updates.
pub fn tick_transport(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    crate::glue::fluids::pipes::tick_pipes(lv);
    let now = lv.game_time().max(0) as u64;
    crate::glue::kinetics::refresh_sequencer_signals(lv);
    let Some(mut phase) = with_world(|w| w.block_entity_ticks(dim, now)) else {
        return;
    };
    while let Some(turn) = with_world(|w| phase.next(w)).flatten() {
        let c = match turn {
            create_engine::world::EntityTurn::Wheels => {
                crate::glue::processing::fix_crushers(lv);
                continue;
            }
            create_engine::world::EntityTurn::Breaks(events) => {
                crate::glue::kinetics::apply_breaks(lv, events);
                continue;
            }
            create_engine::world::EntityTurn::DestroyBelt(at) => {
                crate::glue::kinetics::write_now(lv, at, |lv| lv.destroy_block(at, true));
                belt::break_cascade(&mut BeltBreakWorld(lv));
                flush_belt_drops(lv);
                continue;
            }
            create_engine::world::EntityTurn::BeltEjected => {
                flush_belt_drops(lv);
                continue;
            }
            create_engine::world::EntityTurn::WheelFlow { pos, axis, large } => {
                crate::glue::sources::waterwheels::determine_flow(lv, pos, axis, large);
                continue;
            }
            create_engine::world::EntityTurn::Fluid(p) => {
                crate::glue::fluids::pipes::tick_transport_pipe(lv, p);
                crate::glue::fluids::plumbing::tick_entity(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Spout(p) => {
                crate::glue::fluids::spouting::tick(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Drain(p) => {
                crate::glue::fluids::machines::tick_drain(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Pump(p)
            | create_engine::world::EntityTurn::Pipe(p) => {
                crate::glue::fluids::pipes::tick_transport_pipe(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Depot(p) => {
                super::depot::tick_depot(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Brass(p) => {
                super::tunnel::tick_brass(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Funnel(p) => {
                super::funnel::tick_funnel(lv, p);
                continue;
            }
            // A weighted ejector is the depot behaviour it extends, ticked with its block
            // entity by this walk.
            create_engine::world::EntityTurn::Ejector(p) => {
                super::arms::tick_ejector(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Press(p) => {
                crate::glue::processing::press_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Mixer(p) => {
                crate::glue::processing::mixer_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Saw(p) => {
                crate::glue::processing::saw_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Basin(p) => {
                crate::glue::processing::basin_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Deployer(p) => {
                crate::glue::processing::deployer_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Drill(p) => {
                crate::glue::processing::drill_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Millstone(p) => {
                crate::glue::processing::millstone_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Fan(p) => {
                crate::glue::processing::fan_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Crusher(p) => {
                crate::glue::processing::crusher_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Crafter(p) => {
                crate::glue::processing::crafter_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Anchor(p) => {
                crate::glue::contraptions::anchor_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::CartAssembler(p) => {
                crate::glue::trains::assembler_turn(lv, p);
                continue;
            }
            create_engine::world::EntityTurn::Belt(c) => c,
        };
        let Some((seg, length, mut belt_items)) = with_world(|w| {
            let b = w.dims[dim].belts.get_mut(&c)?;
            Some((
                b.segment,
                b.chain.len() as i32,
                std::mem::take(&mut b.items),
            ))
        })
        .flatten() else {
            continue;
        };
        let rpm = with_world(|w| w.speed(dim, c)).flatten().unwrap_or(0.0);
        let speed = belt::direction_aware_speed(rpm, seg.facing);
        let mut side = BeltSide {
            lv: &mut *lv,
            controller: c,
            segment: seg,
            length,
            rpm,
            positive: speed > 0.0,
        };
        let horizontal = seg.slope == belt::Slope::Horizontal;
        let ticked = belt_items.tick(length, speed, horizontal, &mut side);
        let broken = with_world(|w| {
            let broken = w.belt_turn_done(dim, c, belt_items, seg, length, rpm);
            if ticked.only_moved {
                w.belt_items_moved(dim, c);
            } else if ticked.saved_changed {
                w.belt_inventory_changed(dim, c);
            }
            if ticked.changed {
                w.dims[dim].belt_changes.push(c);
            } else {
                for &i in &ticked.passed {
                    let at = belt::position_for_offset(c, &seg, length, i);
                    w.dims[dim].arms.touched(at);
                }
            }
            broken
        }) == Some(true);
        if broken {
            flush_belt_drops(lv);
        }
        for item in &ticked.ejected {
            eject_item(lv, c, &seg, length, rpm, item);
        }
        if !ticked.ejected.is_empty() {
            let last = if speed > 0.0 { length - 1 } else { 0 };
            let last = belt::position_for_offset(c, &seg, length, last);
            super::flaps::tunnel(lv, last, belt::movement_facing(rpm, seg.facing), false);
        }
        tick_passengers(lv, c, rpm, horizontal);
    }
    let changed = with_world(|w| {
        let mut v = std::mem::take(&mut w.dims[dim].belt_changes);
        v.sort();
        v.dedup();
        v
    })
    .unwrap_or_default();
    let mut told = TURNED.with_borrow_mut(|t| {
        let here = t.extract_if(.., |(d, _)| *d == dim);
        here.map(|(_, c)| c).collect::<Vec<_>>()
    });
    told.extend(&changed);
    told.sort_unstable();
    told.dedup();
    for (players, seen) in nearby::by_watchers(lv, &told) {
        send_belts(lv, &players, &seen);
    }
    if !changed.is_empty() {
        arms_touched(dim, &[], &changed);
        publish_belts(lv, &changed);
        // A belt that starts carrying is drawn again (its drawing was kept while empty).
        for c in changed {
            let records = with_world(|w| w.take_belt_records(dim, c)).unwrap_or_default();
            for (pos, saved) in records {
                let fields = saved.map_or_else(crate::platform::Compound::new, |saved| {
                    crate::platform::Compound::from([
                        (
                            "Controller".into(),
                            crate::platform::Tag::IntArray(saved.controller.to_vec()),
                        ),
                        ("Index".into(), crate::platform::Tag::Int(saved.index)),
                        ("Length".into(), crate::platform::Tag::Int(saved.length)),
                    ])
                });
                if !lv.write_entity_field(pos, crate::glue::kinetics::BELT_STATE, fields) {
                    with_world(|w| w.belt_record_read(dim, pos, None));
                }
            }
        }
    }
    crate::glue::fluids::pipes::finish_ticks(lv);
}

/// The items' part of the turn of the belt at `c`, as if it turned at `rpm`.
#[cfg(test)]
pub(super) fn turn_for_test(lv: &mut ServerLevel<'_>, c: [i32; 3], rpm: f32) {
    let dim = lv.dim;
    let belt = |w: &mut create_engine::world::CreateWorld| {
        let b = w.dims[dim].belts.get_mut(&c).unwrap();
        (
            b.segment,
            b.chain.len() as i32,
            std::mem::take(&mut b.items),
        )
    };
    let (segment, length, mut items) = with_world(belt).unwrap();
    let speed = belt::direction_aware_speed(rpm, segment.facing);
    let mut side = BeltSide {
        lv,
        controller: c,
        segment,
        length,
        rpm,
        positive: speed > 0.0,
    };
    let horizontal = segment.slope == belt::Slope::Horizontal;
    let ticked = items.tick(length, speed, horizontal, &mut side);
    assert!(ticked.ejected.is_empty());
    with_world(|w| w.dims[dim].belts.get_mut(&c).unwrap().items = items);
}

thread_local! {
    /// Controllers of belts whose speed changed, by level: their clients are told where the items
    /// are (`KineticBlockEntity.sendData` sends a belt whole).
    static TURNED: std::cell::RefCell<std::collections::BTreeSet<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(std::collections::BTreeSet::new()) };
    /// Belt segments whose block above changed (`BeltBlock.updateShape` from above), by level:
    /// their cover is looked at after the tick.
    static COVER_CHECKS: std::cell::RefCell<Vec<(usize, [i32; 3])>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The block at `pos` turns at another speed.
pub(super) fn speed_changed(dim: usize, pos: [i32; 3]) {
    if with_world(|w| w.dims[dim].belts.contains_key(&pos)) == Some(true) {
        TURNED.with_borrow_mut(|t| t.insert((dim, pos)));
    }
}

/// The block above the belt segment at `pos` changed: its cover is looked at again.
pub fn cover_check(dim: usize, pos: [i32; 3]) {
    COVER_CHECKS.with_borrow_mut(|c| c.push((dim, pos)));
}

/// Takes level `dim`'s positions out of `checks`, each once, in the order first noted.
fn take_cover_checks(checks: &mut Vec<(usize, [i32; 3])>, dim: usize) -> Vec<[i32; 3]> {
    let mut seen = std::collections::HashSet::new();
    let mut mine = Vec::new();
    checks.retain(|&(d, pos)| {
        if d != dim {
            return true;
        }
        if seen.insert(pos) {
            mine.push(pos);
        }
        false
    });
    mine
}

/// The cover checks of this level (`cover_check`).
pub fn tick_covers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine = COVER_CHECKS.with_borrow_mut(|c| take_cover_checks(c, dim));
    for pos in mine {
        update_cover(lv, pos);
    }
}

fn axis_name(a: Axis) -> &'static str {
    match a {
        Axis::X => "x",
        Axis::Y => "y",
        Axis::Z => "z",
    }
}

/// What clients are told of the belts `belts` (controllers).
fn contents(lv: &mut ServerLevel<'_>, belts: &[[i32; 3]]) -> Vec<belt::Contents> {
    let dim = lv.dim;
    belts
        .iter()
        .map(|&c| {
            let found = with_world(|w| {
                Some((
                    w.dims[dim].belts.get(&c).cloned()?,
                    w.speed(dim, c).unwrap_or(0.0),
                ))
            })
            .flatten();
            let Some((b, rpm)) = found else {
                return belt::Contents {
                    controller: c,
                    segment: belt::Segment {
                        facing: Dir::North,
                        slope: belt::Slope::Horizontal,
                        part: belt::Part::Start,
                    },
                    length: 0,
                    ending: belt::Ending::Eject,
                    items: belt::Inventory::default(),
                };
            };
            let speed = belt::direction_aware_speed(rpm, b.segment.facing);
            let mut side = BeltSide {
                lv: &mut *lv,
                controller: c,
                segment: b.segment,
                length: b.chain.len() as i32,
                rpm,
                positive: speed > 0.0,
            };
            let ending = belt::Surroundings::ending(&mut side);
            belt::Contents {
                controller: c,
                segment: b.segment,
                length: b.chain.len() as u16,
                ending,
                items: names::shown_belt(b.items),
            }
        })
        .collect()
}

/// The belts `belts` (controllers) to `players`.
pub fn send_belts(lv: &mut ServerLevel<'_>, players: &[PlayerRef], belts: &[[i32; 3]]) {
    let all = contents(lv, belts);
    for m in belt::encode(&all) {
        net::send_to_players(&mut *lv.host, players, belt::CHANNEL, &m);
    }
}

/// Has the belts `belts` (controllers) drawn again where what they show changed.
fn publish_belts(lv: &mut ServerLevel<'_>, belts: &[[i32; 3]]) {
    for contents in contents(lv, belts) {
        super::super::drawn::publish(
            lv,
            contents.controller,
            super::super::drawn::snapshot(belt::encode(std::slice::from_ref(&contents))),
        );
    }
}

/// A belt's surroundings on the server: what lies past its end, the funnels and tunnels over
/// its segments, and the machines above them.
pub struct BeltSide<'a, 'l> {
    pub lv: &'a mut ServerLevel<'l>,
    pub controller: [i32; 3],
    pub segment: belt::Segment,
    pub length: i32,
    pub rpm: f32,
    pub positive: bool,
}

impl BeltSide<'_, '_> {
    fn past_end(&self) -> [i32; 3] {
        belt::position_for_offset(
            self.controller,
            &self.segment,
            self.length,
            if self.positive { self.length } else { -1 },
        )
    }

    fn movement(&self) -> Dir {
        belt::movement_facing(self.rpm, self.segment.facing)
    }

    fn at(&self, segment: i32) -> [i32; 3] {
        belt::position_for_offset(self.controller, &self.segment, self.length, segment)
    }
}

/// The game's face `d`.
fn block_face(d: Dir) -> BlockFace {
    match d {
        Dir::Down => BlockFace::Down,
        Dir::Up => BlockFace::Up,
        Dir::North => BlockFace::North,
        Dir::South => BlockFace::South,
        Dir::West => BlockFace::West,
        Dir::East => BlockFace::East,
    }
}

impl belt::Surroundings for BeltSide<'_, '_> {
    fn ending(&mut self) -> belt::Ending {
        let next = self.past_end();
        if direct_input_at(self.lv, next) {
            return belt::Ending::Insert;
        }
        // BlockHelper.hasBlockSolidSide toward the belt.
        let face = block_face(self.movement().opposite());
        let sturdy = self
            .lv
            .level
            .block_face_sturdy(&*self.lv.host, next, face, SupportType::Full);
        if sturdy == Some(true) {
            return belt::Ending::Blocked;
        }
        belt::Ending::Eject
    }

    fn insert(&mut self, item: &belt::Item) -> Option<u8> {
        let (next, side) = (self.past_end(), self.movement());
        if !direct_input_accepts(self.lv, next, side) {
            return Some(item.count);
        }
        let left = insert_into(self.lv, next, side, item);
        if left.is_some_and(|l| l != item.count) {
            let last = self.at(if self.positive { self.length - 1 } else { 0 });
            super::flaps::tunnel(self.lv, last, side, false);
        }
        left
    }

    fn funnel(&mut self, segment: i32) -> Option<(create_engine::funnel::OnBelt, Dir)> {
        let at = self.at(segment);
        let f = funnel_at(self.lv, [at[0], at[1] + 1, at[2]])?;
        let on = create_engine::funnel::OnBelt {
            facing: f.facing,
            shape: f.belt?,
            powered: f.powered,
        };
        Some((on, self.movement()))
    }

    fn funnel_insert(&mut self, segment: i32, item: &belt::Item) -> Option<u8> {
        let at = self.at(segment);
        let pos = [at[0], at[1] + 1, at[2]];
        let f = funnel_at(self.lv, pos)?;
        if with_world(|w| w.funnel_inv_ready(self.lv.dim, pos)) != Some(true) {
            return Some(item.count);
        }
        let behind = create_engine::funnel::behind(pos, f.facing);
        let stack = belt_stack(self.lv, item)?;
        crate::glue::items::filters::ask_about(self.lv.host, &stack);
        // `filtering.test`: a brass funnel lets only what its filter passes in.
        if !super::funnel::funnel_passes(self.lv, pos, &stack) {
            return Some(item.count);
        }
        // A brass funnel set to exactly N: only a stack of at least N, and only when all N
        // fit; then N of it (`getAmountToExtract`, `getModeToExtract`).
        let (amount, exact) = super::amount::funnel_extraction(self.lv, pos, &f);
        let mut stack = stack;
        let mut kept = 0;
        if exact {
            let n = amount.min(255) as u8;
            if n > item.count {
                return Some(item.count);
            }
            let Some(part) = items::with_count(&stack, u32::from(n)) else {
                return Some(item.count);
            };
            let room = items::insert_room(self.lv, behind, face(f.facing), &part).unwrap_or(0);
            if room < u32::from(n) {
                return Some(item.count);
            }
            kept = item.count - n;
            stack = part;
        }
        let left = items::insert_item(self.lv, behind, face(f.facing), stack);
        let left = left.map_or(0, |l| l.count().min(255) as u8) + kept;
        if left != item.count {
            super::flaps::funnel(self.lv, pos, true);
            // Only the item's identity is read, so a fresh stack stands for the one inserted.
            if let Some(moved) = belt_stack(self.lv, item) {
                crate::glue::redstone::detectors::funnel_transfer(self.lv, pos, &moved);
            }
        }
        Some(left)
    }

    /// `flapTunnelsAndCheckIfStuck`: the tunnel over segment `segment` may take some of `item`;
    /// unless it must wait, the tunnels it leaves and enters flap.
    fn tunnel(&mut self, segment: i32, item: &mut belt::Item) -> belt::TunnelStep {
        if self.segment.slope != belt::Slope::Horizontal {
            return belt::TunnelStep::Pass;
        }
        let before = item.count;
        let step = self.tunnel_takes(segment, item);
        if step == belt::TunnelStep::Pass || (item.count == 0 && before > 0) {
            let movement = self.movement();
            let step_dir = if self.positive { 1 } else { -1 };
            super::flaps::tunnel(self.lv, self.at(segment - step_dir), movement, false);
            super::flaps::tunnel(self.lv, self.at(segment), movement.opposite(), true);
        }
        step
    }

    /// The machines over segment `segment` (presses, deployers, spouts) are the processing
    /// subsystems': the first that answers acts. An arriving item is not offered to them when
    /// the block over the segment is in the way (`BeltInventory`: `isBlocked`, then
    /// `handleReceivedItem`).
    fn process(
        &mut self,
        segment: i32,
        item: &mut belt::Item,
        locked: bool,
        live: &belt::Live<'_>,
    ) -> Option<belt::Process> {
        let at = self.at(segment);
        // `getBeltProcessingAtSegment`: none, and nothing acts.
        let above = belt::ProcessorSide::Above
            .position(at)
            .and_then(|pos| self.lv.info(pos));
        if above.is_some_and(|(block, _)| belt::processes_below(block)) {
            if !locked && self.lv.processing_blocked(at) {
                return None;
            }
            return super::super::SUBSYSTEMS
                .iter()
                .find_map(|subsystem| subsystem.belt_process(self.lv, at, item, locked));
        }
        let machine = crate::glue::processing::addon::processor(self.lv, at)?;
        if !locked && self.lv.processing_blocked(at) {
            return None;
        }
        // Another mod's machine may put a stack on this belt as it answers, through `ITEMS`: it
        // checks against the belt as it stands, its items being out of the world for the turn.
        let dim = self.lv.dim;
        let turn = (self.controller, live.inventory(item));
        with_world(|w| w.set_belt_turn(dim, Some(turn)));
        let answer =
            crate::glue::processing::addon::belt_process(self.lv, at, machine, item, locked);
        with_world(|w| w.set_belt_turn(dim, None));
        answer
    }
}

impl BeltSide<'_, '_> {
    /// The tunnel over segment `segment` of a horizontal belt takes some of `item` (`tunnel`).
    fn tunnel_takes(&mut self, segment: i32, item: &mut belt::Item) -> belt::TunnelStep {
        let at = self.at(segment);
        let t = [at[0], at[1] + 1, at[2]];
        let Some((axis, shape)) = tunnel_state(self.lv, t) else {
            return belt::TunnelStep::Pass;
        };
        let movement = self.movement();
        // `transferred`: the stack as it entered, told to the tunnel's display links once it
        // goes on.
        let transferred = i32::from(item.count);
        let dim = self.lv.dim;
        // A brass tunnel that distributes (`hasDistributionBehaviour`: an open side across its
        // axis, or a brass tunnel beside it) takes the whole stack while it holds none, and
        // holds back the next.
        if with_world(|w| w.dims[dim].brass.contains_key(&t)) == Some(true) {
            // `stuckAtTunnel` (`canInsert`): its own filter on the side the item comes in by
            // must pass it, and if distributing its held slot must be empty.
            let from = movement.opposite();
            if !super::tunnel::can_insert(self.lv, t, from, &item.item) {
                return belt::TunnelStep::Stuck;
            }
            if !super::tunnel::has_distribution(self.lv, t) {
                return belt::TunnelStep::Pass;
            }
            if !super::tunnel::can_take(self.lv, t) {
                return belt::TunnelStep::Hold;
            }
            item.count = super::tunnel::take_stack(self.lv, t, item, from);
            return belt::TunnelStep::Hold;
        }
        if !create_engine::tunnel::splits(axis, shape, movement, item.count) {
            super::super::display::items_through_tunnel(self.lv, t, transferred);
            return belt::TunnelStep::Pass;
        }
        for d in create_engine::tunnel::sides(axis, shape) {
            if d.axis() == axis {
                continue;
            }
            // A flap: not where another tunnel continues it.
            let o = d.offset();
            if tunnel_state(self.lv, [t[0] + o[0], t[1], t[2] + o[2]]).is_some() {
                continue;
            }
            let out = [at[0] + o[0], at[1], at[2] + o[2]];
            // `canInsertFromSide`: a stopped belt, or one running into the tunnel, is passed by.
            if !direct_input_accepts(self.lv, out, d) {
                continue;
            }
            let one = belt::Item {
                count: 1,
                ..item.clone()
            };
            match insert_into(self.lv, out, d, &one) {
                None => continue,
                Some(0) => super::flaps::tunnel(self.lv, at, d, false),
                Some(_) => return belt::TunnelStep::Hold,
            }
            item.count -= 1;
            if item.count <= 1 {
                break;
            }
        }
        super::super::display::items_through_tunnel(self.lv, t, transferred);
        belt::TunnelStep::Pass
    }
}

/// An entity noted on a belt this tick: its level (None when noted by `step_on`, which names
/// none: the entity's own level then), the block, its id, and whether it stepped on that block
/// (`stepped_on`) rather than being inside a segment.
type Passenger = (Option<usize>, [i32; 3], u32, bool);

thread_local! {
    /// Entities inside a belt segment this tick (`BeltBlock.entityInside`), by level: noted in
    /// the entity's move, where they can't be moved, and joined to their controller's passengers
    /// before the level's belts turn.
    static PASSENGERS: std::cell::RefCell<Vec<Passenger>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `BeltBlock.entityInside` for an entity that is not an item (items land on the belt): noted
/// to join the controller's passengers.
pub fn passenger_inside(dim: usize, pos: [i32; 3], entity: u32) {
    PASSENGERS.with_borrow_mut(|p| p.push((Some(dim), pos, entity, false)));
}

/// `BeltBlock.updateEntityAfterFallOn` (`step_on`, the block under an entity on the ground):
/// noted to join the passengers of the segment at its feet or the one below them, found when
/// they are joined. On a slope the segment holding it up reaches above its own block, where
/// `entity_inside` can't see it.
pub fn stepped_on(on: [i32; 3], entity: u32) {
    PASSENGERS.with_borrow_mut(|p| p.push((None, on, entity, true)));
}

/// `BeltBlock.entityInside` for the entities noted in this level since its last belt turns, in
/// the order they were noted: each joins its controller's passengers or touches them again
/// (`Passengers::inside`).
pub fn join_passengers(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<([i32; 3], u32, bool)> = PASSENGERS.with_borrow_mut(|p| {
        if p.is_empty() {
            return Vec::new();
        }
        let mut mine = Vec::new();
        p.retain(|e| match super::noted_here(lv, e.0, e.2) {
            Some(true) => {
                mine.push((e.1, e.2, e.3));
                false
            }
            Some(false) => true,
            None => false,
        });
        mine
    });
    let mut told = Vec::new();
    for (pos, id, stepped) in mine {
        let Some(e) = lv.host.entity(id) else {
            continue;
        };
        let Some(feet) = e.position(&*lv.host) else {
            continue;
        };
        let at = feet.map(|v| v.floor() as i32);
        let below = [at[0], at[1] - 1, at[2]];
        let found = if stepped {
            let on = |p| belt_segment(lv, p).map(|s| (p, s));
            on(at).or_else(|| on(below))
        } else {
            None
        };
        // Over the edge of the segment holding it up, the one it was noted on.
        let Some((pos, (c, _, seg))) = found.or_else(|| belt_segment(lv, pos).map(|s| (pos, s)))
        else {
            continue;
        };
        let kind = e
            .kind(&*lv.host)
            .map(|k| k.name(&*lv.host))
            .unwrap_or_default();
        // An entity that does not ride (diving boots, a flying player...) is neither joined nor
        // carried (`BeltBlock.entityInside` returns before `controller.passengers`).
        if !rides(lv, e, id, &kind) {
            continue;
        }
        let joined = with_world(|w| {
            let turning = w.speed(dim, c).unwrap_or(0.0) != 0.0;
            w.dims[dim].belts.get_mut(&c).is_some_and(|b| {
                b.passengers.open(turning);
                b.passengers.inside(id, pos, seg, at)
            })
        })
        .unwrap_or(false);
        if !joined {
            continue;
        }
        if !told.contains(&c) {
            told.push(c);
        }
        // `BeltBlock.entityInside`'s `entityIn.setOnGround(true)`; a player's own client owns it.
        if kind != "minecraft:player" {
            let _ = e.set_on_ground(&mut *lv.host, true);
        }
    }
    if !told.is_empty() {
        for (players, seen) in nearby::by_watchers(lv, &told) {
            send_passengers(lv, &players, &seen);
        }
    }
}

/// The passengers' part of `BeltBlockEntity.tick` (`BeltBlockEntity.java:130-151`) for the
/// controller `c` turning at `rpm`, once its items have moved: each passenger that stays is
/// transported.
fn tick_passengers(lv: &mut ServerLevel<'_>, c: [i32; 3], rpm: f32, horizontal: bool) {
    let dim = lv.dim;
    let ids: Vec<u32> = with_world(|w| {
        w.dims[dim]
            .belts
            .get(&c)
            .map(|b| b.passengers.ids().collect())
    })
    .flatten()
    .unwrap_or_default();
    let gone: Vec<u32> = ids
        .into_iter()
        .filter(|&id| !can_be_transported(lv, id))
        .collect();
    let turn = with_world(|w| {
        w.dims[dim].belts.get_mut(&c).map(|b| {
            b.passengers
                .tick(rpm != 0.0, horizontal, |id| !gone.contains(&id))
        })
    })
    .flatten()
    .unwrap_or_default();
    if turn.left {
        let players = lv.watchers(c);
        send_passengers(lv, &players, &[c]);
    }
    for (id, info) in turn.carried {
        if transport_passenger(lv, rpm, id, &info) {
            with_world(|w| {
                if let Some(b) = w.dims[dim].belts.get_mut(&c) {
                    b.passengers.blocked(id);
                }
            });
        }
    }
}

/// `BeltMovementHandler.transportEntity` for the passenger `id`, from where it last touched the
/// belt (`info`), the controller turning at `rpm`: it is moved as the belt runs
/// (`passenger_motion`), toward the middle, up a slope by stepping up its stairs (`BeltShapes`)
/// and down it at the belt's speed. The mod API moves an entity only by its motion
/// (`EntityRef::set_delta_movement`), so a passenger is given the belt's motion each tick rather
/// than moved by it. Mobs are slowed (slowness II for half a second) and take no fall damage while
/// carried. A player is moved by its own client (`carry_local_player`) and its server copy the
/// same way (`carry_server_player`). True when another entity blocks the passenger.
fn transport_passenger(
    lv: &mut ServerLevel<'_>,
    rpm: f32,
    id: u32,
    info: &belt::TransportedEntityInfo,
) -> bool {
    let Some(e) = lv.host.entity(id) else {
        return false;
    };
    let (Some(feet), Some(v)) = (e.position(&*lv.host), e.delta_movement(&*lv.host)) else {
        return false;
    };
    let pos = info.last_collided_pos;
    let at = feet.map(|v| v.floor() as i32);
    // Don't fight other belts.
    if segment_at(lv, pos).is_none() || at != pos && segment_at(lv, at).is_some() {
        return false;
    }
    if !belt::passenger_locked(&info.last_collided_state, pos, feet, rpm) {
        return false;
    }
    let player = e
        .kind(&*lv.host)
        .is_some_and(|k| k.name(&*lv.host) == "minecraft:player");
    // Lock mobs in place: MOVEMENT_SLOWDOWN 10 ticks, amplifier 1, hidden. It comes before the
    // off-centre return, so a mob too far off the middle to be moved is slowed all the same.
    if !player
        && let (Some(living), Some(key)) =
            (lv.host.living(e), lv.host.effect_key("minecraft:slowness"))
    {
        living.add_effect(
            &mut *lv.host,
            &crate::platform::ActiveEffect::new(key, 10, 1, false, false, false),
        );
    }
    let Some(m) = belt::passenger_motion(&info.last_collided_state, pos, feet, rpm, false) else {
        return false;
    };
    if belt::movement_speed(rpm).abs() < 0.5
        && blocked_by_entity(&*lv.host, lv.level, e, m) == Some(true)
    {
        if !player {
            let _ = e.set_delta_movement(&mut *lv.host, [0.0; 3]);
        }
        return true;
    }
    if player {
        carry_server_player(lv, e, &info.last_collided_state, pos, feet, rpm);
        return false;
    }
    let _ = e.reset_fall_distance(&mut *lv.host);
    // Up a slope it climbs the belt's stairs as it is pushed along (gravity keeps it on
    // them); down one it sinks at the belt's speed against gravity (0.08 a tick).
    let vy = if m[1] < 0.0 {
        m[1] + 0.08
    } else if m[1] > 0.0 {
        v[1].min(0.0)
    } else {
        v[1]
    };
    let _ = e.set_delta_movement(&mut *lv.host, [m[0], vy, m[2]]);
    false
}

/// `BeltMovementHandler.transportEntity` for a player's server copy, in Create's order. A
/// server player's input is not read: it is pulled to the middle as Create's server does.
fn carry_server_player(
    lv: &mut ServerLevel<'_>,
    e: crate::platform::EntityRef,
    seg: &belt::Segment,
    pos: [i32; 3],
    feet: [f64; 3],
    rpm: f32,
) {
    let Some(carry) = belt::Carry::new(seg, pos, feet, rpm, false) else {
        return;
    };
    let _ = e.reset_fall_distance(&mut *lv.host);
    for m in carry.moves() {
        if e.move_by(&mut *lv.host, m, crate::platform::MoveCause::SelfMovement)
            .is_err()
        {
            return;
        }
    }
    let _ = e.set_on_ground(&mut *lv.host, true);
    let Some(after) = e.position(&*lv.host) else {
        return;
    };
    let at = after.map(|v| v.floor() as i32);
    let belt_under =
        segment_at(lv, at).is_some() || segment_at(lv, [at[0], at[1] - 1, at[2]]).is_some();
    if let Some(past) = carry.past_slope(belt_under) {
        if past.lift != 0.0 {
            let _ = e.set_pos(&mut *lv.host, [after[0], after[1] + past.lift, after[2]]);
        }
        let _ = e.set_delta_movement(&mut *lv.host, past.velocity);
        let _ = e.sync_velocity(&mut *lv.host);
    }
}

/// The player `e` is, among this level's.
fn player_of(lv: &ServerLevel<'_>, e: crate::platform::EntityRef) -> Option<PlayerRef> {
    lv.players().into_iter().find(|p| p.entity() == e)
}

/// `BeltMovementHandler.canBeTransported`: alive, and not a player sneaking out of cardboard.
fn can_be_transported(lv: &ServerLevel<'_>, id: u32) -> bool {
    let Some(e) = lv.host.entity(id) else {
        return false;
    };
    if !crate::glue::items::potato::alive(&*lv.host, e) {
        return false;
    }
    player_of(lv, e).is_none_or(|p| {
        !crate::glue::items::sneaking(&*lv.host, p)
            || crate::glue::cardboard::hides(&*lv.host, p.entity())
    })
}

/// `BeltBlock.entityInside` (`BeltBlock.java:178-184`): whether `e` can ride the belt it is in
/// (a flying player, one in diving boots or one sneaking out of cardboard does not).
fn rides(lv: &ServerLevel<'_>, e: crate::platform::EntityRef, id: u32, kind: &str) -> bool {
    if !can_be_transported(lv, id) {
        return false;
    }
    let diving = lv
        .host
        .living(e)
        .and_then(|l| l.equipment(&*lv.host, crate::platform::EquipmentSlot::Feet))
        .is_some_and(|s| crate::glue::equipment::wears_diving_boots(&*lv.host, &s));
    if diving {
        return false;
    }
    if kind != "minecraft:player" {
        return true;
    }
    let Some(p) = player_of(lv, e) else {
        return false;
    };
    !p.abilities(&*lv.host).is_some_and(|a| a.flying)
}

/// Tells `players` the passengers of each of `controllers` (`create:belt_passengers`).
pub fn send_passengers(lv: &mut ServerLevel<'_>, players: &[PlayerRef], controllers: &[[i32; 3]]) {
    let dim = lv.dim;
    for &c in controllers {
        let passengers = with_world(|w| w.dims[dim].belts.get(&c).map(|b| b.passengers.clone()))
            .flatten()
            .unwrap_or_default();
        net::send_to_players(
            &mut *lv.host,
            players,
            belt::PASSENGERS_CHANNEL,
            &belt::encode_passengers(c, &passengers),
        );
    }
}

type BeltContact = ([i32; 3], belt::Segment);

/// A sloped belt's contact: the feet cell and below it first, then the footprint edge.
fn slope_belt_contact(
    host: &dyn crate::platform::Host,
    level: crate::platform::LevelRef,
    entity: crate::platform::EntityRef,
    at: [i32; 3],
) -> Option<BeltContact> {
    let segment = |p| client_segment(host, level, p);
    let below = [at[0], at[1] - 1, at[2]];
    // `entityInside` of the blocks its box is in (Create's `checkInsideBlocks` asks every block
    // the box reaches, whatever its shape): off the end of a belt, the segment still under the
    // box's edge carries it until it falls.
    let under_box = || {
        let [lo, hi] = entity.bounding_box(host)?;
        let (x0, x1) = (
            (lo[0] + 1.0e-7).floor() as i32,
            (hi[0] - 1.0e-7).floor() as i32,
        );
        let (z0, z1) = (
            (lo[2] + 1.0e-7).floor() as i32,
            (hi[2] - 1.0e-7).floor() as i32,
        );
        (x0..=x1)
            .flat_map(|x| (z0..=z1).map(move |z| [x, at[1], z]))
            .find_map(|p| segment(p).map(|s| (p, s)))
    };
    segment(at)
        .map(|s| (at, s))
        .or_else(|| segment(below).map(|s| (below, s)))
        .or_else(under_box)
}

/// One contact owns the whole tick: prefer confirmed flat support, unless a separate belt in
/// the feet cell owns the handoff. Otherwise a flat belt carries only from the feet cell (a
/// player standing on a slope's top end over a flat belt's start, `BeltMovementHandler.java:80`).
fn player_belt_contact(
    at: [i32; 3],
    flat: Option<BeltContact>,
    belt_in_feet_cell: bool,
    slope: impl FnOnce() -> Option<BeltContact>,
) -> Option<BeltContact> {
    flat.filter(|(pos, _)| *pos == at || !belt_in_feet_cell)
        .or_else(|| slope().filter(|(pos, seg)| seg.slope != belt::Slope::Horizontal || *pos == at))
}

fn client_segment(
    host: &dyn crate::platform::Host,
    level: crate::platform::LevelRef,
    pos: [i32; 3],
) -> Option<belt::Segment> {
    super::super::client_state(host, level.block_state(host, pos)?)?
        .1
        .belt
}

/// A belt face at the player's exact foot-centre contact, the cell `updateEntityAfterFallOn`
/// reads (`PlayerRef::supporting_block` would add none). The client gets no box sweep
/// (`entity_inside` is server-only); do not register overhangs or proximity.
fn belt_support(
    host: &dyn crate::platform::Host,
    level: crate::platform::LevelRef,
    feet: [f64; 3],
) -> Option<BeltContact> {
    let [x, y, z] = feet;
    let Ok(crate::platform::ClipOutcome::Hit(hit)) = level.clip(
        host,
        [x, y + 1.0, z],
        [x, y - 1.0, z],
        crate::platform::ClipBlock::Collider,
        crate::platform::ClipFluid::None,
        crate::platform::CollisionContext::Empty,
    ) else {
        return None;
    };
    if hit.inside || hit.world_border || hit.face != BlockFace::Up || hit.location[1] != y {
        return None;
    }
    let segment = client_segment(host, level, hit.block)?;
    (segment.slope == belt::Slope::Horizontal).then_some((hit.block, segment))
}

/// `BeltMovementHandler.shouldIgnoreBlocking`: a hanging entity, one pistons ignore, or one
/// riding `me`. None when the client cannot read `other`.
fn ignores_blocking(
    host: &dyn crate::platform::Host,
    me: crate::platform::EntityRef,
    other: crate::platform::EntityRef,
) -> Option<bool> {
    if other.is_hanging(host).ok()? == Some(true) {
        return Some(true);
    }
    if other.piston_push_reaction(host).ok()? == Some(crate::platform::PushReaction::IgnoreEntity) {
        return Some(true);
    }
    Some(other.vehicle(host).is_some() && other.root_vehicle(host) == Some(me))
}

/// Half a block along `motion`; None while it is zero, which has no direction.
fn half_block_ahead(motion: [f64; 3]) -> Option<[f64; 3]> {
    let length = (motion[0] * motion[0] + motion[1] * motion[1] + motion[2] * motion[2]).sqrt();
    (length > 0.0).then(|| motion.map(|v| v / length * 0.5))
}

/// The "Entity Collisions" of `BeltMovementHandler.transportEntity`: whether an entity that is
/// not ignored (`ignores_blocking`) stands in the box `e` would reach half a block along
/// `motion` (nothing, while it has no direction). None when the host cannot read a body.
fn blocked_by_entity(
    host: &dyn crate::platform::Host,
    level: crate::platform::LevelRef,
    e: crate::platform::EntityRef,
    motion: [f64; 3],
) -> Option<bool> {
    let Some(ahead) = half_block_ahead(motion) else {
        return Some(false);
    };
    let [lo, hi] = e.bounding_box(host)?;
    let from = std::array::from_fn(|i| lo[i] + ahead[i] + ahead[i].abs());
    let to = std::array::from_fn(|i| hi[i] + ahead[i] - ahead[i].abs());
    level
        .entities_in(host, from, to)?
        .into_iter()
        .try_fold(false, |any, other| {
            if other == e {
                return Some(any);
            }
            Some(any || !ignores_blocking(host, e, other)?)
        })
}

/// `BeltMovementHandler.transportEntity` for the local player after travel, before its position
/// report: one contact, then Create's moves, and past a slope its lift and motion.
pub fn carry_local_player(host: &mut dyn crate::platform::ClientHost, player: PlayerRef) {
    if host.local_player() != Some(player) {
        return;
    }
    let e = player.entity();
    let (Some(feet), Some(level)) = (e.position(&*host), player.level(&*host)) else {
        return;
    };
    if player.abilities(&*host).is_some_and(|a| a.flying) {
        return;
    }
    let at = feet.map(|v| v.floor() as i32);
    let flat = (e.on_ground(&*host) == Some(true))
        .then(|| belt_support(&*host, level, feet))
        .flatten();
    let belt_in_feet_cell =
        flat.is_some_and(|(pos, _)| pos != at) && client_segment(&*host, level, at).is_some();
    let Some((pos, seg)) = player_belt_contact(at, flat, belt_in_feet_cell, || {
        slope_belt_contact(&*host, level, e, at)
    }) else {
        return;
    };
    let boots = host
        .living(e)
        .and_then(|living| living.equipment(&*host, crate::platform::EquipmentSlot::Feet));
    if boots
        .as_ref()
        .is_some_and(|s| super::super::equipment::wears_diving_boots(&*host, s))
    {
        return;
    }
    if e.is_shift_key_down(&*host) == Some(true)
        && (!boots.is_some_and(|s| s.item().name(&*host) == "create:cardboard_boots")
            || !crate::glue::cardboard::hides(&*host, player.entity()))
    {
        return;
    }
    let rpm = super::super::kinetics::shown_speeds(&*host, level, pos)[0];
    let Some(carry) = belt::Carry::new(
        &seg,
        pos,
        feet,
        rpm,
        super::super::equipment::player_steering(),
    ) else {
        return;
    };
    if belt::movement_speed(rpm).abs() < 0.5 {
        match blocked_by_entity(&*host, level, e, carry.movement) {
            // A body the client cannot read: neither move the player nor stop it.
            None => return,
            Some(true) => {
                let _ = e.set_delta_movement(&mut *host, [0.0; 3]);
                return;
            }
            Some(false) => {}
        }
    }
    for m in carry.moves() {
        if e.move_by(&mut *host, m, crate::platform::MoveCause::SelfMovement)
            .is_err()
        {
            return;
        }
    }
    let Some(after) = e.position(&*host) else {
        return;
    };
    if seg.slope == belt::Slope::Horizontal {
        if belt_support(&*host, level, after).is_some() {
            let _ = e.set_on_ground(&mut *host, true);
        }
        return;
    }
    let _ = e.set_on_ground(&mut *host, true);
    let at = after.map(|v| v.floor() as i32);
    let belt_under = [at, [at[0], at[1] - 1, at[2]]]
        .into_iter()
        .any(|p| client_segment(&*host, level, p).is_some());
    if let Some(past) = carry.past_slope(belt_under) {
        if past.lift != 0.0 {
            let _ = e.set_pos(&mut *host, [after[0], after[1] + past.lift, after[2]]);
        }
        let _ = e.set_delta_movement(&mut *host, past.velocity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{BELT_MIDDLE_EAST, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    const DIAMOND: &str = "minecraft:diamond";

    #[test]
    fn belt_cuts_are_saved_with_their_column_and_read_back() {
        let cuts = [([3, -60, 14], [3, -59, 15]), ([15, 8, 0], [16, 8, 0])];
        let other = ([20, 8, 0], [19, 8, 0]);
        let table = create_engine::world::StateTable::new(
            1,
            std::iter::empty::<(&str, std::iter::Empty<(&str, &str)>)>(),
        );
        let mut w = create_engine::world::CreateWorld::new(table);
        w.load_belt_cuts(0, cuts.into_iter().chain([other]));
        with_test_world(w, || {
            let mut data = Compound::new();
            cuts_to_nbt(0, [0, 0], &mut data);
            assert_eq!(cuts_from_nbt(&data), cuts);
            let mut none = Compound::new();
            cuts_to_nbt(0, [5, 5], &mut none);
            assert!(none.is_empty());
            let Some(Tag::IntArray(v)) = data.get(&BELT_CUTS.into()).cloned() else {
                panic!("{data:?}");
            };
            let ragged = Compound::from([(BELT_CUTS.into(), Tag::IntArray(v[..7].to_vec()))]);
            assert!(cuts_from_nbt(&ragged).is_empty());
        });
    }

    /// Create's Java has the whole stack in one item entity; the game takes none over 64.
    #[test]
    fn more_than_a_stack_leaves_a_belt_as_full_stacks() {
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            let seg = belt::Segment {
                facing: Dir::South,
                slope: belt::Slope::Horizontal,
                part: belt::Part::Start,
            };
            let item = belt::Item::new(DIAMOND, 200, 0, false);
            eject_item(&mut s.level(), [0, 64, 0], &seg, 3, 64.0, &item);
            let counts: Vec<u32> = s.dropped.iter().map(|(_, n)| *n).collect();
            assert_eq!(counts, [64, 64, 64, 8]);
            assert!(s.dropped_items.iter().all(|(_, id)| id == DIAMOND));

            s.dropped.clear();
            let stack = belt_stack(&s.level(), &item).unwrap();
            s.level().spawn_stack([0.0; 3], stack, [0.0; 3]);
            let counts: Vec<u32> = s.dropped.iter().map(|(_, n)| *n).collect();
            assert_eq!(counts, [64, 64, 64, 8]);

            s.join(1);
            let stack = belt_stack(&s.level(), &item).unwrap();
            items::give(&mut s, 1, stack);
            let given: u32 = s.carried(1).iter().map(|(_, n)| n).sum();
            assert_eq!(given, 200);
        });
    }

    /// `DepotBehaviour.insert` (`stackTooLarge`): one full stack goes in, the rest stays on the
    /// belt. A chute's and a brass tunnel's slot hold no more either.
    #[test]
    fn a_slot_past_a_belt_takes_one_stack_of_a_larger_one() {
        isolated_assembly(
            "glue::logistics::belt::tests::a_slot_past_a_belt_takes_one_stack_of_a_larger_one",
            || {
                const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
                const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=straight]";
                let extra = [("create:depot", 0), (CHUTE, 0), (TUNNEL, 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.whole_transactions = true;
                    let [depot, chute, tunnel] = [[0, 64, 0], [4, 64, 0], [8, 64, 0]];
                    s.container(depot, "create:depot", create_engine::depot::SLOTS);
                    s.container(chute, CHUTE, 1);
                    s.container(tunnel, TUNNEL, 1);
                    with_world(|w| w.dims[0].depots.insert(depot, None));
                    let item = belt::Item::new(DIAMOND, 200, 0, false);
                    let lv = &mut s.level();
                    for at in [depot, chute] {
                        for simulate in [true, false] {
                            let left = handle_insertion(lv, at, Dir::East, &item, true, simulate);
                            assert_eq!(left, Some(136), "{at:?}, simulate {simulate}");
                        }
                    }
                    let left = super::super::tunnel::take_stack(lv, tunnel, &item, Dir::West);
                    assert_eq!(left, 136);
                    for at in [depot, chute, tunnel] {
                        let held = items::slot(lv, at, 0).map(|s| s.count());
                        assert_eq!(held, Some(64), "{at:?}");
                    }
                });
            },
        );
    }

    /// `DepotBehaviour.insert`: a stack arriving from a side slides in (`DEPOT_SLIDE`), one from
    /// above plops down (`DEPOT_PLOP`), once each.
    #[test]
    fn a_stack_landing_on_an_empty_depot_sounds_once() {
        isolated_assembly(
            "glue::logistics::belt::tests::a_stack_landing_on_an_empty_depot_sounds_once",
            || {
                let extra = [("create:depot", 0)];
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |_| {});
                with_test_world(world, || {
                    s.whole_transactions = true;
                    let depot = [0, 64, 0];
                    s.container(depot, "create:depot", create_engine::depot::SLOTS);
                    with_world(|w| w.dims[0].depots.insert(depot, None));
                    let item = belt::Item::new(DIAMOND, 1, 0, false);
                    {
                        let lv = &mut s.level();
                        assert_eq!(
                            handle_insertion(lv, depot, Dir::East, &item, true, false),
                            Some(0)
                        );
                    }
                    assert_eq!(s.sounds, ["minecraft:block.sand.break"]);
                    assert_eq!(s.sounds_volume, [(0.125, 1.5)]);

                    {
                        let lv = &mut s.level();
                        assert!(items::set_slot(lv, depot, 0, None));
                    }
                    with_world(|w| w.depot_put(0, depot, None));
                    s.sounds.clear();
                    s.sounds_volume.clear();
                    {
                        let lv = &mut s.level();
                        assert_eq!(
                            handle_insertion(lv, depot, Dir::Down, &item, true, false),
                            Some(0)
                        );
                    }
                    assert_eq!(s.sounds, ["minecraft:entity.item_frame.add_item"]);
                    assert_eq!(s.sounds_volume, [(0.25, 1.25)]);
                });
            },
        );
    }

    #[test]
    fn adjacent_flat_and_sloped_belts_cannot_both_carry_a_player() {
        let at = [0, 1, 0];
        let horizontal = belt::Segment {
            facing: Dir::East,
            slope: belt::Slope::Horizontal,
            part: belt::Part::Middle,
        };
        let flat = ([0, 0, 0], horizontal);
        let slope = belt::Segment {
            slope: belt::Slope::Upward,
            ..horizontal
        };

        // A slope crossing the footprint's edge must not add a push to confirmed flat carry.
        assert_eq!(
            player_belt_contact(at, Some(flat), false, || panic!(
                "flat already owns the tick"
            )),
            Some(flat),
        );
        // When the slope enters the feet cell it takes over, with no SELF move from below it.
        assert_eq!(
            player_belt_contact(at, Some(flat), true, || Some((at, slope))),
            Some((at, slope)),
        );
        // Keep the slope fallback, but never use its coarse footprint to carry on a flat.
        assert_eq!(
            player_belt_contact(at, None, false, || Some(([1, 1, 0], slope))),
            Some(([1, 1, 0], slope)),
        );
        assert_eq!(player_belt_contact(at, None, false, || Some(flat)), None);
        // Off a slope's top end onto a flat belt's start, the flat belt in the feet cell carries.
        let start = (at, horizontal);
        assert_eq!(
            player_belt_contact(at, None, false, || Some(start)),
            Some(start)
        );
    }

    #[test]
    fn only_tunnels_and_funnels_not_facing_up_are_excluded_from_covering() {
        use create_engine::Block;
        assert!(cover_excluded(Block::AndesiteTunnel, None));
        assert!(cover_excluded(Block::BrassTunnel, Some(Dir::Up)));
        assert!(cover_excluded(Block::BrassFunnel, Some(Dir::North)));
        assert!(cover_excluded(Block::AndesiteBeltFunnel, None));
        assert!(!cover_excluded(Block::AndesiteFunnel, Some(Dir::Up)));
        assert!(!cover_excluded(Block::Shaft, Some(Dir::North)));
    }

    #[test]
    fn a_cover_is_half_a_block_wide_each_way_and_starts_at_the_bottom() {
        let floor = 1.0;
        assert!(boxes_cover_belt(&[[0.0, 1.0, 0.0, 1.0, 2.0, 1.0]], floor));
        assert!(boxes_cover_belt(&[[0.0, 1.0, 0.0, 1.0, 1.5, 1.0]], floor));
        assert!(boxes_cover_belt(
            &[
                [0.0, 1.0, 0.0, 0.5, 2.0, 1.0],
                [0.5, 1.0, 0.0, 1.0, 2.0, 1.0]
            ],
            floor,
        ));
        assert!(!boxes_cover_belt(&[], floor));
        assert!(!boxes_cover_belt(&[[0.0, 1.5, 0.0, 1.0, 2.0, 1.0]], floor));
        assert!(!boxes_cover_belt(&[[0.4, 1.0, 0.0, 0.6, 2.0, 1.0]], floor));
        assert!(!boxes_cover_belt(&[[0.0, 1.0, 0.4, 1.0, 2.0, 0.6]], floor));
    }

    #[test]
    fn each_cover_check_of_a_level_runs_once() {
        let (a, b, c) = ([0, 1, 0], [1, 1, 0], [2, 1, 0]);
        let mut checks = vec![(0, a), (1, b), (0, a), (0, c), (1, b), (0, a)];
        assert_eq!(take_cover_checks(&mut checks, 0), vec![a, c]);
        assert_eq!(checks, vec![(1, b), (1, b)]);
        assert_eq!(take_cover_checks(&mut checks, 1), vec![b]);
        assert!(checks.is_empty());
    }

    /// Merges `key` = `tag` into the block entity at `pos`, as a load or sync would.
    fn merge(s: &mut TestServer, pos: [i32; 3], key: &str, tag: crate::platform::Tag) {
        let lv = s.level();
        let e = lv.host.block_entity(lv.level, pos).unwrap();
        let data = crate::platform::Compound::from([(key.into(), tag)]);
        assert!(e.merge_data(&mut *lv.host, data).is_ok());
    }

    /// The segment at `pos` a belt of its own in the world, as a placed belt's controller is.
    fn lone_belt(pos: [i32; 3]) {
        with_world(|w| {
            let d = &mut w.dims[0];
            d.belt_of.insert(pos, pos);
            d.belts.insert(
                pos,
                create_engine::world::Belt {
                    chain: vec![pos],
                    segment: belt::Segment {
                        facing: Dir::East,
                        slope: belt::Slope::Horizontal,
                        part: belt::Part::Middle,
                    },
                    items: belt::Inventory::fresh(Vec::new()),
                    passengers: Default::default(),
                },
            );
        });
    }

    /// `BeltBlock.useItemOn`: taking items off by hand is heard, an empty belt is not.
    #[test]
    fn taking_items_off_a_belt_is_heard() {
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            let pos = [2, 64, 2];
            s.place(pos, BELT_MIDDLE_EAST);
            s.join(1);
            lone_belt(pos);
            assert!(use_belt(&mut s.level(), pos, 1));
            assert!(s.sounds.is_empty());
            let mut item = belt::Item::new(DIAMOND, 3, 0, false);
            item.position = 0.5;
            with_world(|w| {
                let b = w.dims[0].belts.get_mut(&pos).unwrap();
                b.items = belt::Inventory::fresh(vec![item]);
            });
            assert!(use_belt(&mut s.level(), pos, 1));
            assert_eq!(s.sounds, ["minecraft:entity.item.pickup"]);
            assert_eq!(s.sounds_volume[0].0, 0.2);
        });
    }

    /// What a drain, an ejector or an arm hands a belt has its progress on the item: the belt keeps
    /// it beside the name, where the machines over it look.
    #[test]
    fn a_belt_takes_the_progress_off_an_item_s_name() {
        let (s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            let mut stack = s.stack(DIAMOND, 3);
            stacks::set_sequenced_progress(&mut stack, "test:assembly", 2, 0.0);
            let whole = belt::Item::new(items::key_of(&s, &stack), 3, 0, false);
            let item = apart(&whole);
            assert_eq!(
                (item.item.to_string(), item.progress.clone()),
                belt_name(&s, &stack)
            );
            assert!(item.progress.is_some());
            assert_eq!(apart(&item), item);
            let plain = belt::Item::new(DIAMOND, 3, 0, false);
            assert_eq!(apart(&plain), plain);
        });
    }

    /// Items that only moved still have their belt saved: whole while it has no record yet.
    #[test]
    fn a_belt_whose_items_moved_is_saved() {
        use crate::glue::persist;
        let pos = [0, 64, 0];
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            lone_belt(pos);
            persist::clear();
            save_belts(&mut s.level());
            assert!(!persist::marked(0, pos));
            with_world(|w| w.belt_items_moved(0, pos));
            save_belts(&mut s.level());
            assert!(persist::marked(0, pos));
        });
    }

    /// A chunk's save has the items where they are, though the record was made before they moved.
    #[test]
    fn a_moving_belt_is_saved_with_its_items_where_they_are() {
        use crate::glue::subsystem::Subsystem as _;
        let pos = [0, 64, 0];
        let (_, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            lone_belt(pos);
            let put = |places: &[f32]| {
                let item = |at: &f32| belt::Item {
                    position: *at,
                    ..belt::Item::new("minecraft:iron_ingot", 3, 0, false)
                };
                let items = places.iter().map(item).collect();
                with_world(|w| {
                    let b = w.dims[0].belts.get_mut(&pos).unwrap();
                    b.items = belt::Inventory::fresh(items);
                });
            };
            put(&[0.75, 0.25]);
            let inventory = with_world(|w| w.belt_to_save(0, pos)).flatten().unwrap();
            let record = Compound::from([(
                super::super::INVENTORY.into(),
                Tag::Compound(super::super::belt_to_tag(&inventory)),
            )]);
            let saved = || {
                let mut fields = record.clone();
                super::super::Logistics.live_fields(
                    0,
                    0,
                    pos,
                    create_engine::Block::Belt,
                    &mut fields,
                );
                let Some(Tag::Compound(c)) = fields.get(&super::super::INVENTORY.into()) else {
                    panic!("{fields:?}");
                };
                let items = super::super::belt_from_tag(c).unwrap().items;
                items
                    .iter()
                    .map(|i| (i.position, i.count))
                    .collect::<Vec<_>>()
            };
            put(&[0.875, 0.375]);
            assert_eq!(saved(), [(0.875, 3), (0.375, 3)]);
            // As they lie on it too, and while the belt waits for its far end's chunk.
            with_world(|w| {
                let mut items = w.dims[0].belts.remove(&pos).unwrap().items;
                items.items[0].side_offset = 0.25;
                items.items[0].angle = 45;
                w.restore_staged_belt(0, pos, items, None);
            });
            assert_eq!(saved(), [(0.875, 3), (0.375, 3)]);
            let mut fields = record.clone();
            super::super::Logistics.live_fields(0, 0, pos, create_engine::Block::Belt, &mut fields);
            let Some(Tag::Compound(c)) = fields.get(&super::super::INVENTORY.into()) else {
                panic!("{fields:?}");
            };
            let first = &super::super::belt_from_tag(c).unwrap().items[0];
            assert_eq!((first.side_offset, first.angle), (0.25, 45));
            lone_belt(pos);
            // Another number of items is not the record's: that is saved whole first.
            put(&[0.5]);
            assert_eq!(saved(), [(0.75, 3), (0.25, 3)]);
        });
    }

    #[test]
    fn a_belt_standing_or_moving_sends_long_items_short() {
        use crate::glue::logistics::names::{
            SHOWN_MAX,
            testing::{assert_drawn_the_same, chestplate},
        };
        let pos = [0, 64, 0];
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            s.join(1);
            s.online.push(1);
            lone_belt(pos);
            let item = belt::Item::new(chestplate(), 1, 0, false);
            with_world(|w| {
                let b = w.dims[0].belts.get_mut(&pos).unwrap();
                b.items = belt::Inventory::fresh(vec![item]);
            });
            let mut carried = crate::platform::Compound::new();
            super::super::carried::inspect_belt(0, pos, &mut carried);
            let key = super::super::carried::BELT_SHOWN.into();
            let Some(crate::platform::Tag::ByteArray(moving)) = carried.get(&key) else {
                panic!("what clients draw");
            };
            let mut lv = s.level();
            let players = lv.players();
            send_belts(&mut lv, &players, &[pos]);
            let standing = &s.sent.iter().find(|m| m.1 == belt::CHANNEL).unwrap().2;
            for sent in [moving, standing] {
                let shown = belt::decode(sent);
                assert_drawn_the_same(&shown[0].items.items[0].item, SHOWN_MAX);
            }
        });
    }

    const STEEL: &str = "alloyed:steel_casing";
    const BRONZE: &str = "alloyed:bronze_casing";

    fn alloyed_casing(metal: &'static str) -> crate::api::blocks::BeltCasing {
        let (item, sprite, cover_x, cover_z) = match metal {
            "steel" => (
                STEEL,
                "alloyed:block/steel_belt_casing",
                "alloyed:block/belt_cover/steel_belt_cover_x",
                "alloyed:block/belt_cover/steel_belt_cover_z",
            ),
            _ => (
                BRONZE,
                "alloyed:block/bronze_belt_casing",
                "alloyed:block/belt_cover/bronze_belt_cover_x",
                "alloyed:block/belt_cover/bronze_belt_cover_z",
            ),
        };
        crate::api::blocks::BeltCasing::new(item, sprite, cover_x, cover_z)
    }

    /// Registration refuses ids that aren't namespaced, Create's and the game's namespaces for
    /// the block and the item, and a block or item another casing has.
    #[test]
    fn belt_casing_registrations_are_refused_with_their_reason() {
        isolated_assembly(
            "glue::logistics::belt::tests::belt_casing_registrations_are_refused_with_their_reason",
            || {
                fn register(r: &mut dyn crate::platform::Registrar) {
                    use crate::api::blocks::{BeltCasing, BeltCasingError, register_belt_casing};
                    let steel = alloyed_casing("steel");
                    let id = |id: &str| id.to_owned();
                    for (block, casing, refusal) in [
                        (
                            "steel_casing",
                            steel,
                            BeltCasingError::InvalidId {
                                id: id("steel_casing"),
                            },
                        ),
                        (
                            "Alloyed:steel",
                            steel,
                            BeltCasingError::InvalidId {
                                id: id("Alloyed:steel"),
                            },
                        ),
                        (
                            "create:steel_casing",
                            steel,
                            BeltCasingError::ReservedNamespace {
                                id: id("create:steel_casing"),
                            },
                        ),
                        (
                            "minecraft:steel_casing",
                            steel,
                            BeltCasingError::ReservedNamespace {
                                id: id("minecraft:steel_casing"),
                            },
                        ),
                        (
                            STEEL,
                            BeltCasing::new(
                                "create:brass_casing",
                                steel.sprite,
                                steel.cover_x,
                                steel.cover_z,
                            ),
                            BeltCasingError::ReservedNamespace {
                                id: id("create:brass_casing"),
                            },
                        ),
                        (
                            STEEL,
                            BeltCasing::new(steel.item, "steel belt", steel.cover_x, steel.cover_z),
                            BeltCasingError::InvalidId {
                                id: id("steel belt"),
                            },
                        ),
                        (
                            STEEL,
                            BeltCasing::new(steel.item, steel.sprite, steel.cover_x, ""),
                            BeltCasingError::InvalidId { id: id("") },
                        ),
                    ] {
                        assert_eq!(
                            register_belt_casing(r, block, casing),
                            Err(refusal),
                            "{block}"
                        );
                    }
                    // Nothing refused was kept.
                    assert!(super::super::casing::usable().is_empty());
                    assert_eq!(register_belt_casing(r, STEEL, steel), Ok(()));
                    assert_eq!(
                        register_belt_casing(r, STEEL, alloyed_casing("bronze")),
                        Err(BeltCasingError::Duplicate { id: id(STEEL) })
                    );
                    assert_eq!(
                        register_belt_casing(r, BRONZE, steel),
                        Err(BeltCasingError::Duplicate { id: id(STEEL) })
                    );
                    assert_eq!(
                        register_belt_casing(r, BRONZE, alloyed_casing("bronze")),
                        Ok(())
                    );
                    // A Create cover or sprite may be reused; only the ids are checked.
                    let reuse = BeltCasing::new(
                        "other:casing",
                        create_engine::belt::CASING_SPRITE,
                        create_engine::belt::COVER_MODELS[2],
                        create_engine::belt::COVER_MODELS[3],
                    );
                    assert_eq!(register_belt_casing(r, "other:casing", reuse), Ok(()));
                    let blocks: Vec<_> = super::super::casing::usable()
                        .iter()
                        .map(|m| m.block)
                        .collect();
                    assert_eq!(blocks, [STEEL, BRONZE, "other:casing"]);
                }
                let (_s, _world) = TestServer::with_carts(&[], register);
            },
        );
    }

    /// Stock and addon casings on a belt: each item cases a segment, flat or sloped, keeping its
    /// own name (`andesite`, `brass` or the casing block's id) and nothing used up; a change shows
    /// the old casing's particles once; the wrench takes it off with its particles and gives
    /// nothing back; `Covered` stays apart; and the saved name reads back the same after a reload.
    #[test]
    fn stock_and_addon_casings_case_belts_and_come_off_without_refunds() {
        isolated_assembly(
            "glue::logistics::belt::tests::stock_and_addon_casings_case_belts_and_come_off_without_refunds",
            || {
                fn register(r: &mut dyn crate::platform::Registrar) {
                    use crate::api::blocks::register_belt_casing;
                    r.block_key(STEEL);
                    r.block_key(BRONZE);
                    register_belt_casing(r, STEEL, alloyed_casing("steel")).unwrap();
                    register_belt_casing(r, BRONZE, alloyed_casing("bronze")).unwrap();
                    // A casing whose mod declares neither its block nor its item here.
                    let gone = crate::api::blocks::BeltCasing::new(
                        "gone:casing",
                        "gone:block/casing",
                        "gone:block/cover_x",
                        "gone:block/cover_z",
                    );
                    register_belt_casing(r, "gone:casing", gone).unwrap();
                }
                let props: crate::glue::states::tests::Props = &[
                    ("casing", &["false", "true"]),
                    ("facing", &["east", "south"]),
                    ("part", &["start", "middle", "end"]),
                    (
                        "slope",
                        &["horizontal", "upward", "downward", "vertical", "sideways"],
                    ),
                ];
                let mut extra = crate::glue::states::tests::every_state("create:belt", props, &[]);
                let casings = [
                    "create:andesite_casing",
                    "create:brass_casing",
                    STEEL,
                    BRONZE,
                ];
                extra.extend(casings.map(|c| (c, 0)));
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&extra, &casings, register);
                with_test_world(world, || {
                    s.keep_entities_of_same_block = true;
                    s.join(1);
                    super::super::casing::world_opened(&s);
                    let usable: Vec<_> = super::super::casing::usable()
                        .iter()
                        .map(|m| m.block)
                        .collect();
                    assert_eq!(usable, [STEEL, BRONZE], "the missing casing isn't used");

                    let state = |slope: &str, cased: bool| {
                        format!("create:belt[casing={cased},facing=east,part=middle,slope={slope}]")
                    };
                    let place = |s: &mut TestServer, pos: [i32; 3], slope: &str| {
                        let st = s.state(&state(slope, false));
                        assert!(
                            s.level()
                                .set_state(pos, st, crate::glue::server::update_all())
                        );
                    };
                    let click = |s: &mut TestServer, pos: [i32; 3], item: &str| {
                        let at = [
                            pos[0] as f64 + 0.5,
                            pos[1] as f64 + 1.0,
                            pos[2] as f64 + 0.5,
                        ];
                        use_belt_with(
                            &mut s.level(),
                            pos,
                            1,
                            crate::platform::Hand::Main,
                            Some(item),
                            (Dir::Up, at),
                        )
                        .is_some()
                    };
                    let saved = |s: &mut TestServer, pos| saved_casing(&s.level(), pos).unwrap();
                    let cased = |s: &mut TestServer, pos| {
                        let st = s.blocks[&pos];
                        is_cased(&s.level(), st)
                    };

                    // Every slope takes every casing, under its own name.
                    let slopes = ["horizontal", "upward", "downward", "vertical", "sideways"];
                    for (i, slope) in slopes.iter().enumerate() {
                        for (j, (item, name)) in [
                            ("create:andesite_casing", "andesite"),
                            ("create:brass_casing", "brass"),
                            (STEEL, STEEL),
                            (BRONZE, BRONZE),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            let pos = [i as i32 * 2, 64, j as i32 * 2];
                            place(&mut s, pos, slope);
                            assert!(click(&mut s, pos, item), "{slope} {item}");
                            assert!(cased(&mut s, pos), "{slope} {item}");
                            assert_eq!(saved(&mut s, pos), name, "{slope} {item}");
                            assert_eq!(s.blocks[&pos], s.state(&state(slope, true)));
                        }
                    }
                    assert!(s.break_effects.is_empty(), "nothing came off yet");
                    assert!(s.carried(1).is_empty() && s.dropped.is_empty());

                    // A change shows the old casing's particles once; the same casing again none.
                    let pos = [20, 64, 0];
                    place(&mut s, pos, "horizontal");
                    let steel = s.state(STEEL);
                    let bronze = s.state(BRONZE);
                    let brass = s.state("create:brass_casing");
                    assert!(click(&mut s, pos, STEEL));
                    assert!(click(&mut s, pos, STEEL));
                    assert!(s.break_effects.is_empty());
                    assert!(click(&mut s, pos, BRONZE));
                    assert_eq!(s.break_effects, [(pos, steel)]);
                    assert!(click(&mut s, pos, "create:brass_casing"));
                    assert_eq!(s.break_effects, [(pos, steel), (pos, bronze)]);
                    assert_eq!(saved(&mut s, pos), "brass");
                    assert!(click(&mut s, pos, STEEL));
                    assert_eq!(s.break_effects[2..], [(pos, brass)]);

                    // `Covered` is its own: changing the casing neither sets nor clears it.
                    let covered = crate::platform::Tag::Byte(1);
                    merge(&mut s, pos, super::super::BELT_COVERED, covered.clone());
                    let materials = super::super::casing::usable();
                    let bronze_casing = belt::casing_for_item(BRONZE, &materials);
                    set_casing(&mut s.level(), pos, bronze_casing);
                    let data = s.entity_data[&pos].clone();
                    assert_eq!(data.get(&super::super::BELT_COVERED.into()), Some(&covered));

                    // A reload keeps the name, which reads back as the same casing.
                    let reloaded = [22, 64, 0];
                    let st = s.state(&state("horizontal", true));
                    assert!(
                        s.level()
                            .set_state(reloaded, st, crate::glue::server::update_all())
                    );
                    for (k, v) in data.iter() {
                        merge(&mut s, reloaded, &k.to_string_lossy(), v.clone());
                    }
                    assert_eq!(saved(&mut s, reloaded), BRONZE);
                    let known = super::super::casing::saved_on_server(BRONZE);
                    assert_eq!(known, super::super::casing::saved_on_client(BRONZE));
                    let belt::SavedCasing::Known(m) = known else {
                        panic!("{known:?}")
                    };
                    let seg = segment_at(&s.level(), reloaded).unwrap();
                    let d = belt::casing_draw(&seg, &m, true);
                    assert_eq!(d.sprite, Some("alloyed:block/bronze_belt_casing"));
                    assert_eq!(
                        d.cover,
                        Some("alloyed:block/belt_cover/bronze_belt_cover_x")
                    );

                    // The wrench takes each casing off with its particles, and gives nothing back.
                    let before = s.break_effects.len();
                    for (pos, block) in [([20, 64, 0], bronze), ([0, 64, 4], steel)] {
                        lone_belt(pos);
                        let p = crate::glue::player_of(&s, 1).unwrap();
                        assert!(wrench_belt(&mut s.level(), pos, p, Dir::North));
                        assert!(!cased(&mut s, pos));
                        assert_eq!(saved(&mut s, pos), "");
                        assert_eq!(s.break_effects.last(), Some(&(pos, block)));
                    }
                    assert_eq!(s.break_effects.len(), before + 2);
                    assert!(s.carried(1).is_empty() && s.dropped.is_empty());

                    // A casing whose block and item aren't here cases nothing.
                    let pos = [24, 64, 0];
                    place(&mut s, pos, "horizontal");
                    assert!(!click(&mut s, pos, "gone:casing"));
                    assert!(!cased(&mut s, pos));
                });
            },
        );
    }

    /// A belt saved with a casing no registration names (its mod is gone) keeps the id: it is
    /// read as no other casing, a client draws Create's brass casing model for it without a
    /// cover (as for a cased belt with no casing name), a block above leaves it, and the wrench
    /// or another casing replace it, without particles of a block the game hasn't.
    #[test]
    fn an_unknown_saved_casing_is_kept_and_drawn_as_brass_without_a_cover() {
        isolated_assembly(
            "glue::logistics::belt::tests::an_unknown_saved_casing_is_kept_and_drawn_as_brass_without_a_cover",
            || {
                fn register(r: &mut dyn crate::platform::Registrar) {
                    r.block_key(STEEL);
                    crate::api::blocks::register_belt_casing(r, STEEL, alloyed_casing("steel"))
                        .unwrap();
                }
                let props: crate::glue::states::tests::Props = &[
                    ("casing", &["false", "true"]),
                    ("facing", &["east", "south"]),
                    ("part", &["start", "middle", "end"]),
                    ("slope", &["horizontal"]),
                ];
                let mut extra = crate::glue::states::tests::every_state("create:belt", props, &[]);
                extra.extend([(STEEL, 0), ("minecraft:stone", 0)]);
                let (mut s, world) =
                    TestServer::with_extra_states_and_items(&extra, &[STEEL], register);
                with_test_world(world, || {
                    s.keep_entities_of_same_block = true;
                    s.join(1);
                    super::super::casing::world_opened(&s);
                    let cased = "create:belt[casing=true,facing=east,part=middle,slope=horizontal]";
                    // As a save with an addon's casing loads where the addon is gone.
                    let gone = |at: [i32; 3], s: &mut TestServer| {
                        let st = s.state(cased);
                        assert!(
                            s.level()
                                .set_state(at, st, crate::glue::server::update_all())
                        );
                        merge(
                            s,
                            at,
                            super::super::BELT_CASING,
                            crate::platform::Tag::String("gone:casing".into()),
                        );
                    };
                    let [a, b] = [[0, 64, 0], [2, 64, 0]];
                    gone(a, &mut s);
                    gone(b, &mut s);
                    let saved = |s: &mut TestServer, pos| saved_casing(&s.level(), pos).unwrap();
                    for read in [
                        super::super::casing::saved_on_server("gone:casing"),
                        super::super::casing::saved_on_client("gone:casing"),
                    ] {
                        assert_eq!(read, belt::SavedCasing::Unknown("gone:casing"));
                    }
                    // Drawn as `BeltModel` draws an unknown or missing casing: the brass model
                    // as it is, no sprite swapped and no cover even where a block stands on it.
                    let seg = belt::Segment {
                        facing: Dir::East,
                        slope: belt::Slope::Horizontal,
                        part: belt::Part::Middle,
                    };
                    let brass = belt::casing_draw(&seg, &belt::BRASS_CASING, false);
                    for name in ["gone:casing", ""] {
                        let read = super::super::casing::saved_on_client(name);
                        let d = belt::casing_draw_saved(&seg, &read, true);
                        assert_eq!(d, brass, "{name:?}");
                        assert_eq!((d.sprite, d.cover), (None, None), "{name:?}");
                    }
                    // A registered casing is still drawn in its own sprite and cover.
                    let steel = super::super::casing::saved_on_client(STEEL);
                    let d = belt::casing_draw_saved(&seg, &steel, true);
                    assert_eq!(d.sprite, Some("alloyed:block/steel_belt_casing"));
                    assert_eq!(d.cover, Some("alloyed:block/belt_cover/steel_belt_cover_x"));
                    update_cover(&mut s.level(), a);
                    assert_eq!(saved(&mut s, a), "gone:casing");

                    lone_belt(a);
                    let p = crate::glue::player_of(&s, 1).unwrap();
                    assert!(wrench_belt(&mut s.level(), a, p, Dir::North));
                    assert_eq!(saved(&mut s, a), "");
                    let at = [2.5, 65.0, 0.5];
                    let hit = (Dir::Up, at);
                    let hand = crate::platform::Hand::Main;
                    assert!(use_belt_with(&mut s.level(), b, 1, hand, Some(STEEL), hit).is_some());
                    assert_eq!(saved(&mut s, b), STEEL);
                    assert!(
                        s.break_effects.is_empty(),
                        "the game has no `gone:casing` block"
                    );
                    assert!(s.carried(1).is_empty() && s.dropped.is_empty());
                });
            },
        );
    }

    #[test]
    fn a_player_standing_still_on_a_belt_has_no_direction_to_look_along() {
        assert_eq!(half_block_ahead([0.0; 3]), None);
        assert_eq!(half_block_ahead([2.0, 0.0, 0.0]), Some([0.5, 0.0, 0.0]));
        assert_eq!(half_block_ahead([0.0, -4.0, 0.0]), Some([0.0, -0.5, 0.0]));
    }
}
