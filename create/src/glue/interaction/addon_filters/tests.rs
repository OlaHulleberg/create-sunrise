use super::*;
use crate::api::filter_slot as api;
use crate::glue::interaction::hud::tests::TestClient;
use crate::glue::processing::stacks;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::{note_level, with_test_world};
use crate::platform::{
    BlockHit, BlockPos, CrosshairTarget, Direction, InteractionResult, ModEntry,
    RegistrationContext,
};
use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;

const COAL: &str = "minecraft:coal";
const PEARL: &str = "minecraft:ender_pearl";
const FILTER: &str = "create:filter";
const PACKAGE: &str = "create:package_filter";
const WRENCH: &str = "create:wrench";
const ARM: &str = "create:mechanical_arm";
const CLIPBOARD: &str = "create:clipboard";
const ITEMS: [&str; 7] = [COAL, PEARL, FILTER, PACKAGE, WRENCH, ARM, CLIPBOARD];

/// A hopper with an amount while it is `lit`, a slot on its sides only, and no coal in it.
const HOPPER: &str = "mymod:hopper";
const LIT: &str = "mymod:hopper[lit=true]";
const DARK: &str = "mymod:hopper[lit=false]";
/// A tank with a fluid filter.
const TANK: &str = "mymod:tank";
/// Its callback panics.
const BAD: &str = "mymod:bad";
const AT: [i32; 3] = [2, 64, 2];
const PLAYER: u128 = 7;
const SOUTH: ([i32; 3], Dir, [f64; 3]) = (AT, Dir::South, [2.5, 64.5, 3.0]);

static KIND: OnceLock<BlockEntityTypeKey> = OnceLock::new();
/// The filters the hopper heard of.
static HEARD: Mutex<Vec<Option<ItemStack>>> = Mutex::new(Vec::new());
/// 1: the hopper's slot is inactive.
static OFF: AtomicU32 = AtomicU32::new(0);

fn heard() -> Vec<Option<ItemStack>> {
    std::mem::take(&mut *HEARD.lock().unwrap())
}

#[derive(Default)]
struct Addon;

#[crate::platform::sunrise_mod]
impl crate::platform::Hooks for Addon {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        let blocks = [HOPPER, TANK, BAD];
        for block in blocks {
            r.block_key(block);
        }
        let kind = r.block_entity_type("mymod:slot").blocks(&blocks).build();
        KIND.set(kind).unwrap();
        let sides = ValueBoxPlacement::centred()
            .with_scale(0.4)
            .with_side_active(|side, _| side != Direction::Up && side != Direction::Down);
        let hopper = FilterSlotSpec::new(sides)
            .with_predicate(|c| c.stack.item().id(c.host) != Some(COAL))
            .with_active(|_| OFF.load(Ordering::Relaxed) == 0)
            .with_show_count_when(|q| q.property("lit") == Some("true"))
            .with_on_change(|change| {
                // Stored before the callback runs.
                let now = api::filter(change.host(), change.level(), change.pos());
                assert_eq!(now.as_ref(), change.filter());
                HEARD.lock().unwrap().push(now);
            });
        let centred = || FilterSlotSpec::new(ValueBoxPlacement::centred());
        api::register_filter_slot(r, HOPPER, &kind, hopper).unwrap();
        let tank = centred().with_label(FilterLabel::Fluids);
        api::register_filter_slot(r, TANK, &kind, tank).unwrap();
        let bad = centred().with_on_change(|_| panic!("change boom"));
        api::register_filter_slot(r, BAD, &kind, bad).unwrap();
    }
}

fn with(test: &str, f: impl FnOnce(TestServer)) {
    isolated_assembly(
        &format!("glue::interaction::addon_filters::tests::{test}"),
        || {
            let addon = ModEntry::new("mymod", Box::new(Addon));
            let blocks = [(LIT, 0), (DARK, 1), (TANK, 0), (BAD, 0)];
            let (mut s, world) = TestServer::with_create_and_addon(&blocks, &ITEMS, Some(addon));
            with_test_world(world, || {
                note_level(s.level().level, 0);
                for (item, max) in [(PEARL, 16), (WRENCH, 1)] {
                    let items = &mut s.fake.registries;
                    items.item_component(item, "minecraft:max_stack_size", Tag::Int(max));
                }
                stacks::publish_test_items(&s, &ITEMS);
                s.join(PLAYER);
                s.with_entity(AT, LIT, *KIND.get().unwrap(), Compound::new());
                f(s);
            });
        },
    );
}

/// The filter in the slot at `pos`, by item and count.
fn slotted(s: &mut TestServer, pos: [i32; 3]) -> Option<(String, u32)> {
    let lv = s.level();
    let stack = api::filter(&*lv.host, lv.level, pos)?;
    Some((stack.item().name(&*lv.host), stack.count()))
}

fn amount_at(s: &mut TestServer) -> (i32, bool) {
    let lv = s.level();
    let amount = api::amount(&*lv.host, lv.level, AT).unwrap();
    (amount.count, amount.up_to)
}

/// The packet of a client's pick (`Some`) or short click, answered with the row and count.
fn packet(s: &mut TestServer, pick: Option<(i32, i32)>) -> Option<(i32, i32)> {
    let mut lv = s.level();
    let player = lv.host.player(PLAYER).unwrap();
    let pick = pick.map(|(row, value)| Settings { row, value });
    let word = settings_at(&mut lv, player, AT, pick, pick.is_none())?;
    let now = board::filter_settings(word);
    Some((now.row, now.value))
}

fn some(id: &str, count: u32) -> Option<(String, u32)> {
    Some((id.to_owned(), count))
}

/// `onShortInteract` at once where no amount board shows: a filter item leaves the hand and comes
/// back, any other stack is copied.
#[test]
fn a_click_sets_the_filter_in_the_hand() {
    with("a_click_sets_the_filter_in_the_hand", |mut s| {
        s.place(AT, DARK);
        let list = s.stack(FILTER, 3);
        let taken = InteractionResult::Success;
        assert_eq!(s.click(PLAYER, Some(&list), SOUTH, &[]), taken);
        assert_eq!(slotted(&mut s, AT), some(FILTER, 1));
        assert_eq!(s.carried(PLAYER), [(FILTER.to_owned(), 2)]);
        assert_eq!(heard().len(), 1);

        // The list comes back for the pearls, which stay in the hand.
        s.empty(PLAYER);
        let pearls = s.stack(PEARL, 5);
        assert_eq!(s.click(PLAYER, Some(&pearls), SOUTH, &[]), taken);
        assert_eq!(slotted(&mut s, AT), some(PEARL, 5));
        let carried = s.carried(PLAYER);
        assert_eq!(carried, [(PEARL.to_owned(), 5), (FILTER.to_owned(), 1)]);

        // The predicate refuses coal, and a wrench or an arm sets nothing: the click is taken.
        heard();
        for id in [COAL, WRENCH, ARM] {
            let stack = s.stack(id, 1);
            assert_eq!(s.click(PLAYER, Some(&stack), SOUTH, &[]), taken, "{id}");
            assert_eq!(slotted(&mut s, AT), some(PEARL, 5), "{id}");
        }
        assert!(heard().is_empty());

        // An empty hand clears it.
        s.data_sent.clear();
        assert_eq!(s.click(PLAYER, None, SOUTH, &[]), taken);
        assert_eq!(slotted(&mut s, AT), None);
        assert_eq!(heard(), [None]);
        assert_eq!(s.data_sent, [AT], "clients are told");

        // Off the box, on a side without one or with the slot inactive the click is the block's.
        let pass = InteractionResult::Pass;
        for (side, point) in [(Dir::South, [2.71, 64.5, 3.0]), (Dir::Up, [2.5, 65.0, 2.5])] {
            assert_eq!(s.click(PLAYER, Some(&pearls), (AT, side, point), &[]), pass);
        }
        OFF.store(1, Ordering::Relaxed);
        assert_eq!(s.click(PLAYER, Some(&pearls), SOUTH, &[]), pass);
        assert_eq!(slotted(&mut s, AT), None);
    });
}

/// The amount board (`setValueSettings`), the filter set by its short click, and an exact amount
/// that fits the filter's stack size.
#[test]
fn an_amount_is_picked_and_fits_the_filter() {
    with("an_amount_is_picked_and_fits_the_filter", |mut s| {
        // A click only holds while the board shows; a short one says so in a packet.
        let coal_free = s.stack(FILTER, 1);
        let taken = InteractionResult::Success;
        assert_eq!(s.click(PLAYER, Some(&coal_free), SOUTH, &[]), taken);
        assert_eq!(slotted(&mut s, AT), None);
        assert_eq!(amount_at(&mut s), (64, true));

        assert_eq!(packet(&mut s, Some((1, 40))), Some((1, 40)));
        assert_eq!(amount_at(&mut s), (40, false));
        assert_eq!(packet(&mut s, Some((0, 900))), Some((0, 64)));
        assert_eq!(packet(&mut s, Some((1, 0))), Some((1, 1)));
        assert_eq!(packet(&mut s, Some((1, 40))), Some((1, 40)));
        // An amount is no filter set.
        assert!(heard().is_empty());

        // Pearls stack to 16: the exact amount fits them, and stays once they are gone.
        let pearls = s.stack(PEARL, 1);
        s.act(PLAYER, Some(&pearls));
        assert_eq!(packet(&mut s, None), Some((1, 16)));
        assert_eq!(slotted(&mut s, AT), some(PEARL, 1));
        s.act(PLAYER, None);
        assert_eq!(packet(&mut s, None), Some((1, 16)));
        assert_eq!(slotted(&mut s, AT), None);

        // No board: the packet does nothing, nor to an inactive slot.
        s.act(PLAYER, Some(&pearls));
        s.place(AT, DARK);
        assert_eq!(packet(&mut s, None), None);
        s.place(AT, LIT);
        OFF.store(1, Ordering::Relaxed);
        assert_eq!(packet(&mut s, Some((0, 5))), None);
        assert_eq!(slotted(&mut s, AT), None);
        assert_eq!(amount_at(&mut s), (16, false));
    });
}

/// `FilteringBehaviour.test`: everything without a filter and while inactive.
#[test]
fn the_machine_asks_the_slot() {
    with("the_machine_asks_the_slot", |mut s| {
        let [coal, pearl, wrench] = [COAL, PEARL, WRENCH].map(|id| s.stack(id, 1));
        let list = s.filter_of_items(std::slice::from_ref(&coal));
        let lv = s.level();
        let level = lv.level;
        let passes = |lv: &ServerLevel<'_>, stack| api::test(&*lv.host, level, AT, stack);
        assert_eq!(passes(&lv, &pearl), Some(true));
        assert_eq!(
            api::set_filter(&mut *lv.host, level, AT, Some(&list)),
            Ok(())
        );
        assert_eq!(passes(&lv, &pearl), Some(false));
        assert_eq!(passes(&lv, &coal), Some(true));
        assert!(
            api::compiled(&*lv.host, level, AT)
                .unwrap()
                .is_filter_item()
        );
        // A filter without the old one's components has none of them.
        let refused = api::set_filter(&mut *lv.host, level, AT, Some(&coal));
        assert_eq!(refused, Err(FilterSlotError::Refused));
        let blank = ItemStack::new(list.item(), 9).unwrap();
        assert_eq!(
            api::set_filter(&mut *lv.host, level, AT, Some(&blank)),
            Ok(())
        );
        let now = api::filter(&*lv.host, level, AT).unwrap();
        assert_eq!((now.count(), now.components().is_none()), (1, true));
        assert_eq!(api::set_amount(&mut *lv.host, level, AT, 0, false), Ok(()));
        let amount = api::amount(&*lv.host, level, AT).unwrap();
        assert_eq!((amount.count, amount.up_to), (1, false));

        // `isCountVisible`: a filter that doesn't stack has no amount to set.
        assert!(amount_shown(&lv, AT).is_some());
        api::set_filter(&mut *lv.host, level, AT, Some(&wrench)).unwrap();
        assert_eq!(amount_shown(&lv, AT), None);

        api::set_filter(&mut *lv.host, level, AT, Some(&list)).unwrap();
        OFF.store(1, Ordering::Relaxed);
        assert_eq!(passes(&lv, &pearl), Some(true));

        let nowhere = [9, 64, 9];
        assert_eq!(api::test(&*lv.host, level, nowhere, &pearl), None);
        assert!(api::set_filter(&mut *lv.host, level, nowhere, None).is_err());
    });
}

/// `ClipboardCloneable`: the filter and the amount while it shows, a filter item out of the
/// inventory, and the slot's own back.
#[test]
fn a_clipboard_copies_the_filter_and_its_amount() {
    with("a_clipboard_copies_the_filter_and_its_amount", |mut s| {
        let to = [4, 64, 2];
        s.with_entity(to, LIT, *KIND.get().unwrap(), Compound::new());
        let (list, package) = (s.stack(FILTER, 1), s.stack(PACKAGE, 1));
        let clipboard = s.stack(CLIPBOARD, 1);
        let copy = |s: &mut TestServer| {
            let mut lv = s.level();
            let player = lv.host.player(PLAYER).unwrap();
            crate::glue::redstone::clipboard_values::copy_paste(
                &mut lv,
                player,
                [AT, to],
                Dir::South,
                &clipboard,
            );
        };
        {
            let lv = s.level();
            api::set_filter(&mut *lv.host, lv.level, AT, Some(&list)).unwrap();
            api::set_amount(&mut *lv.host, lv.level, AT, 1, false).unwrap();
            api::set_filter(&mut *lv.host, lv.level, to, Some(&package)).unwrap();
        }
        // Without one in the inventory the filter isn't pasted, and nothing is given.
        s.empty(PLAYER);
        copy(&mut s);
        assert_eq!(slotted(&mut s, to), some(PACKAGE, 1));
        assert_eq!(s.carried(PLAYER), []);

        s.act(PLAYER, Some(&list));
        copy(&mut s);
        assert_eq!(slotted(&mut s, to), some(FILTER, 1));
        assert_eq!(s.carried(PLAYER), [(PACKAGE.to_owned(), 1)]);

        // An empty slot clears the other, whose filter comes back.
        s.empty(PLAYER);
        {
            let lv = s.level();
            api::set_filter(&mut *lv.host, lv.level, AT, None).unwrap();
            api::set_amount(&mut *lv.host, lv.level, AT, 20, false).unwrap();
        }
        copy(&mut s);
        assert_eq!(slotted(&mut s, to), None);
        assert_eq!(s.carried(PLAYER), [(FILTER.to_owned(), 1)]);
        let lv = s.level();
        let exact = Settings { row: 1, value: 20 };
        assert_eq!(amount_shown(&lv, to), Some(exact));
    });
}

/// What a client draws, tells and opens of the slot.
#[test]
fn a_client_sees_the_slot() {
    with("a_client_sees_the_slot", |mut s| {
        let kind = *KIND.get().unwrap();
        let tank = [6, 64, 2];
        s.with_entity(tank, TANK, kind, Compound::new());
        let pearls = s.stack(PEARL, 4);
        let player = {
            let lv = s.level();
            api::set_filter(&mut *lv.host, lv.level, AT, Some(&pearls)).unwrap();
            api::set_amount(&mut *lv.host, lv.level, AT, 9, false).unwrap();
            lv.host.player(PLAYER).unwrap()
        };
        let state = s.state(LIT);
        let mut client = TestClient {
            server: s,
            player,
            head: None,
            main_hand: None,
            target: Some(CrosshairTarget::Block {
                pos: BlockPos {
                    x: AT[0],
                    y: AT[1],
                    z: AT[2],
                },
                state,
                hit: BlockHit::new(SOUTH.2, Dir::South.offset(), false),
            }),
        };
        let hit = |c: &TestClient, side: Dir, point| client_hit(c, AT, side.offset(), point);
        assert_eq!(hit(&client, Dir::South, SOUTH.2), Some(true));
        assert_eq!(hit(&client, Dir::South, [2.71, 64.5, 3.0]), Some(false));
        assert_eq!(hit(&client, Dir::Up, [2.5, 65.0, 2.5]), Some(false));
        assert_eq!(
            client_hit(&client, [9, 64, 9], [0, 0, 1], [9.5, 64.5, 10.0]),
            None
        );
        let slot = Slot::at_client(&client, AT).unwrap();
        let sides = Dir::ALL.map(|d| slot.on_side(d).is_some());
        assert_eq!(sides.iter().filter(|drawn| **drawn).count(), 4);

        let exact = Settings { row: 1, value: 9 };
        assert_eq!(client_board(&client, AT), Some((exact, 16)));
        use crate::glue::logistics::amount::client_tip;
        let tip = client_tip(&client, AT);
        assert_eq!((tip.len(), &*tip[0]), (3, "Filter"));
        let tip = client_tip(&client, tank);
        assert_eq!((tip.len(), &*tip[0]), (2, "Fluid Filter"));
        let hovered = super::super::board::hovered_box(&client).unwrap();
        assert_eq!((hovered.0, hovered.1.len()), (AT, 3));

        client.server.place(AT, DARK);
        assert_eq!(client_board(&client, AT), None);
        OFF.store(1, Ordering::Relaxed);
        assert_eq!(hit(&client, Dir::South, SOUTH.2), Some(false));
    });
}

/// A panic in the callback leaves the filter it was told of in the slot, which is then gone; the
/// filter item still drops with the block.
#[test]
fn a_panicking_slot_is_gone_and_drops_its_filter() {
    with("a_panicking_slot_is_gone_and_drops_its_filter", |mut s| {
        let at = [5, 64, 5];
        s.with_entity(at, BAD, *KIND.get().unwrap(), Compound::new());
        let list = s.stack(FILTER, 1);
        let lv = s.level();
        let level = lv.level;
        assert_eq!(
            api::set_filter(&mut *lv.host, level, at, Some(&list)),
            Ok(())
        );
        assert_eq!(api::filter(&*lv.host, level, at), None);
        assert_eq!(
            api::set_filter(&mut *lv.host, level, at, None),
            Err(FilterSlotError::NotRegistered)
        );
        assert!(is_registered_id(BAD));
        let dropped = filter_item_in(&s.entity_data[&at]).unwrap();
        assert!(dropped.is_stackable_with(&list));
        // Only a filter item was taken from anyone.
        let pearls = s.stack(PEARL, 4).to_nbt(&s).unwrap();
        let data = Compound::from([(FILTER_KEY.into(), Tag::Compound(pearls))]);
        assert_eq!(filter_item_in(&data), None);
        assert_eq!(filter_item_in(&Compound::new()), None);
    });
}

/// A moving structure lands the block on another of its kind: the one that stood there drops its
/// filter item, and keeps it where it can't be broken.
#[test]
fn a_slot_landed_on_by_its_own_block_drops_its_filter() {
    with(
        "a_slot_landed_on_by_its_own_block_drops_its_filter",
        |mut s| {
            let stand = |s: &mut TestServer, id: &str| {
                let stack = s.stack(id, 1).to_nbt(s).unwrap();
                let data = Compound::from([(FILTER_KEY.into(), Tag::Compound(stack))]);
                s.with_entity(AT, LIT, *KIND.get().unwrap(), data.clone());
                s.dropped_items.clear();
                data
            };
            let land = |s: &mut TestServer| {
                let state = crate::glue::contraptions::num(s.state(LIT));
                crate::glue::contraptions::put_back_blocks(&mut s.level(), &[(AT, state)]).len()
            };
            let fell = |s: &TestServer, id: &str| {
                s.dropped_items
                    .iter()
                    .filter(|(_, item)| item == id)
                    .count()
            };
            stand(&mut s, FILTER);
            assert_eq!(land(&mut s), 1);
            assert_eq!(fell(&s, FILTER), 1);
            // Pearls were only copied.
            stand(&mut s, PEARL);
            assert_eq!(land(&mut s), 1);
            assert_eq!(fell(&s, PEARL), 0);
            let data = stand(&mut s, FILTER);
            s.refuse.insert(AT);
            assert_eq!(land(&mut s), 0);
            assert_eq!(fell(&s, FILTER), 0);
            assert_eq!(s.entity_data[&AT], data);

            // One that has nowhere to land.
            let kind = KIND.get().unwrap().name(&s);
            assert!(unlanded_filter(&s, &kind, &data).is_some());
            assert_eq!(unlanded_filter(&s, "mymod:other", &data), None);
        },
    );
}

/// A block entity with an update tag of its own puts the slot's keys in it.
#[test]
fn a_gone_key_is_told_as_gone() {
    let data = Compound::from([
        (AMOUNT_KEY.into(), Tag::Int(4)),
        ("Other".into(), Tag::Int(1)),
    ]);
    let tag = synced_keys(&data);
    assert_eq!(tag.len(), 3);
    assert_eq!(tag.get(&AMOUNT_KEY.into()), Some(&Tag::Int(4)));
    assert_eq!(crate::glue::kinetics::synced(&tag, FILTER_KEY), None);
}

#[test]
fn registration_refuses_what_a_slot_cannot_share() {
    isolated_assembly(
        "glue::interaction::addon_filters::tests::registration_refuses_what_a_slot_cannot_share",
        || {
            fn setup(r: &mut dyn Registrar) {
                use super::super::addon_settings::{
                    ScrollValueSpec, SettingsError, register_scroll_value,
                };
                use crate::api::kinetics::{RegisterPartError, register_part};
                use crate::api::links::{RegisterLinkError, register_link};
                crate::glue::kinetics::register_kinetics(r);
                let ids = ["mymod:slot", "mymod:dial", "mymod:mill", "mymod:sieve"];
                let [slot, dial, mill, sieve] = ids.map(|id| {
                    r.block_key(id);
                    r.block_entity_type(id).blocks(&[id]).build()
                });
                let spec = || FilterSlotSpec::new(ValueBoxPlacement::centred());
                let scroll = || ScrollValueSpec::new("A", 0, 4, 0, 1);
                let register = |r: &mut dyn Registrar, id: &str, kind: &BlockEntityTypeKey| {
                    register_filter_slot(r, id, kind, spec())
                };
                let id = |id: &str| id.to_owned();
                assert_eq!(register(r, "mymod:slot", &slot), Ok(()));
                // Again: replaced, and its type keeps one part.
                assert_eq!(register(r, "mymod:slot", &slot), Ok(()));
                assert_eq!(
                    register(r, "Slot", &slot),
                    Err(FilterSlotError::InvalidId { id: id("Slot") })
                );
                assert_eq!(
                    register(r, "minecraft:barrel", &slot),
                    Err(FilterSlotError::ReservedNamespace {
                        id: id("minecraft:barrel")
                    })
                );
                let flat = ValueBoxPlacement::centred().with_scale(0.0);
                assert_eq!(
                    register_filter_slot(r, "mymod:sieve", &sieve, FilterSlotSpec::new(flat)),
                    Err(FilterSlotError::InvalidPlacement)
                );
                let own = crate::glue::kinetics::kind().unwrap();
                assert_eq!(
                    register(r, "mymod:sieve", &own),
                    Err(FilterSlotError::ActsAsCreate {
                        id: id("mymod:sieve")
                    })
                );

                // A scroll value and a kinetic part, both ways round, by the block or its type.
                register_scroll_value(r, "mymod:dial", &dial, scroll()).unwrap();
                let conflict = |of: &str| Err(FilterSlotError::ConflictingRole { id: id(of) });
                assert_eq!(register(r, "mymod:dial", &sieve), conflict("mymod:dial"));
                assert_eq!(register(r, "mymod:sieve", &dial), conflict("mymod:sieve"));
                assert_eq!(
                    register_scroll_value(r, "mymod:slot", &slot, scroll()),
                    Err(SettingsError::ConflictingRole {
                        id: id("mymod:slot")
                    })
                );
                assert_eq!(register_part(r, "mymod:mill", &mill, |_| None), Ok(()));
                assert_eq!(register(r, "mymod:mill", &mill), conflict("mymod:mill"));
                assert!(matches!(
                    register_part(r, "mymod:slot", &slot, |_| None),
                    Err(RegisterPartError::ConflictingRole { .. })
                ));
                assert!(matches!(
                    register_link(r, "mymod:slot", &slot, |_| None),
                    Err(RegisterLinkError::ConflictingRole { .. })
                ));

                // A belt processor's callback leaves the block entity alone.
                use crate::api::processing::register_belt_processing;
                register_belt_processing("mymod:sieve", |_| todo!()).unwrap();
                assert_eq!(register(r, "mymod:sieve", &sieve), Ok(()));
            }
            let states = [("mymod:slot", 0), ("mymod:dial", 0)];
            let _ = TestServer::with_extra_states(&[], &states, setup);
            assert!(is_registered_id("mymod:slot") && is_registered_id("mymod:sieve"));
        },
    );
}
