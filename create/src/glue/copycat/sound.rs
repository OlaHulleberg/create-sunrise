//! `CopycatBlock.getSoundType`: a copycat sounds as its material (stepped on, landed on, placed,
//! broken, dug, hit while mined), as the copycat base without one, read from its block entity on
//! the side that plays the sound.

use crate::platform::{
    BlockPart, ClientHost, Flow, LevelSide, PlayHitSoundEvent, SoundPlay, SoundTypeEvent,
};

/// The sound part on the copycat blocks.
pub(super) struct CopycatSound;

#[crate::platform::sunrise_part]
impl BlockPart for CopycatSound {
    fn sound_type(&self, context: LevelSide<'_>, event: &mut SoundTypeEvent<'_>) {
        let (level, _) = super::super::states::level_view(context);
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let found =
            super::parts::level_material(level, pos).and_then(|m| level.block_states().sound(m));
        if let Some(s) = found {
            *event.sound = s;
        }
    }

    /// The material's hit sound while the copycat is mined (`MultiPlayerGameMode`: at
    /// `(volume + 1) / 8` and `pitch / 2`).
    fn play_hit_sound(&self, host: &mut dyn ClientHost, event: &mut PlayHitSoundEvent) -> Flow {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        let h: &dyn ClientHost = &*host;
        let Some(level) = h.local_player().and_then(|p| p.level(h)) else {
            return Flow::Continue;
        };
        let Some(nbt) = h.block_entity(level, pos).and_then(|be| be.data(h)) else {
            return Flow::Continue;
        };
        let Some(s) = h
            .block_state_id(&super::parts::shown_material(&nbt))
            .and_then(|m| crate::platform::HostBlockStates::block_states(h).sound(m))
        else {
            return Flow::Continue;
        };
        let at = pos.map(|v| f64::from(v) + 0.5);
        let play = SoundPlay::at(s.hit.as_str(), crate::platform::SoundSource::Blocks, at)
            .with_volume((s.volume + 1.0) / 8.0)
            .with_pitch(s.pitch * 0.5);
        host.play_local_sound(&play, 0);
        Flow::Cancel
    }
}
