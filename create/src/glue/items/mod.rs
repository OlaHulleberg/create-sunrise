//! Create's handheld items (`create-engine` holds the rules: `wrench`, `nugget`, `symmetry`,
//! `worldshaper`, `belt_connector`, `filter`): each is an `ItemPart` on its item, and the
//! moments that are not one item's (a placement or a break the wand of symmetry copies, a blow
//! with the cardboard sword) are the subsystem's global hooks.
//!
//! The generic plumbing every subsystem's items share lives here, `pub(crate)`: Create's item
//! keys (`key`, `is`), the stack in a player's hand (`held`, `set_held`, `shrink_held`), a stack
//! given back (`give_back`), sneaking, and a stack's `minecraft:custom_data` under Create's
//! component names (`custom`, `set_custom`: Horizon adds no component types).
//!
//! The wand of symmetry's and the worldshaper's screens (`symmetry_screen`,
//! `worldshaper_screen`, drawn with `gadget_gui`'s widgets) are the client's own screens, opened
//! by a sneaking use; their settings come back on their packets' channels.
//!
//! Super glue's selection (`SuperGlueSelectionHandler`) is the contraptions' to port: what it
//! makes (`SuperGlueEntity` areas) is found and saved with contraptions (`contraption_found`,
//! `sticky_sides`, `create_glue`). The train schedule and its screen are the trains'
//! (`trains::schedule_screen`, `trains::conductor`).

mod belt_connector;
pub(crate) use belt_connector::create_belts;
pub(crate) mod blueprint;
pub(crate) mod controller_screen;
mod fertilizer;
pub(crate) mod filter_screen;
pub(crate) mod gadget_gui;
pub(crate) mod gadgets;
// The filter slots' helpers, for the subsystems whose blocks hold one.
pub(crate) mod filters;
mod javas;
pub(in crate::glue) use javas::read_in;
pub(crate) use javas::{hopper_moves, inventory_changed};
mod legacy;
mod nugget;
// The potato cannon: a subsystem of its own (its projectiles' flight and hits).
pub(crate) mod potato;
pub(crate) mod sandpaper;
pub(crate) mod sequenced;
pub(super) mod spinning;
mod sword;
pub(in crate::glue) mod symmetry;
pub(crate) use symmetry::{may_place, obstructed, placing_image};
mod symmetry_screen;
pub(crate) mod tooltip;
mod worldshaper;
mod worldshaper_screen;
pub(crate) mod wrench;
#[cfg(test)]
mod wrench_tests;
mod wrench_wheel;
pub(crate) use wrench::{is_tagged, is_wrench_id, is_wrench_opt, is_wrench_stack};

/// A right click no block or item hears first: another mod's wrench on Create's block.
pub(crate) fn wrench_click(
    host: &mut crate::platform::HostSide<'_>,
    event: &mut crate::platform::RightClickBlockEvent<'_>,
) -> Flow {
    wrench::tagged_click(host, event)
}

use super::server::ServerLevel;
use super::subsystem::Subsystem;
use crate::glue::owned::OwnedEquipment as _;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::subsystem::CommandCall;
use crate::glue::subsystem::Placed;
use crate::platform::{
    AttackEntityEvent, BreakBlockEvent, ClientHost, Compound, Flow, Hand, Host, ItemKey, ItemStack,
    LeftClickBlockEvent, PlayerRef, Registrar, RegistrationContext, ScreenKeyPressedPreEvent,
    ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, ScreenView, ServerHost,
    SubmitCustomGeometryEvent, Tag, Text,
};
use std::sync::OnceLock;

/// Create's items the glue asks about, by `Item as usize`.
const IDS: [&str; 9] = [
    "create:wrench",
    "create:goggles",
    "create:clipboard",
    "create:experience_nugget",
    create_engine::symmetry::WAND,
    create_engine::worldshaper::WORLDSHAPER,
    create_engine::belt_connector::ITEM,
    "create:cardboard_sword",
    "create:tree_fertilizer",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Wrench,
    Goggles,
    Clipboard,
    ExperienceNugget,
    WandOfSymmetry,
    Worldshaper,
    BeltConnector,
    CardboardSword,
    TreeFertilizer,
}

static KEYS: OnceLock<Vec<ItemKey>> = OnceLock::new();

fn resolve_keys(r: &mut dyn Registrar) {
    let _ = KEYS.set(IDS.iter().map(|id| r.item_key(id)).collect());
}

/// The key of `item`, once registration asked for it.
/// The data reload listeners of the items (the item tags `in_tag` offers).
pub(crate) fn add_reload_listeners(listeners: &mut dyn crate::platform::ServerReloadListeners) {
    filters::add_reload_listeners(listeners);
}

/// The SDK holds the catalog for the active data generation; this gives read-only filters
/// its snapshot before the server's levels tick.
pub(crate) fn refresh_item_groups(host: &mut dyn ServerHost) {
    filters::refresh_item_groups(host);
}

pub(crate) use filters::append_summary as append_filter_summary;
pub(crate) use tooltip::cut_colored;

/// Create's tooltips on its items (`ClientEvents.addToItemTooltip`).
pub(crate) fn item_tooltip(
    host: &dyn ClientHost,
    event: &mut crate::platform::ItemTooltipEvent<'_>,
) {
    tooltip::item_tooltip(host, event);
    if let Some(stack) = event.stack.project() {
        for line in crate::glue::processing::assembly_steps::tooltip(host, &stack) {
            let _ = event.lines.push(line, u32::MAX);
        }
    }
}

/// `ItemStack.getTooltipLines` on a client, using the caller's tooltip flag, including each mod's
/// `item_tooltip` edits. Keep the components for drawing, not just the rendered strings.
pub(crate) fn tooltip_lines(
    host: &dyn ClientHost,
    stack: &ItemStack,
    advanced: bool,
) -> Vec<crate::platform::Text> {
    crate::platform::ItemResource::of(stack)
        .tooltip(host, advanced, false)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|element| match element {
            crate::platform::TooltipElement::Text(text, color) => {
                Some(tooltip_line_text(text, color))
            }
            _ => None,
        })
        .collect()
}

/// The tooltip renderer takes components only. Make the line's ABGR colour the
/// default RGB style, leaving every explicitly styled span alone. Text has no alpha.
fn tooltip_line_text(mut text: crate::platform::Text, color: u32) -> crate::platform::Text {
    if color != u32::MAX && text.style.color.is_none() {
        let [red, green, blue, _] = color.to_le_bytes();
        text.style.color = Some(format!("#{red:02X}{green:02X}{blue:02X}"));
    }
    text
}

pub(crate) fn key(item: Item) -> Option<ItemKey> {
    KEYS.get().map(|k| k[item as usize])
}

/// Whether `stack` is one of `item`. Hot: one compare.
pub(crate) fn is(stack: Option<&ItemStack>, item: Item) -> bool {
    stack.is_some_and(|s| Some(s.item()) == key(item))
}

/// The stack `player` holds in `hand`.
pub(crate) fn held(host: &dyn Host, player: PlayerRef, hand: Hand) -> Option<ItemStack> {
    host.living(player.entity())?.hand_item(host, hand)
}

/// Puts `stack` in `player`'s `hand` (None empties it). False when the hand did not take it:
/// callers refuse the whole action then.
#[must_use]
pub(crate) fn set_held(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    stack: Option<ItemStack>,
) -> bool {
    let Some(living) = host.living(player.entity()) else {
        return false;
    };
    living.set_hand_item(host, hand, stack) == Ok(true)
}

/// The last item in `player`'s `hand` becomes `left` (None empties it). Java's hand holds any
/// count; the game's holds one stack, so what is over goes to the inventory. False, and nothing
/// done, when the hand did not take it.
#[must_use]
pub(crate) fn replace_held(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    left: Option<ItemStack>,
) -> bool {
    let mut stacks = left
        .map_or_else(Vec::new, |left| {
            crate::glue::logistics::items::full_stacks(host, &left)
        })
        .into_iter();
    if !set_held(host, player, hand, stacks.next()) {
        return false;
    }
    for stack in stacks {
        give_back(host, player, stack);
    }
    true
}

/// `shrink(n)` of the stack in `player`'s `hand`. False when there was no stack or the hand
/// did not take the rest.
#[must_use]
pub(crate) fn shrink_held(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    hand: Hand,
    n: u32,
) -> bool {
    let Some(stack) = held(&*host, player, hand) else {
        return false;
    };
    set_held(host, player, hand, stack.shrink(n))
}

/// One of the stack in the hand the click used is used up, keeping its components (not in
/// creative). False when it could not be taken from the hand.
#[must_use]
pub(crate) fn use_one(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) -> bool {
    creative(&*host, player) || shrink_held(host, player, hand, 1)
}

/// `Inventory.placeItemBackInInventory`: into the inventory, the rest dropped at the player, in
/// creative too, where `give_stack` (as `/give`) would delete it. The stack has no other place to
/// be, so what the player can't throw, as when a mod cancels the toss, falls where they stand.
pub(crate) fn give_back(host: &mut dyn ServerHost, player: PlayerRef, stack: ItemStack) {
    for stack in crate::glue::logistics::items::full_stacks(host, &stack) {
        let Some(rest) = place_back(host, player, stack) else {
            continue;
        };
        let place = player.level(&*host).zip(player.entity().position(&*host));
        let fell = place.is_some_and(|(level, [x, y, z])| {
            matches!(level.spawn_item(host, x, y, z, rest, 10), Ok(Some(_)))
        });
        if !fell {
            crate::create_log!("[create] a stack given back to a player found no place");
        }
    }
}

/// How many more of `stack` go into `player`'s inventory (`Inventory.add`): onto its like, also in
/// the off hand, and into the free slots.
fn room_for(host: &dyn Host, player: PlayerRef, stack: &ItemStack) -> Option<u32> {
    let max = crate::glue::logistics::items::max_stack(host, stack);
    player.with_inventory(host, |view| {
        let (mut free, mut room) = (36, 0);
        for (slot, held) in view.iter() {
            free -= u32::from(slot < 36);
            if (slot < 36 || slot == 40)
                && let Some(held) = held.project().filter(|s| s.is_stackable_with(stack))
            {
                room += max.saturating_sub(held.count());
            }
        }
        room + free * max
    })
}

/// `ItemStack.CODEC`'s form of `stack` (`ItemStack::to_nbt`), with its item named `id`: for what
/// is saved without the game at hand (`AttachmentCodec`).
pub(crate) fn stack_nbt(stack: &ItemStack, id: &str) -> Compound {
    let count = |n: u32| i32::try_from(n).map_or(Tag::Long(i64::from(n)), Tag::Int);
    let mut c = Compound::new();
    c.insert("id".into(), Tag::String(id.into()));
    c.insert("count".into(), count(stack.count()));
    let mut patch = stack
        .components()
        .map(|patch| patch.as_nbt().clone())
        .unwrap_or_default();
    if let Some(damage) = stack.damage_component() {
        patch.insert("minecraft:damage".into(), count(damage));
    }
    if !patch.is_empty() {
        c.insert("components".into(), Tag::Compound(patch));
    }
    c
}

/// What the item in `player`'s main hand does to the left click on the block at `pos`; whether the
/// click then goes no further.
pub(crate) fn left_click(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) -> bool {
    if worldshaper::left_click(lv, player) {
        return true;
    }
    sword::left_click(lv, player, pos);
    false
}

/// Client to server: a left click on nothing with a worldshaper (`LeftClickPacket`), or on the
/// block it names, which the game says nothing of (`gadgets::client_mining`).
const LEFT_CLICK: &str = "create:left_click";

/// `ClientEvents.leftClickEmpty`.
pub(crate) fn client_left_click_empty(host: &mut dyn ClientHost) {
    let shaper = host
        .local_player()
        .and_then(|p| held(&*host, p, Hand::Main))
        .is_some_and(|s| is(Some(&s), Item::Worldshaper));
    if shaper {
        crate::glue::net::send_to_server(host, LEFT_CLICK, &[]);
    }
}

/// `CommonEvents.leftClickEmpty`: the worldshaper picks what it is aimed at, out of reach. On a
/// block, an arm's point or an ejector's target is dropped too.
fn left_click_empty(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    if player.game_mode(&*host) == Some(crate::platform::GameMode::Spectator) {
        return;
    }
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    if let Some(mut lv) = ServerLevel::new(host, &dimension) {
        worldshaper::left_click(&mut lv, player);
    }
    if let ([x, y, z], []) = data.as_chunks::<4>()
        && let pos = [x, y, z].map(|b| i32::from_le_bytes(*b))
    {
        crate::glue::logistics::arms::left_click(host, player, pos);
    }
}

/// [`give_back`] of at most a full stack: what was neither put in the inventory nor thrown, for the
/// caller to leave where it came from.
#[must_use]
pub(crate) fn place_back(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    stack: ItemStack,
) -> Option<ItemStack> {
    use crate::glue::packages::entity;
    if entity::too_big(&*host, &stack) {
        let place = player.level(&*host).zip(player.entity().position(&*host));
        let lies = place.is_some_and(|(level, at)| {
            entity::spawn(host, level, at, stack.clone(), [0.0; 3], None, None).is_some()
        });
        entity::tell_too_big(host, player);
        return (!lies).then_some(stack);
    }
    let part = crate::glue::logistics::items::with_count;
    let Some(room) = room_for(&*host, player, &stack) else {
        return Some(stack);
    };
    let fits = room.min(stack.count());
    let refused = part(&stack, fits).map_or(0, |s| match player.give_stack(host, s) {
        Ok(rest) => rest.map_or(0, |r| r.count()),
        Err(_) => fits,
    });
    let rest = part(&stack, stack.count() - fits + refused)?;
    match player.drop_stack(host, rest.clone(), false) {
        Ok(back) => back,
        Err(_) => Some(rest),
    }
}

/// `Player.isShiftKeyDown`.
pub(crate) fn sneaking(host: &dyn Host, player: PlayerRef) -> bool {
    player.entity().is_shift_key_down(host) == Some(true)
}

/// `Player.isCreative`.
pub(crate) fn creative(host: &dyn Host, player: PlayerRef) -> bool {
    player.is_creative(host) == Some(true)
}

/// Whether `player`'s left click reaches `BlockState.attack`: a creative player breaks the block at
/// once instead, and one who may not build is refused before (`blockActionRestricted`).
pub(crate) fn attacks(host: &dyn Host, player: PlayerRef) -> bool {
    !creative(host, player) && player.may_build(host) != Some(false)
}

/// `player.displayClientMessage(Component.translatable(key), true)`.
pub(crate) fn action_bar(host: &mut dyn ServerHost, player: PlayerRef, key: &str) {
    let _ = player.action_bar(host, Text::translate(key, Vec::new()));
}

/// `minecraft:custom_data`, where Create's components are kept.
pub(crate) struct CustomData;

impl crate::platform::Component for CustomData {
    type Value = Compound;
    fn id(&self) -> &str {
        "minecraft:custom_data"
    }
    fn decode(&self, value: &Tag) -> Option<Compound> {
        match value {
            Tag::Compound(c) => Some(c.clone()),
            _ => None,
        }
    }
    fn encode(&self, value: Compound) -> Tag {
        Tag::Compound(value)
    }
}

/// The stack's custom data (empty when it has none).
pub(crate) fn custom(stack: &ItemStack) -> Compound {
    stack.get(&CustomData).unwrap_or_default()
}

/// Sets (or, for None, removes) entries of the stack's custom data; the component goes when
/// it is left empty.
pub(crate) fn set_custom(stack: &mut ItemStack, entries: &[(&str, Option<Tag>)]) {
    let mut c = custom(stack);
    for (key, value) in entries {
        match value {
            Some(v) => {
                c.insert((*key).into(), v.clone());
            }
            None => {
                c.remove(&(*key).into());
            }
        }
    }
    if c.is_empty() {
        stack.remove(&CustomData);
    } else {
        let _ = stack.set(&CustomData, c);
    }
}

/// [`set_custom`] on a stack being edited in place.
pub(crate) fn edit_custom(
    stack: &mut crate::platform::ItemComponentEditor<'_>,
    entries: &[(&str, Option<Tag>)],
) {
    let mut c = stack.get(&CustomData).unwrap_or_default();
    for (key, value) in entries {
        match value {
            Some(v) => {
                c.insert((*key).into(), v.clone());
            }
            None => {
                c.remove(&(*key).into());
            }
        }
    }
    if c.is_empty() {
        stack.remove(&CustomData);
    } else {
        let _ = stack.set(&CustomData, c);
    }
}

pub struct Items;

impl Subsystem for Items {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        wrench::reset_attached();
        sequenced::reset_addon();
        symmetry::register(r);
        belt_connector::register(r);
        gadgets::register(r);
        wrench_wheel::register(r);
        crate::glue::keys::register(r);
        blueprint::register(r);
        let _ = sandpaper::ITEM_PARTICLE.set(r.particle_key("minecraft:item"));
        resolve_keys(r);
        let Some(k) = KEYS.get() else {
            return;
        };
        r.item_part(k[Item::Wrench as usize], wrench::Wrench);
        r.item_part(k[Item::ExperienceNugget as usize], nugget::Nugget);
        r.item_part(k[Item::WandOfSymmetry as usize], symmetry::WandPart);
        r.item_part(k[Item::Worldshaper as usize], worldshaper::Shaper);
        r.item_part(k[Item::BeltConnector as usize], belt_connector::Connector);
        r.item_part(k[Item::TreeFertilizer as usize], fertilizer::Fertilizer);
        for id in [
            create_engine::filter::FILTER,
            create_engine::filter::ATTRIBUTE_FILTER,
        ] {
            let key = r.item_key(id);
            r.item_part(key, filters::FilterPart);
        }
        for menu in [filter_screen::FILTER_MENU, filter_screen::ATTRIBUTE_MENU] {
            r.menu_part(menu, filter_screen::FilterScreen);
            if let Err(e) =
                r.register_menu_screen(menu, std::sync::Arc::new(filter_screen::open_screen))
            {
                crate::create_log!("[create] the {menu} screen was refused: {e}");
            }
        }
        r.menu_part(
            controller_screen::CONTROLLER_MENU,
            controller_screen::ControllerScreen,
        );
        if let Err(e) = r.register_menu_screen(
            controller_screen::CONTROLLER_MENU,
            std::sync::Arc::new(controller_screen::open_screen),
        ) {
            crate::create_log!(
                "[create] the {} screen was refused: {e}",
                controller_screen::CONTROLLER_MENU
            );
        }
        for id in sandpaper::IDS {
            let key = r.item_key(id);
            r.item_part(key, sandpaper::SandPaper);
        }
        for id in sequenced::IDS {
            let key = r.item_key(id);
            r.item_part(key, sequenced::Transitional);
        }
        legacy::register(r);
    }

    /// `SymmetryHandler.onBlockPlaced`.
    fn entity_place(&self, host: &mut dyn ServerHost, event: &mut Placed) -> Flow {
        let _ = symmetry::placed(host, event);
        Flow::Continue
    }

    /// `SymmetryHandler.onBlockDestroyed`.
    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        if !wrench::turning() {
            let _ = symmetry::broken(host, event);
        }
        Flow::Continue
    }

    /// The worldshaper's pick (`leftClickingBlocksWithTheZapperSelectsTheBlock`) and a
    /// cardboard sword's bonk.
    fn client_mining_predict(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ClientMiningPredictEvent,
    ) -> Flow {
        sword::client_mining(host, event);
        gadgets::client_mining(host, event)
    }

    fn left_click_block(&self, host: &mut dyn ServerHost, event: &mut LeftClickBlockEvent) -> Flow {
        let Some(player) = host.players().acting_player() else {
            return Flow::Continue;
        };
        let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
            return Flow::Continue;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return Flow::Continue;
        };
        if left_click(&mut lv, player, event.pos) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    /// `CardboardSwordItem.cardboardSwordsCannotHurtYou`, and
    /// `WrenchItem.wrenchInstaKillsMinecarts`.
    fn attack_entity(&self, host: &mut dyn ServerHost, event: &mut AttackEntityEvent<'_>) -> Flow {
        if blueprint::attack(host, event) == Flow::Cancel {
            return Flow::Cancel;
        }
        wrench_hits_minecart(host, event);
        sword::attack(host, event)
    }

    fn entity_interact(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::EntityInteractEvent<'_>,
    ) -> Option<crate::platform::InteractionResult> {
        blueprint::interact(host, event)
    }

    fn projectile_impact(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::ProjectileImpactEvent<'_>,
    ) -> Flow {
        blueprint::projectile_impact(host, event)
    }

    fn interaction_key(
        &self,
        host: &mut dyn ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        gadgets::interaction_key(&*host, event);
        blueprint::interaction_key(host, event)
    }

    fn render_frame(&self, host: &mut dyn ClientHost, _partial: f32) {
        blueprint::render_frame(host);
    }

    fn entity_renderers(&self, renderers: &mut dyn crate::platform::EntityRenderers) {
        blueprint::entity_renderers(renderers);
    }

    fn render_gui_post(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::RenderGuiPostEvent<'_>,
    ) {
        blueprint::overlay::render(host, event.draw);
    }

    fn player_tick(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::PlayerTickPostEvent,
    ) {
        if let crate::platform::HostSide::Server(host) = host {
            crate::glue::close_dead_players_menu(host, event.player);
            filters::player_tick(host, event.player);
            javas::player_tick(host, event.player);
        }
    }

    fn drop_gone(&self, lv: &mut ServerLevel<'_>) -> bool {
        filters::drop_gone(lv)
    }

    fn level_tick(&self, lv: &mut ServerLevel<'_>) {
        blueprint::level_tick(&mut *lv.host, lv.level);
        symmetry::settle(lv);
        javas::level_tick(lv);
        if crate::glue::world::running() {
            filters::drop_gone(lv);
            symmetry::level_tick(lv);
        }
    }

    /// A placed block's mirror images (`SymmetryHandler`) don't wait for a frozen server.
    fn runs_frozen(&self) -> bool {
        true
    }

    fn world_closed(&self) {
        filters::invalidate_item_groups();
        symmetry::world_closed();
        blueprint::world_closed();
        javas::world_closed();
    }

    fn tags_updated(&self, _cx: &dyn crate::platform::ReloadContext) {
        // Keep the last catalog while the next server tick builds the new generation.
        filters::invalidate_item_groups();
    }

    /// `ConfigureSymmetryWandPacket`, `ConfigureWorldshaperPacket`.
    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            symmetry_screen::CHANNEL => symmetry::configure(host, player, data),
            worldshaper_screen::CHANNEL => worldshaper::configure(host, player, data),
            filter_screen::CHANNEL => filters::client_message(host, player, data),
            blueprint::CHANNEL => blueprint::client_message(host, player, data),
            wrench_wheel::CHANNEL => wrench_wheel::configure(host, player, data),
            LEFT_CLICK => left_click_empty(host, player, data),
            _ => return false,
        }
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        blueprint::server_message(host, channel, data)
            || symmetry::server_message(host, channel, data)
            || filter_screen::server_message(host, channel, data)
            || gadgets::server_message(host, channel, data)
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        belt_connector::client_tick(host);
        blueprint::client_tick(host);
        symmetry::tick(host);
        symmetry_screen::tick(host);
        worldshaper::tick(&*host);
        worldshaper_screen::tick(host);
        filter_screen::tick(host);
        gadgets::tick(host);
        spinning::tick();
        sandpaper::tick(host);
        wrench_wheel::tick(host);
    }

    fn client_reset(&self) {
        blueprint::client_reset();
        symmetry::reset();
        symmetry_screen::reset();
        worldshaper::reset();
        worldshaper_screen::reset();
        filter_screen::reset();
        gadgets::reset();
        spinning::reset();
        sandpaper::reset();
        wrench_wheel::reset();
    }

    fn special_model_renderers(&self, renderers: &mut dyn crate::platform::SpecialModelRenderers) {
        spinning::register(renderers);
        sandpaper::register_model(renderers);
    }

    fn standalone_models(&self, models: &mut Vec<String>) {
        blueprint::standalone_models(models);
        models.extend(symmetry::MODELS.iter().map(|m| (*m).to_owned()));
    }

    fn models_baked(&self, host: &mut dyn ClientHost) {
        blueprint::models_baked(&*host);
        symmetry::models_baked(&*host);
    }

    /// The mirrors (`SymmetryHandler.onRenderWorld`) and the worldshaper's outline faces.
    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut SubmitCustomGeometryEvent<'_>,
    ) {
        symmetry::submit_custom_geometry(host, event);
        worldshaper::submit_custom_geometry(host, event);
        gadgets::submit_custom_geometry(host, event);
    }

    /// The worldshaper's outline edges.
    fn prepare_render_buffers(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        worldshaper::prepare_render_buffers(event);
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        symmetry_screen::screen_render_post(host, event);
        worldshaper_screen::screen_render_post(host, event);
        filter_screen::screen_render_post(host, event);
        wrench_wheel::screen_render_post(host, event);
    }

    fn screen_mouse_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        let screens: [for<'e> fn(
            &dyn ClientHost,
            &mut ScreenMouseButtonPressedPreEvent<'e>,
        ) -> Flow; 6] = [
            symmetry_screen::screen_mouse_pressed,
            worldshaper_screen::screen_mouse_pressed,
            filter_screen::screen_mouse_pressed,
            controller_screen::screen_mouse_pressed,
            blueprint::screen::screen_mouse_pressed,
            wrench_wheel::screen_mouse_pressed,
        ];
        screens
            .iter()
            .map(|screen| screen(host, event))
            .find(|flow| *flow != Flow::Continue)
            .unwrap_or(Flow::Continue)
    }

    fn screen_mouse_released(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        let screens: [for<'e> fn(
            &dyn ClientHost,
            &mut ScreenMouseButtonReleasedPreEvent<'e>,
        ) -> Flow; 5] = [
            symmetry_screen::screen_mouse_released,
            worldshaper_screen::screen_mouse_released,
            filter_screen::screen_mouse_released,
            controller_screen::screen_mouse_released,
            blueprint::screen::screen_mouse_released,
        ];
        screens
            .iter()
            .map(|screen| screen(host, event))
            .find(|flow| *flow != Flow::Continue)
            .unwrap_or(Flow::Continue)
    }

    fn screen_mouse_scrolled(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseScrolledPreEvent<'_>,
    ) -> Flow {
        let screens: [for<'e> fn(&dyn ClientHost, &mut ScreenMouseScrolledPreEvent<'e>) -> Flow;
            4] = [
            symmetry_screen::screen_mouse_scrolled,
            worldshaper_screen::screen_mouse_scrolled,
            filter_screen::screen_mouse_scrolled,
            wrench_wheel::screen_mouse_scrolled,
        ];
        screens
            .iter()
            .map(|screen| screen(host, event))
            .find(|flow| *flow != Flow::Continue)
            .unwrap_or(Flow::Continue)
    }

    fn screen_key_pressed(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenKeyPressedPreEvent<'_>,
    ) -> Flow {
        filter_screen::screen_key_pressed(host, event)
    }

    fn screen_closing(&self, host: &dyn ClientHost, screen: &ScreenView<'_>) {
        symmetry_screen::screen_closing(host, screen);
        worldshaper_screen::screen_closing(host, screen);
        filter_screen::screen_closing(host, screen);
        wrench_wheel::screen_closing(host, screen);
    }

    fn screen_key_released(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::ScreenKeyReleasedPreEvent<'_>,
    ) -> Flow {
        wrench_wheel::screen_key_released(host, event)
    }

    /// `SandPaperItem.finishUsingItem`.
    fn use_item_finished(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
    ) {
        sandpaper::finished(host, event);
    }

    fn use_item_tick(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::LivingEntityUseItemTickEvent<'_>,
    ) {
        sandpaper::use_tick(host, event.stack, event.entity, event.duration);
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        filters::register_commands(commands);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let command = event.command;
        let line = match command.literals.get(1).map(String::as_str) {
            Some("filter") if command.literals[0] == "create_debug" => {
                filters::command(host, event)
            }
            _ => return Flow::Continue,
        };
        let _ = host.commands().feedback(Text::literal(line), false);
        Flow::Cancel
    }
}

/// The slot a debug command names: `hand`, `offhand` or an inventory slot (0 to 35), and
/// the stack there.
pub(crate) fn slot_stack(
    host: &dyn Host,
    player: PlayerRef,
    word: &str,
) -> Option<(Slot, Option<ItemStack>)> {
    match word {
        "hand" => Some((Slot::Hand(Hand::Main), held(host, player, Hand::Main))),
        "offhand" => Some((Slot::Hand(Hand::Off), held(host, player, Hand::Off))),
        n => {
            let i = n.parse::<u32>().ok().filter(|i| *i < 36)?;
            let stack = player
                .inventory_slots(host)
                .unwrap_or_default()
                .into_iter()
                .find(|(slot, _)| *slot == i)
                .map(|(_, s)| s);
            Some((Slot::Inventory(i), stack))
        }
    }
}

/// A place a player's stack is: a hand, or an inventory slot.
#[derive(Clone, Copy)]
pub(crate) enum Slot {
    Hand(Hand),
    Inventory(u32),
}

/// Puts `stack` (None empties it) in `slot`. False when the slot did not take it.
#[must_use]
pub(crate) fn set_slot(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    slot: Slot,
    stack: Option<ItemStack>,
) -> bool {
    match slot {
        Slot::Hand(hand) => set_held(host, player, hand, stack),
        Slot::Inventory(i) => player.set_inventory_slot(host, i, stack).is_ok(),
    }
}

/// How many of a player's inventory slots come before the off hand (`Inventory.items`' size). The
/// inventory view also lists the armour and the off hand (slots 36 to 40).
const ITEMS_SLOTS: u32 = 36;

/// The stacks `wanted` accepts in the order Create pays from them (`getChainsFromInventory`, the
/// track pavement pass): slots 0 to 35 but the selected one, then the selected slot, then the off hand.
pub(crate) fn payable(
    host: &dyn Host,
    player: PlayerRef,
    wanted: impl Fn(&ItemStack) -> bool,
) -> Vec<(Slot, ItemStack)> {
    let selected = player
        .selected_slot(host)
        .and_then(|s| u32::try_from(s).ok());
    let mut stacks: Vec<(Slot, ItemStack)> = player
        .inventory_slots(host)
        .unwrap_or_default()
        .into_iter()
        .filter(|(i, s)| *i < ITEMS_SLOTS && wanted(s))
        .map(|(i, s)| (Slot::Inventory(i), s))
        .collect();
    stacks.sort_by_key(|(slot, _)| matches!(slot, Slot::Inventory(i) if Some(*i) == selected));
    stacks.extend(
        held(host, player, Hand::Off)
            .filter(|s| wanted(s))
            .map(|s| (Slot::Hand(Hand::Off), s)),
    );
    stacks
}

/// Takes from each slot of `plan` (the stack as it is there, how many of it), all or nothing: a
/// slot the game refuses gets back what was taken, and None. Otherwise the stacks taken from, as
/// they were (`refund` gives them back).
pub(crate) fn debit(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    plan: Vec<(Slot, ItemStack, u32)>,
) -> Option<Vec<(Slot, ItemStack)>> {
    let mut taken = Vec::with_capacity(plan.len());
    for (slot, original, take) in plan {
        if !set_slot(host, player, slot, original.clone().shrink(take)) {
            refund(host, player, taken);
            return None;
        }
        taken.push((slot, original));
    }
    Some(taken)
}

/// Puts back the stacks a [`debit`] took from, the last taken first.
pub(crate) fn refund(host: &mut dyn ServerHost, player: PlayerRef, taken: Vec<(Slot, ItemStack)>) {
    for (slot, original) in taken.into_iter().rev() {
        if !set_slot(host, player, slot, Some(original)) {
            crate::create_log!("[create] a payment could not be given back");
        }
    }
}

/// `WrenchItem.wrenchInstaKillsMinecarts`: a minecart hit with a wrench in the main hand, outside
/// creative, takes 100 of the player's attack damage.
fn wrench_hits_minecart(host: &mut dyn ServerHost, event: &AttackEntityEvent<'_>) {
    if !event.kind.ends_with("minecart") {
        return;
    }
    let Some(player) = host.players().acting_player() else {
        return;
    };
    if creative(&*host, player) {
        return;
    }
    let wrench = host
        .living(player.entity())
        .and_then(|l| l.hand_item(&*host, Hand::Main))
        .is_some_and(|s| wrench::is_wrench_stack(&*host, Some(&s)));
    if !wrench {
        return;
    }
    let Some(cart) = u32::try_from(event.entity)
        .ok()
        .and_then(|id| host.entity(id))
    else {
        return;
    };
    let me = Some(player.entity());
    let _ = cart.hurt(host, "minecraft:player_attack", 100.0, me, me);
}

#[cfg(test)]
mod tooltip_tests {
    use super::tooltip_line_text;
    use crate::platform::Text;

    #[test]
    fn line_color_is_a_default_for_unstyled_text() {
        let mut child = Text::literal("child");
        child.style.color = Some("gold".to_owned());
        let line = Text::literal("parent").append(child.clone());
        let styled = tooltip_line_text(line.clone(), 0xFF56_3412);
        assert_eq!(styled.style.color.as_deref(), Some("#123456"));
        assert_eq!(styled.children, vec![child.clone()]);
        assert_eq!(tooltip_line_text(line.clone(), u32::MAX), line);
        assert_eq!(tooltip_line_text(child.clone(), 0xFF56_3412), child);
    }
}
