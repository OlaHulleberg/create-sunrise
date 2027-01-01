//! `SoundEntry.play`: a wrapped sound is every event of its entry, each at its own volume and pitch.

use super::deployer_clicks::{PLAYER, POS, run};
use crate::platform::prelude::PlayersHost as _;

#[test]
fn an_entry_is_heard_with_its_own_volume_and_pitch() {
    run(
        "glue::sound_tests::an_entry_is_heard_with_its_own_volume_and_pitch",
        &[],
        &[],
        |s| {
            s.standing.push((PLAYER, POS.map(f64::from)));
            let player = s.player(PLAYER).unwrap();
            super::items::filters::deny(&mut s.level(), player);
            assert_eq!(s.sounds, ["create:deny"]);
            assert_eq!(s.sounds_volume, [(1.0, 0.5)]);

            s.sounds.clear();
            s.sounds_volume.clear();
            super::contraptions::contraption_sound(&mut s.level(), POS, true);
            assert_eq!(
                s.sounds,
                [
                    "create:contraption_assemble",
                    "create:contraption_assemble_compounded_1",
                ]
            );
            assert_eq!(s.sounds_volume, [(0.5, 0.5), (0.045, 0.74)]);

            s.sounds.clear();
            s.sounds_volume.clear();
            super::items::wrench::remove_sound(&mut s.level(), POS);
            assert_eq!(
                s.sounds,
                ["create:wrench_remove", "create:wrench_remove_compounded_1"]
            );
            assert!(s.sounds_volume.iter().all(|(volume, _)| *volume == 0.25));
        },
    );
}
