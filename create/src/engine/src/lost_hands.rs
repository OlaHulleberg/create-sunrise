//! What the hands of riding deployers lost in worlds of up to 6.0.11-0.2.6. An arm's named, worn
//! or brewed item was lost there the moment its deployer acted while riding, never used, and only
//! the copy the structure took along still names it. From 6.0.11-0.2.7 on such an item is really
//! used up, which leaves the same copy and the same empty hand, so only the version the world was
//! saved by tells them apart.

/// The last version that lost them, and the last that didn't mark what it saved.
const LOST: [u32; 3] = [0, 2, 6];
const UNMARKED: [u32; 3] = [0, 2, 7];

/// The port's own part of a version (`6.0.11-0.2.6`).
fn port_version(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split_once('-')?.1.split('.');
    let mut next = || parts.next()?.parse().ok();
    let version = [next()?, next()?, next()?];
    parts.next().is_none().then_some(version)
}

/// Whether what a world's structures carry without a mark was saved by a version that lost such
/// hands. `kept` is what was answered when this world was last open in a version that marks, and
/// `saved_by` the version it was saved by when that isn't this one. A world that went back to a
/// version without marks could hold hands used up in between, so it is never one.
pub fn world_lost_hands(kept: Option<bool>, saved_by: Option<&str>) -> bool {
    let saved_by = saved_by.map(port_version);
    match (kept, saved_by) {
        (Some(kept), None) => kept,
        (Some(kept), Some(v)) => kept && v.is_some_and(|v| v > UNMARKED),
        (None, v) => v.flatten().is_some_and(|v| v <= LOST),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_world_that_was_never_in_a_version_that_uses_them_up_lost_hands() {
        for v in ["6.0.11-0.2.0", "6.0.11-0.2.6", "6.0.10-0.1.9"] {
            assert!(world_lost_hands(None, Some(v)), "{v}");
        }
        for v in [
            "6.0.11-0.2.7",
            "6.0.11-0.3.0",
            "6.0.11",
            "",
            "x-0.2",
            "x-0.2.6.1",
        ] {
            assert!(!world_lost_hands(None, Some(v)), "{v}");
        }
        assert!(
            !world_lost_hands(None, None),
            "a new world, or this version's"
        );
        // Open again, and in a later version.
        assert!(world_lost_hands(Some(true), None));
        assert!(world_lost_hands(Some(true), Some("6.0.11-0.2.8")));
        // Back in an older one meanwhile.
        for v in ["6.0.11-0.2.6", "6.0.11-0.2.7", ""] {
            assert!(!world_lost_hands(Some(true), Some(v)), "{v}");
            assert!(!world_lost_hands(Some(false), Some(v)), "{v}");
        }
        assert!(!world_lost_hands(Some(false), None));
        assert!(!world_lost_hands(Some(false), Some("6.0.11-0.2.8")));
    }
}
