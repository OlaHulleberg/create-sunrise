//! The sounds Create's machines play (`AllSoundEvents`): a sound entry is one or more sound
//! events, each played with its own relative volume and pitch times the play's.

/// One sound event to play: its id, and the volume and pitch the play takes (the entry's
/// relative values already multiplied).
pub type Played = (&'static str, f32, f32);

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
}
