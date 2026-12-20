//! What another mod builds on: Create's reads and registries for addons, after Create's own
//! addon API (`com.simibubi.create.api`) and the public methods of the classes addons extend.
//!
//! A mod reaches it by declaring `create` under `[dependencies]` in its `sunrise-mod.toml` and
//! calling `create::api`. Each item names the Create method it ports. An addition keeps
//! [`VERSION`]; a change that breaks a caller raises it.

pub mod arms;
pub mod basin;
pub mod blocks;
pub mod boiler;
pub mod contraptions;
pub mod display;
pub mod fan;
pub mod filter;
pub mod goggles;
pub mod kinetics;
pub mod links;
pub mod processing;
pub mod schematics;
pub mod settings;
pub mod spouting;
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
