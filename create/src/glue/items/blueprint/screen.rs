//! A section's screen (`BlueprintScreen` over `BlueprintMenu`): Create's panel with the nine
//! cells, the shown result and the second shown item, reset and confirm, the player's inventory
//! under it and the small plate beside it. The slots are the game's, clicked on the server
//! (`filters`).

use super::{CHANNEL, small_model};
use crate::glue::items::{filter_screen, filters};
use crate::glue::net;
use crate::platform::{
    ClientHost, DrawContext, EntityRef, Flow, Gui3dSubject, Gui3dView, Host, MenuContainer,
    MenuPart, MenuScreen, MenuScreenFrame, MenuScreenLayout, MenuScreenOpen, MenuTransferEvent,
    PlayerRef, RecipeTransferResult, Registrar, ScreenMouseButtonPressedPreEvent,
    ScreenMouseButtonReleasedPreEvent, ScreenSlot, ServerHost, SoundPlay, Text, text::TextStyle,
};
use create_engine::blueprint::{RESULT, SECOND, SLOTS};
use std::cell::Cell;
use std::sync::Arc;

/// `AllMenuTypes.CRAFTING_BLUEPRINT`.
pub(in crate::glue::items) const MENU: &str = "create:crafting_blueprint";

/// The first byte of the server's word on the result (`INFERRED_FROM_RECIPE`).
const INFERRED: u8 = 2;

pub(super) fn register(r: &mut dyn Registrar) {
    r.menu_part(MENU, Section);
    if let Err(e) = r.register_menu_screen(MENU, Arc::new(open_screen)) {
        crate::create_log!("[create] the {MENU} screen was refused: {e}");
    }
}

/// What the screen opens with.
pub(in crate::glue::items) fn opening(_e: EntityRef, inferred: bool) -> Vec<u8> {
    vec![u8::from(inferred)]
}

pub(in crate::glue::items) fn tell_inferred(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    inferred: bool,
) {
    net::send_to_player(host, player, CHANNEL, &[INFERRED, u8::from(inferred)]);
}

/// The menu's slots.
struct Section;

#[crate::platform::sunrise_part]
impl MenuPart for Section {
    fn menu_clicked(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::MenuClickedEvent<'_>,
    ) -> Flow {
        filters::menu_clicked(host, event)
    }

    fn menu_removed(
        &self,
        host: &mut dyn ServerHost,
        event: &mut crate::platform::MenuRemovedEvent<'_>,
    ) {
        filters::menu_removed(host, event);
    }

    /// The ghost slots give nothing up and take nothing: the server's clicks copy into them.
    fn menu_slot_rules(
        &self,
        _host: &dyn Host,
        event: &mut crate::platform::MenuSlotRulesEvent<'_>,
    ) {
        if event.menu == MENU && event.container == MenuContainer::Main {
            event.may_place = false;
            event.may_pickup = false;
        }
    }

    /// `BlueprintTransferHandler`: a recipe viewer's "+".
    fn menu_transfer(
        &self,
        host: &mut dyn ServerHost,
        event: &mut MenuTransferEvent<'_>,
    ) -> Option<RecipeTransferResult> {
        let player = crate::glue::player_of(&*host, event.player)?;
        Some(super::click::assign(
            host,
            player,
            event.recipe,
            event.dry_run,
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// The layout (`AllGuiTextures.BLUEPRINT`, `BlueprintMenu.addSlots`, the screen's `init`)

const BG: [f32; 4] = [0.0, 109.0, 179.0, 109.0];
const INVENTORY_SIZE: [f32; 2] = [176.0, 108.0];
/// `setWindowOffset(1, 0)`.
const OFFSET: [f32; 2] = [1.0, 0.0];
/// `addPlayerSlots(8, 131)`.
const INVENTORY: [f32; 2] = [8.0, 131.0];

fn window() -> [f32; 2] {
    [BG[2], BG[3] + 4.0 + INVENTORY_SIZE[1]]
}

fn slot_at(i: usize) -> [f32; 2] {
    match i {
        RESULT => [123.0, 40.0],
        SECOND => [135.0, 57.0],
        i => [29.0 + (i % 3) as f32 * 18.0, 21.0 + (i / 3) as f32 * 18.0],
    }
}

fn reset_button(c: [f32; 2]) -> [f32; 4] {
    [c[0] + BG[2] - 62.0, c[1] + BG[3] - 24.0, 18.0, 18.0]
}

fn confirm_button(c: [f32; 2]) -> [f32; 4] {
    [c[0] + BG[2] - 33.0, c[1] + BG[3] - 24.0, 18.0, 18.0]
}

fn inside(r: [f32; 4], p: [f32; 2]) -> bool {
    p[0] >= r[0] && p[0] < r[0] + r[2] && p[1] >= r[1] && p[1] < r[1] + r[3]
}

/// `GuiRenderBuilder.rotate(45, -45, 22.5)`: about z, then x, then y, as a row-major 3x4
/// transform.
fn plate_turn() -> [f32; 12] {
    let (sx, cx) = 45f32.to_radians().sin_cos();
    let (sy, cy) = (-45f32).to_radians().sin_cos();
    let (sz, cz) = 22.5f32.to_radians().sin_cos();
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        std::array::from_fn::<[f32; 3], 3, _>(|i| {
            std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())
        })
    };
    let m = mul(mul(rz, rx), ry);
    std::array::from_fn(|i| if i % 4 == 3 { 0.0 } else { m[i / 4][i % 4] })
}

// ---------------------------------------------------------------------------------------------
// The client

thread_local! {
    /// Whether the primary button is down, for the buttons' pressed look.
    static PRESSED: Cell<bool> = const { Cell::new(false) };
    /// Whether the result is the recipe's (`inferredIcon`).
    static FROM_RECIPE: Cell<bool> = const { Cell::new(false) };
}

fn tr(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

pub(super) fn server_message(data: &[u8]) {
    if let [INFERRED, inferred] = data {
        FROM_RECIPE.set(*inferred != 0);
    }
}

fn open_screen(_host: &dyn ClientHost, open: MenuScreenOpen<'_>) -> Option<MenuScreen> {
    FROM_RECIPE.set(open.extra.first() == Some(&1));
    let w = window();
    // A centred screen is moved by its offset when it grows twice as much.
    let layout = MenuScreenLayout {
        width: w[0] - 2.0 * OFFSET[0],
        height: w[1] - 2.0 * OFFSET[1],
        slots: (0..SLOTS)
            .map(|i| {
                Some(ScreenSlot {
                    position: slot_at(i),
                    no_item_icon: None,
                })
            })
            .collect(),
        inventory_x: INVENTORY[0],
        inventory_y: INVENTORY[1],
        own_labels: true,
        own_background: true,
        ..Default::default()
    };
    Some(
        MenuScreen::new(layout)
            .with_draw(screen_draw)
            .with_click(screen_click)
            .with_tooltip(screen_tooltip),
    )
}

/// `BlueprintScreen.renderBg` and the buttons.
fn screen_draw(host: &dyn ClientHost, frame: MenuScreenFrame<'_>, draw: &mut dyn DrawContext) {
    let mouse = frame.pointer.map(|p| p as f32);
    let c = frame.origin;
    let p = [
        c[0] - OFFSET[0] + ((window()[0] - INVENTORY_SIZE[0]) / 2.0).floor(),
        c[1] + BG[3] + 4.0,
    ];
    draw.sprite(
        "create:gui/player_inventory",
        [0.0, 0.0, INVENTORY_SIZE[0], INVENTORY_SIZE[1]],
        [p[0], p[1], INVENTORY_SIZE[0], INVENTORY_SIZE[1]],
        None,
    );
    let inventory = tr(host, "container.inventory");
    draw.text(&inventory, [p[0] + 8.0, p[1] + 6.0], 0xFF40_4040, false);
    draw.sprite(
        "create:gui/curiosities_2",
        BG,
        [c[0], c[1], BG[2], BG[3]],
        None,
    );
    let title = tr(host, "item.create.crafting_blueprint");
    draw.text(&title, [c[0] + 15.0, c[1] + 4.0], 0xFFFF_FFFF, false);
    if let Some(model) = small_model() {
        // The builder draws the model's corner at (width + 20, height - 32), a block below it.
        let at = [c[0] + BG[2] + 20.0, c[1] + BG[3] - 32.0];
        let turn = plate_turn();
        let centre: [f32; 2] = std::array::from_fn(|i| {
            let row = &turn[i * 4..i * 4 + 3];
            row.iter().sum::<f32>() * 0.5 * 40.0
        });
        let view = Gui3dView::new([at[0] + centre[0], at[1] - centre[1]], 40.0, turn);
        let _ = draw.model_3d(Gui3dSubject::Model(model), view);
    }
    for (r, icon) in [
        (reset_button(c), [16.0, 0.0]),
        (confirm_button(c), [0.0, 16.0]),
    ] {
        let u = match (inside(r, mouse), PRESSED.get()) {
            (true, true) => 36.0,
            (true, false) => 18.0,
            _ => 0.0,
        };
        draw.sprite("create:gui/widgets", [u, 0.0, 18.0, 18.0], r, None);
        draw.sprite(
            "create:gui/icons",
            [icon[0], icon[1], 16.0, 16.0],
            [r[0] + 1.0, r[1] + 1.0, 16.0, 16.0],
            None,
        );
    }
}

fn screen_click(host: &dyn ClientHost, frame: MenuScreenFrame<'_>, right: bool) -> Option<i32> {
    if right {
        return None;
    }
    let reset = inside(reset_button([0.0, 0.0]), frame.at);
    if !reset && !inside(confirm_button([0.0, 0.0]), frame.at) {
        return None;
    }
    let click = SoundPlay::ui("minecraft:ui.button.click").with_volume(0.25);
    host.play_local_sound(&click, 0);
    if reset {
        filter_screen::clear_later();
    } else {
        filter_screen::close_later();
    }
    Some(0)
}

/// `addToTooltip`: what a slot is for. Its hint shows on an empty one, or in its place whose the
/// result is; Create's shows both hints on every slot, as it asks for an empty one's always.
fn tooltip_keys(slot: usize, filled: bool, inferred: bool) -> (&'static str, Option<&'static str>) {
    match slot {
        RESULT => (
            "display_slot",
            filled.then_some(if inferred {
                "inferred"
            } else {
                "manually_assigned"
            }),
        ),
        SECOND => ("secondary_display_slot", (!filled).then_some("optional")),
        _ => ("crafting_slot", (!filled).then_some("filter_items_viable")),
    }
}

fn screen_tooltip(
    host: &dyn ClientHost,
    _frame: MenuScreenFrame<'_>,
    slot: Option<u32>,
    out: &mut Vec<(Text, u32)>,
) {
    let Some(i) = slot.map(|s| s as usize).filter(|i| *i < SLOTS) else {
        return;
    };
    let Some(menu) = host.local_player().and_then(|p| p.container_menu(host)) else {
        return;
    };
    if menu.carried(host).flatten().is_some() {
        return;
    }
    let filled = menu.slot(host, i).flatten().is_some();
    let (what, hint) = tooltip_keys(i, filled, FROM_RECIPE.get());
    let mut line = |key: &str, color: &str| {
        let mut style = TextStyle::default();
        style.color = Some(color.to_owned());
        let text = Text::translate(format!("create.crafting_blueprint.{key}"), Vec::new());
        out.push((text.with_style(style), 0xFFFF_FFFF));
    };
    line(what, "gold");
    if let Some(hint) = hint {
        line(hint, "gray");
    }
}

pub(in crate::glue::items) fn screen_mouse_pressed(
    _host: &dyn ClientHost,
    event: &mut ScreenMouseButtonPressedPreEvent<'_>,
) -> Flow {
    if event.screen.menu == Some(MENU) {
        PRESSED.set(event.button == 0);
    }
    Flow::Continue
}

pub(in crate::glue::items) fn screen_mouse_released(
    _host: &dyn ClientHost,
    event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
) -> Flow {
    if event.screen.menu == Some(MENU) {
        PRESSED.set(false);
    }
    Flow::Continue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slots_lie_on_the_panel() {
        // `BlueprintMenu.addSlots`.
        assert_eq!(slot_at(0), [29.0, 21.0]);
        assert_eq!(slot_at(5), [65.0, 39.0]);
        assert_eq!(slot_at(8), [65.0, 57.0]);
        assert_eq!(slot_at(9), [123.0, 40.0]);
        assert_eq!(slot_at(10), [135.0, 57.0]);
    }

    #[test]
    fn a_slot_says_what_it_is_for() {
        let hint = |slot, filled, inferred| tooltip_keys(slot, filled, inferred).1;
        assert_eq!(hint(0, false, false), Some("filter_items_viable"));
        assert_eq!(hint(0, true, false), None);
        assert_eq!(hint(RESULT, true, true), Some("inferred"));
        assert_eq!(hint(RESULT, true, false), Some("manually_assigned"));
        assert_eq!(hint(RESULT, false, true), None);
        assert_eq!(hint(SECOND, false, false), Some("optional"));
    }
}
