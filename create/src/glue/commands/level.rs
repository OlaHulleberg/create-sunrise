//! `/create clone` (`CloneCommand`), `/create glue` (`GlueCommand`) and
//! `/create util replaceInCommandBlocks` (`ReplaceInCommandBlocksCommand`).

use super::{Answer, dimension, error, gone, loaded_pos, say, text};
use crate::glue::contraptions::superglue;
use crate::glue::server::ServerLevel;
use crate::platform::text::TextContent;
use crate::platform::{
    CommandFeedback, CommandInvocation, Compound, GameRuleValue, Host, ServerHost, Tag, Text,
};
use create_engine::glue::Glue;
use std::ops::ControlFlow;

fn level<'a>(
    host: &'a mut dyn ServerHost,
    dimension: &'a str,
) -> Result<ServerLevel<'a>, Box<Text>> {
    ServerLevel::new(host, dimension).map_or_else(gone, Ok)
}

/// `doClone`: the blocks as `/clone` copies them, which is what `cloneBlocks` was made after, and
/// the parts of the glue there that lie in the area.
pub(super) fn clone(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    if call.argument("begin").is_none() {
        say(
            host,
            "Clones all blocks as well as super glue from the specified area to the target destination",
        );
        return Ok(1);
    }
    let dimension = dimension(host, call)?;
    let mut lv = level(host, &dimension)?;
    let begin = loaded_pos(&lv, call, "begin")?;
    let end = loaded_pos(&lv, call, "end")?;
    let to = loaded_pos(&lv, call, "destination")?;
    let area = Glue::span(begin, end);
    let size: [i64; 3] = std::array::from_fn(|i| i64::from(area.max[i] - area.min[i]) + 1);
    let volume = size.iter().fold(1i64, |v, s| v.saturating_mul(*s));
    let limit = match lv.level.game_rule(&*lv.host, "max_block_modifications") {
        Ok(Some(GameRuleValue::Int(limit))) => i64::from(limit),
        _ => return gone(),
    };
    if volume > limit {
        let numbers = [limit, volume].map(|n| Text::literal(n.to_string()));
        return Err(Box::new(Text::translate(
            "commands.clone.toobig",
            numbers.to_vec(),
        )));
    }
    let far: [i32; 3] = std::array::from_fn(|i| to[i] + (area.max[i] - area.min[i]));
    if !columns_loaded(&lv, area.min, area.max) || !columns_loaded(&lv, to, far) {
        return error("argument.pos.unloaded");
    }
    let skip = call.argument("skip").is_some();
    let blocks = if skip {
        0
    } else {
        clone_blocks(&mut lv, begin, end, to)?
    };
    let glue = superglue::clone_glue(&mut lv, &area, std::array::from_fn(|i| to[i] - area.min[i]));
    if !skip {
        say(lv.host, format!("Successfully cloned {blocks} Blocks"));
    }
    say(lv.host, format!("Successfully applied glue {glue} times"));
    Ok(blocks + glue)
}

/// `hasChunksAt`.
fn columns_loaded(lv: &ServerLevel<'_>, min: [i32; 3], max: [i32; 3]) -> bool {
    (min[0] >> 4..=max[0] >> 4)
        .all(|x| (min[2] >> 4..=max[2] >> 4).all(|z| lv.is_loaded([x << 4, min[1], z << 4])))
}

/// The game's own `/clone`: how many blocks it copied.
fn clone_blocks(lv: &mut ServerLevel<'_>, begin: [i32; 3], end: [i32; 3], to: [i32; 3]) -> Answer {
    let places: Vec<String> = [begin, end, to]
        .iter()
        .flatten()
        .map(i32::to_string)
        .collect();
    let line = format!(
        "execute in {} run clone {} replace force",
        lv.dimension,
        places.join(" ")
    );
    let (send, told) = std::sync::mpsc::channel();
    lv.host.commands().run_command_with_feedback(&line, send);
    for line in told.try_iter().flatten() {
        match line {
            CommandFeedback::Success(line) => {
                if let Some(count) = cloned(&line) {
                    return Ok(count);
                }
            }
            CommandFeedback::Failure(line) if !says(&line, "commands.clone.failed") => {
                return Err(Box::new(line));
            }
            _ => {}
        }
    }
    Ok(0)
}

fn says(line: &Text, wanted: &str) -> bool {
    matches!(&line.content, TextContent::Translatable { key, .. } if key == wanted)
        || line.children.iter().any(|c| says(c, wanted))
}

/// The number in `commands.clone.success`.
fn cloned(line: &Text) -> Option<i32> {
    match &line.content {
        TextContent::Translatable { key, arguments, .. } if key == "commands.clone.success" => {
            match &arguments.first()?.content {
                TextContent::Literal(n) => n.parse().ok(),
                _ => None,
            }
        }
        _ => line.children.iter().find_map(cloned),
    }
}

pub(super) fn glue(host: &mut dyn ServerHost, call: &CommandInvocation) -> Answer {
    let dimension = dimension(host, call)?;
    let mut lv = level(host, &dimension)?;
    let from = loaded_pos(&lv, call, "from")?;
    let to = loaded_pos(&lv, call, "to")?;
    superglue::command_glue(&mut lv, Glue::span(from, to));
    Ok(1)
}

const COMMAND_BLOCKS: [&str; 3] = [
    "minecraft:command_block",
    "minecraft:chain_command_block",
    "minecraft:repeating_command_block",
];

/// `doReplace`, of the text as it was typed (Create counts the blocks that have it and then reads it
/// as a pattern) in the loaded part of the area.
pub(super) fn replace_in_command_blocks(
    host: &mut dyn ServerHost,
    call: &CommandInvocation,
) -> Answer {
    let dimension = dimension(host, call)?;
    let mut lv = level(host, &dimension)?;
    let area = Glue::span(
        loaded_pos(&lv, call, "begin")?,
        loaded_pos(&lv, call, "end")?,
    );
    let (old, new) = (text(call, "to_replace")?, text(call, "replace_with")?);
    let mut blocks = 0;
    if !old.is_empty() {
        for pos in command_blocks(&lv, &area) {
            blocks += i32::from(replace(&mut lv, pos, old, new));
        }
    }
    if blocks == 0 {
        say(lv.host, format!("Couldn't find \"{old}\" anywhere."));
    } else {
        say(lv.host, format!("Replaced occurrences in {blocks} blocks."));
    }
    Ok(1)
}

fn command_blocks(lv: &ServerLevel<'_>, area: &Glue) -> Vec<[i32; 3]> {
    let host: &dyn Host = &*lv.host;
    let keys: Vec<_> = COMMAND_BLOCKS
        .iter()
        .filter_map(|id| host.block_key(id))
        .collect();
    let mut out = Vec::new();
    let _ = lv.level.visit_loaded_chunks(host, &mut |chunk| {
        let [cx, cz] = chunk.pos();
        let corner = [cx << 4, area.min[1], cz << 4];
        let top = [corner[0] + 15, area.max[1], corner[2] + 15];
        let part = Glue {
            min: std::array::from_fn(|i| area.min[i].max(corner[i])),
            max: std::array::from_fn(|i| area.max[i].min(top[i])),
        };
        let here = (0..3).all(|i| part.min[i] <= part.max[i])
            && keys.iter().any(|k| {
                chunk
                    .sections_with_block(host, *k)
                    .is_some_and(|s| !s.is_empty())
            });
        if here {
            for y in part.min[1]..=part.max[1] {
                for z in part.min[2]..=part.max[2] {
                    for x in part.min[0]..=part.max[0] {
                        let at = lv.block_state([x, y, z]);
                        if at.is_some_and(|s| keys.contains(&s.block())) {
                            out.push([x, y, z]);
                        }
                    }
                }
            }
        }
        ControlFlow::Continue(())
    });
    out
}

/// `BaseCommandBlock.setCommand` of the command with `new` for each `old`, if it has one.
fn replace(lv: &mut ServerLevel<'_>, pos: [i32; 3], old: &str, new: &str) -> bool {
    let Some(entity) = lv.host.block_entity(lv.level, pos) else {
        return false;
    };
    let data = entity.data(&*lv.host).unwrap_or_default();
    let command = match data.get(&"Command".into()) {
        Some(Tag::String(s)) => s.to_string().unwrap_or_default(),
        _ => return false,
    };
    if !command.contains(old) {
        return false;
    }
    let now = Compound::from([
        (
            "Command".into(),
            Tag::String(command.replace(old, new).as_str().into()),
        ),
        ("SuccessCount".into(), Tag::Int(0)),
    ]);
    if entity.merge_data(&mut *lv.host, now).is_err() {
        return false;
    }
    lv.level.send_block_updated(&mut *lv.host, pos);
    true
}
