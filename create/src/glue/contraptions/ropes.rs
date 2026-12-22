//! Rope pulleys of other mods with a rope and magnet of their own
//! (`create::api::blocks::register_rope_pulley`), as `ChainPulleyBlockEntity` subclasses Create's
//! `PulleyBlockEntity` to scan and put back its own pair: which pulley block hangs which pair,
//! and that pair's states as this game has them. Create's own pulley hangs `create:rope` and
//! `create:pulley_magnet`. What the pulley does with them is `lifts.rs` and the engine's
//! `pulley`.
//!
//! A pulley, or a block of a rope, that goes takes the rest of the rope with it
//! (`PulleyBlock.onRemove`, `RopeBlockBase.onRemove`). A registered pair's blocks are Java's
//! `PulleyBlock.RopeBlock` and `MagnetBlock`, and their pulley a `PulleyBlock`, so theirs do too.

use crate::glue::server::ServerLevel;
use crate::platform::{
    BlockEntityTypeKey, BlockKey, BlockState, BlockUpdateFlags, Compound, Host,
    HostBlockStates as _, LevelHost,
};
use create_engine::pulley::{self, LooseRopes, RopeCells as _, RopePart};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, RwLock};

/// Create's own rope and magnet.
pub(crate) const CREATE_ROPE: &str = "create:rope";
pub(crate) const CREATE_MAGNET: &str = "create:pulley_magnet";

/// One registered pulley block and its pair.
struct Family {
    pulley: String,
    kind: BlockEntityTypeKey,
    rope: &'static str,
    magnet: &'static str,
    /// Whether the game's log said already why this world can't use it.
    warned: AtomicBool,
}

static FAMILIES: LazyLock<RwLock<Vec<Family>>> = LazyLock::new(Default::default);

/// Why [`add`] refused a family: an id one of its roles has already.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The pulley is another family's pulley already.
    Duplicate(String),
    /// The id has another role, in this family or another one.
    Conflict(String),
}

/// Whether `id` is a rope or magnet of a registered family.
pub(crate) fn is_rope_part(id: &str) -> bool {
    FAMILIES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|f| f.rope == id || f.magnet == id)
}

/// Whether `kind` is a registered rope pulley family's block entity type.
pub(crate) fn is_pulley_kind(kind: &BlockEntityTypeKey) -> bool {
    FAMILIES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|f| f.kind == *kind)
}

/// Checks that `pulley` may hang `rope` and `magnet`: each id one role, in no family yet.
pub(crate) fn check(pulley: &str, rope: &str, magnet: &str) -> Result<(), Refusal> {
    if rope == pulley || magnet == pulley {
        return Err(Refusal::Conflict(pulley.to_owned()));
    }
    if rope == magnet {
        return Err(Refusal::Conflict(rope.to_owned()));
    }
    let all = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    if all.iter().any(|f| f.pulley == pulley) {
        return Err(Refusal::Duplicate(pulley.to_owned()));
    }
    for id in [pulley, rope, magnet] {
        if id == CREATE_ROPE
            || id == CREATE_MAGNET
            || all
                .iter()
                .any(|f| f.pulley == id || f.rope == id || f.magnet == id)
        {
            return Err(Refusal::Conflict(id.to_owned()));
        }
    }
    Ok(())
}

/// Records that `pulley` (of block entity type `kind`) hangs `rope` and `magnet`, once [`check`]
/// passed. Registration only.
pub(crate) fn add(
    pulley: &str,
    kind: BlockEntityTypeKey,
    rope: &'static str,
    magnet: &'static str,
) -> Result<(), Refusal> {
    check(pulley, rope, magnet)?;
    FAMILIES
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .push(Family {
            pulley: pulley.to_owned(),
            kind,
            rope,
            magnet,
            warned: AtomicBool::new(false),
        });
    OPEN.take();
    Ok(())
}

/// Forgets every family: Create registers again (a second game in the process), and the mods
/// hanging their own pairs register after it.
pub(super) fn clear() {
    FAMILIES.write().unwrap_or_else(|e| e.into_inner()).clear();
    OPEN.take();
    MISSING.with_borrow_mut(HashSet::clear);
}

/// A world closed: a family this game couldn't use is reported again in the next one.
pub(super) fn forget() {
    LOOSE.take();
    ANSWERED.take();
    for f in FAMILIES.read().unwrap_or_else(|e| e.into_inner()).iter() {
        f.warned.store(false, Ordering::Relaxed);
    }
    OPEN.take();
}

/// The rope and magnet `pulley` (a pulley block's id; Create's for `None`) registered, if any.
pub(crate) fn pair_of(pulley: Option<&str>) -> Option<(&'static str, &'static str)> {
    let Some(pulley) = pulley else {
        return Some((CREATE_ROPE, CREATE_MAGNET));
    };
    FAMILIES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|f| f.pulley == pulley)
        .map(|f| (f.rope, f.magnet))
}

/// A pair as this game has it: each block, and its state dry and in water
/// (`setValue(WATERLOGGED, …)` on its default state). For addon families all four states are
/// required; for Create's own pair, the wet states may be `None` in minimal test fixtures that
/// only register dry states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parts {
    pub rope: BlockKey,
    pub magnet: BlockKey,
    /// `[dry, wet]`.
    pub rope_states: [Option<BlockState>; 2],
    pub magnet_states: [Option<BlockState>; 2],
}

impl Parts {
    /// The rope's or magnet's state, in water or not.
    pub fn state(&self, magnet: bool, wet: bool) -> Option<BlockState> {
        let states = if magnet {
            self.magnet_states
        } else {
            self.rope_states
        };
        states[usize::from(wet)]
    }
}

/// Why this game can't use an addon pair: the first of its blocks it hasn't, or that takes no
/// `waterlogged` of `true` and `false`.
fn resolve_addon_pair(host: &dyn Host, rope: &str, magnet: &str) -> Result<Parts, String> {
    let meta = host.block_states();
    let both = |id: &str| -> Result<(BlockKey, [Option<BlockState>; 2]), String> {
        let default = host
            .block_state_id(id)
            .ok_or_else(|| format!("the game has no block `{id}`"))?;
        let with = |v: &str| {
            default.with(&meta, "waterlogged", v).map_err(|_| {
                format!("`{id}` has no `waterlogged` of `{v}`, which a pulley in water writes")
            })
        };
        Ok((default.block(), [Some(with("false")?), Some(with("true")?)]))
    };
    let (rope_key, rope_states) = both(rope)?;
    let (magnet_key, magnet_states) = both(magnet)?;
    Ok(Parts {
        rope: rope_key,
        magnet: magnet_key,
        rope_states,
        magnet_states,
    })
}

/// Create's own rope and magnet as this game has them (wet states optional for minimal dry-only
/// test fixtures).
fn resolve_stock_pair(host: &dyn Host) -> Option<Parts> {
    let meta = host.block_states();
    let one = |id: &str| -> Option<(BlockKey, [Option<BlockState>; 2])> {
        let default = host.block_state_id(id)?;
        let dry = default.with(&meta, "waterlogged", "false").ok();
        let wet = default.with(&meta, "waterlogged", "true").ok();
        Some((default.block(), [dry, wet]))
    };
    let (rope, rope_states) = one(CREATE_ROPE)?;
    let (magnet, magnet_states) = one(CREATE_MAGNET)?;
    Some(Parts {
        rope,
        magnet,
        rope_states,
        magnet_states,
    })
}

/// The pair the pulley block `pulley` hangs (Create's for `None`) as this game has it. `None`
/// where no family is registered for it (its mod is gone), or where the game lacks one of its
/// blocks or their `waterlogged`: the game's log says why, once a world. Such a pulley never
/// hangs Create's rope instead. Resolved once a world.
pub(crate) fn parts(host: &dyn Host, pulley: Option<&str>) -> Option<Parts> {
    if let Some(parts) = OPEN.with_borrow(|open| match pulley {
        None => open.stock,
        Some(id) => open.families.get(id).copied(),
    }) {
        return parts;
    }
    let resolved = match pulley {
        None => resolve_stock_pair(host),
        Some(id) => family_parts(host, id),
    };
    OPEN.with_borrow_mut(|open| match pulley {
        None => open.stock = Some(resolved),
        Some(id) => {
            open.families.insert(id.to_owned(), resolved);
        }
    });
    resolved
}

fn family_parts(host: &dyn Host, id: &str) -> Option<Parts> {
    let all = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    let Some(f) = all.iter().find(|f| f.pulley == id) else {
        drop(all);
        warn_missing(id);
        return None;
    };
    match resolve_addon_pair(host, f.rope, f.magnet) {
        Ok(p) => Some(p),
        Err(why) => {
            if !f.warned.swap(true, Ordering::Relaxed) {
                crate::create_log!(
                    "[create] rope pulley `{id}`: {why}; it hangs no rope and lifts nothing"
                );
            }
            None
        }
    }
}

/// What the open world's game has of the pulleys and their pairs.
#[derive(Default)]
struct Open {
    stock: Option<Option<Parts>>,
    families: HashMap<String, Option<Parts>>,
    parts: Vec<OpenPart>,
}

/// A block of the open world's pulleys: what it is, and whose ([`Family`], by its pair's rope).
#[derive(Clone, Copy)]
struct OpenPart {
    block: BlockKey,
    part: RopePart,
    rope: &'static str,
}

thread_local! {
    /// The server thread's open world, kept until it closes: a running pulley asks for its pair
    /// every tick and a threshold switch on every read, and every block change for the parts.
    static OPEN: RefCell<Open> = RefCell::default();
    /// Pulley blocks saved with a family that no registration names now, already reported.
    static MISSING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    /// Each level's ropes that go with a block that went in a write the mod may not answer at
    /// once.
    static LOOSE: RefCell<HashMap<usize, LooseRopes<BlockKey>>> = RefCell::default();
    /// Cells the mod destroyed itself ([`destroyed`]), whose notice is still to come.
    static ANSWERED: RefCell<HashSet<(usize, [i32; 3])>> = RefCell::new(HashSet::new());
}

fn open_part(block: BlockKey) -> Option<OpenPart> {
    OPEN.with_borrow(|open| open.parts.iter().find(|p| p.block == block).copied())
}

/// What `block` is of the open world's pulleys.
pub(super) fn part_of(block: BlockKey) -> Option<RopePart> {
    open_part(block).map(|p| p.part)
}

/// Whether a rope or magnet of any pulley is at `pos` (`instanceof RopeBlockBase`).
pub(super) fn is_rope(lv: &ServerLevel<'_>, pos: [i32; 3]) -> bool {
    lv.block_state(pos)
        .and_then(|s| part_of(s.block()))
        .is_some_and(RopePart::is_rope)
}

/// The ropes, magnets and pulleys `host`'s game has.
fn all_parts(host: &dyn Host) -> Vec<OpenPart> {
    let all = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
    let own = ("create:rope_pulley", CREATE_ROPE, CREATE_MAGNET);
    let families = all.iter().map(|f| (f.pulley.as_str(), f.rope, f.magnet));
    std::iter::once(own)
        .chain(families)
        .flat_map(|(pulley, rope, magnet)| {
            [
                (rope, RopePart::Rope),
                (magnet, RopePart::Magnet),
                (pulley, RopePart::Pulley),
            ]
            .map(|(id, part)| (id, part, rope))
        })
        .filter_map(|(id, part, rope)| {
            let block = host.block_key(id)?;
            Some(OpenPart { block, part, rope })
        })
        .collect()
}

/// `PulleyBlock.onRemove` and `RopeBlockBase.onRemove` of a committed write. It may not write from
/// inside it: what breaks with the block goes at [`break_due`], as the level's next turn begins.
pub(crate) fn changed(
    level: &dyn LevelHost,
    dim: usize,
    pos: [i32; 3],
    old: BlockState,
    new: BlockState,
    flags: BlockUpdateFlags,
) {
    let part = part_of(old.block());
    if part.is_none() && LOOSE.with_borrow(|l| l.get(&dim).is_none_or(LooseRopes::is_empty)) {
        return;
    }
    let answered = part.is_some() && ANSWERED.with_borrow_mut(|a| a.remove(&(dim, pos)));
    let moving = flags.contains(BlockUpdateFlags::MOVE_BY_PISTON);
    let breaks = !answered
        && part.is_some_and(|part| {
            if part == RopePart::Pulley {
                return pulley::pulley_breaks(old.block() == new.block());
            }
            let wet = |s: BlockState| {
                let text = level.state_string(s)?;
                let (_, props) = crate::glue::states::split(&text);
                let value = props.iter().find(|(k, _)| *k == "waterlogged")?.1;
                Some(value == "true")
            };
            pulley::rope_breaks(moving, wet(old), wet(new))
        });
    let write = pulley::Write {
        pos,
        old: (old.block(), part),
        new: new.block(),
        breaks,
        stand_in: !flags.contains(BlockUpdateFlags::CLIENTS),
    };
    let at = |p: [i32; 3]| {
        let state = if p == pos {
            Some(new)
        } else {
            level.block_state(p)
        };
        part_of(state?.block())
    };
    LOOSE.with_borrow_mut(|l| l.entry(dim).or_default().changed(at, write));
}

/// The new block entity at `pos` was given `data`, as a copy or a loaded structure is: a pulley's
/// names its rope.
pub(crate) fn loaded(level: &dyn LevelHost, dim: usize, pos: [i32; 3], data: &Compound) {
    given(|p| level.block_state(p), dim, pos, data);
}

/// [`loaded`], in a level whose blocks `state` tells.
pub(super) fn given(
    state: impl Fn([i32; 3]) -> Option<BlockState>,
    dim: usize,
    pos: [i32; 3],
    data: &Compound,
) {
    let cells = Cells(state);
    if cells.part(pos) == Some(RopePart::Pulley) {
        let length = super::draw::resting(data);
        LOOSE.with_borrow_mut(|l| l.entry(dim).or_default().loaded(&cells, pos, length));
    }
}

/// The mod destroyed `old` at `pos` (`Level.destroyBlock`): what breaks with it goes at once.
pub(crate) fn destroyed(lv: &mut ServerLevel<'_>, pos: [i32; 3], old: BlockState) {
    let Some(part) = part_of(old.block()) else {
        return;
    };
    ANSWERED.with_borrow_mut(|a| a.insert((lv.dim, pos)));
    if part.is_rope() {
        pulley::break_rope(&mut Column(lv), pos);
    } else {
        pulley::break_hanging(&mut Column(lv), pos);
    }
}

/// A structure landed turned over (`verticalRotation` in `Contraption.addBlocksToWorld`): its
/// ropes and magnets break where they went. `cells` are its blocks, as they landed.
pub(super) fn tipped(lv: &mut ServerLevel<'_>, cells: &[([i32; 3], u32)]) {
    for &(pos, state) in cells {
        let rope = super::unnum(state).and_then(|s| part_of(s.block()));
        if rope.is_some_and(RopePart::is_rope) && is_rope(lv, pos) {
            lv.destroy_block(pos, true);
        }
    }
}

/// A level's pass begins: the ropes whose pulley, or a block of which, went since the last one
/// break.
pub(crate) fn break_due(lv: &mut ServerLevel<'_>) {
    let dim = lv.dim;
    ANSWERED.with_borrow_mut(|a| a.retain(|(d, _)| *d != dim));
    if let Some(loose) = LOOSE.with_borrow_mut(|l| l.remove(&dim)) {
        loose.fall(&mut Column(lv));
    }
}

/// The ropes of a level, by its block states.
struct Cells<F>(F);

impl<F: Fn([i32; 3]) -> Option<BlockState>> pulley::RopeCells for Cells<F> {
    fn part(&self, pos: [i32; 3]) -> Option<RopePart> {
        part_of((self.0)(pos)?.block())
    }

    fn own(&self, pulley: [i32; 3], rope: [i32; 3]) -> bool {
        let family = |pos, pulley: bool| {
            let part = open_part((self.0)(pos)?.block())?;
            (pulley == (part.part == RopePart::Pulley)).then_some(part.rope)
        };
        family(pulley, true).is_some_and(|f| family(rope, false) == Some(f))
    }
}

struct Column<'a, 'b>(&'a mut ServerLevel<'b>);

impl pulley::RopeCells for Column<'_, '_> {
    fn part(&self, pos: [i32; 3]) -> Option<RopePart> {
        Cells(|p| self.0.block_state(p)).part(pos)
    }

    fn own(&self, pulley: [i32; 3], rope: [i32; 3]) -> bool {
        Cells(|p| self.0.block_state(p)).own(pulley, rope)
    }
}

impl pulley::RopeColumn for Column<'_, '_> {
    fn destroy(&mut self, pos: [i32; 3]) -> bool {
        let broke = self.0.destroy_alone(pos, true, None, None, false).is_some();
        if broke {
            ANSWERED.with_borrow_mut(|a| a.insert((self.0.dim, pos)));
        }
        broke
    }

    fn rope_broken(&mut self, pos: [i32; 3]) {
        super::lifts::rope_broken(self.0, pos);
    }
}

fn warn_missing(id: &str) {
    if MISSING.with_borrow(|m| m.contains(id)) {
        return;
    }
    MISSING.with_borrow_mut(|m| {
        m.insert(id.to_owned());
    });
    crate::create_log!(
        "[create] rope pulley `{id}` is no registered pulley: its rope and magnet are not put back"
    );
}

/// When a world opens: each family whose blocks or `waterlogged` this game hasn't is reported
/// now, before a pulley of it turns.
pub(super) fn world_opened(host: &dyn Host) {
    MISSING.with_borrow_mut(HashSet::clear);
    OPEN.set(Open {
        parts: all_parts(host),
        ..Default::default()
    });
    let ids: Vec<String> = FAMILIES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|f| f.pulley.clone())
        .collect();
    for id in ids {
        let _ = parts(host, Some(&id));
    }
}
