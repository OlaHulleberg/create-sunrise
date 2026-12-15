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

/// `LecternControllerBlock.useItemOn`: sneaking takes the controller off; otherwise a player
/// within reach (`LecternControllerBlockEntity.playerInRange`) uses it.
pub fn lectern(sneaking: bool, in_reach: bool) -> Option<Answer> {
    (sneaking || in_reach).then_some(Answer::Success)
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

    /// `LecternControllerBlock.useItemOn`: a sneaking player's click is taken however far, a
    /// standing one's only within reach.
    #[test]
    fn a_lectern_controller_takes_a_sneaking_click_or_one_within_reach() {
        assert_eq!(lectern(true, false), Some(Answer::Success));
        assert_eq!(lectern(false, true), Some(Answer::Success));
        assert_eq!(lectern(false, false), None);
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
