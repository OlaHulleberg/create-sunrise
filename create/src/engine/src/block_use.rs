//! What Create's blocks answer a right click with where the answer depends only on who clicks,
//! what the hand holds and what the block shows, so the clicking client and the server read it
//! the same (`useItemOn`, `useWithoutItem`). `None` is `PASS_TO_DEFAULT_BLOCK_INTERACTION` (or
//! `PASS`): the click is not the block's.

/// `ItemInteractionResult.SUCCESS` or `FAIL`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Success,
    Fail,
}

/// `AllItems.WRENCH`.
const WRENCH: &str = "create:wrench";

/// `SeatBlock.useItemOn` up to the seat entity: sneaking passes; a dye of another colour
/// recolours the seat; a seat a player sits on passes; any other click seats the player.
pub fn seat(sneaking: bool, recolours: bool, player_seated: bool) -> Option<Answer> {
    if sneaking || (!recolours && player_seated) {
        return None;
    }
    Some(Answer::Success)
}

/// `StationBlock.useItemOn`: sneaking, or a wrench in hand, passes; the screen, or the held
/// schedule's return, answers the rest.
pub fn station(sneaking: bool, held: Option<&str>) -> Option<Answer> {
    (!sneaking && held != Some(WRENCH)).then_some(Answer::Success)
}

/// `WindmillBearingBlock`, `MechanicalBearingBlock`, `ClockworkBearingBlock` and
/// `ElevatorPulleyBlock.useItemOn`: a player who may not build, or who sneaks, fails; an empty
/// hand takes the click, any item passes.
pub fn actuator(may_build: bool, sneaking: bool, hand_empty: bool) -> Option<Answer> {
    if !may_build || sneaking {
        return Some(Answer::Fail);
    }
    hand_empty.then_some(Answer::Success)
}

/// `PulleyBlock.useItemOn` (the rope pulley): only an empty hand of a player who may build and
/// does not sneak takes the click.
pub fn rope_pulley(may_build: bool, sneaking: bool, hand_empty: bool) -> Option<Answer> {
    (may_build && !sneaking && hand_empty).then_some(Answer::Success)
}

/// `SawBlock.useItemOn` once its placement helper passed: an empty hand of either side takes what
/// lies on a saw facing up, one that holds nothing too; anything else passes.
pub fn saw(up: bool, hand_empty: bool) -> Option<Answer> {
    (up && hand_empty).then_some(Answer::Success)
}

/// `GantryCarriageBlock.useItemOn`: only an empty hand of a player who may build and does not
/// sneak takes the click, which has the carriage look for its shaft and try to start again
/// (`checkValidGantryShaft`); anything else passes.
pub fn gantry_carriage(may_build: bool, sneaking: bool, hand_empty: bool) -> Option<Answer> {
    (may_build && !sneaking && hand_empty).then_some(Answer::Success)
}

/// `ElevatorContactBlock.useItemOn`: anything but the wrench opens its screen.
pub fn elevator_contact(held: Option<&str>) -> Option<Answer> {
    (held != Some(WRENCH)).then_some(Answer::Success)
}

/// `BlockItem.getBlock() instanceof KineticBlock` of `item`. A backtank is no `BlockItem`.
pub fn kinetic_item(item: &str) -> bool {
    match item.strip_prefix("create:") {
        Some("belt_connector" | "vertical_gearbox") => true,
        Some("copper_backtank" | "netherite_backtank") | None => false,
        Some(name) => crate::Block::from_name(name).is_some_and(crate::parts::is_kinetic),
    }
}

/// `SequencedGearshiftBlock.useItemOn`: a wrench, or a kinetic block's item held against a
/// face with a shaft, passes; anything else opens the screen.
pub fn sequencer(held: Option<&str>, kinetic_item: bool, shaft_on_face: bool) -> Option<Answer> {
    (held != Some(WRENCH) && !(kinetic_item && shaft_on_face)).then_some(Answer::Success)
}

/// `NixieTubeBlock.useItemOn` with an item in hand: a name tag with a custom name, a clipboard
/// or a dye is taken; anything else passes.
pub fn nixie(held: &str, named: bool) -> Option<Answer> {
    let display = held == "minecraft:name_tag" && named || held == "create:clipboard";
    (display || crate::dye::DyeColor::of_item(held).is_some()).then_some(Answer::Success)
}

/// `FlapDisplayBlock.useItemOn` on a board with a controller, for a player who does not sneak
/// (a display board in hand is the placement helper's): an empty hand takes back a line's text
/// while the board `running` fast enough, glow ink and a dye are always taken, a name tag
/// with a custom name and a clipboard only while it runs.
pub fn board(held: Option<&str>, named: bool, running: bool) -> Option<Answer> {
    let taken = match held {
        None => running,
        Some("minecraft:glow_ink_sac") => true,
        Some(item) if crate::dye::DyeColor::of_item(item).is_some() => true,
        Some(item) => {
            (item == "minecraft:name_tag" && named || item == "create:clipboard") && running
        }
    };
    taken.then_some(Answer::Success)
}

/// `ServerPlayerGameMode.useItemOn`: whether a click never reaches the block's own use, as a
/// sneaking player's with something in either hand.
pub fn skipped(sneaking: bool, hands_empty: bool) -> bool {
    sneaking && !hands_empty
}

/// What `BeltBlock.useItemOn` does with a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BeltUse {
    /// `applyColor` of a dye, or of water (None), which washes the belt.
    Color(Option<crate::dye::DyeColor>),
    /// `BeltSlicer.useConnector`.
    Connector,
    /// `BeltSlicer.useWrench`.
    Wrench,
    /// A package goes onto the segment.
    Package,
    /// An empty main hand takes the segment's items.
    Take,
    /// A shaft makes a middle segment a pulley.
    Shaft,
    /// `setCasingType`.
    Case(crate::belt::CasingMaterial),
}

/// `BeltBlock.useItemOn`: what a click with `held` is for (`water`: emptying it gives water),
/// on a segment that is `part` of its belt, where `casings` are the addons' casings.
pub fn belt(
    may_build: bool,
    sneaking: bool,
    held: Option<&str>,
    water: bool,
    main_hand: bool,
    part: crate::belt::Part,
    casings: &[crate::belt::CasingMaterial],
) -> Option<BeltUse> {
    if sneaking || !may_build {
        return None;
    }
    let Some(item) = held else {
        return main_hand.then_some(BeltUse::Take);
    };
    let dye = crate::dye::DyeColor::of_item(item);
    if dye.is_some() || water {
        return Some(BeltUse::Color(dye));
    }
    match item {
        crate::belt_connector::ITEM => Some(BeltUse::Connector),
        WRENCH => Some(BeltUse::Wrench),
        "create:shaft" => (part == crate::belt::Part::Middle).then_some(BeltUse::Shaft),
        _ if crate::package::is_package(item) => Some(BeltUse::Package),
        _ => crate::belt::casing_for_item(item, casings).map(BeltUse::Case),
    }
}

/// `SailBlock.useItemOn` on a sail, or a `frame`, with `held`: a sail or a frame is the placement
/// helper's, wherever it finds room; shears and, on a sail, a dye are taken.
pub fn sail(may_build: bool, sneaking: bool, held: &str, frame: bool) -> Option<Answer> {
    let helped = may_build && !sneaking && sail_item(held);
    let dyes = !frame && crate::dye::DyeColor::of_item(held).is_some();
    (helped || held == "minecraft:shears" || dyes).then_some(Answer::Success)
}

/// `SailBlock.PlacementHelper.getItemPredicate`: `AllBlocks.SAIL` or `AllBlocks.SAIL_FRAME`.
pub fn sail_item(item: &str) -> bool {
    matches!(item, "create:white_sail" | "create:sail_frame")
}

/// `TableClothBlock.useItemOn` on the client: any click but one from below.
pub fn table_cloth(from_below: bool) -> Option<Answer> {
    (!from_below).then_some(Answer::Success)
}

/// `DeployerBlock.useItemOn` on a deployer facing `facing`, clicked at `point` (from its
/// centre): its front half, .75 and more from its back, takes any click but the wrench's.
pub fn deployer(wrench: bool, facing: crate::kinetics::Dir, point: [f64; 3]) -> Option<Answer> {
    let normal = facing.offset();
    let along: f64 = (0..3)
        .map(|i| (point[i] + 0.5 * f64::from(normal[i])) * f64::from(normal[i]))
        .sum();
    (!wrench && along.abs() >= 0.75).then_some(Answer::Success)
}

/// What `LitBlazeBurnerBlock.useItemOn` does with a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LitBurnerUse {
    /// A shovel puts the flame out.
    Extinguish,
    /// Soul sand or soul soil turns a regular flame into a soul flame.
    Soul,
}

/// `LitBlazeBurnerBlock.useItemOn` with `held`, on a flame that is `regular` or of souls.
pub fn lit_burner(held: &str, regular: bool) -> Option<LitBurnerUse> {
    if held.ends_with("_shovel") {
        return Some(LitBurnerUse::Extinguish);
    }
    let soul = matches!(held, "minecraft:soul_sand" | "minecraft:soul_soil");
    (regular && soul).then_some(LitBurnerUse::Soul)
}

/// What a hand brings to a blaze burner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BurnerItem {
    Empty,
    Goggles,
    FlintAndSteel,
    CreativeFuel,
    Fuel(crate::burner::Fuel),
    Other,
}

/// `BlazeBurnerBlock.useItemOn` on the client, from what the burner shows: its heat, its
/// `goggles`, whether it is `creative` (`tryUpdateFuel` takes no fuel then) and whether a stock
/// ticker is beside it (`keeper`). The time its fuel has left is the server's, so special fuel on
/// a seething blaze counts as taken.
pub fn blaze_burner(
    heat: crate::fan::Heat,
    goggles: bool,
    creative: bool,
    keeper: bool,
    held: BurnerItem,
) -> Option<Answer> {
    use crate::burner::Fuel;
    use crate::fan::Heat;
    let taken = match held {
        BurnerItem::FlintAndSteel if heat == Heat::None => true,
        _ if heat == Heat::None => false,
        BurnerItem::Goggles => !goggles,
        _ if keeper => true,
        BurnerItem::Empty => goggles,
        BurnerItem::CreativeFuel => true,
        BurnerItem::Fuel(_) if creative => false,
        BurnerItem::Fuel(Fuel::Special) => true,
        BurnerItem::Fuel(Fuel::Normal) => heat != Heat::Seething,
        _ => false,
    };
    taken.then_some(Answer::Success)
}

/// What `ContraptionControlsBlock.useWithoutItem` and the filter slot of the controls and the
/// roller (`ValueSettingsInputHandler`, `FilteringBehaviour.onShortInteract`) do with a click:
/// a wrench passes; a click on the slot of a player who does not sneak is the slot's; a roller
/// and a sneaking player with something held pass; the rest toggles the controls.
pub fn mounted(
    wrench: bool,
    roller: bool,
    on_slot: bool,
    sneaking: bool,
    hand_empty: bool,
) -> Option<Answer> {
    if wrench {
        return None;
    }
    if !sneaking && on_slot {
        return Some(Answer::Success);
    }
    (!roller && !(sneaking && !hand_empty)).then_some(Answer::Success)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blocks of `AllBlocks` whose class extends `KineticBlock`, without the belt and the
    /// backtanks (no `BlockItem` of their name) and the dyed valve handles.
    #[test]
    fn kinetic_items_are_the_block_items_of_creates_kinetic_blocks() {
        let java: std::collections::BTreeSet<&str> = "adjustable_chain_gearshift \
            andesite_encased_cogwheel andesite_encased_large_cogwheel andesite_encased_shaft \
            brass_encased_cogwheel brass_encased_large_cogwheel brass_encased_shaft chain_conveyor \
            clockwork_bearing clutch cogwheel copper_valve_handle creative_motor crushing_wheel \
            cuckoo_clock deployer display_board elevator_pulley encased_chain_drive encased_fan \
            fluid_valve flywheel gantry_carriage gantry_shaft gearbox gearshift hand_crank \
            hose_pulley large_cogwheel large_water_wheel mechanical_arm mechanical_bearing \
            mechanical_crafter mechanical_drill mechanical_mixer mechanical_piston mechanical_press \
            mechanical_pump mechanical_saw metal_girder_encased_shaft millstone \
            mysterious_cuckoo_clock powered_shaft rope_pulley rotation_speed_controller \
            sequenced_gearshift shaft speedometer sticky_mechanical_piston stressometer turntable \
            water_wheel weighted_ejector windmill_bearing"
            .split_whitespace()
            .collect();
        let ours: std::collections::BTreeSet<&str> = crate::Block::ALL
            .iter()
            .filter(|b| !crate::dye::is_valve_handle(**b) || **b == crate::Block::CopperValveHandle)
            .map(|b| b.name())
            .filter(|n| kinetic_item(&format!("create:{n}")))
            .collect();
        assert_eq!(ours, java);
        assert!(kinetic_item("create:vertical_gearbox") && kinetic_item("create:belt_connector"));
        assert!(!kinetic_item("minecraft:stone"));
    }

    #[test]
    fn a_belt_takes_what_its_java_takes() {
        use crate::belt::{ANDESITE_CASING, CasingMaterial, Part};
        use crate::dye::DyeColor;
        let steel = CasingMaterial {
            block: "addon:steel",
            item: "addon:steel_item",
            ..ANDESITE_CASING
        };
        let on = |part, item| belt(true, false, Some(item), false, true, part, &[steel]);
        let middle = |item| on(Part::Middle, item);
        assert_eq!(
            middle("create:andesite_casing"),
            Some(BeltUse::Case(ANDESITE_CASING))
        );
        assert_eq!(middle("addon:steel_item"), Some(BeltUse::Case(steel)));
        assert_eq!(middle("create:copper_casing"), None);
        assert_eq!(
            middle("minecraft:red_dye"),
            Some(BeltUse::Color(Some(DyeColor::Red)))
        );
        assert_eq!(middle("create:shaft"), Some(BeltUse::Shaft));
        assert_eq!(on(Part::End, "create:shaft"), None);
        assert_eq!(middle("create:belt_connector"), Some(BeltUse::Connector));
        assert_eq!(middle("create:wrench"), Some(BeltUse::Wrench));
        assert_eq!(middle("minecraft:stone"), None);
        let empty = |main| belt(true, false, None, false, main, Part::Middle, &[]);
        assert_eq!(empty(true), Some(BeltUse::Take));
        assert_eq!(empty(false), None);
        let casing = Some("create:andesite_casing");
        for (may_build, sneaking) in [(false, false), (true, true)] {
            let used = belt(may_build, sneaking, casing, false, true, Part::Middle, &[]);
            assert_eq!(used, None);
        }
    }

    #[test]
    fn a_sail_takes_sails_shears_and_on_cloth_dye() {
        let sail = |held, frame| super::sail(true, false, held, frame).is_some();
        assert!(sail("create:white_sail", true) && sail("create:sail_frame", false));
        assert!(sail("minecraft:shears", true) && sail("minecraft:shears", false));
        assert!(sail("minecraft:red_dye", false) && !sail("minecraft:red_dye", true));
        assert!(!sail("minecraft:stone", false) && !sail("create:red_sail", false));
        assert_eq!(super::sail(true, true, "create:white_sail", false), None);
        assert_eq!(super::sail(false, false, "create:white_sail", false), None);
    }

    #[test]
    fn a_burner_takes_fuel_goggles_and_its_keepers_clicks() {
        use crate::burner::Fuel;
        use crate::fan::Heat;
        let used = |heat, goggles, keeper, held| {
            blaze_burner(heat, goggles, false, keeper, held) == Some(Answer::Success)
        };
        // A creative burner takes no fuel, only another creative cake.
        let creative =
            |held| blaze_burner(Heat::Kindled, false, true, false, held) == Some(Answer::Success);
        assert!(!creative(BurnerItem::Fuel(Fuel::Normal)));
        assert!(!creative(BurnerItem::Fuel(Fuel::Special)));
        assert!(creative(BurnerItem::CreativeFuel) && !creative(BurnerItem::Other));
        let calm = |held| used(Heat::Smouldering, false, false, held);
        assert!(calm(BurnerItem::Fuel(Fuel::Normal)) && calm(BurnerItem::Goggles));
        assert!(calm(BurnerItem::CreativeFuel) && !calm(BurnerItem::Empty));
        assert!(!calm(BurnerItem::Other) && !calm(BurnerItem::FlintAndSteel));
        let normal = BurnerItem::Fuel(Fuel::Normal);
        assert!(!used(Heat::Seething, false, false, normal));
        assert!(used(Heat::Kindled, true, false, BurnerItem::Empty));
        assert!(!used(Heat::Kindled, true, true, BurnerItem::Goggles));
        assert!(used(Heat::Kindled, false, true, BurnerItem::Other));
        let empty = |held| used(Heat::None, false, true, held);
        assert!(empty(BurnerItem::FlintAndSteel) && !empty(normal));
        assert!(!empty(BurnerItem::Goggles) && !empty(BurnerItem::Empty));
    }

    #[test]
    fn a_deployer_takes_clicks_on_its_front_half() {
        use crate::kinetics::Dir;
        let front = Some(Answer::Success);
        assert_eq!(deployer(false, Dir::South, [0.1, 0.1, 0.5]), front);
        assert_eq!(deployer(false, Dir::North, [0.5, 0.1, -0.3]), front);
        assert_eq!(deployer(false, Dir::South, [0.5, 0.1, 0.2]), None);
        assert_eq!(deployer(true, Dir::South, [0.1, 0.1, 0.5]), None);
    }

    #[test]
    fn a_lit_burner_takes_a_shovel_and_a_regular_flame_soul_sand() {
        let shovel = lit_burner("minecraft:iron_shovel", false);
        assert_eq!(shovel, Some(LitBurnerUse::Extinguish));
        assert_eq!(
            lit_burner("minecraft:soul_sand", true),
            Some(LitBurnerUse::Soul)
        );
        assert_eq!(lit_burner("minecraft:soul_sand", false), None);
        assert_eq!(lit_burner("minecraft:sand", true), None);
    }

    /// `SeatBlock.useItemOn`: SUCCESS for a dye of another colour even when a player sits there
    /// (the colour check comes first), PASS_TO_DEFAULT while sneaking or on a taken seat.
    #[test]
    fn a_seat_takes_every_click_but_a_sneaking_one_and_one_on_a_taken_seat() {
        assert_eq!(seat(false, false, false), Some(Answer::Success));
        assert_eq!(seat(false, true, true), Some(Answer::Success));
        assert_eq!(seat(false, false, true), None);
        assert_eq!(seat(true, true, false), None);
    }

    /// `StationBlock.useItemOn` answers SUCCESS to anything but a sneaking player or a wrench.
    #[test]
    fn a_station_passes_a_sneaking_player_and_the_wrench() {
        assert_eq!(station(false, None), Some(Answer::Success));
        assert_eq!(
            station(false, Some("minecraft:stick")),
            Some(Answer::Success)
        );
        assert_eq!(station(true, None), None);
        assert_eq!(station(false, Some("create:wrench")), None);
    }

    /// `SawBlock.useItemOn` gives its items to an empty hand on a saw facing up, and passes else.
    #[test]
    fn an_upward_saw_answers_an_empty_hand_alone() {
        assert_eq!(saw(true, true), Some(Answer::Success));
        assert_eq!(saw(true, false), None);
        assert_eq!(saw(false, true), None);
        assert_eq!(saw(false, false), None);
    }

    /// The bearings and the elevator pulley fail a player who may not build or sneaks, take an
    /// empty hand's click and pass any item; the rope pulley passes where they fail.
    #[test]
    fn actuators_fail_what_they_may_not_take_and_the_rope_pulley_passes_it() {
        assert_eq!(actuator(false, false, true), Some(Answer::Fail));
        assert_eq!(actuator(true, true, true), Some(Answer::Fail));
        assert_eq!(actuator(true, false, false), None);
        assert_eq!(actuator(true, false, true), Some(Answer::Success));
        assert_eq!(rope_pulley(false, false, true), None);
        assert_eq!(rope_pulley(true, true, true), None);
        assert_eq!(rope_pulley(true, false, false), None);
        assert_eq!(rope_pulley(true, false, true), Some(Answer::Success));
    }

    /// `GantryCarriageBlock.useItemOn` passes what the rope pulley passes, and takes an empty
    /// hand's click to look for its shaft again.
    #[test]
    fn a_gantry_carriage_takes_an_empty_hand_of_a_player_who_may_build() {
        assert_eq!(gantry_carriage(true, false, true), Some(Answer::Success));
        assert_eq!(gantry_carriage(false, false, true), None);
        assert_eq!(gantry_carriage(true, true, true), None);
        assert_eq!(gantry_carriage(true, false, false), None);
    }

    /// An elevator contact passes only the wrench.
    #[test]
    fn an_elevator_contact_passes_only_the_wrench() {
        assert_eq!(elevator_contact(None), Some(Answer::Success));
        assert_eq!(
            elevator_contact(Some("minecraft:stick")),
            Some(Answer::Success)
        );
        assert_eq!(elevator_contact(Some("create:wrench")), None);
    }

    /// `SequencedGearshiftBlock.useItemOn`: a kinetic block held against a shaft passes, the
    /// same block against a face without one opens the screen.
    #[test]
    fn a_sequencer_passes_a_kinetic_block_held_against_its_shaft() {
        assert_eq!(sequencer(None, false, true), Some(Answer::Success));
        assert_eq!(
            sequencer(Some("create:cogwheel"), true, false),
            Some(Answer::Success)
        );
        assert_eq!(sequencer(Some("create:cogwheel"), true, true), None);
        assert_eq!(
            sequencer(Some("minecraft:stone"), false, true),
            Some(Answer::Success)
        );
        assert_eq!(sequencer(Some("create:wrench"), false, false), None);
    }

    /// A nixie tube takes a named tag, a clipboard and a dye; a board takes the dye and the ink
    /// always and the rest while it runs.
    #[test]
    fn nixie_and_board_take_their_items() {
        assert_eq!(nixie("minecraft:name_tag", true), Some(Answer::Success));
        assert_eq!(nixie("minecraft:name_tag", false), None);
        assert_eq!(nixie("create:clipboard", false), Some(Answer::Success));
        assert_eq!(nixie("minecraft:red_dye", false), Some(Answer::Success));
        assert_eq!(nixie("minecraft:stick", true), None);
        assert_eq!(board(None, false, false), None);
        assert_eq!(board(None, false, true), Some(Answer::Success));
        assert_eq!(
            board(Some("minecraft:glow_ink_sac"), false, false),
            Some(Answer::Success)
        );
        assert_eq!(
            board(Some("minecraft:red_dye"), false, false),
            Some(Answer::Success)
        );
        assert_eq!(board(Some("create:clipboard"), false, false), None);
        assert_eq!(
            board(Some("minecraft:name_tag"), true, true),
            Some(Answer::Success)
        );
        assert_eq!(board(Some("minecraft:name_tag"), false, true), None);
        assert_eq!(board(Some("minecraft:stick"), false, true), None);
    }

    /// Controls: the slot takes a standing player's click; a sneaking player holding something
    /// and a roller's click off the slot pass; an empty-handed sneak toggles the controls.
    #[test]
    fn contraption_controls_and_rollers_take_the_slot_and_controls_the_rest() {
        assert_eq!(mounted(true, false, true, false, true), None);
        assert_eq!(
            mounted(false, true, true, false, false),
            Some(Answer::Success)
        );
        assert_eq!(mounted(false, true, false, false, true), None);
        assert_eq!(mounted(false, false, false, true, false), None);
        assert_eq!(
            mounted(false, false, false, true, true),
            Some(Answer::Success)
        );
        assert_eq!(
            mounted(false, false, false, false, false),
            Some(Answer::Success)
        );
        assert_eq!(mounted(false, true, true, true, true), None);
    }
}
