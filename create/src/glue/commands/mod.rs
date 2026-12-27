//! Create's commands (`AllCommands`): `/create ...` and the same under `/c`, `util` also as `u`.
//! `debuginfo` is `debug_info`'s and `util camera` `contraptions::seated_view`'s.

mod angle;
mod coupling;
mod highlight;
mod level;
mod passenger;
mod trains;

use super::net;
use super::server::ServerLevel;
use super::settings_screen::{OVERLAY, Order};
use super::subsystem::{CommandCall, Subsystem};
use crate::platform::{
    ChoiceArgument, ClientHost, Command, CommandArgumentError, CommandArgumentKind,
    CommandArgumentType, CommandArgumentValue, CommandInvocation, EntityRef, Flow, PlayerRef,
    PrepareRenderBuffersEvent, Registrar, RegistrationContext, ServerHost,
    SubmitCustomGeometryEvent, Suggestion, SuggestionRequest, Text,
};
use create_engine::camera_angle::Mode;
use create_engine::trains::report;

pub struct Commands;

/// What a command answers: its result, or the error it stops with.
type Answer = Result<i32, Box<Text>>;

/// A word of a command with capitals, which a usage's own words can't have.
struct Word(&'static str);

impl CommandArgumentType for Word {
    fn kind(&self) -> CommandArgumentKind {
        CommandArgumentKind::Word
    }

    fn parse(&self, input: &str) -> Result<String, CommandArgumentError> {
        if input == self.0 {
            return Ok(input.to_owned());
        }
        Err(CommandArgumentError::new(translated(
            "command.unknown.argument",
        )))
    }

    fn suggest(&self, request: &SuggestionRequest) -> Vec<Suggestion> {
        let typed = request.prefix.to_lowercase();
        if self.0.to_lowercase().starts_with(&typed) {
            vec![request.suggest(self.0)]
        } else {
            Vec::new()
        }
    }
}

/// `UuidArgument`.
struct Uuid;

impl CommandArgumentType for Uuid {
    fn kind(&self) -> CommandArgumentKind {
        CommandArgumentKind::Word
    }

    fn parse(&self, input: &str) -> Result<String, CommandArgumentError> {
        report::parse_uuid(input)
            .map(report::uuid_text)
            .ok_or_else(|| CommandArgumentError::new(translated("argument.uuid.invalid")))
    }

    fn suggest(&self, _: &SuggestionRequest) -> Vec<Suggestion> {
        Vec::new()
    }
}

/// The commands by what follows `/create`, with the permission level each needs.
const USAGES: &[(&str, u8)] = &[
    ("trains", 2),
    ("highlight [pos:block_pos] [players:players]", 0),
    (
        "passenger <rider:entity> <vehicle:entity> [seat_index:integer(0,)]",
        2,
    ),
    ("coupling add <cart1:entity> <cart2:entity>", 2),
    ("coupling add <carts:entities>", 2),
    ("coupling remove <cart1:entity> <cart2:entity>", 2),
    ("coupling <all:create:remove_all> <cart:entity>", 2),
    ("clone", 2),
    (
        "clone <begin:block_pos> <end:block_pos> <destination:block_pos> [skip:create:skip_blocks]",
        2,
    ),
    ("train remove <train:create:uuid>", 2),
    ("train tp <train:create:uuid>", 2),
    ("glue <from:block_pos> <to:block_pos>", 2),
    ("overlay", 0),
    ("overlay reset", 0),
];

/// Those under `util` and `u`.
const UTILITIES: &[&str] = &[
    "<replace:create:replace_in_command_blocks> <begin:block_pos> <end:block_pos> <to_replace:string> <replace_with:string>",
    "angle <players:players> yaw <degrees:number>",
    "angle <players:players> pitch <degrees:number>",
    "angle <players:players> mode <mode:create:camera_mode> [speed:number]",
];

impl Subsystem for Commands {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        r.register_command_argument("remove_all", Word("removeAll"));
        r.register_command_argument("skip_blocks", Word("skipBlocks"));
        r.register_command_argument("replace_in_command_blocks", Word("replaceInCommandBlocks"));
        r.register_command_argument("camera_mode", ChoiceArgument::new(Mode::NAMES));
        r.register_command_argument("uuid", Uuid);
    }

    fn register_commands(&self, _host: &mut dyn ServerHost, commands: &mut Vec<Command>) {
        for root in ["create", "c"] {
            for (usage, level) in USAGES {
                commands.push(Command::op(&format!("{root} {usage}"), *level));
            }
            for util in ["util", "u"] {
                for usage in UTILITIES {
                    commands.push(Command::op(&format!("{root} {util} {usage}"), 2));
                }
            }
        }
    }

    fn run_mod_command(&self, host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
        let Some(answer) = run(host, event.command) else {
            return Flow::Continue;
        };
        event.answer = answer;
        Flow::Cancel
    }

    fn server_message(&self, host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
        match channel {
            highlight::CHANNEL => highlight::received(host, data),
            angle::CHANNEL => angle::received(host, data),
            _ => return false,
        }
        true
    }

    fn client_tick(&self, host: &mut dyn ClientHost) {
        highlight::client_tick(host);
        angle::client_tick();
    }

    fn client_reset(&self) {
        highlight::client_reset();
        angle::client_reset();
    }

    fn render_frame(&self, host: &mut dyn ClientHost, partial: f32) {
        angle::frame(host, partial);
    }

    fn submit_custom_geometry(
        &self,
        host: &dyn ClientHost,
        event: &mut SubmitCustomGeometryEvent<'_>,
    ) {
        highlight::render(host, event);
    }

    fn prepare_render_buffers(
        &self,
        host: &dyn ClientHost,
        event: &mut PrepareRenderBuffersEvent<'_>,
    ) {
        highlight::prepare_render_buffers(host, event);
    }
}

/// None for a command of another subsystem.
fn run(host: &mut dyn ServerHost, call: &CommandInvocation) -> Option<Answer> {
    let words: Vec<&str> = call.literals.iter().map(String::as_str).collect();
    let words = match words[..] {
        ["create" | "c", ref words @ ..] => words,
        _ => return None,
    };
    Some(match words {
        ["trains"] => trains::report(host, call),
        ["train", "remove"] => trains::remove(host, call),
        ["train", "tp"] => trains::teleport(host, call),
        ["highlight"] => highlight::run(host, call),
        ["passenger"] => passenger::run(host, call),
        ["coupling", "add"] => coupling::add(host, call),
        ["coupling", "remove"] => coupling::remove(host, call),
        ["coupling"] => coupling::remove_all(host, call),
        ["clone"] => level::clone(host, call),
        ["glue"] => level::glue(host, call),
        ["overlay"] => overlay(host, call, Order::Open),
        ["overlay", "reset"] => overlay(host, call, Order::Reset),
        ["util" | "u"] => level::replace_in_command_blocks(host, call),
        ["util" | "u", "angle", what] => angle::run(host, call, what),
        _ => return None,
    })
}

/// `OverlayConfigCommand`.
fn overlay(host: &mut dyn ServerHost, call: &CommandInvocation, order: Order) -> Answer {
    let player = player(call)?;
    net::send_to_player(host, player, OVERLAY, &[order as u8]);
    if order == Order::Reset {
        tell(
            host,
            Text::literal("Create Goggle Overlay has been reset to default position"),
        );
    }
    Ok(1)
}

// ---------------------------------------------------------------------------------------------
// What the commands share

fn translated(key: &str) -> Text {
    Text::translate(key, Vec::new())
}

fn error<T>(key: &str) -> Result<T, Box<Text>> {
    Err(Box::new(translated(key)))
}

/// An argument that isn't there, or no longer is what it was when it was read.
fn gone<T>() -> Result<T, Box<Text>> {
    error("command.failed")
}

/// `sendSuccess(.., true)`.
fn say(host: &mut dyn ServerHost, line: impl Into<String>) {
    tell(host, Text::literal(line.into()));
}

fn tell(host: &mut dyn ServerHost, line: Text) {
    let _ = host.commands().feedback(line, true);
}

/// `sendFailure` and a result of 0.
fn fail(host: &mut dyn ServerHost, line: Text) -> Answer {
    let _ = host.commands().failure(line);
    Ok(0)
}

/// `getPlayerOrException`.
fn player(call: &CommandInvocation) -> Result<PlayerRef, Box<Text>> {
    call.player()
        .map_or_else(|| error("permissions.requires.player"), Ok)
}

fn entity(call: &CommandInvocation, name: &str) -> Result<EntityRef, Box<Text>> {
    match call.argument(name) {
        Some(CommandArgumentValue::Entity(e)) => Ok(*e),
        Some(CommandArgumentValue::Player(p)) => Ok(p.entity()),
        _ => gone(),
    }
}

fn text<'a>(call: &'a CommandInvocation, name: &str) -> Result<&'a str, Box<Text>> {
    match call.argument(name) {
        Some(CommandArgumentValue::String(s)) => Ok(s),
        Some(CommandArgumentValue::Custom { value, .. }) => Ok(value),
        _ => gone(),
    }
}

/// The level the command runs in.
fn dimension(host: &dyn ServerHost, call: &CommandInvocation) -> Result<String, Box<Text>> {
    match call.dimension.id(host) {
        Some(id) => Ok(id.to_owned()),
        None => gone(),
    }
}

/// `BlockPosArgument.getLoadedBlockPos`.
fn loaded_pos(
    lv: &ServerLevel<'_>,
    call: &CommandInvocation,
    name: &str,
) -> Result<[i32; 3], Box<Text>> {
    let Some(&CommandArgumentValue::BlockPos(pos)) = call.argument(name) else {
        return gone();
    };
    if !lv.is_loaded(pos) {
        return error("argument.pos.unloaded");
    }
    if lv.level.in_world_bounds(&*lv.host, pos) != Some(true) {
        return error("argument.pos.outofworld");
    }
    Ok(pos)
}

#[cfg(test)]
mod tests;
