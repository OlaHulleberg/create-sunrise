//! What another mod builds on: Create's reads and registries for addons, after Create's own
//! addon API (`com.simibubi.create.api`) and the public methods of the classes addons extend.
//!
//! A mod reaches it by declaring `create` under `[dependencies]` in its `sunrise-mod.toml` and
//! calling `create::api`. Each item names the Create method it ports. An addition keeps
//! [`VERSION`]; a change that breaks a caller raises it.
//!
//! # A callback that panics
//!
//! Create catches a panic in any callback registered here, logs it once at error level with the
//! mod, the registration and the callback, and drops that registration until the game restarts,
//! as if it had never been registered. The mod's other registrations, and Create, go on. What was
//! in hand (an item, a fluid, a setting) stays as it was before the call. What the callback itself
//! wrote to the world before it panicked is undone only where Create holds goods for it: a
//! spouting target's commit, an arm point's `insert` and `extract`, a belt machine's `process`, a
//! belt input's insertion, a package's unpacking. Create hears of block changes made in one of these once it returned.

pub mod arms;
pub mod attributes;
pub mod basin;
pub mod belt_input;
pub mod blocks;
pub mod boiler;
pub mod contraptions;
pub mod display;
pub mod fan;
pub mod filter;
pub mod filter_slot;
pub mod goggles;
pub mod kinetics;
pub mod links;
pub mod mounted_menus;
pub mod packages;
pub mod placement;
pub mod processing;
pub mod recipes;
pub mod schematics;
pub mod sequenced;
pub mod settings;
pub mod spouting;
pub mod threshold;
pub mod trains;
pub mod wrench;

/// The version of this API.
pub const VERSION: u32 = 1;

/// Whether `id` is a namespaced id of lowercase letters, digits and `_-.` (and `/` in its path),
/// as `mymod:copper_drill` (`ResourceLocation`'s rules).
pub(crate) fn is_id(id: &str) -> bool {
    let Some((namespace, path)) = id.split_once(':') else {
        return false;
    };
    let valid = |s: &str, slash: bool| {
        !s.is_empty()
            && s.bytes().all(|b| {
                matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.') || (slash && b == b'/')
            })
    };
    valid(namespace, false) && valid(path, true)
}
