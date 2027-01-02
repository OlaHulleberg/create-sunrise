//! A carried chest's, barrel's, shulker box's, dispenser's or dropper's menu
//! (`MountedItemStorage.handleInteraction`): clicked on a moving structure, a cart's or a train
//! carriage's, it opens a chest menu (a dispenser's 3x3) whose slots are the items the structure
//! carries for that block (`create_engine::mounted_menu`). An addon storage block registered with
//! `create::api::mounted_menus` opens its own content menu type there instead. The slots are
//! backed by the structure entity's `ENTITY_ITEMS` handler, which reads and writes the carried
//! items in the host's transactions; the menu closes once the structure is gone or the player is
//! 8 blocks from the block, and shows what actors and other players change.

use super::super::server::ServerLevel;
use super::super::states;
use super::carried::{self, Source};
use super::colliders::{self, Owner};
use crate::glue::logistics::items::slot_limit;
use crate::glue::names::Named as _;
use crate::glue::trains::trades::{self, Good};
use crate::platform::{
    BlockState, EntityRef, ItemResource, ItemStack, MenuRef, MenuSlotBackRefusal, MenuSlotPlace,
    OpenMenuError, Overanswered, PlayerRef, Registrar, ResourceHandler, RootCommitJournal,
    ServerHost, SnapshotJournal as _, Text, TransactionContext, TransactionError,
};
use create_engine::kinetics::Dir;
use create_engine::mounted_menu::{self as mm, Carried, ChestType, Menu, Storage as Kind};
use create_engine::trade_log::add;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

/// A carried storage block's slots.
type Stored = super::actors::Slots;

/// A structure's carried storage blocks: each one's offset and slots.
type Storage = super::actors::Mounted;

/// A structure's blocks: each one's offset and state.
type Blocks = Vec<([i32; 3], Option<BlockState>)>;

/// The menu types (`GENERIC_9x1` to `GENERIC_9x6`, `GENERIC_3x3`).
const MENUS: [(Menu, &str); 7] = [
    (Menu::Rows(1), "create:moving_container_1"),
    (Menu::Rows(2), "create:moving_container_2"),
    (Menu::Rows(3), "create:moving_container_3"),
    (Menu::Rows(4), "create:moving_container_4"),
    (Menu::Rows(5), "create:moving_container_5"),
    (Menu::Rows(6), "create:moving_container_6"),
    (Menu::Dispenser, "create:moving_container_3x3"),
];

/// A sound a carried menu plays when it opens or closes.
#[derive(Clone, Debug, PartialEq)]
struct Sound {
    id: String,
    volume: f32,
    pitch: f32,
}

impl Sound {
    fn new(id: impl Into<String>, volume: f32, pitch: f32) -> Self {
        Self {
            id: id.into(),
            volume,
            pitch,
        }
    }
}

impl From<crate::api::mounted_menus::MenuSound> for Sound {
    fn from(sound: crate::api::mounted_menus::MenuSound) -> Self {
        Self {
            id: sound.id,
            volume: sound.volume,
            pitch: sound.pitch,
        }
    }
}

type Sounds = (Option<Sound>, Option<Sound>);

fn builtin_sounds(kind: Kind) -> Sounds {
    let sound =
        |sound: Option<mm::Sound>| sound.map(|(id, volume, pitch)| Sound::new(id, volume, pitch));
    let (opening, closing) = kind.sounds();
    (sound(opening), sound(closing))
}

/// `MountedItemStorage.getMenuName`'s default title: `create.contraptions.moving_container`
/// with the block's name.
fn default_title(block: &str) -> Text {
    let block = block.replace(':', ".");
    Text::translate(
        mm::TITLE,
        vec![Text::translate(format!("block.{block}"), Vec::new())],
    )
}

/// A carried container a player opens: what its menu shows and where.
#[derive(Clone)]
struct Opening {
    uuid: u128,
    dimension: String,
    owner: (usize, Owner),
    source: Source,
    menu: String,
    sounds: Sounds,
    block: String,
    local: [i32; 3],
    /// The block's world centre when last seen: once the structure has landed it has no pose.
    at: Option<[f64; 3]>,
    halves: Vec<[i32; 3]>,
    places: Vec<MenuSlotPlace>,
}

impl Opening {
    /// Where the block is, or was when the structure went away.
    fn place(&self) -> Option<[f64; 3]> {
        centre(self.owner.0, self.owner.1, self.local).or(self.at)
    }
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
    /// Who clicked last in one of these menus.
    static CLICKED: Cell<Option<u128>> = const { Cell::new(None) };
}

pub(super) fn forget() {
    OPEN.with_borrow_mut(Vec::clear);
    OPENING.with_borrow_mut(Vec::clear);
    CLICKED.set(None);
}

/// Openings no menu came for (another mod refused it) are over with the server tick: every
/// transaction they were asked in has ended.
pub(crate) fn tick_ended() {
    OPENING.with_borrow_mut(Vec::clear);
}

/// Logs, once each, why the menu registered for `block` can't open.
fn mistake(block: &str, menu: &str, why: &str) {
    if let Some(line) = crate::api::mounted_menus::mistake(block, menu, why) {
        log::warn!("{line}");
    }
}

/// What the registration of a menu `open_mod_menu` refused got wrong; None for a refusal that
/// is about the player or the moment.
fn open_mistake(error: &OpenMenuError, data: usize) -> Option<String> {
    Some(match error {
        OpenMenuError::ClickInProgress | OpenMenuError::PlayerUnavailable => return None,
        OpenMenuError::NotModMenu => NO_MENU.to_owned(),
        OpenMenuError::DataCountMismatch => {
            format!("its `data` has {data} value(s), not as many as the menu type's `data_slots`")
        }
        other => format!("the game refused it ({other:?})"),
    })
}

/// What a menu type whose slots can't be backed got wrong; None when the player or the structure
/// is gone.
fn back_mistake(refusal: MenuSlotBackRefusal, slots: usize) -> Option<String> {
    Some(match refusal {
        MenuSlotBackRefusal::NoPlayerOrWindow | MenuSlotBackRefusal::PlaceUnresolved { .. } => {
            return None;
        }
        MenuSlotBackRefusal::TooManyPlaces => {
            format!("the block has {slots} slots, more than the menu type")
        }
        MenuSlotBackRefusal::UnsupportedMenu => "the menu type declares `owned_slots`".to_owned(),
        other => format!("its slots can't show the block's ({other:?})"),
    })
}

const NO_MENU: &str = "no mod declares that menu type";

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

/// The structure's blocks (offsets and states) and its carried storage now.
pub(crate) fn read(host: &mut dyn ServerHost, source: Source) -> Option<(Blocks, Storage)> {
    let decode = |blocks: Vec<([i32; 3], u32)>, state: fn(u32) -> Option<BlockState>| {
        blocks.into_iter().map(|(o, s)| (o, state(s))).collect()
    };
    let blocks = match source {
        Source::Anchored { dim, key } => {
            decode(super::actors::structure_blocks(dim, key)?, super::unnum)
        }
        Source::Cart { rider } => decode(
            crate::glue::trains::cart_structure(host, rider)?,
            crate::glue::trains::car_state,
        ),
        Source::Carriage { train, car } => decode(
            crate::glue::trains::carriage_blocks(train, car)?,
            crate::glue::trains::car_state,
        ),
    };
    Some((blocks, carried::with_items(host, source, Storage::clone)?))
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
                .is_some_and(|s| super::actors::clicked_storage(host, s).is_some())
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
        let Some((exposed, storage)) = self.view(host) else {
            return Ok(false);
        };
        let Some((b, s)) = locate(&exposed, &storage, index) else {
            return Ok(false);
        };
        let was = storage[b].1[s].clone();
        let now = stack.clone();
        let wrote =
            carried::change_items(host, tx, self.source, |storage| storage[b].1[s] = stack)?;
        if wrote.is_some() {
            self.by_hand(host, tx, was, now)?;
        }
        Ok(wrote.is_some())
    }

    /// Who has a carriage's storage open traded with the train, which the log tells of: a slot
    /// has `now` in place of `was`.
    fn by_hand(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        was: Option<ItemStack>,
        now: Option<ItemStack>,
    ) -> Result<(), TransactionError<Overanswered>> {
        let Source::Carriage { train, car } = self.source else {
            return Ok(());
        };
        let mut goods = Vec::new();
        for (stack, sign) in [(was, -1), (now, 1)] {
            if let Some(stack) = stack
                && let Some(good) = Good::item(&*host, &ItemResource::of(&stack))
            {
                add(&mut goods, good, sign * i64::from(stack.count()));
            }
        }
        let source = self.source;
        RootCommitJournal::new(move |_: &mut dyn ServerHost| {
            let mut players: Vec<u128> = OPEN.with_borrow(|o| {
                let here = o.iter().filter(|o| o.of.source == source);
                here.map(|o| o.of.uuid).collect()
            });
            // Of several only who clicked traded: the others' files never have it.
            if let Some(player) = CLICKED.get().filter(|p| players.contains(p)) {
                players = vec![player];
            }
            let key = crate::glue::trains::cargo_key(train, car);
            for (good, count) in &goods {
                trades::by_hand(key, &players, good.clone(), *count);
            }
        })
        .update_snapshots(host, tx)?;
        Ok(())
    }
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
        resource.map_or(64, |r| slot_limit(&*host, r.as_stack()))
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
        let n = amount.min(slot_limit(&*host, resource.as_stack()).saturating_sub(have));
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
        storage: super::actors::clicked_storage(&*lv.host, state),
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

/// Whether a client sends its click on the carried block `state`: on storage, and on a block whose
/// menu lacks its storage, for the server to log ([`mistake`]).
pub(super) fn takes_click(host: &dyn crate::platform::Host, state: BlockState) -> bool {
    super::actors::clicked_storage(host, state).is_some()
        || crate::api::mounted_menus::menu_of(&state.block().name(host)).is_some()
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
    let Some(&(_, state)) = blocks.iter().find(|(at, _)| *at == local) else {
        return false;
    };
    let riding = super::actors::clicked_storage(&*lv.host, state)
        .and_then(|_| read(lv.host, source_of(carrier)?))
        .is_some_and(|(_, storage)| storage.iter().any(|(at, _)| *at == local));
    if !riding {
        let text = lv.host.block_state_string(state).unwrap_or_default();
        let name = states::split(&text).0;
        if let Some(spec) = crate::api::mounted_menus::menu_of(name) {
            mistake(
                name,
                &spec.menu,
                "the block isn't registered with `register_simple_storage`",
            );
        }
        return false;
    }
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
    let (menu, title, sounds, extra, data) =
        if let Some(spec) = crate::api::mounted_menus::menu_of(clicked.name) {
            let title = spec.title.unwrap_or_else(|| default_title(clicked.name));
            let sounds = (
                spec.opening_sound.map(Sound::from),
                spec.closing_sound.map(Sound::from),
            );
            (spec.menu, title, sounds, spec.extra, spec.data)
        } else {
            let Some(shape) = kind.menu(slots.len()) else {
                return false;
            };
            let Some((_, menu)) = MENUS.iter().find(|(m, _)| *m == shape) else {
                return false;
            };
            (
                (*menu).to_owned(),
                default_title(clicked.name),
                builtin_sounds(kind),
                Vec::new(),
                Vec::new(),
            )
        };
    let h: &dyn crate::platform::Host = &*lv.host;
    let Some(key) = h.menu_keys().into_iter().find(|m| m.name(h) == menu) else {
        mistake(clicked.name, &menu, NO_MENU);
        return false;
    };
    let mut request = crate::platform::ModMenuOpen::new(key, title);
    request.extra = extra;
    request.data = data;
    let values = request.data.len();
    match player.open_mod_menu(&mut *lv.host, request) {
        Ok(Some(_)) => {}
        Ok(None) => return false,
        Err(e) => {
            if let Some(why) = open_mistake(&e, values) {
                mistake(clicked.name, &menu, &why);
            }
            return false;
        }
    }
    let places: Vec<MenuSlotPlace> = slots
        .iter()
        .map(|&slot| MenuSlotPlace::EntityItems {
            entity: carrier,
            slot,
        })
        .collect();
    let dim = lv.dim;
    let opening = Opening {
        uuid: player.uuid(),
        dimension: lv.dimension.to_owned(),
        owner: (dim, owner),
        source,
        menu,
        sounds,
        block: clicked.name.to_owned(),
        local,
        at: centre(dim, owner, local),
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
/// backed by the structure's items, now the menu is live, and plays its opening sound. One of a
/// block in the world is never such a menu.
pub(crate) fn opened(
    host: &mut dyn ServerHost,
    event: &crate::platform::PlayerContainerOpenEvent<'_>,
) {
    opened_for(host, event.player, event.menu_type, event.pos, event.menu);
}

fn opened_for(
    host: &mut dyn ServerHost,
    player: u128,
    menu_type: &str,
    pos: Option<[i32; 3]>,
    menu: Option<MenuRef>,
) {
    if pos.is_some() {
        return;
    }
    let Some(of) = OPENING.with_borrow_mut(|o| {
        let i = o
            .iter()
            .position(|o| o.uuid == player && o.menu == menu_type)?;
        Some(o.remove(i))
    }) else {
        return;
    };
    // A menu whose slots can't be backed and watched (`isMenuValid`) does not stay open.
    let Some(menu) = menu else {
        return;
    };
    let backed = menu.back_slots(host, of.places.clone());
    if let Err(refusal) = backed
        && let Some(why) = back_mistake(refusal, of.places.len())
    {
        mistake(&of.block, &of.menu, &why);
    }
    let Some(window) = menu.container_id(&*host).filter(|_| backed.is_ok()) else {
        let _ = menu.close_container(host);
        return;
    };
    sound(host, &of, of.sounds.0.as_ref());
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

/// A menu closed for a player (`player_container_close`): a custom mounted menu's closing sound
/// and tracking end here. Built-in moving container menus are removed by [`Closing`] first.
pub(crate) fn closed(
    host: &mut dyn ServerHost,
    event: &crate::platform::PlayerContainerCloseEvent<'_>,
) {
    let window = event.menu.and_then(|menu| menu.container_id(&*host));
    closed_for(host, event.player.uuid(), event.menu_type, window);
}

fn closed_for(host: &mut dyn ServerHost, player: u128, menu_type: &str, window: Option<i32>) {
    let closed = OPEN.with_borrow_mut(|o| {
        let i = o.iter().position(|o| {
            o.of.uuid == player
                && o.of.menu == menu_type
                && window.is_none_or(|window| window == o.window)
        })?;
        Some(o.remove(i))
    });
    let Some(closed) = closed else {
        return;
    };
    sound(host, &closed.of, closed.of.sounds.1.as_ref());
}

/// Plays one of `of`'s sounds where its block is.
fn sound(host: &mut dyn ServerHost, of: &Opening, sound: Option<&Sound>) {
    if let (Some(sound), Some(at)) = (sound, of.place())
        && let Some(mut lv) = ServerLevel::new(host, &of.dimension)
    {
        play(&mut lv, &sound.id, at, sound.volume, sound.pitch);
    }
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
        let at = centre(dim, owner, local);
        if at.is_some() {
            OPEN.with_borrow_mut(|o| {
                if let Some(o) = o
                    .iter_mut()
                    .find(|o| o.of.uuid == uuid && o.window == window)
                {
                    o.of.at = at;
                }
            });
        }
        let valid = match (at, feet) {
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
    fn menu_clicked(
        &self,
        _host: &mut dyn ServerHost,
        event: &mut crate::platform::MenuClickedEvent<'_>,
    ) -> crate::platform::Flow {
        CLICKED.set(Some(event.uuid));
        crate::platform::Flow::Continue
    }

    fn menu_removed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::MenuRemovedEvent<'_>,
    ) {
        removed_for(host, event.uuid, event.window);
    }
}

fn removed_for(host: &mut dyn ServerHost, player: u128, window: i32) {
    let closed = OPEN.with_borrow_mut(|o| {
        let i = o
            .iter()
            .position(|o| o.of.uuid == player && o.window == window)?;
        Some(o.remove(i))
    });
    if let Some(closed) = closed {
        sound(host, &closed.of, closed.of.sounds.1.as_ref());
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
    use crate::glue::contraptions::actors::set_carried_storage;
    use crate::glue::contraptions::with_world;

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
                    (
                        Source::Carriage { train: 4, car: 1 },
                        crate::glue::trains::cargo_key(4, 1),
                    ),
                ];
                for (source, key) in sources {
                    super::super::actors::set_carried_storage(0, key, before.clone());
                    let write = |host: &mut dyn ServerHost, tx: &TransactionContext, keep: bool| {
                        for slot in 0..2 {
                            carried::change_items(host, tx, source, |s| {
                                s[0].1.slots[slot] = Some(diamond.clone());
                            })
                            .map_err(|_| ())?;
                        }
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
    fn a_custom_menu_opens_for_an_addon_storage_with_any_slot_count() {
        use crate::api::contraptions;
        use crate::api::mounted_menus::{self, MenuSound, MenuSpec};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::collider::Pose;

        const CRATE: &str = "example:customcrate";
        const MENU: &str = "example:custom_crate_menu";

        isolated_assembly(
            "glue::contraptions::mounted_menu::tests::a_custom_menu_opens_for_an_addon_storage_with_any_slot_count",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[[5.0, 63.0, 5.0]], &[(CRATE, 0)], |r| {
                        r.block_key(CRATE);
                        contraptions::register_simple_storage(r, CRATE).unwrap();
                        // A second registration replaces the first.
                        mounted_menus::register_mounted_menu(
                            r,
                            CRATE,
                            MenuSpec::new("example:replaced_menu"),
                        )
                        .unwrap();
                        let mut spec =
                            MenuSpec::new(MENU).with_title(Text::literal("Custom Crate"));
                        spec.extra = vec![7, 8];
                        spec.data = vec![42];
                        spec.opening_sound = Some(MenuSound::new("example:crate.open", 0.6, 1.25));
                        spec.closing_sound = Some(MenuSound::new("example:crate.close", 0.5, 0.9));
                        mounted_menus::register_mounted_menu(r, CRATE, spec).unwrap();
                    });
                let state = s.state(CRATE);
                let key = [5, 63, 5];
                let local = [0, 1, 0];
                let blocks = vec![(local, super::super::num(state))];
                let cart_entity = (&s as &dyn crate::platform::ServerHost).entity(1).unwrap();
                let diamond = s.stack("minecraft:diamond", 3);
                let coal = s.stack("minecraft:coal", 2);
                let mut stored: Vec<Option<ItemStack>> = vec![None; 12];
                stored[0] = Some(diamond.clone());
                stored[11] = Some(coal.clone());
                s.join(42);
                s.standing = vec![(42, [5.0, 64.0, 7.0])];
                let player = (&s as &dyn crate::platform::ServerHost)
                    .players()
                    .server_players()[0];

                with_test_world(world, || {
                    crate::platform::__private::resolve_menus([MENU]).unwrap();
                    let moving = create_engine::world::Moving {
                        anchor: key,
                        blocks: blocks.clone(),
                        offset: 0.0,
                        range: 2,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(key, moving));
                    set_carried_storage(0, key, vec![(local, stored.into())]);

                    {
                        let mut lv = s.level();
                        super::super::colliders::place(
                            &mut lv,
                            super::super::colliders::Owner::Anchor(key, 0),
                            super::super::colliders::Carrier::Entity(cart_entity),
                            Pose::translated([5.0, 63.0, 5.0]),
                            1,
                            || blocks.clone(),
                            super::super::unnum,
                        );
                        super::super::actors::click_moving_controls(
                            &mut lv,
                            player,
                            crate::platform::Hand::Main,
                            key,
                            local,
                            None,
                        );
                    }

                    let opened = s.mod_menu_opens.clone();
                    assert_eq!(opened.len(), 1);
                    assert_eq!(opened[0].player.uuid(), player.uuid());
                    assert_eq!(opened[0].menu, MENU);
                    assert_eq!(opened[0].title, Text::literal("Custom Crate"));
                    assert_eq!(opened[0].extra, [7, 8]);
                    assert_eq!(opened[0].data, [42]);
                    assert!(opened[0].opening_hand.is_none());
                    assert_eq!(opened[0].replace, crate::platform::MenuReplace::CloseFirst);
                    assert!(s.sounds.is_empty(), "silent until the menu is open");
                    assert!(
                        s.menu_backed.is_empty(),
                        "no slots backed before open event"
                    );

                    let menu = player
                        .container_menu(&s)
                        .expect("the fake open mod menu has a handle");
                    // Another menu event does not claim the opening.
                    super::opened_for(
                        &mut s,
                        player.uuid(),
                        "example:other_menu",
                        None,
                        Some(menu),
                    );
                    assert!(s.menu_backed.is_empty());

                    super::opened_for(&mut s, player.uuid(), MENU, None, Some(menu));
                    assert_eq!(s.menu_backed.len(), 1);
                    let expected: Vec<MenuSlotPlace> = (0..12)
                        .map(|slot| MenuSlotPlace::EntityItems {
                            entity: cart_entity,
                            slot,
                        })
                        .collect();
                    assert_eq!(s.menu_backed[0], expected);
                    assert_eq!(s.sounds, ["example:crate.open"]);
                    assert_eq!(s.sounds_volume.last().copied(), Some((0.6, 1.25)));
                    assert_eq!(s.sounds_at.last().copied(), Some([5.5, 64.5, 5.5]));

                    // A changed carried slot is backed again on the next tick.
                    let mut changed: Vec<Option<ItemStack>> = vec![None; 12];
                    changed[11] = Some(coal.clone());
                    set_carried_storage(0, key, vec![(local, changed.into())]);
                    {
                        let mut lv = s.level();
                        super::tick(&mut lv);
                    }
                    assert_eq!(s.menu_backed.len(), 2);
                    assert_eq!(s.menu_backed[1], expected);

                    // Moving more than 8 blocks from the block closes the custom menu.
                    s.standing = vec![(42, [20.0, 64.0, 7.0])];
                    {
                        let mut lv = s.level();
                        super::tick(&mut lv);
                    }
                    assert!(s.menu.is_none(), "out-of-reach menu closed");
                    super::closed_for(&mut s, player.uuid(), MENU, Some(1));
                    assert_eq!(
                        s.sounds.last().map(String::as_str),
                        Some("example:crate.close")
                    );
                    assert_eq!(s.sounds_volume.last().copied(), Some((0.5, 0.9)));
                    let sounds = s.sounds.len();
                    super::closed_for(&mut s, player.uuid(), MENU, Some(1));
                    assert_eq!(s.sounds.len(), sounds, "one close plays one sound");

                    // A menu type with fewer container slots than the block's storage refuses
                    // backing, and the menu closes instead of staying open.
                    s.standing = vec![(42, [5.0, 64.0, 7.0])];
                    s.menu_back_limit = Some(6);
                    let opens = s.mod_menu_opens.len();
                    {
                        let mut lv = s.level();
                        super::super::colliders::place(
                            &mut lv,
                            super::super::colliders::Owner::Anchor(key, 0),
                            super::super::colliders::Carrier::Entity(cart_entity),
                            Pose::translated([5.0, 63.0, 5.0]),
                            1,
                            || blocks.clone(),
                            super::super::unnum,
                        );
                        super::super::actors::click_moving_controls(
                            &mut lv,
                            player,
                            crate::platform::Hand::Main,
                            key,
                            local,
                            None,
                        );
                    }
                    assert_eq!(s.mod_menu_opens.len(), opens + 1);
                    let menu = player
                        .container_menu(&s)
                        .expect("the fake refused menu has a handle");
                    super::opened_for(&mut s, player.uuid(), MENU, None, Some(menu));
                    assert!(s.menu_backed.is_empty(), "no slots were backed");
                    assert_eq!(s.sounds.len(), sounds, "a refused menu is silent");
                    assert!(s.menu.is_none(), "the too-small menu closed");
                });
            },
        );
    }

    #[test]
    fn a_custom_menu_replaces_the_generic_menu_of_a_standard_slot_count() {
        use crate::api::contraptions;
        use crate::api::mounted_menus::{self, MenuSpec};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;
        use create_engine::collider::Pose;

        const CABINET: &str = "example:custom_cabinet";
        const MENU: &str = "example:custom_cabinet_menu";

        isolated_assembly(
            "glue::contraptions::mounted_menu::tests::a_custom_menu_replaces_the_generic_menu_of_a_standard_slot_count",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[[5.0, 63.0, 5.0]], &[(CABINET, 0)], |r| {
                        r.block_key(CABINET);
                        contraptions::register_simple_storage(r, CABINET).unwrap();
                        let mut spec = MenuSpec::new(MENU);
                        spec.opening_sound = None;
                        mounted_menus::register_mounted_menu(r, CABINET, spec).unwrap();
                    });
                let state = s.state(CABINET);
                let key = [5, 63, 5];
                let local = [0, 1, 0];
                let blocks = vec![(local, super::super::num(state))];
                let cart_entity = (&s as &dyn crate::platform::ServerHost).entity(1).unwrap();
                s.join(42);
                s.standing = vec![(42, [5.0, 64.0, 7.0])];
                let player = (&s as &dyn crate::platform::ServerHost)
                    .players()
                    .server_players()[0];

                with_test_world(world, || {
                    crate::platform::__private::resolve_menus([MENU]).unwrap();
                    let moving = create_engine::world::Moving {
                        anchor: key,
                        blocks: blocks.clone(),
                        offset: 0.0,
                        range: 2,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(key, moving));
                    set_carried_storage(0, key, vec![(local, vec![None; 27].into())]);
                    let sounds = s.sounds.len();
                    {
                        let mut lv = s.level();
                        super::super::colliders::place(
                            &mut lv,
                            super::super::colliders::Owner::Anchor(key, 0),
                            super::super::colliders::Carrier::Entity(cart_entity),
                            Pose::translated([5.0, 63.0, 5.0]),
                            1,
                            || blocks.clone(),
                            super::super::unnum,
                        );
                        super::super::actors::click_moving_controls(
                            &mut lv,
                            player,
                            crate::platform::Hand::Main,
                            key,
                            local,
                            None,
                        );
                    }
                    let opened = s.mod_menu_opens.clone();
                    assert_eq!(opened.len(), 1);
                    assert_eq!(opened[0].menu, MENU, "custom menu wins over 27-slot chest");
                    assert_eq!(
                        opened[0].title,
                        Text::translate(
                            mm::TITLE,
                            vec![Text::translate("block.example.custom_cabinet", Vec::new())]
                        )
                    );
                    assert!(opened[0].extra.is_empty());
                    let menu = player.container_menu(&s);
                    super::opened_for(&mut s, player.uuid(), MENU, None, menu);
                    assert_eq!(s.menu_backed.len(), 1);
                    assert_eq!(s.sounds.len(), sounds, "silent opening sound");
                });
            },
        );
    }

    const CRATE: &str = "example:crate";
    const MENU: &str = "example:crate_menu";
    const KEY: [i32; 3] = [5, 63, 5];
    const LOCAL: [i32; 3] = [0, 1, 0];

    struct Rig {
        s: crate::glue::trains::test_server::TestServer,
        player: PlayerRef,
        cart: EntityRef,
        blocks: Vec<([i32; 3], u32)>,
    }

    impl Rig {
        /// The structure drawn `east` of where it assembled.
        fn place(&mut self, east: f64) {
            let (cart, blocks) = (self.cart, self.blocks.clone());
            let mut lv = self.s.level();
            colliders::place(
                &mut lv,
                Owner::Anchor(KEY, 0),
                colliders::Carrier::Entity(cart),
                create_engine::collider::Pose::translated([5.0 + east, 63.0, 5.0]),
                1,
                || blocks.clone(),
                super::super::unnum,
            );
        }
        fn click(&mut self) {
            let player = self.player;
            let hand = crate::platform::Hand::Main;
            let mut lv = self.s.level();
            super::super::actors::click_moving_controls(&mut lv, player, hand, KEY, LOCAL, None);
        }
        /// The game's `player_container_open` for the menu now open.
        fn installed(&mut self, menu_type: &str, pos: Option<[i32; 3]>) {
            let menu = self.player.container_menu(&self.s);
            opened_for(&mut self.s, self.player.uuid(), menu_type, pos, menu);
        }
        fn tick(&mut self) {
            super::tick(&mut self.s.level());
        }
        /// The structure lands: its pose, blocks and storage are gone.
        fn land(&mut self) {
            with_world(|w| w.dims[0].pistons.remove(&KEY));
            super::super::actors::lent_back(0, KEY);
            crate::glue::subsystem::Subsystem::world_closed(&colliders::Colliders);
        }
    }

    /// `block`, an addon's with 12 slots or the vanilla chest, on a structure beside the player.
    fn on_structure(
        test: &str,
        block: &'static str,
        register: fn(&mut dyn Registrar),
        run: impl FnOnce(&mut Rig),
    ) {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            &format!("glue::contraptions::mounted_menu::tests::{test}"),
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[[5.0, 63.0, 5.0]], &[(block, 0)], register);
                s.join(42);
                s.standing = vec![(42, [5.0, 64.0, 7.0])];
                let host: &dyn ServerHost = &s;
                let player = host.players().server_players()[0];
                let cart = host.entity(1).unwrap();
                let blocks = vec![(LOCAL, super::super::num(s.state(block)))];
                crate::glue::world::with_test_world(world, || {
                    crate::platform::__private::resolve_menus([MENU, "create:moving_container_3"])
                        .unwrap();
                    let moving = create_engine::world::Moving {
                        anchor: KEY,
                        blocks: blocks.clone(),
                        offset: 0.0,
                        range: 2,
                        carried: Default::default(),
                        initial: 0,
                        facing: Some(Dir::East),
                        waiting: false,
                        limit: None,
                    };
                    with_world(|w| w.dims[0].pistons.insert(KEY, moving));
                    let slots = if block == CRATE { 12 } else { 27 };
                    set_carried_storage(0, KEY, vec![(LOCAL, vec![None; slots].into())]);
                    let mut rig = Rig {
                        s,
                        player,
                        cart,
                        blocks,
                    };
                    rig.place(0.0);
                    run(&mut rig);
                });
            },
        );
    }

    fn custom_menu(r: &mut dyn Registrar, menu: &str) {
        use crate::api::mounted_menus::{MenuSound, MenuSpec, register_mounted_menu};
        let mut spec = MenuSpec::new(menu);
        spec.opening_sound = Some(MenuSound::new("example:open", 1.0, 1.0));
        spec.closing_sound = Some(MenuSound::new("example:close", 1.0, 1.0));
        r.block_key(CRATE);
        register_mounted_menu(r, CRATE, spec).unwrap();
    }

    fn crate_with_menu(r: &mut dyn Registrar) {
        crate::api::contraptions::register_simple_storage(r, CRATE).unwrap();
        custom_menu(r, MENU);
    }

    /// What is taken out of a carriage is told of the player who clicked, also while another has
    /// the same chest open; of all who have it open when no click is known.
    #[test]
    fn who_clicked_traded_with_the_carriage() {
        use crate::platform::HostTransaction as _;
        use create_engine::trade_log::File;
        on_structure(
            "who_clicked_traded_with_the_carriage",
            CRATE,
            crate_with_menu,
            |rig| {
                crate::glue::trains::test_train(0.0);
                let train = with_world(|w| w.railway.trains[0].id).unwrap();
                let key = crate::glue::trains::cargo_key(train, 0);
                let source = Source::Carriage { train, car: 0 };
                // Two players have the same chest open.
                for uuid in [7, 8] {
                    rig.click();
                    rig.installed(MENU, None);
                    OPEN.with_borrow_mut(|o| {
                        let last = o.last_mut().unwrap();
                        (last.of.uuid, last.of.source) = (uuid, source);
                    });
                }
                let s = &mut rig.s;
                let five = s.barrel([20, 64, 20], 5);
                let items = CarriedItems { source };
                let mut takes = || {
                    let _ = s.transaction(|host, tx| {
                        items.by_hand(host, tx, Some(five.clone()), None).unwrap();
                        Ok::<(), ()>(())
                    });
                };
                takes();
                for player in [8, 7] {
                    CLICKED.set(Some(player));
                    takes();
                }
                let players = |all: &[u128]| all.iter().map(|p| File::Player(*p)).collect();
                let goods = vec![("minecraft:diamond".to_owned(), -5)];
                let told: Vec<(Vec<File>, _)> = vec![
                    (players(&[7, 8]), goods.clone()),
                    (players(&[8]), goods.clone()),
                    (players(&[7]), goods),
                ];
                assert_eq!(trades::told_of(key), told);
            },
        );
    }

    #[test]
    fn landing_plays_an_addon_menus_closing_sound_where_the_block_was() {
        on_structure(
            "landing_plays_an_addon_menus_closing_sound_where_the_block_was",
            CRATE,
            crate_with_menu,
            |rig| {
                rig.click();
                rig.installed(MENU, None);
                rig.place(2.0);
                rig.tick();
                assert_eq!(rig.s.sounds, ["example:open"]);
                rig.land();
                rig.tick();
                assert!(rig.s.menu.is_none(), "closed as the structure landed");
                closed_for(&mut rig.s, 42, MENU, Some(1));
                closed_for(&mut rig.s, 42, MENU, Some(1));
                assert_eq!(rig.s.sounds, ["example:open", "example:close"]);
                assert_eq!(rig.s.sounds_at.last(), Some(&[7.5, 64.5, 5.5]));
            },
        );
    }

    #[test]
    fn landing_plays_a_chests_closing_sound_where_the_block_was() {
        const CHEST: &str = "minecraft:chest";
        const CHEST_TAG: &str = "create:chest_mounted_storage";
        const CHEST_MENU: &str = "create:moving_container_3";
        on_structure(
            "landing_plays_a_chests_closing_sound_where_the_block_was",
            CHEST,
            |r| {
                r.block_key(CHEST);
            },
            |rig| {
                rig.s.tag_block(CHEST_TAG, CHEST);
                rig.click();
                assert_eq!(rig.s.mod_menu_opens.len(), 1);
                rig.installed(CHEST_MENU, None);
                rig.land();
                rig.tick();
                removed_for(&mut rig.s, 42, 1);
                closed_for(&mut rig.s, 42, CHEST_MENU, Some(1));
                assert_eq!(
                    rig.s.sounds,
                    ["minecraft:block.chest.open", "minecraft:block.chest.close"]
                );
                assert_eq!(rig.s.sounds_at.last(), Some(&[5.5, 64.5, 5.5]));
            },
        );
    }

    #[test]
    fn an_opening_no_menu_came_for_backs_no_later_menu() {
        on_structure(
            "an_opening_no_menu_came_for_backs_no_later_menu",
            CRATE,
            crate_with_menu,
            |rig| {
                rig.click();
                rig.installed(MENU, Some([1, 64, 1]));
                assert!(rig.s.menu_backed.is_empty(), "a standing block's own menu");
                assert!(rig.s.menu.is_some(), "which stays open");
                tick_ended();
                rig.installed(MENU, None);
                assert!(rig.s.menu_backed.is_empty(), "a menu of a later tick");
                assert!(rig.s.sounds.is_empty());
            },
        );
    }

    fn mistakes() -> Vec<String> {
        crate::api::mounted_menus::mistakes()
    }

    #[test]
    fn a_menu_without_its_storage_is_told_once() {
        on_structure(
            "a_menu_without_its_storage_is_told_once",
            CRATE,
            |r| custom_menu(r, MENU),
            |rig| {
                let state = rig.s.state(CRATE);
                assert!(takes_click(&rig.s, state), "the client sends it");
                rig.click();
                rig.click();
                assert_eq!(
                    mistakes(),
                    [
                        "create: the mounted menu `example:crate_menu` of `example:crate` can't \
                         open: the block isn't registered with `register_simple_storage`"
                    ]
                );
                assert!(rig.s.mod_menu_opens.is_empty() && rig.s.sounds.is_empty());
            },
        );
    }

    #[test]
    fn a_menu_type_nobody_declares_is_told_once() {
        on_structure(
            "a_menu_type_nobody_declares_is_told_once",
            CRATE,
            |r| {
                crate::api::contraptions::register_simple_storage(r, CRATE).unwrap();
                custom_menu(r, "example:missing");
            },
            |rig| {
                rig.click();
                rig.click();
                assert_eq!(
                    mistakes(),
                    [
                        "create: the mounted menu `example:missing` of `example:crate` can't \
                         open: no mod declares that menu type"
                    ]
                );
                assert!(rig.s.mod_menu_opens.is_empty() && rig.s.sounds.is_empty());
            },
        );
    }

    #[test]
    fn a_refused_menu_is_told_once_and_plays_nothing() {
        on_structure(
            "a_refused_menu_is_told_once_and_plays_nothing",
            CRATE,
            crate_with_menu,
            |rig| {
                for error in [
                    OpenMenuError::PlayerUnavailable,
                    OpenMenuError::DataCountMismatch,
                ] {
                    rig.s.menu_open_refusal = Some(error);
                    rig.click();
                    rig.click();
                }
                rig.s.menu_open_refusal = None;
                for refusal in [
                    MenuSlotBackRefusal::PlaceUnresolved { index: 0 },
                    MenuSlotBackRefusal::TooManyPlaces,
                    MenuSlotBackRefusal::UnsupportedMenu,
                ] {
                    rig.s.menu_back_refusal = Some(refusal);
                    for _ in 0..2 {
                        rig.click();
                        rig.installed(MENU, None);
                        assert!(rig.s.menu.is_none(), "closed");
                    }
                }
                let start = "create: the mounted menu `example:crate_menu` of `example:crate` \
                             can't open: ";
                assert_eq!(
                    mistakes(),
                    [
                        "its `data` has 0 value(s), not as many as the menu type's `data_slots`",
                        "the block has 12 slots, more than the menu type",
                        "the menu type declares `owned_slots`",
                    ]
                    .map(|why| format!("{start}{why}"))
                );
                assert!(rig.s.sounds.is_empty(), "{:?}", rig.s.sounds);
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
