//! Saved data accepted by Create's schematic processor and final safe block preparation.

use crate::glue::items::filters;
use crate::glue::names::Named as _;
use crate::glue::server::ServerLevel;
use crate::glue::trains::saved::{curves_of, curves_to_nbt};
use crate::glue::{block_in_tag, copycat, display::clipboard, entity_data, kinetics, sequencer};
use crate::platform::{BlockKey, BlockState, Compound, Host, Identifier, ItemStack, Tag, Text};
use create_engine::Block;
use create_engine::schematic::{Mirror, Nbt, Packed, PaletteState, Rotation};
use create_engine::schematicannon::{Held, Like};
use create_engine::tank::{Bottle, Fluid};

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
        let kind = registered(&parsed)?;
        // Vanilla 26.3 EntityTypes.OP_ONLY_CUSTOM_DATA. For other namespaces the SDK lacks
        // the type's custom-data permission (sunrise-org/sunrise#6234).
        if self == Self::Ordinary
            && (kind.namespace() != "minecraft"
                || matches!(
                    kind.path(),
                    "falling_block" | "command_block_minecart" | "spawner_minecart"
                ))
        {
            return None;
        }
        nbt.insert("id".into(), Tag::String(kind.as_str().into()));
        // `EntityType.create`, which the template's entities are made with, reads none.
        nbt.remove(&"Passengers".into());
        Some(kind)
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
    let data = if tagged || partly_safe(block) {
        data
    } else {
        copycat::schematic_safe_data(block, data)?
    };
    let sign = block_in_tag(host.tags(), block, "minecraft:all_signs") == Some(true);
    process_block(kind, sign, data, |tag| match host.text_from_nbt(tag) {
        Ok(Some(text)) => has_click(&text),
        Ok(None) => false,
        Err(_) => true,
    })
}

/// Blocks not tagged whose settings print all the same (`SmartBlockEntity.writeSafe`, a track's
/// curves too): what else their data holds [`keep_printed`] takes out.
pub(super) fn partly_safe(block: BlockKey) -> bool {
    [Block::MechanicalRoller, Block::TrackObserver, Block::Track]
        .into_iter()
        .any(|b| crate::glue::states::key(b) == block)
}

const OWNER: &str = "Owner";
const PLACARD: &str = "PlacardItem";
const CLIPBOARD: &str = "ClipboardItem";
const COPYCAT: &str = "CopycatItem";
const COPYCAT_MATERIAL: &str = "CopycatMaterial";
const CREATIVE_TANK: &str = "CreativeTank";
const FILTER: &str = "Filter";
const CONNECTIONS: &str = "Connections";

/// The fields a print gives `block`, besides its [`OWNER`]: what Create's `read` takes from a
/// block entity saved elsewhere. A file may hold any key, so nothing else of Create's is read: no
/// structure a block held, no network's state, and no `Transmit`, which a link at a new position
/// doesn't take (`newPosition`).
fn printed_keys(block: Block) -> &'static [&'static str] {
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
        Block::BrassFunnel | Block::BrassBeltFunnel => {
            &["TransferCooldown", FILTER, "FilterAmount", "UpTo"]
        }
        Block::MechanicalRoller => &[FILTER, "ScrollValue"],
        Block::TrackObserver => &[FILTER],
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
        _ => &[],
    }
}

/// What a client holds of the settings a schematic keeps for the `block` at `pos` (`write` with
/// `clientPacket`). None when they encode to more than `limit` bytes.
pub(super) fn client_settings(
    lv: &ServerLevel<'_>,
    pos: [i32; 3],
    block: Block,
    limit: usize,
) -> Option<Compound> {
    let wanted = [&[OWNER], printed_keys(block)].concat();
    let mut data = entity_data::read_keys(lv.level, pos, block, &wanted, limit)?;
    if block == Block::SequencedGearshift {
        data.extend(sequencer::written(lv.dim, pos));
    }
    Some(data)
}

pub(super) fn has_settings(block: Block) -> bool {
    !printed_keys(block).is_empty()
}

/// A template's `data` for a `block` of `state` printed at `pos`, as both the charge and the
/// print then read it: Java's keys as the port's; a copycat's material turned with the template
/// (`CopycatBlockEntity.transform`), and gone with its item when that doesn't give it (`read`).
pub(super) fn adopt(
    lv: &ServerLevel<'_>,
    block: Block,
    state: BlockState,
    pos: [i32; 3],
    (mirror, rotation): (Mirror, Rotation),
    data: &mut Nbt,
) {
    create_engine::schematic_java::adopt(block, data);
    if block == Block::Track {
        return turn_curves(pos, (mirror, rotation), data);
    }
    if !matches!(block, Block::CopycatPanel | Block::CopycatStep) {
        return;
    }
    let host: &dyn Host = &*lv.host;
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
        copycat::gives(lv, pos, state, &stack, material).then_some(())?;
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

/// `TrackBlockEntity.transform` as a print loads: the curves a track printed at `pos` draws,
/// there and turned with the template.
fn turn_curves(pos: [i32; 3], (mirror, rotation): (Mirror, Rotation), data: &mut Nbt) {
    let Nbt::Compound(c) = data else { return };
    let Some(list) = c.get(CONNECTIONS) else {
        return;
    };
    let curves: Vec<_> = curves_of(Some(&super::body::to_game(list)))
        .into_iter()
        .map(|s| s.read_at(pos).transformed(mirror, rotation))
        .collect();
    c.insert(
        CONNECTIONS.into(),
        super::body::to_engine(&curves_to_nbt(&curves)),
    );
}

/// Leaves in `data` what a print gives a Create block; one of another mod's acting as it
/// (`alias`) keeps that mod's own keys too. `fluid` says whether the game has a fluid id.
pub(super) fn keep_printed(
    block: Block,
    alias: bool,
    data: &mut Compound,
    fluid: impl Fn(&str) -> bool,
) {
    data.retain(|key, _| {
        let key = &*key.to_string_lossy();
        key == OWNER
            || printed_keys(block).contains(&key)
            || (alias && !entity_data::owned_key(block, key) && !kinetics::network_key(key))
    });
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
/// `CopycatBlockEntity`'s and `FilteringBehaviour`'s `getRequiredItems`.
pub(super) fn held(host: &dyn Host, block: Block, data: &Compound) -> Option<Held> {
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
        Block::CopycatPanel | Block::CopycatStep => {
            let mut item = compound(data.get(&COPYCAT.into()))?.clone();
            item.remove(&"components".into());
            (ItemStack::from_nbt(host, &item)?, Like::Item)
        }
        Block::BrassFunnel | Block::BrassBeltFunnel | Block::TrackObserver => {
            let f = filters::filter_from_nbt(host, data.get(&FILTER.into())?)
                .filter(|f| f.is_filter_item())?;
            let s = filters::filter_stack(host, &f)?;
            let like = Like::Filter(nbt(&s)?);
            (s, like)
        }
        _ => return None,
    };
    Some(Held {
        item: stack.item().name(host),
        count: stack.count(),
        like,
    })
}

/// Whether a stack of the held item pays for it.
pub(super) fn pays(host: &dyn Host, like: &Like) -> impl Fn(&ItemStack) -> bool + use<> {
    enum Wanted {
        Any,
        None,
        Exact(ItemStack),
        Filter((Option<u32>, Compound)),
    }
    let stack = |s: &Packed| match super::body::to_game(&s.unpack()) {
        Tag::Compound(s) => ItemStack::from_nbt(host, &s),
        _ => None,
    };
    let wanted = match like {
        Like::Item => Wanted::Any,
        Like::Exact(s) => stack(s).map_or(Wanted::None, Wanted::Exact),
        Like::Filter(s) => stack(s).map_or(Wanted::None, |s| Wanted::Filter(without_settings(&s))),
    };
    move |stack| match &wanted {
        Wanted::Any => true,
        Wanted::None => false,
        Wanted::Exact(wanted) => {
            wanted.damage_component() == stack.damage_component() && patch(wanted) == patch(stack)
        }
        Wanted::Filter(wanted) => *wanted == without_settings(stack),
    }
}

fn patch(stack: &ItemStack) -> Option<&Compound> {
    let patch = stack.components()?.as_nbt();
    (!patch.is_empty()).then_some(patch)
}

/// A filter's damage and its other components, without how it is set.
fn without_settings(stack: &ItemStack) -> (Option<u32>, Compound) {
    let mut all = patch(stack).cloned().unwrap_or_default();
    let custom = "minecraft:custom_data".into();
    if let Some(Tag::Compound(c)) = all.get_mut(&custom) {
        c.retain(|key, _| !filters::SETTINGS.contains(&&*key.to_string_lossy()));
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
            if let Some(Tag::Compound(filter)) = data.get_mut(&"Filter".into())
                && let Some(Tag::Compound(components)) = filter.get_mut(&"components".into())
            {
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
                    filter.remove(&"components".into());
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
                Block::Placard | Block::Clipboard | Block::CopycatPanel | Block::CopycatStep
            );
            assert!(
                printed_keys(block).is_empty() || own || create_engine::world::keeps_state(block),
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
            // `sequencer::written` gives its own.
            let gearshift = block == Block::SequencedGearshift;
            assert!(saved(&OWNER) && (gearshift || printed_keys(block).iter().all(saved)));
        }
        assert!(!has_settings(Block::Depot) && !has_settings(Block::ItemVault));
    }

    #[test]
    fn a_roller_a_track_observer_and_a_track_print_their_settings_alone() {
        use crate::glue::states::key;
        for (block, kept) in [
            (Block::MechanicalRoller, &["Filter", "ScrollValue"][..]),
            (Block::TrackObserver, &["Filter"]),
            (Block::Track, &["Connections"]),
        ] {
            assert!(partly_safe(key(block)));
            let keys = [
                "Filter",
                "ScrollValue",
                "Speed",
                "TargetTrack",
                "Connections",
                "Curves",
            ];
            let mut data = Compound::from(keys.map(|k| (k.into(), Tag::Int(1))));
            keep_printed(block, false, &mut data, |_| false);
            assert_eq!(data.len(), kept.len(), "{block:?}");
            assert!(kept.iter().all(|k| data.contains_key(&(*k).into())));
        }
        assert!(!partly_safe(key(Block::ItemVault)));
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
        let filter = |fields: &[(&str, Tag)]| {
            Compound::from([(
                "Filter".into(),
                Tag::compound([("components", Tag::compound(fields.iter().cloned()))]),
            )])
        };
        let fields = [
            ("minecraft:custom_data", Tag::Byte(1)),
            ("minecraft:damage", Tag::Int(2)),
        ];
        let clean = filter(&[("minecraft:damage", Tag::Int(2))]);
        assert_eq!(
            process_block("create:creative_crate", false, filter(&fields), |_| false),
            Some(clean)
        );
    }
}
