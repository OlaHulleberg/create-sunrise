//! Create's trains on the track graph (`Train`, `Carriage`, `CarriageBogey`, `Navigation`,
//! `TravellingPoint`, `ScheduleRuntime`'s driving, `StationBlockEntity.assemble`): a train is
//! carriages on one or two bogeys each, every bogey two wheel points on the graph; carriages keep
//! their spacing by Create's coupling stress, bogeys their wheel spacing by theirs. It finds its
//! way to a station with Create's search (`findPathTo`, its penalties for stations, trains, red
//! and redstone-red signals, never the wrong way past a one-sided signal), drives there with
//! Create's speed control (top speed, acceleration, braking distance, the slow approach, slowing
//! for curves, waiting before an entry signal whose section is held or a cross signal whose chain
//! is, reserving the sections it is about to enter) and stops with its front just past the
//! station. A schedule sends it from station to station; a player's controls drive it by hand.

mod ahead;
mod arrival;
mod assembly;
mod awaited;
mod carriage;
mod collision;
mod conductor;
mod controls;
mod derailed;
mod dimensional;
mod drawn;
mod geometry;
mod motion;
mod navigation;
mod observers;
mod points;
mod portal_cubes;
mod railway;
mod relocate;
pub mod report;
mod saved;
mod signals;
mod sounds;
mod station;
mod status;
mod styles;
#[cfg(test)]
pub(crate) mod test_support;
mod train;

pub use ahead::*;
pub use arrival::*;
pub use assembly::*;
pub use awaited::*;
pub use carriage::*;
pub use collision::*;
pub use conductor::*;
pub use controls::*;
pub use derailed::*;
pub use dimensional::*;
pub use drawn::*;
pub use motion::*;
pub use navigation::*;
pub use observers::*;
pub use points::*;
pub use portal_cubes::*;
pub use railway::*;
pub use saved::*;
pub use signals::*;
pub use sounds::*;
pub use status::*;
pub use styles::*;
pub use train::*;
