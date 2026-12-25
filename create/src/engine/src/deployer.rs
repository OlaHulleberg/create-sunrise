//! Create's deployer, first slice (`DeployerBlockEntity`, `BeltDeployerCallbacks`,
//! `DeployerApplicationRecipe`, `ItemApplicationRecipe`): it holds one stack, and facing down
//! over a depot whose item a `create:deploying` or `create:item_application` recipe takes with
//! the held item, it reaches down, applies it and draws back, using up the held item unless the
//! recipe keeps it. Placing blocks and using items on blocks are in the glue (`deployer_activate`);
//! what the fake player (`DeployerFakePlayer`, `DeployerHandler.activateInner`) does is ruled
//! here: the mode it is in, where it reaches, the items it uses on the block there, and its
//! punch (`Mode.PUNCH`: attacking entities, breaking the block in steps).

use crate::kinetics::Dir;
use crate::processing::Output;

/// `DeployerBlockEntity.State`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Waiting,
    Expanding,
    Retracting,
}

impl State {
    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: u8) -> State {
        match i {
            1 => State::Expanding,
            2 => State::Retracting,
            _ => State::Waiting,
        }
    }
}

/// `DeployerBlockEntity.Mode`: using the held item, or punching with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Use,
    Punch,
}

impl Mode {
    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: u8) -> Mode {
        if i == 1 { Mode::Punch } else { Mode::Use }
    }

    /// `changeMode`.
    pub fn toggled(self) -> Mode {
        match self {
            Mode::Use => Mode::Punch,
            Mode::Punch => Mode::Use,
        }
    }
}

/// A stack the deployer's fake player keeps besides its held one: its id, count, wear and the
/// rest of its components (the glue's encoding).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stack {
    pub item: String,
    pub count: u8,
    pub damage: u32,
    pub components: Vec<u8>,
}

/// A deployer's typed state: its cycle, `timer` (1000 a stroke) and `reach`, the stack in its
/// hand, its mode, and the fake player's `blockBreakingProgress` (not saved, as in Create).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deployer {
    pub state: State,
    pub timer: i32,
    pub reach: f32,
    pub held: Option<(String, u8)>,
    pub mode: Mode,
    pub breaking: Option<([i32; 3], f32)>,
    /// `redstoneLocked`: powered, it starts no stroke (saved, as `Powered`).
    pub locked: bool,
    /// The held tool's damage (`DAMAGE`).
    pub held_damage: u32,
    /// The rest of the held stack's component patch (the glue's encoding; empty for a plain
    /// stack): a potion's contents, a name, enchantments. It goes with the stack.
    pub held_components: Vec<u8>,
    /// `fistBump`: reaching out to meet another punching deployer (not saved).
    pub fist_bump: bool,
    /// The fake player's inventory past its hand (`Inventory` slot 0, the selected one), by slot:
    /// what a punch broke, what a use left over, until `tick` puts it in the overflow.
    pub inventory: Vec<(u32, Stack)>,
    /// Its fake player stands at `activateInner`'s ray origin: it activated since it was loaded
    /// (not saved).
    pub activated: bool,
    /// Its fake player exists (`player`): made at its first tick (`initialize`), so not yet
    /// after it is placed or loaded (not saved).
    pub initialized: bool,
    /// `owner`: the player who placed it (`DeployerBlock.setPlacedBy`). Its fake player acts as
    /// [`FAKE_UUID`] all the same (`API_GAPS.md`).
    pub owner: Option<u128>,
    /// How its fake player looks and clicks, set before each use (not saved): [`Look::standing`],
    /// or [`Look::riding`] on a contraption.
    pub look: Look,
}

/// `DeployerFakePlayer`'s fallback profile, `9e2faded-cafe-4ec2-c314-dad129ae971d`.
pub const FAKE_UUID: u128 = 0x9e2f_aded_cafe_4ec2_c314_dad1_29ae_971d;

/// `Inventory.items`' size: the fake player's main slots, the hand's among them.
pub const INVENTORY_SLOTS: u32 = 36;

impl Deployer {
    /// The held stack as a [`Stack`].
    pub fn held_stack(&self) -> Option<Stack> {
        let (item, count) = self.held.clone()?;
        Some(Stack {
            item,
            count,
            damage: self.held_damage,
            components: self.held_components.clone(),
        })
    }

    /// The hand takes `s` (None empties it).
    pub fn set_held(&mut self, s: Option<Stack>) {
        let s = s.unwrap_or_default();
        self.held = (!s.item.is_empty() && s.count > 0).then_some((s.item, s.count));
        self.held_damage = if self.held.is_some() { s.damage } else { 0 };
        self.held_components = if self.held.is_some() {
            s.components
        } else {
            Vec::new()
        };
    }

    /// `Inventory.placeItemBackInInventory` for the fake player: `s` goes onto the held stack or
    /// one in the inventory of the same item with room (the hand first), then into the first free
    /// slot (the hand's when it is empty); `max` is its stack size. What finds no room.
    pub fn place_back(&mut self, s: Stack, max: u8) -> Option<Stack> {
        self.place(s, max, true)
    }

    /// `s`, which the fake player ended a use with outside its hand, into the slots past it: an
    /// empty hand stays empty. What finds no room.
    pub fn place_beside_hand(&mut self, s: Stack, max: u8) -> Option<Stack> {
        self.place(s, max, false)
    }

    fn place(&mut self, mut s: Stack, max: u8, hand: bool) -> Option<Stack> {
        let same = |a: &Stack, b: &Stack| {
            a.item == b.item && a.damage == b.damage && a.components == b.components
        };
        if hand
            && let Some(mut h) = self.held_stack()
            && same(&h, &s)
            && h.count < max
        {
            let n = s.count.min(max - h.count);
            h.count += n;
            s.count -= n;
            self.set_held(Some(h));
        }
        for (_, have) in self.inventory.iter_mut() {
            if s.count == 0 {
                return None;
            }
            if same(have, &s) && have.count < max {
                let n = s.count.min(max - have.count);
                have.count += n;
                s.count -= n;
            }
        }
        while s.count > 0 {
            let n = s.count.min(max);
            let mut part = s.clone();
            part.count = n;
            if hand && self.held.is_none() {
                self.set_held(Some(part));
            } else {
                let Some(free) =
                    (1..INVENTORY_SLOTS).find(|i| self.inventory.iter().all(|(j, _)| j != i))
                else {
                    return Some(s);
                };
                let at = self.inventory.partition_point(|(j, _)| *j < free);
                self.inventory.insert(at, (free, part));
            }
            s.count -= n;
        }
        None
    }

    /// `DeployerItemHandler.insertItem` into the hand, its slot past the overflow's: nothing when
    /// `valid` (its filter's test) is false; into an empty hand at most a stack of `max`, onto the
    /// held stack only the same item with the same components, up to `max`. How many went in;
    /// `simulate` changes nothing.
    pub fn insert_held(&mut self, s: &Stack, max: u8, valid: bool, simulate: bool) -> u8 {
        if !valid || s.count == 0 {
            return 0;
        }
        let Some(mut h) = self.held_stack() else {
            let n = s.count.min(max);
            if !simulate {
                self.set_held(Some(Stack {
                    count: n,
                    ..s.clone()
                }));
            }
            return n;
        };
        if h.item != s.item || h.damage != s.damage || h.components != s.components {
            return 0;
        }
        let n = s.count.min(max.saturating_sub(h.count));
        if n > 0 && !simulate {
            h.count += n;
            self.set_held(Some(h));
        }
        n
    }

    /// `DeployerItemHandler.extractItem` from the hand: none of it while a filter is set that it
    /// passes (`filter_keeps`), else up to `amount`; `simulate` changes nothing.
    pub fn extract_held(
        &mut self,
        amount: u8,
        filter_keeps: bool,
        simulate: bool,
    ) -> Option<Stack> {
        let mut h = self.held_stack()?;
        if amount == 0 || filter_keeps {
            return None;
        }
        let n = amount.min(h.count);
        let out = Stack {
            count: n,
            ..h.clone()
        };
        if !simulate {
            h.count -= n;
            self.set_held((h.count > 0).then_some(h));
        }
        Some(out)
    }

    /// `tick`'s `WAITING` scan of the fake player's inventory while the overflow holds `overflow`
    /// stacks: the held stack when its filter refuses it (`held_passes` false), then every other,
    /// until the overflow holds more than ten. What goes to the overflow, in order.
    pub fn sort_inventory(&mut self, overflow: usize, held_passes: bool) -> Vec<Stack> {
        let mut out = Vec::new();
        if overflow <= 10
            && !held_passes
            && let Some(h) = self.held_stack()
        {
            out.push(h);
            self.set_held(None);
        }
        let mut kept = Vec::new();
        for (slot, s) in std::mem::take(&mut self.inventory) {
            if overflow + out.len() > 10 {
                kept.push((slot, s));
            } else {
                out.push(s);
            }
        }
        self.inventory = kept;
        out
    }

    /// `DeployerMovementBehaviour.tryDisposeOfExcess`: what a riding fake player is rid of after
    /// it acted, in order: the held stack when its filter refuses it (`held_passes` false), then
    /// every other.
    pub fn dispose_of_excess(&mut self, held_passes: bool) -> Vec<Stack> {
        let mut out = Vec::new();
        if !held_passes {
            out.extend(self.held_stack());
            self.set_held(None);
        }
        out.extend(std::mem::take(&mut self.inventory).into_iter().map(|i| i.1));
        out
    }
}

/// `overflowItems.add` for each of `added`, the list kept in `slots`, each with its index (those
/// that can't be written left out): what they hold moves together to the front, none merged, and
/// `added` goes after it. The slots that change, and what finds none.
#[allow(clippy::type_complexity)]
pub fn append_overflow<T: Clone + PartialEq>(
    slots: &[(usize, Option<T>)],
    added: Vec<T>,
) -> (Vec<(usize, Option<T>)>, Vec<T>) {
    let mut list = slots.iter().filter_map(|(_, s)| s.clone()).chain(added);
    let changes = slots
        .iter()
        .map(|(i, was)| (*i, was, list.next()))
        .filter(|(_, was, now)| *was != now)
        .map(|(i, _, now)| (i, now))
        .collect();
    (changes, list.collect())
}

/// `getTimerSpeed`: twice the speed, held between 8 and 512 (0 when still).
pub fn timer_speed(rpm: f32) -> i32 {
    if rpm == 0.0 {
        0
    } else {
        (rpm * 2.0).abs().clamp(8.0, 512.0) as i32
    }
}

/// What a tick did that clients must see (`sendData`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    None,
    Changed,
    /// At the bottom of the stroke (`activate`): it draws back from here.
    Activate,
    /// At rest with its timer run out: what it does next is the world's to say
    /// ([`Deployer::turn`]).
    Waiting,
}

/// What [`Deployer::turn`] asks of the world around a deployer.
pub trait World {
    /// `level.isEmptyBlock` at the block its fake player is breaking; when it is, its cracks go.
    fn lost_block(&mut self, at: [i32; 3]) -> bool;
    /// How many stacks `overflowItems` holds.
    fn overflow(&mut self) -> usize;
    /// Whether the deployer's filter lets its held stack through (`filtering.test`).
    fn held_passes(&mut self, d: &Deployer) -> bool;
    /// `overflowItems.add` for each of `stacks`, in order.
    fn add_overflow(&mut self, stacks: Vec<Stack>);
    /// `DeployerHandler.shouldActivate` with the held stack on the block two ahead.
    fn should_activate(&mut self, d: &Deployer) -> bool;
    /// `startFistBump`: whether it and a punching deployer facing it set off toward each other.
    fn start_fist_bump(&mut self, d: &mut Deployer) -> bool;
    /// How far [`start_ray`] runs before a block's outline stops it (1 when none does).
    fn ray_hit(&mut self) -> f64;
    /// `triggerFistBump` at the bottom of a bump's stroke.
    fn trigger_fist_bump(&mut self, d: &mut Deployer);
    /// `activate`: the fake player uses or punches with what it holds.
    fn activate(&mut self, d: &mut Deployer);
}

impl Deployer {
    /// `start`: reach down, `reach` from how far [`start_ray`] ran (`.5 + min(hit, .75)`).
    pub fn start(&mut self, hit: f64) {
        self.state = State::Expanding;
        self.reach = (0.5 + hit.min(0.75)) as f32;
        self.timer = 1000;
    }

    /// `DeployerBlockEntity.tick` past its checks: a running timer counts down and the tick
    /// ends there; run out, drawn back it waits 500, and at the bottom of a stroke or at rest
    /// it is the world's turn.
    pub fn tick(&mut self, rpm: f32) -> Tick {
        if !self.count_down(rpm) {
            return Tick::None;
        }
        match self.state {
            State::Waiting => Tick::Waiting,
            State::Expanding => Tick::Activate,
            State::Retracting => {
                self.state = State::Waiting;
                self.timer = 500;
                Tick::Changed
            }
        }
    }

    /// `DeployerBlockEntity.tick` on the server, after `super.tick()`: still, nothing; the
    /// cracks of a block gone since go; a running timer counts down; at rest with nothing for
    /// its overflow it starts a stroke unless `shouldActivate` says no (it looks again
    /// `getTimerSpeed() × 10` later), a fist bump starts instead, or it is powered (it asks
    /// again next tick); at the bottom of a stroke it activates, a bump's partner first.
    /// Whether clients must see it (`sendData`).
    pub fn turn(&mut self, rpm: f32, world: &mut impl World) -> bool {
        self.initialized = true;
        if timer_speed(rpm) == 0 {
            return false;
        }
        if let Some((at, _)) = self.breaking
            && world.lost_block(at)
        {
            self.breaking = None;
        }
        match self.tick(rpm) {
            Tick::None => false,
            Tick::Changed => true,
            Tick::Activate => {
                if self.fist_bump {
                    world.trigger_fist_bump(self);
                }
                world.activate(self);
                self.state = State::Retracting;
                self.timer = 1000;
                true
            }
            Tick::Waiting => {
                let overflow = world.overflow();
                if overflow > 0 {
                    self.wait(rpm);
                    return false;
                }
                let passes = world.held_passes(self);
                let moved = self.sort_inventory(overflow, passes);
                if !moved.is_empty() {
                    world.add_overflow(moved);
                    self.wait(rpm);
                    return true;
                }
                if self.mode == Mode::Use && !world.should_activate(self) {
                    self.wait(rpm);
                    return false;
                }
                if self.mode == Mode::Punch && !self.fist_bump && world.start_fist_bump(self) {
                    return true;
                }
                if self.locked {
                    return false;
                }
                let hit = world.ray_hit();
                self.start(hit);
                true
            }
        }
    }

    /// `timer = getTimerSpeed() * 10`: nothing to do yet, look again later.
    pub fn wait(&mut self, rpm: f32) {
        self.timer = timer_speed(rpm) * 10;
    }

    /// The client's `DeployerBlockEntity.tick`: at speed 0 it returns before `timer` moves, so
    /// the hand keeps its place; a running timer counts down, and one run out waits for the
    /// server. Its speed is asked for only while the timer runs.
    pub fn client_tick(&mut self, rpm: impl FnOnce() -> f32) {
        if self.timer > 0 {
            self.count_down(rpm());
        }
    }

    /// `tick`'s start, the client's too: still, `timer` stays; a running one loses the timer
    /// speed. Whether it had run out, so the server's tick goes on.
    fn count_down(&mut self, rpm: f32) -> bool {
        let speed = timer_speed(rpm);
        if speed == 0 {
            return false;
        }
        if self.timer > 0 {
            self.timer -= speed;
            return false;
        }
        true
    }

    /// `getHandOffset`: how far along its facing the hand is drawn this frame, `partial` of a
    /// tick on from `timer`'s place: out over a stroke to `reach + handLength` (3/16 punching,
    /// 4/16 holding, none pointing), at most 21/16. The progress is clamped to its stroke, so
    /// a hand whose timer ran out waits for the server, and still (speed 0) it keeps its place.
    pub fn hand_offset(&self, rpm: f32, partial: f32) -> f32 {
        let speed = timer_speed(rpm);
        let left = self.timer as f32 - partial * speed as f32;
        let mut progress = match self.state {
            State::Expanding => 1.0 - left / 1000.0,
            State::Retracting => left / 1000.0,
            State::Waiting => 0.0,
        };
        if self.state == State::Expanding && self.fist_bump {
            progress *= progress;
        }
        let hand = match (self.mode, self.held.is_some()) {
            (Mode::Punch, _) => 3.0 / 16.0,
            (_, true) => 4.0 / 16.0,
            (_, false) => 0.0,
        };
        (progress.clamp(0.0, 1.0) * (self.reach + hand)).min(21.0 / 16.0)
    }
}

/// A `create:deploying` or `create:item_application` recipe: the item worked on, the item held,
/// its results, and whether the held item is kept.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub id: String,
    pub target: Vec<String>,
    pub tool: Vec<String>,
    pub results: Vec<Output>,
    pub keep_held: bool,
}

/// `getRecipe`: the first recipe whose item is `target` and whose tool is `held`.
pub fn find<'a>(recipes: &'a [Recipe], target: &str, held: &str) -> Option<&'a Recipe> {
    recipes
        .iter()
        .find(|r| r.target.iter().any(|t| t == target) && r.tool.iter().any(|t| t == held))
}

/// What the deployer says about the depot's stack (`ProcessingResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depot {
    Pass,
    Hold,
    /// Hold, and the deployer starts its stroke.
    Start,
    /// Hold, and apply the recipe now.
    Apply,
}

/// `BeltDeployerCallbacks.onItemReceived` (`locked` false) and `whenItemHeld` (true) for a
/// deployer facing down; `fits` whether a recipe takes the stack with the held item. A punching
/// deployer lets new stacks pass.
pub fn on_depot(d: &Deployer, rpm: f32, locked: bool, fits: bool) -> Depot {
    if rpm == 0.0 {
        return Depot::Pass;
    }
    if !locked && d.mode == Mode::Punch {
        return Depot::Pass;
    }
    if !locked && d.state != State::Waiting {
        return Depot::Hold;
    }
    if !locked && d.locked {
        return Depot::Pass;
    }
    // No fake player yet: an empty hand.
    if d.held.is_none() || !d.initialized {
        return Depot::Hold;
    }
    if !fits {
        return Depot::Pass;
    }
    if locked && d.state == State::Retracting && d.timer == 1000 {
        return Depot::Apply;
    }
    if d.state == State::Waiting {
        // `whenItemHeld`: a locked one lets it go.
        if d.locked {
            return Depot::Pass;
        }
        return Depot::Start;
    }
    Depot::Hold
}

/// `DeployerHandler.shouldActivate` for a deployer using what it holds on the block two ahead:
/// not when that block is the one a held block item places, nor the fluid a held bucket holds,
/// nor, holding anything and facing down, a belt or a depot (`TransportedItemStackHandlerBehaviour`),
/// whose callbacks do the work.
pub fn should_activate(
    holding: bool,
    places_what_is_there: bool,
    bucket_fluid_there: bool,
    down_over_transport: bool,
) -> bool {
    !places_what_is_there && !bucket_fluid_there && !(holding && down_over_transport)
}

/// The held stack after a recipe used it (`keepHeldItem`, else one less).
pub fn use_held(held: &mut Option<(String, u8)>, recipe: &Recipe) {
    if recipe.keep_held {
        return;
    }
    if let Some((_, n)) = held.as_mut() {
        *n -= 1;
        if *n == 0 {
            *held = None;
        }
    }
}

impl Deployer {
    /// `BeltDeployerCallbacks.activate` after a recipe: unless it keeps its item, a tool
    /// (`max_damage` > 0) is left as `wear` returns it (`hurtAndBreak(1)`, the game's), anything
    /// else is used up, leaving its crafting remainder in the hand when it was the last. What else
    /// is left over (a remainder with more of the stack in hand) for the world.
    pub fn use_for(
        &mut self,
        recipe: &Recipe,
        max_damage: u32,
        remainder: Option<&str>,
        wear: impl FnOnce(Stack) -> Option<Stack>,
    ) -> Option<String> {
        if recipe.keep_held {
            return None;
        }
        if max_damage > 0 {
            let worn = self.held_stack().and_then(wear);
            self.set_held(worn);
            return None;
        }
        use_held(&mut self.held, recipe);
        if self.held.is_none() {
            self.held_components.clear();
        }
        let rest = remainder?.to_owned();
        if self.held.is_none() {
            self.held = Some((rest, 1));
            self.held_damage = 0;
            return None;
        }
        Some(rest)
    }
}

/// What a deployer's calm hive harvest (`BeehiveBlockMixin` + vanilla `BeehiveBlock.useItemOn`
/// smoked branch) does to a full beehive or bee nest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiveHarvest {
    Shear,
    Bottle,
}

/// `BeehiveBlockMixin`: a deployer harvesting a full beehive or bee nest (`honey_level >= 5`)
/// with shears or a glass bottle counts as smoked. Known limit: shears are matched by id
/// `minecraft:shears` until the SDK exposes an item-ability query.
pub fn hive_harvest(block: &str, honey_level: u8, item: &str) -> Option<HiveHarvest> {
    if honey_level < 5 || !matches!(block, "minecraft:beehive" | "minecraft:bee_nest") {
        return None;
    }
    match item {
        "minecraft:shears" => Some(HiveHarvest::Shear),
        "minecraft:glass_bottle" => Some(HiveHarvest::Bottle),
        _ => None,
    }
}

/// `DeployerBlockEntity.start`'s ray, from `3/2` to `5/2` ahead of the deployer's centre: through
/// the block two ahead, from its face toward the deployer to its middle.
pub fn start_ray(pos: [i32; 3], facing: Dir) -> ([f64; 3], [f64; 3]) {
    let o = facing.offset();
    let at = |scale: f64| -> [f64; 3] {
        std::array::from_fn(|i| f64::from(pos[i]) + 0.5 + f64::from(o[i]) * scale)
    };
    (at(1.5), at(2.5))
}

/// `DeployerBlock.PlacementHelper.getOffset` for a deployer item on the deployer at `pos` facing
/// `facing`, clicked at `hit` (from the block's centre): the side nearest the hit across its
/// facing whose block `free` says can be replaced (`orderedByDistanceExceptAxis`), the new one
/// facing the same way with the same `axis_along_first`. None: `PlacementOffset.fail`.
pub fn helper_offset(
    pos: [i32; 3],
    facing: Dir,
    hit: [f64; 3],
    free: impl Fn([i32; 3]) -> bool,
) -> Option<[i32; 3]> {
    let beside = |d: Dir| {
        let o = d.offset();
        [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]]
    };
    crate::place::ordered_by_distance(hit, |d| d.axis() != facing.axis() && free(beside(d)))
        .first()
        .map(|d| beside(*d))
}

/// Where the fake player of the deployer at `pos` facing `facing` stands, its eyes at its feet:
/// in the middle of the block ahead (`initHandler`), or once it `activated`, at `activateInner`'s
/// ray origin.
pub fn fake_position(pos: [i32; 3], facing: Dir, activated: bool) -> [f64; 3] {
    if activated {
        return ray(pos, facing).0;
    }
    let o = facing.offset();
    std::array::from_fn(|i| f64::from(pos[i]) + 0.5 + f64::from(o[i]))
}

/// `DeployerBlockEntity.discardPlayer` of a removed deployer: what its fake player drops, its
/// inventory (`dropAll`: the hand, then each slot) and then its overflow, each thrown
/// (`thrown_drop`).
pub fn discarded(d: &Deployer, overflow: Vec<Stack>) -> Vec<Stack> {
    let mut out: Vec<Stack> = d.held_stack().into_iter().collect();
    out.extend(d.inventory.iter().map(|(_, s)| s.clone()));
    out.extend(overflow);
    out
}

/// Where a stack the fake player at `eyes` throws starts and how fast it flies
/// (`Player.drop(stack, true, false)`, `LivingEntity.createItemStackToDrop`): 0.3F below its eyes,
/// thrown `power * 0.5` along `angle * TAU` with a rise of 0.2F, from two `nextFloat` draws.
pub fn thrown_drop(eyes: [f64; 3], power: f32, angle: f32) -> ([f64; 3], [f64; 3]) {
    let power = power * 0.5;
    let angle = angle * (std::f32::consts::PI * 2.0);
    (
        [eyes[0], eyes[1] - f64::from(0.3_f32), eyes[2]],
        [
            f64::from(-crate::place::mth_sin(angle) * power),
            f64::from(0.2_f32),
            f64::from(crate::place::mth_cos(angle) * power),
        ],
    )
}

/// The block the fake player reaches (`activate`'s `clickedPos`): two ahead of the deployer.
pub fn clicked(pos: [i32; 3], facing: Dir) -> [i32; 3] {
    let o = facing.offset();
    [pos[0] + o[0] * 2, pos[1] + o[1] * 2, pos[2] + o[2] * 2]
}

/// `activateInner`'s ray, from the deployer's centre `3/2 + 1/64` to `5/2 - 1/64` along its
/// facing; the fake player stands at its start, eyes at its feet (`deployerHasEyesOnHisFeet`).
pub fn ray(pos: [i32; 3], facing: Dir) -> ([f64; 3], [f64; 3]) {
    let o = facing.offset();
    let at = |scale: f64| -> [f64; 3] {
        std::array::from_fn(|i| f64::from(pos[i]) + 0.5 + f64::from(o[i]) * scale)
    };
    (at(3.0 / 2.0 + 1.0 / 64.0), at(5.0 / 2.0 - 1.0 / 64.0))
}

/// The yaw of a standing deployer's fake player (`Direction.toYRot`): up and down have east's.
pub fn yaw(facing: Dir) -> f32 {
    match facing {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East | Dir::Up | Dir::Down => 270.0,
    }
}

/// What carries a riding deployer, for the look it has when it faces up or down
/// (`DeployerMovementBehaviour.activate`'s `initial`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Carrier {
    /// A bearing's, a piston's, a pulley's or a gantry's structure: (0, 0, 1).
    Controlled,
    /// A cart's (`OrientedContraptionEntity`), `initial` its initial orientation.
    Cart { initial: Dir },
    /// A train's carriage, of a train whose front faced `heading` when assembled: its initial
    /// orientation is the assembly direction's clockwise, and its look a quarter turn more.
    Carriage { heading: [i32; 2] },
}

impl Carrier {
    /// `initial`, before the contraption's rotation.
    fn initial(self) -> [f64; 3] {
        use crate::actors::turn_vec;
        use crate::kinetics::Axis;
        let south = [0.0, 0.0, 1.0];
        let initial_yaw = |d| f64::from(crate::mounted::y_rot(d));
        match self {
            Carrier::Controlled => south,
            Carrier::Cart { initial } => turn_vec(south, Axis::Y, initial_yaw(initial)),
            Carrier::Carriage { heading } => {
                let assembly =
                    Dir::from_offset([-heading[0], 0, -heading[1]]).unwrap_or(Dir::South);
                let v = turn_vec(
                    south,
                    Axis::Y,
                    initial_yaw(crate::place::clockwise(assembly)),
                );
                turn_vec(v, Axis::Y, 90.0)
            }
        }
    }
}

/// `AbstractContraptionEntity.yawFromVector`, in `[0, 360)`.
fn yaw_from_vector(v: [f64; 3]) -> f32 {
    ((270.0 + v[2].atan2(v[0]).to_degrees()) as f32).rem_euclid(360.0)
}

/// The face the fake player clicks: the ray starts and ends inside the block it reaches, so
/// the hit (or the miss, `Direction.getNearest(from - to)`) faces back toward the deployer.
pub fn clicked_face(facing: Dir) -> Dir {
    facing.opposite()
}

/// `Direction.getNearest`.
fn nearest(v: [f64; 3]) -> Dir {
    let along = |d: Dir| -> f64 { (0..3).map(|i| v[i] * f64::from(d.offset()[i])).sum() };
    Dir::ALL
        .into_iter()
        .reduce(|best, d| if along(d) > along(best) { d } else { best })
        .unwrap_or(Dir::North)
}

/// How a deployer's fake player looks and where its click lands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Look {
    /// `setYRot`.
    pub yaw: f32,
    /// `setXRot`.
    pub pitch: f32,
    /// `extensionVector` where it is not the way the deployer points: the level look of one
    /// riding up or down.
    level: Option<[f64; 3]>,
}

impl Look {
    /// `DeployerBlockEntity.activate`'s: `Direction.toYRot`, and straight up or down.
    pub fn standing(facing: Dir) -> Look {
        Look {
            yaw: yaw(facing),
            pitch: -90.0 * facing.offset()[1] as f32,
            level: None,
        }
    }

    /// `DeployerMovementBehaviour.activate`'s: the facing turned with the contraption (`turns`,
    /// `context.rotation`), or, when that is within a degree of straight up or down, the carrier's
    /// `initial` turned with the contraption, which the click then goes along too.
    pub fn riding(facing: Dir, turns: &crate::actors::Turns, carrier: Carrier) -> Look {
        use crate::actors::turn_all;
        let v = turn_all(facing.offset().map(f64::from), turns);
        let pitch = v[1].clamp(-1.0, 1.0).acos().to_degrees() - 90.0;
        let level = (pitch.abs() > 89.0).then(|| turn_all(carrier.initial(), turns));
        Look {
            yaw: yaw_from_vector(level.unwrap_or(v)),
            pitch: pitch as f32,
            level,
        }
    }

    /// The face the fake player of a deployer facing `facing` clicks: [`clicked_face`], or the one
    /// facing back along the level look.
    pub fn face(&self, facing: Dir) -> Dir {
        match self.level {
            Some(v) => nearest(v.map(|x| -x)),
            None => clicked_face(facing),
        }
    }

    /// Where flint and steel clicks instead of `face` of the block at `reached` for a level look
    /// (`activateInner`: "Reposition fire placement for convenience"): the top of a block fire
    /// can't stand in, and for air the block behind it, so the fire comes up in the air itself.
    pub fn fire(&self, reached: [i32; 3], facing: Dir, air: bool) -> ([i32; 3], Dir) {
        let face = self.face(facing);
        match (self.level, air) {
            (None, _) => (reached, face),
            (Some(_), false) => (reached, Dir::Up),
            (Some(_), true) => {
                let o = face.offset();
                let behind = [0, 1, 2].map(|i| reached[i].saturating_sub(o[i]));
                (behind, face)
            }
        }
    }

    /// The point clicked by the deployer at `pos` facing `facing`: the middle of that face. A
    /// level ray's miss ends beside the deployer, two above or below the block; the game takes
    /// only a hit on the block, so it is the block's nearest point to that.
    pub fn point(&self, pos: [i32; 3], facing: Dir) -> [f64; 3] {
        let o = facing.offset().map(f64::from);
        std::array::from_fn(|i| {
            let at = f64::from(pos[i]) + 0.5;
            let block = at + 2.0 * o[i];
            match self.level {
                Some(v) => (at + v[i] * (5.0 / 2.0 - 1.0 / 64.0)).clamp(block - 0.5, block + 0.5),
                None => block - o[i] / 2.0,
            }
        })
    }
}

/// `RaycastHelper.rayTraceRange(player, 10)` of the deployer's fake player clicking `face` of the
/// block at `pos`: from 1/64 past that face's middle, where `activateInner` puts its eye, on
/// through the block.
pub fn look_ray(pos: [i32; 3], face: Dir) -> ([f64; 3], [f64; 3]) {
    let o = face.offset();
    let at = |out: f64| std::array::from_fn(|i| f64::from(pos[i]) + 0.5 + f64::from(o[i]) * out);
    let from = 0.5 - 1.0 / 64.0;
    (at(from), at(from - 10.0))
}

/// What `ItemStack.useOn` / `Item.use` does with a held item that is not a block, for the items
/// the port knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// An axe, hoe or shovel (`minecraft:block_transformer`): strips, scrapes, unwaxes, tills or
    /// flattens the block it reaches (`BlockTransformer.transformBlock`).
    Transform,
    /// `SpawnEggItem.useOn`.
    SpawnEgg,
    /// An item whose use acts on the block the way its dispenser behaviour does (buckets,
    /// flint and steel, bone meal, glass bottles, glowstone, shears, honeycomb, brushes).
    Dispense,
    Nothing,
}

/// The items that act on the block the way their dispenser behaviour does.
pub const DISPENSED: [&str; 11] = [
    "minecraft:bucket",
    "minecraft:water_bucket",
    "minecraft:lava_bucket",
    "minecraft:powder_snow_bucket",
    "minecraft:flint_and_steel",
    "minecraft:bone_meal",
    "minecraft:glass_bottle",
    "minecraft:glowstone",
    "minecraft:shears",
    "minecraft:honeycomb",
    "minecraft:brush",
];

/// Which use `item` has; `transformer` whether it has a `minecraft:block_transformer`.
pub fn item_use(item: &str, transformer: bool) -> Use {
    if transformer {
        Use::Transform
    } else if item.ends_with("_spawn_egg") {
        Use::SpawnEgg
    } else if DISPENSED.contains(&item) {
        Use::Dispense
    } else {
        Use::Nothing
    }
}

/// `SpawnEggItem.useOn` from the deployer (`clicked_face`): the mob comes at the block it
/// reaches when that has no collision shape, else in the space before it.
pub fn spawn_egg_at(pos: [i32; 3], facing: Dir, reached_empty: bool) -> [i32; 3] {
    let reached = clicked(pos, facing);
    if reached_empty {
        return reached;
    }
    let o = clicked_face(facing).offset();
    [reached[0] + o[0], reached[1] + o[1], reached[2] + o[2]]
}

/// `SpawnEggItem.useOn`'s `shouldOffsetYMore` for `EntityType.spawn`: the mob comes before the
/// block it reaches (not into it) and the face clicked is the top, as for a deployer facing down
/// onto a block with a collision shape.
pub fn spawn_egg_offsets_more(facing: Dir, reached_empty: bool) -> bool {
    !reached_empty && clicked_face(facing) == Dir::Up
}

/// What a punch at a block did (`activateInner`, `Mode.PUNCH`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Punch {
    /// The block breaks now (`tryHarvestBlock`); its cracks go.
    Broken,
    /// No progress: the breaking is forgotten.
    Stop,
    /// Progress kept; the cracks move to this stage when it changed (`destroyBlockProgress`).
    Crack(Option<i32>),
}

impl Deployer {
    /// A punch with a held stack at the block at `pos` whose `destroy_progress` is `per_hit`:
    /// sixteen times that, added to the progress so far.
    pub fn punch(&mut self, pos: [i32; 3], per_hit: f32) -> Punch {
        let before = self.breaking.map_or(0.0, |(_, p)| p);
        let progress = per_hit * 16.0 + before;
        if progress >= 1.0 {
            self.breaking = None;
            return Punch::Broken;
        }
        if progress <= 0.0 {
            self.breaking = None;
            return Punch::Stop;
        }
        let stage = progress * 10.0;
        let moved = (before * 10.0) as i32 != stage as i32;
        self.breaking = Some((pos, progress));
        Punch::Crack(moved.then_some(stage as i32))
    }
}

/// `getCurrentItemAttackStrengthDelay`: 1/64 tick for the fake player.
pub const ATTACK_DELAY: f32 = 1.0 / 64.0;

/// `Player.getAttackStrengthScale(.5)` right after `resetAttackStrengthTicker`.
pub fn attack_strength() -> f32 {
    (0.5 / ATTACK_DELAY).clamp(0.0, 1.0)
}

/// `Player.attack`'s damage: the base 1 and the held item's `attack_damage` modifier
/// (`activate` adds its modifiers), scaled by the attack strength (`0.2 + s² × 0.8`); never a
/// critical hit (it never falls). Enchantments are not counted (held stacks carry none here).
pub fn attack_damage(item_bonus: f32) -> f32 {
    let s = attack_strength();
    (1.0 + item_bonus) * (0.2 + s * s * 0.8)
}

/// The breaker id a deployer's cracks go by (Create: its fake player's entity id): negative, so
/// it never meets a real entity's.
pub fn breaker_id(pos: [i32; 3]) -> i32 {
    let h = pos[0].wrapping_mul(73_856_093)
        ^ pos[1].wrapping_mul(19_349_663)
        ^ pos[2].wrapping_mul(83_492_791);
    h | i32::MIN
}

/// The mod message channel for deployers' strokes, server to client.
pub const CHANNEL: &str = "create:deployer";

/// A deployer as its clients get it (`DeployerBlockEntity.write` with `clientPacket`, and its
/// `read` of it): what runs its hand, the `state`, `timer` and `reach`, with the `fistBump`,
/// the `mode` and the item it holds. `deployer` None: the deployer is gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub pos: [i32; 3],
    pub facing: Dir,
    pub deployer: Option<Deployer>,
}

/// Bits of the byte after a deployer's position: the facing, the state above it, the fist bump
/// and the punch mode. A deployer that is gone has the top bit set and nothing after it.
const STATE_BIT: u8 = 3;
const FIST_BUMP_BIT: u8 = 5;
const PUNCH_BIT: u8 = 6;
const GONE_BIT: u8 = 7;

pub fn encode(list: &[Shown]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in list {
        for v in s.pos {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let mut byte = s.facing.index() as u8;
        let Some(d) = &s.deployer else {
            out.push(byte | 1 << GONE_BIT);
            continue;
        };
        byte |= d.state.index() << STATE_BIT;
        byte |= u8::from(d.fist_bump) << FIST_BUMP_BIT;
        byte |= u8::from(d.mode == Mode::Punch) << PUNCH_BIT;
        out.push(byte);
        out.extend_from_slice(&d.timer.to_le_bytes());
        out.extend_from_slice(&d.reach.to_le_bytes());
        let item = d.held.as_ref().map_or("", |h| h.0.as_str());
        let b = &item.as_bytes()[..item.len().min(255)];
        out.push(b.len() as u8);
        out.extend_from_slice(b);
    }
    out
}

pub fn decode(mut data: &[u8]) -> Vec<Shown> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let Some(head) = take(&mut data, 13) else {
            break;
        };
        let int = |i: usize| i32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        let byte = head[12];
        let Some(facing) = Dir::from_index(i32::from(byte & 0x7)) else {
            break;
        };
        let pos = [int(0), int(4), int(8)];
        if (byte & (1 << GONE_BIT)) != 0 {
            out.push(Shown {
                pos,
                facing,
                deployer: None,
            });
            continue;
        }
        let Some(stroke) = take(&mut data, 8) else {
            break;
        };
        let Some(&n) = data.first() else {
            break;
        };
        let Some(item) = take(&mut data, 1 + usize::from(n)) else {
            break;
        };
        let item = String::from_utf8_lossy(&item[1..]).into_owned();
        out.push(Shown {
            pos,
            facing,
            deployer: Some(Deployer {
                state: State::from_index((byte >> STATE_BIT) & 0x3),
                timer: i32::from_le_bytes([stroke[0], stroke[1], stroke[2], stroke[3]]),
                reach: f32::from_le_bytes([stroke[4], stroke[5], stroke[6], stroke[7]]),
                held: (!item.is_empty()).then_some((item, 1)),
                mode: if (byte & (1 << PUNCH_BIT)) != 0 {
                    Mode::Punch
                } else {
                    Mode::Use
                },
                fist_bump: (byte & (1 << FIST_BUMP_BIT)) != 0,
                ..Deployer::default()
            }),
        });
    }
    out.retain(|s: &Shown| {
        crate::sane::place(s.pos) && crate::sane::finite(s.deployer.as_ref().map(|d| d.reach))
    });
    out
}

/// The first `n` bytes of `data`, which lose them.
fn take<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = data.split_at_checked(n)?;
    *data = rest;
    Some(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflow_goes_after_what_the_slots_hold() {
        let slots = [(0, None), (2, Some('a')), (5, Some('b')), (6, None)];
        let (changes, left) = append_overflow(&slots, vec!['c', 'd', 'e']);
        assert_eq!(
            changes,
            [
                (0, Some('a')),
                (2, Some('b')),
                (5, Some('c')),
                (6, Some('d'))
            ]
        );
        assert_eq!(left, ['e']);
        // Slots 0 and 1 can't be written, and the ones that stay as they are aren't.
        let slots = [(2, Some('a')), (3, None), (4, None)];
        assert_eq!(
            append_overflow(&slots, vec!['a']),
            (vec![(3, Some('a'))], vec![])
        );
        assert_eq!(append_overflow(&[], vec!['a']), (vec![], vec!['a']));
    }

    #[test]
    fn a_thrown_drop_starts_below_the_eyes_and_flies_along_the_drawn_angle() {
        // Angle a quarter turn: sin 1, cos ~0 (the table's cos of 90 degrees is a hair above 0).
        let (at, motion) = thrown_drop([4.5, 70.5, -2.5], 1.0, 0.25);
        assert_eq!(at, [4.5, 70.5 - f64::from(0.3_f32), -2.5]);
        assert!((motion[0] + 0.5).abs() < 1e-3);
        assert_eq!(motion[1], f64::from(0.2_f32));
        assert!(motion[2].abs() < 1e-3 && motion[2] >= 0.0);
        // No power: it drops straight up from the spot.
        assert_eq!(thrown_drop([0.0; 3], 0.0, 0.7).1[0], 0.0);
    }

    fn cog() -> Recipe {
        Recipe {
            id: "create:deploying/cogwheel".into(),
            target: vec!["create:shaft".into()],
            tool: vec!["minecraft:oak_planks".into()],
            results: vec![Output {
                item: "create:cogwheel".into(),
                count: 1,
                chance: 1.0,
            }],
            keep_held: false,
        }
    }

    /// A deployer with nothing around it.
    struct Alone;

    impl World for Alone {
        fn lost_block(&mut self, _: [i32; 3]) -> bool {
            false
        }
        fn overflow(&mut self) -> usize {
            0
        }
        fn held_passes(&mut self, _: &Deployer) -> bool {
            true
        }
        fn add_overflow(&mut self, _: Vec<Stack>) {}
        fn should_activate(&mut self, _: &Deployer) -> bool {
            true
        }
        fn start_fist_bump(&mut self, _: &mut Deployer) -> bool {
            false
        }
        fn ray_hit(&mut self) -> f64 {
            1.0
        }
        fn trigger_fist_bump(&mut self, _: &mut Deployer) {}
        fn activate(&mut self, _: &mut Deployer) {}
    }

    #[test]
    fn a_stroke_over_a_depot_applies_once_at_the_bottom() {
        let mut d = Deployer {
            held: Some(("minecraft:oak_planks".into(), 2)),
            initialized: true,
            ..Deployer::default()
        };
        let r = [cog()];
        let fits = find(&r, "create:shaft", "minecraft:oak_planks").is_some();
        assert!(fits && find(&r, "create:shaft", "minecraft:stone").is_none());
        // The stack arrives: the deployer starts (16 rpm: 32 a tick).
        assert_eq!(on_depot(&d, 16.0, false, fits), Depot::Start);
        d.start(0.25);
        assert_eq!(d.reach, 0.75);
        let mut ticks = 0;
        let mut applied = None;
        for t in 0..200 {
            if on_depot(&d, 16.0, true, fits) == Depot::Apply {
                applied = Some(t);
                use_held(&mut d.held, &r[0]);
            }
            d.turn(16.0, &mut Alone);
            ticks += 1;
            if applied.is_some() && d.state == State::Waiting {
                break;
            }
        }
        // 1000 / 32: 32 ticks down, then the next tick applies.
        assert_eq!(applied, Some(33));
        assert_eq!(d.held, Some(("minecraft:oak_planks".into(), 1)));
        assert!(ticks > 60, "{ticks}");
        assert_eq!(timer_speed(1.0), 8);
        assert_eq!(timer_speed(-300.0), 512);
    }

    #[test]
    fn a_started_stroke_and_a_look_again_count_from_the_next_tick() {
        let mut d = Deployer::default();
        // Started this tick: the full 1000 stands until its next tick.
        assert!(d.turn(16.0, &mut Alone));
        assert_eq!((d.state, d.timer), (State::Expanding, 1000));
        d.turn(16.0, &mut Alone);
        assert_eq!(d.timer, 968);
        // Using with nothing to do: it looks again eleven ticks on (160, then 10 × 16).
        let mut d = Deployer {
            held: Some(("minecraft:stick".into(), 1)),
            ..Deployer::default()
        };
        struct Idle;
        impl World for Idle {
            fn lost_block(&mut self, _: [i32; 3]) -> bool {
                false
            }
            fn overflow(&mut self) -> usize {
                0
            }
            fn held_passes(&mut self, _: &Deployer) -> bool {
                true
            }
            fn add_overflow(&mut self, _: Vec<Stack>) {}
            fn should_activate(&mut self, _: &Deployer) -> bool {
                false
            }
            fn start_fist_bump(&mut self, _: &mut Deployer) -> bool {
                false
            }
            fn ray_hit(&mut self) -> f64 {
                1.0
            }
            fn trigger_fist_bump(&mut self, _: &mut Deployer) {}
            fn activate(&mut self, _: &mut Deployer) {}
        }
        d.turn(8.0, &mut Idle);
        assert_eq!(d.timer, 160);
        let asked = (1..20).find(|_| {
            d.turn(8.0, &mut Idle);
            d.timer == 160
        });
        assert_eq!(asked, Some(11));
    }

    #[test]
    fn what_the_fake_player_gets_waits_in_its_inventory_then_overflows() {
        let st = |item: &str, count| Stack {
            item: item.into(),
            count,
            ..Stack::default()
        };
        let mut d = Deployer {
            held: Some(("minecraft:iron_pickaxe".into(), 1)),
            ..Deployer::default()
        };
        // A punch's drop: past the held pickaxe, into slot 1; more of it stacks there.
        assert_eq!(d.place_back(st("minecraft:cobblestone", 1), 64), None);
        assert_eq!(d.place_back(st("minecraft:cobblestone", 2), 64), None);
        assert_eq!(d.inventory, [(1, st("minecraft:cobblestone", 3))]);
        // With an empty hand the hand takes it.
        let mut e = Deployer::default();
        e.place_back(st("minecraft:dirt", 1), 64);
        assert_eq!(e.held, Some(("minecraft:dirt".into(), 1)));
        // What a use left past the hand stays there: a filter swapped out of a slot.
        let mut f = Deployer::default();
        f.place_beside_hand(st("create:filter", 1), 64);
        assert_eq!(
            (f.held, f.inventory),
            (None, vec![(1, st("create:filter", 1))])
        );
        // The scan: all but the held stack, which its filter lets through.
        let moved = d.sort_inventory(0, true);
        assert_eq!(moved, [st("minecraft:cobblestone", 3)]);
        assert!(d.inventory.is_empty() && d.held.is_some());
        // A refused held stack goes too, first; never past eleven.
        d.place_back(st("minecraft:dirt", 1), 64);
        let moved = d.sort_inventory(10, false);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].item, "minecraft:iron_pickaxe");
        assert_eq!(d.inventory, [(1, st("minecraft:dirt", 1))]);
    }

    #[test]
    fn a_riding_fake_player_keeps_only_what_its_filter_lets_through() {
        let st = |item: &str, count: u8| Stack {
            item: item.into(),
            count,
            ..Stack::default()
        };
        let mut d = Deployer {
            inventory: vec![(1, st("minecraft:dirt", 2)), (4, st("minecraft:sand", 1))],
            ..Deployer::default()
        };
        let hoe = Stack {
            damage: 7,
            components: vec![1, 2],
            ..st("minecraft:iron_hoe", 1)
        };
        d.set_held(Some(hoe.clone()));
        let rest = [st("minecraft:dirt", 2), st("minecraft:sand", 1)];
        assert_eq!(d.dispose_of_excess(true), rest);
        assert_eq!(d.held_stack(), Some(hoe.clone()));
        assert!(d.inventory.is_empty());
        assert_eq!(
            d.dispose_of_excess(false),
            [hoe],
            "with its wear and components"
        );
        assert_eq!(d.held_stack(), None);
        assert_eq!(d.dispose_of_excess(false), []);
    }

    #[test]
    fn the_item_handler_puts_into_and_takes_from_the_hand() {
        let planks = |count| Stack {
            item: "minecraft:oak_planks".into(),
            count,
            ..Stack::default()
        };
        let mut d = Deployer::default();
        assert_eq!(d.insert_held(&planks(3), 64, true, true), 3);
        assert_eq!(d.held, None, "simulated");
        assert_eq!(d.insert_held(&planks(3), 64, true, false), 3);
        assert_eq!(d.insert_held(&planks(70), 64, true, false), 61);
        assert_eq!(d.held, Some(("minecraft:oak_planks".into(), 64)));
        let dirt = Stack {
            item: "minecraft:dirt".into(),
            count: 1,
            ..Stack::default()
        };
        assert_eq!(d.insert_held(&dirt, 64, true, false), 0);
        assert_eq!(d.insert_held(&planks(1), 64, false, false), 0);
        assert_eq!(d.extract_held(2, true, false), None, "its filter keeps it");
        assert_eq!(d.extract_held(2, false, true), Some(planks(2)));
        assert_eq!(d.held, Some(("minecraft:oak_planks".into(), 64)));
        assert_eq!(d.extract_held(64, false, false), Some(planks(64)));
        assert_eq!(d.held, None);
    }

    #[test]
    fn strokes_round_trip() {
        let list = vec![
            Shown {
                pos: [1, -2, 3],
                facing: Dir::Down,
                deployer: Some(Deployer {
                    state: State::Retracting,
                    timer: -24,
                    reach: 0.75,
                    held: Some(("minecraft:oak_planks".into(), 1)),
                    mode: Mode::Punch,
                    fist_bump: true,
                    ..Deployer::default()
                }),
            },
            Shown {
                pos: [4, 5, 6],
                facing: Dir::East,
                deployer: Some(Deployer {
                    timer: 500,
                    ..Deployer::default()
                }),
            },
            Shown {
                pos: [7, 8, 9],
                facing: Dir::Up,
                deployer: None,
            },
        ];
        assert_eq!(decode(&encode(&list)), list);
    }

    #[test]
    fn the_fake_player_reaches_into_the_block_two_ahead() {
        for facing in Dir::ALL {
            let pos = [3, -4, 5];
            let at = clicked(pos, facing);
            let (from, to) = ray(pos, facing);
            // Both ends of the ray lie inside the block it reaches, 1/64 from its faces.
            for end in [from, to] {
                assert_eq!(end.map(|v| v.floor() as i32), at, "{facing:?}");
            }
            assert_eq!(clicked_face(facing).offset().map(|v| -v), facing.offset());
        }
        let (from, to) = ray([0, 0, 0], Dir::East);
        assert_eq!((from[0], to[0]), (2.015625, 2.984375));
        // A spawn egg: in the block reached when it is passable, else the space before it.
        assert_eq!(spawn_egg_at([0, 0, 0], Dir::Down, true), [0, -2, 0]);
        assert_eq!(spawn_egg_at([0, 0, 0], Dir::Down, false), [0, -1, 0]);
        // Over a block with a shape, a deployer facing down offsets it more; nothing else does.
        assert!(spawn_egg_offsets_more(Dir::Down, false));
        assert!(!spawn_egg_offsets_more(Dir::Down, true));
        for facing in [Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East] {
            assert!(!spawn_egg_offsets_more(facing, false), "{facing:?}");
        }
    }

    #[test]
    fn items_used_on_the_block() {
        assert_eq!(item_use("minecraft:iron_hoe", true), Use::Transform);
        assert_eq!(item_use("minecraft:pig_spawn_egg", false), Use::SpawnEgg);
        assert_eq!(item_use("minecraft:water_bucket", false), Use::Dispense);
        assert_eq!(item_use("minecraft:stick", false), Use::Nothing);
    }

    #[test]
    fn punching_breaks_in_strokes() {
        let mut d = Deployer {
            mode: Mode::Punch,
            ..Deployer::default()
        };
        let at = [0, 0, 0];
        // `getDestroyProgress` of a diamond pickaxe (8) on stone (1.5) for a fake player:
        // 8 / 5 / 1.5 / 30 per hit, .569 a stroke.
        let diamond = 8.0 / 5.0 / 1.5 / 30.0;
        assert_eq!(d.punch(at, diamond), Punch::Crack(Some(5)));
        assert_eq!(d.punch(at, diamond), Punch::Broken);
        assert_eq!(d.breaking, None);
        // A wooden pickaxe (2): .142 a stroke, eight strokes.
        let wood = 2.0 / 5.0 / 1.5 / 30.0;
        let strokes = (1..20).find(|_| d.punch(at, wood) == Punch::Broken);
        assert_eq!(strokes, Some(8));
        // Bedrock: no progress, and none is kept.
        assert_eq!(d.punch(at, 0.0), Punch::Stop);
        // Instant blocks (0 hardness) break on the first stroke.
        assert_eq!(d.punch(at, f32::INFINITY), Punch::Broken);
    }

    #[test]
    fn punching_hits_at_full_strength() {
        assert_eq!(attack_strength(), 1.0);
        assert_eq!(attack_damage(0.0), 1.0);
        // A diamond sword's +6.
        assert_eq!(attack_damage(6.0), 7.0);
        let ids = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(breaker_id);
        assert!(ids.iter().all(|i| *i < 0));
        assert!((1..4).all(|i| !ids[..i].contains(&ids[i])));
    }

    #[test]
    fn a_punching_deployer_lets_stacks_pass() {
        let mut d = Deployer {
            held: Some(("minecraft:oak_planks".into(), 1)),
            mode: Mode::Use.toggled(),
            initialized: true,
            ..Deployer::default()
        };
        assert_eq!(d.mode, Mode::Punch);
        assert_eq!(Mode::from_index(d.mode.index()), Mode::Punch);
        assert_eq!(on_depot(&d, 16.0, false, true), Depot::Pass);
        d.mode = d.mode.toggled();
        assert_eq!(on_depot(&d, 16.0, false, true), Depot::Start);
        // The punching hand is 3/16 long.
        d.mode = Mode::Punch;
        d.start(0.25);
        d.timer = 0;
        assert_eq!(d.hand_offset(16.0, 0.0), 0.75 + 3.0 / 16.0);
    }

    #[test]
    fn the_hand_runs_out_to_its_reach_and_waits_there_for_the_server() {
        let mut d = Deployer {
            held: Some(("x".into(), 1)),
            ..Deployer::default()
        };
        // 16 rpm: 32 of the timer a tick, over a reach of 3/4 and a hand of 4/16.
        d.start(0.25);
        assert_eq!(d.hand_offset(16.0, 0.0), 0.0);
        assert!((d.hand_offset(16.0, 0.5) - 0.016).abs() < 1e-6);
        assert!((d.hand_offset(16.0, 1.0) - 0.032).abs() < 1e-6);
        for _ in 0..31 {
            d.client_tick(|| 16.0);
        }
        assert_eq!(d.timer, 8);
        assert!((d.hand_offset(16.0, 0.0) - 0.992).abs() < 1e-6);
        // The client's timer runs past 0 and stops: the hand waits, clamped to its reach.
        d.client_tick(|| 16.0);
        assert_eq!(d.timer, -24);
        assert_eq!(d.hand_offset(16.0, 0.75), 1.0);
        d.client_tick(|| unreachable!("a timer run out needs no speed"));
        assert_eq!(d.timer, -24);
        // Drawing back, the same from 1000.
        d.state = State::Retracting;
        d.timer = 500;
        assert!((d.hand_offset(16.0, 0.0) - 0.5).abs() < 1e-6);
        assert!((d.hand_offset(16.0, 0.5) - 0.484).abs() < 1e-6);
        d.timer = 0;
        assert_eq!(d.hand_offset(16.0, 0.5), 0.0);
        // At most 21/16, however far it reaches.
        d.state = State::Expanding;
        d.timer = -24;
        d.reach = 1.25;
        assert_eq!(d.hand_offset(16.0, 0.0), 21.0 / 16.0);
        // A bump's hand slows into the meeting: its progress is squared.
        d.reach = 0.5;
        d.timer = 500;
        d.fist_bump = true;
        assert_eq!(d.hand_offset(16.0, 0.0), 0.25 * 0.75);
    }

    #[test]
    fn a_hand_stopped_mid_stroke_keeps_its_place() {
        let mut d = Deployer {
            held: Some(("x".into(), 1)),
            ..Deployer::default()
        };
        d.start(0.25);
        for _ in 0..10 {
            d.client_tick(|| 16.0);
        }
        assert!((d.hand_offset(16.0, 0.0) - 0.32).abs() < 1e-6);
        // Its motor goes: the server's turn does nothing, and the client's `tick` returns
        // before its timer moves.
        assert!(!d.turn(0.0, &mut Alone));
        for _ in 0..100 {
            d.client_tick(|| 0.0);
        }
        assert_eq!(d.timer, 680);
        assert_eq!(d.hand_offset(0.0, 0.0), d.hand_offset(0.0, 0.9));
        assert!((d.hand_offset(0.0, 0.5) - 0.32).abs() < 1e-6);
        // Back, it goes on from there.
        d.client_tick(|| 16.0);
        assert_eq!(d.timer, 648);
        assert!((d.hand_offset(16.0, 0.0) - 0.352).abs() < 1e-6);
    }

    #[test]
    fn a_powered_deployer_lets_stacks_pass() {
        let d = Deployer {
            held: Some(("minecraft:oak_planks".into(), 2)),
            locked: true,
            initialized: true,
            ..Deployer::default()
        };
        assert_eq!(on_depot(&d, 16.0, false, true), Depot::Pass);
        assert_eq!(on_depot(&d, 16.0, true, true), Depot::Pass);
        let free = Deployer { locked: false, ..d };
        assert_eq!(on_depot(&free, 16.0, false, true), Depot::Start);
        // Before its first tick (placed or loaded) it has no fake player: an empty hand.
        let fresh = Deployer {
            initialized: false,
            ..free
        };
        assert_eq!(on_depot(&fresh, 16.0, false, true), Depot::Hold);
    }

    #[test]
    fn tools_wear_and_break_other_items_are_used_up() {
        let r = Recipe {
            id: "x".into(),
            target: Vec::new(),
            tool: Vec::new(),
            results: Vec::new(),
            keep_held: false,
        };
        let mut d = Deployer {
            held: Some(("minecraft:iron_axe".into(), 1)),
            held_damage: 248,
            held_components: vec![10, 0],
            ..Deployer::default()
        };
        let worn = |mut s: Stack| {
            s.damage += 1;
            (s.damage < 250).then_some(s)
        };
        assert_eq!(d.use_for(&r, 250, None, worn), None);
        assert_eq!((d.held.is_some(), d.held_damage), (true, 249));
        assert_eq!(d.use_for(&r, 250, None, Some), None);
        assert_eq!((d.held.is_some(), d.held_damage), (true, 249), "spared");
        d.use_for(&r, 250, None, worn);
        assert_eq!(d.held, None, "worn through, it breaks");
        assert!(d.held_components.is_empty());
        let not_worn = |_| panic!("not a tool");
        // A water bucket leaves its bucket in the hand; with more held, out in the world.
        let mut d = Deployer {
            held: Some(("minecraft:milk_bucket".into(), 1)),
            ..Deployer::default()
        };
        assert_eq!(d.use_for(&r, 0, Some("minecraft:bucket"), not_worn), None);
        assert_eq!(d.held, Some(("minecraft:bucket".into(), 1)));
        let mut d = Deployer {
            held: Some(("minecraft:honey_bottle".into(), 3)),
            ..Deployer::default()
        };
        assert_eq!(
            d.use_for(&r, 0, Some("minecraft:glass_bottle"), not_worn)
                .as_deref(),
            Some("minecraft:glass_bottle")
        );
        assert_eq!(d.held, Some(("minecraft:honey_bottle".into(), 2)));
    }

    /// A track a standing vertical deployer puts down runs east and west (`TrackBlock.
    /// getStateForPlacement` looks along the yaw), so a run is laid along x and refused along z.
    #[test]
    fn a_vertical_deployer_lays_track_along_x() {
        use crate::track::{End, Failure, Request, TrackShape, try_connect};
        let yaw = yaw(Dir::Down);
        assert_eq!((yaw, super::yaw(Dir::Up)), (270.0, 270.0));
        let look = crate::place::look_angle(yaw, 90.0);
        let flat = crate::place::look_angle(yaw, 0.0);
        let shape = TrackShape::for_placement(flat, |_| false);
        assert_eq!(shape, TrackShape::Xo);
        let lay = |from: TrackShape, step: [i32; 3]| {
            let request = Request {
                original_present: true,
                second_tilted: false,
                max_length: 32,
                maximise_turn: false,
                preview: false,
            };
            let from = End::select([0, 64, 0], from, look);
            let to = [6 * step[0], 64, 6 * step[2]];
            let placed = try_connect(from, End::select(to, shape, look), request);
            (placed.valid, placed.message)
        };
        for k in [1, -1] {
            assert_eq!(lay(TrackShape::Xo, [k, 0, 0]), (true, None));
            let refused = (false, Some(Failure::TooSharp));
            assert_eq!(lay(TrackShape::Zo, [0, 0, k]), refused);
        }
    }

    /// Create's Java, as written: catnip's `VecHelper.rotate` and `yawFromVector`.
    mod java {
        pub fn rotate(v: [f64; 3], deg: f64, axis: char) -> [f64; 3] {
            let (s, c) = deg.to_radians().sin_cos();
            let [x, y, z] = v;
            match axis {
                'x' => [x, y * c - z * s, z * c + y * s],
                'y' => [x * c + z * s, y, z * c - x * s],
                _ => [x * c - y * s, y * c + x * s, z],
            }
        }

        pub fn yaw_from_vector(v: [f64; 3]) -> f64 {
            (3.0 * std::f64::consts::PI / 2.0 + v[2].atan2(v[0])) / std::f64::consts::PI * 180.0
        }
    }

    fn riding_yaw(facing: Dir, turns: &crate::actors::Turns, carrier: Carrier) -> f32 {
        Look::riding(facing, turns, carrier).yaw
    }

    /// `DeployerMovementBehaviour.activate`, `activateInner`: riding up or down, the click goes
    /// along the level look two above or below the block, so it is on the side facing back.
    #[test]
    fn a_riding_deployer_facing_down_clicks_a_side() {
        use crate::actors::one_turn;
        use crate::kinetics::Axis;
        let pos = [4, 70, 4];
        for (deg, back) in [(0.0, Dir::North), (90.0, Dir::West), (180.0, Dir::South)] {
            let look = Look::riding(Dir::Down, &one_turn(Axis::Y, deg), Carrier::Controlled);
            assert_eq!((look.face(Dir::Down), look.pitch), (back, 90.0));
            let at = look.point(pos, Dir::Down);
            assert_eq!(at[1], 69.0, "{at:?}");
            let up = Look::riding(Dir::Up, &one_turn(Axis::Y, deg), Carrier::Controlled);
            assert_eq!((up.face(Dir::Up), up.pitch), (back, -90.0));
            assert_eq!(up.point(pos, Dir::Up)[1], 72.0);
        }
        let level = Look::riding(Dir::Down, &one_turn(Axis::Y, 0.0), Carrier::Controlled);
        let below = [4, 68, 4];
        assert_eq!(level.fire(below, Dir::Down, false), (below, Dir::Up));
        assert_eq!(level.fire(below, Dir::Down, true), ([4, 68, 5], Dir::North));
        let standing = Look::standing(Dir::Down);
        assert_eq!(standing.face(Dir::Down), Dir::Up);
        assert_eq!(standing.fire(below, Dir::Down, true), (below, Dir::Up));
        assert_eq!(standing.point(pos, Dir::Down), [4.5, 69.0, 4.5]);
        let ahead = Look::riding(Dir::East, &one_turn(Axis::Z, 30.0), Carrier::Controlled);
        assert_eq!(ahead.face(Dir::East), Dir::West);
        assert!((ahead.pitch.abs() - 30.0).abs() < 1e-3, "{}", ahead.pitch);
    }

    fn same_yaw(a: f32, b: f64) -> bool {
        let d = (f64::from(a) - b).rem_euclid(360.0);
        d.min(360.0 - d) < 1e-3
    }

    #[test]
    fn a_riding_deployer_turns_its_look_with_a_bearing() {
        use crate::actors::one_turn;
        use crate::kinetics::Axis;
        for (deg, look) in [(0.0, 0.0), (90.0, 270.0), (180.0, 180.0), (270.0, 90.0)] {
            let turns = one_turn(Axis::Y, deg);
            for d in [Dir::Up, Dir::Down] {
                let yaw = riding_yaw(d, &turns, Carrier::Controlled);
                assert!(same_yaw(yaw, look), "{d:?} at {deg}: {yaw}");
            }
            let java = java::yaw_from_vector(java::rotate([0.0, 0.0, 1.0], deg, 'y'));
            assert!(same_yaw(
                riding_yaw(Dir::Down, &turns, Carrier::Controlled),
                java
            ));
            for d in [Dir::North, Dir::East, Dir::South, Dir::West] {
                let turned = crate::actors::posed_facing(d, &turns);
                assert!(same_yaw(
                    riding_yaw(d, &turns, Carrier::Controlled),
                    f64::from(yaw(turned))
                ));
            }
        }
    }

    #[test]
    fn a_riding_deployer_on_a_horizontal_bearing_looks_its_turned_way() {
        use crate::actors::one_turn;
        use crate::kinetics::Axis;
        let yaw = riding_yaw(Dir::Down, &one_turn(Axis::X, 90.0), Carrier::Controlled);
        assert!(same_yaw(yaw, 180.0), "{yaw}");
        let yaw = riding_yaw(Dir::North, &one_turn(Axis::X, 90.0), Carrier::Controlled);
        assert!(same_yaw(yaw, 0.0), "{yaw}");
    }

    #[test]
    fn a_riding_deployer_on_a_gantry_or_piston_looks_south() {
        let none = crate::actors::NO_TURNS;
        for d in [Dir::Up, Dir::Down] {
            assert!(same_yaw(riding_yaw(d, &none, Carrier::Controlled), 0.0));
        }
    }

    /// `activate` for a cart (`OrientedContraptionEntity.applyRotation` after `initial` turned by
    /// the initial yaw), against the cart's pose as the port turns its actors.
    #[test]
    fn a_riding_deployer_on_a_cart_turns_its_look_with_the_cart() {
        use crate::mounted::{Orientation, pose, y_rot};
        for initial in [Dir::South, Dir::West, Dir::North, Dir::East] {
            let init = f64::from(y_rot(initial));
            for turn in [0.0f32, 90.0, 180.0, 270.0, 30.0, -123.0] {
                let yaw = y_rot(initial) + turn;
                let at = Orientation {
                    pitch: 0.0,
                    ..Orientation::at(yaw)
                };
                let turns = pose([0.5, 64.0, 0.5], initial, &at).turns;
                let v = java::rotate([0.0, 0.0, 1.0], init, 'y');
                let v = java::rotate(v, init, 'y');
                let v = java::rotate(v, 0.0, 'z');
                let v = java::rotate(v, -f64::from(yaw), 'y');
                let java = java::yaw_from_vector(v);
                let got = riding_yaw(Dir::Down, &turns, Carrier::Cart { initial });
                assert!(same_yaw(got, java), "{initial:?} {turn}: {got} vs {java}");
            }
        }
        let still = pose([0.5, 64.0, 0.5], Dir::East, &Orientation::at(270.0)).turns;
        let got = riding_yaw(Dir::Down, &still, Carrier::Cart { initial: Dir::East });
        assert!(same_yaw(got, 90.0), "{got}");
    }

    /// `activate` for a carriage: `initial` turned by its initial yaw (the assembly direction's
    /// clockwise) and a quarter more, then by its rotation, which `Carriage.alignEntity` makes
    /// none at assembly (`yaw = atan2(dz, dx) + 180` of its front).
    #[test]
    fn a_riding_deployer_on_a_carriage_turns_its_look_with_it() {
        use crate::train_controls::Frame;
        for heading in [[1, 0], [0, 1], [-1, 0], [0, -1]] {
            let assembly = Dir::from_offset([-heading[0], 0, -heading[1]]).unwrap();
            let init = f64::from(crate::mounted::y_rot(crate::place::clockwise(assembly)));
            let front_yaw = |f: [f64; 3]| f[2].atan2(f[0]).to_degrees() + 180.0;
            let h = [f64::from(heading[0]), 0.0, f64::from(heading[1])];
            assert!((front_yaw(h) - init).rem_euclid(360.0) < 1e-9);
            for deg in [0.0f64, 30.0, 90.0, 180.0, 270.0, -45.0] {
                let (s, c) = deg.to_radians().sin_cos();
                let front = [h[0] * c + h[2] * s, 0.0, h[2] * c - h[0] * s];
                let turns = Frame::new([0.0, 64.0, 0.0], front, heading).actor_pose().1;
                let v = java::rotate([0.0, 0.0, 1.0], init, 'y');
                let v = java::rotate(v, 90.0, 'y');
                let v = java::rotate(v, init, 'y');
                let v = java::rotate(v, 0.0, 'z');
                let v = java::rotate(v, -front_yaw(front), 'y');
                let java = java::yaw_from_vector(v);
                let got = riding_yaw(Dir::Down, &turns, Carrier::Carriage { heading });
                assert!(same_yaw(got, java), "{heading:?} {deg}: {got} vs {java}");
            }
        }
        let east = Frame::new([0.0; 3], [1.0, 0.0, 0.0], [1, 0]).actor_pose().1;
        let got = riding_yaw(Dir::Down, &east, Carrier::Carriage { heading: [1, 0] });
        assert!(same_yaw(got, 90.0), "{got}");
        let s30 = 30f64.to_radians();
        let bend = Frame::new([0.0; 3], [s30.cos(), 0.0, -s30.sin()], [1, 0])
            .actor_pose()
            .1;
        let got = riding_yaw(Dir::Down, &bend, Carrier::Carriage { heading: [1, 0] });
        assert!(same_yaw(got, 60.0), "{got}");
    }

    #[test]
    fn calm_hive_harvest_matches_full_hives_and_nests() {
        assert_eq!(
            hive_harvest("minecraft:beehive", 5, "minecraft:shears"),
            Some(HiveHarvest::Shear)
        );
        assert_eq!(
            hive_harvest("minecraft:bee_nest", 5, "minecraft:glass_bottle"),
            Some(HiveHarvest::Bottle)
        );
        assert_eq!(
            hive_harvest("minecraft:beehive", 4, "minecraft:shears"),
            None
        );
        assert_eq!(
            hive_harvest("minecraft:oak_planks", 5, "minecraft:shears"),
            None
        );
        assert_eq!(
            hive_harvest("minecraft:beehive", 5, "minecraft:bucket"),
            None
        );
    }
}
