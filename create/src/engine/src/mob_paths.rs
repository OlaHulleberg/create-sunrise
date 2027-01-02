//! What a mob that looks for its way makes of Create's blocks (`getBlockPathType`,
//! `isPathfindable`): it keeps off a track, a belt and a seat as off a rail, and looks for no way
//! through a machine that leaves room beside its shape.

use crate::Block;

/// What `getBlockPathType` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// `PathType.RAIL`: crossed only by a mob that stands on one already.
    Rail,
    /// `PathType.DAMAGE_OTHER`.
    Damage,
}

/// `getBlockPathType` of `block`; none for the game's own answer.
pub fn way(block: Block) -> Option<Way> {
    match block {
        Block::Track | Block::Belt => Some(Way::Rail),
        Block::FakeTrack => Some(Way::Damage),
        seat if seat.name().ends_with("_seat") => Some(Way::Rail),
        _ => None,
    }
}

/// Whether `isPathfindable` of `block` is false whatever the way; else the game's own answer, by
/// its shape.
pub fn closed(block: Block) -> bool {
    let dyed = ["_sail", "_seat", "_postbox", "_nixie_tube", "_valve_handle"];
    dyed.iter().any(|kind| block.name().ends_with(kind))
        || matches!(
            block,
            Block::AnalogLever
                | Block::AndesiteBeltFunnel
                | Block::AndesiteFunnel
                | Block::Basin
                | Block::Belt
                | Block::BlazeBurner
                | Block::BrassBeltFunnel
                | Block::BrassFunnel
                | Block::CartAssembler
                | Block::Chute
                | Block::Cogwheel
                | Block::CopperBacktank
                | Block::CopycatPanel
                | Block::CopycatStep
                | Block::CreativeCrate
                | Block::CreativeMotor
                | Block::CrushingWheelController
                | Block::CuckooClock
                | Block::Deployer
                | Block::Depot
                | Block::DeskBell
                | Block::DisplayLink
                | Block::FluidPipe
                | Block::FluidValve
                | Block::GantryShaft
                | Block::GlassFluidPipe
                | Block::HandCrank
                // `BellBlock`, as the peculiar bell
                | Block::HauntedBell
                | Block::ItemDrain
                | Block::ItemHatch
                | Block::LargeCogwheel
                // `LecternBlock`
                | Block::LecternController
                | Block::LitBlazeBurner
                | Block::MechanicalDrill
                | Block::MechanicalHarvester
                | Block::MechanicalMixer
                | Block::MechanicalPistonHead
                | Block::MechanicalPlough
                | Block::MechanicalPress
                | Block::MechanicalPump
                | Block::MechanicalRoller
                | Block::MechanicalSaw
                | Block::MetalGirder
                | Block::Millstone
                | Block::MysteriousCuckooClock
                | Block::NetheriteBacktank
                | Block::NixieTube
                | Block::Nozzle
                | Block::PackageFrogport
                | Block::Packager
                | Block::PeculiarBell
                | Block::PistonExtensionPole
                | Block::PoweredShaft
                | Block::PulleyMagnet
                | Block::RedstoneLink
                | Block::RedstoneRequester
                | Block::Repackager
                | Block::Rope
                | Block::SailFrame
                | Block::SchematicTable
                | Block::Shaft
                | Block::SmartFluidPipe
                | Block::Speedometer
                | Block::Spout
                | Block::SteamEngine
                | Block::SteamWhistle
                | Block::StockLink
                | Block::StockTicker
                | Block::Stressometer
                | Block::TrackStation
                | Block::Turntable
                | Block::WeightedEjector
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobs_keep_off_tracks_belts_and_seats() {
        for rail in [Block::Track, Block::Belt, Block::RedSeat, Block::WhiteSeat] {
            assert_eq!(way(rail), Some(Way::Rail), "{rail:?}");
        }
        assert_eq!(way(Block::FakeTrack), Some(Way::Damage));
        assert_eq!(way(Block::Depot), None);
    }

    #[test]
    fn mobs_look_for_no_way_through_a_machine() {
        for shut in [
            Block::MechanicalSaw,
            Block::Cogwheel,
            Block::RedSail,
            Block::SailFrame,
            Block::CopperValveHandle,
            Block::NixieTube,
            Block::CyanNixieTube,
            Block::WhitePostbox,
            Block::Rope,
        ] {
            assert!(closed(shut), "{shut:?}");
        }
        // Blocks that leave the answer to their shape.
        for open in [
            Block::Track,
            Block::RopePulley,
            Block::SmartChute,
            Block::Gearbox,
            Block::WhiteTableCloth,
            Block::MetalGirderEncasedShaft,
        ] {
            assert!(!closed(open), "{open:?}");
        }
    }
}
