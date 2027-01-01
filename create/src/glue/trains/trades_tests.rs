//! Worlds that die between the files a train's trade is in.

use super::test_server::{TestServer, isolated_assembly};
use super::{cargo, railway_data, trades};
use crate::glue::contraptions::actors::{carried_storage, lend_storage};
use crate::glue::contraptions::{kept, log};
use crate::glue::persist;
use crate::glue::world::{note_level, with_test_world, with_world};
use crate::platform::{Compound, Holder, ItemResource, ItemStack, dispatch_chunk_load};
use create_engine::trains::Railway;
use trades::Good;

pub(in crate::glue) const AT: [i32; 3] = [3, 64, 3];
const COLUMN: [i32; 2] = [0, 0];
const PLAYER: u128 = 7;
const GOODS: &str = "minecraft:iron_chain";
const ALL: i64 = 64;

/// A world with a train that has a chest.
pub(in crate::glue) fn run(test: &str, body: impl FnOnce(&mut TestServer)) {
    isolated_assembly(test, || {
        let (mut s, world) = TestServer::with_create(&[], &[GOODS]);
        with_test_world(world, || {
            s.saves_apart = true;
            note_level(s.level().level, 0);
            log::world_opened(&s);
            railway_data::mark_loaded();
            super::test_train(0.0);
            load(None);
            persist::mark_unsaved(0, COLUMN);
            persist::publish(&mut s.level());
            body(&mut s);
        });
    });
}

pub(in crate::glue) fn car() -> [i32; 3] {
    cargo::key(with_world(|w| w.railway.trains[0].id).unwrap(), 0)
}

pub(in crate::glue) fn aboard() -> i64 {
    let stored = carried_storage(0, car()).unwrap_or_default();
    let slots = stored.iter().flat_map(|(_, s)| s.iter().flatten());
    slots.map(|s| i64::from(s.count())).sum()
}

/// The chest holds `stacks`.
pub(in crate::glue) fn load(stacks: impl IntoIterator<Item = ItemStack>) {
    drop(crate::glue::contraptions::actors::lent_back(0, car()));
    let mut slots = vec![None; 9];
    for (slot, stack) in slots.iter_mut().zip(stacks) {
        *slot = Some(stack);
    }
    lend_storage(0, car(), vec![([1, 1, 0], slots.into())]);
}

/// The game writes the column: what of ours is on disk then.
pub(in crate::glue) fn write(s: &mut TestServer) -> Compound {
    let mut data = persist::read(&mut s.level(), COLUMN);
    if let Some(change) = kept::written(0, COLUMN) {
        change(&mut data);
    }
    if let Some(change) = log::written(0, COLUMN) {
        change(&mut data);
    }
    data
}

/// The game dies with `column` on disk, and the world is opened up to its first tick.
pub(in crate::glue) fn dies(s: &mut TestServer, column: &Compound) {
    opens(s, column);
    assert!(railway_data::open(&mut s.level()));
}

fn opens(s: &mut TestServer, column: &Compound) {
    for sub in crate::glue::SUBSYSTEMS {
        sub.world_closed();
    }
    with_world(|w| {
        w.railway = Railway::default();
        w.dims[0] = Default::default();
    });
    persist::clear();
    crate::glue::forget_columns();
    s.dropped_items.clear();
    log::world_opened(s);
    let key = persist::column_key().unwrap();
    key.set(s, Holder::Chunk(COLUMN), column.clone()).unwrap();
    dispatch_chunk_load(s, "minecraft:overworld", COLUMN, false);
}

/// The level's first turn.
pub(in crate::glue) fn turn(s: &mut TestServer) {
    log::put_right(&mut s.level());
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }
}

/// What the world's side has, as it is now or on disk.
#[derive(Clone, Debug, Default)]
struct Side {
    column: i64,
    player: i64,
}

#[test]
fn what_a_train_traded_is_there_once_whenever_the_game_dies() {
    let test =
        "glue::trains::trades_tests::what_a_train_traded_is_there_once_whenever_the_game_dies";
    run(test, |s| {
        load(Some(s.stack(GOODS, ALL as u32)));
        railway_data::mark_unsaved();
        assert!(railway_data::flush(&mut s.level()));
        s.join(PLAYER);
        let player = |s: &TestServer| {
            use crate::platform::prelude::*;
            s.player(PLAYER).unwrap()
        };
        let mut all = ALL;
        let mut dice = Dice(1);
        let (mut now, mut disk) = (Side::default(), Side::default());
        let mut column = write(s);
        let mut own = None;
        for step in 0..3000 {
            match dice.roll(9) {
                0..=3 => {
                    let most = if dice.roll(2) == 0 { aboard() } else { 0 };
                    let by_hand = dice.roll(2) == 0;
                    let side = if by_hand {
                        &mut now.player
                    } else {
                        &mut now.column
                    };
                    // Out of the train, else back into it.
                    let n = if most > 0 {
                        1 + dice.roll(most as u64) as i64
                    } else if *side > 0 {
                        -1 - dice.roll(*side as u64) as i64
                    } else {
                        continue;
                    };
                    *side += n;
                    let left = aboard() - n;
                    let stacks = (0..left).step_by(64).map(|n| (left - n).min(64) as u32);
                    load(stacks.map(|n| s.stack(GOODS, n)).collect::<Vec<_>>());
                    let one = s.stack(GOODS, 1);
                    let good = Good::item(&*s, &ItemResource::of(&one)).unwrap();
                    if by_hand {
                        trades::by_hand(car(), &[PLAYER], good, -n);
                        let held = now.player;
                        holds(s, held);
                        trades::tick(&s.level());
                    } else {
                        trades::through(0, car(), AT, good, -n);
                        persist::publish(&mut s.level());
                    }
                }
                4 => {
                    column = write(s);
                    disk.column = now.column;
                }
                5 => assert!(railway_data::flush(&mut s.level())),
                6 => {
                    trades::players_save(s, None);
                    own = s_data(s, player(s));
                    trades::player_saved(PLAYER);
                    disk.player = now.player;
                }
                7 => {
                    let time = s.level().game_time();
                    log::world_save_start(time);
                    assert!(railway_data::flush(&mut s.level()));
                    trades::players_save(s, None);
                    own = s_data(s, player(s));
                    trades::player_saved(PLAYER);
                    column = write(s);
                    disk = now.clone();
                    log::world_saved(dice.roll(2) == 0);
                }
                _ => {
                    dies(s, &column);
                    if dice.roll(3) == 0 {
                        // And as it puts things right.
                        turn(s);
                        dies(s, &column);
                    }
                    turn(s);
                    now = disk.clone();
                    let host = player(s);
                    put_data(s, host, own.clone());
                    holds(s, now.player);
                    trades::player_joined(s, host);
                    // What a player put in and the column got, and only that one was written, is
                    // in both: the train can't have less than nothing.
                    let left = (all - now.column - now.player).max(0);
                    assert_eq!(aboard(), left, "{step}: {now:?}");
                    all = left + now.column + now.player;
                    assert!(s.dropped_items.is_empty());
                }
            }
        }
    });
}

/// The world is opened and played while the railway's file can't be read, and its owner puts the
/// good one back.
#[test]
fn a_railway_s_file_put_back_later_has_what_it_had() {
    let test = "glue::trains::trades_tests::a_railway_s_file_put_back_later_has_what_it_had";
    run(test, |s| {
        load(Some(s.stack(GOODS, ALL as u32)));
        railway_data::mark_unsaved();
        assert!(railway_data::flush(&mut s.level()));
        let column = write(s);
        let good = Good::item(&*s, &ItemResource::of(&s.stack(GOODS, 1))).unwrap();
        // The column has the trade and the railway's file not, then the other way around.
        for there in [true, false] {
            load(Some(s.stack(GOODS, 54)));
            trades::through(0, car(), AT, good.clone(), -10);
            persist::publish(&mut s.level());
            let after = write(s);
            if !there {
                railway_data::mark_unsaved();
                assert!(railway_data::flush(&mut s.level()));
            }
            let file = crate::glue::world_data::folder(s)
                .unwrap()
                .join("railway.nbt");
            let whole = std::fs::read(&file).unwrap();
            std::fs::write(&file, &whole[..whole.len() / 2]).unwrap();
            let on_disk = if there { &after } else { &column };
            opens(s, on_disk);
            assert!(!railway_data::loaded());
            turn(s);
            log::file();
            std::fs::write(&file, &whole).unwrap();
            dies(s, on_disk);
            turn(s);
            assert_eq!(aboard(), if there { 54 } else { 64 });
            load(Some(s.stack(GOODS, ALL as u32)));
            railway_data::mark_unsaved();
            assert!(railway_data::flush(&mut s.level()));
        }
    });
}

/// The player has `count` of it.
fn holds(s: &mut TestServer, count: i64) {
    use crate::platform::prelude::*;
    let stack = (count > 0).then(|| s.stack(GOODS, count as u32));
    let player = s.player(PLAYER).unwrap();
    player.set_inventory_slot(s, 3, stack).unwrap();
}

/// A player takes all out of a train, or puts all in, the railway's file is written, and the game
/// dies before theirs is: the train is what it was only as far as they had it from there.
#[test]
fn what_a_player_put_into_a_chest_isn_t_given_back() {
    let test = "glue::trains::trades_tests::what_a_player_put_into_a_chest_isn_t_given_back";
    run(test, |s| {
        s.join(PLAYER);
        let good = Good::item(&*s, &ItemResource::of(&s.stack(GOODS, 1))).unwrap();
        // What the train got, what they had by their file, then, and as the game died.
        for (got, had, then, last, left) in [
            (-ALL, 0, ALL, ALL, ALL),
            (-ALL, 0, ALL, 0, 0),
            (-ALL, 0, 0, 0, 0),
            (ALL, ALL, 0, 0, 0),
            (ALL, 0, 0, 0, ALL),
        ] {
            let now = (got > 0).then(|| s.stack(GOODS, ALL as u32));
            load(now);
            trades::by_hand(car(), &[PLAYER], good.clone(), got);
            holds(s, then);
            railway_data::mark_unsaved();
            assert!(railway_data::flush(&mut s.level()));
            holds(s, last);
            trades::tick(&s.level());
            let column = write(s);
            dies(s, &column);
            turn(s);
            holds(s, had);
            use crate::platform::prelude::*;
            let player = s.player(PLAYER).unwrap();
            trades::player_joined(s, player);
            assert_eq!(aboard(), left, "{got} {had} {then} {last}");
        }
    });
}

const LAST: &str = "create:traded";

fn s_data(s: &TestServer, player: crate::platform::PlayerRef) -> Option<crate::platform::Tag> {
    player.persistent_data(s)?.get(&LAST.into()).cloned()
}

fn put_data(
    s: &mut TestServer,
    player: crate::platform::PlayerRef,
    data: Option<crate::platform::Tag>,
) {
    let _ = player.set_persistent_data_key(s, &LAST.into(), data.as_ref());
}
