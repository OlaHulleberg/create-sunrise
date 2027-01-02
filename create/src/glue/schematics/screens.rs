//! The schematicannon's screen (`SchematicannonScreen`): Create's panel round the menu's five
//! slots, the printing progress, the gunpowder bar, the status line, play, pause and stop, and
//! (behind the settings button) the replace modes and the two skip options. What it shows
//! comes in the block entity's data (`data`), sent by the server as the cannon's ticks change it;
//! its buttons are menu buttons (`ConfigureSchematicannonPacket`).

use crate::glue::config;
use crate::glue::items::gadget_gui::{scroll, selection_tooltip};
use crate::glue::trains::gui::button;
use crate::platform::{
    ClientHost, DrawContext, ItemStack, MenuScreenLayout, Text, text::TextStyle,
};
use create_engine::schematicannon::{Cannon, Configure, State, Status};
use create_engine::scroll_input::ScrollInput;
use std::cell::Cell;

const TEX: &str = "create:gui/schematics_2";
const WIDGETS: &str = "create:gui/widgets";
const INVENTORY: &str = "create:gui/player_inventory";

/// What the cannon's screen shows of `c`: state, replace mode, skip missing,
/// replace block entities, progress in thousandths, fuel (shots), status, a creative crate,
/// the checklist's progress in thousandths.
pub(super) fn cannon_data(c: &Cannon) -> Vec<i32> {
    let progress = if c.blocks_to_place > 0 {
        (i64::from(c.blocks_placed) * 1000 / i64::from(c.blocks_to_place)).clamp(0, 1000) as i32
    } else {
        0
    };
    vec![
        State::ALL.iter().position(|s| *s == c.state).unwrap_or(0) as i32,
        i32::from(c.options.replace_mode),
        i32::from(c.options.skip_missing),
        i32::from(c.options.replace_block_entities),
        progress,
        c.fuel.clamp(0, i32::from(i16::MAX)),
        Status::ALL.iter().position(|s| *s == c.status).unwrap_or(0) as i32,
        i32::from(c.creative),
        (c.paper.clamp(0.0, 1.0) * 1000.0) as i32,
    ]
}

/// `SchematicannonMenu`: its five slots, the player's inventory at (37, 161), in a window of
/// `SCHEMATICANNON_TOP` and `_BOTTOM` with the inventory under them.
pub(super) fn cannon_screen() -> MenuScreenLayout {
    MenuScreenLayout {
        width: 213.0,
        height: 251.0,
        slots: vec![
            Some(crate::platform::ScreenSlot {
                position: [15.0, 65.0],
                no_item_icon: None,
            }),
            Some(crate::platform::ScreenSlot {
                position: [171.0, 65.0],
                no_item_icon: None,
            }),
            Some(crate::platform::ScreenSlot {
                position: [134.0, 19.0],
                no_item_icon: None,
            }),
            Some(crate::platform::ScreenSlot {
                position: [174.0, 19.0],
                no_item_icon: None,
            }),
            Some(crate::platform::ScreenSlot {
                position: [15.0, 19.0],
                no_item_icon: None,
            }),
        ],
        inventory_y: 161.0,
        inventory_x: 37.0,
        own_labels: true,
        own_background: true,
        ..MenuScreenLayout::default()
    }
}

thread_local! {
    /// Whether the placement settings are shown (`showSettingsIndicator`, off when opened).
    static SETTINGS: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn reset() {
    SETTINGS.set(false);
    PROGRESS.set([0.0; 3]);
}

/// A button: its id, `[x, y]` in the window, its icon in `icons.png`.
struct Button {
    id: i32,
    at: [f32; 2],
    icon: [f32; 2],
}

/// Ids of the menu buttons.
pub(super) const PLAY: i32 = 0;
pub(super) const PAUSE: i32 = 1;
pub(super) const STOP: i32 = 2;
pub(super) const MODE: i32 = 10;
pub(super) const SKIP_MISSING: i32 = 20;
pub(super) const SKIP_BLOCK_ENTITIES: i32 = 21;
/// The confirm button: the server closes the menu (`player.closeContainer`).
pub(super) const CONFIRM: i32 = 30;
/// The settings' toggle, the client's own.
const SETTINGS_BUTTON: i32 = -2;

fn buttons() -> Vec<Button> {
    let mut b = vec![
        Button {
            id: PLAY,
            at: [75.0, 85.0],
            icon: [0.0, 80.0],
        },
        Button {
            id: PAUSE,
            at: [93.0, 85.0],
            icon: [16.0, 80.0],
        },
        Button {
            id: STOP,
            at: [111.0, 85.0],
            icon: [32.0, 80.0],
        },
        Button {
            id: CONFIRM,
            at: [180.0, 111.0],
            icon: [0.0, 16.0],
        },
        Button {
            id: SETTINGS_BUTTON,
            at: [8.0, 111.0],
            icon: [48.0, 80.0],
        },
    ];
    if SETTINGS.get() {
        for i in 0..4 {
            b.push(Button {
                id: MODE + i,
                at: [33.0 + i as f32 * 18.0, 111.0],
                icon: [i as f32 * 16.0, 32.0],
            });
        }
        b.push(Button {
            id: SKIP_MISSING,
            at: [111.0, 111.0],
            icon: [16.0, 48.0],
        });
        b.push(Button {
            id: SKIP_BLOCK_ENTITIES,
            at: [135.0, 111.0],
            icon: [32.0, 48.0],
        });
    }
    b
}

fn get(data: &[i32], i: usize) -> i32 {
    data.get(i).copied().unwrap_or(0)
}

/// Whether a button can be pressed, and whether it shows green (`IconButton.green`).
fn looks(b: &Button, data: &[i32]) -> (bool, bool) {
    let state = get(data, 0);
    match b.id {
        PLAY => (state != 2, false),
        PAUSE => (state == 2, false),
        STOP => (state != 0, false),
        m if (MODE..MODE + 4).contains(&m) => (true, get(data, 1) == m - MODE),
        SKIP_MISSING => (true, get(data, 2) != 0),
        SKIP_BLOCK_ENTITIES => (true, get(data, 3) == 0),
        _ => (true, false),
    }
}

fn inside(at: [f32; 2], r: [f32; 4]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// `renderBg` and the widgets: everything under the items.
pub(super) fn draw_cannon(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    data: &[i32],
    missing: Option<&ItemStack>,
    origin: [f32; 2],
) {
    let [x, y] = origin;
    // The player's inventory, centred under the panel (`renderPlayerInventory`).
    draw.sprite(
        INVENTORY,
        [0.0, 0.0, 176.0, 108.0],
        [x + 29.0, y + 144.0, 176.0, 108.0],
        None,
    );
    let inventory = host
        .translate("container.inventory")
        .unwrap_or_else(|| "Inventory".into());
    draw.text(&inventory, [x + 37.0, y + 150.0], 0xFF40_4040, false);
    draw.sprite(TEX, [0.0, 77.0, 213.0, 42.0], [x, y, 213.0, 42.0], None);
    draw.sprite(
        TEX,
        [0.0, 119.0, 213.0, 99.0],
        [x, y + 42.0, 213.0, 99.0],
        None,
    );
    draw.sprite(
        TEX,
        [0.0, 0.0, 205.0, 15.0],
        [x, y - 2.0, 205.0, 15.0],
        None,
    );
    // `renderPrintingProgress`, `renderFuelBar`.
    let progress = (get(data, 4) as f32 / 1000.0).clamp(0.0, 1.0);
    let w = (114.0 * progress).floor();
    draw.sprite(
        TEX,
        [76.0, 239.0, w, 16.0],
        [x + 44.0, y + 64.0, w, 16.0],
        None,
    );
    if get(data, 7) != 0 {
        draw.sprite(
            TEX,
            [28.0, 239.0, 47.0, 16.0],
            [x + 36.0, y + 19.0, 47.0, 16.0],
            None,
        );
    } else {
        let fuel = (get(data, 5) as f32 / shots_per_gunpowder() as f32).clamp(0.0, 1.0);
        let w = (47.0 * fuel).floor();
        draw.sprite(
            TEX,
            [28.0, 222.0, w, 16.0],
            [x + 36.0, y + 19.0, w, 16.0],
            None,
        );
    }
    // `renderChecklistPrinterProgress`, `renderBlueprintHighlight`.
    let w = (16.0 * get(data, 8) as f32 / 1000.0).floor();
    let checklist = [x + 154.0, y + 20.0, w, 14.0];
    draw.sprite(TEX, [191.0, 240.0, w, 14.0], checklist, None);
    if slot_filled(host, 0) {
        let at = [x + 10.0, y + 60.0, 26.0, 26.0];
        draw.sprite(TEX, [1.0, 229.0, 26.0, 26.0], at, None);
    }
    let title = host
        .translate("create.gui.schematicannon.title")
        .unwrap_or_else(|| "Schematicannon".into());
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [x + ((213.0 - 8.0 - tw) / 2.0).floor(), y + 2.0],
        0xFF50_5050,
        false,
    );
    // The status line.
    let status = Status::ALL
        .get(get(data, 6).max(0) as usize)
        .copied()
        .unwrap_or_default();
    let key = format!("create.schematicannon.status.{}", status.name());
    let msg = host.translate(&key).unwrap_or(key);
    let mut mw = draw.text_width(&msg);
    if let Some(missing) = missing {
        mw += 16.0;
        draw.item_stack(missing, [x + MISSING_AT[0], y + MISSING_AT[1]], 16.0);
    }
    draw.text(
        &msg,
        [x + 103.0 - (mw / 2.0).floor(), y + 53.0],
        0xFFDD_EEFF,
        true,
    );
    if status == Status::SchematicErrored {
        let key = "create.schematicannon.status.schematicErroredCheckLogs";
        let logs = host.translate(key).unwrap_or_else(|| key.into());
        let at = [x + 103.0 - (mw / 2.0).floor(), y + 65.0];
        draw.text(&logs, at, 0xFFDD_EEFF, true);
    }
    if let Some(cannon) = crate::platform::Identifier::parse("create:schematicannon")
        .ok()
        .and_then(|i| host.item_key(&i))
    {
        draw.item(cannon, [x + 213.0, y + 141.0 - 48.0], 80.0);
    }
    // The buttons and the play, pause and stop indicators.
    let cursor = host.cursor();
    let state = get(data, 0);
    for (id, ix, lit) in [
        (PLAY, 75.0, (state == 2).then_some(36.0)),
        (PAUSE, 93.0, (state == 1).then_some(54.0)),
        (STOP, 111.0, (state == 0).then_some(72.0)),
    ] {
        let _ = id;
        let src = lit.unwrap_or(0.0);
        draw.sprite(
            WIDGETS,
            [src, 18.0, 18.0, 6.0],
            [x + ix, y + 79.0, 18.0, 6.0],
            None,
        );
    }
    for b in buttons() {
        let r = [x + b.at[0], y + b.at[1], 18.0, 18.0];
        let (active, green) = looks(&b, data);
        button(draw, r, b.icon, [active, green], inside(cursor, r));
    }
}

/// A press on the screen: the menu button pressed, if any; the client's own buttons act here.
pub(super) fn click_cannon(host: &dyn ClientHost, data: &[i32], at: [f32; 2]) -> Option<i32> {
    for b in buttons() {
        if !inside(at, [b.at[0], b.at[1], 18.0, 18.0]) {
            continue;
        }
        let (active, green) = looks(&b, data);
        if !active {
            return None;
        }
        host.play_local_sound(
            &crate::glue::items::gadget_gui::ui_sound("minecraft:ui.button.click", 1.0, 1.0),
            0,
        );
        return match b.id {
            SETTINGS_BUTTON => {
                SETTINGS.set(!SETTINGS.get());
                None
            }
            // A mode already chosen sends nothing (`if (replaceMode != mode)`).
            m if (MODE..MODE + 4).contains(&m) && green => None,
            id => Some(id),
        };
    }
    None
}

/// Where the missing item is drawn.
const MISSING_AT: [f32; 2] = [128.0, 49.0];

pub(super) fn over_missing(at: [f32; 2]) -> bool {
    inside(at, [MISSING_AT[0], MISSING_AT[1], 16.0, 16.0])
}

/// `FontHelper.Palette`s of `renderForeground` and `fillToolTip`.
const GRAY_AND_BLUE: [&str; 2] = ["gray", "blue"];
const ALL_GRAY: [&str; 2] = ["gray", "gray"];

/// `text` in `color`, for a tooltip.
fn tinted(text: Text, color: &str) -> (Text, u32) {
    let mut style = TextStyle::default();
    style.color = Some(color.into());
    (text.with_style(style), u32::MAX)
}

fn shots_per_gunpowder() -> i32 {
    config::told().schematicannon_shots_per_gunpowder
}

/// `getFuelLevelTooltip`, with `backup` gunpowder in its slot.
fn fuel_tooltip(data: &[i32], backup: u32) -> Vec<(Text, u32)> {
    let creative = get(data, 7) != 0;
    let fuel = get(data, 5);
    let percent = if creative {
        100
    } else {
        (i64::from(fuel) * 100 / i64::from(shots_per_gunpowder())) as i32
    };
    let level = vec![Text::literal(percent.to_string())];
    let level = Text::translate("create.gui.schematicannon.gunpowderLevel", level);
    let mut lines = vec![(level, u32::MAX)];
    if creative {
        let name = Text::translate("block.create.creative_crate", Vec::new());
        let name = Text::literal("(").append(name).append(Text::literal(")"));
        lines.push(tinted(name, "dark_purple"));
        return lines;
    }
    let shots = |key: &str, n: i32| {
        let key = format!("create.gui.schematicannon.{key}");
        let n = tinted(Text::literal(n.to_string()), "blue").0;
        tinted(Text::translate(key, vec![n]), "gray")
    };
    lines.push(shots("shotsRemaining", fuel));
    if backup > 0 {
        let all = fuel.saturating_add((backup as i32).saturating_mul(shots_per_gunpowder()));
        lines.push(shots("shotsRemainingWithBackup", all));
    }
    lines
}

/// The tooltips of the buttons (`handleTooltips`), the fuel bar, the empty slots and the list
/// printer (`renderForeground`).
pub(super) fn tooltip_cannon(
    host: &dyn ClientHost,
    data: &[i32],
    at: [f32; 2],
    lines: &mut Vec<(Text, u32)>,
) {
    let plain = |key: &str| (Text::translate(key, Vec::new()), u32::MAX);
    let cut = |key: &str, palette| {
        let text = host.translate(key).unwrap_or_default();
        crate::glue::items::tooltip::cut_colored(host, &text, 0, palette)
    };
    if inside(at, [36.0, 19.0, 47.0, 16.0]) {
        let backup = slot_stack(host, 4).map_or(0, |s| s.count());
        lines.extend(fuel_tooltip(data, backup));
        return;
    }
    if inside(at, [112.0, 19.0, 16.0, 16.0]) {
        lines.push(plain("create.gui.schematicannon.listPrinter"));
        return;
    }
    for b in buttons() {
        if !inside(at, [b.at[0], b.at[1], 18.0, 18.0]) {
            continue;
        }
        let option = match b.id {
            SETTINGS_BUTTON => {
                lines.push(plain("create.gui.schematicannon.showOptions"));
                return;
            }
            MODE => "dontReplaceSolid",
            id if id == MODE + 1 => "replaceWithSolid",
            id if id == MODE + 2 => "replaceWithAny",
            id if id == MODE + 3 => "replaceWithEmpty",
            SKIP_MISSING => "skipMissing",
            SKIP_BLOCK_ENTITIES => "skipBlockEntities",
            _ => return,
        };
        let key = format!("create.gui.schematicannon.option.{option}");
        let shift = host.modifiers().shift();
        lines.push(plain(&key));
        lines.push(crate::glue::items::tooltip::hold_shift(host, shift));
        if shift {
            let (key, color) = if looks(&b, data).1 {
                ("create.gui.schematicannon.optionEnabled", "dark_green")
            } else {
                ("create.gui.schematicannon.optionDisabled", "red")
            };
            lines.push(tinted(Text::translate(key, Vec::new()), color));
            let key = format!("create.gui.schematicannon.option.{option}.description");
            lines.extend(cut(&key, ALL_GRAY));
        }
        return;
    }
    let slots = [
        (0, [15.0, 65.0], "schematic"),
        (2, [134.0, 19.0], "listPrinter"),
        (4, [15.0, 19.0], "gunpowder"),
    ];
    for (slot, [x, y], key) in slots {
        if inside(at, [x, y, 16.0, 16.0]) && slot_stack(host, slot).is_none() {
            let key = format!("create.gui.schematicannon.slot.{key}");
            lines.extend(cut(&key, GRAY_AND_BLUE));
        }
    }
}

/// The cannon's server-side actions; Settings changes only the client screen.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CannonAction {
    Configure(CannonOption),
    Confirm,
}

impl CannonAction {
    pub(super) fn decode(id: i32) -> Option<Self> {
        let option = match id {
            PLAY => CannonOption::Set(Configure::Play),
            PAUSE => CannonOption::Set(Configure::Pause),
            STOP => CannonOption::Set(Configure::Stop),
            m if (MODE..MODE + 4).contains(&m) => {
                CannonOption::Set(Configure::Mode((m - MODE) as u8))
            }
            SKIP_MISSING => CannonOption::ToggleSkipMissing,
            SKIP_BLOCK_ENTITIES => CannonOption::ToggleBlockEntities,
            CONFIRM => return Some(Self::Confirm),
            _ => return None,
        };
        Some(Self::Configure(option))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CannonOption {
    Set(Configure),
    ToggleSkipMissing,
    ToggleBlockEntities,
}

impl CannonOption {
    /// `ConfigureSchematicannonPacket`: a toggle flips what `cannon` has.
    pub(super) fn configure(self, cannon: &Cannon) -> Configure {
        match self {
            Self::Set(option) => option,
            Self::ToggleSkipMissing => Configure::SkipMissing(!cannon.options.skip_missing),
            Self::ToggleBlockEntities => {
                Configure::ReplaceBlockEntities(!cannon.options.replace_block_entities)
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The schematic table

/// `SchematicTableMenu`: the input and output slots (as the hopper's first and last), the
/// player's inventory at (38, 107), under `SCHEMATIC_TABLE`.
pub(super) fn table_screen() -> MenuScreenLayout {
    MenuScreenLayout {
        width: 214.0,
        height: 197.0,
        slots: vec![
            Some(crate::platform::ScreenSlot {
                position: [21.0, 59.0],
                no_item_icon: None,
            }),
            Some(crate::platform::ScreenSlot {
                position: [166.0, 59.0],
                no_item_icon: None,
            }),
            None,
            None,
            None,
        ],
        inventory_y: 107.0,
        inventory_x: 38.0,
        own_labels: true,
        own_background: true,
        ..MenuScreenLayout::default()
    }
}

thread_local! {
    /// The schematic chosen in the list (`SelectionScrollInput`'s state).
    static CHOSEN: Cell<usize> = const { Cell::new(0) };
    /// Something is sent or lies finished: nothing is chosen (`schematicsArea.visible`).
    static BUSY: Cell<bool> = const { Cell::new(false) };
    /// The progress the server gave, and the bar's this tick and the one before
    /// (`progress`, `chasingProgress`, `lastChasingProgress`).
    static PROGRESS: Cell<[f32; 3]> = const { Cell::new([0.0; 3]) };
}

/// `SchematicTableScreen.containerTick`'s chase.
pub(super) fn table_tick() {
    let [to, bar, _] = PROGRESS.get();
    PROGRESS.set([to, bar + (to - bar) * 0.5, bar]);
}

/// The table's upload as its menu data has it (`isUploading`, `uploadingProgress`).
fn uploading(data: &[i32]) -> Option<f32> {
    let thousandths = get(data, 0).checked_sub(1).filter(|p| *p >= 0)?;
    Some(thousandths as f32 / 1000.0)
}

/// The table's screen (`SchematicTableScreen.renderBg` and its widgets): the list of the
/// client's schematics, the upload button and the progress (whole once the output holds one). Only
/// the client sending a file knows its name.
pub(super) fn draw_table(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    pos: Option<[i32; 3]>,
    data: &[i32],
    origin: [f32; 2],
) {
    let [x, y] = origin;
    let tr = |key: &str, fallback: &str| host.translate(key).unwrap_or_else(|| fallback.to_owned());
    draw.sprite(
        INVENTORY,
        [0.0, 0.0, 176.0, 108.0],
        [x + 30.0, y + 89.0, 176.0, 108.0],
        None,
    );
    let inventory = tr("container.inventory", "Inventory");
    draw.text(&inventory, [x + 38.0, y + 95.0], 0xFF40_4040, false);
    draw.sprite(
        "create:gui/schematics",
        [10.0, 139.0, 214.0, 85.0],
        [x, y, 214.0, 85.0],
        None,
    );
    let files = super::body::table_files(&host.instance_dir());
    let uploading = uploading(data);
    let finished = slot_filled(host, 1);
    let busy = uploading.is_some() || finished;
    BUSY.set(busy);
    PROGRESS.set(match uploading {
        _ if finished => [1.0; 3],
        Some(to) => [to, PROGRESS.get()[1], PROGRESS.get()[2]],
        None => [0.0; 3],
    });
    let title = if uploading.is_some() {
        tr("create.gui.schematicTable.uploading", "Uploading...")
    } else if finished {
        tr("create.gui.schematicTable.finished", "Upload Finished!")
    } else {
        tr("create.gui.schematicTable.title", "Schematic Table")
    };
    let tw = draw.text_width(&title);
    draw.text(
        &title,
        [x + ((214.0 - 8.0 - tw) / 2.0).floor(), y + 4.0],
        0xFF50_5050,
        false,
    );
    if files.is_empty() {
        let none = tr(
            "create.gui.schematicTable.noSchematics",
            "No Schematics Saved",
        );
        draw.text(&none, [x + 54.0, y + 26.0], 0xFFD3_D3D3, true);
    } else {
        let i = CHOSEN.get().min(files.len() - 1);
        let colour = if busy { 0xFFCC_DDFF } else { 0xFFFF_FFFF };
        let label = match uploading {
            Some(_) => super::upload::sending(pos).unwrap_or_default(),
            None if finished => String::new(),
            None => files[i].clone(),
        };
        draw.text(&label, [x + 51.0, y + 2.0 + 26.0], colour, true);
    }
    let [_, bar, last] = PROGRESS.get();
    let w = (84.0 * (last + (bar - last) * crate::glue::stock::keeper::partial_tick())).floor();
    draw.sprite(
        "create:gui/schematics",
        [10.0, 224.0, w, 16.0],
        [x + 70.0, y + 59.0, w, 16.0],
        None,
    );
    let cursor = host.cursor();
    for (at, icon) in [(UPLOAD, 0.0), (FOLDER, 32.0), (REFRESH, 48.0)] {
        let r = [x + at[0], y + at[1], at[2], at[3]];
        let active = !busy || at != UPLOAD;
        button(draw, r, [icon, 16.0], [active, false], inside(cursor, r));
    }
    if let Some(table) = crate::platform::Identifier::parse("create:schematic_table")
        .ok()
        .and_then(|i| host.item_key(&i))
    {
        draw.item(table, [x + 214.0, y + 85.0 - 40.0], 48.0);
    }
}

/// What slot `slot` of the open menu holds (`menu.getSlot(slot).getItem()`).
fn slot_stack(host: &dyn ClientHost, slot: usize) -> Option<ItemStack> {
    host.local_player()
        .and_then(|p| p.container_menu(host))
        .and_then(|m| m.slot(host, slot))
        .flatten()
}

fn slot_filled(host: &dyn ClientHost, slot: usize) -> bool {
    slot_stack(host, slot).is_some()
}

/// In the table's window the list (`schematicsArea`), and the buttons `confirmButton`, `folderButton` and `refreshButton`.
const LIST: [f32; 4] = [45.0, 23.0, 139.0, 18.0];
const UPLOAD: [f32; 4] = [44.0, 58.0, 18.0, 18.0];
const FOLDER: [f32; 4] = [20.0, 23.0, 18.0, 18.0];
const REFRESH: [f32; 4] = [206.0, 23.0, 18.0, 18.0];

/// A press on the table's screen. The upload button sends the chosen schematic, if the table can
/// take it; the folder button opens the schematics' folder; the refresh button goes back to the
/// first of the list, which always shows the folder as it is.
pub(super) fn click_table(
    host: &dyn ClientHost,
    pos: Option<[i32; 3]>,
    data: &[i32],
    at: [f32; 2],
) {
    let uploads = inside(at, UPLOAD);
    if uploads && (uploading(data).is_some() || slot_filled(host, 1)) {
        return;
    }
    if !uploads && !inside(at, FOLDER) && !inside(at, REFRESH) {
        return;
    }
    host.play_local_sound(
        &crate::glue::items::gadget_gui::ui_sound("minecraft:ui.button.click", 1.0, 1.0),
        0,
    );
    if inside(at, FOLDER) {
        let opened = super::body::table_folder(&host.instance_dir())
            .map_err(|e| e.to_string())
            .and_then(|folder| host.open_path(&folder).map_err(|e| format!("{e:?}")));
        if let Err(e) = opened {
            crate::create_log!("[create] the schematics' folder didn't open: {e}");
        }
        return;
    }
    if inside(at, REFRESH) {
        CHOSEN.set(0);
        return;
    }
    let mut files = super::body::table_files(&host.instance_dir());
    if slot_filled(host, 0) && !files.is_empty() {
        let i = CHOSEN.get().min(files.len() - 1);
        super::upload::ask(files.swap_remove(i), pos);
    }
}

/// The wheel over the list chooses the schematic (`SelectionScrollInput`).
pub(super) fn scroll_table(host: &dyn ClientHost, at: [f32; 2], wheel: f64, shift: bool) {
    if BUSY.get() || !inside(at, LIST) {
        return;
    }
    let n = super::body::table_files(&host.instance_dir()).len();
    if n == 0 {
        return;
    }
    let i = CHOSEN.get().min(n - 1) as i32;
    if let Some(next) = scroll(host, ScrollInput::options(n), i, wheel, shift) {
        CHOSEN.set(next as usize);
    }
}

/// The folder and refresh buttons' tooltips, and the list's: its title and the schematics, the
/// chosen one marked.
pub(super) fn tooltip_table(host: &dyn ClientHost, at: [f32; 2], lines: &mut Vec<(Text, u32)>) {
    for (button, key) in [(FOLDER, "open_folder"), (REFRESH, "refresh")] {
        if inside(at, button) {
            let key = format!("create.gui.schematicTable.{key}");
            lines.push((Text::translate(key, Vec::new()), u32::MAX));
        }
    }
    if BUSY.get() || !inside(at, LIST) {
        return;
    }
    let files = super::body::table_files(&host.instance_dir());
    if files.is_empty() {
        return;
    }
    let title = host
        .translate("create.gui.schematicTable.availableSchematics")
        .unwrap_or_default();
    let names: Vec<String> = files.iter().map(ToString::to_string).collect();
    let chosen = CHOSEN.get().min(files.len() - 1);
    let tip = selection_tooltip(host, title, &names, chosen);
    lines.extend(tip.into_iter().map(|l| (l, u32::MAX)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::schematicannon::Options;

    #[test]
    fn buttons_send_create_s_options() {
        let running = [2, 2, 0, 1];
        let options = |skip_missing, replace_block_entities| Options {
            skip_missing,
            replace_block_entities,
            ..Options::default()
        };
        let cannon = |skip, replace| Cannon::new([0; 3], options(skip, replace));
        let configure = |id, c: &Cannon| match CannonAction::decode(id) {
            Some(CannonAction::Configure(option)) => option.configure(c),
            action => panic!("expected a configuration option, got {action:?}"),
        };
        for (id, option) in [
            (PLAY, Configure::Play),
            (PAUSE, Configure::Pause),
            (STOP, Configure::Stop),
        ] {
            assert_eq!(configure(id, &cannon(false, true)), option);
        }
        for mode in 0..4_u8 {
            assert_eq!(
                configure(MODE + i32::from(mode), &cannon(false, true)),
                Configure::Mode(mode)
            );
        }
        assert_eq!(
            configure(SKIP_MISSING, &cannon(false, true)),
            Configure::SkipMissing(true)
        );
        assert_eq!(
            configure(SKIP_MISSING, &cannon(true, false)),
            Configure::SkipMissing(false)
        );
        assert_eq!(
            configure(SKIP_BLOCK_ENTITIES, &cannon(false, true)),
            Configure::ReplaceBlockEntities(false)
        );
        assert_eq!(
            configure(SKIP_BLOCK_ENTITIES, &cannon(true, false)),
            Configure::ReplaceBlockEntities(true)
        );
        assert_eq!(CannonAction::decode(CONFIRM), Some(CannonAction::Confirm));
        for id in [
            SETTINGS_BUTTON,
            i32::MIN,
            i32::MAX,
            MODE - 1,
            MODE + 4,
            CONFIRM + 1,
        ] {
            assert_eq!(CannonAction::decode(id), None);
        }
        let b = |id| Button {
            id,
            at: [0.0; 2],
            icon: [0.0; 2],
        };
        assert!(!looks(&b(PLAY), &running).0, "running: play is off");
        assert!(!looks(&b(STOP), &[0]).0, "stopped: stop is off");
    }
}
