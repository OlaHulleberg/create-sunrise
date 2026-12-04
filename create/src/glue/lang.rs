//! The port's own translation entries. Create's lang files come from the player's jar, but a
//! message the port adds has no key there; it is set with `ClientHost::set_translations`.

use crate::platform::{ClientHost, Text};
use std::sync::atomic::{AtomicBool, Ordering};

/// A ride refused because a dedicated server would kick the rider.
pub(crate) const NEEDS_FLIGHT: &str = "create.chain_riding.needs_flight";

static SET: AtomicBool = AtomicBool::new(false);

/// Sets the port's own English entries, once. The game applies them again after each reload.
pub(crate) fn install(host: &dyn ClientHost) {
    if SET.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = host.set_translations(
        "en_us",
        vec![(
            NEEDS_FLIGHT.to_owned(),
            "Chain riding needs flight on a dedicated server".to_owned(),
        )],
    );
}

pub(crate) fn needs_flight() -> Text {
    Text::translate(NEEDS_FLIGHT, Vec::new())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_refusal_key_is_namespaced() {
        assert!(super::NEEDS_FLIGHT.starts_with("create."));
    }
}
