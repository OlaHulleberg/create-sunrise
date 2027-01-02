//! `BlockEntityConfigurationPacket.handle`: no block takes what a spectator or an adventure
//! player's client sends from its screen.

use super::deployer_clicks::{PLAYER, POS, place, run};
use super::subsystem::Subsystem;
use super::trains::test_server::TestServer;
use super::world::with_world;
use crate::platform::GameMode;
use crate::platform::prelude::PlayersHost as _;

/// `changed` after `message` from players of each game mode, four blocks from the block.
fn configured(
    s: &mut TestServer,
    handler: &dyn Subsystem,
    channel: &str,
    message: &[u8],
    changed: impl Fn() -> bool,
) -> [bool; 4] {
    s.standing.retain(|(uuid, _)| *uuid != PLAYER);
    let at = POS.map(f64::from);
    s.standing.push((PLAYER, [at[0] + 0.5, at[1], at[2] + 4.5]));
    let modes = [
        GameMode::Spectator,
        GameMode::Adventure,
        GameMode::Survival,
        GameMode::Creative,
    ];
    modes.map(|mode| {
        s.set_game_mode(PLAYER, mode);
        let player = s.player(PLAYER).unwrap();
        s.spectators.clear();
        if mode == GameMode::Spectator {
            s.spectators.push(player.entity());
        }
        assert!(handler.client_message(s, player, channel, message));
        changed()
    })
}

const ONLY_BUILDERS: [bool; 4] = [false, false, true, true];

#[test]
fn only_a_player_who_may_build_configures_a_block() {
    const CONTACT: &str =
        "create:elevator_contact[calling=false,facing=north,powered=false,powering=false]";
    const GEARSHIFT: &str =
        "create:sequenced_gearshift[axis_along_first=true,facing=up,state=0,vertical=false]";
    const SWITCH: &str =
        "create:stockpile_switch[facing=north,inverted=false,level=0,target=floor]";
    run(
        "glue::configure_tests::only_a_player_who_may_build_configures_a_block",
        &[(CONTACT, 0), (GEARSHIFT, 0), (SWITCH, 0)],
        &[],
        |s| {
            let mut pos = Vec::new();
            super::trains::gui::put_pos(&mut pos, POS);

            place(s, POS, CONTACT);
            let mut m = pos.clone();
            super::trains::gui::put_str(&mut m, "7");
            super::trains::gui::put_str(&mut m, "Seventh");
            m.push(0);
            let named = || {
                with_world(|w| w.dims[0].lifts.contacts.get(&POS).map(|c| c.short.clone()))
                    .flatten()
                    .is_some_and(|n| n == "7")
            };
            let contact = configured(
                s,
                &super::display::Display,
                "create:elevator_contact",
                &m,
                named,
            );
            assert_eq!(contact, ONLY_BUILDERS, "elevator contact");

            place(s, POS, GEARSHIFT);
            let list = [create_engine::sequencer::Instruction::new(
                create_engine::sequencer::Kind::Delay,
                30,
            )];
            let words = create_engine::sequencer::encode(&list);
            let words = POS.iter().chain(&words).flat_map(|w| w.to_le_bytes());
            let m: Vec<u8> = words.collect();
            let set = || {
                with_world(|w| w.sequencer_instructions(0, POS))
                    .flatten()
                    .as_deref()
                    == Some(&list)
            };
            let gearshift = configured(
                s,
                &super::kinetics::Kinetics,
                super::sequencer::CHANNEL,
                &m,
                set,
            );
            assert_eq!(gearshift, ONLY_BUILDERS, "sequenced gearshift");

            place(s, POS, SWITCH);
            let mut m = vec![0];
            m.extend(&pos);
            for v in [3i32, 9] {
                m.extend(v.to_le_bytes());
            }
            m.extend([0, 0]);
            let set = || {
                with_world(|w| w.dims[0].detectors.switches.get(&POS).map(|s| s.on_above)).flatten()
                    == Some(9)
            };
            let switch = configured(
                s,
                &super::redstone::Redstone,
                "create:threshold_switch",
                &m,
                set,
            );
            assert_eq!(switch, ONLY_BUILDERS, "threshold switch");
        },
    );
}

/// `ValueSettingsPacket` asks no more than every other one: 20 blocks past the player's reach.
#[test]
fn a_value_box_takes_a_pick_from_as_far_as_any_screen() {
    const MOTOR: &str = "create:creative_motor[facing=east]";
    run(
        "glue::configure_tests::a_value_box_takes_a_pick_from_as_far_as_any_screen",
        &[],
        &[],
        |s| {
            place(s, POS, MOTOR);
            let player = s.player(PLAYER).unwrap();
            let at = POS.map(f64::from);
            for (blocks, speed) in [(12.0, 32), (26.0, 64)] {
                s.standing.retain(|(uuid, _)| *uuid != PLAYER);
                s.standing
                    .push((PLAYER, [at[0] + 0.5, at[1], at[2] + 1.0 + blocks]));
                let words = POS.into_iter().chain([1, speed, 0]);
                let m: Vec<u8> = words.flat_map(i32::to_le_bytes).collect();
                let channel = super::interaction::values::VALUE_SETTINGS;
                assert!(super::interaction::Interaction.client_message(s, player, channel, &m));
                let now = with_world(|w| w.motor_setting(0, POS)).flatten();
                assert_eq!(now, Some(32.0), "from {blocks} blocks");
            }
        },
    );
}
