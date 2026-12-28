//! Other mods' placement helpers (`create::api::placement`): the ghost's target after Create's
//! own helpers', and the click their block hands them.

use super::helpers::place_in_world;
use crate::api::placement::{PlacementHelper, PlacementLook, PlacementOffset};
use crate::glue::addon_calls::Role;
use crate::glue::items::sneaking;
use crate::glue::server::ServerLevel;
use crate::platform::{
    BlockClick, BlockHit, BlockState, InteractionResult, ItemStack, PlayerRef, ServerHost,
};
use std::sync::RwLock;

/// The helpers by their ids, in the order they registered.
static HELPERS: RwLock<Vec<(String, PlacementHelper)>> = RwLock::new(Vec::new());

pub(crate) fn register(id: &str, helper: PlacementHelper) {
    Role::PlacementHelper.registered(id);
    let mut helpers = HELPERS.write().unwrap_or_else(|e| e.into_inner());
    match helpers.iter_mut().find(|(known, _)| known == id) {
        Some((_, known)) => *known = helper,
        None => helpers.push((id.to_owned(), helper)),
    }
}

fn helpers() -> Vec<(String, PlacementHelper)> {
    HELPERS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `matchesItem`.
fn takes_item(host: &dyn ServerHost, id: &str, helper: &PlacementHelper, s: &ItemStack) -> bool {
    Role::PlacementHelper.call(id, "item", || (helper.item)(host, s)) == Some(true)
}

/// Whether an addon's helper takes `stack`.
pub(super) fn helps(host: &dyn ServerHost, stack: &ItemStack) -> bool {
    helpers()
        .iter()
        .any(|(id, helper)| takes_item(host, id, helper, stack))
}

/// `matchesItem`, `matchesState` and `getOffset` of `helper` for `look`.
fn offset(
    host: &dyn ServerHost,
    id: &str,
    helper: &PlacementHelper,
    look: &PlacementLook<'_>,
) -> Option<PlacementOffset> {
    if !takes_item(host, id, helper, look.stack)
        || Role::PlacementHelper.call(id, "state", || (helper.state)(host, look.state))
            != Some(true)
    {
        return None;
    }
    Role::PlacementHelper.call(id, "offset", || (helper.offset)(host, look))?
}

/// The state `offset` places: its own, else `stack`'s block's default one.
fn placed(
    host: &dyn ServerHost,
    stack: &ItemStack,
    offset: &PlacementOffset,
) -> Option<BlockState> {
    offset
        .state
        .or_else(|| host.block_state_default(host.item_block(stack.item())?))
}

fn look<'a>(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    hit: BlockHit,
    stack: &'a ItemStack,
) -> Option<PlacementLook<'a>> {
    Some(PlacementLook {
        level: lv.level,
        pos,
        state: lv.block_state(pos)?,
        hit,
        player,
        stack,
    })
}

/// The first addon helper's target for `stack` at `hit` on the block at `pos`: the place and the
/// ghost's state.
pub(super) fn target(
    lv: &ServerLevel<'_>,
    player: PlayerRef,
    pos: [i32; 3],
    hit: BlockHit,
    stack: &ItemStack,
) -> Option<([i32; 3], BlockState)> {
    let helpers = helpers();
    if helpers.is_empty() {
        return None;
    }
    let look = look(lv, player, pos, hit, stack)?;
    helpers.iter().find_map(|(id, helper)| {
        let offset = offset(&*lv.host, id, helper, &look)?;
        Some((offset.pos, placed(&*lv.host, stack, &offset)?))
    })
}

/// `create::api::placement::use_helper`.
pub(crate) fn click(
    host: &mut dyn ServerHost,
    id: &str,
    click: &BlockClick<'_>,
) -> Option<InteractionResult> {
    let stack = click.stack?;
    let (id, helper) = helpers().into_iter().find(|(known, _)| known == id)?;
    let player = crate::glue::clicker(host, click)?;
    if sneaking(&*host, player) || player.may_build(&*host) != Some(true) {
        return None;
    }
    let dimension = click.dimension.key().id().to_owned();
    let mut lv = ServerLevel::new(host, &dimension)?;
    let look = look(&lv, player, click.pos, click.hit, stack)?;
    let offset = offset(&*lv.host, &id, &helper, &look)?;
    // `PlacementOffset.isReplaceable`.
    if !lv.free(offset.pos) {
        return None;
    }
    let state = placed(&*lv.host, stack, &offset)?;
    let answer = place_in_world(&mut lv, player, click, offset.pos, state);
    (answer != InteractionResult::Pass).then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::placement::{register_placement_helper, use_helper};
    use crate::glue::deployer_clicks::{PLAYER, POS, clear, place};
    use crate::glue::interaction::placement;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use crate::platform::prelude::*;
    use crate::platform::{
        BlockFace, ClipHit, GameMode, Hand, Hooks, LevelDimension, LogicalSide, ModEntry,
        Registrar, RegistrationContext,
    };
    use create_engine::kinetics::Dir;

    const ROD: &str = "mymod:rod[lit=false]";
    const LIT: &str = "mymod:rod[lit=true]";
    const STATES: &[(&str, u16)] = &[(ROD, 0), (LIT, 1), ("minecraft:stone", 0)];
    const ITEMS: &[&str] = &["mymod:rod", "mymod:wand"];
    const ABOVE: [i32; 3] = [0, 65, 0];
    const FACE: ([i32; 3], Dir, [f64; 3]) = (POS, Dir::North, [0.5, 64.5, 0.0]);

    /// The mod of the rod, which asks for its block.
    struct Rods;

    #[crate::platform::__subscriptions]
    impl Hooks for Rods {
        fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
            r.block_key("mymod:rod");
        }
    }

    /// Runs `f` as the test `test` (its path) with the whole mod beside [`Rods`], and a player.
    fn run(test: &str, f: impl FnOnce(&mut TestServer)) {
        isolated_assembly(test, || {
            let rods = ModEntry::new("mymod", Box::new(Rods));
            let (mut s, world) = TestServer::with_create_and_addon(STATES, ITEMS, Some(rods));
            with_test_world(world, || {
                s.join(PLAYER);
                f(&mut s);
            });
        });
    }

    /// A rod on a rod goes above it as that one is.
    fn rod() -> PlacementHelper {
        PlacementHelper::new(
            |host, stack| stack.item().id(host) == Some("mymod:rod"),
            |host, state| state.block().id(host) == Some("mymod:rod"),
            |_, look| {
                assert_eq!(look.hit.face, [0, 0, -1]);
                let [x, y, z] = look.pos;
                Some(PlacementOffset::new([x, y + 1, z]).with_state(look.state))
            },
        )
    }

    fn click(s: &mut TestServer, item: &str) -> InteractionResult {
        let stack = s.stack(item, 2);
        s.click(
            PLAYER,
            Some(&stack),
            FACE,
            &[|host, _, click| use_helper(host, "mymod:rod", click)],
        )
    }

    fn ghost(s: &mut TestServer, item: &str) -> Option<([i32; 3], String)> {
        let stack = s.stack(item, 1);
        s.act(PLAYER, Some(&stack));
        let player = crate::glue::player_of(&*s, PLAYER).unwrap();
        s.picked = Some(ClipHit {
            miss: false,
            block: POS,
            face: BlockFace::North,
            location: FACE.2,
            inside: false,
            world_border: false,
        });
        let (at, ghost, told) = placement::target_for_tests(s, player)?;
        let free = s.level().free(at);
        assert_eq!(told, if free { item } else { "" }, "who has the click");
        Some((at, ghost))
    }

    fn at(s: &TestServer, pos: [i32; 3]) -> Option<String> {
        s.block_state_string(*s.blocks.get(&pos)?)
    }

    #[test]
    fn an_addon_helper_shows_its_ghost_and_places_there() {
        run(
            "glue::interaction::addon_helpers::tests::an_addon_helper_shows_its_ghost_and_places_there",
            |s| {
                let (block, item) = (s.state(ROD).block(), s.stack("mymod:rod", 1).item());
                s.block_items.push((block, item));
                place(s, POS, LIT);
                assert_eq!(ghost(s, "mymod:rod"), None);
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);

                register_placement_helper("mymod:rod", rod()).unwrap();
                assert_eq!(ghost(s, "mymod:rod"), Some((ABOVE, LIT.to_owned())));
                assert_eq!(ghost(s, "mymod:wand"), None);
                assert_eq!(click(s, "mymod:wand"), InteractionResult::Pass);
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Success);
                assert_eq!(at(s, ABOVE).as_deref(), Some(LIT));
                assert_eq!(s.carried(PLAYER), [("mymod:rod".to_owned(), 1)]);

                // The place is taken now, and the click goes on.
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);
                clear(s, ABOVE);
                s.sneaking = true;
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);
                assert_eq!(at(s, ABOVE).as_deref(), Some("minecraft:air"));
                // The game itself hands no such click over; one asked for otherwise is left too.
                let stack = s.stack("mymod:rod", 2);
                let asked = crate::platform::__private::parts_installation::block_click(
                    LogicalSide::Server,
                    LevelDimension::Overworld,
                    POS,
                    BlockHit::new(FACE.2, FACE.1.offset(), false),
                    Hand::Main,
                    Some(&stack),
                    (PLAYER, 0),
                );
                assert_eq!(use_helper(s, "mymod:rod", &asked), None);
                s.sneaking = false;
                assert_eq!(use_helper(s, "mymod:none", &asked), None);
                assert!(use_helper(s, "mymod:rod", &asked).is_some());
                clear(s, ABOVE);

                s.set_game_mode(PLAYER, GameMode::Adventure);
                assert_eq!(ghost(s, "mymod:rod"), None);
                assert_eq!(use_helper(s, "mymod:rod", &asked), None);
                s.set_game_mode(PLAYER, GameMode::Survival);

                place(s, POS, "minecraft:stone");
                assert_eq!(ghost(s, "mymod:rod"), None);
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);
            },
        );
    }

    /// Without a state of its own a helper places the held block's default one.
    #[test]
    fn a_helper_without_a_state_places_the_default_one() {
        run(
            "glue::interaction::addon_helpers::tests::a_helper_without_a_state_places_the_default_one",
            |s| {
                let (block, item) = (s.state(ROD).block(), s.stack("mymod:rod", 1).item());
                s.block_items.push((block, item));
                place(s, POS, LIT);
                let plain = PlacementHelper {
                    offset: |_, _| Some(PlacementOffset::new(ABOVE)),
                    ..rod()
                };
                register_placement_helper("mymod:rod", plain).unwrap();
                assert_eq!(ghost(s, "mymod:rod"), Some((ABOVE, ROD.to_owned())));
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Success);
                assert_eq!(at(s, ABOVE).as_deref(), Some(ROD));
                // The ghost stays where the place is taken, and the click is the game's.
                assert_eq!(ghost(s, "mymod:rod"), Some((ABOVE, ROD.to_owned())));
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);
            },
        );
    }

    #[test]
    fn a_helper_that_panics_is_dropped_and_the_click_goes_on() {
        run(
            "glue::interaction::addon_helpers::tests::a_helper_that_panics_is_dropped_and_the_click_goes_on",
            |s| {
                let (block, item) = (s.state(ROD).block(), s.stack("mymod:rod", 1).item());
                s.block_items.push((block, item));
                place(s, POS, LIT);
                let broken = PlacementHelper {
                    offset: |_, _| panic!("no place"),
                    ..rod()
                };
                register_placement_helper("mymod:rod", broken).unwrap();
                assert_eq!(click(s, "mymod:rod"), InteractionResult::Pass);
                assert!(Role::PlacementHelper.dropped("mymod:rod"));
                let stack = s.stack("mymod:rod", 1);
                assert!(!helps(&*s, &stack));
                assert_eq!(ghost(s, "mymod:rod"), None);
                // Registered again, it helps again, in the old one's place.
                register_placement_helper("mymod:rod", rod()).unwrap();
                assert_eq!(helpers().len(), 1);
                assert_eq!(ghost(s, "mymod:rod"), Some((ABOVE, LIT.to_owned())));
            },
        );
    }
}
