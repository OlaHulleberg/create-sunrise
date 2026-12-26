//! `/create trains` (`DumpRailwaysCommand`), `/create train remove` and `tp` (`TrainCommand`).

use super::{Answer, dimension, error, fail, player, tell, text};
use crate::glue::trains::{railway_ready, remove_train, status::train_name};
use crate::glue::world::{level_id, level_index, with_world};
use crate::platform::text::{TextClick, TextHover, TextStyle};
use crate::platform::{CommandInvocation, GameMode, ServerHost, Text};
use create_engine::trains::report::{
    BLUE, DARK_BLUE, Line, ORANGE, WHITE, parse_uuid, places, report as lines, uuid_text,
};

fn coloured(text: impl Into<String>, rgb: u32) -> Text {
    paint(Text::literal(text.into()), rgb)
}

fn paint(text: Text, rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{rgb:06X}"));
    text.with_style(style)
}

/// A train's button: what it says, the command it runs and what the mouse on it is told.
fn button(branch: &str, (word, verb): (&str, &str), (key, name): (u128, &str), rgb: u32) -> Text {
    let mut style = TextStyle::default();
    style.color = Some(format!("#{rgb:06X}"));
    let command = if word == "Remove" { "remove" } else { "tp" };
    style.click = Some(TextClick::RunCommand(format!(
        "/c train {command} {}",
        uuid_text(key)
    )));
    let hint = Text::literal(format!("Click to {verb} ")).append(train_name(name));
    style.hover = Some(TextHover::Text(Box::new(hint)));
    coloured(branch, rgb).append(
        Text::literal("[")
            .append(coloured(word, ORANGE))
            .append(coloured("]", rgb))
            .with_style(style),
    )
}

fn shown(line: Line) -> Text {
    match line {
        Line::Text(text, rgb) => coloured(text, rgb),
        Line::Train(before, name, after, rgb) => coloured(before, rgb)
            .append(paint(train_name(&name), rgb))
            .append(coloured(after, WHITE)),
        Line::Teleport(key, name) => {
            button("├─", ("Teleport", "teleport to"), (key, &name), DARK_BLUE)
        }
        Line::Remove(key, name) => button("└─", ("Remove", "remove"), (key, &name), BLUE),
    }
}

pub(super) fn report(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let dimension = dimension(host, call)?;
    railway_ready();
    let all = {
        let host = &*host;
        level_index(&dimension).and_then(|dim| {
            with_world(|w| {
                lines(
                    &w.railway,
                    (dim, call.position),
                    |owner| Some(host.player(owner)?.name(host)?.to_owned()),
                    |dim| level_id(dim).unwrap_or_default(),
                )
            })
        })
    };
    for line in all.unwrap_or_default() {
        let _ = host.commands().feedback(shown(line), false);
    }
    Ok(1)
}

/// The train the command names: its id, name and places.
type Named = (
    u32,
    String,
    Vec<(usize, Option<create_engine::bezier::Vec3>)>,
);

fn named(uuid: &str) -> Option<Named> {
    let key = parse_uuid(uuid)?;
    with_world(|w| {
        let t = w.railway.trains.iter().find(|t| t.key == key)?;
        Some((t.id, t.name.clone(), places(t)))
    })
    .flatten()
}

fn unknown(host: &mut dyn ServerHost, uuid: &str) -> Answer {
    let start: String = uuid.chars().take(5).collect();
    fail(
        host,
        Text::literal(format!("No Train with id {start}[...] was found")),
    )
}

fn about(before: &str, name: &str, after: &str) -> Text {
    Text::literal(before)
        .append(train_name(name))
        .append(Text::literal(after))
}

pub(super) fn remove(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let uuid = text(call, "train")?;
    let Some((id, name, _)) = named(uuid) else {
        return unknown(host, uuid);
    };
    remove_train(host, id);
    tell(host, about("Train '", &name, "' removed successfully"));
    Ok(1)
}

pub(super) fn teleport(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let player = player(call)?;
    let uuid = text(call, "train")?;
    if !matches!(
        player.game_mode(&*host),
        Some(GameMode::Creative | GameMode::Spectator)
    ) {
        return fail(
            host,
            Text::literal("Can only teleport to train when in Creative or Spectator Mode!"),
        );
    }
    let Some((_, name, places)) = named(uuid) else {
        return unknown(host, uuid);
    };
    let place = places
        .first()
        .and_then(|&(dim, at)| Some((level_id(dim)?, at?.map(f64::floor))));
    let Some((level, [x, y, z])) = place else {
        return fail(
            host,
            Text::literal("Unable to teleport to Train. No valid location found"),
        );
    };
    let me = player.entity();
    let look = me.rotation(&*host);
    if me.vehicle(&*host).is_some() {
        me.stop_riding(host);
    }
    if !me.teleport_to_level(host, &level, [x, y + 5.0, z], look) {
        return error("command.failed");
    }
    tell(
        host,
        about("Teleported to Train '", &name, "' successfully"),
    );
    Ok(1)
}
