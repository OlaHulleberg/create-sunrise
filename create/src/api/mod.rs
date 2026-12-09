//! What another mod builds on: Create's reads and registries for addons, after Create's own
//! addon API (`com.simibubi.create.api`) and the public methods of the classes addons extend.
//!
//! A mod reaches it by declaring `create` under `[dependencies]` in its `sunrise-mod.toml` and
//! calling `create::api`. Each item names the Create method it ports. An addition keeps
//! [`VERSION`]; a change that breaks a caller raises it.

pub mod blocks;
pub mod kinetics;
pub mod trains;

/// The version of this API.
pub const VERSION: u32 = 1;
