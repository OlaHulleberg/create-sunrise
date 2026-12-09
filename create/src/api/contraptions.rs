//! Create's contraptions, for other mods.

use crate::platform::Registrar;

/// Why [`controlled`] refused an item.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ControlledError {
    /// The item id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:copper_drill`.
    InvalidId { item: String },
}

/// Lets contraption controls take `item` as their filter, as an addon does in Java by adding its
/// item to `#create:contraption_controlled` (`ContraptionControlsBlockEntity`'s filter,
/// `AllItemTags.CONTRAPTION_CONTROLLED::matches`), which a mod can't do in Sunrise: it can't add
/// to another namespace's tags. Call it from `Hooks::register`, once per item; a second call
/// changes nothing.
///
/// The controls turn off an actor whose block's own item matches their filter
/// (`MovementBehaviour.canBeDisabledVia`), so a block acting as Create's drill
/// ([`acts_as`](super::blocks::acts_as)) usually opts its own item in. The filter item needn't be
/// an actor's, and `acts_as` doesn't opt anything in by itself.
///
/// The item is not in the tag itself: datapacks, other mods' tag queries and recipe viewers
/// don't see it there.
///
/// From a mod's `register`: `create::api::contraptions::controlled(r, "mymod:copper_drill")?`.
pub fn controlled(r: &mut dyn Registrar, item: &str) -> Result<(), ControlledError> {
    // Registration only: the list is the game's, built anew as its mods register.
    let _ = r;
    if !super::is_id(item) {
        return Err(ControlledError::InvalidId {
            item: item.to_owned(),
        });
    }
    crate::glue::contraptions::actors::add_controlled(item);
    Ok(())
}
