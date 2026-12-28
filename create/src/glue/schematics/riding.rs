//! What a deployer riding a structure prints from the schematic in its filter slot
//! (`DeployerMovementBehaviour.activateAsSchematicPrinter`): the cannon's reading of the file, its
//! prices and its care for what a block's data holds ([`cn::Loaded::piece`]).

use super::*;
use create_engine::schematicannon::Piece;

/// `SchematicInstances.LOADED_SCHEMATICS`: a schematic read stays for 5 minutes after its last use.
const KEPT: u64 = 6000;
/// One that can't be read is tried again after this. Create reads it at each block.
const REFUSED: u64 = 100;
/// The most kept at a time; the one unused for longest goes first. Create sets no bound.
const MOST: usize = 16;

struct Read {
    dim: usize,
    from: ItemStack,
    until: u64,
    /// None where there is nothing to print.
    loaded: Option<Loaded>,
}

thread_local! {
    static READ: RefCell<Vec<Read>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn forget() {
    READ.take();
}

/// Whether a deployer with `stack` for its filter prints.
pub(crate) fn prints(host: &dyn Host, stack: &ItemStack) -> bool {
    is_schematic(host, stack)
}

/// `SchematicInstances.get`.
fn read(lv: &ServerLevel<'_>, from: &ItemStack, now: u64) -> Read {
    let kept = READ.with_borrow_mut(|all| {
        all.retain(|r| r.until >= now);
        let at = all
            .iter()
            .position(|r| r.dim == lv.dim && r.from == *from)?;
        Some(all.remove(at))
    });
    if let Some(mut kept) = kept {
        if kept.loaded.is_some() {
            kept.until = now + KEPT;
        }
        return kept;
    }
    let data = body::schematic_data(from);
    let start = std::time::Instant::now();
    let mut loaded = load(lv, &data, repeat_of(&*lv.host, from), Access::Ordinary);
    cut_chains(&mut loaded.printer, &loaded.entries);
    let loaded = Some(loaded).filter(|l| l.errored.is_none() && !l.printer.is_empty());
    // The time counts as the owner's, so their cannons and tables wait the longer.
    let owner = data.owner.unwrap_or_default();
    let refused = loaded.is_none();
    TURNS.with_borrow_mut(|t| t.done(&owner, now, start.elapsed(), refused));
    Read {
        dim: lv.dim,
        from: from.clone(),
        until: now + if refused { REFUSED } else { KEPT },
        loaded,
    }
}

/// What the deployed `schematic` has for the cell `pos`, which can be replaced.
pub(crate) fn piece(lv: &ServerLevel<'_>, schematic: &ItemStack, pos: [i32; 3]) -> Option<Piece> {
    let data = body::schematic_data(schematic);
    if data.anchor.is_none() || data.deployed != Some(true) || !lv.replaceable(pos) {
        return None;
    }
    let now = now(lv);
    let mut read = read(lv, schematic, now);
    let piece = read.loaded.as_mut().and_then(|l| {
        let (rel, entry) = l.entry_at(pos)?;
        if entry.own_stack && !l.printer.required.contains_key(&rel) {
            let entry = entry.clone();
            price(&*lv.host, &mut l.printer, rel, &entry);
        }
        l.piece(pos, |entry, curve| joins(lv, entry, curve))
    });
    READ.with_borrow_mut(|all| {
        if all.len() >= MOST {
            all.remove(0);
        }
        all.push(read);
    });
    // Create fills the other cell whatever is there, which is then gone, and pays again and again
    // for snow or grass that is there already.
    let there = lv.block_state(pos);
    piece.filter(|p| there != interned(p.state) && p.other.is_none_or(|o| lv.replaceable(o)))
}

/// Whether a track of `entry` meets the one at the other end of `curve`.
fn joins(lv: &ServerLevel<'_>, entry: &Entry, curve: &create_engine::track_curves::Saved) -> bool {
    let takes = |state: Option<BlockState>, axis| {
        state.is_some_and(|s| crate::glue::trains::tracks::takes_curve(&*lv.host, s, axis))
    };
    lv.is_loaded(curve.to)
        && takes(lv.block_state(curve.to), curve.axes[1])
        && takes(interned(entry.state), curve.axes[0])
}

/// Sets `piece` down at `pos`, if no mod refuses it. Whether it stands there.
pub(crate) fn place(lv: &mut ServerLevel<'_>, pos: [i32; 3], piece: &Piece) -> bool {
    let state = interned(piece.state);
    if !state.is_some_and(|s| crate::glue::processing::deployer_may_place(lv, pos, s)) {
        return false;
    }
    let stack = piece.stack.as_ref().map(|(item, n)| (item.as_str(), *n));
    place_printed(lv, pos, piece.state, stack, piece.data.as_ref())
}

/// Whether a stack pays for `held`.
pub(crate) fn pays(host: &dyn Host, held: &cn::Held) -> impl Fn(&ItemStack) -> bool + use<> {
    let item = packages::body::item_key(host, &held.item);
    let like = saved_data::pays(host, &held.like);
    move |stack| item == Some(stack.item()) && like(stack)
}

/// A schematic of `written`, uploaded and deployed at `anchor`.
#[cfg(test)]
pub(crate) fn uploaded(host: &dyn Host, written: &Structure, anchor: [i32; 3]) -> ItemStack {
    let bytes = body::encode_structure(written).unwrap();
    let file = body::Uploaded::new("Alex", "row.nbt").unwrap();
    body::store_upload(host, file, sch::SchematicUpload::Table, &bytes).unwrap();
    let mut data = SchematicData::written("row.nbt", "Alex", written.size);
    data.deployed = Some(true);
    data.anchor = Some(anchor);
    let mut stack = packages::body::new_stack(host, SCHEMATIC, 1).unwrap();
    body::set_schematic_data(&mut stack, &data);
    stack
}
