//! What touching a moving structure does to a body (`ContraptionCollider.collideEntities`): its
//! slime and beds bounce it, its slippery blocks on a structure turned off the level slide it,
//! its climbable blocks lift it, and standing on it keeps it from falling. The game's moving
//! collider already keeps the body out of the structure's boxes, so the body is found touching
//! them by the motion it moved with (`ContinuousOBBCollider.collideMany`), and only these effects
//! are applied: the structure's own push out of its boxes is the collider's.

use crate::collider::Aabb;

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

    /// `getContactPointMotion`: how far the structure's last tick moves its point that stood at
    /// `p`: its turn about where it stood, then its move.
    pub fn contact_point_motion(&self, p: V) -> V {
        let [x, y, z, w] = self.before.1;
        let local = Matrix::of([-x, -y, -z, w]).transform(sub(p, self.before.0));
        let turned = add(self.before.0, Matrix::of(self.rotation).transform(local));
        add(sub(turned, p), sub(self.at, self.before.0))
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
    /// `isSuppressingBounce` (a player holding sneak).
    pub suppress_bounce: bool,
    pub item: bool,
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

/// `ContraptionCollider.collideEntities` for one body, the effects of touching its blocks. None
/// when it doesn't touch it.
pub fn touch(s: &Structure<'_>, body: &Body) -> Option<Contact> {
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
    let motion = m.transform(sub(body.moved, contraption_motion));
    let vertical = s.vertical_rotation();
    let result = collide_many(s.boxes, &obb, motion, body.max_step, !vertical);

    // Create's `temporalCollision` vertical speed (the body's speed cut to the time of impact) is
    // left out: the host's collider stops the body's move at the boxes itself.
    let temporal_collision = result.temporal != 1.0;
    let motion_response = if temporal_collision {
        scale(normalize(motion), length(motion) * result.temporal)
    } else {
        motion
    };
    let motion_response = add(m.transform_transposed(motion_response), contraption_motion);
    let hard = result.response != [0.0; 3];
    let normal = normalize(m.transform_transposed(result.normal));
    let mut location = m.transform_transposed(result.location);
    let mut surface = result.surface;
    let mut lift = [0.0; 3];
    let mut bounce = 0.0;
    let mut slide = 0.0;
    if location != [0.0; 3] {
        let centre = [0, 1, 2].map(|i| (body.bounds[i] + body.bounds[i + 3]) / 2.0);
        location = add(location, scale(add(body.position, centre), 0.5));
        if temporal_collision {
            location[1] += motion_response[1];
        }
        if (s.surface)(s.block_at(body.position)).is_some_and(|f| f.climbable) {
            surface = true;
            lift[1] += f64::from(0.1_f32);
        }
        if let Some(f) = (s.surface)(s.block_at(location)) {
            bounce = f.bounce;
            slide = (f64::from(f.friction) - f64::from(0.6_f32)).max(0.0);
        }
    }
    let has_normal = normal != [0.0; 3];
    let any = hard || temporal_collision;
    if bounce > 0.0
        && has_normal
        && any
        && let Some(v) = bounced(s, body, normal, bounce)
    {
        return Some(Contact {
            velocity: Some(v),
            bounced: true,
            ..Contact::default()
        });
    }
    let mut velocity = body.velocity;
    let mut changed = false;
    if hard {
        let total = add(m.transform_transposed(result.response), lift);
        let opposed = |v: f64, i: f64| v != 0.0 && (v > 0.0) == (i < 0.0);
        let horizontal = 1.0 / f64::from(128.0_f32);
        if opposed(velocity[0], total[0]) && total[0].abs() > horizontal {
            velocity[0] = 0.0;
        }
        // Create sets the structure's vertical speed here, its only carry; the host's collider
        // already carries a body with its boxes, so that speed would carry it twice.
        if opposed(velocity[1], total[1]) && total[1] != 0.0 {
            velocity[1] = 0.0;
        }
        if opposed(velocity[2], total[2]) && total[2].abs() > horizontal {
            velocity[2] = 0.0;
        }
        changed = velocity != body.velocity;
    }
    if bounce == 0.0 && slide > 0.0 && has_normal && any && vertical {
        let slide_factor = length([normal[0], 0.0, normal[2]]) * f64::from(1.25_f32);
        let motion_in = [0.0, body.moved[1] * 0.9 - f64::from(0.01_f32), 0.0];
        let slide_normal = normalize(cross(normal, cross(motion_in, normal)));
        let push = scale(
            slide_normal,
            (f64::from(0.2_f32) + slide) * length(motion_in) * slide_factor,
        );
        velocity = add(
            [velocity[0] * 0.85, 0.0, velocity[2] * 0.85],
            add(
                push,
                [
                    0.0,
                    -f64::from(0.1_f32) - normal[1] * f64::from(0.125_f32),
                    0.0,
                ],
            ),
        );
        changed = true;
    }
    if !hard && !surface {
        return changed.then_some(Contact {
            velocity: Some(velocity),
            ..Contact::default()
        });
    }
    let mut on_ground = false;
    if surface {
        let can_walk = bounce != 0.0 || slide == 0.0;
        if can_walk || !vertical {
            on_ground = can_walk;
            if body.item {
                velocity = [velocity[0] * 0.5, velocity[1], velocity[2] * 0.5];
                changed = true;
            }
        }
    }
    Some(Contact {
        velocity: changed.then_some(velocity),
        lift: (lift != [0.0; 3]).then_some(lift),
        bounced: false,
        surface,
        on_ground,
    })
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

/// `bounceEntity`: the body's motion against the structure's at the contact, mirrored about
/// `normal` and scaled by `factor`; None when it is too slow to bounce.
fn bounced(s: &Structure<'_>, body: &Body, normal: V, factor: f64) -> Option<V> {
    if factor == 0.0 || body.suppress_bounce {
        return None;
    }
    let motion = sub(body.moved, s.contact_point_motion(body.position));
    let dv = scale(normal, factor * 2.0 * dot(motion, normal));
    if dot(dv, dv) < f64::from(0.1_f32) {
        return None;
    }
    Some(sub(body.moved, dv))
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
        assert_eq!(c.velocity, Some([0.0; 3]));
    }

    #[test]
    fn a_body_on_a_sinking_floor_falls_with_it() {
        let mut s = still(&plain);
        s.at[1] -= 0.25;
        let mut b = standing([0.0, -0.0784, 0.0]);
        b.position[1] -= 0.25;
        b.bounds[1] -= 0.25;
        b.bounds[4] -= 0.25;
        let c = touch(&s, &b).unwrap();
        assert_eq!(c.velocity, Some([0.0, 0.0, 0.0]));
    }

    #[test]
    fn a_rising_floor_leaves_the_carry_to_the_collider() {
        let mut s = still(&plain);
        s.before.0[1] -= 0.125;
        let c = touch(&s, &standing([0.0, -0.0784, 0.0])).unwrap();
        assert!(c.on_ground);
        assert_eq!(c.velocity.map_or(0.0, |v| v[1]), 0.0);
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
        assert_eq!(c.velocity, Some([0.0; 3]));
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
