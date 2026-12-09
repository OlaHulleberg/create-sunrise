//! The schematic table's upload: a file of the client's `schematics/` sent to the server in parts
//! (`ClientSchematicLoader`, `ServerSchematicLoader`). Rules are the engine's
//! (`create_engine::schematic_upload`).
//!
//! Create takes the blank schematic as the upload begins and loses it if that fails, and goes on
//! once the screen is closed. Here it stays in the table until the file is whole and readable,
//! and the upload ends when its player no longer has that table open.

use super::{EMPTY_SCHEMATIC, QUILL, SCHEMATIC, TABLE_MENU, TURNS, block_of, body, quill};
use crate::glue::net;
use crate::glue::packages;
use crate::glue::server::ServerLevel;
use crate::platform::{
    ClientHost, Host, MenuOpening, MenuSlotBacking, PlayerRef, ServerHost, Text,
};
use create_engine::Block;
use create_engine::schematic::{self as sch, SchematicData};
use create_engine::schematic_upload::{Message, Now, Refusal, Sender, Table, Uploads};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Instant;

pub(super) const CHANNEL: &str = "create:schematic_upload";

// ---------------------------------------------------------------------------------------------
// Server

thread_local! {
    static UPLOADS: RefCell<Uploads<MenuOpening>> = RefCell::default();
    /// What the screens of tables with an upload were last given: the progress and 1.
    static SHOWN: RefCell<HashMap<Table, i32>> = RefCell::default();
}

pub(super) fn clear() {
    UPLOADS.take();
    SHOWN.take();
}

fn now(lv: &ServerLevel<'_>) -> Now {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    Now {
        tick: super::now(lv),
        clock: START.elapsed(),
    }
}

/// The table in the level whose menu the player has open and may use, and that opening.
fn open_table(lv: &ServerLevel<'_>, player: PlayerRef) -> Option<([i32; 3], MenuOpening)> {
    let host: &dyn Host = &*lv.host;
    let menu = player.container_menu(host)?;
    if menu.kind(host)?.as_deref() != Some(TABLE_MENU)
        || player.is_spectator(host) != Some(false)
        || menu.still_valid(host) != Some(true)
    {
        return None;
    }
    match menu.slot_backing(host, 0)? {
        MenuSlotBacking::BlockEntity { level, pos, .. } if level == lv.level => {
            Some((pos, menu.opening(host)?))
        }
        _ => None,
    }
}

/// `SchematicUploadPacket.handle`.
pub(super) fn client_message(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(message) = Message::decode(data) else {
        return;
    };
    let Some(dimension) = player.dimension(&*host).map(|d| d.to_string()) else {
        return;
    };
    let Some(lv) = ServerLevel::new(host, &dimension) else {
        return;
    };
    let (uuid, now) = (player.uuid(), now(&lv));
    let ended = match message {
        Message::Begin { id, size, file } => return begin(lv, player, (id, size, file), now),
        Message::Write { id, data } => UPLOADS.with_borrow_mut(|u| u.write(uuid, id, data, now)),
        Message::Finish { id } => UPLOADS.with_borrow_mut(|u| u.finish(uuid, id, now)),
    };
    if let Err((upload, fault)) = ended {
        crate::create_log!("[create] {}: {upload}", fault.text());
    }
}

/// `ServerSchematicLoader.handleNewUpload`.
fn begin(lv: ServerLevel<'_>, player: PlayerRef, asked: (u32, u64, &str), now: Now) {
    let Some(owner) = player.name(&*lv.host).map(str::to_owned) else {
        return;
    };
    let Some((pos, menu)) = open_table(&lv, player) else {
        return;
    };
    if table_ready(&lv, pos).is_err() {
        return;
    }
    let (_, size, file) = asked;
    let begun = UPLOADS.with_borrow_mut(|u| {
        let portable = |file: &str| body::Uploaded::new(&owner, file).is_ok();
        let who = (player.uuid(), owner.as_str());
        u.begin(who, asked, portable, (lv.dim, pos), menu, now)
    });
    match begun {
        Ok(()) | Err(Refusal::Busy | Refusal::Empty) => {}
        Err(Refusal::Name) => {
            let file: String = file.chars().take(64).collect();
            crate::create_log!(
                "[create] Attempted Schematic Upload with non-supported Format: {owner}/{file:?}"
            );
        }
        Err(Refusal::TooLarge) => {
            for line in quill::too_large_lines(size) {
                let _ = player.tell(&mut *lv.host, line);
            }
        }
    }
}

/// The level's uploads: those that can't go on are ended, the whole ones become schematics as
/// their turns come, and the tables' screens get the progress.
pub(super) fn level_tick(lv: &mut ServerLevel<'_>) {
    if UPLOADS.with_borrow(|u| u.active().is_empty()) && SHOWN.with_borrow(HashMap::is_empty) {
        return;
    }
    let now = super::now(lv);
    for u in UPLOADS.with_borrow_mut(|u| u.time_out(now)) {
        crate::create_log!(
            "[create] Schematic Upload timed out: {}/{}",
            u.owner,
            u.file
        );
    }
    let dim = lv.dim;
    let mine: Vec<_> = UPLOADS.with_borrow(|u| {
        let mine = u.active().iter().filter(|u| u.table.0 == dim);
        mine.map(|u| {
            (
                u.player,
                u.table.1,
                u.menu,
                u.whole().map(|_| u.owner.clone()),
            )
        })
        .collect()
    });
    for (uuid, pos, menu, whole) in mine {
        let player = lv.host.player(uuid);
        if player.and_then(|p| open_table(lv, p)) != Some((pos, menu))
            || table_ready(lv, pos).is_err()
        {
            UPLOADS.with_borrow_mut(|u| u.end(uuid));
            continue;
        }
        let Some(owner) = whole else { continue };
        if !TURNS.with_borrow_mut(|t| t.take(&owner, None, now)) {
            continue;
        }
        let Some(upload) = UPLOADS.with_borrow_mut(|u| u.end(uuid)) else {
            continue;
        };
        let start = Instant::now();
        let bytes = upload.whole().unwrap_or_default();
        let refused = finish(lv, &owner, pos, &upload.file, bytes).is_err();
        TURNS.with_borrow_mut(|t| t.done(&owner, now, start.elapsed(), refused));
    }
    show(lv);
}

/// `SchematicTableBlockEntity.sendUpdate`, in the menu's data, which is not saved.
fn show(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let mut due: HashMap<Table, i32> = SHOWN.with_borrow(|s| {
        let here = s.keys().filter(|t| t.0 == dim);
        here.map(|t| (*t, 0)).collect()
    });
    UPLOADS.with_borrow(|u| {
        let here = u.active().iter().filter(|u| u.table.0 == dim);
        due.extend(here.map(|u| (u.table, i32::from(u.progress()) + 1)));
    });
    for (table, value) in due {
        if SHOWN.with_borrow(|s| s.get(&table) == Some(&value)) {
            continue;
        }
        if let Some(be) = super::entity(lv, table.1) {
            let _ = be.set_data_slots(&mut *lv.host, vec![value]);
        }
        SHOWN.with_borrow_mut(|s| match value {
            0 => s.remove(&table),
            _ => s.insert(table, value),
        });
    }
}

/// `SchematicTableMenu.canWrite` and its input slot's `mayPlace`, or why not.
fn table_ready(lv: &ServerLevel<'_>, pos: [i32; 3]) -> Result<(), Vec<String>> {
    if block_of(lv.block(pos)) != Some(Block::SchematicTable) {
        let [x, y, z] = pos;
        return Err(vec![format!("no schematic table at {x} {y} {z}")]);
    }
    let items = super::slots(lv, pos);
    let writable = items[0].as_ref().is_some_and(|s| {
        let id = packages::body::item_id(&*lv.host, s);
        matches!(id.as_str(), EMPTY_SCHEMATIC | QUILL | SCHEMATIC)
    });
    if !writable || items[1].is_some() {
        return Err(vec![
            "the table needs a blank schematic in and nothing out".into(),
        ]);
    }
    Ok(())
}

/// The debug command: the table given a file of the server's own `schematics/`.
pub(super) fn from_server(
    lv: &mut ServerLevel<'_>,
    player: &str,
    pos: [i32; 3],
    file: &str,
) -> Vec<String> {
    match body::read_for_table(&lv.host.instance_dir(), file) {
        Ok(bytes) => finish(lv, player, pos, file, &bytes).unwrap_or_else(|refused| refused),
        Err(body::UploadError::TooLarge(size)) => quill::too_large_plain(size).into(),
        Err(body::UploadError::Io(e)) => vec![format!("no schematic {file} in schematics/: {e}")],
    }
}

/// `ServerSchematicLoader.handleFinishedUpload`: a readable file is stored in the player's upload
/// folder, then the table's input becomes its schematic.
fn finish(
    lv: &mut ServerLevel<'_>,
    player: &str,
    pos: [i32; 3],
    file: &str,
    bytes: &[u8],
) -> Result<Vec<String>, Vec<String>> {
    table_ready(lv, pos)?;
    let failed = || vec![format!("upload of {file} failed")];
    let host: &dyn Host = &*lv.host;
    let target = body::Uploaded::new(player, file).map_err(|_| failed())?;
    let structure =
        body::decode_structure(file, bytes, |p| super::keeps_data(host, p)).ok_or_else(failed)?;
    let mut stack = packages::body::new_stack(host, SCHEMATIC, 1).ok_or_else(failed)?;
    // `handleNewUpload` excludes a same-name copy before counting.
    if let Err(e) = body::store_upload(host, target, sch::SchematicUpload::Table, bytes) {
        crate::create_log!(
            "[create] Exception Thrown when uploading Schematic: {player}/{file}: {e}"
        );
        return Err(failed());
    }
    let bounds = structure.size;
    body::set_schematic_data(&mut stack, &SchematicData::written(file, player, bounds));
    if !super::write_own(lv, pos, &[(0, None), (1, Some(stack))]) {
        crate::create_log!(
            "[create] Failed to finish schematic upload: {player}/{file}: table slots not written"
        );
        return Err(failed());
    }
    crate::create_log!("[create] New Schematic Uploaded: {player}/{file}");
    let [x, y, z] = bounds;
    Ok(vec![format!("uploaded {file}: {x}x{y}x{z}")])
}

// ---------------------------------------------------------------------------------------------
// Client

thread_local! {
    /// The file the table's button was pressed for.
    static ASKED: RefCell<Option<String>> = const { RefCell::new(None) };
    static SENDING: RefCell<Option<(MenuOpening, Sender)>> = const { RefCell::new(None) };
    static NEXT_ID: Cell<u32> = const { Cell::new(0) };
}

pub(super) fn client_reset() {
    ASKED.take();
    SENDING.take();
}

pub(super) fn ask(file: String) {
    ASKED.set(Some(file));
}

/// The name of the file this client is sending.
pub(super) fn sending() -> Option<String> {
    SENDING.with_borrow(|s| s.as_ref().map(|(_, sender)| sender.file.clone()))
}

/// `ClientSchematicLoader.tick`.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    super::screens::table_tick();
    let asked = ASKED.take();
    if asked.is_none() && SENDING.with_borrow(Option::is_none) {
        return;
    }
    let open = host
        .local_player()
        .and_then(|p| p.container_menu(&*host))
        .and_then(|m| m.opening(&*host));
    let Some(open) = open else {
        SENDING.take();
        return;
    };
    if let Some(file) = asked {
        SENDING.set(start(host, file).map(|sender| (open, sender)));
    }
    let Some((menu, mut sender)) = SENDING.take().filter(|(menu, _)| *menu == open) else {
        return;
    };
    if !sender.tick(|message| net::send_to_server(host, CHANNEL, &message)) {
        SENDING.set(Some((menu, sender)));
    }
}

/// `ClientSchematicLoader.startNewUpload`. In single player the server checks the size.
fn start(host: &mut dyn ClientHost, file: String) -> Option<Sender> {
    let id = NEXT_ID.get();
    NEXT_ID.set(id.wrapping_add(1));
    match body::read_for_table(&host.instance_dir(), &file) {
        Ok(bytes) if bytes.starts_with(&[0x1f, 0x8b]) => {
            Some(Sender::new(id, file, bytes.len() as u64, bytes))
        }
        Ok(_) => {
            let _ = host.chat_line(Text::translate("create.schematics.wrongFormat", Vec::new()));
            None
        }
        Err(body::UploadError::TooLarge(size)) => {
            let server = host.client_session().client_server();
            if server.is_some_and(|server| server.integrated_local) {
                return Some(Sender::new(id, file, size, Vec::new()));
            }
            for line in quill::too_large_lines(size) {
                let _ = host.chat_line(line);
            }
            None
        }
        Err(body::UploadError::Io(e)) => {
            crate::create_log!("[create] Missing Schematic file: {file}: {e}");
            None
        }
    }
}
