//! Create's fluid stores through `FLUIDS`, for other mods' pipes, dispensers and buckets: a
//! fluid tank's block answers with its controller's one tank (`handlerForCapability`), a
//! boiler's with `BoilerFluidHandler`, a creative tank's with `CreativeSmartFluidTank`, a basin's
//! with its outputs then inputs, a spout's (but from below) and an item drain's (but from above)
//! with their tank, a hose pulley's (only on its pipe side) with `HosePulleyFluidHandler`
//! (`registerCapabilities` of each). The rules are `create_engine::fluid_handler`'s. Contents are
//! the engine's, written at once under the store's [`StoreJournal`]: an abort puts them back
//! (the game puts back the blocks a hose pulley filled or drew), and clients, comparators and
//! saves hear of them at the commit.

use super::super::world::{level_of, with_world};
use crate::glue::journal::StoreJournal;
use crate::glue::logistics::names;
use crate::glue::names::Named as _;
use crate::platform::HostBlockStates as _;
use crate::platform::{
    BlockCapabilityOffer, BlockEntityRef, BlockSide, BlockState, Components, Compound,
    FluidResource, FluidStack, Host, LevelHost, Overanswered, ResourceHandler, RootCommitJournal,
    ServerHost, SnapshotJournal as _, Tag, TransactionContext, TransactionError,
};
use create_engine::Block;
use create_engine::fluid_handler::{Reached, answers};
use create_engine::kinetics::Dir;
use create_engine::tank::{Bottle, Fluid, Potion};

const POTION_CONTENTS: &str = "minecraft:potion_contents";
/// `AllDataComponents.POTION_FLUID_BOTTLE_TYPE`.
const BOTTLE_TYPE: &str = "create:potion_fluid_bottle_type";

/// Offers the handler of Create's fluid stores that answer through `side`; none for others.
pub(crate) fn offer(
    _level: &dyn LevelHost,
    side: BlockSide,
    state: BlockState,
    _entity: BlockEntityRef,
    offer: &mut BlockCapabilityOffer<'_, dyn ResourceHandler<FluidResource>>,
) {
    let Some(id) = super::super::states::id(state) else {
        return;
    };
    let Some((block, facing)) =
        with_world(|w| w.table.get(id).map(|(b, info)| (b, info.facing))).flatten()
    else {
        return;
    };
    let pipe = facing
        .filter(|_| block == Block::HosePulley)
        .map(create_engine::hose::pipe_side);
    if !answers(block, side.side.map(|d| Dir::ALL[d as usize]), pipe) {
        return;
    }
    let Some(dim) = level_of(side.level) else {
        return;
    };
    let (level, pos) = (side.level, side.pos);
    if block == Block::PortableFluidInterface {
        offer.offer(move || crate::glue::contraptions::interface::fluids(level, dim, pos));
    } else if block == Block::HosePulley {
        offer.offer(move || Box::new(super::plumbing::HoseFluids { level, dim, pos }));
    } else {
        offer.offer(move || Box::new(StoreFluids { dim, pos }));
    }
}

/// The engine's fluid for `resource` (`FluidStack` with its components); none for a fluid the
/// game holds unresolved or with components the engine can't name.
pub(crate) fn fluid_of(host: &dyn Host, resource: &FluidResource) -> Option<Fluid> {
    let stack = resource.to_stack(1);
    let key = stack.key()?;
    let components = stack
        .components
        .as_deref()
        .map(Components::as_nbt)
        .filter(|c| !c.is_empty());
    if host.fluid_key(Fluid::POTION_ID) == Some(key) {
        let c = components?;
        let contents = c
            .get(&POTION_CONTENTS.into())
            .map(crate::glue::logistics::items::contents_of_tag)
            .unwrap_or_default();
        let bottle = match c.get(&BOTTLE_TYPE.into()) {
            Some(Tag::String(s)) => match s.to_string_lossy().as_str() {
                "splash" => Bottle::Splash,
                "lingering" => Bottle::Lingering,
                _ => Bottle::Regular,
            },
            _ => Bottle::Regular,
        };
        return Some(Fluid::Potion(Potion::new(contents, bottle)));
    }
    let named = Fluid::ALL
        .into_iter()
        .find(|f| host.fluid_key(f.id()) == Some(key));
    let id = match named {
        Some(f) => f.id().to_owned(),
        None => key.name(host),
    };
    if id.is_empty() {
        return None;
    }
    learn(host, &id);
    let Some(c) = components else {
        return Fluid::of_registry_id(&id);
    };
    if depth(c) > MAX_DEPTH {
        refused(&id, "its data is nested too deeply to be saved");
        return None;
    }
    let fluid = Fluid::offered(&names::fluid_key(&id, c)?);
    if fluid.is_none() {
        refused(&id, "too many fluids with data of their own are in use");
    }
    fluid
}

/// The levels of data a fluid may have: the game writes 512, some of which its holders take.
const MAX_DEPTH: usize = 480;

fn depth(data: &Compound) -> usize {
    fn of(tag: &Tag) -> usize {
        match tag {
            Tag::Compound(c) => depth(c),
            Tag::List(l) => 1 + l.iter().map(of).max().unwrap_or(0),
            _ => 0,
        }
    }
    1 + data.iter().map(|(_, tag)| of(tag)).max().unwrap_or(0)
}

/// Says once for each fluid why Create's blocks take none of it.
fn refused(id: &str, why: &str) {
    static SAID: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let line = format!("create: a fluid `{id}` isn't taken: {why}");
    if !said.contains(&line) {
        log::warn!("{line}");
        said.push(line);
    }
}

/// Keeps what the game says of fluid `id` in the engine (`tank::learn`): its bucket, whether
/// it has a block, and its water, lava and milk tags.
pub(crate) fn learn(host: &dyn Host, id: &str) {
    if create_engine::tank::facts_of(id).is_none() {
        learn_again(host, id);
    }
}

fn learn_again(host: &dyn Host, id: &str) {
    if Fluid::of_registry_id(id).is_some_and(|f| !matches!(f, Fluid::Other(_))) {
        return;
    }
    let Some(key) = host.fluid_key(id) else {
        return;
    };
    let bucket = key
        .bucket(&host.block_states())
        .map(|b| b.name(host))
        .filter(|b| !b.is_empty());
    let placeable = super::source_block(host, key).is_some();
    let tags = host.tags();
    let tagged = |tag: &str| {
        crate::platform::Identifier::parse(tag)
            .ok()
            .and_then(|t| tags.key(&t))
            .and_then(|t| key.is_in_tag(tags, t.typed()))
            .unwrap_or(false)
    };
    create_engine::tank::learn(
        id,
        create_engine::tank::Facts {
            bucket,
            placeable,
            water: tagged("minecraft:water"),
            lava: tagged("minecraft:lava"),
            milk: tagged("c:milk"),
        },
    );
}

thread_local! {
    /// How many of the engine's other fluids [`learn_others`] was last brought up to.
    static LEARNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Learns the facts of the other fluids the engine met without a host (a save loaded).
/// Learns them all again with the next level tick: the server's data (tags, buckets) loaded
/// again.
pub(crate) fn relearn() {
    RELEARN.store(true, std::sync::atomic::Ordering::Relaxed);
    CLIENT_RELEARN.store(true, std::sync::atomic::Ordering::Relaxed);
    super::item_tanks::relearn();
    crate::glue::items::filters::forget_answers();
}

static RELEARN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CLIENT_RELEARN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A client knows the buckets too: it says which clicks a block answers before the server does.
pub(super) fn client_tick(host: &dyn Host) {
    if CLIENT_RELEARN.swap(false, std::sync::atomic::Ordering::Relaxed) {
        learn_buckets(host);
    }
}

pub(crate) fn learn_others(host: &dyn Host) {
    let again = RELEARN.swap(false, std::sync::atomic::Ordering::Relaxed);
    if again {
        learn_buckets(host);
    }
    let n = create_engine::tank::others_count();
    if !again && LEARNED.get() == n {
        return;
    }
    for id in create_engine::tank::other_ids() {
        if again {
            learn_again(host, id);
        } else {
            learn(host, id);
        }
    }
    LEARNED.set(n);
}

/// Every fluid that fills a bucket, met before anyone has held it: an item drain empties any
/// mod's (`Capabilities.FluidHandler.ITEM`).
fn learn_buckets(host: &dyn Host) {
    let states = host.block_states();
    for item in host.item_keys() {
        if let Some(fluid) = item.bucket_fluid(&states) {
            learn(host, &fluid.name(host));
        }
    }
}

/// `amount` of the engine's `fluid` as the game's stack (`PotionFluid.of` for a potion, another
/// fluid with its components).
pub(crate) fn stack_of(
    host: &dyn crate::platform::prelude::BlockStatesHost,
    fluid: Fluid,
    amount: u32,
) -> Option<FluidStack> {
    let mut stack = FluidStack::new(host.fluid_key(fluid.id())?, amount);
    if let Fluid::Potion(p) = fluid {
        let mut c = Compound::new();
        if let Some(contents) = crate::glue::logistics::items::contents_tag(p.contents) {
            c.insert(POTION_CONTENTS.into(), contents);
        }
        let bottle = match p.bottle {
            Bottle::Regular => "regular",
            Bottle::Splash => "splash",
            Bottle::Lingering => "lingering",
        };
        c.insert(BOTTLE_TYPE.into(), Tag::String(bottle.into()));
        stack.components = Some(Box::new(Components::from(c)));
    }
    if let Fluid::Other(o) = fluid
        && o.components().is_some()
    {
        let c = names::held_nbt(o.key())?;
        stack.components = Some(Box::new(Components::from(c)));
    }
    Some(stack)
}

/// The handler of a tank, boiler, creative tank, basin, spout or item drain.
struct StoreFluids {
    dim: usize,
    pos: [i32; 3],
}

impl StoreFluids {
    fn reach(&self) -> Option<Reached> {
        with_world(|w| w.reach_fluids(self.dim, self.pos)).flatten()
    }

    /// `getFluidInTank(index)`: none for a fluid the game has no key for, so its amount reads
    /// none too.
    fn held(&self, host: &dyn Host, index: usize) -> Option<FluidStack> {
        let (fluid, amount) = self.reach()?.tanks().get(index)?.0?;
        stack_of(host, fluid, amount)
    }
}

/// Enlists the store `reached` writes to in `tx`.
pub(super) fn enlist(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    dim: usize,
    pos: [i32; 3],
    reached: Reached,
) -> Result<(), TransactionError<Overanswered>> {
    if let Some((store, at)) = reached.store(pos) {
        StoreJournal::enlist(host, tx, dim, store, at)?;
    }
    Ok(())
}

impl ResourceHandler<FluidResource> for StoreFluids {
    fn size(&self, _host: &mut dyn ServerHost) -> usize {
        self.reach().map_or(0, |r| r.tanks().len())
    }
    fn resource(&self, host: &mut dyn ServerHost, index: usize) -> Option<FluidResource> {
        Some(FluidResource::of(&self.held(&*host, index)?))
    }
    fn amount(&self, host: &mut dyn ServerHost, index: usize) -> u32 {
        self.held(&*host, index).map_or(0, |s| s.amount)
    }
    /// `getTankCapacity`, whatever the fluid.
    fn capacity(
        &self,
        _host: &mut dyn ServerHost,
        index: usize,
        _resource: Option<&FluidResource>,
    ) -> u32 {
        self.reach()
            .and_then(|r| r.tanks().get(index).map(|t| t.1))
            .unwrap_or(0)
    }
    /// `isFluidValid`: a boiler takes only water; the others any fluid Create holds.
    fn is_valid(&self, host: &mut dyn ServerHost, index: usize, resource: &FluidResource) -> bool {
        let Some(fluid) = fluid_of(&*host, resource) else {
            return false;
        };
        self.reach().is_some_and(|r| r.valid(index, fluid))
    }
    /// `fill`, into whichever of its tanks the handler puts it.
    fn insert(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let (Some(fluid), Some(reached)) = (fluid_of(&*host, resource), self.reach()) else {
            return Ok(0);
        };
        if amount == 0 || {
            let mut r = reached;
            r.fill(fluid, amount)
        } == 0
        {
            return Ok(0);
        }
        enlist(host, tx, self.dim, self.pos, reached)?;
        let (dim, pos) = (self.dim, self.pos);
        Ok(with_world(|w| w.fill_fluids(dim, pos, fluid, amount, true))
            .flatten()
            .unwrap_or(0))
    }
    /// `fill` through tank `index`: a basin's inputs as their own handler, never its outputs.
    fn insert_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let (Some(fluid), Some(reached)) = (fluid_of(&*host, resource), self.reach()) else {
            return Ok(0);
        };
        if amount == 0 || {
            let mut r = reached;
            r.fill_at(index, fluid, amount)
        } == 0
        {
            return Ok(0);
        }
        enlist(host, tx, self.dim, self.pos, reached)?;
        let (dim, pos) = (self.dim, self.pos);
        Ok(
            with_world(|w| w.fill_fluids_at(dim, pos, Some(index), fluid, amount, true))
                .flatten()
                .unwrap_or(0),
        )
    }
    /// `drain(resource)`: none of a fluid it does not hold.
    fn extract(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let (Some(fluid), Some(reached)) = (fluid_of(&*host, resource), self.reach()) else {
            return Ok(0);
        };
        if amount == 0 || {
            let mut r = reached;
            r.drain(Some(fluid), amount)
        }
        .is_none()
        {
            return Ok(0);
        }
        enlist(host, tx, self.dim, self.pos, reached)?;
        let (dim, pos) = (self.dim, self.pos);
        Ok(
            with_world(|w| w.drain_fluids(dim, pos, Some(fluid), amount, true))
                .flatten()
                .flatten()
                .map_or(0, |d| d.1),
        )
    }
    /// `drain(resource)` as the whole handler's, from the tank `index` holds it.
    fn extract_at(
        &self,
        host: &mut dyn ServerHost,
        tx: &TransactionContext,
        index: usize,
        resource: &FluidResource,
        amount: u32,
    ) -> Result<u32, TransactionError<Overanswered>> {
        if !host.transaction_matches(Some(tx)) {
            return Err(TransactionError::InvalidContext);
        }
        let (Some(fluid), Some(reached)) = (fluid_of(&*host, resource), self.reach()) else {
            return Ok(0);
        };
        if amount == 0 || {
            let mut r = reached;
            r.drain_at(index, Some(fluid), amount)
        }
        .is_none()
        {
            return Ok(0);
        }
        enlist(host, tx, self.dim, self.pos, reached)?;
        let (dim, pos) = (self.dim, self.pos);
        Ok(
            with_world(|w| w.drain_fluids_at(dim, pos, Some(index), Some(fluid), amount, true))
                .flatten()
                .flatten()
                .map_or(0, |d| d.1),
        )
    }
}

/// Runs `award` at the outermost commit of `tx`, so an abort awards nothing.
pub(super) fn at_commit(
    host: &mut dyn ServerHost,
    tx: &TransactionContext,
    award: impl Fn(&mut dyn ServerHost) + 'static,
) -> Result<(), TransactionError<Overanswered>> {
    RootCommitJournal::new(award).update_snapshots(host, tx)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::world::with_test_world;
    use crate::platform::HostTransaction as _;
    use crate::platform::testing::FakeHost;
    use create_engine::journal::Store;
    use create_engine::world::{CreateWorld, StateTable};

    const TANK: [i32; 3] = [0, 20, 0];

    /// One fluid tank block holding 3000 of water, nothing told.
    fn world() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.apply_block_change(0, TANK, 0, 10, false);
        w.fill_tank(0, TANK, Fluid::Water, 3000);
        w.dims[0].tank_changes.clear();
        w.take_unsaved(0);
        w
    }

    fn host() -> FakeHost {
        let mut host = FakeHost::new();
        host.registries
            .resolve_fluids(["minecraft:water", "minecraft:lava", Fluid::POTION_ID])
            .unwrap();
        host
    }

    fn of(host: &FakeHost, fluid: Fluid) -> FluidResource {
        FluidResource::of(&stack_of(host, fluid, 1).unwrap())
    }

    fn tank() -> StoreFluids {
        StoreFluids { dim: 0, pos: TANK }
    }

    fn held() -> (Option<Fluid>, u32) {
        with_world(|w| {
            let t = w.dims[0].tanks.get(TANK).unwrap().1.tank;
            (t.fluid, t.amount)
        })
        .unwrap()
    }

    /// (tank changes, columns marked unsaved) since last asked.
    fn told() -> (usize, usize) {
        with_world(|w| {
            let changes = std::mem::take(&mut w.dims[0].tank_changes).len();
            (changes, w.take_unsaved(0).len())
        })
        .unwrap()
    }

    #[test]
    fn a_root_abort_takes_back_what_a_committed_nested_fill_and_drain_wrote() {
        with_test_world(world(), || {
            let mut host = host();
            let water = of(&host, Fluid::Water);
            let r = host.transaction(|host, _| {
                let inner = host.transaction(|host, tx| {
                    let out = tank().extract_at(host, tx, 0, &water, 1000).unwrap();
                    let back = tank().insert_at(host, tx, 0, &water, 500).unwrap();
                    Ok::<_, ()>((out, back))
                });
                assert_eq!(inner, Ok((1000, 500)));
                assert_eq!(held(), (Some(Fluid::Water), 2500));
                Err::<(), _>(())
            });
            assert_eq!(r, Err(TransactionError::Aborted(())));
            assert_eq!(held(), (Some(Fluid::Water), 3000));
            assert_eq!(told(), (0, 0));
        });
    }

    #[test]
    fn a_committed_fill_is_told_once_and_another_fluid_is_refused() {
        with_test_world(world(), || {
            let mut host = host();
            let (water, lava) = (of(&host, Fluid::Water), of(&host, Fluid::Lava));
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    tank().insert_at(host, tx, 0, &water, 500).unwrap(),
                    tank().insert_at(host, tx, 0, &lava, 500).unwrap(),
                    tank().extract_at(host, tx, 0, &lava, 500).unwrap(),
                ))
            });
            assert_eq!(r, Ok((500, 0, 0)));
            assert_eq!(held(), (Some(Fluid::Water), 3500));
            assert_eq!(told(), (1, 1));
            assert_eq!(tank().amount(&mut host, 0), 3500);
            assert_eq!(tank().resource(&mut host, 0), Some(water));
        });
    }

    #[test]
    fn a_potion_keeps_its_contents_and_bottle_through_the_game_s_stack() {
        let host = host();
        let potion = Fluid::Potion(Potion::new(
            create_engine::potion::Contents::of("minecraft:swiftness"),
            Bottle::Splash,
        ));
        for fluid in [Fluid::Water, potion] {
            assert_eq!(fluid_of(&host, &of(&host, fluid)), Some(fluid));
        }
        // Water with components of its own is another fluid than water, and keeps them.
        let mut honeyed = stack_of(&host, Fluid::Water, 1).unwrap();
        honeyed.components = stack_of(&host, potion, 1).unwrap().components;
        let fluid = fluid_of(&host, &FluidResource::of(&honeyed)).unwrap();
        assert!(matches!(fluid, Fluid::Other(_)) && fluid.is_water());
        assert_ne!(fluid, Fluid::Water);
        let back = stack_of(&host, fluid, 1).unwrap();
        assert!(back.same_fluid_same_components(&honeyed));
        assert_eq!(fluid_of(&host, &FluidResource::of(&back)), Some(fluid));
    }

    #[test]
    fn a_tank_takes_a_fluid_with_components_apart_from_the_plain_one() {
        let mut w = world();
        w.drain_tank(0, TANK, 3000);
        with_test_world(w, || {
            let mut host = host();
            let plain = of(&host, Fluid::Water);
            let mut tagged = stack_of(&host, Fluid::Water, 1).unwrap();
            tagged.components = Some(Box::new(Components::from(Compound::from([
                ("b".into(), Tag::Int(2)),
                ("a".into(), Tag::String("x".into())),
            ]))));
            let tagged = FluidResource::of(&tagged);
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    tank().insert_at(host, tx, 0, &plain, 700).unwrap(),
                    tank().insert_at(host, tx, 0, &tagged, 100).unwrap(),
                ))
            });
            assert_eq!(r, Ok((700, 0)));
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>(tank().extract_at(host, tx, 0, &plain, 1000).unwrap())
            });
            assert_eq!(r, Ok(700));
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>(tank().insert_at(host, tx, 0, &tagged, 100).unwrap())
            });
            assert_eq!(r, Ok(100));
            let held_fluid = held().0.unwrap();
            assert!(matches!(held_fluid, Fluid::Other(o) if o.components().is_some()));
            assert_eq!(tank().resource(&mut host, 0), Some(tagged));
            // The same patch built in another order is the same fluid.
            let mut again = stack_of(&host, Fluid::Water, 1).unwrap();
            again.components = Some(Box::new(Components::from(Compound::from([
                ("a".into(), Tag::String("x".into())),
                ("b".into(), Tag::Int(2)),
            ]))));
            assert_eq!(
                fluid_of(&host, &FluidResource::of(&again)),
                Some(held_fluid)
            );
        });
    }

    /// What a tank was saved with joins more of the same from a handler, and nothing else, however
    /// late in its data the other differs.
    #[test]
    fn a_big_fluid_saved_and_read_is_the_one_a_handler_gives() {
        let host = host();
        let given = |last: i8| {
            let mut stack = stack_of(&host, Fluid::Water, 1).unwrap();
            let data = |k: &str, n: usize| (k.into(), Tag::ByteArray(vec![7; n]));
            let inner = Compound::from([data("z", 9), data("a", 200_000)]);
            stack.components = Some(Box::new(Components::from(Compound::from([
                ("y".into(), Tag::Compound(inner)),
                (
                    "b".into(),
                    Tag::String("\u{e9}".repeat(20_000).as_str().into()),
                ),
                ("z".into(), Tag::Byte(last)),
            ]))));
            fluid_of(&host, &FluidResource::of(&stack)).unwrap()
        };
        let read = |f: Fluid| {
            let c = Compound::from([("f".into(), names::saved_fluid(&f.key()))]);
            let key = names::read_fluid(names::testing::written(&c).get(&"f".into()));
            Fluid::of_key(&key.unwrap()).unwrap()
        };
        assert_eq!(read(given(1)), given(1));
        assert_ne!(read(given(1)), given(2));
        let back = stack_of(&host, read(given(1)), 1).unwrap();
        assert_eq!(fluid_of(&host, &FluidResource::of(&back)), Some(given(1)));
    }

    #[test]
    fn a_fluid_nested_too_deeply_to_be_saved_is_not_taken() {
        let host = host();
        let given = |levels: usize| {
            let nest = |tag, _| Tag::Compound(Compound::from([("n".into(), tag)]));
            let data = (1..levels).fold(Tag::Byte(1), nest);
            let mut stack = stack_of(&host, Fluid::Water, 1).unwrap();
            stack.components = Some(Box::new(Components::from(Compound::from([(
                "c".into(),
                data,
            )]))));
            fluid_of(&host, &FluidResource::of(&stack))
        };
        let most = given(MAX_DEPTH).unwrap();
        // Read back in the depth its holder's data adds.
        let held = (0..16).fold(names::saved_fluid(&most.key()), |tag, _| {
            Tag::List(vec![tag])
        });
        let c = Compound::from([("f".into(), held)]);
        assert_eq!(names::testing::written(&c), c);
        assert_eq!(given(MAX_DEPTH + 1), None);
    }

    #[test]
    fn a_creative_tank_takes_anything_and_gives_its_fluid_without_running_out() {
        const CREATIVE: [i32; 3] = [4, 20, 0];
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![("create:creative_fluid_tank", vec![])];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        w.apply_block_change(0, CREATIVE, 0, 10, false);
        assert!(w.set_creative_fluid(0, CREATIVE, Some(Fluid::Water)));
        with_test_world(w, || {
            let mut host = host();
            let (water, lava) = (of(&host, Fluid::Water), of(&host, Fluid::Lava));
            let creative = StoreFluids {
                dim: 0,
                pos: CREATIVE,
            };
            let capacity = creative.capacity(&mut host, 0, None);
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    creative.insert_at(host, tx, 0, &lava, 700).unwrap(),
                    creative.extract_at(host, tx, 0, &water, 500).unwrap(),
                    creative.extract_at(host, tx, 0, &water, 500).unwrap(),
                    creative.extract_at(host, tx, 0, &lava, 500).unwrap(),
                ))
            });
            assert_eq!(r, Ok((700, 500, 500, 0)));
            assert_eq!(creative.amount(&mut host, 0), capacity);
            assert_eq!(creative.resource(&mut host, 0), Some(water));
        });
    }

    #[test]
    fn a_fluid_the_game_has_no_key_for_reads_as_nothing_held() {
        let mut w = world();
        w.drain_tank(0, TANK, 3000);
        w.fill_tank(0, TANK, Fluid::Milk, 1000);
        with_test_world(w, || {
            let mut host = host();
            assert_eq!(tank().resource(&mut host, 0), None);
            assert_eq!(tank().amount(&mut host, 0), 0);
        });
    }

    const BASIN: [i32; 3] = [8, 20, 0];
    const SPOUT: [i32; 3] = [9, 20, 0];
    const DRAIN: [i32; 3] = [10, 20, 0];

    /// A basin, a spout and an item drain, empty, nothing told.
    fn machines() -> CreateWorld {
        let names: Vec<(&str, Vec<(&str, &str)>)> = vec![
            ("create:basin", vec![]),
            ("create:spout", vec![]),
            ("create:item_drain", vec![]),
        ];
        let mut w = CreateWorld::new(StateTable::new(
            10,
            names.iter().map(|(n, p)| (*n, p.iter().copied())),
        ));
        for (i, p) in [BASIN, SPOUT, DRAIN].into_iter().enumerate() {
            w.apply_block_change(0, p, 0, 10 + i as u32, false);
        }
        w.take_unsaved(0);
        w
    }

    fn at(pos: [i32; 3]) -> StoreFluids {
        StoreFluids { dim: 0, pos }
    }

    #[test]
    fn a_basin_fills_its_inputs_and_an_abort_empties_them_again() {
        with_test_world(machines(), || {
            let mut host = host();
            let water = of(&host, Fluid::Water);
            let r = host.transaction(|host, tx| {
                let n = at(BASIN).insert(host, tx, &water, 1500).unwrap();
                assert_eq!(at(BASIN).amount(host, 2), 1000);
                assert_eq!(at(BASIN).amount(host, 3), 500);
                Err::<(), _>(n)
            });
            assert_eq!(r, Err(TransactionError::Aborted(1500)));
            assert_eq!(at(BASIN).size(&mut host), 4);
            assert_eq!(at(BASIN).amount(&mut host, 2), 0);
            assert!(with_world(|w| w.dims[0].basin_changes.is_empty()).unwrap());
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>(at(BASIN).insert(host, tx, &water, 400).unwrap())
            });
            assert_eq!(r, Ok(400));
            assert_eq!(
                with_world(|w| w.dims[0].basin_changes.clone()).unwrap(),
                [BASIN]
            );
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>(at(BASIN).extract_at(host, tx, 2, &water, 1000).unwrap())
            });
            assert_eq!(r, Ok(400));
            assert_eq!(
                with_world(|w| w.dims[0].basin_fluids.get(&BASIN).copied()).unwrap(),
                None
            );
        });
    }

    #[test]
    fn a_spout_takes_and_gives_and_an_item_drain_only_gives() {
        with_test_world(machines(), || {
            let mut host = host();
            let water = of(&host, Fluid::Water);
            let r = host.transaction(|host, tx| {
                Ok::<_, ()>((
                    at(SPOUT).insert(host, tx, &water, 1500).unwrap(),
                    at(SPOUT).extract(host, tx, &water, 200).unwrap(),
                    at(DRAIN).insert(host, tx, &water, 200).unwrap(),
                ))
            });
            assert_eq!(r, Ok((1000, 200, 0)));
            assert_eq!(at(SPOUT).amount(&mut host, 0), 800);
            with_world(|w| {
                w.dims[0].drains.get_mut(&DRAIN).unwrap().fluid = Some((Fluid::Water, 600));
                w.dims[0].analog_checks.clear();
            });
            let r = host.transaction(|host, tx| {
                let n = at(DRAIN).extract(host, tx, &water, 1000).unwrap();
                // A save meanwhile writes what was last committed.
                let saved = with_world(|w| {
                    w.committed_fluid(0, Store::Drain, DRAIN, w.dims[0].drains[&DRAIN].fluid)
                });
                assert_eq!(saved, Some(Some((Fluid::Water, 600))));
                Err::<(), _>(n)
            });
            assert_eq!(r, Err(TransactionError::Aborted(600)));
            assert_eq!(at(DRAIN).amount(&mut host, 0), 600);
            assert!(with_world(|w| w.dims[0].analog_checks.is_empty()).unwrap());
        });
    }
}
