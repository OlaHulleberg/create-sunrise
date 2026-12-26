//! The port's own translation entries. Create's lang files come from the player's jar, but a
//! message the port adds has no key there; it is set with `ClientHost::set_translations`.

use crate::platform::{ClientHost, Text};
use create_engine::language::{Language, NumberFormat, fill};
use create_engine::tank::Fluid;
use std::sync::atomic::{AtomicBool, Ordering};

/// A ride refused because a dedicated server would kick the rider.
pub(crate) const NEEDS_FLIGHT: &str = "create.chain_riding.needs_flight";
/// A schedule instruction or condition with no known definition.
pub(crate) const SCHEDULE_UNKNOWN_PART: &str = "create.schedule.unknown_part";
/// Why an unknown schedule part cannot be edited.
pub(crate) const SCHEDULE_UNKNOWN_PART_REASON: &str = "create.schedule.unknown_part_reason";
/// Removing an entry that holds unknown data.
pub(crate) const SCHEDULE_REMOVE_UNKNOWN_ENTRY: &str = "create.schedule.remove_unknown_entry";
/// Removing a condition that holds unknown data.
pub(crate) const SCHEDULE_REMOVE_UNKNOWN_CONDITION: &str =
    "create.schedule.remove_unknown_condition";
/// Refusing to duplicate an entry that holds unknown data.
pub(crate) const SCHEDULE_DUPLICATE_UNKNOWN: &str = "create.schedule.duplicate_unknown";
/// A paused schedule whose current entry cannot run.
pub(crate) const SCHEDULE_CANNOT_RUN: &str = "create.schedule.cannot_run";

/// The same, of a station's: taken off the train, it stays with the station.
pub(crate) const SCHEDULE_CANNOT_RUN_AUTO: &str = "create.schedule.cannot_run_auto";
/// A schedule edit refused for what it does to unknown data.
pub(crate) const SCHEDULE_NOT_CHANGED: &str = "create.schedule.not_changed";

/// A change refused because the server has no whole item for the cut one a client named
/// (`names::whole`).
pub(crate) const UNKNOWN_ITEM: &str = "create.gui.unknown_item";

/// A package that no inventory can hold (`packages::entity::too_big`).
pub(crate) const PACKAGE_TOO_BIG: &str = "create.gui.package_too_big";

/// A train that went back into the world, as the railway's file can't be written.
pub(crate) const NOT_SAVED: &str = "create.train_assembly.not_saved";

static SET: AtomicBool = AtomicBool::new(false);

/// Sets the port's own English entries, once. The game applies them again after each reload.
pub(crate) fn install(host: &dyn ClientHost) {
    if SET.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = host.set_translations(
        "en_us",
        vec![
            (
                NEEDS_FLIGHT.to_owned(),
                "Chain riding needs flight on a dedicated server".to_owned(),
            ),
            (SCHEDULE_UNKNOWN_PART.to_owned(), "(unknown)".to_owned()),
            (
                SCHEDULE_UNKNOWN_PART_REASON.to_owned(),
                "Unknown or missing definition (read-only)".to_owned(),
            ),
            (
                SCHEDULE_REMOVE_UNKNOWN_ENTRY.to_owned(),
                "Remove Action (discards unknown data)".to_owned(),
            ),
            (
                SCHEDULE_REMOVE_UNKNOWN_CONDITION.to_owned(),
                "Remove Condition (discards unknown data)".to_owned(),
            ),
            (
                SCHEDULE_DUPLICATE_UNKNOWN.to_owned(),
                "Contains unknown schedule data (cannot duplicate)".to_owned(),
            ),
            (
                SCHEDULE_CANNOT_RUN.to_owned(),
                "Schedule cannot run: unknown schedule data".to_owned(),
            ),
            (
                SCHEDULE_CANNOT_RUN_AUTO.to_owned(),
                "Schedule cannot run: unknown schedule data. Removed from the train, the station keeps it"
                    .to_owned(),
            ),
            (
                SCHEDULE_NOT_CHANGED.to_owned(),
                "Schedule not changed: the edit would have changed unknown schedule data".to_owned(),
            ),
            (
                PACKAGE_TOO_BIG.to_owned(),
                "This package holds too much data to be carried. Break it, or unpack it with a Packager"
                    .to_owned(),
            ),
            (
                UNKNOWN_ITEM.to_owned(),
                "Not changed: the server no longer knows one of the items. Choose it again"
                    .to_owned(),
            ),
            (
                NOT_SAVED.to_owned(),
                "The game can't save the train. Is the disk full? The log says more".to_owned(),
            ),
        ],
    );
}

pub(crate) fn needs_flight() -> Text {
    Text::translate(NEEDS_FLIGHT, Vec::new())
}

/// The language a client shows.
pub(crate) struct Shown<'a>(pub(crate) &'a dyn ClientHost);

impl Language for Shown<'_> {
    fn text(&self, key: &str) -> String {
        translated(self.0, &format!("create.{key}"))
    }

    fn number(&self, v: f64) -> String {
        let language = self.0.client_session().client_language();
        NumberFormat::of(language.as_deref().unwrap_or("en_us")).format(v)
    }

    /// A potion's name is its bottle's (`PotionFluidType.getDescriptionId`).
    fn fluid(&self, fluid: Fluid) -> String {
        match fluid {
            Fluid::Potion(p) => translated(self.0, &p.name_key()),
            f => self.0.fluid_name(f.id()),
        }
    }
}

/// The text of `key`; the key itself without one, as the game shows it.
pub(crate) fn translated(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// [`translated`] with its arguments put in.
pub(crate) fn translated_with(host: &dyn ClientHost, key: &str, args: &[&str]) -> String {
    fill(translated(host, key), args)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_port_keys_are_namespaced() {
        for key in [
            super::NEEDS_FLIGHT,
            super::SCHEDULE_UNKNOWN_PART,
            super::SCHEDULE_UNKNOWN_PART_REASON,
            super::SCHEDULE_REMOVE_UNKNOWN_ENTRY,
            super::SCHEDULE_REMOVE_UNKNOWN_CONDITION,
            super::SCHEDULE_DUPLICATE_UNKNOWN,
            super::SCHEDULE_CANNOT_RUN,
            super::SCHEDULE_CANNOT_RUN_AUTO,
            super::SCHEDULE_NOT_CHANGED,
            super::NOT_SAVED,
        ] {
            assert!(key.starts_with("create."), "{key}");
        }
    }
}
