//! What a moving structure does to a body it touches (`ContraptionCollider.collideEntities`,
//! `ContinuousOBBCollider.collideMany`). [`ride`] is all of it, for a body nothing else holds: a
//! client's own player, pushed out of the boxes, carried by the motion of the point it stands
//! on and given the structure's vertical speed. [`touch`] is for a body the host's moving collider
//! already keeps out of the boxes and carries: only what the blocks do to it, the bounce of slime
//! and beds, the slide of ice on a structure turned off the level, the lift of a ladder.

use crate::collider::Aabb;
use std::collections::VecDeque;

type V = [f64; 3];

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: V, s: f64) -> V {
    a.map(|v| v * s)
}

fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: V) -> f64 {
    dot(a, a).sqrt()
}

/// `Vec3.normalize`: zero for a vector shorter than 1e-4.
fn normalize(a: V) -> V {
    let l = length(a);
    if l < 1.0e-4 {
        [0.0; 3]
    } else {
        scale(a, 1.0 / l)
    }
}

/// `Matrix3d`, by rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [[f64; 3]; 3]);

impl Matrix {
    /// The turn of the unit quaternion `[x, y, z, w]`.
    pub fn of(q: [f64; 4]) -> Matrix {
        let [x, y, z, w] = q;
        Matrix([
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - z * w),
                2.0 * (x * z + y * w),
            ],
            [
                2.0 * (x * y + z * w),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - x * w),
            ],
            [
                2.0 * (x * z - y * w),
                2.0 * (y * z + x * w),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ])
    }

    pub fn transform(&self, v: V) -> V {
        self.0.map(|r| dot(r, v))
    }

    pub fn transform_transposed(&self, v: V) -> V {
        let m = &self.0;
        [0, 1, 2].map(|i| v[0] * m[0][i] + v[1] * m[1][i] + v[2] * m[2][i])
    }
}

/// `ContinuousOBBCollider.CollisionResponse`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Collision {
    pub surface: bool,
    pub response: V,
    pub normal: V,
    pub location: V,
    pub temporal: f64,
}

const NONE: Collision = Collision {
    surface: false,
    response: [0.0; 3],
    normal: [0.0; 3],
    location: [0.0; 3],
    temporal: 1.0,
};

/// `ContinuousOBBCollider.ContinuousSeparationManifold`.
struct Manifold {
    latest_entry: f64,
    earliest_exit: f64,
    discrete: bool,
    location: V,
    step_axis: V,
    step_separation: f64,
    normal_axis: V,
    normal_separation: f64,
    axis: V,
    separation: f64,
}

const UNDEFINED: f64 = -1.0;

/// Java's `Math.signum`.
fn signum(v: f64) -> f64 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        v
    }
}

fn with_signed_epsilon(sep: f64) -> f64 {
    sep + signum(sep) * 1.0e-4
}

impl Manifold {
    fn new(step_axis: V) -> Manifold {
        Manifold {
            latest_entry: UNDEFINED,
            earliest_exit: f64::MAX,
            discrete: true,
            location: [0.0; 3],
            step_axis,
            step_separation: f64::MAX,
            normal_axis: [0.0; 3],
            normal_separation: f64::MAX,
            axis: [0.0; 3],
            separation: f64::MAX,
        }
    }

    /// True when the two don't collide along `axis`.
    fn separate(&mut self, axis: V, tl: f64, ra: f64, rb: f64, motion: f64, of_a: bool) -> bool {
        let diff = tl.abs() - (ra + rb);
        let discrete = diff <= 0.0;
        if !discrete && signum(motion) == signum(tl) {
            return true;
        }
        let stl = 1.0_f64.copysign(tl);
        let separation = stl * diff.abs();
        if !discrete {
            self.discrete = false;
            if separation.abs() > motion.abs() {
                return true;
            }
            let entry = separation.abs() / motion.abs();
            let exit = (diff + ra.abs() + rb.abs()) / motion.abs();
            self.latest_entry = entry.max(self.latest_entry);
            self.earliest_exit = exit.min(self.earliest_exit);
        }
        if of_a && -diff <= self.normal_separation.abs() {
            self.normal_axis = axis;
            self.normal_separation = separation;
        }
        let d = dot(self.step_axis, axis);
        if d != 0.0 && discrete {
            let c = cross(axis, self.step_axis);
            let dot_separation = signum(d) * tl - (ra + rb);
            let step_separation = -dot_separation;
            if c != [0.0; 3] {
                let sep = scale(axis, dot_separation);
                let axis_plane = cross(axis, c);
                let step_plane = cross(self.step_axis, c);
                let step = sub(
                    sep,
                    scale(
                        axis_plane,
                        dot(sep, step_plane) / dot(axis_plane, step_plane),
                    ),
                );
                let step_separation = length(step);
                if self.step_separation.abs() > step_separation.abs() && step_separation != 0.0 {
                    self.step_separation = step_separation;
                }
            } else if self.step_separation.abs() > step_separation {
                self.step_separation = step_separation;
            }
        }
        if -diff <= self.separation.abs() {
            self.axis = axis;
            self.separation = separation;
            let s = stl * if of_a { -ra } else { -rb } - signum(separation) * 0.125;
            self.location = scale(axis, s);
        }
        false
    }

    fn time_of_impact(&self) -> f64 {
        if self.latest_entry == UNDEFINED || self.latest_entry > self.earliest_exit {
            UNDEFINED
        } else {
            self.latest_entry
        }
    }
}

/// A body's box turned into a structure's frame: its centre and half sizes there, and the turn
/// from the world to that frame (`OrientedBB`).
#[derive(Clone, Copy, Debug)]
pub struct Oriented {
    pub centre: V,
    pub extents: V,
    pub rotation: Matrix,
}

/// `ContinuousOBBCollider.collideMany`: the body `obb` moving by `motion` (both in the frame of
/// `boxes`) against the boxes.
pub fn collide_many(
    boxes: &[Aabb],
    obb: &Oriented,
    motion: V,
    max_step: f64,
    horizontal_pass: bool,
) -> Collision {
    let (c, e, m) = (obb.centre, obb.extents, obb.rotation.0);
    let a = m.map(|r| r.map(f64::abs));
    let reach = [0, 1, 2].map(|i| (a[i][0] + a[i][1] + a[i][2]) * e[i] + 0.5);
    let near: Vec<(V, V)> = boxes
        .iter()
        .map(|b| {
            let centre = [0, 1, 2].map(|i| (b[i] + b[i + 3]) / 2.0);
            let extents = [0, 1, 2].map(|i| (b[i + 3] - b[i]) / 2.0);
            (centre, extents)
        })
        .filter(|(centre, extents)| {
            (0..3).all(|i| ((c[i] + motion[i]) - centre[i]).abs() <= extents[i] + reach[i])
        })
        .collect();
    if near.is_empty() {
        return NONE;
    }
    let mut response = [0.0; 3];
    let mut location = [0.0; 3];
    let mut normal = [0.0; 3];
    let mut surface = false;
    let mut temporal = 1.0;
    let ub = [0, 1, 2].map(|j| normalize([m[0][j], m[1][j], m[2][j]]));
    let motion2 = obb.rotation.transform_transposed(motion);
    let ua = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for horizontal in [true, false] {
        let vertical = !horizontal || !horizontal_pass;
        if horizontal && !horizontal_pass {
            continue;
        }
        for (centre, extents) in &near {
            let delta = [0, 1, 2].map(|i| c[i] + response[i] - centre[i]);
            let mut mf = Manifold::new(ub[1]);
            let r_b = [0, 1, 2].map(|i| a[i][0] * e[0] + a[i][1] * e[1] + a[i][2] * e[2]);
            if (0..3).any(|i| mf.separate(ua[i], delta[i], extents[i], r_b[i], motion[i], true)) {
                continue;
            }
            let delta_b = obb.rotation.transform_transposed(delta);
            let r_a = [0, 1, 2]
                .map(|j| extents[0] * a[0][j] + extents[1] * a[1][j] + extents[2] * a[2][j]);
            if (0..3).any(|j| mf.separate(ub[j], delta_b[j], r_a[j], e[j], motion2[j], false)) {
                continue;
            }
            if vertical {
                surface = true;
            }
            let mut toi = mf.time_of_impact();
            let is_temporal = toi > 0.0 && toi < 1.0;
            if !is_temporal && mf.discrete {
                let (axis, sep) = if mf.step_separation <= max_step {
                    (mf.step_axis, mf.step_separation)
                } else {
                    (mf.axis, mf.separation)
                };
                response = add(response, scale(axis, with_signed_epsilon(sep)));
                toi = 0.0;
            }
            if toi >= 0.0 && temporal > toi {
                normal = scale(mf.normal_axis, with_signed_epsilon(mf.normal_separation));
                location = mf.location;
            }
            if is_temporal && temporal > toi {
                temporal = toi;
            }
        }
        if vertical || (temporal == 1.0 && response[1] == 0.0) {
            break;
        }
        response[0] *= 129.0 / 128.0;
        response[2] *= 129.0 / 128.0;
    }
    Collision {
        surface,
        response,
        normal,
        location,
        temporal,
    }
}

/// What a structure's block does to what touches it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Surface {
    /// `BlockHelper.getBounceMultiplier`: 0.8 for slime, 0.528 for beds.
    pub bounce: f64,
    /// `getFriction` (0.6 for most blocks).
    pub friction: f32,
    /// In `#minecraft:climbable`.
    pub climbable: bool,
}

/// `BlockHelper.getBounceMultiplier` of a block, by its id and whether it is a bed.
pub fn bounce_multiplier(id: &str, bed: bool) -> f64 {
    if id == "minecraft:slime_block" {
        0.8
    } else if bed {
        0.66 * 0.8
    } else {
        0.0
    }
}

/// A structure where it stands now and a tick ago, its boxes in its carrier's frame.
pub struct Structure<'a> {
    pub boxes: &'a [Aabb],
    /// Where the carrier stands, and its unit quaternion `[x, y, z, w]`, now and a tick ago.
    pub at: V,
    pub rotation: [f64; 4],
    pub before: (V, [f64; 4]),
    /// How far its boxes are shifted from its own frame (`Pose::shift_from`).
    pub shift: V,
    /// The surface of its block at a block offset, None for no block or a plain one.
    pub surface: &'a dyn Fn([i32; 3]) -> Option<Surface>,
}

impl Structure<'_> {
    /// `hasVerticalRotation`: turned about something other than the vertical.
    pub fn vertical_rotation(&self) -> bool {
        self.rotation[0].abs() > 1.0e-6 || self.rotation[2].abs() > 1.0e-6
    }

    fn to_local(&self) -> Matrix {
        let [x, y, z, w] = self.rotation;
        Matrix::of([-x, -y, -z, w])
    }

    /// The block offset at world point `p` (`BlockPos.containing(toLocalVector(p))`).
    fn block_at(&self, p: V) -> [i32; 3] {
        let local = self.to_local().transform(sub(p, self.at));
        [0, 1, 2].map(|i| (local[i] - self.shift[i] + 0.5).floor() as i32)
    }

    /// Whether it goes down within a footing's length ahead of a player at `at`, whom one `takes` along.
    /// Its boxes `reach` so far.
    pub fn goes_down_ahead(&self, at: V, takes: V, reach: f64) -> bool {
        let [x, _, z] = sub(self.at, at);
        self.at[1] - self.before.0[1] < -LEVEL
            && x * takes[0] + z * takes[2] > 0.0
            && x.hypot(z) < ALLOWED + reach
    }

    /// Whether a climbable block of it is at world point `p` or next to that: on a slope a ladder's
    /// rungs are not over each other.
    fn climbs_at(&self, p: V) -> bool {
        let at = self.block_at(p);
        (0..27).any(|i| {
            let o = [at[0] + i % 3 - 1, at[1] + i / 3 % 3 - 1, at[2] + i / 9 - 1];
            (self.surface)(o).is_some_and(|f| f.climbable)
        })
    }

    /// `getContactPointMotion`: how far the structure's last tick moves its point that stood at
    /// `p`: its turn about where it stood, then its move.
    pub fn contact_point_motion(&self, p: V) -> V {
        let [x, y, z, w] = self.before.1;
        let local = Matrix::of([-x, -y, -z, w]).transform(sub(p, self.before.0));
        let turned = add(self.before.0, Matrix::of(self.rotation).transform(local));
        add(sub(turned, p), sub(self.at, self.before.0))
    }

    /// The velocity the server holds a player on it with, who is at `p` and went up or down by
    /// `fell`: none sideways, as vanilla's has none for who walks. Their moves hold the structure's
    /// as their client drew it, which no tick of the server's need have been.
    pub fn rider_velocity(&self, p: V, fell: f64) -> V {
        [0.0, fell.max(self.contact_point_motion(p)[1]), 0.0]
    }

    /// Where world point `p` is in its frame.
    pub fn place_of(&self, p: V) -> V {
        self.to_local().transform(sub(p, self.at))
    }

    /// Where the point `place` of its frame is in the world.
    pub fn point_at(&self, place: V) -> V {
        add(self.at, Matrix::of(self.rotation).transform(place))
    }

    /// Where `spot` is in the world.
    pub fn spot_at(&self, spot: Spot) -> V {
        let [x, y, z] = self.point_at([0, 1, 2].map(|i| spot.at[i] - 0.5 + self.shift[i]));
        [x, y + spot.up, z]
    }

    /// The place of world point `p` in its blocks' space: `spot_at` the other way.
    pub fn spot_of(&self, p: V) -> V {
        let at = self.place_of(p);
        [0, 1, 2].map(|i| at[i] - self.shift[i] + 0.5)
    }

    /// Whether its boxes keep a player with the box `bounds` from floating, as blocks at their
    /// place would (`ServerGamePacketListenerImpl.noBlocksAround`).
    pub fn holds_up(&self, bounds: Aabb) -> bool {
        self.reaches(bounds, 0.0625, AROUND)
    }

    /// [`Structure::holds_up`] for a player whose client sees the structure some ticks late, so they
    /// stand where it was: their place is moved on with it, a tick at a time.
    pub fn held_up(&self, bounds: Aabb) -> bool {
        self.lately(bounds, Structure::holds_up)
    }

    /// [`Structure::carries`] for such a player.
    pub fn bears(&self, bounds: Aabb) -> bool {
        self.lately(bounds, Structure::carries)
    }

    fn lately(&self, mut bounds: Aabb, at: fn(&Self, Aabb) -> bool) -> bool {
        for _ in 0..=LATE {
            if at(self, bounds) {
                return true;
            }
            let motion = self.contact_point_motion([
                (bounds[0] + bounds[3]) / 2.0,
                bounds[1],
                (bounds[2] + bounds[5]) / 2.0,
            ]);
            if length(motion) < 1.0 / 64.0 {
                return false;
            }
            bounds = [0, 1, 2, 3, 4, 5].map(|i| bounds[i] + motion[i % 3]);
        }
        false
    }

    /// How far the feet of `body` are under a floor that its last tick, going straight up, raised
    /// past them.
    fn raised_past(&self, body: &Body) -> f64 {
        let [along, rise, across] = sub(self.at, self.before.0);
        if rise <= 0.0 || along != 0.0 || across != 0.0 || self.rotation != [0.0, 0.0, 0.0, 1.0] {
            return 0.0;
        }
        let local = [0, 1, 2, 3, 4, 5].map(|i| body.bounds[i] - self.at[i % 3]);
        let fell = (-body.moved[1]).max(0.0);
        let over = |b: &&Aabb| {
            [0, 2]
                .iter()
                .all(|&i| local[i] < b[i + 3] && local[i + 3] > b[i])
        };
        self.boxes
            .iter()
            .filter(over)
            .map(|b| b[4] - local[1])
            .filter(|under| *under <= rise + fell + SUNK)
            .fold(0.0, f64::max)
    }

    /// How far up the floor is that `body` fell into in its last move.
    fn fallen_into(&self, body: &Body) -> f64 {
        let fell = SUNK - body.moved[1];
        let body = Body {
            max_step: fell,
            ..*body
        };
        let up = meet(self, &body, [0.0; 3]).response[1];
        if (0.0..=fell).contains(&up) { up } else { 0.0 }
    }

    /// Whether one of its boxes is under the feet of a body with the box `bounds`.
    pub fn carries(&self, bounds: Aabb) -> bool {
        let [x, y, z, to_x, _, to_z] = bounds;
        self.reaches([x, y, z, to_x, y, to_z], 0.0, 0.25)
    }

    /// Whether it still holds a body it took along in this tick ([`take_along`]), whose box is `bounds`
    /// now. The next carriage's end, or the turn of its own floor, may have it a little above that.
    pub fn keeps(&self, bounds: Aabb) -> bool {
        let before = (self.at, self.rotation);
        Structure { before, ..*self }.carries(bounds)
    }

    /// Whether `bounds`, grown by `by` and by `down` downwards, is in its boxes. A client moves its
    /// player ahead of the structure the server knows, so a tick of its motion counts either way.
    fn reaches(&self, bounds: Aabb, by: f64, down: f64) -> bool {
        let feet = [
            (bounds[0] + bounds[3]) / 2.0,
            bounds[1],
            (bounds[2] + bounds[5]) / 2.0,
        ];
        let motion = self.contact_point_motion(feet);
        let mut region = [0, 1, 2, 3, 4, 5].map(|i| {
            let by = by + motion[i % 3].abs();
            bounds[i] + if i < 3 { -by } else { by }
        });
        region[1] -= down;
        let body = Body {
            position: [feet[0], region[1], feet[2]],
            bounds: region,
            velocity: [0.0; 3],
            moved: [0.0; 3],
            max_step: 0.0,
            client_player: false,
            walks: false,
            holds: false,
            suppress_bounce: false,
            item: false,
        };
        let met = meet(self, &body, sub(self.at, self.before.0));
        met.hard || met.surface
    }
}

/// How far under a player's feet a block keeps them from floating.
const AROUND: f64 = 0.55;

/// How many ticks late a client may see a structure and still be held up.
pub const LATE: u32 = 10;

/// The farthest a body on a floor falls into it in a tick.
const SUNK: f64 = 0.1;

/// How far up its floor's motion a footing goes at most. A lift takes its riders up by 0.49 in a tick
/// at 256 rpm, and `noBlocksAround` looks a sixteenth farther down than [`AROUND`].
const HIGHEST: f64 = 0.48;

/// How far over a rider's feet the footing inside them begins, and where it ends at most: under
/// their head, or it would hold them down.
const INSIDE: [f64; 2] = [0.1, 1.6];

/// Half how wide that is: no more, or it stops who walks past them.
const CORE: f64 = 0.1;

/// How near another player's box is to that when they may be on their way through it, and for how many
/// ticks they have it free. The server puts up with 80 without a footing.
const PASSES: f64 = 0.5;
const PASSING: u32 = 40;

/// How long after a tick without a move of theirs a rider is behind the structure: the moves that were
/// held up come a few at a time.
const CATCHES_UP: u32 = 5;

/// How thick a footing is.
const THICKNESS: f64 = 0.1;

/// The farthest a footing reaches ahead of a player sideways; one who goes farther in a tick was put
/// there.
const FARTHEST_AHEAD: f64 = 4.0;

/// How far from other players a footing ahead keeps sideways.
const BESIDE: f64 = 1.0;

/// A structure that rises or sinks by less in a tick goes along the level.
const LEVEL: f64 = 1.0 / 64.0;

/// The game counts who goes down by this much in a move, or less, as floating.
const FLOATS: f64 = 0.03125;

/// A place on a structure: a point of it, in its blocks' space, and how far over that in the world,
/// however the structure is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spot {
    pub at: V,
    pub up: f64,
}

/// A seat of a structure in use: the entity standing in for it, where that is, and where its rider
/// gets off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seat {
    pub stand: u32,
    pub sits: Spot,
    pub off: Spot,
}

/// Where a client's player who got off a seat stands on the structure `s`, as this client has it.
/// Their server let them off at `let_off`, where the structure was some ticks ago, and they are
/// `told`. None unless that is there: whatever else took them off the seat put them elsewhere. Nor
/// if the structure is farther on than the server lets them move at once.
pub fn off_seat(s: &Structure<'_>, off: Spot, let_off: V, told: V) -> Option<V> {
    let at = s.spot_at(off);
    let there = length(sub(told, let_off)) < 1.0e-3;
    (there && length(sub(at, told)) < ALLOWED).then_some(at)
}

/// A player on a structure as a dedicated server sees them, from tick to tick.
#[derive(Clone, Copy, Debug)]
pub struct Afloat {
    at: V,
    ticks: u32,
    moves: [V; 4],
    /// Where the structure went in the last tick it held them up.
    takes: V,
    /// How far it rose in the last tick.
    lift: f64,
    /// The ticks a structure bore them, and those since it last held them up.
    borne: u32,
    off: u32,
    /// Just let off a seat: no structure has borne them since.
    let_off: bool,
    /// The ticks a structure has gone on without a move of theirs, the most of late, and how long
    /// ago that was.
    silent: u32,
    longest: u32,
    ago: u32,
    /// The ticks since a structure went down ahead of them.
    level: u32,
    /// For how many ticks another player has been that near ([`PASSES`]).
    passed: u32,
    /// For how many more ticks they are behind ([`CATCHES_UP`]).
    behind: u32,
    /// For how many ticks another player who is behind has had to come past here.
    lets_by: u32,
}

/// How long the moves of a player on a structure may be held up on their way to the server.
/// Meanwhile the structure goes on without the player the server has.
const HELD_UP: u32 = 40;

/// How long a rider may be on their way back to the structure ([`Trail`]). The server sees them hang
/// in the air where it let them go to, and would count that also while it hears nothing more.
const WAY_BACK: u32 = 200;

/// How long after a structure went down ahead of a player their way there is taken for a slope: a
/// stall, and their way back.
const LEVEL_AGAIN: u32 = 2 * HELD_UP;

/// How long a player must have been on a structure to ride it. One it runs over is in it sooner.
const RIDES: u32 = 10;

impl Afloat {
    pub fn at(at: V) -> Afloat {
        Afloat {
            at,
            ticks: 0,
            moves: [[0.0; 3]; 4],
            takes: [0.0; 3],
            lift: 0.0,
            borne: 0,
            off: 0,
            let_off: false,
            silent: 0,
            longest: 0,
            ago: 0,
            level: LEVEL_AGAIN,
            passed: 0,
            behind: 0,
            lets_by: 0,
        }
    }

    /// Just let off a structure's seat at `at`: they ride it until they stand on the ground.
    pub fn let_off(at: V) -> Afloat {
        Afloat {
            borne: RIDES,
            let_off: true,
            ..Afloat::at(at)
        }
    }

    /// A tick on, a structure `held` them up or not, and `bore` them or not, and else they stand on
    /// the `ground` or not: whether they may still need a footing. The ground ends their ride, but
    /// who falls between two carriages rides on within their reach, and is not run over.
    pub fn stays(&mut self, held: bool, bore: bool, ground: bool) -> bool {
        self.let_off &= !bore;
        self.borne = if ground && !bore && (self.let_off || !held) {
            0
        } else {
            self.borne.saturating_add(u32::from(bore))
        };
        if held {
            self.off = 0;
        } else {
            self.off += 1;
        }
        held || self.borne >= RIDES && self.off <= WAY_BACK
    }

    /// Whether they ride a structure, for all their client has told.
    pub fn rides(&self) -> bool {
        self.borne >= RIDES && self.off <= HELD_UP
    }

    /// Where they would stand on the ground.
    pub fn under(bounds: Aabb) -> Aabb {
        let [x, y, z, to_x, _, to_z] = bounds;
        [x, y - AROUND, z, to_x, y, to_z]
    }

    /// The footing under their feet, as far down as still counts. It is also in reach where they are
    /// next: as far sideways as they went in any of the last ticks, and as far up as the structure
    /// takes them in three. Any higher it could reach their feet, and the game takes along who
    /// stands on it as it is put elsewhere.
    ///
    /// Moves that were held up come at once, after ticks without any, and bring them as far along as
    /// the structure went meanwhile, or as the server allows. It may hear nothing more for seconds
    /// then, and counts on from the last it heard. So the footing lies there as well, except in the
    /// way of the bodies of `others`, whose clients know nothing of it, and down a slope: there it would
    /// be in their own way, not under it.
    ///
    /// None of that lies in the way of who is behind them for now ([`Afloat::lets_by`]).
    pub fn footing(&self, others: &[Aabb]) -> Vec<Aabb> {
        let most = |i: usize, way: f64| {
            let moves = self.moves.iter().map(|m| m[i] * way);
            way * moves.filter(|m| *m <= FARTHEST_AHEAD).fold(0.0, f64::max)
        };
        let top = self.at[1] + (3.0 * self.lift).clamp(0.0, HIGHEST) - AROUND;
        let at = |from: [f64; 2], to: [f64; 2]| {
            let [x, z] = [0, 1].map(|i| self.at[2 * i] + from[i].min(to[i]) - 0.3);
            let [to_x, to_z] = [0, 1].map(|i| self.at[2 * i] + from[i].max(to[i]) + 0.3);
            [x, top - THICKNESS, z, to_x, top, to_z]
        };
        let lets_by = (1..=PASSING).contains(&self.lets_by);
        let mut footing = Vec::new();
        if !lets_by {
            footing.push(at(
                [most(0, -1.0), most(2, -1.0)],
                [most(0, 1.0), most(2, 1.0)],
            ));
        }
        let [x, y, z] = self.takes;
        let speed = x.hypot(z);
        // A fast lift takes them higher than that, and a slow client's moves come some at a time. So
        // it goes on inside them, where it is in nobody's way.
        let inside = (3.0 * self.lift - AROUND).min(INSIDE[1]);
        let passed = (1..=PASSING).contains(&self.passed);
        if speed < LEVEL && inside > INSIDE[0] && !passed {
            let [x, feet, z] = self.at;
            footing.push([
                x - CORE,
                feet + INSIDE[0],
                z - CORE,
                x + CORE,
                feet + inside,
                z + CORE,
            ]);
        }
        let level = y > -LEVEL && self.level >= LEVEL_AGAIN;
        if self.longest > 0 && speed > LEVEL && level && !lets_by {
            let farthest = if y.abs() < LEVEL {
                ALLOWED
            } else {
                FARTHEST_AHEAD
            };
            let far = (speed * f64::from(self.longest + 1)).min(farthest);
            let along = |far: f64| [x, z].map(|v| v / speed * far);
            let pieces = far.ceil();
            let piece = |i: u32| {
                let [from, to] = [i, i + 1].map(|i| along(far * f64::from(i) / pieces));
                at(from, to)
            };
            // Their own moves may be held up as well.
            let [on_x, on_z] = along(far);
            let free = |f: &Aabb| {
                !others.iter().any(|o| {
                    o[0] + on_x.min(0.0) - BESIDE < f[3]
                        && o[3] + on_x.max(0.0) + BESIDE > f[0]
                        && o[2] + on_z.min(0.0) - BESIDE < f[5]
                        && o[5] + on_z.max(0.0) + BESIDE > f[2]
                        && o[1] < f[4]
                        && o[4] + 0.5 > f[1]
                })
            };
            footing.extend((0..pieces as u32).map(piece).filter(free));
        }
        footing
    }

    /// Whether a structure goes `down` ahead of them this tick ([`Structure::goes_down_ahead`]).
    pub fn sees(&mut self, down: bool) {
        self.level = if down {
            0
        } else {
            self.level.saturating_add(1)
        };
    }

    /// Where the bodies of `others` are this tick: one who walks through them must not be stopped by
    /// the footing inside them, but who just stands close by does not take it away for long.
    pub fn meets(&mut self, others: &[Aabb]) {
        let [x, y, z] = self.at;
        let near = CORE + PASSES;
        let meets = others.iter().any(|o| {
            o[0] < x + near
                && o[3] > x - near
                && o[2] < z + near
                && o[5] > z - near
                && (o[1] - y).abs() < 3.0
        });
        self.passed = if meets {
            self.passed.saturating_add(1)
        } else {
            self.passed.min(PASSING).saturating_sub(1)
        };
    }

    /// Whether moves of theirs are still to come: the server has them behind the structure.
    pub fn is_behind(&self) -> bool {
        self.behind > 0 && self.silent <= HELD_UP
    }

    /// The bodies of others on structures who are `behind` this tick. The structure takes them past
    /// here at once when their moves come, and on a slope they would run into the footing: the
    /// server refuses the move then, and puts them back.
    pub fn lets_by(&mut self, behind: &[Aabb]) {
        let [x, y, z] = self.at;
        let far = length(self.takes);
        let way = scale(self.takes, if far > 0.0 { ALLOWED / far } else { 0.0 });
        let from = |o: &Aabb, i: usize| o[i] + way[i].min(0.0);
        let to = |o: &Aabb, i: usize| o[3 + i] + way[i].max(0.0);
        let [on_x, on_z] = [0, 2].map(|i| {
            let moves = self.moves.iter().map(|m| m[i].abs());
            moves.filter(|m| *m <= FARTHEST_AHEAD).fold(0.0, f64::max) + 0.3
        });
        let meets = behind.iter().any(|o| {
            from(o, 0) < x + on_x
                && to(o, 0) > x - on_x
                && from(o, 2) < z + on_z
                && to(o, 2) > z - on_z
                && from(o, 1) < y - AROUND + HIGHEST
                && to(o, 1) > y - AROUND - THICKNESS
        });
        self.lets_by = if meets {
            self.lets_by.saturating_add(1)
        } else {
            self.lets_by.min(PASSING).saturating_sub(1)
        };
    }

    /// A tick on, at `at`, on a structure that `takes` them along if one holds them up: whether they
    /// need a footing. One who falls is not floating, and a footing would stand in their way, so they get
    /// none until they stopped falling a while ago; the server puts up with four seconds. Nor does
    /// one on their way over something ([`Trail`]), who comes down next.
    pub fn needs_footing(&mut self, at: V, takes: Option<V>) -> bool {
        // Far behind it, they still go its way.
        let lift = takes.unwrap_or(self.takes)[1];
        self.moves.rotate_right(1);
        self.moves[0] = sub(at, self.at);
        // Their moves come after the structure, which may have come off a slope by now, and on one
        // that sinks this slowly two or three of them may come in one tick.
        let slow = takes.is_some_and(|t| (-FLOATS - 1.0e-6..LEVEL).contains(&t[1]));
        let falls = self.moves[0][1] < if slow { -0.1 } else { -FLOATS };
        // No jump goes as far up, nor do a few moves with the structure that come at once.
        let over = self.moves[0][1] > 0.5 + 3.0 * lift.max(0.0);
        // At the end of its way a lift throws them up a little, and they would come down on it.
        let rose = self.moves[0][1];
        let thrown = takes.is_none() && lift > LEVEL && rose != 0.0 && rose < lift - LEVEL;
        // A lift that turns round goes down from under them at once, and they after it.
        let straight = takes.is_some_and(|t| t[0].hypot(t[2]) < LEVEL);
        let turned = straight && self.lift > LEVEL && lift < -LEVEL;
        self.ticks = if falls || over || thrown || turned {
            0
        } else {
            self.ticks.saturating_add(1)
        };
        self.at = at;
        self.takes = takes.unwrap_or(self.takes);
        self.lift = lift;
        let waits = [self.moves[0], self.takes].map(|m| m[0].hypot(m[2]) > LEVEL);
        self.silent = if waits == [false, true] {
            self.silent.saturating_add(1)
        } else {
            0
        };
        self.behind = if self.silent > 0 {
            CATCHES_UP
        } else {
            self.behind.saturating_sub(1)
        };
        self.ago += 1;
        if self.silent >= self.longest || self.ago > HELD_UP {
            (self.longest, self.ago) = (self.silent, 0);
        }
        self.ticks >= if lift < -LEVEL { 20 } else { 5 }
    }
}

/// Where a body lies on a structure, `now` after `last`: the same place while it only trembles.
pub fn lies_at(last: Option<V>, now: V) -> V {
    last.filter(|l| length(sub(*l, now)) < 1.0 / 32.0)
        .unwrap_or(now)
}

/// How many ticks the game takes to bring another player to where they are told to be.
const EASED: f64 = 3.0;

/// Where another player on a structure is drawn on it, `told` of a place there and drawn at `last`.
pub fn eased(last: Option<V>, told: V) -> V {
    match last.map(|l| (l, sub(told, l))) {
        Some((l, way)) if length(way) < 4.0 => add(l, scale(way, 1.0 / EASED)),
        _ => told,
    }
}

/// What `AbstractContraptionEntity.canCollideWith` reads of a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    pub spectator: bool,
    pub no_physics: bool,
    /// A `HangingEntity`.
    pub hanging: bool,
    pub minecart: bool,
    /// Super glue or a seat.
    pub fixture: bool,
    pub projectile: bool,
    /// It rides something.
    pub riding: bool,
    /// The structure's carrier rides it, directly or not.
    pub carrying: bool,
    /// `PushReaction.NORMAL`.
    pub pushed_normally: bool,
}

/// `canCollideWith`: whether a structure touches the body; a cart's (`mounted`) lets minecarts
/// through.
pub fn can_collide(c: &Candidate, mounted: bool) -> bool {
    if c.spectator || c.no_physics || c.hanging {
        return false;
    }
    if c.minecart {
        return !mounted;
    }
    !(c.fixture || c.projectile || c.riding || c.carrying) && c.pushed_normally
}

/// A body touching a structure.
pub struct Body {
    pub position: V,
    /// `[min x, min y, min z, max x, max y, max z]`.
    pub bounds: Aabb,
    /// Its velocity now.
    pub velocity: V,
    /// What it moved by this tick, before the collider stopped it.
    pub moved: V,
    pub max_step: f64,
    /// The client's own player, made shorter to stick less.
    pub client_player: bool,
    /// The client's own player, on foot, while their keys move them.
    pub walks: bool,
    /// The client's own player holds on, with sneak, in a climbable block of the world.
    pub holds: bool,
    /// `isSuppressingBounce` (a player holding sneak).
    pub suppress_bounce: bool,
    pub item: bool,
}

impl Body {
    fn shift(&mut self, by: V) {
        self.position = add(self.position, by);
        self.bounds = [0, 1, 2, 3, 4, 5].map(|i| self.bounds[i] + by[i % 3]);
    }

    /// Whether it gets faster on its way up, which no floor made it do.
    fn levitates(&self) -> bool {
        self.velocity[1] > self.moved[1].max(0.0)
    }
}

/// What the structure does to the body this tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contact {
    /// Its new velocity.
    pub velocity: Option<V>,
    /// How far a climbable block lifts it.
    pub lift: Option<V>,
    /// Bounced: plays the slime block's fall sound.
    pub bounced: bool,
    /// `fallDistance = 0` and `registerColliding`.
    pub surface: bool,
    pub on_ground: bool,
}

/// A body against a structure (`ContraptionCollider.collideEntities` up to where it writes).
struct Meeting {
    /// Pushed out of the structure's boxes, by `response` in the world.
    hard: bool,
    response: V,
    /// Its move meets a box: the vertical part of it up to there.
    reached: Option<f64>,
    surface: bool,
    /// How far a climbable block lifts it.
    lift: f64,
    normal: V,
    bounce: f64,
    slide: f64,
    vertical_rotation: bool,
}

/// The body meeting the structure as it moves by `motion`.
fn meet(s: &Structure<'_>, body: &Body, motion: V) -> Meeting {
    let m = s.to_local();
    let contraption_motion = sub(s.at, s.before.0);
    let mut bounds = body.bounds;
    let half_height = (bounds[4] - bounds[1]) / 2.0;
    if body.client_player && bounds[4] - bounds[1] > 1.0 {
        bounds[4] -= 2.0 / 16.0;
    }
    let lifted = [
        body.position[0],
        body.position[1] + half_height,
        body.position[2],
    ];
    let local_lifted = m.transform(sub(lifted, s.at));
    let offset = sub(local_lifted, lifted);
    let local = [0, 1, 2].map(|i| bounds[i] + offset[i]);
    let local_max = [0, 1, 2].map(|i| bounds[i + 3] + offset[i]);
    let obb = Oriented {
        centre: [0, 1, 2].map(|i| (local[i] + local_max[i]) / 2.0),
        extents: [0, 1, 2].map(|i| (local_max[i] - local[i]) / 2.0 + 1.0e-7),
        rotation: m,
    };
    let motion = m.transform(sub(motion, contraption_motion));
    let vertical_rotation = s.vertical_rotation();
    let result = collide_many(s.boxes, &obb, motion, body.max_step, !vertical_rotation);

    let temporal_collision = result.temporal != 1.0;
    let motion_response = if temporal_collision {
        scale(normalize(motion), length(motion) * result.temporal)
    } else {
        motion
    };
    let motion_response = add(m.transform_transposed(motion_response), contraption_motion);
    let mut meeting = Meeting {
        hard: result.response != [0.0; 3],
        response: m.transform_transposed(result.response),
        reached: temporal_collision.then_some(motion_response[1]),
        surface: result.surface,
        lift: 0.0,
        normal: normalize(m.transform_transposed(result.normal)),
        bounce: 0.0,
        slide: 0.0,
        vertical_rotation,
    };
    let mut location = m.transform_transposed(result.location);
    if location != [0.0; 3] {
        let centre = [0, 1, 2].map(|i| (body.bounds[i] + body.bounds[i + 3]) / 2.0);
        location = add(location, scale(add(body.position, centre), 0.5));
        if temporal_collision {
            location[1] += motion_response[1];
        }
        if (s.surface)(s.block_at(body.position)).is_some_and(|f| f.climbable) {
            meeting.surface = true;
            meeting.lift = f64::from(0.1_f32);
        }
        if let Some(f) = (s.surface)(s.block_at(location)) {
            meeting.bounce = f.bounce;
            meeting.slide = (f64::from(f.friction) - f64::from(0.6_f32)).max(0.0);
        }
    }
    meeting
}

impl Meeting {
    /// Its velocity once the structure threw it off by its `bounce`.
    fn bounced(&self, s: &Structure<'_>, body: &Body, motion: V) -> Option<V> {
        let any = self.hard || self.reached.is_some();
        (self.bounce > 0.0 && self.normal != [0.0; 3] && any)
            .then(|| bounced(s, body, motion, self.normal, self.bounce))
            .flatten()
    }

    /// Whether being pushed by `response` turns `velocity` back on `axis`.
    fn opposes(&self, velocity: V, response: V, axis: usize) -> bool {
        let (v, i) = (velocity[axis], response[axis]);
        let least = if axis == 1 {
            0.0
        } else {
            f64::from(1.0_f32 / 128.0)
        };
        self.hard && v != 0.0 && i.abs() > least && (v > 0.0) == (i < 0.0)
    }

    /// Its velocity as it slides down a slippery block of a structure turned off the level, one
    /// that came falling by `fall`.
    fn slid(&self, velocity: V, fall: f64) -> Option<V> {
        let any = self.hard || self.reached.is_some();
        if self.bounce != 0.0
            || self.slide <= 0.0
            || self.normal == [0.0; 3]
            || !any
            || !self.vertical_rotation
        {
            return None;
        }
        let normal = self.normal;
        let factor = length([normal[0], 0.0, normal[2]]) * f64::from(1.25_f32);
        let motion_in = [0.0, fall * 0.9 - f64::from(0.01_f32), 0.0];
        let along = normalize(cross(normal, cross(motion_in, normal)));
        let push = scale(
            along,
            (f64::from(0.2_f32) + self.slide) * length(motion_in) * factor,
        );
        let down = -f64::from(0.1_f32) - normal[1] * f64::from(0.125_f32);
        Some([
            velocity[0] * 0.85 + push[0],
            push[1] + down,
            velocity[2] * 0.85 + push[2],
        ])
    }

    fn can_walk(&self) -> bool {
        self.bounce != 0.0 || self.slide == 0.0
    }

    /// Whether the surface slows an item lying on it.
    fn slows(&self, body: &Body) -> bool {
        body.item && self.surface && (self.can_walk() || !self.vertical_rotation)
    }
}

/// `ContraptionCollider.collideEntities` for one body the host's collider already keeps out of
/// the boxes and carries: the effects of touching its blocks. None when it doesn't touch it.
pub fn touch(s: &Structure<'_>, body: &Body) -> Option<Contact> {
    let met = meet(s, body, body.moved);
    if let Some(v) = met.bounced(s, body, body.moved) {
        return Some(Contact {
            velocity: Some(v),
            bounced: true,
            ..Contact::default()
        });
    }
    let mut velocity = body.velocity;
    // Create sets its vertical speed to the structure's here, its only carry. The host's collider
    // carries the body, and only one that falls onto the boxes again each tick.
    for axis in [0, 2] {
        if met.opposes(velocity, met.response, axis) {
            velocity[axis] = 0.0;
        }
    }
    if let Some(v) = met.slid(velocity, body.moved[1]) {
        velocity = v;
    }
    if (met.hard || met.surface) && met.slows(body) {
        velocity = [velocity[0] * 0.5, velocity[1], velocity[2] * 0.5];
    }
    let changed = velocity != body.velocity;
    if !met.hard && !met.surface && !changed {
        return None;
    }
    Some(Contact {
        velocity: changed.then_some(velocity),
        lift: (met.lift != 0.0).then_some([0.0, met.lift, 0.0]),
        bounced: false,
        surface: met.surface,
        on_ground: met.surface && met.can_walk(),
    })
}

/// A body the structure alone moves, after the tick (`ContraptionCollider.collideEntities`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ridden {
    pub position: V,
    pub velocity: V,
    /// Bounced: plays the slime block's fall sound.
    pub bounced: bool,
    /// `fallDistance = 0` and `registerColliding`.
    pub surface: bool,
    pub on_ground: bool,
}

/// `ContraptionCollider.collideEntities` for one body no collider of the host's holds: pushed
/// out of the boxes, carried by its contact point's motion and given the structure's vertical
/// speed. `sweep` is how far the level's blocks let it go of a move (`Entity.collide`) from a
/// box. None when it doesn't touch the structure.
///
/// Unlike Create's, a floor never goes up past a body. An item lying on one moves every fourth tick
/// only (`ItemEntity.tick`), and the collider takes it out of a box by the shortest way: to the side
/// near its edge, or downwards once the floor rose by over half their two heights in a tick.
pub fn ride(s: &Structure<'_>, body: &Body, sweep: &mut dyn FnMut(Aabb, V) -> V) -> Option<Ridden> {
    ride_on(s, body, [0.0; 3], sweep)
}

/// [`ride`] for a body that already went `taken` of the structure's way.
fn ride_on(
    s: &Structure<'_>,
    body: &Body,
    taken: V,
    sweep: &mut dyn FnMut(Aabb, V) -> V,
) -> Option<Ridden> {
    let mut body = Body { ..*body };
    let mut met = meet(s, &body, body.velocity);
    let under = s.raised_past(&body);
    if met.response[1] < under {
        // Short of its top, for the collider to push it out of as ever.
        body.shift(sweep(body.bounds, [0.0, under - under.min(SUNK), 0.0]));
        met = meet(s, &body, body.velocity);
    }
    let body = &body;
    if let Some(velocity) = met.bounced(s, body, body.velocity) {
        return Some(Ridden {
            position: body.position,
            velocity,
            bounced: true,
            surface: false,
            on_ground: false,
        });
    }
    let mut velocity = body.velocity;
    if let Some(y) = met.reached {
        velocity[1] = y;
    }
    let response = add(met.response, [0.0, met.lift, 0.0]);
    let opposed = [0, 1, 2].map(|axis| met.opposes(velocity, response, axis));
    if opposed[0] {
        velocity[0] = 0.0;
    }
    if opposed[1] {
        velocity[1] = s.at[1] - s.before.0[1];
    }
    if opposed[2] {
        velocity[2] = 0.0;
    }
    if let Some(v) = met.slid(velocity, body.velocity[1]) {
        velocity = v;
    }
    if !met.hard && !met.surface {
        return (velocity != body.velocity).then_some(Ridden {
            position: body.position,
            velocity,
            bounced: false,
            surface: false,
            on_ground: false,
        });
    }
    let pushed = sweep(body.bounds, response);
    let mut position = add(body.position, pushed);
    if met.surface {
        if met.slows(body) {
            velocity = [velocity[0] * 0.5, velocity[1], velocity[2] * 0.5];
        }
        let bounds = [0, 1, 2, 3, 4, 5].map(|i| body.bounds[i] + pushed[i % 3]);
        let missing = sub(s.contact_point_motion(sub(position, taken)), taken);
        let carried = sweep(bounds, missing);
        position = add(position, [carried[0], 0.0, carried[2]]);
    }
    Some(Ridden {
        position,
        velocity,
        bounced: false,
        surface: met.surface,
        on_ground: met.surface && met.can_walk(),
    })
}

/// The velocity a vehicle its client steers starts a tick with near a structure, where the tick
/// before left it `left` and the client now has it at `now`. Only the server changed it since. What
/// that tells is how far the client's last moves went from where it had carried the vehicle itself:
/// their fall, which the structure stopped, and the structure's motion where the two are a tick
/// apart. Taken up each time, the fall would grow until the vehicle is through the structure, and
/// the motion would slide a boat off it. In vanilla a server has no speed for a steered boat
/// (`AbstractBoat.tick`); a `living` mount's may be a knock.
pub fn kept_velocity(left: V, now: V, living: bool) -> V {
    if living {
        [now[0], now[1].max(left[1]), now[2]]
    } else {
        left
    }
}

/// How a structure stood to a body a tick ago, on a client that draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stood {
    /// Where its carrier was left.
    pub left: (V, [f64; 4]),
    /// The body touched it then.
    pub touching: bool,
    /// How far above it the client's player stood (`safetyLock`).
    pub height: Option<f64>,
    /// How far another structure, as the next carriage of a train, took the body this tick.
    pub taken: V,
    pub taker: Taker,
}

/// Who took the client's player, or the vehicle they steer, along before any structure met them
/// ([`take_along`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Taker {
    #[default]
    None,
    This,
    /// Another structure; a `fellow` is a carriage of the same train.
    Another {
        fellow: bool,
    },
}

/// The structure that held the client's player a tick ago takes them its whole way since, however
/// long that is, before any structure meets them; None if it doesn't, else how far that was. Create
/// knows only ways of a tick, each carriage colliding on its own. After a stutter a train goes
/// several at once: the next carriage would be where they still stand, and throw them.
///
/// From then on they stand still on it, so its speed is no speed of theirs. As it slows down they
/// would fly on, and a way down of many ticks would take them through its floor in the next.
///
/// Who came onto one that goes up got its speed, as on Create's, and rose by as much on their own,
/// `given` being the speed up the tick before left them with: they go up with it once, not twice. A
/// lift may slow down in the ticks a client missed.
///
/// Who `hopped` took this tick elsewhere, to be where the server lets them ([`Trail`]): they did not
/// fall or rise in it with the structure. Who `holds` on to a ladder beside a lift stays there as it
/// goes down.
///
/// A place is `free` if no block of the world is in it.
pub fn take_along(
    s: &Structure<'_>,
    body: &mut Body,
    stood: &Stood,
    given: f64,
    hopped: bool,
    sweep: &mut dyn FnMut(Aabb, V) -> V,
    free: &dyn Fn(Aabb) -> bool,
) -> Option<V> {
    let from = body.position;
    let tick_ago = s.before.0;
    // Its clock may stand still as well: it is drawn as on its way, but goes nowhere.
    let sideways = [s.before.0, stood.left.0].into_iter().any(|from| {
        let [x, _, z] = sub(s.at, from);
        x.hypot(z) > STILL
    });
    let step = s.contact_point_motion(from);
    let s = Structure {
        before: stood.left,
        ..*s
    };
    // What goes up or down a tick at a time carries them as Create has it: they fall with it. After a
    // way of many ticks they stood still instead, and it is gone from under them.
    let stays = step[1] < -SLOWS && body.moved[1].abs() <= STILL;
    let goes =
        sideways || hopped || stays || length(sub(s.contact_point_motion(from), step)) > STILL;
    let was = Structure {
        at: stood.left.0,
        rotation: stood.left.1,
        ..s
    };
    let lets_go = body.holds && !sideways && s.at[1] < stood.left.0[1];
    if !stood.touching || !goes || lets_go {
        return None;
    }
    let rise = body.moved[1];
    let most = if sideways {
        given + STILL
    } else {
        step[1].max(given) + SLOWS
    };
    let levitates = sideways && body.levitates();
    let rose = !hopped && !levitates && rise > 0.0 && rise <= most;
    if rose {
        body.shift([0.0, -rise, 0.0]);
    }
    if !was.carries(body.bounds) {
        body.shift(sub(from, body.position));
        return None;
    }
    if rose && sideways {
        body.velocity[1] = body.velocity[1].min(STANDS[1]);
    }
    if s.at[1] - was.at[1] < -STILL {
        let up = was.fallen_into(body);
        body.shift(sweep(body.bounds, [0.0, up, 0.0]));
    }
    // On one that goes straight up or down, only as far off the floor as they aren't yet: a little more
    // each tick, and they fall from it in the end.
    let clear = if sideways {
        CLEAR
    } else {
        let mut lower = Body { ..*body };
        lower.shift([0.0, -CLEAR, 0.0]);
        (was.fallen_into(&lower) - CLEAR).max(0.0)
    };
    let [x, y, z] = s.contact_point_motion(body.position);
    let way = [x, y + clear, z];
    let there = [0, 1, 2, 3, 4, 5].map(|i| body.bounds[i] + way[i % 3]);
    // A sweep goes up or down first and then sideways: over many ticks of a slope or a bend that is
    // through the ground beside the track, not along it.
    let ticks = length(sub(s.at, stood.left.0)) > length(sub(s.at, tick_ago)) + STILL;
    let bends = [x, y, z].iter().filter(|v| v.abs() > STILL).count() > 1;
    if ticks && bends && free(there) {
        body.shift(way);
    } else {
        body.shift(sweep(body.bounds, way));
    }
    Some(sub(body.position, from))
}

/// Whether `s`, which held them a tick ago where it was `left`, goes on taking who walked off its
/// edge and whom nothing holds now. It takes them its way since, if it hasn't yet (`took`).
///
/// Only a carriage does, whose `train` are the other ones: over the gap to the next one, down a step
/// of its own and along its ladder. A train that goes would keep the gap under them. Off its side or
/// its last end, and off anything else, they fall. Who stops over the gap goes along as well: a train
/// going uphill would throw them back over its floor. `given` is the speed up the last tick left them
/// with ([`take_along`]): who rises by more jumped, who gets faster levitates.
pub fn take_over(
    s: &Structure<'_>,
    body: &mut Body,
    left: (V, [f64; 4]),
    took: bool,
    given: f64,
    train: Option<&[Structure<'_>]>,
    sweep: &mut dyn FnMut(Aabb, V) -> V,
) -> bool {
    let rises = body.moved[1] > given.max(0.0) + STILL || body.levitates();
    let Some(train) = train.filter(|_| !rises) else {
        return false;
    };
    let mut way = Structure { before: left, ..*s }.contact_point_motion(body.position);
    if way[0].hypot(way[2]) <= STILL {
        return false;
    }
    // The next one gave them its speed up, as in `take_along`.
    let rise = body.moved[1].max(0.0);
    way[1] -= rise;
    let ahead = if took { [0.0; 3] } else { way };
    let [x, y, z, to_x, _, to_z] = [0, 1, 2, 3, 4, 5].map(|i| body.bounds[i] + ahead[i % 3]);
    let feet = [x, y, z, to_x, y, to_z];
    let floor = |s: &Structure<'_>, by: f64, down: f64| {
        let before = (s.at, s.rotation);
        Structure { before, ..*s }.reaches(feet, by, down)
    };
    let beside = [x - GAP, y, z - GAP, to_x + GAP, y, to_z + GAP];
    let on = s.keeps(beside)
        && (train.iter().any(|next| floor(next, CREST, GAP))
            || body.walks && (floor(s, 0.0, STEP) || s.climbs_at(add(body.position, ahead))));
    if on && !took {
        body.shift(sweep(body.bounds, way));
        if rise > 0.0 {
            body.velocity[1] = body.velocity[1].min(STANDS[1]);
        }
    }
    on
}

/// Where a client's player was while a structure carried them, as its server was told.
///
/// The server refuses moves that come in too fast, as all those a slow connection held up do, and
/// has the player back where the last one it took left them: off the structure, which has gone on.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    /// Their way with the structure, the newest place last, which is where the last tick left
    /// them. No two are farther apart than half a hop.
    way: VecDeque<V>,
    /// How many places of the way are forgotten: a place's number is its index and these.
    gone: usize,
    /// The places the server was told of, the newest last, with the number each has on the way.
    told: VecDeque<(V, usize)>,
    /// Ticks since a structure last carried them.
    off: usize,
    /// Where the server has them, while they are on their way from there.
    hop: Option<(V, usize)>,
    /// For how many more ticks they stay there.
    wait: usize,
    /// Whether their way on goes over things.
    over: bool,
    /// The number of the place where they last were all the way back.
    reached: Option<usize>,
    /// The least they had to go when the server put them back.
    least: Option<f64>,
    /// Ticks since the server first put them back from a place they had not been back at since, or
    /// with less to go than ever, while it is not done with that.
    trying: usize,
    /// Ticks since the server last had them elsewhere.
    calm: usize,
}

/// How far up that is: a boat is solid to a player, and one on the structure may be in their way.
const OVER: f64 = 0.6;

/// How many ticks back a server may put its player.
const PUT_BACK: usize = 100;

/// How long after they jumped off a structure a player is still on their way with it.
const AIRBORNE: usize = 20;

/// How far a server lets a player go in a tick (`ServerGamePacketListenerImpl`, "moved too
/// quickly"): so far times the root of how many moves came in it. Up to four at once may go half
/// as far each.
const ALLOWED: f64 = 10.0;

/// How far a hop goes, less what they may walk.
const HOP: f64 = ALLOWED / 2.0 - 0.1;

/// How many ticks a player the server puts back again and again goes on trying. It kicks who it has
/// in the air for 80.
const TRIES: usize = 40;

/// How many ticks a player the server put back stays there before they go on. It counts them as in
/// the air from tick to tick, by the last move it took: so one tick of its own must end with them
/// there, over their footing ([`Afloat`]), also if a few of theirs come at once.
const STAYS: usize = 3;

/// How many ticks without being put back tell that the server has them where they are.
const CALM: usize = 20;

impl Trail {
    /// The player's tick told the server of `told` and then left them at `left`, `carried` or not.
    pub fn went(&mut self, told: V, left: V, carried: bool) {
        let elsewhere = |last: &V| self.hop.is_none() && length(sub(told, *last)) > ALLOWED;
        if self.way.back().is_some_and(elsewhere) {
            *self = Trail::default();
        }
        self.off = if carried { 0 } else { self.off + 1 };
        if self.off > AIRBORNE || (!carried && self.way.is_empty()) {
            *self = Trail::default();
            return;
        }
        if self.trying > 0 {
            self.trying += 1;
            self.calm = if self.hop.is_some() { 0 } else { self.calm + 1 };
            if self.calm > CALM {
                self.trying = 0;
            }
        }
        let last = *self.way.back().unwrap_or(&told);
        if self.way.is_empty() {
            self.way.push_back(told);
        }
        let number = |t: &Trail| t.gone + t.way.len() - 1;
        let at = self.hop.map_or_else(|| number(self), |(_, n)| n);
        self.told.push_back((told, at));
        if self.told.len() > PUT_BACK {
            self.told.pop_front();
        }
        let step = sub(left, last);
        let stones = (length(step) / (HOP / 2.0)).ceil().max(1.0) as usize;
        for i in 1..=stones {
            self.way
                .push_back(add(last, step.map(|v| v * i as f64 / stones as f64)));
        }
        let oldest = self.told.iter().map(|(_, n)| *n).min().unwrap_or_default();
        while self.gone < oldest {
            self.way.pop_front();
            self.gone += 1;
        }
    }

    /// Whether the server put a player who starts a tick at `now` neither where the last one left them
    /// nor back along their way: no structure they stood on takes them on from there.
    pub fn elsewhere(&self, now: V) -> bool {
        let off = |a: V| length(sub(a, now));
        let left = self.way.back();
        left.is_some_and(|left| off(*left) > 0.5)
            && self.told.iter().all(|(t, _)| off(*t) >= 1.0e-6)
    }

    /// How a player who starts a tick at `now` goes on, if the server put them back along their way:
    /// where they take the tick, as far along it as the server lets them go, and where they were. So
    /// tick after tick, until the server has them there, or has not for too long: then they stay
    /// where it put them.
    pub fn resumes(&mut self, now: V) -> Option<[V; 2]> {
        let left = *self.way.back()?;
        let off = |a: V, b: V| length(sub(a, b));
        let (from, number) = if off(now, left) > 1.0e-3 {
            let known = self.told.iter().rev().find(|(t, _)| off(now, *t) < 1.0e-6);
            let Some((_, number)) = known.copied() else {
                self.hop = None;
                return None;
            };
            // Not for the first time: something may be in their way.
            self.over = self.trying > 0 && !self.over;
            if self.hop.is_none() {
                self.wait = STAYS;
            }
            // The server took them being back: something stopped them again.
            let took = self.reached.take_if(|r| number >= *r).is_some();
            let goes = off(now, left);
            let least = self.least.filter(|_| self.trying > 0);
            self.least = Some(least.map_or(goes, |l| l.min(goes)));
            if took || least.is_some_and(|l| goes < l - 1.0) {
                self.trying = 0;
            }
            self.trying = self.trying.max(1);
            self.calm = 0;
            (now, number)
        } else {
            self.hop?
        };
        if self.trying > TRIES {
            *self = Trail::default();
            return None;
        }
        if self.wait > 0 {
            self.wait -= 1;
            self.hop = Some((from, number));
            return Some([from, left]);
        }
        let ahead = self.way.iter().enumerate().skip(number + 1 - self.gone);
        let reach = ahead.take_while(|(_, p)| off(from, **p) < HOP).last();
        let (hop, number) = reach.map_or((from, number), |(i, p)| (*p, self.gone + i));
        let there = number == self.gone + self.way.len() - 1;
        self.hop = (!there).then_some((hop, number));
        if there {
            self.reached = Some(number);
        }
        let up = if self.over && hop != from { OVER } else { 0.0 };
        Some([add(hop, [0.0, up, 0.0]), left])
    }
}

/// How many ticks after a structure set off its client may first see it, and still find who stood
/// on it.
const SETTING_OFF: i64 = 10;

/// How many ticks ago a structure that turns by `rate` degrees a tick and is turned by `angle` had
/// no turn, or 0 where that is longer ago than anyone still stands where it set off.
pub fn ticks_turned(angle: f32, rate: f32) -> i64 {
    let turned = (angle + 180.0).rem_euclid(360.0) - 180.0;
    let ticks = (turned / rate).round();
    if (0.0..=SETTING_OFF as f32).contains(&ticks) {
        ticks as i64
    } else {
        0
    }
}

/// How a structure first seen on its way, `start` being it as it set off, stood to its client's
/// player or the vehicle they steer, who last stood on the ground at `ground`: None unless that was
/// on this structure, at most `ago` ticks ago both. They have been falling since its blocks went,
/// and are put back as high as they stood.
pub fn set_off(start: &Structure<'_>, ago: i64, ground: V, body: &mut Body) -> Option<Stood> {
    let by = sub(ground, body.position);
    if !(0..=SETTING_OFF).contains(&ago)
        || by[1] < 0.0
        || !start.carries([0, 1, 2, 3, 4, 5].map(|i| body.bounds[i] + by[i % 3]))
    {
        return None;
    }
    body.shift([0.0, by[1], 0.0]);
    Some(Stood {
        left: (start.at, start.rotation),
        touching: true,
        height: Some(ground[1] - start.at[1]),
        taken: [0.0; 3],
        taker: Taker::None,
    })
}

/// The farthest a structure goes sideways in a tick before it is gone from under who stands near its
/// rear end by the time the collider looks for them: half a player's width. On a carriage going up
/// a slope the collider has them jump as well.
const FARTHEST_STEP: f64 = 0.3;

/// The most a lift's way changes by from one tick to the next: an elevator starts and stops by 0.02.
const SLOWS: f64 = 0.05;

/// What goes by less in a tick stands still: the rounding on a level track comes to about 1.0e-10.
const STILL: f64 = 1.0e-5;

/// The widest gap a walker is taken along over: a block, as far as they get before they are deeper
/// than a step.
const GAP: f64 = 1.0;

/// How far off the next carriage's end is at most over the crest of a slope, where the tops of the two
/// lean apart.
const CREST: f64 = 1.5;

/// How far down a step on their own carriage is at most.
const STEP: f64 = 2.0;

/// How far off the floor the collider puts a body (`withSignedEpsilon`). On a slope, one that touches
/// it to the last digit is pushed up a step instead.
const CLEAR: f64 = 1.0e-4;

/// The velocity of a body that stands: a tick's fall the ground took back, as the game leaves it.
const STANDS: V = [0.0, -0.0784, 0.0];

/// The velocity of a body put at `at` on structure `s`: it falls or rises with its place there and
/// stands on it, as one that rode it. The structure takes it along sideways by itself. With less,
/// the structure would not count it as standing on it in the next tick, and at an edge, where no
/// block is under its middle, nothing would take it along. On one that only moves
/// (`translating`), also the height it is held at, or it goes down without them. One that goes
/// sideways takes them its whole way ([`take_along`]), up a slope too: they only stand.
pub fn put_on(s: &Structure<'_>, at: V, translating: bool) -> (V, Option<f64>) {
    let [x, _, z] = sub(s.at, s.before.0);
    let climbs = if x.hypot(z) > STILL {
        0.0
    } else {
        s.contact_point_motion(at)[1]
    };
    let velocity = [0.0, climbs + STANDS[1], 0.0];
    (velocity, translating.then_some(at[1] - s.at[1]))
}

/// Whether a client's player meets a structure after all the others around them, `held` being that it
/// was the last to touch them a tick ago, and `step` how far it goes in this one. Where a slope levels
/// out the end of the next carriage comes over the one going down and takes who stands there with it;
/// met last, their own has the last word. Create meets them in no set order. One going up doesn't
/// wait: there it lets more of them fall off. Nor is it for who walks: they go on to the next.
pub fn meets_last(held: bool, step: V) -> bool {
    held && step[1] < -STILL
}

/// A client's tick of a structure on a body no collider of the host's holds: the body goes where
/// its place on the structure went since the client's last tick, but for the structure's own motion
/// in this one if that is small, a player is kept from clipping, and then [`ride`]. One on a sinking
/// structure falls with it, as in Create, to be at its floor still where the next carriage moves it
/// first. One who walks doesn't, and the next carriage moves them only by what it adds to the motion
/// of theirs: else they go down into the gap between the two. `stood` loses its height when nothing
/// is under the player any more. None when nothing came of it; else `body` is where `ride` took it
/// from.
pub fn carry(
    s: &Structure<'_>,
    body: &mut Body,
    stood: &mut Stood,
    sweep: &mut dyn FnMut(Aabb, V) -> V,
) -> Option<Ridden> {
    let from = body.position;
    if stood.taker != Taker::None {
        // The carriages of a train meet in its bends and dips. Who stands on one stays there.
        let fellow = stood.taker == Taker::Another { fellow: true };
        if fellow && body.client_player && !body.walks {
            return None;
        }
        let before = (s.at, s.rotation);
        // Who a lift took up keeps no more of its speed than it has now.
        let [x, y, z] = sub(s.at, stood.left.0);
        let lifted = stood.taker == Taker::This && x.hypot(z) <= STILL && y > STILL;
        if lifted {
            body.velocity[1] = body.velocity[1].min(STANDS[1]);
        }
        let mut ridden = ride(&Structure { before, ..*s }, body, sweep);
        if let Some(r) = ridden
            .as_mut()
            .filter(|r| lifted && r.surface && !r.bounced)
        {
            r.velocity[1] += (s.at[1] - s.before.0[1]).max(0.0);
        }
        return ridden;
    }
    // One that goes the same way moves the body only by what is missing.
    let step = sub(s.at, s.before.0);
    let along = length(sub(step, stood.taken)) < length(step);
    let taken = if along { stood.taken } else { [0.0; 3] };
    let ahead = |(at, turn): (V, [f64; 4])| (add(at, taken), turn);
    let (before, left) = (ahead(s.before), ahead(stood.left));
    let [x, _, z] = if body.walks { sub(step, taken) } else { step };
    let was = Structure {
        at: left.0,
        rotation: left.1,
        before: left,
        ..*s
    };
    // The collider calls it touched from farther off, and who jumps isn't taken along.
    let steps_away = stood.touching && x.hypot(z) > FARTHEST_STEP && was.carries(body.bounds);
    let falls_along = steps_away && step[1] < -STILL && !body.walks;
    if falls_along {
        let up = was.fallen_into(body);
        body.shift(sweep(body.bounds, [0.0, up, 0.0]));
    }
    let now = (s.at, s.rotation);
    let (s, taken) = if steps_away {
        (&Structure { before: now, ..*s }, [0.0; 3])
    } else if body.walks {
        (&Structure { before, ..*s }, [0.0; 3])
    } else {
        (s, taken)
    };
    if stood.touching {
        let (at, rotation) = if steps_away { now } else { before };
        let skipped = Structure {
            at,
            rotation,
            before: left,
            ..*s
        };
        let by = skipped.contact_point_motion(body.position);
        if by.iter().any(|v| v.abs() > STILL) {
            body.shift(sweep(body.bounds, by));
        }
    }
    if let Some(height) = stood.height {
        match held_on(s, body, height) {
            Held::Fine => {}
            Held::Back(y) => body.shift([0.0, y - body.position[1], 0.0]),
            Held::Lost => stood.height = None,
        }
    }
    // What an elevator makes up for is no motion of its own, but its floor goes up all the same.
    let drawn = Structure {
        before: stood.left,
        ..*s
    };
    let under = drawn.raised_past(body);
    body.shift(sweep(body.bounds, [0.0, under - under.min(SUNK), 0.0]));
    let mut ridden = ride_on(s, body, taken, sweep);
    // Who touches a block's side is on the ground as well, also as they jump.
    if let Some(r) = ridden
        .as_mut()
        .filter(|r| falls_along && r.on_ground && r.velocity[1] <= 0.0)
    {
        r.velocity[1] = step[1];
    }
    ridden.or_else(|| {
        (body.position != from).then_some(Ridden {
            position: body.position,
            velocity: body.velocity,
            bounced: false,
            surface: false,
            on_ground: false,
        })
    })
}

/// What `savePlayerFromClipping` does about a player who stood on a structure.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Held {
    /// Still where it stood, or a slow enough structure.
    Fine,
    /// Put back on the blocks under it, its feet at this height.
    Back(f64),
    /// Nothing is under it any more.
    Lost,
}

/// `saveClientPlayerFromClipping`: a player who stood `height` above a structure that only moves,
/// and that moves fast up or down, is put back on it when the tick left them in it or over it.
fn held_on(s: &Structure<'_>, body: &Body, height: f64) -> Held {
    let motion = s.at[1] - s.before.0[1];
    let trend = signum(body.position[1] - s.at[1] - height);
    let speed = motion * motion;
    if trend == 0.0
        || trend == signum(motion - body.velocity[1])
        || (trend > 0.0 && speed < 0.1)
        || speed < 0.05
    {
        return Held::Fine;
    }
    let b = &body.bounds;
    let start = body.max_step + s.at[1] + height;
    let reach = (body.position[1] - start).abs().max(5.0);
    let under = [b[0] + 0.25, b[3] - 0.25]
        .into_iter()
        .flat_map(|x| [b[2] + 0.25, b[5] - 0.25].map(|z| [x, z]))
        .flat_map(|[x, z]| {
            s.boxes.iter().filter_map(move |c| {
                let over = x >= c[0] + s.at[0]
                    && x <= c[3] + s.at[0]
                    && z >= c[2] + s.at[2]
                    && z <= c[5] + s.at[2]
                    && start >= c[1] + s.at[1];
                over.then(|| (start - (c[4] + s.at[1])).max(0.0))
            })
        })
        .filter(|down| *down <= reach)
        .reduce(f64::min);
    under.map_or(Held::Lost, |down| Held::Back(start - down))
}

/// Whether the contact spares the body's fall: Create zeroes `fallDistance` only on a surface
/// contact, and a bounce sends the body up before it lands.
pub fn spares_fall(c: &Contact) -> bool {
    c.surface || c.bounced
}

/// What `Entity.canSpawnSprintParticle` reads of a body.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Runner {
    pub sprinting: bool,
    pub in_water: bool,
    pub spectator: bool,
    pub crouching: bool,
    pub in_lava: bool,
    pub alive: bool,
}

/// `Entity.canSpawnSprintParticle`: whether a body kicks up its ground's particles this tick.
pub fn runs(r: &Runner) -> bool {
    r.sprinting && !r.in_water && !r.spectator && !r.crouching && !r.in_lava && r.alive
}

/// `create$onSpawnSprintParticle`: the block offset of the structure's block under a body
/// standing at `position` (0.2 below its feet), and that point in the world, where the
/// particle takes its tint.
pub fn under_feet(s: &Structure<'_>, position: V) -> ([i32; 3], [i32; 3]) {
    let p = [position[0], position[1] - 0.2, position[2]];
    (s.block_at(p), p.map(|v| v.floor() as i32))
}

/// Whether the structure block at `o` has a side with none of the structure's `cells` there:
/// one a body can stand on.
pub fn open(cells: &std::collections::HashSet<[i32; 3]>, o: [i32; 3]) -> bool {
    crate::kinetics::Dir::ALL.iter().any(|d| {
        let v = d.offset();
        !cells.contains(&[o[0] + v[0], o[1] + v[1], o[2] + v[2]])
    })
}

/// `create$onSpawnSprintParticle`'s particle of a body at `position` with box `dimensions`
/// (width, height) moving by `velocity`, from two random floats in 0 to 1: where it starts and
/// its speed. Create spreads it along z by the body's height.
pub fn sprint_particle(position: V, dimensions: [f64; 2], velocity: V, random: [f32; 2]) -> (V, V) {
    let at = [
        position[0] + (f64::from(random[0]) - 0.5) * dimensions[0],
        position[1] + 0.1,
        position[2] + (f64::from(random[1]) - 0.5) * dimensions[1],
    ];
    (at, [velocity[0] * -4.0, 1.5, velocity[2] * -4.0])
}

/// `bounceEntity`: the body's `motion` against the structure's at the contact, mirrored about
/// `normal` and scaled by `factor`; None when it is too slow to bounce.
fn bounced(s: &Structure<'_>, body: &Body, motion: V, normal: V, factor: f64) -> Option<V> {
    if factor == 0.0 || body.suppress_bounce {
        return None;
    }
    let against = sub(motion, s.contact_point_motion(body.position));
    let dv = scale(normal, factor * 2.0 * dot(against, normal));
    if dot(dv, dv) < f64::from(0.1_f32) {
        return None;
    }
    Some(sub(motion, dv))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(_: [i32; 3]) -> Option<Surface> {
        None
    }

    fn slime(_: [i32; 3]) -> Option<Surface> {
        Some(Surface {
            bounce: 0.8,
            friction: 0.8,
            climbable: false,
        })
    }

    fn ice(_: [i32; 3]) -> Option<Surface> {
        Some(Surface {
            bounce: 0.0,
            friction: 0.98,
            climbable: false,
        })
    }

    fn ladder(o: [i32; 3]) -> Option<Surface> {
        (o == [0, 1, 0]).then_some(Surface {
            bounce: 0.0,
            friction: 0.6,
            climbable: true,
        })
    }

    const FLOOR: [Aabb; 1] = [[-0.5, -0.5, -0.5, 0.5, 0.5, 0.5]];

    fn still<'a>(surface: &'a dyn Fn([i32; 3]) -> Option<Surface>) -> Structure<'a> {
        Structure {
            boxes: &FLOOR,
            at: [0.5, 0.5, 0.5],
            rotation: [0.0, 0.0, 0.0, 1.0],
            before: ([0.5, 0.5, 0.5], [0.0, 0.0, 0.0, 1.0]),
            shift: [0.0; 3],
            surface,
        }
    }

    fn standing(moved: V) -> Body {
        Body {
            position: [0.5, 1.0, 0.5],
            bounds: [0.2, 1.0, 0.2, 0.8, 2.8, 0.8],
            velocity: [0.0, -0.0784, 0.0],
            moved,
            max_step: 0.6,
            client_player: true,
            walks: false,
            holds: false,
            suppress_bounce: false,
            item: false,
        }
    }

    #[test]
    fn a_runner_kicks_up_the_block_under_its_feet() {
        let s = still(&plain);
        let b = standing([0.0; 3]);
        assert_eq!(under_feet(&s, b.position), ([0, 0, 0], [0, 0, 0]));
        let mut turned = still(&plain);
        turned.at = [10.5, 64.5, -3.5];
        turned.shift = [1.0, 0.0, 0.0];
        assert_eq!(
            under_feet(&turned, [11.2, 65.0, -3.1]),
            ([0, 0, 0], [11, 64, -4])
        );
        let (at, speed) =
            sprint_particle([1.0, 2.0, 3.0], [0.6, 1.8], [0.25, -0.1, -0.5], [1.0, 0.0]);
        for (a, b) in at.iter().zip([1.3, 2.1, 2.1]) {
            assert!((a - b).abs() < 1e-9, "{at:?}");
        }
        assert_eq!(speed, [-1.0, 1.5, 2.0]);
        let running = Runner {
            sprinting: true,
            alive: true,
            ..Runner::default()
        };
        assert!(runs(&running));
        let cells: std::collections::HashSet<_> = (-1..=1)
            .flat_map(|x| (-1..=1).flat_map(move |y| (-1..=1).map(move |z| [x, y, z])))
            .collect();
        assert!(!open(&cells, [0, 0, 0]));
        assert!(open(&cells, [1, 0, 0]));
        for r in [
            Runner {
                crouching: true,
                ..running
            },
            Runner {
                in_water: true,
                ..running
            },
            Runner {
                in_lava: true,
                ..running
            },
            Runner {
                spectator: true,
                ..running
            },
            Runner {
                alive: false,
                ..running
            },
            Runner {
                sprinting: false,
                ..running
            },
        ] {
            assert!(!runs(&r), "{r:?}");
        }
    }

    #[test]
    fn a_body_on_top_is_on_the_ground() {
        let c = touch(&still(&plain), &standing([0.0, -0.0784, 0.0])).unwrap();
        assert!(c.surface && c.on_ground && !c.bounced);
    }

    /// The host carries only a body that falls onto its collider again each tick.
    #[test]
    fn a_held_body_keeps_falling_onto_the_collider() {
        let c = touch(&still(&plain), &standing([0.0, -0.0784, 0.0])).unwrap();
        assert_eq!(c.velocity, None);
    }

    #[test]
    fn a_body_on_a_sinking_floor_falls_with_it() {
        let mut s = still(&plain);
        s.at[1] -= 0.25;
        let mut b = standing([0.0, -0.0784, 0.0]);
        b.position[1] -= 0.25;
        b.bounds[1] -= 0.25;
        b.bounds[4] -= 0.25;
        assert_eq!(touch(&s, &b).and_then(|c| c.velocity), None);
    }

    #[test]
    fn a_rising_floor_leaves_the_carry_to_the_collider() {
        let mut s = still(&plain);
        s.before.0[1] -= 0.125;
        let c = touch(&s, &standing([0.0, -0.0784, 0.0])).unwrap();
        assert!(c.on_ground);
        assert_eq!(c.velocity.map_or(0.0, |v| v[1]), 0.0);
    }

    /// A boat (or a `living` mount) its player steers, on a floor over nothing that moves by `by` a
    /// tick. It is ticked as vanilla ticks one and then by `carry`, against a server that carries it
    /// too, takes its velocity from the boat's moves and tells the client of a new one every third
    /// tick, `late` ticks later. How far it ends from where it stood once it landed from `fall`
    /// blocks above.
    fn steered_boat(by: V, late: i32, fall: f64, living: bool) -> V {
        let boxes = [[-32.5, -0.5, -6.5, 32.5, 0.5, 6.5]];
        let turn = [0.0, 0.0, 0.0, 1.0];
        let floor = |t: i32| scale(by, f64::from(t));
        let pose = |t: i32| Structure {
            boxes: &boxes,
            at: floor(t),
            rotation: turn,
            before: (floor(t - 1), turn),
            shift: [0.0; 3],
            surface: &plain,
        };
        let boat = |at: V, velocity: V| Body {
            position: at,
            bounds: [
                at[0] - 0.6875,
                at[1],
                at[2] - 0.6875,
                at[0] + 0.6875,
                at[1] + 0.5625,
                at[2] + 0.6875,
            ],
            velocity,
            moved: velocity,
            max_step: 0.0,
            client_player: false,
            walks: false,
            holds: false,
            suppress_bounce: false,
            item: false,
        };
        let mut client = boat([0.0, 0.5 + fall, 0.0], [0.0; 3]);
        let mut server = client.position;
        let drag = if living { 0.546 } else { 0.9 };
        let mut held = None;
        let mut touching = false;
        let mut mail: Vec<(i32, V)> = Vec::new();
        let mut told = [0.0; 3];
        let mut landed = [0.0; 3];
        let mut place = [0.0; 3];
        for t in 1..400 {
            // The client sees the floor a tick ahead now and then, as its clock keeps to the server's.
            let seen = t + i32::from(t % 40 < 20);
            if let Some((_, v)) = mail.iter().rfind(|(at, _)| *at == t) {
                client.velocity = *v;
            }
            if let Some(left) = held {
                client.velocity = kept_velocity(left, client.velocity, living);
            }
            let [x, y, z] = client.velocity;
            client.velocity = [x * drag, y - 0.04, z * drag];
            client.shift(client.velocity);
            let sent = client.position;
            let ahead = i32::from((t - 1) % 40 < 20);
            let mut stood = Stood {
                left: (floor(t - 1 + ahead), turn),
                touching,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            // It may not draw the floor where it is in its first ticks.
            let drawn = fall > 0.0 || by[1] != 0.0 || t > 2;
            let r = drawn.then(|| carry(&pose(seen), &mut client, &mut stood, &mut |_, d| d));
            let r = r.flatten();
            touching = r.is_some_and(|r| r.surface);
            if let Some(r) = r {
                client = boat(r.position, r.velocity);
            }
            held = Some(client.velocity);
            place = sub(client.position, add(floor(seen), [0.0, 0.5, 0.0]));
            if t == 60 {
                landed = place;
            }
            let velocity = sub(sent, server);
            let on = boat(sent, velocity);
            let carried = ride(&pose(t), &on, &mut |_, d| d);
            server = carried.map_or(sent, |r| r.position);
            if t % 3 == 0 && velocity != told {
                told = velocity;
                mail.push((t + 1 + late, velocity));
            }
        }
        let [x, _, z] = landed;
        sub(place, [x, 0.0, z])
    }

    #[test]
    fn a_boat_its_player_steers_stays_on_the_structure_it_stands_on() {
        for late in 0..8 {
            for by in [
                [0.0; 3],
                [0.25, 0.0, 0.0],
                [0.0, 0.25, 0.0],
                [0.0, -0.25, 0.0],
            ] {
                for fall in [0.0, 3.0, 10.0] {
                    let [x, y, z] = steered_boat(by, late, fall, false);
                    assert!(
                        (-0.3..1.0).contains(&y) && x.abs() < 0.6 && z == 0.0,
                        "{by:?} {late} late from {fall}: {:?}",
                        [x, y, z]
                    );
                    let [_, y, _] = steered_boat(by, late, fall, true);
                    assert!(
                        (-0.3..1.0).contains(&y),
                        "a mount, {by:?} {late} late from {fall}: {y}"
                    );
                }
            }
        }
    }

    /// A player on a 13 by 13 floor over nothing, ticked as vanilla ticks one (`aiStep`, `travel`,
    /// gravity) and then by `ride`, the floor posed by `floor` at each tick.
    struct Walker {
        body: Body,
        on_ground: bool,
        /// Ticks since it last touched the floor (`collidingEntities`).
        left: u32,
    }

    const WIDE: [Aabb; 1] = [[-6.5, -0.5, -6.5, 6.5, 0.5, 6.5]];

    impl Walker {
        fn at(position: V) -> Walker {
            let [x, y, z] = position;
            let body = Body {
                position,
                bounds: [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3],
                velocity: [0.0, -0.0784, 0.0],
                ..standing([0.0; 3])
            };
            Walker {
                body,
                on_ground: true,
                left: 0,
            }
        }

        fn tick(&mut self, input: [f64; 2], jump: bool, floor: &dyn Fn(f64) -> (V, f64), t: u32) {
            let v = &mut self.body.velocity;
            if v[0] * v[0] + v[2] * v[2] < 9.0e-6 {
                (v[0], v[2]) = (0.0, 0.0);
            }
            if v[1].abs() < 0.003 {
                v[1] = 0.0;
            }
            if jump && self.on_ground {
                v[1] = v[1].max(f64::from(0.42_f32));
            }
            let (speed, drag) = if self.on_ground {
                (0.1, 0.6 * 0.91)
            } else {
                (0.02, 0.91)
            };
            v[0] += input[0] * 0.98 * speed;
            v[2] += input[1] * 0.98 * speed;
            let moved = *v;
            *v = [v[0] * drag, (v[1] - 0.08) * 0.98, v[2] * drag];
            self.body.shift(moved);
            self.left += 1;
            // `create$onMove`.
            let under = self.on(floor, t)[1] - 0.2;
            self.on_ground = self.left <= 3 && (-0.5..0.5).contains(&under);
            let pose = |t: u32| {
                let (at, deg) = floor(f64::from(t));
                let (s, c) = (deg.to_radians() / 2.0).sin_cos();
                (at, [0.0, s, 0.0, c])
            };
            let now = pose(t + 1);
            let s = Structure {
                boxes: &WIDE,
                at: now.0,
                rotation: now.1,
                before: pose(t),
                shift: [0.0; 3],
                surface: &plain,
            };
            if let Some(r) = ride(&s, &self.body, &mut |_, d| d) {
                let by = sub(r.position, self.body.position);
                self.body.shift(by);
                self.body.velocity = r.velocity;
                self.on_ground |= r.on_ground;
                if r.surface {
                    self.left = 0;
                }
            }
        }

        /// Where it stands on the floor, in the floor's own frame.
        fn on(&self, floor: &dyn Fn(f64) -> (V, f64), t: u32) -> V {
            let (at, deg) = floor(f64::from(t));
            let (s, c) = (deg.to_radians() / 2.0).sin_cos();
            Matrix::of([0.0, -s, 0.0, c]).transform(sub(self.body.position, at))
        }
    }

    /// Floors moving as Create's do: across, up and down, slow and fast, and turning.
    type Floor = Box<dyn Fn(f64) -> (V, f64)>;

    fn floors() -> Vec<Floor> {
        vec![
            Box::new(|t| ([t / 32.0, 0.0, 0.0], 0.0)),
            Box::new(|t| ([t / 4.0, 0.0, 0.0], 0.0)),
            Box::new(|t| ([0.0, t / 32.0, 0.0], 0.0)),
            Box::new(|t| ([0.0, t / 4.0, 0.0], 0.0)),
            Box::new(|t| ([0.0, -t / 32.0, 0.0], 0.0)),
            Box::new(|t| ([0.0, -t / 4.0, 0.0], 0.0)),
            Box::new(|t| ([0.0; 3], 1.2 * t)),
            Box::new(|t| ([0.0; 3], 9.6 * t)),
            Box::new(|t| ([0.3 * t, 0.0, 0.0], 2.0 * t)),
        ]
    }

    #[test]
    fn a_player_standing_on_a_moving_floor_stays_where_it_stands() {
        for (n, floor) in floors().iter().enumerate() {
            let mut w = Walker::at([2.0, 0.5, 1.0]);
            // A floor that drops fast is ahead of the fall at first.
            for t in 0..20 {
                w.tick([0.0; 2], false, floor, t);
            }
            let stood = w.on(floor, 20);
            assert!(length(sub(stood, [2.0, 0.5, 1.0])) < 0.01, "{n}: {stood:?}");
            for t in 20..60 {
                w.tick([0.0; 2], false, floor, t);
                assert!(w.on_ground, "floor {n} tick {t}");
                let off = sub(w.on(floor, t + 1), stood);
                assert!(length(off) < 0.01, "floor {n} tick {t}: {off:?}");
            }
        }
    }

    #[test]
    fn a_player_jumping_on_a_moving_floor_leaves_its_sideways_motion_behind() {
        for per_tick in [1.0 / 32.0, 0.25] {
            let floor = move |t: f64| ([t * per_tick, 0.0, 0.0], 0.0);
            let mut w = Walker::at([2.0, 0.5, 1.0]);
            w.tick([0.0; 2], false, &floor, 0);
            let x = w.body.position[0];
            w.tick([0.0; 2], true, &floor, 1);
            let mut airborne = 1;
            while !w.on_ground {
                assert_eq!(w.body.position[0], x);
                w.tick([0.0; 2], false, &floor, 1 + airborne);
                airborne += 1;
            }
            // Create stands a body on the floor as its next fall would meet it.
            assert_eq!(airborne, 11);
            assert!((w.body.position[0] - x - per_tick).abs() < 1e-9);
        }
    }

    #[test]
    fn a_player_jumping_on_a_rising_floor_rises_less_above_it() {
        let peak = |per_tick: f64| {
            let floor = move |t: f64| ([0.0, t * per_tick, 0.0], 0.0);
            let mut w = Walker::at([2.0, 0.5, 1.0]);
            for t in 0..5 {
                w.tick([0.0; 2], false, &floor, t);
            }
            w.tick([0.0; 2], true, &floor, 5);
            let mut high = 0.0_f64;
            for t in 6..40 {
                high = high.max(w.on(&floor, t)[1] - 0.5);
                w.tick([0.0; 2], false, &floor, t);
            }
            assert!(w.on_ground);
            high
        };
        let (still, rising, sinking) = (peak(0.0), peak(0.1), peak(-0.1));
        assert!((still - 1.2522).abs() < 1e-3, "{still}");
        assert!(rising < still && still < sinking, "{rising} {sinking}");
    }

    #[test]
    fn a_walk_covers_the_same_ground_on_a_moving_floor() {
        let walked = |floor: &dyn Fn(f64) -> (V, f64)| {
            let mut w = Walker::at([-3.0, 0.5, 0.0]);
            for t in 0..20 {
                w.tick([1.0, 0.0], false, floor, t);
            }
            w.on(floor, 20)
        };
        let still = walked(&|_| ([0.0; 3], 0.0));
        for per_tick in [-0.25, -1.0 / 32.0, 1.0 / 32.0, 0.25] {
            let on = walked(&move |t| ([t * per_tick, 0.0, 0.0], 0.0));
            assert!((on[0] - still[0]).abs() < 1e-6, "{on:?} {still:?}");
        }
    }

    #[test]
    fn a_structure_holds_up_who_blocks_in_its_place_would() {
        let box_at = |[x, y, z]: V| [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3];
        let s = still(&plain);
        for (at, held, carried) in [
            ([0.5, 1.0, 0.5], true, true),
            ([0.5, 1.5, 0.5], true, false),
            ([0.5, 1.7, 0.5], false, false),
            ([1.35, 0.2, 0.5], true, false),
            ([1.5, 0.2, 0.5], false, false),
        ] {
            assert_eq!(s.holds_up(box_at(at)), held, "{at:?}");
            assert_eq!(s.carries(box_at(at)), carried, "{at:?}");
        }
        let mut moving = still(&plain);
        moving.before.0[0] -= 0.5;
        let ahead = box_at([1.6, 1.0, 0.5]);
        assert!(moving.carries(ahead) && !s.carries(ahead));
    }

    #[test]
    fn a_structure_holds_up_who_stands_where_it_was_half_a_second_ago() {
        let box_at = |[x, y, z]: V| [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3];
        for motion in [[1.4, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, -0.5, 0.0]] {
            let mut s = still(&plain);
            s.before.0 = sub(s.before.0, motion);
            let late = |ticks: f64| box_at(sub([0.5, 1.0, 0.5], scale(motion, ticks)));
            assert!(!s.holds_up(late(8.0)), "{motion:?}");
            assert!(s.held_up(late(8.0)), "{motion:?}");
            assert!(!s.held_up(late(20.0)), "{motion:?}");
            assert!(!s.held_up(late(-8.0)), "never ahead of it: {motion:?}");
        }
        let s = still(&plain);
        assert!(!s.held_up(box_at([3.0, 1.0, 0.5])));
    }

    /// An elevator at 8 rpm: each move counts as floating, and two of them came in every other tick.
    #[test]
    fn a_slow_ride_down_gets_a_footing_as_its_moves_come_two_at_a_time() {
        let mut on = Afloat::at([0.5, 64.0, 0.5]);
        let gets = (1..80).map(|t| {
            let y = 64.0 - 2.0 * FLOATS * f64::from(t / 2);
            on.needs_footing([0.5, y, 0.5], Some([0.0, -FLOATS, 0.0]))
        });
        assert_eq!(gets.filter(|gets| *gets).count(), 60);
    }

    #[test]
    fn only_a_player_who_does_not_fall_gets_a_footing() {
        let y = |y: f64| [0.5, y, 0.5];
        let up = |y: f64| Some([0.0, y, 0.0]);
        let mut still = Afloat::at(y(64.0));
        let given = (0..100)
            .position(|_| still.needs_footing(y(64.0), up(0.0)))
            .unwrap();
        assert!(given < 8, "before the next stall: {given}");
        let mut down = Afloat::at(y(64.0));
        let sinks = (0..100).position(|_| down.needs_footing(y(64.0), up(-0.1)));
        assert!(sinks.unwrap() > given, "they come down between two moves");
        let mut rising = Afloat::at(y(64.0));
        assert!((1..80).any(|t| rising.needs_footing(y(64.0 + f64::from(t) * 0.5), up(0.5))));
        let mut sinking = Afloat::at(y(64.0));
        assert!((1..80).any(|t| sinking.needs_footing(y(64.0 - f64::from(t) * 0.03), up(-0.03))));
        let mut falling = Afloat::at(y(64.0));
        assert!(!(1..80).any(|t| falling.needs_footing(y(64.0 - f64::from(t) * 0.04), up(-0.04))));
        for (rise, lift, needs) in [(OVER, 0.0, false), (0.42, 0.0, true), (3.0, 1.0, true)] {
            assert_eq!(still.clone().needs_footing(y(64.0 + rise), up(lift)), needs);
        }
        assert!(!still.needs_footing(y(63.5), up(0.0)));
        let mut off_a_slope = Afloat::at(y(64.0));
        let moves = [-0.3, -0.07, -0.05, -0.04, 0.0, 0.0, 0.0];
        let gets = moves.map(|m| off_a_slope.needs_footing(y(off_a_slope.at[1] + m), up(-0.001)));
        assert!(gets[5], "while the last of it comes in: {gets:?}");
    }

    /// At 256 rpm, on an elevator, and with moves that come some at a time, or so late that the lift
    /// has long gone on.
    #[test]
    fn a_rider_going_up_fast_has_a_footing_wherever_they_are_next() {
        for (lift, most) in [
            (0.25, 3),
            (0.49, 1),
            (0.49, 2),
            (0.49, 3),
            (1.0, 1),
            (1.0, 2),
        ] {
            let mut at = [0.5, 64.0, 0.5];
            let mut on = Afloat::at(at);
            for t in 0..40 {
                let moves = if t % most == 0 { most } else { 0 };
                at[1] += lift * f64::from(moves);
                let gets = on.needs_footing(at, (t < 20).then_some([0.0, lift, 0.0]));
                assert!(gets || t < 10, "{lift} {most}: at {t}");
                for f in on.footing(&[]) {
                    let free = f[4] < at[1] - 0.05 || f[1] > at[1] + 0.05 && f[4] < at[1] + 1.8;
                    assert!(free, "{lift}: {f:?}");
                }
                for by in 0..=most {
                    let low = at[1] + lift * f64::from(by) - 0.0625 - AROUND;
                    let reached = on
                        .footing(&[])
                        .iter()
                        .any(|f| f[4] > low && f[1] < low + 2.4);
                    assert!(reached, "{lift}: {by} on");
                }
            }
        }
    }

    #[test]
    fn a_lift_that_turns_round_takes_the_footing_away_at_once() {
        for (sideways, stays) in [(0.0, false), (0.2, true)] {
            let mut on = Afloat::at([0.5, 64.0, 0.5]);
            for t in 1..30 {
                let y = 64.0 + 0.125 * f64::from(t);
                on.needs_footing([0.5, y, 0.5], Some([sideways, 0.125, 0.0]));
            }
            // Their client doesn't know yet, and they rise once more.
            let at = add(on.at, [0.0, 0.125, 0.0]);
            assert_eq!(on.needs_footing(at, Some([sideways, -0.9, 0.0])), stays);
            assert_eq!(on.needs_footing(at, Some([sideways, -0.125, 0.0])), stays);
        }
    }

    #[test]
    fn who_walks_through_a_rider_on_a_fast_lift_has_no_footing_in_their_way() {
        let y = |tick: u32| [0.0, 64.0 + 0.5 * f64::from(tick), 0.0];
        let mut on = Afloat::at(y(0));
        let mut inside = |tick: u32, other: Option<f64>| {
            on.needs_footing(y(tick), Some([0.0, 0.5, 0.0]));
            let other = other.map(|x| [x - 0.3, y(tick)[1] - 1.0, -0.3, x + 0.3, 66.0, 0.3]);
            on.meets(other.as_slice());
            on.footing(other.as_slice()).len() > 1
        };
        assert!((1..20).all(|t| inside(t, None)));
        assert!((20..30).all(|t| inside(t, Some(1.5))), "beside them");
        for t in 30..50 {
            assert!(!inside(t, Some(0.8 - f64::from(t - 30) / 10.0)), "{t}");
        }
        assert!((50..100).any(|t| inside(t, None)), "they went");
        // Who stays that near doesn't cost them their footing.
        let without = (100..400).filter(|t| !inside(*t, Some(0.7))).count();
        assert!(without <= PASSING as usize, "{without}");
    }

    /// The server refuses a move into a collider that is new to them, and they would hang there.
    #[test]
    fn who_comes_down_after_a_lift_has_no_footing_in_their_way() {
        let mut at = [0.5, 64.0, 0.5];
        let mut on = Afloat::at(at);
        let thrown = [0.4, 0.31, 0.23, 0.15, 0.07, -0.01, -0.09, -0.17, -0.25];
        for (t, by) in [0.49; 20].into_iter().chain(thrown).enumerate() {
            at[1] += by;
            let gets = on.needs_footing(at, (t < 20).then_some([0.0, 0.49, 0.0]));
            assert_eq!(gets, (4..20).contains(&t), "{t}");
        }
    }

    #[test]
    fn a_footing_is_in_reach_after_the_next_move() {
        for moves in [
            [[0.0, 0.125, 0.0]; 2],
            [[0.0, 0.5, 0.0], [0.0; 3]],
            [[0.0, 0.49, 0.0]; 2],
            [[1.4, 0.0, 0.0]; 2],
            [[-2.8, 0.0, 0.0], [0.0; 3]],
            [[-0.8, 0.3, 0.8]; 2],
            [[0.8, 0.0, 0.0], [2.4, 0.0, 0.0]],
        ] {
            let mut at = [0.5, 64.0, 0.5];
            let mut on = Afloat::at(at);
            for t in 0..40 {
                at = add(at, moves[t % 2]);
                if !on.needs_footing(at, Some([0.0, (moves[0][1] + moves[1][1]) / 2.0, 0.0])) {
                    continue;
                }
                assert!(on.footing(&[])[0][4] < at[1] - 0.05, "under their feet");
                // `noBlocksAround` looks so far round the player.
                let next = add(at, moves[(t + 1) % 2]);
                let (f, r) = (on.footing(&[])[0], 0.3 + 0.0625);
                assert!(f[0] < next[0] + r && f[3] > next[0] - r, "{f:?} {next:?}");
                assert!(f[2] < next[2] + r && f[5] > next[2] - r, "{f:?} {next:?}");
                // Two moves up at once outrun it; the server counts ticks in a row only.
                let up = moves[(t + 1) % 2][1] - (moves[0][1] + moves[1][1]) / 2.0;
                let reached = f[4] > next[1] - 0.0625 - AROUND;
                assert!(reached || up > 0.0625, "{f:?} {next:?}");
            }
        }
        let mut on = Afloat::at([0.5, 64.0, 0.5]);
        on.needs_footing([500.0, 64.0, 0.5], None);
        assert_eq!(
            on.footing(&[])[0][0],
            499.7,
            "not back to where they were put from"
        );
        let mut on = Afloat::at([0.5, 64.0, 0.5]);
        on.needs_footing([0.5, 65.0, 0.5], Some([0.0, 0.1, 0.0]));
        let top = on.footing(&[])[0][4];
        assert!((top - (65.3 - AROUND)).abs() < 1e-9, "as far as in three");
        on.needs_footing([0.5, 66.0, 0.5], Some([0.0, 0.5, 0.0]));
        assert!(on.footing(&[])[0][4] < 66.0 - 0.05, "off their feet");
    }

    /// Whether the footing, with the bodies of `others` about, is under a player at `at`.
    fn lies_under(on: &Afloat, others: &[Aabb], at: V) -> bool {
        on.footing(others).iter().any(|f| {
            let r = 0.3 + 0.0625;
            f[0] < at[0] + r && f[3] > at[0] - r && f[2] < at[2] + r && f[5] > at[2] - r
        })
    }

    /// A rider whose moves, so many of a tick's in each tick, reach the server.
    fn hears(on: &mut Afloat, way: V, moves: impl IntoIterator<Item = u32>) {
        for n in moves {
            on.needs_footing(add(on.at, way.map(|v| v * f64::from(n))), Some(way));
        }
    }

    #[test]
    fn a_footing_reaches_as_far_along_the_way_as_the_server_lets_a_player_go() {
        for way in [[0.9, 0.0, 0.0], [-0.6, 0.0, 0.7]] {
            let along = |on: &Afloat, far: f64| add(on.at, way.map(|v| v * far / length(way)));
            let mut on = Afloat::at([0.5, 64.0, 0.5]);
            hears(&mut on, way, [0; 20]);
            assert!(on.needs_footing([0.5, 64.0, 0.5], None), "it went on");
            for far in [0.9, HOP, 2.0 * HOP] {
                assert!(lies_under(&on, &[], along(&on, far)), "{far} along {way:?}");
                assert!(!lies_under(&on, &[], along(&on, -far)), "{far} back");
            }
            // They come on, are put back a little and go on from there once more.
            hears(&mut on, way, [4, 3, 0, 0, 0]);
            assert!(lies_under(&on, &[], along(&on, HOP)), "on the way back");
            on.needs_footing(on.at, Some([way[0], 0.4, way[2]]));
            assert!(!lies_under(&on, &[], along(&on, HOP)), "not on a slope");
            hears(&mut on, way, [1; 100]);
            assert!(!lies_under(&on, &[], along(&on, 2.5)), "back for a while");
        }
    }

    /// Two riders in line on a train, whose moves were both held up as it began to climb.
    #[test]
    fn a_footing_is_not_in_the_way_of_who_is_still_behind() {
        let way = [-0.8, 0.25, 0.0];
        let first = [45.4, 108.87, 6.4];
        let behind = [45.99, 107.95, 6.5];
        let at = |[x, y, z]: V| [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3];
        // As the game moves them: up, then along.
        let next = add(behind, [-2.4, 0.75, 0.0]);
        let mut path = at([next[0], next[1], behind[2]]);
        path[3] = behind[0] + 0.3;
        let hits = |on: &Afloat| {
            on.footing(&[])
                .iter()
                .any(|f| crate::collider::overlaps(f, &path))
        };
        let mut on = Afloat::at(first);
        on.takes = way;
        hears(&mut on, way, [1; 20]);
        on.at = first;
        assert!(hits(&on), "it is in the way");
        let mut late = Afloat::at(behind);
        hears(&mut late, way, [1; 20]);
        assert!(!late.is_behind());
        hears(&mut late, way, [0]);
        assert!(late.is_behind());
        on.lets_by(&[at(behind)]);
        assert!(!hits(&on));
        hears(&mut late, way, [2, 1]);
        assert!(late.is_behind(), "more may come");
        // The server disconnects a rider who has no footing for 80 ticks.
        let without = (0..200).filter(|_| {
            on.lets_by(&[at(behind)]);
            on.footing(&[]).is_empty()
        });
        assert!(without.count() < 50);
        let mut level = Afloat::at([45.4, 107.95, 6.4]);
        hears(&mut level, [-0.8, 0.0, 0.0], [1; 20]);
        level.lets_by(&[at(add(level.at, [0.6, 0.0, 0.0]))]);
        assert!(!level.footing(&[]).is_empty(), "under everyone's feet");
        hears(&mut late, way, [0; 100]);
        assert!(!late.is_behind(), "they are gone for good");
    }

    #[test]
    fn a_footing_is_not_in_the_way_of_a_rider_put_back_on_a_slope() {
        let mut s = still(&plain);
        (s.at, s.before.0) = ([8.5, 60.0, 0.5], [8.0, 60.4, 0.5]);
        for (way, level) in [
            ([0.6, -0.4, 0.0], 0),
            ([0.6, 0.4, 0.0], 0),
            ([0.0, -0.2, -0.8], 0),
            ([0.8, -0.2, 0.0], 5),
        ] {
            let mut on = Afloat::at([0.5, 64.0, 0.5]);
            let goes = |t: i32| add(on.at, [f64::from(t) * way[0], 0.0, f64::from(t) * way[2]]);
            let ahead = goes(level);
            on.sees(level > 0 && s.goes_down_ahead(on.at, way, 5.0));
            let takes = if level > 0 {
                [way[0], 0.0, way[2]]
            } else {
                way
            };
            hears(&mut on, takes, [0; 40]);
            (0..40).for_each(|_| on.sees(false));
            for ticks in 1..=12 {
                let [x, y, z] = add(ahead, way.map(|v| v * f64::from(ticks)));
                let body = [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3];
                let hit = |f: &Aabb| (0..3).all(|i| f[i] < body[i + 3] && f[i + 3] > body[i]);
                assert!(!on.footing(&[]).iter().any(hit), "{ticks} along {way:?}");
            }
            assert!(lies_under(&on, &[], on.at));
        }
        let at = [0.5, 64.0, 0.5];
        assert!(!s.goes_down_ahead(at, [-0.8, 0.0, 0.0], 5.0), "behind them");
        assert!(
            !s.goes_down_ahead([-9.0, 64.0, 0.5], [0.8, 0.0, 0.0], 5.0),
            "far ahead"
        );
        s.before.0[1] = 60.0;
        assert!(
            !s.goes_down_ahead(at, [0.8, 0.0, 0.0], 5.0),
            "along the level"
        );
    }

    #[test]
    fn a_rider_whose_moves_come_in_has_a_short_footing() {
        let way = [0.9, 0.0, 0.0];
        for (moves, reach) in [
            ([1, 1, 1, 1, 1, 1], 1.0),
            ([0, 2, 0, 2, 0, 2], 2.0),
            ([0, 0, 3, 0, 1, 2], 3.0),
        ] {
            let mut on = Afloat::at([0.5, 64.0, 0.5]);
            for n in moves.repeat(20) {
                hears(&mut on, way, [n]);
                let at = |ticks: f64| [on.at[0] + ticks * way[0], 64.0, 0.5];
                assert!(!lies_under(&on, &[], at(reach + 1.0)), "{moves:?}");
            }
            assert!(lies_under(&on, &[], add(on.at, way.map(|v| v * reach))));
        }
        let mut still = Afloat::at([0.5, 64.0, 0.5]);
        hears(&mut still, [0.0; 3], [0; 100]);
        hears(&mut still, way, [1]);
        assert_eq!(still.footing(&[]).len(), 1, "it stood still with them");
    }

    #[test]
    fn a_long_footing_keeps_out_of_the_way_of_others() {
        let way = [0.9, 0.0, 0.0];
        let mut on = Afloat::at([0.5, 64.0, 0.5]);
        hears(&mut on, way, [0; 20]);
        let body = |x: f64, y: f64, z: f64| [x - 0.3, y, z - 0.3, x + 0.3, y + 1.8, z + 0.3];
        let ahead = [1.0, 2.0, 5.0, 9.0].map(|far| add(on.at, [far, 0.0, 0.0]));
        for (x, y) in [(5.5, 63.0), (2.5, 63.0), (5.5, 61.7), (-3.5, 63.0)] {
            // Their next moves bring them up to ten blocks on.
            for far in [0.0, 0.9, 5.0, 10.0] {
                let met = body(x + far, y, 0.5);
                let hit = |f: &Aabb| (0..3).all(|i| f[i] < met[i + 3] && f[i + 3] > met[i]);
                assert!(!on.footing(&[body(x, y, 0.5)])[1..].iter().any(hit));
            }
        }
        let before = on.footing(&[body(8.5, 63.0, 0.5)]);
        assert!(before.len() > 4, "up to them");
        // On the same floor, on one above and one far below, and beside the way.
        let apart = [
            body(5.5, 64.0, 0.5),
            body(5.5, 66.0, 0.5),
            body(5.5, 60.5, 0.5),
            body(5.5, 63.0, 3.5),
        ];
        assert!(ahead.iter().all(|at| lies_under(&on, &apart, *at)));
        assert!(
            lies_under(&on, &[body(1.5, 63.0, 0.5)], on.at),
            "always their own"
        );
    }

    #[test]
    fn a_wall_of_the_level_stops_the_carry() {
        let mut s = still(&plain);
        s.before.0[0] -= 0.25;
        let b = standing([0.0; 3]);
        let free = ride(&s, &b, &mut |_, d| d).unwrap();
        assert!((free.position[0] - b.position[0] - 0.25).abs() < 1e-9);
        let held = ride(&s, &b, &mut |_, d| [0.0, d[1], 0.0]).unwrap();
        assert_eq!(held.position[0], b.position[0]);
        assert!(held.on_ground);
    }

    /// An item on a floor `thick` that goes up `fastest` a tick once it is up to speed, after 60
    /// ticks: how high it lies over the floor. It moves as `ItemEntity.tick` moves one at rest.
    fn lying_on_a_rising(thick: f64, fastest: f64, phase: i32, z: f64) -> f64 {
        let boxes = [-1.0, 0.0].map(|z| [-1.5, 0.5 - thick, z, 1.5, 0.5, z + 1.0]);
        let turn = [0.0, 0.0, 0.0, 1.0];
        let mut item = Body {
            position: [0.0, 0.5, z],
            bounds: [-0.125, 0.5, z - 0.125, 0.125, 0.75, z + 0.125],
            velocity: [0.0; 3],
            max_step: 0.0,
            client_player: false,
            walks: false,
            holds: false,
            item: true,
            ..standing([0.0; 3])
        };
        let (mut y, mut speed) = (0.0, 0.0_f64);
        for tick in 0..60 {
            item.velocity[1] -= 0.04;
            if (tick + phase) % 4 == 0 {
                item.shift(item.velocity);
                item.velocity[1] *= 0.98;
            }
            speed = (speed + 0.0175).min(fastest);
            let before = ([0.0, y, 0.0], turn);
            y += speed;
            let s = Structure {
                boxes: &boxes,
                at: [0.0, y, 0.0],
                rotation: turn,
                before,
                shift: [0.0; 3],
                surface: &plain,
            };
            if let Some(r) = ride(&s, &item, &mut |_, d| d) {
                item.shift(sub(r.position, item.position));
                item.velocity = r.velocity;
            }
        }
        item.position[1] - y - 0.5
    }

    #[test]
    fn an_item_stays_on_a_floor_however_fast_it_rises() {
        for thick in [1.0, 0.5, 0.1875] {
            for fastest in [0.125, 0.25, 0.5, 0.75, 1.0] {
                for phase in 0..4 {
                    for z in [0.0, 0.1, 0.3, 0.5, 0.9] {
                        let over = lying_on_a_rising(thick, fastest, phase, z);
                        assert!(
                            (-0.01..1.0).contains(&over),
                            "{thick} {fastest} {z}: {over}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_floor_that_makes_up_for_lost_time_takes_along_who_is_in_the_air_over_it() {
        for (over, fell) in [(0.2, 0.0), (0.2, 0.5), (1.2, 0.1), (2.5, 0.9)] {
            let mut s = still(&plain);
            s.before.0[1] -= 0.2;
            let mut b = standing([0.0; 3]);
            let top = b.position[1];
            b.shift([0.0, over - fell - 4.0, 0.0]);
            (b.moved[1], b.velocity[1]) = (-fell, -fell);
            let mut on = Stood {
                left: (sub(s.at, [0.0, 4.0, 0.0]), s.rotation),
                touching: false,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
            assert!((r.position[1] - top).abs() < 0.11, "{over} {fell}: {r:?}");
            assert!(r.surface && r.velocity[1] >= 0.0, "{over} {fell}: {r:?}");
        }
        // Who is under it stays there.
        let s = still(&plain);
        let mut b = standing([0.0; 3]);
        b.shift([0.0, -7.0, 0.0]);
        let mut on = Stood {
            left: (sub(s.at, [0.0, 4.0, 0.0]), s.rotation),
            touching: false,
            height: None,
            taken: [0.0; 3],
            taker: Taker::None,
        };
        assert_eq!(carry(&s, &mut b, &mut on, &mut |_, d| d), None);
    }

    #[test]
    fn only_a_floor_going_straight_up_and_not_turned_takes_along_what_it_passed() {
        let turned = [0.0, (0.1_f64 / 2.0).sin(), 0.0, (0.1_f64 / 2.0).cos()];
        let under = |shift: V, rotation| {
            let mut s = still(&plain);
            s.before = (sub(s.at, shift), rotation);
            s.rotation = rotation;
            let mut b = standing([0.0; 3]);
            b.shift([0.0, -0.5, 0.0]);
            s.raised_past(&b)
        };
        let level = [0.0, 0.0, 0.0, 1.0];
        assert_eq!(under([0.0, 1.0, 0.0], level), 0.5);
        for still in [
            under([0.0, 0.0, 0.0], level),
            under([0.0, -1.0, 0.0], level),
            under([0.1, 1.0, 0.0], level),
            under([0.0, 1.0, 0.1], level),
            under([0.0, 1.0, 0.0], turned),
        ] {
            assert_eq!(still, 0.0);
        }
    }

    #[test]
    fn a_moving_side_pushes_a_player_out_and_stops_it() {
        let mut s = still(&plain);
        s.before.0[0] -= 0.25;
        let mut b = standing([0.0; 3]);
        b.shift([0.7, -0.9, 0.0]);
        b.velocity = [-0.1, 0.0, 0.0];
        let r = ride(&s, &b, &mut |_, d| d).unwrap();
        assert!(r.position[0] - 0.3 >= 1.0, "{r:?}");
        assert_eq!(r.velocity[0], 0.0);
    }

    #[test]
    fn a_player_a_fast_floor_left_is_put_back_on_it() {
        let mut s = still(&plain);
        s.before.0[1] -= 0.5;
        let mut b = standing([0.0; 3]);
        assert_eq!(held_on(&s, &b, 0.5), Held::Fine);
        b.velocity = [0.0, 0.5, 0.0];
        b.shift([0.0, -0.4, 0.0]);
        b.velocity[1] = 0.9;
        assert_eq!(held_on(&s, &b, 0.5), Held::Fine);
        b.velocity[1] = 0.0;
        let Held::Back(y) = held_on(&s, &b, 0.5) else {
            panic!("{:?}", held_on(&s, &b, 0.5));
        };
        assert!((y - 1.0).abs() < 1e-9, "{y}");
        b.shift([3.0, 0.0, 0.0]);
        assert_eq!(held_on(&s, &b, 0.5), Held::Lost);
        s.before.0[1] = s.at[1] - 0.125;
        assert_eq!(held_on(&s, &b, 0.5), Held::Fine);
    }

    /// A player on a floor that sets off as `floor` has it, `late` ticks before its client sees it.
    fn left_standing(floor: &dyn Fn(f64) -> (V, f64), late: u32, ago: i64) -> V {
        let stood = [2.0, 0.5, 1.0];
        let mut w = Walker::at(stood);
        for _ in 0..late {
            let fall = w.body.velocity[1];
            w.body.shift([0.0, fall, 0.0]);
            w.body.velocity[1] = (fall - 0.08) * 0.98;
        }
        let pose = |t: u32| {
            let (at, deg) = floor(f64::from(t));
            let (s, c) = (deg.to_radians() / 2.0).sin_cos();
            (at, [0.0, s, 0.0, c])
        };
        let at = |now: (V, [f64; 4]), before| Structure {
            boxes: &WIDE,
            at: now.0,
            rotation: now.1,
            before,
            shift: [0.0; 3],
            surface: &plain,
        };
        let start = at(pose(0), pose(0));
        let s = at(pose(late + 1), pose(late));
        let mut on = set_off(&start, ago, stood, &mut w.body).unwrap_or(Stood {
            left: pose(late),
            touching: false,
            height: None,
            taken: [0.0; 3],
            taker: Taker::None,
        });
        if let Some(r) = carry(&s, &mut w.body, &mut on, &mut |_, d| d) {
            w.body.position = r.position;
        }
        w.on(floor, late + 1)
    }

    #[test]
    fn a_player_stays_on_a_structure_their_client_sees_late() {
        let off: [Floor; 6] = [
            Box::new(|t| ([0.0, t * 0.5, 0.0], 0.0)),
            Box::new(|t| ([0.0, t * 0.125, 0.0], 0.0)),
            Box::new(|t| ([0.0, -t * 0.5, 0.0], 0.0)),
            Box::new(|t| ([t * 0.5, 0.0, 0.0], 0.0)),
            Box::new(|t| ([0.0; 3], t * 76.8)),
            Box::new(|t| ([t * 0.5, 0.0, 0.0], t * 4.0)),
        ];
        for (n, floor) in off.iter().enumerate() {
            for late in 1..=4 {
                let on = left_standing(floor, late, i64::from(late));
                let off = length(sub(on, [2.0, 0.5, 1.0]));
                assert!(off < 0.01, "{n}, {late} ticks late: {on:?}");
            }
        }
    }

    #[test]
    fn a_bearing_set_off_where_it_had_no_turn() {
        for (angle, rate, ticks) in [
            (0.0, 76.8, 0),
            (76.8, 76.8, 1),
            (283.2, -76.8, 1),
            (-9.6, -4.8, 2),
            (4.8, -4.8, 0),
            (90.0, 4.8, 0),
            (0.0, 0.0, 0),
            (5.0, 0.0, 0),
        ] {
            assert_eq!(ticks_turned(angle, rate), ticks, "{angle} {rate}");
        }
    }

    #[test]
    fn a_structure_seen_long_after_it_set_off_takes_nobody_along() {
        let floor = |t: f64| ([t * 0.5, 0.0, 0.0], 0.0);
        assert!(left_standing(&floor, 2, 200)[0] < 1.01);
        let start = still(&plain);
        let mut b = standing([0.0; 3]);
        assert_eq!(set_off(&start, 2, [1.9, 1.0, 0.5], &mut b), None);
        // Who jumped as it set off isn't on it.
        b.shift([0.0, 0.42, 0.0]);
        assert_eq!(set_off(&start, 2, [0.5, 1.0, 0.5], &mut b), None);
    }

    /// A boat its player sits in has fallen too far to be pushed up again as the client first sees
    /// the floor on its way.
    #[test]
    fn a_boat_is_put_back_on_a_structure_seen_late() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let start = still(&plain);
        let s = Structure {
            at: [2.0, 0.5, 0.5],
            before: ([1.75, 0.5, 0.5], level),
            ..still(&plain)
        };
        let ground = [0.5, 1.0, 0.5];
        let fallen = || Body {
            position: [0.5, 0.1, 0.5],
            bounds: [-0.1875, 0.1, -0.1875, 1.1875, 0.6625, 1.1875],
            velocity: [0.0, -0.5, 0.0],
            max_step: 0.0,
            client_player: false,
            walks: false,
            holds: false,
            ..standing([0.0, -0.5, 0.0])
        };
        let mut b = fallen();
        let mut on = set_off(&start, 6, ground, &mut b).unwrap();
        let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
        assert!((r.position[0] - 2.0).abs() < 1.0e-6, "{:?}", r.position);
        assert!((r.position[1] - 1.0).abs() < 0.01, "{:?}", r.position);
        assert!(ride(&s, &fallen(), &mut |_, d| d).is_none_or(|r| r.position[1] < 0.9));
    }

    #[test]
    fn a_player_on_a_structure_is_held_with_no_motion_but_up_or_down() {
        let moving = |by: V| Structure {
            at: by,
            before: ([0.0; 3], [0.0, 0.0, 0.0, 1.0]),
            ..still(&plain)
        };
        let held = |s: &Structure<'_>, fell| s.rider_velocity([0.5, 0.5, 0.0], fell);
        assert_eq!(held(&moving([0.8, 0.0, 0.0]), -1.4), [0.0; 3]);
        assert_eq!(held(&moving([0.8, 0.0, 0.0]), 0.42), [0.0, 0.42, 0.0]);
        assert_eq!(held(&moving([0.0, 0.5, 0.0]), 0.0), [0.0, 0.5, 0.0]);
    }

    #[test]
    fn a_body_lies_on_a_structure_where_it_was_however_that_is_turned() {
        let s = |angle: f64, at: V| {
            let (sin, cos) = (angle / 2.0).sin_cos();
            Structure {
                at,
                rotation: [0.0, sin, 0.0, cos],
                ..still(&plain)
            }
        };
        let place = s(0.4, [10.0, 64.0, -3.0]).place_of([12.0, 65.0, -2.0]);
        let there = s(0.4 + std::f64::consts::PI, [30.0, 70.0, 5.0]).point_at(place);
        assert!(length(sub(there, [28.0, 71.0, 4.0])) < 1.0e-9, "{there:?}");
        assert_eq!(lies_at(None, place), place);
        let trembled = add(place, [0.0, -0.02, 0.01]);
        assert_eq!(lies_at(Some(place), trembled), place);
        let pushed = add(place, [0.05, 0.0, 0.0]);
        assert_eq!(lies_at(Some(place), pushed), pushed);
    }

    #[test]
    fn a_rider_not_heard_from_stays_on_for_a_while_and_who_is_run_over_does_not() {
        let mut rider = Afloat::at([0.0; 3]);
        assert!((0..10).all(|_| rider.stays(true, true, false)) && rider.rides());
        assert!((0..40).all(|_| rider.stays(false, false, false) && rider.rides()));
        let mut landed = Afloat::at([0.0; 3]);
        (0..20).for_each(|_| assert!(landed.stays(true, true, false)));
        assert!(
            landed.stays(true, true, true) && landed.rides(),
            "beside it"
        );
        assert!(
            (0..60).all(|_| landed.stays(true, false, true) && landed.rides()),
            "on the track between two carriages"
        );
        assert!(!landed.stays(false, false, true) && !landed.rides());
        assert!(
            landed.stays(true, true, false) && !landed.rides(),
            "met again"
        );
        assert!((0..160).all(|_| rider.stays(false, false, false) && !rider.rides()));
        assert!(!rider.stays(false, false, false), "in the air for 10");
        let mut off = Afloat::let_off([0.0; 3]);
        assert!(off.rides() && off.stays(false, false, false) && off.rides());
        assert!(
            off.stays(true, false, true) && !off.rides(),
            "let off beside it"
        );
        let mut fell = Afloat::let_off([0.0; 3]);
        assert!(fell.stays(true, true, false));
        assert!(
            fell.stays(true, false, true) && fell.rides(),
            "stood on it since"
        );
        let mut hit = Afloat::at([0.0; 3]);
        assert!((0..3).all(|_| hit.stays(true, true, false) && !hit.rides()));
        assert!(!hit.stays(false, false, false));
        let mut under = Afloat::at([0.0; 3]);
        assert!((0..60).all(|_| under.stays(true, false, false) && !under.rides()));
        let s = still(&plain);
        let at = |y: f64| [0.2, y, 0.2, 0.8, y + 1.8, 0.8];
        assert!(s.held_up(at(1.0)) && s.bears(at(1.0)));
        assert!(s.held_up(at(-1.85)) && !s.bears(at(-1.85)), "under it");
    }

    #[test]
    fn who_gets_off_a_seat_at_speed_stands_where_its_structure_is_drawn_and_goes_on_with_it() {
        let v = 0.96;
        let s = |tick: i32| Structure {
            at: [v * f64::from(tick), 0.0, 0.0],
            before: ([v * f64::from(tick - 1), 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
            ..still(&plain)
        };
        let off = Spot {
            at: [0.5, 1.025, 0.5],
            up: 0.0,
        };
        let place = s(0).place_of(s(0).spot_at(off));
        // Their server had the structure three ticks ago.
        let told = s(0).spot_at(off);
        let at = off_seat(&s(3), off, told, told).unwrap();
        assert!(length(sub(at, add(told, [3.0 * v, 0.0, 0.0]))) < 1.0e-9);
        assert_eq!(off_seat(&s(500), off, told, told), None);
        let mut body = Body {
            position: at,
            bounds: [
                at[0] - 0.3,
                at[1],
                at[2] - 0.3,
                at[0] + 0.3,
                at[1] + 1.8,
                at[2] + 0.3,
            ],
            velocity: [0.0, -0.0784, 0.0],
            moved: [0.0, -0.0784, 0.0],
            client_player: true,
            walks: false,
            holds: false,
            max_step: 0.6,
            suppress_bounce: false,
            item: false,
        };
        let mut on = Stood {
            left: (s(3).at, s(3).rotation),
            touching: true,
            height: None,
            taken: [0.0; 3],
            taker: Taker::None,
        };
        let r = carry(&s(4), &mut body, &mut on, &mut |_, d| d);
        let now = r.map_or(body.position, |r| r.position);
        let moved = sub(s(4).place_of(now), place);
        assert!(moved[0].abs() < 0.05 && moved[2].abs() < 0.05, "{moved:?}");
    }

    #[test]
    fn who_is_teleported_out_of_a_seat_stays_where_that_took_them() {
        let off = Spot {
            at: [0.5, 1.025, 0.5],
            up: 0.0,
        };
        for v in [0.0, 0.96] {
            let s = |tick: i32| Structure {
                at: [v * f64::from(tick), 0.0, 0.0],
                ..still(&plain)
            };
            let let_off = s(0).spot_at(off);
            let drawn = s(3).spot_at(off);
            let to = |by: V| off_seat(&s(3), off, let_off, add(let_off, by));
            assert_eq!(to([0.0; 3]), Some(drawn));
            assert_eq!(to([0.0, 0.0, 5.0]), None);
            assert_eq!(to([0.0, 0.0, -5.0]), None);
            assert_eq!(to([0.96, 0.0, 0.0]), None, "where the seat was since");
        }
    }

    #[test]
    fn who_the_next_carriage_takes_sideways_still_goes_down_with_their_own() {
        let step = [0.55, -0.36, 0.0];
        let s = Structure {
            at: add([0.5; 3], step),
            ..still(&plain)
        };
        let taken = [0.726, 0.0, 0.0];
        let mut body = standing([0.0, -0.0155, 0.0]);
        let place = still(&plain).place_of(body.position);
        body.shift(taken);
        let mut on = Stood {
            left: ([0.5; 3], [0.0, 0.0, 0.0, 1.0]),
            touching: true,
            height: None,
            taken,
            taker: Taker::None,
        };
        let now = carry(&s, &mut body, &mut on, &mut |_, d| d)
            .unwrap()
            .position;
        let off = sub(s.place_of(now), place);
        assert!(length(off) < 0.05, "{off:?}");
    }

    #[test]
    fn a_player_the_server_puts_back_along_their_way_goes_on_from_where_they_were() {
        let at = |x: f64| [x, 64.0, 0.0];
        // Put back at `x`, they stay there first.
        let put_back = |t: &mut Trail, x: f64, left: f64| {
            for tick in 0..STAYS {
                let now = if tick == 0 { x } else { left };
                assert_eq!(t.resumes(at(now)), Some([at(x), at(left)]));
            }
            t.resumes(at(left))
        };
        let mut t = Trail::default();
        assert_eq!(t.resumes(at(0.0)), None);
        for tick in 0..30 {
            let x = f64::from(tick);
            t.went(at(x), at(x + 1.0), true);
            assert_eq!(t.resumes(at(x + 1.0)), None, "left alone");
        }
        assert_eq!(put_back(&mut t.clone(), 27.0, 30.0), Some([at(30.0); 2]));
        assert!(t.elsewhere(at(25.3)) && !t.elsewhere(at(30.0)) && !t.elsewhere(at(27.0)));
        assert_eq!(t.resumes(at(25.3)), None, "a teleport elsewhere");
        let far = put_back(&mut t, 8.0, 30.0);
        assert_eq!(far, Some([at(12.0), at(30.0)]), "a hop at a time");
        t.went(at(12.0), at(31.0), true);
        assert_eq!(t.resumes(at(31.0)), Some([at(16.0), at(31.0)]));
        let mut gone = t.clone();
        assert_eq!(gone.resumes(at(500.0)), None);
        assert_eq!(
            gone.resumes(at(31.0)),
            None,
            "the server had them elsewhere"
        );
        gone.went(at(500.0), at(501.0), true);
        assert_eq!(gone.resumes(at(20.0)), None, "nor is that their way");
        let over = |x: f64| [x, 64.6, 0.0];
        assert_eq!(t.resumes(at(8.0)), Some([over(12.0), at(31.0)]), "refused");
        t.went(over(12.0), at(31.0), true);
        assert_eq!(t.resumes(at(31.0)), Some([over(16.0), at(31.0)]));
        let again = t.resumes(at(8.0));
        assert_eq!(again, Some([at(12.0), at(31.0)]), "and not over");
        for x in [12.0, 16.0, 20.0, 24.0] {
            t.went(at(x), at(31.0), true);
            assert_eq!(t.resumes(at(31.0)), Some([at(x + 4.0), at(31.0)]));
        }
        t.went(at(28.0), at(30.0), true);
        assert_eq!(t.resumes(at(30.0)), Some([at(30.0); 2]));
        assert_eq!(t.resumes(at(30.0)), None);
        (0..AIRBORNE).for_each(|_| t.went(at(30.0), at(30.0), false));
        let last = put_back(&mut t, 28.0, 30.0);
        assert_eq!(last, Some([over(30.0), at(30.0)]));
        t.went(at(30.0), at(30.0), false);
        assert_eq!(t.resumes(at(28.0)), None, "long off it");
        t.went(at(30.0), at(30.0), false);
        assert_eq!(t.resumes(at(30.0)), None);
    }

    /// A client and its server, `late` ticks apart: each tick the train takes the player on along
    /// `way` by a place, and the server, whom `at_once` moves reach in a tick, lets them go `lets`
    /// blocks in one. For how many ticks the server had them elsewhere, and how far from where they
    /// were in the end.
    fn put_back(way: &[V], from: usize, late: usize, at_once: usize, lets: f64) -> (usize, f64) {
        let (mut t, mut now) = (Trail::default(), way[0]);
        let (mut server, mut away) = (way[0], 0);
        let mut backs = VecDeque::new();
        let mut start = way[0];
        for (tick, left) in way.iter().enumerate() {
            while backs.front().is_some_and(|(at, _)| *at <= tick) {
                now = backs.pop_front().unwrap().1;
            }
            let on = t.resumes(now);
            let given_up = on.is_none() && length(sub(now, server)) < 1.0e-9 && tick > from;
            if given_up && length(sub(now, way[tick - 1])) > 1.0 {
                return (away, f64::INFINITY);
            }
            let told = on.map_or(now, |[hop, _]| hop);
            // Nothing got through until `from`.
            if tick % at_once == 0 {
                start = server;
            }
            let far = lets * ((tick % at_once + 1) as f64).sqrt();
            if tick <= 1 || tick >= from && backs.is_empty() && length(sub(told, start)) < far {
                server = told;
            } else if tick >= from && backs.is_empty() {
                backs.push_back((tick + 1 + late, server));
            }
            away += usize::from(tick >= from && length(sub(server, told)) > 1.0e-9);
            t.went(told, *left, true);
            now = *left;
        }
        (away, length(sub(server, now)))
    }

    #[test]
    fn a_player_put_back_catches_up_over_any_gap() {
        for step in [0.9, 8.0, 9.045, 9.5, 12.0, 18.0, 25.0] {
            // The client had the train catch up by `step` a tick, and goes on at its speed.
            let mut x = 0.0;
            let way = (0..100).map(|i| {
                x += if (5..9).contains(&i) { step } else { 0.9 };
                [x, 64.0, 0.0]
            });
            let way = way.collect::<Vec<_>>();
            for (late, at_once) in [(0, 1), (2, 1), (4, 1), (0, 2), (2, 2), (4, 3)] {
                let (away, rest) = put_back(&way, 10, late, at_once, ALLOWED);
                let told = format!("{step} {late} {at_once}: {away} {rest}");
                assert!(away <= TRIES && rest < 1.0, "{told}");
            }
        }
    }

    #[test]
    fn a_player_put_back_gets_past_a_boat_that_rides_behind_them() {
        let way = |tick: usize| [0.9 * tick as f64, 64.0, 0.0];
        for late in 0..8 {
            let (mut t, mut now, mut server) = (Trail::default(), way(0), way(0));
            let mut backs = VecDeque::new();
            for tick in 0..100 {
                while backs.front().is_some_and(|(at, _)| *at <= tick) {
                    now = backs.pop_front().unwrap().1;
                }
                let told = t.resumes(now).map_or(now, |[hop, _]| hop);
                let boat = way(tick)[0] - 2.2;
                let blocked = told[1] < 64.5 && server[0] < boat && told[0] > boat;
                if tick != 10 && !blocked && backs.is_empty() {
                    server = told;
                } else if backs.is_empty() {
                    backs.push_back((tick + 1 + late, server));
                }
                t.went(told, way(tick + 1), true);
                now = way(tick + 1);
            }
            assert!(length(sub(server, now)) < 1.5, "{late}: {server:?} {now:?}");
        }
    }

    #[test]
    fn a_player_who_got_back_once_is_left_behind_as_well() {
        // From 60 on they can't keep up.
        let way = |tick: usize| {
            let x = 0.9 * tick as f64 + 6.0 * tick.saturating_sub(60) as f64;
            [x, 64.0, 0.0]
        };
        for late in 0..6 {
            let (mut t, mut now, mut server) = (Trail::default(), way(0), way(0));
            let mut backs = VecDeque::new();
            let left_behind = (0..200).find(|&tick| {
                while backs.front().is_some_and(|(at, _)| *at <= tick) {
                    now = backs.pop_front().unwrap().1;
                }
                let on = t.resumes(now);
                let told = on.map_or(now, |[hop, _]| hop);
                let far = length(sub(told, server)) >= ALLOWED;
                let stopped = tick == 10 || tick > 60 && tick % 6 == 0 || far;
                if backs.is_empty() && stopped {
                    backs.push_back((tick + 1 + late, server));
                } else if backs.is_empty() {
                    server = told;
                }
                let gone = on.is_none() && length(sub(now, way(tick))) > 1.0e-3;
                t.went(told, way(tick + 1), true);
                now = way(tick + 1);
                gone
            });
            let at = left_behind.expect("they are left behind");
            assert!((60..60 + 80).contains(&at), "{late}: {at}");
        }
    }

    #[test]
    fn a_player_put_back_time_after_time_goes_on_while_they_get_there() {
        let way = |tick: usize| [0.9 * tick as f64, 64.0, 0.0];
        let mut t = Trail::default();
        let mut told = VecDeque::new();
        for tick in 0..400 {
            let back = tick > 20 && tick % 12 == 0;
            // Where the server had them four ticks ago.
            let now = if back {
                told[told.len() - 4]
            } else {
                way(tick)
            };
            let on = t.resumes(now);
            assert!(on.is_some() || tick < 24 || tick % 12 > 4, "left at {tick}");
            told.push_back(on.map_or(now, |[hop, _]| hop));
            t.went(told[tick], way(tick + 1), true);
        }
    }

    #[test]
    fn a_player_put_back_goes_on_as_long_as_they_have_less_to_go_each_time() {
        // For how long they try, `nearer` every 30 ticks.
        let tries = |nearer: f64| {
            let mut t = Trail::default();
            let x = |tick: usize| [tick as f64, 64.0, 0.0];
            (0..60).for_each(|tick| t.went(x(tick), x(tick + 1), true));
            let left = x(60);
            let mut tick = 0;
            while tick < 80 {
                let to = nearer * (tick / 30) as f64;
                let back = tick % 3 == 0;
                let now = if back { x(30 + to as usize) } else { left };
                if t.resumes(now).is_none() {
                    break;
                }
                t.went(now, left, true);
                tick += 1;
            }
            tick
        };
        assert!(tries(0.0) <= TRIES + STAYS, "no nearer: {}", tries(0.0));
        assert_eq!(tries(10.0), 80);
    }

    #[test]
    fn a_player_put_back_follows_a_bend() {
        // Out, across and back beside where they came from: no place in reach is nearer.
        let way = (0..100).map(|i| {
            let d = f64::from(i);
            let x = d.min(20.0) - (d - 35.0).max(0.0);
            [x, 64.0, (d - 20.0).clamp(0.0, 15.0)]
        });
        let way = way.collect::<Vec<_>>();
        for from in [25, 35, 45, 50] {
            let (away, rest) = put_back(&way, from, 1, 1, ALLOWED);
            assert!(away <= TRIES && rest < 1.5, "{from}: {away} {rest}");
        }
    }

    #[test]
    fn a_player_the_server_lets_go_nowhere_is_left_behind_before_it_kicks_them() {
        let way = (0..400)
            .map(|i| [0.9 * f64::from(i), 64.0, 0.0])
            .collect::<Vec<_>>();
        for late in 0..24 {
            let (away, rest) = put_back(&way, 30, late, 1, 0.5);
            assert!(away < 80 && rest == f64::INFINITY, "{late}: {away} {rest}");
        }
    }

    /// A train's client that was stuck for a while has it catch up by blocks a tick: more than the
    /// floor behind the player is long.
    #[test]
    fn a_train_that_catches_up_takes_along_who_stands_on_it() {
        let level = [0.0, 0.0, 0.0, 1.0];
        // In the middle and near either end.
        for x in [2.0, 5.2, -5.2, 6.6, -6.6] {
            let mut w = Walker::at([x, 0.5, 1.0]);
            let mut at = [0.0; 3];
            for step in [0.8, 1.3, -1.3, 8.0, 7.2, 4.0, 0.8, 0.4, -9.0, -0.8] {
                let before = at;
                at[0] += step;
                let s = Structure {
                    boxes: &WIDE,
                    at,
                    rotation: level,
                    before: (before, level),
                    shift: [0.0; 3],
                    surface: &plain,
                };
                let mut on = Stood {
                    left: (before, level),
                    touching: true,
                    height: Some(0.5),
                    taken: [0.0; 3],
                    taker: Taker::None,
                };
                let b = &mut w.body;
                b.velocity = [0.0, -0.0784, 0.0];
                let r = carry(&s, b, &mut on, &mut |_, d| d).unwrap();
                assert!(r.surface && r.on_ground, "{x} {step}");
                b.shift(sub(r.position, b.position));
                let off = length(sub(b.position, add(at, [x, 0.5, 1.0])));
                assert!(off < 0.01, "{x} {step}: {:?}", b.position);
            }
        }
    }

    /// A carriage that goes up a slope and tilts as it does, the player behind its front bogey.
    #[test]
    fn a_player_stays_on_a_carriage_going_up_a_slope() {
        let pose = |t: u32| {
            let tilt = (f64::from(t) * 1.5).min(30.0).to_radians();
            let gone = f64::from(t) * 0.6;
            let up = (gone - 12.0 * tilt.min(0.5)).max(0.0) * tilt.sin();
            let (sin, cos) = (-tilt / 2.0).sin_cos();
            ([-gone * tilt.cos(), up, 0.0], [0.0, 0.0, sin, cos])
        };
        let stood_at = [4.0, 0.5, 1.0];
        let mut b = Walker::at(stood_at).body;
        for t in 0..60 {
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            let now = pose(t + 1);
            let s = Structure {
                boxes: &WIDE,
                at: now.0,
                rotation: now.1,
                before: pose(t),
                shift: [0.0; 3],
                surface: &plain,
            };
            let mut on = Stood {
                left: pose(t),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d);
            let r = r.filter(|r| r.surface).unwrap_or_else(|| panic!("{t}"));
            b.shift(sub(r.position, b.position));
            b.velocity = r.velocity;
            let [x, _, z] = sub(s.place_of(b.position), stood_at);
            assert!(x.hypot(z) < 0.2, "{t}: {x} {z}");
            b.shift([0.0, b.velocity[1], 0.0]);
        }
    }

    /// At the top of a slope the end of the carriage behind, still level, pushes who stands at the end
    /// of one already going down, farther than their own goes in a tick.
    #[test]
    fn a_player_pushed_along_a_carriage_going_down_stays_on_it() {
        let tilt = -22.0_f64.to_radians();
        let (sin, cos) = (tilt / 2.0).sin_cos();
        let pose = |t: u32| {
            let gone = f64::from(t) * 0.6;
            let at = [gone * tilt.cos(), gone * tilt.sin(), 0.0];
            (at, [0.0, 0.0, sin, cos])
        };
        let on_deck = Structure {
            boxes: &WIDE,
            at: pose(0).0,
            rotation: pose(0).1,
            before: pose(0),
            shift: [0.0; 3],
            surface: &plain,
        };
        let deck = 0.5 + 0.3 * tilt.sin().abs();
        let mut b = Walker::at(on_deck.point_at([1.0, deck, 1.0])).body;
        for t in 0..20 {
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            b.moved = b.velocity;
            b.shift([0.0, b.velocity[1], 0.0]);
            let now = pose(t + 1);
            let s = Structure {
                at: now.0,
                rotation: now.1,
                before: pose(t),
                ..on_deck
            };
            let taken = [if t == 10 { 1.2 } else { 0.0 }, 0.0, 0.0];
            b.shift(taken);
            let mut on = Stood {
                left: pose(t),
                touching: true,
                height: None,
                taken,
                taker: Taker::None,
            };
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d);
            let r = r.filter(|r| r.surface).unwrap_or_else(|| panic!("{t}"));
            b.shift(sub(r.position, b.position));
            b.velocity = r.velocity;
            let [x, y, _] = s.place_of(b.position);
            let over = if t == 10 { 0.25 } else { 0.05 };
            assert!((y - deck).abs() < over, "{t}: {y} over {deck}");
            let pushed = if t < 10 { 0.0 } else { 1.2 };
            assert!((x - 1.0 - pushed).abs() < 0.15, "{t}: {x}");
        }
    }

    /// How high over the deck of a carriage going down a slope a player gets, who walks at what is
    /// beside them from the start and jumps after five ticks.
    fn jumps_going_down(
        boxes: &[Aabb],
        surface: &dyn Fn([i32; 3]) -> Option<Surface>,
        start: V,
    ) -> f64 {
        let tilt = -22.0_f64.to_radians();
        let (sin, cos) = (tilt / 2.0).sin_cos();
        let pose = |t: u32| {
            let gone = f64::from(t) * 0.6;
            let at = [gone * tilt.cos(), gone * tilt.sin(), 0.0];
            (at, [0.0, 0.0, sin, cos])
        };
        let at = |t: u32| Structure {
            boxes,
            at: pose(t + 1).0,
            rotation: pose(t + 1).1,
            before: pose(t),
            shift: [0.0; 3],
            surface,
        };
        let mut b = Walker::at(
            Structure {
                at: [0.0; 3],
                ..at(0)
            }
            .point_at(start),
        )
        .body;
        let (mut touching, mut highest) = (true, 0.0_f64);
        for t in 0..12 {
            b.velocity[2] = 0.12;
            if t == 5 {
                b.velocity[1] = f64::from(0.42_f32);
            }
            b.moved = b.velocity;
            b.shift(b.moved);
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            let s = at(t);
            let mut on = Stood {
                left: pose(t),
                touching,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d);
            touching = r.is_some_and(|r| r.surface);
            if let Some(r) = r {
                b.shift(sub(r.position, b.position));
                b.velocity = r.velocity;
            }
            highest = highest.max(s.place_of(b.position)[1] - 0.5);
        }
        highest
    }

    /// Touching a block's side counts as standing.
    #[test]
    fn a_player_jumps_onto_a_block_of_a_carriage_going_down() {
        let boxes = [WIDE[0], [-3.0, 0.5, 0.5, 3.0, 1.5, 1.5]];
        let up = jumps_going_down(&boxes, &plain, [0.0, 0.62, 0.0]);
        assert!(up > 1.0, "{up}");
    }

    #[test]
    fn a_player_climbs_a_ladder_of_a_carriage_going_down() {
        let boxes = [WIDE[0], [0.5, 0.5, 1.3125, 1.5, 3.5, 1.5]];
        let rungs = |[x, y, z]: [i32; 3]| {
            let on = x == 1 && (1..=3).contains(&y) && z == 1;
            on.then(|| ladder([0, 1, 0])).flatten()
        };
        let up = jumps_going_down(&boxes, &rungs, [1.0, 0.62, 1.0]);
        assert!(up > 0.8, "{up}");
    }

    /// `contraptionMotion.y`, whatever another carriage did to them first.
    #[test]
    fn a_carriage_gives_a_player_its_own_speed_not_what_is_missing() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let s = Structure {
            boxes: &WIDE,
            at: [0.2, -0.1, 0.0],
            rotation: level,
            before: ([0.0; 3], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let taken = [0.2, -0.25, 0.0];
        let mut b = Walker::at(add([2.0, 0.5, 1.0], taken)).body;
        b.velocity[1] = -0.3;
        let mut on = Stood {
            left: s.before,
            touching: false,
            height: None,
            taken,
            taker: Taker::None,
        };
        let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
        assert!((r.velocity[1] + 0.1).abs() < 1.0e-9, "{:?}", r.velocity);
    }

    /// A slope's foot, after `way` along the track.
    fn foot(way: f64) -> V {
        let (slope, radius) = (30.0_f64.to_radians(), 10.0);
        let left = (slope - way / radius).clamp(0.0, slope);
        let before = way.min(0.0);
        let after = (way - radius * slope).max(0.0);
        [
            before * slope.cos() + radius * (slope.sin() - left.sin()) + after,
            -before * slope.sin() - radius * (left.cos() - slope.cos()),
            0.0,
        ]
    }

    /// Where on the first of two carriages, which is `long`, a player gets who stands at `x` on it, while
    /// the train goes down a slope and onto the level. From tick `walks` on they walk ahead, until they
    /// are well onto the second, and `keys` is whether the rules are told. `waits` is whether a carriage
    /// comes after the other.
    fn ends_up(x: f64, long: f64, walks: u32, keys: bool, waits: fn(bool, V) -> bool) -> V {
        let pose = |t: u32, car: usize| {
            let way = f64::from(t) * 0.7 - 30.0 + 9.0 * car as f64;
            let [at, to] = [way, way + 5.0].map(foot);
            let (sin, cos) = ((to[1] - at[1]).atan2(to[0] - at[0]) / 2.0).sin_cos();
            (at, [0.0, 0.0, sin, cos])
        };
        let deck = [[-1.5, 0.5, -1.5, long - 1.5, 1.5, 1.5]];
        let carriage = |t: u32, car: usize| Structure {
            boxes: &deck,
            at: pose(t + 1, car).0,
            rotation: pose(t + 1, car).1,
            before: pose(t, car),
            shift: [0.0; 3],
            surface: &plain,
        };
        let start = Structure {
            at: pose(0, 0).0,
            rotation: pose(0, 0).1,
            ..carriage(0, 0)
        };
        let mut b = Walker::at(start.point_at([x, 1.7, 0.0])).body;
        let (mut touching, mut held) = ([true, false], Some(0));
        for t in 0..80 {
            let air = touching == [false; 2];
            let presses = t >= walks && carriage(t, 0).place_of(b.position)[0] < 10.0;
            b.walks = keys && presses;
            let push = if air { 0.02 } else { 0.1 };
            b.velocity[0] += if presses { 0.98 * push } else { 0.0 };
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            b.moved = b.velocity;
            b.shift(b.moved);
            b.velocity[0] *= if air { 0.91 } else { 0.546 };
            let (mut taken, was) = ([0.0; 3], held.take().filter(|_| !b.walks));
            let mut order = [0, 1];
            let step = sub(pose(t + 1, 0).0, pose(t, 0).0);
            if waits(was == Some(0), step) {
                order = [1, 0];
            }
            for car in order {
                let mut on = Stood {
                    left: pose(t, car),
                    touching: touching[car],
                    height: None,
                    taken,
                    taker: Taker::None,
                };
                let from = b.position;
                let r = carry(&carriage(t, car), &mut b, &mut on, &mut |_, d| d);
                touching[car] = r.is_some_and(|r| r.surface);
                if let Some(r) = r {
                    b.shift(sub(r.position, b.position));
                    b.velocity = r.velocity;
                    taken = add(taken, sub(b.position, from));
                }
                if touching[car] {
                    held = Some(car);
                }
            }
        }
        carriage(79, 0).place_of(b.position)
    }

    /// How far a player who stands at `x` on carriage `on` of two gets from there while the train goes
    /// down a slope and onto the level, or back up. `clock` is the tick of each pass, and what they
    /// are drawn to move by in it is that of the last tick alone.
    fn strays(on: usize, x: f64, clock: &[i32]) -> f64 {
        let up = clock[0] > clock[clock.len() - 1];
        let pose = |t: i32, car: usize| {
            let way = f64::from(t) * 0.7 - 30.0 + 9.0 * car as f64;
            let [at, to] = [way, way + 5.0].map(foot);
            let (sin, cos) = ((to[1] - at[1]).atan2(to[0] - at[0]) / 2.0).sin_cos();
            (at, [0.0, 0.0, sin, cos])
        };
        let deck = [[-1.5, 0.5, -1.5, 7.5, 1.5, 1.5]];
        let carriage = |t: i32, car: usize| Structure {
            boxes: &deck,
            at: pose(t, car).0,
            rotation: pose(t, car).1,
            before: pose(if up { t + 1 } else { t - 1 }, car),
            shift: [0.0; 3],
            surface: &plain,
        };
        let mut b = Walker::at(carriage(clock[0], on).point_at([x, 1.5, 0.0])).body;
        b.velocity = STANDS;
        let mut left = [0, 1].map(|car| pose(clock[0], car));
        let (mut touching, mut held) = ([on == 0, on == 1], Some(on));
        let (mut ground, mut far) = (true, 0.0_f64);
        for &t in &clock[1..] {
            b.moved = b.velocity;
            b.shift(b.moved);
            let drag = if ground { 0.546 } else { 0.91 };
            let [vx, vy, vz] = b.velocity;
            b.velocity = [vx * drag, (vy - 0.08) * 0.98, vz * drag];
            ground = false;
            let stood = |car: usize, touching, taker| Stood {
                left: left[car],
                touching,
                height: None,
                taken: [0.0; 3],
                taker,
            };
            let holder = held.take().filter(|&car| {
                let on = stood(car, touching[car], Taker::None);
                take_along(
                    &carriage(t, car),
                    &mut b,
                    &on,
                    0.0,
                    false,
                    &mut |_, d| d,
                    &|_| true,
                )
                .is_some()
            });
            let first = holder.unwrap_or(0);
            for car in [first, 1 - first] {
                let taker = match holder {
                    None => Taker::None,
                    Some(by) if by == car => Taker::This,
                    Some(_) => Taker::Another { fellow: true },
                };
                let mut on = stood(car, touching[car], taker);
                let r = carry(&carriage(t, car), &mut b, &mut on, &mut |_, d| d);
                touching[car] = r.is_some_and(|r| r.surface);
                if let Some(r) = r {
                    b.shift(sub(r.position, b.position));
                    b.velocity = r.velocity;
                    ground |= r.on_ground;
                }
                if touching[car] {
                    held = Some(car);
                }
            }
            left = [0, 1].map(|car| pose(t, car));
            if let Some(car) = holder.filter(|&car| carriage(t, car).keeps(b.bounds)) {
                (held, touching[car]) = (Some(car), true);
            }
            let place = carriage(t, on).place_of(b.position);
            far = far.max(length(sub(place, [x, 1.5, 0.0])));
        }
        far
    }

    /// The clocks of #1175 and #1345: a game that stutters, hears late or slows down.
    #[test]
    fn who_stands_on_a_carriage_stays_in_their_place_whatever_the_clock_does() {
        let mut clocks: Vec<(String, Vec<i32>)> = vec![("runs".into(), (0..80).collect())];
        for at in (5..70).step_by(5) {
            for by in [2, 4, 7] {
                let jumps = (0..80).filter(|t| !(at..at + by).contains(t));
                clocks.push((format!("jumps {by} at {at}"), jumps.collect()));
                let stands = (0..80).map(|t| if (at..at + by).contains(&t) { at } else { t });
                clocks.push((format!("stands {by} at {at}"), stands.collect()));
                let back = (0..at).chain(at - by..80);
                clocks.push((format!("goes back {by} at {at}"), back.collect()));
            }
        }
        let brakes = (0..160).map(|t| (f64::from(t) - f64::from(t * t) / 320.0) as i32);
        clocks.push(("brakes".into(), brakes.collect()));
        // On a slope a player's box stands on its edge, up to 0.18 above the floor under its middle.
        for (name, down) in clocks {
            let up: Vec<_> = down.iter().map(|t| 80 - t).collect();
            for clock in [down, up] {
                for (on, x) in [0, 1]
                    .into_iter()
                    .flat_map(|on| [-1.2, 0.0, 3.0, 6.0, 7.2].map(|x| (on, x)))
                {
                    let far = strays(on, x, &clock);
                    assert!(far < 0.2, "{name}, from {}, {on} at {x}: {far}", clock[0]);
                }
            }
        }
    }

    /// A lift whose place the server tells anew after a stutter, up or down.
    #[test]
    fn who_stands_on_a_lift_goes_with_it_however_far_it_jumps() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let floor = |y: f64, from: f64| Structure {
            boxes: &WIDE,
            at: [0.0, y, 0.0],
            rotation: level,
            before: ([0.0, from, 0.0], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let taken = |hopped, rose: f64, left: f64, from: f64, to: f64| {
            let mut b = Walker::at([1.0, left + 0.5 + rose, 1.0]).body;
            b.moved = [0.0, rose, 0.0];
            let on = Stood {
                left: ([0.0, left, 0.0], level),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            take_along(
                &floor(to, from),
                &mut b,
                &on,
                0.0,
                hopped,
                &mut |_, d| d,
                &|_| true,
            )
            .map(|_| b.position[1] - to)
        };
        for (rose, left, from, to) in [
            (0.0, 50.0, 58.9, 59.4),
            (0.49, 50.0, 58.93, 59.4),
            (0.0, 50.0, 40.5, 40.0),
            (0.0, 50.0, 45.0, 45.0),
            (-0.48, 50.0, 40.5, 40.0),
        ] {
            let up = taken(false, rose, left, from, to).unwrap();
            assert!((up - 0.5).abs() < 1.0e-3, "{left} to {to}: {up}");
        }
        // A tick at a time Create's rules do.
        assert_eq!(taken(false, 0.0, 50.0, 50.0, 50.49), None);
        assert_eq!(taken(false, -0.49, 50.0, 50.0, 49.51), None);
        assert_eq!(taken(false, 0.0, 50.0, 50.0, 49.97), None, "it sets off");
        // Unless they stood still in theirs, as after a way of many.
        assert!(taken(false, 0.0, 50.0, 50.0, 49.51).is_some_and(|up| (up - 0.5).abs() < 1.0e-3));
        // Unless their own went to a hop.
        assert!(taken(true, 0.0, 50.0, 50.0, 49.51).is_some_and(|up| (up - 0.5).abs() < 1.0e-3));
        // Who holds a ladder beside it stands still too, and stays there, a stutter or not.
        let held = |left: f64, from: f64, to: f64| {
            let mut b = Walker::at([1.0, left + 0.5, 1.0]).body;
            b.holds = true;
            let on = Stood {
                left: ([0.0, left, 0.0], level),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            take_along(
                &floor(to, from),
                &mut b,
                &on,
                0.0,
                false,
                &mut |_, d| d,
                &|_| true,
            )
        };
        assert_eq!(held(50.0, 50.0, 49.51), None);
        assert_eq!(held(50.0, 40.5, 40.0), None);
        assert!(held(50.0, 58.9, 59.4).is_some(), "it comes up under them");
        // Who jumps off a slower one does.
        assert_eq!(taken(false, 0.42, 50.0, 58.9, 59.2), None);
        // It holds who it brought there, not who is as far off as it went.
        let lift = floor(40.0, 45.0);
        let holds = |up: f64| lift.keeps(Walker::at([1.0, 40.5 + up, 1.0]).body.bounds);
        assert!(holds(0.0) && holds(0.2) && !holds(0.5) && !holds(4.0));
    }

    /// An elevator that is under way when its client hears of it: its first tick is faster than
    /// one that sets off, and who stood still on it is taken along.
    #[test]
    fn who_stood_still_on_a_lift_stays_on_it_all_the_way_down() {
        let level = [0.0, 0.0, 0.0, 1.0];
        for first in [0.02, 0.07, 0.25, 0.49] {
            let mut b = Walker::at([1.0, 0.5002, 1.0]).body;
            b.velocity = [0.0; 3];
            let mut stood = Some(0.5002);
            let (mut y, mut step) = (0.0, first);
            for t in 0..200 {
                // `LivingEntity.aiStep` and `travel`.
                if b.velocity[1].abs() < 0.003 {
                    b.velocity[1] = 0.0;
                }
                b.moved = b.velocity;
                b.shift(b.moved);
                b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
                let (left, tick_ago) = (([0.0, y, 0.0], level), y);
                y -= step;
                step = (step + 0.03_f64).min(first.max(0.25));
                let s = Structure {
                    boxes: &WIDE,
                    at: [0.0, y, 0.0],
                    rotation: level,
                    before: ([0.0, tick_ago, 0.0], level),
                    shift: [0.0; 3],
                    surface: &plain,
                };
                let mut on = Stood {
                    left,
                    touching: true,
                    height: stood,
                    taken: [0.0; 3],
                    taker: Taker::None,
                };
                if take_along(&s, &mut b, &on, 0.0, false, &mut |_, d| d, &|_| true).is_some() {
                    on.taker = Taker::This;
                }
                let r = carry(&s, &mut b, &mut on, &mut |_, d| d);
                let held = r.is_some_and(|r| r.surface);
                assert!(
                    held,
                    "{first}, tick {t}: {} over it",
                    b.position[1] - y - 0.5
                );
                let r = r.unwrap();
                b.shift(sub(r.position, b.position));
                b.velocity = r.velocity;
                stood = Some(r.position[1] - y);
            }
        }
    }

    /// Where a structure is and how it is turned at a time in ticks.
    type Pose = dyn Fn(f64) -> (V, [f64; 4]);

    /// Where in each tick a client's player is on a floor posed by `pose`, who comes onto it with
    /// its speed (as after a jump) and presses jump once in tick `jump` or is under a levitation of
    /// `lifts` blocks a tick from tick 20 on, and whether they stand.
    fn comes_onto(pose: &Pose, jump: Option<u32>, lifts: Option<f64>) -> Vec<(V, bool)> {
        let at = |t: u32| pose(f64::from(t));
        let floor = |t: u32| Structure {
            boxes: &WIDE,
            at: at(t + 1).0,
            rotation: at(t + 1).1,
            before: at(t),
            shift: [0.0; 3],
            surface: &plain,
        };
        let start = Structure {
            at: at(0).0,
            rotation: at(0).1,
            ..floor(0)
        };
        let mut b = Walker::at(start.point_at([0.0, 0.7, 0.0])).body;
        let (mut touching, mut given) = (false, 0.0);
        let mut way = Vec::new();
        for t in 0..60 {
            if jump == Some(t) && touching {
                b.velocity[1] = b.velocity[1].max(f64::from(0.42_f32));
            }
            b.moved = b.velocity;
            b.shift(b.moved);
            b.velocity[1] = match lifts {
                Some(to) if t >= 20 => (b.velocity[1] + (to - b.velocity[1]) * 0.2) * 0.98,
                _ => (b.velocity[1] - 0.08) * 0.98,
            };
            let s = floor(t);
            let mut on = Stood {
                left: at(t),
                touching,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            if take_along(&s, &mut b, &on, given, false, &mut |_, d| d, &|_| true).is_some() {
                on.taker = Taker::This;
            }
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d);
            touching = r.is_some_and(|r| r.surface);
            if let Some(r) = r {
                b.shift(sub(r.position, b.position));
                b.velocity = r.velocity;
            }
            given = b.velocity[1];
            way.push((s.place_of(b.position), touching));
        }
        way
    }

    /// The cabin of a wheel, which stays level, `radius` out and `turned` degrees up from the side.
    fn cabin(rpm: f64, radius: f64, turned: f64) -> impl Fn(f64) -> (V, [f64; 4]) {
        move |t| {
            let (up, out) = (turned + rpm * 0.3 * t).to_radians().sin_cos();
            ([radius * out, radius * up, 0.0], [0.0, 0.0, 0.0, 1.0])
        }
    }

    #[test]
    fn who_comes_onto_what_goes_up_and_sideways_stays_on_its_floor() {
        let slope = |speed: f64| {
            move |t: f64| {
                let (up, out) = 22.5_f64.to_radians().sin_cos();
                let (sin, cos) = 11.25_f64.to_radians().sin_cos();
                let gone = speed * t;
                ([gone * out, gone * up, 0.0], [0.0, 0.0, sin, cos])
            }
        };
        let mut floors: Vec<(String, Box<Pose>)> = Vec::new();
        for turned in [-80.0, -30.0, 0.0, 30.0] {
            for rpm in [2.0, 4.0, 8.0] {
                let name = format!("cabin at {rpm} rpm from {turned}");
                floors.push((name, Box::new(cabin(rpm, 8.0, turned))));
            }
        }
        for speed in [0.3, 0.7, 1.4] {
            floors.push((format!("train at {speed}"), Box::new(slope(speed))));
        }
        for (name, pose) in floors {
            let way = comes_onto(&*pose, None, None);
            let first = 1 + way.iter().position(|(_, on)| *on).unwrap();
            for (t, (at, on)) in way.iter().enumerate().skip(first) {
                let slid = at[0] - way[first].0[0];
                assert!(*on && slid.abs() < 0.2, "{name}, tick {t}: {at:?} {on}");
            }
            let last = way[59].0[1] - 0.5;
            assert!((-0.01..0.15).contains(&last), "{name}: {last}");
        }
    }

    /// What Create's own `collideEntities` makes of it: a player in the air is not taken along.
    #[test]
    fn a_jump_from_a_cabin_goes_as_far_and_high_as_creates() {
        for (rpm, turned, drift, peak) in [
            (2.0, 12.0, 0.167, 0.842),
            (4.0, 24.0, 0.465, 0.567),
            (8.0, 48.0, 1.353, 0.387),
        ] {
            let pose = cabin(rpm, 8.0, turned - rpm * 6.0);
            let way = comes_onto(&pose, Some(20), None);
            let from = way[19].0;
            let lands = 21 + way[21..].iter().position(|(_, on)| *on).unwrap();
            let high = way[20..].iter().map(|(at, _)| at[1] - 0.5);
            let high = high.fold(0.0, f64::max);
            let went = way[lands].0[0] - from[0];
            assert!((went - drift).abs() < 0.02, "{rpm} rpm: {went}");
            assert!((high - peak).abs() < 0.03, "{rpm} rpm: {high}");
        }
    }

    #[test]
    fn who_levitates_leaves_a_floor_that_goes_sideways() {
        let goes = |up: f64| move |t: f64| ([0.3 * t, up * t, 0.0], [0.0, 0.0, 0.0, 1.0]);
        for (up, lifts) in [(0.0, 0.05), (0.0, 0.25), (0.12, 0.25), (-0.12, 0.05)] {
            let way = comes_onto(&goes(up), None, Some(lifts));
            let (at, on) = way[59];
            assert!(way[19].1 && !on && at[1] > 1.5, "{up} {lifts}: {at:?} {on}");
        }
    }

    /// A lift going up at `own` blocks a tick whose client has missed ticks to make up for
    /// (`Seen`), slower than before the freeze once it nears its floor.
    #[test]
    fn who_goes_up_on_a_lift_stays_on_it_as_it_makes_up_for_a_freeze() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let planks: Vec<Aabb> = (0..25)
            .map(|i| [f64::from(i % 5), f64::from(i / 5)])
            .map(|[x, z]| [x, -0.5, z, x + 1.0, 0.5, z + 1.0])
            .collect();
        let runs = [(1.0, 0.0); 10];
        let catches_up = |own: f64| [4.0, 4.0, 4.0, 2.5, 1.25, 0.6, 0.3].map(|more| (own, more));
        let own = [1.0, 0.98, 0.68, 0.43, 0.18, 0.02, 0.0];
        for (own, sent_back) in own.into_iter().flat_map(|own| [(own, false), (own, true)]) {
            let ways = runs.into_iter().chain(catches_up(own));
            let brakes = (0..20).map(|t| ((own - 0.03 * f64::from(t)).max(0.0), 0.0));
            let mut b = Walker::at([3.3, 0.5001, 2.8]).body;
            b.velocity = [0.0, 1.0, 0.0];
            let (mut stood, mut given, mut y) = (Some(0.5), 1.0, 0.0);
            for (t, (own, more)) in ways.chain(brakes).enumerate() {
                // The server may send them back in it: they are put where they were again.
                let hopped = sent_back && more > 0.0;
                b.moved = b.velocity;
                if !hopped {
                    b.shift(b.moved);
                }
                b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
                let left = ([0.0, y, 0.0], level);
                y += own + more;
                let s = Structure {
                    boxes: &planks,
                    at: [0.0, y, 0.0],
                    rotation: level,
                    before: ([0.0, y - own, 0.0], level),
                    shift: [0.0; 3],
                    surface: &plain,
                };
                let mut on = Stood {
                    left,
                    touching: true,
                    height: stood,
                    taken: [0.0; 3],
                    taker: Taker::None,
                };
                let took = take_along(&s, &mut b, &on, given, hopped, &mut |_, d| d, &|_| true);
                if took.is_some() {
                    on.taker = Taker::This;
                }
                if let Some(r) = carry(&s, &mut b, &mut on, &mut |_, d| d) {
                    b.shift(sub(r.position, b.position));
                    b.velocity = r.velocity;
                    if r.on_ground {
                        stood = Some(r.position[1] - y);
                    }
                }
                given = b.velocity[1];
                let over = b.position[1] - y - 0.5;
                assert!(
                    over.abs() < 0.1 && b.position[2] == 2.8,
                    "{own} and {more}, {hopped}, tick {t}: {over} over it"
                );
            }
        }
    }

    /// What is no carriage of their train still runs into who a structure took along.
    #[test]
    fn only_the_carriages_of_a_train_let_each_others_riders_be() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let wall = Structure {
            boxes: &WIDE,
            at: [0.5, 0.0, 0.0],
            rotation: level,
            before: ([0.0; 3], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let meets = |fellow, walks| {
            let mut b = Walker::at([7.0, -0.5, 1.0]).body;
            b.walks = walks;
            let mut on = Stood {
                left: wall.before,
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::Another { fellow },
            };
            carry(&wall, &mut b, &mut on, &mut |_, d| d).map(|r| r.position[0])
        };
        assert_eq!(meets(true, false), None);
        assert!(meets(false, false).is_some_and(|x| x > 7.2));
        assert!(meets(true, true).is_some_and(|x| x > 7.2));
    }

    /// Where the slope levels out, the next carriage's end comes over the end of the one they are on.
    #[test]
    fn a_player_at_the_end_ahead_stays_on_a_carriage_that_comes_off_a_slope() {
        for x in [3.0, 6.0, 6.8, 7.0] {
            let [end, ..] = ends_up(x, 9.0, 80, false, meets_last);
            assert!((end - x).abs() < 0.1, "{x}: {end}");
        }
        // In the order of the train it takes them along.
        let [end, ..] = ends_up(6.8, 9.0, 80, false, |_, _| false);
        assert!(end > 7.5, "{end}");
        assert!(!meets_last(true, [0.7, -1.0e-10, 0.0]) && !meets_last(true, [0.7, 0.3, 0.0]));
    }

    /// A player walks over the gap to the next carriage, wherever the train is as they get to it. By
    /// the rules for who stands many fall through.
    #[test]
    fn a_player_walks_on_to_the_next_carriage_down_a_slope() {
        let lost = |keys| {
            let all = (0..12).flat_map(|x| (0..50).map(move |t| (f64::from(x) * 0.5 - 1.0, t)));
            all.filter(|&(x, t)| ends_up(x, 8.0, t, keys, meets_last)[1] < 1.2)
                .count()
        };
        let [walks, stands] = [true, false].map(lost);
        assert!(walks < 5 && stands > 50, "{walks} and {stands} of 600");
    }

    /// Nothing but the keys tells who walks: pressed against the next carriage's deck they have no
    /// velocity left, and still don't sink with theirs.
    #[test]
    fn a_player_who_walks_takes_what_is_missing_and_does_not_sink_with_a_carriage() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let s = Structure {
            boxes: &WIDE,
            at: [0.7, -0.3, 0.0],
            rotation: level,
            before: ([0.0; 3], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let goes = |walks, taken: V, touching| {
            let mut b = Walker::at(add([2.0, 0.5, 0.0], taken)).body;
            (b.walks, b.velocity) = (walks, [0.0, -0.08, 0.0]);
            let mut on = Stood {
                left: s.before,
                touching,
                height: None,
                taken,
                taker: Taker::None,
            };
            carry(&s, &mut b, &mut on, &mut |_, d| d).map(|r| r.velocity[1])
        };
        assert_eq!(goes(false, [0.0; 3], true), Some(-0.3));
        assert!(goes(true, [0.0; 3], true).is_none_or(|y| y > -0.1));
        // After another carriage, which took them all the way down.
        let met = |walks| goes(walks, [0.5, -0.3, 0.0], false).unwrap();
        assert!((met(false) + 0.3).abs() < 1.0e-9, "{}", met(false));
        assert!(met(true).abs() < 1.0e-9, "{}", met(true));
    }
    /// The lowest a player gets above the floor of two carriages, a block apart, as they walk from one
    /// to the other, `ahead` or back, from `x` on it, while the train goes `speed` a tick on the level.
    fn crosses(speed: f64, x: f64, ahead: bool) -> f64 {
        let floor = [[-3.0, -0.5, -1.5, 3.0, 0.5, 1.5]];
        let turn = [0.0, 0.0, 0.0, 1.0];
        let way = if ahead { 1.0 } else { -1.0 };
        let at = |t: u32, car: usize| {
            (
                [f64::from(t) * speed + 7.0 * way * car as f64, 0.0, 0.0],
                turn,
            )
        };
        let carriage = |t: u32, car: usize| Structure {
            boxes: &floor,
            at: at(t + 1, car).0,
            rotation: turn,
            before: at(t, car),
            shift: [0.0; 3],
            surface: &plain,
        };
        let mut b = Walker::at([x * way, 0.5, 0.0]).body;
        b.walks = true;
        let (mut touching, mut held, mut lowest) = ([true, false], Some(0), f64::MAX);
        for t in 0..60 {
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            let air = held.is_none();
            b.velocity[0] += 0.98 * way * if air { 0.02 } else { 0.1 };
            b.moved = b.velocity;
            b.shift(b.moved);
            b.velocity[0] *= if air { 0.91 } else { 0.546 };
            let on = |car: usize, touching: bool, taker| Stood {
                left: at(t, car),
                touching,
                height: None,
                taken: [0.0; 3],
                taker,
            };
            let was = held.take();
            let takes = was.filter(|&car| {
                let stood = on(car, true, Taker::None);
                take_along(
                    &carriage(t, car),
                    &mut b,
                    &stood,
                    0.0,
                    false,
                    &mut |_, d| d,
                    &|_| true,
                )
                .is_some()
            });
            for car in [0, 1] {
                let taker = match takes {
                    None => Taker::None,
                    Some(c) if c == car => Taker::This,
                    Some(_) => Taker::Another { fellow: true },
                };
                let mut stood = on(car, touching[car], taker);
                let r = carry(&carriage(t, car), &mut b, &mut stood, &mut |_, d| d);
                touching[car] = r.is_some_and(|r| r.surface);
                if let Some(r) = r {
                    b.shift(sub(r.position, b.position));
                    b.velocity = r.velocity;
                }
                if touching[car] {
                    held = Some(car);
                }
            }
            if let Some(car) = was
                && held.is_none()
                && take_over(
                    &carriage(t, car),
                    &mut b,
                    at(t, car),
                    takes.is_some(),
                    0.0,
                    Some(&[carriage(t, 1 - car)]),
                    &mut |_, d| d,
                )
            {
                touching[car] = true;
                held = Some(car);
            }
            lowest = lowest.min(b.position[1]);
            if (b.position[0] - at(t + 1, 1).0[0]).abs() < 1.0 {
                return lowest;
            }
        }
        f64::MIN
    }

    #[test]
    fn a_player_walks_over_the_gap_between_two_carriages_however_fast_the_train_is() {
        for ahead in [true, false] {
            for speed in [0.1, 0.2, 0.35, 0.5, 0.7, 1.0] {
                for x in [0.0, 0.05, 0.1, 0.15, 0.2] {
                    let lowest = crosses(speed, x, ahead);
                    assert!(lowest > -0.1, "{speed} {x} {ahead}: {lowest}");
                }
            }
        }
    }

    /// How far along a train of three carriages a player slides who walks to and fro near the end of
    /// one, from `x` on carriage `on`, as it goes `speed` a tick up a slope and over its crest.
    fn slides(speed: f64, on: usize, x: f64, phase: usize) -> f64 {
        const DECK: [Aabb; 1] = [[-1.5, 0.5, -1.5, 7.5, 1.5, 1.5]];
        let (sin, cos) = 22.5_f64.to_radians().sin_cos();
        let track = |along: f64| match along {
            up if up < 25.0 => [up * cos, up * sin, 0.0],
            level => [25.0 * cos + level - 25.0, 25.0 * sin, 0.0],
        };
        let at = |t: usize, car: usize| {
            let along = speed * t as f64 + 9.0 * car as f64 - 15.0;
            let (from, to) = (track(along), track(along + 5.0));
            let (sin, cos) = ((to[1] - from[1]).atan2(to[0] - from[0]) / 2.0).sin_cos();
            (from, [0.0, 0.0, sin, cos])
        };
        let carriage = |t: usize, car: usize| Structure {
            boxes: &DECK,
            at: at(t + 1, car).0,
            rotation: at(t + 1, car).1,
            before: at(t, car),
            shift: [0.0; 3],
            surface: &plain,
        };
        let start = Structure {
            at: at(0, on).0,
            rotation: at(0, on).1,
            ..carriage(0, on)
        };
        let mut b = Walker::at(start.point_at([x, 1.6, 0.0])).body;
        let (mut touching, mut held, mut given) = ([false; 3], Some(on), 0.0);
        touching[on] = true;
        let (mut ground, mut walked, mut pace) = (true, 0.0, 0.0);
        let ticks = (45.0 / speed) as usize;
        for t in 0..ticks {
            let way = match (t + phase) % 24 {
                0..=3 | 18..=21 => 0.98,
                6..=9 | 12..=15 => -0.98,
                _ => 0.0,
            };
            b.walks = way != 0.0;
            b.velocity[0] += way * if ground { 0.1 } else { 0.02 };
            pace += way * 0.1;
            walked += pace;
            pace *= 0.546;
            b.moved = b.velocity;
            b.shift(b.moved);
            b.velocity[0] *= if ground { 0.546 } else { 0.91 };
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            let stood = |car: usize, touching, taker| Stood {
                left: at(t, car),
                touching,
                height: None,
                taken: [0.0; 3],
                taker,
            };
            let free = |_| true;
            let was = held.take();
            let takes = was.filter(|&car| {
                let (s, on) = (carriage(t, car), stood(car, true, Taker::None));
                take_along(&s, &mut b, &on, given, false, &mut |_, d| d, &free).is_some()
            });
            let mut order = [0, 1, 2];
            if let Some(car) = was {
                let step = sub(at(t + 1, car).0, at(t, car).0);
                if takes.is_some() {
                    order[..=car].rotate_right(1);
                } else if meets_last(!b.walks, step) {
                    order[car..].rotate_left(1);
                }
            }
            ground = false;
            let mut taken = [0.0; 3];
            for car in order {
                let taker = match takes {
                    None => Taker::None,
                    Some(c) if c == car => Taker::This,
                    Some(_) => Taker::Another { fellow: true },
                };
                let mut on = stood(car, touching[car], taker);
                on.taken = taken;
                let r = carry(&carriage(t, car), &mut b, &mut on, &mut |_, d| d);
                touching[car] = r.is_some_and(|r| r.surface);
                if let Some(r) = r {
                    let went = sub(r.position, b.position);
                    taken = add(taken, went);
                    b.shift(went);
                    b.velocity = r.velocity;
                    ground |= r.on_ground;
                }
                if touching[car] {
                    held = Some(car);
                }
            }
            if let Some(car) = was {
                let (s, took) = (carriage(t, car), takes.is_some());
                let others: Vec<_> = (0..3)
                    .filter(|c| *c != car)
                    .map(|c| carriage(t, c))
                    .collect();
                let left = at(t, car);
                if took && s.keeps(b.bounds)
                    || held.is_none()
                        && take_over(&s, &mut b, left, took, given, Some(&others), &mut |_, d| d)
                {
                    touching[car] = true;
                    held = Some(car);
                }
            }
            given = b.velocity[1];
        }
        let place = |car: usize| {
            let (at, rotation) = at(ticks, car);
            let there = Structure {
                at,
                rotation,
                ..carriage(ticks, car)
            };
            there.place_of(b.position)[0]
        };
        let near = |car: &usize| (place(*car) - 3.0).abs();
        let car = (0..3).min_by(|a, c| near(a).total_cmp(&near(c))).unwrap();
        place(car) + 9.0 * car as f64 - (x + walked + 9.0 * on as f64)
    }

    #[test]
    fn a_carriage_takes_who_is_over_the_gap_on_the_crest_of_a_slope() {
        let boxes = [[-1.5, 0.5, -1.5, 6.5, 1.5, 1.5]];
        let stands = |at: V, turn: f64| {
            let (sin, cos) = (turn.to_radians() / 2.0).sin_cos();
            (at, [0.0, 0.0, sin, cos])
        };
        let carriage = |(at, rotation)| Structure {
            boxes: &boxes,
            at,
            rotation,
            before: (at, rotation),
            shift: [0.0; 3],
            surface: &plain,
        };
        let from = stands([10.13, -0.21, 0.0], -23.53);
        let s = carriage(stands([9.43, -0.12, 0.0], -20.04));
        let takes = |up: f64| {
            let mut b = Walker::at([8.655, 1.958, 0.0]).body;
            (b.moved, b.velocity[1]) = ([-0.1, 0.2, 0.0], up);
            let train = [carriage(stands([0.0, 0.0, 0.0], 0.0))];
            let took = take_over(&s, &mut b, from, false, 0.2, Some(&train), &mut |_, d| d);
            took.then_some(b.position)
        };
        let there = takes(-0.0784).expect("is over the gap");
        assert!(there[0] < 8.0, "{there:?}");
        assert_eq!(takes(0.21), None, "levitates");
    }

    #[test]
    fn who_walks_to_and_fro_near_a_carriages_end_uphill_does_not_slide_along_the_train() {
        let mut far = Vec::new();
        for speed in [0.35, 0.5, 0.7] {
            for (on, x) in [(0, 6.2), (0, 6.8), (1, -1.2), (1, -0.8), (1, 6.2), (1, 6.8)] {
                for phase in 0..24 {
                    let slid = slides(speed, on, x, phase);
                    if slid.abs() > 2.0 {
                        far.push((speed, on, x, phase, slid));
                    }
                }
            }
        }
        // One of them has fallen deep into the gap before.
        assert!(far.len() < 2, "{} of 432: {far:?}", far.len());
    }

    /// Who jumps off, or fell under it, or goes off its side, is let go as Create does.
    #[test]
    fn a_carriage_takes_only_who_walked_off_its_edge() {
        let (from, turn) = ([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
        let s = Structure {
            boxes: &WIDE,
            at: [0.7, 0.0, 0.0],
            rotation: turn,
            before: (from, turn),
            shift: [0.0; 3],
            surface: &plain,
        };
        let rising = |x: f64, y: f64, walks: bool, up: f64, given: f64, at: V| {
            let mut b = Walker::at([x, y, 0.0]).body;
            (b.walks, b.moved) = (walks, [0.0, up, 0.0]);
            let next = Structure {
                at: add(at, [-14.0, 0.0, 0.0]),
                ..s
            };
            let on = take_over(
                &Structure { at, ..s },
                &mut b,
                (from, turn),
                false,
                given,
                Some(&[next]),
                &mut |_, d| d,
            );
            assert_eq!(on, b.position != [x, y, 0.0]);
            on.then_some(b)
        };
        let taken = |x: f64, y: f64, walks: bool, up: f64, at: V| {
            rising(x, y, walks, up, 0.0, at).is_some()
        };
        let goes = s.at;
        assert!(taken(-7.0, 0.4, true, -0.08, goes));
        assert!(taken(-7.0, 0.4, false, -0.08, goes), "stops over the gap");
        assert!(!taken(6.9, 0.4, false, -0.08, goes), "stands off its end");
        assert!(!taken(-7.0, 0.4, true, 0.4, goes), "jumps");
        assert!(!taken(-7.0, -0.6, true, -0.08, goes), "is under it");
        assert!(!taken(-7.9, 0.4, true, -0.08, goes), "is too far");
        assert!(!taken(-7.0, 0.4, true, -0.08, [0.0, 0.7, 0.0]), "a lift");
        let met =
            rising(-7.0, 0.7, true, 0.3, 0.3, goes).expect("the next one gave them its speed");
        assert!((met.position[1] - 0.4).abs() < 1.0e-9 && met.velocity[1] < 0.0);
    }

    /// Whether a carriage 13 long and 3 wide that goes 0.94 a tick, with a block on its deck and a
    /// ladder down its side, takes on who walked off it to `at`, seen from it, in the tick they did
    /// and in the next. The next carriage of its train is a block behind it.
    fn taken_on(at: V, a_train: bool) -> bool {
        let boxes = [
            [-6.5, -0.5, -1.5, 6.5, 0.5, 1.5],
            [2.0, 0.5, -1.5, 3.0, 1.5, 1.5],
        ];
        let rungs = |o: [i32; 3]| {
            let ladder = o[0] == 0 && o[2] == 2 && (-4..=0).contains(&o[1]);
            ladder.then_some(Surface {
                climbable: true,
                ..Surface::default()
            })
        };
        let turn = [0.0, 0.0, 0.0, 1.0];
        let [from, to] = [0.0, 0.94].map(|x| ([x, 0.0, 0.0], turn));
        let s = Structure {
            boxes: &boxes,
            at: to.0,
            rotation: turn,
            before: from,
            shift: [0.0; 3],
            surface: &rungs,
        };
        let next = [Structure {
            at: add(to.0, [-14.0, 0.0, 0.0]),
            before: (add(from.0, [-14.0, 0.0, 0.0]), turn),
            surface: &plain,
            ..s
        }];
        let [now, then] = [false, true].map(|took| {
            let stood = if took { to.0 } else { from.0 };
            let mut b = Walker::at(add(stood, at)).body;
            (b.walks, b.moved) = (true, [0.0, -0.08, 0.0]);
            let on = take_over(
                &s,
                &mut b,
                from,
                took,
                0.0,
                a_train.then_some(&next[..]),
                &mut |_, d| d,
            );
            let went = sub(b.position, add(to.0, at));
            assert!(!on || length(went) < 1.0e-9, "{at:?} {took}: {went:?}");
            on
        });
        assert_eq!(now, then, "{at:?}");
        now
    }

    #[test]
    fn a_carriage_takes_a_walker_on_over_the_gap_to_the_next() {
        assert!(taken_on([-6.9, 0.4, 0.0], true));
        assert!(taken_on([-6.9, 0.1, 0.0], true), "a little lower");
    }

    #[test]
    fn a_carriage_takes_a_walker_on_down_a_step_of_its_own() {
        assert!(taken_on([3.4, 1.4, 0.0], true));
    }

    #[test]
    fn a_carriage_takes_a_walker_on_along_its_ladder() {
        assert!(taken_on([0.0, 0.4, 1.9], true));
        assert!(taken_on([0.6, 0.4, 1.9], true), "between two rungs");
    }

    #[test]
    fn who_walks_off_the_side_of_a_carriage_falls() {
        for at in [[-4.0, 0.4, 1.9], [4.5, 0.4, -1.9], [2.5, 1.4, 1.9]] {
            assert!(!taken_on(at, true), "{at:?}");
        }
    }

    #[test]
    fn who_walks_off_the_last_carriage_falls() {
        assert!(!taken_on([6.9, 0.4, 0.0], true));
    }

    #[test]
    fn who_walks_off_a_piston_or_gantry_falls() {
        for at in [[-6.9, 0.4, 0.0], [3.4, 1.4, 0.0], [0.0, 0.4, 1.9]] {
            assert!(!taken_on(at, false), "{at:?}");
        }
    }

    /// Where two carriages of a train meet, both touch who stands there.
    #[test]
    fn two_carriages_take_a_player_along_once() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let floor = |at: f64, step: f64| Structure {
            boxes: &WIDE,
            at: [at + step, 0.0, 0.0],
            rotation: level,
            before: ([at, 0.0, 0.0], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        // The second one: of the same train, or standing still. Last, only the second is under them.
        for (x, step, second, goes) in [
            (6.6, 0.9, 0.9, 0.9),
            (6.6, 0.2, 0.2, 0.2),
            (6.6, 0.9, 0.0, 0.9),
            (7.2, 0.9, 0.9, 0.9),
        ] {
            let place = [x, 0.5, 1.0];
            let mut b = Walker::at(place).body;
            let mut taken = [0.0; 3];
            for (at, step) in [(0.0, step), (13.2, second)] {
                let s = floor(at, step);
                let mut on = Stood {
                    left: s.before,
                    touching: true,
                    height: None,
                    taken,
                    taker: Taker::None,
                };
                let from = b.position;
                if let Some(r) = carry(&s, &mut b, &mut on, &mut |_, d| d) {
                    b.shift(sub(r.position, b.position));
                }
                taken = add(taken, sub(b.position, from));
            }
            let went = b.position[0] - place[0];
            assert!((went - goes).abs() < 0.01, "{x} {step} {second}: {went}");
        }
    }

    #[test]
    fn who_is_put_on_a_structure_stands_on_it_and_is_taken_along() {
        let level = [0.0, 0.0, 0.0, 1.0];
        // A train, and a platform going down, the player at its edge.
        for (step, translating, place, goes) in [
            ([0.49, 0.0, 0.0], false, [6.0, 0.5, 1.0], [0.49, 0.0, 0.0]),
            ([0.0, -0.49, 0.0], true, [6.6, 0.01, 1.0], [0.0; 3]),
        ] {
            let s = Structure {
                boxes: &WIDE,
                at: step,
                rotation: level,
                before: ([0.0; 3], level),
                shift: [0.0; 3],
                surface: &plain,
            };
            let mut b = Walker::at(place).body;
            let height;
            (b.velocity, height) = put_on(&s, place, translating);
            // The game moves it first.
            b.shift(b.velocity);
            let mut on = Stood {
                left: s.before,
                touching: true,
                height,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
            let went = sub(r.position, place);
            assert!(r.surface, "{step:?}");
            assert_eq!(r.velocity[0], 0.0);
            assert!(
                (0..3).all(|i| (went[i] - goes[i]).abs() < 0.01),
                "{step:?}: {went:?}"
            );
        }
    }

    #[test]
    fn who_was_put_on_a_train_on_a_slope_stays_in_their_place_as_the_putting_ends() {
        let level = [0.0, 0.0, 0.0, 1.0];
        for climbs in [0.29, -0.49] {
            let at = |t: i32| [0.9, climbs, 0.0].map(|v| v * f64::from(t));
            let structure = |t: i32| Structure {
                boxes: &WIDE,
                at: at(t),
                rotation: level,
                before: (at(t - 1), level),
                shift: [0.0; 3],
                surface: &plain,
            };
            let place = structure(1).point_at([1.0, 0.5, 1.0]);
            let mut b = Walker::at(place).body;
            (b.velocity, _) = put_on(&structure(1), place, false);
            b.moved = b.velocity;
            b.shift(b.velocity);
            let mut on = Stood {
                left: (at(1), level),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            let s = structure(2);
            take_along(&s, &mut b, &on, 0.0, false, &mut |_, d| d, &|_| true).unwrap();
            on.taker = Taker::This;
            let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
            assert!(r.surface, "{climbs}");
            let off = sub(r.position, s.point_at([1.0, 0.5, 1.0]));
            assert!(length(off) < 0.01, "{climbs}: {off:?}");
        }
    }

    #[test]
    fn a_stutter_down_a_slope_takes_them_past_the_ground_beside_the_track() {
        let level = [0.0, 0.0, 0.0, 1.0];
        // The ground beside the track stops who goes straight down.
        let mut ground = |_: Aabb, [x, y, z]: V| [x, y.max(-2.8), z];
        let mut off = |step: V, ticks: i32, free: bool| {
            let at = |t: i32| step.map(|v| v * f64::from(t));
            let s = Structure {
                boxes: &WIDE,
                at: at(ticks),
                rotation: level,
                before: (at(ticks - 1), level),
                shift: [0.0; 3],
                surface: &plain,
            };
            let mut b = Walker::at([1.0, 0.5, 1.0]).body;
            let on = Stood {
                left: (at(0), level),
                touching: true,
                height: None,
                taken: [0.0; 3],
                taker: Taker::None,
            };
            take_along(&s, &mut b, &on, 0.0, false, &mut ground, &|_| free).unwrap();
            length(sub(b.position, s.point_at([1.0, 0.5, 1.0])))
        };
        let slope = [0.9, -0.2, 0.0];
        assert!(off(slope, 77, true) < 0.01, "{}", off(slope, 77, true));
        assert!(off(slope, 1, true) < 0.01);
        assert!(
            off(slope, 77, false) > 10.0,
            "a block is where they would be"
        );
        assert!(
            off([0.0, -0.9, 0.0], 77, true) > 10.0,
            "the ground under a lift is on its way"
        );
        assert!(
            off([0.9, -4.0, 0.0], 1, true) > 1.0,
            "what is in the way of a tick stops them"
        );
    }

    #[test]
    fn who_is_put_on_a_lift_going_down_stays_on_it_as_the_clock_skips() {
        let level = [0.0, 0.0, 0.0, 1.0];
        // The client's clock skips a tick at the fourth.
        let at = |t: i32| [0.0, -0.49 * f64::from(t + i32::from(t >= 4)), 0.0];
        let structure = |t: i32| Structure {
            boxes: &WIDE,
            at: at(t),
            rotation: level,
            before: (at(t - 1), level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let place = [6.3, 0.01, 1.0];
        let mut b = Walker::at(place).body;
        let height;
        (b.velocity, height) = put_on(&structure(1), place, true);
        let mut on = Stood {
            left: (at(1), level),
            touching: true,
            height,
            taken: [0.0; 3],
            taker: Taker::None,
        };
        for t in 2..8 {
            b.shift(b.velocity);
            b.velocity[1] = (b.velocity[1] - 0.08) * 0.98;
            let s = structure(t);
            if let Some(r) = carry(&s, &mut b, &mut on, &mut |_, d| d) {
                b.shift(sub(r.position, b.position));
                b.velocity = r.velocity;
            }
            let above = b.position[1] - s.at[1] - 0.5;
            assert!(above.abs() < 0.05, "{t}: {above}");
        }
    }

    #[test]
    fn a_fast_train_leaves_a_player_who_jumps_behind() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let s = Structure {
            boxes: &WIDE,
            at: [0.9, 0.0, 0.0],
            rotation: level,
            before: ([0.0; 3], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let mut b = Walker::at([2.0, 0.92, 1.0]).body;
        b.velocity[1] = 0.33;
        let mut on = Stood {
            left: s.before,
            touching: true,
            height: None,
            taken: [0.0; 3],
            taker: Taker::None,
        };
        assert_eq!(carry(&s, &mut b, &mut on, &mut |_, d| d), None);
    }

    /// Its client learns late that a floor sinking by half a block a tick turned back up.
    #[test]
    fn a_player_on_a_floor_that_turned_back_is_put_back_on_it_once() {
        let level = [0.0, 0.0, 0.0, 1.0];
        let s = Structure {
            boxes: &WIDE,
            at: [0.0, 63.5, 0.0],
            rotation: level,
            before: ([0.0, 63.0, 0.0], level),
            shift: [0.0; 3],
            surface: &plain,
        };
        let mut b = Walker::at([2.0, 62.5, 1.0]).body;
        b.velocity[1] = -0.5;
        let mut on = Stood {
            left: ([0.0, 62.0, 0.0], level),
            touching: true,
            height: Some(0.5),
            taken: [0.0; 3],
            taker: Taker::None,
        };
        let r = carry(&s, &mut b, &mut on, &mut |_, d| d).unwrap();
        assert!((r.position[1] - 64.0).abs() < 0.01, "{:?}", r.position);
    }

    #[test]
    fn can_collide_follows_create() {
        let mob = Candidate {
            pushed_normally: true,
            ..Candidate::default()
        };
        assert!(can_collide(&mob, false));
        assert!(!can_collide(&Candidate::default(), false));
        for c in [
            Candidate {
                spectator: true,
                ..mob
            },
            Candidate {
                no_physics: true,
                ..mob
            },
            Candidate {
                hanging: true,
                ..mob
            },
            Candidate {
                fixture: true,
                ..mob
            },
            Candidate {
                projectile: true,
                ..mob
            },
            Candidate {
                riding: true,
                ..mob
            },
            Candidate {
                carrying: true,
                ..mob
            },
        ] {
            assert!(!can_collide(&c, false), "{c:?}");
        }
        let cart = Candidate {
            minecart: true,
            riding: true,
            ..Candidate::default()
        };
        assert!(can_collide(&cart, false));
        assert!(!can_collide(&cart, true));
    }

    #[test]
    fn a_body_falling_down_a_side_is_not_spared() {
        let b = Body {
            position: [1.3, 0.2, 0.5],
            bounds: [1.0, 0.2, 0.2, 1.6, 2.0, 0.8],
            velocity: [-0.02, -1.2, 0.0],
            moved: [-0.02, -1.2, 0.0],
            max_step: 0.6,
            client_player: false,
            walks: false,
            holds: false,
            suppress_bounce: false,
            item: false,
        };
        let c = touch(&still(&plain), &b);
        assert!(c.is_some());
        assert!(!c.is_some_and(|c| spares_fall(&c)), "{c:?}");
        let top = touch(&still(&plain), &standing([0.0, -0.6, 0.0])).unwrap();
        assert!(spares_fall(&top));
        assert!(spares_fall(
            &touch(&still(&slime), &standing([0.0, -0.6, 0.0])).unwrap()
        ));
    }

    #[test]
    fn a_body_far_away_is_untouched() {
        let mut b = standing([0.0, -0.0784, 0.0]);
        b.position[1] += 5.0;
        b.bounds[1] += 5.0;
        b.bounds[4] += 5.0;
        assert_eq!(touch(&still(&plain), &b), None);
    }

    #[test]
    fn slime_bounces_a_falling_body() {
        let c = touch(&still(&slime), &standing([0.0, -0.6, 0.0])).unwrap();
        assert!(c.bounced);
        let v = c.velocity.unwrap();
        assert!((v[1] - 0.6 * 0.6).abs() < 1e-3, "{v:?}");
    }

    #[test]
    fn slime_lets_a_slow_body_stand() {
        let c = touch(&still(&slime), &standing([0.0, -0.0784, 0.0])).unwrap();
        assert!(!c.bounced && c.on_ground);
    }

    #[test]
    fn sneaking_suppresses_the_bounce() {
        let mut b = standing([0.0, -0.6, 0.0]);
        b.suppress_bounce = true;
        assert!(!touch(&still(&slime), &b).unwrap().bounced);
    }

    #[test]
    fn ice_slides_only_on_a_structure_turned_off_the_level() {
        let c = touch(&still(&ice), &standing([0.0, -0.0784, 0.0])).unwrap();
        assert_eq!(c.velocity, None);
        assert!(!c.on_ground && c.surface);
        let s = 1.0_f64.to_radians().sin_cos();
        let mut tilted = still(&ice);
        tilted.rotation = [s.0, 0.0, 0.0, s.1];
        tilted.before.1 = tilted.rotation;
        let c = touch(&tilted, &standing([0.0, -0.0784, 0.0])).unwrap();
        assert!(!c.on_ground && c.surface);
        assert!(c.velocity.is_some_and(|v| v[1] < 0.0));
    }

    #[test]
    fn a_climbable_block_lifts() {
        let mut b = standing([0.0, -0.0784, 0.0]);
        b.position = [0.5, 1.2, 0.5];
        b.bounds = [0.2, 1.2, 0.2, 0.8, 3.0, 0.8];
        let boxes = [
            [-0.5, -0.5, -0.5, 0.5, 0.5, 0.5],
            [-0.5, 0.5, 0.3, 0.5, 1.5, 0.5],
        ];
        let s = Structure {
            boxes: &boxes,
            ..still(&ladder)
        };
        let c = touch(&s, &b).unwrap();
        assert_eq!(c.lift, Some([0.0, f64::from(0.1_f32), 0.0]));
        assert!(c.surface);
    }

    #[test]
    fn contact_point_motion_follows_a_turn() {
        let (s, c) = (std::f64::consts::FRAC_PI_4).sin_cos();
        let st = Structure {
            boxes: &FLOOR,
            at: [0.0; 3],
            rotation: [0.0, s, 0.0, c],
            before: ([0.0; 3], [0.0, 0.0, 0.0, 1.0]),
            shift: [0.0; 3],
            surface: &plain,
        };
        let m = st.contact_point_motion([1.0, 0.0, 0.0]);
        assert!(
            (m[0] + 1.0).abs() < 1e-9 && (m[2] + 1.0).abs() < 1e-9,
            "{m:?}"
        );
    }

    #[test]
    fn matrix_round_trips() {
        let q = [0.1, 0.7, -0.2, 0.6];
        let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
        let m = Matrix::of(q.map(|v| v / n));
        let v = [0.3, -1.2, 2.0];
        let back = m.transform_transposed(m.transform(v));
        assert!((0..3).all(|i| (back[i] - v[i]).abs() < 1e-9));
    }
}
