//! Which style and size a click gives a bogey (`AbstractBogeyBlock.getNextStyle` and `useItemOn`,
//! `BogeyStyle.getNextBlock`).

use super::BogeySize;

/// `AllBogeyStyles.STANDARD` and `STANDARD_CYCLE_GROUP`: Create's own style and the group it is
/// cycled in have one id.
pub const STANDARD_STYLE: &str = "create:standard";

/// The ticks a wrench waits after it looked for a bogey's next style (`useItemOn`).
pub const STYLE_COOLDOWN: i32 = 20;

/// The style after `current` in `group`, round to its first again (`Iterate.cycleValue`); its first
/// when `current` isn't in it, None when it is empty.
pub fn next_style<'a>(group: &[&'a str], current: &str) -> Option<&'a str> {
    let next = (group.iter())
        .position(|id| *id == current)
        .map_or(0, |i| (i + 1) % group.len());
    group.get(next).copied()
}

/// The size a bogey of `size` takes in a style that has the sizes `has` says: its own when it can,
/// else the next one it has (`useItemOn`). None for a style without a size.
pub fn size_in_style(size: BogeySize, has: impl Fn(BogeySize) -> bool) -> Option<BogeySize> {
    [size, size.next()].into_iter().find(|s| has(*s))
}

/// The size after `size` in a style that has the sizes `has` says, else `size` itself
/// (`BogeyStyle.getNextBlock`).
pub fn next_size(size: BogeySize, has: impl Fn(BogeySize) -> bool) -> BogeySize {
    Some(size.next()).filter(|s| has(*s)).unwrap_or(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use BogeySize::{Large, Small};

    #[test]
    fn a_group_is_cycled_in_order_and_round() {
        let group = ["a", "b", "c"];
        assert_eq!(next_style(&group, "a"), Some("b"));
        assert_eq!(next_style(&group, "c"), Some("a"));
        assert_eq!(next_style(&group, "gone"), Some("a"));
        assert_eq!(next_style(&["a"], "a"), Some("a"));
        assert_eq!(next_style(&[], "a"), None);
    }

    #[test]
    fn a_style_keeps_a_bogey_s_size_when_it_has_it() {
        for size in [Small, Large] {
            assert_eq!(size_in_style(size, |_| true), Some(size));
            assert_eq!(size_in_style(size, |s| s == Large), Some(Large));
            assert_eq!(size_in_style(size, |s| s == Small), Some(Small));
            assert_eq!(size_in_style(size, |_| false), None);
        }
    }

    #[test]
    fn a_click_takes_the_other_size_only_when_the_style_has_it() {
        assert_eq!(next_size(Small, |_| true), Large);
        assert_eq!(next_size(Large, |_| true), Small);
        assert_eq!(next_size(Small, |s| s == Small), Small);
        assert_eq!(next_size(Large, |s| s == Large), Large);
    }
}
