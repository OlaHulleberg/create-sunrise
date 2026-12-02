//! Cart contraptions as players see them (`OrientedContraptionEntity`'s drawing): each block a
//! cart contraption carries is a vanilla block display the server keeps where the block is, turned
//! with the cart. Clients draw them with the game's own block models and light, gliding between
//! ticks (`teleport_duration`). An actor a cart carries has its moving parts as displays of
//! their partials too (`contraptions::actor_draw`, Create's `ActorVisual`s): drill heads, harvester
//! blades and roller wheels turn as the cart moves their way, saw blades run, deployers stroke as
//! they pass block centres.
//!
//! What their block entities draw that a display cannot is one `create:train_contents` entity
//! beside the displays (`contents_draw`).
//!
//! Carriages are not drawn here: their stand-ins' renderer draws them (`carriage_renderer`). The
//! displays an older version made for them and the seat stand-ins of ours that come back from a
//! save are discarded (`sweep`).
//!
//! A cart's displays are never saved as Create's: one that comes back with its chunk is discarded
//! and made again from the cart (`sweep`).

use super::super::server::ServerLevel;
use crate::glue::contraptions::actor_draw::{self, Doing, Poses};
use crate::platform::{Compound, Tag, Transformation};
use create_engine::Block;
use create_engine::parts::StateInfo;
use std::cell::RefCell;
use std::collections::HashMap;

/// The tag on the displays.
pub const TAG: &str = "create.carriage";

/// Ticks a display glides to where it was moved (`Display.teleport_duration`).
const GLIDE: i32 = 2;

/// What one cart contraption shows: its displays, each with its pose in the contraption and where
/// they were last put.
struct Shown {
    displays: Vec<(u32, Part)>,
    last: Option<([f64; 3], f32, f32)>,
    /// Each actor's head, blade or wheel turn (degrees), by its block's centre in the contraption.
    rolls: Vec<([f64; 3], f32)>,
}

/// A display's place: its point in the contraption's space, from which the display stands, turned
/// with it; its model's offset and turn there.
#[derive(Clone, Copy)]
struct Part {
    at: [f64; 3],
    translation: [f32; 3],
    left: [f32; 4],
    /// An actor's moving part (`ActorVisual`): the actor's block, its state's facts, its centre in
    /// the contraption's space (unturned) and which of its parts this is.
    actor: Option<(Block, StateInfo, [f64; 3], usize)>,
}

/// What a display group shows: `(level, cart's UUID)`.
type Key = (usize, u128);

thread_local! {
    static SHOWN: RefCell<HashMap<Key, Shown>> = RefCell::new(HashMap::new());
    /// This opening of the world's number (`session_tag`), 0 before the first display.
    static SESSION: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The world closed: its displays are saved with their chunks and discarded when they return.
pub fn forget() {
    SHOWN.with_borrow_mut(HashMap::clear);
    SESSION.set(0);
}

/// Ticks between sweeps for displays and seat stand-ins that came back with their chunks.
const SWEEP_TICKS: i64 = 40;

/// Displays and seat stand-ins of ours from before this world opened (saved with their chunk
/// and back with it) are discarded: those made since carry this opening's tag. The game tells
/// mods of no display joining from a save and lists none among a level's entities, so a kill
/// by selector finds them.
fn sweep(lv: &mut ServerLevel<'_>) {
    let now = session_tag();
    for (kind, tag) in [
        ("minecraft:block_display", TAG),
        ("minecraft:item_display", TAG),
        ("minecraft:text_display", TAG),
        ("minecraft:item_display", super::riding::TAG),
    ] {
        lv.run_command(&format!("kill @e[type={kind},tag={tag},tag=!{now}]"));
    }
    // A group missing a display (killed by a command) is made again at the next tick.
    let dim = lv.dim;
    let broken: Vec<Key> = SHOWN.with_borrow(|s| {
        s.iter()
            .filter(|(k, v)| {
                k.0 == dim && v.displays.iter().any(|(d, _)| lv.host.entity(*d).is_none())
            })
            .map(|(k, _)| *k)
            .collect()
    });
    for k in broken {
        if let Some(shown) = SHOWN.with_borrow_mut(|s| s.remove(&k)) {
            for (id, _) in shown.displays {
                if let Some(e) = lv.host.entity(id) {
                    e.discard(lv.host);
                }
            }
        }
    }
}
/// The tag every display and stand-in made since the world opened carries.
pub fn session_tag() -> String {
    let n = SESSION.get();
    let n = if n == 0 {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        SESSION.set(t);
        t
    } else {
        n
    };
    format!("create.s{n:x}")
}

/// One cart contraption as this tick has it.
struct Now {
    key: Key,
    /// Where it stands (the contraption's pivot), and its rotation's yaw and pitch as a display
    /// takes them.
    at: [f64; 3],
    yaw: f32,
    pitch: f32,
    /// The rotation from the display's turn to the contraption's (its left rotation's half).
    turn: f64,
    loaded: bool,
    /// The contraption's blocks, when it has no displays yet.
    blocks: Option<Vec<([i32; 3], u32)>>,
    /// What the contraption's block entities hold (`actors::storage_to_nbt`), when it has no
    /// displays yet.
    held: Option<Tag>,
}

/// `v` turned `deg` about up (`Ry`).
fn turn_y(v: [f64; 3], deg: f64) -> [f64; 3] {
    let (s, c) = deg.to_radians().sin_cos();
    [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
}

/// `v` turned `deg` about the x axis (`Rx`).
fn turn_x(v: [f64; 3], deg: f64) -> [f64; 3] {
    let (s, c) = deg.to_radians().sin_cos();
    [v[0], v[1] * c - v[2] * s, v[1] * s + v[2] * c]
}

/// The quaternion of `deg` about up, `[x, y, z, w]`.
fn quat_y(deg: f64) -> [f32; 4] {
    let (s, c) = (deg.to_radians() / 2.0).sin_cos();
    [0.0, s as f32, 0.0, c as f32]
}

/// Where a display of `part` stands for `now`: the point turned as the display turns it.
fn place(now: &Now, part: Part) -> [f64; 3] {
    let v = turn_y(turn_x(part.at, f64::from(now.pitch)), -f64::from(now.yaw));
    std::array::from_fn(|i| now.at[i] + v[i])
}

/// The level's tick: displays and seat stand-ins that came back with their chunks are swept.
pub fn tick(lv: &mut ServerLevel<'_>) {
    if lv.game_time() % SWEEP_TICKS == 0 {
        sweep(lv);
    }
}

/// A cart's contraption as `carts` takes it.
pub type CartPose<'a> = (
    u128,
    [f64; 3],
    f32,
    f32,
    f32,
    &'a [([i32; 3], u32)],
    Option<&'a Tag>,
);

/// The cart contraptions of a level after its carts moved (`OrientedContraptionEntity`'s
/// drawing): each cart's UUID, its contraption's pivot (its anchor block's centre), its turn
/// (`Mounted::angle`), pitch and the turn of its initial orientation, drawn
/// `Y(angle - base) · Z(pitch) · Y(base)` about the pivot, and the blocks.
pub fn carts(lv: &mut ServerLevel<'_>, list: Vec<CartPose<'_>>) {
    let dim = lv.dim;
    if list.is_empty() && !SHOWN.with_borrow(|s| s.keys().any(|k| k.0 == dim)) {
        return;
    }
    let now = list
        .into_iter()
        .map(|(uuid, at, angle, pitch, base, blocks, held)| {
            let key = (dim, uuid);
            let shown = SHOWN.with_borrow(|s| s.contains_key(&key));
            // `Ry(angle - base) Rz(pitch) Ry(base)` is `Ry(angle - base - 90) Rx(pitch)
            // Ry(base + 90)`.
            let yaw = -(f64::from(angle) - f64::from(base) - 90.0);
            Now {
                key,
                at,
                yaw: ((yaw + 540.0).rem_euclid(360.0) - 180.0) as f32,
                pitch,
                turn: f64::from(base) + 90.0,
                loaded: false,
                blocks: (!shown).then(|| blocks.to_vec()),
                held: if shown { None } else { held.cloned() },
            }
        })
        .collect();
    sync(lv, now);
}

/// Display groups as they are now: those that came into loaded chunks get their displays, those
/// that moved move them, and those gone or out of reach lose them.
fn sync(lv: &mut ServerLevel<'_>, mut now: Vec<Now>) {
    let dim = lv.dim;
    for n in &mut now {
        n.loaded = lv.is_loaded(n.at.map(|v| v.floor() as i32));
    }
    // Gone, or out of loaded chunks: their displays go.
    let gone: Vec<Key> = SHOWN.with_borrow(|s| {
        s.keys()
            .filter(|k| k.0 == dim)
            .filter(|k| !now.iter().any(|n| n.key == **k && n.loaded))
            .copied()
            .collect()
    });
    for k in gone {
        if let Some(shown) = SHOWN.with_borrow_mut(|s| s.remove(&k)) {
            for (id, _) in shown.displays {
                if let Some(e) = lv.host.entity(id) {
                    e.discard(lv.host);
                }
            }
        }
    }
    for n in now.iter().filter(|n| n.loaded) {
        let known = SHOWN.with_borrow(|s| s.contains_key(&n.key));
        if !known {
            let shown = spawn(lv, n);
            SHOWN.with_borrow_mut(|s| s.insert(n.key, shown));
            continue;
        }
        let pose = (n.at, n.yaw, n.pitch);
        let moved = SHOWN.with_borrow(|s| s.get(&n.key).is_some_and(|v| v.last != Some(pose)));
        if !moved {
            continue;
        }
        let (displays, rolls, motion) = SHOWN.with_borrow_mut(|s| {
            let v = s.get_mut(&n.key).expect("known");
            let motion = v.last.map_or([0.0; 3], |(was, _, _)| {
                std::array::from_fn(|i| n.at[i] - was[i])
            });
            // Each actor's head, blade or wheel turns on by the way it moved
            // (`HarvesterActorVisual.tick`, `DrillActorVisual.tick`).
            if v.last.is_some() {
                let relative = to_carriage(n, motion);
                let mut rolls = std::mem::take(&mut v.rolls);
                for (_, part) in &v.displays {
                    let Some((block, info, centre, 0)) = part.actor else {
                        continue;
                    };
                    let Some(facing) = info.facing else {
                        continue;
                    };
                    let rate = actor_draw::roll_rate(block, facing, relative, false, false);
                    match rolls.iter_mut().find(|r| r.0 == centre) {
                        Some(r) => r.1 = (r.1 + rate) % 360.0,
                        None => rolls.push((centre, rate % 360.0)),
                    }
                }
                v.rolls = rolls;
            }
            v.last = Some(pose);
            (v.displays.clone(), v.rolls.clone(), motion)
        });
        let relative = to_carriage(n, motion);
        for (id, part) in displays {
            let Some(e) = lv.host.entity(id) else {
                continue;
            };
            e.teleport_to(lv.host, place(n, part), Some([n.yaw, n.pitch]));
            if let Some((block, info, centre, i)) = part.actor
                && let Some(d) = lv.host.display(e)
                && let Some(facing) = info.facing
            {
                // Where it acts (`getActiveAreaOffset`), and the way it faces, in the world.
                let o = facing.offset().map(f64::from);
                let reach = create_engine::actors::Kind::of(block).map_or(0.0, |k| k.reach());
                let local: [f64; 3] = std::array::from_fn(|k| centre[k] + o[k] * reach);
                let point = place(
                    n,
                    Part {
                        at: turn_y(local, n.turn),
                        ..part
                    },
                );
                let way = from_carriage(n, o);
                let horizontal = way[1].abs() < way[0].abs().max(way[2].abs());
                let doing = Doing {
                    roll: rolls.iter().find(|r| r.0 == centre).map_or(0.0, |r| r.1),
                    stroke: actor_draw::deployer_stroke(point),
                    running: actor_draw::saw_runs(facing, relative, horizontal, false, false),
                    lit: true,
                    ..Doing::default()
                };
                if let Some((name, facing, pose)) =
                    actor_poses(block, &info, &doing).into_iter().nth(i)
                {
                    let (translation, left) = actor_transform(pose, n.turn);
                    let mut t = Transformation::IDENTITY;
                    t.translation = translation;
                    t.left_rotation = left;
                    d.set_start_interpolation(lv.host, 0);
                    d.set_interpolation_duration(lv.host, 1);
                    d.set_transformation(lv.host, t);
                    if block == Block::MechanicalSaw
                        && let Some(state) = lv
                            .host
                            .block_state_id(&format!("create:{name}[facing={facing}]"))
                    {
                        d.set_block_state(lv.host, state);
                    }
                }
            }
        }
    }
}

/// A display to make: its block and properties, its point in the contraption's space, and its
/// model's corner from there.
type Shape = (String, Vec<(String, String)>, [f64; 3], [f64; 3]);

/// The displays of a cart contraption, made where it stands now.
fn spawn(lv: &mut ServerLevel<'_>, n: &Now) -> Shown {
    // Each display: its state, its point in the contraption's space, and its own turn about that
    // point (the partials' quarter) with the offset of its model's origin from the point.
    let mut parts: Vec<Shape> = Vec::new();
    let mut extras: Vec<([f64; 3], super::contents::Extra)> = Vec::new();
    let mut rendered: Vec<Compound> = Vec::new();
    let mut actors: Vec<(Block, StateInfo, [f64; 3], usize)> = Vec::new();
    let blocks = n.blocks.clone().unwrap_or_default();
    // What their block entities hold (`renderBlockEntities`), shown by displays of their own.
    let entities = crate::glue::contraptions::actors::shown_entities_of(lv, n.held.as_ref());
    for (o, s) in &blocks {
        let Some(entity) = entities.get(o) else {
            continue;
        };
        let centre = o.map(f64::from);
        for e in super::contents::extras(lv, *s, entity) {
            extras.push((centre, e));
        }
        rendered.extend(super::contents::rendered(lv, *s, *o, entity));
    }
    for (o, s) in blocks {
        // A cart's anchor is its assembler, not drawn (Create puts its rail back there).
        if o == [0, 0, 0] {
            continue;
        }
        let Some(state) = super::car_state(s) else {
            continue;
        };
        let Some((name, props)) = super::state_parts(&*lv.host, state) else {
            continue;
        };
        if name == "minecraft:air" {
            continue;
        }
        // A cart's anchor block is centred on its pivot.
        let centre = o.map(f64::from);
        parts.push((name, props, centre, [-0.5; 3]));
        // An actor's moving parts, at rest until it moves.
        if let Some((block, info)) =
            crate::glue::contraptions::create_info(s).filter(|(b, _)| actor_draw::draws(*b))
        {
            let doing = Doing {
                lit: true,
                ..Doing::default()
            };
            for (i, _) in actor_poses(block, &info, &doing).into_iter().enumerate() {
                actors.push((block, info, centre, i));
            }
        }
    }
    let mut displays = Vec::new();
    for (name, props, at, origin) in parts {
        // The part's point in the display's turned space (the contraption's space turned back
        // by the quarter), the model's corner from there, and the quarter as the display's left
        // rotation.
        let part = Part {
            at: turn_y(at, n.turn),
            translation: turn_y(origin, n.turn).map(|v| v as f32),
            left: quat_y(n.turn),
            actor: None,
        };
        let nbt = display_nbt(&name, &props, part.translation, part.left, n.yaw, n.pitch);
        let pos = place(n, part);
        if let Ok(Some(entity)) =
            lv.level
                .summon(&mut *lv.host, "minecraft:block_display", pos, nbt)
        {
            displays.push((entity.id(), part));
        }
    }
    for (centre, e) in extras {
        // Posed in its block (from the corner) as the block's display is turned, the block
        // centred on the display's point.
        let Some((t, turn, scale)) = crate::glue::logistics::client::decompose(e.pose) else {
            continue;
        };
        let q = turn.map_or([0.0, 0.0, 0.0, 1.0], |(axis, deg)| {
            actor_draw::quat(axis.map(f64::from), f64::from(deg))
        });
        let left = actor_draw::quat_mul(actor_draw::quat([0.0, 1.0, 0.0], n.turn), q);
        let part = Part {
            at: turn_y(centre, n.turn),
            translation: turn_y(t.map(|v| f64::from(v) - 0.5), n.turn).map(|v| v as f32),
            left: left.map(|v| v as f32),
            actor: None,
        };
        let mut nbt = e.nbt;
        let base = display_nbt("", &[], part.translation, part.left, n.yaw, n.pitch);
        for (k, v) in base.iter() {
            if k.to_string_lossy() != "block_state" {
                nbt.insert(k.clone(), v.clone());
            }
        }
        if let Some(Tag::Compound(tr)) = nbt.get_mut(&"transformation".into()) {
            let floats = Tag::List(scale.iter().map(|f| Tag::Float(f.to_bits())).collect());
            tr.insert("scale".into(), floats);
        }
        if let Ok(Some(entity)) = lv.level.summon(&mut *lv.host, e.kind, place(n, part), nbt) {
            displays.push((entity.id(), part));
        }
    }
    for (block, info, centre, i) in actors {
        let doing = Doing {
            lit: true,
            ..Doing::default()
        };
        let Some((name, facing, pose)) = actor_poses(block, &info, &doing).into_iter().nth(i)
        else {
            continue;
        };
        let (translation, left) = actor_transform(pose, n.turn);
        let part = Part {
            at: turn_y(centre, n.turn),
            translation,
            left,
            actor: Some((block, info, centre, i)),
        };
        let props = vec![("facing".to_owned(), facing.to_owned())];
        let name = format!("create:{name}");
        let nbt = display_nbt(&name, &props, part.translation, part.left, n.yaw, n.pitch);
        if let Ok(Some(entity)) = lv.level.summon(
            &mut *lv.host,
            "minecraft:block_display",
            place(n, part),
            nbt,
        ) {
            displays.push((entity.id(), part));
        }
    }
    // What their renderers draw that a display cannot (`renderBlockEntities`).
    if let Some(id) =
        super::contents_draw::spawn(lv, n.at, [n.yaw, n.pitch], n.turn as f32, 0.0, rendered)
    {
        displays.push((
            id,
            Part {
                at: [0.0; 3],
                translation: [0.0; 3],
                left: [0.0, 0.0, 0.0, 1.0],
                actor: None,
            },
        ));
    }
    Shown {
        displays,
        last: Some((n.at, n.yaw, n.pitch)),
        rolls: Vec::new(),
    }
}

/// The poses of actor `block`'s moving parts doing `doing` (`actor_draw::actor_parts`).
fn actor_poses(
    block: Block,
    info: &StateInfo,
    doing: &Doing,
) -> Vec<(String, &'static str, actor_draw::Pose)> {
    let mut poses = Poses::default();
    actor_draw::actor_parts(&mut poses, block, info, doing);
    poses.out
}

/// A display's translation and left rotation for a part posed `pose` in its block (from its
/// corner), the block centred on the display and turned `turn` about up as the carriage's.
fn actor_transform(pose: actor_draw::Pose, turn: f64) -> ([f32; 3], [f32; 4]) {
    let q = actor_draw::quat_mul(actor_draw::quat([0.0, 1.0, 0.0], turn), pose.q);
    let t = turn_y(std::array::from_fn(|i| pose.t[i] - 0.5), turn);
    (t.map(|v| v as f32), q.map(|v| v as f32))
}

/// `v` in the world turned into the carriage's own space (`place`'s turn, back).
fn to_carriage(n: &Now, v: [f64; 3]) -> [f64; 3] {
    turn_y(
        turn_x(turn_y(v, f64::from(n.yaw)), -f64::from(n.pitch)),
        -n.turn,
    )
}

/// `v` in the carriage's own space turned into the world, as `place` turns a point.
fn from_carriage(n: &Now, v: [f64; 3]) -> [f64; 3] {
    turn_y(
        turn_x(turn_y(v, n.turn), f64::from(n.pitch)),
        -f64::from(n.yaw),
    )
}

/// A block display's compound (`/summon minecraft:block_display`'s): the state, its model
/// moved by `translation` and turned by `left` (a quaternion), facing `yaw` and `pitch`,
/// gliding between moves, tagged as ours.
fn display_nbt(
    name: &str,
    props: &[(String, String)],
    translation: [f32; 3],
    left: [f32; 4],
    yaw: f32,
    pitch: f32,
) -> Compound {
    let float = |v: f32| Tag::Float(v.to_bits());
    let floats = |v: &[f32]| Tag::List(v.iter().map(|&f| float(f)).collect());
    let mut state = Compound::new();
    state.insert("Name".into(), Tag::String(name.into()));
    if !props.is_empty() {
        let mut p = Compound::new();
        for (k, v) in props {
            p.insert(k.as_str().into(), Tag::String(v.as_str().into()));
        }
        state.insert("Properties".into(), Tag::Compound(p));
    }
    let mut transformation = Compound::new();
    transformation.insert("translation".into(), floats(&translation));
    transformation.insert("left_rotation".into(), floats(&left));
    transformation.insert("scale".into(), floats(&[1.0, 1.0, 1.0]));
    transformation.insert("right_rotation".into(), floats(&[0.0, 0.0, 0.0, 1.0]));
    let mut nbt = Compound::new();
    nbt.insert("block_state".into(), Tag::Compound(state));
    nbt.insert("transformation".into(), Tag::Compound(transformation));
    nbt.insert("teleport_duration".into(), Tag::Int(GLIDE));
    nbt.insert("view_range".into(), float(2.0));
    nbt.insert("Rotation".into(), floats(&[yaw, pitch]));
    nbt.insert(
        "Tags".into(),
        Tag::List(vec![
            Tag::String(TAG.into()),
            Tag::String(session_tag().as_str().into()),
        ]),
    );
    nbt
}
