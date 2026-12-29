//! A filter asks another mod's item what it holds before it answers, on a belt too.

use super::*;
use crate::glue::fluids::item_tanks::tests::{CANISTER, filled, know, register};
use crate::glue::items::filters;
use crate::glue::trains::test_server::{TestServer, isolated_assembly};
use crate::glue::world::with_test_world;
use crate::platform::{Hooks, ModEntry, Registrar, RegistrationContext};
use create_engine::belt::{Inventory, Item, Part, Segment, Slope, Surroundings as _};

struct Canisters;

#[crate::platform::__subscriptions]
impl Hooks for Canisters {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        register(r);
    }
}

const DEPOT: &str = "create:depot";
const FUNNEL: &str = "create:brass_belt_funnel[facing=east,powered=false,shape=pushing]";
const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=straight]";
const START: &str = "create:belt[casing=false,facing=east,part=start,slope=horizontal]";
const END: &str = "create:belt[casing=false,facing=east,part=end,slope=horizontal]";
const BELT: [i32; 3] = [0, 63, 0];
const OVER: [i32; 3] = [0, 64, 0];
const LAST: [i32; 3] = [1, 63, 0];
const OVER_LAST: [i32; 3] = [1, 64, 0];

fn block(s: &mut TestServer, pos: [i32; 3], name: &str, slots: usize) {
    s.place(pos, name);
    let state = crate::glue::states::id(s.state(name)).unwrap();
    with_world(|w| w.apply_block_change(0, pos, 0, state, false));
    s.container(pos, name, slots);
    s.set_entity_kind(pos, crate::glue::kinetics::kind().unwrap());
}

/// `BeltFunnelInteractionHandler.checkForFunnels` and `BrassTunnelBlockEntity.insertIntoTunnel`:
/// canisters nobody asked yet pass the filter for lava when they hold it, and only then.
#[test]
fn a_filter_over_a_belt_asks_what_a_canister_holds() {
    isolated_assembly(
        "glue::logistics::filter_tests::a_filter_over_a_belt_asks_what_a_canister_holds",
        || {
            let blocks = [(DEPOT, 0), (FUNNEL, 0), (TUNNEL, 0), (START, 0), (END, 1)];
            let items = [CANISTER, "create:attribute_filter"];
            let (mut s, world) = {
                let probe = ModEntry::new("tankprobe", Box::new(Canisters));
                TestServer::with_create_and_addon(&blocks, &items, Some(probe))
            };
            know(&mut s);
            with_test_world(world, || {
                crate::glue::world::note_level(s.level().level, 0);
                s.whole_transactions = true;
                crate::glue::processing::stacks::publish_test_items(&s, &[CANISTER]);
                let behind = [-1, 64, 0];
                let ahead = [2, 63, 0];
                block(&mut s, BELT, START, 0);
                block(&mut s, LAST, END, 0);
                block(&mut s, OVER, FUNNEL, 0);
                block(&mut s, OVER_LAST, TUNNEL, 1);
                for depot in [behind, ahead] {
                    block(&mut s, depot, DEPOT, create_engine::depot::SLOTS);
                }
                let segment = Segment {
                    facing: Dir::East,
                    slope: Slope::Horizontal,
                    part: Part::Start,
                };
                let filter = filters::filter_of(&s, &filters::tests::holding(&s, "minecraft:lava"));
                with_world(|w| {
                    for pos in [BELT, LAST] {
                        w.dims[0].belt_of.insert(pos, BELT);
                    }
                    let belt = create_engine::world::Belt {
                        chain: vec![BELT, LAST],
                        segment,
                        items: Inventory::fresh(Vec::new()),
                        passengers: Default::default(),
                    };
                    w.dims[0].belts.insert(BELT, belt);
                    w.dims[0].chute_filters.insert(OVER, filter.clone());
                    let side = (OVER_LAST, Dir::East);
                    w.dims[0].tunnel_filters.insert(side, filter);
                    let mut turns = w.block_entity_ticks(0, 0);
                    while turns.next(w).is_some() {}
                });
                for (fluid, funnel, tunnel) in [
                    ("minecraft:water", Some(1), None),
                    ("minecraft:lava", Some(0), Some(0)),
                ] {
                    let canister = filled(&s, CANISTER, 1, fluid, 1000);
                    let item = Item::new(items::key_of(&s, &canister), 1, 0, false);
                    for depot in [behind, ahead] {
                        with_world(|w| w.dims[0].depots.insert(depot, None));
                    }
                    filters::forget_answers();
                    let mut lv = s.level();
                    let given =
                        tunnel::insert_into_tunnel(&mut lv, OVER_LAST, Dir::East, &item, false);
                    assert_eq!(given, tunnel, "{fluid}");
                    filters::forget_answers();
                    let mut side = belt::BeltSide {
                        lv: &mut lv,
                        controller: BELT,
                        segment,
                        length: 2,
                        rpm: 32.0,
                        positive: true,
                    };
                    assert_eq!(side.funnel_insert(0, &item), funnel, "{fluid}");
                }
            });
        },
    );
}
