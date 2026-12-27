//! A gliding structure away from its anchor. A piston's or a gantry's goes out of its anchor's
//! column, whose block entity tells of it and draws it (`draw`): a client that has the stand-in in
//! view and not that column is told by the stand-in, and draws the structure on it
//! (`AbstractContraptionEntity`, `ContraptionEntityRenderer`). Every other structure's stand-in
//! stays in the column of its anchor, as Create's entity does.
//!
//! `EntityRenderer::submit` has no host, so each client tick records what a structure draws
//! (`draw::record`), and `submit` replays it where the structure is this frame.

use super::super::server::ServerLevel;
use super::contacts;
use super::recorded::Recording;
use super::{actor_draw, draw};
use crate::platform::{
    AttachmentCodec, AttachmentDescriptor, AttachmentError, AttachmentKey, AttachmentSyncCodec,
    BlockEntityDrawContext, ClientHost, Compound, EntityRef, EntityRenderState, EntityRenderer,
    Holder, Registrar, Tag,
};
use create_engine::collider::Pose;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// What a structure's anchor would tell of it, with where that is under [`AT`].
type Told = Option<Arc<Compound>>;

const AT: &str = "At";

/// The key of what a stand-in tells of its structure, issued by `register`.
static TELLS: RwLock<Option<AttachmentKey<Told>>> = RwLock::new(None);

fn issued() -> Option<AttachmentKey<Told>> {
    TELLS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Never saved: the structure is told of anew.
const SAVED: AttachmentCodec<Told> = AttachmentCodec {
    encode: |_, _| Ok(None),
    decode: |_, _| Ok(None),
};

const WIRE: AttachmentSyncCodec<Told> = AttachmentSyncCodec {
    encode: |told, _, _| Ok(told.as_ref().map(|t| Compound::clone(t))),
    decode: |data, _| match anchor_of(data) {
        Some(_) => Ok(Some(Arc::new(data.clone()))),
        None => Err(AttachmentError::Decode),
    },
};

fn anchor_of(told: &Compound) -> Option<[i32; 3]> {
    match told.get(&AT.into()) {
        Some(Tag::IntArray(at)) => at.as_slice().try_into().ok(),
        _ => None,
    }
}

pub fn register(r: &mut dyn Registrar) {
    match r.register_attachment_type(
        AttachmentDescriptor::new("create:structure_told", || None::<Arc<Compound>>)
            .serialize(SAVED)
            .sync(WIRE),
    ) {
        Ok(key) => *TELLS.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
        Err(e) => crate::create_log!("[create] declaring what a stand-in tells: {e:?}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Server

/// What is told of a structure, and how often that changed.
#[derive(Default)]
struct Tells {
    told: Compound,
    serial: u64,
}

/// What a stand-in was last given: its entity, the structure's serial, and whether its anchor's
/// column was loaded.
#[derive(Clone, Copy, PartialEq)]
struct Given {
    entity: u32,
    serial: u64,
    loaded: bool,
}

thread_local! {
    /// What the server tells of the gliding structures, by level and key.
    static TOLD: RefCell<HashMap<(usize, [i32; 3]), Tells>> = RefCell::new(HashMap::new());
    /// The stand-ins that tell of their structures.
    static GIVEN: RefCell<HashMap<(usize, [i32; 3]), Given>> = RefCell::new(HashMap::new());
}

/// The world closed.
pub fn forget() {
    TOLD.with_borrow_mut(HashMap::clear);
    GIVEN.with_borrow_mut(HashMap::clear);
}

/// `f` changes what is told of structure `key`, whether or not its anchor is there to tell it.
/// What is kept is what its anchor's block entity has (`told`), where that is loaded.
pub(super) fn tell(
    dim: usize,
    key: [i32; 3],
    told: Option<&Compound>,
    f: impl FnOnce(&mut Compound),
) {
    TOLD.with_borrow_mut(|all| {
        let mut one = all.remove(&(dim, key)).unwrap_or_default();
        match told {
            Some(told) => {
                one.told = [draw::KEY, actor_draw::ACTORS]
                    .into_iter()
                    .filter_map(|k| Some((k.into(), told.get(&k.into())?.clone())))
                    .collect();
            }
            None => f(&mut one.told),
        }
        one.serial += 1;
        if draw::glides(&one.told) {
            all.insert((dim, key), one);
        }
    });
}

/// Whether anything is told of structure `key`.
pub(super) fn knows(dim: usize, key: [i32; 3]) -> bool {
    TOLD.with_borrow(|t| t.contains_key(&(dim, key)))
}

/// Structure `key` is no more.
pub(super) fn gone(dim: usize, key: [i32; 3]) {
    TOLD.with_borrow_mut(|all| all.remove(&(dim, key)));
    GIVEN.with_borrow_mut(|all| all.remove(&(dim, key)));
}

/// After the stand-in of the structure `key`, told of at `at`, was placed: it tells of it while
/// a player has the stand-in's column in view and not the anchor's. `show` tells of the structure
/// as it is now.
pub(super) fn sync(
    lv: &mut ServerLevel<'_>,
    draw::Anchor { at, key }: draw::Anchor,
    stand_in: EntityRef,
    show: impl FnOnce(&mut ServerLevel<'_>),
) {
    let Some(tells) = issued() else {
        return;
    };
    let id = (lv.dim, key);
    let column = |p: [i32; 3]| [p[0] >> 4, p[2] >> 4];
    let stands = stand_in
        .position(&*lv.host)
        .map(|p| p.map(|v| v.floor() as i32));
    let needed = stands.is_some_and(|stands| {
        column(stands) != column(at) && {
            let near = lv.watchers(at);
            lv.watchers(stands).iter().any(|p| !near.contains(p))
        }
    });
    let last = GIVEN.with_borrow(|g| g.get(&id).copied());
    let holder = Holder::Entity(stand_in.id());
    if !needed {
        if last.is_some() {
            let _ = tells.set(&mut *lv.host, holder, None);
            GIVEN.with_borrow_mut(|g| g.remove(&id));
        }
        return;
    }
    let loaded = lv.is_loaded(at);
    let known = TOLD.with_borrow(|t| t.contains_key(&id));
    if !known || last.is_some_and(|l| l.loaded != loaded) || (last.is_none() && !loaded) {
        show(lv);
    }
    let Some(serial) = TOLD.with_borrow(|t| t.get(&id).map(|t| t.serial)) else {
        return;
    };
    let given = Given {
        entity: stand_in.id(),
        serial,
        loaded,
    };
    if last == Some(given) {
        return;
    }
    let Some(mut told) = TOLD.with_borrow(|t| t.get(&id).map(|t| t.told.clone())) else {
        return;
    };
    told.insert(AT.into(), Tag::IntArray(at.to_vec()));
    if let Err(e) = tells.set(&mut *lv.host, holder, Some(Arc::new(told))) {
        crate::create_log!("[create] structure {key:?} cannot be told of away from {at:?}: {e:?}");
    }
    GIVEN.with_borrow_mut(|g| g.insert(id, given));
}

// ---------------------------------------------------------------------------------------------
// Client

/// A structure as a client tick drew it: from its anchor's corner, which is at `from` in that tick
/// and at `to` in the next.
pub struct Standing {
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// How far it is turned about up through the middle of its first block, in both.
    pub yaw: [f32; 2],
    pub blocks: Recording,
}

/// `submit` may run off the hook thread, so what it draws is shared, by stand-in.
static STANDING: Mutex<Option<HashMap<u32, Standing>>> = Mutex::new(None);

fn standing() -> MutexGuard<'static, Option<HashMap<u32, Standing>>> {
    STANDING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The structures the stand-ins draw from now on.
pub(super) fn stand(all: HashMap<u32, Standing>) {
    let mut standing = standing();
    if !all.is_empty() || standing.is_some() {
        *standing = (!all.is_empty()).then_some(all);
    }
}

/// The anchor of the structure on `stand_in` draws it again.
pub(super) fn hand_back(stand_in: u32) {
    if let Some(all) = &mut *standing() {
        all.remove(&stand_in);
    }
}

/// A stand-in this client has: its entity, its structure's key, and what it tells of it, if it does.
pub(super) struct StandIn {
    pub entity: EntityRef,
    pub key: [i32; 3],
    pub at: Option<[i32; 3]>,
    pub told: Told,
}

/// The stand-ins of anchors' structures this client has.
pub(super) fn here(host: &mut dyn ClientHost) -> Vec<StandIn> {
    let Some(tells) = issued() else {
        return Vec::new();
    };
    contacts::stand_ins(host)
        .into_iter()
        .map(|(entity, key)| {
            let told = tells
                .get_existing(&mut *host, Holder::Entity(entity.id()), |t| t.cloned())
                .ok()
                .flatten()
                .flatten();
            StandIn {
                entity,
                key,
                at: told.as_deref().and_then(anchor_of),
                told,
            }
        })
        .collect()
}

thread_local! {
    /// The stand-ins this client keeps before its camera, by their structures' keys.
    static BEFORE: RefCell<HashMap<[i32; 3], u32>> = RefCell::new(HashMap::new());
}

/// The game draws an entity while its own small box is in view, however far its structure reaches:
/// the client puts the stand-ins that draw one (`alone`) right before its camera (`submit` starts
/// from where the entity is), and back to where its structure is (`stands`) once its anchor draws
/// it again. A structure is met where it is drawn (`contacts::place`), not where these are.
pub(super) fn come_into_view(
    host: &mut dyn ClientHost,
    alone: HashMap<[i32; 3], u32>,
    stands: impl Fn([i32; 3]) -> Option<Pose>,
) {
    let was = BEFORE.replace(alone.clone());
    if let Some(camera) = host.camera() {
        let look = create_engine::place::look_angle(camera.yaw, camera.pitch);
        let before = std::array::from_fn(|i| camera.position[i] + look[i] * 0.5);
        for id in alone.values() {
            if let Some(stand_in) = host.entity(*id) {
                let _ = stand_in.set_pos(&mut *host, before);
            }
        }
    }
    for (key, id) in was {
        if !alone.contains_key(&key)
            && let Some(stand_in) = host.entity(id)
            && let Some(pose) = stands(key)
        {
            let _ = stand_in.set_pos(&mut *host, pose.centre);
        }
    }
}

/// Whether this client keeps the stand-in before its camera, where its structure is not.
pub(super) fn is_before_camera(stand_in: u32) -> bool {
    BEFORE.with_borrow(|b| b.values().any(|id| *id == stand_in))
}

pub struct Renderer;

impl EntityRenderer for Renderer {
    fn submit(
        &self,
        entity: &EntityRenderState,
        draw: &mut dyn BlockEntityDrawContext,
    ) -> Result<(), String> {
        if let Some(s) = standing().as_ref().and_then(|all| all.get(&entity.id)) {
            replay(s, entity.position, entity.partial, draw);
        }
        Ok(())
    }
}

/// Draws `s` for a stand-in at `position`, where the draw's pose starts, `partial` into the frames
/// after the tick.
fn replay(s: &Standing, position: [f64; 3], partial: f32, draw: &mut dyn BlockEntityDrawContext) {
    let partial = f64::from(partial);
    draw.push();
    draw.translate([0, 1, 2].map(|i| {
        let at = s.from[i] + (s.to[i] - s.from[i]) * partial;
        (at - position[i]) as f32
    }));
    if s.yaw != [0.0; 2] {
        let yaw = s.yaw[0] + (s.yaw[1] - s.yaw[0]) * partial as f32;
        draw.rotate_about([0.0, 1.0, 0.0], yaw, [0.5; 3]);
    }
    s.blocks.replay(draw);
    draw.pop();
}

#[cfg(test)]
mod tests {
    use super::super::recorded::Recorder;
    use super::*;
    use crate::glue::trains::test_server::{BARREL, TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::PlayersHost as _;

    fn glide(per_tick: f32) -> Compound {
        Compound::from([
            ("Kind".into(), Tag::Int(1)),
            ("PerTick".into(), Tag::Float(per_tick.to_bits())),
        ])
    }

    fn per_tick(told: &Told) -> Option<f32> {
        let Some(Tag::Compound(c)) = told.as_ref()?.get(&draw::KEY.into()) else {
            return None;
        };
        match c.get(&"PerTick".into()) {
            Some(Tag::Float(v)) => Some(f32::from_bits(*v)),
            _ => None,
        }
    }

    /// A stand-in in the third column from its anchor's.
    fn away(name: &str, f: impl FnOnce(&mut TestServer, draw::Anchor, EntityRef)) {
        isolated_assembly(name, || {
            let (mut s, world) = TestServer::with_carts(&[], register);
            with_test_world(world, || {
                let at = [0, 70, 0];
                s.place(at, BARREL);
                s.fake.level.block_entity(at);
                s.entity_data.insert(at, Compound::new());
                for (uuid, id) in [(1, 101), (2, 102)] {
                    s.fake.join(uuid, id);
                }
                s.online = vec![1];
                let stand_in = s.player(2).unwrap().entity();
                s.standing = vec![(2, [40.5, 70.0, 0.5])];
                f(&mut s, at.into(), stand_in);
            });
        });
    }

    fn told(s: &mut TestServer, stand_in: EntityRef) -> Told {
        let key = issued().unwrap();
        let told = key.get_existing(s, Holder::Entity(stand_in.id()), |t| t.cloned());
        told.unwrap().flatten()
    }

    fn write(s: &mut TestServer, anchor: draw::Anchor, per_tick: f32) {
        draw::tell(&mut s.level(), anchor, |d| {
            d.insert(draw::KEY.into(), Tag::Compound(glide(per_tick)));
        });
    }

    /// A stand-in tells of its structure while someone sees it and not its anchor's column, what is
    /// told without that column too, and no more once everyone sees that again.
    #[test]
    fn a_stand_in_tells_those_who_do_not_see_its_anchor() {
        away(
            "glue::contraptions::stand_in::tests::a_stand_in_tells_those_who_do_not_see_its_anchor",
            |s, anchor, stand_in| {
                let as_is = |_: &mut ServerLevel<'_>| panic!("it is known");
                write(s, anchor, 0.1);
                sync(&mut s.level(), anchor, stand_in, as_is);
                assert!(
                    told(s, stand_in).is_none(),
                    "who sees both hears of the anchor"
                );
                s.views.insert(1, [[1, 0], [2, 0]].into());
                sync(&mut s.level(), anchor, stand_in, as_is);
                assert_eq!(per_tick(&told(s, stand_in)), Some(0.1));
                assert_eq!(
                    told(s, stand_in).as_deref().and_then(anchor_of),
                    Some(anchor.at)
                );
                write(s, anchor, 0.2);
                sync(&mut s.level(), anchor, stand_in, as_is);
                assert_eq!(per_tick(&told(s, stand_in)), Some(0.2));
                s.unloaded.insert([0, 0]);
                s.fake.level.remove_block_entity(anchor.at);
                let slowed = |lv: &mut ServerLevel<'_>| {
                    draw::tell(lv, anchor, |d| {
                        d.insert(draw::KEY.into(), Tag::Compound(glide(0.0)));
                    });
                };
                sync(&mut s.level(), anchor, stand_in, slowed);
                assert_eq!(per_tick(&told(s, stand_in)), Some(0.0));
                s.views.clear();
                sync(&mut s.level(), anchor, stand_in, as_is);
                assert!(told(s, stand_in).is_none());
            },
        );
    }

    /// One back from a save, of which nothing was told yet, is told of as it is now.
    #[test]
    fn a_stand_in_back_from_a_save_tells_without_its_anchor() {
        away(
            "glue::contraptions::stand_in::tests::a_stand_in_back_from_a_save_tells_without_its_anchor",
            |s, anchor, stand_in| {
                s.unloaded.insert([0, 0]);
                s.fake.level.remove_block_entity(anchor.at);
                s.views.insert(1, [[2, 0]].into());
                let show = |lv: &mut ServerLevel<'_>| {
                    draw::tell(lv, anchor, |d| {
                        d.insert(draw::KEY.into(), Tag::Compound(glide(0.3)));
                    });
                };
                sync(&mut s.level(), anchor, stand_in, show);
                assert_eq!(per_tick(&told(s, stand_in)), Some(0.3));
                draw::hide(&mut s.level(), anchor);
                assert!(TOLD.with_borrow(HashMap::is_empty), "it landed");
            },
        );
    }

    /// A structure is drawn where it is this frame, wherever the client has its stand-in.
    #[test]
    fn a_structure_is_drawn_where_it_is_and_not_where_its_stand_in_is() {
        let host = crate::platform::testing::FakeHost::new();
        let mut r = Recorder::new(&host, 0, 0, 0.0);
        r.level_light();
        let s = Standing {
            from: [100.0, 64.0, 8.0],
            to: [101.0, 64.0, 8.0],
            yaw: [0.0; 2],
            blocks: r.finish(),
        };
        let mut out = Recorder::new(&host, 0, 0, 0.0);
        replay(&s, [90.0, 60.0, 8.0], 0.5, &mut out);
        let lines = out.finish().lines();
        assert_eq!(
            lines,
            ["push", "translate [10.5, 4.0, 0.0]", "level_light", "pop"]
        );
    }
}
