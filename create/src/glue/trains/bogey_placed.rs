//! What a player does to a placed bogey, Create's or another mod's: a wrench gives it the next
//! style of its cycle group (`AbstractBogeyBlock.useItemOn`), a click by a station's assembly track
//! its style's next size (`getNextSize`). And another mod's placed bogeys drawn by their styles'
//! renderers (`BogeyBlockEntityRenderer`).

use super::bogeys;
use crate::api::trains::bogeys::{
    BOGEY_DATA_KEY, BOGEY_STYLE_KEY, BogeyRender, RegisterError, Size, Style,
};
use crate::glue::contraptions::actor_draw::Drawing;
use crate::glue::server::{ServerLevel, update_all};
use crate::platform::text::TextStyle;
use crate::platform::{
    BlockClick, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockEntitySubmitEvent,
    BlockEntityTypeKey, BlockEntityUpdateTagEvent, BlockPart, BlockState, ClientHost, Compound,
    HostSide, InteractionResult, PlayerRef, Registrar, ServerHost, Tag, Text, UseItemOnEvent,
};
use create_engine::kinetics::Axis;
use create_engine::trains::{
    BogeySize, STANDARD_STYLE, STYLE_COOLDOWN, next_size, next_style, size_in_style,
};
use std::sync::Mutex;

/// The item that cycles styles (`AllItems.WRENCH`), and the group its wait is filed under.
const WRENCH: &str = "create:wrench";

/// `AbstractBogeyBlock.useItemOn` on a bogey block.
struct Cycles;

#[crate::platform::sunrise_part]
impl BlockPart for Cycles {
    fn use_item_on(
        &self,
        host: HostSide<'_>,
        event: &mut UseItemOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => use_item_on(host, event.state, event.click),
            // As Java's client, which leaves the click to the wrench's own use.
            HostSide::Client(_) => None,
        }
    }
}

/// The wrench cycles the styles of bogey `block`.
pub(super) fn attach(r: &mut dyn Registrar, block: &str) {
    let key = r.block_key(block);
    r.block_part(key, Cycles);
}

/// A bogey as it stands: its block, the size it is, and the style it has (`getStyle`).
struct Standing {
    state: BlockState,
    block: String,
    size: BogeySize,
    style: String,
    /// Its `BogeyData`; None without a block entity.
    data: Option<Compound>,
}

/// The bogey at `pos`; None for another block, or a bogey that doesn't resolve (logged once).
fn standing(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<Standing> {
    let state = lv.block_state(pos)?;
    let text = lv.host.block_state_string(state)?;
    let block = crate::glue::states::split(&text).0;
    let (size, default) = bogeys::size_and_style(block)?;
    let data = (lv.host.block_entity(lv.level, pos))
        .map(|e| e.data(&*lv.host).as_ref().and_then(bogeys::bogey_data));
    // One no mod registered counts as the block's default one.
    let style = (data.as_ref().and_then(Option::as_ref))
        .and_then(bogeys::style_in)
        .filter(|id| bogeys::any_style(id).is_some())
        .unwrap_or(default);
    Some(Standing {
        state,
        block: block.to_owned(),
        size,
        style,
        data: data.map(Option::unwrap_or_default),
    })
}

/// `CompoundTag.merge`: compounds key by key, anything else in place of what was there.
fn merge(into: &mut Compound, from: &Compound) {
    for (key, value) in from.iter() {
        match (into.get_mut(key), value) {
            (Some(Tag::Compound(old)), Tag::Compound(new)) => merge(old, new),
            _ => {
                into.insert(key.clone(), value.clone());
            }
        }
    }
}

/// The bogey `was` at `pos` becomes `block` in the style `id`, which it shares its properties
/// with, its `BogeyData` kept with `added` over it. False when the world refused the block, or it
/// has no block entity to hold the style.
fn give(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    was: Standing,
    (id, block): (&str, &str),
    added: &Compound,
) -> bool {
    if block != was.block {
        let Some(next) = bogeys::sharing(&*lv.host, block, was.state) else {
            return false;
        };
        if !lv.set_state(pos, next, update_all()) {
            return false;
        }
    }
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    // `createBogeyData`.
    let mut bogey = (was.data.filter(|d| !d.is_empty()))
        .unwrap_or_else(|| Compound::from([("UpsideDown".into(), Tag::Byte(0))]));
    merge(&mut bogey, added);
    bogey.insert(BOGEY_STYLE_KEY.into(), Tag::String(id.into()));
    let mut data = entity.data(&*lv.host).unwrap_or_default();
    data.insert(BOGEY_DATA_KEY.into(), Tag::Compound(bogey));
    entity.replace_data(&mut *lv.host, data).is_ok()
}

/// The style after `current`, which is `style`, in its cycle group, Create's own first in Create's.
/// Styles whose blocks don't resolve are passed over. None when the group has no other.
fn after(current: &str, style: &Style) -> Option<(String, Style)> {
    let group = bogeys::group(&style.cycle_group);
    let ids: Vec<&str> = (style.cycle_group == STANDARD_STYLE)
        .then_some(STANDARD_STYLE)
        .into_iter()
        .chain(group.iter().map(String::as_str))
        .filter(|id| *id == current || bogeys::usable(id))
        .collect();
    let next = next_style(&ids, current).filter(|id| *id != current)?;
    Some((next.to_owned(), bogeys::any_style(next)?))
}

/// `AbstractBogeyBlock.useItemOn` on the server: Create's wrench, not sneaking nor waiting, gives
/// the bogey the next style, once another mod registered one. The wrench waits whether or not
/// there is a next one, so that one in a group of its own ignores it, Create's own bogeys too.
pub(in crate::glue) fn use_item_on(
    host: &mut dyn ServerHost,
    _: BlockState,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let wrench = (click.stack).is_some_and(|s| s.item().id(&*host) == Some(WRENCH));
    if !wrench || !bogeys::styled() {
        return None;
    }
    let player = crate::glue::clicker(&*host, click)?;
    if player.entity().is_shift_key_down(&*host) == Some(true)
        || player.has_item_cooldown(&*host, WRENCH) == Some(true)
    {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let was = standing(&lv, click.pos)?;
    if was.data.is_none() {
        return Some(InteractionResult::Fail);
    }
    player.set_item_cooldown(&mut *lv.host, WRENCH, STYLE_COOLDOWN);
    let next = bogeys::any_style(&was.style).and_then(|style| after(&was.style, &style));
    let Some((id, style)) = next else {
        return Some(InteractionResult::TryWithEmptyHand);
    };
    let block_for = |size| style.block(api_size(size));
    let size = size_in_style(was.size, |s| block_for(s).is_some())?;
    let told = if size == was.size {
        "create.bogey.style.updated_style"
    } else {
        "create.bogey.style.updated_style_and_size"
    };
    if !give(
        &mut lv,
        click.pos,
        was,
        (&id, block_for(size)?),
        &style.default_data,
    ) {
        return Some(InteractionResult::Fail);
    }
    let name = (style.name.clone())
        .unwrap_or_else(|| Text::translate("create.bogey.style.invalid", Vec::new()));
    let line = Text::translate(told, Vec::new())
        .append(Text::literal(": "))
        .append(name);
    super::action_bar(lv.host, player, line);
    Some(InteractionResult::Consume)
}

/// `StationBlockEntity.trackClicked` beside a bogey at `pos` (`getNextSize`): it takes its style's
/// next size, or says that there is none. False for no bogey.
pub(super) fn resize(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    let Some(was) = standing(lv, pos) else {
        return false;
    };
    let Some(style) = bogeys::any_style(&was.style) else {
        return false;
    };
    let block_for = |size| style.block(api_size(size));
    let size = next_size(was.size, |s| block_for(s).is_some());
    let Some(block) = block_for(size) else {
        return false;
    };
    if block == was.block {
        let mut red = TextStyle::default();
        red.color = Some("red".into());
        let line = Text::translate("create.bogey.style.no_other_sizes", Vec::new());
        super::action_bar(lv.host, player, line.with_style(red));
    }
    // The name of a style no mod registered stays, for when its mod is back.
    let id = (was.data.as_ref())
        .and_then(bogeys::style_in)
        .unwrap_or_else(|| was.style.clone());
    give(lv, pos, was, (&id, block), &Compound::new());
    crate::glue::items::wrench::rotate_sound(lv, pos);
    true
}

/// The block entity types whose bogeys are drawn by their styles' renderers.
static DRAWN: Mutex<Vec<BlockEntityTypeKey>> = Mutex::new(Vec::new());

/// `create::api::trains::bogeys::register_placed_renderer`.
pub(crate) fn register_placed_renderer(
    r: &mut dyn Registrar,
    kind: &BlockEntityTypeKey,
) -> Result<(), RegisterError> {
    let Some(block) = bogeys::block_of_type(kind) else {
        return Err(RegisterError::UnknownType);
    };
    let mut drawn = DRAWN.lock().unwrap_or_else(|e| e.into_inner());
    if drawn.contains(kind) {
        return Err(RegisterError::Duplicate { id: block });
    }
    if let Err(e) = r.block_entity_part(kind, Placed) {
        crate::create_log!("[create] an addon bogey's renderer was refused: {e:?}");
    }
    crate::glue::told::attach(r, kind);
    drawn.push(*kind);
    Ok(())
}

/// `BogeyBlockEntityRenderer` for another mod's bogeys.
struct Placed;

#[crate::platform::sunrise_part]
impl BlockPart for Placed {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Placed {
    /// `SyncedBlockEntity.getUpdateTag`: what its clients draw it by.
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        let keys = [BOGEY_DATA_KEY, BOGEY_STYLE_KEY].into_iter();
        crate::glue::told::update_tag(event.pos, event.entity.nbt(), keys)
    }

    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        *event.bounds = super::bogey::BOUNDS;
    }

    /// `BogeyBlockEntityRenderer.renderSafe`. What it draws isn't kept: a renderer may draw
    /// states it finds later.
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let Some(text) = host.block_state_string(event.state) else {
            return;
        };
        event.draw.crumbling(true);
        draw(&text, event.entity.nbt(), &mut *event.draw);
    }
}

/// The placed bogey of state `text`, whose block entity holds `data`, by its style's renderer:
/// turned to its track, its wheels at rest.
fn draw(text: &str, data: &Compound, draw: &mut dyn crate::platform::BlockEntityDrawContext) {
    let (block, props) = crate::glue::states::split(text);
    let axis = match props.iter().find(|(k, _)| *k == "axis") {
        Some((_, "x")) => Axis::X,
        _ => Axis::Z,
    };
    let Some((size, default)) = bogeys::size_and_style(block) else {
        return;
    };
    let data = bogeys::bogey_data(data).unwrap_or_default();
    let style = (bogeys::style_in(&data))
        .filter(|id| bogeys::style_of(id).is_some())
        .unwrap_or(default);
    let bogey = BogeyRender {
        wheel_angle: 0.0,
        in_contraption: false,
        data: &data,
    };
    draw.push();
    super::bogey::to_anchor(&mut Drawing(&mut *draw), axis);
    bogeys::render(draw, &style, size, &bogey);
    draw.pop();
}

/// [`BogeySize`] as the API names it.
pub(super) fn api_size(size: BogeySize) -> Size {
    match size {
        BogeySize::Small => Size::Small,
        BogeySize::Large => Size::Large,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::trains::bogeys as api;
    use crate::glue::contraptions::recorded::Recorder;
    use crate::glue::deployer_clicks::{FAKE, PLAYER, POS};
    use crate::glue::trains::test_server::{TestServer, block_parts, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::{ItemStack, ModEntry, RegistrationContext};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    const SMALL: &str = "create:small_bogey[axis=x,waterlogged=true]";
    const LARGE: &str = "create:large_bogey[axis=x,waterlogged=true]";
    /// Of the styles `mymod:wide` and `mymod:repaint`.
    const WIDE: &str = "mymod:wide_bogey[axis=x,waterlogged=true]";
    const NARROW: &str = "mymod:narrow_bogey[axis=x,waterlogged=true]";
    /// Of the style `mymod:fancy`, large alone.
    const FANCY: &str = "mymod:fancy_bogey[axis=x,waterlogged=true]";
    /// Alone in its style's group.
    const LONE: &str = "mymod:lone_bogey[axis=x,waterlogged=true]";
    const STATES: [(&str, u16); 14] = [
        ("create:small_bogey[axis=z,waterlogged=false]", 0),
        (SMALL, 1),
        ("create:large_bogey[axis=z,waterlogged=false]", 0),
        (LARGE, 1),
        ("mymod:wide_bogey[axis=z,waterlogged=false]", 0),
        (WIDE, 1),
        ("mymod:narrow_bogey[axis=z,waterlogged=false]", 0),
        (NARROW, 1),
        ("mymod:fancy_bogey[axis=z,waterlogged=false]", 0),
        (FANCY, 1),
        ("mymod:lone_bogey[axis=z,waterlogged=false]", 0),
        (LONE, 1),
        ("mymod:torn_bogey[axis=z,waterlogged=false]", 0),
        ("mymod:torn_bogey[axis=x,waterlogged=true]", 1),
    ];

    static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();

    fn paint(colour: i32) -> Compound {
        let colour = Compound::from([("Colour".into(), Tag::Int(colour))]);
        Compound::from([("Paint".into(), Tag::Compound(colour))])
    }

    /// Draws the wheels' turn, and whether it rides.
    fn render(draw: &mut dyn crate::platform::BlockEntityDrawContext, b: &BogeyRender<'_>) {
        assert!(!b.in_contraption);
        let by = if b.data.is_empty() { 1.0 } else { 2.0 };
        draw.translate([by, b.wheel_angle, 0.0]);
    }

    /// Whether the addon keeps blocks from being broken.
    static REFUSES: AtomicBool = AtomicBool::new(false);

    struct Addon;

    #[crate::platform::__subscriptions]
    impl crate::platform::Hooks for Addon {
        fn break_block(
            &self,
            _: &mut dyn ServerHost,
            _: &mut crate::platform::BreakBlockEvent<'_>,
        ) -> crate::platform::Flow {
            if REFUSES.load(Ordering::Relaxed) {
                crate::platform::Flow::Cancel
            } else {
                crate::platform::Flow::Continue
            }
        }

        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            let blocks = ["wide", "narrow", "fancy", "lone", "torn"];
            let blocks = blocks.map(|b| format!("mymod:{b}_bogey"));
            let ids = blocks.each_ref().map(String::as_str);
            for id in ids {
                r.block_key(id);
            }
            let kind = r.block_entity_type("mymod:bogey").blocks(&ids).build();
            let _ = KIND.set(kind);
            assert_eq!(
                api::register_placed_renderer(r, &kind),
                Err(RegisterError::UnknownType)
            );
            for (id, style) in ids.iter().zip(["wide", "wide", "fancy", "lone", "torn_a"]) {
                let geometry = api::Geometry::new(0.5, 2.0, format!("mymod:{style}"));
                api::register_bogey(r, id, &kind, geometry).unwrap();
            }
            assert_eq!(api::register_placed_renderer(r, &kind), Ok(()));
            assert_eq!(
                api::register_placed_renderer(r, &kind),
                Err(RegisterError::Duplicate {
                    id: ids[0].to_owned()
                })
            );
            let [wide, narrow, fancy, lone, torn] = blocks;
            let both = || vec![(Size::Large, wide.clone()), (Size::Small, narrow.clone())];
            let styles = [
                (
                    "mymod:wide",
                    Style::new(both(), STANDARD_STYLE).with_name(Text::literal("Wide")),
                ),
                // Its block doesn't resolve: another style names it under another size.
                (
                    "mymod:torn_a",
                    Style::new(vec![(Size::Large, torn.clone())], STANDARD_STYLE),
                ),
                (
                    "mymod:torn_b",
                    Style::new(vec![(Size::Small, torn)], "mymod:torn"),
                ),
                ("mymod:repaint", Style::new(both(), STANDARD_STYLE)),
                (
                    "mymod:fancy",
                    Style::new(vec![(Size::Large, fancy)], STANDARD_STYLE).with_default_data({
                        let mut data = paint(3);
                        // Which doesn't count.
                        data.insert(BOGEY_STYLE_KEY.into(), Tag::String("mymod:lone".into()));
                        data
                    }),
                ),
                (
                    "mymod:lone",
                    Style::new(vec![(Size::Large, lone)], "mymod:lone"),
                ),
            ];
            for (id, style) in styles {
                api::register_style(r, id, style).unwrap();
            }
            api::register_renderer(r, "mymod:wide", Size::Large, render).unwrap();
        }
    }

    fn run(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(test, || {
            let addon = ModEntry::new("mymod", Box::new(Addon));
            let items = ["create:wrench", "minecraft:stick"];
            let (mut s, world) = TestServer::with_create_and_addon(&STATES, &items, Some(addon));
            let create = bogeys::CREATE_KIND.lock().unwrap().unwrap();
            for (state, _) in STATES {
                let own = state.starts_with("mymod:");
                s.entity_block(state, if own { *KIND.get().unwrap() } else { create });
            }
            with_test_world(world, || {
                s.join(PLAYER);
                let lv = s.level();
                lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                f(&mut s);
            });
        });
    }

    /// The bogey of state `state` at [`POS`], its block entity holding `data`.
    fn stand(s: &mut TestServer, state: &str, data: Compound) {
        let kind = s.entity_blocks[&s.state(state).block()];
        s.with_entity(POS, state, kind, data);
    }

    /// What the block at [`POS`] answers `uuid`'s click with `stack` (`useItemOn`).
    fn click(s: &mut TestServer, uuid: u128, stack: &ItemStack) -> Option<InteractionResult> {
        s.act(uuid, Some(stack));
        let state = s.level().block_state(POS)?;
        let at = POS.map(|v| f64::from(v) + 0.5);
        let click = crate::platform::__private::parts_installation::block_click(
            crate::platform::LogicalSide::Server,
            crate::platform::LevelDimension::Overworld,
            POS,
            crate::platform::BlockHit::new(at, [0, 1, 0], false),
            crate::platform::Hand::Main,
            Some(stack),
            (uuid, 0),
        );
        use_item_on(s, state, &click)
    }

    fn standing_at(s: &mut TestServer) -> String {
        let lv = s.level();
        let state = lv.block_state(POS).unwrap();
        lv.host.block_state_string(state).unwrap()
    }

    fn data(style: &str, more: Compound) -> Compound {
        let mut data = more;
        data.insert(BOGEY_STYLE_KEY.into(), Tag::String(style.into()));
        data
    }

    fn holding(bogey: Compound) -> Compound {
        Compound::from([(BOGEY_DATA_KEY.into(), Tag::Compound(bogey))])
    }

    fn upright(more: Compound) -> Compound {
        let mut data = more;
        data.insert("UpsideDown".into(), Tag::Byte(0));
        data
    }

    fn told(key: &str, name: Text) -> Vec<(u128, Text)> {
        let line = Text::translate(format!("create.bogey.style.{key}"), Vec::new());
        vec![(PLAYER, line.append(Text::literal(": ")).append(name))]
    }

    /// `AbstractBogeyBlock.useItemOn`: the wrench takes a bogey round its cycle group, Create's own
    /// style with the others, its axis, its water and its data kept.
    #[test]
    fn the_wrench_takes_a_bogey_through_the_styles_of_its_group_and_round() {
        run(
            "glue::trains::bogey_placed::tests::the_wrench_takes_a_bogey_through_the_styles_of_its_group_and_round",
            |s| {
                let wrench = s.stack("create:wrench", 1);
                let unnamed = || Text::translate("create.bogey.style.invalid", Vec::new());
                let standard = || Text::translate("create.bogey.style.standard", Vec::new());
                let same = "updated_style";
                let sized = "updated_style_and_size";
                let none = Compound::new;
                for (from, rounds) in [
                    (
                        LARGE,
                        [
                            (WIDE, "mymod:wide", none(), same, Text::literal("Wide")),
                            (WIDE, "mymod:repaint", none(), same, unnamed()),
                            (FANCY, "mymod:fancy", paint(3), same, unnamed()),
                            (LARGE, STANDARD_STYLE, paint(3), same, standard()),
                        ],
                    ),
                    (
                        SMALL,
                        [
                            (NARROW, "mymod:wide", none(), same, Text::literal("Wide")),
                            (NARROW, "mymod:repaint", none(), same, unnamed()),
                            // It has no small one.
                            (FANCY, "mymod:fancy", paint(3), sized, unnamed()),
                            (LARGE, STANDARD_STYLE, paint(3), same, standard()),
                        ],
                    ),
                ] {
                    stand(s, from, Compound::new());
                    for (block, style, more, key, name) in rounds {
                        assert_eq!(
                            click(s, PLAYER, &wrench),
                            Some(InteractionResult::Consume),
                            "{style}"
                        );
                        assert_eq!(standing_at(s), block, "{style}");
                        let want = data(style, upright(more));
                        assert_eq!(s.entity_data[&POS], holding(want), "{style}");
                        assert_eq!(std::mem::take(&mut s.action_bars), told(key, name));
                        // The next click waits a second.
                        assert_eq!(s.item_waits, [(PLAYER, 20)]);
                        assert_eq!(click(s, PLAYER, &wrench), None);
                        assert_eq!(standing_at(s), block);
                        assert!(s.action_bars.is_empty());
                        s.item_waits.clear();
                    }
                }
            },
        );
    }

    /// What the bogey holds of its own stays, a style's data going over it compound by compound; a
    /// style no mod registered counts as the block's default one; a deployer's click does the same.
    #[test]
    fn a_bogey_keeps_what_it_holds_as_it_takes_another_style() {
        run(
            "glue::trains::bogey_placed::tests::a_bogey_keeps_what_it_holds_as_it_takes_another_style",
            |s| {
                let wrench = s.stack("create:wrench", 1);
                let own = |style, colour: i32| {
                    let mut paint = Compound::from([("Gloss".into(), Tag::Int(7))]);
                    paint.insert("Colour".into(), Tag::Int(colour));
                    data(
                        style,
                        Compound::from([("Paint".into(), Tag::Compound(paint))]),
                    )
                };
                let mut held = holding(own("mymod:gone", 1));
                held.insert("Owner".into(), Tag::Int(4));
                stand(s, WIDE, held.clone());
                // After its default style; on the same block its other data stays too.
                assert_eq!(click(s, FAKE, &wrench), Some(InteractionResult::Consume));
                held.insert(
                    BOGEY_DATA_KEY.into(),
                    Tag::Compound(own("mymod:repaint", 1)),
                );
                assert_eq!(s.entity_data[&POS], held);
                s.item_waits.clear();
                assert_eq!(click(s, FAKE, &wrench), Some(InteractionResult::Consume));
                assert_eq!(standing_at(s), FANCY);
                assert_eq!(s.entity_data[&POS], holding(own("mymod:fancy", 3)));
            },
        );
    }

    #[test]
    fn only_create_s_wrench_cycles_a_bogey_and_only_among_others() {
        run(
            "glue::trains::bogey_placed::tests::only_create_s_wrench_cycles_a_bogey_and_only_among_others",
            |s| {
                let wrench = s.stack("create:wrench", 1);
                let stick = s.stack("minecraft:stick", 1);
                stand(s, WIDE, Compound::new());
                assert_eq!(click(s, PLAYER, &stick), None);
                s.sneaking = true;
                assert_eq!(click(s, PLAYER, &wrench), None);
                s.sneaking = false;
                assert!(s.item_waits.is_empty());
                assert_eq!(standing_at(s), WIDE);

                // Without a block entity it takes the click and nothing comes of it.
                s.fake.level.remove_block_entity(POS);
                assert_eq!(click(s, PLAYER, &wrench), Some(InteractionResult::Fail));
                assert!(s.item_waits.is_empty() && s.action_bars.is_empty());

                // Alone in its group it ignores the wrench, which waits all the same.
                stand(s, LONE, Compound::new());
                let passed = Some(InteractionResult::TryWithEmptyHand);
                assert_eq!(click(s, PLAYER, &wrench), passed);
                assert_eq!(s.item_waits, [(PLAYER, 20)]);
                assert_eq!(standing_at(s), LONE);
                assert!(s.entity_data[&POS].is_empty() && s.action_bars.is_empty());
            },
        );
    }

    /// Without another mod's style the wrench is left to change Create's bogey's size.
    #[test]
    fn create_s_bogeys_alone_leave_the_wrench_its_own_use() {
        const NAME: &str =
            "glue::trains::bogey_placed::tests::create_s_bogeys_alone_leave_the_wrench_its_own_use";
        isolated_assembly(NAME, || {
            let (mut s, world) = TestServer::with_create(&STATES[..4], &["create:wrench"]);
            with_test_world(world, || {
                s.join(PLAYER);
                let wrench = s.stack("create:wrench", 1);
                s.place(POS, SMALL);
                assert_eq!(click(&mut s, PLAYER, &wrench), None);
                assert!(s.item_waits.is_empty());
            });
        });
    }

    /// `StationBlockEntity.trackClicked`: the bogey takes its style's other size, its data kept.
    #[test]
    fn a_click_by_the_assembly_track_gives_a_bogey_its_style_s_other_size() {
        run(
            "glue::trains::bogey_placed::tests::a_click_by_the_assembly_track_gives_a_bogey_its_style_s_other_size",
            |s| {
                let bogey = || data("mymod:repaint", paint(5));
                let player = (&*s as &dyn ServerHost).player(PLAYER).unwrap();
                for (from, to) in [(WIDE, NARROW), (NARROW, WIDE)] {
                    stand(s, from, holding(bogey()));
                    s.sounds.clear();
                    assert!(resize(&mut s.level(), player, POS));
                    assert_eq!(standing_at(s), to);
                    assert_eq!(s.entity_data[&POS], holding(bogey()));
                    assert_eq!(s.sounds, ["create:wrench_rotate"]);
                    assert!(s.action_bars.is_empty());
                }
                // A style of one size says so.
                stand(s, FANCY, holding(data("mymod:fancy", paint(5))));
                assert!(resize(&mut s.level(), player, POS));
                assert_eq!(standing_at(s), FANCY);
                assert_eq!(s.entity_data[&POS], holding(data("mymod:fancy", paint(5))));
                let mut red = TextStyle::default();
                red.color = Some("red".into());
                let line = Text::translate("create.bogey.style.no_other_sizes", Vec::new());
                assert_eq!(s.action_bars, [(PLAYER, line.with_style(red))]);
                // One whose mod is gone has its block's default style's sizes, and keeps its name.
                stand(s, WIDE, holding(data("mymod:gone", paint(5))));
                assert!(resize(&mut s.level(), player, POS));
                assert_eq!(standing_at(s), NARROW);
                assert_eq!(s.entity_data[&POS], holding(data("mymod:gone", paint(5))));
                // Create's own keeps what it holds.
                stand(s, SMALL, holding(data(STANDARD_STYLE, paint(5))));
                assert!(resize(&mut s.level(), player, POS));
                assert_eq!(standing_at(s), LARGE);
                assert_eq!(s.entity_data[&POS], holding(data(STANDARD_STYLE, paint(5))));
                s.place(POS, "minecraft:stone");
                assert!(!resize(&mut s.level(), player, POS));
            },
        );
    }

    /// `IWrenchable`: the wrench's own use turns no other mod's bogey, takes the click, and picks
    /// it up sneaking, unless another mod keeps it there.
    #[test]
    fn a_sneaking_wrench_picks_up_another_mod_s_bogey() {
        run(
            "glue::trains::bogey_placed::tests::a_sneaking_wrench_picks_up_another_mod_s_bogey",
            |s| {
                use crate::glue::deployer_clicks::{sneak_wrench, wrench_on};
                s.place(POS, LONE);
                let north = create_engine::kinetics::Dir::North;
                assert_eq!(
                    wrench_on(s, PLAYER, north),
                    Some(InteractionResult::Success)
                );
                assert_eq!(standing_at(s), LONE);
                REFUSES.store(true, Ordering::Relaxed);
                sneak_wrench(s, PLAYER);
                assert_eq!(standing_at(s), LONE);
                REFUSES.store(false, Ordering::Relaxed);
                sneak_wrench(s, PLAYER);
                assert_eq!(standing_at(s), "minecraft:air");
            },
        );
    }

    /// The game asks a bogey's block, Create's or another mod's, what a click does to it.
    #[test]
    fn a_click_reaches_a_placed_bogey() {
        run(
            "glue::trains::bogey_placed::tests::a_click_reaches_a_placed_bogey",
            |_| {
                let parts = block_parts();
                for (state, _) in STATES {
                    let block = crate::glue::states::split(state).0;
                    let asked = format!("{} to block {block}", std::any::type_name::<Cycles>());
                    let n = parts.iter().filter(|p| **p == asked).count();
                    assert_eq!(n, 1, "{asked}: {parts:?}");
                }
            },
        );
    }

    /// `SyncedBlockEntity`: clients are sent the style and data they draw a placed bogey by.
    #[test]
    fn clients_are_told_a_placed_bogey_s_data() {
        run(
            "glue::trains::bogey_placed::tests::clients_are_told_a_placed_bogey_s_data",
            |s| {
                crate::platform::__private::resolve_block_entity_types(["mymod:bogey"], |_| {
                    Some(())
                })
                .unwrap();
                let told = |held: &Compound| {
                    let was = crate::platform::DetachedBlockEntityData::new("mymod:bogey", held);
                    let mut tag = None;
                    crate::platform::dispatch_block_entity_update_tag(POS, was.view(), &mut tag);
                    tag
                };
                let bogey = holding(data("mymod:fancy", paint(3)));
                let mut held = bogey.clone();
                held.insert("Owner".into(), Tag::Int(4));
                assert_eq!(told(&held), Some(bogey));
                // One put over it comes with no key it lacks: clients are told it anew.
                stand(s, WIDE, Compound::new());
                crate::glue::told::tests::tell(s, POS, *KIND.get().unwrap());
                assert_eq!(crate::glue::told::tests::replaced(), [(0, POS)]);
            },
        );
    }

    /// `BogeyBlockEntityRenderer`: from its anchor on the track, turned to it, wheels at rest, by
    /// the renderer of the style it has, else of the block's default one.
    #[test]
    fn a_placed_bogey_is_drawn_by_its_style_s_renderer() {
        run(
            "glue::trains::bogey_placed::tests::a_placed_bogey_is_drawn_by_its_style_s_renderer",
            |_| {
                let host = crate::platform::testing::FakeHost::new();
                let drawn = |state: &str, data: &Compound| {
                    let mut out = Recorder::new(&host, 0, 0, 0.0);
                    draw(state, data, &mut out);
                    out.finish().lines()
                };
                let middle = "translate [0.5, 0.5, 0.5]";
                let turned = "rotate [0.0, 1.0, 0.0] 90 [0.0, 0.0, 0.0]";
                let down = "translate [0.0, -1.5078125, 0.0]";
                let named = holding(data("mymod:wide", Compound::new()));
                assert_eq!(
                    drawn(WIDE, &named),
                    [
                        "push",
                        middle,
                        turned,
                        down,
                        "translate [2.0, 0.0, 0.0]",
                        "unlit false",
                        "pop"
                    ]
                );
                let along_z = drawn(STATES[4].0, &Compound::new());
                let plain = [
                    "push",
                    middle,
                    down,
                    "translate [1.0, 0.0, 0.0]",
                    "unlit false",
                    "pop",
                ];
                assert_eq!(along_z, plain);
                let gone = holding(data("mymod:gone", Compound::new()));
                assert_eq!(drawn(WIDE, &gone), drawn(WIDE, &named));
                // No renderer for the style, or for its size.
                let bare = |lines: Vec<String>| {
                    !lines
                        .iter()
                        .any(|l| l.starts_with("translate") && l.ends_with(", 0.0, 0.0]"))
                };
                let repaint = holding(data("mymod:repaint", Compound::new()));
                assert!(bare(drawn(WIDE, &repaint)));
                assert!(bare(drawn(NARROW, &named)));
                assert!(drawn("minecraft:stone", &named).is_empty());
            },
        );
    }
}
