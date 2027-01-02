//! Saved data accepted by Create's schematic processor and final safe block preparation.

use crate::glue::contraptions::controller::{CONTROLLER_DATA, printed_frequencies};
use crate::glue::decor::bracketed;
use crate::glue::decor::saved::{BRACKET, printed_bracket, shown_bracket};
use crate::glue::interaction::{addon_filters, addon_settings};
use crate::glue::items::filters;
use crate::glue::logistics::arms::{self, ARM_STATE, EJECTOR_STATE};
use crate::glue::names::Named as _;
use crate::glue::processing::persist::{self, INPUT};
use crate::glue::server::ServerLevel;
use crate::glue::sources::{handles, waterwheels};
use crate::glue::trains::saved::{
    curves_of, curves_to_nbt, list_far_copies, secondaries_of, secondary_to_nbt,
};
use crate::glue::trains::{points, tracks};
use crate::glue::{
    block_in_tag, copycat, display::clipboard, entity_data, kinetics, sequencer, states,
};
use crate::platform::{
    BlockKey, BlockState, Compound, Host, Identifier, ItemStack, LevelRef, NbtDataType, Tag, Text,
};
use create_engine::Block;
use create_engine::printed::{self, Turn};
use create_engine::schematic::{Mirror, Nbt, Packed, PaletteState, Rotation};
use create_engine::schematicannon::{Held, Like};
use create_engine::tank::{Bottle, Fluid};
use create_engine::trains::SignalState;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Access {
    Ordinary,
    GameMaster,
}

impl Access {
    pub(super) fn for_player(game_master: Option<bool>) -> Self {
        if game_master == Some(true) {
            Self::GameMaster
        } else {
            Self::Ordinary
        }
    }

    /// The type of a template's entity this access may print.
    pub(super) fn entities(self, host: &dyn Host, nbt: &mut Compound) -> Option<Identifier> {
        self.entity(nbt, &|id| {
            host.registry_entry("minecraft:entity_type", id.as_str())
                .map(|entry| entry.id)
        })
    }

    fn entity(
        self,
        nbt: &mut Compound,
        registered: &impl Fn(&Identifier) -> Option<Identifier>,
    ) -> Option<Identifier> {
        let Tag::String(id) = nbt.get(&"id".into())? else {
            return None;
        };
        let parsed = Identifier::parse(&id.to_string_lossy()).ok()?;
        // Printed from its sides and shown items alone, so anyone may; the game's registry does
        // not name a mod's own entities.
        if parsed.as_str() == create_engine::blueprint::ENTITY {
            return Some(parsed);
        }
        let kind = registered(&parsed)?;
        // For other namespaces the SDK lacks the type's custom-data permission
        // (sunrise-org/sunrise#6234).
        if self == Self::Ordinary
            && (kind.namespace() != "minecraft" || takes_operators_data(&kind))
        {
            return None;
        }
        nbt.insert("id".into(), Tag::String(kind.as_str().into()));
        // `EntityType.create`, which the template's entities are made with, reads none.
        nbt.remove(&"Passengers".into());
        Some(kind)
    }
}

/// Whether only an operator may say what an entity of type `kind` holds
/// (`EntityTypes.OP_ONLY_CUSTOM_DATA`): it may run commands, or set down a block that does.
fn takes_operators_data(kind: &Identifier) -> bool {
    kind.namespace() == "minecraft"
        && matches!(
            kind.path(),
            "falling_block" | "command_block_minecart" | "spawner_minecart"
        )
}

/// Whether `tag` has the data of such an entity somewhere.
fn holds_operators_entity(tag: &Tag) -> bool {
    match tag {
        Tag::List(l) => l.iter().any(holds_operators_entity),
        Tag::Compound(c) => {
            let id = match c.get(&"id".into()) {
                Some(Tag::String(id)) => Identifier::parse(&id.to_string_lossy()).ok(),
                _ => None,
            };
            id.is_some_and(|id| takes_operators_data(&id)) || c.values().any(holds_operators_entity)
        }
        _ => false,
    }
}

/// `BlockHelper.prepareBlockEntityData`: tagged blocks keep their saved fields; a copycat
/// exports only its material and the consumed item without its component patch.
/// Even game-master printing uses this final preparation.
pub(super) fn prepare_block(
    host: &dyn Host,
    block: BlockKey,
    kind: &str,
    data: Compound,
) -> Option<Compound> {
    let tagged = block_in_tag(host.tags(), block, "create:safe_nbt") == Some(true);
    // Create's own block, or another mod's block acting as it (an addon track material's).
    let own = || {
        Block::ALL
            .iter()
            .copied()
            .find(|b| states::key(*b) == block)
            .or_else(|| states::aliased_key(block))
    };
    let data = if tagged || own().is_some_and(has_settings) {
        data
    } else if let keys = addon_keys(&block.name(host))
        && !keys.is_empty()
    {
        addon_settings(&block.name(host), &keys, data)
    } else {
        copycat::schematic_safe_data(block, data)?
    };
    process(host, block, kind, data)
}

/// `NBTProcessors.process`: what a `block` set down with the saved `data` of its block entity of
/// type `kind` loads of it; None for nothing.
fn process(host: &dyn Host, block: BlockKey, kind: &str, data: Compound) -> Option<Compound> {
    let sign = block_in_tag(host.tags(), block, "minecraft:all_signs") == Some(true);
    process_block(kind, sign, data, |tag| match host.text_from_nbt(tag) {
        Ok(Some(text)) => has_click(&text),
        Ok(None) => false,
        Err(_) => true,
    })
}

/// [`process`] for a block a structure sets down. Create keeps [`does_operators_work`] too. A
/// lectern keeps any book: the check takes the stack for the book's pages and finds none.
pub(in crate::glue) fn process_landed(
    host: &dyn Host,
    block: BlockKey,
    kind: &str,
    data: Compound,
) -> Option<Compound> {
    if kind == "minecraft:lectern" {
        return Some(data);
    }
    if does_operators_work(kind, &data) {
        return None;
    }
    process(host, block, kind, data)
}

/// Whether a block entity of type `kind` with `data` places structures, or spawns what
/// [`takes_operators_data`]. Create keeps both.
fn does_operators_work(kind: &str, data: &Compound) -> bool {
    match kind {
        "minecraft:mob_spawner" => data.values().any(holds_operators_entity),
        // No structure takes one of these up, so only data somebody made has one.
        "minecraft:structure_block"
        | "minecraft:jigsaw"
        | "minecraft:test_block"
        | "minecraft:test_instance_block" => true,
        _ => false,
    }
}

/// The `keys` ([`addon_keys`]) of an addon's block named `name` in its block entity's `data`.
fn addon_settings(name: &str, keys: &[&str], mut data: Compound) -> Compound {
    data.retain(|key, _| keys.contains(&&*key.to_string_lossy()));
    tracks::trim_pick(&mut data);
    for key in addon_settings::data_keys(name) {
        if let Some(value) = data.remove(&key.into())
            && let Some(value) = addon_settings::numeric_int(&value)
            && let Some(spec) = addon_settings::spec_of_key(name, key)
        {
            data.insert(key.into(), Tag::Int(spec.clamp(value)));
        }
    }
    data
}

/// Whether a block's printed `data` says which track it picks.
pub(super) fn has_pick(data: &Compound) -> bool {
    data.contains_key(&tracks::PRINTED_PICK[0].into())
}

/// The keys a print gives an addon's block named `name`: those of the behaviours it has from
/// Create, its scroll values, its filter slot and its railway pick (`SmartBlockEntity.writeSafe`).
pub(super) fn addon_keys(name: &str) -> Vec<&'static str> {
    let mut keys = addon_settings::data_keys(name);
    if points::is_registered_id(name) {
        keys.extend(tracks::PRINTED_PICK);
    }
    if addon_filters::is_registered_id(name) {
        keys.extend(addon_filters::KEYS);
    }
    keys
}

/// The keys a `FilteringBehaviour` is saved under here, whichever block has it.
const FILTER_KEYS: [&str; 7] = [
    FILTER,
    "FilterAmount",
    "UpTo",
    SIDE_FILTERS,
    SUPPLY,
    HATCH_FILTER,
    SMART_PIPE,
];

/// The keys `block` saves its filter under, which every print keeps
/// (`FilteringBehaviour.isSafeNBT`).
fn filter_keys(block: Block) -> impl Iterator<Item = &'static str> {
    // A plain chute keeps them for older saves; Create's has no filter.
    let systems = crate::glue::SUBSYSTEMS
        .iter()
        .filter(move |_| block != Block::Chute);
    systems
        .flat_map(move |s| s.saved_keys(block))
        .copied()
        .filter(|k| FILTER_KEYS.contains(k))
}

/// The filters `block` has in `data`, each as a stack.
fn filters_in(host: &dyn Host, block: Block, data: &Compound) -> Vec<ItemStack> {
    let stack = |tag: &Tag| match tag {
        Tag::Compound(c) => ItemStack::from_nbt(host, c),
        Tag::String(id) => {
            let id = Identifier::parse(&id.to_string_lossy()).ok()?;
            Some(ItemStack::of(host.item_key(&id)?))
        }
        _ => None,
    };
    let mut found = Vec::new();
    for key in filter_keys(block) {
        let Some(tag) = data.get(&key.into()) else {
            continue;
        };
        match (key, tag) {
            (SIDE_FILTERS, _) => {
                let sides = list(Some(tag)).iter().filter_map(|t| compound(Some(t)));
                found.extend(sides.filter_map(|c| c.get(&FILTER.into())));
            }
            (SMART_PIPE, Tag::Compound(c)) => found.extend(c.get(&"Item".into())),
            _ => found.push(tag),
        }
    }
    found.into_iter().filter_map(stack).collect()
}

const OWNER: &str = "Owner";
const PLACARD: &str = "PlacardItem";
const CLIPBOARD: &str = "ClipboardItem";
const COPYCAT: &str = "CopycatItem";
const COPYCAT_MATERIAL: &str = "CopycatMaterial";
const CREATIVE_TANK: &str = "CreativeTank";
const FILTER: &str = "Filter";
const CONNECTIONS: &str = "Connections";
const SIDE_FILTERS: &str = "Filters";
const SUPPLY: &str = "Supply";
const HATCH_FILTER: &str = "HatchFilter";
const SMART_PIPE: &str = "SmartPipe";
const BRASS_TUNNEL: &str = "BrassTunnel";
const DEPLOYER: &str = "DeployerState";
const PANELS: &str = "GaugePanels";
const STOCK_LINK: &str = "StockLink";
const STOCK_TICKER: &str = "StockTicker";
const REQUESTER: &str = "Requester";
pub(super) const CHAINS: &str = "ChainConveyor";
const TANK: &str = "FluidTank";
const DISPLAY_LINK: &str = "DisplayLink";

/// The fields a print gives `block`, besides its filter ([`filter_keys`]) and the [`OWNER`] of one
/// tagged `create:safe_nbt`: what Create's `read` takes from a tagged block's saved elsewhere, and
/// what any other's `writeSafe` and its behaviours that are safe (`isSafeNBT`) write. A file may
/// hold any key, so nothing else of Create's is read: no structure a block held, no network's
/// state, and no `Transmit`, which a link at a new position doesn't take (`newPosition`).
pub(super) fn printed_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::CreativeMotor | Block::RotationSpeedController => &["ScrollValue"],
        Block::SequencedGearshift => &[
            "Instructions",
            "InstructionIndex",
            "InstructionDuration",
            "InstructionProgress",
            "Timer",
            "PrevPowered",
        ],
        Block::AndesiteFunnel | Block::AndesiteBeltFunnel => &["TransferCooldown"],
        Block::BrassFunnel | Block::BrassBeltFunnel => &["TransferCooldown"],
        Block::MechanicalRoller => &["ScrollValue"],
        Block::BrassTunnel => &[BRASS_TUNNEL],
        Block::Deployer => &[DEPLOYER],
        Block::StockpileSwitch => &["OnAboveAmount", "OffBelowAmount", "Inverted"],
        Block::FactoryGauge => &[PANELS],
        Block::Track => &[CONNECTIONS],
        Block::RedstoneLink => &["FrequencyFirst", "FrequencyLast"],
        Block::AnalogLever => &["State", "ChangeTimer"],
        Block::PulseRepeater | Block::PulseExtender | Block::PulseTimer => {
            &["State", "ScrollValue"]
        }
        Block::Placard => &[PLACARD],
        Block::Clipboard => &[CLIPBOARD],
        Block::CreativeFluidTank => &[CREATIVE_TANK],
        Block::MechanicalPiston
        | Block::StickyMechanicalPiston
        | Block::WindmillBearing
        | Block::MechanicalBearing
        | Block::ClockworkBearing
        | Block::RopePulley
        | Block::CartAssembler => &["ScrollOption"],
        Block::LinearChassis | Block::SecondaryLinearChassis | Block::RadialChassis => {
            &["ChassisRange"]
        }
        Block::CopycatPanel | Block::CopycatStep => &[COPYCAT, COPYCAT_MATERIAL],
        Block::SteamEngine => &["ScrollOption"],
        Block::MechanicalArm => &[ARM_STATE],
        Block::WeightedEjector => &[EJECTOR_STATE],
        Block::StockLink => &[STOCK_LINK],
        Block::StockTicker => &[STOCK_TICKER],
        Block::RedstoneRequester => &[REQUESTER],
        Block::ChainConveyor => &[CHAINS],
        Block::FluidTank => &[TANK],
        Block::DisplayLink => &[DISPLAY_LINK],
        Block::MechanicalCrafter => &[INPUT],
        Block::LecternController => &[CONTROLLER_DATA],
        b if bracketed(b) => &[BRACKET],
        b => entity_keys(b),
    }
}

/// The settings that are one number.
const NUMBERS: [&str; 14] = [
    "ScrollValue",
    "ScrollOption",
    "ChassisRange",
    "State",
    "ChangeTimer",
    "TransferCooldown",
    "OnAboveAmount",
    "OffBelowAmount",
    "Inverted",
    "InstructionIndex",
    "InstructionDuration",
    "InstructionProgress",
    "Timer",
    "PrevPowered",
];

/// Those of [`printed_keys`] in the block entity's data alone, not in Create's record of it.
fn entity_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::WaterWheel | Block::LargeWaterWheel => &[waterwheels::MATERIAL],
        Block::TrackStation | Block::TrackSignal | Block::TrackObserver => &tracks::PRINTED_PICK,
        b if create_engine::dye::is_valve_handle(b) => &[handles::SCROLL_VALUE],
        _ => &[],
    }
}

/// Leaves the settings alone in the fields of `block` that hold its contents or state too: what
/// its `writeSafe` writes.
fn trim(block: Block, data: &mut Compound) {
    data.retain(|key, tag| {
        !NUMBERS.contains(&&*key.to_string_lossy())
            || !matches!(tag, Tag::Compound(_) | Tag::List(_))
    });
    let mut keep = |key: &str, printed: &dyn Fn(&Compound) -> Compound| {
        if let Some(tag) = data.get_mut(&key.into()) {
            *tag = Tag::Compound(compound(Some(tag)).map(printed).unwrap_or_default());
        }
    };
    match block {
        Block::BrassTunnel => keep(BRASS_TUNNEL, &crate::glue::logistics::printed_tunnel),
        Block::Deployer => keep(
            DEPLOYER,
            &crate::glue::processing::persist::printed_deployer,
        ),
        Block::SmartFluidPipe => keep(SMART_PIPE, &crate::glue::fluids::saved::printed_pipe),
        Block::FactoryGauge => {
            if let Some(tag) = data.get_mut(&PANELS.into()) {
                *tag = Tag::List(crate::glue::stock::printed_panels(tag));
            }
        }
        // Its size `settle_groups` has used.
        Block::FluidTank => keep(TANK, &|saved| {
            let mut tank = crate::glue::fluids::saved::printed_tank(saved);
            tank.retain(|key, _| *key == "Window".into());
            tank
        }),
        Block::WeightedEjector => keep(EJECTOR_STATE, &arms::printed_ejector),
        Block::LecternController => {
            if let Some(tag) = data.get_mut(&CONTROLLER_DATA.into()) {
                *tag = printed_frequencies(tag);
            }
        }
        Block::TrackStation | Block::TrackSignal | Block::TrackObserver => {
            tracks::trim_pick(data);
        }
        _ => turn(block, data, Turn::default()),
    }
}

/// Leaves the settings alone, turned by `by`, in the fields of `block` that say a place or a way
/// (`TransformableBlockEntity.transform`).
fn turn(block: Block, data: &mut Compound, by: Turn) {
    let [key] = printed_keys(block) else {
        return;
    };
    let Some(tag) = data.get_mut(&(*key).into()) else {
        return;
    };
    let fields = compound(Some(tag));
    let kept = match block {
        Block::MechanicalArm => fields.map(|c| Tag::Compound(arms::printed_arm(c, by))),
        Block::DisplayLink => fields
            .and_then(|c| crate::glue::display::printed_link(c, by))
            .map(Tag::Compound),
        Block::MechanicalCrafter => fields.map(|c| {
            let mut input = persist::crafter_input(c);
            input.data.iter_mut().for_each(|o| *o = by.offset(*o));
            Tag::Compound(persist::crafter_input_tag(&input))
        }),
        Block::ChainConveyor => Some(crate::glue::packages::printed_chains(tag, by)),
        Block::StockLink | Block::StockTicker | Block::RedstoneRequester => {
            crate::glue::stock::printed_linked(tag)
        }
        Block::WaterWheel | Block::LargeWaterWheel => fields
            .and_then(waterwheels::printed_material)
            .map(Tag::Compound),
        b if bracketed(b) => fields
            .and_then(|c| printed_bracket(c, by))
            .map(|(c, _)| Tag::Compound(c)),
        _ => return,
    };
    match kept {
        Some(kept) => *tag = kept,
        None => _ = data.remove(&(*key).into()),
    }
}

/// The gauges a printed factory gauge costs, one for each panel
/// (`FactoryPanelBehaviour.getRequiredItems`; `FactoryPanelBlock`'s own are none).
pub(super) fn panels(data: &Compound) -> usize {
    let panels = data.get(&PANELS.into());
    panels.map_or(0, |p| crate::glue::stock::printed_panels(p).len())
}

/// What a client holds of the settings a schematic keeps for the `block` at `pos` (`write` with
/// `clientPacket`), and which way its pick points. None when they encode to more than `limit`
/// bytes.
pub(super) fn client_settings(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    limit: usize,
) -> Option<Compound> {
    let mut wanted = [&[OWNER], printed_keys(block)].concat();
    wanted.extend(filter_keys(block));
    let mut data = entity_data::read_keys(lv.level, pos, block, &wanted, limit)?;
    if block == Block::SequencedGearshift {
        data.extend(sequencer::written(lv.dim, pos));
    }
    let entity = lv.host.block_entity(lv.level, pos);
    if !entity_keys(block).is_empty()
        && let Some(own) = entity.and_then(|e| e.data(&*lv.host))
    {
        let kept = |key: &&'static str| Some(((*key).into(), own.get(&(*key).into())?.clone()));
        data.extend(entity_keys(block).iter().filter_map(kept));
        tracks::carry_pick(lv.dim, pos, &mut data);
    }
    trim(block, &mut data);
    if block == Block::Track {
        list_far_copies(lv.dim, pos, &mut data);
        let mut left = limit;
        if !data.values().all(|tag| entity_data::fits(tag, &mut left)) {
            return None;
        }
    }
    Some(data)
}

/// [`client_settings`] of an addon's block named `name`.
pub(super) fn addon_client_settings(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    name: &str,
    limit: usize,
) -> Option<Compound> {
    let keys = addon_keys(name);
    if keys.is_empty() {
        return Some(Compound::new());
    }
    let own = lv.host.block_entity(lv.level, pos)?.data(&*lv.host)?;
    let mut data = addon_settings(name, &keys, own);
    if points::is_registered_id(name) {
        tracks::carry_addon_pick(lv.dim, pos, &data.clone(), &mut data);
    }
    let mut left = limit;
    let fits = data.values().all(|tag| entity_data::fits(tag, &mut left));
    fits.then_some(data)
}

pub(super) fn has_settings(block: Block) -> bool {
    !printed_keys(block).is_empty() || filter_keys(block).next().is_some()
}

/// The stacks in Java's filters a print reads: the game takes up to 0.1 ms to bring one up to its
/// own, and a small file can hold tens of thousands. A block past them prints its filters as they were
/// saved.
pub(super) const MOST_READ: usize = 2048;

/// A template's `data` for a `block` of `state` printed at `pos`, as both the charge and the
/// print then read it: Java's keys as the port's; a copycat's material turned with the template
/// (`CopycatBlockEntity.transform`), and gone with its item when that doesn't give it (`read`). `read`
/// counts the print's stacks ([`MOST_READ`]).
pub(super) fn adopt(
    lv: &ServerLevel<'_>,
    block: Block,
    state: BlockState,
    pos: [i32; 3],
    (mirror, rotation): (Mirror, Rotation),
    data: &mut Nbt,
    read: &std::cell::Cell<usize>,
) {
    let host: &dyn Host = &*lv.host;
    if read.get() < MOST_READ {
        let saved = data.clone();
        let too_many = std::cell::Cell::new(false);
        create_engine::java_contents::filters(block, data, &|item, old| {
            if read.get() >= MOST_READ {
                too_many.set(true);
                return None;
            }
            read.set(read.get() + 1);
            java_item(host, item, old)
        });
        if too_many.get() {
            *data = saved;
        }
    }
    create_engine::schematic_java::adopt(block, data);
    if block == Block::Track {
        return turn_curves(pos, (mirror, rotation), data);
    }
    let by = Turn { mirror, rotation };
    if turns(block) {
        return changed(printed_keys(block), data, |own| turn(block, own, by));
    }
    if tracks::PRINTED_PICK == *printed_keys(block) {
        return turn_pick(by, data);
    }
    if block == Block::BrassTunnel {
        return open_sides(state, data);
    }
    if !matches!(block, Block::CopycatPanel | Block::CopycatStep) {
        return;
    }
    let host: &dyn Host = &*lv.host;
    adopt_material(host, (mirror, rotation), data, |stack, material| {
        copycat::gives(lv, pos, state, stack, material)
    });
}

/// The port's keys for all Java Create saved of `block` in `tag`, its contents too, with the rest of
/// it. None where it has none.
pub(in crate::glue) fn from_java(
    host: &dyn Host,
    block: Block,
    tag: &Compound,
) -> Option<Compound> {
    let up = |item, old| java_item(host, item, old);
    let flying = (block == Block::Schematicannon).then(|| in_flight(host, tag));
    ported(block, flying.as_ref().unwrap_or(tag), |data| {
        create_engine::java_contents::read(block, data, &up)
    })
}

/// A stack Create for Java saved outside its blocks' own data. None of an item this game doesn't
/// have.
pub(in crate::glue) fn stack_from_java(host: &dyn Host, stack: &Nbt) -> Option<ItemStack> {
    let up = |item, old| java_item(host, item, old);
    let read = create_engine::java_contents::stack(stack, &up)?;
    let Tag::Compound(read) = super::body::to_game(&read) else {
        return None;
    };
    ItemStack::from_nbt(host, &read)
}

/// The block state Create for Java saved as `state`, by the game before components if `old`; its
/// name where this game has no such block.
pub(in crate::glue) fn state_from_java(
    host: &dyn Host,
    state: &Nbt,
    old: bool,
) -> Result<BlockState, String> {
    let name = |s: &Nbt| s.get("Name").and_then(Nbt::text).unwrap_or("").to_owned();
    let Tag::Compound(saved) = super::body::to_game(state) else {
        return Err(name(state));
    };
    let version = java_version(old);
    let new = upgraded(host, NbtDataType::BlockState, Some(version), &saved);
    let new = super::body::to_engine(&Tag::Compound(new));
    PaletteState::saved(&new)
        .filter(|state| host.block_state_id(state.name()).is_some())
        .and_then(|state| super::resolve_state(host, state.name(), state.properties()))
        .ok_or_else(|| name(state))
}

/// The data of a block entity that is none of Create's, by the game before components if `old`.
/// The stacks in its slots are not in it.
pub(in crate::glue) fn entity_from_java(host: &dyn Host, data: &Nbt, old: bool) -> Compound {
    let Tag::Compound(data) = super::body::to_game(data) else {
        return Compound::new();
    };
    let version = java_version(old);
    let mut data = upgraded(host, NbtDataType::BlockEntity, Some(version), &data);
    if let Some(Tag::Compound(all)) = data.get_mut(&"components".into()) {
        all.retain(|key, _| known(host, &key.to_string_lossy()));
    }
    data
}

/// A cannon's data with the blocks it has in flight as this game has them. One it doesn't have
/// is left out, so that its item comes back.
fn in_flight(host: &dyn Host, tag: &Compound) -> Compound {
    let mut tag = tag.clone();
    if let Some(Tag::List(flying)) = tag.get_mut(&"FlyingBlocks".into()) {
        for shot in flying {
            let Tag::Compound(shot) = shot else { continue };
            let key = "BlockState".into();
            let Some(Tag::Compound(state)) = shot.remove(&key) else {
                continue;
            };
            let state = upgraded(host, NbtDataType::BlockState, Some(JAVA), &state);
            let state = super::body::to_engine(&Tag::Compound(state));
            if let Some(state) = PaletteState::saved(&state)
                && host.block_state_id(state.name()).is_some()
                && let Some(state) = super::resolve_state(host, state.name(), state.properties())
                && let Some(text) = host.block_state_string(state)
            {
                shot.insert(key, Tag::String(text.as_str().into()));
            }
        }
    }
    tag
}

/// `stack` with what Create for Java kept in its components where the port keeps it. None where it
/// kept nothing there that the port reads.
pub(in crate::glue) fn carried(host: &dyn Host, stack: &ItemStack) -> Option<ItemStack> {
    let components = stack.components()?.as_nbt();
    if !holds_components(components) {
        return None;
    }
    let up = |item, old| java_item(host, item, old);
    let components = super::body::to_engine(&Tag::Compound(components.clone()));
    let read = create_engine::java_contents::carried(&components, &up)?;
    let Tag::Compound(read) = super::body::to_game(&read) else {
        return None;
    };
    let mut stack = stack.clone();
    stack.set_components(read).ok()?;
    Some(stack)
}

/// Whether a stack in a container saved as `data` has what Create for Java kept in its components.
pub(in crate::glue) fn holds_carried(data: &Compound) -> bool {
    match (data.get(&"Items".into()), data.get(&"item".into())) {
        (Some(Tag::List(all)), _) => all.iter().any(stack_holds),
        (_, Some(one)) => stack_holds(one),
        _ => false,
    }
}

fn stack_holds(e: &Tag) -> bool {
    let Tag::Compound(e) = e else { return false };
    let stack = match e.get(&"item".into()) {
        Some(Tag::Compound(stack)) => stack,
        _ => e,
    };
    matches!(stack.get(&"components".into()), Some(Tag::Compound(c)) if holds_components(c))
}

fn holds_components(components: &Compound) -> bool {
    components.iter().any(|(key, value)| {
        let key = key.to_string_lossy();
        let held = create_engine::java_contents::HOLDS.contains(&&*key);
        key.starts_with("create:") && key != create_engine::mounted::DATA_KEY
            || held && matches!(value, Tag::List(list) if list.iter().any(stack_holds))
    })
}

/// The logistics networks Create for Java saved for the world, as the port saves them.
pub(in crate::glue) fn javas_networks(host: &dyn Host, data: &Compound) -> Option<Compound> {
    let up = |item, old| java_item(host, item, old);
    let data = super::body::to_engine(&Tag::Compound(data.clone()));
    match super::body::to_game(&create_engine::java_contents::networks(&data, &up)) {
        Tag::Compound(networks) => Some(networks),
        _ => None,
    }
}

/// A postbox's buffer in Create for Java's railway file, as the port saves one.
pub(in crate::glue) fn javas_buffer(host: &dyn Host, buffer: &Tag) -> Tag {
    let up = |item, old| java_item(host, item, old);
    let buffer = super::body::to_engine(buffer);
    super::body::to_game(&create_engine::java_contents::offline_buffer(&buffer, &up))
}

/// Whether [`from_java`] reads more in `tag` than [`settings_from_java`], or stacks to bring up to
/// this game's.
pub(in crate::glue) fn holds_javas(block: Block, tag: &Compound) -> bool {
    let asked = std::cell::Cell::new(false);
    let up = |item, _| {
        asked.set(true);
        Some(item)
    };
    let all = ported(block, tag, |data| {
        create_engine::java_contents::read(block, data, &up)
    });
    asked.get() || all != settings_from_java(block, tag)
}

/// [`from_java`] without what the block held.
pub(in crate::glue) fn settings_from_java(block: Block, tag: &Compound) -> Option<Compound> {
    ported(block, tag, |data| {
        create_engine::schematic_java::adopt(block, data)
    })
}

/// Nothing is turned: Create leaves the curves of a structure block's file so too.
fn ported(block: Block, tag: &Compound, read: impl FnOnce(&mut Nbt)) -> Option<Compound> {
    let saved = super::body::to_engine(&Tag::Compound(tag.clone()));
    let mut data = saved.clone();
    read(&mut data);
    if matches!(block, Block::CopycatPanel | Block::CopycatStep)
        && let Some(material) = data.get("Material").and_then(PaletteState::saved)
        && let Nbt::Compound(c) = &mut data
    {
        c.insert(COPYCAT_MATERIAL.into(), Nbt::String(material.text()));
    }
    match (data != saved).then(|| super::body::to_game(&data))? {
        Tag::Compound(own) => Some(own),
        _ => None,
    }
}

/// A template's data for a `block` as its ghost shows it, turned with the template: [`adopt`]
/// without a level to ask. What a copycat is made of is taken at its word.
pub(super) fn shown(
    host: &dyn Host,
    level: LevelRef,
    block: Block,
    (mirror, rotation): (Mirror, Rotation),
    mut data: Nbt,
) -> Compound {
    create_engine::schematic_java::adopt(block, &mut data);
    if turns(block) {
        let by = Turn { mirror, rotation };
        changed(printed_keys(block), &mut data, |own| turn(block, own, by));
    } else if matches!(block, Block::CopycatPanel | Block::CopycatStep) {
        adopt_material(host, (mirror, rotation), &mut data, |_, _| true);
    } else if block == Block::Track {
        turn_curves([0; 3], (mirror, rotation), &mut data);
    } else if tracks::PRINTED_PICK == *printed_keys(block) {
        turn_pick(Turn { mirror, rotation }, &mut data);
    }
    let Tag::Compound(mut own) = super::body::to_game(&data) else {
        return Compound::new();
    };
    if let Some(Tag::Compound(bracket)) = own.get(&BRACKET.into()) {
        let shown = shown_bracket(bracket);
        own.insert(crate::glue::decor::BRACKET.into(), shown);
    }
    if block == Block::Track
        && let Some(curves) = own.remove(&CONNECTIONS.into())
    {
        own.insert(tracks::CURVES.into(), curves);
    }
    if block == Block::TrackSignal {
        show_light(&mut own);
    }
    if matches!(block, Block::CopycatPanel | Block::CopycatStep) {
        let material = match own.get(&COPYCAT_MATERIAL.into()) {
            Some(Tag::String(text)) => text.to_string_lossy().to_string(),
            _ => String::new(),
        };
        own.extend(copycat::shown_material(host, level, &material));
    }
    own
}

/// A signal's light as it was saved, by Create for Java as the name of its state. A ghost is drawn
/// once and kept: an invalid signal, which blinks, stays dark.
fn show_light(own: &mut Compound) {
    let red = match (own.get(&"State".into()), own.get(&tracks::LIGHT.into())) {
        (Some(Tag::String(name)), _) => {
            SignalState::named(&name.to_string_lossy()) == SignalState::Red
        }
        (_, Some(Tag::Byte(light))) => *light as u8 == create_engine::trains::LIGHT_RED,
        _ => return,
    };
    let light = if red {
        create_engine::trains::LIGHT_RED
    } else {
        create_engine::trains::LIGHT_DARK
    };
    own.insert(tracks::LIGHT.into(), Tag::Byte(light as i8));
}

fn adopt_material(
    host: &dyn Host,
    (mirror, rotation): (Mirror, Rotation),
    data: &mut Nbt,
    gives: impl Fn(&ItemStack, BlockState) -> bool,
) {
    let read = || {
        let saved = data
            .get(COPYCAT_MATERIAL)
            .or_else(|| data.get("Material"))?;
        let turned = PaletteState::saved(saved)?.transformed(mirror, rotation);
        let (name, props) = turned.into_parts();
        let material = super::resolve_state(host, &name, &props)?;
        let Tag::Compound(mut item) = super::body::to_game(data.get(COPYCAT)?) else {
            return None;
        };
        item.remove(&"components".into());
        let stack = ItemStack::from_nbt(host, &item)?;
        gives(&stack, material).then_some(())?;
        let text = Nbt::String(host.block_state_string(material)?);
        Some((super::body::to_engine(&Tag::Compound(item)), text))
    };
    let read = read();
    let Nbt::Compound(c) = data else { return };
    c.remove(COPYCAT);
    c.remove(COPYCAT_MATERIAL);
    if let Some((item, material)) = read {
        c.insert(COPYCAT.into(), item);
        c.insert(COPYCAT_MATERIAL.into(), material);
    }
}

/// Whether [`turn`] has something to do for `block`.
fn turns(block: Block) -> bool {
    let own = [
        Block::MechanicalArm,
        Block::DisplayLink,
        Block::MechanicalCrafter,
        Block::ChainConveyor,
    ];
    own.contains(&block) || bracketed(block)
}

/// Hands the `keys` a template's `data` has to `change`, and puts back what it makes of them.
fn changed(keys: &[&str], data: &mut Nbt, change: impl FnOnce(&mut Compound)) {
    let Nbt::Compound(c) = data else { return };
    let own = |key: &&str| Some(((*key).into(), super::body::to_game(&c.remove(*key)?)));
    let mut own: Compound = keys.iter().filter_map(own).collect();
    change(&mut own);
    if let Nbt::Compound(own) = super::body::to_engine(&Tag::Compound(own)) {
        c.extend(own);
    }
}

/// The railway pick in a template's `data`, turned with it.
pub(super) fn turn_pick(by: Turn, data: &mut Nbt) {
    changed(&tracks::PRINTED_PICK, data, |own| {
        tracks::print_pick(own, by);
    });
}

/// What the mechanical crafters and fluid tanks (creative ones too) of a print, `blocks` by where the file has each
/// and where it is once turned, say of one another: [`printed::crafter_groups`], which are turned
/// already, and [`printed::tank_windows`], of the file's corners.
pub(super) fn settle_groups(blocks: Vec<([[i32; 3]; 2], Block, &mut Nbt)>) {
    let (mut crafters, mut tanks) = (BTreeMap::new(), BTreeMap::new());
    let own = |data: &Nbt, key: &str| match super::body::to_game(data.get(key)?) {
        Tag::Compound(c) => Some(c),
        _ => None,
    };
    for ([pos, at], block, data) in &blocks {
        match block {
            Block::MechanicalCrafter => {
                let input = own(data, INPUT).map(|c| persist::crafter_input(&c));
                crafters.extend(input.map(|i| (*at, i)));
            }
            Block::FluidTank => {
                let part = own(data, TANK).map(|c| crate::glue::fluids::saved::printed_tank(&c));
                let part = part.map(|c| crate::glue::fluids::saved::tank_window(&c));
                tanks.insert(*pos, part.unwrap_or((true, None)));
            }
            Block::CreativeFluidTank => {
                let part = own(data, CREATIVE_TANK);
                let part = part.map(|c| crate::glue::fluids::saved::creative_window(&c));
                tanks.insert(*pos, part.unwrap_or((true, None)));
            }
            _ => {}
        }
    }
    printed::crafter_groups(&mut crafters);
    printed::tank_windows(&mut tanks);
    for ([pos, at], block, data) in blocks {
        let Nbt::Compound(data) = data else { continue };
        let window = tanks.get(&pos).map(|(window, _)| *window);
        let window = window.map(|w| ("Window", Tag::Byte(i8::from(w))));
        let (key, tag) = match block {
            Block::MechanicalCrafter => {
                let input = crafters.get(&at).map(persist::crafter_input_tag);
                (INPUT, input.map(Tag::Compound))
            }
            // Beside what else each block has: the creative one its fluid, the other its contents,
            // which only a tagged one prints.
            _ => {
                let key = if block == Block::FluidTank {
                    TANK
                } else {
                    CREATIVE_TANK
                };
                if let Some(Nbt::Compound(own)) = data.get_mut(key)
                    && let Some((name, window)) = &window
                {
                    let window = super::body::to_engine(window);
                    if let Some(Nbt::Compound(led)) = own.get_mut("Contents") {
                        led.insert((*name).into(), window.clone());
                    }
                    own.insert((*name).into(), window);
                    continue;
                }
                (key, window.map(|w| Tag::compound([w])))
            }
        };
        if let Some(tag) = tag {
            data.insert(key.into(), super::body::to_engine(&tag));
        }
    }
}

/// `SidedFilteringBehaviour.read`: the filters of a tunnel's open sides, one to a side.
fn open_sides(state: BlockState, data: &mut Nbt) {
    let info = states::id(state)
        .and_then(|id| crate::glue::world::with_world(|w| w.table.get(id).map(|(_, i)| *i))?);
    let open = info
        .and_then(|i| Some(create_engine::tunnel::sides(i.axis?, i.tunnel?)))
        .unwrap_or_default();
    let Nbt::Compound(c) = data else { return };
    if let Some(Nbt::List(filters)) = c.get_mut(SIDE_FILTERS) {
        let mut seen = Vec::new();
        filters.retain(|f| {
            let Some(Nbt::Int(side)) = f.get("Side") else {
                return false;
            };
            let mine = open.iter().any(|d| d.index() == *side) && !seen.contains(side);
            seen.push(*side);
            mine
        });
    }
}

/// `TrackBlockEntity.transform` as a print loads: the curves a track printed at `pos` holds, drawn
/// from it or from their other end, there and turned with the template. One that no player could
/// lay is left out: its tracks would be counted, and dropped, by its length.
fn turn_curves(pos: [i32; 3], (mirror, rotation): (Mirror, Rotation), data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    let Some(list) = c.get(CONNECTIONS) else {
        return;
    };
    let list = super::body::to_game(list);
    let turned =
        |s: create_engine::track_curves::Saved| s.read_at(pos).transformed(mirror, rotation);
    let laid = |s: &create_engine::track_curves::Saved| s.can_be_laid();
    // Asked of the curve on the print's grid, which can part two lines that met nearby.
    let curves = curves_of(Some(&list)).into_iter().map(turned);
    let curves: Vec<_> = curves.filter(laid).collect();
    let Tag::List(mut out) = curves_to_nbt(&curves) else {
        return;
    };
    let copies = secondaries_of(Some(&list)).into_iter().map(turned);
    let copies = copies.filter(laid);
    out.extend(copies.map(|s| secondary_to_nbt(&s.secondary())));
    c.insert(CONNECTIONS.into(), super::body::to_engine(&Tag::List(out)));
}

/// Takes the names of fluids the game doesn't have out of `tag`, however deep.
fn drop_unknown_fluids(tag: &mut Tag, known: &impl Fn(&str) -> bool) {
    match tag {
        Tag::Compound(c) => {
            c.retain(|key, value| match value {
                Tag::String(name) if *key == "FluidName".into() => {
                    fluid_exists(&name.to_string_lossy(), known)
                }
                _ => true,
            });
            for key in c.keys().cloned().collect::<Vec<_>>() {
                if let Some(inner) = c.get_mut(&key) {
                    drop_unknown_fluids(inner, known);
                }
            }
        }
        Tag::List(list) => list.iter_mut().for_each(|t| drop_unknown_fluids(t, known)),
        _ => {}
    }
}

/// Leaves in `data` what a print gives a Create block, its [`OWNER`] when it is `tagged`
/// `create:safe_nbt`; one of another mod's acting as it (`alias`) that the mod tags keeps that
/// mod's own keys too. Create's own block that a data pack tags keeps all of it
/// (`BlockHelper.prepareBlockEntityData`: `saveWithFullMetadata`), but what a copy doesn't have
/// either. `fluid` says whether the game has a fluid id.
pub(super) fn keep_printed(
    block: Block,
    (tagged, alias): (bool, bool),
    data: &mut Compound,
    fluid: impl Fn(&str) -> bool,
) {
    if tagged && !alias && !block.has_safe_nbt() {
        data.retain(|key, _| !kinetics::network_key(&key.to_string_lossy()));
        entity_data::strip_copy(block, data);
        if block == Block::Track {
            data.retain(|key, _| !key.to_string_lossy().starts_with("Bound"));
        }
        // These have contents besides their settings.
        if !matches!(
            block,
            Block::BrassTunnel
                | Block::Deployer
                | Block::SmartFluidPipe
                | Block::FluidTank
                | Block::WeightedEjector
        ) {
            trim(block, data);
        }
        if let Some(Tag::Compound(tank)) = data.get_mut(&TANK.into()) {
            crate::glue::fluids::saved::alone(tank);
        }
        let mut all = Tag::Compound(std::mem::take(data));
        drop_unknown_fluids(&mut all, &fluid);
        if let Tag::Compound(all) = all {
            *data = all;
        }
        return;
    }
    data.retain(|key, _| {
        let key = &*key.to_string_lossy();
        (tagged && key == OWNER)
            || printed_keys(block).contains(&key)
            || filter_keys(block).any(|k| k == key)
            || (tagged
                && alias
                && !entity_data::owned_key(block, key)
                && !kinetics::network_key(key))
    });
    trim(block, data);
    if block == Block::Clipboard {
        let item = clipboard::printed(data.get(&CLIPBOARD.into()));
        data.insert(CLIPBOARD.into(), item);
    }
    // Its blocks form the tank again as they are placed.
    if let Some(Tag::Compound(tank)) = data.get_mut(&CREATIVE_TANK.into()) {
        tank.retain(|key, value| match value {
            Tag::String(name) if *key == "FluidName".into() => {
                fluid_exists(&name.to_string_lossy(), &fluid)
            }
            Tag::Byte(_) => *key == "Window".into(),
            _ => false,
        });
    }
}

/// Whether a file names a fluid ([`Fluid::key`]) of the port's or the game's (which has no milk),
/// as every name met is kept until the game closes; one over 1 KiB is refused.
fn fluid_exists(key: &str, registered: impl Fn(&str) -> bool) -> bool {
    let base = key.split(['|', '#']).next().unwrap_or_default();
    key.len() <= 1024
        && (Bottle::of_item(base).is_some()
            || Fluid::ALL.iter().any(|f| f.id() == base)
            || registered(base))
}

/// What `data` puts in a printed `block` and gives back when it goes: `PlacardBlock`'s,
/// `CopycatBlockEntity`'s, `BracketedBlockEntityBehaviour`'s and `FilteringBehaviour`'s `getRequiredItems`, the same filter on two
/// sides as two of it.
pub(super) fn held(host: &dyn Host, block: Block, data: &Compound) -> Vec<Held> {
    let mut all = filter_items(host, filters_in(host, block, data));
    all.extend(held_item(host, block, data));
    all
}

/// [`held`] of an addon's block named `name`: the filter item in its slot.
pub(super) fn addon_held(host: &dyn Host, name: &str, data: &Compound) -> Vec<Held> {
    if !addon_filters::is_registered_id(name) {
        return Vec::new();
    }
    let filter = compound(data.get(&addon_filters::FILTER_KEY.into()));
    filter_items(host, filter.and_then(|f| ItemStack::from_nbt(host, f)))
}

/// The filter items of `filters` (`FilteringBehaviour.getRequiredItems`).
fn filter_items(host: &dyn Host, filters: impl IntoIterator<Item = ItemStack>) -> Vec<Held> {
    let mut all: Vec<Held> = Vec::new();
    for f in filters {
        let f = filters::filter_of(host, &f);
        let Some(stack) = filters::filter_stack(host, &f).filter(|_| f.is_filter_item()) else {
            continue;
        };
        let name = stack.item().name(host);
        if let Some(same) = all
            .iter_mut()
            .find(|h| h.item == name && pays(host, &h.like)(&stack))
        {
            same.count += stack.count();
        } else if let Some(saved) = stack.to_nbt(host) {
            all.push(Held {
                item: name,
                count: stack.count(),
                like: Like::Partial(Packed::new(&super::body::to_engine(&Tag::Compound(saved)))),
            });
        }
    }
    all
}

fn held_item(host: &dyn Host, block: Block, data: &Compound) -> Option<Held> {
    let stack = |key: &str| ItemStack::from_nbt(host, compound(data.get(&key.into()))?);
    let nbt = |s: &ItemStack| {
        Some(Packed::new(&super::body::to_engine(&Tag::Compound(
            s.to_nbt(host)?,
        ))))
    };
    let (stack, like) = match block {
        Block::Placard => {
            let s = stack(PLACARD)?;
            let like = Like::Exact(nbt(&s)?);
            (s, like)
        }
        b if bracketed(b) => {
            let saved = compound(data.get(&BRACKET.into()))?;
            let (_, item) = printed_bracket(saved, Turn::default())?;
            return Some(Held::any(&item, 1));
        }
        Block::CopycatPanel | Block::CopycatStep => {
            let mut item = compound(data.get(&COPYCAT.into()))?.clone();
            item.remove(&"components".into());
            (ItemStack::from_nbt(host, &item)?, Like::Item)
        }
        _ => return None,
    };
    Some(Held {
        item: stack.item().name(host),
        count: stack.count(),
        like,
    })
}

/// A banner's or clipboard's `data` from a file of `version` as its block has it here, so it costs
/// what is printed: brought up to this game's, without components this game doesn't know. Whether
/// it is a banner whose tooltip an older file hid, too.
pub(super) fn own_data(
    host: &dyn Host,
    clipboard: bool,
    version: Option<i32>,
    data: &Nbt,
) -> Option<(Nbt, bool)> {
    let Tag::Compound(mut data) = super::body::to_game(data) else {
        return None;
    };
    if clipboard {
        let own = data.get_mut(&CLIPBOARD.into())?;
        let Tag::Compound(stack) = own else {
            return None;
        };
        stack.insert("id".into(), Tag::String("create:clipboard".into()));
        let name = |c: &Compound| {
            compound(c.get(&"components".into()))?
                .get(&NAME.into())
                .cloned()
        };
        let old = name(stack);
        *stack = upgraded(host, NbtDataType::ItemStack, version, stack);
        let new = name(stack);
        if let Some(Tag::Compound(all)) = stack.get_mut(&"components".into()) {
            all.retain(|key, _| known(host, &key.to_string_lossy()));
            if let Some(text) = text(host, new, old) {
                all.insert(NAME.into(), text);
            }
        }
        return Some((super::body::to_engine(&Tag::Compound(data)), false));
    }
    data.insert("id".into(), Tag::String("minecraft:banner".into()));
    let hidden = compound(data.get(&"components".into()))
        .is_some_and(|c| c.contains_key(&"minecraft:hide_additional_tooltip".into()));
    let old = data.get(&"CustomName".into()).cloned();
    data = upgraded(host, NbtDataType::BlockEntity, version, &data);
    if let Some(Tag::Compound(all)) = data.get_mut(&"components".into()) {
        all.retain(|key, _| known(host, &key.to_string_lossy()));
        // The upgrade hides only what is among the components, which the patterns here aren't.
        if hidden {
            let patterns = Tag::List(vec![Tag::String("minecraft:banner_patterns".into())]);
            all.entry(TOOLTIP.into())
                .or_insert_with(|| Tag::compound([("hidden_components", patterns)]));
        }
    }
    // The game's banner keeps no name but a string.
    let new = data.remove(&"CustomName".into());
    if let Some(text @ Tag::String(_)) = text(host, new, old) {
        data.insert("CustomName".into(), text);
    }
    Some((super::body::to_engine(&Tag::Compound(data)), hidden))
}

const NAME: &str = "minecraft:custom_name";
const TOOLTIP: &str = "minecraft:tooltip_display";

fn known(host: &dyn Host, component: &str) -> bool {
    let component = component.trim_start_matches('!');
    (host.registry_entry("minecraft:data_component_type", component)).is_some()
}

fn upgraded(host: &dyn Host, kind: NbtDataType, version: Option<i32>, old: &Compound) -> Compound {
    version
        .and_then(|version| host.upgrade_nbt(kind, version, old.clone()).ok())
        .unwrap_or_else(|| old.clone())
}

/// The data versions of the game Java's Create 6 is for, and of the last one before stacks had
/// components that Create was for.
const JAVA: i32 = 3955;
const JAVA_TAGS: i32 = 3465;

/// The data version of Java's Create's game, the one before components if `old`.
pub(in crate::glue) fn java_version(old: bool) -> i32 {
    if old { JAVA_TAGS } else { JAVA }
}

/// A stack Java's Create saved as this game has it, without components this game doesn't know: it
/// would not read a stack with one. None of an item it doesn't have.
fn java_item(host: &dyn Host, item: Nbt, old: bool) -> Option<Nbt> {
    let Tag::Compound(item) = super::body::to_game(&item) else {
        return None;
    };
    let version = java_version(old);
    let mut item = upgraded(host, NbtDataType::ItemStack, Some(version), &item);
    in_this_game(host, &mut item).then(|| super::body::to_engine(&Tag::Compound(item)))
}

/// Takes the components this game doesn't know off `item`, and the stacks of items it doesn't have
/// out of it. False for a stack of such an item. The game sets a slot aside, for hoppers and drops,
/// whose stack it would write otherwise: it writes no count of 1 inside another stack, Java's did.
fn in_this_game(host: &dyn Host, item: &mut Compound) -> bool {
    let Some(Tag::String(id)) = item.get(&"id".into()) else {
        return false;
    };
    let id = id.to_string_lossy();
    if host.registry_entry("minecraft:item", &id).is_none() {
        left_out("item", &id);
        return false;
    }
    let components = "components".into();
    if let Some(Tag::Compound(all)) = item.get_mut(&components) {
        all.retain(|key, _| {
            let key = key.to_string_lossy();
            // What a minecart's structure holds stays with its item, which isn't placed without it.
            key == create_engine::mounted::DATA_KEY
                || known(host, &key)
                || left_out("item component", &key)
        });
        for key in create_engine::java_contents::HOLDS {
            if let Some(Tag::List(list)) = all.get_mut(&key.into()) {
                list.retain_mut(|e| {
                    let Tag::Compound(e) = e else { return false };
                    let stack = match e.get_mut(&"item".into()) {
                        Some(Tag::Compound(inside)) => inside,
                        _ => e,
                    };
                    if stack.get(&"count".into()) == Some(&Tag::Int(1)) {
                        stack.remove(&"count".into());
                    }
                    in_this_game(host, stack)
                });
            }
        }
        if all.is_empty() {
            item.remove(&components);
        }
    }
    true
}

/// Says once what of Java's Create's data the game has no place for. False.
fn left_out(kind: &str, id: &str) -> bool {
    thread_local! {
        static SAID: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::default();
    }
    const MOST: usize = 100;
    let id: String = id.chars().take(MOST).collect();
    let new = SAID.with_borrow_mut(|s| s.len() < MOST && s.insert(format!("{kind} {id}")));
    if new {
        log::warn!("create: no {kind} {id:?} here: it is left out of what Create for Java saved");
    }
    false
}

/// A name as the game writes it: `new`, or `old` when its upgrade is no text. A file captured here
/// says it is Create's game's, whose names were JSON, and has `123` as it is.
fn text(host: &dyn Host, new: Option<Tag>, old: Option<Tag>) -> Option<Tag> {
    [new, old].into_iter().flatten().find_map(|tag| {
        let text = host.text_from_nbt(&tag).ok().flatten()?;
        host.text_to_nbt(&text).ok()
    })
}

/// What the printed banner or clipboard `item` with `data` costs, as it is when it goes
/// (`ItemRequirement.defaultOf`, `ClipboardBlock.getRequiredItems`); `hidden` as [`own_data`] gives
/// it. None for components the game doesn't read.
pub(super) fn own_stack(
    host: &dyn Host,
    item: &str,
    clipboard: bool,
    hidden: bool,
    data: Option<&Nbt>,
) -> Option<Held> {
    let stack = if clipboard {
        let data = data.map(super::body::to_game);
        let data = data.as_ref().and_then(|d| compound(Some(d)));
        let mut own = clipboard::printed(data.and_then(|d| d.get(&CLIPBOARD.into())));
        if let Tag::Compound(own) = &mut own {
            own.insert("id".into(), Tag::String(item.into()));
        }
        super::body::to_engine(&own)
    } else {
        create_engine::schematicannon::banner_stack(item, data)
    };
    let stack = Packed::new(&read_stack(host, &stack)?.nbt);
    Some(Held {
        item: item.to_owned(),
        count: 1,
        like: match (clipboard, hidden) {
            (true, _) => Like::Partial(stack),
            (_, true) => Like::Ominous(stack),
            _ => Like::Exact(stack),
        },
    })
}

/// Whether a stack of the held item pays for it.
pub(super) fn pays(host: &dyn Host, like: &Like) -> impl Fn(&ItemStack) -> bool + use<> {
    enum Wanted {
        Any,
        None,
        Exact(ItemStack),
        Ominous(ItemStack, Compound),
        Partial(&'static [&'static str], (Option<u32>, Compound)),
    }
    let stack = |s: &Packed| match super::body::to_game(&s.unpack()) {
        Tag::Compound(s) => ItemStack::from_nbt(host, &s),
        _ => None,
    };
    let wanted = match like {
        Like::Item => Wanted::Any,
        Like::Exact(s) => stack(s).map_or(Wanted::None, Wanted::Exact),
        Like::Ominous(s) => stack(s).map_or(Wanted::None, |s| {
            let mut shown = patch(&s).cloned().unwrap_or_default();
            shown.remove(&TOOLTIP.into());
            Wanted::Ominous(s, shown)
        }),
        Like::Partial(s) => stack(s).map_or(Wanted::None, |s| {
            let ignored: &[&str] = match s.item().name(host).as_str() {
                "create:clipboard" => &[clipboard::CONTENT_KEY],
                _ => &filters::SETTINGS,
            };
            Wanted::Partial(ignored, without(&s, ignored))
        }),
    };
    move |stack| match &wanted {
        Wanted::Any => true,
        Wanted::None => false,
        Wanted::Exact(wanted) => {
            wanted.damage_component() == stack.damage_component() && patch(wanted) == patch(stack)
        }
        Wanted::Ominous(hidden, shown) => {
            let own = patch(stack);
            hidden.damage_component() == stack.damage_component()
                && (own == patch(hidden) || own == Some(shown))
        }
        Wanted::Partial(ignored, wanted) => *wanted == without(stack, ignored),
    }
}

fn patch(stack: &ItemStack) -> Option<&Compound> {
    let patch = stack.components()?.as_nbt();
    (!patch.is_empty()).then_some(patch)
}

/// A stack's damage and its other components, without the custom data `ignored`.
fn without(stack: &ItemStack, ignored: &[&str]) -> (Option<u32>, Compound) {
    let mut all = patch(stack).cloned().unwrap_or_default();
    let custom = "minecraft:custom_data".into();
    if let Some(Tag::Compound(c)) = all.get_mut(&custom) {
        c.retain(|key, _| !ignored.contains(&&*key.to_string_lossy()));
        if c.is_empty() {
            all.remove(&custom);
        }
    }
    (stack.damage_component(), all)
}

/// A stack a file holds. The game keeps one of an unregistered item; Create reads none.
pub(super) fn read_stack(
    host: &dyn Host,
    saved: &Nbt,
) -> Option<create_engine::schematicannon::ReadStack> {
    let Tag::Compound(saved) = super::body::to_game(saved) else {
        return None;
    };
    let Tag::String(id) = saved.get(&"id".into())? else {
        return None;
    };
    crate::glue::packages::body::item_key(host, &id.to_string_lossy())?;
    let stack = ItemStack::from_nbt(host, &saved)?;
    Some(create_engine::schematicannon::ReadStack {
        item: stack.item().name(host),
        count: stack.count(),
        nbt: super::body::to_engine(&Tag::Compound(stack.to_nbt(host)?)),
    })
}

fn has_click(text: &Text) -> bool {
    // Catnip checks a component's style and its appended component tree.
    text.style.click.is_some() || text.children.iter().any(has_click)
}

fn compound(tag: Option<&Tag>) -> Option<&Compound> {
    match tag? {
        Tag::Compound(c) => Some(c),
        _ => None,
    }
}

fn list(tag: Option<&Tag>) -> &[Tag] {
    match tag {
        Some(Tag::List(tags)) => tags,
        _ => &[],
    }
}

/// `NBTProcessors.itemProcessor`: the components a saved stack keeps. The settings of Create's
/// filter items aren't among them.
fn keep_item_settings(stack: &mut Compound) {
    let Some(Tag::Compound(components)) = stack.get_mut(&"components".into()) else {
        return;
    };
    components.retain(|name, _| {
        Identifier::parse(&name.to_string_lossy()).is_ok_and(|id| {
            matches!(
                id.as_str(),
                "minecraft:enchantments"
                    | "minecraft:potion_contents"
                    | "minecraft:damage"
                    | "minecraft:custom_name"
            )
        })
    });
    if components.is_empty() {
        stack.remove(&"components".into());
    }
}

/// Catnip runs type-specific processors before the operator-only fallback. `kind` comes from
/// the actual block entity, never from the saved `id` field.
fn process_block(
    kind: &str,
    sign: bool,
    mut data: Compound,
    clicks: impl Fn(&Tag) -> bool,
) -> Option<Compound> {
    match kind {
        "minecraft:lectern" => {
            let components = compound(data.get(&"Book".into()))
                .and_then(|book| compound(book.get(&"components".into())));
            // LecternBlockEntity uses the component, not the item id; Filterable.codec accepts
            // either a component alone or a pair of raw and filtered components.
            if components.is_some_and(|components| {
                components.iter().any(|(name, value)| {
                    Identifier::parse(&name.to_string_lossy())
                        .is_ok_and(|id| id.as_str() == "minecraft:written_book_content")
                        && compound(Some(value)).is_some_and(|written| {
                            list(written.get(&"pages".into())).iter().any(|page| {
                                clicks(page)
                                    || compound(Some(page)).is_some_and(|fields| {
                                        ["raw", "filtered"]
                                            .into_iter()
                                            .any(|key| fields.get(&key.into()).is_some_and(&clicks))
                                    })
                            })
                        })
                })
            }) {
                return None;
            }
        }
        "create:clipboard" => {
            if clipboard::schematic_text_has(&data, &clicks) {
                return None;
            }
        }
        "create:creative_crate" => {
            // Java's key and the port's own.
            for key in [FILTER, SUPPLY] {
                if let Some(Tag::Compound(filter)) = data.get_mut(&key.into()) {
                    keep_item_settings(filter);
                }
            }
        }
        // Catnip's SpawnerBlockEntity exception does not include trial spawners.
        "minecraft:mob_spawner" => (),
        _ if sign => {
            // SignBlockEntity selects the raw or filtered lines for the acting player.
            let click = ["front_text", "back_text"]
                .into_iter()
                .filter_map(|side| compound(data.get(&side.into())))
                .any(|side| {
                    ["messages", "filtered_messages"]
                        .into_iter()
                        .any(|lines| list(side.get(&lines.into())).iter().any(&clicks))
                });
            if click
                || ["front_item", "back_item"]
                    .into_iter()
                    .any(|key| data.contains_key(&key.into()))
            {
                return None;
            }
            // Omitting the flag would let a merge keep the existing sign's authority.
            data.insert("allow_op_features".into(), Tag::Byte(0));
        }
        // Remaining members of vanilla 26.3 BlockEntityTypes.OP_ONLY_CUSTOM_DATA.
        "minecraft:command_block"
        | "minecraft:sign"
        | "minecraft:hanging_sign"
        | "minecraft:trial_spawner" => return None,
        _ => (),
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::text::TextClick;

    #[test]
    fn every_block_printed_with_settings_has_a_block_entity() {
        for &block in Block::ALL.iter() {
            // These have block entity types of their own.
            let own = matches!(
                block,
                Block::Placard
                    | Block::Clipboard
                    | Block::CopycatPanel
                    | Block::CopycatStep
                    | Block::CreativeCrate
                    | Block::ItemHatch
            );
            assert!(
                !has_settings(block) || own || create_engine::world::keeps_state(block),
                "{block:?}"
            );
        }
    }

    #[test]
    fn the_settings_a_client_is_sent_are_in_the_record() {
        for &block in Block::ALL.iter().filter(|b| has_settings(**b)) {
            let saved = |key: &&str| {
                let mut systems = crate::glue::SUBSYSTEMS.iter();
                systems.any(|s| s.saved_keys(block).contains(key))
            };
            // `sequencer::written` gives its own, and `client_settings` those kept elsewhere.
            let own = block == Block::SequencedGearshift || !entity_keys(block).is_empty();
            assert!(
                saved(&OWNER) && (own || printed_keys(block).iter().all(saved)),
                "{block:?}"
            );
        }
        assert!(!has_settings(Block::Depot) && !has_settings(Block::ItemVault));
    }

    /// Every block of Create's whose `FilteringBehaviour` is in its block entity's data.
    const FILTERED: [Block; 15] = [
        Block::BrassFunnel,
        Block::BrassBeltFunnel,
        Block::SmartChute,
        Block::Deployer,
        Block::MechanicalSaw,
        Block::Basin,
        Block::SmartFluidPipe,
        Block::BrassTunnel,
        Block::ContentObserver,
        Block::StockpileSwitch,
        Block::ContraptionControls,
        Block::ItemHatch,
        Block::CreativeCrate,
        Block::MechanicalRoller,
        Block::TrackObserver,
    ];

    /// Issue #1658: a ghost's signal has the light it was saved with, by Create for Java too.
    #[test]
    fn a_ghost_s_signal_has_its_saved_light() {
        use create_engine::trains::{LIGHT_BLINK, LIGHT_DARK, LIGHT_RED};
        let shown = |key: &str, saved: Tag| {
            let mut own = Compound::from([(key.into(), saved)]);
            show_light(&mut own);
            own.get(&tracks::LIGHT.into()).cloned()
        };
        let light = |light: u8| Some(Tag::Byte(light as i8));
        for (state, is) in [
            ("RED", LIGHT_RED),
            ("YELLOW", LIGHT_DARK),
            ("GREEN", LIGHT_DARK),
            ("INVALID", LIGHT_DARK),
        ] {
            assert_eq!(
                shown("State", Tag::String(state.into())),
                light(is),
                "{state}"
            );
        }
        for (own, is) in [
            (LIGHT_RED, LIGHT_RED),
            (LIGHT_BLINK, LIGHT_DARK),
            (LIGHT_DARK, LIGHT_DARK),
        ] {
            assert_eq!(shown(tracks::LIGHT, Tag::Byte(own as i8)), light(is));
        }
        assert_eq!(shown("Other", Tag::Byte(1)), None);
    }

    #[test]
    fn every_filtered_block_prints_its_filter() {
        for &block in Block::ALL.iter() {
            let filtered = filter_keys(block).next().is_some();
            assert_eq!(filtered, FILTERED.contains(&block), "{block:?}");
        }
    }

    #[test]
    fn a_partly_safe_block_prints_its_settings_alone() {
        let keys: Vec<&str> = Block::ALL
            .iter()
            .flat_map(|b| crate::glue::SUBSYSTEMS.iter().map(|s| s.saved_keys(*b)))
            .flatten()
            .copied()
            .chain(["Speed", "TargetTrack", "Curves", "Items", "Tanks"])
            .collect();
        let slot = &["Filter", "FilterAmount", "UpTo"][..];
        let amounts = ["OnAboveAmount", "OffBelowAmount", "Inverted", "Filter"];
        for (block, kept) in [
            (Block::MechanicalRoller, &["Filter", "ScrollValue"][..]),
            (Block::TrackObserver, &["Filter"]),
            (Block::Track, &["Connections"]),
            (Block::SmartChute, slot),
            (Block::Basin, slot),
            (Block::MechanicalSaw, slot),
            (
                Block::Deployer,
                &["Filter", "FilterAmount", "UpTo", "DeployerState"],
            ),
            (Block::ContentObserver, &["Filter"]),
            (Block::ContraptionControls, &["Filter"]),
            (Block::StockpileSwitch, &amounts),
            (Block::ItemHatch, &["HatchFilter"]),
            (Block::CreativeCrate, &["Supply"]),
            (Block::SmartFluidPipe, &["SmartPipe"]),
            (Block::BrassTunnel, &["Filters", "BrassTunnel"]),
            (Block::FactoryGauge, &["GaugePanels"]),
            (Block::SteamEngine, &["ScrollOption"]),
            (Block::CopperValveHandle, &["ScrollValue"]),
            (Block::MechanicalArm, &[]),
            (Block::PackageFrogport, &[]),
        ] {
            let mut data: Compound = keys.iter().map(|k| ((*k).into(), Tag::Int(1))).collect();
            keep_printed(block, (false, false), &mut data, |_| false);
            assert_eq!(data.len(), kept.len(), "{block:?}");
            assert!(kept.iter().all(|k| data.contains_key(&(*k).into())));
        }
    }

    /// The blocks Create prints with settings without tagging them `create:safe_nbt`: a `writeSafe`
    /// of their own, or a behaviour whose `isSafeNBT` is true.
    #[test]
    fn a_block_prints_settings_when_create_has_safe_ones_for_it() {
        for block in [
            Block::Shaft,
            Block::Cogwheel,
            Block::LargeCogwheel,
            Block::FluidPipe,
            Block::WaterWheel,
            Block::LargeWaterWheel,
            Block::SteamEngine,
            Block::MechanicalArm,
            Block::WeightedEjector,
            Block::StockLink,
            Block::StockTicker,
            Block::RedstoneRequester,
            Block::ChainConveyor,
            Block::FluidTank,
            Block::DisplayLink,
            Block::MechanicalCrafter,
            Block::LecternController,
            Block::TrackStation,
            Block::TrackSignal,
            Block::TrackObserver,
        ] {
            assert!(!printed_keys(block).is_empty(), "{block:?}");
        }
        for &b in Block::ALL.iter() {
            assert!(!create_engine::dye::is_valve_handle(b) || has_settings(b));
        }
        for block in [
            Block::PackageFrogport,
            Block::ItemVault,
            Block::ElevatorPulley,
            Block::HosePulley,
            Block::NixieTube,
            Block::Depot,
        ] {
            assert!(!has_settings(block), "{block:?}");
        }
    }

    /// A file may put anything in and beside the settings: contents, a held item, an owner, a
    /// lock, payments. Only the settings come through.
    #[test]
    fn a_file_brings_nothing_but_settings_into_a_print() {
        let stack = || {
            Tag::compound([
                ("id", Tag::String("minecraft:diamond_block".into())),
                ("count", Tag::Int(6464)),
            ])
        };
        let hostile = [
            "Items",
            "Item",
            "Held",
            "HeldItem",
            "Stack",
            "Inventory",
            "Payments",
            "Received",
            "Owner",
            "Lock",
            "Locked",
            "Buffer",
            "Orders",
            "Contents",
            "Fluid",
            "Tank",
            "Boiler",
            "Travelling",
            "Looping",
            "Depot",
            "Network",
            "Book",
            "User",
            "Slots",
            "Filters",
        ];
        for &block in Block::ALL.iter().filter(|b| has_settings(**b)) {
            let filters: Vec<_> = filter_keys(block).collect();
            let mut data = Compound::new();
            for key in printed_keys(block) {
                let net = Tag::IntArray(vec![1, 2, 3, 4]);
                let mut inner = Compound::from([("Freq".into(), net)]);
                for k in hostile {
                    inner.insert(k.into(), stack());
                }
                let inner = Tag::Compound(inner);
                let listed = matches!(
                    *key,
                    STOCK_LINK | STOCK_TICKER | REQUESTER | CHAINS | PANELS | CONTROLLER_DATA
                );
                let value = if listed {
                    Tag::List(vec![inner])
                } else {
                    inner
                };
                data.insert((*key).into(), value);
            }
            for k in hostile {
                if !printed_keys(block).contains(&k) && !filters.contains(&k) {
                    data.insert(k.into(), stack());
                }
            }
            keep_printed(block, (false, false), &mut data, |_| true);
            // What these hold is a stack the print charges (`held`), a filter or a frequency.
            // A gearshift's instructions are read whole, as numbers; `adopt` makes a track's
            // curves anew.
            let charged = matches!(
                block,
                Block::Placard
                    | Block::CopycatPanel
                    | Block::CopycatStep
                    | Block::Clipboard
                    | Block::SmartFluidPipe
                    | Block::StockpileSwitch
                    | Block::CreativeCrate
                    | Block::BrassTunnel
                    | Block::ItemHatch
                    | Block::RedstoneLink
                    | Block::SequencedGearshift
                    | Block::Track
            );
            let text = format!("{data:?}");
            assert!(charged || !text.contains("Int(6464)"), "{block:?}: {text}");
        }
    }

    fn entity(id: &str, children: Vec<Tag>) -> Compound {
        Compound::from([
            ("id".into(), Tag::String(id.into())),
            ("Passengers".into(), Tag::List(children)),
        ])
    }

    fn registered(id: &Identifier) -> Option<Identifier> {
        matches!(
            id.as_str(),
            "minecraft:armor_stand" | "minecraft:falling_block" | "other:cart"
        )
        .then(|| id.clone())
    }

    #[test]
    fn a_printed_entity_is_allowed_by_type_and_brings_no_passengers() {
        let equipment = Tag::compound([(
            "mainhand",
            Tag::compound([("id", Tag::String("minecraft:stick".into()))]),
        )]);
        let mut stand = entity(
            "armor_stand",
            vec![Tag::Compound(entity("armor_stand", vec![])); 3],
        );
        stand.insert("equipment".into(), equipment.clone());
        for permission in [None, Some(false), Some(true)] {
            let mut printed = stand.clone();
            let access = Access::for_player(permission);
            assert!(access.entity(&mut printed, &registered).is_some());
            assert_eq!(printed.get(&"equipment".into()), Some(&equipment));
            assert!(!printed.contains_key(&"Passengers".into()));
        }
        for (id, access, allowed) in [
            ("falling_block", Access::Ordinary, false),
            (":falling_block", Access::Ordinary, false),
            ("falling_block", Access::GameMaster, true),
            ("other:cart", Access::Ordinary, false),
            ("create:crafting_blueprint", Access::Ordinary, true),
            ("unknown", Access::GameMaster, false),
        ] {
            let mut nbt = entity(id, vec![]);
            assert_eq!(
                access.entity(&mut nbt, &registered).is_some(),
                allowed,
                "{id}"
            );
        }
    }

    #[test]
    fn a_printed_tank_keeps_only_a_fluid_the_game_has() {
        let has = |key: &str| fluid_exists(key, |id| id == "other:oil");
        assert!(has("minecraft:milk") && has("other:oil") && has("other:oil#0a00"));
        assert!(has("minecraft:splash_potion|minecraft:swiftness"));
        for made_up in ["made:up", "made:up#0a00", "made:up|", "made:up#0a|", ""] {
            assert!(!has(made_up), "{made_up}");
        }
        for base in ["other:oil#", "minecraft:potion|"] {
            assert!(has(&format!("{base:a<1024}")) && !has(&format!("{base:a<1025}")));
        }
    }

    fn click_fixture() -> Tag {
        Tag::compound([
            ("text", Tag::String("page".into())),
            (
                "click_event",
                Tag::compound([
                    ("action", Tag::String("change_page".into())),
                    ("page", Tag::Int(1)),
                ]),
            ),
        ])
    }

    #[test]
    fn signs_check_both_visible_forms_and_the_item_slots() {
        let click = click_fixture();
        let plain = Tag::String("The literal words click_event".into());
        for messages in ["messages", "filtered_messages"] {
            let data = |line: Tag| {
                Compound::from([(
                    "front_text".into(),
                    Tag::compound([
                        (
                            "messages",
                            Tag::List(if messages == "messages" {
                                vec![line.clone(); 4]
                            } else {
                                vec![plain.clone(); 4]
                            }),
                        ),
                        (
                            "filtered_messages",
                            Tag::List(if messages == "filtered_messages" {
                                vec![line; 4]
                            } else {
                                vec![plain.clone(); 4]
                            }),
                        ),
                    ]),
                )])
            };
            assert!(
                process_block("minecraft:sign", true, data(plain.clone()), |t| t == &click)
                    .is_some()
            );
            assert!(
                process_block("minecraft:sign", true, data(click.clone()), |t| t == &click)
                    .is_none()
            );
        }
        for key in ["front_item", "back_item"] {
            let data = Compound::from([(key.into(), Tag::Compound(Compound::new()))]);
            assert!(process_block("minecraft:sign", true, data, |_| false).is_none());
        }
        let mut child = Text::literal("a page");
        child.style.click = Some(TextClick::ChangePage(1));
        assert!(has_click(&Text::literal("header").append(child)));
        assert!(!has_click(&Text::literal("click_event")));
    }

    /// #1377: a structure file of Create for Java, placed by the game.
    #[test]
    fn a_java_block_entity_s_data_comes_under_the_ports_keys() {
        let double = |v: f64| Tag::Double(v.to_bits());
        let vector = |v: [f64; 3]| Tag::compound([("V", Tag::List(v.map(double).into()))]);
        let pair = |v: [[f64; 3]; 2]| Tag::List(v.map(vector).into());
        let place = |p: [i32; 3]| Tag::compound([("Pos", Tag::IntArray(p.into()))]);
        let curve = Tag::compound([
            (
                "Positions",
                Tag::List(vec![place([0; 3]), place([8, 0, 8])]),
            ),
            ("Starts", pair([[1.0, 0.0, 0.5], [8.5, 0.0, 8.0]])),
            ("Axes", pair([[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]])),
            ("Normals", pair([[0.0, 1.0, 0.0]; 2])),
            ("Primary", Tag::Byte(1)),
        ]);
        let track = Compound::from([("Connections".into(), Tag::List(vec![curve]))]);
        let own = settings_from_java(Block::Track, &track).unwrap();
        let Some(Tag::List(list)) = own.get(&"Connections".into()) else {
            panic!("{own:?}")
        };
        let Tag::Compound(curve) = &list[0] else {
            panic!("{list:?}")
        };
        let ends = curve.get(&"ends".into());
        assert_eq!(ends, Some(&Tag::IntArray(vec![0, 0, 0, 8, 0, 8])));
        assert_eq!(
            settings_from_java(Block::Track, &own),
            None,
            "the port's own stays"
        );

        let state = [("axis", Tag::String("x".into()))];
        let material = |props: Vec<(&str, Tag)>| {
            let name = ("Name", Tag::String("minecraft:oak_log".into()));
            let props = ("Properties", Tag::compound(props));
            Compound::from([("Material".into(), Tag::compound([name, props]))])
        };
        for (props, text) in [
            (state.to_vec(), "minecraft:oak_log[axis=x]"),
            (Vec::new(), "minecraft:oak_log"),
        ] {
            let own = settings_from_java(Block::CopycatPanel, &material(props)).unwrap();
            let told = own.get(&COPYCAT_MATERIAL.into());
            assert_eq!(told, Some(&Tag::String(text.into())));
        }
        assert_eq!(settings_from_java(Block::Depot, &track), None);
        assert_eq!(settings_from_java(Block::Track, &Compound::new()), None);
    }

    #[test]
    fn schematic_signs_never_keep_operator_authority() {
        let text = |line: &str| {
            Tag::compound([("messages", Tag::List(vec![Tag::String(line.into()); 4]))])
        };
        let benign = Compound::from([
            ("front_text".into(), text("Workshop")),
            ("back_text".into(), text("Storage")),
            ("is_waxed".into(), Tag::Byte(1)),
        ]);
        let mut expected = benign.clone();
        expected.insert("allow_op_features".into(), Tag::Byte(0));
        for kind in ["minecraft:sign", "minecraft:hanging_sign"] {
            let mut with_authority = benign.clone();
            with_authority.insert("allow_op_features".into(), Tag::Byte(1));
            for input in [benign.clone(), with_authority] {
                assert_eq!(
                    process_block(kind, true, input, |_| false),
                    Some(expected.clone()),
                    "{kind}"
                );
            }
        }
    }

    #[test]
    fn lectern_checks_written_component_not_item_id() {
        let click = click_fixture();
        let book = |key, page| {
            Compound::from([(
                "Book".into(),
                Tag::compound([
                    ("id", Tag::String("minecraft:writable_book".into())),
                    (
                        "components",
                        Tag::compound([(
                            key,
                            Tag::compound([
                                ("title", Tag::String("test".into())),
                                ("author", Tag::String("test".into())),
                                ("pages", Tag::List(vec![page])),
                            ]),
                        )]),
                    ),
                ]),
            )])
        };
        let writable = book(
            "minecraft:writable_book_content",
            Tag::String("ordinary".into()),
        );
        let ordinary = book(
            "minecraft:written_book_content",
            Tag::String("ordinary".into()),
        );
        for data in [writable, ordinary] {
            assert!(process_block("minecraft:lectern", false, data, |t| t == &click).is_some());
        }
        for page in [
            click.clone(),
            Tag::compound([
                ("raw", Tag::String("plain".into())),
                ("filtered", click.clone()),
            ]),
        ] {
            let written = book("written_book_content", page);
            assert!(process_block("minecraft:lectern", false, written, |t| t == &click).is_none());
        }
    }

    #[test]
    fn what_places_structures_or_spawns_operators_entities_does_not_land() {
        let does = |kind: &str, data: &Compound| does_operators_work(kind, data);
        for kind in [
            "structure_block",
            "jigsaw",
            "test_block",
            "test_instance_block",
        ] {
            assert!(does(&format!("minecraft:{kind}"), &Compound::new()));
        }
        let of = |id: &str| Tag::compound([("id", Tag::String(id.into()))]);
        let riding = |id| Tag::compound([("Passengers", Tag::List(vec![of(id)]))]);
        let spawns = |entity: Tag| {
            let data = Compound::from([("SpawnData".into(), Tag::compound([("entity", entity)]))]);
            assert!(!does("minecraft:chest", &data));
            does("minecraft:mob_spawner", &data)
        };
        assert!(!spawns(of("minecraft:pig")) && !spawns(riding("minecraft:pig")));
        for id in [
            "minecraft:falling_block",
            "command_block_minecart",
            "spawner_minecart",
        ] {
            assert!(spawns(of(id)) && spawns(riding(id)), "{id}");
        }
    }

    #[test]
    fn registered_processors_and_spawner_exception_precede_fallback() {
        let click = click_fixture();
        let clipboard = |text| {
            Compound::from([(
                "components".into(),
                Tag::compound([(
                    "create:clipboard_content",
                    Tag::compound([(
                        "pages",
                        Tag::List(vec![Tag::List(vec![Tag::compound([("text", text)])])]),
                    )]),
                )]),
            )])
        };
        assert!(
            process_block(
                "create:clipboard",
                false,
                clipboard(Tag::String("normal".into())),
                |t| t == &click
            )
            .is_some()
        );
        assert!(
            process_block("create:clipboard", false, clipboard(click.clone()), |t| t
                == &click)
            .is_none()
        );
        let data = Compound::from([("id".into(), Tag::String("minecraft:mob_spawner".into()))]);
        assert!(process_block("minecraft:command_block", false, data.clone(), |_| false).is_none());
        assert!(process_block("minecraft:trial_spawner", false, data.clone(), |_| false).is_none());
        assert_eq!(
            process_block("minecraft:mob_spawner", false, data.clone(), |_| false),
            Some(data)
        );
        let filter = |key: &str, fields: &[(&str, Tag)]| {
            Compound::from([(
                key.into(),
                Tag::compound([("components", Tag::compound(fields.iter().cloned()))]),
            )])
        };
        let fields = [
            ("minecraft:custom_data", Tag::Byte(1)),
            ("minecraft:damage", Tag::Int(2)),
        ];
        for key in [FILTER, SUPPLY] {
            let clean = filter(key, &[("minecraft:damage", Tag::Int(2))]);
            assert_eq!(
                process_block("create:creative_crate", false, filter(key, &fields), |_| {
                    false
                }),
                Some(clean)
            );
        }
    }

    #[test]
    fn a_ghost_s_pick_is_turned_with_it() {
        use crate::glue::trains::test_server::TestServer;
        let (s, _world) = TestServer::with_create(&[], &[]);
        let host: &dyn crate::platform::ClientHost = &s;
        let level = host.level(host.dimension()).unwrap();
        let pick = Compound::from([
            (tracks::TARGET_TRACK.into(), Tag::IntArray(vec![0, 0, -3])),
            (tracks::TARGET_DIRECTION.into(), Tag::Byte(1)),
        ]);
        let at = |block, turn| {
            let data = super::super::body::to_engine(&Tag::Compound(pick.clone()));
            let own = shown(&s, level, block, turn, data);
            tracks::data_target([0; 3], &own).unwrap().track
        };
        for block in [
            Block::TrackStation,
            Block::TrackSignal,
            Block::TrackObserver,
        ] {
            let quarter = (Mirror::None, Rotation::Clockwise90);
            assert_eq!(at(block, quarter), [3, 0, 0]);
            assert_eq!(at(block, (Mirror::LeftRight, Rotation::None)), [0, 0, 3]);
        }
    }
}
