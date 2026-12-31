//! A player's hands on Create's blocks: value boxes and Create 6's value settings boards
//! (`ValueSettingsInputHandler`, `ValueSettingsClient`, `ValueSettingsScreen`), scrolling a
//! value with the mouse wheel (`ScrollValueBehaviour`), hand cranks and valve handles turned by
//! hand, the HUD tips over the hotbar and the goggles' tooltip (`GoggleOverlayRenderer`), and
//! Create's `/create_debug speed` command.
//!
//! The server owns every value: a client's scroll, board pick or short click goes to it on
//! `create:scroll` / `create:value_settings` (checked there: the player's own level, the block
//! within reach, not in adventure or spectator), and the setting comes back on `create:value`,
//! which the client's value box and board show.
//!
//! The goggles' tooltip is drawn as `RemovedGuiUtils.drawHoveringText` draws it (its gradient
//! box in the overlay's colours, faded in, each line's parts in their own colours), and the
//! board with `ValueSettingsScreen`'s sprites (`create:gui/value_settings`, its icons from
//! `create:gui/icons`).

pub(crate) mod addon_filters;
pub(crate) mod addon_helpers;
pub(crate) mod addon_settings;
mod board;
mod commands;
mod crank;
mod filter_slots;
mod ghost;
pub(crate) mod helpers;
mod hover;
mod hud;
mod item_use_overrides;
mod placement;
/// The value channels and the value box rules, for the subsystems whose blocks have one.
pub(crate) mod value_text;
pub(crate) mod values;

pub(crate) use board::{
    forget as forget_value, is_open as board_open, retain as retain_values,
    seen_of as value_seen_of,
};
pub(crate) use filter_slots::{CLICK_TO_REPLACE, CLICK_TO_SET};
pub(crate) use hover::begin_tick;
pub(in crate::glue) use hud::overlay_box;
#[cfg(test)]
pub(in crate::glue) use hud::tests::{TestClient, block_target, tells};
pub(crate) use hud::{block_name, tooltip_box};

use super::subsystem::Subsystem;
use crate::glue::subsystem::CommandCall;
use crate::platform::{
    ClientHost, Flow, HostSide, MouseScrollingEvent, PlayerRef, Registrar, RegistrationContext,
    RenderGuiPostEvent, RightClickBlockEvent, ServerHost,
};
use values::VALUE;

pub struct Interaction;

/// Whether the client's player holds the wrench in the main hand.
pub(crate) fn wrench_in_hand(host: &dyn ClientHost) -> bool {
    host.local_player()
        .is_some_and(|p| board::holds_wrench(host, p))
}

/// A placement helper's target and the properties its transform sets on the held block's
/// default state (`PlacementOffset.withTransform`), for the ghost.
pub(crate) type HelperTarget = ([i32; 3], Vec<(&'static str, String)>);

/// The copycat placement ghost's world pipeline (`ghost.rs`).
pub(crate) fn register_pipelines(event: &mut crate::platform::RegisterRenderPipelinesEvent<'_>) {
    ghost::register(event);
}

impl Subsystem for Interaction {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        crank::register(r);
        helpers::register(r);
    }

    fn client_reset(&self) {
        board::reset();
        placement::reset();
        hover::reset();
    }

    fn world_closed(&self) {
        placement::world_closed();
    }

    /// The placement helpers' targets, for their indicator.
    fn player_tick(&self, host: HostSide, event: &mut crate::platform::PlayerTickPostEvent) {
        if let HostSide::Server(host) = host {
            placement::player_tick(host, event.player);
        }
    }

    /// `ValueSettingsInputHandler.onBlockActivated`, then `ItemUseOverrides` and
    /// `ValveHandleBlock.onBlockActivated`, on both sides: a click on the crank or the analog
    /// lever is the block's own use whatever the hand holds but the wrench, and a valve
    /// handle's click is its own.
    fn right_click_block(&self, host: HostSide, event: &mut RightClickBlockEvent<'_>) -> Flow {
        match host {
            HostSide::Server(host) => {
                if values::right_click(host, event) == Flow::Cancel {
                    return Flow::Cancel;
                }
                if filter_slots::taken(host, event.click) {
                    *event.cancellation_result = crate::platform::InteractionResult::Success;
                    return Flow::Cancel;
                }
                item_use_overrides::right_click(host, event)
            }
            HostSide::Client(host) => {
                if board::right_click(host, event) == Flow::Cancel {
                    return Flow::Cancel;
                }
                if filter_slots::client_hit(&*host, event.click)
                    || placement::takes_click(&*host, event.click)
                {
                    *event.cancellation_result = crate::platform::InteractionResult::Success;
                    return Flow::Cancel;
                }
                item_use_overrides::right_click_client(host, event)
            }
        }
    }

    fn client_message(
        &self,
        host: &mut dyn ServerHost,
        player: PlayerRef,
        channel: &str,
        data: &[u8],
    ) -> bool {
        match channel {
            values::VALUE_SETTINGS => values::value_settings_from_client(host, player, data),
            values::VALUE_SETTINGS_OF => {
                values::value_settings_of_from_client(host, player, data);
            }
            hover::CHANNEL => hover::from_client(host, player, data),
            _ => return false,
        }
        true
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        match channel {
            VALUE => board::values_from_server(&*host, data),
            values::VALUE_OF => board::values_of_from_server(&*host, data),
            placement::CHANNEL => placement::from_server(data),
            hover::CHANNEL => hover::from_server(data),
            _ => return false,
        }
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        board::tick(host);
        value_text::tick(host);
        placement::tick();
        hover::tick(host);
    }

    /// The block looked at is drawn each frame while it shows its value box's number.
    fn animated(
        &self,
        _block: create_engine::Block,
        pos: [i32; 3],
        _entity: crate::platform::BlockEntityDataView<'_>,
    ) -> bool {
        value_text::animated(pos)
    }

    fn compute_camera_angles(
        &self,
        _host: &dyn ClientHost,
        event: &mut crate::platform::ComputeCameraAnglesEvent,
    ) {
        board::camera_angles(event);
    }

    /// The use key is taken while a value box's press or board is held.
    fn interaction_key(
        &self,
        _host: &mut dyn ClientHost,
        event: &mut crate::platform::InteractionKeyMappingTriggeredEvent,
    ) -> Flow {
        board::interaction_key(event)
    }

    fn mouse_scrolling(&self, host: &mut dyn ClientHost, event: &mut MouseScrollingEvent) -> Flow {
        board::wheel(host, event.accumulated[1])
    }

    /// The board when one is open, else the value tip and the goggles' tooltip.
    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        if board::draw(host, event.draw) {
            return;
        }
        // F1 hides the crosshair and the tip as well (`ValueSettingsClient.render`).
        if crate::glue::overlay::hud_hidden(host) {
            return;
        }
        // `PlacementClient.onRenderCrosshairOverlay`, with the crosshair.
        placement::draw(host, event.draw);
        hud::value_tip(host, event.draw);
        hud::goggle_overlay(host, event.draw);
    }

    /// The highlighted value box's outline and the placement helper's ghost.
    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    ) {
        hud::value_box_outline(host, event);
        value_text::chassis_ranges(host, event);
        value_text::addon_values(host, event);
        placement::draw_ghost(host, event);
    }

    /// The highlighted value box's white lines.
    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
    ) {
        hud::prepare_render_buffers(host, event);
    }

    fn register_commands(
        &self,
        _host: &mut dyn ServerHost,
        commands: &mut Vec<crate::platform::Command>,
    ) {
        commands::register(commands);
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        commands::run(host, event)
    }
}
