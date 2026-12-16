//! Heating Create's boilers from another mod's block (`com.simibubi.create.api.boiler
//! .BoilerHeater`).
//!
//! A block in the `create:passive_boiler_heaters` tag already heats a boiler passively. This
//! is for a block that heats one by a level of its own, as Crafts & Additions' liquid blaze
//! burner does.

use crate::platform::{BlockState, LevelRef, ServerHost};
use create_engine::fan::Heat;
use create_engine::steam;

/// No heat from this block (`BoilerHeater.NO_HEAT`). Any negative heat counts as none.
pub const NO_HEAT: f32 = steam::NO_HEAT as f32;
/// Heat that keeps a boiler passive, without a level of its own (`BoilerHeater.PASSIVE_HEAT`):
/// counted only while no block under the boiler gives a positive heat.
pub const PASSIVE_HEAT: f32 = steam::PASSIVE_HEAT as f32;

/// `BoilerHeater.findHeat`: the current heat of one block, without needing a boiler.
/// Returns the heater's own value before aggregation, or [`NO_HEAT`] for an unavailable
/// block, a block without a heater, or a recursive query for the same position.
pub fn find_heat(host: &dyn ServerHost, level: LevelRef, pos: [i32; 3]) -> f32 {
    crate::glue::fluids::heaters::find_heat(host, level, pos)
}

/// What a boiler heater is asked from: the block under the boiler, its position and its state
/// (`BoilerHeater.getHeat(Level, BlockPos, BlockState)`).
#[non_exhaustive]
pub struct HeaterQuery<'a> {
    host: &'a dyn ServerHost,
    level: LevelRef,
    pos: [i32; 3],
    pub state: BlockState,
    /// The state's properties, as `("blaze", "kindled")`.
    pub properties: &'a [(&'a str, &'a str)],
}

impl<'a> HeaterQuery<'a> {
    pub(crate) fn new(
        host: &'a dyn ServerHost,
        level: LevelRef,
        pos: [i32; 3],
        state: BlockState,
        properties: &'a [(&'a str, &'a str)],
    ) -> Self {
        Self {
            host,
            level,
            pos,
            state,
            properties,
        }
    }

    /// The server, to read the block's block entity or ask the other `create::api` calls.
    pub fn host(&self) -> &'a dyn ServerHost {
        self.host
    }

    /// The level the boiler is in.
    pub fn level(&self) -> LevelRef {
        self.level
    }

    /// The block's position, under the boiler.
    pub fn pos(&self) -> [i32; 3] {
        self.pos
    }

    /// The value of property `name` (`"kindled"` for `blaze`).
    pub fn property(&self, name: &str) -> Option<&'a str> {
        self.properties
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
    }
}

/// A block's heat under a boiler (`BoilerHeater.getHeat`): [`NO_HEAT`] or any negative,
/// [`PASSIVE_HEAT`], or a positive heat. Create's blaze burner gives 1 fading or kindled and 2
/// seething. The boiler adds the positive heats of the blocks under it into a whole level as
/// Create does (`activeHeat += heat` on an int), so a heat below 1 adds nothing.
pub type HeaterFn = fn(&HeaterQuery<'_>) -> f32;

/// Create's blaze burner's heater (`BoilerHeater.BLAZE_BURNER`, `BoilerHeaters.blazeBurner`),
/// for a block of another mod with a `blaze` heat property as Create's burner has: none without
/// a blaze, passive while smouldering, 1 fading or kindled, 2 seething. A state without a
/// `blaze` value Create knows gives none.
pub fn blaze_burner(query: &HeaterQuery<'_>) -> f32 {
    let heat = query.property("blaze").and_then(Heat::from_name);
    steam::blaze_burner_heat(heat.unwrap_or(Heat::None)) as f32
}

/// Why [`register_heater`] refused a block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterHeaterError {
    /// The block id isn't a namespaced id of lowercase letters, digits and `_-.` (and `/` in
    /// its path), as `mymod:heater`.
    InvalidId { block: String },
    /// The block id is in a namespace whose blocks Create or the game already decide
    /// (`create:`, `minecraft:`).
    ReservedNamespace { block: String },
}

impl std::fmt::Display for RegisterHeaterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { block } => write!(f, "`{block}` is not a namespaced block id"),
            Self::ReservedNamespace { block } => {
                write!(
                    f,
                    "`{block}` is in a namespace another mod can't register heaters in"
                )
            }
        }
    }
}

impl std::error::Error for RegisterHeaterError {}

/// Makes `block` (`mymod:heater`) a boiler heater (`BoilerHeater.REGISTRY.register`): when a
/// boiler reads its heat, `heat` is asked for each of its blocks under the boiler, before
/// Create's burner rule and the `create:passive_boiler_heaters` tag, as Create's registry takes
/// a block's own registration before any provider. A boiler reads its heat when it forms, when its engines or whistles change and
/// when a block under it changes state (`FluidTankBlock.updateShape` from below: any write that
/// updates shapes, `BlockUpdateFlags::CLIENTS` alone included); a loaded boiler keeps the heat
/// it saved. So a heater whose heat follows its block entity should change its block state when
/// that heat changes, as Create's burner changes its `blaze` property: a change of its data
/// alone isn't seen.
///
/// Call it from the mod's registration. A second call for `block` replaces the first. A block
/// of `create:` or `minecraft:`, or an id that isn't namespaced, is refused. `heat` runs on the
/// server thread, outside Create's own writes, so it may call the other `create::api` reads.
pub fn register_heater(block: &str, heat: HeaterFn) -> Result<(), RegisterHeaterError> {
    use super::kinetics::RegisterPartError;
    super::kinetics::claimable(block).map_err(|e| match e {
        RegisterPartError::ReservedNamespace { block } => {
            RegisterHeaterError::ReservedNamespace { block }
        }
        _ => RegisterHeaterError::InvalidId {
            block: block.to_owned(),
        },
    })?;
    crate::glue::fluids::heaters::register(block, heat);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heat_none(_: &HeaterQuery<'_>) -> f32 {
        NO_HEAT
    }
    fn heat_passive(_: &HeaterQuery<'_>) -> f32 {
        PASSIVE_HEAT
    }

    #[test]
    fn a_registered_heater_is_found_and_a_second_registration_replaces_it() {
        let find = crate::glue::fluids::heaters::heater_fn;
        register_heater("apitest:heater_a", heat_none).unwrap();
        assert!(std::ptr::fn_addr_eq(
            find("apitest:heater_a").unwrap(),
            heat_none as HeaterFn
        ));
        register_heater("apitest:heater_a", heat_passive).unwrap();
        assert!(std::ptr::fn_addr_eq(
            find("apitest:heater_a").unwrap(),
            heat_passive as HeaterFn
        ));
        assert!(find("mymod:other").is_none());
    }

    #[test]
    fn only_a_namespaced_block_outside_create_and_minecraft_can_be_a_heater() {
        // The registry is process-wide: these ids are kept apart from the blocks other tests
        // place, which a registration here would otherwise take over.
        for ok in ["apitest:heater", "my_mod-2:blocks/heater.v2", "a:h"] {
            assert_eq!(register_heater(ok, heat_none), Ok(()), "{ok}");
        }
        for invalid in [
            "heater",
            ":heater",
            "mymod:",
            "MyMod:heater",
            "my mod:heater",
        ] {
            assert_eq!(
                register_heater(invalid, heat_none),
                Err(RegisterHeaterError::InvalidId {
                    block: invalid.into()
                }),
                "{invalid}"
            );
            assert!(crate::glue::fluids::heaters::heater_fn(invalid).is_none());
        }
        for reserved in ["create:blaze_burner", "minecraft:campfire"] {
            assert_eq!(
                register_heater(reserved, heat_none),
                Err(RegisterHeaterError::ReservedNamespace {
                    block: reserved.into()
                }),
                "{reserved}"
            );
            assert!(crate::glue::fluids::heaters::heater_fn(reserved).is_none());
        }
    }
}
