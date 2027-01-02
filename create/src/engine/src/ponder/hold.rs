//! Holding a key over an item to ponder about it (`PonderTooltipHandler`).

use super::Lerp;
use crate::gauge::mix_colors;

/// The tooltip's border as the bar fills.
const BORDER: [u32; 3] = [0xFF50_00FF, 0xFF55_55FF, 0xFFFF_FFFF];

#[derive(Default)]
pub struct Hold {
    tracked: Option<String>,
    /// A tick went by since a tooltip was last asked for.
    due: bool,
    progress: Lerp<f32>,
}

impl Hold {
    pub fn tick(&mut self) {
        self.due = true;
    }

    /// The tooltip of `item` is asked for, which has scenes or not. Whether its scenes open now.
    pub fn over(&mut self, item: &str, has_scenes: bool, held: impl FnOnce() -> bool) -> bool {
        if has_scenes && self.tracked.as_deref() != Some(item) {
            self.progress = Lerp::still(0.0);
            self.tracked = Some(item.to_owned());
        }
        if !std::mem::take(&mut self.due) {
            return false;
        }
        if !has_scenes {
            self.tracked = None;
            self.progress = Lerp::still(0.0);
            return false;
        }
        let value = self.progress.now;
        if !held() {
            self.progress.set((value - 0.05).max(0.0));
        } else if value >= 1.0 {
            self.progress = Lerp::still(0.0);
            return true;
        } else {
            self.progress.set((value + value.max(0.25) * 0.25).min(1.0));
        }
        false
    }

    /// How much of the bar is full.
    pub fn shown(&self, partial: f32) -> f32 {
        (self.progress.at(partial) * 8.0 / 7.0).min(1.0)
    }

    pub fn begun(&self) -> bool {
        self.progress.now != 0.0
    }

    /// The colour of the border of `item`'s tooltip, where it isn't the usual one.
    pub fn border(&self, item: &str, partial: f32) -> Option<u32> {
        if !self.begun() || self.tracked.as_deref() != Some(item) {
            return None;
        }
        let full = self.shown(partial) * 2.0;
        Some(match full < 1.0 {
            true => mix_colors(BORDER[0], BORDER[1], full),
            false => mix_colors(BORDER[1], BORDER[2], full - 1.0),
        })
    }
}

/// The bar's strokes, full and empty, for a tip so wide.
pub fn strokes(progress: f32, tip: i32, stroke: i32) -> [usize; 2] {
    let all = (tip / stroke.max(1)).max(0) as usize;
    let full = ((progress * all as f32) as usize).min(all);
    [full, all - full]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(h: &mut Hold, item: &str, held: bool) -> bool {
        h.tick();
        h.over(item, true, || held)
    }

    #[test]
    fn a_key_held_opens_the_scenes() {
        let mut h = Hold::default();
        let ticks = (1..).find(|_| hold(&mut h, "a", true));
        assert_eq!(ticks, Some(12));
        assert_eq!(h.shown(1.0), 0.0);
    }

    #[test]
    fn many_tooltips_in_a_tick_count_once() {
        let mut h = Hold::default();
        hold(&mut h, "a", true);
        (0..50).for_each(|_| assert!(!h.over("a", true, || true)));
        assert_eq!(h.shown(1.0), 0.0625 * 8.0 / 7.0);
    }

    #[test]
    fn let_go_it_runs_back_and_another_item_begins_anew() {
        let mut h = Hold::default();
        (0..5).for_each(|_| _ = hold(&mut h, "a", true));
        let full = h.shown(1.0);
        hold(&mut h, "a", false);
        assert!(h.shown(1.0) < full && h.shown(1.0) > 0.0 && h.shown(0.0) == full);
        h.over("b", true, || true);
        assert_eq!(h.shown(1.0), 0.0);
        hold(&mut h, "b", true);
        h.tick();
        assert!(!h.over("stone", false, || true));
        assert_eq!(h.shown(1.0), 0.0);
    }

    #[test]
    fn the_border_goes_white_as_the_bar_fills() {
        let mut h = Hold::default();
        assert_eq!(h.border("a", 1.0), None);
        hold(&mut h, "a", true);
        assert_eq!(
            (h.border("a", 0.0), h.border("b", 0.0)),
            (Some(BORDER[0]), None)
        );
        (0..10).for_each(|_| _ = hold(&mut h, "a", true));
        assert_eq!(h.border("a", 1.0), Some(BORDER[2]));
    }

    #[test]
    fn the_bar_is_as_wide_as_the_tip() {
        assert_eq!(strokes(0.0, 101, 2), [0, 50]);
        assert_eq!(strokes(0.5, 101, 2), [25, 25]);
        assert_eq!(strokes(1.0, 101, 2), [50, 0]);
    }
}
