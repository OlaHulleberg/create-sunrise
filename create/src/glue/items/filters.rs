//! Filters (`FilterItemStack`, `create-engine`'s `filter`): what a filter slot's stack is, a
//! stack tested against it, a filter taken from a hand into a slot and given back
//! (`FilteringBehaviour.onShortInteract`), the filter items of broken blocks dropped
//! (`FilteringBehaviour.destroy`), and the list and attribute filters' menus opened from the
//! hand (`FilterItem.use`; `FilterMenu`, `AttributeFilterMenu`, clicked as `ghost_menu` rules,
//! drawn by `filter_screen`) with their settings (`FilterScreenPacket`) written back as they
//! close (`saveData`). The linked controller's menu (`LinkedControllerMenu`, drawn by
//! `controller_screen`) is kept here too, its twelve frequencies written back as it closes, and so
//! is the train schedule's (`ScheduleMenu`, drawn by `trains::schedule_screen`), whose two ghost
//! slots are clicked here and which writes nothing back itself. A
//! filter's settings are kept in the stack's custom data under Create's component names, its
//! list as `ItemContainerContents` (`Slot` and the stack's own NBT). `/create_debug filter` sets a filter in a slot or hand for tests, and
//! sets a package filter's address too (its screen is the stock glue's, `stock::package_filter`).
//!
//! The attributes that read a recipe book (`washable`, `hauntable`, `crushable`, `smeltable`,
//! `smokable`, `blastable`) ask processing's recipes.
//!
//! The item tags `in_tag` offers for a reference item (`ItemStack.getTags`) are the tags it is in
//! among those the server's data defines (`tags/item`, listed by a data reload listener).
//!
//! `fluid_container` and `has_fluid` know the buckets (the items the game gives a fluid
//! handler), `has_color` dyes, fireworks and colour-named items, and
//! `shulker_fill_level` a shulker box's `container`. `in_item_group` checks the creative
//! catalog the side last built, and names a tab by its title.
//!
//! `max_enchanted` reads each enchantment's maximum level from the server's data
//! (`enchantment/*.json`'s `max_level`, listed by a data reload listener), as the host answers
//! `Enchantment.getMaxLevel` on the client only.

use super::super::net;
use super::super::processing::recipes::{self, Recipes};
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::blueprint;
use super::filter_screen;
use super::{
    creative, custom, give_back, held, set_custom, set_held, set_slot, shrink_held, slot_stack,
};
use crate::glue::fluids::item_tanks::{self, Contents};
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::glue::owned::OwnedInventory as _;
use crate::glue::owned::OwnedPlace as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::HostTransaction as _;
use crate::platform::{
    ClientHost, CommandArgumentValue, CommandSource, Compound, CreativeModeTabs,
    CreativeTabPermissions, Hand, Host, HostBlockStates as _, HostSide, Identifier,
    InteractionResult, ItemPart, ItemStack, MenuContainer, MenuPickAllEvent, PlayerRef, ServerHost,
    SoundSource, Tag, Text, TooltipEvent, UseItemEvent, UseOnEvent,
};
use create_engine::filter::{
    self, ATTRIBUTES_KEY, Attribute, BLACKLIST_KEY, Empties, Filter, ITEMS_KEY, LIST_SLOTS,
    MODE_KEY, Mode, Passes, Probe, RESPECT_NBT_KEY, Spec,
};
use create_engine::ghost_menu;
use create_engine::tank::Fluid;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

thread_local! {
    static ITEM_GROUPS_DIRTY: Cell<bool> = const { Cell::new(true) };
}

/// `InItemGroupAttribute.appliesTo`'s `buildContents`: the catalog is built again after a data
/// load, where the probes read it (`built_creative_tabs`).
pub(super) fn refresh_item_groups(host: &mut dyn ServerHost) {
    if ITEM_GROUPS_DIRTY.get() && host.creative_tabs(CreativeTabPermissions::Normal).is_ok() {
        ITEM_GROUPS_DIRTY.set(false);
    }
}

pub(super) fn invalidate_item_groups() {
    ITEM_GROUPS_DIRTY.set(true);
}

/// The creative catalog this side last built.
fn item_groups(host: &dyn Host) -> Option<Arc<CreativeModeTabs>> {
    host.built_creative_tabs().ok().flatten()
}

/// `InItemGroupAttribute.tabContainsItem`.
fn tab_contains(
    host: &dyn Host,
    tab: &crate::platform::CreativeModeTabInfo,
    stack: &ItemStack,
) -> bool {
    tab.contains(host, stack) || tab.contains(host, &ItemStack::of(stack.item()))
}

fn flag(t: Option<&Tag>) -> bool {
    matches!(t, Some(Tag::Byte(b)) if *b != 0)
}

fn text(t: Option<&Tag>) -> Option<String> {
    match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        Some(Tag::Int(i)) => Some(i.to_string()),
        _ => None,
    }
}

/// Whether the stack has components of its own (`isComponentsPatchEmpty` negated).
fn has_components(stack: &ItemStack) -> bool {
    stack.components().is_some() || stack.damage_component().is_some()
}

/// The stack's components as one canonical text (`isSameItemSameComponents`): its patch and
/// damage, "" when it has neither.
pub(crate) fn components(stack: &ItemStack) -> String {
    match (stack.components(), stack.damage_component()) {
        (None, None) => String::new(),
        (patch, damage) => format!("{:?}|{damage:?}", patch.map(|p| p.as_nbt())),
    }
}

/// `PackageItem.getAddress`: "" when none.
pub(crate) fn address(stack: &ItemStack) -> String {
    text(custom(stack).get(&create_engine::package::ADDRESS_KEY.into())).unwrap_or_default()
}

/// The saved stacks of an `ItemContainerContents` list, each with its slot.
fn slots_of(items: &[Tag]) -> impl Iterator<Item = (usize, &Compound)> {
    items.iter().filter_map(|it| {
        let Tag::Compound(c) = it else { return None };
        let slot = match c.get(&"Slot".into()) {
            Some(Tag::Byte(b)) => *b as u8 as usize,
            Some(Tag::Int(i)) => *i as usize,
            _ => 0,
        };
        Some((slot, c))
    })
}

/// The stacks of an `ItemContainerContents` list, by slot.
fn decode_items(host: &dyn Host, tag: Option<&Tag>, size: usize) -> Vec<Option<ItemStack>> {
    let mut slots = vec![None; size];
    if let Some(Tag::List(items)) = tag {
        for (slot, c) in slots_of(items) {
            if let Some(cell) = slots.get_mut(slot) {
                *cell = ItemStack::from_nbt(host, c);
            }
        }
    }
    slots
}

/// The `ItemContainerContents` list of `slots`.
fn encode_items(host: &dyn Host, slots: &[Option<ItemStack>]) -> Tag {
    Tag::List(
        slots
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let mut c = s.as_ref()?.to_nbt(host)?;
                c.insert("Slot".into(), Tag::Byte(i as i8));
                Some(Tag::Compound(c))
            })
            .collect(),
    )
}

/// The custom data a filter's settings are (`FilterItem.getComponentTypes`).
pub(crate) const SETTINGS: [&str; 6] = [
    ITEMS_KEY,
    RESPECT_NBT_KEY,
    BLACKLIST_KEY,
    MODE_KEY,
    ATTRIBUTES_KEY,
    create_engine::package::ADDRESS_KEY,
];

/// What a filter slot's stack is (`FilterItemStack.of` reads it).
pub(crate) fn spec(host: &dyn Host, stack: &ItemStack) -> Spec {
    let item = stack.item().name(host);
    let typed = filter::FilterItem::of(&item).is_some() && has_components(stack);
    if !typed {
        let potion = crate::glue::logistics::items::potion_name(host, stack)
            .and_then(|n| create_engine::tank::potion_fluid(&n));
        let held = filter::Held::default();
        let components = components(stack);
        if potion.is_none() && held_fluid(host, &item).is_none() {
            ask_later((item.clone(), components.clone()), stack, &held);
        }
        return Spec {
            item,
            components,
            potion,
            held,
            ..Spec::default()
        };
    }
    let patch = stack.components().map(|p| p.as_nbt());
    settings(host, item, patch)
}

/// A filter item's settings, read from its component patch in place: a list in a list is not
/// copied at each step down.
fn settings(host: &dyn Host, item: String, patch: Option<&Compound>) -> Spec {
    let none = Compound::new();
    let c = match patch.and_then(|p| p.get(&"minecraft:custom_data".into())) {
        Some(Tag::Compound(c)) => c,
        _ => &none,
    };
    let mut list = [None; LIST_SLOTS];
    if let Some(Tag::List(items)) = c.get(&ITEMS_KEY.into()) {
        for (slot, saved) in slots_of(items) {
            if let Some(cell) = list.get_mut(slot) {
                *cell = Some(saved);
            }
        }
    }
    Spec {
        item,
        typed: true,
        list: list
            .into_iter()
            .flatten()
            .filter_map(|saved| spec_of_saved(host, saved))
            .collect(),
        respect_nbt: flag(c.get(&RESPECT_NBT_KEY.into())),
        blacklist: flag(c.get(&BLACKLIST_KEY.into())),
        mode: text(c.get(&MODE_KEY.into())),
        attributes: match c.get(&ATTRIBUTES_KEY.into()) {
            Some(Tag::List(l)) => Some(
                l.iter()
                    .filter_map(|e| {
                        let Tag::Compound(e) = e else { return None };
                        let Some(Tag::Compound(a)) = e.get(&"attribute".into()) else {
                            return None;
                        };
                        let kind = text(a.get(&"type".into()))?;
                        // An addon's no longer registered, as Create leaves out one it can't read.
                        let own = kind.starts_with("create:") || !kind.contains(':');
                        if !own && !crate::api::attributes::registered(&kind) {
                            return None;
                        }
                        let value = text(a.get(&"value".into()));
                        Some((kind, value, flag(e.get(&"inverted".into()))))
                    })
                    .collect(),
            ),
            _ => None,
        },
        address: text(c.get(&create_engine::package::ADDRESS_KEY.into())).unwrap_or_default(),
        ..Spec::default()
    }
}

/// [`spec`] of a stack in a list, as it is saved there.
fn spec_of_saved(host: &dyn Host, saved: &Compound) -> Option<Spec> {
    if let Some(Tag::String(id)) = saved.get(&"id".into())
        && let Some(Tag::Compound(patch)) = saved.get(&"components".into())
        && !patch.is_empty()
    {
        let id = id.to_string_lossy();
        if filter::FilterItem::of(&id).is_some() {
            return Some(settings(host, id, Some(patch)));
        }
    }
    ItemStack::from_nbt(host, saved).map(|s| spec(host, &s))
}

/// An attribute filter that passes what is in the item tag `tag`.
pub(super) fn tag_filter(host: &dyn Host, tag: &str) -> Option<ItemStack> {
    let mut stack = crate::glue::packages::body::new_stack(host, filter::ATTRIBUTE_FILTER, 1)?;
    let test = ("create:in_tag".to_owned(), Some(tag.to_owned()), false);
    write_attributes(&mut stack, Mode::WhitelistDisj, &[test]);
    Some(stack)
}

/// A list filter that passes `stacks`, with their data where `exact`.
pub(super) fn list_filter(
    host: &dyn Host,
    stacks: Vec<ItemStack>,
    exact: bool,
) -> Option<ItemStack> {
    let mut stack = crate::glue::packages::body::new_stack(host, filter::FILTER, 1)?;
    let slots: Vec<Option<ItemStack>> = stacks.into_iter().map(Some).collect();
    let mut entries = vec![(ITEMS_KEY, Some(encode_items(host, &slots)))];
    if exact {
        entries.push((RESPECT_NBT_KEY, Some(Tag::Byte(1))));
    }
    set_custom(&mut stack, &entries);
    Some(stack)
}

/// `FilterItem.getFilterItems`: what an allow list or a filter of one tag stands for, to be shown
/// in turn; empty for any other. At most `most` of a tag's.
pub(super) fn stands_for(host: &dyn Host, stack: &ItemStack, most: usize) -> Vec<ItemStack> {
    let s = spec(host, stack);
    match filter::FilterItem::of(&s.item) {
        Some(filter::FilterItem::List) if !s.blacklist => {
            let c = custom(stack);
            let items = decode_items(host, c.get(&ITEMS_KEY.into()), LIST_SLOTS);
            items.into_iter().flatten().collect()
        }
        Some(filter::FilterItem::Attribute) => {
            let one = s.mode.as_deref().and_then(Mode::parse).unwrap_or_default();
            let Some([(kind, Some(tag), _)]) = s.attributes.as_deref() else {
                return Vec::new();
            };
            if one != Mode::WhitelistDisj || kind.trim_start_matches("create:") != "in_tag" {
                return Vec::new();
            }
            items_of_tag(host, tag, most)
        }
        _ => Vec::new(),
    }
}

fn items_of_tag(host: &dyn Host, tag: &str, most: usize) -> Vec<ItemStack> {
    let key = Identifier::parse(tag.trim_start_matches('#'))
        .ok()
        .and_then(|id| host.tags().key(&id));
    let Some(key) = key else {
        return Vec::new();
    };
    let tags = host.tags();
    host.item_keys()
        .into_iter()
        .filter(|k| tags.is_in_tag(*k, key.typed()) == Some(true))
        .take(most)
        .map(ItemStack::of)
        .collect()
}

/// `FilterItemStack.of` on a copy of `stack` (a filter item one of it): the compiled filter,
/// keeping the stack for its save and its return.
pub(crate) fn filter_of(host: &dyn Host, stack: &ItemStack) -> Filter {
    let mut s = stack.clone();
    if filter::FilterItem::of(&s.item().name(host)).is_some() {
        let _ = s.set_count(1);
    }
    Filter::compile(&spec(host, &s)).with_source(Arc::new(s))
}

/// The filter a belt item's name stands for (`logistics::items::key_of`), as an older version
/// saved a smart pipe's.
pub(crate) fn filter_named(host: &dyn Host, item: &str) -> Option<Filter> {
    let stack = crate::glue::logistics::items::stack_of(host, item, 1)?;
    Some(filter_of(host, &stack))
}

/// The stack a filter came from (its item alone for one saved before filter items).
pub(crate) fn filter_stack(host: &dyn Host, f: &Filter) -> Option<ItemStack> {
    if let Some(s) = f.source::<ItemStack>() {
        return Some(s.clone());
    }
    let id = match &f.kind {
        filter::Kind::Item { item, .. } => item.to_string(),
        _ => filter::FILTER.to_owned(),
    };
    let key = host.item_key(&Identifier::parse(&id).ok()?)?;
    Some(ItemStack::of(key))
}

/// A filter as saved: the stack's NBT.
pub(crate) fn filter_to_nbt(host: &dyn Host, f: &Filter) -> Option<Tag> {
    Some(Tag::Compound(filter_stack(host, f)?.to_nbt(host)?))
}

/// [`filter_to_nbt`] without the game at hand.
pub(crate) fn filter_nbt(f: &Filter) -> Compound {
    match f.source::<ItemStack>() {
        Some(stack) => super::stack_nbt(stack, f.id()),
        None => Compound::from([
            ("id".into(), Tag::String(f.id().into())),
            ("count".into(), Tag::Int(1)),
        ]),
    }
}

/// What `filter_to_nbt` wrote, or an item id saved before filter items.
pub(crate) fn filter_from_nbt(host: &dyn Host, tag: &Tag) -> Option<Filter> {
    match tag {
        Tag::String(s) => {
            let item = s.to_string_lossy();
            (!item.is_empty()).then(|| Filter::item(&item))
        }
        Tag::Compound(c) => ItemStack::from_nbt(host, c).map(|s| filter_of(host, &s)),
        _ => None,
    }
}

/// The value of component `id` the stack has: its own, else its item's default.
pub(crate) fn component(host: &dyn Host, stack: &ItemStack, id: &str) -> Option<Tag> {
    if let Some(patch) = stack.components().map(|c| c.as_nbt()) {
        if patch.contains_key(&format!("!{id}").as_str().into()) {
            return None;
        }
        if let Some(t) = patch.get(&id.into()) {
            return Some(t.clone());
        }
    }
    host.item_default_component(stack.item(), id)
}

/// `FLUID_CONTAINER`: the item has a fluid handler (`Capabilities.FluidHandler.ITEM`): the
/// buckets, empty or of a fluid.
fn fluid_container(host: &dyn Host, id: &str) -> bool {
    id == "minecraft:bucket" || held_fluid(host, id).is_some() || item_tanks::has_handler(id)
}

/// The fluid in bucket `id` (its `Capabilities.FluidHandler.ITEM`): what the game says, else one
/// of a fluid that names the bucket as its own.
pub(crate) fn held_fluid(host: &dyn Host, id: &str) -> Option<Fluid> {
    let game = || {
        let states = host.block_states();
        let bucket = host.item_key(&Identifier::parse(id).ok()?)?;
        let fluid = bucket.bucket_fluid(&states)?.name(host);
        crate::glue::fluids::handler::learn(host, &fluid);
        Fluid::of_registry_id(&fluid)
    };
    game().or_else(|| Fluid::of_bucket(id))
}

/// An item and its components, as a [`Spec`] has them.
type Asked = (String, String);

/// Items in filters whose own fluid handler is still to be asked: that takes the server.
static TO_ASK: Mutex<Vec<(Asked, filter::Held, ItemStack)>> = Mutex::new(Vec::new());
/// What the items asked so far hold, for a filter made anew each time it is tested.
static ANSWERS: Mutex<BTreeMap<Asked, Contents>> = Mutex::new(BTreeMap::new());

thread_local! {
    /// An item whose fluids a filter reads was not asked yet, so what the filter says is not known.
    static UNSURE: Cell<bool> = const { Cell::new(false) };
}

fn answers() -> std::sync::MutexGuard<'static, BTreeMap<Asked, Contents>> {
    ANSWERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Asks the items again: another world, or its recipes were reloaded.
pub(crate) fn forget_answers() {
    answers().clear();
}

fn ask_later(asked: Asked, stack: &ItemStack, held: &filter::Held) {
    if let Some(known) = answers().get(&asked) {
        return held.tell(known.drained);
    }
    let mut list = TO_ASK.lock().unwrap_or_else(PoisonError::into_inner);
    // A client compiles filters too, with no server to ask for them.
    if list.len() >= 256 {
        list.retain(|(_, held, _)| held.wanted());
    }
    list.push((asked, held.clone(), stack.clone()));
}

/// `FilterItemStack.resolveFluid` for the filters made since the last call: what their items'
/// fluid handlers (`Capabilities.FluidHandler.ITEM`) give.
pub(crate) fn ask_items(host: &mut dyn ServerHost) {
    let next = || TO_ASK.lock().unwrap_or_else(PoisonError::into_inner).pop();
    while let Some((asked, held, stack)) = next() {
        held.tell(contents_of(host, asked, &stack).drained);
    }
}

/// What `stack`'s own fluid handler told, asked now if it wasn't before.
fn contents_of(host: &mut dyn ServerHost, asked: Asked, stack: &ItemStack) -> Contents {
    if let Some(known) = answers().get(&asked) {
        return known.clone();
    }
    let told = item_tanks::contents(host, stack);
    let mut known = answers();
    if known.len() >= 256 {
        known.clear();
    }
    known.insert(asked, told.clone());
    told
}

/// Asks another mod's fluid item what it holds, where a filter's answer about it can't wait a tick
/// ([`passes`]).
pub(crate) fn ask_about(host: &mut dyn ServerHost, stack: &ItemStack) {
    let id = stack.item().name(&*host);
    if item_tanks::has_handler(&id) && held_fluid(&*host, &id).is_none() {
        contents_of(host, (id, components(stack)), stack);
    }
}

/// [`ask_about`] an item as a belt names it.
pub(crate) fn ask_about_item(host: &mut dyn ServerHost, item: &str) {
    if item_tanks::has_handler(create_engine::arm::item_id(item))
        && let Some(stack) = crate::glue::logistics::items::stack_of(&*host, item, 1)
    {
        ask_about(host, &stack);
    }
}

/// [`passes`] on the server, any item asked at once.
pub(crate) fn passes_on(
    host: &mut dyn ServerHost,
    filter: Option<&Filter>,
    stack: &ItemStack,
) -> bool {
    if filter.is_some() {
        ask_about(host, stack);
    }
    passes(&*host, filter, stack)
}

/// The fluids in the tanks of another mod's item, from what it told. One not asked yet is asked
/// with the next level tick, and what the filter says until then is no ([`passes`]).
fn other_tanks(host: &dyn Host, stack: &ItemStack, id: &str) -> Vec<Fluid> {
    if !item_tanks::has_handler(id) {
        return Vec::new();
    }
    if let Some(fluid) = held_fluid(host, id) {
        return vec![fluid];
    }
    let asked = (id.to_owned(), components(stack));
    if let Some(known) = answers().get(&asked) {
        return known.tanks.clone();
    }
    UNSURE.set(true);
    ask_later(asked, stack, &filter::Held::default());
    Vec::new()
}

/// What `test` says of a stack; no while an item it reads is not asked yet.
fn known(test: impl FnOnce() -> bool) -> bool {
    let before = UNSURE.replace(false);
    let passed = test();
    let unsure = UNSURE.replace(before);
    passed && !unsure
}

/// `DyeColor.byFireworkColor`'s colours: the colour each dye gives a firework star, a vanilla fact
/// the game shows; as arismoko/horizon (MIT) has them (`THIRD_PARTY_NOTICES.md`).
const FIREWORK_COLORS: [(&str, i32); 16] = [
    ("white", 0xF0F0F0),
    ("orange", 0xEB8844),
    ("magenta", 0xC354CD),
    ("light_blue", 0x6689D3),
    ("yellow", 0xDECF2A),
    ("lime", 0x41CD34),
    ("pink", 0xD88198),
    ("gray", 0x434343),
    ("light_gray", 0xABABAB),
    ("cyan", 0x287697),
    ("purple", 0x7B2FBE),
    ("blue", 0x253192),
    ("brown", 0x51301A),
    ("green", 0x3B511A),
    ("red", 0xB3312C),
    ("black", 0x1E1B1B),
];

/// `ColorAttribute.findMatchingDyeColors`: a dye's colour (`DyeColor.getColor`: a vanilla dye,
/// `minecraft:<colour>_dye`); else a firework's explosions' colours and fade colours, and the
/// colours the item's id starts with (`red_wool`).
fn colors_of(host: &dyn Host, stack: &ItemStack, id: &str) -> Vec<String> {
    let path = id.split_once(':').map_or(id, |s| s.1);
    for (c, _) in FIREWORK_COLORS {
        if id == format!("minecraft:{c}_dye") {
            return vec![c.to_owned()];
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut add = |c: &str| {
        if !out.iter().any(|o| o == c) {
            out.push(c.to_owned());
        }
    };
    if (id == "minecraft:firework_rocket" || id == "minecraft:firework_star")
        && let Some(Tag::Compound(f)) = component(host, stack, "minecraft:fireworks")
        && let Some(Tag::List(explosions)) = f.get(&"explosions".into())
    {
        for e in explosions {
            let Tag::Compound(e) = e else { continue };
            for key in ["colors", "fade_colors"] {
                let rgbs: Vec<i32> = match e.get(&key.into()) {
                    Some(Tag::IntArray(v)) => v.clone(),
                    Some(Tag::List(l)) => l
                        .iter()
                        .filter_map(|t| match t {
                            Tag::Int(i) => Some(*i),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                for rgb in rgbs {
                    if let Some((c, _)) = FIREWORK_COLORS.iter().find(|(_, f)| *f == rgb) {
                        add(c);
                    }
                }
            }
        }
    }
    for (c, _) in FIREWORK_COLORS {
        if path.starts_with(&format!("{c}_")) {
            add(c);
        }
    }
    out
}

/// The filled slots of the box `stack` (`minecraft:container`), each with its stack; None for one
/// that can't be read.
pub(crate) fn box_slots(host: &dyn Host, stack: &ItemStack) -> Vec<(i32, Option<ItemStack>)> {
    let Some(Tag::List(slots)) = component(host, stack, "minecraft:container") else {
        return Vec::new();
    };
    let mut filled = Vec::new();
    for t in slots {
        let Tag::Compound(c) = t else { continue };
        let slot = match c.get(&"slot".into()) {
            Some(Tag::Int(i)) => *i,
            Some(Tag::Byte(b)) => i32::from(*b),
            _ => continue,
        };
        let item = match c.get(&"item".into()) {
            Some(Tag::Compound(i)) => ItemStack::from_nbt(host, i),
            _ => None,
        };
        filled.push((slot, item));
    }
    filled
}

/// `ShulkerLevels.canApply`'s count for a shulker box: none for another item or one with a loot
/// table, else its container's slots (`getSlots`, to its last stack), `i32::MAX` for 27 full
/// stacks.
fn shulker_level(host: &dyn Host, stack: &ItemStack, id: &str) -> Option<i32> {
    if !id.ends_with("shulker_box") {
        return None;
    }
    if component(host, stack, "minecraft:container_loot").is_some() {
        return None;
    }
    let filled = box_slots(host, stack);
    let size = filled.iter().map(|(s, _)| s + 1).max().unwrap_or(0);
    if size < 27 {
        return Some(size);
    }
    let full = (0..27).all(|i| {
        filled.iter().any(|(s, st)| {
            *s == i
                && st.as_ref().is_some_and(|st| {
                    st.count() == crate::glue::logistics::items::max_stack(host, st)
                })
        })
    });
    Some(if full { i32::MAX } else { size })
}

fn shulker_level_holds(level: &str, size: i32) -> bool {
    match level {
        "empty" => size == 0,
        "partial" => size > 0 && size < i32::MAX,
        _ => size == i32::MAX,
    }
}

/// The enchantments and their levels in an `enchantments` component.
fn enchantment_levels(tag: Option<Tag>) -> Vec<(String, i32)> {
    let Some(Tag::Compound(c)) = tag else {
        return Vec::new();
    };
    let map = match c.get(&"levels".into()) {
        Some(Tag::Compound(l)) => l.clone(),
        _ => c,
    };
    map.iter()
        .filter_map(|(k, v)| {
            let level = match v {
                Tag::Int(i) => *i,
                Tag::Byte(b) => i32::from(*b),
                Tag::Short(s) => i32::from(*s),
                _ => return None,
            };
            Some((k.to_string_lossy(), level))
        })
        .collect()
}

/// `ItemStack.isEnchanted`.
pub(crate) fn enchanted(host: &dyn Host, stack: &ItemStack) -> bool {
    !enchantment_ids(component(host, stack, "minecraft:enchantments")).is_empty()
}

/// The enchantment ids of an `ItemEnchantments` component (`{levels: {..}}` or the map).
fn enchantment_ids(tag: Option<Tag>) -> Vec<String> {
    let Some(Tag::Compound(c)) = tag else {
        return Vec::new();
    };
    let map = match c.get(&"levels".into()) {
        Some(Tag::Compound(l)) => l.clone(),
        _ => c,
    };
    map.keys().map(|k| k.to_string_lossy()).collect()
}

/// The plain text of a `custom_name` component.
pub(crate) fn plain_name(tag: Option<Tag>) -> Option<String> {
    match tag? {
        Tag::String(s) => Some(s.to_string_lossy()),
        Tag::Compound(c) => text(c.get(&"text".into())),
        _ => None,
    }
}

/// A stack as a filter sees it.
pub(crate) struct Looked<'a> {
    pub(crate) host: &'a dyn Host,
    pub(crate) stack: &'a ItemStack,
    /// The stack's item id.
    pub(crate) id: String,
}

impl<'a> Looked<'a> {
    pub(crate) fn new(host: &'a dyn Host, stack: &'a ItemStack) -> Looked<'a> {
        Looked {
            host,
            stack,
            id: stack.item().name(host),
        }
    }
}

impl Probe for Looked<'_> {
    fn item(&self) -> &str {
        &self.id
    }
    fn components(&self) -> String {
        components(self.stack)
    }
    fn address(&self) -> String {
        address(self.stack)
    }
    fn knows(&self, a: &Attribute) -> bool {
        match a {
            Attribute::Addon(id, _) => crate::api::attributes::registered(id),
            _ => true,
        }
    }
    /// The item facts an attribute reads (`AllItemAttributeTypes`' singletons and the valued
    /// ones on the stack).
    fn attribute(&self, a: &Attribute) -> bool {
        let (host, stack) = (self.host, self.stack);
        let item = stack.item();
        let max_damage = host.max_damage(item).unwrap_or(0);
        let written = || match component(host, stack, "minecraft:written_book_content") {
            Some(Tag::Compound(c)) => Some(c),
            _ => None,
        };
        match a {
            Attribute::Placeable => host.item_block(item).is_some(),
            Attribute::Consumable => component(host, stack, "minecraft:food").is_some(),
            Attribute::Enchanted => enchanted(host, stack),
            Attribute::Renamed => stack
                .components()
                .is_some_and(|c| c.as_nbt().contains_key(&"minecraft:custom_name".into())),
            Attribute::Damaged => max_damage > 0 && stack.damage() > 0,
            Attribute::BadlyDamaged => filter::badly_damaged(stack.damage(), max_damage),
            Attribute::NotStackable => filter::not_stackable(
                crate::glue::logistics::items::max_stack(host, stack),
                max_damage,
                stack.damage(),
            ),
            Attribute::Equipable => match component(host, stack, "minecraft:equippable") {
                Some(Tag::Compound(c)) => {
                    text(c.get(&"slot".into())).is_some_and(|s| s != "mainhand" && s != "offhand")
                }
                _ => false,
            },
            Attribute::FurnaceFuel => host.item_burn_time(item).is_some_and(|t| t > 0),
            Attribute::Compostable => host.item_compost_chance(item).is_some(),
            Attribute::InTag(tag) => Identifier::parse(tag)
                .ok()
                .and_then(|id| host.tags().key(&id))
                .and_then(|k| host.tags().is_in_tag(item, k.typed()))
                .unwrap_or(false),
            Attribute::InItemGroup(group) => item_groups(host).is_some_and(|tabs| {
                tabs.tab(group)
                    .is_some_and(|tab| tab_contains(host, tab, stack))
            }),
            Attribute::AddedBy(m) => self.id.split_once(':').map_or("minecraft", |s| s.0) == m,
            // `getEnchantmentsForCrafting`: a book's stored ones.
            Attribute::HasEnchant(e) => {
                let which = if self.id == "minecraft:enchanted_book" {
                    "minecraft:stored_enchantments"
                } else {
                    "minecraft:enchantments"
                };
                enchantment_ids(component(host, stack, which)).contains(e)
            }
            Attribute::HasName(n) => {
                plain_name(component(host, stack, "minecraft:custom_name")).as_deref()
                    == Some(n.as_str())
            }
            Attribute::BookAuthor(author) => {
                written()
                    .and_then(|w| text(w.get(&"author".into())))
                    .unwrap_or_default()
                    == *author
            }
            Attribute::BookCopy(g) => {
                let generation = written().map_or(-1, |w| match w.get(&"generation".into()) {
                    Some(Tag::Int(i)) => *i,
                    _ => 0,
                });
                generation == *g
            }
            // The attributes that read a recipe book: processing's recipes (none read yet, or
            // off the server thread: false).
            Attribute::Washable => recipe(&self.id, |r| &r.splashing),
            Attribute::Hauntable => recipe(&self.id, |r| &r.haunting),
            Attribute::Crushable => {
                recipe(&self.id, |r| &r.crushing) || recipe(&self.id, |r| &r.milling)
            }
            Attribute::Smeltable => recipe(&self.id, |r| &r.smelting),
            Attribute::Smokable => recipe(&self.id, |r| &r.smoking),
            Attribute::Blastable => recipe(&self.id, |r| &r.blasting),
            Attribute::FluidContainer => fluid_container(self.host, &self.id),
            Attribute::HasFluid(f) => {
                held_fluid(host, &self.id).is_some_and(|h| h.id() == f)
                    || other_tanks(host, stack, &self.id)
                        .iter()
                        .any(|h| h.id() == f)
            }
            Attribute::Addon(id, value) => {
                crate::api::attributes::applies(host, stack, id, value.as_deref())
            }
            Attribute::HasColor(c) => colors_of(host, stack, &self.id).contains(c),
            Attribute::ShulkerFillLevel(l) => shulker_level(host, stack, &self.id)
                .is_some_and(|size| shulker_level_holds(l, size)),
            // `maxEnchanted`: an enchantment (`getTagEnchantments`) at its maximum level or past it.
            Attribute::MaxEnchanted => {
                let max = ENCHANTMENT_MAX
                    .lock()
                    .map(|m| m.clone())
                    .unwrap_or_default();
                enchantment_levels(component(host, stack, "minecraft:enchantments"))
                    .iter()
                    .any(|(id, level)| max.get(id).is_some_and(|m| *m <= *level))
            }
        }
    }
}

/// Whether a recipe of the book `pick` takes `item` alone (`RecipeManager.getRecipeFor` with
/// the item's single-slot input, read from Create's recipe store).
fn recipe(item: &str, pick: fn(&Recipes) -> &create_engine::processing::Book) -> bool {
    recipes::with(|r| pick(r).find_single(item).is_some()) == Some(true)
}

/// `FilteringBehaviour.test(stack)`: anything with no filter.
pub(crate) fn passes(host: &dyn Host, filter: Option<&Filter>, stack: &ItemStack) -> bool {
    filter.is_none_or(|f| known(|| f.test(&Looked::new(host, stack))))
}

/// The same for an item as a belt names it (`logistics::items::key_of`: a plain id, or one
/// with its components).
pub(crate) fn passes_item(host: &dyn Host, filter: Option<&Filter>, item: &str) -> bool {
    let Some(f) = filter else {
        return true;
    };
    // A stack with components is tested as itself.
    if item.contains(['#', '|']) {
        return match crate::glue::logistics::items::stack_of(host, item, 1) {
            Some(stack) => passes(host, filter, &stack),
            None => f.test(item),
        };
    }
    // A plain item filter needs no stack.
    if matches!(f.kind, filter::Kind::Item { .. }) {
        return f.test(item);
    }
    let Some(stack) = Identifier::parse(item)
        .ok()
        .and_then(|id| host.item_key(&id))
        .map(ItemStack::of)
    else {
        return f.test(item);
    };
    known(|| f.test(&Looked::new(host, &stack)))
}

/// `GenericItemEmptying` for the filters' items, from the recipes in force and the game.
struct Emptied<'a>(&'a dyn Host);

impl Empties for Emptied<'_> {
    fn fluid(&self, item: &str) -> Option<Fluid> {
        recipes::with(|r| {
            let (_, e) = r.emptying.iter().find(|(i, _)| i == item)?;
            Some(e.fluid)
        })
        .flatten()
        .or_else(|| held_fluid(self.0, item))
    }
    fn recipes(&self) -> Option<u64> {
        recipes::version()
    }
}

/// `FilteringBehaviour.test(fluidStack)`: any fluid with no filter.
pub(crate) fn passes_fluid(host: &dyn Host, filter: Option<&Filter>, fluid: Fluid) -> bool {
    filter.is_none_or(|f| f.test_fluid(fluid, &Emptied(host)))
}

/// A detector's filter with the host to read attributes.
pub(crate) struct Detector<'a> {
    pub(crate) host: &'a dyn Host,
    pub(crate) filter: Option<&'a Filter>,
}

impl Passes for Detector<'_> {
    fn filtered(&self) -> bool {
        self.filter.is_some()
    }
    fn item(&self, item: &str) -> bool {
        passes_item(self.host, self.filter, item)
    }
    fn fluid(&self, fluid: Fluid) -> bool {
        passes_fluid(self.host, self.filter, fluid)
    }
}

/// `FilteringBehaviour.onShortInteract` once it may: `set` puts the stack in `hand` (None: empty)
/// in the slot at `pos` and says what it held. A filter item leaves the hand outside creative; the
/// one the slot held goes back first, so not where the new one was, unless the two are alike.
/// False when the hand refused the filter item's removal: the click then does nothing.
pub(crate) fn swap_filter(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    hand: Hand,
    pos: [i32; 3],
    set: impl FnOnce(&mut ServerLevel<'_>, Option<Filter>) -> Option<Filter>,
) -> bool {
    let stack = held(&*lv.host, player, hand);
    let filter = stack.as_ref().map(|s| filter_of(&*lv.host, s));
    let taken = stack.filter(|_| {
        filter.as_ref().is_some_and(Filter::is_filter_item) && !creative(&*lv.host, player)
    });
    if taken.is_some() && !shrink_held(lv.host, player, hand, 1) {
        return false;
    }
    let old = set(lv, filter);
    // The hand is full while the old one looks for its place.
    let full = old.as_ref().is_some_and(Filter::is_filter_item)
        && taken
            .filter(|s| s.count() == 1)
            .is_some_and(|s| set_held(lv.host, player, hand, Some(s)));
    return_filter(lv, player, pos, old);
    if full && !shrink_held(lv.host, player, hand, 1) {
        crate::create_log!("[create] a filter set by hand stayed in the hand");
    }
    true
}

/// The filter the slot held before, given back when it was a filter item (in creative only
/// when the inventory has none like it), and the frame sound.
fn return_filter(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3], old: Option<Filter>) {
    if let Some(stack) = old
        .filter(Filter::is_filter_item)
        .and_then(|f| filter_stack(&*lv.host, &f))
    {
        let has = player
            .inventory_slots(&*lv.host)
            .unwrap_or_default()
            .iter()
            .any(|(_, s)| s.is_stackable_with(&stack));
        if !creative(&*lv.host, player) || !has {
            give_back(lv.host, player, stack);
        }
    }
    let center = pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        "minecraft:entity.item_frame.add_item",
        center,
        SoundSource::Blocks,
        0.25,
        0.1,
        None,
    );
}

/// `AllSoundEvents.DENY.playOnServer` where `player` stands, as a filter slot or a paste refuses.
pub(crate) fn deny(lv: &mut ServerLevel<'_>, player: PlayerRef) {
    if let Some(at) = player.entity().position(&*lv.host) {
        let at = at.map(|v| v.floor() + 0.5);
        let entry = &create_engine::sound::DENY;
        crate::glue::processing::play_entry(
            &mut *lv.host,
            lv.level,
            at,
            SoundSource::Players,
            entry,
            1.0,
            1.0,
        );
    }
}

/// What was set in a slot of the block gone from `pos` drops if it is a filter item, as
/// [`level_tick`] drops them.
pub(crate) fn drop_filter(dim: usize, pos: [i32; 3], filter: Option<Filter>) {
    if let Some(f) = filter.filter(Filter::is_filter_item) {
        with_world(|w| w.dims[dim].dropped_filters.push((pos, f)));
    }
}

/// `FilteringBehaviour.destroy`: filter items of broken blocks drop at their centre.
pub(crate) fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let dropped = with_world(|w| {
        let d = &mut w.dims[dim];
        if d.dropped_filters.is_empty() && d.detectors.dropped.is_empty() {
            return Vec::new();
        }
        let mut v = std::mem::take(&mut d.dropped_filters);
        v.append(&mut d.detectors.dropped);
        v
    })
    .unwrap_or_default();
    let any = !dropped.is_empty();
    for (pos, f) in dropped {
        let at = pos.map(|v| f64::from(v) + 0.5);
        if let Some(stack) = filter_stack(&*lv.host, &f) {
            let _ = lv.level.spawn_item_with_motion(
                &mut *lv.host,
                at[0],
                at[1],
                at[2],
                stack,
                [0.0; 3],
                10,
            );
        }
    }
    any
}

pub(super) fn register_commands(commands: &mut Vec<crate::platform::Command>) {
    // The filters' screens: a list (allow or deny, respecting components), attributes (any,
    // all or none of them) or a package address on the filter in a slot or hand.
    commands.push(crate::platform::Command::op(
        "create_debug filter <args:text>",
        2,
    ));
}

/// `create_debug filter <slot> list <allow|deny> [nbt] <item>...`,
/// `... attribute <any|all|none> <[!]type[=value]>...`, `... address <text>`.
pub(super) fn command(host: &mut dyn ServerHost, event: &CommandCall<'_>) -> String {
    const USAGE: &str = "usage: create_debug filter <hand|offhand|slot> list <allow|deny> [nbt] \
                         <item>... | attribute <any|all|none> <[!]attribute[=value]>... | address <text>";
    let CommandSource::Player { player, .. } = event.source else {
        return "filter: only a player holds a filter".into();
    };
    let player = *player;
    let rest = match event.command.argument("args") {
        Some(CommandArgumentValue::String(s)) => s.clone(),
        _ => return USAGE.into(),
    };
    let words: Vec<&str> = rest.split_whitespace().collect();
    let (Some(slot), Some(kind)) = (words.first(), words.get(1)) else {
        return USAGE.into();
    };
    let args = &words[2.min(words.len())..];
    let Some((at, stack)) = slot_stack(&*host, player, slot) else {
        return USAGE.into();
    };
    let Some(mut stack) = stack else {
        return format!("filter: nothing in {slot}");
    };
    let want = match *kind {
        "list" => filter::FILTER,
        "attribute" => filter::ATTRIBUTE_FILTER,
        "address" => filter::PACKAGE_FILTER,
        _ => return USAGE.into(),
    };
    let id = stack.item().name(&*host);
    if id != want {
        return format!("filter: {slot} holds {id}, not {want}");
    }
    let line = match *kind {
        "list" => {
            let deny = match args.first() {
                Some(&"allow") => false,
                Some(&"deny") => true,
                _ => return USAGE.into(),
            };
            let nbt = args.get(1) == Some(&"nbt");
            let mut items = Vec::new();
            for i in &args[if nbt { 2 } else { 1 }.min(args.len())..] {
                let id = if i.contains(':') {
                    (*i).to_owned()
                } else {
                    format!("minecraft:{i}")
                };
                let Some(key) = Identifier::parse(&id)
                    .ok()
                    .and_then(|id| host.item_key(&id))
                else {
                    return format!("filter: no item {id}");
                };
                items.push(Some(ItemStack::of(key)));
            }
            if items.len() > LIST_SLOTS {
                return format!("filter: at most {LIST_SLOTS} items");
            }
            let list = encode_items(&*host, &items);
            set_custom(
                &mut stack,
                &[
                    (ITEMS_KEY, Some(list)),
                    (RESPECT_NBT_KEY, Some(Tag::Byte(i8::from(nbt)))),
                    (BLACKLIST_KEY, Some(Tag::Byte(i8::from(deny)))),
                ],
            );
            format!(
                "filter: {} list of {} items{}",
                if deny { "deny" } else { "allow" },
                items.len(),
                if nbt { ", respecting components" } else { "" }
            )
        }
        "attribute" => {
            let mode = match args.first() {
                Some(&"any") => Mode::WhitelistDisj,
                Some(&"all") => Mode::WhitelistConj,
                Some(&"none") => Mode::Blacklist,
                _ => return USAGE.into(),
            };
            let mut tests = Vec::new();
            for a in &args[1.min(args.len())..] {
                let (inverted, a) = match a.strip_prefix('!') {
                    Some(a) => (true, a),
                    None => (false, *a),
                };
                let (kind, value) = match a.split_once('=') {
                    Some((k, v)) => (k, Some(v)),
                    None => (a, None),
                };
                match Attribute::parse(kind, value) {
                    Ok(at) => tests.push((at, inverted)),
                    Err(filter::Refused::Unknown(n)) => return format!("filter: {n}?"),
                }
            }
            set_attributes(&mut stack, mode, &tests);
            format!("filter: {} of {} attributes", mode.name(), tests.len())
        }
        _ => {
            let address = args.join(" ");
            let value = (!address.is_empty()).then(|| Tag::String(address.as_str().into()));
            set_custom(&mut stack, &[(create_engine::package::ADDRESS_KEY, value)]);
            format!("filter: address \"{address}\"")
        }
    };
    if !set_slot(host, player, at, Some(stack)) {
        return "filter: the slot did not take it".into();
    }
    line
}

/// An attribute filter's mode and attributes (`ItemAttributeEntry`'s codec:
/// `{attribute: {type, value}, inverted}`).
fn set_attributes(stack: &mut ItemStack, mode: Mode, tests: &[(Attribute, bool)]) {
    let raw: Vec<(String, Option<String>, bool)> = tests
        .iter()
        .map(|(a, inverted)| (a.id(), a.value(), *inverted))
        .collect();
    write_attributes(stack, mode, &raw);
}

/// `set_attributes` of saved type ids and values (a `book_copy`'s generation an int).
fn write_attributes(stack: &mut ItemStack, mode: Mode, tests: &[(String, Option<String>, bool)]) {
    let list = tests
        .iter()
        .map(|(kind, value, inverted)| {
            let mut attribute = Compound::new();
            attribute.insert("type".into(), Tag::String(kind.as_str().into()));
            if let Some(v) = value {
                let v = match (kind.as_str(), v.parse::<i32>()) {
                    ("create:book_copy", Ok(g)) => Tag::Int(g),
                    _ => Tag::String(v.as_str().into()),
                };
                attribute.insert("value".into(), v);
            }
            let mut e = Compound::new();
            e.insert("attribute".into(), Tag::Compound(attribute));
            e.insert("inverted".into(), Tag::Byte(i8::from(*inverted)));
            Tag::Compound(e)
        })
        .collect();
    set_custom(
        stack,
        &[
            (MODE_KEY, Some(Tag::String(mode.name().into()))),
            (ATTRIBUTES_KEY, Some(Tag::List(list))),
        ],
    );
}

// ---------------------------------------------------------------------------------------------
// The screens (`FilterItem.use`, `FilterScreenPacket`, the menus' `saveData`)

/// The list and attribute filters' items: right-clicked with the main hand, not sneaking, they
/// open their screen, in the air or on a block that took no click of its own
/// (`FilterItem.use` / `useOn`; a block's filter slot takes the click before the item).
pub(super) struct FilterPart;

#[crate::platform::sunrise_part]
impl ItemPart for FilterPart {
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        used(host, event.player, event.hand)
    }

    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        used(host, event.player, event.hand)
    }

    fn tooltip(&self, host: &dyn ClientHost, event: &mut TooltipEvent<'_, '_>) {
        append_summary(host, event);
    }
}

/// `FilterItem.appendHoverText`: what the filter is set to, unless Shift shows its description.
pub(crate) fn append_summary(host: &dyn ClientHost, event: &mut TooltipEvent<'_, '_>) {
    if crate::glue::keys::shift(host) {
        return;
    }
    let lines = summary(host, event.stack);
    if lines.is_empty() {
        return;
    }
    for line in std::iter::once(Text::literal(" ")).chain(lines) {
        let _ = event.lines.push((line, u32::MAX));
    }
}

/// How many of a filter's items or attributes its tooltip names.
const NAMED: usize = 4;

/// `makeSummary` of the three filters: the rule and the first items or attributes, or the
/// address; nothing for a blank one.
fn summary(host: &dyn ClientHost, stack: &ItemStack) -> Vec<Text> {
    let colored = |text: String, color: &str| {
        let mut style = crate::platform::text::TextStyle::default();
        style.color = Some(color.to_owned());
        Text::literal(text).with_style(style)
    };
    let rule = |key: &str| {
        let key = format!("create.gui.{key}");
        colored(host.translate(&key).unwrap_or(key), "gold")
    };
    let c = custom(stack);
    let (rule, mut named, more) = match filter::FilterItem::of(&stack.item().name(host)) {
        Some(filter::FilterItem::List) => {
            let slots = decode_items(host, c.get(&ITEMS_KEY.into()), LIST_SLOTS);
            let mut named = Vec::new();
            let mut more = false;
            for item in &slots {
                if named.len() == NAMED {
                    more = true;
                    break;
                }
                if let Some(item) = item {
                    let name = host.hover_name(item).unwrap_or_default();
                    named.push(colored("- ".to_owned(), "gray").append(name));
                }
            }
            let deny = flag(c.get(&BLACKLIST_KEY.into()));
            let rule = rule(["filter.allow_list", "filter.deny_list"][usize::from(deny)]);
            (rule, named, more)
        }
        Some(filter::FilterItem::Attribute) => {
            let set = spec(host, stack);
            let mode = set.mode.as_deref().and_then(Mode::parse);
            let rule = rule(match mode {
                Some(Mode::WhitelistConj) => "attribute_filter.allow_list_conjunctive",
                Some(Mode::WhitelistDisj) => "attribute_filter.allow_list_disjunctive",
                _ => "attribute_filter.deny_list",
            });
            let all = set.attributes.unwrap_or_default();
            let more = all.len() > NAMED;
            let named = all
                .into_iter()
                .take(NAMED)
                .map(|(kind, value, inverted)| {
                    let line = attr_line(host, &kind, value);
                    Text::literal(format!(
                        "- {}",
                        filter_screen::format(host, &line, inverted)
                    ))
                })
                .collect();
            (rule, named, more)
        }
        Some(filter::FilterItem::Package) => {
            let address = address(stack);
            if address.trim().is_empty() {
                return Vec::new();
            }
            return vec![colored("-> ".to_owned(), "gray").append(colored(address, "gold"))];
        }
        None => return Vec::new(),
    };
    if named.is_empty() {
        return Vec::new();
    }
    named.insert(0, rule);
    if more {
        named.push(colored("- ...".to_owned(), "dark_gray"));
    }
    named
}

/// `FilterItem.use`: success (and the screen, on the server) for the main hand when not
/// sneaking; a pass otherwise.
fn used(host: HostSide, player: u128, hand: Hand) -> Option<InteractionResult> {
    if hand != Hand::Main {
        return None;
    }
    match host {
        HostSide::Server(host) => {
            let player = crate::glue::player_of(&*host, player)?;
            if super::sneaking(&*host, player) {
                return None;
            }
            open_menu(host, player);
        }
        HostSide::Client(host) => {
            let player = host.local_player()?;
            if super::sneaking(&*host, player) {
                return None;
            }
        }
    }
    Some(InteractionResult::Success)
}

/// A stack in a ghost item menu, with its item's stack size. `count` may be 0, which
/// an `ItemStack` can't be: the menu empties such a slot.
#[derive(Clone, Debug)]
struct Held {
    stack: ItemStack,
    count: u32,
    max: u32,
}

impl Held {
    fn of(host: &dyn Host, stack: ItemStack) -> Held {
        let max = crate::glue::logistics::items::max_stack(host, &stack);
        Held {
            count: stack.count(),
            stack,
            max,
        }
    }
}

impl ghost_menu::Stack for Held {
    fn count(&self) -> u32 {
        self.count
    }
    fn with_count(&self, count: u32) -> Self {
        let mut stack = self.stack.clone();
        if count > 0 {
            let _ = stack.set_count(count);
        }
        Held {
            stack,
            count,
            max: self.max,
        }
    }
    fn max(&self) -> u32 {
        self.max
    }
    fn same(&self, other: &Self) -> bool {
        self.stack.item() == other.stack.item()
            && components(&self.stack) == components(&other.stack)
    }
}

/// An open filter menu (`FilterMenu`, `AttributeFilterMenu`): the ghost slots and their rules,
/// what it is of, and its settings until `saveData`.
struct Session {
    window: i32,
    of: Of,
    menu: ghost_menu::Menu<Held>,
    deny: bool,
    respect: bool,
    mode: Mode,
    chosen: Vec<(String, Option<String>, bool)>,
    /// What the attribute selector offers for the reference item (`getAllAttributes`).
    options: Vec<(String, Option<String>)>,
}

/// What an open ghost menu is of (`contentHolder`).
enum Of {
    /// The stack in the player's main hand.
    Held(ItemStack),
    /// A section of a blueprint.
    Blueprint(blueprint::click::Open),
}

impl Of {
    /// The hand the game's own menu keeps to the stack in.
    fn hand(&self) -> Option<Hand> {
        matches!(self, Of::Held(_)).then_some(Hand::Main)
    }
}

thread_local! {
    static SESSIONS: std::cell::RefCell<std::collections::HashMap<u128, Session>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// `AttributeFilterMenu.init`: the selected attributes' slot shows a name tag.
fn selected_tags(host: &dyn Host) -> Option<ItemStack> {
    let mut tag = ItemStack::of(host.item_key(&Identifier::parse("minecraft:name_tag").ok()?)?);
    let mut name = Compound::new();
    name.insert("text".into(), Tag::String("Selected Tags".into()));
    name.insert("color".into(), Tag::String("blue".into()));
    let mut patch = Compound::new();
    patch.insert("minecraft:custom_name".into(), Tag::Compound(name));
    tag.apply_components(&patch).ok()?;
    Some(tag)
}

/// `player.openMenu(filter)`, with the held filter's settings as the screen's extra data.
fn open_menu(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(stack) = held(&*host, player, Hand::Main) else {
        return;
    };
    let h: &dyn Host = &*host;
    let c = custom(&stack);
    let (kind, menu, title, ghost) = match filter::FilterItem::of(&stack.item().name(h)) {
        Some(filter::FilterItem::List) => (
            ghost_menu::Kind::Filter,
            filter_screen::FILTER_MENU,
            "item.create.filter",
            decode_items(h, c.get(&ITEMS_KEY.into()), LIST_SLOTS),
        ),
        Some(filter::FilterItem::Attribute) => (
            ghost_menu::Kind::AttributeFilter,
            filter_screen::ATTRIBUTE_MENU,
            "item.create.attribute_filter",
            vec![None, selected_tags(h)],
        ),
        _ => return,
    };
    let ghost: Vec<Option<Held>> = ghost
        .into_iter()
        .map(|s| s.map(|s| Held::of(h, s)))
        .collect();
    let s = spec(h, &stack);
    let mode = s
        .mode
        .as_deref()
        .and_then(Mode::parse)
        .unwrap_or(Mode::WhitelistDisj);
    let chosen = s.attributes.clone().unwrap_or_default();
    let opened = filter_screen::Opened {
        deny: s.blacklist,
        respect: s.respect_nbt,
        mode: Mode::ALL.iter().position(|a| *a == mode).unwrap_or(0) as u8,
        chosen: chosen
            .iter()
            .map(|(kind, value, inverted)| (attr_line(h, kind, value.clone()), *inverted))
            .collect(),
    };
    let selected = player.selected_slot(h).unwrap_or(0);
    let session = Session {
        window: 0,
        of: Of::Held(stack),
        menu: ghost_menu::Menu::new(kind, ghost, Vec::new(), selected),
        deny: s.blacklist,
        respect: s.respect_nbt,
        mode,
        chosen,
        options: Vec::new(),
    };
    open_session(host, player, menu, title, opened.encode(), session);
}

/// `player.openMenu(controller)`: the linked controller in the main hand, with `ghost` as its
/// twelve frequency slots (`LinkedControllerMenu`).
pub(super) fn open_controller(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    ghost: Vec<Option<ItemStack>>,
) {
    let Some(stack) = held(&*host, player, Hand::Main) else {
        return;
    };
    let h: &dyn Host = &*host;
    let ghost: Vec<Option<Held>> = ghost
        .into_iter()
        .map(|s| s.map(|s| Held::of(h, s)))
        .collect();
    let selected = player.selected_slot(h).unwrap_or(0);
    let session = Session {
        window: 0,
        of: Of::Held(stack),
        menu: ghost_menu::Menu::new(
            ghost_menu::Kind::LinkedController,
            ghost,
            Vec::new(),
            selected,
        ),
        deny: false,
        respect: false,
        mode: Mode::WhitelistDisj,
        chosen: Vec::new(),
        options: Vec::new(),
    };
    let title = "item.create.linked_controller";
    open_session(
        host,
        player,
        super::controller_screen::CONTROLLER_MENU,
        title,
        Vec::new(),
        session,
    );
}

/// `ScheduleItem.use`: the schedule menu over the held schedule, its two ghost slots empty
/// (`ScheduleMenu`) as the menu `menu`. `extra` is what the screen opens with.
pub(crate) fn open_schedule(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    menu: &str,
    extra: Vec<u8>,
) {
    let Some(stack) = held(&*host, player, Hand::Main) else {
        return;
    };
    let selected = player.selected_slot(&*host).unwrap_or(0);
    let session = schedule_session(stack, selected);
    open_session(host, player, menu, "item.create.schedule", extra, session);
}

/// `player.openMenu(section)`: section `index` of the blueprint `e`, its eleven items in the ghost
/// slots (`BlueprintMenu`).
pub(crate) fn open_blueprint(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    e: crate::platform::EntityRef,
    index: usize,
) {
    let Some(section) = blueprint::sheet_of(host, e).and_then(|s| s.sections.get(index).cloned())
    else {
        return;
    };
    let h: &dyn Host = &*host;
    let ghost = section.items.iter();
    let ghost = ghost.map(|s| s.clone().map(|s| Held::of(h, s))).collect();
    let selected = player.selected_slot(h).unwrap_or(0);
    let session = Session {
        window: 0,
        of: Of::Blueprint(blueprint::click::Open {
            entity: e,
            index,
            inferred: section.inferred,
        }),
        menu: ghost_menu::Menu::new(ghost_menu::Kind::Blueprint, ghost, Vec::new(), selected),
        deny: false,
        respect: false,
        mode: Mode::WhitelistDisj,
        chosen: Vec::new(),
        options: Vec::new(),
    };
    let extra = blueprint::screen::opening(e, section.inferred);
    let title = "item.create.crafting_blueprint";
    open_session(host, player, blueprint::screen::MENU, title, extra, session);
}

/// Puts `items` in the open blueprint menu, as the player's own. False without such a menu.
pub(super) fn change_blueprint(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    items: Vec<Option<ItemStack>>,
) -> bool {
    let uuid = player.uuid();
    let ours = |s: &Session| matches!(s.of, Of::Blueprint(_));
    if !SESSIONS.with_borrow(|m| m.get(&uuid).is_some_and(ours)) {
        return false;
    }
    let Some(mut session) = SESSIONS.with_borrow_mut(|m| m.remove(&uuid)) else {
        return false;
    };
    let before = session.menu.ghost.clone();
    let h: &dyn Host = &*host;
    let held = items.into_iter().map(|s| s.map(|s| Held::of(h, s)));
    session.menu.ghost = held.collect();
    session.menu.ghost.resize(before.len(), None);
    if let Of::Blueprint(open) = &mut session.of {
        open.inferred = false;
        blueprint::screen::tell_inferred(host, player, false);
    }
    show_ghosts(host, uuid, &session, Some(&before));
    SESSIONS.with_borrow_mut(|m| m.insert(uuid, session));
    true
}

/// Whether `player` has a blueprint's section open.
pub(super) fn blueprint_open(player: PlayerRef) -> bool {
    SESSIONS.with_borrow(|m| {
        m.get(&player.uuid())
            .is_some_and(|s| matches!(s.of, Of::Blueprint(_)))
    })
}

/// `BlueprintCraftSlot.setChanged`: the result follows the nine cells, or is the player's own.
fn blueprint_changed(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    session: &mut Session,
    before: &[Option<Held>],
) {
    use create_engine::blueprint::{RESULT, Result9, result_after};
    let Of::Blueprint(open) = &mut session.of else {
        return;
    };
    let ghost = &mut session.menu.ghost;
    let changed = |i: usize| !same_slot(before[i].as_ref(), ghost[i].as_ref());
    let after = result_after(
        (0..RESULT).any(changed),
        changed(RESULT),
        ghost[RESULT].is_some(),
    );
    let was = open.inferred;
    match after {
        Result9::Keep => {}
        Result9::Own => open.inferred = false,
        Result9::Infer => {
            let grid = ghost[..RESULT].iter();
            let grid = grid.map(|g| g.as_ref().map(|g| g.stack.clone())).collect();
            match blueprint::click::matches(host, player, grid) {
                Some(m) => {
                    ghost[RESULT] = Some(Held::of(&*host, m.output));
                    open.inferred = true;
                }
                None if open.inferred => {
                    ghost[RESULT] = None;
                    open.inferred = false;
                }
                None => {}
            }
        }
    }
    if open.inferred != was {
        let inferred = open.inferred;
        blueprint::screen::tell_inferred(host, player, inferred);
    }
}

fn schedule_session(stack: ItemStack, selected: usize) -> Session {
    Session {
        window: 0,
        of: Of::Held(stack),
        menu: ghost_menu::Menu::new(ghost_menu::Kind::Schedule, Vec::new(), Vec::new(), selected),
        deny: false,
        respect: false,
        mode: Mode::WhitelistDisj,
        chosen: Vec::new(),
        options: Vec::new(),
    }
}

/// Whether `player` has the schedule's menu open.
pub(crate) fn schedule_open(player: PlayerRef) -> bool {
    SESSIONS.with_borrow(|m| {
        m.get(&player.uuid())
            .is_some_and(|s| s.menu.kind == ghost_menu::Kind::Schedule)
    })
}

/// `ScheduleScreen.startEditing`: the edited part's stacks put in the open schedule menu's ghost
/// slots, one of each.
pub(crate) fn set_schedule_ghosts(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    stacks: Vec<Option<ItemStack>>,
) {
    if !schedule_open(player) {
        return;
    }
    let Some(mut session) = SESSIONS.with_borrow_mut(|m| m.remove(&player.uuid())) else {
        return;
    };
    let h: &dyn Host = &*host;
    session.menu.ghost = (0..session.menu.ghost.len())
        .map(|i| {
            stacks.get(i).cloned().flatten().map(|mut s| {
                let _ = s.set_count(1);
                Held::of(h, s)
            })
        })
        .collect();
    show_ghosts(host, player.uuid(), &session, None);
    SESSIONS.with_borrow_mut(|m| m.insert(player.uuid(), session));
}

/// The open schedule menu's ghost slots: what they hold, and what the player is shown of it; none
/// without one.
pub(crate) fn schedule_ghosts(
    host: &dyn Host,
    player: PlayerRef,
) -> Option<[Vec<Option<ItemStack>>; 2]> {
    SESSIONS.with_borrow(|m| {
        let session = m
            .get(&player.uuid())
            .filter(|s| s.menu.kind == ghost_menu::Kind::Schedule)?;
        let held = session.menu.ghost.iter();
        let held = held.map(|g| g.as_ref().map(|g| g.stack.clone())).collect();
        Some([held, shown_ghosts(host, session)])
    })
}

/// Opens the mod menu `menu` over the held stack and keeps `session` for its clicks and its
/// close.
fn open_session(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    menu: &str,
    title: &str,
    extra: Vec<u8>,
    mut session: Session,
) {
    let h: &dyn Host = &*host;
    let Some(key) = h.menu_keys().into_iter().find(|m| m.name(h) == menu) else {
        return;
    };
    let mut request = crate::platform::ModMenuOpen::new(key, Text::translate(title, Vec::new()));
    request.extra = extra;
    request.opening_hand = session.of.hand();
    request.replace = crate::platform::MenuReplace::CloseFirst;
    let Ok(Some(opened)) = player.open_mod_menu(host, request) else {
        return;
    };
    let Some(window) = opened.container_id(&*host) else {
        return;
    };
    session.window = window;
    show_ghosts(host, player.uuid(), &session, None);
    SESSIONS.with_borrow_mut(|m| m.insert(player.uuid(), session));
}

/// The ghost slots' stacks as the menu shows them. A schedule's screen reads them back from
/// there, so its big ones are cut and marked (`names::sent`); the whole ones stay the session's.
fn shown_ghosts(host: &dyn Host, session: &Session) -> Vec<Option<ItemStack>> {
    let read_back = session.menu.kind == ghost_menu::Kind::Schedule;
    let shown = |held: &Held| match read_back {
        true => names::sent_stack(host, &held.stack),
        false => held.stack.clone(),
    };
    let ghosts = session.menu.ghost.iter();
    ghosts.map(|g| g.as_ref().map(shown)).collect()
}

/// Shows the ghost slots in the open menu's own slots, when they changed since `before`.
fn show_ghosts(
    host: &mut dyn ServerHost,
    uuid: u128,
    session: &Session,
    before: Option<&[Option<Held>]>,
) {
    let changed = before.is_none_or(|b| {
        b.iter()
            .zip(&session.menu.ghost)
            .any(|(a, b)| !same_slot(a.as_ref(), b.as_ref()))
    });
    if changed {
        let items = shown_ghosts(&*host, session);
        if let Some(menu) = crate::glue::open_menu(&*host, uuid, session.window) {
            let _ = menu.set_items(host, items);
        }
    }
}

fn same_slot(a: Option<&Held>, b: Option<&Held>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => ghost_menu::Stack::same(a, b) && a.stack.count() == b.stack.count(),
        _ => false,
    }
}

/// Empties `place` and puts `to` there.
fn replace(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    place: &crate::platform::ItemPlace,
    to: Option<&Held>,
) -> Result<(), ()> {
    if let Some(old) = place.stack(host) {
        let n = old.count();
        if place.extract(host, tx, &crate::platform::ItemResource::of(&old), n) != Ok(n) {
            return Err(());
        }
    }
    if let Some(to) = to {
        let n = to.stack.count();
        if place.insert(host, tx, &crate::platform::ItemResource::of(&to.stack), n) != Ok(n) {
            return Err(());
        }
    }
    Ok(())
}

/// The player's inventory, offhand and cursor as the menu shows them now.
fn refresh(
    host: &dyn Host,
    player: PlayerRef,
    cursor: Option<ItemStack>,
    menu: &mut ghost_menu::Menu<Held>,
) {
    menu.inventory = vec![None; ghost_menu::PLAYER_SLOTS];
    menu.offhand = None;
    for (slot, stack) in player.inventory_slots(host).unwrap_or_default() {
        let held = Some(Held::of(host, stack));
        match slot as usize {
            i if i < ghost_menu::PLAYER_SLOTS => menu.inventory[i] = held,
            i if i == ghost_menu::OFFHAND as usize => menu.offhand = held,
            _ => {}
        }
    }
    menu.carried = cursor.map(|s| Held::of(host, s));
    menu.selected = player.selected_slot(host).unwrap_or(menu.selected);
    menu.creative = creative(host, player);
}

/// A click on an open filter menu (`GhostItemMenu.clicked`), done on the server's copy of the
/// menu and written back in place of the default: the inventory, the cursor and the ghost slots.
pub(crate) fn menu_clicked(
    host: &mut dyn ServerHost,
    event: &crate::platform::MenuClickedEvent<'_>,
) -> crate::platform::Flow {
    let Some(mut session) =
        SESSIONS.with_borrow_mut(|m| m.remove(&event.uuid).filter(|s| s.window == event.window))
    else {
        return crate::platform::Flow::Continue;
    };
    let uuid = event.uuid;
    let Some(player) = host.player(uuid) else {
        return crate::platform::Flow::Cancel;
    };
    let Some(menu) = crate::glue::open_menu(&*host, uuid, session.window) else {
        return crate::platform::Flow::Cancel;
    };
    let size = session.menu.ghost.len();
    let cursor = menu.carried(&*host).flatten();
    refresh(&*host, player, cursor, &mut session.menu);
    if !still_valid(host, player, &session) {
        SESSIONS.with_borrow_mut(|m| m.insert(uuid, session));
        crate::glue::close_menu(host, uuid);
        return crate::platform::Flow::Cancel;
    }
    let Some(click) = ghost_menu::Click::of(event.mode) else {
        SESSIONS.with_borrow_mut(|m| m.insert(uuid, session));
        return crate::platform::Flow::Cancel;
    };
    // Create's menus number the player's slots first, Sunrise's the menu's own.
    let index = match usize::try_from(event.slot) {
        Ok(s) if s < size => (ghost_menu::PLAYER_SLOTS + s) as i32,
        Ok(s) => (s - size) as i32,
        Err(_) => event.slot,
    };
    let before = session.menu.clone();
    let thrown = session.menu.click(index, event.button, click);
    let written = host.transaction(|host, tx| {
        for i in 0..ghost_menu::PLAYER_SLOTS {
            let (old, new) = (
                before.inventory[i].as_ref(),
                session.menu.inventory[i].as_ref(),
            );
            if !same_slot(old, new) {
                player
                    .set_inventory_slot(host, i as u32, new.map(|h| h.stack.clone()))
                    .map_err(|_| ())?;
            }
        }
        if !same_slot(before.offhand.as_ref(), session.menu.offhand.as_ref()) {
            let new = session.menu.offhand.as_ref().map(|h| h.stack.clone());
            player
                .set_inventory_slot(host, ghost_menu::OFFHAND as u32, new)
                .map_err(|_| ())?;
        }
        if !same_slot(before.carried.as_ref(), session.menu.carried.as_ref()) {
            replace(host, tx, &menu.cursor(), session.menu.carried.as_ref())?;
        }
        Ok::<(), ()>(())
    });
    if written.is_err() {
        session.menu = before;
        SESSIONS.with_borrow_mut(|m| m.insert(uuid, session));
        return crate::platform::Flow::Cancel;
    }
    blueprint_changed(host, player, &mut session, &before.ghost);
    show_ghosts(host, uuid, &session, Some(&before.ghost));
    if let Some(living) = host.living(player.entity()) {
        for h in thrown {
            let _ = living.drop(host, h.stack, false, true);
        }
    }
    if session.menu.kind == ghost_menu::Kind::AttributeFilter
        && !same_slot(before.ghost[0].as_ref(), session.menu.ghost[0].as_ref())
    {
        reference_changed(host, player, &mut session);
    }
    SESSIONS.with_borrow_mut(|m| m.insert(uuid, session));
    crate::platform::Flow::Cancel
}

/// `AttributeFilterScreen.referenceItemChanged`: the reference item's attributes, read on the
/// server where the recipes are, sent for the selector.
fn reference_changed(host: &mut dyn ServerHost, player: PlayerRef, session: &mut Session) {
    if let Some(reference) = &session.menu.ghost[0] {
        ask_about(host, &reference.stack);
    }
    let lines = session.menu.ghost[0]
        .as_ref()
        .map(|r| attributes_of(&*host, &r.stack))
        .unwrap_or_default();
    session.options = lines
        .iter()
        .map(|l| (l.kind.clone(), l.value.clone()))
        .collect();
    let message = filter_screen::ToClient::Options(lines);
    net::send_to_player(host, player, filter_screen::CHANNEL, &message.encode());
}

/// `HeldItemGhostItemMenu.canTakeItemForPickAll`: a double click's gather leaves the held item
/// in its slot. The ghost slots need no answer here: `may_pickup` refuses them before the
/// gather asks (`GhostItemMenu.canTakeItemForPickAll` covers them on the server's own click,
/// `ghost_menu::Menu::pickup_all`). A held item that does not stack is never gathered at all,
/// its cursor having no room.
pub(crate) fn pick_all_keeps_the_held(host: &dyn Host, event: &mut MenuPickAllEvent<'_>) {
    if event.container != MenuContainer::Player {
        return;
    }
    let Some(player) = event.context.player.and_then(|uuid| host.player(uuid)) else {
        return;
    };
    if blueprint_open(player) {
        return;
    }
    // `event.slot` is the inventory index in the player's container, as the engine's rule is.
    if player
        .selected_slot(host)
        .is_some_and(|selected| ghost_menu::keeps_held(event.slot, selected))
    {
        event.allowed = false;
    }
}

/// `HeldItemGhostItemMenu.stillValid`: the selected slot still holds the filter it is of.
fn still_valid(host: &mut dyn ServerHost, player: PlayerRef, session: &Session) -> bool {
    let stack = match &session.of {
        Of::Held(stack) => stack,
        Of::Blueprint(open) => {
            let reach = create_engine::blueprint::MENU_REACH;
            return blueprint::within(host, player, open.entity, reach);
        }
    };
    let host: &dyn Host = &*host;
    let selected = player.selected_slot(host);
    selected.is_some()
        && session.menu.holder == selected
        && held(host, player, Hand::Main)
            .is_some_and(|s| s.item() == stack.item() && components(&s) == components(stack))
}

/// The open filter menu's `stillValid`, asked each tick.
pub(super) fn player_tick(host: &mut dyn ServerHost, player: PlayerRef) {
    let invalid =
        SESSIONS.with_borrow(|m| m.get(&player.uuid()).map(|s| !still_valid(host, player, s)));
    if invalid == Some(true) {
        crate::glue::close_menu(host, player.uuid());
    }
}

/// What an addon shows for a value, no longer than a value may be.
fn cut(mut shown: String) -> String {
    shown.truncate(shown.floor_char_boundary(crate::api::attributes::MAX_VALUE));
    shown
}

/// How an attribute reads (`getTranslationKey`, `getTranslationParameters`).
fn attr_line(host: &dyn Host, kind: &str, value: Option<String>) -> filter_screen::AttrLine {
    let name = kind.strip_prefix("create:").unwrap_or(kind);
    let (key, arg, arg_key) = match name {
        "in_tag" => (
            name.to_owned(),
            value
                .as_ref()
                .map(|v| format!("#{}", v.trim_start_matches('#'))),
            false,
        ),
        // `group.getDisplayName().getString()`, or `<none>` for a tab that is not there.
        "in_item_group" => (
            name.to_owned(),
            Some(
                value
                    .as_deref()
                    .and_then(|id| {
                        item_groups(host)?
                            .tab(id)
                            .map(|t| host.text_string(&t.display_name))
                    })
                    .unwrap_or_else(|| "<none>".to_owned()),
            ),
            false,
        ),
        // `ModInfo.getDisplayName`, else the id capitalised.
        "added_by" => (
            name.to_owned(),
            value.as_deref().map(|m| match m {
                "minecraft" => "Minecraft".to_owned(),
                m => {
                    let mut c = m.chars();
                    c.next()
                        .map(|f| f.to_uppercase().chain(c).collect())
                        .unwrap_or_default()
                }
            }),
            false,
        ),
        "has_enchant" => (
            name.to_owned(),
            value.as_deref().map(|e| {
                let (ns, path) = e.split_once(':').unwrap_or(("minecraft", e));
                format!("enchantment.{ns}.{path}")
            }),
            true,
        ),
        "shulker_fill_level" => (
            "shulker_level".to_owned(),
            value
                .as_deref()
                .map(|v| format!("create.item_attributes.shulker_level.{v}")),
            true,
        ),
        "has_color" => (
            "color".to_owned(),
            value.as_deref().map(|c| format!("color.minecraft.{c}")),
            true,
        ),
        // `FluidType.getDescription`.
        "has_fluid" => (
            name.to_owned(),
            value.as_deref().map(|f| {
                create_engine::tank::Fluid::of_registry_id(f)
                    .map_or_else(|| f.to_owned(), |x| x.name())
            }),
            false,
        ),
        "book_copy" => (
            match value.as_deref().and_then(|v| v.parse::<i32>().ok()) {
                Some(0) => "book_copy_original",
                Some(1) => "book_copy_first",
                Some(2) => "book_copy_second",
                _ => "book_copy_tattered",
            }
            .to_owned(),
            None,
            false,
        ),
        _ => {
            use crate::api::attributes::{Shown, line};
            match line(host, name, value.as_deref()) {
                Some((key, Some(Shown::Key(arg)))) => (key.to_string(), Some(cut(arg)), true),
                Some((key, Some(Shown::Text(arg)))) => (key.to_string(), Some(cut(arg)), false),
                Some((key, None)) => (key.to_string(), None, false),
                None => (name.to_owned(), value.clone(), false),
            }
        }
    };
    filter_screen::AttrLine {
        kind: kind.to_owned(),
        value,
        key,
        arg,
        arg_key,
    }
}

/// The item tags `stack`'s item is in (`ItemStack.getTags`), among those the server's data
/// defines: what the stock keeper's `#` search looks through.
pub(crate) fn item_tags(host: &dyn Host, stack: &ItemStack) -> Vec<String> {
    let tags = ITEM_TAGS.lock().map(|t| t.clone()).unwrap_or_default();
    tags.into_iter()
        .filter(|tag| {
            Identifier::parse(tag)
                .ok()
                .and_then(|id| host.tags().key(&id))
                .and_then(|k| host.tags().is_in_tag(stack.item(), k.typed()))
                .unwrap_or(false)
        })
        .collect()
}

/// Every item tag the server's data defines, in resource order (`tags/item`), as the last data
/// reload found them.
static ITEM_TAGS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Lists the item tags of each data load, for `in_tag`.
struct ItemTagNames;

impl crate::platform::ServerReloadListener for ItemTagNames {
    fn prepare(
        &self,
        context: &crate::platform::ServerReloadContext,
    ) -> Result<Box<dyn FnOnce() + Send + 'static>, crate::platform::ReloadResourceError> {
        let names: Vec<String> = context.list().map(ToString::to_string).collect();
        Ok(Box::new(move || {
            if let Ok(mut tags) = ITEM_TAGS.lock() {
                *tags = names;
            }
        }))
    }
}

/// Each enchantment's maximum level (`Enchantment.getMaxLevel`), by id, as the last data reload
/// defined it.
static ENCHANTMENT_MAX: std::sync::Mutex<BTreeMap<String, i32>> =
    std::sync::Mutex::new(BTreeMap::new());

/// Reads the enchantments' `max_level` with each data load.
struct EnchantmentLevels;

impl crate::platform::ServerReloadListener for EnchantmentLevels {
    fn prepare(
        &self,
        context: &crate::platform::ServerReloadContext,
    ) -> Result<Box<dyn FnOnce() + Send + 'static>, crate::platform::ReloadResourceError> {
        let levels: BTreeMap<String, i32> = context
            .list()
            .filter_map(|id| {
                let text = std::str::from_utf8(context.read(id)?).ok()?;
                Some((id.to_string(), max_level(text)?))
            })
            .collect();
        Ok(Box::new(move || {
            if let Ok(mut m) = ENCHANTMENT_MAX.lock() {
                *m = levels;
            }
        }))
    }
}

/// An enchantment definition's `max_level` (a top-level number of the JSON object).
fn max_level(json: &str) -> Option<i32> {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escaped = false;
    let bytes = json.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
        } else {
            match c {
                b'{' | b'[' => depth += 1,
                b'}' | b']' => depth -= 1,
                b'"' if depth == 1 && json[i..].starts_with("\"max_level\"") => {
                    let rest = json[i + "\"max_level\"".len()..].trim_start();
                    let rest = rest.strip_prefix(':')?.trim_start();
                    let end = rest
                        .find(|c: char| !(c.is_ascii_digit() || c == '-'))
                        .unwrap_or(rest.len());
                    return rest[..end].parse().ok();
                }
                b'"' => in_string = true,
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Registers the item tag listing and the enchantments' levels with each data load.
pub(crate) fn add_reload_listeners(listeners: &mut dyn crate::platform::ServerReloadListeners) {
    if let (Ok(id), Ok(converter)) = (
        Identifier::parse("create:item_tag_names"),
        crate::platform::FileToIdConverter::json("tags/item"),
    ) {
        let _ = listeners.add_listener(id, converter, std::sync::Arc::new(ItemTagNames));
    }
    if let (Ok(id), Ok(converter)) = (
        Identifier::parse("create:enchantment_levels"),
        crate::platform::FileToIdConverter::json("enchantment"),
    ) {
        let _ = listeners.add_listener(id, converter, std::sync::Arc::new(EnchantmentLevels));
    }
}

/// `ItemAttribute.getAllAttributes` of each type, in Create's registration order (the types
/// this port reads).
fn attributes_of(host: &dyn Host, stack: &ItemStack) -> Vec<filter_screen::AttrLine> {
    const SINGLETONS: [&str; 18] = [
        "placeable",
        "consumable",
        "fluid_container",
        "enchanted",
        "max_enchanted",
        "renamed",
        "damaged",
        "badly_damaged",
        "not_stackable",
        "equipable",
        "furnace_fuel",
        "washable",
        "hauntable",
        "crushable",
        "smeltable",
        "smokable",
        "blastable",
        "compostable",
    ];
    let looked = Looked::new(host, stack);
    let mut out: Vec<filter_screen::AttrLine> = SINGLETONS
        .iter()
        .filter(|n| Attribute::parse(n, None).is_ok_and(|a| looked.attribute(&a)))
        .map(|n| attr_line(host, &format!("create:{n}"), None))
        .collect();
    // `InTagAttribute.Type.getAllAttributes`: the tags the item is in.
    let tags = ITEM_TAGS.lock().map(|t| t.clone()).unwrap_or_default();
    for tag in tags {
        let inside = Identifier::parse(&tag)
            .ok()
            .and_then(|id| host.tags().key(&id))
            .and_then(|k| host.tags().is_in_tag(stack.item(), k.typed()))
            .unwrap_or(false);
        if inside {
            out.push(attr_line(host, "create:in_tag", Some(tag)));
        }
    }
    // `InItemGroupAttribute.Type.getAllAttributes`: the item tabs holding it.
    if let Some(tabs) = item_groups(host) {
        for tab in tabs
            .tabs
            .iter()
            .filter(|t| t.category && tab_contains(host, t, stack))
        {
            out.push(attr_line(
                host,
                "create:in_item_group",
                Some(tab.id.clone()),
            ));
        }
    }
    let id = looked.id.clone();
    out.push(attr_line(
        host,
        "create:added_by",
        Some(id.split_once(':').map_or("minecraft", |s| s.0).to_owned()),
    ));
    let which = if id == "minecraft:enchanted_book" {
        "minecraft:stored_enchantments"
    } else {
        "minecraft:enchantments"
    };
    for e in enchantment_ids(component(host, stack, which)) {
        out.push(attr_line(host, "create:has_enchant", Some(e)));
    }
    if let Some(size) = shulker_level(host, stack, &id) {
        for l in ["empty", "partial", "full"] {
            if shulker_level_holds(l, size) {
                out.push(attr_line(
                    host,
                    "create:shulker_fill_level",
                    Some(l.to_owned()),
                ));
            }
        }
    }
    for c in colors_of(host, stack, &id) {
        out.push(attr_line(host, "create:has_color", Some(c)));
    }
    let bucket = held_fluid(host, &id);
    let others = match bucket {
        None => other_tanks(host, stack, &id),
        Some(_) => Vec::new(),
    };
    for f in bucket.into_iter().chain(others) {
        out.push(attr_line(host, "create:has_fluid", Some(f.id().to_owned())));
    }
    let renamed = stack
        .components()
        .is_some_and(|c| c.as_nbt().contains_key(&"minecraft:custom_name".into()));
    if renamed
        && let Some(name) =
            plain_name(component(host, stack, "minecraft:custom_name")).filter(|n| !n.is_empty())
    {
        out.push(attr_line(host, "create:has_name", Some(name)));
    }
    if let Some(Tag::Compound(w)) = component(host, stack, "minecraft:written_book_content") {
        if let Some(author) = text(w.get(&"author".into())).filter(|a| !a.is_empty()) {
            out.push(attr_line(host, "create:book_author", Some(author)));
        }
        let generation = match w.get(&"generation".into()) {
            Some(Tag::Int(i)) => *i,
            _ => 0,
        };
        out.push(attr_line(
            host,
            "create:book_copy",
            Some(generation.to_string()),
        ));
    }
    for (kind, value) in crate::api::attributes::all_of(host, stack) {
        out.push(attr_line(host, &kind, value));
    }
    out
}

/// `FilterScreenPacket` and `ClearMenuPacket` on the player's open filter menu.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(message) = filter_screen::ToServer::decode(data) else {
        return;
    };
    SESSIONS.with_borrow_mut(|m| {
        let Some(s) = m.get_mut(&player.uuid()) else {
            return;
        };
        let attribute = s.menu.kind == ghost_menu::Kind::AttributeFilter;
        use filter_screen::ToServer as M;
        match message {
            M::Option(o) if !attribute => match o {
                filter_screen::WHITELIST => s.deny = false,
                filter_screen::BLACKLIST => s.deny = true,
                filter_screen::RESPECT_DATA => s.respect = true,
                filter_screen::IGNORE_DATA => s.respect = false,
                _ => {}
            },
            M::Option(o) => match o {
                filter_screen::WHITELIST => s.mode = Mode::WhitelistDisj,
                filter_screen::WHITELIST2 => s.mode = Mode::WhitelistConj,
                filter_screen::BLACKLIST => s.mode = Mode::Blacklist,
                _ => {}
            },
            M::Add {
                inverted,
                kind,
                value,
            } if attribute => {
                choose(&s.options, &mut s.chosen, (kind, value, inverted));
            }
            M::Add { .. } => {}
            M::Clear if attribute => s.chosen.clear(),
            M::Clear => {}
        }
    });
    let cleared = matches!(
        filter_screen::ToServer::decode(data),
        Some(filter_screen::ToServer::Clear)
    );
    if cleared {
        clear_list(host, player);
    }
}

/// Adds an attribute the screen offered and that isn't chosen yet, as the screen's buttons allow
/// (`AttributeFilterScreen.referenceItemChanged`): a client may send it again and again.
fn choose(
    options: &[(String, Option<String>)],
    chosen: &mut Vec<(String, Option<String>, bool)>,
    (kind, value, inverted): (String, Option<String>, bool),
) {
    let offered = options.iter().any(|(k, v)| *k == kind && *v == value);
    if offered && !chosen.iter().any(|(k, v, _)| *k == kind && *v == value) {
        chosen.push((kind, value, inverted));
    }
}

/// `IClearableMenu.clearContents` of a list filter's menu.
fn clear_list(host: &mut dyn ServerHost, player: PlayerRef) {
    let Some(mut session) = SESSIONS.with_borrow_mut(|m| m.remove(&player.uuid())) else {
        return;
    };
    let before = session.menu.ghost.clone();
    session.menu.clear();
    // `clearContents` tells no slot of it: a result the recipe gave stays marked so.
    show_ghosts(host, player.uuid(), &session, Some(&before));
    SESSIONS.with_borrow_mut(|m| m.insert(player.uuid(), session));
}

/// `MenuBase.removed` → `saveData`: the settings written into the filter, wherever the menu's
/// clicks left it.
pub(crate) fn menu_removed(
    host: &mut dyn ServerHost,
    event: &crate::platform::MenuRemovedEvent<'_>,
) {
    let Some(session) =
        SESSIONS.with_borrow_mut(|m| m.remove(&event.uuid).filter(|s| s.window == event.window))
    else {
        return;
    };
    let Some(player) = host.player(event.uuid) else {
        return;
    };
    let held = match &session.of {
        Of::Held(stack) => stack,
        Of::Blueprint(open) => {
            let items = session.menu.ghost.iter();
            let items = items.map(|g| g.as_ref().map(|g| g.stack.clone())).collect();
            blueprint::click::save(host, open, items);
            return;
        }
    };
    let Some(slot) = session.menu.holder else {
        return;
    };
    let now = player
        .inventory_slots(&*host)
        .unwrap_or_default()
        .into_iter()
        .find(|(s, _)| *s as usize == slot)
        .map(|(_, s)| s);
    let Some(mut stack) = now.filter(|s| s.item() == held.item()) else {
        return;
    };
    let h: &dyn Host = &*host;
    match session.menu.kind {
        ghost_menu::Kind::AttributeFilter => {
            write_attributes(&mut stack, session.mode, &session.chosen);
        }
        ghost_menu::Kind::LinkedController => {
            let items: Vec<String> = session
                .menu
                .ghost
                .iter()
                .map(|g| {
                    g.as_ref()
                        .map_or_else(String::new, |g| g.stack.item().name(h))
                })
                .collect();
            super::super::contraptions::controller::set_controller_items(&mut stack, &items);
        }
        // `ScheduleMenu.saveData` writes nothing: the schedule goes back with `ScheduleEditPacket`.
        ghost_menu::Kind::Schedule | ghost_menu::Kind::Blueprint => return,
        ghost_menu::Kind::Filter => {
            let slots: Vec<Option<ItemStack>> = session
                .menu
                .ghost
                .iter()
                .map(|g| g.as_ref().map(|g| g.stack.clone()))
                .collect();
            let list = slots
                .iter()
                .any(Option::is_some)
                .then(|| encode_items(h, &slots));
            set_custom(
                &mut stack,
                &[
                    (ITEMS_KEY, list),
                    (RESPECT_NBT_KEY, Some(Tag::Byte(i8::from(session.respect)))),
                    (BLACKLIST_KEY, Some(Tag::Byte(i8::from(session.deny)))),
                ],
            );
        }
    }
    let _ = player.set_inventory_slot(host, slot as u32, Some(stack));
}

/// A schedule's open menu for the tests of its screen.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// `player` opens the schedule `stack`.
    pub(crate) fn open_schedule(player: PlayerRef, stack: ItemStack) {
        let session = schedule_session(stack, 0);
        SESSIONS.with_borrow_mut(|m| m.insert(player.uuid(), session));
    }

    /// The schedule's menu is closed, which saves nothing (`menu_removed`).
    pub(crate) fn close_schedule(player: PlayerRef) {
        SESSIONS
            .with_borrow_mut(|m| m.remove(&player.uuid()))
            .unwrap();
    }

    /// A filter's menu saves a setting into `stack`.
    pub(crate) fn save(stack: &mut ItemStack, deny: Tag) {
        set_custom(stack, &[(BLACKLIST_KEY, Some(deny))]);
    }

    /// `stack` in the first ghost slot, as a click puts it there.
    pub(crate) fn put(host: &dyn Host, player: PlayerRef, stack: ItemStack) {
        SESSIONS.with_borrow_mut(|m| {
            m.get_mut(&player.uuid()).unwrap().menu.ghost[0] = Some(Held::of(host, stack));
        });
    }

    /// The first ghost slot: what it holds, and what the player is shown.
    pub(crate) fn ghost(host: &dyn Host, player: PlayerRef) -> [Option<ItemStack>; 2] {
        SESSIONS.with_borrow(|m| {
            let session = &m[&player.uuid()];
            let held = session.menu.ghost[0].as_ref().map(|g| g.stack.clone());
            [held, shown_ghosts(host, session).remove(0)]
        })
    }
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::*;
    use crate::platform::prelude::*;
    use crate::platform::testing::FakeHost;
    use crate::platform::{Backend, BackendRef, CreativeModeTabInfo, ItemKey};

    /// An attribute filter for items that hold `fluid`.
    pub(in crate::glue) fn holding(
        s: &crate::glue::trains::test_server::TestServer,
        fluid: &str,
    ) -> ItemStack {
        let mut filter = s.stack("create:attribute_filter", 1);
        let test = ("create:has_fluid".to_owned(), Some(fluid.to_owned()), false);
        write_attributes(&mut filter, Mode::WhitelistConj, &[test]);
        filter
    }

    struct CatalogHost;

    crate::platform::__mod_api_impl_host_areas!(CatalogHost, except(items));
    crate::platform::__mod_api_impl_backend_areas!(CatalogHost, except(items));
    impl Host for CatalogHost {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(crate::platform::__private::backend_ref(self))
        }
    }
    impl Backend for CatalogHost {}
    thread_local! {
        static CATALOG: std::cell::RefCell<Option<Arc<CreativeModeTabs>>> =
            const { std::cell::RefCell::new(None) };
    }

    impl ItemsHost for CatalogHost {
        fn max_damage(&self, _: ItemKey) -> Option<u32> {
            None
        }
        fn built_creative_tabs(
            &self,
        ) -> Result<Option<Arc<CreativeModeTabs>>, crate::platform::CreativeTabReadError> {
            Ok(CATALOG.with_borrow(Clone::clone))
        }
    }
    impl ItemsBackend for CatalogHost {
        fn creative_stack_key(&self, stack: &ItemStack) -> Option<ItemStack> {
            Some(stack.clone())
        }
    }

    #[test]
    fn item_group_membership_reads_the_built_catalog() {
        let mut fixture = FakeHost::new();
        let id = Identifier::parse("create:cogwheel").unwrap();
        fixture.registries.resolve_items([id.clone()]).unwrap();
        let stack = ItemStack::of(fixture.item_key(&id).unwrap());
        let probe = Looked {
            host: &CatalogHost,
            stack: &stack,
            id: id.to_string(),
        };
        let predicate = Attribute::InItemGroup("create:base".into());
        assert!(!probe.attribute(&predicate));
        let tab = CreativeModeTabInfo::new(
            "create:base".into(),
            true,
            Text::translate("itemGroup.create.base", Vec::new()),
            vec![stack.clone()],
            vec![stack.clone()],
        );
        CATALOG.set(Some(Arc::new(CreativeModeTabs::new(
            CreativeTabPermissions::Normal,
            vec![tab],
        ))));
        assert!(probe.attribute(&predicate));
        assert!(!probe.attribute(&Attribute::InItemGroup("create:palettes".into())));
        CATALOG.set(None);
    }

    #[test]
    fn an_enchantments_max_level_is_its_top_level_field() {
        let sharpness = r##"{"description":{"translate":"enchantment.minecraft.sharpness"},
            "effects":{"minecraft:damage":[{"effect":{"type":"minecraft:add",
            "value":{"type":"minecraft:linear","base":1.0,"per_level_above_first":0.5}}}]},
            "exclusive_set":"#minecraft:exclusive_set/damage","max_level":5,"weight":10}"##;
        assert_eq!(super::max_level(sharpness), Some(5));
        // A nested `max_level` is not the enchantment's.
        assert_eq!(
            super::max_level(r##"{"a":{"max_level":3},"max_level": 1}"##),
            Some(1)
        );
        assert_eq!(super::max_level(r##"{"text":"\"max_level\": 9"}"##), None);
    }

    fn custom_filter(
        s: &crate::glue::trains::test_server::TestServer,
        entries: &[(&str, Option<Tag>)],
    ) -> ItemStack {
        let mut list = s.stack("create:filter", 1);
        super::set_custom(&mut list, entries);
        list
    }

    /// #1201: another mod's bucket, its fluid met by nobody, and the recipes' items, whose
    /// recipes come after the filter was made.
    #[test]
    fn a_filter_finds_its_fluid_from_the_game_and_the_recipes_in_force() {
        use crate::api::filter::CompiledFilter;
        use crate::glue::fluids::handler::stack_of;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::FluidStack;

        isolated_assembly(
            "glue::items::filters::tests::a_filter_finds_its_fluid_from_the_game_and_the_recipes_in_force",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &[
                        "create:filter",
                        "create:attribute_filter",
                        "minecraft:honey_bottle",
                        "filterprobe:oil_bucket",
                    ],
                    |_| {},
                );
                s.fake
                    .registries
                    .fluid_bucket("filterprobe:oil", "filterprobe:oil_bucket");
                s.resolve_fluids(&["filterprobe:oil", "create:honey"]);
                let oil = FluidStack::new(s.fluid_key("filterprobe:oil").unwrap(), 1);
                let honey = stack_of(&s, Fluid::Honey, 1).unwrap();
                let bucket = s.stack("filterprobe:oil_bucket", 1);
                assert_eq!(Fluid::of_bucket("filterprobe:oil_bucket"), None);

                let mut holds_oil = s.stack("create:attribute_filter", 1);
                super::write_attributes(
                    &mut holds_oil,
                    Mode::WhitelistDisj,
                    &[(
                        "create:has_fluid".into(),
                        Some("filterprobe:oil".into()),
                        false,
                    )],
                );
                assert!(CompiledFilter::compile(&s, &holds_oil).test(&s, &bucket));

                let of_bucket = CompiledFilter::compile(&s, &bucket);
                assert!(!of_bucket.test_fluid(&s, &honey));
                assert!(of_bucket.test_fluid(&s, &oil));
                let encoded = super::encode_items(&s, &[Some(bucket)]);
                let deny = custom_filter(
                    &s,
                    &[
                        (ITEMS_KEY, Some(encoded)),
                        (BLACKLIST_KEY, Some(Tag::Byte(1))),
                    ],
                );
                let deny = CompiledFilter::compile(&s, &deny);
                assert!(!deny.test_fluid(&s, &oil) && deny.test_fluid(&s, &honey));

                let bottle = CompiledFilter::compile(&s, &s.stack("minecraft:honey_bottle", 1));
                assert!(!bottle.test_fluid(&s, &honey));
                recipes::install_emptying(&[("minecraft:honey_bottle", Fluid::Honey)]);
                assert!(bottle.test_fluid(&s, &honey) && !bottle.test_fluid(&s, &oil));
                recipes::install_emptying(&[]);
                assert!(!bottle.test_fluid(&s, &honey));
            },
        );
    }

    /// #1213: another mod's canister, no bucket and in no recipe, tells its fluid through its own
    /// handler, by itself and in a list.
    #[test]
    fn a_filter_finds_the_fluid_in_an_item_that_is_no_bucket() {
        use crate::api::filter::CompiledFilter;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{FluidStack, ITEM_FLUIDS, ItemComponentFluidTank};
        const CANISTER: &str = "filterprobe:canister";
        isolated_assembly(
            "glue::items::filters::tests::a_filter_finds_the_fluid_in_an_item_that_is_no_bucket",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &[filter::FILTER, CANISTER, "minecraft:stone"],
                    |r| {
                        r.item_capability(&ITEM_FLUIDS, CANISTER, |_, place| {
                            let tank = crate::platform::ComponentId::new("minecraft:custom_data")?;
                            Some(Box::new(ItemComponentFluidTank::new(
                                place.clone(),
                                tank,
                                4000,
                            )))
                        });
                    },
                );
                s.resolve_fluids(&["minecraft:water", "minecraft:lava"]);
                let [water, lava] = ["minecraft:water", "minecraft:lava"]
                    .map(|id| FluidStack::new(s.fluid_key(id).unwrap(), 1));
                let mut full = s.stack(CANISTER, 1);
                set_custom(
                    &mut full,
                    &[
                        ("id", Some(Tag::String("minecraft:lava".into()))),
                        ("amount", Some(Tag::Int(300))),
                    ],
                );
                let empty = s.stack(CANISTER, 1);
                let encoded = super::encode_items(&s, &[Some(empty.clone()), Some(full.clone())]);
                let deny = custom_filter(
                    &s,
                    &[
                        (ITEMS_KEY, Some(encoded)),
                        (BLACKLIST_KEY, Some(Tag::Byte(1))),
                    ],
                );
                let full_item = full.clone();
                let [full, empty, stone, deny] = [full, empty, s.stack("minecraft:stone", 1), deny]
                    .map(|stack| CompiledFilter::compile(&s, &stack));
                // A copy made before the item is asked hears the answer too.
                let copy = full.clone();
                super::ask_items(&mut s);
                for f in [&full, &copy] {
                    assert!(f.test_fluid(&s, &lava) && !f.test_fluid(&s, &water));
                }
                assert!(!deny.test_fluid(&s, &lava) && deny.test_fluid(&s, &water));
                // One made for this test alone knows what the item told before.
                let again = || CompiledFilter::compile(&s, &full_item);
                assert!(again().test_fluid(&s, &lava) && !again().test_fluid(&s, &water));
                super::forget_answers();
                assert!(!again().test_fluid(&s, &lava));
                for f in [&empty, &stone] {
                    assert!(!f.test_fluid(&s, &lava) && !f.test_fluid(&s, &water));
                }
            },
        );
    }

    /// `ShulkerLevels.FULL`: each slot holds as many as its own stack takes.
    #[test]
    fn a_shulker_box_is_full_by_its_stacks_own_size() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::items::filters::tests::a_shulker_box_is_full_by_its_stacks_own_size",
            || {
                let items = ["minecraft:shulker_box", "minecraft:stone"];
                let (s, _world) = TestServer::with_create(&[], &items);
                let level = |count: i32, own: Option<i32>| {
                    let slot = |i| {
                        let mut item = Compound::from([
                            ("id".into(), Tag::String("minecraft:stone".into())),
                            ("count".into(), Tag::Int(count)),
                        ]);
                        if let Some(own) = own {
                            let own = [("minecraft:max_stack_size".into(), Tag::Int(own))];
                            item.insert("components".into(), Tag::Compound(Compound::from(own)));
                        }
                        Tag::Compound(Compound::from([
                            ("slot".into(), Tag::Int(i)),
                            ("item".into(), Tag::Compound(item)),
                        ]))
                    };
                    let mut shulker = s.stack("minecraft:shulker_box", 1);
                    let slots = Tag::List((0..27).map(slot).collect());
                    let held = [("minecraft:container".into(), slots)];
                    shulker.set_components(Compound::from(held)).unwrap();
                    super::shulker_level(&s, &shulker, "minecraft:shulker_box")
                };
                assert_eq!(level(16, Some(16)), Some(i32::MAX));
                assert_eq!(level(16, None), Some(27));
                assert_eq!(level(64, None), Some(i32::MAX));
                assert_eq!(level(64, Some(99)), Some(27));
            },
        );
    }

    /// #1604: `FluidContentsAttribute` and `FLUID_CONTAINER` read another mod's item too, and no
    /// filter lets one through that wasn't asked yet, plain or inverted.
    #[test]
    fn an_attribute_filter_knows_what_another_mods_item_holds() {
        use crate::glue::fluids::item_tanks::tests::{CANISTER, filled, know, register};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::items::filters::tests::an_attribute_filter_knows_what_another_mods_item_holds",
            || {
                let items = ["create:attribute_filter", CANISTER, "minecraft:dirt"];
                let (mut s, _) = TestServer::with_extra_states_and_items(&[], &items, register);
                know(&mut s);
                let filter = |s: &TestServer, kind: &str, value: Option<&str>, inverted| {
                    let mut filter = s.stack("create:attribute_filter", 1);
                    let test = (kind.to_owned(), value.map(str::to_owned), inverted);
                    super::write_attributes(&mut filter, Mode::WhitelistConj, &[test]);
                    super::filter_of(s, &filter)
                };
                let lava = filter(&s, "create:has_fluid", Some("minecraft:lava"), false);
                let no_lava = filter(&s, "create:has_fluid", Some("minecraft:lava"), true);
                let container = filter(&s, "create:fluid_container", None, false);
                let of_lava = filled(&s, CANISTER, 1, "minecraft:lava", 3000);
                let of_water = filled(&s, CANISTER, 1, "minecraft:water", 1);
                let [empty, dirt] = [CANISTER, "minecraft:dirt"].map(|id| s.stack(id, 1));
                for stack in [&of_lava, &of_water, &empty] {
                    for f in [&lava, &no_lava] {
                        assert!(!super::passes(&s, Some(f), stack), "not asked yet");
                    }
                }
                let all = [&of_lava, &of_water, &empty, &dirt];
                for (f, passed) in [
                    (&lava, [true, false, false, false]),
                    (&no_lava, [false, true, true, true]),
                    (&container, [true, true, true, false]),
                ] {
                    super::forget_answers();
                    assert_eq!(all.map(|i| super::passes_on(&mut s, Some(f), i)), passed);
                    super::forget_answers();
                    let _ = all.map(|i| super::passes(&s, Some(f), i));
                    super::ask_items(&mut s);
                    assert_eq!(all.map(|i| super::passes(&s, Some(f), i)), passed);
                }
                super::ask_about(&mut s, &of_lava);
                let fluids = |stack| {
                    let lines = super::attributes_of(&s, stack).into_iter();
                    let of = lines.filter(|l| l.kind == "create:has_fluid");
                    of.map(|l| l.value.unwrap()).collect::<Vec<_>>()
                };
                assert_eq!(fluids(&of_lava), ["minecraft:lava"]);
                assert!(fluids(&empty).is_empty());
            },
        );
    }

    /// Another mod's attributes (`create::api::attributes`): offered after Create's for the item
    /// laid in the screen, tested by a filter that chose one, left out once they are gone or
    /// panicked.
    #[test]
    fn a_filter_tests_an_addons_attributes() {
        use crate::api::attributes::{
            AttributeType, MAX_VALUE, MAX_VALUES, RegisterError, Shown, register_attribute,
        };
        use crate::api::filter::CompiledFilter;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::items::filters::tests::a_filter_tests_an_addons_attributes",
            || {
                fn id(host: &dyn Host, stack: &ItemStack) -> String {
                    crate::glue::logistics::items::id_of(host, stack)
                }
                let edible =
                    AttributeType::flag("edible", |host, stack| id(host, stack).ends_with("bread"));
                let letter = AttributeType::valued(
                    "letter",
                    |host, stack| {
                        let id = id(host, stack);
                        let path = id.split_once(':').map_or("", |p| p.1);
                        path.chars().take(2).map(String::from).collect()
                    },
                    |host, stack, value| id(host, stack).contains(value),
                )
                .shown_as(|_, v| Shown::Key(format!("letter.{v}")));
                let boom = AttributeType::flag("boom", |_, _| panic!("boom"));
                register_attribute("test:edible", edible.clone()).unwrap();
                register_attribute("test:letter", letter).unwrap();
                register_attribute("test:boom", boom).unwrap();
                assert_eq!(
                    register_attribute("create:edible", edible.clone()),
                    Err(RegisterError::ReservedNamespace {
                        id: "create:edible".into()
                    })
                );
                assert!(register_attribute("edible", edible.clone()).is_err());

                let (s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &[
                        "create:attribute_filter",
                        "minecraft:bread",
                        "minecraft:dirt",
                    ],
                    |_| {},
                );
                let (bread, dirt) = (s.stack("minecraft:bread", 1), s.stack("minecraft:dirt", 1));
                let offered = |stack| {
                    let lines = super::attributes_of(&s, stack).into_iter();
                    let own = lines.filter(|l| l.kind.starts_with("test:"));
                    own.map(|l| (l.kind, l.value, l.key, l.arg, l.arg_key))
                        .collect::<Vec<_>>()
                };
                let line = |kind: &str, value: Option<&str>, key: &str, arg: Option<&str>| {
                    let own = |v: Option<&str>| v.map(str::to_owned);
                    let named = arg.is_some();
                    (kind.to_owned(), own(value), key.to_owned(), own(arg), named)
                };
                assert_eq!(
                    offered(&bread),
                    [
                        line("test:edible", None, "edible", None),
                        line("test:letter", Some("b"), "letter", Some("letter.b")),
                        line("test:letter", Some("r"), "letter", Some("letter.r")),
                    ]
                );
                assert_eq!(offered(&dirt).len(), 2);

                let filter = |tests: &[(&str, Option<&str>, bool)]| {
                    let mut filter = s.stack("create:attribute_filter", 1);
                    let own = |(k, v, i): &(&str, Option<&str>, bool)| {
                        ((*k).to_owned(), v.map(str::to_owned), *i)
                    };
                    let tests: Vec<_> = tests.iter().map(own).collect();
                    super::write_attributes(&mut filter, Mode::WhitelistConj, &tests);
                    let filter = CompiledFilter::compile(&s, &filter);
                    [&bread, &dirt].map(|stack| filter.test(&s, stack))
                };
                assert_eq!(filter(&[("test:edible", None, false)]), [true, false]);
                assert_eq!(filter(&[("test:edible", None, true)]), [false, true]);
                assert_eq!(filter(&[("test:letter", Some("d"), false)]), [true, true]);
                assert_eq!(
                    filter(&[("test:letter", Some("dirt"), false)]),
                    [false, true]
                );
                // Too long or too many for the screen's message.
                let long = AttributeType::valued(
                    "long",
                    |_, _| {
                        let mut all = vec!["x".repeat(MAX_VALUE + 1), "y".repeat(MAX_VALUE)];
                        all.extend((0..2 * MAX_VALUES).map(|i| i.to_string()));
                        all
                    },
                    |_, _, _| true,
                )
                .shown_as(|_, v| Shown::Text(format!("{v}{}", "\u{e9}".repeat(MAX_VALUE))));
                register_attribute("test:long", long).unwrap();
                let lines = super::attributes_of(&s, &dirt).into_iter();
                let lines: Vec<_> = lines.filter(|l| l.kind == "test:long").collect();
                assert_eq!(lines.len(), MAX_VALUES);
                assert_eq!(lines[0].value, Some("y".repeat(MAX_VALUE)));
                assert!(lines.iter().all(|l| {
                    let arg = l.arg.as_ref().unwrap().len();
                    (MAX_VALUE - 1..=MAX_VALUE).contains(&arg)
                }));
                let sent = filter_screen::ToClient::Options(lines);
                let read = filter_screen::ToClient::decode(&sent.encode());
                assert_eq!(read, Some(sent));

                // One that panics while a filter tests it is left out of that test, and of the
                // next, also inverted.
                let late = AttributeType::flag("late", |_, _| panic!("late"));
                register_attribute("test:late", late).unwrap();
                let mut stack = s.stack("create:attribute_filter", 1);
                let late = ("test:late".to_owned(), None, true);
                super::write_attributes(&mut stack, Mode::WhitelistDisj, &[late]);
                let late = CompiledFilter::compile(&s, &stack);
                assert_eq!([&dirt, &dirt].map(|d| late.test(&s, d)), [false, false]);
                // Neither does the filter's screen list it.
                assert_eq!(super::spec(&s, &stack).attributes, Some(Vec::new()));
                // Registered again, it is tested again.
                let mended = AttributeType::flag("late", |_, _| false);
                register_attribute("test:late", mended).unwrap();
                let late = CompiledFilter::compile(&s, &stack);
                assert_eq!([&dirt, &dirt].map(|d| late.test(&s, d)), [true, true]);

                // Registered again, it is another where it stood.
                let twig = AttributeType::flag("twig", |_, _| true);
                register_attribute("test:edible", twig).unwrap();
                let twig = line("test:edible", None, "twig", None);
                assert_eq!(offered(&dirt).first(), Some(&twig));
                register_attribute("test:edible", edible).unwrap();

                // Gone, or dropped for its panic: the filter is what is left of it.
                for gone in ["test:gone", "test:boom"] {
                    let both = [("test:edible", None, false), (gone, None, false)];
                    assert_eq!(filter(&both), [true, false], "{gone}");
                }
            },
        );
    }

    #[test]
    fn an_attribute_is_chosen_once_and_only_if_offered() {
        let own = |kind: &str, value: &str| (kind.to_owned(), Some(value.to_owned()));
        let options = [own("mymod:a", "1"), own("mymod:a", "2")];
        let mut chosen = Vec::new();
        for (value, inverted) in [
            ("1", false),
            ("1", false),
            ("1", true),
            ("2", true),
            ("3", false),
        ] {
            let (kind, value) = own("mymod:a", value);
            super::choose(&options, &mut chosen, (kind, value, inverted));
        }
        let kept: Vec<_> = chosen
            .iter()
            .map(|c| (c.1.as_deref().unwrap(), c.2))
            .collect();
        assert_eq!(kept, [("1", false), ("2", true)]);
    }

    /// #1202: what the menu saves once every item is taken out of a deny list.
    #[test]
    fn an_emptied_deny_list_passes_everything() {
        use crate::api::filter::CompiledFilter;
        use crate::glue::fluids::handler::stack_of;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::items::filters::tests::an_emptied_deny_list_passes_everything",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &["create:filter", "minecraft:iron_ingot"],
                    |_| {},
                );
                s.resolve_fluids(&["minecraft:water"]);
                let iron = s.stack("minecraft:iron_ingot", 1);
                let water = stack_of(&s, Fluid::Water, 1).unwrap();
                for deny in [true, false] {
                    let emptied = custom_filter(
                        &s,
                        &[
                            (ITEMS_KEY, None),
                            (RESPECT_NBT_KEY, Some(Tag::Byte(0))),
                            (BLACKLIST_KEY, Some(Tag::Byte(i8::from(deny)))),
                        ],
                    );
                    let filter = CompiledFilter::compile(&s, &emptied);
                    assert_eq!(filter.test(&s, &iron), deny);
                    assert_eq!(filter.test_fluid(&s, &water), deny);
                    assert_eq!(
                        filter.item(&s).map(|i| super::components(&i)),
                        Some(super::components(&emptied))
                    );
                }
            },
        );
    }

    /// Lists in lists, each read as it is when it stands in a slot itself.
    #[test]
    fn a_list_in_a_list_keeps_its_settings() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};

        isolated_assembly(
            "glue::items::filters::tests::a_list_in_a_list_keeps_its_settings",
            || {
                let (s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &["create:filter", "minecraft:iron_ingot", "minecraft:dirt"],
                    |_| {},
                );
                let (iron, dirt) = (
                    s.stack("minecraft:iron_ingot", 1),
                    s.stack("minecraft:dirt", 1),
                );
                let list = |held: ItemStack, deny| {
                    let held = super::encode_items(&s, &[None, Some(held)]);
                    let deny = Tag::Byte(i8::from(deny));
                    custom_filter(&s, &[(ITEMS_KEY, Some(held)), (BLACKLIST_KEY, Some(deny))])
                };
                let mut nested = list(iron.clone(), true);
                for _ in 0..100 {
                    nested = list(nested, false);
                }
                let passes =
                    |f: &ItemStack, item| super::filter_of(&s, f).test(&Looked::new(&s, item));
                assert!(passes(&nested, &dirt) && !passes(&nested, &iron));
                let nested = list(nested, true);
                assert!(!passes(&nested, &dirt) && passes(&nested, &iron));
                // A blank filter in a list matches itself, as one in a slot does.
                let blank = s.stack("create:filter", 1);
                let held = list(blank.clone(), false);
                assert!(passes(&held, &blank) && !passes(&held, &dirt));
            },
        );
    }

    /// `makeSummary` of `FilterItem`, `ListFilterItem`, `AttributeFilterItem` and
    /// `PackageFilterItem`.
    #[test]
    fn a_filters_tooltip_names_its_first_four() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::text::TextContent;

        isolated_assembly(
            "glue::items::filters::tests::a_filters_tooltip_names_its_first_four",
            || {
                let (s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &["create:filter", "create:attribute_filter", "minecraft:dirt"],
                    |_| {},
                );
                let lines = |stack: &ItemStack| {
                    let plain = |line: &Text| match &line.content {
                        TextContent::Literal(text) => text.clone(),
                        other => panic!("{other:?}"),
                    };
                    let lines = super::summary(&s, stack).into_iter();
                    let whole = lines
                        .map(|l| plain(&l) + &l.children.iter().map(plain).collect::<String>());
                    whole.collect::<Vec<_>>()
                };
                let list = |held: usize, gap: usize, deny| {
                    let mut slots = vec![None; gap];
                    slots.extend(vec![Some(s.stack("minecraft:dirt", 1)); held]);
                    let slots = super::encode_items(&s, &slots);
                    let deny = Tag::Byte(i8::from(deny));
                    custom_filter(&s, &[(ITEMS_KEY, Some(slots)), (BLACKLIST_KEY, Some(deny))])
                };
                let (allow, deny) = (
                    "create.gui.filter.allow_list",
                    "create.gui.filter.deny_list",
                );
                let (dirt, more) = ("- minecraft:dirt", "- ...");
                assert!(lines(&s.stack("create:filter", 1)).is_empty());
                assert_eq!(lines(&list(2, 3, false)), [allow, dirt, dirt]);
                assert_eq!(
                    lines(&list(5, 0, true)),
                    [deny, dirt, dirt, dirt, dirt, more]
                );
            },
        );
    }

    #[test]
    fn api_compiled_filter_matches_items_fluids_and_nbt() {
        use crate::api::filter::{CompiledFilter, is_filter_stack};
        use crate::glue::fluids::handler::stack_of;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::{FluidIdentity, FluidStack};
        use create_engine::potion::Contents;
        use create_engine::tank::{Bottle, Fluid, Potion};

        isolated_assembly(
            "glue::items::filters::tests::api_compiled_filter_matches_items_fluids_and_nbt",
            || {
                let (mut s, _) = TestServer::with_extra_states_and_items(
                    &[],
                    &[
                        "create:filter",
                        "create:attribute_filter",
                        "create:package_filter",
                        "create:cardboard_package_10x12",
                        "minecraft:iron_ingot",
                        "minecraft:gold_ingot",
                        "minecraft:dirt",
                        "minecraft:water_bucket",
                        "minecraft:splash_potion",
                    ],
                    |_| {},
                );
                s.resolve_fluids(&["minecraft:water", "minecraft:lava", Fluid::POTION_ID]);
                let water = stack_of(&s, Fluid::Water, 1000).unwrap();
                let lava = stack_of(&s, Fluid::Lava, 1000).unwrap();
                let swiftness = Potion::new(Contents::of("minecraft:swiftness"), Bottle::Splash);
                let potion = stack_of(&s, Fluid::Potion(swiftness), 250).unwrap();
                let other_potion = stack_of(
                    &s,
                    Fluid::Potion(Potion::new(
                        Contents::of("minecraft:healing"),
                        Bottle::Regular,
                    )),
                    250,
                )
                .unwrap();
                let missing = FluidStack {
                    fluid: FluidIdentity::of_name("filterprobe:missing").unwrap(),
                    amount: 1,
                    components: None,
                };
                assert!(missing.key().is_none(), "the probe fluid is not registered");
                let iron = s.stack("minecraft:iron_ingot", 1);
                let gold = s.stack("minecraft:gold_ingot", 1);
                let dirt = s.stack("minecraft:dirt", 1);
                let water_bucket = s.stack("minecraft:water_bucket", 1);
                let mut splash_swiftness = s.stack("minecraft:splash_potion", 1);
                let mut contents = crate::platform::Compound::new();
                contents.insert(
                    "minecraft:potion_contents".into(),
                    crate::glue::logistics::items::contents_tag(&Contents::of(
                        "minecraft:swiftness",
                    ))
                    .unwrap(),
                );
                splash_swiftness.apply_components(&contents).unwrap();
                let list_filter = s.stack("create:filter", 1);
                let attr_filter = s.stack("create:attribute_filter", 1);
                let pkg_filter = s.stack("create:package_filter", 1);
                let mut named = iron.clone();
                let mut patch = crate::platform::Compound::new();
                patch.insert("minecraft:custom_name".into(), Tag::String("Iron".into()));
                named.apply_components(&patch).unwrap();

                assert!(!is_filter_stack(&s, &iron));
                assert!(is_filter_stack(&s, &list_filter));
                assert!(is_filter_stack(&s, &attr_filter));
                assert!(is_filter_stack(&s, &pkg_filter));

                let blank_filter = CompiledFilter::compile(&s, &list_filter);
                assert!(blank_filter.is_filter_item());
                assert!(blank_filter.test(&s, &list_filter));
                assert!(!blank_filter.test(&s, &iron));
                assert!(!blank_filter.test_fluid(&s, &water));

                let plain = CompiledFilter::compile(&s, &iron);
                assert!(!plain.is_filter_item());
                assert!(plain.test(&s, &iron));
                assert!(!plain.test(&s, &gold));
                assert!(plain.test_exact(&s, &named, false));
                assert!(!plain.test_exact(&s, &named, true));
                // `test` ignores components: the named iron passes the plain iron.
                assert!(plain.test(&s, &named));
                assert!(!plain.test_fluid(&s, &water));

                let bucket_filter = CompiledFilter::compile(&s, &water_bucket);
                assert!(bucket_filter.test_fluid(&s, &water));
                assert!(!bucket_filter.test_fluid(&s, &lava));
                assert!(!bucket_filter.test_fluid(&s, &potion));
                // A fluid the game doesn't have registered never matches.
                assert!(!bucket_filter.test_fluid(&s, &missing));

                // A potion bottle matches the potion fluid with its contents and bottle.
                let potion_filter = CompiledFilter::compile(&s, &splash_swiftness);
                assert!(potion_filter.test_fluid(&s, &potion));
                assert!(!potion_filter.test_fluid(&s, &other_potion));
                assert!(!potion_filter.test_fluid(&s, &water));
                assert!(!potion_filter.test_fluid(&s, &missing));

                // A list filter's allow/deny rules and NBT round-trip.
                let mut list = list_filter.clone();
                super::set_custom(
                    &mut list,
                    &[
                        (
                            ITEMS_KEY,
                            Some(super::encode_items(
                                &s,
                                &[Some(iron.clone()), Some(gold.clone())],
                            )),
                        ),
                        (RESPECT_NBT_KEY, Some(Tag::Byte(0))),
                        (BLACKLIST_KEY, Some(Tag::Byte(0))),
                    ],
                );
                let compiled_list = CompiledFilter::compile(&s, &list);
                assert!(compiled_list.is_filter_item());
                assert!(compiled_list.test(&s, &iron));
                assert!(compiled_list.test(&s, &gold));
                assert!(!compiled_list.test(&s, &dirt));
                let saved_list = compiled_list.to_nbt(&s).expect("list filter serializes");
                let restored_list =
                    CompiledFilter::from_nbt(&s, &saved_list).expect("list filter restores");
                assert!(restored_list.test(&s, &gold));
                assert!(!restored_list.test(&s, &dirt));

                // A deny list respecting components rejects the plain iron but lets the named
                // iron through; a list entry's stored `respect_nbt` wins over `test_exact`.
                let mut deny = list_filter.clone();
                super::set_custom(
                    &mut deny,
                    &[
                        (
                            ITEMS_KEY,
                            Some(super::encode_items(&s, &[Some(iron.clone())])),
                        ),
                        (RESPECT_NBT_KEY, Some(Tag::Byte(1))),
                        (BLACKLIST_KEY, Some(Tag::Byte(1))),
                    ],
                );
                let compiled_deny = CompiledFilter::compile(&s, &deny);
                assert!(!compiled_deny.test(&s, &iron));
                assert!(compiled_deny.test(&s, &named));
                assert!(compiled_deny.test(&s, &gold));

                let mut named_list = list_filter.clone();
                super::set_custom(
                    &mut named_list,
                    &[
                        (
                            ITEMS_KEY,
                            Some(super::encode_items(&s, &[Some(named.clone())])),
                        ),
                        (RESPECT_NBT_KEY, Some(Tag::Byte(1))),
                        (BLACKLIST_KEY, Some(Tag::Byte(0))),
                    ],
                );
                let compiled_named_list = CompiledFilter::compile(&s, &named_list);
                assert!(!compiled_named_list.test_exact(&s, &iron, false));
                assert!(compiled_named_list.test_exact(&s, &named, false));

                let mut bucket_list = list_filter.clone();
                super::set_custom(
                    &mut bucket_list,
                    &[
                        (
                            ITEMS_KEY,
                            Some(super::encode_items(&s, &[Some(water_bucket.clone())])),
                        ),
                        (RESPECT_NBT_KEY, Some(Tag::Byte(0))),
                        (BLACKLIST_KEY, Some(Tag::Byte(0))),
                    ],
                );
                let compiled_bucket_list = CompiledFilter::compile(&s, &bucket_list);
                assert!(compiled_bucket_list.test_fluid(&s, &water));
                assert!(!compiled_bucket_list.test_fluid(&s, &lava));
                assert!(!compiled_bucket_list.test_fluid(&s, &potion));
                assert!(!compiled_bucket_list.test_fluid(&s, &missing));

                // A deny list holding only a water bucket lets a potion through (Create's
                // `ListFilterItemStack`), and lava, but not water.
                let mut bucket_deny = list_filter.clone();
                super::set_custom(
                    &mut bucket_deny,
                    &[
                        (
                            ITEMS_KEY,
                            Some(super::encode_items(&s, &[Some(water_bucket.clone())])),
                        ),
                        (RESPECT_NBT_KEY, Some(Tag::Byte(0))),
                        (BLACKLIST_KEY, Some(Tag::Byte(1))),
                    ],
                );
                let compiled_bucket_deny = CompiledFilter::compile(&s, &bucket_deny);
                assert!(compiled_bucket_deny.test_fluid(&s, &potion));
                assert!(compiled_bucket_deny.test_fluid(&s, &lava));
                assert!(!compiled_bucket_deny.test_fluid(&s, &water));

                // A list's potion entry: with `respect_nbt` only that potion, without any potion.
                for (respect, other_passes) in [(1, false), (0, true)] {
                    let mut potion_list = list_filter.clone();
                    super::set_custom(
                        &mut potion_list,
                        &[
                            (
                                ITEMS_KEY,
                                Some(super::encode_items(&s, &[Some(splash_swiftness.clone())])),
                            ),
                            (RESPECT_NBT_KEY, Some(Tag::Byte(respect))),
                            (BLACKLIST_KEY, Some(Tag::Byte(0))),
                        ],
                    );
                    let compiled_potion_list = CompiledFilter::compile(&s, &potion_list);
                    assert!(compiled_potion_list.test_fluid(&s, &potion));
                    assert_eq!(
                        compiled_potion_list.test_fluid(&s, &other_potion),
                        other_passes
                    );
                    assert!(!compiled_potion_list.test_fluid(&s, &water));
                }

                // An attribute filter (whitelist of the `renamed` attribute).
                let mut attr = attr_filter.clone();
                super::write_attributes(
                    &mut attr,
                    Mode::WhitelistDisj,
                    &[("create:renamed".into(), None, false)],
                );
                let compiled_attr = CompiledFilter::compile(&s, &attr);
                assert!(compiled_attr.is_filter_item());
                assert!(compiled_attr.test(&s, &named));
                assert!(!compiled_attr.test(&s, &iron));

                // A package filter matches packages by address.
                let mut pkg = pkg_filter.clone();
                super::set_custom(
                    &mut pkg,
                    &[(
                        create_engine::package::ADDRESS_KEY,
                        Some(Tag::String("North".into())),
                    )],
                );
                let mut boxed = s.stack("create:cardboard_package_10x12", 1);
                super::set_custom(
                    &mut boxed,
                    &[(
                        create_engine::package::ADDRESS_KEY,
                        Some(Tag::String("North".into())),
                    )],
                );
                let compiled_pkg = CompiledFilter::compile(&s, &pkg);
                assert!(compiled_pkg.is_filter_item());
                assert!(compiled_pkg.test(&s, &boxed));
                assert!(!compiled_pkg.test(&s, &iron));

                let saved = plain.to_nbt(&s).expect("filter serializes to NBT");
                let restored = CompiledFilter::from_nbt(&s, &saved).expect("filter restores");
                assert!(restored.test(&s, &iron));
                assert!(!restored.test(&s, &gold));
                // The stack comes back: any with its count, a filter item as one.
                let several = CompiledFilter::compile(&s, &s.stack("minecraft:iron_ingot", 5));
                assert_eq!(several.item(&s).map(|i| i.count()), Some(5));
                let filters = CompiledFilter::compile(&s, &s.stack("create:filter", 5));
                assert_eq!(filters.item(&s).map(|i| i.count()), Some(1));
                let old = CompiledFilter::from_nbt(&s, &Tag::String("minecraft:iron_ingot".into()))
                    .expect("plain item id restores");
                assert!(old.test(&s, &iron));
                assert!(CompiledFilter::from_nbt(&s, &Tag::Int(1)).is_none());
                let mut unknown = saved;
                let Tag::Compound(c) = &mut unknown else {
                    panic!("a saved stack is a compound");
                };
                c.insert("id".into(), Tag::String("filterprobe:missing".into()));
                assert!(CompiledFilter::from_nbt(&s, &unknown).is_none());
            },
        );
    }
}
