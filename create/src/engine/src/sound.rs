//! The sounds Create's machines play (`AllSoundEvents`): a sound entry is one or more sound
//! events, each played with its own relative volume and pitch times the play's.

/// One sound event to play: its id, and the volume and pitch the play takes (the entry's
/// relative values already multiplied).
pub type Played = (&'static str, f32, f32);

// The entries the glue plays. Create registers an event of its own for each of the game's sounds
// in them, named after the entry, with the entry's subtitle on the first.
pub const SCHEMATICANNON_LAUNCH_BLOCK: [Played; 1] =
    [("create:schematicannon_launch_block", 0.1, 1.1)];
pub const SCHEMATICANNON_FINISH: [Played; 1] = [("create:schematicannon_finish", 1.0, 0.7)];
pub const CRANKING: [Played; 2] = [
    ("create:cranking", 0.075, 0.5),
    ("create:cranking_compounded_1", 0.025, 0.5),
];
pub const SCROLL_VALUE: [Played; 1] = [("create:scroll_value", 0.124, 1.0)];
pub const CONFIRM: [Played; 1] = [("create:confirm", 0.5, 0.8)];
pub const DENY: [Played; 1] = [("create:deny", 1.0, 0.5)];
pub const FROGPORT_OPEN: [Played; 1] = [("create:frogport_open", 1.0, 2.0)];
pub const POTATO_HIT: [Played; 2] = [
    ("create:potato_hit", 0.75, 0.75),
    ("create:potato_hit_compounded_1", 0.75, 1.25),
];
pub const CONTRAPTION_ASSEMBLE: [Played; 2] = [
    ("create:contraption_assemble", 0.5, 0.5),
    ("create:contraption_assemble_compounded_1", 0.045, 0.74),
];
pub const CONTRAPTION_DISASSEMBLE: [Played; 1] = [("create:contraption_disassemble", 0.35, 0.75)];
pub const WRENCH_ROTATE: [Played; 1] = [("create:wrench_rotate", 0.25, 1.25)];
pub const WRENCH_REMOVE: [Played; 2] = [
    ("create:wrench_remove", 0.25, 0.75),
    ("create:wrench_remove_compounded_1", 0.25, 0.75),
];
pub const PACKAGE_POP: [Played; 2] = [
    ("create:package_pop", 0.75, 1.0),
    ("create:package_pop_compounded_1", 0.25, 1.15),
];
pub const CONTROLLER_CLICK: [Played; 1] = [("create:controller_click", 0.35, 1.0)];
pub const CONTROLLER_PUT: [Played; 1] = [("create:controller_put", 1.0, 1.0)];
pub const CONTROLLER_TAKE: [Played; 1] = [("create:controller_take", 1.0, 1.0)];
pub const ITEM_HATCH: [Played; 2] = [
    ("create:item_hatch", 0.25, 1.4),
    ("create:item_hatch_compounded_1", 0.75, 1.15),
];

/// `SoundEntry.play`/`playAt` of an entry of wrapped events (`playExisting`): every event at its
/// relative volume and pitch, times the play's.
pub fn entry(events: &[(&'static str, f32, f32)], volume: f32, pitch: f32) -> Vec<Played> {
    events
        .iter()
        .map(|(id, v, p)| (*id, v * volume, p * pitch))
        .collect()
}

/// `SoundScapes`' pitch for machinery turning at `speed`
/// (`Mth.clamp(speed / 256 + .45, .85, 1)`).
pub fn scape_pitch(speed: f32) -> f32 {
    (speed.abs() / 256.0 + 0.45).clamp(0.85, 1.0)
}

/// `ClientLevel.playLocalSound` with `distanceDelay`: a sound more than 10 blocks from the camera
/// is heard later, at 40 blocks a second. The ticks it waits.
pub fn distance_delay(camera: [f64; 3], at: [f64; 3]) -> u32 {
    let squared: f64 = (0..3).map(|i| (camera[i] - at[i]).powi(2)).sum();
    if squared > 100.0 {
        (squared.sqrt() / 40.0 * 20.0) as u32
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_plays_each_event_at_its_own_volume_and_pitch_times_the_plays() {
        let events = [("a", 0.5, 2.0), ("b", 1.0, 0.5)];
        assert_eq!(
            entry(&events, 0.5, 3.0),
            vec![("a", 0.25, 6.0), ("b", 0.5, 1.5)]
        );
    }

    #[test]
    fn a_machines_pitch_rises_with_its_speed_and_stays_between_85_and_1() {
        assert_eq!(scape_pitch(0.0), 0.85);
        assert!((scape_pitch(128.0) - 0.95).abs() < 1e-6);
        assert_eq!(scape_pitch(-256.0), 1.0);
        assert_eq!(scape_pitch(4096.0), 1.0);
    }

    #[test]
    fn a_sound_over_ten_blocks_away_is_heard_later() {
        let at = |x: f64| distance_delay([0.5, 64.0, 0.5], [0.5 + x, 64.0, 0.5]);
        assert_eq!(at(0.0), 0);
        assert_eq!(at(10.0), 0);
        assert_eq!(at(10.5), 5);
        assert_eq!(at(-16.0), 8);
        assert_eq!(at(40.0), 20);
    }
}
