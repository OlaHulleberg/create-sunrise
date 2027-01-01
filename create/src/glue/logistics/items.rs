//! Stacks as Create's logistics move them: the engine names an item by its id and a count, the
//! game holds `ItemStack`s in block entity slots and in other mods' and vanilla's containers,
//! reached through the `ITEMS` capability in transactions.

use super::super::server::ServerLevel;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    BlockEntityRef, Capability, Compound, Direction, EntityRef, Host, HostTransaction, ITEMS,
    Identifier, ItemResource, ItemStack, ResourceHandler, ServerHost, Tag,
};
use create_engine::kinetics::Dir;
use create_engine::potion::Contents;
use std::hash::{DefaultHasher, Hash, Hasher};

/// An `ITEMS` handler.
pub type Items = Capability<dyn ResourceHandler<ItemResource>>;

/// The game's face `d`.
pub fn face(d: Dir) -> Direction {
    Direction::ALL[d as usize]
}

/// The id of `stack`'s item (`minecraft:stone`).
pub fn id_of(host: &dyn Host, stack: &ItemStack) -> String {
    stack.item().name(host)
}

/// `stack` as the engine's belts, arms and ejectors name it (`create_engine::arm::item_id`):
/// its item id; a potion with its whole contents (`tank::potion_item`, as spouts and drains
/// name it); and any other stack with components (a package's address and contents, a name, an
/// enchantment, a potion's other components) followed by `#` and the hex of its item NBT, so
/// that moving it keeps them all.
pub fn key_of(host: &dyn Host, stack: &ItemStack) -> String {
    let id = id_of(host, stack);
    if !has_components(stack) {
        return id;
    }
    let potion = potion_name(host, stack);
    if potion.is_some() && only_potion_contents(stack) {
        return potion.unwrap_or(id);
    }
    let Some(mut nbt) = with_count(stack, 1).and_then(|s| s.to_nbt(host)) else {
        return id;
    };
    nbt.remove(&"count".into());
    let Ok(bytes) = crate::platform::Tag::Compound(nbt).to_network_bytes() else {
        return id;
    };
    let mut key = potion.unwrap_or(id);
    key.push('#');
    super::names::push_hex(&mut key, &bytes);
    key
}

/// `count` of item `id` (or of a stack named by `key_of`, its components kept; or a potion
/// named with its contents, `tank::potion_item`, as a spout fills one on a belt); None for an
/// unknown item or a zero count.
pub fn stack_of(host: &dyn Host, id: &str, count: u32) -> Option<ItemStack> {
    if id.contains('#') {
        let stack = super::names::held_stack(host, id)?;
        return with_count(&stack, count);
    }
    let (id, contents) = match create_engine::tank::split_potion_item(id) {
        Some((id, c)) => (id, Some(Contents::decode(c)?)),
        None => (id, None),
    };
    let key = host.item_key(&Identifier::parse(id).ok()?)?;
    let mut stack = ItemStack::new(key, count)?;
    // `PotionFluidHandler.fillBottle`: the bottle holds the fluid's contents (none: empty).
    if let Some(tag) = contents.as_ref().and_then(contents_tag) {
        let patch = crate::platform::Compound::from([(POTION_CONTENTS.into(), tag)]);
        let _ = stack.set_components(patch);
    }
    Some(stack)
}

/// The item component a potion's contents are in.
pub const POTION_CONTENTS: &str = "minecraft:potion_contents";

/// A potion bottle as spouts, drains and tanks name it (`tank::potion_item`): its item and its
/// whole `potion_contents` (`PotionFluidHandler.getFluidFromPotionItem` reads nothing else);
/// None for any other item.
pub fn potion_name(host: &dyn Host, stack: &ItemStack) -> Option<String> {
    let id = id_of(host, stack);
    create_engine::tank::Bottle::of_item(&id)?;
    let contents = stack
        .components()
        .and_then(|c| c.as_nbt().get(&POTION_CONTENTS.into()).map(contents_of_tag))
        .unwrap_or_default();
    Some(create_engine::tank::potion_item(&id, &contents.encode()))
}

/// Whether a stack's only component is its `potion_contents` (undamaged).
fn only_potion_contents(stack: &ItemStack) -> bool {
    !stack.is_damaged()
        && stack.components().is_some_and(|c| {
            let nbt = c.as_nbt();
            nbt.len() == 1 && nbt.get(&POTION_CONTENTS.into()).is_some()
        })
}

/// `PotionContents` as its codec reads `tag`: a lone potion's id, or a compound of `potion`,
/// `custom_color`, `custom_name` and `custom_effects` (kept whole; their ids, amplifiers and
/// `show_particles` read for the colour).
pub fn contents_of_tag(tag: &crate::platform::Tag) -> Contents {
    use crate::platform::Tag;
    let text = |t: Option<&Tag>| match t {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    let int = |t: Option<&Tag>| match t {
        Some(Tag::Byte(v)) => Some(i32::from(*v)),
        Some(Tag::Short(v)) => Some(i32::from(*v)),
        Some(Tag::Int(v)) => Some(*v),
        Some(Tag::Long(v)) => Some(*v as i32),
        _ => None,
    };
    let c = match tag {
        Tag::String(s) => return Contents::of(&s.to_string_lossy()),
        Tag::Compound(c) => c,
        _ => return Contents::default(),
    };
    let mut out = Contents {
        potion: text(c.get(&"potion".into())),
        custom_color: int(c.get(&"custom_color".into())),
        custom_name: text(c.get(&"custom_name".into())),
        ..Contents::default()
    };
    if let Some(list @ Tag::List(effects)) = c.get(&"custom_effects".into())
        && !effects.is_empty()
    {
        out.custom_effects = list.to_network_bytes().unwrap_or_default();
        out.effects = effects
            .iter()
            .filter_map(|e| {
                let Tag::Compound(e) = e else { return None };
                Some(create_engine::potion::Effect {
                    id: text(e.get(&"id".into()))?,
                    amplifier: int(e.get(&"amplifier".into())).unwrap_or(0),
                    visible: int(e.get(&"show_particles".into())).unwrap_or(1) != 0,
                })
            })
            .collect();
    }
    out
}

/// The `potion_contents` tag of `c`; None for `PotionContents.EMPTY` (the component left out,
/// `PotionFluid.addPotionToFluidStack`).
pub fn contents_tag(c: &Contents) -> Option<crate::platform::Tag> {
    use crate::platform::Tag;
    if c.is_empty() {
        return None;
    }
    let mut out = crate::platform::Compound::new();
    if let Some(p) = &c.potion {
        out.insert("potion".into(), Tag::String(p.as_str().into()));
    }
    if let Some(color) = c.custom_color {
        out.insert("custom_color".into(), Tag::Int(color));
    }
    if !c.custom_effects.is_empty()
        && let Some(effects) = super::names::kept_tag(&c.custom_effects)
    {
        out.insert("custom_effects".into(), effects);
    }
    if let Some(n) = &c.custom_name {
        out.insert("custom_name".into(), Tag::String(n.as_str().into()));
    }
    Some(Tag::Compound(out))
}

/// The item id of a stack's name (`key_of`), or of a potion named with its contents
/// (`tank::potion_item`).
pub(crate) fn base(id: &str) -> &str {
    let id = create_engine::arm::item_id(id);
    create_engine::tank::split_potion_item(id).map_or(id, |(item, _)| item)
}

/// Whether item `id` is in item tag `tag`.
fn in_tag(host: &dyn Host, id: &str, tag: &str) -> bool {
    let (Ok(item), Ok(tag)) = (Identifier::parse(base(id)), Identifier::parse(tag)) else {
        return false;
    };
    let Some(item) = host.item_key(&item) else {
        return false;
    };
    let tags = host.tags();
    tags.key(&tag)
        .and_then(|t| tags.is_in_tag(item, t.typed()))
        .unwrap_or(false)
}

/// `BeltHelper.isItemUpright`: items of `create:upright_on_belt` and items holding fluid
/// (`FluidHandler.ITEM`) stand, unless also in `create:not_upright_on_belt`.
pub fn upright(host: &dyn Host, id: &str) -> bool {
    (holds_fluid(id) || in_tag(host, id, "create:upright_on_belt"))
        && !in_tag(host, id, "create:not_upright_on_belt")
}

/// Whether an item carries a fluid of its own (`Capabilities.FluidHandler.ITEM` in Create): the
/// empty bucket and the bucket of each fluid the port's tanks know (`tank::Fluid::of_bucket`),
/// as the item filter's `fluid_container` reads it. Bottles and potions are Create's
/// `PotionFluidHandler`'s, not an item's own fluid; they stand by `create:upright_on_belt`.
fn holds_fluid(id: &str) -> bool {
    let id = base(id);
    id == "minecraft:bucket" || create_engine::tank::Fluid::of_bucket(id).is_some()
}

/// [`slot_limit`] of the stack `name` names ([`key_of`]).
pub fn stack_limit(host: &dyn Host, name: &str) -> u8 {
    static MARK: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let mut hex = String::new();
        super::names::push_hex(&mut hex, MAX_STACK_SIZE.as_bytes());
        hex
    });
    // Few stacks have a size of their own, and a name can hold megabytes.
    let own = name
        .split_once('#')
        .is_some_and(|(_, c)| c.contains(&*MARK));
    let stack = stack_of(host, if own { name } else { base(name) }, 1);
    stack.map_or(64, |s| slot_limit(host, &s)) as u8
}

/// Whether `id` is a block's item (`instanceof BlockItem`). A client's drawing asks the item's
/// model instead (`ClientHost::item_uses_block_light`); this is for what has no resolved model,
/// such as the arm's `BlockItem` test.
pub fn is_block_item(host: &dyn Host, id: &str) -> bool {
    Identifier::parse(base(id))
        .ok()
        .and_then(|i| host.item_key(&i))
        .is_some_and(|k| host.item_block(k).is_some())
}

/// Whether a stack carries components (or damage), which its name then holds.
pub fn has_components(stack: &ItemStack) -> bool {
    stack.components().is_some() || stack.is_damaged()
}

/// `TransportedItemStack`'s `R.nextInt(360)`: Create's shared random; any angle will do.
pub fn random_angle(lv: &ServerLevel<'_>, pos: [i32; 3]) -> i32 {
    let mut x = (lv.game_time() as u64)
        ^ (pos[0] as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (pos[2] as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (pos[1] as u64) << 40;
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x % 360) as i32
}

/// The block entity at `pos`.
pub fn entity(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Option<BlockEntityRef> {
    lv.host.block_entity(lv.level, pos)
}

/// Slot `slot` of the block entity at `pos`.
pub fn slot(lv: &ServerLevel<'_>, pos: [i32; 3], slot: u32) -> Option<ItemStack> {
    entity(lv, pos)?.item_slot(&*lv.host, slot).ok().flatten()
}

/// The first `n` slots of the block entity at `pos`; None without one.
pub fn slots(lv: &ServerLevel<'_>, pos: [i32; 3], n: u32) -> Option<Vec<Option<ItemStack>>> {
    let e = entity(lv, pos)?;
    Some(
        (0..n)
            .map(|i| e.item_slot(&*lv.host, i).ok().flatten())
            .collect(),
    )
}

/// Sets one slot of the block entity at `pos` (`ServerLevel::set_slots`): whether it committed.
#[must_use]
pub fn set_slot(lv: &mut ServerLevel<'_>, pos: [i32; 3], i: u32, stack: Option<ItemStack>) -> bool {
    lv.set_slots(pos, &[(i as usize, stack)])
}

/// `count` of `stack` (its components kept).
pub fn with_count(stack: &ItemStack, count: u32) -> Option<ItemStack> {
    let mut s = stack.clone();
    s.set_count(count).ok()?;
    Some(s)
}

/// `stack` in pieces of at most `most` (the whole stack when it fits).
pub fn pieces(stack: &ItemStack, most: u32) -> Vec<ItemStack> {
    let mut out = Vec::new();
    let mut left = stack.count();
    while left > 0 {
        let n = left.min(most.max(1));
        match with_count(stack, n) {
            Some(piece) => out.push(piece),
            None => break,
        }
        left -= n;
    }
    out
}

/// `stack` as the game takes it: in pieces of at most its stack size (its own
/// `max_stack_size`, else its item's). Java's belts and item entities hold any count; the game
/// refuses a larger stack (`StackWriteError::CountExceeded`).
pub fn full_stacks(host: &dyn Host, stack: &ItemStack) -> Vec<ItemStack> {
    pieces(stack, max_stack(host, stack))
}

const MAX_STACK_SIZE: &str = "minecraft:max_stack_size";

/// `ItemStack.getMaxStackSize`: the stack's own `max_stack_size`, else its item's. Whatever asks
/// how high a stack goes asks here.
pub fn max_stack(host: &dyn Host, stack: &ItemStack) -> u32 {
    max_stack_or(stack, || host.max_stack_size(stack.item()))
}

/// [`max_stack`] with the item's own from `of_item`.
pub fn max_stack_or(stack: &ItemStack, of_item: impl FnOnce() -> Option<u32>) -> u32 {
    let own = |c: &Compound| match c.get(&MAX_STACK_SIZE.into()) {
        Some(Tag::Int(n)) => u32::try_from(*n).ok(),
        // Taken off the stack: `getOrDefault(MAX_STACK_SIZE, 1)`.
        _ => c
            .contains_key(&"!minecraft:max_stack_size".into())
            .then_some(1),
    };
    let own = stack.components().and_then(|c| own(c.as_nbt()));
    own.or_else(of_item).unwrap_or(64).max(1)
}

/// How many of `stack` a slot of 64 holds.
pub fn slot_limit(host: &dyn Host, stack: &ItemStack) -> u32 {
    max_stack(host, stack).min(64)
}

/// The `ITEMS` handler of the block at `pos` reached through `side`.
pub fn items_at(lv: &mut ServerLevel<'_>, pos: [i32; 3], side: Option<Direction>) -> Option<Items> {
    lv.level.capability(&mut *lv.host, &ITEMS, pos, side)
}

/// `ItemHandlerHelper.insertItemStacked` into `to`, in `tx`: onto the same items first, then
/// into empty indices. How much went in.
pub(crate) fn insert_stacked(
    host: &mut dyn ServerHost,
    tx: &crate::platform::TransactionContext,
    to: &Items,
    resource: &ItemResource,
    count: u32,
    limit: u32,
) -> Result<u32, ()> {
    let size = to.size(host);
    let view: Vec<Option<(bool, u32)>> = (0..size)
        .map(|i| {
            to.resource(host, i)
                .map(|r| (r == *resource, to.amount(host, i)))
        })
        .collect();
    let mut went = 0;
    for (i, n) in create_engine::vault::insert_stacked(&view, count, limit) {
        went += to.insert_at(host, tx, i, resource, n).map_err(|_| ())?;
    }
    // An index the plan counted on refused: the rest goes wherever it goes.
    if went < count {
        went += to
            .insert(host, tx, resource, count - went)
            .map_err(|_| ())?;
    }
    Ok(went.min(count))
}

/// Puts `stack` into the container at `pos` through its side `side`
/// (`ItemHandlerHelper.insertItemStacked`, as Create's chutes and funnels insert). What did not
/// fit; all of it when nothing there takes items.
pub fn insert_item(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: Direction,
    stack: ItemStack,
) -> Option<ItemStack> {
    let Some(to) = items_at(lv, pos, Some(side)) else {
        return Some(stack);
    };
    let resource = ItemResource::of(&stack);
    let count = stack.count();
    let limit = slot_limit(&*lv.host, &stack);
    let went = lv
        .host
        .transaction(|host, tx| insert_stacked(host, tx, &to, &resource, count, limit))
        .unwrap_or(0);
    with_count(&stack, count - went.min(count))
}

/// How much of `stack` `insert_item` would put into the container at `pos` (nothing changes);
/// None when there is no container.
pub fn insert_room(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: Direction,
    stack: &ItemStack,
) -> Option<u32> {
    // A belt's handler (or a non-distributing brass tunnel delegating to the belt below)
    // answers from the engine's own simulated insert (`ItemHandlerBeltSegment.insertItem` with
    // `simulate`), as Create does, rather than from a write to this transaction's journal.
    if super::belt::belt_segment(lv, pos).is_some_and(|(_, _, s)| s.transports()) {
        let (id, progress) = super::belt::belt_name(&*lv.host, stack);
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        return super::belt::put_on_from_above(lv, pos, &id, count, progress, true)
            .map(|left| u32::from(count - left));
    }
    if super::tunnel::handler_target(lv, pos)
        == Some(create_engine::tunnel::HandlerTarget::BeltBelow)
    {
        let below = [pos[0], pos[1] - 1, pos[2]];
        let (id, progress) = super::belt::belt_name(&*lv.host, stack);
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        return Some(
            super::belt::put_on_from_above(lv, below, &id, count, progress, true)
                .map_or(0, |left| u32::from(count - left)),
        );
    }
    // So does an ejector's (`DepotItemHandler` merging): what goes onto a held stack slides in
    // in the engine (`incoming`).
    if super::arms::is_ejector(lv.dim, pos) && items_at(lv, pos, Some(side)).is_some() {
        let key = key_of(&*lv.host, stack);
        let count = stack.count().min(u32::from(u8::MAX)) as u8;
        let motion = super::depot::handler_motion(lv, pos, &key);
        let left = super::depot::merge_insert(lv, pos, &key, count, motion, true);
        return Some(u32::from(count - left));
    }
    let to = items_at(lv, pos, Some(side))?;
    let resource = ItemResource::of(stack);
    let limit = slot_limit(&*lv.host, stack);
    let count = stack.count();
    // Tried, then aborted: the answer comes out in the error.
    let room = lv.host.transaction(|host, tx| {
        Err::<(), u32>(insert_stacked(host, tx, &to, &resource, count, limit).unwrap_or(0))
    });
    Some(match room {
        Err(crate::platform::TransactionError::Aborted(n)) => n,
        _ => 0,
    })
}

/// An index of a container: its item, how many it gives and the item's largest stack.
pub type Offer = create_engine::chute::Offer<Kind>;

/// An item a container holds. Its hash reads a bounded part of the components: a box of written
/// books has megabytes of them, and a container is counted by kind each tick.
#[derive(Clone, PartialEq, Eq)]
pub struct Kind(pub ItemResource);

impl Hash for Kind {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let stack = self.0.as_stack();
        self.0.item().hash(state);
        stack.damage_component().hash(state);
        if let Some(components) = stack.components() {
            sketch(components.as_nbt(), 4).hash(state);
        }
    }
}

/// A hash of `nbt`, the same for equal ones, down to `depth` and of the first of what is long.
fn sketch(nbt: &Compound, depth: u8) -> u64 {
    const MOST: usize = 16;
    fn part(tag: &Tag, depth: u8, state: &mut DefaultHasher) {
        match tag {
            Tag::Compound(c) => sketch(c, depth).hash(state),
            Tag::List(l) => {
                l.len().hash(state);
                if depth > 0 {
                    l.iter().take(2).for_each(|t| part(t, depth - 1, state));
                }
            }
            Tag::String(s) => {
                s.0.len().hash(state);
                s.0[..s.0.len().min(4 * MOST)].hash(state);
            }
            Tag::ByteArray(a) => (a.len(), &a[..a.len().min(MOST)]).hash(state),
            Tag::IntArray(a) => (a.len(), &a[..a.len().min(MOST)]).hash(state),
            Tag::LongArray(a) => (a.len(), &a[..a.len().min(MOST)]).hash(state),
            short => short.hash(state),
        }
    }
    // A compound's order says nothing, so a long one's entries can't be told apart by it.
    if depth == 0 || nbt.len() > MOST {
        return nbt.len() as u64;
    }
    nbt.iter().fold(nbt.len() as u64, |sum, (key, value)| {
        let mut entry = DefaultHasher::new();
        key.hash(&mut entry);
        part(value, depth - 1, &mut entry);
        sum.wrapping_add(entry.finish())
    })
}

/// What the indices of `from` hold of what `test` passes, its stacks of Create for Java read first.
pub fn offers(
    host: &mut dyn ServerHost,
    from: &dyn ResourceHandler<ItemResource>,
    test: impl Fn(&mut dyn ServerHost, &ItemResource) -> bool,
) -> Vec<Offer> {
    crate::glue::items::read_in(host, from);
    let size = from.size(host);
    let offer = |i| {
        let r = from.resource(host, i).filter(|r| test(host, r))?;
        let n = from.amount(host, i);
        let max = slot_limit(&*host, r.as_stack());
        (n > 0).then_some((Kind(r), n, max))
    };
    (0..size).map(offer).collect()
}

/// Takes the counts `plan` names of one item of `offers` from `from`, in its own transaction.
/// None when the container refused. An index may give less than it shows, such as a
/// millstone's input: then nothing is taken, and it counts for what it gives from now on
/// (`extractItem`, simulated).
pub fn take_planned(
    host: &mut dyn ServerHost,
    from: &dyn ResourceHandler<ItemResource>,
    offers: &mut [Offer],
    plan: &[(usize, u32)],
) -> Option<Taken> {
    let Kind(resource) = offers[plan.first()?.0].as_ref()?.0.clone();
    let taken = host.transaction(|host, tx| {
        let mut n = 0;
        for &(i, want) in plan {
            let got = from.extract_at(host, tx, i, &resource, want);
            match got.unwrap_or(0) {
                got if got < want => return Err((i, got)),
                got => n += got,
            }
        }
        Ok(n)
    });
    match taken {
        Ok(n) => resource.to_stack(n).map(Taken::All),
        Err(crate::platform::TransactionError::Aborted((i, got))) => {
            let less = offers[i].take().filter(|_| got > 0);
            offers[i] = less.map(|(r, _, max)| (r, got, max));
            Some(Taken::Less)
        }
        Err(_) => None,
    }
}

pub enum Taken {
    All(ItemStack),
    /// Nothing: an index had less to give than its offer, which now says so.
    Less,
}

/// Up to `amount` of the first item `test` passes from `from` (`ItemHelper.extract`), or with
/// `exact` exactly `amount` of one item or nothing (`ExtractionCountMode.EXACTLY`): gathered
/// from its indices in order, in its own transaction.
pub fn extract_matching(
    lv: &mut ServerLevel<'_>,
    from: &dyn ResourceHandler<ItemResource>,
    test: impl Fn(&mut dyn ServerHost, &ItemResource) -> bool,
    amount: u32,
    exact: bool,
) -> Option<ItemStack> {
    let mut offers = offers(lv.host, from, test);
    loop {
        let plan = create_engine::chute::extract(&offers, |_| true, exact, amount);
        if let Taken::All(stack) = take_planned(lv.host, from, &mut offers, &plan)? {
            return Some(stack);
        }
    }
}

/// Up to `max` of the first item `test` passes the container at `pos` gives through `side`
/// (exactly `max` or nothing with `exact`); None when there is no container or nothing to
/// take.
pub fn take_from(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    side: Direction,
    test: impl Fn(&ItemStack) -> bool,
    max: u32,
    exact: bool,
) -> Option<ItemStack> {
    let from = items_at(lv, pos, Some(side))?;
    extract_matching(lv, &*from, |_, r| test(r.as_stack()), max, exact)
}

/// An item entity of `stack` at `at`, moving `motion` blocks a tick, picked up after
/// `pickup_delay` ticks (`new ItemEntity(..)`; Create's drops wait 10).
pub fn drop_stack(
    lv: &mut ServerLevel<'_>,
    at: [f64; 3],
    motion: [f64; 3],
    stack: ItemStack,
    pickup_delay: u32,
) {
    lv.drop_stack(at, motion, stack, pickup_delay);
}

/// The same for `count` of item `id`.
pub fn drop_item(
    lv: &mut ServerLevel<'_>,
    at: [f64; 3],
    motion: [f64; 3],
    id: &str,
    count: u32,
    pickup_delay: u32,
) {
    if let Some(stack) = stack_of(&*lv.host, id, count) {
        drop_stack(lv, at, motion, stack, pickup_delay);
    }
}

/// The item entities in the box `min`..`max`.
pub fn items_in(lv: &ServerLevel<'_>, min: [f64; 3], max: [f64; 3]) -> Vec<EntityRef> {
    lv.level
        .entities_in(&*lv.host, min, max)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| {
            e.kind(&*lv.host).map(|k| k.name(&*lv.host)).as_deref() == Some("minecraft:item")
        })
        .collect()
}

/// Gives `stack` to player `player` (`Inventory.placeItemBackInInventory`: what does not fit
/// drops at them).
pub fn give(host: &mut dyn ServerHost, player: u128, stack: ItemStack) {
    if let Some(p) = crate::glue::player_of(host, player) {
        crate::glue::items::give_back(host, p, stack);
    }
}

#[cfg(test)]
mod kind_tests {
    use super::*;
    use crate::glue::logistics::names::testing;
    use crate::glue::trains::test_server::TestServer;

    fn hash(kind: &Kind) -> u64 {
        let mut state = DefaultHasher::new();
        kind.hash(&mut state);
        state.finish()
    }

    /// Alike whatever order the components came in, apart by a number, a wear or a name.
    #[test]
    fn a_kind_s_hash_goes_with_what_it_is() {
        let items = [
            "minecraft:iron_sword",
            "minecraft:shulker_box",
            "minecraft:written_book",
        ];
        let (s, _world) = TestServer::with_create(&[], &items);
        let plain = s.stack_of("minecraft:iron_sword", 1);
        let with = |entries: &[(&str, Tag)]| {
            let mut stack = plain.clone();
            let entries = entries.iter().cloned();
            let patch = entries.map(|(k, v)| (k.into(), v)).collect();
            stack.set_components(patch).unwrap();
            Kind(ItemResource::of(&stack))
        };
        let n = |n| Tag::Compound(Compound::from([("n".into(), Tag::Int(n))]));
        let data = |v| ("minecraft:custom_data", n(v));
        let name = ("minecraft:custom_name", Tag::String("Mine".into()));
        let one = with(&[data(1), name.clone()]);
        let turned = with(&[name.clone(), data(1)]);
        assert!(one == turned);
        assert_eq!(hash(&one), hash(&turned));
        let mut worn = plain.clone();
        worn.set_damage(3);
        let others = [
            with(&[data(2), name.clone()]),
            with(&[data(1)]),
            with(&[name]),
            Kind(ItemResource::of(&worn)),
            Kind(ItemResource::of(&plain)),
            Kind(ItemResource::of(&testing::stack(&s, &testing::shulker()))),
        ];
        let mut all: Vec<u64> = others.iter().chain([&one]).map(hash).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), others.len() + 1);
    }
}
