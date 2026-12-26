//! What clients draw of item drains (`ItemDrainRenderer`): the fluid in the drain's basin, the
//! stack crossing it, rolling as it goes, and the stream running out of one being emptied. The server shows a drain's stack in its block
//! entity data (`DRAIN_ITEM`) each tick it changes.

use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::client::{fluid_box, only_tank, segments, segments_move};
use crate::glue::logistics::names;
use crate::platform::{ClientHost, Compound, ItemDisplayContext, Tag};
use create_engine::drain::running_out;
use create_engine::kinetics::Dir;
use create_engine::spout::{FILLING_TIME, stream_radius};
use create_engine::tank::Fluid;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The key of a drain's stack in its block entity data: a list of its item, count, position,
/// position a tick ago and way (`Dir` index), and while it is emptied the fluid's key and the
/// game time its cycle started; empty while it holds nothing.
pub const DRAIN_ITEM: &str = "DrainItem";

/// A drain by level and position.
type Shown = (usize, [i32; 3]);

thread_local! {
    /// What each drain's block entity last showed, by level and position.
    static SHOWN: RefCell<HashMap<Shown, Vec<Tag>>> = RefCell::new(HashMap::new());
    /// The items seen on drains that lie flat: drawn once, they needn't be again.
    static FLAT: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub(super) fn reset() {
    SHOWN.with_borrow_mut(HashMap::clear);
    FLAT.with_borrow_mut(HashSet::clear);
}

pub(super) fn forget(dim: usize, pos: [i32; 3]) {
    SHOWN.with_borrow_mut(|shown| {
        shown.remove(&(dim, pos));
    });
}

/// A drain's stack as its clients are sent it.
fn held_tags(h: &create_engine::drain::Held) -> Vec<Tag> {
    vec![
        Tag::String(names::shown(&h.item, names::SHOWN_MAX).as_ref().into()),
        Tag::Int(i32::from(h.count)),
        Tag::Float(h.position.to_bits()),
        Tag::Float(h.prev.to_bits()),
        Tag::Int(h.from as i32),
    ]
}

/// Drains whose stack moved or changed show it again.
pub(super) fn send(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    let time = lv.game_time();
    let now: Vec<([i32; 3], Vec<Tag>)> = with_world(|w| {
        w.dims[dim]
            .drains
            .iter()
            .map(|(p, d)| {
                let c = d.held.as_ref().map_or_else(Vec::new, |h| {
                    let mut c = held_tags(h);
                    if d.processing > 0
                        && let Some((fluid, left)) =
                            crate::glue::processing::recipes::with(|r| running_out(d, &r.emptying))
                                .flatten()
                    {
                        let key = fluid.key();
                        c.push(Tag::String(names::shown_fluid(&key).as_ref().into()));
                        c.push(Tag::Long(time - i64::from(FILLING_TIME - left)));
                    }
                    c
                });
                (*p, c)
            })
            .collect()
    })
    .unwrap_or_default();
    let changed: Vec<_> = SHOWN.with_borrow_mut(|shown| {
        shown.retain(|(d, p), _| *d != dim || now.iter().any(|(q, _)| q == p));
        now.into_iter()
            .filter(|(p, c)| shown.get(&(dim, *p)) != Some(c))
            .collect()
    });
    for (pos, c) in changed {
        if lv.host.block_entity(lv.level, pos).is_none() {
            continue;
        }
        SHOWN.with_borrow_mut(|shown| shown.insert((dim, pos), c.clone()));
        let Some(entity) = super::shown_entity(lv, pos) else {
            continue;
        };
        // One seen for the first time may show a stack that left while nothing was noted.
        if c.is_empty()
            && let Some(data) = entity.data(&*lv.host)
            && !matches!(data.get(&DRAIN_ITEM.into()), Some(Tag::List(l)) if !l.is_empty())
        {
            continue;
        }
        let data = Compound::from([(DRAIN_ITEM.into(), Tag::List(c))]);
        let _ = entity.merge_data(&mut *lv.host, data);
    }
}

/// The stack a drain's data shows: item, count, position, previous position, way.
fn shown(entity: crate::platform::BlockEntityDataView<'_>) -> Option<(String, u32, f32, f32, Dir)> {
    let Some(Tag::List(l)) = entity.nbt().get(&DRAIN_ITEM.into()) else {
        return None;
    };
    let [
        Tag::String(item),
        Tag::Int(count),
        Tag::Float(position),
        Tag::Float(prev),
        Tag::Int(from),
        ..,
    ] = l.as_slice()
    else {
        return None;
    };
    Some((
        item.to_string_lossy(),
        (*count).max(1) as u32,
        crate::glue::finite_f32(f32::from_bits(*position)),
        crate::glue::finite_f32(f32::from_bits(*prev)),
        Dir::from_index((*from).clamp(0, 5))?,
    ))
}

/// The fluid running out of the drain's item, and when its cycle started.
fn stream(nbt: &Compound) -> Option<(Fluid, i64)> {
    let Some(Tag::List(l)) = nbt.get(&DRAIN_ITEM.into()) else {
        return None;
    };
    let [.., Tag::String(fluid), Tag::Long(start)] = l.as_slice() else {
        return None;
    };
    Some((Fluid::of_key(&fluid.to_string_lossy())?, *start))
}

/// Whether a drain's stack, fluid or stream moves this frame. A stack standing upright faces the
/// camera.
pub(super) fn animated(pos: [i32; 3], entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    stream(entity.nbt()).is_some()
        || shown(entity)
            .is_some_and(|(id, _, p, q, _)| p != q || !FLAT.with_borrow(|f| f.contains(&id)))
        || segments_move(pos, only_tank(entity.nbt()).as_slice())
}

/// `ItemDrainRenderer.renderFluid`: the fluid in the drain's basin, from its block entity data.
fn draw_fluid(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    pos: [i32; 3],
    nbt: &Compound,
) {
    let now = draw.animation_time();
    for (fluid, level) in segments(pos, 1, only_tank(nbt).as_slice(), now) {
        let (min, max) = (2.0 / 16.0, 14.0 / 16.0);
        let y = 5.0 / 16.0;
        let top = y + 7.0 / 16.0 * level;
        fluid_box(draw, fluid, 1, [min, y, min], [max, top, max]);
    }
}

/// `ItemDrainRenderer`: its fluid, the stream into it and the stack crossing it.
pub(super) fn draw(host: &dyn ClientHost, event: &mut crate::glue::Submit<'_>) {
    draw_fluid(&mut *event.draw, event.pos, event.entity.nbt());
    if let Some((fluid, start)) = stream(event.entity.nbt()) {
        let draw = &mut *event.draw;
        let gone = (draw.game_time() - start) as f32 + draw.partial();
        let r = stream_radius(FILLING_TIME as f32 - gone);
        if r > 0.0 {
            let (min, max) = ([0.5 - r, 0.25 + r, 0.5 - r], [0.5 + r, 1.0 - r, 0.5 + r]);
            fluid_box(draw, fluid, 1, min, max);
        }
    }
    let Some((item, count, position, prev, from)) = shown(event.entity) else {
        return;
    };
    if from.axis() == create_engine::kinetics::Axis::Y {
        return;
    }
    let Some(stack) = crate::glue::logistics::items::stack_of(host, &item, 1) else {
        return;
    };
    let block = host.item_uses_block_light(&stack, ItemDisplayContext::Fixed);
    let upright = crate::glue::logistics::upright(host, &item);
    if !upright {
        FLAT.with_borrow_mut(|f| f.insert(item));
    }
    let eye = host
        .camera()
        .map(|c| [0, 1, 2].map(|k| (c.position[k] - f64::from(event.pos[k])) as f32));
    let draw = &mut *event.draw;
    let t = draw.partial();
    let offset = prev + (position - prev) * t;
    let o = from.offset().map(|v| v as f32);
    draw.push();
    draw.translate([0.5, 15.0 / 16.0, 0.5]);
    // Toward the side it leaves by, from the middle.
    let along = offset - 0.5;
    draw.translate([o[0] * along, 0.0, o[2] * along]);
    if upright {
        draw.translate([0.0, 3.0 / 32.0, 0.0]);
    }
    // It rolls as it goes (`verticalAngle`).
    let positive = if from.positive() { 1.0 } else { -1.0 };
    let angle = positive * offset * 360.0;
    if from.axis() != create_engine::kinetics::Axis::X {
        draw.rotate_about([1.0, 0.0, 0.0], angle, [0.0; 3]);
    }
    if from.axis() != create_engine::kinetics::Axis::Z {
        draw.rotate_about([0.0, 0.0, 1.0], -angle, [0.0; 3]);
    }
    if upright {
        if let Some(eye) = eye {
            let from_eye = [
                0.5 + o[0] * along - eye[0],
                0.5 - eye[1],
                0.5 + o[2] * along - eye[2],
            ];
            let turn = create_engine::drain::facing_turn(from_eye, from.axis(), angle);
            draw.rotate_about([0.0, 1.0, 0.0], turn, [0.0; 3]);
        }
        draw.translate([0.0, 0.0, -1.0 / 16.0]);
    }
    let copies = ((count as f32).log2() as u32) / 2;
    for _ in 0..=copies {
        draw.push();
        draw.scale([0.5, 0.5, 0.5]);
        if !block && !upright {
            draw.rotate_about([1.0, 0.0, 0.0], 90.0, [0.0; 3]);
        }
        draw.item(&stack, ItemDisplayContext::Fixed, None, 0);
        draw.pop();
        if !upright {
            if !block {
                draw.rotate_about([0.0, 1.0, 0.0], 10.0, [0.0; 3]);
            }
            draw.translate([0.0, if block { 1.0 / 64.0 } else { 1.0 / 16.0 }, 0.0]);
        } else {
            draw.translate([0.0, 0.0, -1.0 / 16.0]);
        }
    }
    draw.pop();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::logistics::names::testing::{assert_drawn_the_same, chestplate, written};

    #[test]
    fn a_long_item_on_a_drain_is_shown_short() {
        let held = create_engine::drain::Held {
            item: chestplate(),
            count: 1,
            position: 0.5,
            prev: 0.5,
            from: Dir::West,
        };
        let sent = Compound::from([(DRAIN_ITEM.into(), Tag::List(held_tags(&held)))]);
        let got = written(&sent);
        let Some(Tag::List(l)) = got.get(&DRAIN_ITEM.into()) else {
            panic!("a list");
        };
        assert_drawn_the_same(&names::read(l.first()).unwrap(), names::SHOWN_MAX);
    }
}
