//! Rope pulleys of other mods with a rope and magnet of their own
//! (`create::api::blocks::register_rope_pulley`), as `ChainPulleyBlockEntity` subclasses Create's
//! `PulleyBlockEntity` to scan and put back its own pair: which pulley block hangs which pair,
//! and that pair's states as this game has them. Create's own pulley hangs `create:rope` and
//! `create:pulley_magnet`. What the pulley does with them is `lifts.rs` and the engine's
//! `pulley`.

use crate::platform::{BlockEntityTypeKey, BlockKey, BlockState, Host, HostBlockStates as _};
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
    PAIRS.with_borrow_mut(HashMap::clear);
    Ok(())
}

/// Forgets every family: Create registers again (a second game in the process), and the mods
/// hanging their own pairs register after it.
pub(super) fn clear() {
    FAMILIES.write().unwrap_or_else(|e| e.into_inner()).clear();
    PAIRS.with_borrow_mut(HashMap::clear);
    MISSING.with_borrow_mut(HashSet::clear);
}

/// A world closed: a family this game couldn't use is reported again in the next one.
pub(super) fn forget() {
    for f in FAMILIES.read().unwrap_or_else(|e| e.into_inner()).iter() {
        f.warned.store(false, Ordering::Relaxed);
    }
    PAIRS.with_borrow_mut(HashMap::clear);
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
/// hangs Create's rope instead. Resolved once per host object and family until the world closes.
pub(crate) fn parts(host: &dyn Host, pulley: Option<&str>) -> Option<Parts> {
    let host_id = host as *const dyn Host as *const () as usize;
    if let Some(parts) = PAIRS.with_borrow(|all| {
        let cache = all.get(&host_id)?;
        match pulley {
            None => cache.stock,
            Some(id) => cache.families.get(id).copied(),
        }
    }) {
        return parts;
    }
    let resolved = match pulley {
        None => resolve_stock_pair(host),
        Some(id) => {
            let all = FAMILIES.read().unwrap_or_else(|e| e.into_inner());
            let Some(f) = all.iter().find(|f| f.pulley == id) else {
                drop(all);
                warn_missing(id);
                PAIRS.with_borrow_mut(|all| {
                    all.entry(host_id)
                        .or_default()
                        .families
                        .insert(id.to_owned(), None);
                });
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
    };
    PAIRS.with_borrow_mut(|all| {
        let cache = all.entry(host_id).or_default();
        match pulley {
            None => cache.stock = Some(resolved),
            Some(id) => {
                cache.families.insert(id.to_owned(), resolved);
            }
        }
    });
    resolved
}

#[derive(Default)]
struct PairCache {
    stock: Option<Option<Parts>>,
    families: HashMap<String, Option<Parts>>,
}

thread_local! {
    /// Resolved pairs by host object pointer, kept until the world closes: a running pulley asks
    /// for its pair every tick and a threshold switch on every read.
    static PAIRS: RefCell<HashMap<usize, PairCache>> = RefCell::new(HashMap::new());
    /// Pulley blocks saved with a family that no registration names now, already reported.
    static MISSING: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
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
    PAIRS.with_borrow_mut(HashMap::clear);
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
