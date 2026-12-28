//! The goggle and hover texts of blocks whose contents their clients aren't told
//! (`create_engine::hover`): the client asks about the block, or the derailed train, it looks at,
//! again every few ticks, and shows the last answer.

use super::super::items;
use super::super::logistics::items as stacks;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use super::super::{net, trains};
use crate::glue::lang::{Shown, translated_with};
use crate::platform::{
    ClientHost, Compound, CrosshairTarget, Host, ItemStack, PlayerRef, ServerHost,
};
use create_engine::Block;
use create_engine::hover::{Entry, Facts, Hover, Piece, Stack, Target, asks, has_hovering, hover};
use create_engine::language::Language as _;
use create_engine::tank::Fluid;
use std::cell::RefCell;
use std::collections::HashMap;

pub(super) const CHANNEL: &str = "create:hover";
/// The ticks between two questions about the same thing.
const AGAIN: u32 = 5;
/// How far from a player a block may be that they ask about.
const RANGE: f64 = 64.0;
/// The most of a player's questions answered in a tick; their client asks again for the rest.
const MOST_A_TICK: u32 = 2;

thread_local! {
    /// The questions answered in this tick, by player.
    static ANSWERED: RefCell<HashMap<u128, u32>> = RefCell::default();
}

/// The server tick starts.
pub(crate) fn begin_tick() {
    ANSWERED.with_borrow_mut(HashMap::clear);
}

// The server

/// `stack` by what its description name reads (`Item.getDescriptionId`), and its count: a name
/// given on an anvil doesn't show.
fn described(host: &dyn Host, stack: &ItemStack, count: u32) -> Stack {
    let mut plain = ItemStack::of(stack.item());
    let kept: Compound = stack
        .components()
        .map(|c| {
            [stacks::POTION_CONTENTS, "minecraft:base_color"]
                .into_iter()
                .filter_map(|k| Some((k.into(), c.as_nbt().get(&k.into())?.clone())))
                .collect()
        })
        .unwrap_or_default();
    if !kept.is_empty() {
        let _ = plain.set_components(kept);
    }
    (stacks::key_of(host, &plain), count)
}

fn facts(lv: &ServerLevel<'_>, pos: [i32; 3], player: PlayerRef) -> Option<Facts> {
    let (dim, host) = (lv.dim, &*lv.host);
    let of = |s: &ItemStack| described(host, s, s.count());
    Some(match lv.info(pos)?.0 {
        Block::Basin => {
            let slots = lv
                .slots(pos, create_engine::basin::SLOTS)
                .unwrap_or_default();
            let tanks = super::super::processing::basin::basin_tanks(dim, pos);
            Facts::Basin {
                items: slots.iter().flatten().map(of).collect(),
                fluids: tanks
                    .output
                    .into_iter()
                    .chain(tanks.input)
                    .flatten()
                    .filter(|(_, n)| *n > 0)
                    .map(|(f, n)| (f.key(), n))
                    .collect(),
            }
        }
        Block::Deployer => {
            let (d, speed) = with_world(|w| {
                let d = w.dims[dim].deployers.get(&pos)?.clone();
                Some((d, w.speed(dim, pos).unwrap_or(0.0)))
            })??;
            let held = super::super::processing::deployer_held_stack(&d, |id, n| {
                stacks::stack_of(host, id, n)
            });
            Facts::Deployer {
                using: d.mode == create_engine::deployer::Mode::Use,
                held: held.as_ref().map(of),
                speed,
                overflow: super::super::processing::handler_slots(lv, pos) > 1,
            }
        }
        Block::MechanicalArm => with_world(|w| {
            let arm = w.dims[dim].arms.arms.get(&pos)?;
            Some(Facts::Arm {
                targets: !(arm.inputs.is_empty() && arm.outputs.is_empty()),
            })
        })??,
        Block::HosePulley => with_world(|w| {
            let hose = w.dims[dim].plumbing.hoses.get(&pos)?;
            Some(Facts::HosePulley {
                infinite: hose.filler.infinite || hose.drainer.infinite,
            })
        })??,
        Block::Chute | Block::SmartChute => {
            let (pull, push) = super::super::logistics::chute::fans(lv, pos);
            Facts::Chute {
                pull,
                push,
                item: super::super::logistics::chute::chute_stack(lv, pos)
                    .as_ref()
                    .map(of),
            }
        }
        Block::BrassTunnel => Facts::BrassTunnel {
            stacks: super::super::logistics::tunnel::group_stacks(lv, pos)
                .iter()
                .map(of)
                .collect(),
        },
        Block::PackageFrogport => super::super::packages::with(dim, |pk| {
            Some(Facts::Frogport {
                failed_export: pk.ports.get(&pos)?.failed_export,
            })
        })?,
        Block::StockTicker => Facts::StockTicker {
            payments: super::super::stock::payments_for(dim, pos, player)
                .iter()
                .map(|(s, n)| described(host, s, *n))
                .collect(),
        },
        _ => return None,
    })
}

/// A client's question, answered with the lines of what it looks at: a block in the player's
/// level and near them, or a train.
pub(super) fn from_client(host: &mut dyn ServerHost, player: PlayerRef, data: &[u8]) {
    let Some(target) = Target::decode(data) else {
        return;
    };
    let answered = ANSWERED.with_borrow_mut(|a| {
        let n = a.entry(player.uuid()).or_default();
        *n += 1;
        *n
    });
    if answered > MOST_A_TICK {
        return;
    }
    let told = match target {
        Target::Train(id) => with_world(|w| {
            let t = w.railway.trains.iter().find(|t| t.id == id)?;
            Some(Facts::Train {
                derailed: t.train.off_track(),
            })
        })
        .flatten(),
        Target::Block(pos) => (|| {
            let at = player.entity().position(&*host)?;
            let near = |i: usize| (at[i] - f64::from(pos[i])).abs() <= RANGE;
            if !(0..3).all(near) {
                return None;
            }
            let dimension = player.dimension(&*host)?.to_string();
            let lv = ServerLevel::new(host, &dimension)?;
            lv.is_loaded(pos).then(|| facts(&lv, pos, player))?
        })(),
    };
    let told = told.map(hover).unwrap_or_default();
    net::send_to_player(host, player, CHANNEL, &told.encode(target));
}

// The client

#[derive(Default)]
struct Looking {
    /// What was last asked about, and the ticks since.
    at: Option<(Target, u32)>,
    told: Option<Hover>,
}

thread_local! {
    static LOOKING: RefCell<Looking> = RefCell::new(Looking::default());
}

pub(super) fn reset() {
    LOOKING.with_borrow_mut(|l| *l = Looking::default());
}

pub(super) fn from_server(data: &[u8]) {
    let Some((target, told)) = Hover::decode(data) else {
        return;
    };
    LOOKING.with_borrow_mut(|l| {
        if l.at.is_some_and(|(at, _)| at == target) {
            l.told = Some(told);
        }
    });
}

/// What the server last told of `target`, while it is what the client asks about.
pub(super) fn told(target: Target) -> Option<Hover> {
    LOOKING.with_borrow(|l| {
        let (at, _) = l.at?;
        (at == target).then(|| l.told.clone())?
    })
}

/// The train whose texts the client asks for (`TrainRelocator.addToTooltip`), if any.
pub(super) fn told_train() -> Option<Hover> {
    LOOKING.with_borrow(|l| match l.at? {
        (Target::Train(_), _) => l.told.clone(),
        _ => None,
    })
}

/// What to ask about: the block under the crosshair, or behind a block without texts of its own
/// the train the player's ray meets.
fn target(host: &dyn ClientHost) -> Option<Target> {
    let player = host.local_player()?;
    if player.is_spectator(host) == Some(true) {
        return None;
    }
    if let Some(CrosshairTarget::Block { pos, state, .. }) = host.crosshair_target()
        && let Some((block, _)) = super::super::client_state(host, state)
    {
        if asks(
            block,
            super::super::goggles::is_wearing_goggles(host, player),
        ) {
            return Some(Target::Block([pos.x, pos.y, pos.z]));
        }
        if has_hovering(block) {
            return None;
        }
    }
    if player.entity().is_passenger(host) == Some(true) {
        return None;
    }
    trains::looked_at(host).map(Target::Train)
}

pub(super) fn tick(host: &mut dyn ClientHost) {
    let now = target(&*host);
    let ask = LOOKING.with_borrow_mut(|l| {
        let Some(now) = now else {
            *l = Looking::default();
            return None;
        };
        match &mut l.at {
            Some((at, ticks)) if *at == now => {
                *ticks += 1;
                if *ticks < AGAIN {
                    return None;
                }
                *ticks = 0;
            }
            _ => {
                *l = Looking {
                    at: Some((now, 0)),
                    told: None,
                };
            }
        }
        Some(now)
    });
    if let Some(target) = ask {
        net::send_to_server(host, CHANNEL, &target.encode());
    }
}

fn text(host: &dyn ClientHost, piece: &Piece) -> String {
    match piece {
        Piece::Text(t) => t.clone(),
        Piece::Item(id) => stacks::stack_of(host, id, 1)
            .map(|s| crate::glue::item_name(host, &s))
            .unwrap_or_default(),
        Piece::Fluid(key) => Fluid::of_key(key)
            .map(|f| Shown(host).fluid(f))
            .unwrap_or_default(),
        Piece::Number(n) => Shown(host).number(f64::from(*n)),
        Piece::Key(key, args) => {
            let args: Vec<String> = args.iter().map(|a| text(host, a)).collect();
            translated_with(
                host,
                key,
                &args.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        }
    }
}

/// Lines of coloured text.
type Lines = Vec<Vec<(String, u32)>>;

/// `entries` in the client's language, a hint's text cut by `cut`.
pub(super) fn lines(
    host: &dyn ClientHost,
    entries: &[Entry],
    cut: &dyn Fn(&str) -> Lines,
) -> Lines {
    let mut out = Vec::new();
    for e in entries {
        match e {
            Entry::Line(indent, pieces) => out.push(create_engine::gauge::goggles(
                usize::from(*indent),
                pieces.iter().map(|(p, c)| (text(host, p), *c)).collect(),
            )),
            Entry::Hint(key) => {
                let title = Piece::Key(format!("{key}.title"), Vec::new());
                out.push(create_engine::gauge::goggles(
                    0,
                    vec![(text(host, &title), 0xFF_AA00)],
                ));
                out.extend(cut(&text(host, &Piece::Key(key.clone(), Vec::new()))));
            }
        }
    }
    out
}

/// Whether an arm's hint waits: not while the player sneaks (`ArmBlockEntity.addToTooltip`).
pub(super) fn hidden(host: &dyn ClientHost, block: Block) -> bool {
    block == Block::MechanicalArm
        && host
            .local_player()
            .is_some_and(|p| items::sneaking(host, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::deployer_clicks::{PLAYER, POS, place, run};
    use crate::glue::trains::test_server::TestServer;

    const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
    const CHUTE: &str = "create:chute[facing=down,shape=normal,waterlogged=false]";
    const WHEEL: &str = "create:large_water_wheel[axis=x,extension=false]";
    const FRAME: &str = "create:water_wheel_structure[facing=down]";

    /// What the server answers `PLAYER` about `target`.
    fn answer(s: &mut TestServer, target: Target) -> Option<Hover> {
        s.sent.clear();
        begin_tick();
        s.standing.push((PLAYER, POS.map(f64::from)));
        let player = crate::glue::player_of(s, PLAYER).unwrap();
        from_client(s, player, &target.encode());
        let (to, channel, data) = s.sent.pop()?;
        assert_eq!((to, channel.as_str()), (PLAYER, CHANNEL));
        let (about, told) = Hover::decode(&data)?;
        assert_eq!(about, target);
        Some(told)
    }

    #[test]
    fn a_player_is_answered_twice_a_tick() {
        run(
            "glue::interaction::hover::tests::a_player_is_answered_twice_a_tick",
            &[(DEPLOYER, 0)],
            &[],
            |s| {
                place(s, POS, DEPLOYER);
                let target = Target::Block(POS);
                assert!(answer(s, target).is_some());
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                for _ in 0..5 {
                    from_client(s, player, &target.encode());
                }
                assert_eq!(s.sent.len(), 1);
                begin_tick();
                from_client(s, player, &target.encode());
                assert_eq!(s.sent.len(), 2);
            },
        );
    }

    #[test]
    fn a_deployer_answers_with_its_hand_under_its_plain_name() {
        run(
            "glue::interaction::hover::tests::a_deployer_answers_with_its_hand_under_its_plain_name",
            &[(DEPLOYER, 0)],
            &[],
            |s| {
                place(s, POS, DEPLOYER);
                let mut held = s.stack("minecraft:stone", 3);
                let name = crate::platform::Tag::String("Bob".into());
                held.set_components(Compound::from([("minecraft:custom_name".into(), name)]))
                    .unwrap();
                let mut d = create_engine::deployer::Deployer::default();
                crate::glue::processing::set_deployer_held(s, &mut d, Some(&held));
                with_world(|w| w.set_deployer(0, POS, d));
                let expected = hover(Facts::Deployer {
                    using: true,
                    held: Some(("minecraft:stone".into(), 3)),
                    speed: 0.0,
                    overflow: false,
                });
                assert_eq!(answer(s, Target::Block(POS)), Some(expected));
            },
        );
    }

    #[test]
    fn only_blocks_near_the_player_answer() {
        run(
            "glue::interaction::hover::tests::only_blocks_near_the_player_answer",
            &[(CHUTE, 0)],
            &[],
            |s| {
                let far = [POS[0] + 200, POS[1], POS[2]];
                for pos in [POS, far] {
                    place(s, pos, CHUTE);
                }
                let told = answer(s, Target::Block(POS)).unwrap();
                assert_eq!(told.goggles.len(), 3);
                assert_eq!(answer(s, Target::Block(far)), Some(Hover::default()));
                assert_eq!(answer(s, Target::Train(9)), Some(Hover::default()));
                let player = crate::glue::player_of(s, PLAYER).unwrap();
                s.sent.clear();
                from_client(s, player, &[7]);
                assert!(s.sent.is_empty());
            },
        );
    }

    #[test]
    fn an_answer_about_something_else_is_dropped() {
        let (here, there) = (Target::Block(POS), Target::Train(4));
        let hint = hover(Facts::Train { derailed: true });
        LOOKING.with_borrow_mut(|l| l.at = Some((here, 0)));
        from_server(&hint.encode(there));
        assert_eq!(told(here), None);
        from_server(&hint.encode(here));
        assert_eq!(told(here), Some(hint.clone()));
        assert_eq!(told(there), None);
        assert_eq!(told_train(), None);
        LOOKING.with_borrow_mut(|l| l.at = Some((there, 0)));
        from_server(&hint.encode(there));
        assert_eq!(told_train(), Some(hint));
        reset();
        assert_eq!(told_train(), None);
    }

    /// The overlay's text for `PLAYER` with goggles on, looking at `pos`.
    pub(super) fn overlay(s: TestServer, pos: [i32; 3], state: &str) -> (Vec<String>, TestServer) {
        use crate::glue::interaction::{TestClient, hud};
        let player = crate::glue::player_of(&s, PLAYER).unwrap();
        let head = Some(s.stack("create:goggles", 1));
        let target = Some(hud::tests::block_target(pos, s.state(state)));
        let client = TestClient {
            server: s,
            player,
            head,
            main_hand: None,
            target,
        };
        (hud::tests::overlay_text(&client), client.server)
    }

    #[test]
    fn every_overstressed_part_says_so_and_a_block_without_one_is_not_asked() {
        use crate::glue::kinetics::{OVER, THEORY};
        use crate::glue::trains::test_server::{BELT, isolated_assembly};
        use crate::glue::world::with_test_world;
        use crate::platform::Tag;
        let test = "glue::interaction::hover::tests::every_overstressed_part_says_so_and_a_block_without_one_is_not_asked";
        isolated_assembly(test, || {
            const DRIVE: &str =
                "create:encased_chain_drive[axis=y,axis_along_first=false,part=start]";
            let blocks = [
                (BELT, true),
                (DRIVE, true),
                (WHEEL, true),
                ("create:schematicannon", false),
            ];
            let (mut s, world) =
                TestServer::with_create(&blocks.map(|(b, _)| (b, 0)), &["create:goggles"]);
            with_test_world(world, || {
                s.join(PLAYER);
                let kind = crate::glue::kinetics::kind().unwrap();
                for (block, warns) in blocks {
                    let data = crate::platform::Compound::from([
                        (THEORY.into(), Tag::Float(16.0f32.to_bits())),
                        (OVER.into(), Tag::Byte(1)),
                    ]);
                    s.with_entity(POS, block, kind, data);
                    let lines;
                    (lines, s) = overlay(s, POS, block);
                    let over = "    create.gui.stressometer.overstressed";
                    assert_eq!(lines.iter().any(|l| l == over), warns, "{block}: {lines:?}");
                }
            });
        });
    }

    #[test]
    fn the_overlay_puts_a_deployer_s_hand_over_its_stress_and_a_frame_tells_of_its_wheel() {
        use crate::glue::trains::test_server::isolated_assembly;
        use crate::glue::world::with_test_world;
        let test = "glue::interaction::hover::tests::the_overlay_puts_a_deployer_s_hand_over_its_stress_and_a_frame_tells_of_its_wheel";
        isolated_assembly(test, || {
            let states = &[(DEPLOYER, 0), (WHEEL, 0), (FRAME, 0)];
            let (mut s, world) = TestServer::with_create(states, &["create:goggles"]);
            with_test_world(world, || {
                s.join(PLAYER);
                place(&mut s, POS, DEPLOYER);
                with_world(|w| w.set_deployer(0, POS, Default::default()));
                let target = Target::Block(POS);
                LOOKING.with_borrow_mut(|l| l.at = Some((target, 0)));
                from_server(&answer(&mut s, target).unwrap().encode(target));
                let (lines, mut s) = overlay(s, POS, DEPLOYER);
                assert_eq!(
                    lines,
                    [
                        "    create.tooltip.deployer.header",
                        "    create.tooltip.deployer.using",
                        "",
                        "    create.tooltip.stressImpact",
                        "     0create.generic.unit.stress create.gui.goggles.at_current_speed",
                    ]
                );
                let wheel = [POS[0], POS[1] + 5, POS[2]];
                let frame = [wheel[0], wheel[1] + 1, wheel[2]];
                place(&mut s, wheel, WHEEL);
                place(&mut s, frame, FRAME);
                let (of_wheel, s) = overlay(s, wheel, WHEEL);
                assert_eq!(of_wheel[0], "    create.gui.goggles.generator_stats");
                assert_eq!(overlay(s, frame, FRAME).0, of_wheel);
            });
        });
    }
}
