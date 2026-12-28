//! What a schematicannon has in the air (`SchematicannonRenderer.renderLaunchedBlocks`): its
//! clients are told of each shot once, in its block entity's data, and work out where it is from
//! the game time. The shot's block or item flies, the barrel kicks and its mouth puffs.

use super::{interned, ints, text};
use crate::glue::names::Named as _;
use crate::platform::{
    BlockEntityDrawContext, BlockState, ClientHost, Compound, Host, ItemDisplayContext, ItemStack,
    ParticleKey, ParticleOptions, Registrar, Tag,
};
use create_engine::schematicannon::{Cannon, Flying, Shot};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

/// The key in a cannon's block entity data for what it has in the air.
pub(super) const FLIGHTS: &str = "Flights";
/// `SchematicannonRenderer.getViewDistance`.
pub(super) const VIEW_DISTANCE: f64 = 128.0;
/// A shot told of later than this many ticks after it was fired puffs no more.
const PUFFS_FOR: f64 = 5.0;

static CLOUD: OnceLock<ParticleKey> = OnceLock::new();

/// A puff to come: its cannon and the way to its barrel's mouth.
type Puff = ([i32; 3], [f64; 3]);

#[derive(Default)]
struct Puffs {
    /// The last shot of each cannon that puffed, by when it was fired.
    last: HashMap<[i32; 3], i64>,
    due: Vec<Puff>,
}

thread_local! {
    static PUFFS: RefCell<Puffs> = RefCell::new(Puffs::default());
}

pub(super) fn register(r: &mut dyn Registrar) {
    let _ = CLOUD.set(r.particle_key("minecraft:cloud"));
}

pub(super) fn reset() {
    PUFFS.with_borrow_mut(|p| *p = Puffs::default());
}

/// Which shots `c` has in the air, to tell whether its clients know them all.
pub(super) fn last_fired(c: &Cannon) -> Option<([i32; 3], u64)> {
    c.flying.last().map(|f| (f.target, f.land_at))
}

fn told(host: &dyn Host, f: &Flying) -> Tag {
    let what = if f.entity.is_some() {
        ("Item", f.stack.as_ref().map(|(id, _)| id.clone()))
    } else if f.belt_to.is_some() {
        // A shaft for the belt.
        ("Block", Some("create:shaft".to_owned()))
    } else {
        (
            "Block",
            interned(f.state).and_then(|s| host.block_state_string(s)),
        )
    };
    let [x, y, z] = f.target;
    let total = i32::try_from(f.total).unwrap_or(i32::MAX);
    Tag::compound([
        ("Way", Tag::IntArray(vec![x, y, z, total])),
        ("Lands", Tag::Long(f.land_at as i64)),
        (
            what.0,
            Tag::String(what.1.unwrap_or_default().as_str().into()),
        ),
    ])
}

/// `c`'s flights for its clients.
pub(super) fn flights(host: &dyn Host, c: &Cannon) -> Tag {
    Tag::List(c.flying.iter().map(|f| told(host, f)).collect())
}

/// A shot told of, as it is at `now`, and when it was fired.
fn read(c: &Compound, now: f64) -> Option<(Shot, i64)> {
    let &[x, y, z, total] = ints(c.get(&"Way".into())).as_slice() else {
        return None;
    };
    let Some(Tag::Long(lands)) = c.get(&"Lands".into()) else {
        return None;
    };
    let total = u32::try_from(total).ok()?;
    let fired = Shot::fired_at(*lands, total);
    let shot = Shot {
        target: [x, y, z],
        total,
        gone: now - fired as f64,
    };
    Some((shot, fired))
}

/// Draws what the cannon of `event` has in the air. Returns its barrel's recoil and whether
/// anything is still to be drawn anew in the next frame.
pub(super) fn draw(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) -> (f32, bool) {
    let Some(Tag::List(list)) = event.entity.nbt().get(&FLIGHTS.into()) else {
        return (0.0, false);
    };
    let now = event.draw.game_time() as f64 + f64::from(event.draw.partial());
    let (mut recoil, mut busy) = (0.0f64, false);
    for tag in list {
        let Tag::Compound(c) = tag else { continue };
        let Some((shot, fired)) = read(c, now) else {
            continue;
        };
        busy |= shot.gone < f64::from(shot.total);
        if !shot.flies() {
            continue;
        }
        recoil = recoil.max(shot.recoil());
        if shot.gone < PUFFS_FOR {
            puff(event.pos, &shot, fired);
        }
        draw_shot(host, &mut *event.draw, event.pos, &shot, c);
    }
    (recoil as f32, busy)
}

fn draw_shot(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    shot: &Shot,
    c: &Compound,
) {
    let flight = shot.flight(pos);
    let turn = flight.degrees as f32;
    draw.push();
    draw.translate(flight.at.map(|v| v as f32));
    draw.rotate_about([0.0, 1.0, 0.0], turn, [0.125; 3]);
    draw.rotate_about([1.0, 0.0, 0.0], turn, [0.125; 3]);
    if c.contains_key(&"Item".into()) {
        draw.scale([1.2; 3]);
        if let Some(stack) = stack(host, &text(c.get(&"Item".into()))) {
            draw.item(&stack, ItemDisplayContext::Ground, None, 0);
        }
    } else if let Some(state) = host.block_state_id(&text(c.get(&"Block".into()))) {
        draw.scale([0.3; 3]);
        // `renderSingleBlock`: a chest and its like as their items look.
        match drawn_as_item(host, state) {
            Some(stack) => {
                draw.translate([0.5; 3]);
                draw.item(&stack, ItemDisplayContext::None, None, 0);
            }
            None => {
                draw.block(state);
            }
        }
    }
    draw.pop();
}

fn stack(host: &dyn ClientHost, id: &str) -> Option<ItemStack> {
    let c = Compound::from_iter([
        ("id".into(), Tag::String(id.into())),
        ("count".into(), Tag::Int(1)),
    ]);
    (!id.is_empty()).then(|| ItemStack::from_nbt(host, &c))?
}

/// The item of a block that is not Create's and whose own model shows nothing.
fn drawn_as_item(host: &dyn ClientHost, state: BlockState) -> Option<ItemStack> {
    let name = state.block().name(host);
    if name.starts_with("create:") {
        return None;
    }
    let assets = host.render_assets();
    let models = assets.block_state_models(state).ok()?;
    let mut models = models.iter().filter_map(|k| assets.baked_model(k).ok());
    if models.any(|m| m.quads().next().is_some()) {
        return None;
    }
    stack(host, &name)
}

fn puff(pos: [i32; 3], shot: &Shot, fired: i64) {
    PUFFS.with_borrow_mut(|p| {
        if p.last.get(&pos).is_none_or(|last| *last < fired) {
            p.last.insert(pos, fired);
            p.due.push((pos, shot.muzzle(pos)));
        }
    });
}

/// Ten clouds for each shot, from the barrel's mouth.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let due = PUFFS.with_borrow_mut(|p| std::mem::take(&mut p.due));
    let Some(&cloud) = CLOUD.get() else { return };
    let options = ParticleOptions::simple(cloud);
    for (pos, mouth) in due {
        let way = [mouth[0] * 0.01, (mouth[1] + 1.0) * 0.01, mouth[2] * 0.01];
        for _ in 0..10 {
            let at = [0, 1, 2].map(|i| {
                let from = f64::from(pos[i]) + mouth[i] + if i == 1 { 1.0 } else { 0.0 };
                from + f64::from(crate::glue::processing::fx::random()) - way[i] * 40.0
            });
            host.add_particle(&options, at, way);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shot_told_of_is_read_as_it_flies() {
        let shot = Compound::from_iter([
            ("Way".into(), Tag::IntArray(vec![4, 70, -9, 12])),
            ("Lands".into(), Tag::Long(113)),
        ]);
        let (seen, fired) = read(&shot, 102.5).unwrap();
        assert_eq!(fired, 100);
        assert_eq!((seen.target, seen.total), ([4, 70, -9], 12));
        assert_eq!(seen.gone, 2.5);
        assert!(seen.flies());
        assert!(!read(&shot, 112.0).unwrap().0.flies());
        assert!(read(&Compound::new(), 0.0).is_none());
    }

    #[test]
    fn each_shot_puffs_once() {
        reset();
        let shot = |gone| Shot {
            target: [0, 70, 9],
            total: 12,
            gone,
        };
        let due = || PUFFS.with_borrow(|p| p.due.len());
        puff([0, 60, 0], &shot(0.5), 100);
        puff([0, 60, 0], &shot(1.5), 100);
        assert_eq!(due(), 1);
        puff([0, 60, 0], &shot(0.5), 110);
        puff([5, 60, 0], &shot(0.5), 110);
        assert_eq!(due(), 3);
        reset();
        assert_eq!(due(), 0);
    }
}
