//! A carried chest's, barrel's, shulker box's, dispenser's or dropper's menu
//! (`MountedItemStorage.handleInteraction`): clicked on a moving structure, a cart's or a train
//! carriage's, it opens a chest menu (a dispenser's 3x3) whose slots are the items the structure
//! carries for that block (`create_engine::mounted_menu`). The slots are backed by the structure
//! entity's `ENTITY_ITEMS` handler, which reads and writes the carried items in the host's
//! transactions; the menu closes once the structure is gone or the player is 8 blocks from the
//! block, and shows what actors and other players change.

use super::super::server::ServerLevel;
use super::super::states;
use super::colliders::{self, Owner};
use crate::glue::names::Named as _;
use crate::platform::{
    BlockState, EntityRef, ItemResource, ItemStack, MenuRef, MenuSlotPlace, Overanswered,
    PlayerRef, Registrar, ResourceHandler, ServerHost, SnapshotJournal, Text, TransactionContext,
    TransactionError,
};
use create_engine::kinetics::Dir;
use create_engine::mounted_menu::{self as mm, Carried, ChestType, Menu, Storage as Kind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// A carried storage block's slots.
type Stored = super::actors::Slots;

/// A structure's carried storage blocks: each one's offset and slots.
type Storage = super::actors::Mounted;

/// A structure's blocks: each one's offset and state.
type Blocks = Vec<([i32; 3], Option<BlockState>)>;

/// The menu types (`GENERIC_9x3`, `GENERIC_9x6`, `GENERIC_3x3`).
const MENUS: [(Menu, &str); 3] = [
    (Menu::Rows(3), "create:moving_container_3"),
    (Menu::Rows(6), "create:moving_container_6"),
    (Menu::Dispenser, "create:moving_container_3x3"),
];

/// Where a structure keeps its carried storage: with its anchor in the level, on its cart's
/// rider, or with its train (one storage per carriage, whichever levels it is in).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    Anchored { dim: usize, key: [i32; 3] },
    Cart { rider: EntityRef },
    Carriage { train: u32, car: usize },
}

/// A carried container a player opens: what its menu shows and where.
#[derive(Clone)]
struct Opening {
    uuid: u128,
    dimension: String,
    owner: (usize, Owner),
    source: Source,
    kind: Kind,
    local: [i32; 3],
    halves: Vec<[i32; 3]>,
    places: Vec<MenuSlotPlace>,
}

/// A carried container a player has open.
struct Open {
    of: Opening,
    window: i32,
    menu: MenuRef,
    shown: Stored,
}

thread_local! {
    static OPEN: RefCell<Vec<Open>> = const { RefCell::new(Vec::new()) };
    /// Openings whose menu installs when the transaction they were asked in commits.
    static OPENING: RefCell<Vec<Opening>> = const { RefCell::new(Vec::new()) };
    /// A cart's storage as a transaction left it, until the outermost one commits it to the
    /// rider.
    static PENDING: RefCell<HashMap<EntityRef, Storage>> = RefCell::new(HashMap::new());
    static JOURNALS: RefCell<HashMap<Source, Arc<StorageJournal>>> = RefCell::new(HashMap::new());
}

pub(super) fn forget() {
    OPEN.with_borrow_mut(Vec::clear);
    OPENING.with_borrow_mut(Vec::clear);
    PENDING.with_borrow_mut(HashMap::clear);
    JOURNALS.with_borrow_mut(HashMap::clear);
}

pub(super) fn register(r: &mut dyn Registrar) {
    for kind in [
        colliders::STATIONARY,
        colliders::GANTRY,
        crate::glue::trains::CONTRAPTION,
        colliders::CARRIAGE,
    ] {
        r.entity_capability(&crate::platform::ENTITY_ITEMS, kind, |_, entity, ()| {
            let source = source_of(entity)?;
            Some(Box::new(CarriedItems { source }) as Box<dyn ResourceHandler<ItemResource>>)
        });
    }
    for (shape, menu) in MENUS {
        let screen = move |_: &dyn crate::platform::ClientHost,
                           _: crate::platform::MenuScreenOpen<'_>| {
            Some(match shape {
                Menu::Rows(rows) => chest_screen(rows),
                Menu::Dispenser => dispenser_screen(),
            })
        };
        if let Err(e) = r.register_menu_screen(menu, Arc::new(screen)) {
            crate::create_log!("[create] the moving container screen was refused: {e}");
        }
        r.menu_part(menu, Closing);
    }
}

/// The carried storage the structure entity `entity` (an anchored structure's stand-in, a
/// cart's rider or a carriage's stand-in) holds.
fn source_of(entity: EntityRef) -> Option<Source> {
    match colliders::owner_of(entity.id())? {
        (dim, Owner::Anchor(key, _) | Owner::Gantry(key)) => Some(Source::Anchored { dim, key }),
        (_, Owner::Cart(_)) => Some(Source::Cart { rider: entity }),
        (_, Owner::Carriage(train, car)) => Some(Source::Carriage { train, car }),
    }
}

/// The mounted storage key a carriage's items are kept under (no level: one for the train).
fn carriage_key(train: u32, car: usize) -> [i32; 3] {
    crate::glue::trains::cargo_key(train, car)
}

/// The structure's blocks (offsets and states) and its carried storage now.
pub(crate) fn read(host: &mut dyn ServerHost, source: Source) -> Option<(Blocks, Storage)> {
    let decode = |blocks: Vec<([i32; 3], u32)>, state: fn(u32) -> Option<BlockState>| {
        blocks.into_iter().map(|(o, s)| (o, state(s))).collect()
    };
    match source {
        Source::Anchored { dim, key } => Some((
            decode(super::actors::structure_blocks(dim, key)?, super::unnum),
            super::actors::carried_storage(dim, key)?,
        )),
        Source::Cart { rider } => {
            let blocks = crate::glue::trains::cart_structure(host, rider)?;
            let storage = crate::glue::trains::cart_storage(host, rider)?;
            let pending = PENDING.with_borrow(|p| p.get(&rider).cloned());
            let blocks = decode(blocks, crate::glue::trains::car_state);
            Some((blocks, pending.unwrap_or(storage)))
        }
        Source::Carriage { train, car } => Some((
            decode(
                crate::glue::trains::carriage_blocks(train, car)?,
                crate::glue::trains::car_state,
            ),
            super::actors::carried_storage(0, carriage_key(train, car))?,
        )),
    }
}

/// The storage blocks a menu opens (a chest's, a barrel's, a dispenser's...), in the order the
/// structure keeps them: the slots of [`CarriedItems`], one after another.
fn exposed(host: &dyn ServerHost, blocks: &Blocks, storage: &Storage) -> Vec<usize> {
    storage
        .iter()
        .enumerate()
        .filter(|(_, (at, _))| {
            blocks
                .iter()
                .find(|(o, _)| o == at)
                .and_then(|(_, s)| *s)
                .is_some_and(|s| super::actors::vanilla_storage(host, s).is_some())
        })
        .map(|(i, _)| i)
        .collect()
}

/// Slot `index` of the exposed blocks: the block's index in `storage` and the slot in it.
fn locate(exposed: &[usize], storage: &Storage, mut index: usize) -> Option<(usize, usize)> {
    for &b in exposed {
        let n = storage[b].1.len();
        if index < n {
            return Some((b, index));
        }
        index -= n;
    }
    None
}

/// The carried items of the storage blocks of a structure that open a menu, as one handler.
struct CarriedItems {
    source: Source,
}

impl CarriedItems {
    fn view(&self, host: &mut dyn ServerHost) -> Option<(Vec<usize>, Storage)> {
        let (blocks, storage) = read(host, self.source)?;
        Some((exposed(&*host, &blocks, &storage), storage))
    }

    fn slot(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemStack> {
        let (exposed, storage) = self.view(host)?;
        let (b, s) = locate(&exposed, &storage, index)?;
        storage[b].1[s].clone()
    }

    /// Slot `index` set to `stack`, journalled in `tx`.
    fn write(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        stack: Option<ItemStack>,
    ) -> Result<bool, TransactionError<Overanswered>> {
        let Some((exposed, mut storage)) = self.view(host) else {
            return Ok(false);
        };
        let Some((b, s)) = locate(&exposed, &storage, index) else {
            return Ok(false);
        };
        StorageJournal::of(self.source).update_snapshots(host, tx)?;
        storage[b].1[s] = stack;
        match self.source {
            Source::Anchored { dim, key } => super::actors::set_carried_storage(dim, key, storage),
            Source::Cart { rider } => PENDING.with_borrow_mut(|p| {
                p.insert(rider, storage);
            }),
            Source::Carriage { train, car } => {
                super::actors::set_carried_storage(0, carriage_key(train, car), storage);
            }
        }
        Ok(true)
    }
}

fn max_stack(host: &dyn ServerHost, stack: &ItemStack) -> u32 {
    host.max_stack_size(stack.item()).unwrap_or(64).min(64)
}

impl ResourceHandler<ItemResource> for CarriedItems {
    fn size(&self, host: &mut dyn ServerHost) -> usize {
        self.view(host).map_or(0, |(exposed, storage)| {
            exposed.iter().map(|&b| storage[b].1.len()).sum()
        })
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<ItemResource> {
        self.slot(host, index).map(|s| ItemResource::of(&s))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.slot(host, index).map_or(0, |s| s.count())
    }
    /// `StorageInteractionWrapper`: 64, or the item's own stack size if less.
    fn capacity(
        &self,
        host: &mut dyn ServerHost,
        index: usize,
        resource: Option<&ItemResource>,
    ) -> u32 {
        if index >= self.size(host) {
            return 0;
        }
        resource.map_or(64, |r| max_stack(&*host, r.as_stack()))
    }
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, _resource: &ItemResource) -> bool {
        index < self.size(host)
    }
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        if amount == 0 || index >= self.size(host) {
            return Ok(0);
        }
        let held = self.slot(host, index);
        if held.as_ref().is_some_and(|h| !resource.matches(h)) {
            return Ok(0);
        }
        let have = held.as_ref().map_or(0, ItemStack::count);
        let n = amount.min(max_stack(&*host, resource.as_stack()).saturating_sub(have));
        if n == 0 {
            return Ok(0);
        }
        Ok(
            if self.write(host, tx, index, resource.to_stack(have + n))? {
                n
            } else {
                0
            },
        )
    }
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &ItemResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let Some(held) = self.slot(host, index) else {
            return Ok(0);
        };
        if !resource.matches(&held) {
            return Ok(0);
        }
        let n = amount.min(held.count());
        if n == 0 {
            return Ok(0);
        }
        let left = held.count() - n;
        let rest = (left > 0).then(|| resource.to_stack(left)).flatten();
        Ok(if self.write(host, tx, index, rest)? {
            n
        } else {
            0
        })
    }
}

/// A structure's carried storage in the host's transactions: an aborted one puts it back; the
/// outermost commit saves it (an anchored structure's with its anchor's column, a cart's on its
/// rider, a carriage's with the railway).
struct StorageJournal {
    source: Source,
}

impl StorageJournal {
    fn of(source: Source) -> Arc<StorageJournal> {
        JOURNALS.with_borrow_mut(|m| {
            m.retain(|_, j| Arc::strong_count(j) > 1);
            Arc::clone(
                m.entry(source)
                    .or_insert_with(|| Arc::new(StorageJournal { source })),
            )
        })
    }
}

impl SnapshotJournal for StorageJournal {
    type Snapshot = Option<Storage>;

    fn create_snapshot(&self) -> Option<Storage> {
        match self.source {
            Source::Anchored { dim, key } => super::actors::carried_storage(dim, key),
            Source::Cart { rider } => PENDING.with_borrow(|p| p.get(&rider).cloned()),
            Source::Carriage { train, car } => {
                super::actors::carried_storage(0, carriage_key(train, car))
            }
        }
    }

    fn revert_to_snapshot(&self, snapshot: Option<Storage>) {
        match (self.source, snapshot) {
            (Source::Anchored { dim, key }, Some(s)) => {
                super::actors::set_carried_storage(dim, key, s);
            }
            (Source::Carriage { train, car }, Some(s)) => {
                super::actors::set_carried_storage(0, carriage_key(train, car), s);
            }
            (Source::Anchored { .. } | Source::Carriage { .. }, None) => {}
            (Source::Cart { rider }, s) => PENDING.with_borrow_mut(|p| match s {
                Some(s) => {
                    p.insert(rider, s);
                }
                None => {
                    p.remove(&rider);
                }
            }),
        }
    }

    fn on_root_commit(&self, _original: Option<Storage>, host: &mut dyn ServerHost) {
        match self.source {
            Source::Anchored { dim, key } => crate::glue::persist::mark_pos_unsaved(dim, key),
            Source::Carriage { .. } => crate::glue::trains::mark_railway_unsaved(),
            Source::Cart { rider } => {
                if let Some(s) = PENDING.with_borrow_mut(|p| p.remove(&rider)) {
                    crate::glue::trains::set_cart_storage(host, rider, s);
                }
            }
        }
    }
}

/// A block of `blocks` as the menu rule reads it.
fn carried<'a>(
    lv: &ServerLevel<'_>,
    at: [i32; 3],
    state: BlockState,
    text: &'a mut String,
) -> Carried<'a> {
    *text = lv.host.block_state_string(state).unwrap_or_default();
    let (name, props) = states::split(text);
    let prop = |k: &str| props.iter().find(|(p, _)| *p == k).map(|(_, v)| *v);
    Carried {
        at,
        name,
        storage: super::actors::vanilla_storage(&*lv.host, state),
        facing: prop("facing").and_then(dir),
        kind: prop("type").and_then(ChestType::from_name),
    }
}

fn dir(name: &str) -> Option<Dir> {
    Some(match name {
        "north" => Dir::North,
        "south" => Dir::South,
        "west" => Dir::West,
        "east" => Dir::East,
        "up" => Dir::Up,
        "down" => Dir::Down,
        _ => return None,
    })
}

/// `MountedItemStorage.handleInteraction`: `player` clicked the carried container at `local` of
/// the structure `owner` carries (`carrier` its entity, `blocks` its blocks). True when a menu
/// opened.
pub(crate) fn open(
    lv: &mut ServerLevel<'_>,
    player: PlayerRef,
    owner: Owner,
    carrier: EntityRef,
    local: [i32; 3],
    blocks: &[([i32; 3], BlockState)],
) -> bool {
    let Some(source) = source_of(carrier) else {
        return false;
    };
    let Some((all, storage)) = read(lv.host, source) else {
        return false;
    };
    let exposed = exposed(&*lv.host, &all, &storage);
    let mut texts = vec![String::new(); blocks.len()];
    let carried_blocks: Vec<Carried<'_>> = blocks
        .iter()
        .zip(texts.iter_mut())
        .map(|((at, s), t)| carried(lv, *at, *s, t))
        .collect();
    let Some(&clicked) = carried_blocks.iter().find(|b| b.at == local) else {
        return false;
    };
    let Some(kind) = clicked.storage else {
        return false;
    };
    let halves = mm::halves(clicked, |at| {
        carried_blocks.iter().find(|b| b.at == at).copied()
    });
    // Each half's slots in the handler, in menu order.
    let mut slots = Vec::new();
    for half in &halves {
        let mut base = 0;
        let mut found = false;
        for &b in &exposed {
            let (at, stored) = &storage[b];
            if at == half {
                slots.extend(base..base + stored.len());
                found = true;
                break;
            }
            base += stored.len();
        }
        if !found {
            return false;
        }
    }
    let Some(shape) = kind.menu(slots.len()) else {
        return false;
    };
    let Some((_, menu)) = MENUS.iter().find(|(m, _)| *m == shape) else {
        return false;
    };
    let h: &dyn crate::platform::Host = &*lv.host;
    let Some(key) = h.menu_keys().into_iter().find(|m| m.name(h) == *menu) else {
        return false;
    };
    let name = clicked.name.to_owned();
    let block = name.replace(':', ".");
    let title = Text::translate(
        mm::TITLE,
        vec![Text::translate(format!("block.{block}"), Vec::new())],
    );
    let request = crate::platform::ModMenuOpen::new(key, title);
    let Ok(Some(_)) = player.open_mod_menu(&mut *lv.host, request) else {
        return false;
    };
    let places: Vec<MenuSlotPlace> = slots
        .iter()
        .map(|&slot| MenuSlotPlace::EntityItems {
            entity: carrier,
            slot,
        })
        .collect();
    let dim = lv.dim;
    if let (Some(at), (Some((sound, volume, pitch)), _)) =
        (centre(dim, owner, local), kind.sounds())
    {
        play(lv, sound, at, volume, pitch);
    }
    let opening = Opening {
        uuid: player.uuid(),
        dimension: lv.dimension.to_owned(),
        owner: (dim, owner),
        source,
        kind,
        local,
        halves,
        places,
    };
    OPENING.with_borrow_mut(|o| {
        o.retain(|o| o.uuid != opening.uuid);
        o.push(opening);
    });
    true
}

/// A menu installed for a player (`player_container_open`): an opening of theirs gets its slots
/// backed by the structure's items, now the menu is live.
pub(crate) fn opened(
    host: &mut dyn ServerHost,
    event: &crate::platform::PlayerContainerOpenEvent<'_>,
) {
    if !MENUS.iter().any(|(_, m)| *m == event.menu_type) {
        return;
    }
    let Some(of) = OPENING.with_borrow_mut(|o| {
        let i = o.iter().position(|o| o.uuid == event.player)?;
        Some(o.remove(i))
    }) else {
        return;
    };
    // A menu whose slots can't be backed and watched (`isMenuValid`) does not stay open.
    let Some(menu) = event.menu else {
        return;
    };
    let window = menu.container_id(&*host);
    let Some(window) = window.filter(|_| menu.back_slots(host, of.places.clone()).is_ok()) else {
        let _ = menu.close_container(host);
        return;
    };
    let shown = contents(host, of.source, &of.halves).unwrap_or_default();
    OPEN.with_borrow_mut(|o| {
        o.retain(|o| o.of.uuid != of.uuid);
        o.push(Open {
            of,
            window,
            menu,
            shown,
        });
    });
}

/// The slots of `halves` as the structure carries them now.
fn contents(host: &mut dyn ServerHost, source: Source, halves: &[[i32; 3]]) -> Option<Stored> {
    let (_, storage) = read(host, source)?;
    let mut out = Vec::new();
    for half in halves {
        out.extend(storage.iter().find(|(at, _)| at == half)?.1.iter().cloned());
    }
    Some(out)
}

/// The world centre of the block at `local` of `owner`, as it stands now (`toGlobalVector`).
fn centre(dim: usize, owner: Owner, local: [i32; 3]) -> Option<[f64; 3]> {
    let pose = colliders::pose(dim, owner)?;
    Some(pose.to_world(local.map(|v| f64::from(v) + 0.5)))
}

/// `level.playSound(null, BlockPos.containing(at), …)`.
fn play(lv: &mut ServerLevel<'_>, sound: &str, at: [f64; 3], volume: f32, pitch: f32) {
    let _ = lv.level.play_sound(
        &mut *lv.host,
        sound,
        at.map(|v| v.floor() + 0.5),
        crate::platform::SoundSource::Blocks,
        volume,
        pitch,
        None,
    );
}

/// Each tick, the open carried containers of `lv`: one whose structure is gone, or whose player
/// is 8 blocks or more from its block, closes (`isMenuValid`); one whose items changed since it
/// last showed them (another player's click, an actor's drop) shows them again.
pub(super) fn tick(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mine: Vec<(u128, i32)> = OPEN.with_borrow(|o| {
        o.iter()
            .filter(|o| o.of.owner.0 == dim)
            .map(|o| (o.of.uuid, o.window))
            .collect()
    });
    for (uuid, window) in mine {
        let Some((menu, owner, source, local, halves, places, shown)) = OPEN.with_borrow(|o| {
            o.iter()
                .find(|o| o.of.uuid == uuid && o.window == window)
                .map(|o| {
                    (
                        o.menu,
                        o.of.owner.1,
                        o.of.source,
                        o.of.local,
                        o.of.halves.clone(),
                        o.of.places.clone(),
                        o.shown.clone(),
                    )
                })
        }) else {
            continue;
        };
        let player = lv.host.player(uuid);
        let open = player
            .and_then(|p| p.container_menu(&*lv.host))
            .and_then(|m| m.container_id(&*lv.host))
            == Some(window);
        if !open {
            OPEN.with_borrow_mut(|o| o.retain(|o| !(o.of.uuid == uuid && o.window == window)));
            continue;
        }
        let feet = player.and_then(|p| p.entity().position(&*lv.host));
        let valid = match (centre(dim, owner, local), feet) {
            (Some(at), Some(feet)) => mm::in_reach(feet, at),
            _ => false,
        };
        if !valid {
            let _ = menu.close_container(&mut *lv.host);
            continue;
        }
        let now = contents(lv.host, source, &halves);
        if now.as_ref().is_some_and(|now| !same(now, &shown)) {
            let _ = menu.back_slots(&mut *lv.host, places);
            let now = now.unwrap_or_default();
            OPEN.with_borrow_mut(|o| {
                if let Some(o) = o
                    .iter_mut()
                    .find(|o| o.of.uuid == uuid && o.window == window)
                {
                    o.shown = now;
                }
            });
        }
    }
}

fn same(a: &Stored, b: &Stored) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => a.count() == b.count() && ItemResource::of(a).matches(b),
            _ => false,
        })
}

/// `onClose`: a chest's closing sound where its block is.
struct Closing;

#[crate::platform::sunrise_part]
impl crate::platform::MenuPart for Closing {
    fn menu_removed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::MenuRemovedEvent<'_>,
    ) {
        let closed = OPEN.with_borrow_mut(|o| {
            let i = o
                .iter()
                .position(|o| o.of.uuid == event.uuid && o.window == event.window)?;
            Some(o.remove(i))
        });
        let Some(closed) = closed else {
            return;
        };
        let closed = closed.of;
        let (_, Some((sound, volume, pitch))) = closed.kind.sounds() else {
            return;
        };
        let (dim, owner) = closed.owner;
        let Some(at) = centre(dim, owner, closed.local) else {
            return;
        };
        if let Some(mut lv) = ServerLevel::new(host, &closed.dimension) {
            play(&mut lv, sound, at, volume, pitch);
        }
    }
}

/// `ContainerScreen` for `rows` rows of 9: vanilla's `generic_54` background cut to the rows,
/// with the player's inventory under them.
fn chest_screen(rows: usize) -> crate::platform::MenuScreen {
    let rows_f = rows as f32;
    let height = 114.0 + rows_f * 18.0;
    let layout = crate::platform::MenuScreenLayout {
        width: 176.0,
        height,
        slots: (0..rows * mm::ROW)
            .map(|i| {
                Some(crate::platform::ScreenSlot {
                    position: [
                        8.0 + (i % mm::ROW) as f32 * 18.0,
                        18.0 + (i / mm::ROW) as f32 * 18.0,
                    ],
                    no_item_icon: None,
                })
            })
            .collect(),
        inventory_x: 8.0,
        inventory_y: rows_f * 18.0 + 31.0,
        armor_x: 0.0,
        armor_y: 0.0,
        offhand_x: 0.0,
        offhand_y: 0.0,
        title_label: None,
        inventory_label: None,
        own_labels: false,
        own_background: true,
        recipe_book: None,
        recipe_book_toggle: None,
        recipe_book_big_result: false,
    };
    crate::platform::MenuScreen::new(layout).with_draw(move |_host, frame, draw| {
        let [ox, oy] = frame.origin;
        let top = rows_f * 18.0 + 17.0;
        draw.sprite(
            "minecraft:gui/container/generic_54",
            [0.0, 0.0, 176.0, top],
            [ox, oy, 176.0, top],
            None,
        );
        draw.sprite(
            "minecraft:gui/container/generic_54",
            [0.0, 126.0, 176.0, 96.0],
            [ox, oy + top, 176.0, 96.0],
            None,
        );
    })
}

/// `DispenserScreen`: vanilla's `dispenser` background, its 3x3 in the middle, with the player's
/// inventory under it.
fn dispenser_screen() -> crate::platform::MenuScreen {
    let layout = crate::platform::MenuScreenLayout {
        width: 176.0,
        height: 166.0,
        slots: (0..mm::DISPENSER_SLOTS)
            .map(|i| {
                Some(crate::platform::ScreenSlot {
                    position: [62.0 + (i % 3) as f32 * 18.0, 17.0 + (i / 3) as f32 * 18.0],
                    no_item_icon: None,
                })
            })
            .collect(),
        inventory_x: 8.0,
        inventory_y: 84.0,
        armor_x: 0.0,
        armor_y: 0.0,
        offhand_x: 0.0,
        offhand_y: 0.0,
        title_label: None,
        inventory_label: None,
        own_labels: false,
        own_background: true,
        recipe_book: None,
        recipe_book_toggle: None,
        recipe_book_big_result: false,
    };
    crate::platform::MenuScreen::new(layout).with_draw(move |_host, frame, draw| {
        let [ox, oy] = frame.origin;
        draw.sprite(
            "minecraft:gui/container/dispenser",
            [0.0, 0.0, 176.0, 166.0],
            [ox, oy, 176.0, 166.0],
            None,
        );
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_aborted_transaction_puts_the_carried_items_back() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::HostTransaction as _;

        isolated_assembly(
            "glue::contraptions::mounted_menu::tests::an_aborted_transaction_puts_the_carried_items_back",
            || {
                let (mut s, _world) = TestServer::with_carts(&[], |_| {});
                let diamond = s.barrel([0, 64, 0], 1);
                let before: Storage = vec![([0, 0, 0], vec![None; 27].into())];
                let sources = [
                    (
                        Source::Anchored {
                            dim: 0,
                            key: [3, 64, 3],
                        },
                        [3, 64, 3],
                    ),
                    (Source::Carriage { train: 4, car: 1 }, carriage_key(4, 1)),
                ];
                for (source, key) in sources {
                    super::super::actors::set_carried_storage(0, key, before.clone());
                    let journal = StorageJournal::of(source);
                    let write = |host: &mut dyn ServerHost, tx: &TransactionContext, keep: bool| {
                        journal.update_snapshots(host, tx).map_err(|_| ())?;
                        let mut changed = before.clone();
                        changed[0].1.slots[0] = Some(diamond.clone());
                        super::super::actors::set_carried_storage(0, key, changed);
                        if keep { Ok(()) } else { Err(()) }
                    };
                    let _ = s.transaction(|host, tx| write(host, tx, false));
                    assert_eq!(
                        super::super::actors::carried_storage(0, key),
                        Some(before.clone()),
                        "{source:?}"
                    );
                    let _ = s.transaction(|host, tx| write(host, tx, true));
                    assert_ne!(
                        super::super::actors::carried_storage(0, key),
                        Some(before.clone()),
                        "{source:?}"
                    );
                }
            },
        );
    }

    #[test]
    fn slots_run_through_the_opening_blocks_in_order() {
        let storage: Storage = vec![
            ([0, 0, 0], vec![None; 27].into()),
            ([1, 0, 0], vec![None; 20].into()),
            ([2, 0, 0], vec![None; 27].into()),
        ];
        let exposed = [0, 2];
        assert_eq!(locate(&exposed, &storage, 0), Some((0, 0)));
        assert_eq!(locate(&exposed, &storage, 26), Some((0, 26)));
        assert_eq!(locate(&exposed, &storage, 27), Some((2, 0)));
        assert_eq!(locate(&exposed, &storage, 54), None);
    }
}
