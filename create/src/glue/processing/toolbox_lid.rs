//! A toolbox's lid and drawers (`ToolboxRenderer`): shut until a player has its menu open
//! (`AnimatedContainerBehaviour`, `mod_container_viewers`), then swung and slid out by each client
//! on its own ticks (`create_engine::toolbox::Lid`), with the sounds of `tickAudio`.

use crate::glue::server::ServerLevel;
use crate::glue::states;
use crate::platform::{
    BlockEntityClientTickEvent, BlockEntityDrawContext, BlockEntityRef, ClientHost, Compound,
    SoundPlay, SoundSource, Tag,
};
use create_engine::toolbox::{Lid, Sound};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// How many players have the toolbox open (`AnimatedContainerBehaviour.write`, for clients).
pub(super) const OPEN: &str = "OpenCount";

thread_local! {
    /// The toolboxes of this client that aren't shut, and the block entity each is (another
    /// level's, or one placed again at the same position, starts shut).
    static LIDS: RefCell<HashMap<[i32; 3], (BlockEntityRef, Lid)>> = RefCell::new(HashMap::new());
    static PITCH: Cell<u32> = const { Cell::new(0x9E37_79B9) };
}

pub(super) fn reset() {
    LIDS.with_borrow_mut(HashMap::clear);
}

fn viewers(nbt: &Compound) -> i32 {
    match nbt.get(&OPEN.into()) {
        Some(Tag::Int(n)) => *n,
        _ => 0,
    }
}

/// `viewers` players have the toolbox at `pos` open.
pub(super) fn viewed(lv: &mut ServerLevel<'_>, pos: [i32; 3], viewers: u32) {
    if !lv
        .create_block(pos)
        .is_some_and(create_engine::dye::is_toolbox)
    {
        return;
    }
    if let Some(entity) = lv.host.block_entity(lv.level, pos) {
        let data = Compound::from([(OPEN.into(), Tag::Int(viewers as i32))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// A toolbox saved while it was open loads with nobody looking in.
pub(super) fn loaded(
    host: &mut dyn crate::platform::ServerHost,
    entity: crate::platform::BlockEntityRef,
) {
    if entity.data(&*host).is_some_and(|d| viewers(&d) != 0) {
        let data = Compound::from([(OPEN.into(), Tag::Int(0))]);
        let _ = entity.merge_data(host, data);
    }
}

pub(super) fn update_tag(nbt: &Compound) -> Option<Compound> {
    let open = nbt.get(&OPEN.into())?.clone();
    Some(Compound::from([(OPEN.into(), open)]))
}

/// `ToolboxBlockEntity.tick` on a client.
pub(super) fn client_tick(event: &mut BlockEntityClientTickEvent<'_>) {
    let Some((pos, entity, open)) = event
        .subject
        .with_view(|v| (v.position(), v.handle(), viewers(v.nbt()) > 0))
    else {
        return;
    };
    let sounds = LIDS.with_borrow_mut(|m| {
        if m.get(&pos).is_some_and(|(e, _)| *e != entity) {
            m.remove(&pos);
        }
        if !open && !m.contains_key(&pos) {
            return [None; 2];
        }
        let (_, lid) = m.entry(pos).or_insert((entity, Lid::default()));
        let sounds = lid.tick(open);
        if lid.at_rest(false) {
            m.remove(&pos);
        }
        sounds
    });
    for sound in sounds.into_iter().flatten() {
        play(&*event.subject.host(), pos, sound);
    }
}

fn play(host: &dyn ClientHost, pos: [i32; 3], sound: Sound) {
    let (id, volume, pitch) = match sound {
        Sound::LatchOpen => ("minecraft:block.iron_door.open", 0.25, 1.2),
        Sound::LidOpen => ("minecraft:block.chest.open", 0.1, 1.1),
        Sound::LidClose => ("minecraft:block.chest.close", 0.1, 1.1),
        Sound::LatchClose => ("minecraft:block.iron_door.close", 0.25, 1.2),
    };
    let random = PITCH.with(|r| {
        let mut x = r.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        r.set(x);
        (x >> 8) as f32 / (1u32 << 24) as f32
    });
    let at = pos.map(|v| f64::from(v) + 0.5);
    let sound = SoundPlay::at(id, SoundSource::Blocks, at)
        .with_volume(volume)
        .with_pitch(pitch + random * 0.1);
    host.play_local_sound(&sound, 0);
}

/// Draws the lid of `colour` and the drawers of the toolbox at `pos`, turned `turn` degrees. The
/// drawing is kept while they are still.
pub(super) fn draw(
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    colour: &str,
    turn: f32,
    nbt: &Compound,
) {
    const X: [f32; 3] = [1.0, 0.0, 0.0];
    const Y: [f32; 3] = [0.0, 1.0, 0.0];
    let open = viewers(nbt) > 0;
    let moved = LIDS.with_borrow(|m| m.get(&pos).map(|(_, l)| *l));
    let partial = draw.partial();
    let (lid, drawers) = moved.map_or((0.0, 0.0), |l| l.at(partial));
    draw.push();
    draw.rotate_about(Y, turn, [0.5; 3]);
    if let Some(key) = states::partial(&format!("part_toolbox_lid_{colour}")) {
        draw.push();
        draw.rotate_about(X, 135.0 * lid, [0.0, 6.0 / 16.0, 12.0 / 16.0]);
        states::draw_block(&mut *draw, key, &[("facing", "up")]);
        draw.pop();
    }
    if let Some(key) = states::partial("part_toolbox_drawer") {
        for offset in [0.0, 1.0] {
            draw.push();
            draw.translate([0.0, offset / 8.0, -drawers * 0.175 * (2.0 - offset)]);
            states::draw_block(&mut *draw, key, &[("facing", "up")]);
            draw.pop();
        }
    }
    draw.pop();
    if moved.unwrap_or_default().at_rest(open) {
        draw.keep();
    }
}
