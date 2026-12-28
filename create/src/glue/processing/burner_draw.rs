//! The blaze in a blaze burner, as a client draws it (`BlazeBurnerRenderer.renderShared`): its
//! head by heat, bobbing and turned to the nearest player (or to its facing while it heats a
//! basin), the rods floating around it, and the flame scrolling under a basin. The head's turn
//! and its sinking under a basin are run on in client ticks (`BlazeBurnerBlockEntity
//! .tickAnimation`); the cage is the block's own model.

use crate::glue::states;
use crate::platform::{
    BlockEntityDrawContext, ClientHost, ModelRef, TerrainModelOptions, TerrainUvShift,
};
use create_engine::Block;
use create_engine::burner::{Burner, player_angle, shortest_angle};
use create_engine::fan::Heat;
use create_engine::kinetics::Dir;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// `AllPartialModels.BLAZE_BURNER_FLAME`, a standalone model (its texture scrolls).
pub const FLAME_MODEL: &str = "create:block/blaze_burner/flame";
/// Our model naming the scrolling sprites, so they are stitched (`flame_scroll_model`).
pub const FLAME_SCROLLS_MODEL: &str = "create:block/blaze_burner_flame_scrolls";
/// The flame's sprite and the sprites scrolled over it (`AllSpriteShifts.BURNER_FLAME`,
/// `SUPER_BURNER_FLAME`), twice its size.
const FLAME_SPRITE: &str = "create:block/blaze_burner_flame";
const FLAME_SCROLL: &str = "create:block/blaze_burner_flame_scroll";
const SUPER_FLAME_SCROLL: &str = "create:block/blaze_burner_flame_superheated_scroll";
/// `LightTexture.FULL_BRIGHT`.
const FULL_BRIGHT: u32 = 0xF0F0;

/// One burner's animation: `headAngle` and `headAnimation`, this tick's and the last, and its
/// client-side `stockKeeper` with the lazy tick that sets it.
#[derive(Clone, Copy, Debug)]
struct Head {
    burner: Burner,
    angle: f32,
    last_angle: f32,
    sink: f32,
    last_sink: f32,
}

/// A structure and an offset in it.
type Place = ([i32; 3], [i32; 3]);

impl Head {
    fn facing(facing: Dir) -> Head {
        let a = front_angle(facing);
        Head {
            burner: Burner::default(),
            angle: a,
            last_angle: a,
            sink: 0.0,
            last_sink: 0.0,
        }
    }
}

/// A burner came to this client: it burns from now on, drawn or not.
pub(super) fn came(pos: [i32; 3], facing: Dir) {
    HEADS.with_borrow_mut(|h| {
        h.entry(pos).or_insert_with(|| Head::facing(facing));
    });
}

thread_local! {
    static HEADS: RefCell<HashMap<[i32; 3], Head>> = RefCell::new(HashMap::new());
    static FLAME: Cell<Option<ModelRef>> = const { Cell::new(None) };
    /// The burners drawn on moving structures, by structure and offset.
    static CARRIED: RefCell<HashMap<Place, Carried>> = RefCell::new(HashMap::new());
}

/// A burner on a structure: its centre in the world, how far it came in a tick, and the tick it was
/// last drawn at.
struct Carried {
    at: [f64; 3],
    by: [f64; 3],
    tick: i64,
}

/// The burner `of` holding a blaze is drawn at `at` in tick `tick`.
pub fn carried_at(of: Place, at: [f64; 3], tick: i64) {
    CARRIED.with_borrow_mut(|c| {
        let was = c.entry(of).or_insert(Carried {
            at,
            by: [0.0; 3],
            tick,
        });
        if tick != was.tick {
            let ticks = (tick - was.tick).max(1) as f64;
            *was = Carried {
                at,
                by: [0, 1, 2].map(|i| (at[i] - was.at[i]) / ticks),
                tick,
            };
        }
    });
}

/// `BlazeBurnerMovementBehaviour.tick`'s smoke of those drawn in the last ticks.
fn tick_carried(client: &mut dyn ClientHost) {
    if CARRIED.with_borrow(HashMap::is_empty) {
        return;
    }
    let host = &*client;
    let now = host
        .level(host.dimension())
        .and_then(|l| l.game_time(host))
        .unwrap_or(0);
    let shown: Vec<_> = CARRIED.with_borrow_mut(|c| {
        c.retain(|_, b| (0..=2).contains(&(now - b.tick)));
        c.values().map(|b| (b.at, b.by)).collect()
    });
    for (at, by) in shown {
        super::fx::riding_burner(client, at, by);
    }
}

/// The flame's model, resolved after each resource load.
pub fn models_baked(host: &mut dyn ClientHost) {
    let model = crate::platform::Identifier::parse(FLAME_MODEL)
        .ok()
        .and_then(|id| host.render_assets().model(&id).ok());
    if model.is_none() {
        crate::create_log!("[create] the blaze burner's flame model did not resolve");
    }
    FLAME.set(model);
}

/// The client left its world.
pub fn reset() {
    CARRIED.take();
    HEADS.with_borrow_mut(HashMap::clear);
}

/// `AngleHelper.horizontalAngle(facing) + 180`: the angle the head faces its front at.
pub fn front_angle(facing: Dir) -> f32 {
    let horizontal = match facing {
        Dir::West => -90.0,
        Dir::North => 180.0,
        Dir::East => -270.0,
        _ => 0.0,
    };
    (horizontal + 180.0f32).rem_euclid(360.0)
}

/// The player a blaze looks at: this client's, unless they are invisible.
pub fn watched(host: &dyn ClientHost) -> Option<[f64; 3]> {
    let player = host.local_player()?;
    let e = player.entity();
    (e.is_invisible(host) != Some(true))
        .then(|| e.position(host))
        .flatten()
}

/// Whether a basin or a fluid tank is over `pos` (`isValidBlockAbove`).
fn heats_above(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    let above = [pos[0], pos[1] + 1, pos[2]];
    let block = host
        .level(host.dimension())
        .and_then(|l| l.block_state(host, above))
        .and_then(|state| crate::glue::client_state(host, state))
        .map(|(block, _)| block);
    block.is_some_and(create_engine::fan::stands_over_burner)
}

/// `BlazeBurnerBlockEntity.getStockTicker`: a stock ticker on one of the burner's sides.
fn beside_ticker(host: &dyn ClientHost, pos: [i32; 3]) -> bool {
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    [[1, 0], [-1, 0], [0, 1], [0, -1]].iter().any(|[dx, dz]| {
        level
            .block_state(host, [pos[0] + dx, pos[1], pos[2] + dz])
            .and_then(|state| crate::glue::client_state(host, state))
            .map(|(block, _)| block)
            == Some(Block::StockTicker)
    })
}

/// The lazy tick (rate 10) of every burner here, which finds a stock ticker beside it
/// (`lazyTick`), then `tickAnimation` for each: the head turns to the local player while idle, to
/// its front while it heats something; it sinks under a basin. Each burns with its particles
/// (`spawnParticles`). All of it is the block entity's tick: nothing while the game is paused or
/// frozen.
pub fn tick(client: &mut dyn ClientHost) {
    if !crate::glue::kinetics::client_entities_tick() {
        return;
    }
    tick_carried(client);
    let positions: Vec<[i32; 3]> = HEADS.with_borrow(|h| h.keys().copied().collect());
    if positions.is_empty() {
        return;
    }
    let host: &dyn ClientHost = &*client;
    let level = host.level(host.dimension());
    let player = watched(host);
    let mut burning = Vec::new();
    for pos in positions {
        let info = level
            .and_then(|l| l.block_state(host, pos))
            .and_then(|state| crate::glue::client_state(host, state));
        let Some((Block::BlazeBurner, info)) = info else {
            HEADS.with_borrow_mut(|h| h.remove(&pos));
            continue;
        };
        let heat = info.heat.unwrap_or(Heat::None);
        let active = heat >= Heat::Fading && heats_above(host, pos);
        HEADS.with_borrow_mut(|h| {
            let Some(head) = h.get_mut(&pos) else {
                return;
            };
            head.burner.lazy_tick(|| beside_ticker(host, pos));
            head.last_angle = head.angle;
            head.last_sink = head.sink;
            if active {
                // `chase(.., .125f, Chaser.EXP)`.
                let target = front_angle(info.facing.unwrap_or(Dir::South));
                head.angle += shortest_angle(head.angle, target) * 0.125;
            } else {
                // `chase(target, .25f, Chaser.exp(5))`.
                let target = player.map_or(0.0, |p| {
                    player_angle(std::array::from_fn(|i| p[i] - f64::from(pos[i]) - 0.5))
                });
                head.angle += (shortest_angle(head.angle, target) * 0.25).clamp(-5.0, 5.0);
            }
            // `headAnimation.chase(active ? 1 : 0, .25f, Chaser.exp(.25f))`.
            let to = if active { 1.0 } else { 0.0 };
            head.sink += ((to - head.sink) * 0.25).clamp(-0.25, 0.25);
        });
        burning.push((pos, heat));
    }
    for (pos, heat) in burning {
        super::fx::burner(client, pos, heat);
    }
}

/// `renderShared` for the burner at `pos` of `heat` facing `facing`; a stock keeper (`stockKeeper`,
/// found by its lazy tick, or `keeper` for a burner drawn in a screen's scene) is lit at least as
/// a fading blaze (`getHeatLevelForRender`) and wears the logistics hat.
pub fn draw(
    draw: &mut dyn BlockEntityDrawContext,
    pos: [i32; 3],
    heat: Heat,
    facing: Dir,
    goggles: bool,
    keeper: bool,
) {
    if heat == Heat::None {
        return;
    }
    let head = HEADS.with_borrow_mut(|h| *h.entry(pos).or_insert_with(|| Head::facing(facing)));
    let partial = draw.partial();
    let angle = head.last_angle + (head.angle - head.last_angle) * partial;
    let animation = (head.last_sink + (head.sink - head.last_sink) * partial) * 0.175;
    // `renderTick`: the render time, set apart per burner (`hashCode % 13`).
    let hash = (pos[0].wrapping_mul(31).wrapping_add(pos[1]))
        .wrapping_mul(31)
        .wrapping_add(pos[2]);
    let mut burner = head.burner;
    burner.stock_keeper |= keeper;
    let heat = burner.render_heat(heat);
    let wear = Wear {
        goggles,
        hat: burner.stock_keeper.then_some("part_logistics_hat"),
    };
    shared(draw, heat, angle, animation, true, wear, hash);
}

/// `renderInContraption`: a burner carried by a moving structure, its blaze at least fading,
/// its head at `angle`, with no flame, the goggles it wore and a conductor's train hat. `hash`
/// sets its bobbing apart.
pub fn draw_moving(
    draw: &mut dyn BlockEntityDrawContext,
    heat: Heat,
    angle: f32,
    goggles: bool,
    conductor: bool,
    hash: i32,
) {
    let heat = heat.max(Heat::Fading);
    let wear = Wear {
        goggles,
        hat: conductor.then_some("part_train_hat"),
    };
    shared(draw, heat, angle, 0.0, false, wear, hash);
}

/// What the blaze wears: goggles (`drawGoggles`) and a hat's partial (`drawHat`).
#[derive(Clone, Copy)]
struct Wear {
    goggles: bool,
    hat: Option<&'static str>,
}

/// `renderShared`: the head at `angle`, sunk by `animation`, its rods, and (when it may and
/// something is above) its flame.
fn shared(
    draw: &mut dyn BlockEntityDrawContext,
    heat: Heat,
    angle: f32,
    animation: f32,
    can_draw_flame: bool,
    wear: Wear,
    hash: i32,
) {
    let Wear { goggles, hat } = wear;
    let above = animation > 0.125;
    let time = draw.animation_time() as f32;
    let tick = time + (hash % 13) as f32 * 16.0;
    let mult = if heat >= Heat::Fading { 64.0 } else { 16.0 };
    let tau = std::f32::consts::TAU;
    let bob = |phase: f32| ((tick / 16.0 + phase) % tau).sin() / mult;
    let pi = std::f32::consts::PI;
    let (offset, offset1, offset2) = (bob(0.0), bob(pi), bob(pi / 2.0));
    let head_y = offset - animation * 0.75;

    let model = match heat {
        Heat::Seething if above => "part_blaze_super_active",
        Heat::Seething => "part_blaze_super",
        Heat::Kindled if above => "part_blaze_active",
        Heat::Fading | Heat::Kindled => "part_blaze_idle",
        _ => "part_blaze_inert",
    };
    draw.set_light(FULL_BRIGHT);
    if let Some(part) = states::partial(model) {
        draw.push();
        draw.translate([0.0, head_y, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], angle, [0.5; 3]);
        crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
        draw.pop();
    }
    // `drawGoggles`: on the head, smaller on the inert one.
    let goggles = goggles
        .then(|| {
            states::partial(if model == "part_blaze_inert" {
                "part_blaze_goggles_small"
            } else {
                "part_blaze_goggles"
            })
        })
        .flatten();
    if let Some(part) = goggles {
        draw.push();
        draw.translate([0.0, head_y + 0.5, 0.0]);
        draw.rotate_about([0.0, 1.0, 0.0], angle, [0.5; 3]);
        crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
        draw.pop();
    }
    // `drawHat`: on the head, smaller on the inert one.
    if let Some(part) = hat.and_then(states::partial) {
        draw.push();
        if model == "part_blaze_inert" {
            draw.translate([0.0, head_y + 0.5, 0.0]);
            draw.translate([0.5, 0.5, 0.5]);
            draw.scale([0.75, 0.75, 0.75]);
            draw.translate([-0.5, -0.5, -0.5]);
        } else {
            draw.translate([0.0, head_y + 0.75, 0.0]);
        }
        draw.rotate_about([0.0, 1.0, 0.0], angle + 180.0, [0.5; 3]);
        draw.translate([0.5, 0.0, 0.5]);
        crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
        draw.pop();
    }
    if heat >= Heat::Fading {
        let seething = heat == Heat::Seething;
        let (small, large) = if seething {
            ("part_blaze_super_rods_small", "part_blaze_super_rods_large")
        } else {
            ("part_blaze_rods_small", "part_blaze_rods_large")
        };
        for (name, y) in [
            (small, offset1 + animation + 0.125),
            (large, offset2 + animation - 3.0 / 16.0),
        ] {
            if let Some(part) = states::partial(name) {
                draw.push();
                draw.translate([0.0, y, 0.0]);
                crate::glue::states::draw_block(&mut *draw, part, &[("facing", "up")]);
                draw.pop();
            }
        }
        if can_draw_flame
            && above
            && let Some(flame) = FLAME.get()
        {
            // `shiftUVScrolling`: half the scrolling sprite slides by, at a speed by heat.
            let speed = 1.0 / 32.0 + 1.0 / 64.0 * heat as u8 as f32;
            let v = (speed * time).fract() / 2.0;
            let u = (speed * time / 2.0).fract() / 2.0;
            let target = if seething {
                SUPER_FLAME_SCROLL
            } else {
                FLAME_SCROLL
            };
            let shift = TerrainUvShift::new(FLAME_SPRITE, target, [0.5, 0.5], [u, v]);
            draw.push();
            draw.rotate_about([0.0, 1.0, 0.0], angle, [0.5; 3]);
            let options = TerrainModelOptions::default().with_uv_shift(shift);
            let _ = draw.terrain_model(flame, options);
            draw.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::kinetics::set_client_time;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;

    /// The client still ticks while the game is paused or frozen; the level's time stands, and
    /// with it the burner's block entity.
    #[test]
    fn a_burner_throws_nothing_while_the_level_stands() {
        isolated_assembly(
            "glue::processing::burner_draw::tests::a_burner_throws_nothing_while_the_level_stands",
            || {
                const BURNER: &str = "create:blaze_burner[blaze=kindled,facing=north]";
                let (mut s, world) = TestServer::with_create(&[(BURNER, 0)], &[]);
                with_test_world(world, || {
                    let pos = [2, 64, 1];
                    s.place(pos, BURNER);
                    let head = Head {
                        burner: Burner::default(),
                        angle: 90.0,
                        last_angle: 90.0,
                        sink: 0.0,
                        last_sink: 0.0,
                    };
                    HEADS.with_borrow_mut(|h| h.insert(pos, head));
                    let angle = || HEADS.with_borrow(|h| h[&pos].angle);
                    // Frozen: its time is the last one's. Paused: it has none.
                    set_client_time(Some(5));
                    for time in [Some(5), None] {
                        for _ in 0..200 {
                            set_client_time(time);
                            tick(&mut s);
                        }
                        assert!(s.thrown.is_empty(), "{time:?}");
                        assert_eq!(angle(), 90.0);
                    }
                    for t in 6..206 {
                        set_client_time(Some(t));
                        tick(&mut s);
                    }
                    assert!(!s.thrown.is_empty());
                    assert_ne!(angle(), 90.0);
                });
            },
        );
    }
}
