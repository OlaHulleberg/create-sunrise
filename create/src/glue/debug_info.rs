//! `/create debuginfo` (`DebugInfoCommand`, `ServerDebugInfoPacket`): the server tells the player
//! it is collecting, then sends its sections; the client adds its own, puts the whole text on the
//! clipboard and says so in chat. The report is the engine's `debug_info`.

use super::subsystem::{CommandCall, Subsystem};
use crate::platform::{
    ClientHost, Command, CommandSource, Flow, Host, ServerHost, Text, TextStyle,
};
use create_engine::debug_info::{self, Environment, Section};
use create_engine::display::dye_colors;
use create_engine::dye::DyeColor;

const CHANNEL: &str = "create:debug_info";

pub struct DebugInfo;

/// The sections `DebugInformation` registers for both sides, read from this side's host.
fn host_sections(host: &dyn Host) -> Vec<Section> {
    let mods = host.mods();
    let other_mods: Vec<(String, String)> = mods
        .iter()
        .filter(|m| m.id() != "create")
        .map(|m| {
            let name = mods.display_name(m.id()).unwrap_or(m.id());
            (name.to_owned(), m.version().to_owned())
        })
        .collect();
    debug_info::sections(&Environment {
        mod_version: env!("CARGO_PKG_VERSION"),
        game_version: host.game_version(),
        sunrise_version: host.sunrise_version(),
        operating_system: &format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
        other_mods: &other_mods,
    })
}

impl Subsystem for DebugInfo {
    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        // `AllCommands.register`: `/create` and its `/c` shortcut.
        commands.push(Command::new("create debuginfo"));
        commands.push(Command::new("c debuginfo"));
    }

    /// `DebugInfoCommand`.
    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let words = &event.command.literals;
        if *words != ["create", "debuginfo"] && *words != ["c", "debuginfo"] {
            return Flow::Continue;
        }
        let CommandSource::Player { player, .. } = event.source else {
            return Flow::Continue;
        };
        let player = *player;
        let _ = player.tell(
            &mut *host,
            Text::translate("create.command.debuginfo.sending", Vec::new()),
        );
        let server = debug_info::print("Server", &host_sections(&*host));
        super::net::send_to_player(host, player, CHANNEL, server.as_bytes());
        Flow::Cancel
    }

    /// `ServerDebugInfoPacket.handle`.
    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != CHANNEL {
            return false;
        }
        let Ok(server) = std::str::from_utf8(data) else {
            return true;
        };
        let client = debug_info::print("Client", &host_sections(&*host));
        host.set_clipboard_text(&format!("{client}\n\n{server}"));
        let mut style = TextStyle::default();
        style.color = Some(format!("#{:06X}", dye_colors(DyeColor::Lime).0));
        let _ = host.chat_line(
            Text::translate("create.command.debuginfo.saved_to_clipboard", Vec::new())
                .with_style(style),
        );
        true
    }
}
