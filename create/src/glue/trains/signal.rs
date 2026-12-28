//! A signal's type in the world: the wrench switches it (`SignalBlock.onWrenched`), and each
//! signal's block follows its side's (`SignalBlockEntity.tick`).

use super::super::server::{ServerLevel, update_all};
use super::super::world::{level_index_for_key, level_of, try_with_world, with_world};
use crate::platform::{ClientHost, LevelRef, PlayerRef, Text};
use create_engine::Block;
use create_engine::network::{Place, SignalType};
use create_engine::trains::SignalState;

/// `SignalType.getSerializedName`.
fn name(kind: SignalType) -> &'static str {
    match kind {
        SignalType::Entry => "entry_signal",
        SignalType::Cross => "cross_signal",
    }
}

/// `SignalBlockEntity.getState` of the signal at `pos` on the server, for another mod
/// (`create::api::trains::signals`): invalid on no track.
pub(crate) fn state(level: LevelRef, pos: [i32; 3]) -> Option<SignalState> {
    if !super::railway_loaded() {
        return None;
    }
    let dim = level_of(level).or_else(|| level_index_for_key(level.dimension()))?;
    try_with_world(|w| {
        let place = Place { dim, pos };
        w.railway.signals.get(&place)?;
        Some(w.railway.lights.get(&place).copied().unwrap_or_default())
    })
    .flatten()
}

/// The same on a client, from what the signal's block entity was sent.
pub(crate) fn client_state(
    host: &dyn ClientHost,
    level: LevelRef,
    pos: [i32; 3],
) -> Option<SignalState> {
    let (block, _) = crate::glue::client_state(host, level.block_state(host, pos)?)?;
    if block != Block::TrackSignal {
        return None;
    }
    let data = host.block_entity(level, pos)?.data(host)?;
    Some(super::signal_state_of(&data))
}

/// `SignalBlock.onWrenched` on the server.
pub fn wrenched(lv: &mut ServerLevel<'_>, player: PlayerRef, pos: [i32; 3]) {
    let key = switch_mode(lv.dim, pos);
    super::action_bar(lv.host, player, Text::translate(&key, Vec::new()));
}

/// Switches the signal at `pos`; the key of what the player is told.
fn switch_mode(dim: usize, pos: [i32; 3]) -> String {
    super::railway::railway_ready();
    match with_world(|w| w.railway.cycle_signal_type(Place { dim, pos })).flatten() {
        Some(kind) => {
            super::railway_data::mark_unsaved();
            format!("create.track_signal.mode_change.{}", name(kind))
        }
        None => "create.track_signal.cannot_change_mode".to_owned(),
    }
}

/// The signals at `changed` in this level take their type in the railway. One not loaded is
/// asked again as its block comes back.
pub fn set_types(lv: &mut ServerLevel<'_>, changed: &[Place]) {
    let dim = lv.dim;
    for place in changed.iter().filter(|p| p.dim == dim) {
        let kind = with_world(|w| w.railway.signals.get(place).map(|s| s.kind)).flatten();
        if let Some(kind) = kind
            && lv.create_block(place.pos) == Some(Block::TrackSignal)
        {
            lv.set_property(place.pos, "type", name(kind), update_all());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::*;
    use crate::glue::world::{note_level_key, with_test_world};
    use crate::platform::Compound;
    use create_engine::track::TrackShape;

    const ENTRY: &str = "create:track_signal[powered=false,type=entry_signal]";
    const CROSS: &str = "create:track_signal[powered=false,type=cross_signal]";

    /// A signal placed in the world starts out invalid, its first green held as any other; one the
    /// saved railway already had is left as it is.
    #[test]
    fn a_placed_signal_starts_out_invalid() {
        isolated_assembly(
            "glue::trains::signal::tests::a_placed_signal_starts_out_invalid",
            || {
                let (mut s, mut world) = TestServer::with_extra_states(&[], &[(ENTRY, 0)], |_| {});
                let at = |pos| Place { dim: 0, pos };
                let (placed, saved) = ([5, 64, 1], [5, 64, 9]);
                world
                    .railway
                    .add_signal(at(saved), SignalType::Entry, false);
                with_test_world(world, || {
                    let entry = s.state(ENTRY);
                    for p in [placed, saved] {
                        assert!(s.level().set_state(p, entry, update_all()));
                    }
                    let light = |p| with_world(|w| w.railway.lights.get(&at(p)).copied()).flatten();
                    let invalid = create_engine::trains::SignalState::Invalid;
                    assert_eq!((light(placed), light(saved)), (Some(invalid), None));
                });
            },
        );
    }

    #[test]
    fn the_wrench_switches_a_signal_and_says_so() {
        isolated_assembly(
            "glue::trains::signal::tests::the_wrench_switches_a_signal_and_says_so",
            || {
                let (mut s, mut world) =
                    TestServer::with_extra_states(&[], &[(ENTRY, 0), (CROSS, 1)], |_| {});
                let at = |pos| Place { dim: 0, pos };
                let (signal, alone) = ([5, 64, 1], [5, 64, 9]);
                for x in 0..10 {
                    world.railway.set_track(at([x, 64, 0]), TrackShape::Xo);
                }
                for p in [signal, alone] {
                    s.place(p, ENTRY);
                    world.railway.add_signal(at(p), SignalType::Entry, false);
                }
                with_test_world(world, || {
                    let mut lv = s.level();
                    let level = lv.level;
                    assert_eq!(state(level, signal), None, "a level not opened");
                    note_level_key(level.dimension(), 0);
                    assert_eq!(state(level, signal), None, "the railway not read yet");
                    super::super::mark_railway_loaded();
                    for (mode, state) in [("cross_signal", CROSS), ("entry_signal", ENTRY)] {
                        assert_eq!(
                            switch_mode(0, signal),
                            format!("create.track_signal.mode_change.{mode}")
                        );
                        let changed =
                            with_world(|w| std::mem::take(&mut w.railway.signal_types_changed));
                        set_types(&mut lv, &changed.unwrap());
                        let now = lv.block_state(signal).unwrap();
                        assert_eq!(lv.host.block_state_string(now).as_deref(), Some(state));
                    }
                    assert_eq!(
                        switch_mode(0, alone),
                        "create.track_signal.cannot_change_mode"
                    );
                    // What another mod reads: its light once worked out, invalid before that,
                    // and nothing without a signal.
                    let read = |pos| state(level, pos);
                    assert_eq!(read(signal), Some(SignalState::Invalid));
                    with_world(|w| w.railway.lights.insert(at(signal), SignalState::Yellow));
                    assert_eq!(read(signal), Some(SignalState::Yellow));
                    assert_eq!(read([5, 64, 0]), None);
                    // From inside Create's own world: no answer, and no panic.
                    assert_eq!(with_world(|_| read(signal)), Some(None));
                    // On a client, what its block entity was sent.
                    for p in [signal, alone] {
                        s.stand_entity(p);
                        s.set_entity_data(p, Compound::default());
                    }
                    let sent = [(at(signal), Some(SignalState::Yellow))];
                    super::super::tracks::lights_changed(&mut s.level(), &sent);
                    let shown = |pos| client_state(&s, level, pos);
                    assert_eq!(shown(signal), Some(SignalState::Yellow));
                    assert_eq!(shown(alone), Some(SignalState::Invalid));
                    assert_eq!(shown([5, 64, 0]), None);
                });
            },
        );
    }
}
