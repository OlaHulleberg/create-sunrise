//! What `AllCreativeModeTabs.RegistrateDisplayItemsGenerator` makes of the items in Create's own
//! tab as the game runs. What it leaves out is left out of the declared tab
//! (`tools/create-data/src/tabs.rs`).

/// The tab of Create's machines and items.
pub const TAB: &str = "create:base";

/// The tanks the tab hands out full (`makeStackFunc`).
pub const FULL_TANKS: [&str; 2] = ["create:copper_backtank", "create:netherite_backtank"];

/// The metals whose crushed ore shows only where another mod has their ore
/// (`TagDependentIngredientItem.shouldHide`), as they follow the crushed zinc.
const COMPAT_METALS: [&str; 9] = [
    "osmium",
    "platinum",
    "silver",
    "tin",
    "lead",
    "quicksilver",
    "aluminum",
    "uranium",
    "nickel",
];

/// The crushed ores that show, in order. `has_items` tells whether an item tag has any.
pub fn crushed_ores(has_items: impl Fn(&str) -> bool) -> Vec<String> {
    COMPAT_METALS
        .iter()
        .filter(|metal| has_items(&format!("c:ores/{metal}")))
        .map(|metal| format!("create:crushed_raw_{metal}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crushed_ore_shows_where_its_metal_is_mined() {
        assert!(crushed_ores(|_| false).is_empty());
        let mined = |tag: &str| ["c:ores/lead", "c:ores/tin"].contains(&tag);
        assert_eq!(
            crushed_ores(mined),
            ["create:crushed_raw_tin", "create:crushed_raw_lead"]
        );
    }
}
