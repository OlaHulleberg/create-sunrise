//! Sand paper (`SandPaperItem`): used with a polishable item in the other hand (a
//! `create:sandpaper_polishing` recipe's ingredient), it takes one into itself and is held for
//! 32 ticks, then gives back the recipe's result and wears by one; let go early, it gives the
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

use super::{custom, held, set_custom, set_held};
use crate::glue::names::Named as _;
use crate::glue::owned::LevelLists as _;
use crate::glue::owned::OwnedStack as _;
use crate::platform::{
    BlockState, Hand, Host, HostBlockStates, HostSide, InteractionResult, ItemPart, ItemStack,
    PlayerRef, ReleaseUsingEvent, ServerHost, Tag, UseAnimation, UseAnimationEvent,
    UseDurationEvent, UseItemEvent, UseOnEvent,
};

pub(super) const IDS: [&str; 2] = ["create:sand_paper", "create:red_sand_paper"];
const POLISHING: &str = "create:sand_paper_polishing";

pub(super) struct SandPaper;

fn other(hand: Hand) -> Hand {
    match hand {
        Hand::Main => Hand::Off,
        Hand::Off => Hand::Main,
    }
}

/// The item a stack of sand paper is polishing.
fn polishing(host: &dyn crate::platform::Host, stack: &ItemStack) -> Option<ItemStack> {
    match custom(stack).get(&POLISHING.into()) {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
        _ => None,
    }
}

/// `SandPaperPolishingRecipe.applyPolish`'s result for `item`.
fn polished(host: &dyn crate::platform::Host, item: &ItemStack) -> Option<ItemStack> {
    let id = item.item().name(host);
    let (out, n) = crate::glue::processing::recipes::with(|r| {
        let i = r.polishing.find_single(&id)?;
        let o = r.polishing.recipes[i as usize].results.first()?;
        Some((o.item.clone(), o.count))
    })??;
    crate::glue::packages::body::new_stack(host, &out, u32::from(n.max(1)))
}

#[crate::platform::sunrise_part]
impl ItemPart for SandPaper {
    /// `getUseDuration`: 32.
    fn use_duration(&self, _host: &dyn crate::platform::Host, event: &mut UseDurationEvent<'_>) {
        event.duration = 32;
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
    let (worn, given) = if finished {
        let wears = !super::creative(&*host, player);
        let done = finish(&*host, &paper, wears)?;
        (Some(done.paper), done.result)
    } else {
        (None, polishing(&*host, &paper)?)
    };
    let mut paper = paper;
    set_custom(&mut paper, &[(POLISHING, None)]);
    if !set_held(host, player, hand, Some(paper.clone())) {
        return None;
    }
    // The item goes back while the paper is still in the hand, so not into the hand of one that
    // breaks now.
    super::give_back(host, player, given);
    match worn {
        Some(worn) if set_held(host, player, hand, worn.clone()) => worn,
        _ => Some(paper),
    }
}

/// A polish finished ([`finish`]).
pub(crate) struct Finished {
    /// The worn paper, none when it broke.
    pub paper: Option<ItemStack>,
    /// What was polished, and what it became.
    pub item: ItemStack,
    pub result: ItemStack,
}

/// `SandPaperItem.finishUsingItem` on `paper` holding an item, worn by one if it `wears`; None for
/// any other stack.
pub(crate) fn finish(
    host: &dyn crate::platform::Host,
    paper: &ItemStack,
    wears: bool,
) -> Option<Finished> {
    if !IDS.contains(&paper.item().name(host).as_str()) {
        return None;
    }
    let item = polishing(host, paper)?;
    let mut paper = paper.clone();
    set_custom(&mut paper, &[(POLISHING, None)]);
    // `hurtAndBreak(1)`: eight uses.
    let damage = paper.damage() + 1;
    let paper = if !wears {
        Some(paper)
    } else if damage < 8 {
        paper.set_damage(damage);
        Some(paper)
    } else {
        None
    };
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
    if !super::creative(&*lv.host, player) {
        let mut paper = event.stack.clone();
        let damage = paper.damage() + 1;
        let paper = if damage >= 8 {
            None
        } else {
            paper.set_damage(damage);
            Some(paper)
        };
        if !set_held(lv.host, player, event.hand, paper) {
            return Some(InteractionResult::Fail);
        }
    }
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
