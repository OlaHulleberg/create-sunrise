//! A signal's type in the world: the wrench switches it (`SignalBlock.onWrenched`), and each
//! signal's block follows its side's (`SignalBlockEntity.tick`).

use super::super::server::{ServerLevel, update_all};
use super::super::world::with_world;
use crate::platform::{PlayerRef, Text};
use create_engine::Block;
use create_engine::network::{Place, SignalType};

/// `SignalType.getSerializedName`.
fn name(kind: SignalType) -> &'static str {
    match kind {
        SignalType::Entry => "entry_signal",
        SignalType::Cross => "cross_signal",
    }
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
    use crate::glue::world::with_test_world;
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
                });
            },
        );
    }
}
