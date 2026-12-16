//! `/create debuginfo` (`DebugInfoCommand`, `DebugInformation`, `ServerDebugInfoPacket`): the
//! server sends the player who asks its report on `create:debuginfo`; the client puts its own
//! report above it and shows a chat line that copies the whole text when it is clicked.
//!
//! Create's client puts the text on the clipboard itself as the message comes. Here it doesn't, on
//! purpose: any server can send the message, asked or not, and only the player should change their
//! clipboard. A new report takes the place of the one before it in the chat.
//!
//! Create also reports the client's graphics, the operating system, memory, CPU and graphics
//! cards. The API names no graphics adapter, renderer or graphics mode, so the Graphics section
//! is left out; the System Information section has the OS family, plus `Architecture` and
//! `Threads`, which are the port's additions from `std`. `Memory`, `Total Memory` and `CPU` are
//! left out.

use super::net;
use super::subsystem::{CommandCall, Subsystem};
use crate::platform::text::{TextClick, TextHover, TextStyle};
use crate::platform::wire::{Reader, Writer};
use crate::platform::{
    ClientHost, Command, CommandSource, Flow, Host, PlayerRef, ServerHost, Text,
};
use create_engine::debug_info as di;

pub struct DebugInfo;

impl Subsystem for DebugInfo {
    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        commands.push(Command::new("create debuginfo"));
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        if event.command.literals != ["create", "debuginfo"] {
            return Flow::Continue;
        }
        let Some(player) = player_of(event.source) else {
            let _ = host
                .commands()
                .failure(Text::translate("permissions.requires.player", Vec::new()));
            return Flow::Cancel;
        };
        let _ = player.tell(
            host,
            Text::translate("create.command.debuginfo.sending", Vec::new()),
        );
        let server = report(host).render("Server");
        net::send_to_player(host, player, di::CHANNEL, &encode(&server));
        Flow::Cancel
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        if channel != di::CHANNEL {
            return false;
        }
        if let Some(server) = decode(data) {
            match di::client_and_server(&report(&*host), &server) {
                Some(text) => show(host, &server, text),
                None => crate::create_log!("[create] a debug report over the limit was left out"),
            }
        }
        true
    }
}

/// The chat's line for the latest report.
const LINE: &str = "debuginfo";

/// The report in the chat: while the mouse is on it the first lines of the server's, which the player
/// doesn't know yet, and all of both to the clipboard on a click.
fn show(host: &mut dyn ClientHost, server: &str, text: String) {
    let mut style = TextStyle::default();
    style.color = Some("#A3DF55".to_owned());
    let preview = Text::literal(di::preview(server));
    style.hover = Some(TextHover::Text(Box::new(preview)));
    style.click = Some(TextClick::CopyToClipboard(text));
    let copy = Text::translate("chat.copy.click", Vec::new());
    let copy = Text::translate("chat.square_brackets", vec![copy]).with_style(style);
    host.chat_remove_tagged(LINE);
    let line = Text::literal("Debug information: ").append(copy);
    if let Err(e) = host.chat_line_tagged(LINE, line) {
        crate::create_log!("[create] the debug report can't be shown: {e}");
    }
}

/// `DebugInfoCommand`: a player runs the command and gets the answer.
fn player_of(source: &CommandSource) -> Option<PlayerRef> {
    match source {
        CommandSource::Player { player, .. } => Some(*player),
        _ => None,
    }
}

/// `DebugInformation`'s sections: the versions and the packages the game lists.
fn report(host: &dyn Host) -> di::Report {
    let mut report = di::Report::new();
    let mods = host.mods();
    report.section("Create");
    if let Some(create) = mods.get("create") {
        report.put("Mod Version", create.version());
    }
    // Create's build asks git; released source has no `.git`, so the build passes the commit in.
    report.put(
        "Mod Git Commit",
        option_env!("CREATE_GIT_COMMIT").unwrap_or("unknown"),
    );
    report.put("Minecraft Version", host.game_version());
    report.put("Sunrise Version", host.sunrise_version());
    system_information(&mut report);
    report.other_mods(mods.iter().map(|p| {
        (
            p.id(),
            mods.display_name(p.id()).unwrap_or(p.id()),
            p.version(),
        )
    }));
    report
}

/// `DebugInformation`'s System Information section, with the facts `std` gives: the OS family,
/// the architecture and how many threads run in parallel.
fn system_information(report: &mut di::Report) {
    report.section("System Information");
    report.put("Operating System", std::env::consts::OS);
    report.put("Architecture", std::env::consts::ARCH);
    report.put(
        "Threads",
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .to_string(),
    );
}

fn encode(text: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.put_str(text);
    w.into_bytes()
}

fn decode(data: &[u8]) -> Option<String> {
    let mut r = Reader::new(data);
    let text: String = r.take().ok()?;
    r.rest().is_empty().then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::TextFormError;
    use crate::platform::prelude::*;
    use crate::platform::text::TextContent;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Client {
        chat: Vec<(String, Text)>,
        clipboard: RefCell<Option<String>>,
    }

    crate::platform::__mod_api_impl_host_areas!(Client, except(config));
    crate::platform::__mod_api_impl_client_host_areas!(Client, except(client_input, network));
    impl Host for Client {}
    impl ClientHost for Client {}
    impl ConfigHost for Client {
        fn game_version(&self) -> &'static str {
            "game"
        }
        fn sunrise_version(&self) -> &'static str {
            "sunrise"
        }
    }
    impl ClientInputClientHost for Client {
        fn set_clipboard_text(&self, text: &str) -> bool {
            self.clipboard.replace(Some(text.to_owned()));
            true
        }
    }
    impl NetworkClientHost for Client {
        fn chat_line(&mut self, line: Text) -> Result<(), TextFormError> {
            self.chat.push((String::new(), line));
            Ok(())
        }
        fn chat_line_tagged(&mut self, tag: &str, line: Text) -> Result<(), TextFormError> {
            self.chat.push((tag.to_owned(), line));
            Ok(())
        }
        fn chat_remove_tagged(&mut self, tag: &str) -> usize {
            let before = self.chat.len();
            self.chat.retain(|(t, _)| t != tag);
            before - self.chat.len()
        }
    }

    /// Any server can send a report, as often as it likes.
    #[test]
    fn a_report_waits_in_one_chat_line_for_a_click() {
        let mut client = Client::default();
        let mut send = |text: &str| {
            assert!(DebugInfo.server_message(&mut client, di::CHANNEL, &encode(text)));
        };
        for n in 0..1000 {
            send(&format!("report {n}"));
        }
        send(&"x".repeat(900_000));
        assert_eq!(*client.clipboard.borrow(), None);
        let [(_, line)] = &client.chat[..] else {
            panic!("{} lines", client.chat.len());
        };
        let copy = &line.children[0].style;
        let Some(TextClick::CopyToClipboard(text)) = &copy.click else {
            panic!("{copy:?}");
        };
        assert!(text.contains("Client Info") && text.ends_with("report 999"));
        let Some(TextHover::Text(shown)) = &copy.hover else {
            panic!("{copy:?}");
        };
        assert_eq!(shown.content, TextContent::Literal("report 999".to_owned()));
    }

    #[test]
    fn the_server_report_round_trips() {
        let text = "<details>\n<summary>Server Info</summary>\n\n```\nCreate:\n\tMod Version: 6.0.11-0.1.0\n```\n\n</details>\n";
        assert_eq!(decode(&encode(text)).as_deref(), Some(text));
    }

    #[test]
    fn a_trailing_byte_is_not_a_report() {
        assert_eq!(decode(b"\x05hello!"), None);
    }

    #[test]
    fn the_system_section_names_what_std_gives() {
        let mut report = di::Report::new();
        system_information(&mut report);
        let system = report
            .sections
            .iter()
            .find(|s| s.name == "System Information")
            .expect("a System Information section");
        let names: Vec<&str> = system.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Operating System", "Architecture", "Threads"]);
    }
}
