//! Create's spout (`SpoutBlockEntity`, `FillingBySpout`, `GenericItemFilling`): a one-bucket
//! tank that fills the container held on the depot or belt two below, one per 20-tick cycle.

use crate::processing::{Output, takes};
use crate::sound::{self, Played};
use crate::tank::{BUCKET, Codes, Fluid, Ingredient};

/// `SmartFluidTankBehaviour.single(this, 1000)`.
pub const CAPACITY: u32 = BUCKET;

/// `AllSoundEvents.SPOUTING.playOnServer(level, pos, .75, .9 + .2 * random)`: `roll` is the
/// random, 0 to 1.
pub fn sound(roll: f32) -> Vec<Played> {
    sound::entry(&[("create:spout", 1.0, 1.0)], 0.75, 0.9 + 0.2 * roll)
}
/// `FILLING_TIME`.
pub const FILLING_TIME: i32 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spout {
    pub fluid: Option<(Fluid, u32)>,
    pub processing: i32,
    /// The behaviour a block-spouting cycle was started for, if any ([`CREATE_PROCESS`]).
    pub custom_process: Option<u64>,
}

impl Default for Spout {
    fn default() -> Spout {
        Spout {
            fluid: None,
            processing: -1,
            custom_process: None,
        }
    }
}

/// A `create:filling` recipe: the item, the fluid and how much of it, what it becomes (None for
/// a recipe without a result: the item is used up, `FillingBySpout.fillItem`).
#[derive(Clone, Debug, PartialEq)]
pub struct Filling {
    pub item: String,
    pub fluid: Ingredient,
    pub amount: u32,
    pub result: Option<Output>,
}

/// `PotionFluidHandler.getRequiredAmountForFilledBottle`: a glass bottle takes a quarter bucket.
pub const BOTTLE: u32 = 250;

/// What a glass bottle filled with water becomes (`PotionFluidHandler.fillBottle`): a potion,
/// its contents water (named as `tank::potion_item` does; the glue gives the stack its
/// `potion_contents`).
pub const WATER_BOTTLE: &str = "minecraft:potion|minecraft:water";

/// `GenericItemFilling.getRequiredAmountForItem` and `fillItem`: a filling recipe for the item
/// and fluid; a glass bottle filled with water, builder's tea or a potion
/// (`canFillGlassBottleInternally`); else an empty bucket taking a bucket's worth of a fluid
/// with a bucket. How much it takes and what it becomes, its count and chance not rolled yet.
///
/// Only a spout has `recipes`: a player's click on a tank or a basin asks `GenericItemFilling`
/// alone, which knows none.
pub fn filling(item: &str, fluid: Fluid, recipes: &[Filling]) -> Option<(u32, Option<Output>)> {
    if let Some(r) = recipes
        .iter()
        .find(|r| takes(&r.item, item) && r.fluid.test(fluid))
    {
        return Some((r.amount, r.result.clone()));
    }
    let item = item.split('~').next().unwrap_or(item);
    if item == "minecraft:glass_bottle" {
        let filled = match fluid {
            Fluid::Water => WATER_BOTTLE.to_owned(),
            Fluid::Tea => "create:builders_tea".to_owned(),
            Fluid::Potion(p) => p.item(),
            _ => return None,
        };
        return Some((BOTTLE, Some(Output::one(filled))));
    }
    if item != "minecraft:bucket" {
        return None;
    }
    fluid.bucket().map(|b| (BUCKET, Some(Output::one(b))))
}

/// SpoutBlockEntity.tick advances its timer on the spout's own registration turn.
/// Item callbacks run separately on the depot or belt controller's turn.
pub fn tick(s: &mut Spout) {
    if s.processing >= 0 {
        s.processing -= 1;
    }
    if s.processing < 5 {
        s.custom_process = None;
    }
}

/// The process of a cycle one of Create's own behaviours runs; addons' are numbered from 1.
pub const CREATE_PROCESS: u64 = 0;

/// What a spout makes of the block two below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockFill {
    /// The block's default state.
    Becomes(&'static str),
    /// One of its number properties, a step up.
    Step(&'static str, i32),
}

/// `AllBlockSpoutingBehaviours.registerDefaults`: how much of the fluid `fluid` (its registry
/// id) block `block` takes of the `available`, and what it is then. `value` reads a number
/// property of its state.
pub fn block_fill(
    block: &str,
    value: impl Fn(&str) -> Option<i32>,
    fluid: &str,
    available: u32,
) -> Option<(u32, BlockFill)> {
    let water = fluid == "minecraft:water";
    // `StateChangingBehavior.incrementingState`.
    let step = |property, max| {
        let now = value(property).filter(|&now| water && now < max)?;
        Some(BlockFill::Step(property, now + 1))
    };
    let (amount, fill) = match block {
        "minecraft:dirt" | "minecraft:coarse_dirt" | "minecraft:rooted_dirt" if water => {
            (250, BlockFill::Becomes("minecraft:mud"))
        }
        "minecraft:farmland" => (100, step("moisture", 7)?),
        "minecraft:water_cauldron" => (250, step("level", 3)?),
        // `CauldronSpoutingBehavior.CAULDRON_INFO`.
        "minecraft:cauldron" => match fluid {
            "minecraft:water" => (250, BlockFill::Becomes("minecraft:water_cauldron")),
            "minecraft:lava" => (1000, BlockFill::Becomes("minecraft:lava_cauldron")),
            _ => return None,
        },
        _ => return None,
    };
    (available >= amount).then_some((amount, fill))
}

impl Spout {
    /// Whether this spout is ready to ask a block-spouting behaviour: `None` process when
    /// idle (`processing == -1`, simulate) or `Some(id)` at the commit tick (`processing == 5`,
    /// execute).
    pub fn block_request(&self) -> Option<(Fluid, u32, Option<u64>)> {
        let (fluid, available) = self.fluid?;
        let process = match self.processing {
            -1 => None,
            5 => Some(self.custom_process?),
            _ => return None,
        };
        (available > 0).then_some((fluid, available, process))
    }

    /// Starts or commits a block-spouting cycle with the `amount` the behaviour answered.
    /// `None` unless something drains. When idle (`processing == -1`), any `amount > 0` starts the cycle for `process`
    /// and counts this tick as its first, as Java's `tick` does. At the commit tick (`processing == 5`) for the matching `process`,
    /// clears `custom_process`, drains `amount` capped to what is in the tank, and returns the
    /// drained amount (or `None` when nothing drained).
    pub fn offer_block(&mut self, process: u64, amount: u32) -> Option<u32> {
        let (fluid, available, pending) = self.block_request()?;
        match pending {
            None => {
                if amount == 0 {
                    return None;
                }
                self.custom_process = Some(process);
                self.processing = FILLING_TIME - 1;
                None
            }
            Some(id) if id == process => {
                self.custom_process = None;
                let drained = amount.min(available);
                if drained == 0 {
                    return None;
                }
                self.fluid = (available > drained).then_some((fluid, available - drained));
                Some(drained)
            }
            _ => None,
        }
    }
}

/// `FillingBySpout.canItemBeFilled`: a filling recipe takes the item (with any fluid), or it is
/// an empty bucket or a glass bottle.
pub fn fillable(item: &str, recipes: &[Filling]) -> bool {
    takes("minecraft:bucket", item)
        || takes("minecraft:glass_bottle", item)
        || recipes.iter().any(|r| takes(&r.item, item))
}

/// What a spout does to a stack on the belt below.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnBelt {
    Pass,
    Hold,
    /// One of the stack is filled: what it became and how many. None when the recipe's roll
    /// missed or it has no result: the one is used up, and the rest stays as it is held.
    Fill(Option<(String, u8)>),
}

/// The spout's belt callbacks, `onItemReceived` (not `locked`) and `whenItemHeld`: it holds a
/// stack it can fill, starts its cycle when it has enough fluid, and fills one at the cycle's
/// 5th-last tick (the cycle runs down in `tick`). `next` is a random number in 0..1, asked for
/// what the fill makes (`FillingRecipe.rollResults`).
pub fn on_belt(
    s: &mut Spout,
    item: &str,
    recipes: &[Filling],
    locked: bool,
    next: impl FnMut() -> f32,
) -> OnBelt {
    if locked && s.processing != -1 && s.processing != 5 {
        return OnBelt::Hold;
    }
    if !fillable(item, recipes) {
        return OnBelt::Pass;
    }
    let Some((fluid, have)) = s.fluid else {
        return OnBelt::Hold;
    };
    let Some((need, result)) = filling(item, fluid, recipes) else {
        return OnBelt::Pass;
    };
    if !locked || need > have {
        return OnBelt::Hold;
    }
    if s.processing == -1 {
        s.processing = FILLING_TIME;
        return OnBelt::Hold;
    }
    s.fluid = (have > need).then_some((fluid, have - need));
    OnBelt::Fill(result.and_then(|made| made.rolled(next)))
}

/// What the spout does with an item an addon's dynamic item-filling callback
/// (`create::api::spouting::register_item_filling`) can fill, Create's own filling having passed
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddonStep {
    /// The item waits under the spout.
    Hold,
    /// The cycle is at its commit tick: the callbacks are asked to fill the item.
    Commit,
}

/// [`on_belt`] for an item the first callback to answer fills with `need` mB of the spout's
/// fluid (`onItemReceived` and `whenItemHeld` asking `GenericItemFilling`): it is held as it
/// arrives, whatever the cycle's timer says, while the cycle runs and while the tank holds less
/// than `need`; a locked item starts the cycle when the spout is idle; at the cycle's 5th-last
/// tick it is to be committed.
pub fn addon_step(s: &mut Spout, need: u32, locked: bool) -> AddonStep {
    if !locked || (s.processing != -1 && s.processing != 5) {
        return AddonStep::Hold;
    }
    if need > s.fluid.map_or(0, |(_, have)| have) {
        return AddonStep::Hold;
    }
    if s.processing == -1 {
        s.processing = FILLING_TIME;
        return AddonStep::Hold;
    }
    AddonStep::Commit
}

/// Drains what an addon's callback answered at the commit tick ([`AddonStep::Commit`]). False,
/// draining nothing, when it asks for nothing or for more than the tank holds (the item is then
/// held until there is enough), or when the cycle is not at its commit tick.
pub fn drain_addon_fill(s: &mut Spout, drain: u32) -> bool {
    let Some((fluid, have)) = s.fluid else {
        return false;
    };
    if s.processing != 5 || drain == 0 || drain > have {
        return false;
    }
    s.fluid = (have > drain).then_some((fluid, have - drain));
    true
}

/// DepotBehaviour.tick dispatches on the previous lock, then applies HOLD to the
/// transported stack, including the replacement produced by convertToAndLeaveHeld: a fill
/// leaves the held stack at the depot's centre (`applyToAllItems` puts its held output back
/// with `setCenteredHeldItem`).
pub fn on_depot(
    s: &mut Spout,
    held: &mut crate::depot::Held,
    item: &str,
    recipes: &[Filling],
    next: impl FnMut() -> f32,
) -> OnBelt {
    let result = on_belt(s, item, recipes, held.locked, next);
    apply_to_depot(held, &result);
    result
}

/// Applies a belt/depot callback result to the depot's held stack (`DepotBehaviour.tick`): a
/// fill clears its fan processing and puts it back at the centre (`applyToAllItems` /
/// `setCenteredHeldItem`), one that made nothing leaves the rest where it is (no
/// `handleProcessingOnItem`); `held.locked` follows the result. Shared by Create's filling and an
/// addon's dynamic item-filling callback.
pub fn apply_to_depot(held: &mut crate::depot::Held, result: &OnBelt) {
    if matches!(result, OnBelt::Fill(Some(_))) {
        held.fan.clear();
        *held = held.centred();
    }
    held.locked = !matches!(result, OnBelt::Pass);
}

/// Fluid put into the spout's tank: what it took.
pub fn fill(s: &mut Spout, fluid: Fluid, amount: u32) -> u32 {
    crate::fluid_handler::fill_tank(&mut s.fluid, CAPACITY, fluid, amount)
}

/// The ints a column keeps of a spout (`SpoutBlockEntity.write`): x, y, z, its tank's fluid
/// code ([`Codes`], 255 for none) and amount (`SmartFluidTankBehaviour`), and
/// `ProcessingTicks`.
pub const RECORD: usize = 6;
/// A record saved before `ProcessingTicks` was kept: x, y, z, fluid code, amount.
pub const LEGACY_RECORD: usize = 5;

/// `SpoutBlockEntity.write`: the spout at `pos` as a column keeps it, its fluid written with
/// `codes`.
pub fn record(pos: [i32; 3], s: &Spout, codes: &mut Codes) -> [i32; RECORD] {
    let amount = s.fluid.map_or(0, |(_, n)| n as i32);
    let fluid = codes.code(s.fluid.map(|(f, _)| f));
    [pos[0], pos[1], pos[2], fluid, amount, s.processing]
}

/// `SpoutBlockEntity.read` of a [`record`] (or a [`LEGACY_RECORD`], which reads idle): where the
/// spout is and its state, the fill in progress going on where it was
/// (`processingTicks = compound.getInt("ProcessingTicks")`).
pub fn read(r: &[i32], keys: &[String]) -> ([i32; 3], Spout) {
    let fluid = Codes::fluid(keys, r[3]).map(|f| (f, r[4].max(0) as u32));
    let processing = r.get(5).copied().unwrap_or(-1);
    (
        [r[0], r[1], r[2]],
        Spout {
            fluid,
            processing,
            custom_process: None,
        },
    )
}

/// How far from the middle the stream of a spout or an item drain reaches, in blocks, with
/// `left` of the cycle's ticks to go (`SpoutRenderer`, `ItemDrainRenderer`): nothing until 15 are
/// left, widest at 10, gone again at 5.
pub fn stream_radius(left: f32) -> f32 {
    let progress = (1.0 - (left - 5.0) / 10.0).clamp(0.0, 1.0);
    (1.0 - (2.0 * progress - 1.0).powi(2)) / 32.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_fill_uses_one_cycle_caps_to_tank_and_never_resumes_from_disk() {
        let mut spout = Spout::default();
        fill(&mut spout, Fluid::Water, 360);
        // Zero starts nothing.
        assert_eq!(spout.offer_block(7, 0), None);
        assert_eq!(spout.processing, -1);
        // Any positive answer starts the cycle, even if it exceeds what is in the tank.
        assert_eq!(spout.offer_block(7, 600), None);
        assert_eq!(spout.processing, FILLING_TIME - 1);
        // While the cycle runs, on_belt holds a locked item just as Java does.
        assert_eq!(
            on_belt(&mut spout, "minecraft:bucket", &[], true, || 0.0),
            OnBelt::Hold
        );
        // Commit is 14 ticks after the start (processing == 5).
        for _ in 0..13 {
            tick(&mut spout);
            assert_eq!(spout.block_request(), None);
        }
        tick(&mut spout);
        assert_eq!(spout.processing, 5);
        assert_eq!(spout.block_request(), Some((Fluid::Water, 360, Some(7))));
        // Saving and reloading keeps ProcessingTicks but never resumes the callback.
        let mut codes = Codes::default();
        let saved = record([0; 3], &spout, &mut codes);
        let (_, reloaded) = read(&saved, &codes.keys);
        assert_eq!(reloaded.processing, 5);
        assert_eq!(reloaded.block_request(), None);
        // Wrong process id cannot commit.
        assert_eq!(spout.offer_block(8, 100), None);
        // Answering more than the tank holds drains only what is in the tank (360, not 600).
        assert_eq!(spout.offer_block(7, 600), Some(360));
        assert_eq!(spout.fluid, None);
        assert_eq!(spout.custom_process, None);
        // Cannot commit a second time in the same cycle.
        assert_eq!(spout.offer_block(7, 100), None);
        tick(&mut spout);
        assert_eq!(spout.processing, 4);
        assert_eq!(spout.custom_process, None);
    }

    #[test]
    fn a_spout_wets_dirt_farmland_and_cauldrons_as_create_does() {
        let fill = |block: &str, now: i32, fluid: &str, available| {
            block_fill(
                &format!("minecraft:{block}"),
                |_| Some(now),
                fluid,
                available,
            )
        };
        let (water, lava) = ("minecraft:water", "minecraft:lava");
        for dirt in ["dirt", "coarse_dirt", "rooted_dirt"] {
            let mud = Some((250, BlockFill::Becomes("minecraft:mud")));
            assert_eq!(fill(dirt, 0, water, 1000), mud);
            assert_eq!(fill(dirt, 0, water, 250), mud);
            assert_eq!(fill(dirt, 0, water, 249), None);
            assert_eq!(fill(dirt, 0, lava, 1000), None);
        }
        assert_eq!(fill("grass_block", 0, water, 1000), None);
        assert_eq!(fill("mud", 0, water, 1000), None);
        let step = |amount, property, to| Some((amount, BlockFill::Step(property, to)));
        assert_eq!(fill("farmland", 0, water, 100), step(100, "moisture", 1));
        assert_eq!(fill("farmland", 6, water, 100), step(100, "moisture", 7));
        assert_eq!(fill("farmland", 7, water, 1000), None);
        assert_eq!(fill("farmland", 0, water, 99), None);
        assert_eq!(fill("farmland", 0, lava, 1000), None);
        assert_eq!(fill("water_cauldron", 1, water, 250), step(250, "level", 2));
        assert_eq!(fill("water_cauldron", 3, water, 1000), None);
        assert_eq!(fill("water_cauldron", 1, lava, 1000), None);
        let becomes = |amount, block| Some((amount, BlockFill::Becomes(block)));
        assert_eq!(
            fill("cauldron", 0, water, 250),
            becomes(250, "minecraft:water_cauldron")
        );
        assert_eq!(fill("cauldron", 0, water, 249), None);
        assert_eq!(
            fill("cauldron", 0, lava, 1000),
            becomes(1000, "minecraft:lava_cauldron")
        );
        assert_eq!(fill("cauldron", 0, lava, 999), None);
        assert_eq!(fill("cauldron", 0, "create:honey", 1000), None);
    }

    #[test]
    fn the_stream_swells_and_thins_in_the_middle_of_the_cycle() {
        for left in [FILLING_TIME as f32, 15.0, 5.0, 0.0, -1.0] {
            assert_eq!(stream_radius(left), 0.0, "{left}");
        }
        assert_eq!(stream_radius(10.0), 1.0 / 32.0);
        assert_eq!(stream_radius(12.5), stream_radius(7.5));
    }

    /// `SPOUTING` at the play's `.75` volume and a pitch of `.9` to `1.1` by the random.
    #[test]
    fn a_spout_spurts_with_a_pitch_a_tenth_either_side_of_one() {
        assert_eq!(sound(0.0), vec![("create:spout", 0.75, 0.9)]);
        assert!((sound(0.5)[0].2 - 1.0).abs() < 1e-6);
        assert!((sound(0.999)[0].2 - 1.0998).abs() < 1e-4);
    }

    fn step(s: &mut Spout, item: Option<&str>, recipes: &[Filling]) -> Option<String> {
        tick(s);
        match on_belt(s, item?, recipes, true, || 0.0) {
            OnBelt::Fill(out) => out.map(|(item, _)| item),
            _ => None,
        }
    }

    #[test]
    fn depot_receives_before_starting_and_keeps_the_filled_item_locked() {
        let mut s = Spout::default();
        fill(&mut s, Fluid::Water, 1000);
        let mut held = crate::depot::Held::new(0, false);
        assert_eq!(
            on_depot(&mut s, &mut held, "minecraft:bucket", &[], || 0.0),
            OnBelt::Hold
        );
        assert!(held.locked);
        assert_eq!(s.processing, -1);
        assert_eq!(
            on_depot(&mut s, &mut held, "minecraft:bucket", &[], || 0.0),
            OnBelt::Hold
        );
        assert_eq!(s.processing, 20);
        for _ in 0..15 {
            step(&mut s, None, &[]);
        }
        assert_eq!(
            on_depot(&mut s, &mut held, "minecraft:bucket", &[], || 0.0),
            OnBelt::Fill(Some(("minecraft:water_bucket".into(), 1)))
        );
        assert!(held.locked);
        step(&mut s, None, &[]);
        assert_eq!(
            on_depot(&mut s, &mut held, "minecraft:water_bucket", &[], || 0.0),
            OnBelt::Hold
        );
        assert!(held.locked);
    }

    #[test]
    fn a_filling_recipe_of_a_tag_takes_any_fluid_in_it() {
        let creosote =
            crate::tank::learn_tag("c:lane_test_creosote", vec!["lane_test:creosote".into()]);
        let recipes = [Filling {
            item: "minecraft:oak_planks".into(),
            fluid: Ingredient::Tag(creosote),
            amount: 25,
            result: Some(Output::one("lane_test:treated_planks")),
        }];
        let oil = Fluid::of_registry_id("lane_test:creosote").unwrap();
        assert_eq!(
            filling("minecraft:oak_planks", oil, &recipes),
            Some((25, Some(Output::one("lane_test:treated_planks"))))
        );
        assert_eq!(
            filling("minecraft:oak_planks", Fluid::Water, &recipes),
            None
        );
    }

    /// `o2-spout-fill-recentres`: a glass bottle put on a depot from its edge stops sliding at
    /// 0.4984 (within 1/16 of the centre); the honey spout fills it, and Java's honey bottle is
    /// at 0.5.
    #[test]
    fn a_filled_stack_is_put_back_at_the_centre() {
        let recipes = [Filling {
            item: "minecraft:glass_bottle".into(),
            fluid: Ingredient::Fluid(Fluid::Honey),
            amount: 250,
            result: Some(Output::one("minecraft:honey_bottle")),
        }];
        let mut s = Spout::default();
        fill(&mut s, Fluid::Honey, 1000);
        let mut held = crate::depot::Held::put_by_player(0, true, crate::depot::Side::North);
        held.position = 0.498_414_37;
        let mut filled = None;
        for _ in 0..30 {
            if let OnBelt::Fill(out) = on_depot(
                &mut s,
                &mut held,
                "minecraft:glass_bottle",
                &recipes,
                || 0.0,
            ) {
                filled = out;
                break;
            }
            assert_eq!(
                held.position, 0.498_414_37,
                "held where it stopped until filled"
            );
            tick(&mut s);
        }
        assert_eq!(filled, Some(("minecraft:honey_bottle".into(), 1)));
        assert_eq!((held.position, held.locked), (0.5, true));
        assert_eq!(
            held.from,
            Some(crate::depot::Side::North),
            "otherwise as it was"
        );
    }

    /// `SpoutBlockEntity.whenItemHeld`, `TransportedItemStack.clearFanProcessingData`.
    #[test]
    fn a_fill_clears_the_stacks_fan_progress() {
        use crate::fan::{Kind, Progress};
        let mut s = Spout::default();
        fill(&mut s, Fluid::Water, 1000);
        let mut held = crate::depot::Held::new(0, false);
        held.fan = Progress {
            by: Some(Kind::Haunting),
            time: 120,
        };
        let haunted = held.fan;
        let filled = loop {
            if let OnBelt::Fill(out) = on_depot(&mut s, &mut held, "minecraft:bucket", &[], || 0.0)
            {
                break out;
            }
            assert_eq!(held.fan, haunted);
            tick(&mut s);
        };
        assert_eq!(filled, Some(("minecraft:water_bucket".into(), 1)));
        assert_eq!(held.fan, Progress { by: None, time: 0 });
    }

    #[test]
    fn a_bucket_is_filled_after_the_cycle() {
        let mut s = Spout::default();
        assert_eq!(fill(&mut s, Fluid::Water, 1500), 1000);
        assert!(
            step(&mut s, Some("minecraft:bucket"), &[]).is_none(),
            "the cycle starts"
        );
        let mut ticks = 1;
        let filled = loop {
            if let Some(r) = step(&mut s, Some("minecraft:bucket"), &[]) {
                break r;
            }
            ticks += 1;
        };
        assert_eq!(ticks, 15, "filled when 5 of the 20 ticks are left");
        assert_eq!(filled, "minecraft:water_bucket");
        assert_eq!(s.fluid, None);
        assert!(step(&mut s, Some("minecraft:stone"), &[]).is_none());
    }

    #[test]
    fn a_glass_bottle_takes_a_quarter_bucket_of_water() {
        let mut s = Spout::default();
        fill(&mut s, Fluid::Water, 1000);
        let made = (0..200)
            .filter_map(|_| step(&mut s, Some("minecraft:glass_bottle"), &[]))
            .count();
        assert_eq!(made, 4);
        assert!(filling("minecraft:glass_bottle", Fluid::Lava, &[]).is_none());
    }

    #[test]
    fn an_apple_takes_honey_by_its_recipe() {
        // data/create/recipe/filling/honeyed_apple.json
        let recipes = vec![Filling {
            item: "minecraft:apple".into(),
            fluid: Ingredient::Fluid(Fluid::Honey),
            amount: 250,
            result: Some(Output::one("create:honeyed_apple")),
        }];
        let mut s = Spout::default();
        fill(&mut s, Fluid::Honey, 1000);
        let made = (0..200)
            .filter_map(|_| step(&mut s, Some("minecraft:apple"), &recipes))
            .count();
        assert_eq!(made, 4, "a bucket of honey glazes four apples");
        assert!(filling("minecraft:apple", Fluid::Water, &recipes).is_none());
    }

    /// `o1-spout-processing-not-saved`: a honey spout over a depot of glass bottles is saved
    /// with `ProcessingTicks` 1 (the depot ticks before the spout). Java reads it back and goes
    /// on: 0 the tick after the reload, -1 the next, then the depot starts a new fill (19 after
    /// the spout's tick).
    #[test]
    fn a_fill_in_progress_is_read_back_where_it_was() {
        let saved = Spout {
            fluid: Some((Fluid::Honey, 878)),
            processing: 1,
            custom_process: None,
        };
        let mut codes = Codes::default();
        let r = record([4, 6, 0], &saved, &mut codes);
        let (pos, mut s) = read(&r, &codes.keys);
        assert_eq!((pos, s), ([4, 6, 0], saved));
        // data/create/recipe/filling/honey_bottle.json
        let recipes = [Filling {
            item: "minecraft:glass_bottle".into(),
            fluid: Ingredient::Fluid(Fluid::Honey),
            amount: 250,
            result: Some(Output::one("minecraft:honey_bottle")),
        }];
        let mut held = crate::depot::Held::new(0, false);
        held.locked = true;
        let mut seen = Vec::new();
        for _ in 0..3 {
            on_depot(
                &mut s,
                &mut held,
                "minecraft:glass_bottle",
                &recipes,
                || 0.0,
            );
            tick(&mut s);
            seen.push(s.processing);
        }
        assert_eq!(seen, [0, -1, 19]);
        // A column saved before `ProcessingTicks` was kept reads an idle spout.
        let (_, legacy) = read(&r[..LEGACY_RECORD], &codes.keys);
        assert_eq!(
            legacy,
            Spout {
                processing: -1,
                ..saved
            }
        );
    }

    #[test]
    fn a_belt_stack_is_held_and_filled_after_the_cycle() {
        let mut s = Spout::default();
        assert_eq!(
            on_belt(&mut s, "minecraft:stone", &[], false, || 0.0),
            OnBelt::Pass
        );
        assert_eq!(
            on_belt(&mut s, "minecraft:bucket", &[], false, || 0.0),
            OnBelt::Hold,
            "held while the spout is empty"
        );
        fill(&mut s, Fluid::Water, 1000);
        assert_eq!(
            on_belt(&mut s, "minecraft:bucket", &[], true, || 0.0),
            OnBelt::Hold
        );
        assert_eq!(s.processing, FILLING_TIME, "the cycle starts");
        let mut ticks = 0;
        let filled = loop {
            // The spout's tick runs the cycle down; the belt asks after it.
            step(&mut s, None, &[]);
            ticks += 1;
            if let OnBelt::Fill(r) = on_belt(&mut s, "minecraft:bucket", &[], true, || 0.0) {
                break r;
            }
        };
        assert_eq!(ticks, 15);
        assert_eq!(filled, Some(("minecraft:water_bucket".into(), 1)));
        assert_eq!(s.fluid, None);
    }

    #[test]
    fn an_addon_fill_holds_as_create_does_and_commits_at_tick_five() {
        let mut s = Spout::default();
        fill(&mut s, Fluid::Water, 300);
        // Arriving, the item is held whatever the timer says.
        for processing in [-1, 3, 5, 12] {
            s.processing = processing;
            assert_eq!(addon_step(&mut s, 200, false), AddonStep::Hold);
            assert_eq!(s.processing, processing, "arriving starts nothing");
        }
        // Locked while a cycle runs, it waits for the cycle.
        s.processing = 12;
        assert_eq!(addon_step(&mut s, 200, true), AddonStep::Hold);
        assert_eq!(s.processing, 12);
        // Idle with too little fluid, it waits for more.
        s.processing = -1;
        assert_eq!(addon_step(&mut s, 400, true), AddonStep::Hold);
        assert_eq!(s.processing, -1, "no cycle for more than the tank holds");
        // Idle with enough, it starts the cycle.
        assert_eq!(addon_step(&mut s, 200, true), AddonStep::Hold);
        assert_eq!(s.processing, FILLING_TIME);
        assert_eq!(s.block_request(), None, "not a block-spouting cycle");
        for _ in 0..15 {
            tick(&mut s);
            if s.processing > 5 {
                assert_eq!(addon_step(&mut s, 200, true), AddonStep::Hold);
            }
        }
        assert_eq!(s.processing, 5);
        // A saved spout keeps ProcessingTicks, so a loaded one commits at the same tick.
        let mut codes = Codes::default();
        let saved = record([0; 3], &s, &mut codes);
        let (_, mut reloaded) = read(&saved, &codes.keys);
        assert_eq!(reloaded, s);
        assert_eq!(addon_step(&mut reloaded, 200, true), AddonStep::Commit);
        // At the commit tick: too much is held, not drained.
        assert_eq!(addon_step(&mut s, 400, true), AddonStep::Hold);
        assert_eq!(addon_step(&mut s, 200, true), AddonStep::Commit);
        assert!(!drain_addon_fill(&mut s, 0));
        assert!(!drain_addon_fill(&mut s, 301), "more than the tank holds");
        assert_eq!(s.fluid, Some((Fluid::Water, 300)));
        assert!(drain_addon_fill(&mut s, 300));
        assert_eq!(s.fluid, None);
        assert!(!drain_addon_fill(&mut s, 1), "nothing left");
        // Only at the commit tick.
        fill(&mut s, Fluid::Water, 300);
        tick(&mut s);
        assert_eq!(s.processing, 4);
        assert!(!drain_addon_fill(&mut s, 100));
        assert_eq!(addon_step(&mut s, 100, true), AddonStep::Hold);
        // An empty spout holds a locked item and starts nothing (the callbacks need a fluid to
        // be asked at all).
        let mut empty = Spout::default();
        assert_eq!(addon_step(&mut empty, 1, true), AddonStep::Hold);
        assert_eq!(empty.processing, -1);
    }

    /// `FillingBySpout.fillItem` rolls the recipe's result, its whole count: a miss, or a recipe
    /// without one, uses the item and the fluid up and leaves the rest of the stack where it is
    /// (`whenItemHeld` hands nothing on), its fan progress with it.
    #[test]
    fn a_fill_rolls_its_result_and_a_miss_moves_nothing() {
        use crate::fan::{Kind, Progress};
        let made = |chance| Output {
            count: 3,
            chance,
            ..Output::one("a")
        };
        for (result, rolls, want) in [
            (Some(made(1.0)), [0.9; 3], Some(("a".to_owned(), 3))),
            (Some(made(0.5)), [0.4, 0.6, 0.5], Some(("a".to_owned(), 2))),
            (Some(made(0.5)), [0.6; 3], None),
            (None, [0.0; 3], None),
        ] {
            let recipes = [Filling {
                item: "b".into(),
                fluid: Ingredient::Fluid(Fluid::Water),
                amount: 100,
                result,
            }];
            let mut s = Spout {
                fluid: Some((Fluid::Water, 1000)),
                processing: 5,
                custom_process: None,
            };
            let mut held = crate::depot::Held::new(0, false);
            held.locked = true;
            held.position = 0.498;
            held.fan = Progress {
                by: Some(Kind::Haunting),
                time: 9,
            };
            let before = held;
            let mut rolls = rolls.into_iter();
            let filled = on_depot(&mut s, &mut held, "b", &recipes, || rolls.next().unwrap());
            assert_eq!(filled, OnBelt::Fill(want.clone()));
            assert_eq!(s.fluid, Some((Fluid::Water, 900)));
            assert!(held.locked);
            assert_eq!(held == before, want.is_none(), "{want:?}");
        }
    }
}
