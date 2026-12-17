//! A train nearing its station plays the bells, note blocks and steam whistles it carries
//! (`CarriageContraptionEntity.tickArrivalSound`, `ArrivalSoundQueue.play`), each at its carriage.

use super::super::contraptions::colliders::{self, Owner};
use super::super::server::ServerLevel;
use super::super::states::acts_as;
use super::super::world::{running, with_world};
use crate::platform::{Host, SoundSource};
use create_engine::Block;
use create_engine::trains::{Announce, Arrival, CarBlocks};
use std::cell::RefCell;
use std::collections::HashMap;

/// `ArrivalSoundQueue.playSimple`.
const VOLUME: f32 = 5.0;

thread_local! {
    /// The trains playing, by level and train, with the carriage that leads the tune.
    static PLAYING: RefCell<HashMap<(usize, u32), (usize, Arrival)>> =
        RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    PLAYING.take();
}

/// `ArrivalSoundQueue.isPlayable`.
fn plays(host: &dyn Host, state: u32) -> bool {
    super::car_state(state).is_some_and(|st| {
        [Block::SteamWhistle, Block::HauntedBell, Block::PeculiarBell]
            .iter()
            .any(|b| acts_as(st, *b))
            || host.block_state_string(st).is_some_and(|text| {
                let name = text.split('[').next();
                matches!(name, Some("minecraft:bell" | "minecraft:note_block"))
            })
    })
}

/// `NoteBlockInstrument.getSoundEvent`.
fn instrument(name: &str) -> String {
    match name {
        "zombie" | "skeleton" | "creeper" | "wither_skeleton" | "piglin" => {
            format!("minecraft:block.note_block.imitate.{name}")
        }
        "dragon" => "minecraft:block.note_block.imitate.ender_dragon".into(),
        "custom_head" => "minecraft:ui.button.click".into(),
        _ => format!("minecraft:block.note_block.{name}"),
    }
}

/// `ArrivalSoundQueue.play`: the sound of block `state` at `at` of the carriage, and its pitch.
fn sound(host: &dyn Host, blocks: &CarBlocks, at: [i32; 3], state: u32) -> Option<(String, f32)> {
    let st = super::car_state(state)?;
    let pitch = |steps: i32| 2f32.powf(steps as f32 / 12.0);
    if acts_as(st, Block::SteamWhistle) {
        let (low, steps) = super::horn::whistle(host, blocks, at, st)?;
        let id = if low {
            "create:whistle_train_low"
        } else {
            "create:whistle_train"
        };
        return Some((id.into(), pitch(steps)));
    }
    if acts_as(st, Block::HauntedBell) {
        return Some(("create:haunted_bell_use".into(), 1.0));
    }
    let (name, props) = super::state_parts(host, st)?;
    if name != "minecraft:note_block" {
        return Some(("minecraft:block.bell.use".into(), 1.0));
    }
    let prop = |key: &str| Some(props.iter().find(|(k, _)| k == key)?.1.as_str());
    let note: i32 = prop("note")?.parse().ok()?;
    Some((instrument(prop("instrument")?), pitch(note - 12)))
}

/// After the carriages of level `lv` were placed.
pub fn tick(lv: &mut ServerLevel<'_>) {
    if !running() {
        return;
    }
    let dim = lv.dim;
    let here = |train: u32, car: usize| colliders::carrier(dim, Owner::Carriage(train, car));
    let host: &dyn Host = &*lv.host;
    with_world(|w| {
        for t in &mut w.railway.trains {
            let Some(backwards) = t.train.arrival() else {
                continue;
            };
            let lead = if backwards {
                t.cars.len().saturating_sub(1)
            } else {
                0
            };
            if here(t.id, lead).is_none() {
                continue;
            }
            t.train.announce = Announce::No;
            let found = Arrival::new(
                &t.cars,
                t.heading,
                &t.train.carriages,
                &t.train.spacing,
                backwards,
                |c| here(t.id, c).is_some(),
                |s| plays(host, s),
            );
            PLAYING.with_borrow_mut(|p| match found {
                Some(found) => p.insert((dim, t.id), (lead, found)),
                None => p.remove(&(dim, t.id)),
            });
        }
    });
    if PLAYING.with_borrow(HashMap::is_empty) {
        return;
    }
    let step = lv.game_time() % 2 != 0;
    let mut notes = Vec::new();
    PLAYING.with_borrow_mut(|p| {
        p.retain(|&(d, train), (lead, arrival)| {
            if d != dim {
                return true;
            }
            here(train, *lead).is_some()
                && (!step
                    || arrival.step(
                        |c| here(train, c).is_some(),
                        |c, at, state| notes.push((train, c, at, state)),
                    ))
        });
    });
    for (train, car, at, state) in notes {
        let host: &dyn Host = &*lv.host;
        let heard = with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == train)?;
            sound(host, t.cars.get(car)?, at, state)
        });
        if let (Some((id, pitch)), Some(e)) = (heard.flatten(), here(train, car)) {
            e.play_bound_sound(&mut *lv.host, &id, SoundSource::Neutral, VOLUME, pitch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::car_id;
    use crate::glue::trains::test_server::{STONE, TestServer, isolated_assembly};

    #[test]
    fn bells_note_blocks_and_whistles_play_their_own_sounds() {
        isolated_assembly(
            "glue::trains::arrival::tests::bells_note_blocks_and_whistles_play_their_own_sounds",
            || {
                const LARGE: &str = "create:steam_whistle[facing=north,powered=false,size=large,wall=false,waterlogged=false]";
                const SMALL: &str = "create:steam_whistle[facing=north,powered=false,size=small,wall=false,waterlogged=false]";
                const LOUD: [(&str, &str, i32); 7] = [
                    (LARGE, "create:whistle_train_low", 0),
                    (SMALL, "create:whistle_train", 12),
                    (
                        "create:haunted_bell[attachment=floor,facing=north,powered=false]",
                        "create:haunted_bell_use",
                        0,
                    ),
                    (
                        "create:peculiar_bell[attachment=floor,facing=north,powered=false]",
                        "minecraft:block.bell.use",
                        0,
                    ),
                    (
                        "minecraft:bell[attachment=floor,facing=north,powered=false]",
                        "minecraft:block.bell.use",
                        0,
                    ),
                    (
                        "minecraft:note_block[instrument=guitar,note=5,powered=false]",
                        "minecraft:block.note_block.guitar",
                        -7,
                    ),
                    (
                        "minecraft:note_block[instrument=dragon,note=24,powered=false]",
                        "minecraft:block.note_block.imitate.ender_dragon",
                        12,
                    ),
                ];
                let extra: Vec<_> = (LOUD.iter().enumerate())
                    .map(|(i, l)| (l.0, u16::from(i == 1 || i == 6)))
                    .collect();
                let (s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    r.block_key("minecraft:bell");
                    r.block_key("minecraft:note_block");
                });
                crate::glue::world::with_test_world(world, || {
                    let at = [0, 1, 0];
                    let stone = car_id(s.state(STONE));
                    assert!(!plays(&s, stone));
                    for (name, id, steps) in LOUD {
                        let state = car_id(s.state(name));
                        assert!(plays(&s, state), "{name}");
                        let heard = sound(&s, &vec![(at, state)], at, state);
                        let pitch = 2f32.powf(steps as f32 / 12.0);
                        assert_eq!(heard, Some((id.to_owned(), pitch)), "{name}");
                    }
                });
            },
        );
    }
}
