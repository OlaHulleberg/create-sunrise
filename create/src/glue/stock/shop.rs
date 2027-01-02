//! Table cloths (`TableClothBlockEntity`, `TableClothBlock`, `TableClothRenderer`) and their
//! shops (`ShoppingListItem`, `StockTickerInteractionHandler.interactWithShop`).
//!
//! A cloth gets its block entity (`entity=true`) once something goes on it: up to four items set
//! down by hand (the last taken back by an empty hand), turned to the player who put them. A
//! cloth programmed at a stock keeper's screen (`encodeRequester`: the request in hand is kept
//! by the cloth item, with its ticker's place) and placed becomes its owner's shop: it shows what
//! it sells and a price tag (`TableClothFilteringBehaviour`, its value box: the owner sets the
//! payment item by a click and its amount on a board of 1 to 100). A click on a shop with an
//! empty hand or a shopping list adds one purchase to the list (`useShop`: as much as the
//! ticker's stock allows), and the list handed to the keeper pays from the player's inventory
//! into the ticker's `receivedPayments` and sends the order to the list's address. A broken shop
//! drops its cloth programmed again; a broken cloth drops what lay on it.
//!
//! Each level's cloths are kept here by position and saved with their block entities; what
//! clients draw is in the cloth's block entity data
//! (`TableCloth`). The clipboard copies and pastes the price (`Filtering`, the payment item).

use super::super::items;
use super::super::server::{ServerLevel, update_all};
use super::super::states;
use super::levels::{self, Errand};
use super::{Key, body, keeper, network_at, network_stock, payments, with};
use crate::glue::names::Named as _;
use crate::glue::overlay::{self, Lit};
use crate::glue::owned::OwnedInventory as _;
use crate::platform::{
    BlockEntityPart, BlockEntityUpdateTagEvent, BlockPart, ClientHost, Compound, Hand, Host,
    InteractionResult, ItemDisplayContext, ItemStack, PlayerRef, SoundSource, SupportType, Tag,
    Text,
};
use create_engine::Block;
use create_engine::contraption::Transform;
use create_engine::depot;
use create_engine::kinetics::Dir;
use create_engine::pos::{saturating_add, saturating_sub};
use create_engine::stock::{self as st, Order, RequestType, Summary};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The cloths' block entity type.
pub const TYPE: &str = "create:table_cloth";

/// The cloth's state in its block entity's data, for its clients.
pub const DATA: &str = "TableCloth";

/// The key of a column's cloths in its saved data.
pub(super) const SAVED: &str = "create_table_cloths";

/// The key of a cloth riding a moving structure.
const CARRIED: &str = "Cloth";

/// The shopping list's components (`AllDataComponents.SHOPPING_LIST`, `SHOPPING_LIST_ADDRESS`),
/// in its custom data.
const LIST: &str = "create:shopping_list";
const LIST_ADDRESS: &str = "create:shopping_list_address";

/// `AutoRequestData`'s ticker place and dimension on a programmed cloth (beside the requester's
/// `EncodedRequest` and `EncodedAddress`).
pub(super) const TARGET_POS: &str = "TargetPos";
pub(super) const TARGET_DIM: &str = "TargetDim";

/// A shop (`requestData` and `owner`).
#[derive(Clone, Debug)]
struct Shop {
    order: Vec<(Key, u32)>,
    address: String,
    /// The ticker it sells from (`targetOffset` from the cloth, kept as a place).
    ticker: [i32; 3],
    dim: String,
    owner: u128,
    /// What its cloth drops carrying (`AutoRequestData.writeToItem`), made when it is known.
    item_data: Tag,
}

/// `AutoRequestData` as a programmed cloth item carries it: the order, its address, the
/// ticker's place and dimension.
fn item_data(
    host: &dyn Host,
    order: &[(Key, u32)],
    address: &str,
    ticker: [i32; 3],
    dim: &str,
) -> Tag {
    Tag::compound([
        ("EncodedRequest", order_tag(host, order)),
        ("EncodedAddress", Tag::String(address.into())),
        (TARGET_POS, Tag::IntArray(ticker.to_vec())),
        (TARGET_DIM, Tag::String(dim.into())),
    ])
}

/// A cloth with its block entity.
#[derive(Clone, Debug)]
struct Cloth {
    /// `manuallyAddedItems`.
    items: Vec<ItemStack>,
    facing: Dir,
    shop: Option<Shop>,
    /// `priceTag`: the payment item and its amount (`count`, at least 1).
    price: Option<ItemStack>,
    price_count: u32,
    /// `sideOccluded`: another cloth or a full face beside it, so the tag lies on top.
    occluded: bool,
    /// What its ticker's network holds of each item of its order, for its clients' overlay
    /// (`getStockLevelForTrade` on a client reads the ticker's last snapshot).
    stock: Vec<i32>,
    /// `SmartBlockEntity`'s lazy tick state (the default rate, 10), for `lazyTick`.
    lazy: create_engine::block_entity::SmartBlockEntity,
}

impl Default for Cloth {
    fn default() -> Self {
        Cloth {
            items: Vec::new(),
            facing: Dir::South,
            shop: None,
            price: None,
            price_count: 1,
            occluded: false,
            stock: Vec::new(),
            lazy: create_engine::block_entity::SmartBlockEntity::default(),
        }
    }
}

thread_local! {
    static CLOTHS: RefCell<HashMap<usize, HashMap<[i32; 3], Cloth>>> =
        RefCell::new(HashMap::new());
}

fn cloths<R>(dim: usize, f: impl FnOnce(&mut HashMap<[i32; 3], Cloth>) -> R) -> R {
    CLOTHS.with_borrow_mut(|c| f(c.entry(dim).or_default()))
}

pub(super) fn reset() {
    CLOTHS.with_borrow_mut(HashMap::clear);
    DRAWN.with_borrow_mut(HashMap::clear);
    CHANGED.with_borrow_mut(Vec::clear);
}

/// A cloth as it was last drawn: the data it was read from, and the tick it was drawn in.
struct DrawnCloth {
    data: Compound,
    shown: Rc<ShownCloth>,
    tick: u32,
}

/// A cloth, and of each item on it whether its model is a block's and whether it stands upright.
struct ShownCloth {
    cloth: Cloth,
    stands: Vec<(bool, bool)>,
}

/// The stacks a cloth shows: a shop's first four of its order, else those set down.
fn shown_stacks(cloth: &Cloth) -> impl Iterator<Item = &ItemStack> {
    let ordered = cloth.shop.iter().flat_map(|s| s.order.iter().take(4));
    let set_down = cloth.items.iter().filter(|_| cloth.shop.is_none());
    ordered.map(|(k, _)| &k.0).chain(set_down)
}

/// How many client ticks a cloth that isn't drawn stays read.
const DRAWN_FOR: u32 = 100;

thread_local! {
    /// The cloths on screen, read once for all the frames they turn their items to the camera in.
    static DRAWN: RefCell<HashMap<[i32; 3], DrawnCloth>> = RefCell::new(HashMap::new());
}

/// The cloth at `pos` whose data a client knows as `data`.
fn drawn_cloth(host: &dyn ClientHost, pos: [i32; 3], data: &Compound) -> Rc<ShownCloth> {
    let tick = GUI_TICKS.get();
    DRAWN.with_borrow_mut(|m| {
        if let Some(d) = m.get_mut(&pos).filter(|d| d.data == *data) {
            d.tick = tick;
            return d.shown.clone();
        }
        let cloth = cloth_of(host, data);
        // TableClothRenderer: ask the resolved model whether it is three-dimensional.
        let stands = shown_stacks(&cloth)
            .map(|s| {
                let block = host.item_uses_block_light(s, ItemDisplayContext::Fixed);
                let name = s.item().name(host);
                (
                    block,
                    !block || crate::glue::logistics::items::upright(host, &name),
                )
            })
            .collect();
        let shown = Rc::new(ShownCloth { cloth, stands });
        m.insert(
            pos,
            DrawnCloth {
                data: data.clone(),
                shown: shown.clone(),
                tick,
            },
        );
        shown
    })
}

/// Item models and tags are read again.
pub(crate) fn resources_reloaded() {
    DRAWN.with_borrow_mut(HashMap::clear);
}

thread_local! {
    /// Cloths placed, changed or removed, looked at in their level's tick.
    static CHANGED: RefCell<Vec<(usize, [i32; 3])>> = const { RefCell::new(Vec::new()) };
}

/// A block at `pos` was or became a cloth.
pub(super) fn changed(dim: usize, pos: [i32; 3]) {
    CHANGED.with_borrow_mut(|c| c.push((dim, pos)));
}

/// `TableClothBlockEntity.clearContent`: what lay on the cloth at `pos` is gone, not dropped.
pub(super) fn clear_content(dim: usize, pos: [i32; 3]) {
    cloths(dim, |m| {
        if let Some(c) = m.get_mut(&pos) {
            c.items.clear();
        }
    });
}

/// Whether `b` is one of the table cloths.
pub(crate) fn is_cloth(b: Block) -> bool {
    b.name().ends_with("_table_cloth")
}

fn uuid_ints(id: u128) -> Tag {
    Tag::IntArray(st::network_ints(id).to_vec())
}

fn green(text: Text, color: &str) -> Text {
    text.with_style(keeper::style(color, false))
}

fn status(
    host: &mut dyn crate::platform::ServerHost,
    player: PlayerRef,
    key: &str,
    color: Option<&str>,
) {
    let mut t = Text::translate(key, Vec::new());
    if let Some(c) = color {
        t = green(t, c);
    }
    let _ = player.action_bar(host, t);
}

fn sound(lv: &mut ServerLevel<'_>, id: &str, at: [f64; 3], volume: f32, pitch: f32) {
    let _ = lv.level.play_sound(
        &mut *lv.host,
        id,
        at,
        SoundSource::Blocks,
        volume,
        pitch,
        None,
    );
}

fn deny_sound(lv: &mut ServerLevel<'_>, at: [f64; 3], volume: f32) {
    let entry = &create_engine::sound::DENY;
    crate::glue::processing::play_entry(
        &mut *lv.host,
        lv.level,
        at,
        SoundSource::Players,
        entry,
        volume,
        1.0,
    );
}

fn centre(p: [i32; 3]) -> [f64; 3] {
    p.map(|v| f64::from(v) + 0.5)
}

/// `nextFloat()` of the level's random.
pub(super) fn random_spread(lv: &mut ServerLevel<'_>) -> f32 {
    lv.level
        .with_random(&mut *lv.host, |r| r.next_float())
        .unwrap_or(0.5)
}

// ---------------------------------------------------------------------------------------------
// Saving and showing

fn order_tag(host: &dyn Host, order: &[(Key, u32)]) -> Tag {
    let o = Order::simple(order.iter().map(|(k, n)| (k.0.clone(), *n)).collect());
    body::order_nbt(host, &o)
}

fn order_of(host: &dyn Host, t: Option<&Tag>) -> Vec<(Key, u32)> {
    t.and_then(|t| body::order_from_nbt(host, t))
        .map(|o| o.stacks.iter().map(|(s, n)| (Key::of(s), *n)).collect())
        .unwrap_or_default()
}

fn ints(t: Option<&Tag>) -> Vec<i32> {
    match t {
        Some(Tag::IntArray(v)) => v.clone(),
        _ => Vec::new(),
    }
}

fn int(t: Option<&Tag>) -> Option<i32> {
    match t {
        Some(Tag::Int(v)) => Some(*v),
        _ => None,
    }
}

fn stack_tag(host: &dyn Host, s: &ItemStack) -> Option<Tag> {
    s.to_nbt(host).map(Tag::Compound)
}

fn stack_of(host: &dyn Host, t: Option<&Tag>) -> Option<ItemStack> {
    match t {
        Some(Tag::Compound(c)) if !c.is_empty() => ItemStack::from_nbt(host, c),
        _ => None,
    }
}

/// `Direction.get2DDataValue`: south 0, west 1, north 2, east 3.
fn data_2d(d: Dir) -> i32 {
    match d {
        Dir::West => 1,
        Dir::North => 2,
        Dir::East => 3,
        _ => 0,
    }
}

fn from_2d(v: i32) -> Dir {
    [Dir::South, Dir::West, Dir::North, Dir::East][v.rem_euclid(4) as usize]
}

/// `TableClothBlockEntity.write`: its items, facing, shop and price, and whether its tag lies on
/// top (for clients).
fn cloth_tag(host: &dyn Host, c: &Cloth) -> Compound {
    let mut out = Compound::new();
    out.insert(
        "Items".into(),
        Tag::List(c.items.iter().filter_map(|s| stack_tag(host, s)).collect()),
    );
    out.insert("Facing".into(), Tag::Int(data_2d(c.facing)));
    if let Some(s) = &c.shop {
        out.insert(
            "Shop".into(),
            Tag::compound([
                ("Order", order_tag(host, &s.order)),
                ("Address", Tag::String(s.address.as_str().into())),
                ("Ticker", Tag::IntArray(s.ticker.to_vec())),
                ("Dim", Tag::String(s.dim.as_str().into())),
                ("Owner", uuid_ints(s.owner)),
            ]),
        );
    }
    if let Some(t) = c.price.as_ref().and_then(|p| stack_tag(host, p)) {
        out.insert("Price".into(), t);
    }
    out.insert("PriceCount".into(), Tag::Int(c.price_count as i32));
    out.insert("Occluded".into(), Tag::Byte(i8::from(c.occluded)));
    out.insert("Stock".into(), Tag::IntArray(c.stock.clone()));
    out
}

fn cloth_of(host: &dyn Host, c: &Compound) -> Cloth {
    let items = match c.get(&"Items".into()) {
        Some(Tag::List(l)) => l.iter().filter_map(|t| stack_of(host, Some(t))).collect(),
        _ => Vec::new(),
    };
    let shop = match c.get(&"Shop".into()) {
        Some(Tag::Compound(s)) => {
            let t = ints(s.get(&"Ticker".into()));
            let order = order_of(host, s.get(&"Order".into()));
            let address = super::text(s.get(&"Address".into()));
            let ticker = [
                t.first().copied().unwrap_or(0),
                t.get(1).copied().unwrap_or(0),
                t.get(2).copied().unwrap_or(0),
            ];
            let dim = super::text(s.get(&"Dim".into()));
            Some(Shop {
                item_data: item_data(host, &order, &address, ticker, &dim),
                order,
                address,
                ticker,
                dim,
                owner: st::network_from_ints(&ints(s.get(&"Owner".into()))).unwrap_or(0),
            })
        }
        _ => None,
    };
    Cloth {
        items,
        facing: from_2d(int(c.get(&"Facing".into())).unwrap_or(0)),
        shop,
        price: stack_of(host, c.get(&"Price".into())),
        price_count: int(c.get(&"PriceCount".into())).unwrap_or(1).max(1) as u32,
        occluded: matches!(c.get(&"Occluded".into()), Some(Tag::Byte(b)) if *b != 0),
        stock: ints(c.get(&"Stock".into())),
        lazy: create_engine::block_entity::SmartBlockEntity::default(),
    }
}

/// The cloths of column `chunk` as an older version saved them under `create_table_cloths`
/// (`Pos` and the cloth's data each): what their block entities keep.
pub(super) fn save(lv: &ServerLevel<'_>, chunk: [i32; 2], data: &mut Compound) {
    let host: &dyn Host = &*lv.host;
    let mut list: Vec<([i32; 3], Compound)> = cloths(lv.dim, |m| {
        m.iter()
            .filter(|(p, _)| [p[0] >> 4, p[2] >> 4] == chunk)
            .map(|(p, c)| (*p, cloth_tag(host, c)))
            .collect()
    });
    if list.is_empty() {
        data.remove(&SAVED.into());
        return;
    }
    list.sort_by_key(|(p, _)| *p);
    let tags = list
        .into_iter()
        .map(|(p, c)| {
            let mut c = c;
            c.insert("Pos".into(), Tag::IntArray(p.to_vec()));
            Tag::Compound(c)
        })
        .collect();
    data.insert(SAVED.into(), Tag::List(tags));
}

pub(super) fn load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(l)) = data.get(&SAVED.into()) else {
        return;
    };
    let host: &dyn Host = &*lv.host;
    let loaded: Vec<([i32; 3], Cloth)> = l
        .iter()
        .filter_map(|t| {
            let Tag::Compound(c) = t else { return None };
            let p = ints(c.get(&"Pos".into()));
            (p.len() == 3).then(|| ([p[0], p[1], p[2]], cloth_of(host, c)))
        })
        .collect();
    cloths(lv.dim, |m| m.extend(loaded));
}

pub(super) fn unload(dim: usize, chunk: [i32; 2]) {
    cloths(dim, |m| m.retain(|p, _| [p[0] >> 4, p[2] >> 4] != chunk));
}

fn mark(lv: &ServerLevel<'_>, pos: [i32; 3]) {
    super::super::persist::mark_pos_unsaved(lv.dim, pos);
}

/// The cloth's state into its block entity, for its clients.
fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3]) {
    let Some(c) = cloths(lv.dim, |m| m.get(&pos).cloned()) else {
        return;
    };
    // TableClothBlockEntity.write rewrites its items and request and omits a cleared owner.
    let cloth = cloth_tag(&*lv.host, &c);
    lv.write_entity_field(pos, DATA, cloth);
    mark(lv, pos);
}

/// `HAS_BE` (`entity`) on the cloth at `pos`.
fn set_has_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], on: bool) {
    lv.set_property(
        pos,
        "entity",
        if on { "true" } else { "false" },
        update_all(),
    );
}

/// `HAS_BE` of the cloth at `pos`.
fn has_entity(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.block_state(pos)
        .and_then(|s| lv.host.block_state_string(s))
        .is_some_and(|t| t.contains("entity=true"))
}

/// The cloth at `pos` became another block, one without a block entity (`entity=false`) or is
/// gone: what lay on it drops (`TableClothBlockEntity.destroy`).
pub(super) fn block_moved(lv: &mut ServerLevel<'_>, pos: [i32; 3], is: Option<Block>) {
    if is.is_some_and(is_cloth) && has_entity(lv, pos) {
        return;
    }
    let Some(c) = cloths(lv.dim, |m| m.remove(&pos)) else {
        return;
    };
    mark(lv, pos);
    drop_items(lv, pos, c.items);
}

/// The cloth at `pos` as a moving structure takes it, out of the level's (`Contraption.addBlock`
/// keeps `write`'s fields), with where it stood.
pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], out: &mut Compound) {
    let taken = cloths(lv.dim, |m| m.remove(&pos));
    if let Some(c) = taken.or_else(|| has_entity(lv, pos).then(Cloth::default)) {
        let mut tag = cloth_tag(&*lv.host, &c);
        tag.insert("Pos".into(), Tag::IntArray(pos.to_vec()));
        out.insert(CARRIED.into(), Tag::Compound(tag));
    }
}

/// [`carry_out`] of a cloth with the saved fields `own`, whose ticker is from where it stood.
pub(super) fn carry_saved(own: &Compound, out: &mut Compound) {
    if let Some(Tag::List(saved)) = own.get(&"ClothState".into())
        && let Some(Tag::Compound(cloth)) = saved.first()
    {
        let mut cloth = cloth.clone();
        cloth.insert("Pos".into(), Tag::IntArray(vec![0; 3]));
        out.insert(CARRIED.into(), Tag::Compound(cloth));
    }
}

/// The cloth [`carry_out`] took stands at `pos` now, turned by `turn`. What lay on one that stood
/// there drops. The ticker is as far from it as it was (`AutoRequestData.targetOffset`, which
/// nothing turns).
pub(super) fn carry_in(lv: &mut ServerLevel<'_>, pos: [i32; 3], data: &Compound, turn: Transform) {
    let Some(Tag::Compound(tag)) = data.get(&CARRIED.into()) else {
        return;
    };
    let host: &dyn Host = &*lv.host;
    let mut c = cloth_of(host, tag);
    c.facing = create_engine::decor::table_cloth_turned(c.facing, turn);
    if let (Some(s), &[x, y, z]) = (&mut c.shop, ints(tag.get(&"Pos".into())).as_slice()) {
        s.ticker = saturating_add(pos, saturating_sub(s.ticker, [x, y, z]));
        s.item_data = item_data(host, &s.order, &s.address, s.ticker, &s.dim);
    }
    if let Some(stood) = cloths(lv.dim, |m| m.insert(pos, c)) {
        drop_items(lv, pos, stood.items);
    }
    // Shown in the level's tick: its block entity is yet to get the data it was taken with.
    changed(lv.dim, pos);
}

/// What [`carry_out`] writes of a cloth at `pos` with `item` on it.
#[cfg(test)]
pub(super) fn carried(pos: [i32; 3], item: Tag) -> Compound {
    let tag = [
        ("Items", Tag::List(vec![item])),
        ("Facing", Tag::Int(0)),
        ("PriceCount", Tag::Int(1)),
        ("Occluded", Tag::Byte(0)),
        ("Stock", Tag::IntArray(Vec::new())),
        ("Pos", Tag::IntArray(pos.to_vec())),
    ];
    Compound::from([(CARRIED.into(), Tag::compound(tag))])
}

/// What lay on a cloth that could not go back.
pub(super) fn carry_drops(host: &dyn Host, data: &Compound) -> Vec<ItemStack> {
    match data.get(&CARRIED.into()) {
        Some(Tag::Compound(tag)) => cloth_of(host, tag).items,
        _ => Vec::new(),
    }
}

/// The cloth at `pos` goes with data not read yet: what the mod has of it is older.
pub(super) fn forget(dim: usize, pos: [i32; 3]) {
    cloths(dim, |m| m.remove(&pos));
}

/// What lay on the cloths gone before their data `data` was read drops.
pub(super) fn drop_unread(lv: &mut ServerLevel<'_>, data: &Compound) {
    let Some(Tag::List(l)) = data.get(&SAVED.into()) else {
        return;
    };
    for t in l {
        let Tag::Compound(c) = t else { continue };
        let &[x, y, z] = ints(c.get(&"Pos".into())).as_slice() else {
            continue;
        };
        drop_items(lv, [x, y, z], cloth_of(&*lv.host, c).items);
    }
}

fn drop_items(lv: &mut ServerLevel<'_>, pos: [i32; 3], items: Vec<ItemStack>) {
    let at = pos.map(f64::from);
    for s in items {
        let _ = lv
            .level
            .spawn_item(&mut *lv.host, at[0] + 0.5, at[1] + 0.5, at[2] + 0.5, s, 10);
    }
}

/// `lazyTick`: whether the tag lies on top (`sideOccluded`): another cloth or a full face of
/// the block below the one the cloth faces.
fn occluded(lv: &ServerLevel<'_>, pos: [i32; 3], facing: Dir) -> bool {
    let o = facing.offset();
    let rel = [pos[0] + o[0], pos[1], pos[2] + o[2]];
    if super::block_at(lv, rel).is_some_and(is_cloth) {
        return true;
    }
    let below = [rel[0], rel[1] - 1, rel[2]];
    lv.level.block_face_sturdy(
        &*lv.host,
        below,
        super::super::decor::face_of(facing.opposite()),
        SupportType::Full,
    ) == Some(true)
}

/// What lay on the cloths that are gone drops.
pub(super) fn drop_gone(lv: &mut ServerLevel<'_>) -> bool {
    let dim = lv.dim;
    let gone: Vec<[i32; 3]> = CHANGED.with_borrow_mut(|c| {
        let cloth = |p| super::block_at(lv, p).is_some_and(is_cloth);
        let mine = c.extract_if(.., |(d, p)| *d == dim && !cloth(*p));
        mine.map(|(_, p)| p).collect()
    });
    for &pos in &gone {
        block_moved(lv, pos, None);
    }
    !gone.is_empty()
}

/// Cloths changed since the last tick; then the shops' `lazyTick` (`SmartBlockEntity`'s, rate
/// 10): their tags follow what is beside them.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<[i32; 3]> = CHANGED.with_borrow_mut(|c| {
        if c.is_empty() {
            return Vec::new();
        }
        let (m, rest): (Vec<_>, Vec<_>) = std::mem::take(c).into_iter().partition(|x| x.0 == dim);
        *c = rest;
        m.into_iter().map(|x| x.1).collect()
    });
    for pos in mine {
        let is = super::block_at(lv, pos);
        block_moved(lv, pos, is);
        show(lv, pos);
    }
    let shops: Vec<[i32; 3]> = cloths(lv.dim, |m| {
        m.iter()
            .filter(|(_, c)| c.shop.is_some())
            .map(|(p, _)| *p)
            .collect()
    });
    let loaded: Vec<[i32; 3]> = shops.into_iter().filter(|p| lv.is_loaded(*p)).collect();
    let due: Vec<([i32; 3], Dir)> = cloths(lv.dim, |m| {
        loaded
            .into_iter()
            .filter_map(|p| {
                let c = m.get_mut(&p)?;
                c.lazy.tick().then_some((p, c.facing))
            })
            .collect()
    });
    for (pos, facing) in due {
        let now = occluded(lv, pos, facing);
        let stock = order_stock(lv, pos);
        let changed = cloths(lv.dim, |m| {
            let c = m.get_mut(&pos)?;
            let changed = c.occluded != now || c.stock != stock;
            c.occluded = now;
            c.stock = stock;
            Some(changed)
        });
        if changed == Some(true) {
            show(lv, pos);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Using a cloth

/// `TableClothFilterSlot.getLocalOffset`: on top by the edge it faces (`sideOccluded`), else
/// hanging down its side.
pub(crate) fn price_slot(facing: Dir, occluded: bool) -> [f64; 3] {
    let v = if occluded {
        [8.0, 0.75, 15.25]
    } else {
        [12.0, -2.75, 16.75]
    }
    .map(|x| x / 16.0);
    // `rotateCentered(v, -toYRot, Y)`: toYRot south 0, west 90, north 180, east 270.
    let deg: f64 = match facing {
        Dir::West => -90.0,
        Dir::North => -180.0,
        Dir::East => -270.0,
        _ => 0.0,
    };
    let (s, c) = deg.to_radians().sin_cos();
    let (x, z) = (v[0] - 0.5, v[2] - 0.5);
    [x * c + z * s + 0.5, v[1], z * c - x * s + 0.5]
}

/// `ValueBoxTransform.testHit`: within a quarter block of the slot.
pub(crate) fn hits_price(facing: Dir, occluded: bool, local: [f64; 3]) -> bool {
    let s = price_slot(facing, occluded);
    let d2: f64 = (0..3).map(|i| (local[i] - s[i]).powi(2)).sum();
    d2.sqrt() < 0.25
}

/// `TableClothFilteringBehaviour.mayInteract`: no owner, or its owner.
fn may_price(c: &Cloth, player: u128) -> bool {
    let player = crate::glue::processing::acting_for(player);
    c.shop.as_ref().is_none_or(|s| s.owner == player)
}

/// Whether a click of `player` on the cloth at `pos`, at `local` in it (None: a fake player's,
/// which needs no aim), is on the price tag of a shop of theirs
/// (`ValueSettingsInputHandler.onBlockActivated`). A fake player's, and one on a tag with no price
/// yet, sets the price at once; else the client says when its press was a short one
/// ([`value_settings`]).
pub(crate) fn click_price(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    local: Option<[f64; 3]>,
) -> bool {
    let priced = cloths(lv.dim, |m| {
        m.get(&pos)
            .filter(|c| {
                c.shop.is_some()
                    && may_price(c, player.uuid())
                    && local.is_none_or(|at| hits_price(c.facing, c.occluded, at))
            })
            .map(|c| c.price.is_some())
    });
    if priced == Some(false) || (priced.is_some() && local.is_none()) {
        value_settings(lv, pos, player, None, true);
    }
    priced.is_some()
}

/// `TableClothBlock.useItemOn` after the placement helper: an empty hand or sneaking does
/// nothing to a cloth without block entity; else it gets one, and the click is its
/// (`TableClothBlockEntity.use`). [`click_price`] comes first.
pub(crate) fn use_cloth(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    click: &crate::platform::BlockClick<'_>,
    has_entity: bool,
) -> Option<InteractionResult> {
    let pos = click.pos;
    let held = items::held(&*lv.host, player, Hand::Main);
    let sneaking = items::sneaking(&*lv.host, player);
    if (sneaking || held.is_none()) && !has_entity {
        return None;
    }
    if !has_entity {
        set_has_entity(lv, pos, true);
    }
    cloths(lv.dim, |m| {
        m.entry(pos).or_default();
    });
    let c = cloths(lv.dim, |m| m.get(&pos).cloned()).unwrap_or_default();
    if c.shop.is_some() {
        use_shop(lv, player, pos, &c);
        return Some(InteractionResult::Success);
    }
    let Some(held) = held else {
        // The last item set down comes back to the hand.
        let mut c = c;
        let Some(last) = c.items.pop() else {
            return Some(InteractionResult::Success);
        };
        if !items::set_held(lv.host, player, Hand::Main, Some(last)) {
            return Some(InteractionResult::Success);
        }
        sound(
            lv,
            "minecraft:entity.item_frame.remove_item",
            centre(pos),
            0.5,
            1.0,
        );
        if c.items.is_empty() {
            cloths(lv.dim, |m| m.remove(&pos));
            set_has_entity(lv, pos, false);
            mark(lv, pos);
        } else {
            cloths(lv.dim, |m| m.insert(pos, c));
            show(lv, pos);
        }
        return Some(InteractionResult::Success);
    };
    if c.items.len() >= 4 {
        return Some(InteractionResult::Success);
    }
    let one = body::with_count(&held, 1).unwrap_or_else(|| held.clone());
    let yaw = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[0]);
    let facing = create_engine::place::horizontal_direction(yaw).opposite();
    // `heldItem.shrink(1)`, in creative too.
    if !items::set_held(lv.host, player, Hand::Main, held.shrink(1)) {
        return Some(InteractionResult::Success);
    }
    sound(
        lv,
        "minecraft:entity.item_frame.add_item",
        centre(pos),
        0.5,
        1.0,
    );
    cloths(lv.dim, |m| {
        let c = m.entry(pos).or_default();
        c.items.push(one);
        c.facing = facing;
    });
    show(lv, pos);
    Some(InteractionResult::Success)
}

// ---------------------------------------------------------------------------------------------
// Shops

/// `ShoppingList`: purchases by cloth, the shop's owner and its ticker's network.
#[derive(Clone, Debug, Default, PartialEq)]
struct List {
    purchases: Vec<([i32; 3], u32)>,
    owner: u128,
    network: st::Network,
}

impl List {
    fn of(stack: &ItemStack) -> Option<List> {
        let Some(Tag::Compound(c)) = items::custom(stack).get(&LIST.into()).cloned() else {
            return None;
        };
        let purchases = match c.get(&"purchases".into()) {
            Some(Tag::List(l)) => l
                .iter()
                .filter_map(|t| {
                    let Tag::Compound(e) = t else { return None };
                    let p = ints(e.get(&"pos".into()));
                    (p.len() == 3).then(|| {
                        (
                            [p[0], p[1], p[2]],
                            int(e.get(&"amount".into())).unwrap_or(0).max(0) as u32,
                        )
                    })
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(List {
            purchases,
            owner: st::network_from_ints(&ints(c.get(&"shop_owner".into())))?,
            network: st::network_from_ints(&ints(c.get(&"shop_network".into())))?,
        })
    }

    fn tag(&self) -> Tag {
        Tag::compound([
            (
                "purchases",
                Tag::List(
                    self.purchases
                        .iter()
                        .map(|(p, n)| {
                            Tag::compound([
                                ("pos", Tag::IntArray(p.to_vec())),
                                ("amount", Tag::Int(*n as i32)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("shop_owner", uuid_ints(self.owner)),
            ("shop_network", uuid_ints(self.network)),
        ])
    }

    fn purchases(&self, cloth: [i32; 3]) -> u32 {
        self.purchases
            .iter()
            .find(|e| e.0 == cloth)
            .map_or(0, |e| e.1)
    }

    /// `bakeEntries`: what the purchases order and what they cost, the cloth at `ignore` left
    /// out.
    fn bake(&self, dim: usize, ignore: Option<[i32; 3]>) -> (Summary<Key>, Summary<Key>) {
        let (mut out, mut cost) = (Summary::default(), Summary::default());
        for (p, n) in &self.purchases {
            if Some(*p) == ignore {
                continue;
            }
            let Some(c) = cloths(dim, |m| m.get(p).cloned()) else {
                continue;
            };
            let Some(s) = &c.shop else { continue };
            if let Some(price) = &c.price {
                cost.add(&Key::of(price), (c.price_count * n) as i32);
            }
            for (k, count) in &s.order {
                out.add(k, (count * n) as i32);
            }
        }
        (out, cost)
    }
}

/// `ShoppingListItem.saveList`.
fn list_stack(host: &dyn Host, list: &List, address: &str) -> Option<ItemStack> {
    let mut s = body::new_stack(host, "create:shopping_list", 1)?;
    items::set_custom(
        &mut s,
        &[
            (LIST, Some(list.tag())),
            (LIST_ADDRESS, Some(Tag::String(address.into()))),
        ],
    );
    Some(s)
}

fn is_list(host: &dyn Host, s: &ItemStack) -> bool {
    s.item().name(host) == "create:shopping_list"
}

/// The ticker the shop sells from, with a keeper present (`isKeeperPresent`): its network.
fn ticker_network(lv: &ServerLevel<'_>, shop: &Shop) -> Option<st::Network> {
    if super::block_at(lv, shop.ticker) != Some(Block::StockTicker) {
        return None;
    }
    if !keeper::keeper_present(lv, shop.ticker) {
        return None;
    }
    network_at(lv.dim, shop.ticker)
}

/// What the shop at `pos`'s ticker's network holds of each item of its order.
fn order_stock(lv: &mut ServerLevel<'_>, pos: [i32; 3]) -> Vec<i32> {
    let Some(shop) = cloths(lv.dim, |m| m.get(&pos).and_then(|c| c.shop.clone())) else {
        return Vec::new();
    };
    if super::block_at(lv, shop.ticker) != Some(Block::StockTicker) {
        return Vec::new();
    }
    let Some(net) = network_at(lv.dim, shop.ticker) else {
        return Vec::new();
    };
    if !levels::known(lv, net, st::SUMMARY_TICKS) {
        return cloths(lv.dim, |m| {
            m.get(&pos).map(|c| c.stock.clone()).unwrap_or_default()
        });
    }
    let stock = network_stock(lv, net, false);
    shop.order.iter().map(|(k, _)| stock.count_of(k)).collect()
}

/// `getStockLevelForTrade`: how many times the shop's order is in stock, less what `other`
/// already buys of it.
fn stock_level(lv: &mut ServerLevel<'_>, pos: [i32; 3], other: Option<&List>) -> u32 {
    let Some(c) = cloths(lv.dim, |m| m.get(&pos).cloned()) else {
        return 0;
    };
    let Some(shop) = &c.shop else { return 0 };
    if super::block_at(lv, shop.ticker) != Some(Block::StockTicker) {
        return 0;
    }
    let Some(net) = network_at(lv.dim, shop.ticker) else {
        return 0;
    };
    let dim = lv.dim;
    let stock = network_stock(lv, net, false);
    let modifier = other.map(|l| l.bake(dim, Some(pos)).0).unwrap_or_default();
    let mut smallest = i32::MAX;
    for (k, n) in &shop.order {
        if *n > 0 {
            smallest = smallest.min((stock.count_of(k) - modifier.count_of(k)) / *n as i32);
        }
    }
    smallest.max(0) as u32
}

/// [`use_shop`] of the cloth at `pos`, if it still is there.
pub(super) fn buy(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) {
    if let Some(c) = cloths(lv.dim, |m| m.get(&pos).cloned()) {
        use_shop(lv, player, pos, &c);
    }
}

/// `TableClothBlockEntity.useShop`.
fn use_shop(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3], c: &Cloth) {
    let Some(shop) = c.shop.clone() else { return };
    let net = network_at(lv.dim, shop.ticker);
    let later = || Errand::Buy(player.uuid(), pos);
    if !levels::ready(lv, net.as_slice(), true, later) {
        return;
    }
    let host = &*lv.host;
    let in_hand = items::held(host, player, Hand::Main);
    let mut prev: Option<ItemStack> = None;
    let mut onto = false;
    // Other lists leave the hotbar.
    let slots = player.inventory_slots(host).unwrap_or_default();
    for (i, s) in slots {
        if i >= 9 || !is_list(&*lv.host, &s) {
            continue;
        }
        if player.set_inventory_slot(&mut *lv.host, i, None).is_err() {
            return;
        }
        prev = Some(s);
        onto = true;
    }
    if let Some(h) = in_hand.as_ref().filter(|h| is_list(&*lv.host, h)) {
        prev = Some(h.clone());
        onto = true;
    }
    let deny = |lv: &mut ServerLevel<'_>| deny_sound(lv, centre(pos), 0.5);
    if in_hand.is_some() && !onto {
        status(
            lv.host,
            player,
            "create.stock_keeper.shopping_list_empty_hand",
            None,
        );
        deny(lv);
        return;
    }
    if c.price.is_none() {
        status(lv.host, player, "create.stock_keeper.no_price_set", None);
        deny(lv);
        return;
    }
    let network = ticker_network(lv, &shop);
    let prev_list = prev.as_ref().and_then(List::of);
    let level = stock_level(lv, pos, prev_list.as_ref());
    let Some(network) = network else {
        status(
            lv.host,
            player,
            "create.stock_keeper.keeper_missing",
            Some("red"),
        );
        deny(lv);
        return;
    };
    let give = |lv: &mut ServerLevel<'_>, s: ItemStack| {
        if items::held(&*lv.host, player, Hand::Main).is_some()
            || !items::set_held(lv.host, player, Hand::Main, Some(s.clone()))
        {
            items::give_back(lv.host, player, s);
        }
    };
    if level == 0 {
        status(
            lv.host,
            player,
            "create.stock_keeper.out_of_stock",
            Some("red"),
        );
        deny(lv);
        if let Some(p) = prev {
            give(lv, p);
        }
        return;
    }
    let mut list = List {
        purchases: Vec::new(),
        owner: shop.owner,
        network,
    };
    if onto {
        match prev_list {
            Some(p) if p.owner == shop.owner && p.network == network => list = p,
            _ => onto = false,
        }
    }
    if list.purchases(pos) >= level {
        for e in &mut list.purchases {
            if e.0 == pos {
                e.1 = e.1.min(level);
            }
        }
        status(
            lv.host,
            player,
            "create.stock_keeper.limited_stock",
            Some("red"),
        );
    } else {
        let (at, players) = (centre(pos), SoundSource::Players);
        let _ = (lv.level).play_sound(
            &mut *lv.host,
            "create:confirm_2",
            at,
            players,
            0.5,
            1.0,
            None,
        );
        match list.purchases.iter_mut().find(|e| e.0 == pos) {
            Some(e) => e.1 += 1,
            None => list.purchases.push((pos, 1)),
        }
        if !onto {
            let t = Text::translate("create.stock_keeper.use_list_to_add_purchases", Vec::new())
                .with_style(keeper::style("#EEEEEE", false));
            let _ = player.action_bar(lv.host, t);
            sound(lv, "minecraft:item.book.page_turn", centre(pos), 1.0, 1.5);
        }
    }
    if let Some(s) = list_stack(&*lv.host, &list, &shop.address) {
        give(lv, s);
    }
}

/// `StockTickerInteractionHandler.interactWithShop`: the shopping list in hand, given to the
/// keeper of the ticker at `ticker`: the order in stock, room for the payment, the payment
/// taken from the player's inventory into the ticker, the order sent to the list's address.
pub(super) fn checkout(lv: &mut ServerLevel<'_>, player: PlayerRef, ticker: [i32; 3]) {
    let Some(stack) = items::held(&*lv.host, player, Hand::Main) else {
        return;
    };
    let Some(list) = List::of(&stack) else { return };
    let dim = lv.dim;
    let at = player
        .entity()
        .position(&*lv.host)
        .map_or(centre(ticker), |p| p.map(|v| v.floor() + 0.5));
    let deny = |lv: &mut ServerLevel<'_>| deny_sound(lv, at, 1.0);
    if network_at(dim, ticker) != Some(list.network) {
        deny(lv);
        status(
            lv.host,
            player,
            "create.stock_keeper.wrong_network",
            Some("red"),
        );
        return;
    }
    let later = || Errand::Checkout(player.uuid(), ticker);
    if !levels::ready(lv, &[list.network], false, later) {
        return;
    }
    let (order, payment) = list.bake(dim, None);
    // Must be up to date.
    let stock = network_stock(lv, list.network, true);
    let wanted: Vec<(Key, u32)> = order
        .by_count()
        .into_iter()
        .map(|(k, n)| (k, n.max(0) as u32))
        .collect();
    if wanted.iter().any(|(k, n)| stock.count_of(k) < *n as i32) {
        deny(lv);
        status(
            lv.host,
            player,
            "create.stock_keeper.stock_level_too_low",
            Some("red"),
        );
        return;
    }
    // Room in the ticker's 27 slots.
    let mut occupied = payment_slots(&*lv.host, &payment);
    let used = with(dim, |n| {
        n.tickers
            .get(&ticker)
            .map_or(0, |t| t.payments.iter().flatten().count())
    });
    occupied -= 27 - used as i32;
    if occupied > 0 {
        deny(lv);
        status(
            lv.host,
            player,
            "create.stock_keeper.cash_register_full",
            Some("red"),
        );
        return;
    }
    // Pay: first see that the inventory holds it all, then take it.
    let mut tally = payment.clone();
    let mut plan: Vec<(items::Slot, ItemStack, u32)> = Vec::new();
    let mut paid: Vec<ItemStack> = Vec::new();
    for (i, s) in player
        .inventory_slots(&*lv.host)
        .unwrap_or_default()
        .into_iter()
        .filter(|(i, _)| *i < 36)
    {
        let k = Key::of(&s);
        let left = tally.count_of(&k);
        if left <= 0 {
            continue;
        }
        let n = (s.count() as i32).min(left);
        tally.add(&k, -n);
        if let Some(t) = body::with_count(&s, n as u32) {
            paid.push(t);
        }
        plan.push((items::Slot::Inventory(i), s, n as u32));
    }
    if tally.total() != 0 {
        deny(lv);
        status(
            lv.host,
            player,
            "create.stock_keeper.too_broke",
            Some("red"),
        );
        return;
    }
    // The list leaves the hand before any payment does; a payment the game refuses gives every
    // slot and the list back.
    if !items::set_held(lv.host, player, Hand::Main, None) {
        return;
    }
    if items::debit(&mut *lv.host, player, plan).is_none() {
        if !items::set_held(lv.host, player, Hand::Main, Some(stack.clone())) {
            items::give_back(lv.host, player, stack);
        }
        return;
    }
    pay_into(lv, ticker, paid);
    let address = super::text(items::custom(&stack).get(&LIST_ADDRESS.into()));
    let order = Order::simple(wanted);
    with(dim, |n| {
        if let Some(t) = n.tickers.get_mut(&ticker) {
            t.previous.clone_from(&address);
        }
        n.unsaved.push((ticker[0] >> 4, ticker[2] >> 4));
    });
    super::broadcast(
        lv,
        list.network,
        RequestType::Player,
        &order,
        None,
        &address,
    );
    if !order.is_empty() {
        sound(lv, "create:stock_ticker_trade", centre(ticker), 1.0, 1.0);
    }
}

/// The slots [`pay_into`] fills with `payment`.
fn payment_slots(host: &dyn Host, payment: &Summary<Key>) -> i32 {
    let slots = |(k, n): &(Key, i32)| {
        let max = crate::glue::logistics::items::slot_limit(host, &k.0) as i32;
        (n + max - 1) / max
    };
    payment.by_count().iter().map(slots).sum()
}

/// `ItemHandlerHelper.insertItemStacked` into the ticker's `receivedPayments`.
pub(super) fn pay_into(lv: &mut ServerLevel<'_>, ticker: [i32; 3], taken: Vec<ItemStack>) {
    let host = &*lv.host;
    let maxes: Vec<u32> = taken
        .iter()
        .map(|s| crate::glue::logistics::items::slot_limit(host, s))
        .collect();
    with(lv.dim, |n| {
        let Some(t) = n.tickers.get_mut(&ticker) else {
            return;
        };
        for (s, max) in taken.into_iter().zip(maxes) {
            let mut left = s.count();
            for p in t.payments.iter_mut().flatten() {
                if left == 0 {
                    break;
                }
                if !p.is_stackable_with(&s) {
                    continue;
                }
                let room = max.saturating_sub(p.count());
                let put = room.min(left);
                if put > 0 {
                    let _ = p.set_count(p.count() + put);
                    left -= put;
                }
            }
            for i in 0..payments::SLOTS {
                if left == 0 {
                    break;
                }
                if t.payments.get(i).is_some_and(Option::is_some) {
                    continue;
                }
                let put = left.min(max);
                payments::set(&mut t.payments, i, body::with_count(&s, put));
                left -= put;
            }
        }
        n.unsaved.push((ticker[0] >> 4, ticker[2] >> 4));
    });
}

/// `ShoppingListItem.use` / `useOn`: sneaking with it in the main hand throws it away.
pub(super) fn discard_list(
    host: &mut dyn crate::platform::ServerHost,
    player: PlayerRef,
    hand: Hand,
) -> bool {
    if hand != Hand::Main || !items::sneaking(&*host, player) {
        return false;
    }
    if !items::set_held(host, player, hand, None) {
        return true;
    }
    status(
        host,
        player,
        "create.table_cloth.shopping_list_discarded",
        None,
    );
    let at = player.entity().position(&*host).unwrap_or([0.0; 3]);
    let _ = player.play_sound(
        host,
        "minecraft:item.book.page_turn",
        SoundSource::Players,
        1.0,
        1.0,
    );
    let _ = at;
    true
}

// ---------------------------------------------------------------------------------------------
// Programmed cloths

/// `TableClothBlock.setPlacedBy` with `AutoRequestData.readFromItem`: a programmed cloth
/// placed by a player becomes their shop, facing them; whether its ticker is near enough and in
/// this dimension is said.
pub(crate) fn placed(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    stack: &ItemStack,
) {
    let custom = items::custom(stack);
    let Some(Tag::Compound(c)) = custom.get(&super::AUTO_REQUEST.into()) else {
        return;
    };
    let host: &dyn Host = &*lv.host;
    let order = order_of(host, c.get(&"EncodedRequest".into()));
    let address = super::text(c.get(&"EncodedAddress".into()));
    let t = ints(c.get(&TARGET_POS.into()));
    if t.len() != 3 {
        return;
    }
    let ticker = [t[0], t[1], t[2]];
    let dim = super::text(c.get(&TARGET_DIM.into()));
    let d2: i64 = (0..3).map(|i| i64::from(ticker[i] - pos[i]).pow(2)).sum();
    let valid = d2 < 128 * 128 && dim == lv.dimension;
    let t = Text::translate(
        if valid {
            "create.redstone_requester.keeper_connected"
        } else {
            "create.redstone_requester.keeper_too_far_away"
        },
        Vec::new(),
    )
    .with_style(keeper::style(if valid { "white" } else { "red" }, false));
    let _ = player.action_bar(lv.host, t);
    let yaw = player.entity().rotation(&*lv.host).map_or(0.0, |r| r[0]);
    let facing = create_engine::place::horizontal_direction(yaw).opposite();
    let occluded = occluded(lv, pos, facing);
    set_has_entity(lv, pos, true);
    let host: &dyn Host = &*lv.host;
    cloths(lv.dim, |m| {
        m.insert(
            pos,
            Cloth {
                facing,
                occluded,
                shop: Some(Shop {
                    item_data: item_data(host, &order, &address, ticker, &dim),
                    order,
                    address,
                    ticker,
                    dim,
                    owner: crate::glue::processing::acting_for(player.uuid()),
                }),
                ..Cloth::default()
            },
        );
    });
    show(lv, pos);
    crate::glue::advancements::award(lv.host, player, "table_cloth_shop");
}

/// `TableClothBlock.getDrops`: the first table cloth among the `drops` of the shop at `pos`,
/// programmed again (`AutoRequestData.writeToItem`) and glinting, and its place among them. None
/// for a cloth that is no shop.
pub(crate) fn programmed(
    tags: &dyn crate::platform::Tags,
    dim: usize,
    pos: [i32; 3],
    drops: impl Iterator<Item = Option<ItemStack>>,
) -> Option<(usize, ItemStack)> {
    let shop = cloths(dim, |m| m.get(&pos).and_then(|c| c.shop.clone()))?;
    let tag = tags.key(&crate::platform::Identifier::parse("create:table_cloths").ok()?)?;
    let cloth = |s: &ItemStack| tags.is_in_tag(s.item(), tag.typed()) == Some(true);
    let (i, mut stack) = drops
        .enumerate()
        .find_map(|(i, s)| s.filter(cloth).map(|s| (i, s)))?;
    program(&mut stack, shop.item_data);
    Some((i, stack))
}

fn program(stack: &mut ItemStack, request: Tag) {
    items::set_custom(stack, &[(super::AUTO_REQUEST, Some(request))]);
    let _ = stack.set(&super::Glint, true);
}

/// [`programmed`] by what the saved block entity `entity` keeps: whether it is a shop.
pub(crate) fn program_as_saved(stack: &mut ItemStack, entity: &Compound) -> bool {
    let Some(Tag::Compound(cloth)) = entity.get(&DATA.into()) else {
        return false;
    };
    let Some(Tag::Compound(shop)) = cloth.get(&"Shop".into()) else {
        return false;
    };
    let kept = [
        ("EncodedRequest", "Order"),
        ("EncodedAddress", "Address"),
        (TARGET_POS, "Ticker"),
        (TARGET_DIM, "Dim"),
    ];
    let request = kept.into_iter().filter_map(|(key, from)| {
        let value = shop.get(&from.into())?.clone();
        Some((key, value))
    });
    program(stack, Tag::compound(request));
    true
}

// ---------------------------------------------------------------------------------------------
// The price tag

/// The price of the shop at `pos` as the clipboard copies it (`Filtering`).
pub(crate) fn price_of(dim: usize, pos: [i32; 3]) -> Option<ItemStack> {
    cloths(dim, |m| m.get(&pos).and_then(|c| c.price.clone()))
}

/// `TableClothFilteringBehaviour.setFilter` (the predicate: no filter item, no shopping list;
/// the amount kept): whether it took it.
fn set_price(lv: &mut ServerLevel<'_>, pos: [i32; 3], stack: Option<ItemStack>) -> bool {
    let host = &*lv.host;
    if let Some(s) = &stack {
        let id = s.item().name(host);
        if create_engine::filter::FilterItem::of(&id).is_some() || is_list(host, s) {
            return false;
        }
    }
    let one = stack.map(|s| body::with_count(&s, 1).unwrap_or(s));
    let changed = cloths(lv.dim, |m| {
        let c = m.get_mut(&pos)?;
        c.price = one;
        Some(())
    });
    if changed.is_some() {
        show(lv, pos);
    }
    changed.is_some()
}

/// The amount of the price of the shop at `pos`.
pub(crate) fn price_count(dim: usize, pos: [i32; 3]) -> Option<i32> {
    cloths(dim, |m| m.get(&pos).map(|c| c.price_count as i32))
}

/// Whether `player` may paste a price onto the cloth at `pos`: a shop, and its owner.
pub(crate) fn may_paste(dim: usize, pos: [i32; 3], player: u128) -> bool {
    cloths(dim, |m| {
        m.get(&pos)
            .is_some_and(|c| c.shop.is_some() && may_price(c, player))
    })
}

/// The clipboard's paste of a price (`readFromClipboard`).
pub(crate) fn paste_price(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    stack: Option<ItemStack>,
) -> bool {
    set_price(lv, pos, stack)
}

/// The price tag's value box (`interaction::values`): a short click sets the payment item from
/// the main hand (`FilteringBehaviour.onShortInteract`, the owner only: the item frame's sound,
/// or Create's message and deny for an item it refuses), a pick on its board the amount (1 to
/// 100). The amount after.
pub(crate) fn value_settings(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    player: PlayerRef,
    pick: Option<create_engine::board::Settings>,
    short: bool,
) -> Option<i32> {
    let c = cloths(lv.dim, |m| m.get(&pos).cloned())?;
    c.shop.as_ref()?;
    if !may_price(&c, player.uuid()) {
        return Some(c.price_count as i32);
    }
    if short {
        let held = items::held(&*lv.host, player, Hand::Main);
        let id = held.as_ref().map(|s| s.item().name(&*lv.host));
        if !matches!(
            id.as_deref(),
            Some(id) if id == "create:mechanical_arm" || crate::glue::items::is_wrench_id(id)
        ) {
            if set_price(lv, pos, held) {
                sound(
                    lv,
                    "minecraft:entity.item_frame.add_item",
                    centre(pos),
                    0.25,
                    0.1,
                );
            } else {
                let t = Text::translate("create.logistics.filter.invalid_item", Vec::new());
                let _ = player.action_bar(lv.host, t);
                let at = player.entity().position(&*lv.host).unwrap_or(centre(pos));
                deny_sound(lv, at, 1.0);
            }
        }
    }
    if let Some(p) = pick {
        let count = p.value.clamp(1, 100) as u32;
        if count != c.price_count {
            cloths(lv.dim, |m| {
                if let Some(c) = m.get_mut(&pos) {
                    c.price_count = count;
                }
            });
            show(lv, pos);
            // `playFeedbackSound`.
            sound(lv, "minecraft:block.note_block.hat", centre(pos), 0.25, 2.0);
        }
    }
    cloths(lv.dim, |m| m.get(&pos).map(|c| c.price_count as i32))
}

// ---------------------------------------------------------------------------------------------
// Clients

/// The block entity data of the cloth at `pos`; None for any other block, whose data (a copy of
/// all it holds) is not read.
fn client_cloth_data(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Compound> {
    crate::glue::redstone::client_block_of(host, pos).filter(|b| is_cloth(*b))?;
    let level = host.level(host.dimension())?;
    host.block_entity(level, pos)?.data(host)
}

/// The cloth at `pos` as its block entity's data tells this client.
pub(crate) fn client_cloth(
    host: &dyn ClientHost,
    pos: [i32; 3],
) -> Option<(Dir, bool, bool, u128)> {
    let data = client_cloth_data(host, pos)?;
    let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
        return None;
    };
    let shop = match c.get(&"Shop".into()) {
        Some(Tag::Compound(s)) => Some(st::network_from_ints(&ints(s.get(&"Owner".into())))?),
        _ => None,
    };
    Some((
        from_2d(int(c.get(&"Facing".into())).unwrap_or(0)),
        matches!(c.get(&"Occluded".into()), Some(Tag::Byte(b)) if *b != 0),
        shop.is_some(),
        shop.unwrap_or(0),
    ))
}

/// Whether a click on the cloth at `pos` (`local` in it) lands on its price tag's value box, for
/// this client's player (`targetsPriceTag`).
pub(crate) fn client_price_hit(host: &dyn ClientHost, pos: [i32; 3], local: [f64; 3]) -> bool {
    let Some((facing, occluded, shop, owner)) = client_cloth(host, pos) else {
        return false;
    };
    let me = host.local_player().map(|p| p.uuid()).unwrap_or(0);
    shop && (owner == 0 || owner == me) && hits_price(facing, occluded, local)
}

/// The price tag's value box of the shop at `pos` (`TableClothFilterSlot`), and whether it has a
/// price.
pub(crate) fn client_price_tag(
    host: &dyn ClientHost,
    pos: [i32; 3],
) -> Option<(create_engine::filter_box::Pose, bool)> {
    let (facing, occluded, ..) = client_cloth(host, pos)?;
    let pose = create_engine::filter_box::Pose {
        at: price_slot(facing, occluded).map(|v| v as f32),
        turn: [
            create_engine::decor::horizontal_angle(facing) + 180.0,
            if occluded { 90.0 } else { 0.0 },
            0.0,
        ],
        scale: 0.5,
    };
    let data = client_cloth_data(host, pos)?;
    let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
        return None;
    };
    Some((pose, stack_of(host, c.get(&"Price".into())).is_some()))
}

/// The amount the price tag of the cloth at `pos` shows to this client.
pub(crate) fn client_price_count(host: &dyn ClientHost, pos: [i32; 3]) -> Option<i32> {
    let level = host.level(host.dimension())?;
    let data = host.block_entity(level, pos)?.data(host)?;
    let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
        return None;
    };
    Some(int(c.get(&"PriceCount".into())).unwrap_or(1))
}

/// The cloths' block entity: its data to clients, and `TableClothRenderer`.
pub(super) struct ClothEntity;

#[crate::platform::sunrise_part]
impl BlockPart for ClothEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for ClothEntity {
    fn block_entity_update_tag(
        &self,
        event: &mut BlockEntityUpdateTagEvent<'_>,
    ) -> Option<Compound> {
        // The shop and its items, and the sides its neighbours cull for the corners
        // (`decor::cloth`, drawn by its part on this type).
        crate::glue::told::update_tag(
            event.pos,
            event.entity.nbt(),
            [DATA, crate::glue::decor::cloth::CULL].into_iter(),
        )
    }

    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        if let Some(mut event) = crate::glue::Submit::of(event) {
            self.submit(host, &mut event);
        }
    }
}

impl ClothEntity {
    /// `TableClothRenderer`: a shop's price tag (on top or down its side), and its items (the
    /// shop's first four of its order, else those set down): one in the middle, more round it,
    /// 5 px out; flat items standing up to face the camera. The tag's payment item and
    /// amount sit on its value box (`FilteringRenderer`).
    pub(crate) fn submit(
        &self,
        host: &dyn crate::platform::ClientHost,
        event: &mut crate::glue::Submit<'_>,
    ) -> bool {
        let Some(Tag::Compound(c)) = event.entity.nbt().get(&DATA.into()) else {
            return false;
        };
        let shown = drawn_cloth(host, event.pos, c);
        let cloth = &shown.cloth;
        let draw = &mut *event.draw;
        let rot = 180.0
            - match cloth.facing {
                Dir::West => 90.0,
                Dir::North => 180.0,
                Dir::East => 270.0,
                _ => 0.0,
            };
        let centre = [0.5f32; 3];
        if cloth.shop.is_some() {
            let name = if cloth.occluded {
                "part_table_cloth_price_top"
            } else {
                "part_table_cloth_price_side"
            };
            if let Some(tag) = states::partial(name) {
                draw.push();
                draw.rotate_about([0.0, 1.0, 0.0], rot, centre);
                crate::glue::states::draw_block(&mut *draw, tag, &[("facing", "up")]);
                draw.pop();
            }
            if let Some(price) = &cloth.price {
                draw_price(host, draw, cloth, price);
            }
        }
        draw.push();
        draw.rotate_about([0.0, 1.0, 0.0], rot, centre);
        let n = shown.stands.len();
        // `DepotRenderer.renderItem` takes a riding one's place in its structure for the world's, and
        // turns its goods to nowhere; here they face the camera too.
        let eye = match event.riding {
            Some(r) => r.camera.map(|w| w.map(|v| v as f32 + 0.5)),
            None => host
                .camera()
                .map(|c| [0, 1, 2].map(|k| (c.position[k] - f64::from(event.pos[k])) as f32)),
        };
        let yaw = crate::glue::logistics::client::facing_camera(centre, eye);
        let mut turns = false;
        for (i, (s, &(block_item, upright))) in shown_stacks(cloth).zip(&shown.stands).enumerate() {
            draw.push();
            draw.translate([0.5, 3.0 / 16.0, 0.5]);
            if n > 1 {
                let a = i as f32 * (360.0 / n as f32) + 45.0;
                draw.rotate_about([0.0, 1.0, 0.0], a, [0.0; 3]);
                draw.translate([0.0, if i % 2 == 0 { -0.005 } else { 0.0 }, 5.0 / 16.0]);
                draw.rotate_about([0.0, 1.0, 0.0], -a, [0.0; 3]);
            }
            if !block_item {
                draw.rotate_about([0.0, 1.0, 0.0], -rot + 180.0, [0.0; 3]);
            }
            if upright {
                draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.0; 3]);
                turns = true;
            }
            for copy in 0..depot::copies(s.count().max(1)) {
                let (at, scale) = depot::standing_copy(copy, block_item, upright);
                draw.push();
                draw.translate(at);
                draw.scale([scale; 3]);
                draw.item(s, ItemDisplayContext::Fixed, None, 0);
                draw.pop();
            }
            draw.pop();
        }
        draw.pop();
        // An upright item faces the camera: drawn again each frame.
        if !turns {
            event.keep();
        }
        turns
    }
}

/// `FilteringRenderer` on the price tag's box (`TableClothFilterSlot.rotate`: turned to the
/// cloth's facing, tipped flat on top): the payment item at the box's scale.
fn draw_price(
    host: &dyn ClientHost,
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    cloth: &Cloth,
    price: &ItemStack,
) {
    let slot = price_slot(cloth.facing, cloth.occluded);
    let yrot = 180.0
        - match cloth.facing {
            Dir::West => 90.0,
            Dir::North => 180.0,
            Dir::East => 270.0,
            _ => 0.0,
        };
    let solid = host.item_uses_block_light(price, ItemDisplayContext::Fixed);
    let scale = 0.5 * (if solid { 1.0 } else { 0.5 } + 1.0 / 64.0);
    draw.push();
    draw.translate(slot.map(|v| v as f32));
    draw.rotate_about([0.0, 1.0, 0.0], yrot, [0.0; 3]);
    if cloth.occluded {
        draw.rotate_about([1.0, 0.0, 0.0], 90.0, [0.0; 3]);
    }
    draw.scale([scale; 3]);
    if !solid {
        draw.translate([0.0, 0.0, -0.15]);
    }
    draw.item(price, ItemDisplayContext::Fixed, None, 0);
    draw.pop();
}

/// The cloths' block entity type, on every table cloth.
pub(super) fn register(r: &mut dyn crate::platform::Registrar) {
    let names: Vec<String> = Block::ALL
        .iter()
        .filter(|b| is_cloth(**b))
        .map(|b| format!("create:{}", b.name()))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let kind = r.block_entity_type(TYPE).blocks(&refs).build();
    super::super::entity_data::attach(r, &kind);
    if let Err(e) = r.block_entity_part(&kind, ClothEntity) {
        crate::create_log!("[create] the table cloth block entity's part was refused: {e:?}");
    }
    for n in &names {
        let key = r.item_key(n);
        r.item_part(key, ClothItem);
    }
    let list = r.item_key("create:shopping_list");
    r.item_part(list, ShoppingListPart);
}

/// The cloth items: a programmed one placed becomes a shop (`setPlacedBy`); its tooltip.
struct ClothItem;

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for ClothItem {
    fn on_block_placed_by(
        &self,
        host: &mut dyn crate::platform::ServerHost,
        event: &mut crate::platform::OnBlockPlacedByEvent<'_>,
    ) {
        let Some(player) = event.placer else { return };
        let Some(dimension) = event
            .level
            .dimension()
            .id(&*host)
            .map(str::to_owned)
            .map(|d| d.to_string())
        else {
            return;
        };
        let Some(mut lv) = ServerLevel::new(host, &dimension) else {
            return;
        };
        placed(&mut lv, player, event.pos, event.stack);
    }

    /// `TableClothBlockItem.appendHoverText`: a programmed cloth says so and lists its order.
    fn tooltip(&self, host: &dyn ClientHost, event: &mut crate::platform::TooltipEvent<'_, '_>) {
        let custom = items::custom(event.stack);
        let Some(Tag::Compound(c)) = custom.get(&super::AUTO_REQUEST.into()) else {
            return;
        };
        let line = |key: &str| Text::translate(key, Vec::new());
        let _ = event
            .lines
            .push((line("create.table_cloth.shop_configured"), 0xFFAA00));
        for (k, n) in order_of(host, c.get(&"EncodedRequest".into())) {
            let name = host.hover_name(&k.0).unwrap_or_default();
            let _ = event
                .lines
                .push((name.append(Text::literal(format!(" x{n}"))), 0xAAAAAA));
        }
        let _ = event
            .lines
            .push((line("create.logistically_linked.tooltip_clear"), 0x555555));
    }
}

/// The shopping list: thrown away when used sneaking; its tooltip lists what it orders and
/// costs.
struct ShoppingListPart;

#[crate::platform::sunrise_part]
impl crate::platform::ItemPart for ShoppingListPart {
    fn use_item(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseItemEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                discard_list(host, player, event.hand).then_some(InteractionResult::Success)
            }
            crate::platform::HostSide::Client(host) => {
                let player = host.player(event.player)?;
                (event.hand == Hand::Main && items::sneaking(&*host, player))
                    .then_some(InteractionResult::Success)
            }
        }
    }

    fn use_on(
        &self,
        host: crate::platform::HostSide,
        event: &mut crate::platform::UseOnEvent<'_>,
    ) -> Option<InteractionResult> {
        match host {
            crate::platform::HostSide::Server(host) => {
                let player = crate::glue::player_of(&*host, event.player)?;
                discard_list(host, player, event.hand).then_some(InteractionResult::Success)
            }
            crate::platform::HostSide::Client(host) => {
                let player = host.player(event.player)?;
                (event.hand == Hand::Main && items::sneaking(&*host, player))
                    .then_some(InteractionResult::Success)
            }
        }
    }

    /// `ShoppingListItem.appendHoverText`: the order (grey) and its total cost (gold and
    /// yellow), read from the cloths this client sees; then the hints.
    fn tooltip(&self, host: &dyn ClientHost, event: &mut crate::platform::TooltipEvent<'_, '_>) {
        if let Some(list) = List::of(event.stack) {
            let (order, cost) = client_bake(host, &list);
            for (cost_side, entries) in [(false, order), (true, cost)] {
                if cost_side {
                    let _ = event.lines.push((Text::literal(""), 0xFFFFFF));
                }
                let colour = if cost_side { 0xFFFF55 } else { 0xAAAAAA };
                if entries.len() == 1 {
                    let (s, n) = &entries[0];
                    let head = if cost_side {
                        host.translate("create.table_cloth.total_cost")
                            .unwrap_or_else(|| "Total cost: ".into())
                    } else {
                        String::new()
                    };
                    let line = Text::literal(head)
                        .append(host.hover_name(s).unwrap_or_default())
                        .append(Text::literal(format!(" x{n}")));
                    let _ = event.lines.push((line, colour));
                } else {
                    if cost_side {
                        let _ = event.lines.push((
                            Text::translate("create.table_cloth.total_cost", Vec::new()),
                            0xFFAA00,
                        ));
                    }
                    for (s, n) in entries {
                        let name = host.hover_name(&s).unwrap_or_default();
                        let _ = event
                            .lines
                            .push((name.append(Text::literal(format!(" x{n}"))), colour));
                    }
                }
            }
        }
        let _ = event.lines.push((
            Text::translate("create.table_cloth.hand_to_shop_keeper", Vec::new()),
            0xAAAAAA,
        ));
        let _ = event.lines.push((
            Text::translate("create.table_cloth.sneak_click_discard", Vec::new()),
            0x555555,
        ));
    }
}

/// Stacks and how many of each, most first.
type Counted = Vec<(ItemStack, i32)>;

/// `bakeEntries` on a client, from the cloths' block entity data: the order and the cost, most
/// first.
fn client_bake(host: &dyn ClientHost, list: &List) -> (Counted, Counted) {
    let (mut out, mut cost): (Summary<Key>, Summary<Key>) = Default::default();
    let Some(level) = host.level(host.dimension()) else {
        return (Vec::new(), Vec::new());
    };
    for (p, n) in &list.purchases {
        let Some(data) = host.block_entity(level, *p).and_then(|e| e.data(host)) else {
            continue;
        };
        let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
            continue;
        };
        let cloth = cloth_of(host, c);
        let Some(shop) = cloth.shop else { continue };
        if let Some(price) = &cloth.price {
            cost.add(&Key::of(price), (cloth.price_count * n) as i32);
        }
        for (k, count) in &shop.order {
            out.add(k, (count * n) as i32);
        }
    }
    let flat = |s: Summary<Key>| s.by_count().into_iter().map(|(k, n)| (k.0, n)).collect();
    (flat(out), flat(cost))
}

// ---------------------------------------------------------------------------------------------
// The overlay

/// `TableClothOverlayRenderer.tick` and `BlueprintOverlayRenderer.displayClothShop` /
/// `renderOverlay`: looking at a shop (not with a clipboard, not at its price tag), the HUD
/// shows the price (lit while it is set and stock is left beyond the purchases on the list in
/// hand), an arrow (red while the shop is unusable) and what one purchase gives, over the
/// trade backdrop, with the list's purchases of it.
pub(super) fn render_overlay(host: &dyn ClientHost, draw: &mut dyn crate::platform::DrawContext) {
    if overlay::hidden(host) {
        return;
    }
    let target = host.crosshair_target();
    if let Some(crate::platform::CrosshairTarget::Entity { entity, .. }) = target {
        checkout_overlay(host, draw, entity);
        return;
    }
    let Some(crate::platform::CrosshairTarget::Block { pos, hit, .. }) = target else {
        return;
    };
    let pos = [pos.x, pos.y, pos.z];
    let Some(player) = host.local_player() else {
        return;
    };
    if player.game_mode(host) == Some(crate::platform::GameMode::Spectator) {
        return;
    }
    let Some(data) = client_cloth_data(host, pos) else {
        return;
    };
    let Some(Tag::Compound(c)) = data.get(&DATA.into()) else {
        return;
    };
    let cloth = cloth_of(host, c);
    let Some(shop) = &cloth.shop else { return };
    let held = items::held(host, player, Hand::Main);
    if held
        .as_ref()
        .is_some_and(|s| s.item().name(host) == "create:clipboard")
    {
        return;
    }
    let local = [0, 1, 2].map(|i| hit.point[i] - f64::from(pos[i]));
    if client_price_hit(host, pos, local) {
        return;
    }
    let list = held.as_ref().and_then(List::of);
    let purchases = list.as_ref().map_or(0, |l| l.purchases(pos));
    // `getStockLevelForTrade` with the list's other purchases taken off.
    let modifier = list.as_ref().map(|l| {
        let mut other = l.clone();
        other.purchases.retain(|e| e.0 != pos);
        client_bake(host, &other).0
    });
    let mut level_left = i32::MAX;
    for (i, (k, n)) in shop.order.iter().enumerate() {
        if *n == 0 {
            continue;
        }
        let have = cloth.stock.get(i).copied().unwrap_or(0);
        let taken: i32 = modifier
            .iter()
            .flatten()
            .filter(|(s, _)| Key::of(s) == *k)
            .map(|(_, n)| *n)
            .sum();
        level_left = level_left.min((have - taken) / *n as i32);
    }
    let stock_level = level_left.max(0) as u32;
    let price = cloth
        .price
        .as_ref()
        .and_then(|p| body::with_count(p, cloth.price_count));
    let invalid = price.is_none() || stock_level == 0;
    let size = draw.size();
    let results: Vec<Option<ItemStack>> = shop
        .order
        .iter()
        .map(|(k, n)| body::with_count(&k.0, *n))
        .collect();
    let place = overlay::place(size, 1, Some(results.len()));
    let mid = trade_backdrop(draw, size, &place);
    if purchases > 0
        && let Some(list_item) = body::new_stack(host, "create:shopping_list", 1)
    {
        draw.item_stack(&list_item, [mid + 20.0, place.y - 20.0], 16.0);
        draw.text(
            &format!("x{purchases}"),
            [mid + 36.0, place.y - 16.0],
            0xFFEE_EEEE,
            true,
        );
    }
    let lit = !invalid && stock_level > purchases;
    let price = overlay::Slot {
        has: price.is_some() && stock_level > purchases,
        stack: price,
        count: None,
    };
    let output = overlay::Output {
        results: &results,
        lit: if lit { Lit::Active } else { Lit::Dark },
        bad: invalid,
    };
    overlay::render(draw, &[price], Some(&output));
    // Each result's tooltip in turn, 40 GUI ticks each, at the screen's corner. As Create's:
    // the turn counts only results with more than their name, but is matched against every
    // result's index.
    let tips: Vec<Vec<Text>> = results
        .iter()
        .map(|s| {
            s.as_ref()
                .map(|s| items::tooltip_lines(host, s, false))
                .unwrap_or_default()
        })
        .collect();
    let cycle = tips.iter().filter(|t| t.len() > 1).count() as u32;
    if cycle > 0 {
        let turn = (GUI_TICKS.with(Cell::get) / 40) % cycle;
        for (i, lines) in tips.iter().enumerate() {
            if lines.len() > 1 && turn == i as u32 {
                let _ = draw.gui_tooltip(lines, size);
            }
        }
    }
}

thread_local! {
    /// `Gui.tickCount`: the client ticks run while the game is not paused.
    static GUI_TICKS: Cell<u32> = const { Cell::new(0) };
}

/// A client tick: `Gui.tick` counts it unless the game is paused.
pub(super) fn tick(host: &dyn ClientHost) {
    if !host.is_paused() {
        GUI_TICKS.with(|t| t.set(t.get().wrapping_add(1)));
        let now = GUI_TICKS.get();
        DRAWN.with_borrow_mut(|m| m.retain(|_, d| now.wrapping_sub(d.tick) < DRAWN_FOR));
    }
}

/// `TableClothOverlayRenderer.tick` on a seated keeper with a shopping list in hand, and
/// `BlueprintOverlayRenderer.displayShoppingList`: what the list costs (each lit while the
/// inventory holds it, else its count in gold) and what it orders. The keeper is a riding mob
/// with one stock ticker beside it or a block above that (`getStockTickerPosition`).
fn checkout_overlay(
    host: &dyn ClientHost,
    draw: &mut dyn crate::platform::DrawContext,
    keeper: crate::platform::EntityRef,
) {
    let Some(player) = host.local_player() else {
        return;
    };
    let Some(held) = items::held(host, player, Hand::Main) else {
        return;
    };
    let Some(list) = List::of(&held) else { return };
    if !keeper
        .root_vehicle(host)
        .is_some_and(|root| root != keeper && super::keeper::seat_vehicle(host, root))
        || keeper.kind(host).map(|k| k.name(host)).as_deref() == Some("create:package")
    {
        return;
    }
    let Some(at) = keeper.block_position(host) else {
        return;
    };
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let mut tickers = Vec::new();
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        for dy in [0, 1] {
            let p = [at[0] + dx, at[1] + dy, at[2] + dz];
            if level
                .block_state(host, p)
                .is_some_and(|s| s.block() == states::key(Block::StockTicker))
            {
                tickers.push(p);
            }
        }
    }
    let [ticker] = tickers[..] else { return };
    // `tickerBE.behaviour.freqId.equals(list.shopNetwork())`: the keeper serves the list's shop.
    let network = host
        .block_entity(level, ticker)
        .and_then(|e| e.data(host))
        .and_then(|d| {
            crate::glue::kinetics::synced(&d, super::TICKER_NETWORK)
                .map(|t| st::network_from_ints(&ints(Some(t))))
        })
        .flatten();
    if network != Some(list.network) {
        return;
    }
    let (order, cost) = client_bake(host, &list);
    let inventory: Vec<ItemStack> = player
        .inventory_slots(host)
        .unwrap_or_default()
        .into_iter()
        .filter(|(i, _)| *i < 36)
        .map(|(_, s)| s)
        .collect();
    let slots: Vec<overlay::Slot> = cost
        .iter()
        .map(|(s, n)| {
            // `canAfford`: the same item and components, enough of it in the inventory.
            let have: i32 = inventory
                .iter()
                .filter(|i| i.is_stackable_with(s))
                .map(|i| i.count() as i32)
                .sum();
            let has = have >= *n;
            overlay::Slot {
                stack: body::with_count(s, (*n).max(1) as u32),
                has,
                count: (!has).then(|| format!("\u{a7}6{n}")),
            }
        })
        .collect();
    let results: Vec<Option<ItemStack>> = order
        .iter()
        .map(|(s, n)| body::with_count(s, (*n).max(1) as u32))
        .collect();
    let size = draw.size();
    let place = overlay::place(size, slots.len(), Some(results.len()));
    trade_backdrop(draw, size, &place);
    let invalid = cost.is_empty();
    let output = overlay::Output {
        results: &results,
        lit: if invalid { Lit::Dark } else { Lit::Active },
        bad: invalid,
    };
    overlay::render(draw, &slots, Some(&output));
}

/// `TooltipRenderUtil.renderTooltipBackground` in 0x55000000 and `TRADE_OVERLAY`, under a shop's
/// overlay; the middle of the screen.
fn trade_backdrop(
    draw: &mut dyn crate::platform::DrawContext,
    size: [f32; 2],
    at: &overlay::Place,
) -> f32 {
    let rect = [at.x - 2.0, at.y + 1.0, at.width + 4.0, 19.0];
    draw.fill(rect, 0x5500_0000);
    let mid = (size[0] / 2.0).floor();
    draw.sprite(
        "create:gui/widgets",
        [128.0, 98.0, 96.0, 46.0],
        [mid - 48.0, at.y - 19.0, 96.0, 46.0],
        None,
    );
    mid
}

/// A cloth at `pos` that is a shop of the ticker at `ticker`.
#[cfg(test)]
pub(crate) fn test_shop(pos: [i32; 3], ticker: [i32; 3]) {
    let data = Tag::compound([(TARGET_POS, Tag::IntArray(ticker.to_vec()))]);
    let shop = Shop {
        order: Vec::new(),
        address: "home".to_owned(),
        ticker,
        dim: "minecraft:overworld".to_owned(),
        owner: 0,
        item_data: data,
    };
    let cloth = Cloth {
        shop: Some(shop),
        ..Cloth::default()
    };
    cloths(0, |m| m.insert(pos, cloth));
}

#[cfg(test)]
mod deployer_tests {
    use super::*;
    use crate::glue::processing::as_deployer;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};

    /// `TableClothBlock.setPlacedBy`: a cloth a deployer places is its owner's shop, whose price
    /// they set and others don't (`TableClothFilteringBehaviour.mayInteract`).
    #[test]
    fn a_cloth_a_deployer_places_is_its_owner_s_shop() {
        const OWNER: u128 = 0xA11CE;
        const FAKE: u128 = create_engine::deployer::FAKE_UUID;
        isolated_assembly(
            "glue::stock::shop::deployer_tests::a_cloth_a_deployer_places_is_its_owner_s_shop",
            || {
                let (mut s, world) = TestServer::with_carts(&[], |_| {});
                crate::glue::world::with_test_world(world, || {
                    let lv = s.level();
                    let fake = lv.host.fake_player(lv.level, FAKE, "Deployer").unwrap();
                    let mut cloth = s.stack("minecraft:stone", 1);
                    let request =
                        Compound::from([(TARGET_POS.into(), Tag::IntArray(vec![0, 64, 1]))]);
                    items::set_custom(
                        &mut cloth,
                        &[(super::super::AUTO_REQUEST, Some(Tag::Compound(request)))],
                    );
                    let mut owner = |pos: [i32; 3], of| {
                        as_deployer(of, || placed(&mut s.level(), fake, pos, &cloth));
                        cloths(0, |m| m[&pos].shop.as_ref().unwrap().owner)
                    };
                    assert_eq!(owner([0, 64, 0], Some(OWNER)), OWNER);
                    assert_eq!(owner([2, 64, 0], None), FAKE);
                    assert!(may_paste(0, [0, 64, 0], OWNER));
                    assert!(!may_paste(0, [0, 64, 0], 0xB0B));
                    assert!(as_deployer(Some(OWNER), || may_paste(0, [0, 64, 0], FAKE)));
                });
            },
        );
    }

    /// A payment is refused unless every slot it takes is free: what finds none would be lost.
    #[test]
    fn a_payment_counts_the_slots_it_takes() {
        isolated_assembly(
            "glue::stock::shop::deployer_tests::a_payment_counts_the_slots_it_takes",
            || {
                let (mut s, _) = TestServer::with_carts(&[], |_| {});
                let ticker = [0, 64, 0];
                for (size, slots) in [(99, 2), (64, 2), (16, 7)] {
                    let mut coin = s.stack("minecraft:stone", 1);
                    let own = [("minecraft:max_stack_size".into(), Tag::Int(size))];
                    coin.set_components(Compound::from(own)).unwrap();
                    let mut price = Summary::default();
                    price.add(&Key::of(&coin), 99);
                    assert_eq!(payment_slots(&s, &price), slots);
                    with(0, |n| n.tickers.insert(ticker, Default::default()));
                    pay_into(
                        &mut s.level(),
                        ticker,
                        vec![body::with_count(&coin, 99).unwrap()],
                    );
                    let taken = with(0, |n| n.tickers[&ticker].payments.len());
                    assert_eq!(taken, slots as usize);
                }
            },
        );
    }

    /// `TableClothFilteringBehaviour`: the owner's deployer sets the price from anywhere on the
    /// cloth, another's is a customer, and a player must hit the tag. None of it costs an item.
    #[test]
    fn an_owner_s_deployer_sets_the_price() {
        use crate::glue::deployer_clicks::{FAKE, PLAYER, POS, coal, middle, place, run};
        const CLOTH: &str = "create:red_table_cloth[entity=true]";
        run(
            "glue::stock::shop::deployer_tests::an_owner_s_deployer_sets_the_price",
            &[(CLOTH, 0)],
            &[],
            |s| {
                place(s, POS, CLOTH);
                test_shop(POS, [9, 64, 9]);
                cloths(0, |m| {
                    let cloth = m.get_mut(&POS).unwrap();
                    cloth.shop.as_mut().unwrap().owner = PLAYER;
                    cloth.price_count = 7;
                });
                let price = |s: &TestServer| price_of(0, POS).map(|p| p.item().name(s));
                let held = s.stack("minecraft:coal", 2);
                let top = middle(Dir::Up);
                as_deployer(Some(0xB0B), || s.click(FAKE, Some(&held), top, &[]));
                assert_eq!(price(s), None);
                s.click(PLAYER, Some(&held), top, &[]);
                assert_eq!(price(s), None);
                let used = as_deployer(Some(PLAYER), || s.click(FAKE, Some(&held), top, &[]));
                assert!(used.consumes_action());
                assert_eq!(price(s).as_deref(), Some("minecraft:coal"));
                assert_eq!(price_count(0, POS), Some(7));
                assert_eq!(s.carried(FAKE), coal(2));
                let wrench = s.stack("create:wrench", 1);
                as_deployer(Some(PLAYER), || s.click(FAKE, Some(&wrench), top, &[]));
                assert_eq!(price(s).as_deref(), Some("minecraft:coal"));
                as_deployer(Some(PLAYER), || s.click(FAKE, None, top, &[]));
                assert_eq!(price(s), None);
            },
        );
    }

    /// `TableClothFilteringBehaviour.acceptsValueSettings`: the owner's click gives a tag without a
    /// price its price, a message doesn't; one with a price waits for the message.
    #[test]
    fn the_owner_s_click_prices_a_blank_tag_only() {
        use crate::glue::deployer_clicks::{PLAYER, POS, place, run};
        use crate::platform::prelude::PlayersHost as _;
        const CLOTH: &str = "create:red_table_cloth[entity=true]";
        run(
            "glue::stock::shop::deployer_tests::the_owner_s_click_prices_a_blank_tag_only",
            &[(CLOTH, 0)],
            &["minecraft:dirt"],
            |s| {
                place(s, POS, CLOTH);
                test_shop(POS, [9, 64, 9]);
                let tag = cloths(0, |m| {
                    let cloth = m.get_mut(&POS).unwrap();
                    cloth.shop.as_mut().unwrap().owner = PLAYER;
                    cloth.occluded = true;
                    let slot = price_slot(cloth.facing, true);
                    [0, 1, 2].map(|i| f64::from(POS[i]) + slot[i])
                });
                let message = |s: &mut TestServer| {
                    let held = s.stack("minecraft:dirt", 1);
                    s.act(PLAYER, Some(&held));
                    let player = s.player(PLAYER).unwrap();
                    let short = Some(false);
                    crate::glue::interaction::values::settings_at(
                        &mut s.level(),
                        player,
                        POS,
                        None,
                        short,
                        false,
                    );
                    price_of(0, POS).map(|p| p.item().name(s))
                };
                assert_eq!(message(s), None);
                for held in ["minecraft:coal", "minecraft:dirt"] {
                    let held = s.stack(held, 1);
                    assert!(
                        s.click(PLAYER, Some(&held), (POS, Dir::Up, tag), &[])
                            .consumes_action()
                    );
                    let price = price_of(0, POS).map(|p| p.item().name(s));
                    assert_eq!(price.as_deref(), Some("minecraft:coal"));
                }
                assert_eq!(message(s).as_deref(), Some("minecraft:dirt"));
            },
        );
    }

    /// `TableClothBlockEntity` is a `Clearable`: set over or moved away, it drops nothing that lay
    /// on it.
    #[test]
    fn a_cloth_set_over_drops_nothing() {
        use crate::glue::deployer_clicks::{place, run};
        use crate::platform::BlockUpdateFlags as Flags;
        const AT: [i32; 3] = [0, 64, 0];
        const CLOTH: &str = "create:red_table_cloth[entity=true]";
        run(
            "glue::stock::shop::deployer_tests::a_cloth_set_over_drops_nothing",
            &[(CLOTH, 0)],
            &["minecraft:gold_ingot"],
            |s| {
                s.tells_all = true;
                let cleared = Flags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                for (flags, want) in [
                    (Flags::NEIGHBORS, 1),
                    (cleared, 0),
                    (cleared | Flags::SUPPRESS_DROPS, 0),
                ] {
                    place(s, AT, CLOTH);
                    level_tick(&mut s.level());
                    let gold = s.stack("minecraft:gold_ingot", 1);
                    cloths(0, |m| m.entry(AT).or_default().items.push(gold));
                    s.dropped.clear();
                    let air = s.state("minecraft:air");
                    assert!(s.level().set_state(AT, air, flags));
                    level_tick(&mut s.level());
                    assert_eq!(s.dropped.len(), want, "{flags:?}");
                }
            },
        );
    }

    /// `TableClothBlock.getDrops` looks for the cloth among the drops by its tag.
    #[test]
    fn the_cloth_is_programmed_wherever_it_lies_among_the_drops() {
        const AT: [i32; 3] = [0, 64, 0];
        const CLOTH: &str = "create:red_table_cloth";
        isolated_assembly(
            "glue::stock::shop::deployer_tests::the_cloth_is_programmed_wherever_it_lies_among_the_drops",
            || {
                let items = ["minecraft:paper", CLOTH];
                let (mut s, world) = TestServer::with_extra_states_and_items(&[], &items, |_| {});
                s.tag_item("create:table_cloths", CLOTH);
                crate::glue::world::with_test_world(world, || {
                    let [paper, cloth] = items.map(|id| s.stack(id, 1));
                    let found = |s: &mut TestServer, drops: &[&ItemStack]| {
                        let drops = drops.iter().map(|d| Some((*d).clone()));
                        programmed(s.level().host.tags(), 0, AT, drops)
                    };
                    assert_eq!(found(&mut s, &[&cloth]).map(|f| f.0), None, "no shop");
                    let mut request = cloth.clone();
                    let order =
                        Compound::from([(TARGET_POS.into(), Tag::IntArray(vec![0, 64, 1]))]);
                    items::set_custom(
                        &mut request,
                        &[(super::super::AUTO_REQUEST, Some(Tag::Compound(order)))],
                    );
                    let lv = s.level();
                    let player = lv
                        .host
                        .fake_player(lv.level, 0xA11CE, "Shopkeeper")
                        .unwrap();
                    placed(&mut s.level(), player, AT, &request);
                    // `/loot` and a break before the data is read go by what the cloth saves.
                    let kept = cloths(0, |m| m[&AT].clone());
                    let saved = |s: &TestServer, cloth: &Cloth| {
                        let tag = cloth_tag(s, cloth);
                        Compound::from([(DATA.into(), Tag::Compound(tag))])
                    };
                    let mut by_loot = cloth.clone();
                    assert!(program_as_saved(&mut by_loot, &saved(&s, &kept)));
                    let by_hand = found(&mut s, &[&cloth]).unwrap().1;
                    assert_eq!(items::custom(&by_loot), items::custom(&by_hand));
                    let bare = Cloth { shop: None, ..kept };
                    assert!(!program_as_saved(&mut by_loot, &saved(&s, &bare)));
                    for (drops, at) in [
                        (vec![&cloth], Some(0)),
                        (vec![&paper, &cloth], Some(1)),
                        (vec![&paper, &cloth, &cloth], Some(1)),
                        (vec![&paper], None),
                        (vec![], None),
                    ] {
                        let made = found(&mut s, &drops);
                        assert_eq!(made.as_ref().map(|m| m.0), at);
                        if let Some((_, made)) = made {
                            assert_eq!(made.item(), cloth.item());
                            let custom = items::custom(&made);
                            assert!(custom.contains_key(&super::super::AUTO_REQUEST.into()));
                        }
                    }
                });
            },
        );
    }

    /// `StockTickerBlockEntity.broadcastPackageRequest`: the keeper's screen opens with it.
    #[test]
    fn a_shopping_list_s_address_stays_on_its_ticker() {
        use crate::glue::deployer_clicks::{PLAYER, run};
        use crate::platform::prelude::PlayersHost as _;
        run(
            "glue::stock::shop::deployer_tests::a_shopping_list_s_address_stays_on_its_ticker",
            &[("create:stock_ticker[facing=north]", 0)],
            &["create:shopping_list"],
            |s| {
                let ticker = [2, 64, 2];
                with(0, |n| {
                    let t = super::super::Ticker {
                        network: Some(5),
                        ..Default::default()
                    };
                    n.tickers.insert(ticker, t);
                });
                let list = List {
                    purchases: Vec::new(),
                    owner: 1,
                    network: 5,
                };
                let stack = list_stack(s, &list, "Depot 3").unwrap();
                s.act(PLAYER, Some(&stack));
                let player = s.player(PLAYER).unwrap();
                checkout(&mut s.level(), player, ticker);
                let previous = with(0, |n| n.tickers[&ticker].previous.clone());
                assert_eq!(previous, "Depot 3");
                assert!(items::held(s, player, Hand::Main).is_none());
            },
        );
    }
}
