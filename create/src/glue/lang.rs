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

/// A minecart's structure of Create for Java that can't be read, which its item keeps.
pub(crate) const CART_OF_JAVA: &str = "create.contraption.minecart_contraption_of_java";

/// One that was read but for blocks this game doesn't have.
pub(crate) const MISSING_OF_JAVA: &str = "create.contraption.minecart_contraption_missing_blocks";

/// A settings file that can't be written.
pub(crate) const SETTINGS_NOT_SAVED: &str = "create.settings.not_saved";

/// Catnip's English for its settings' screens (MIT), which is in its own jar, not in Create's.
const CATNIP: &[(&str, &str)] = &[
    ("catnip.ui.client_config_button_label", "Client Config"),
    ("catnip.ui.server_config_button_label", "Server Config"),
    (
        "catnip.ui.server_config_unavailable",
        "Stored individually per World",
    ),
    (
        "catnip.ui.server_config_unavailable_tooltip",
        "Gameplay settings can only be accessed from the in-game menu after joining a World or Server",
    ),
    ("catnip.ui.server_config_locked", "Locked"),
    (
        "catnip.ui.server_config_locked_tooltip",
        "You do not have enough permissions to edit the server config; you can still look at the current values here though",
    ),
    ("catnip.ui.server_config_unlocked", "Unlocked"),
    (
        "catnip.ui.server_config_unlocked_tooltip",
        "You have enough permissions to edit the server config; changes you make here will be synced with the server when you save them",
    ),
    ("catnip.ui.go_back_button", "Go Back"),
    ("catnip.ui.reset_all_button", "Reset All"),
    (
        "catnip.ui.reset_all_button_tooltip",
        "Click here to reset all settings to their default value",
    ),
    ("catnip.ui.save_changes_button", "Save Changes"),
    (
        "catnip.ui.save_changes_button_tooltip",
        "Click here to save your current changes",
    ),
    ("catnip.ui.discard_changes_button", "Discard Changes"),
    (
        "catnip.ui.discard_changes_button_tooltip",
        "Click here to discard all the changes you made",
    ),
    (
        "catnip.ui.resetting_changes_message",
        "Resetting all settings of the %s config. Are you sure?",
    ),
    (
        "catnip.ui.saving_changes_message",
        "Saving %1$s changed %2$s",
    ),
    (
        "catnip.ui.discarding_changes_message",
        "Discarding %1$s unsaved %2$s",
    ),
    (
        "catnip.ui.leaving_with_changes_message",
        "Leaving with %1$s unsaved %2$s for this config",
    ),
    ("catnip.ui.changed_values_singular", "value"),
    ("catnip.ui.changed_values_plural", "values"),
    ("catnip.ui.value_changes_singular", "change"),
    ("catnip.ui.value_changes_plural", "changes"),
    ("catnip.ui.save_label", "Save"),
    ("catnip.ui.confirm_label", "Confirm"),
    ("catnip.ui.dont_save_label", "Don't Save"),
    ("catnip.ui.cancel_label", "Cancel"),
    (
        "catnip.ui.other_mods_config_title",
        "Access Configs for Mod:",
    ),
    ("catnip.ui.search_hint", "Ctrl + F to Search..."),
];

static SET: AtomicBool = AtomicBool::new(false);

/// Sets the port's own English entries, once. The game applies them again after each reload.
pub(crate) fn install(host: &dyn ClientHost) {
    if SET.swap(true, Ordering::Relaxed) {
        return;
    }
    for (lang, texts) in texts() {
        let _ = host.set_translations(lang, texts);
    }
}

/// The port's texts by language, each language once: setting one again takes its earlier texts away.
fn texts() -> Vec<(&'static str, Vec<(String, String)>)> {
    let catnip = CATNIP
        .iter()
        .map(|(key, text)| ((*key).to_owned(), (*text).to_owned()));
    let own = vec![
            (
                SETTINGS_NOT_SAVED.to_owned(),
                "The settings can't be saved: %s".to_owned(),
            ),
            (
                CART_OF_JAVA.to_owned(),
                "Saved by Create for Java: this structure can't be read".to_owned(),
            ),
            (
                MISSING_OF_JAVA.to_owned(),
                "Blocks not in this game: %s. They were left out, and the items in them dropped"
                    .to_owned(),
            ),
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
    ];
    let mut all = super::ponder::texts();
    let english = all.iter_mut().find(|(lang, _)| *lang == "en_us");
    if let Some((_, texts)) = english {
        texts.extend(own.into_iter().chain(catnip));
    }
    all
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
    fn a_language_s_texts_are_set_once() {
        let all = super::texts();
        let mut langs: Vec<_> = all.iter().map(|(lang, _)| *lang).collect();
        langs.sort_unstable();
        langs.dedup();
        assert_eq!(langs.len(), all.len());
        let (_, english) = all.iter().find(|(lang, _)| *lang == "en_us").unwrap();
        for key in [
            super::NEEDS_FLIGHT,
            "catnip.ui.go_back_button",
            "ponder.ui.subject",
        ] {
            assert!(english.iter().any(|(k, _)| k == key), "{key}");
        }
    }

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
            super::CART_OF_JAVA,
            super::MISSING_OF_JAVA,
            super::SETTINGS_NOT_SAVED,
        ] {
            assert!(key.starts_with("create."), "{key}");
        }
    }
}
