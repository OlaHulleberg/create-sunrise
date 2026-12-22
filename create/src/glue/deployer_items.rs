//! Create's items used and blocks punched by a deployer, beside a player.

use super::deployer_clicks::{FAKE, PLAYER, POS, clear, middle, place, run};
use super::trains::test_server::{BlockUse, TestServer};
use super::world::with_world;
use crate::platform::__private::{OnBlockPlacedByCall, UseItemCall, UseOnCall};
use crate::platform::{BlockHit, Hand, HostSide, InteractionResult, ItemStack};
use create_engine::deployer::{Deployer, Mode};
use create_engine::kinetics::Dir;

const ABOVE: [i32; 3] = [POS[0], POS[1] + 1, POS[2]];
const LINK: &str = "create:display_link[facing=up,powered=false]";

/// `useOn` with `stack` on the top of [`POS`], and what the hand holds then.
fn use_on(
    s: &mut TestServer,
    uuid: u128,
    stack: &ItemStack,
) -> (Option<InteractionResult>, Option<ItemStack>) {
    s.act(uuid, Some(stack));
    let (pos, face, point) = middle(Dir::Up);
    let mut result = None;
    crate::platform::dispatch_use_on(
        HostSide::Server(s),
        UseOnCall {
            stack,
            pos,
            face: face.offset(),
            hand: Hand::Main,
            hit: BlockHit::new(point, face.offset(), false),
            player: uuid,
            player_entity_id: 0,
            result: &mut result,
        },
    );
    (result, in_hand(s, uuid))
}

/// `use` with `stack`, and what the hand holds then.
fn use_item(
    s: &mut TestServer,
    uuid: u128,
    stack: &ItemStack,
) -> (Option<InteractionResult>, Option<ItemStack>) {
    s.act(uuid, Some(stack));
    let mut result = None;
    crate::platform::dispatch_use_item(
        HostSide::Server(s),
        UseItemCall {
            stack,
            hand: Hand::Main,
            player: uuid,
            player_entity_id: 0,
            result: &mut result,
        },
    );
    (result, in_hand(s, uuid))
}

/// The game placing the display link `stack` of the player `uuid`'s last use on top of [`POS`].
fn link_placed(s: &mut TestServer, uuid: u128, stack: &ItemStack) {
    clear(s, ABOVE);
    place(s, ABOVE, LINK);
    let state = s.level().block_state(ABOVE).unwrap();
    let level = s.level().level;
    let placer = crate::glue::player_of(s, uuid);
    crate::platform::dispatch_on_block_placed_by(
        s,
        OnBlockPlacedByCall {
            stack,
            placer,
            level,
            pos: ABOVE,
            state,
            face: crate::platform::BlockFace::Up,
            click: middle(Dir::Up).2,
        },
    );
}

fn in_hand(s: &TestServer, uuid: u128) -> Option<ItemStack> {
    let player = crate::glue::player_of(s, uuid).unwrap();
    crate::glue::items::held(s, player, Hand::Main)
}

/// A deployer two above [`POS`] punches it holding `held`: what it holds then and the rest it got.
fn punch(s: &mut TestServer, held: Option<&ItemStack>) -> (Deployer, Vec<ItemStack>) {
    let mut d = Deployer {
        mode: Mode::Punch,
        ..Deployer::default()
    };
    crate::glue::processing::set_deployer_held(s, &mut d, held);
    let mut lv = s.level();
    let at = [POS[0], POS[1] + 2, POS[2]];
    let other = crate::glue::processing::activate_deployer(&mut lv, at, Dir::Down, &mut d, 1);
    (d, other)
}

#[test]
fn a_wrench_takes_the_click() {
    const GEARBOX: &str = "create:gearbox[axis=x]";
    run(
        "glue::deployer_items::a_wrench_takes_the_click",
        &[(GEARBOX, 0)],
        &[],
        |s| {
            place(s, POS, GEARBOX);
            let wrench = s.stack("create:wrench", 1);
            for uuid in [PLAYER, FAKE] {
                let (result, _) = use_on(s, uuid, &wrench);
                assert_eq!(result, Some(InteractionResult::Success), "{uuid:x}");
            }
        },
    );
}

#[test]
fn items_with_a_screen_are_used_and_open_none() {
    run(
        "glue::deployer_items::items_with_a_screen_are_used_and_open_none",
        &[],
        &[],
        |s| {
            for id in [
                "create:filter",
                "create:attribute_filter",
                "create:package_filter",
                "create:schedule",
                "create:clipboard",
            ] {
                let stack = s.stack(id, 1);
                let (result, held) = use_item(s, FAKE, &stack);
                assert!(result.is_some_and(|r| r.consumes_action()), "{id}");
                assert_eq!(held.map(|h| h.item()), Some(stack.item()), "{id}");
            }
        },
    );
}

#[test]
fn a_belt_connector_remembers_the_shaft() {
    const SHAFT: &str = "create:shaft[axis=z,waterlogged=false]";
    run(
        "glue::deployer_items::a_belt_connector_remembers_the_shaft",
        &[(SHAFT, 0)],
        &[],
        |s| {
            place(s, POS, SHAFT);
            let belt = s.stack("create:belt_connector", 2);
            let [a, b] = [PLAYER, FAKE].map(|uuid| use_on(s, uuid, &belt));
            assert_eq!(a.0, Some(InteractionResult::Success));
            assert_ne!(a.1.as_ref(), Some(&belt));
            assert_eq!(a, b);
        },
    );
}

#[test]
fn a_display_link_is_placed_without_its_selection() {
    run(
        "glue::deployer_items::a_display_link_is_placed_without_its_selection",
        &[(LINK, 0)],
        &[],
        |s| {
            place(s, POS, "minecraft:stone");
            let link = s.stack("create:display_link", 2);
            for uuid in [PLAYER, FAKE] {
                let (result, picked) = use_on(s, uuid, &link);
                assert!(result.is_some_and(|r| r.consumes_action()), "{uuid:x}");
                let picked = picked.unwrap();
                assert_ne!(picked, link, "{uuid:x}");
                assert_eq!(use_on(s, uuid, &picked).0, None, "{uuid:x}");
                link_placed(s, uuid, &picked);
                assert_eq!(in_hand(s, uuid), Some(link.clone()), "{uuid:x}");
            }
        },
    );
}

#[test]
fn a_display_link_keeps_its_target_when_the_next_is_refused() {
    const TARGET: [i32; 3] = [POS[0] + 5, POS[1], POS[2]];
    run(
        "glue::deployer_items::a_display_link_keeps_its_target_when_the_next_is_refused",
        &[(LINK, 0)],
        &[],
        |s| {
            use crate::platform::Tag;
            let offset = || with_world(|w| w.dims[0].displays.links[&ABOVE].target_offset).unwrap();
            let tick = |s: &mut TestServer| crate::glue::display::tick_displays(&mut s.level());
            place(s, POS, "minecraft:stone");
            for uuid in [PLAYER, FAKE] {
                clear(s, ABOVE);
                let mut stack = s.stack("create:display_link", 2);
                let picked = Tag::Compound(
                    [
                        ("selected_pos".into(), Tag::IntArray(TARGET.to_vec())),
                        (
                            "selected_dim".into(),
                            Tag::String("minecraft:overworld".into()),
                        ),
                    ]
                    .into(),
                );
                let key = "create:click_to_link_data";
                crate::glue::items::set_custom(&mut stack, &[(key, Some(picked))]);
                assert_eq!(use_on(s, uuid, &stack).0, None);
                link_placed(s, uuid, &stack);
                tick(s);
                assert_eq!(offset(), [5, -1, 0], "{uuid:x}");
                // The next one picks the block under it, and the game finds no room for it.
                let (_, next) = use_on(s, uuid, &in_hand(s, uuid).unwrap());
                let next = next.unwrap();
                assert_eq!(use_on(s, uuid, &next).0, None);
                tick(s);
                assert_eq!(offset(), [5, -1, 0], "{uuid:x}");
                // Refused and then placed within one tick: the target is the placed one's.
                clear(s, ABOVE);
                assert_eq!(use_on(s, uuid, &next).0, None);
                assert_eq!(use_on(s, uuid, &stack).0, None);
                link_placed(s, uuid, &stack);
                tick(s);
                assert_eq!(offset(), [5, -1, 0], "{uuid:x}");
            }
        },
    );
}

/// `stack` with Unbreaking, which the test server lets spare it every time.
fn enchanted(stack: &crate::platform::ItemStack) -> crate::platform::ItemStack {
    use crate::platform::{Compound, Tag};
    let mut patch = stack
        .components()
        .map_or_else(Compound::new, |c| c.as_nbt().clone());
    let levels = Compound::from([("minecraft:unbreaking".into(), Tag::Int(3))]);
    patch.insert("minecraft:enchantments".into(), Tag::Compound(levels));
    let mut stack = stack.clone();
    stack.set_components(patch).unwrap();
    stack
}

/// `SandPaperItem.finishUsingItem` and `useOn` in a player's hand: the game's wear.
#[test]
fn a_player_s_sand_paper_wears_as_the_game_wears_it() {
    run(
        "glue::deployer_items::a_player_s_sand_paper_wears_as_the_game_wears_it",
        &[],
        &[],
        |s| {
            use crate::platform::{GameMode, Tag};
            let coal = s.stack("minecraft:coal", 1);
            let nbt = coal.to_nbt(s).unwrap();
            let mut plain = s.stack("create:sand_paper", 1);
            plain.set_damage(7);
            for (mode, paper, breaks) in [
                (GameMode::Survival, plain.clone(), true),
                (GameMode::Survival, enchanted(&plain), false),
                (GameMode::Creative, plain.clone(), false),
            ] {
                s.set_game_mode(PLAYER, mode);
                let mut full = paper.clone();
                let holds = Some(Tag::Compound(nbt.clone()));
                let key = "create:sand_paper_polishing";
                crate::glue::items::set_custom(&mut full, &[(key, holds)]);
                s.act(PLAYER, Some(&full));
                let left = crate::glue::items::sandpaper::finish_for_test(s, PLAYER);
                assert_eq!(left.is_none(), breaks, "{mode:?} {paper:?}");
                assert_eq!(left.map_or(7, |p| p.damage()), 7);
                assert_eq!(in_hand(s, PLAYER).is_none(), breaks);
            }
        },
    );
}

#[test]
fn a_sand_paper_that_breaks_leaves_the_hand_empty() {
    run(
        "glue::deployer_items::a_sand_paper_that_breaks_leaves_the_hand_empty",
        &[],
        &[],
        |s| {
            use crate::platform::Tag;
            place(s, POS, "minecraft:stone");
            let nbt = s.stack("minecraft:coal", 1).to_nbt(s).unwrap();
            let mut paper = s.stack("create:sand_paper", 1);
            let key = "create:sand_paper_polishing";
            crate::glue::items::set_custom(&mut paper, &[(key, Some(Tag::Compound(nbt)))]);
            let one = ("create:sand_paper".to_owned(), 1);
            let mut spared = enchanted(&paper);
            for (damage, left, enchanted) in [
                (6, Some(one.clone()), false),
                (7, None, false),
                (7, Some(one), true),
            ] {
                let paper = if enchanted { &mut spared } else { &mut paper };
                paper.set_damage(damage);
                let mut d = Deployer::default();
                crate::glue::processing::set_deployer_held(s, &mut d, Some(&*paper));
                let at = [POS[0], POS[1] + 2, POS[2]];
                let activate = crate::glue::processing::activate_deployer;
                let other = activate(&mut s.level(), at, Dir::Down, &mut d, 1);
                assert!(other.is_empty());
                assert_eq!(d.held, left);
                let [(1, coal)] = &d.inventory[..] else {
                    panic!("{:?}", d.inventory);
                };
                assert_eq!((coal.item.as_str(), coal.count), ("minecraft:coal", 1));
            }
        },
    );
}

#[test]
fn a_sand_paper_is_done_at_once() {
    run(
        "glue::deployer_items::a_sand_paper_is_done_at_once",
        &[],
        &[],
        |s| {
            use crate::platform::Tag;
            let quartz = s.stack("minecraft:coal", 1);
            let mut paper = s.stack("create:sand_paper", 1);
            let finish = crate::glue::items::sandpaper::finish;
            assert!(finish(s, &paper).is_none());
            let nbt = quartz.to_nbt(s).unwrap();
            let key = "create:sand_paper_polishing";
            crate::glue::items::set_custom(&mut paper, &[(key, Some(Tag::Compound(nbt)))]);
            paper.set_damage(7);
            let done = finish(s, &paper).unwrap();
            assert_eq!(done.paper.damage(), 7, "it wears once the result is given");
            assert!(finish(s, &done.paper).is_none());
            // With no recipe it comes back as it was.
            assert_eq!([done.item, done.result], [quartz.clone(), quartz]);
        },
    );
}

#[test]
fn a_sliding_door_takes_the_click() {
    const DOOR: &str = "create:train_door[facing=north,half=upper,hinge=left,open=false,powered=false,visible=true]";
    run(
        "glue::deployer_items::a_sliding_door_takes_the_click",
        &[(DOOR, 0)],
        &[],
        |s| {
            place(s, POS, DOOR);
            let uses: &[BlockUse] = &[|h, _, c| crate::glue::blocks::use_without_item(h, c)];
            for uuid in [PLAYER, FAKE] {
                let result = s.click(uuid, None, middle(Dir::Up), uses);
                assert!(result.consumes_action(), "{uuid:x}");
            }
        },
    );
}

#[test]
fn a_toolbox_a_postbox_and_a_frogport_pass() {
    const BLOCKS: [&str; 3] = [
        "create:brown_toolbox[facing=north,open=false,waterlogged=false]",
        "create:white_postbox[facing=north,open=false,waterlogged=false]",
        "create:package_frogport[facing=north,open=false]",
    ];
    run(
        "glue::deployer_items::a_toolbox_a_postbox_and_a_frogport_pass",
        &[(BLOCKS[0], 0), (BLOCKS[1], 0), (BLOCKS[2], 0)],
        &[],
        |s| {
            // `None` would have the game open a menu of its own.
            let uses: [&[BlockUse]; 2] = [
                &[
                    |h, _, c| crate::glue::blocks::use_item_on(h, c),
                    |h, _, c| Some(crate::glue::blocks::use_without_item(h, c).expect("a menu")),
                ],
                &[|h, _, c| Some(crate::glue::packages::use_port(h, c).expect("a menu"))],
            ];
            let clipboard = s.stack("create:clipboard", 1);
            for (block, uses) in BLOCKS.into_iter().zip([uses[0], uses[0], uses[1]]) {
                place(s, POS, block);
                for held in [None, Some(&clipboard)] {
                    let result = s.click(FAKE, held, middle(Dir::Up), uses);
                    assert_eq!(result, InteractionResult::Pass, "{block}");
                }
                assert_eq!(in_hand(s, FAKE), Some(clipboard.clone()), "{block}");
            }
        },
    );
}

#[test]
fn a_punch_takes_a_placard_s_item() {
    const PLACARD: &str = "create:placard[face=floor,facing=north,powered=false,waterlogged=false]";
    run(
        "glue::deployer_items::a_punch_takes_a_placard_s_item",
        &[(PLACARD, 0)],
        &[],
        |s| {
            place(s, POS, PLACARD);
            let coal = s.stack("minecraft:coal", 1);
            let uses: &[BlockUse] = &[crate::glue::decor::clicks::use_item];
            let result = s.click(PLAYER, Some(&coal), middle(Dir::Up), uses);
            assert!(result.consumes_action());
            let mut d = Deployer::default();
            let above = [POS[0], POS[1] + 2, POS[2]];
            let other = crate::glue::processing::deployer_attacks(
                &mut s.level(),
                above,
                Dir::Down,
                &mut d,
                POS,
            );
            assert_eq!(d.held, Some(("minecraft:coal".to_owned(), 1)));
            assert!(other.is_empty() && s.carried(FAKE).is_empty());
            // The placard is empty now.
            let result = s.click(PLAYER, Some(&coal), middle(Dir::Up), uses);
            assert!(result.consumes_action());
        },
    );
}

#[test]
fn a_punch_pastes_a_clipboard_s_settings() {
    const CHUTE: &str = "create:smart_chute[powered=false]";
    run(
        "glue::deployer_items::a_punch_pastes_a_clipboard_s_settings",
        &[(CHUTE, 0)],
        &[],
        |s| {
            let filled = || with_world(|w| w.dims[0].chute_filters.contains_key(&POS)).unwrap();
            place(s, POS, CHUTE);
            let coal = s.stack("minecraft:coal", 1);
            let uses: &[BlockUse] = &[crate::glue::logistics::use_block];
            let clipboard = s.stack("create:clipboard", 1);
            s.click(FAKE, Some(&coal), middle(Dir::North), uses);
            assert!(filled());
            s.click(FAKE, Some(&clipboard), middle(Dir::North), uses);
            let copied = in_hand(s, FAKE).unwrap();
            s.click(FAKE, None, middle(Dir::North), uses);
            assert!(!filled());
            let (d, other) = punch(s, Some(&copied));
            assert!(filled());
            assert_eq!(d.held, Some(("create:clipboard".to_owned(), 1)));
            assert!(d.breaking.is_none() && other.is_empty());
        },
    );
}
