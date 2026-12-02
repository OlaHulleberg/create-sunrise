//! Postboxes' `open` (`PostboxBlockEntity.onOpenChange`, `AnimatedContainerBehaviour`): open
//! while at least one player has its menu open, with a barrel's sounds. What goes in a postbox
//! (packages, its address, trains calling at it) belongs to the package subsystem, not here.

/// `AnimatedContainerBehaviour.startOpen` and `stopOpen`: the `open` a postbox is set to when
/// the players with its menu open go from `previous` to `viewers`, or `None` when it stays as it
/// is (`openChanged` is told only of the first viewer and of the last one leaving).
pub fn open_change(viewers: u32, previous: u32) -> Option<bool> {
    match (previous, viewers) {
        (0, 1..) => Some(true),
        (1.., 0) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_postbox_opens_with_its_first_viewer_and_shuts_with_its_last() {
        assert_eq!(open_change(1, 0), Some(true), "the first menu opens it");
        assert_eq!(open_change(2, 1), None, "a second's doesn't again");
        assert_eq!(open_change(1, 2), None, "one of two closing leaves it open");
        assert_eq!(open_change(0, 1), Some(false), "the last menu closes it");
        assert_eq!(open_change(0, 0), None, "a recheck of a shut one");
        assert_eq!(open_change(3, 3), None, "a recheck of an open one");
    }
}
