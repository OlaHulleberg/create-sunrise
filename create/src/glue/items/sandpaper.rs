//! Sand paper (`SandPaperItem`): used with a polishable item in the other hand (a
//! `create:sandpaper_polishing` recipe's ingredient), it takes one into itself and is held for
//! 32 ticks, then gives back the recipe's result and wears; let go early, it gives the
//! item back. Used on weathered or waxed copper it scrapes it as an axe would
//! (`canPerformAction`: `AXE_SCRAPE`, `AXE_WAX_OFF`, which the decor port's copper does for
//! axes). The item being polished is kept in the stack's custom data
//! (`create:sand_paper_polishing`).
//!
//! With nothing polishable in the other hand, it takes one off a polishable item lying within a
//! block of the point looked at and 3 of the player (`getEntitiesOfClass` round the
//! `getPlayerPOVHitResult`). While it is used, a crumb of the item flies from the mouth each tick
//! and the sanding sound plays every 7 ticks (`triggerUseEffects`), and a finished polish
//! scatters 20 (`spawnParticles`).

use super::spinning::{held_by_player, posed};
use super::{CustomData, custom, held, set_custom, set_held};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedStack as _;
use crate::platform::{
    BlockState, ClientHost, Compound, EquipmentSlot, Hand, Host, HostBlockStates, HostSide,
    Identifier, InteractionResult, ItemDisplayContext, ItemPart, ItemStack, PlayerRef,
    ReleaseUsingEvent, ServerHost, SpecialModelBakeContext, SpecialModelCollector,
    SpecialModelContext, SpecialModelFactory, SpecialModelGeometry, SpecialModelRenderer,
    SpecialModelRenderers, SpecialModelStack, SpecialModelSubmitOptions, SpecialModelTints, Tag,
    UseAnimation, UseAnimationEvent, UseDurationEvent, UseItemEvent, UseOnEvent,
};
use create_engine::tool_looks::{self, POLISH_TICKS};
use std::cell::Cell;

pub(super) const IDS: [&str; 2] = ["create:sand_paper", "create:red_sand_paper"];
const POLISHING: &str = "create:sand_paper_polishing";

pub(super) struct SandPaper;

fn other(hand: Hand) -> Hand {
    match hand {
        Hand::Main => Hand::Off,
        Hand::Off => Hand::Main,
    }
}

thread_local! {
    /// The hand this client's player uses, the right one or not, and the ticks left of a polish.
    static USED: Cell<Option<(bool, i32)>> = const { Cell::new(None) };
}

/// Counts the use down, as `getUseItemRemainingTicks` is the server's alone (API_GAPS.md).
pub(super) fn tick(host: &dyn ClientHost) {
    let hand = host
        .local_player()
        .and_then(|p| host.living(p.entity())?.used_item_hand(host));
    let left = USED.get().map_or(POLISH_TICKS, |(_, left)| left - 1);
    USED.set(hand.map(|h| (super::gadgets::right_side(host, h), left.max(1))));
}

pub(super) fn reset() {
    USED.set(None);
}

/// `SandPaperItemRenderer`: the paper, turned in the hand that polishes with it, and the item on
/// it. Another player's bobs with the level's time, as their use isn't told here.
struct PaperModel(SpecialModelGeometry);

pub(super) fn register_model(renderers: &mut dyn SpecialModelRenderers) {
    renderers.register(
        Identifier::parse("create:sand_paper").expect("valid identifier"),
        SpecialModelFactory::new(
            |config| config.decode::<crate::platform::serde_json::Value>(),
            |config, bake: &dyn SpecialModelBakeContext| {
                let paper = config["paper"].as_str().ok_or("no paper named")?;
                Ok(PaperModel(bake.bake_model(paper)?))
            },
        ),
    );
}

impl SpecialModelRenderer for PaperModel {
    /// The paper's pose, and the item being polished with its own.
    type Argument = ([f32; 12], Option<(ItemStack, [f32; 12])>);

    fn extract_argument(
        &self,
        host: &dyn ClientHost,
        stack: &SpecialModelStack<'_>,
        context: &SpecialModelContext,
    ) -> Self::Argument {
        use ItemDisplayContext as D;
        let first_person = match context.display {
            D::FirstPersonRightHand => Some(true),
            D::FirstPersonLeftHand => Some(false),
            _ => None,
        };
        let used = USED.get();
        let paper = match first_person {
            Some(right) if used.is_some_and(|(r, _)| r == right) => {
                posed(&tool_looks::polishing_paper(!right))
            }
            _ => posed(&[]),
        };
        let own = context.display == D::Gui || held_by_player(host, context);
        let remaining = used.filter(|_| own).map_or_else(
            || -(context.game_time.unwrap_or(0) % i64::from(POLISH_TICKS)) as i32,
            |(_, left)| left,
        );
        let item = stack.get(&CustomData).and_then(|c| on_paper(host, &c));
        let item = item.map(|item| {
            let steps = tool_looks::polished_item(
                context.display == D::Gui,
                first_person == Some(false),
                remaining,
                context.partial_tick,
            );
            (item, posed(&steps).affine())
        });
        (paper.translate([-0.5; 3]).affine(), item)
    }

    fn submit(
        &self,
        (paper, item): &Self::Argument,
        _context: &SpecialModelContext,
        collector: &mut SpecialModelCollector<'_>,
    ) -> Result<(), String> {
        if let Some((item, at)) = item {
            collector.with_pose(*at, |c| c.submit_stack(item, ItemDisplayContext::Gui))?;
        }
        collector.with_pose(*paper, |c| {
            c.submit_model(
                &self.0,
                SpecialModelTints::Untinted,
                SpecialModelSubmitOptions::default(),
            )
        })
    }
}

/// The item a stack of sand paper is polishing.
fn polishing(host: &dyn crate::platform::Host, stack: &ItemStack) -> Option<ItemStack> {
    on_paper(host, &custom(stack))
}

fn on_paper(host: &dyn crate::platform::Host, data: &Compound) -> Option<ItemStack> {
    match data.get(&POLISHING.into()) {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
        _ => None,
    }
}

/// `SandPaperPolishingRecipe.applyPolish`'s result for `item`.
pub(crate) fn polished(host: &dyn crate::platform::Host, item: &ItemStack) -> Option<ItemStack> {
    let id = item.item().name(host);
    let (out, n) = crate::glue::processing::recipes::with(|r| {
        let i = r.polishing.find_single(&id)?;
        let o = r.polishing.recipes[i as usize].results.first()?;
        Some((o.item.clone(), o.count))
    })??;
    crate::glue::processing::stacks::stack(host, &out, u32::from(n.max(1)))
}

#[crate::platform::sunrise_part]
impl ItemPart for SandPaper {
    /// `getUseDuration`: 32.
    fn use_duration(&self, _host: &dyn crate::platform::Host, event: &mut UseDurationEvent<'_>) {
        event.duration = POLISH_TICKS;
    }

    /// `getUseAnimation`: eating's.
    fn use_animation(&self, _host: &dyn crate::platform::Host, event: &mut UseAnimationEvent<'_>) {
        *event.animation = UseAnimation::Eat;
    }

    /// `use`: already polishing, it goes on; else one of the other hand's polishable items is
    /// taken in and the use starts; else it fails.
    fn use_item(&self, host: HostSide, event: &mut UseItemEvent<'_>) -> Option<InteractionResult> {
        match host {
            // The server decides: an item on the ground may be taken (the client can't read an
            // item entity's stack).
            HostSide::Client(_) => None,
            HostSide::Server(host) => {
                if polishing(&*host, event.stack).is_some() {
                    return None;
                }
                let player = crate::glue::player_of(&*host, event.player)?;
                let hand = other(event.hand);
                let Some(item) =
                    held(&*host, player, hand).filter(|i| polished(&*host, i).is_some())
                else {
                    return pick_up(host, player, event);
                };
                let one = crate::glue::packages::body::with_count(&item, 1)?;
                let nbt = one.to_nbt(&*host)?;
                let mut paper = event.stack.clone();
                set_custom(&mut paper, &[(POLISHING, Some(Tag::Compound(nbt)))]);
                // The paper takes the item first (`itemstack.setTag`), then the other hand gives it
                // up; a refused hand puts the paper back.
                if !set_held(host, player, event.hand, Some(paper)) {
                    return None;
                }
                if !set_held(host, player, hand, item.shrink(1))
                    && !set_held(host, player, event.hand, Some(event.stack.clone()))
                {
                    crate::create_log!(
                        "[create] sandpaper: a refused item could not be given back"
                    );
                }
                None
            }
        }
    }

    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => scrape(host, event),
            HostSide::Client(host) => {
                let state = host
                    .level(host.dimension())?
                    .block_state(&*host, event.pos)?;
                copper_transition(&*host, state).map(|_| InteractionResult::Success)
            }
        }
    }

    /// `releaseUsing`: the item goes back to the player.
    fn release_using(&self, host: HostSide, event: &mut ReleaseUsingEvent<'_>) {
        let HostSide::Server(host) = host else {
            return;
        };
        let Some(player) = user(host, event.entity).or_else(|| host.players().acting_player())
        else {
            return;
        };
        give_back(host, player, false);
    }
}

/// `triggerUseEffects`, each tick of the use (`living_entity_use_item_tick`, as the item's own
/// `onUseTick` is not asked of a templated item): a crumb of the item being polished
/// (`spawnItemParticles(polishing, 1)`), and the sanding sound (`getEatingSound`) on the 6th tick
/// and every 7th after.
pub(super) fn use_tick(
    host: &mut dyn ServerHost,
    stack: &ItemStack,
    entity: Option<i32>,
    remaining: i32,
) {
    if !IDS.contains(&stack.item().name(&*host).as_str()) {
        return;
    }
    let Some(item) = polishing(&*host, stack) else {
        return;
    };
    // The server's event names no entity: the player holding this stack.
    let Some(player) = user(&*host, entity).or_else(|| {
        host.players().server_players().into_iter().find(|p| {
            [Hand::Main, Hand::Off]
                .into_iter()
                .any(|h| held(&*host, *p, h).as_ref() == Some(stack))
        })
    }) else {
        return;
    };
    let entity = player.entity();
    let (Some(level), Some(at), Some(eye), Some([yaw, pitch])) = (
        entity.level(&*host),
        entity.position(&*host),
        entity.eye_position(&*host),
        entity.rotation(&*host),
    ) else {
        return;
    };

    let r: [f32; 6] = level
        .with_random(&mut *host, |r| std::array::from_fn(|_| r.next_float()))
        .unwrap_or([0.5; 6]);
    // `spawnItemParticles`: a velocity and a spot before the mouth, turned with the head.
    let turn = |v: [f64; 3]| {
        let (sx, cx) = (-f64::from(pitch)).to_radians().sin_cos();
        let (sy, cy) = (-f64::from(yaw)).to_radians().sin_cos();
        // `xRot`, then `yRot`.
        let v = [v[0], v[1] * cx + v[2] * sx, v[2] * cx - v[1] * sx];
        [v[0] * cy + v[2] * sy, v[1], v[2] * cy - v[0] * sy]
    };
    let velocity = turn([
        (f64::from(r[0]) - 0.5) * 0.1,
        f64::from(r[1]) * 0.1 + 0.1,
        0.0,
    ]);
    let spot = turn([
        (f64::from(r[2]) - 0.5) * 0.3,
        -f64::from(r[3]) * 0.6 - 0.3,
        0.6,
    ]);
    let from = [at[0] + spot[0], eye[1] + spot[1], at[2] + spot[2]];
    if let Some(key) = ITEM_PARTICLE.get() {
        let options = crate::platform::ParticleOptions::item_stack(*key, item);
        let v = [velocity[0], velocity[1] + 0.05, velocity[2]];
        let _ = level.send_particles(&mut *host, &options, None, from, v, 1.0, 0);
    }
    let ticks = 32 - remaining;
    if (ticks - 6) % 7 == 0 {
        let _ = level.play_sound(
            &mut *host,
            "create:sanding_short",
            at,
            crate::platform::SoundSource::Players,
            0.9 + 0.2 * r[4],
            r[5] * 0.2 + 0.9,
            None,
        );
    }
}

/// The `minecraft:item` particle type.
pub(super) static ITEM_PARTICLE: std::sync::OnceLock<crate::platform::ParticleKey> =
    std::sync::OnceLock::new();

/// `use` with nothing to polish in the other hand: the first living polishable item within a
/// block of the point looked at (`getPlayerPOVHitResult`, as far as the player reaches blocks)
/// and 3 of the player gives one of itself to the paper.
fn pick_up(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    event: &mut UseItemEvent<'_>,
) -> Option<InteractionResult> {
    let entity = player.entity();
    let level = entity.level(&*host)?;
    let reach = host
        .living(entity)
        .and_then(|l| l.attribute_value(&*host, "minecraft:block_interaction_range"))
        .unwrap_or(4.5);
    let hit = entity.pick(&*host, reach, false)?.location;
    let me = entity.position(&*host)?;
    let found = level
        .entities_in(&*host, hit.map(|v| v - 1.0), hit.map(|v| v + 1.0))
        .unwrap_or_default()
        .into_iter()
        .find_map(|e| {
            let item = host.item_entity(e)?;
            let at = e.position(&*host)?;
            let d = [0, 1, 2].map(|i| at[i] - me[i]);
            if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() > 3.0 {
                return None;
            }
            polished(&*host, &item.stack(&*host)?)
                .is_some()
                .then_some(e)
        });
    let Some(e) = found else {
        return Some(InteractionResult::Fail);
    };
    let dimension = level.dimension().id(&*host).map(str::to_owned)?;
    let mut lv = crate::glue::server::ServerLevel::new(host, &dimension)?;
    let d = lv.dropped(e.id())?;
    let one = crate::glue::packages::body::with_count(&d.stack, 1)?;
    let nbt = one.to_nbt(&*lv.host)?;
    let mut paper = event.stack.clone();
    set_custom(&mut paper, &[(POLISHING, Some(Tag::Compound(nbt)))]);
    if !set_held(&mut *lv.host, player, event.hand, Some(paper)) {
        return None;
    }
    lv.set_dropped(&d, d.stack.clone().shrink(1), d.velocity);
    None
}

/// The player using an item, by entity id.
fn user(host: &dyn ServerHost, entity: Option<i32>) -> Option<PlayerRef> {
    let id = entity?;
    host.players()
        .server_players()
        .into_iter()
        .find(|p| i64::from(p.entity().id()) == i64::from(id))
}

/// The held sand paper's item, given back as it is (`releaseUsing`) or polished
/// (`finishUsingItem`, the paper wearing by one).
fn give_back(host: &mut dyn ServerHost, player: PlayerRef, finished: bool) -> Option<ItemStack> {
    let (hand, paper) = [Hand::Main, Hand::Off].into_iter().find_map(|h| {
        let s = held(&*host, player, h)?;
        IDS.contains(&s.item().name(&*host).as_str())
            .then_some((h, s))
            .filter(|(_, s)| polishing(&*host, s).is_some())
    })?;
    let done = finish(&*host, &paper)?;
    if !set_held(host, player, hand, Some(done.paper)) {
        return None;
    }
    // The item goes back while the paper is still in the hand, so not into the hand of one that
    // breaks now.
    super::give_back(host, player, if finished { done.result } else { done.item });
    if finished {
        wear(host, player, hand);
    }
    held(&*host, player, hand)
}

/// [`give_back`] of a finished polish for the player `uuid`.
#[cfg(test)]
pub(crate) fn finish_for_test(host: &mut dyn ServerHost, uuid: u128) -> Option<ItemStack> {
    let player = host.player(uuid).unwrap();
    give_back(host, player, true)
}

/// `hurtAndBreak(1)` on the paper in `player`'s `hand`, as the game wears any item: not in
/// Creative, Unbreaking may spare it, and one that breaks is heard.
fn wear(host: &mut dyn ServerHost, player: PlayerRef, hand: Hand) {
    let slot = match hand {
        Hand::Main => EquipmentSlot::MainHand,
        Hand::Off => EquipmentSlot::OffHand,
    };
    if let Some(living) = host.living(player.entity()) {
        living.hurt_and_break(host, slot, 1);
    }
}

/// A polish finished ([`finish`]).
pub(crate) struct Finished {
    /// The paper without it, not worn yet (`hurtAndBreak(1)` comes once the result is given).
    pub paper: ItemStack,
    /// What was polished, and what it became.
    pub item: ItemStack,
    pub result: ItemStack,
}

/// `SandPaperItem.finishUsingItem` on `paper` holding an item; None for any other stack.
pub(crate) fn finish(host: &dyn crate::platform::Host, paper: &ItemStack) -> Option<Finished> {
    if !IDS.contains(&paper.item().name(host).as_str()) {
        return None;
    }
    let item = polishing(host, paper)?;
    let mut paper = paper.clone();
    set_custom(&mut paper, &[(POLISHING, None)]);
    Some(Finished {
        paper,
        result: polished(host, &item).unwrap_or_else(|| item.clone()),
        item,
    })
}

/// `finishUsingItem`, from `living_entity_use_item_finish`: the result of polishing, and the
/// worn paper left in the hand.
pub(super) fn finished(
    host: &mut dyn ServerHost,
    event: &mut crate::platform::LivingEntityUseItemFinishEvent<'_>,
) {
    if !IDS.contains(&event.stack.item().name(&*host).as_str()) {
        return;
    }
    if polishing(&*host, event.stack).is_none() {
        return;
    }
    // The entity is not named on a server: the acting player is the one using it.
    let Some(player) = user(&*host, event.entity).or_else(|| host.players().acting_player()) else {
        return;
    };
    // `spawnParticles`: 20 crumbs of the item half a block before the eyes, each thrown up to an
    // eighth along each axis.
    if let (Some(item), Some(key)) = (polishing(&*host, event.stack), ITEM_PARTICLE.get()) {
        let entity = player.entity();
        if let (Some(level), Some(eye), Some(look)) = (
            entity.level(&*host),
            entity.eye_position(&*host),
            entity.view_vector(&*host),
        ) {
            let at = [0, 1, 2].map(|i| eye[i] + look[i] * 0.5);
            let options = crate::platform::ParticleOptions::item_stack(*key, item);
            for _ in 0..20 {
                let v: [f64; 3] = level
                    .with_random(&mut *host, |r| {
                        std::array::from_fn(|_| (f64::from(r.next_float()) - 0.5) * 2.0 / 8.0)
                    })
                    .unwrap_or([0.0; 3]);
                let _ = level.send_particles(&mut *host, &options, None, at, v, 1.0, 0);
            }
        }
    }
    *event.result = give_back(host, player, true);
}

/// The registered scrape or wax-off result; true for wax-off's distinct particles.
fn copper_transition(host: &dyn Host, state: BlockState) -> Option<(BlockState, bool)> {
    let facts = host.block_states();
    if let Some(previous) = facts.previous_weathering_stage(state) {
        Some((previous, false))
    } else {
        Some((facts.unwaxed(state)?, true))
    }
}

/// `SandPaperItem.useOn`: copper scraped an age back, else its wax taken off, with the sanding
/// sound and the scrape's or wax-off's particles; the paper wears by one.
fn scrape(host: &mut dyn ServerHost, event: &UseOnEvent<'_>) -> Option<InteractionResult> {
    let player = crate::glue::player_of(&*host, event.player)?;
    let dimension = player.dimension(&*host)?.to_string();
    let mut lv = super::super::server::ServerLevel::new(host, &dimension)?;
    let state = lv.block_state(event.pos)?;
    let (next, wax) = copper_transition(&*lv.host, state)?;
    if !lv.set_state(event.pos, next, super::super::server::update_all()) {
        return None;
    }
    wear(&mut *lv.host, player, event.hand);
    let pitch = {
        let r = lv
            .level
            .with_random(&mut *lv.host, |r| r.next_float())
            .unwrap_or(0.5);
        1.0 + (r * 0.5 - 1.0) / 5.0
    };
    let at = event.pos.map(|v| f64::from(v) + 0.5);
    lv.level.play_sound(
        &mut *lv.host,
        "create:sanding_long",
        at,
        crate::platform::SoundSource::Players,
        1.0,
        pitch,
        None,
    );
    let _ = lv
        .level
        .level_event(&mut *lv.host, if wax { 3004 } else { 3005 }, event.pos, 0);
    Some(InteractionResult::Success)
}
