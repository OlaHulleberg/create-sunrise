//! Hiding as a box in a whole set of cardboard armour (`content/equipment/armor`:
//! `CardboardArmorHandler`, `CardboardArmorHandlerClient`).

/// The four pieces, head first.
pub const PIECES: [&str; 4] = [
    "create:cardboard_helmet",
    "create:cardboard_chestplate",
    "create:cardboard_leggings",
    "create:cardboard_boots",
];

/// `CardboardArmorHandler.testForStealth`: `worn` tells whether the piece counted from the head is
/// in its slot.
pub fn hides(crouching: bool, flying: bool, worn: impl FnMut(usize) -> bool) -> bool {
    crouching && !flying && (0..PIECES.len()).all(worn)
}

/// `playerHitboxChangesWhenHidingAsBox`: width, height and eye height at `scale`.
pub fn size(scale: f32) -> [f32; 3] {
    [0.6 * scale, 0.8 * scale, 0.6 * scale]
}

/// `mobsMayLoseTargetWhenItIsWearingCardboard` looks at a mob every so many of its ticks.
pub const LOOKED_AT_EVERY: i32 = 16;

/// A mob that lost someone hiding while its revenge goal runs, whose `stop` Create calls and the
/// game's API can't. The goal asks for the same target again each tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost {
    /// Who it lost, by entity id.
    pub who: u32,
    /// `NeutralMob`: it has no quarrel left once it calmed down.
    pub calmed: bool,
}

/// `TargetingConditions.test`: the distance a target is seen from however hidden it is.
pub const SEEN_WITHIN: f64 = 2.0;

impl Lost {
    /// Whether the mob may turn on `target`, `distance` away, who hides or not.
    pub fn may_target(self, target: u32, hides: bool, distance: f64) -> bool {
        target != self.who || (!self.calmed && (!hides || distance <= SEEN_WITHIN))
    }
}

/// How far a hiding player's box hops as they move: `render_time` in ticks, `moved` in the last one.
pub fn hop(render_time: f64, moved: f64, scale: f32) -> f32 {
    let wave = ((render_time % 256.0) / 2.0).cos().abs() as f32;
    (wave * 0.125 * scale).min(moved as f32 * 5.0)
}

/// `BOXES_PLAYERS_ARE_HIDING_AS`: the box each player hides as, kept until they have not hidden for
/// so many ticks.
#[derive(Debug, Default)]
pub struct Boxes(Vec<(u32, usize, u8)>);

const BOX_KEPT: u8 = 20;

impl Boxes {
    /// The box `player` hides as, one of `of`; `roll` picks it when they start.
    pub fn of(&mut self, player: u32, of: usize, roll: impl FnOnce() -> usize) -> usize {
        if let Some(e) = self.0.iter_mut().find(|e| e.0 == player) {
            e.2 = 0;
            return e.1;
        }
        let picked = roll() % of.max(1);
        self.0.push((player, picked, 0));
        picked
    }

    /// A client tick: whoever still `hides` keeps theirs, drawn or not.
    pub fn tick(&mut self, mut hides: impl FnMut(u32) -> bool) {
        self.0.retain_mut(|e| {
            e.2 = if hides(e.0) { 0 } else { e.2 + 1 };
            e.2 <= BOX_KEPT
        });
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_takes_the_whole_set_a_crouch_and_the_ground() {
        let set = |_: usize| true;
        assert!(hides(true, false, set));
        assert!(!hides(false, false, set));
        assert!(!hides(true, true, set));
        for missing in 0..4 {
            assert!(!hides(true, false, |i| i != missing));
        }
    }

    #[test]
    fn a_box_is_lower_than_a_block() {
        assert_eq!(size(1.0), [0.6, 0.8, 0.6]);
        assert_eq!(size(2.0), [1.2, 1.6, 1.2]);
    }

    #[test]
    fn a_mob_that_lost_you_finds_you_beside_it_or_once_you_stand_up() {
        let zombie = Lost {
            who: 7,
            calmed: false,
        };
        assert!(!zombie.may_target(7, true, 5.0));
        assert!(zombie.may_target(7, true, 1.5));
        assert!(zombie.may_target(7, false, 5.0));
        assert!(zombie.may_target(8, true, 5.0));
    }

    #[test]
    fn a_neutral_mob_that_lost_you_has_forgotten_its_anger() {
        let wolf = Lost {
            who: 7,
            calmed: true,
        };
        assert!(!wolf.may_target(7, true, 1.0));
        assert!(!wolf.may_target(7, false, 5.0));
        assert!(wolf.may_target(8, false, 5.0));
    }

    #[test]
    fn a_box_hops_only_as_far_as_it_moves() {
        assert_eq!(hop(0.0, 0.0, 1.0), 0.0);
        assert!((hop(0.0, 0.01, 1.0) - 0.05).abs() < 1e-6);
        assert_eq!(hop(0.0, 1.0, 1.0), 0.125);
        assert_eq!(hop(0.0, 1.0, 2.0), 0.25);
    }

    #[test]
    fn a_player_keeps_their_box_until_they_have_long_not_hidden() {
        let mut boxes = Boxes::default();
        assert_eq!(boxes.of(1, 4, || 6), 2);
        for _ in 0..50 {
            boxes.tick(|_| true);
        }
        for _ in 0..20 {
            boxes.tick(|_| false);
        }
        assert_eq!(boxes.of(1, 4, || 3), 2);
        for _ in 0..21 {
            boxes.tick(|_| false);
        }
        assert_eq!(boxes.of(1, 4, || 3), 3);
    }
}
