//! What Create's blocks drop besides their loot table (`create_engine::drops`), given to every way
//! of breaking them: the game's breaks and the mod's own ([`block_drops`]), explosions
//! ([`loot_drops`]) and what takes a block's drops without breaking it, as the wrench does
//! ([`of_block`]).

use super::server::ServerLevel;
use super::{decor, logistics, states, stock, trains, world};
use crate::platform::{
    BlockInteraction, BlockPart, BlockState, CanDropFromExplosionEvent, Flow, ItemDrop, ItemStack,
    LevelHost, Registrar, ServerHost, Tags, sunrise_part,
};
use create_engine::Block;
use create_engine::drops::{self, Added};
use std::cell::Cell;

thread_local! {
    /// Where the explosion now breaking a block that decays more than its loot lets drops decay.
    static DECAYS: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
}

/// A block broken in level `dim`; `entity`: it had its block entity.
struct Broken {
    dim: usize,
    pos: [i32; 3],
    state: BlockState,
    entity: bool,
}

enum Change {
    Add(ItemStack),
    Set(usize, ItemStack),
}

fn added(broken: &Broken) -> Option<Added> {
    let id = states::id(broken.state)?;
    world::with_world(|w| drops::added(&w.table, id, broken.entity)).flatten()
}

/// Whether a belt broken before in the same tick has taken this segment: it drops no connector, and
/// a pulley is a shaft by then.
fn gone_with_its_belt(broken: &Broken) -> bool {
    world::with_world(|w| w.belt_breaking(broken.dim, broken.pos)) == Some(true)
}

/// What `added` does to the `drops` of `broken`.
fn change(
    tags: &dyn Tags,
    broken: &Broken,
    added: Added,
    drops: impl Iterator<Item = Option<ItemStack>>,
) -> Option<Change> {
    let &Broken { dim, pos, .. } = broken;
    match added {
        Added::Shaft => logistics::shaft_item().map(Change::Add),
        Added::Rail(kind) => trains::rail_item(kind).map(Change::Add),
        Added::Clipboard => decor::dropped_clipboard(dim, pos).map(Change::Add),
        Added::Program => {
            stock::shop::programmed(tags, dim, pos, drops).map(|(i, s)| Change::Set(i, s))
        }
    }
}

/// Every break but an explosion's, also where its drops are collected; a player's or a mob's has
/// been through [`loot_drops`] before.
pub(crate) fn block_drops(
    level: &dyn LevelHost,
    event: &mut crate::platform::BlockDropsEvent<'_>,
) -> Flow {
    let Some(dim) = world::level_index(event.dimension.key().id()) else {
        return Flow::Continue;
    };
    let broken = Broken {
        dim,
        pos: [event.pos.x, event.pos.y, event.pos.z],
        state: event.state,
        entity: event.block_entity.is_some() || event.block_entity_data.is_some(),
    };
    if gone_with_its_belt(&broken) {
        event.drops.clear();
    }
    let Some(added) = added(&broken) else {
        return Flow::Continue;
    };
    let now = event.drops.iter().map(|d| d.stack()?.project());
    let done = match change(level.tags(), &broken, added, now) {
        Some(Change::Add(stack)) => {
            let at = broken.pos.map(|v| f64::from(v) + 0.5);
            let drop = ItemDrop::new(stack, at, [0.0, 0.2, 0.0], 10);
            event.drops.push(drop).map_err(|e| format!("{e:?}"))
        }
        Some(Change::Set(i, stack)) => match event.drops.get_mut(i) {
            Some(mut d) => d.set_stack(stack).map_err(|e| format!("{e:?}")),
            None => Ok(()),
        },
        None => Ok(()),
    };
    if let Err(e) = done {
        crate::create_log!("[create] what a block drops besides its loot was refused: {e}");
    }
    Flow::Continue
}

/// An explosion's breaks. A player's and a mob's come here too, and then to [`block_drops`].
pub(crate) fn loot_drops(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::LootDropsEvent<'_, '_>,
) {
    let (Some((pos, state)), Some(radius)) = (event.context.block, event.context.explosion) else {
        return;
    };
    let decays = DECAYS.take() == Some(pos);
    let Some(lv) = ServerLevel::new(host, event.context.dimension) else {
        return;
    };
    let broken = Broken {
        dim: lv.dim,
        pos,
        state,
        entity: true,
    };
    if gone_with_its_belt(&broken) {
        event.drops.clear();
    }
    let Some(added) = added(&broken) else {
        return;
    };
    if decays && added.decays() {
        let roll = lv.level.with_random(&mut *lv.host, |r| r.next_float());
        if !drops::survives_explosion(radius, roll.unwrap_or(0.0)) {
            return;
        }
    }
    let now = (0..event.drops.len()).map(|i| event.drops.get(i));
    let done = match change(lv.host.tags(), &broken, added, now) {
        Some(Change::Add(stack)) => event.drops.push(stack),
        Some(Change::Set(i, stack)) => event.drops.set(i, stack).map(|_| ()),
        None => return,
    };
    if let Err(e) = done {
        crate::create_log!("[create] what a block drops besides its loot was refused: {e:?}");
    }
}

/// `Block.getDrops` of the block at `pos`, broken by `player` with `tool`. Nothing breaks.
pub(crate) fn of_block(
    lv: &mut ServerLevel<'_>,
    pos: [i32; 3],
    tool: &ItemStack,
    player: crate::platform::PlayerRef,
) -> Vec<ItemStack> {
    let Some(state) = lv.block_state(pos) else {
        return Vec::new();
    };
    let mut drops = lv
        .level
        .block_drops(&mut *lv.host, pos, Some(tool), Some(player.entity()))
        .ok()
        .flatten()
        .unwrap_or_default();
    let broken = Broken {
        dim: lv.dim,
        pos,
        state,
        entity: lv.host.block_entity(lv.level, pos).is_some(),
    };
    if let Some(added) = added(&broken) {
        let now = drops.iter().cloned().map(Some);
        match change(lv.host.tags(), &broken, added, now) {
            Some(Change::Add(stack)) => drops.push(stack),
            Some(Change::Set(i, stack)) => drops[i] = stack,
            None => {}
        }
    }
    drops
}

/// Tells [`loot_drops`], which hears an explosion's radius only, whether its drops decay.
struct Exploded;

#[sunrise_part]
impl BlockPart for Exploded {
    fn can_drop_from_explosion(
        &self,
        _level: &dyn LevelHost,
        event: &mut CanDropFromExplosionEvent<'_>,
    ) -> Option<bool> {
        let decays = event.explosion.interaction == BlockInteraction::DestroyWithDecay;
        DECAYS.set(decays.then_some([event.pos.x, event.pos.y, event.pos.z]));
        None
    }
}

pub(crate) fn register(r: &mut dyn Registrar) {
    for block in [Block::Belt, Block::CartAssembler] {
        states::block_part(r, block, Exploded);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::deployer_clicks::{PLAYER, POS, clear, place, run};
    use crate::glue::names::Named as _;
    use crate::glue::trains::test_server::{
        AIR, ASSEMBLER, BELT, BELT_END, BELT_MIDDLE, TestServer,
    };
    use crate::platform::__private::BlockDropsCall;
    use crate::platform::__private::built;
    use crate::platform::prelude::BlockEntitiesHost as _;
    use crate::platform::{
        BlockUpdateFlags, HookList, HookListJournal, HookListStorage, ItemKey, LevelDimension,
        PreparedBlockDrops, PreparedBlockDropsAccess, StackWriteError, dispatch_block_drops,
        dispatch_loot_drops,
    };
    use std::num::NonZeroU32;

    const CLIPBOARD: &str = "create:clipboard[face=wall,facing=north,written=true]";
    const CLOTH: &str = "create:red_table_cloth[entity=true]";
    const ITEMS: &[&str] = &["create:red_table_cloth"];

    /// What an explosion of `radius` (or none: a player's break) leaves of the block at [`POS`],
    /// of whose loot `kept` is left.
    fn exploded(s: &mut TestServer, radius: Option<f32>, kept: &[&str]) -> Vec<ItemStack> {
        let mut drops: Vec<_> = kept.iter().map(|id| s.stack(id, 1)).collect();
        let context = built::LootDrops {
            table: "",
            dimension: "minecraft:overworld",
            origin: [0.5, 64.5, 0.5],
            block: Some((POS, s.blocks[&POS])),
            entity: None,
            player: None,
            damage_source: None,
            weapon: None,
            tool: None,
            explosion: radius,
            used: false,
        }
        .into();
        let mut journal = HookListJournal::new(
            HookListStorage::Resizable(&mut drops),
            |stack: &ItemStack| Some(stack.clone()),
            |stack| Ok::<_, StackWriteError>(stack.clone()),
        );
        let mut list = HookList::new(&mut journal, "loot_drops", "drops");
        dispatch_loot_drops(s, &context, &mut list);
        drops
    }

    fn names(s: &TestServer, drops: &[ItemStack]) -> Vec<String> {
        drops.iter().map(|d| d.item().name(s)).collect()
    }

    /// The game's list of a break's drops.
    struct Listed(Vec<ItemDrop>);

    impl PreparedBlockDropsAccess for Listed {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn stack_metadata(&self, i: usize) -> Option<(ItemKey, NonZeroU32, Option<u32>)> {
            let stack = &self.0.get(i)?.stack;
            Some((stack.item(), NonZeroU32::new(stack.count())?, None))
        }
        fn project_stack(
            &self,
            i: usize,
            _: (ItemKey, NonZeroU32, Option<u32>),
        ) -> Option<ItemStack> {
            Some(self.0.get(i)?.stack.clone())
        }
        fn position(&self, i: usize) -> Option<[f64; 3]> {
            Some(self.0.get(i)?.position)
        }
        fn delta_movement(&self, i: usize) -> Option<[f64; 3]> {
            Some(self.0.get(i)?.velocity)
        }
        fn pickup_delay(&self, i: usize) -> Option<i32> {
            Some(self.0.get(i)?.pickup_delay)
        }
        fn thrower(&self, i: usize) -> Option<Option<u128>> {
            Some(self.0.get(i)?.thrower)
        }
        fn target(&self, i: usize) -> Option<Option<u128>> {
            Some(self.0.get(i)?.target)
        }
        fn no_gravity(&self, i: usize) -> Option<bool> {
            Some(self.0.get(i)?.no_gravity)
        }
        fn age(&self, i: usize) -> Option<i32> {
            Some(self.0.get(i)?.age)
        }
        fn set_stack(&mut self, i: usize, stack: ItemStack) -> Result<bool, StackWriteError> {
            self.0[i].stack = stack;
            Ok(true)
        }
        fn set_position(&mut self, _: usize, _: [f64; 3]) -> bool {
            unreachable!()
        }
        fn set_delta_movement(&mut self, _: usize, _: [f64; 3]) -> bool {
            unreachable!()
        }
        fn set_pickup_delay(&mut self, _: usize, _: i32) -> bool {
            unreachable!()
        }
        fn set_thrower(&mut self, _: usize, _: Option<u128>) -> bool {
            unreachable!()
        }
        fn set_target(&mut self, _: usize, _: Option<u128>) -> bool {
            unreachable!()
        }
        fn set_no_gravity(&mut self, _: usize, _: bool) -> bool {
            unreachable!()
        }
        fn set_age(&mut self, _: usize, _: i32) -> bool {
            unreachable!()
        }
        fn push(&mut self, drop: ItemDrop) -> Result<(), StackWriteError> {
            self.0.push(drop);
            Ok(())
        }
        fn insert(&mut self, _: usize, _: ItemDrop) -> Result<bool, StackWriteError> {
            unreachable!()
        }
        fn replace(&mut self, _: usize, _: ItemDrop) -> Result<bool, StackWriteError> {
            unreachable!()
        }
        fn remove(&mut self, _: usize) -> bool {
            unreachable!()
        }
        fn clear(&mut self) {
            self.0.clear();
        }
        fn truncate(&mut self, _: usize) {
            unreachable!()
        }
        fn swap(&mut self, _: usize, _: usize) -> bool {
            unreachable!()
        }
    }

    /// What a break that collects its drops (a deployer's, a drill's, a player's) leaves of the
    /// block at [`POS`], whose loot is `loot`.
    fn broken(s: &mut TestServer, loot: &[&str]) -> Vec<ItemStack> {
        let at = POS.map(|v| f64::from(v) + 0.5);
        let drop = |id: &&str| ItemDrop::new(s.stack(id, 1), at, [0.0; 3], 10);
        let mut listed = Listed(loot.iter().map(drop).collect());
        let (level, state) = (s.level().level, s.blocks[&POS]);
        let (mut experience, mut cancel) = (0, false);
        dispatch_block_drops(
            &s.level_view(),
            BlockDropsCall {
                dimension: LevelDimension::Overworld,
                pos: crate::platform::BlockPos {
                    x: POS[0],
                    y: POS[1],
                    z: POS[2],
                },
                state,
                breaker: None,
                breaker_entity: None,
                block_entity: s.block_entity(level, POS),
                block_entity_data: None,
                tool: None,
                drops: PreparedBlockDrops::new(&mut listed),
                experience: &mut experience,
                cancel: &mut cancel,
            },
        );
        assert!(!cancel);
        listed.0.into_iter().map(|d| d.stack).collect()
    }

    /// Every break but an explosion's has its block's drops whole, so what collects them (a
    /// deployer) gets a clipboard too.
    #[test]
    fn a_break_s_drops_are_whole() {
        run(
            "glue::drops::tests::a_break_s_drops_are_whole",
            &[(CLIPBOARD, 0), (CLOTH, 0)],
            ITEMS,
            |s| {
                s.tells_all = true;
                s.tag_item("create:table_cloths", ITEMS[0]);
                let connector = "create:belt_connector";
                for (name, loot, want) in [
                    (BELT, &[connector][..], &[connector, "create:shaft"][..]),
                    (BELT_MIDDLE, &[connector], &[connector]),
                    (ASSEMBLER, &[], &["minecraft:powered_rail"]),
                    (CLIPBOARD, &[], &["create:clipboard"]),
                    (CLOTH, ITEMS, ITEMS),
                ] {
                    place(s, POS, name);
                    s.set_entity_kind(POS, crate::glue::kinetics::kind().unwrap());
                    if name == CLOTH {
                        stock::shop::test_shop(POS, [0, 64, 9]);
                    }
                    let drops = broken(s, loot);
                    assert_eq!(names(s, &drops), want);
                    let programmed = crate::glue::items::custom(&drops[0]);
                    let programmed = programmed.contains_key(&"AutoRequest".into());
                    assert_eq!(programmed, name == CLOTH);
                    clear(s, POS);
                }
                // The rest of a belt broken earlier in the tick.
                let next = [POS[0], POS[1], POS[2] + 1];
                place(s, next, BELT_END);
                place(s, POS, BELT);
                s.set_entity_kind(POS, crate::glue::kinetics::kind().unwrap());
                clear(s, next);
                let drops = broken(s, &[connector]);
                assert_eq!(names(s, &drops), ["create:shaft"]);
            },
        );
    }

    /// `getDrops` runs for an explosion too; a player's break is told its drops a second time,
    /// and adds to them only then.
    #[test]
    fn an_explosion_leaves_the_shaft_and_the_rail() {
        run(
            "glue::drops::tests::an_explosion_leaves_the_shaft_and_the_rail",
            &[(CLIPBOARD, 0), (CLOTH, 0)],
            ITEMS,
            |s| {
                let connector = "create:belt_connector";
                place(s, POS, BELT);
                let left = exploded(s, Some(4.0), &[connector]);
                assert_eq!(names(s, &left), [connector, "create:shaft"]);
                let left = exploded(s, None, &[connector]);
                assert_eq!(names(s, &left), [connector]);
                place(s, POS, BELT_MIDDLE);
                let left = exploded(s, Some(4.0), &[]);
                assert!(left.is_empty());
                clear(s, POS);
                place(s, POS, ASSEMBLER);
                let left = exploded(s, Some(4.0), &[]);
                assert_eq!(names(s, &left), ["minecraft:powered_rail"]);
                assert!(exploded(s, None, &[]).is_empty());
            },
        );
    }

    /// `BeltBlock.onRemove` takes the whole belt with its first segment blown up: one connector, and
    /// a shaft of each pulley.
    #[test]
    fn a_belt_blown_up_whole_drops_one_connector() {
        const NEXT: [i32; 3] = [POS[0], POS[1], POS[2] + 1];
        run(
            "glue::drops::tests::a_belt_blown_up_whole_drops_one_connector",
            &[],
            &[],
            |s| {
                let connector = "create:belt_connector";
                s.tells_all = true;
                place(s, NEXT, BELT);
                place(s, POS, BELT_END);
                clear(s, NEXT);
                let left = exploded(s, Some(4.0), &[connector]);
                assert_eq!(
                    names(s, &left),
                    [connector, "create:shaft"],
                    "another belt's"
                );
                place(s, NEXT, BELT_END);
                clear(s, POS);
                place(s, POS, BELT);
                clear(s, NEXT);
                let left = exploded(s, Some(4.0), &[connector]);
                assert_eq!(names(s, &left), ["create:shaft"]);
            },
        );
    }

    /// The shaft and the rail are rolled from loot tables with `survives_explosion`; a clipboard
    /// isn't.
    #[test]
    fn a_decaying_explosion_takes_some_of_the_shafts() {
        run(
            "glue::drops::tests::a_decaying_explosion_takes_some_of_the_shafts",
            &[(CLIPBOARD, 0), (CLOTH, 0)],
            ITEMS,
            |s| {
                s.random = Some(crate::platform::LegacyRandomSource::new(1116));
                let mut left = |name, at| {
                    place(s, POS, name);
                    let n = (0..64)
                        .map(|_| {
                            DECAYS.set(Some(at));
                            exploded(s, Some(4.0), &[]).len()
                        })
                        .sum::<usize>();
                    clear(s, POS);
                    n
                };
                let some = left(BELT, POS);
                assert!((1..40).contains(&some), "{some} of 64");
                assert_eq!(left(BELT, [9, 9, 9]), 64, "another block's decay");
                assert_eq!(left(CLIPBOARD, POS), 64);
            },
        );
    }

    /// `IWrenchable.onSneakWrenched` gives `Block.getDrops`.
    #[test]
    fn what_takes_a_block_s_drops_gets_all_of_them() {
        run(
            "glue::drops::tests::what_takes_a_block_s_drops_gets_all_of_them",
            &[(CLIPBOARD, 0), (CLOTH, 0)],
            ITEMS,
            |s| {
                s.tag_item("create:table_cloths", ITEMS[0]);
                let wrench = s.stack("create:wrench", 1);
                s.act(PLAYER, Some(&wrench));
                let player = crate::platform::prelude::ServicesServerHost::players(s)
                    .acting_player()
                    .unwrap();
                let mut of = |name| {
                    place(s, POS, name);
                    s.set_entity_kind(POS, crate::glue::kinetics::kind().unwrap());
                    if name == CLOTH {
                        stock::shop::test_shop(POS, [0, 64, 9]);
                    }
                    let drops = of_block(&mut s.level(), POS, &wrench, player);
                    let ids = names(s, &drops);
                    clear(s, POS);
                    (ids, drops)
                };
                assert_eq!(of(BELT).0, ["create:belt_connector", "create:shaft"]);
                assert_eq!(of(ASSEMBLER).0, ["minecraft:powered_rail"]);
                assert_eq!(of(CLIPBOARD).0, ["create:clipboard"]);
                let (ids, drops) = of(CLOTH);
                assert_eq!(ids, ITEMS);
                let request = crate::glue::items::custom(&drops[0]);
                assert!(request.contains_key(&"AutoRequest".into()));
            },
        );
    }

    /// `DeployerBlockEntity` clears its filter only: what its player has is thrown out as it
    /// goes. Moved away (`/clone move`), its copy has it.
    #[test]
    fn a_deployer_set_over_throws_out_what_it_has() {
        const DEPLOYER: &str = "create:deployer[axis_along_first=false,facing=down]";
        run(
            "glue::drops::tests::a_deployer_set_over_throws_out_what_it_has",
            &[(DEPLOYER, 0)],
            &[],
            |s| {
                s.tells_all = true;
                let items = ["minecraft:coal", "minecraft:diamond"];
                crate::glue::processing::stacks::publish_test_items(s, &items);
                let cleared = BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS;
                let moved = cleared | BlockUpdateFlags::SUPPRESS_DROPS;
                for (flags, want) in [(cleared, vec![3, 2]), (moved, vec![])] {
                    place(s, POS, DEPLOYER);
                    world::with_world(|w| {
                        let d = w.dims[0].deployers.get_mut(&POS).unwrap();
                        d.held = Some(("minecraft:coal".to_owned(), 3));
                        let left = create_engine::deployer::Stack {
                            item: "minecraft:diamond".to_owned(),
                            count: 2,
                            ..Default::default()
                        };
                        d.inventory = vec![(1, left)];
                    });
                    s.dropped.clear();
                    let air = s.state(AIR);
                    assert!(s.level().set_state(POS, air, flags));
                    for _ in 0..2 {
                        crate::glue::subsystem::Subsystem::level_tick(
                            &crate::glue::processing::Processing,
                            &mut s.level(),
                        );
                    }
                    let dropped: Vec<_> = s.dropped.iter().map(|d| d.1).collect();
                    assert_eq!(dropped, want);
                }
            },
        );
    }
}
