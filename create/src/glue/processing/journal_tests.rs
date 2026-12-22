//! The saw's, the crushing wheel controller's and the deployer's handlers in the host's
//! transactions.

use super::crusher::CrusherItems;
use super::deployer::DeployerItems;
use super::saw::SawItems;
use crate::glue::world::{with_test_world, with_world};
use crate::platform::prelude::ItemsHost as _;
use crate::platform::testing::FakeHost;
use crate::platform::{
    HostTransaction as _, Identifier, ItemResource, ItemStack, Overanswered, ResourceHandler,
    TransactionError,
};
use create_engine::world::{CreateWorld, StateTable};

const SAW: [i32; 3] = [0, 8, 0];
const CRUSHER: [i32; 3] = [2, 8, 0];
const DEPLOYER: [i32; 3] = [4, 8, 0];

const ITEMS: [&str; 3] = [
    "minecraft:oak_log",
    "minecraft:cobblestone",
    "minecraft:iron_ingot",
];

type Stack = (String, u8);

type Tx<T> = Result<T, TransactionError<Overanswered>>;

/// A saw, a crushing wheel controller and a deployer holding nothing, nothing told yet.
fn world() -> CreateWorld {
    let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "create:mechanical_saw",
            vec![
                ("axis_along_first", "false"),
                ("facing", "up"),
                ("flipped", "false"),
            ],
        ),
        (
            "create:crushing_wheel_controller",
            vec![("facing", "down"), ("valid", "true")],
        ),
        (
            "create:deployer",
            vec![("axis_along_first", "false"), ("facing", "down")],
        ),
    ];
    let mut w = CreateWorld::new(StateTable::new(
        10,
        names.iter().map(|(n, p)| (*n, p.iter().copied())),
    ));
    for (state, pos) in (10..).zip([SAW, CRUSHER, DEPLOYER]) {
        w.apply_block_change(0, pos, 0, state, false);
    }
    w.take_unsaved(0);
    w.dims[0].deployer_changes.clear();
    w
}

fn host() -> FakeHost {
    let mut host = FakeHost::new();
    host.registries
        .resolve_items(ITEMS.map(|i| Identifier::parse(i).unwrap()))
        .unwrap();
    super::stacks::publish_test_items(&host, &ITEMS);
    host
}

fn of(host: &FakeHost, id: &str, n: u32) -> ItemResource {
    let key = host.item_key(&Identifier::parse(id).unwrap()).unwrap();
    ItemResource::of(&ItemStack::new(key, n).unwrap())
}

fn saw() -> SawItems {
    SawItems {
        dimension: "minecraft:overworld".into(),
        dim: 0,
        pos: SAW,
    }
}

fn crusher() -> CrusherItems {
    CrusherItems {
        dim: 0,
        pos: CRUSHER,
    }
}

fn deployer(host: &FakeHost) -> DeployerItems {
    DeployerItems {
        level: host.level.level(),
        dim: 0,
        pos: DEPLOYER,
    }
}

/// (saw slots, crusher slots, deployer hand) as the engine has them.
fn held() -> (Vec<Stack>, Vec<Stack>, Option<Stack>) {
    with_world(|w| {
        let d = &w.dims[0];
        (
            d.saws
                .get(&SAW)
                .map(|s| {
                    s.slots
                        .iter()
                        .map(|s| (s.item.to_string(), s.count))
                        .collect()
                })
                .unwrap_or_default(),
            d.crushers[&CRUSHER].0.slots.clone(),
            d.deployers[&DEPLOYER].held.clone(),
        )
    })
    .unwrap()
}

/// What saves and clients were told since last asked: (columns marked, deployer updates).
fn told() -> (usize, usize) {
    with_world(|w| {
        let deployers = std::mem::take(&mut w.dims[0].deployer_changes).len();
        (w.take_unsaved(0).len(), deployers)
    })
    .unwrap()
}

fn s(id: &str, n: u8) -> (String, u8) {
    (id.to_owned(), n)
}

#[test]
fn an_aborted_insert_leaves_each_store_as_it_was() {
    with_test_world(world(), || {
        let mut host = host();
        let (log, cobble, iron) = (
            of(&host, "minecraft:oak_log", 1),
            of(&host, "minecraft:cobblestone", 8),
            of(&host, "minecraft:iron_ingot", 5),
        );
        let d = deployer(&host);
        let r = host.transaction(|host, tx| -> Tx<()> {
            assert_eq!(saw().insert_at(host, tx, 0, &log, 1)?, 1);
            assert_eq!(crusher().insert_at(host, tx, 0, &cobble, 8)?, 8);
            assert_eq!(d.insert_at(host, tx, 0, &iron, 5)?, 5);
            assert_eq!(
                held(),
                (
                    vec![s("minecraft:oak_log", 1)],
                    vec![s("minecraft:cobblestone", 8)],
                    Some(s("minecraft:iron_ingot", 5))
                )
            );
            Err(TransactionError::Unavailable)
        });
        assert!(r.is_err());
        assert_eq!(held(), (vec![], vec![], None));
        assert_eq!(told(), (0, 0));
        with_world(|w| assert!(w.committed_saw(0, SAW).is_none()));
    });
}

/// (The saw's commit, which shows it to clients, is left to the engine's tests: the fake host
/// keeps no game time.)
#[test]
fn a_committed_insert_is_told_once_at_the_commit() {
    with_test_world(world(), || {
        let mut host = host();
        let (cobble, iron) = (
            of(&host, "minecraft:cobblestone", 8),
            of(&host, "minecraft:iron_ingot", 5),
        );
        let d = deployer(&host);
        let r = host.transaction(|host, tx| -> Tx<()> {
            crusher().insert_at(host, tx, 0, &cobble, 8)?;
            d.insert_at(host, tx, 0, &iron, 3)?;
            d.insert_at(host, tx, 0, &iron, 2)?;
            assert_eq!(told(), (0, 0));
            Ok(())
        });
        assert!(r.is_ok());
        assert_eq!(
            held(),
            (
                vec![],
                vec![s("minecraft:cobblestone", 8)],
                Some(s("minecraft:iron_ingot", 5))
            )
        );
        assert_eq!(told(), (1, 1), "both in one column");
    });
}

#[test]
fn an_aborted_nested_transaction_takes_back_only_its_own_writes() {
    with_test_world(world(), || {
        let mut host = host();
        let (cobble, iron) = (
            of(&host, "minecraft:cobblestone", 8),
            of(&host, "minecraft:iron_ingot", 5),
        );
        let d = deployer(&host);
        let r = host.transaction(|host, tx| -> Tx<()> {
            d.insert_at(host, tx, 0, &iron, 2)?;
            let inner = host.transaction(|host, tx| -> Tx<()> {
                d.insert_at(host, tx, 0, &iron, 3)?;
                crusher().insert_at(host, tx, 0, &cobble, 8)?;
                Err(TransactionError::Unavailable)
            });
            assert!(inner.is_err());
            assert_eq!(held(), (vec![], vec![], Some(s("minecraft:iron_ingot", 2))));
            Ok(())
        });
        assert!(r.is_ok());
        assert_eq!(held(), (vec![], vec![], Some(s("minecraft:iron_ingot", 2))));
        assert_eq!(told(), (1, 1));

        let r = host.transaction(|host, _| {
            host.transaction(|host, tx| d.insert_at(host, tx, 0, &iron, 3))
                .map_err(|_| ())?;
            Err::<(), ()>(())
        });
        assert!(r.is_err());
        assert_eq!(held(), (vec![], vec![], Some(s("minecraft:iron_ingot", 2))));
        assert_eq!(told(), (0, 0));
    });
}

#[test]
fn extract_then_insert_in_one_root_neither_makes_nor_loses_any() {
    with_test_world(world(), || {
        let mut host = host();
        let iron = of(&host, "minecraft:iron_ingot", 7);
        let d = deployer(&host);
        let r = host.transaction(|host, tx| d.insert_at(host, tx, 0, &iron, 7));
        assert_eq!(r.ok(), Some(7));
        told();

        let r = host.transaction(|host, tx| -> Tx<(u32, u32)> {
            let out = d.extract_at(host, tx, 0, &iron, 7)?;
            assert_eq!(held().2, None);
            Ok((out, d.insert_at(host, tx, 0, &iron, out)?))
        });
        assert_eq!(r.ok(), Some((7, 7)));
        assert_eq!(held().2, Some(s("minecraft:iron_ingot", 7)));
        assert_eq!(told(), (0, 0), "nothing changed, so no one is told");

        let r = host.transaction(|host, tx| -> Tx<()> {
            assert_eq!(d.extract_at(host, tx, 0, &iron, 4)?, 4);
            Err(TransactionError::Unavailable)
        });
        assert!(r.is_err());
        assert_eq!(held().2, Some(s("minecraft:iron_ingot", 7)));
    });
}

#[test]
fn a_save_inside_a_transaction_writes_what_was_committed() {
    with_test_world(world(), || {
        let mut host = host();
        let (cobble, iron) = (
            of(&host, "minecraft:cobblestone", 8),
            of(&host, "minecraft:iron_ingot", 5),
        );
        let d = deployer(&host);
        let saved = || {
            with_world(|w| {
                (
                    w.column_crushers(0, 0, 0).len(),
                    w.column_deployers(0, 0, 0)[0].1.held.clone(),
                )
            })
            .unwrap()
        };
        let r = host.transaction(|host, tx| -> Tx<()> {
            crusher().insert_at(host, tx, 0, &cobble, 8)?;
            d.insert_at(host, tx, 0, &iron, 5)?;
            assert_eq!(saved(), (0, None));
            Ok(())
        });
        assert!(r.is_ok());
        assert_eq!(saved(), (1, Some(s("minecraft:iron_ingot", 5))));
    });
}

#[test]
fn a_store_broken_inside_an_aborted_transaction_spills_only_what_it_held_before() {
    with_test_world(world(), || {
        let mut host = host();
        let (log, cobble, iron) = (
            of(&host, "minecraft:oak_log", 1),
            of(&host, "minecraft:cobblestone", 8),
            of(&host, "minecraft:iron_ingot", 5),
        );
        let d = deployer(&host);
        let r = host.transaction(|host, tx| -> Tx<()> {
            saw().insert_at(host, tx, 0, &log, 1)?;
            crusher().insert_at(host, tx, 0, &cobble, 8)?;
            d.insert_at(host, tx, 0, &iron, 5)?;
            with_world(|w| {
                for (state, pos) in (10..).zip([SAW, CRUSHER, DEPLOYER]) {
                    w.apply_block_change(0, pos, state, 0, false);
                }
            });
            Err(TransactionError::Unavailable)
        });
        assert!(r.is_err());
        with_world(|w| {
            let d = &w.dims[0];
            assert!(!d.saws.contains_key(&SAW));
            assert!(!d.removed_inventories.contains_key(&SAW));
            assert!(d.removed_inventories[&CRUSHER].iter().all(Option::is_none));
            assert_eq!(d.removed_deployers[&DEPLOYER].held, None);
        });
    });
}

#[test]
fn an_abort_puts_back_the_saw_s_recipe_duration() {
    with_test_world(world(), || {
        let mut host = host();
        super::saw::set_duration(0, SAW, Some(40.0));
        let r = host.transaction(|host, tx| -> Tx<()> {
            crate::glue::journal::StoreJournal::enlist(
                host,
                tx,
                0,
                create_engine::journal::Store::Saw,
                SAW,
            )?;
            super::saw::set_duration(0, SAW, Some(100.0));
            Err(TransactionError::Unavailable)
        });
        assert!(r.is_err());
        assert_eq!(super::saw::duration(0, SAW), Some(40.0));

        super::saw::set_duration(0, SAW, None);
        let r = host.transaction(|host, tx| -> Tx<()> {
            crate::glue::journal::StoreJournal::enlist(
                host,
                tx,
                0,
                create_engine::journal::Store::Saw,
                SAW,
            )?;
            super::saw::set_duration(0, SAW, Some(100.0));
            Err(TransactionError::Unavailable)
        });
        assert!(r.is_err());
        assert_eq!(super::saw::duration(0, SAW), None);
    });
}
