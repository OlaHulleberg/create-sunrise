//! One server level as Create's glue sees it: the host, the level's handle and its engine index,
//! with the reads and writes the glue makes in engine terms (positions as `[i32; 3]`, states as
//! engine ids). Every subsystem works through this rather than the raw API, so the conversions
//! live in one place. Subsystems add their own methods in their own modules
//! (`impl ServerLevel<'_> { .. }`).

use super::states;
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::platform::{
    BlockState, BlockUpdateFlags, Compound, Direction, Host, HostBlockStates, LevelRef,
    NeighbourUpdate, PlayerRef, ServerHost, Tag,
};

/// `minecraft:block`'s particle key, for block break particles (set at registration by the
/// water wheels, the first to draw them).
pub static BLOCK_PARTICLE: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();

pub struct ServerLevel<'a> {
    pub host: &'a mut dyn ServerHost,
    pub level: LevelRef,
    /// The engine's index of this level.
    pub dim: usize,
    /// `minecraft:overworld`.
    pub dimension: &'a str,
}

/// Vanilla's `Block.UPDATE_CLIENTS`.
pub const UPDATE_CLIENTS: BlockUpdateFlags = BlockUpdateFlags::CLIENTS;

/// Vanilla's `Block.UPDATE_ALL`: neighbours and clients.
pub fn update_all() -> BlockUpdateFlags {
    BlockUpdateFlags::NEIGHBORS | BlockUpdateFlags::CLIENTS
}

/// Whether the state contains a still water source, including in a waterlogged block.
pub fn is_water_source(host: &dyn Host, state: BlockState) -> bool {
    state
        .fluid_state(&host.block_states())
        .is_some_and(|f| f.is_source() && f.fluid.name(host) == "minecraft:water")
}

/// The waterlogged property value set by the destination fluid, when supported.
pub fn waterlogged_value(has_waterlogged: bool, water_source: bool) -> Option<&'static str> {
    has_waterlogged.then_some(if water_source { "true" } else { "false" })
}

/// Update waterlogging without changing states that have no waterlogged property.
pub fn with_waterlogged(host: &dyn Host, state: BlockState, water: bool) -> BlockState {
    let facts = host.block_states();
    let has = state
        .property(&facts, "waterlogged")
        .ok()
        .flatten()
        .is_some();
    match waterlogged_value(has, water) {
        Some(value) => state.with(&facts, "waterlogged", value).unwrap_or(state),
        None => state,
    }
}

impl<'a> ServerLevel<'a> {
    /// `BlockHelper.destroyBlockAs`: the state's destroy-block level event.
    pub fn destroy_effect(&mut self, pos: [i32; 3], state: BlockState) {
        self.level.block_break_effect(self.host, pos, state);
    }

    /// Sends the particles `spawns` picks with the level's random numbers, each `options`, to the
    /// players near them (Create adds them on each client, which sees the same happen).
    pub fn throw<S: IntoIterator<Item = create_engine::machine_fx::Spawn>>(
        &mut self,
        options: &crate::platform::ParticleOptions,
        spawns: impl FnOnce(create_engine::machine_fx::Rand<'_>) -> S,
    ) {
        let spawns = self
            .level
            .with_random(&mut *self.host, |r| spawns(&mut || r.next_float()));
        for s in spawns.into_iter().flatten() {
            let _ =
                self.level
                    .send_particles(&mut *self.host, options, None, s.at, s.motion, 1.0, 0);
        }
    }

    /// The level `dimension` names, when it is open and Create's world is.
    pub fn new(host: &'a mut dyn ServerHost, dimension: &'a str) -> Option<ServerLevel<'a>> {
        let dim = super::world::level_index(dimension)?;
        let level = host.level(dimension)?;
        super::world::note_level(level, dim);
        super::world::note_level_key(level.dimension(), dim);
        Some(ServerLevel {
            host,
            level,
            dim,
            dimension,
        })
    }

    /// The state at `pos`, or `None` where the level has none loaded.
    pub fn block_state(&self, pos: [i32; 3]) -> Option<BlockState> {
        self.level.block_state(&*self.host, pos)
    }

    /// The engine id at `pos`: Create's state, or 0 for anything else (or nothing loaded).
    pub fn block(&self, pos: [i32; 3]) -> u32 {
        self.block_state(pos).map_or(0, states::id_or_none)
    }

    /// The blocks of `wanted` standing in the loaded column `chunk`, read from the sections whose
    /// palette names one.
    pub fn standing(
        &self,
        chunk: [i32; 2],
        wanted: &[create_engine::Block],
    ) -> Vec<([i32; 3], create_engine::Block)> {
        let host = &*self.host;
        let Some(c) = self.level.chunk_ref(host, chunk) else {
            return Vec::new();
        };
        let mut snapshot = None;
        let mut out = Vec::new();
        for b in wanted {
            let key = super::states::key(*b);
            let Some(sections) = c.sections_with_block(host, key) else {
                continue;
            };
            if sections.is_empty() {
                continue;
            }
            let Some(snap) = snapshot.get_or_insert_with(|| c.snapshot(host)).as_ref() else {
                return out;
            };
            let bottom = snap.min_y() >> 4;
            for y in sections {
                let Some(section) = usize::try_from(y - bottom)
                    .ok()
                    .and_then(|i| snap.section(i))
                else {
                    continue;
                };
                for ly in 0..16u8 {
                    for lz in 0..16u8 {
                        for lx in 0..16u8 {
                            if section
                                .block_state(lx, ly, lz)
                                .is_some_and(|s| s.block() == key)
                            {
                                let pos = [
                                    chunk[0] * 16 + i32::from(lx),
                                    y * 16 + i32::from(ly),
                                    chunk[1] * 16 + i32::from(lz),
                                ];
                                out.push((pos, *b));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// Whether `pos` is in a loaded chunk.
    pub fn is_loaded(&self, pos: [i32; 3]) -> bool {
        self.level.is_loaded(&*self.host, pos)
    }

    /// Sets the state at `pos` (`Level.setBlock`). True when the block changed. Where a block
    /// acting as one of Create's stands (`create::api::blocks::acts_as`), a state of that Create
    /// block sets the block's own state with the same properties instead.
    pub fn set_state(&mut self, pos: [i32; 3], state: BlockState, flags: BlockUpdateFlags) -> bool {
        let state = if states::any_alias()
            && let Some(current) = self.block_state(pos)
        {
            states::onto_alias(&self.host.block_states(), current, state).unwrap_or(state)
        } else {
            state
        };
        self.replace_state(pos, state, flags)
    }

    /// Sets the exact `state` at `pos` (`Level.setBlock`) without mapping onto an alias standing
    /// there: for tools that explicitly place a chosen block (schematicannon, worldshaper,
    /// symmetry wand).
    pub fn replace_state(
        &mut self,
        pos: [i32; 3],
        state: BlockState,
        flags: BlockUpdateFlags,
    ) -> bool {
        super::chain_drives::write(self, pos, state, flags, |lv| {
            lv.level
                .set_block(&mut *lv.host, pos, state, flags)
                .unwrap_or(false)
        })
    }

    /// Sets one property of the state at `pos` (`state.setValue(..)` then `setBlock`). False when
    /// the block has no such property or value, or nothing changed.
    pub fn set_property(
        &mut self,
        pos: [i32; 3],
        key: &str,
        value: &str,
        flags: BlockUpdateFlags,
    ) -> bool {
        let Some(state) = self.block_state(pos) else {
            return false;
        };
        let Ok(next) = state.with(&self.host.block_states(), key, value) else {
            return false;
        };
        next != state && self.set_state(pos, next, flags)
    }

    /// `Level.hasNeighborSignal`.
    pub fn has_neighbor_signal(&self, pos: [i32; 3]) -> bool {
        self.level.has_neighbor_signal(&*self.host, pos)
    }

    /// `Level.getBestNeighborSignal`.
    pub fn best_neighbor_signal(&self, pos: [i32; 3]) -> i32 {
        self.level
            .best_neighbor_signal(&*self.host, pos)
            .unwrap_or(0)
    }

    /// `Level.getSignal(pos, direction)`.
    pub fn signal(&self, pos: [i32; 3], direction: Direction) -> i32 {
        self.level.signal(&*self.host, pos, direction).unwrap_or(0)
    }

    /// `Level.destroyBlock(pos, drops)`.
    pub fn destroy_block(&mut self, pos: [i32; 3], drops: bool) -> bool {
        self.destroy_block_by(pos, drops, None, None, false)
            .is_some()
    }

    /// [`Self::destroy_block`] by `breaker` with `tool`: what it leaves, spawned here unless
    /// `kept`; None when nothing broke.
    pub fn destroy_block_by(
        &mut self,
        pos: [i32; 3],
        drops: bool,
        tool: Option<&crate::platform::ItemStack>,
        breaker: Option<crate::platform::EntityRef>,
        kept: bool,
    ) -> Option<Vec<crate::platform::ItemStack>> {
        let old = self.block_state(pos);
        let left = self.destroy_alone(pos, drops, tool, breaker, kept)?;
        if let Some(old) = old {
            super::contraptions::ropes::destroyed(self, pos, old);
        }
        Some(left)
    }

    /// [`Self::destroy_block_by`], a rope it was part of or held left standing.
    pub(super) fn destroy_alone(
        &mut self,
        pos: [i32; 3],
        drops: bool,
        tool: Option<&crate::platform::ItemStack>,
        breaker: Option<crate::platform::EntityRef>,
        kept: bool,
    ) -> Option<Vec<crate::platform::ItemStack>> {
        let mut left = None;
        super::chain_drives::destroy(self, pos, |lv| {
            left = lv
                .level
                .destroy_block(&mut *lv.host, pos, drops, tool, breaker, kept)
                .ok()
                .flatten();
            left.is_some()
        });
        left
    }

    /// One compound a block entity's `write` owns, written as a whole under `key`: the entity
    /// rewrites its fields, so one it no longer writes must go. `merge_data` merges nested
    /// compounds recursively (as `/data merge`) and would keep it. False when no block entity
    /// is at `pos` or its data did not change.
    pub fn write_entity_field(&mut self, pos: [i32; 3], key: &str, value: Compound) -> bool {
        let Some(entity) = self.host.block_entity(self.level, pos) else {
            return false;
        };
        let Some(mut data) = entity.data(&*self.host) else {
            return false;
        };
        data.insert(key.into(), Tag::Compound(value));
        entity.replace_data(&mut *self.host, data) == Ok(true)
    }

    /// The level's game time.
    pub fn game_time(&self) -> i64 {
        self.level.game_time(&*self.host).unwrap_or(0)
    }

    /// The players in this level.
    pub fn players(&self) -> Vec<PlayerRef> {
        self.level.online_players(&*self.host).unwrap_or_default()
    }

    /// The players the chunk of `pos` was sent to and who still have it in view
    /// (`ChunkMap.getPlayers`): those a block entity's update there goes to.
    pub fn watchers(&self, pos: [i32; 3]) -> Vec<PlayerRef> {
        let chunk = crate::platform::ChunkRef::new(self.level, [pos[0] >> 4, pos[2] >> 4]);
        let mut players = Vec::new();
        let _ = chunk.visit_watchers(&*self.host, &mut |p| {
            players.push(p);
            std::ops::ControlFlow::Continue(())
        });
        players
    }

    /// Runs a command as the server, in this level (`execute in <dimension> run ..`).
    pub fn run_command(&mut self, line: &str) -> bool {
        let line = format!("execute in {} run {line}", self.dimension);
        self.host.commands().run_command(&line)
    }

    /// The block's id at `p` (`minecraft:fire`).
    pub fn block_name(&self, p: [i32; 3]) -> Option<String> {
        let state = self.block_state(p)?;
        let text = self.host.block_state_string(state)?;
        Some(states::split(&text).0.to_owned())
    }

    /// Sets boolean properties of the block at `pos` (`setBlock` with `flags`); whether its state
    /// changed.
    pub fn set_flags(
        &mut self,
        pos: [i32; 3],
        props: &[(&str, bool)],
        flags: BlockUpdateFlags,
    ) -> bool {
        let Some(state) = self.block_state(pos) else {
            return false;
        };
        let mut next = state;
        {
            let facts = self.host.block_states();
            for (k, v) in props {
                if let Ok(s) = next.with(&facts, k, if *v { "true" } else { "false" }) {
                    next = s;
                }
            }
        }
        next != state && self.set_state(pos, next, flags)
    }

    /// `Level.updateNeighborsAt`: the six neighbours of `pos` hear of it (a signal changed).
    pub fn update_signal_neighbors(&mut self, pos: [i32; 3]) {
        if let Some(state) = self.block_state(pos) {
            let _ = self.level.update_neighbors(
                &mut *self.host,
                pos,
                state,
                NeighbourUpdate::Neighbours,
            );
        }
    }

    /// `Level.updateNeighbourForOutputSignal`: comparators beside `pos` read it again.
    pub fn update_output_signal(&mut self, pos: [i32; 3]) {
        if let Some(state) = self.block_state(pos) {
            let _ = self.level.update_neighbors(
                &mut *self.host,
                pos,
                state,
                NeighbourUpdate::OutputSignal,
            );
        }
    }
}
