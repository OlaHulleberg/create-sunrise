//! Brackets on shafts, cogs and pipes (`BracketBlockItem`, `BracketedBlockEntityBehaviour`,
//! `IWrenchableWithBracket`): put on with a bracket item, taken off with the wrench, dropped when
//! the block changes; drawn by the block's kinetic block entity as the bracket block's model.
//!
//! Besides Create's metal and wooden brackets, other mods' bracket blocks registered with
//! `create::api::blocks::register_bracket` (a `BracketBlock` subclass with its `BracketBlockItem`)
//! go on the same blocks. Each keeps its own block id wherever it goes: saved, carried, shown to
//! clients and given back or dropped as its own item. A bracket read from a save whose block no
//! registration names keeps its id too, drawn as nothing, until its mod is back.

use super::super::kinetics;
use super::super::persist;
use super::super::server::ServerLevel;
use super::super::states;
use super::{BRACKET, block_of, bracketed, creative, girders, give, prop, sneaking, use_one, with};
use crate::glue::names::Named as _;
use crate::platform::{
    BlockEntityPart, BlockPart, ClientHost, HostBlockStates as _, HostSide, InteractionResult,
    ItemPart, PlayerRef, Registrar, Tag, UseItemOnEvent, UseOnEvent,
};
use create_engine::Block;
use create_engine::decor::{self, BracketBlock, BracketKind};
use create_engine::kinetics::{Axis, Dir};
use std::sync::RwLock;

/// Another mod's bracket block id, and whether a registration names it (else it was read from a
/// save): its place is its number in `BracketBlock::Other`.
static OTHERS: RwLock<Vec<(String, bool)>> = RwLock::new(Vec::new());

/// Why another mod's bracket can't be registered: it is registered already.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct BracketTaken;

/// Makes another mod's bracket block `id` (its item has the same id) a bracket as Create's are:
/// its item puts it on shafts, cogs and pipes. Registration only, on both sides.
pub(crate) fn add_bracket(r: &mut dyn Registrar, id: &str) -> Result<(), BracketTaken> {
    {
        let mut others = OTHERS.write().unwrap_or_else(|e| e.into_inner());
        match others.iter_mut().find(|(o, _)| o == id) {
            Some((_, true)) => return Err(BracketTaken),
            Some((_, named)) => *named = true,
            None => others.push((id.to_owned(), true)),
        }
    }
    let item = r.item_key(id);
    r.item_part(item, BracketItem);
    Ok(())
}

/// The index of another mod's bracket id `id` in `others`, adding it unnamed when absent; None
/// once all `u16` bracket indices are taken (an unknown id never grows the list past them).
fn other_index(others: &mut Vec<(String, bool)>, id: &str) -> Option<u16> {
    let i = match others.iter().position(|(o, _)| o == id) {
        Some(i) => i,
        None if others.len() > usize::from(u16::MAX) => return None,
        None => {
            others.push((id.to_owned(), false));
            others.len() - 1
        }
    };
    u16::try_from(i).ok()
}

/// The bracket block `id` is, Create's or another mod's; an id no registration names is kept as
/// another mod's all the same (a save of a mod that is gone). None for an id past `u16`'s count.
pub(super) fn bracket_block(id: &str) -> Option<BracketBlock> {
    match id {
        "create:metal_bracket" => return Some(BracketBlock::Metal),
        "create:wooden_bracket" => return Some(BracketBlock::Wooden),
        _ => {}
    }
    let mut others = OTHERS.write().unwrap_or_else(|e| e.into_inner());
    other_index(&mut others, id).map(BracketBlock::Other)
}

/// The bracket block of a bracket item `id`: Create's, or a registered one's.
fn item_bracket(id: &str) -> Option<BracketBlock> {
    match id {
        "create:metal_bracket" => Some(BracketBlock::Metal),
        "create:wooden_bracket" => Some(BracketBlock::Wooden),
        _ => {
            let others = OTHERS.read().unwrap_or_else(|e| e.into_inner());
            let i = others.iter().position(|(o, named)| *named && o == id)?;
            u16::try_from(i).ok().map(BracketBlock::Other)
        }
    }
}

/// Whether a registration names bracket block `id` (Create's or another mod's).
pub(crate) fn is_registered_bracket(id: &str) -> bool {
    item_bracket(id).is_some()
}

/// Whether bracket block `id` has a number in `BracketBlock::Other`.
#[cfg(test)]
pub(super) fn is_remembered(id: &str) -> bool {
    let others = OTHERS.read().unwrap_or_else(|e| e.into_inner());
    others.iter().any(|(o, _)| o == id)
}

/// Whether item `id` is a bracket's (`AllItemTags.INVALID_FOR_TRACK_PAVING`, which Create's
/// brackets and other mods' bracket items carry).
pub(crate) fn is_bracket_item(id: &str) -> bool {
    item_bracket(id).is_some()
}

/// The block id of `b`.
pub(super) fn bracket_id(b: BracketBlock) -> Option<String> {
    match b.stock_id() {
        Some(id) => Some(id.to_owned()),
        None => {
            let BracketBlock::Other(i) = b else {
                return None;
            };
            let others = OTHERS.read().unwrap_or_else(|e| e.into_inner());
            others.get(usize::from(i)).map(|(id, _)| id.clone())
        }
    }
}

/// Checks each registered bracket of another mod when a world opens: its block must take every
/// state of Create's brackets (`facing`, `axis_along_first`, `type`) and its item must be in the
/// game. One that fails is no bracket in this world (it is kept, as a save's of a mod that is
/// gone), and the game's log says why.
pub(super) fn check(host: &dyn crate::platform::Host) {
    let mut others = OTHERS.write().unwrap_or_else(|e| e.into_inner());
    for (id, named) in others.iter_mut().filter(|(_, named)| *named) {
        let item = crate::platform::Identifier::parse(id)
            .ok()
            .and_then(|i| host.item_key(&i));
        let missing = Dir::ALL.into_iter().find_map(|facing| {
            [BracketKind::Pipe, BracketKind::Cog, BracketKind::Shaft]
                .into_iter()
                .flat_map(|kind| [true, false].map(|along| (kind, along)))
                .find_map(|(kind, along_first)| {
                    let text = shown_text(Some(decor::Bracket {
                        block: BracketBlock::Metal,
                        facing,
                        along_first,
                        kind,
                    }));
                    let text = text.replacen("create:metal_bracket", id, 1);
                    host.block_state_id(&text).is_none().then_some(text)
                })
        });
        let why = match (item, missing) {
            (None, _) => format!("it has no item `{id}`"),
            (_, Some(text)) => format!("the game has no state {text}"),
            _ => continue,
        };
        log::warn!("create: {id} can't be a bracket: {why}");
        *named = false;
    }
}

/// Whether a registration names bracket block `id` (Create's or another mod's): one drawn.
fn drawn(id: &str) -> bool {
    is_registered_bracket(id)
}

pub(super) fn register(r: &mut dyn Registrar) {
    // A second registration (a second game in the process) names its brackets anew.
    OTHERS.write().unwrap_or_else(|e| e.into_inner()).clear();
    for name in ["create:metal_bracket", "create:wooden_bracket"] {
        let item = r.item_key(name);
        r.item_part(item, BracketItem);
    }
    for block in [
        Block::Shaft,
        Block::Cogwheel,
        Block::LargeCogwheel,
        Block::FluidPipe,
        Block::GlassFluidPipe,
    ] {
        states::block_part(r, block, Bracketed);
    }
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, BracketEntity) {
            crate::create_log!("[create] the bracket drawing part was refused: {e:?}");
        }
    });
}

/// `FluidPropagator.getStraightPipeAxis` of a fluid pipe's state: the axis of its only two open
/// sides when they face each other.
fn straight_pipe_axis(open: impl Fn(Dir) -> bool) -> Option<Axis> {
    let mut found = None;
    let mut connections = 0;
    for axis in [Axis::X, Axis::Y, Axis::Z] {
        let (a, b) = (
            open(Dir::from_axis(axis, false)),
            open(Dir::from_axis(axis, true)),
        );
        connections += usize::from(a) + usize::from(b);
        if a && b {
            if found.is_some() {
                return None;
            }
            found = Some(axis);
        }
    }
    (connections == 2).then_some(found).flatten()
}

/// The bracket items.
struct BracketItem;

#[crate::platform::sunrise_part]
impl ItemPart for BracketItem {
    /// `BracketBlockItem.useOn`: on a shaft, cog or pipe, the bracket for the clicked face (else
    /// the face toward the player) replaces any it had, which goes back to the player; the
    /// bracket's block is never placed, even for a bracket that is off in this world.
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        let HostSide::Server(host) = host else {
            return Some(InteractionResult::Success);
        };
        let Some(block) = item_bracket(&event.stack.item().name(&*host)) else {
            // A disabled bracket item is still a bracket item, never a plain block item.
            return Some(InteractionResult::Success);
        };
        use_bracket(
            host,
            (event.player, event.hand),
            (event.pos, event.face),
            block,
        );
        Some(InteractionResult::Success)
    }
}

/// `BracketBlockItem.useOn` on the server.
pub(super) fn use_bracket(
    host: &mut dyn crate::platform::ServerHost,
    (player, hand): (u128, crate::platform::Hand),
    (pos, face): ([i32; 3], [i32; 3]),
    bracket: BracketBlock,
) {
    let Some(player) = crate::glue::player_of(&*host, player) else {
        return;
    };
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(mut lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let lv = &mut lv;
    let Some((block, info)) = block_of(lv.block(pos)).filter(|(b, _)| bracketed(*b)) else {
        // `behaviour == null`: FAIL, nothing is placed.
        return;
    };
    let (kind, target) = match block {
        Block::Shaft => (BracketKind::Shaft, info.axis),
        Block::GlassFluidPipe => (BracketKind::Pipe, info.axis),
        Block::FluidPipe => {
            let state = lv.block_state(pos);
            let host = &*lv.host;
            let open = |d: Dir| {
                state
                    .and_then(|s| prop(host, s, kinetics::dir_name(d)))
                    .as_deref()
                    == Some("true")
            };
            (BracketKind::Pipe, straight_pipe_axis(open))
        }
        _ => (BracketKind::Cog, info.axis),
    };
    let Some(clicked) = Dir::from_offset(face) else {
        return;
    };
    // `Direction.orderedByNearest(player)[0].getOpposite()`: the face toward the player.
    let [yaw, pitch] = player.entity().rotation(&*lv.host).unwrap_or([0.0; 2]);
    let toward = create_engine::place::ordered_by_nearest(yaw, pitch)[0].opposite();
    let Some(new) = decor::bracket_for_click(bracket, target, kind, clicked, toward) else {
        return;
    };
    let dim = lv.dim;
    let old = with(dim, |d| d.brackets.get(&pos).copied());
    if old == Some(new) {
        return;
    }
    let survival = !creative(&*lv.host, player);
    if survival && !use_one(&mut *lv.host, player, hand) {
        return;
    }
    // `newBracket.getSoundType().getPlaceSound()`.
    let sound = match bracket {
        BracketBlock::Wooden => Some("minecraft:block.scaffolding.place".to_owned()),
        BracketBlock::Metal => Some("minecraft:block.netherite_block.place".to_owned()),
        BracketBlock::Other(_) => lv
            .host
            .block_state_id(&shown_text(Some(new)))
            .and_then(|state| lv.host.block_states().sound(state))
            .map(|sound| sound.place.as_str().to_owned()),
    };
    if let Some(sound) = sound {
        lv.block_sound(&sound, pos, 0.75, 1.0);
    }
    with(dim, |d| {
        d.brackets.insert(pos, new);
        d.shown.push(pos);
    });
    girders::around(dim, pos);
    persist::mark_pos_unsaved(dim, pos);
    if survival && let Some(id) = old.and_then(|b| bracket_id(b.block)) {
        give(&mut *lv.host, player, &id);
    }
}

/// `IWrenchableWithBracket.onWrenched`: a wrench takes the bracket off first, back to `player`
/// (not in creative). True when there was one.
fn wrench(lv: &mut ServerLevel<'_>, pos: [i32; 3], player: PlayerRef) -> bool {
    let dim = lv.dim;
    let Some(b) = with(dim, |d| d.brackets.remove(&pos)) else {
        return false;
    };
    removed_effect(lv, pos, b);
    // `updateNeighbourShapes`: the pipes beside it may join it again.
    crate::glue::fluids::look_around(dim, pos);
    with(dim, |d| d.shown.push(pos));
    girders::around(dim, pos);
    persist::mark_pos_unsaved(dim, pos);
    if !creative(&*lv.host, player)
        && let Some(id) = bracket_id(b.block)
    {
        give(&mut *lv.host, player, &id);
    }
    true
}

/// `BracketedBlockEntityBehaviour.removeBracket`: the bracket's break particles and sound
/// (`levelEvent(PARTICLES_DESTROY_BLOCK, pos, Block.getId(bracket))`).
pub(super) fn removed_effect(lv: &mut ServerLevel<'_>, pos: [i32; 3], b: decor::Bracket) {
    if let Some(state) = lv.host.block_state_id(&shown_text(Some(b))) {
        lv.destroy_effect(pos, state);
    }
}

/// Shafts, cogs and pipes: the wrench's `onWrenched` reaches their bracket first.
struct Bracketed;

#[crate::platform::sunrise_part]
impl BlockPart for Bracketed {
    /// `WrenchItem.useOn` → `IWrenchableWithBracket.onWrenched`, not sneaking (a sneaking wrench
    /// picks the block up, its bracket dropping as it goes): the bracket comes off and the block
    /// stays as it is. Without a bracket the wrench does what it does to the block.
    fn use_item_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        let crate::platform::HostSide::Server(host) = host else {
            return None;
        };
        unbracket(host, event.click)
    }
}

/// `IWrenchableWithBracket.onWrenched` on the server.
pub(super) fn unbracket(
    host: &mut dyn crate::platform::ServerHost,
    click: &crate::platform::BlockClick<'_>,
) -> Option<InteractionResult> {
    let stack = click.stack?;
    if !crate::glue::items::is_wrench_stack(&*host, Some(stack)) {
        return None;
    }
    let player = crate::glue::clicker(&*host, click)?;
    if sneaking(&*host, player) {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    wrench(&mut lv, click.pos, player).then_some(InteractionResult::Success)
}

/// The bracket a shaft's, cog's or pipe's block entity draws.
struct BracketEntity;

#[crate::platform::sunrise_part]
impl BlockPart for BracketEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for BracketEntity {
    /// `BracketedKineticBlockEntityRenderer`: the bracket block's model, still.
    fn block_entity_submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }

    fn block_entity_data_received(
        &self,
        event: &mut crate::platform::BlockEntityDataReceivedEvent<'_>,
    ) {
        if event.tag.contains_key(&BRACKET.into())
            && let Some(pos) = event.subject.with_view(|v| v.position())
        {
            super::girder_brackets::bracket_told(pos);
        }
    }
}

impl BracketEntity {
    fn submit(&self, host: &dyn crate::platform::ClientHost, event: &mut crate::glue::Submit<'_>) {
        let Some(Tag::String(text)) = event.entity.nbt().get(&BRACKET.into()) else {
            return;
        };
        let text = text.to_string_lossy();
        let (name, props) = states::split(&text);
        match name {
            "create:metal_bracket" => {
                states::draw_block(&mut *event.draw, states::key(Block::MetalBracket), &props);
            }
            "create:wooden_bracket" => {
                states::draw_block(&mut *event.draw, states::key(Block::WoodenBracket), &props);
            }
            // Another mod's bracket: its own block's model, with the same properties.
            _ if drawn(name) => {
                let Some(state) = host.block_state_id(&text) else {
                    return;
                };
                event.draw.block(state);
            }
            _ => return,
        }
        event.draw.keep();
    }
}

/// The text a bracket is shown as (`create:metal_bracket[axis_along_first=..,facing=..,type=..]`),
/// empty for none.
pub(super) fn shown_text(b: Option<decor::Bracket>) -> String {
    b.and_then(|b| {
        let id = bracket_id(b.block)?;
        Some(format!(
            "{id}[axis_along_first={},facing={},type={}]",
            b.along_first,
            kinetics::dir_name(b.facing),
            b.kind.name()
        ))
    })
    .unwrap_or_default()
}

/// A shaft, cog or pipe riding a moving structure: its bracket as it was taken.
pub(super) fn draw_carried(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    BracketEntity.submit(host, event);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{SHAFT_X, TestServer, isolated_assembly};
    use crate::platform::{Compound, Hand};

    const BRACKET_STATE: &str = "addon:bracket[axis_along_first=true,facing=north,type=shaft]";
    const PLAYER: u128 = 0x51;
    const POS: [i32; 3] = [0, 64, 0];

    fn bracket_at(pos: [i32; 3]) -> Option<decor::Bracket> {
        with(0, |d| d.brackets.get(&pos).copied())
    }

    /// `BracketBlockItem.useOn` with another mod's bracket, then everything that keeps it: a
    /// save, a ride on a moving structure, the wrench, and its shaft going.
    #[test]
    fn another_mods_bracket_stays_itself() {
        isolated_assembly(
            "glue::decor::brackets::tests::another_mods_bracket_stays_itself",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(BRACKET_STATE, 0)],
                    &["addon:bracket", "create:metal_bracket"],
                    |r| {
                        use crate::api::blocks::{FamilyError, register_bracket};
                        crate::glue::kinetics::register_kinetics(r);
                        // The addon declares its bracket block.
                        let _ = r.block_key("addon:bracket");
                        register_bracket(r, "addon:bracket").unwrap();
                        assert_eq!(
                            register_bracket(r, "addon:bracket"),
                            Err(FamilyError::Duplicate {
                                id: "addon:bracket".into()
                            })
                        );
                        assert_eq!(
                            register_bracket(r, "minecraft:bracket"),
                            Err(FamilyError::ReservedNamespace {
                                id: "minecraft:bracket".into()
                            })
                        );
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    s.place(POS, SHAFT_X);
                    let addon = item_bracket("addon:bracket").unwrap();
                    assert!(is_bracket_item("addon:bracket"));
                    let held = s.stack("addon:bracket", 2);
                    s.act(PLAYER, Some(&held));
                    let click = (POS, Dir::North.offset());
                    use_bracket(&mut s, (PLAYER, Hand::Main), click, addon);
                    let b = bracket_at(POS).unwrap();
                    assert_eq!(b.block, addon);
                    assert_eq!(shown_text(Some(b)), BRACKET_STATE);
                    assert_eq!(s.carried(PLAYER), [("addon:bracket".to_owned(), 1)]);

                    // Saved and read back.
                    let mut out = crate::glue::entity_data::Entities::new();
                    super::super::saved::save(&s.level(), [0, 0], &mut out);
                    with(0, |d| d.brackets.clear());
                    super::super::saved::load_entity(&mut s.level(), POS, Block::Shaft, &out[&POS]);
                    assert_eq!(bracket_at(POS), Some(b));

                    // Carried and landed.
                    let mut carried = Compound::default();
                    super::super::carried::carry_out(&s.level(), POS, Block::Shaft, &mut carried);
                    assert_eq!(bracket_at(POS), None);
                    let none = create_engine::contraption::Transform::NONE;
                    super::super::carried::carry_in(&s.level(), POS, Block::Shaft, &carried, none);
                    assert_eq!(bracket_at(POS), Some(b));

                    // The wrench gives it back as itself.
                    assert!(wrench(&mut s.level(), POS, player));
                    assert_eq!(s.carried(PLAYER), [("addon:bracket".to_owned(), 2)]);

                    // Create's metal bracket put in its place gives it back as itself.
                    use_bracket(&mut s, (PLAYER, Hand::Main), click, addon);
                    let metal = s.stack("create:metal_bracket", 1);
                    s.act(PLAYER, Some(&metal));
                    use_bracket(&mut s, (PLAYER, Hand::Main), click, BracketBlock::Metal);
                    assert_eq!(bracket_at(POS).map(|b| b.block), Some(BracketBlock::Metal));
                    assert_eq!(s.carried(PLAYER), [("addon:bracket".to_owned(), 1)]);

                    // Its shaft going drops it as itself.
                    with(0, |d| d.brackets.insert(POS, b));
                    let old = s.level().block(POS);
                    let held = super::super::tick::take(0, POS, Block::Shaft);
                    super::super::tick::changed(&mut s.level(), POS, old, 0, held);
                    assert_eq!(bracket_at(POS), None);
                    let dropped: Vec<_> =
                        s.dropped_items.iter().map(|(_, id)| id.as_str()).collect();
                    assert_eq!(dropped, ["addon:bracket"]);
                });
            },
        );
    }

    /// A registered bracket whose block lacks one of Create's bracket states is no bracket once
    /// the world opens.
    #[test]
    fn a_bracket_without_creates_states_is_none() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_bracket_without_creates_states_is_none",
            || {
                let (s, world) = TestServer::with_extra_states_and_items(
                    &[(BRACKET_STATE, 0)],
                    &["addon:bracket"],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        let _ = r.block_key("addon:bracket");
                        crate::api::blocks::register_bracket(r, "addon:bracket").unwrap();
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    assert!(is_bracket_item("addon:bracket"));
                    check(&s);
                    assert!(!is_bracket_item("addon:bracket"));
                });
            },
        );
    }

    /// A disabled addon bracket item is still a bracket item: using it places no block, as
    /// Create's `BracketBlockItem.useOn` never places its block.
    #[test]
    fn a_disabled_bracket_item_places_no_block() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_disabled_bracket_item_places_no_block",
            || {
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(BRACKET_STATE, 0)],
                    &["addon:bracket"],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        let _ = r.block_key("addon:bracket");
                        crate::api::blocks::register_bracket(r, "addon:bracket").unwrap();
                    },
                );
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    s.place(POS, "minecraft:stone");
                    check(&s);
                    assert!(!is_bracket_item("addon:bracket"));
                    let stack = s.stack("addon:bracket", 1);
                    s.act(PLAYER, Some(&stack));
                    let face = [0, 1, 0];
                    let mut result = None;
                    crate::platform::dispatch_use_on(
                        HostSide::Server(&mut s),
                        crate::platform::__private::UseOnCall {
                            stack: &stack,
                            pos: POS,
                            face,
                            hand: Hand::Main,
                            hit: crate::platform::BlockHit::new([0.5, 65.0, 0.5], face, false),
                            player: PLAYER,
                            player_entity_id: 0,
                            result: &mut result,
                        },
                    );
                    assert_eq!(result, Some(InteractionResult::Success));
                    assert_eq!(s.level().block_state(POS), Some(s.state("minecraft:stone")));
                    assert_eq!(s.carried(PLAYER), [("addon:bracket".to_owned(), 1)]);
                });
            },
        );
    }

    #[test]
    fn other_bracket_indices_stop_at_u16() {
        let mut others = Vec::new();
        assert_eq!(other_index(&mut others, "gone:first"), Some(0));
        assert_eq!(other_index(&mut others, "gone:first"), Some(0));
        assert_eq!(others.len(), 1);
        others.extend((1..=usize::from(u16::MAX)).map(|i| (format!("gone:bracket_{i}"), false)));
        assert_eq!(others.len(), usize::from(u16::MAX) + 1);
        assert_eq!(other_index(&mut others, "gone:overflow"), None);
        assert_eq!(others.len(), usize::from(u16::MAX) + 1);
        assert_eq!(other_index(&mut others, "gone:first"), Some(0));
    }

    /// A registered bracket whose item the game doesn't have is no bracket once the world opens.
    #[test]
    fn a_bracket_without_its_item_is_none() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_bracket_without_its_item_is_none",
            || {
                let (s, world) = TestServer::with_extra_states(&[], &[(BRACKET_STATE, 0)], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    let _ = r.block_key("addon:bracket");
                    crate::api::blocks::register_bracket(r, "addon:bracket").unwrap();
                });
                crate::glue::world::with_test_world(world, || {
                    assert!(is_bracket_item("addon:bracket"));
                    check(&s);
                    assert!(!is_bracket_item("addon:bracket"));
                });
            },
        );
    }

    /// A bracket saved by a mod that is gone keeps its id through a load and a save, and is no
    /// bracket item's nor drawn.
    #[test]
    fn a_missing_mods_bracket_keeps_its_id() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_missing_mods_bracket_keeps_its_id",
            || {
                let (mut s, world) = TestServer::with_extra_states(&[], &[], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                });
                crate::glue::world::with_test_world(world, || {
                    s.place(POS, SHAFT_X);
                    let saved = Compound::from([(
                        "BracketState".into(),
                        Tag::Compound(Compound::from([
                            ("Wooden".into(), Tag::Byte(0)),
                            ("Facing".into(), Tag::Int(Dir::Up.index())),
                            ("AlongFirst".into(), Tag::Byte(1)),
                            ("Kind".into(), Tag::Int(2)),
                            ("Block".into(), Tag::String("gone:bracket".into())),
                        ])),
                    )]);
                    super::super::saved::load_entity(&mut s.level(), POS, Block::Shaft, &saved);
                    let b = bracket_at(POS).unwrap();
                    assert_eq!(bracket_id(b.block).as_deref(), Some("gone:bracket"));
                    assert!(!is_bracket_item("gone:bracket") && !drawn("gone:bracket"));
                    let mut out = crate::glue::entity_data::Entities::new();
                    super::super::saved::save(&s.level(), [0, 0], &mut out);
                    assert_eq!(out.get(&POS), Some(&saved));
                    // A stock one saved before this keeps reading as Create's.
                    let mut old = saved.clone();
                    if let Some(Tag::Compound(c)) = old.get_mut(&"BracketState".into()) {
                        c.remove(&"Block".into());
                        c.insert("Wooden".into(), Tag::Byte(1));
                    }
                    super::super::saved::load_entity(&mut s.level(), POS, Block::Shaft, &old);
                    assert_eq!(bracket_at(POS).map(|b| b.block), Some(BracketBlock::Wooden));
                });
            },
        );
    }

    /// `StraightPipeBlockEntity` has a bracket as a plain pipe's does, and
    /// `EncasedPipeBlock` none.
    #[test]
    fn a_glass_pipe_takes_a_bracket_and_an_encased_one_none() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_glass_pipe_takes_a_bracket_and_an_encased_one_none",
            || {
                const GLASS: &str = "create:glass_fluid_pipe[axis=x,waterlogged=false]";
                const ENCASED: &str = "create:encased_fluid_pipe[down=false,east=true,north=false,south=false,up=false,west=true]";
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &[(GLASS, 0), (ENCASED, 0)],
                    &["create:metal_bracket"],
                    |r| crate::glue::kinetics::register_kinetics(r),
                );
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let held = s.stack("create:metal_bracket", 2);
                    s.act(PLAYER, Some(&held));
                    let side = (POS, Dir::North.offset());
                    s.place(POS, ENCASED);
                    use_bracket(&mut s, (PLAYER, Hand::Main), side, BracketBlock::Metal);
                    assert_eq!(bracket_at(POS), None);
                    s.place(POS, GLASS);
                    use_bracket(&mut s, (PLAYER, Hand::Main), side, BracketBlock::Metal);
                    assert_eq!(bracket_at(POS).map(|b| b.kind), Some(BracketKind::Pipe));
                    assert_eq!(s.carried(PLAYER), [("create:metal_bracket".to_owned(), 1)]);
                    assert!(wrench(&mut s.level(), POS, player));
                    assert_eq!(s.carried(PLAYER), [("create:metal_bracket".to_owned(), 2)]);
                    assert_eq!(s.level().block_state(POS), Some(s.state(GLASS)));
                });
            },
        );
    }

    /// `FluidPipeBlock.updateBlockState` and `canConnectTo`: a pipe with a bracket stays as it
    /// is, and is joined only along its axis, until the bracket is off.
    #[test]
    fn a_bracket_keeps_a_pipe_straight() {
        isolated_assembly(
            "glue::decor::brackets::tests::a_bracket_keeps_a_pipe_straight",
            || {
                const X: &str = "create:fluid_pipe[down=false,east=true,north=false,south=false,up=false,waterlogged=false,west=true]";
                let states =
                    states::tests::every_state("create:fluid_pipe", states::tests::PIPE, &[]);
                let (mut s, world) = TestServer::with_extra_states_and_items(
                    &states,
                    &["create:metal_bracket"],
                    |r| crate::glue::kinetics::register_kinetics(r),
                );
                crate::glue::world::with_test_world(world, || {
                    s.join(PLAYER);
                    let player = crate::glue::player_of(&s, PLAYER).unwrap();
                    let beside = [0, 64, 1];
                    let ends = [[-1, 64, 0], [1, 64, 0]];
                    for pos in ends.into_iter().chain([POS]) {
                        s.place(pos, X);
                    }
                    s.place(beside, X);
                    let held = s.stack("create:metal_bracket", 1);
                    s.act(PLAYER, Some(&held));
                    let up = (POS, Dir::Up.offset());
                    use_bracket(&mut s, (PLAYER, Hand::Main), up, BracketBlock::Metal);
                    let look = |s: &mut TestServer| {
                        crate::glue::fluids::look_around(0, POS);
                        crate::glue::fluids::look_around(0, beside);
                        crate::glue::fluids::tick_pipe_shapes(&mut s.level());
                    };
                    look(&mut s);
                    assert_eq!(s.blocks[&POS], s.state(X));
                    assert_eq!(s.blocks[&beside], s.state(X), "joined along its axis only");
                    assert!(ends.iter().all(|p| s.blocks[p] == s.state(X)));
                    assert!(wrench(&mut s.level(), POS, player));
                    crate::glue::fluids::look_around(0, beside);
                    crate::glue::fluids::tick_pipe_shapes(&mut s.level());
                    assert_ne!(s.blocks[&POS], s.state(X));
                    assert_ne!(s.blocks[&beside], s.state(X));
                });
            },
        );
    }
}
