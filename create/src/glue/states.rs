//! Create's block states as the engine numbers them.
//!
//! The mod API names a state by its block and a process-local ordinal (`BlockState`), not by the
//! game's numeric id. The engine wants one contiguous run of `u32` ids so its hot tests stay one
//! compare (`create_engine::states`). This table gives each of Create's blocks a base in that run,
//! in `Block` order, and each state its block's base plus its ordinal; it maps both ways.
//!
//! Another mod's block acting as one of Create's (`create::api::blocks::acts_as`) gets a base after
//! Create's blocks: each of its states has an id of its own, which the engine's table reads as
//! Create's state with the same properties, and which maps back to the block's own state (a
//! structure that holds it puts it back as it was).
//!
//! Block keys are requested once at registration; the states and their properties are read
//! when the first world opens, from the host's block-state facts.

use crate::platform::{
    BlockKey, BlockPart, BlockState, Host, HostBlockStates, LevelHost, LevelSide, Registrar,
};
use create_engine::Block;
use create_engine::parts::StateInfo;
use create_engine::world::StateTable;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Where Create's ids start. Any value works; a large one keeps them apart from small numbers
/// the engine's tests use for vanilla blocks.
pub const FIRST: u32 = 1 << 20;

/// The key of each of Create's blocks, by `Block as usize`, requested in `register`.
static KEYS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// The content's partial-model blocks (`create:part_*`): never placed, one model per state, drawn
/// by block entity renderers for the parts that move on their own (a shaft half, a press head).
/// They are not engine blocks. Sorted, as `data/create/sunrise/block/part_*.json`.
pub const PARTIALS: &[&str] = &[
    "part_analog_lever_handle",
    "part_andesite_door_fold_left",
    "part_andesite_door_fold_right",
    "part_arm_base",
    "part_arm_claw_base",
    "part_arm_claw_base_goggles",
    "part_arm_cog",
    "part_arm_lower_body",
    "part_arm_lower_claw_grip",
    "part_arm_upper_body",
    "part_arm_upper_claw_grip",
    "part_bearing_top",
    "part_bearing_top_wooden",
    "part_belt_diagonal_end",
    "part_belt_diagonal_middle",
    "part_belt_diagonal_start",
    "part_belt_end",
    "part_belt_end_bottom",
    "part_belt_middle",
    "part_belt_middle_bottom",
    "part_belt_pulley",
    "part_belt_start",
    "part_belt_start_bottom",
    "part_blaze_active",
    "part_blaze_goggles",
    "part_blaze_goggles_small",
    "part_blaze_idle",
    "part_blaze_inert",
    "part_blaze_rods_large",
    "part_blaze_rods_small",
    "part_blaze_super",
    "part_blaze_super_active",
    "part_blaze_super_rods_large",
    "part_blaze_super_rods_small",
    "part_bogey_drive",
    "part_bogey_drive_belt",
    "part_bogey_drive_wheel",
    "part_bogey_frame",
    "part_bogey_pin",
    "part_bogey_piston",
    "part_bogey_wheel",
    "part_boiler_gauge",
    "part_boiler_gauge_dial",
    "part_cogwheel_shaft",
    "part_cogwheel_shaftless",
    "part_contraption_controls_button",
    "part_contraption_controls_indicator_0",
    "part_contraption_controls_indicator_1",
    "part_contraption_controls_indicator_2",
    "part_contraption_controls_indicator_3",
    "part_contraption_controls_indicator_4",
    "part_contraption_controls_indicator_5",
    "part_contraption_controls_indicator_6",
    "part_contraption_controls_indicator_7",
    "part_copper_backtank_cogs",
    "part_copper_backtank_shaft",
    "part_copper_door_fold_left",
    "part_copper_door_fold_right",
    "part_coupling_attachment",
    "part_coupling_connector",
    "part_coupling_ring",
    "part_crafter_arrow",
    "part_crafter_belt",
    "part_crafter_belt_frame",
    "part_crafter_lid",
    "part_cuckoo_creeper",
    "part_cuckoo_hour_hand",
    "part_cuckoo_left_door",
    "part_cuckoo_minute_hand",
    "part_cuckoo_pig",
    "part_cuckoo_right_door",
    "part_deployer_hand_holding",
    "part_deployer_hand_pointing",
    "part_deployer_hand_punching",
    "part_deployer_pole",
    "part_desk_bell_bell",
    "part_desk_bell_plunger",
    "part_display_link_tube",
    "part_drill_head",
    "part_ejector_top",
    "part_elevator_belt",
    "part_elevator_belt_half",
    "part_elevator_coil",
    "part_elevator_magnet",
    "part_engine_connector",
    "part_engine_linkage",
    "part_engine_piston",
    "part_fan_propeller",
    "part_fluid_chocolate",
    "part_fluid_honey",
    "part_fluid_lava",
    "part_fluid_milk",
    "part_fluid_valve_pointer",
    "part_fluid_water",
    "part_gantry_cogs",
    "part_gauge_dial",
    "part_gauge_head_speed",
    "part_gauge_head_stress",
    "part_girder_segment_bottom",
    "part_girder_segment_middle",
    "part_girder_segment_top",
    "part_hand_crank_base",
    "part_hand_crank_handle",
    "part_harvester_blade",
    "part_haunted_bell",
    "part_hose_coil",
    "part_hose_half",
    "part_hose_half_magnet",
    "part_hose_magnet",
    "part_hose_rope",
    "part_large_cogwheel_shaftless",
    "part_large_water_wheel_acacia",
    "part_large_water_wheel_bamboo",
    "part_large_water_wheel_birch",
    "part_large_water_wheel_cherry",
    "part_large_water_wheel_crimson",
    "part_large_water_wheel_dark_oak",
    "part_large_water_wheel_extension_acacia",
    "part_large_water_wheel_extension_bamboo",
    "part_large_water_wheel_extension_birch",
    "part_large_water_wheel_extension_cherry",
    "part_large_water_wheel_extension_crimson",
    "part_large_water_wheel_extension_dark_oak",
    "part_large_water_wheel_extension_jungle",
    "part_large_water_wheel_extension_mangrove",
    "part_large_water_wheel_extension_oak",
    "part_large_water_wheel_extension_pale_oak",
    "part_large_water_wheel_extension_poplar",
    "part_large_water_wheel_extension_spruce",
    "part_large_water_wheel_extension_warped",
    "part_large_water_wheel_jungle",
    "part_large_water_wheel_mangrove",
    "part_large_water_wheel_oak",
    "part_large_water_wheel_pale_oak",
    "part_large_water_wheel_poplar",
    "part_large_water_wheel_spruce",
    "part_large_water_wheel_warped",
    "part_logistics_hat",
    "part_millstone_cog",
    "part_mixer_head",
    "part_mixer_pole",
    "part_netherite_backtank_cogs",
    "part_netherite_backtank_shaft",
    "part_packager_hatch_closed",
    "part_packager_hatch_open",
    "part_packager_tray",
    "part_peculiar_bell",
    "part_pfi_middle",
    "part_pfi_middle_powered",
    "part_pfi_top",
    "part_pipe_casing",
    "part_pipe_connection_down",
    "part_pipe_connection_east",
    "part_pipe_connection_north",
    "part_pipe_connection_south",
    "part_pipe_connection_up",
    "part_pipe_connection_west",
    "part_pipe_drain_down",
    "part_pipe_drain_east",
    "part_pipe_drain_north",
    "part_pipe_drain_south",
    "part_pipe_drain_up",
    "part_pipe_drain_west",
    "part_pipe_rim_connector_down",
    "part_pipe_rim_connector_east",
    "part_pipe_rim_connector_north",
    "part_pipe_rim_connector_south",
    "part_pipe_rim_connector_up",
    "part_pipe_rim_connector_west",
    "part_pipe_rim_down",
    "part_pipe_rim_east",
    "part_pipe_rim_north",
    "part_pipe_rim_south",
    "part_pipe_rim_up",
    "part_pipe_rim_west",
    "part_postbox_flag",
    "part_press_head",
    "part_psi_middle",
    "part_psi_middle_powered",
    "part_psi_top",
    "part_pump_cog",
    "part_repackager_tray",
    "part_roller_frame",
    "part_roller_wheel",
    "part_rope_coil",
    "part_rope_half",
    "part_rope_half_magnet",
    "part_saw_blade_horizontal_active",
    "part_saw_blade_horizontal_inactive",
    "part_saw_blade_horizontal_reversed",
    "part_saw_blade_vertical_active",
    "part_saw_blade_vertical_inactive",
    "part_saw_blade_vertical_reversed",
    "part_schematicannon_connector",
    "part_schematicannon_pipe",
    "part_shaft",
    "part_shaft_half",
    "part_signal_indicator_off",
    "part_signal_indicator_on",
    "part_signal_panel",
    "part_signal_red_tube",
    "part_signal_white_tube",
    "part_signal_yellow_tube",
    "part_speed_controller_bracket",
    "part_spout_bottom",
    "part_spout_middle",
    "part_spout_top",
    "part_sticker_head",
    "part_symmetry_crossplane",
    "part_symmetry_plane",
    "part_symmetry_tripleplane",
    "part_table_cloth_andesite",
    "part_table_cloth_black",
    "part_table_cloth_blue",
    "part_table_cloth_brass",
    "part_table_cloth_brown",
    "part_table_cloth_copper",
    "part_table_cloth_cyan",
    "part_table_cloth_gray",
    "part_table_cloth_green",
    "part_table_cloth_light_blue",
    "part_table_cloth_light_gray",
    "part_table_cloth_lime",
    "part_table_cloth_magenta",
    "part_table_cloth_orange",
    "part_table_cloth_pink",
    "part_table_cloth_price_side",
    "part_table_cloth_price_top",
    "part_table_cloth_purple",
    "part_table_cloth_red",
    "part_table_cloth_white",
    "part_table_cloth_yellow",
    "part_toolbox_drawer",
    "part_toolbox_lid_black",
    "part_toolbox_lid_blue",
    "part_toolbox_lid_brown",
    "part_toolbox_lid_cyan",
    "part_toolbox_lid_gray",
    "part_toolbox_lid_green",
    "part_toolbox_lid_light_blue",
    "part_toolbox_lid_light_gray",
    "part_toolbox_lid_lime",
    "part_toolbox_lid_magenta",
    "part_toolbox_lid_orange",
    "part_toolbox_lid_pink",
    "part_toolbox_lid_purple",
    "part_toolbox_lid_red",
    "part_toolbox_lid_white",
    "part_toolbox_lid_yellow",
    "part_track_segment_left",
    "part_track_segment_right",
    "part_track_tie",
    "part_train_controls_cover",
    "part_train_controls_lever",
    "part_train_hat",
    "part_water_wheel",
    "part_water_wheel_acacia",
    "part_water_wheel_bamboo",
    "part_water_wheel_birch",
    "part_water_wheel_cherry",
    "part_water_wheel_crimson",
    "part_water_wheel_dark_oak",
    "part_water_wheel_jungle",
    "part_water_wheel_mangrove",
    "part_water_wheel_oak",
    "part_water_wheel_pale_oak",
    "part_water_wheel_poplar",
    "part_water_wheel_spruce",
    "part_water_wheel_warped",
    "part_whistle_mouth_large",
    "part_whistle_mouth_medium",
    "part_whistle_mouth_small",
];

/// The key of each of `PARTIALS`, requested in `register`.
static PARTIAL_KEYS: OnceLock<Vec<BlockKey>> = OnceLock::new();

/// A part attached to one of Create's blocks, by the part's type name.
type Recorded = (Block, &'static str, Arc<dyn BlockPart>);

/// Every part attached to Create's blocks through [`block_part`], kept to attach again to a
/// block acting as one of them (`create::api::blocks::acts_as`), as a subclass inherits its
/// block class's overrides.
static BLOCK_PARTS: Mutex<Vec<Recorded>> = Mutex::new(Vec::new());

/// Options for a block acting as one of Create's.
#[derive(Clone, Debug, Default)]
pub struct AliasConfig {
    pub keep_own_renderer: bool,
    pub replacement: Option<String>,
}

/// A block of another mod acting as one of Create's (`create::api::blocks::acts_as`).
#[derive(Clone, Debug)]
struct Alias {
    kind: Option<crate::platform::BlockEntityTypeKey>,
    key: BlockKey,
    name: String,
    block: Block,
    keep_own_renderer: bool,
    /// The block to write when Create uncases or converts this one with a wrench, by name: a
    /// block of a mod that isn't installed has no key, so it is looked up when a world opens.
    replacement: Option<String>,
}

/// The blocks acting as Create's, in the order they were registered.
static ALIASES: RwLock<Vec<Alias>> = RwLock::new(Vec::new());

/// Attaches `part` to `block` (`Registrar::block_part`) and to every block acting as it, now and
/// later.
pub fn block_part<P: BlockPart>(r: &mut dyn Registrar, block: Block, part: P) {
    let kind = std::any::type_name::<P>();
    let part: Arc<dyn BlockPart> = Arc::new(part);
    r.attach_block_part(key(block), kind, Arc::clone(&part));
    let aliases = ALIASES.read().unwrap_or_else(|e| e.into_inner());
    for alias in aliases.iter().filter(|a| a.block == block) {
        r.attach_block_part(alias.key, kind, Arc::clone(&part));
    }
    BLOCK_PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((block, kind, part));
}

/// The parts of type `P` attached to `block` through [`block_part`].
#[cfg(test)]
pub fn recorded<P: BlockPart>(block: Block) -> Vec<Arc<dyn BlockPart>> {
    let parts = BLOCK_PARTS.lock().unwrap_or_else(|e| e.into_inner());
    let of = |(b, kind, _): &&Recorded| *b == block && *kind == std::any::type_name::<P>();
    parts.iter().filter(of).map(|(.., p)| p.clone()).collect()
}

/// Why a block can't act as one of Create's.
#[derive(Debug, PartialEq, Eq)]
pub enum AliasRefusal {
    /// Create's blocks are not registered (Create's content is off, or registration hasn't run).
    NoCreate,
    /// The block already acts as one of Create's.
    Already(Block),
}

/// Makes the block `name` act as Create's `block`: its states read as `block`'s with the same
/// properties ([`id`]), and it has every part attached to `block`. Registration only.
#[cfg(test)]
pub fn add_alias(r: &mut dyn Registrar, name: &str, block: Block) -> Result<(), AliasRefusal> {
    add_alias_with_kind(r, name, block, None)
}

#[cfg(test)]
pub fn add_alias_with_kind(
    r: &mut dyn Registrar,
    name: &str,
    block: Block,
    kind: Option<crate::platform::BlockEntityTypeKey>,
) -> Result<(), AliasRefusal> {
    add_alias_with_options(r, name, block, kind, AliasConfig::default())
}

pub fn add_alias_with_options(
    r: &mut dyn Registrar,
    name: &str,
    block: Block,
    kind: Option<crate::platform::BlockEntityTypeKey>,
    config: AliasConfig,
) -> Result<(), AliasRefusal> {
    if KEYS.get().is_none() {
        return Err(AliasRefusal::NoCreate);
    }
    let mut aliases = ALIASES.write().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = aliases.iter().find(|a| a.name == name) {
        return Err(AliasRefusal::Already(a.block));
    }
    let key = r.block_key(name);
    super::logistics::register_alias_container(r, key, block);
    if block == Block::Deployer {
        r.block_container(&key, super::processing::deployer_overflow());
    }
    let parts = BLOCK_PARTS.lock().unwrap_or_else(|e| e.into_inner());
    for (_, kind, part) in parts.iter().filter(|(b, _, _)| *b == block) {
        r.attach_block_part(key, kind, Arc::clone(part));
    }
    aliases.push(Alias {
        kind,
        key,
        name: name.to_owned(),
        block,
        keep_own_renderer: config.keep_own_renderer,
        replacement: config.replacement,
    });
    Ok(())
}

/// Whether the block `name` was registered to act as one of Create's.
pub fn is_alias_name(name: &str) -> bool {
    let aliases = ALIASES.read().unwrap_or_else(|e| e.into_inner());
    aliases.iter().any(|a| a.name == name)
}

/// The Create block `name` was registered to act as, if any (`create::api::blocks::acts_as`).
pub fn registered_alias(name: &str) -> Option<Block> {
    let aliases = ALIASES.read().unwrap_or_else(|e| e.into_inner());
    aliases.iter().find(|a| a.name == name).map(|a| a.block)
}

/// The registered name of the block `key` acts as, if it is one of the blocks acting as Create's.
pub fn alias_name(key: crate::platform::BlockKey) -> Option<String> {
    let aliases = ALIASES.read().unwrap_or_else(|e| e.into_inner());
    aliases
        .iter()
        .find(|a| a.key == key)
        .map(|a| a.name.clone())
}

/// Requests the key of every block the engine knows (`create:<name>`).
pub fn register(r: &mut dyn Registrar) {
    // A second registration (a second game in the process) records its parts anew; the mods
    // acting as Create's blocks register after Create, so again too.
    BLOCK_PARTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    ALIASES.write().unwrap_or_else(|e| e.into_inner()).clear();
    let keys = Block::NAMES
        .iter()
        .map(|name| r.block_key(&format!("create:{name}")))
        .collect();
    // A second registration (a second game in the process) asks for the same keys.
    let _ = KEYS.set(keys);
    let partials = PARTIALS
        .iter()
        .map(|name| r.block_key(&format!("create:{name}")))
        .collect();
    let _ = PARTIAL_KEYS.set(partials);
}

/// The key of partial model `name` (`part_shaft_half`, or with its `create:` namespace).
pub fn partial(name: &str) -> Option<BlockKey> {
    let name = name.strip_prefix("create:").unwrap_or(name);
    let i = PARTIALS.binary_search(&name).ok()?;
    PARTIAL_KEYS.get()?.get(i).copied()
}

/// The key of `block`. Panics before `register`, which runs before any world.
pub fn key(block: Block) -> BlockKey {
    KEYS.get()
        .expect("Create's block keys are requested at registration")[block as usize]
}

/// The key of `block` if the game registered Create's blocks, `None` before.
pub fn key_of(block: Block) -> Option<BlockKey> {
    KEYS.get().map(|keys| keys[block as usize])
}

/// A hasher for `BlockKey`, whose hash is one `u32` slot: the slot itself is the hash.
#[derive(Default)]
pub struct SlotHasher(u64);

impl Hasher for SlotHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = u64::from(n);
    }
}

type SlotMap<V> = HashMap<BlockKey, V, BuildHasherDefault<SlotHasher>>;

/// A state and its properties.
type Variant = (BlockState, Vec<(String, String)>);

/// Both directions of the numbering, once a world has opened.
pub struct States {
    /// Each block's first id and its state count: Create's blocks, then the blocks acting as
    /// one of them.
    base: SlotMap<(u32, u32)>,
    /// The API state of each id, `FIRST..`.
    by_id: Vec<BlockState>,
    /// Each block's and partial's states with their properties, for the draws that name a state
    /// by its properties.
    variants: SlotMap<Vec<Variant>>,
    /// The first id past Create's own states: the states of blocks acting as Create's follow.
    own_end: u32,
    /// The id of Create's state that each of theirs reads as, from `own_end`.
    canonical: Vec<u32>,
    /// The blocks acting as one of Create's whose states all have one of Create's.
    aliases: SlotMap<Aliased>,
}

/// A block acting as one of Create's, as read at world open.
struct Aliased {
    kind: Option<crate::platform::BlockEntityTypeKey>,
    /// Create's block, and its key.
    block: Block,
    create: BlockKey,
    keep_own_renderer: bool,
    replacement: Option<BlockKey>,
}

static STATES: RwLock<Option<States>> = RwLock::new(None);
/// Whether any block acts as one of Create's in the numbering: a game without one checks
/// nothing more on a write.
static ANY_ALIAS: AtomicBool = AtomicBool::new(false);

/// Whether any block of another mod acts as one of Create's in this game.
#[inline]
pub fn any_alias() -> bool {
    ANY_ALIAS.load(Ordering::Relaxed)
}

impl States {
    /// Reads every state of Create's blocks from the host and builds the engine's table.
    /// `None` when Create's blocks are not in this game (the content is off).
    fn read(host: &dyn Host) -> Option<(States, StateTable)> {
        let keys = KEYS.get()?;
        let facts = host.block_states();
        let mut variants = SlotMap::default();
        for &key in PARTIAL_KEYS.get().into_iter().flatten() {
            let Some(range) = facts.states_of(key) else {
                continue;
            };
            let states = range
                .iter()
                .map(|state| {
                    let text = host.block_state_string(state).unwrap_or_default();
                    (state, owned_props(&text))
                })
                .collect();
            variants.insert(key, states);
        }
        let mut base = SlotMap::default();
        let mut by_id = Vec::new();
        let mut names = Vec::new();
        for (i, &key) in keys.iter().enumerate() {
            let Some(range) = facts.states_of(key) else {
                continue;
            };
            let first = FIRST + by_id.len() as u32;
            base.insert(key, (first, range.len()));
            let mut states = Vec::new();
            for state in range.iter() {
                by_id.push(state);
                let text = host
                    .block_state_string(state)
                    .unwrap_or_else(|| format!("create:{}", Block::NAMES[i]));
                states.push((state, owned_props(&text)));
                names.push(text);
            }
            variants.insert(key, states);
        }
        if by_id.is_empty() {
            return None;
        }
        // The states of blocks acting as Create's: ids of their own after Create's, so that a
        // structure or save holding an id gives their state back, each with Create's state's
        // entry in the engine's table.
        let own_end = FIRST + by_id.len() as u32;
        let mut canonical = Vec::new();
        let mut aliases = SlotMap::default();
        let mut storage_types = Vec::new();
        let mut storage_states = HashMap::new();
        let mut track_materials = HashMap::new();
        for alias in ALIASES.read().unwrap_or_else(|e| e.into_inner()).iter() {
            let create = keys[alias.block as usize];
            let (Some(&(first, _)), Some(ours)) = (base.get(&create), variants.get(&create)) else {
                continue;
            };
            let Some(range) = facts.states_of(alias.key) else {
                log::warn!(
                    "create: {} can't act as create:{}: it isn't in this game",
                    alias.name,
                    alias.block.name()
                );
                continue;
            };
            let theirs: Vec<Vec<(String, String)>> = range
                .iter()
                .map(|state| owned_props(&host.block_state_string(state).unwrap_or_default()))
                .collect();
            let ours: Vec<&[(String, String)]> = ours.iter().map(|(_, p)| p.as_slice()).collect();
            match map_alias(&theirs, &ours) {
                Ok(ordinals) => {
                    if matches!(alias.block, Block::ItemVault | Block::FluidTank) {
                        let family = storage_types
                            .iter()
                            .position(|kind| *kind == alias.kind)
                            .unwrap_or_else(|| {
                                storage_types.push(alias.kind);
                                storage_types.len() - 1
                            });
                        let start = FIRST + by_id.len() as u32;
                        storage_states
                            .extend((start..start + ordinals.len() as u32).map(|id| (id, family)));
                    }
                    if alias.block == Block::Track
                        && let Some(id) = super::trains::track_materials::id_of_block(&alias.name)
                    {
                        let id: Arc<str> = id.into();
                        let start = FIRST + by_id.len() as u32;
                        track_materials.extend(
                            (start..start + ordinals.len() as u32).map(|s| (s, id.clone())),
                        );
                    }
                    base.insert(
                        alias.key,
                        (FIRST + by_id.len() as u32, ordinals.len() as u32),
                    );
                    by_id.extend(range.iter());
                    for o in ordinals {
                        let id = first + o;
                        canonical.push(id);
                        names.push(names[(id - FIRST) as usize].clone());
                    }
                    let replacement = alias.replacement.as_deref().and_then(|rep_name| {
                        let key = host
                            .block_key(rep_name)
                            .filter(|key| facts.states_of(*key).is_some());
                        if key.is_none() {
                            log::warn!(
                                "create: {}'s replacement {} isn't in this game",
                                alias.name,
                                rep_name
                            );
                        }
                        key
                    });
                    aliases.insert(
                        alias.key,
                        Aliased {
                            kind: alias.kind,
                            block: alias.block,
                            create,
                            keep_own_renderer: alias.keep_own_renderer,
                            replacement,
                        },
                    );
                }
                Err(why) => log::warn!(
                    "create: {} can't act as create:{}: {why}",
                    alias.name,
                    alias.block.name()
                ),
            }
        }
        let parsed: Vec<(&str, Vec<(&str, &str)>)> = names.iter().map(|t| split(t)).collect();
        let mut table = StateTable::new(
            FIRST,
            parsed
                .iter()
                .map(|(name, props)| (*name, props.iter().copied())),
        );
        table.storage_types = storage_states;
        table.track_materials = track_materials;
        Some((
            States {
                base,
                by_id,
                variants,
                own_end,
                canonical,
                aliases,
            },
            table,
        ))
    }

    fn id(&self, state: BlockState) -> Option<u32> {
        let &(first, len) = self.base.get(&state.block())?;
        let ordinal = u32::from(state.ordinal());
        (ordinal < len).then_some(first + ordinal)
    }

    /// The id of Create's own state that `id` reads as: itself, or for a state of a block
    /// acting as Create's, Create's state with its values.
    fn canonical(&self, id: u32) -> u32 {
        match id.checked_sub(self.own_end) {
            Some(i) => self.canonical.get(i as usize).copied().unwrap_or(id),
            None => id,
        }
    }
}

/// For each state of a block acting as one of Create's (`theirs`, each state's properties by
/// ordinal), the ordinal of Create's state (in `ours`) with the same value of each of Create's
/// properties. Their block may have properties Create's lacks. Refused when it lacks one of
/// Create's, or can't take one of Create's states (a value Create's block takes and theirs
/// doesn't), since Create writes them.
fn map_alias(
    theirs: &[Vec<(String, String)>],
    ours: &[&[(String, String)]],
) -> Result<Vec<u32>, String> {
    let value = |props: &[(String, String)], k: &str| {
        props.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone())
    };
    if let (Some(first), Some(own)) = (theirs.first(), ours.first())
        && let Some((k, _)) = own.iter().find(|(k, _)| value(first, k).is_none())
    {
        return Err(format!("it has no property `{k}`"));
    }
    let shown = |props: &[(String, String)]| {
        let list: Vec<String> = props.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("[{}]", list.join(","))
    };
    let mut taken = vec![false; ours.len()];
    let mut ordinals = Vec::with_capacity(theirs.len());
    for props in theirs {
        let Some(i) = ours
            .iter()
            .position(|own| own.iter().all(|(k, v)| value(props, k).as_ref() == Some(v)))
        else {
            return Err(format!("its state {} is none of Create's", shown(props)));
        };
        taken[i] = true;
        ordinals.push(i as u32);
    }
    if let Some(i) = taken.iter().position(|t| !t) {
        return Err(format!("it has no state for Create's {}", shown(ours[i])));
    }
    Ok(ordinals)
}

pub fn acts_as(state: BlockState, block: Block) -> bool {
    state.block() == key(block) || aliased(state) == Some(block)
}

fn owned_props(text: &str) -> Vec<(String, String)> {
    split(text)
        .1
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// `create:shaft[axis=y,waterlogged=false]` as its name and properties.
pub fn split(text: &str) -> (&str, Vec<(&str, &str)>) {
    match text.split_once('[') {
        None => (text, Vec::new()),
        Some((name, rest)) => {
            let props = rest
                .trim_end_matches(']')
                .split(',')
                .filter_map(|p| p.split_once('='))
                .collect();
            (name, props)
        }
    }
}

/// The placement or survival callback's level and whether it is authoritative.
pub fn level_view(side: LevelSide<'_>) -> (&dyn LevelHost, bool) {
    match side {
        LevelSide::Server(level) => (level, true),
        LevelSide::Client(level) => (level, false),
    }
}

/// A block's Create id from a read-only level on either side: Create's block, or the one a
/// block of another mod acts as.
pub fn level_block(level: &dyn LevelHost, state: BlockState) -> Option<Block> {
    match level.state_block(state)?.strip_prefix("create:") {
        Some(name) => Block::from_name(name),
        None => aliased(state),
    }
}

/// The Create block `state`'s block acts as, when it is another mod's acting as one of Create's
/// (`create::api::blocks::acts_as`) and its states read as Create's in this game.
pub fn aliased(state: BlockState) -> Option<Block> {
    if !any_alias() {
        return None;
    }
    let states = STATES.read().ok()?;
    states
        .as_ref()?
        .aliases
        .get(&state.block())
        .map(|a| a.block)
}

/// The Create block block `key` acts as, when it was registered as acting as one of Create's and
/// its states read cleanly at world open.
pub fn aliased_key(key: BlockKey) -> Option<Block> {
    STATES
        .read()
        .ok()?
        .as_ref()?
        .aliases
        .get(&key)
        .map(|a| a.block)
}

pub fn alias_kind(state: BlockState) -> Option<crate::platform::BlockEntityTypeKey> {
    if !any_alias() {
        return None;
    }
    STATES
        .read()
        .ok()?
        .as_ref()?
        .aliases
        .get(&state.block())?
        .kind
}

/// Whether `state` is an alias registered to keep its own standing block-entity renderer.
pub fn keeps_renderer(state: BlockState) -> bool {
    if !any_alias() {
        return false;
    }
    let Ok(states) = STATES.read() else {
        return false;
    };
    states
        .as_ref()
        .and_then(|s| s.aliases.get(&state.block()))
        .is_some_and(|a| a.keep_own_renderer)
}

/// The per-alias replacement state when Create uncases or converts `current` with a wrench,
/// preserving shared properties from `current` and applying `props`. `None` when `current`
/// has no custom replacement (so Create's default block is written).
pub fn replacement_state(
    host: &dyn Host,
    current: BlockState,
    props: &[(&str, &str)],
) -> Option<BlockState> {
    if !any_alias() {
        return None;
    }
    let rep_key = {
        let states = STATES.read().ok()?;
        states
            .as_ref()?
            .aliases
            .get(&current.block())?
            .replacement?
    };
    let mut next = host.block_state_default(rep_key)?;
    let facts = host.block_states();
    if let Some(text) = host.block_state_string(current) {
        for (k, v) in split(&text).1 {
            if let Ok(s) = next.with(&facts, k, v) {
                next = s;
            }
        }
    }
    for (k, v) in props {
        if let Ok(s) = next.with(&facts, k, v) {
            next = s;
        }
    }
    Some(next)
}

/// The state to write in place of `written`, one of Create's, where `current` is: `current`
/// with `written`'s properties when `current`'s block acts as `written`'s, so the other mod's
/// block stays wherever the glue writes a state of Create's block by its properties
/// ([`resolve`], [`state`] of an id the engine picked). `None` to write `written`. (A change
/// made by property, `BlockState::with` on the state there, keeps the block by itself.)
pub fn onto_alias(
    meta: &dyn crate::platform::BlockMetadata,
    current: BlockState,
    written: BlockState,
) -> Option<BlockState> {
    if !any_alias() {
        return None;
    }
    let states = STATES.read().ok()?;
    let states = states.as_ref()?;
    let aliased = states.aliases.get(&current.block())?;
    if aliased.create != written.block() {
        return None;
    }
    let (_, props) = states
        .variants
        .get(&written.block())?
        .get(usize::from(written.ordinal()))?;
    props
        .iter()
        .try_fold(current, |s, (k, v)| s.with(meta, k, v).ok())
}

/// Create's state that `state` reads as: itself for one of Create's, the state with the same
/// properties for a block acting as one of Create's.
pub fn as_create(state: BlockState) -> Option<BlockState> {
    let states = STATES.read().ok()?;
    let states = states.as_ref()?;
    let id = states.canonical(states.id(state)?);
    states.by_id.get((id - FIRST) as usize).copied()
}

/// Properties for the placement and survival callbacks, which run without a server world on clients.
pub fn level_info(level: &dyn LevelHost, state: BlockState) -> Option<(Block, StateInfo)> {
    let block = level_block(level, state)?;
    let text = level.state_string(state)?;
    let (_, properties) = split(&text);
    Some((block, StateInfo::read(properties.into_iter())))
}

/// The Create block at `pos` and its state as seen by this level.
pub fn level_info_at(level: &dyn LevelHost, pos: [i32; 3]) -> Option<(Block, StateInfo)> {
    level_info(level, level.block_state(pos)?)
}

/// Builds the numbering for the world being opened (on the server, or on a client joining one)
/// and returns the engine's table, or `None` when Create's blocks are absent. The ids are the
/// same for every world and both sides of this process (the states never change while it runs),
/// so the numbering is kept once built.
pub fn open(host: &dyn Host) -> Option<StateTable> {
    let (states, table) = States::read(host)?;
    create_engine::states::set_range(FIRST, states.by_id.len() as u32);
    ANY_ALIAS.store(!states.aliases.is_empty(), Ordering::Relaxed);
    *STATES.write().unwrap_or_else(|e| e.into_inner()) = Some(states);
    Some(table)
}

/// The state of one of Create's blocks or partial models whose properties include all of
/// `props`, from the numbering read at world open; `None` before it or for no such state.
pub fn resolve(key: BlockKey, props: &[(&str, &str)]) -> Option<BlockState> {
    let states = STATES.read().ok()?;
    let variants = states.as_ref()?.variants.get(&key)?;
    variants
        .iter()
        .find(|(_, have)| {
            props
                .iter()
                .all(|(k, v)| have.iter().any(|(hk, hv)| hk == k && hv == v))
        })
        .map(|(state, _)| *state)
}

/// Draws the model of `key` with `props` (`BlockEntityDrawContext::block`), nothing when it
/// names no state of Create's.
pub fn draw_block(
    draw: &mut dyn crate::platform::BlockEntityDrawContext,
    key: BlockKey,
    props: &[(&str, &str)],
) {
    if let Some(state) = resolve(key, props) {
        draw.block(state);
    }
}

/// The engine id of `state`, or `None` for a block that is not Create's. Hot: one map lookup.
#[inline]
pub fn id(state: BlockState) -> Option<u32> {
    STATES.read().ok()?.as_ref()?.id(state)
}

/// The engine id of `state`, or 0 (no Create block) for any other: the form the engine's
/// `block_changed` and friends take.
#[inline]
pub fn id_or_none(state: BlockState) -> u32 {
    id(state).unwrap_or(0)
}

/// The API state of engine id `id`.
pub fn state(id: u32) -> Option<BlockState> {
    let i = id.checked_sub(FIRST)? as usize;
    STATES.read().ok()?.as_ref()?.by_id.get(i).copied()
}

/// The `(yaw, pitch, sneaking)` view of a placement context's source (`BlockPlaceContext` vs
/// `DirectionalPlaceContext`, where `getNearestLookingDirection()` is `direction`,
/// `getHorizontalDirection()` is `direction` if horizontal else `North`, and sneaking is false).
pub fn placement_view(
    source: crate::platform::world::snapshots::PlacementSource,
) -> (f32, f32, bool) {
    match source {
        crate::platform::world::snapshots::PlacementSource::Player {
            yaw,
            pitch,
            sneaking,
        } => (yaw, pitch, sneaking),
        crate::platform::world::snapshots::PlacementSource::Directional { direction } => {
            match direction {
                crate::platform::Direction::Down => (180.0, 90.0, false),
                crate::platform::Direction::Up => (180.0, -90.0, false),
                crate::platform::Direction::South => (0.0, 0.0, false),
                crate::platform::Direction::West => (90.0, 0.0, false),
                crate::platform::Direction::North => (180.0, 0.0, false),
                crate::platform::Direction::East => (-90.0, 0.0, false),
            }
        }
        _ => (180.0, 0.0, false),
    }
}

#[cfg(test)]
pub(in crate::glue) mod tests {
    use super::{PARTIALS, map_alias, placement_view, split};

    pub(in crate::glue) const VAULTS: [&str; 4] = [
        "create:item_vault[axis=x,facing=up,large=false,open=false]",
        "mymod:copper_vault[axis=x,facing=up,large=false,open=false]",
        "mymod:aged_vault[axis=x,facing=up,large=false,open=false]",
        "mymod:iron_vault[axis=x,facing=up,large=false,open=false]",
    ];
    pub(in crate::glue) const TANKS: [&str; 4] = [
        "create:fluid_tank[bottom=true,shape=window,top=true]",
        "mymod:copper_tank[bottom=true,shape=window,top=true]",
        "mymod:aged_tank[bottom=true,shape=window,top=true]",
        "mymod:iron_tank[bottom=true,shape=window,top=true]",
    ];

    pub(in crate::glue) fn storage_rig() -> (
        crate::glue::trains::test_server::TestServer,
        create_engine::world::CreateWorld,
    ) {
        use crate::glue::trains::test_server::TestServer;
        let extra: Vec<_> = VAULTS
            .into_iter()
            .chain(TANKS)
            .map(|name| (name, 0))
            .collect();
        TestServer::with_extra_states(&[], &extra, |registrar| {
            crate::glue::kinetics::register_kinetics(registrar);
            for (states, copper, iron) in [
                (VAULTS, "mymod:copper_vaults", "mymod:iron_vaults"),
                (TANKS, "mymod:copper_tanks", "mymod:iron_tanks"),
            ] {
                let [stock, fresh, aged, other] = states.map(|text| split(text).0);
                for (id, blocks) in [(copper, &[fresh, aged][..]), (iron, &[other][..])] {
                    let kind = registrar.block_entity_type(id).blocks(blocks).build();
                    for block in blocks {
                        crate::api::blocks::acts_as(registrar, block, &kind, stock).unwrap();
                    }
                }
            }
        })
    }

    #[test]
    fn storage_joins_by_registered_type_on_placement_and_reload() {
        crate::glue::trains::test_server::isolated_assembly(
            "glue::states::tests::storage_joins_by_registered_type_on_placement_and_reload",
            || {
                let (server, mut world) = storage_rig();
                let row = [0, 1, 2, 3].map(|east| [east, 64, 0]);
                let column = [64, 65, 66, 67].map(|height| [0, height, 2]);
                let vaults = VAULTS.map(|name| super::id(server.state(name)).unwrap());
                let tanks = TANKS.map(|name| super::id(server.state(name)).unwrap());
                let blocks = row
                    .into_iter()
                    .zip(vaults)
                    .chain(column.into_iter().zip(tanks));
                for (pos, state) in blocks.clone() {
                    world.apply_block_change(0, pos, 0, state, false);
                    world.tick_vaults(0);
                }
                let check = |world: &create_engine::world::CreateWorld| {
                    for (index, controller) in [0, 1, 1, 3].into_iter().enumerate() {
                        assert_eq!(
                            world.dims[0].vaults.controller_of(row[index]),
                            Some(row[controller])
                        );
                        assert_eq!(
                            world.dims[0].tanks.controller(column[index]),
                            Some(column[controller])
                        );
                    }
                };
                check(&world);
                let saved_vaults = world.dims[0].vaults.column(0, 0);
                let saved_tanks = world.column_tanks(0, 0, 0);
                world.column_unloaded(0, 0, 0);
                world.column_loaded(0, 0, 0);
                world.dims[0].vaults.load(saved_vaults.into_iter());
                world.load_tanks(0, saved_tanks.into_iter());
                for (pos, state) in blocks {
                    world.block_loaded(0, pos, state);
                }
                check(&world);
                for (pos, state) in [(row[2], vaults[2]), (column[2], tanks[2])] {
                    world.apply_block_change(0, pos, state, 0, false);
                    world.apply_block_change(0, pos, 0, state, false);
                }
                world.tick_vaults(0);
                check(&world);
            },
        );
    }

    fn props(text: &str) -> Vec<(String, String)> {
        super::owned_props(text)
    }

    const CLUTCH: [&str; 4] = [
        "create:clutch[axis=x,powered=false]",
        "create:clutch[axis=x,powered=true]",
        "create:clutch[axis=z,powered=false]",
        "create:clutch[axis=z,powered=true]",
    ];

    fn ours() -> Vec<Vec<(String, String)>> {
        CLUTCH.iter().map(|t| props(t)).collect()
    }

    fn mapped(theirs: &[&str]) -> Result<Vec<u32>, String> {
        let ours = ours();
        let ours: Vec<&[(String, String)]> = ours.iter().map(Vec::as_slice).collect();
        let theirs: Vec<_> = theirs.iter().map(|t| props(t)).collect();
        map_alias(&theirs, &ours)
    }

    #[test]
    fn each_state_of_a_block_acting_as_create_s_reads_as_the_one_with_its_values() {
        // Their own property, in another order, is left out of the match.
        let theirs = [
            "mymod:clutch[copper=bare,powered=false,axis=x]",
            "mymod:clutch[copper=bare,powered=false,axis=z]",
            "mymod:clutch[copper=bare,powered=true,axis=x]",
            "mymod:clutch[copper=bare,powered=true,axis=z]",
            "mymod:clutch[copper=waxed,powered=false,axis=x]",
            "mymod:clutch[copper=waxed,powered=false,axis=z]",
            "mymod:clutch[copper=waxed,powered=true,axis=x]",
            "mymod:clutch[copper=waxed,powered=true,axis=z]",
        ];
        assert_eq!(mapped(&theirs), Ok(vec![0, 2, 1, 3, 0, 2, 1, 3]));
    }

    #[test]
    fn a_block_lacking_a_property_or_a_value_of_create_s_acts_as_nothing() {
        assert_eq!(
            mapped(&["mymod:clutch[axis=x]", "mymod:clutch[axis=z]"]),
            Err("it has no property `powered`".into())
        );
        // Create writes `axis=z`, which it couldn't take.
        assert_eq!(
            mapped(&[
                "mymod:clutch[axis=x,powered=false]",
                "mymod:clutch[axis=x,powered=true]"
            ]),
            Err("it has no state for Create's [axis=z,powered=false]".into())
        );
        // A value Create's block doesn't take: that state would read as nothing of Create's.
        assert_eq!(
            mapped(&[
                "mymod:clutch[axis=x,powered=false]",
                "mymod:clutch[axis=x,powered=true]",
                "mymod:clutch[axis=y,powered=false]",
                "mymod:clutch[axis=z,powered=false]",
                "mymod:clutch[axis=z,powered=true]",
            ]),
            Err("its state [axis=y,powered=false] is none of Create's".into())
        );
    }

    /// The alias tests' game: Create's clutch, a copper clutch acting as it with a property of
    /// its own, and a plain one lacking `powered`.
    const ALIAS_STATES: [(&str, u16); 14] = [
        (CLUTCH[0], 0),
        (CLUTCH[1], 1),
        (CLUTCH[2], 2),
        (CLUTCH[3], 3),
        ("mymod:copper_clutch[axis=x,copper=bare,powered=false]", 0),
        ("mymod:copper_clutch[axis=x,copper=bare,powered=true]", 1),
        ("mymod:copper_clutch[axis=x,copper=waxed,powered=false]", 2),
        ("mymod:copper_clutch[axis=x,copper=waxed,powered=true]", 3),
        ("mymod:copper_clutch[axis=z,copper=bare,powered=false]", 4),
        ("mymod:copper_clutch[axis=z,copper=bare,powered=true]", 5),
        ("mymod:copper_clutch[axis=z,copper=waxed,powered=false]", 6),
        ("mymod:copper_clutch[axis=z,copper=waxed,powered=true]", 7),
        ("mymod:plain_clutch[axis=x]", 0),
        ("mymod:plain_clutch[axis=z]", 1),
    ];

    fn acting_as_clutches(r: &mut dyn crate::platform::Registrar) {
        use super::{AliasRefusal, add_alias};
        use create_engine::Block;
        assert_eq!(add_alias(r, "mymod:copper_clutch", Block::Clutch), Ok(()));
        assert_eq!(add_alias(r, "mymod:plain_clutch", Block::Clutch), Ok(()));
        assert_eq!(
            add_alias(r, "mymod:copper_clutch", Block::Gearshift),
            Err(AliasRefusal::Already(Block::Clutch))
        );
    }

    #[test]
    fn a_block_acting_as_a_clutch_turns_as_one_and_stays_itself_when_create_writes_it() {
        use super::{aliased, any_alias, as_create, id};
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};
        use create_engine::Block;

        isolated_assembly(
            "glue::states::tests::a_block_acting_as_a_clutch_turns_as_one_and_stays_itself_when_create_writes_it",
            || {
                let (mut s, world) =
                    TestServer::with_extra_states(&[], &ALIAS_STATES, acting_as_clutches);
                with_test_world(world, || {
                    assert!(any_alias());
                    let copper = s.state("mymod:copper_clutch[axis=z,copper=waxed,powered=true]");
                    let create = s.state(CLUTCH[3]);
                    // An id of its own, which gives its state back, and Create's state's facts.
                    let (ours, theirs) = (id(create).unwrap(), id(copper).unwrap());
                    assert_ne!(ours, theirs);
                    assert_eq!(super::state(theirs), Some(copper));
                    let facts =
                        |id| with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten();
                    assert_eq!(facts(theirs), facts(ours));
                    assert_eq!(facts(theirs).map(|f| f.0), Some(Block::Clutch));
                    assert_eq!(aliased(copper), Some(Block::Clutch));
                    // A structure keeps it, as it keeps the states it numbers.
                    use crate::glue::contraptions::{num, unnum};
                    assert_eq!(unnum(num(copper)), Some(copper));
                    assert_eq!(aliased(create), None);
                    assert_eq!(as_create(copper), Some(create));
                    // Lacking `powered`, the plain clutch acts as nothing.
                    let plain = s.state("mymod:plain_clutch[axis=x]");
                    assert_eq!((id(plain), aliased(plain)), (None, None));

                    // Placed, Create's network has a clutch there.
                    let at = [0, 64, 0];
                    let bare = "mymod:copper_clutch[axis=x,copper=waxed,powered=false]";
                    let bare = s.state(bare);
                    assert!(s.level().set_state(at, bare, update_all()));
                    let engine = with_world(|w| w.state_at(0, at)).flatten();
                    assert_eq!(engine, id(bare));
                    let is_clutch = with_world(|w| w.is_transmission(engine.unwrap()));
                    assert_eq!(is_clutch, Some(true));

                    // Create's powered clutch written there keeps the copper clutch, waxed.
                    let powered = s.state(CLUTCH[1]);
                    assert!(s.level().set_state(at, powered, update_all()));
                    let want = "mymod:copper_clutch[axis=x,copper=waxed,powered=true]";
                    assert_eq!(s.blocks[&at], s.state(want));
                    // `replace_state` overwrites an alias with Create's own block (for tools like
                    // the schematicannon, worldshaper and symmetry wand).
                    assert!(s.level().replace_state(at, powered, update_all()));
                    assert_eq!(s.blocks[&at], powered);
                    // Put the copper clutch back, then another block written there replaces it.
                    assert!(s.level().set_state(at, bare, update_all()));
                    let shaft = s.state(crate::glue::trains::test_server::SHAFT_X);
                    assert!(s.level().set_state(at, shaft, update_all()));
                    assert_eq!(s.blocks[&at], shaft);
                    // Create's own clutch is written as it is.
                    let own = [1, 64, 0];
                    s.place(own, CLUTCH[0]);
                    assert!(s.level().set_state(own, powered, update_all()));
                    assert_eq!(s.blocks[&own], powered);
                });
            },
        );
    }

    /// A block's properties, each with its values.
    pub(in crate::glue) type Props = &'static [(&'static str, &'static [&'static str])];

    /// The kinetic machines a block may act as, with each one's properties and values.
    const MACHINES: [(create_engine::Block, &str, Props); 20] = [
        (
            create_engine::Block::SteamEngine,
            "steam_engine",
            &[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::SteamWhistle,
            "steam_whistle",
            &[
                ("facing", &["north", "south", "west", "east"]),
                ("powered", BOOL),
                ("size", &["medium", "small", "large"]),
                ("wall", BOOL),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::BlazeBurner,
            "blaze_burner",
            &[
                (
                    "blaze",
                    &["none", "smouldering", "fading", "kindled", "seething"],
                ),
                ("facing", &["north", "south", "west", "east"]),
            ],
        ),
        (
            create_engine::Block::ItemVault,
            "item_vault",
            &[
                ("axis", &["x", "z"]),
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("large", BOOL),
                ("open", BOOL),
            ],
        ),
        (
            create_engine::Block::FluidTank,
            "fluid_tank",
            &[
                ("bottom", BOOL),
                (
                    "shape",
                    &[
                        "window",
                        "plain",
                        "window_nw",
                        "window_sw",
                        "window_ne",
                        "window_se",
                    ],
                ),
                ("top", BOOL),
            ],
        ),
        (
            create_engine::Block::ChainConveyor,
            "chain_conveyor",
            &[("waterlogged", BOOL)],
        ),
        (
            create_engine::Block::DisplayBoard,
            "display_board",
            &[
                ("down", BOOL),
                ("facing", &["north", "south", "west", "east"]),
                ("up", BOOL),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::PortableFluidInterface,
            "portable_fluid_interface",
            &[("facing", &["down", "up", "north", "south", "west", "east"])],
        ),
        (
            create_engine::Block::PortableStorageInterface,
            "portable_storage_interface",
            &[("facing", &["down", "up", "north", "south", "west", "east"])],
        ),
        (
            create_engine::Block::Deployer,
            "deployer",
            &[
                ("axis_along_first", BOOL),
                ("facing", &["up", "down", "north", "south", "west", "east"]),
            ],
        ),
        (
            create_engine::Block::MechanicalSaw,
            "mechanical_saw",
            &[
                ("axis_along_first", BOOL),
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("flipped", BOOL),
            ],
        ),
        (
            create_engine::Block::MechanicalRoller,
            "mechanical_roller",
            &[
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::EncasedFan,
            "encased_fan",
            &[("facing", &["up", "down", "north", "south", "west", "east"])],
        ),
        (
            create_engine::Block::CrushingWheel,
            "crushing_wheel",
            &[("axis", &["x", "y", "z"]), ("waterlogged", BOOL)],
        ),
        (
            create_engine::Block::Belt,
            "belt",
            &[
                ("casing", BOOL),
                ("facing", &["north", "south", "west", "east"]),
                ("part", &["start", "middle", "end", "pulley"]),
                (
                    "slope",
                    &["horizontal", "upward", "downward", "vertical", "sideways"],
                ),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::MechanicalPress,
            "mechanical_press",
            &[("facing", &["north", "south", "west", "east"])],
        ),
        (
            create_engine::Block::MechanicalMixer,
            "mechanical_mixer",
            &[],
        ),
        (
            create_engine::Block::MechanicalDrill,
            "mechanical_drill",
            &[
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("waterlogged", &["false", "true"]),
            ],
        ),
        (
            create_engine::Block::MechanicalHarvester,
            "mechanical_harvester",
            &[
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", &["false", "true"]),
            ],
        ),
        (
            create_engine::Block::MechanicalPlough,
            "mechanical_plough",
            &[
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", &["false", "true"]),
            ],
        ),
    ];

    /// The fluid blocks a block may act as, with each one's properties and values.
    pub(in crate::glue) const FLUID_BLOCKS: [(create_engine::Block, &str, Props); 9] = [
        (
            create_engine::Block::HosePulley,
            "hose_pulley",
            &[("facing", &["north", "south", "west", "east"])],
        ),
        (create_engine::Block::Spout, "spout", &[]),
        (create_engine::Block::ItemDrain, "item_drain", &[]),
        (create_engine::Block::FluidPipe, "fluid_pipe", PIPE),
        (
            create_engine::Block::EncasedFluidPipe,
            "encased_fluid_pipe",
            ENCASED_PIPE,
        ),
        (
            create_engine::Block::GlassFluidPipe,
            "glass_fluid_pipe",
            &[
                ("alt", BOOL),
                ("axis", &["x", "y", "z"]),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::SmartFluidPipe,
            "smart_fluid_pipe",
            &[
                ("face", &["floor", "wall", "ceiling"]),
                ("facing", &["north", "south", "west", "east"]),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::MechanicalPump,
            "mechanical_pump",
            &[
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("waterlogged", BOOL),
            ],
        ),
        (
            create_engine::Block::FluidValve,
            "fluid_valve",
            &[
                ("axis_along_first", BOOL),
                ("enabled", BOOL),
                ("facing", &["up", "down", "north", "south", "west", "east"]),
                ("waterlogged", BOOL),
            ],
        ),
    ];
    const BOOL: &[&str] = &["false", "true"];
    /// A fluid pipe's properties.
    pub(in crate::glue) const PIPE: Props = &[
        ("down", BOOL),
        ("east", BOOL),
        ("north", BOOL),
        ("south", BOOL),
        ("up", BOOL),
        ("waterlogged", BOOL),
        ("west", BOOL),
    ];
    /// An encased fluid pipe's properties: a pipe's but `waterlogged`.
    pub(in crate::glue) const ENCASED_PIPE: Props = &[
        ("down", BOOL),
        ("east", BOOL),
        ("north", BOOL),
        ("south", BOOL),
        ("up", BOOL),
        ("west", BOOL),
    ];

    /// Every state of `name` with `props` (each value of each property), and `extra` given to
    /// each as a property of its own, as `(text, ordinal)`.
    pub(in crate::glue) fn every_state(
        name: &str,
        props: Props,
        extra: &[(&str, &str)],
    ) -> Vec<(&'static str, u16)> {
        let mut combos: Vec<Vec<(String, String)>> = vec![Vec::new()];
        let all: Vec<(String, Vec<String>)> = props
            .iter()
            .map(|(k, v)| ((*k).to_owned(), v.iter().map(|v| (*v).to_owned()).collect()))
            .chain(
                extra
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), vec![(*v).to_owned(), format!("{v}2")])),
            )
            .collect();
        for (key, values) in &all {
            combos = combos
                .into_iter()
                .flat_map(|c| {
                    values.iter().map(move |v| {
                        let mut c = c.clone();
                        c.push((key.clone(), v.clone()));
                        c
                    })
                })
                .collect();
        }
        combos
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let list: Vec<String> = c.iter().map(|(k, v)| format!("{k}={v}")).collect();
                let text = if list.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name}[{}]", list.join(","))
                };
                (&*Box::leak(text.into_boxed_str()), i as u16)
            })
            .collect()
    }

    fn acting_as_machines(r: &mut dyn crate::platform::Registrar) {
        use super::add_alias;
        for (block, name, _) in MACHINES {
            assert_eq!(add_alias(r, &format!("mymod:copper_{name}"), block), Ok(()));
        }
    }

    /// A machine acting as Create's needs Create's properties with all their values and no
    /// value Create's lacks: a harvester facing up or down, a drill that can't face up, a press
    /// without `facing` or a plough without `waterlogged` is refused, with the reason the world
    /// log gives. Placed, such a block doesn't act as Create's.
    #[test]
    fn a_machine_with_other_properties_than_create_s_is_refused() {
        use super::{aliased, id};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        let refusal = |create: &str, theirs: Props| {
            let (_, name, props_of) = MACHINES.iter().find(|(_, n, _)| *n == create).unwrap();
            let ours: Vec<_> = every_state(&format!("create:{name}"), props_of, &[])
                .iter()
                .map(|(t, _)| props(t))
                .collect();
            let ours: Vec<&[(String, String)]> = ours.iter().map(Vec::as_slice).collect();
            let theirs: Vec<_> = every_state("mymod:copper", theirs, &[])
                .iter()
                .map(|(t, _)| props(t))
                .collect();
            map_alias(&theirs, &ours).unwrap_err()
        };
        const SIX: &[&str] = &["up", "down", "north", "south", "west", "east"];
        const FOUR: &[&str] = &["north", "south", "west", "east"];
        const WET: &[&str] = &["false", "true"];
        assert_eq!(
            refusal(
                "mechanical_harvester",
                &[("facing", SIX), ("waterlogged", WET)]
            ),
            "its state [facing=up,waterlogged=false] is none of Create's"
        );
        assert_eq!(
            refusal(
                "mechanical_drill",
                &[("facing", FOUR), ("waterlogged", WET)]
            ),
            "it has no state for Create's [facing=up,waterlogged=false]"
        );
        assert_eq!(
            refusal("mechanical_press", &[]),
            "it has no property `facing`"
        );
        assert_eq!(
            refusal("mechanical_plough", &[("facing", FOUR)]),
            "it has no property `waterlogged`"
        );

        isolated_assembly(
            "glue::states::tests::a_machine_with_other_properties_than_create_s_is_refused",
            || {
                const SIX_WAYS: Props = &[("facing", SIX), ("waterlogged", WET)];
                let harvester = MACHINES
                    .iter()
                    .find(|(_, name, _)| *name == "mechanical_harvester")
                    .unwrap();
                let mut extra = every_state("create:mechanical_harvester", harvester.2, &[]);
                extra.extend(every_state(
                    "mymod:copper_mechanical_harvester",
                    SIX_WAYS,
                    &[],
                ));
                let (s, world) = TestServer::with_extra_states(&[], &extra, acting_as_machines);
                with_test_world(world, || {
                    let theirs =
                        s.state("mymod:copper_mechanical_harvester[facing=east,waterlogged=false]");
                    assert_eq!(aliased(theirs), None);
                    assert_eq!(id(theirs), None);
                });
            },
        );
    }

    #[test]
    fn a_block_acting_as_a_kinetic_machine_reads_as_it_and_stays_itself_when_create_writes_it() {
        reads_as_create_and_stays_itself(
            "glue::states::tests::a_block_acting_as_a_kinetic_machine_reads_as_it_and_stays_itself_when_create_writes_it",
            &MACHINES,
            acting_as_machines,
        );
    }

    #[test]
    fn a_fluid_alias_reads_as_create_and_stays_itself_when_create_writes_it() {
        reads_as_create_and_stays_itself(
            "glue::states::tests::a_fluid_alias_reads_as_create_and_stays_itself_when_create_writes_it",
            &FLUID_BLOCKS,
            acting_as_fluid_blocks,
        );
    }

    fn acting_as_fluid_blocks(r: &mut dyn crate::platform::Registrar) {
        for (block, name, _) in FLUID_BLOCKS {
            assert_eq!(
                super::add_alias(r, &format!("mymod:copper_{name}"), block),
                Ok(())
            );
        }
    }

    /// Each of `blocks`' copper forms, acting as it (`register`), with a property of its own:
    /// each of its states reads as Create's with the same values, and Create's writes over it
    /// keep it, but those that replace a block.
    fn reads_as_create_and_stays_itself(
        test: &str,
        blocks: &'static [(create_engine::Block, &str, Props)],
        register: fn(&mut dyn crate::platform::Registrar),
    ) {
        use super::{aliased, as_create, id};
        use crate::glue::server::update_all;
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::{with_test_world, with_world};

        isolated_assembly(test, || {
            let mut extra = Vec::new();
            for (_, name, props) in blocks {
                extra.extend(every_state(&format!("create:{name}"), props, &[]));
                extra.extend(every_state(
                    &format!("mymod:copper_{name}"),
                    props,
                    &[("finish", "bare")],
                ));
            }
            let (mut s, world) = TestServer::with_extra_states(&[], &extra, register);
            with_test_world(world, || {
                for (n, (block, name, props)) in blocks.iter().enumerate() {
                    let create_states = every_state(&format!("create:{name}"), props, &[]);
                    let alias_states = every_state(
                        &format!("mymod:copper_{name}"),
                        props,
                        &[("finish", "bare")],
                    );
                    for (text, _) in &alias_states {
                        let theirs = s.state(text);
                        assert_eq!(aliased(theirs), Some(*block), "{text}");
                        // Create's state with the same values of Create's properties.
                        let create = as_create(theirs).expect(text);
                        let facts =
                            |id| with_world(|w| w.table.get(id).map(|(b, i)| (b, *i))).flatten();
                        let (ours, other) = (id(create).unwrap(), id(theirs).unwrap());
                        assert_ne!(ours, other, "{text}");
                        assert_eq!(facts(other), facts(ours), "{text}");
                        assert_eq!(facts(other).map(|f| f.0), Some(*block), "{text}");
                    }
                    // Placed, Create's state written there keeps the block, as its own.
                    let at = [n as i32 * 2, 64, 0];
                    let (theirs, create) = (alias_states[0].0, create_states[0].0);
                    let (theirs, create) = (s.state(theirs), s.state(create));
                    assert!(s.level().set_state(at, theirs, update_all()));
                    // The engine holds what it holds for Create's own block: a state, if it keeps
                    // any for that block (it keeps none for the plough).
                    let engine_at = |p| with_world(|w| w.state_at(0, p)).flatten();
                    let first = [at[0], 64, 5];
                    assert!(s.level().set_state(first, create, update_all()));
                    let keeps = engine_at(first).is_some();
                    assert_eq!(engine_at(at), keeps.then(|| id(theirs)).flatten(), "{name}");
                    if keeps {
                        assert_eq!(engine_at(first), id(create));
                    }
                    // A state of Create's with other values of its properties (a block
                    // with one state has none): the block stays, with those values.
                    if create_states.len() > 1 {
                        let written = s.state(create_states[create_states.len() - 1].0);
                        assert!(s.level().set_state(at, written, update_all()));
                        // Its own block, with Create's values of Create's properties.
                        assert_eq!(aliased(s.blocks[&at]), Some(*block), "{name}");
                        assert_eq!(as_create(s.blocks[&at]), Some(written), "{name}");
                        // And over Create's own block, it is Create's as written.
                        let own = [at[0] + 1, 64, 0];
                        s.place(own, create_states[0].0);
                        assert!(s.level().set_state(own, written, update_all()));
                        assert_eq!(s.blocks[&own], written, "{name}");
                    }
                    // The tools that replace a block overwrite it with Create's own.
                    assert!(s.level().replace_state(at, create, update_all()));
                    assert_eq!(s.blocks[&at], create, "{name}");
                }
            });
        });
    }

    #[test]
    fn directional_placement_view_matches_nearest_and_horizontal() {
        use crate::platform::Direction;
        use crate::platform::world::snapshots::PlacementSource;
        use create_engine::kinetics::Dir;
        use create_engine::place::{horizontal_direction, ordered_by_nearest};

        let cases = [
            (Direction::Down, Dir::Down, Dir::North),
            (Direction::Up, Dir::Up, Dir::North),
            (Direction::North, Dir::North, Dir::North),
            (Direction::South, Dir::South, Dir::South),
            (Direction::West, Dir::West, Dir::West),
            (Direction::East, Dir::East, Dir::East),
        ];
        for (direction, want_nearest, want_horizontal) in cases {
            let (yaw, pitch, sneaking) = placement_view(PlacementSource::Directional { direction });
            assert!(!sneaking);
            assert_eq!(ordered_by_nearest(yaw, pitch)[0], want_nearest);
            assert_eq!(horizontal_direction(yaw), want_horizontal);
        }
        assert_eq!(
            placement_view(PlacementSource::Player {
                yaw: 45.0,
                pitch: -20.0,
                sneaking: true,
            }),
            (45.0, -20.0, true)
        );
    }

    #[test]
    fn partials_are_the_content_s_part_blocks_sorted() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/data/create/sunrise/block");
        let mut declared: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter_map(|n| Some(n.strip_suffix(".json")?.to_owned()))
            .filter(|n| n.starts_with("part_"))
            .collect();
        declared.sort();
        assert_eq!(
            PARTIALS,
            declared.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    #[test]
    fn splits_state_strings() {
        assert_eq!(split("create:shaft"), ("create:shaft", vec![]));
        assert_eq!(
            split("create:shaft[axis=y,waterlogged=false]"),
            (
                "create:shaft",
                vec![("axis", "y"), ("waterlogged", "false")]
            )
        );
    }

    fn refusals(r: &mut dyn crate::platform::Registrar) {
        use crate::api::blocks::{ActsAsError, acts_as};
        let kind = r
            .block_entity_type("mymod:shafts")
            .blocks(&["mymod:copper_shaft"])
            .build();
        let mut acts = |block: &str, create: &str| acts_as(r, block, &kind, create);
        let invalid = |block: &str| ActsAsError::InvalidId {
            block: block.into(),
        };
        assert_eq!(
            acts("Copper Shaft", "create:shaft"),
            Err(invalid("Copper Shaft"))
        );
        assert_eq!(
            acts("copper_shaft", "create:shaft"),
            Err(invalid("copper_shaft"))
        );
        assert_eq!(
            acts("minecraft:copper_shaft", "create:shaft"),
            Err(ActsAsError::ReservedNamespace {
                block: "minecraft:copper_shaft".into()
            })
        );
        for unknown in ["create:copper_shaft", "shaft", "mymod:shaft"] {
            assert_eq!(
                acts("mymod:copper_shaft", unknown),
                Err(ActsAsError::UnknownCreateBlock {
                    create_block: unknown.into()
                })
            );
        }
        assert_eq!(
            acts("mymod:copper_crafter", "create:mechanical_crafter"),
            Err(ActsAsError::Unsupported {
                create_block: "create:mechanical_crafter".into()
            })
        );
        // This game has Create's states but not its kinetic block entity type: a block may act
        // as each of these, so the type is what's missing.
        let named = FLUID_BLOCKS.map(|(_, name, _)| name);
        for name in ["shaft", "depot"]
            .into_iter()
            .chain(MACHINES.map(|(_, name, _)| name))
            .chain(named)
        {
            let create = format!("create:{name}");
            assert_eq!(
                acts("mymod:copper_block", &create),
                Err(ActsAsError::NoCreate),
                "{create}"
            );
        }

        // A block registered with its part, or one sharing its block entity type, can't act as
        // Create's: both would attach parts to the type.
        use crate::api::kinetics::{RegisterPartError, register_part};
        let motors = r
            .block_entity_type("mymod:motors")
            .blocks(&["mymod:motor", "mymod:motor_shaft"])
            .build();
        assert_eq!(register_part(r, "mymod:motor", &motors, |_| None), Ok(()));
        for block in ["mymod:motor", "mymod:motor_shaft"] {
            assert_eq!(
                acts_as(r, block, &motors, "create:shaft"),
                Err(ActsAsError::AlreadyRegistered {
                    block: block.into()
                })
            );
        }
        // Nor a machine over a belt or depot: Create's own blocks are its subsystems'.
        use crate::api::processing::{
            Process, ProcessingQuery, RegisterProcessingError, register_belt_processing,
        };
        fn pass(_: &mut ProcessingQuery<'_>) -> Process {
            Process::Pass
        }
        assert_eq!(register_belt_processing("mymod:shaft_press", pass), Ok(()));
        assert_eq!(
            acts_as(r, "mymod:shaft_press", &kind, "create:shaft"),
            Err(ActsAsError::AlreadyRegistered {
                block: "mymod:shaft_press".into()
            })
        );
        // Nor the other way round (as `acts_as` does in a game with Create's kinetic type).
        assert_eq!(
            super::add_alias(r, "mymod:copper_shaft", create_engine::Block::Shaft),
            Ok(())
        );
        assert_eq!(
            register_belt_processing("mymod:copper_shaft", pass),
            Err(RegisterProcessingError::ActsAsCreate {
                block: "mymod:copper_shaft".into()
            })
        );
        crate::glue::kinetics::attach_to_alias(r, &kind);
        for (block, kind) in [
            ("mymod:copper_shaft", &motors),
            ("mymod:copper_motor", &kind),
        ] {
            assert_eq!(
                register_part(r, block, kind, |_| None),
                Err(RegisterPartError::ActsAsCreate {
                    block: block.into()
                })
            );
        }
    }

    #[test]
    fn acts_as_refuses_bad_ids_and_blocks_no_block_can_act_as() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::states::tests::acts_as_refuses_bad_ids_and_blocks_no_block_can_act_as",
            || {
                let _ = TestServer::with_carts(&[], refusals);
            },
        );
    }

    fn refusals_with_kinetic_type(r: &mut dyn crate::platform::Registrar) {
        use crate::api::blocks::{ActsAsError, acts_as};
        use crate::api::kinetics::{RegisterPartError, register_part};

        // Register Create's kinetic block entity type, as in a real game.
        crate::glue::kinetics::register_kinetics(r);
        let own = crate::glue::kinetics::kind().expect("Kinetics sets its type");
        assert_eq!(
            acts_as(r, "mymod:copper_shaft", &own, "create:shaft"),
            Err(ActsAsError::AlreadyRegistered {
                block: "mymod:copper_shaft".into()
            })
        );
        assert_eq!(
            register_part(r, "mymod:motor", &own, |_| None),
            Err(RegisterPartError::ActsAsCreate {
                block: "mymod:motor".into()
            })
        );
        let copper = r
            .block_entity_type("mymod:copper")
            .blocks(&["mymod:copper_shaft"])
            .build();
        assert_eq!(
            acts_as(r, "mymod:copper_shaft", &copper, "create:shaft"),
            Ok(())
        );
    }

    #[test]
    fn acts_as_and_register_part_refuse_creates_kinetic_type() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        isolated_assembly(
            "glue::states::tests::acts_as_and_register_part_refuse_creates_kinetic_type",
            || {
                let _ = TestServer::with_carts(&[], refusals_with_kinetic_type);
            },
        );
    }

    #[test]
    fn acts_as_with_validates_options_and_resolves_replacements() {
        use crate::api::blocks::{ActsAsError, AliasOptions, acts_as_with};
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::glue::world::with_test_world;

        isolated_assembly(
            "glue::states::tests::acts_as_with_validates_options_and_resolves_replacements",
            || {
                let mut extra = every_state(
                    "create:andesite_encased_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[],
                );
                extra.extend(every_state(
                    "mymod:own_encased_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[("wood", "oak")],
                ));
                extra.extend(every_state(
                    "mymod:shared_encased_shaft",
                    &[("axis", &["x", "y", "z"])],
                    &[],
                ));
                extra.extend(every_state(
                    "mymod:wooden_shaft",
                    &[("axis", &["x", "y", "z"]), ("waterlogged", BOOL)],
                    &[("wood", "oak")],
                ));
                extra.push(("create:shaft[axis=x,waterlogged=false]", 0));
                let (mut s, world) = TestServer::with_extra_states(&[], &extra, |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    // The replacement's own mod declares it; the alias only names it.
                    let _ = r.block_key("mymod:wooden_shaft");
                    let shared = r
                        .block_entity_type("mymod:shared_encased")
                        .blocks(&["mymod:own_encased_shaft", "mymod:shared_encased_shaft"])
                        .build();
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:bad_rep_id",
                            &shared,
                            "create:andesite_encased_shaft",
                            AliasOptions::new().with_replacement("Not A Block"),
                        ),
                        Err(ActsAsError::InvalidId {
                            block: "Not A Block".into(),
                        })
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:bad_target",
                            &shared,
                            "create:gearbox",
                            AliasOptions::new().with_replacement("mymod:wooden_shaft"),
                        ),
                        Err(ActsAsError::UnsupportedReplacement {
                            create_block: "create:gearbox".into(),
                        })
                    );
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:own_encased_shaft",
                            &shared,
                            "create:andesite_encased_shaft",
                            AliasOptions::new()
                                .keep_own_renderer()
                                .with_replacement("mymod:wooden_shaft"),
                        ),
                        Ok(())
                    );
                    // A replacement of a mod that isn't installed is accepted at registration
                    // (its key isn't requested) and falls back to Create's block at open.
                    assert_eq!(
                        acts_as_with(
                            r,
                            "mymod:shared_encased_shaft",
                            &shared,
                            "create:andesite_encased_shaft",
                            AliasOptions::new().with_replacement("mymod:absent_shaft"),
                        ),
                        Ok(())
                    );
                });
                // The game refuses to start when a mod requests the key of a block nobody
                // registered (`mod create requested unknown block ...`): resolving with no
                // blocks known names every requested key, never the absent replacement.
                let requested = crate::platform::__private::resolve_block_keys(
                    std::iter::empty(),
                    |_| unreachable!(),
                )
                .unwrap_err();
                let requested_key = |id: &str| {
                    requested
                        .iter()
                        .any(|error| error.split_whitespace().last() == Some(id))
                };
                assert!(requested_key("mymod:own_encased_shaft"));
                assert!(!requested_key("mymod:absent_shaft"));
                assert_eq!(
                    crate::platform::prelude::KeysHost::block_key(&s, "mymod:absent_shaft"),
                    None
                );
                with_test_world(world, || {
                    let own = s.state("mymod:own_encased_shaft[axis=z,wood=oak2]");
                    let shared = s.state("mymod:shared_encased_shaft[axis=x]");
                    let stock = s.state("create:andesite_encased_shaft[axis=x]");
                    assert!(super::keeps_renderer(own));
                    assert!(!super::keeps_renderer(shared));
                    assert!(!super::keeps_renderer(stock));

                    let rep = super::replacement_state(&s, own, &[("axis", "z")]).unwrap();
                    assert_eq!(
                        rep,
                        s.state("mymod:wooden_shaft[axis=z,waterlogged=false,wood=oak2]")
                    );
                    assert_eq!(super::replacement_state(&s, shared, &[("axis", "x")]), None);

                    let pos = [0, 64, 0];
                    s.place(pos, "mymod:shared_encased_shaft[axis=x]");
                    assert!(crate::glue::transmission::wrench_used(
                        &mut s.level(),
                        pos,
                        create_engine::Block::AndesiteEncasedShaft,
                        create_engine::kinetics::Dir::North,
                        true,
                    ));
                    assert_eq!(
                        s.blocks[&pos],
                        s.state("create:shaft[axis=x,waterlogged=false]")
                    );
                });
            },
        );
    }
}
