//! Engineers' goggles checks (`GogglesItem.addIsWearingPredicate`, `GogglesItem.isWearingGoggles`),
//! custom goggle tooltip lines (`IHaveGoggleInformation.addToGoggleTooltip`), un-gated hovering
//! tooltip lines (`IHaveHoveringInformation.addToTooltip`), and custom overlay icons
//! (`IHaveCustomOverlayIcon.getIcon`) for addon blocks.
//!
//! Call [`add_is_wearing_predicate`], [`add_wearing_item`], [`register_goggle_tooltip`],
//! [`register_hovering_tooltip`], and [`register_overlay_icon`] during mod registration
//! (`Hooks::register`) on the client (or on both sides).

use crate::platform::{
    BlockState, ClientHost, Compound, EquipmentSlot, Host, ItemKey, ItemStack, LevelRef, PlayerRef,
    Text,
};

/// Why registering a wearable goggles item, goggle tooltip, hovering tooltip or overlay icon
/// failed.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GogglesError {
    /// The id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in its
    /// path), as `mymod:brass_goggles`.
    InvalidId { id: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
}

impl std::fmt::Display for GogglesError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { block } => write!(
                f,
                "`{block}` is in a namespace another mod can't register goggle overlay data in"
            ),
        }
    }
}

impl std::error::Error for GogglesError {}

/// What a wearing-goggles predicate inspects for a player (`GogglesItem.addIsWearingPredicate`).
#[non_exhaustive]
pub struct WearingQuery<'a> {
    host: &'a dyn Host,
    player: PlayerRef,
}

impl<'a> WearingQuery<'a> {
    pub(crate) fn new(host: &'a dyn Host, player: PlayerRef) -> Self {
        Self { host, player }
    }

    /// The host, to inspect the player's equipment, hands, inventory, or item components.
    pub fn host(&self) -> &'a dyn Host {
        self.host
    }

    /// The player being checked.
    pub fn player(&self) -> PlayerRef {
        self.player
    }

    /// The item stack worn in the player's head armour slot, if any.
    pub fn head(&self) -> Option<ItemStack> {
        self.host
            .living(self.player.entity())?
            .with_equipment(self.host, EquipmentSlot::Head, |stack| stack.project())
            .flatten()
    }
}

/// A predicate asking whether a player counts as wearing engineers' goggles
/// (`GogglesItem.addIsWearingPredicate`).
pub type WearingPredicateFn = fn(&WearingQuery<'_>) -> bool;

/// Adds a predicate checked by [`is_wearing_goggles`] (`GogglesItem.addIsWearingPredicate`):
/// Create's goggle overlay, item kinetic stats, and rotation indicator sparks treat the player as
/// wearing goggles whenever `predicate` returns `true` (after Create's own `create:goggles`
/// head-slot check and any items added with [`add_wearing_item`]).
///
/// Registering the same function pointer again changes nothing. Re-entrant calls to
/// [`is_wearing_goggles`] from inside a predicate return `false` to prevent recursion.
pub fn add_is_wearing_predicate(predicate: WearingPredicateFn) {
    crate::glue::goggles::add_wearing_predicate(predicate);
}

/// Lets `item` (`mymod:brass_goggles`) worn in the head armour slot count as engineers' goggles
/// (`GogglesItem.addIsWearingPredicate` for a wearable head item).
///
/// Any valid namespaced item id is accepted; a second call for the same id changes nothing.
pub fn add_wearing_item(item: &str) -> Result<(), GogglesError> {
    if !super::is_id(item) {
        return Err(GogglesError::InvalidId {
            id: item.to_owned(),
        });
    }
    crate::glue::goggles::add_wearing_item(item);
    Ok(())
}

/// Whether `player` counts as wearing engineers' goggles (`GogglesItem.isWearingGoggles`):
/// true when `create:goggles` or an item from [`add_wearing_item`] is in the head armour slot, or
/// any predicate from [`add_is_wearing_predicate`] returns `true`.
pub fn is_wearing_goggles(host: &dyn Host, player: PlayerRef) -> bool {
    crate::glue::goggles::is_wearing_goggles(host, player)
}

/// What a block's goggle or hovering tooltip or overlay icon callback is asked on the client
/// (`IHaveGoggleInformation.addToGoggleTooltip`, `IHaveHoveringInformation.addToTooltip`,
/// `IHaveCustomOverlayIcon.getIcon`).
#[non_exhaustive]
pub struct TooltipQuery<'a> {
    host: &'a dyn ClientHost,
    level: LevelRef,
    pos: [i32; 3],
    pub state: BlockState,
    /// The state's properties, as `("facing", "north")`.
    pub properties: &'a [(&'a str, &'a str)],
    /// The block entity's client data (synced update tag), or empty when the block has no block
    /// entity.
    pub data: &'a Compound,
    /// Whether the local player is sneaking (`isPlayerSneaking`).
    pub sneaking: bool,
}

impl<'a> TooltipQuery<'a> {
    pub(crate) fn new(
        host: &'a dyn ClientHost,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
        data: &'a Compound,
        sneaking: bool,
    ) -> Self {
        Self {
            host,
            level,
            pos,
            state,
            properties,
            data,
            sneaking,
        }
    }

    /// The client host.
    pub fn host(&self) -> &'a dyn ClientHost {
        self.host
    }

    /// The client level containing the block.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The value of property `name` (`"north"` for `facing`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// Appends goggle tooltip lines for the block under the crosshair and returns `true` when lines
/// should be shown (`IHaveGoggleInformation.addToGoggleTooltip`); also the callback shape for
/// hovering tooltips (`IHaveHoveringInformation.addToTooltip`).
pub type GoggleTooltipFn = fn(&TooltipQuery<'_>, &mut Vec<Text>) -> bool;

/// Registers custom goggle tooltip lines for `block` (`mymod:capacitor`), shown when a player
/// wearing goggles looks at it (`IHaveGoggleInformation.addToGoggleTooltip`).
///
/// Works for plain addon blocks (with or without a block entity), kinetic parts registered with
/// [`kinetics::register_part`](super::kinetics::register_part), and blocks registered with
/// [`blocks::acts_as`](super::blocks::acts_as). For kinetic parts and `acts_as` blocks, Create's
/// own goggle lines appear first, and `tooltip` appends its lines.
///
/// **Difference from Java:** returning `false` discards only the lines `tooltip` added; Create's
/// own lines for a kinetic part or an `acts_as` block still show, and so does the overlay. In
/// Create's `GoggleOverlayRenderer`, returning `false` is combined with hovering information and
/// only returns early when both are present and both said no, so a Java block that adds lines and
/// returns `false` can still show them (or, with hovering information, hide the whole overlay).
/// An addon port that adds lines and returns `false` in Java should return `true` here to keep
/// them.
///
/// A second call for `block` replaces the first. Blocks in `create:` or `minecraft:`, or
/// malformed ids, are refused.
pub fn register_goggle_tooltip(block: &str, tooltip: GoggleTooltipFn) -> Result<(), GogglesError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => GogglesError::ReservedNamespace { block },
        _ => GogglesError::InvalidId {
            id: block.to_owned(),
        },
    })?;
    crate::glue::goggles::register_tooltip(block, tooltip);
    Ok(())
}

/// Returns an item icon to draw in the overlay's corner for the block under the crosshair
/// (`IHaveCustomOverlayIcon.getIcon`), or `None` to keep Create's default goggles icon.
pub type OverlayIconFn = fn(&TooltipQuery<'_>) -> Option<ItemKey>;

/// Registers un-gated hovering tooltip lines for `block` (`mymod:vendor`), shown whenever a player
/// looks at it even without wearing engineers' goggles (`IHaveHoveringInformation.addToTooltip`).
///
/// Works for plain addon blocks (with or without a block entity), kinetic parts registered with
/// [`kinetics::register_part`](super::kinetics::register_part), and blocks registered with
/// [`blocks::acts_as`](super::blocks::acts_as). When a player is wearing goggles and the block
/// also has Create or [`register_goggle_tooltip`] lines, the hovering lines are appended after
/// them.
///
/// Returning `false` discards only the lines added by this callback. A second call for `block`
/// replaces the first. Blocks in `create:` or `minecraft:`, or malformed ids, are refused.
pub fn register_hovering_tooltip(
    block: &str,
    tooltip: GoggleTooltipFn,
) -> Result<(), GogglesError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => GogglesError::ReservedNamespace { block },
        _ => GogglesError::InvalidId {
            id: block.to_owned(),
        },
    })?;
    crate::glue::goggles::register_hovering_tooltip(block, tooltip);
    Ok(())
}

/// Registers a custom item icon for `block`'s goggle/hovering overlay corner
/// (`IHaveCustomOverlayIcon.getIcon`), replacing Create's default goggles item when `icon` returns
/// `Some(item_key)`.
///
/// Returning `None` falls back to Create's default `create:goggles` icon. A second call for
/// `block` replaces the first. Blocks in `create:` or `minecraft:`, or malformed ids, are refused.
pub fn register_overlay_icon(block: &str, icon: OverlayIconFn) -> Result<(), GogglesError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => GogglesError::ReservedNamespace { block },
        _ => GogglesError::InvalidId {
            id: block.to_owned(),
        },
    })?;
    crate::glue::goggles::register_overlay_icon(block, icon);
    Ok(())
}

/// Indents `text` for the goggle overlay (`LangBuilder.forGoggles(tooltip, indent)`): four leading
/// spaces plus `indent` more spaces so the text clears the overlay's corner goggles icon.
pub fn for_goggles(text: Text, indent: u8) -> Text {
    Text::literal(" ".repeat(4 + usize::from(indent))).append(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::text::TextContent;

    fn sample_tooltip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
        lines.push(for_goggles(Text::literal("Sample"), 0));
        true
    }

    #[test]
    fn registration_validates_ids_and_reserved_namespaces() {
        for ok in ["apitest:goggles", "my_mod-2:items/helmet.v2", "a:g"] {
            assert_eq!(add_wearing_item(ok), Ok(()), "{ok}");
        }
        for bad in ["goggles", ":goggles", "mymod:", "MyMod:g", "my mod:g"] {
            assert_eq!(
                add_wearing_item(bad),
                Err(GogglesError::InvalidId { id: bad.into() }),
                "{bad}"
            );
        }

        for ok in ["apitest:meter", "my_mod-2:blocks/meter.v2", "a:m"] {
            assert_eq!(register_goggle_tooltip(ok, sample_tooltip), Ok(()), "{ok}");
        }
        for bad in ["meter", ":meter", "mymod:", "MyMod:m", "my mod:m"] {
            assert_eq!(
                register_goggle_tooltip(bad, sample_tooltip),
                Err(GogglesError::InvalidId { id: bad.into() }),
                "{bad}"
            );
        }
        for reserved in ["create:basin", "minecraft:chest"] {
            assert_eq!(
                register_goggle_tooltip(reserved, sample_tooltip),
                Err(GogglesError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
            assert_eq!(
                register_hovering_tooltip(reserved, sample_tooltip),
                Err(GogglesError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
            assert_eq!(
                register_overlay_icon(reserved, |_| None),
                Err(GogglesError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
        }
        assert_eq!(
            register_hovering_tooltip("apitest:vendor", sample_tooltip),
            Ok(())
        );
        assert_eq!(register_overlay_icon("apitest:vendor", |_| None), Ok(()));
        assert_eq!(
            register_hovering_tooltip("bad", sample_tooltip),
            Err(GogglesError::InvalidId { id: "bad".into() })
        );
        assert_eq!(
            register_overlay_icon("bad", |_| None),
            Err(GogglesError::InvalidId { id: "bad".into() })
        );
    }

    #[test]
    fn for_goggles_uses_four_spaces_plus_indent() {
        let base = for_goggles(Text::literal("Header"), 0);
        assert_eq!(base.content, TextContent::Literal("    ".into()));
        assert_eq!(base.children, vec![Text::literal("Header")]);

        let indented = for_goggles(Text::literal("Stat"), 2);
        assert_eq!(indented.content, TextContent::Literal("      ".into()));
        assert_eq!(indented.children, vec![Text::literal("Stat")]);

        let widest = for_goggles(Text::literal("Stat"), u8::MAX);
        assert_eq!(widest.content, TextContent::Literal(" ".repeat(259)));
    }
}
