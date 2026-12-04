//! `/create_debug copper_sounds`: the blocks whose base sound type is `SoundType.COPPER` (every
//! event `minecraft:block.copper.*`), sorted, written to `copper_sounds.json` in the mod's data
//! folder. `tools/create-data` reads that file for the blocks a copper roof joins
//! (`RoofBlockCTBehaviour.connects`); see its `copper_sounds.json`.

use crate::glue::data_dir::{DataDir, Leaf};
use crate::glue::names::Named as _;
use crate::glue::subsystem::CommandCall;
use crate::platform::{Command, Flow, HostBlockStates as _, ServerHost, Text};

const FILE: &str = "copper_sounds.json";
const EVENTS: [&str; 5] = ["break", "step", "place", "hit", "fall"];

pub(super) fn register(commands: &mut Vec<Command>) {
    commands.push(Command::op("create_debug copper_sounds", 2));
}

pub(super) fn run(host: &mut dyn ServerHost, event: &mut CommandCall<'_>) -> Flow {
    if event.command.literals != ["create_debug", "copper_sounds"] {
        return Flow::Continue;
    }
    let ids = copper(&*host);
    let mut json = String::from("[\n");
    for (i, id) in ids.iter().enumerate() {
        let comma = if i + 1 < ids.len() { "," } else { "" };
        json.push_str(&format!("  \"{id}\"{comma}\n"));
    }
    json.push_str("]\n");
    let written = DataDir::open(&host.instance_dir(), true)
        .and_then(|d| d.replace(Leaf::new(FILE)?, json.as_bytes()));
    let line = match written {
        Ok(()) => format!("{} copper-sound blocks written to {FILE}", ids.len()),
        Err(e) => format!("{FILE} not written: {e}"),
    };
    let _ = host.commands().feedback(Text::literal(line), false);
    Flow::Cancel
}

fn copper(host: &dyn crate::platform::Host) -> Vec<String> {
    let mut ids: Vec<String> = host
        .block_keys()
        .into_iter()
        .map(|b| b.name(host))
        .filter(|name| {
            host.block_state_id(name)
                .and_then(|state| host.block_states().sound(state))
                .is_some_and(|s| {
                    let events = [s.break_sound, s.step, s.place, s.hit, s.fall];
                    events
                        .iter()
                        .zip(EVENTS)
                        .all(|(e, n)| e.as_str() == format!("minecraft:block.copper.{n}"))
                })
        })
        .collect();
    ids.sort();
    ids
}
