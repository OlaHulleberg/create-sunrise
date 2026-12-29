//! The goggles' lines for the fluid blocks on a client (`addToGoggleTooltip`): a fluid tank's
//! boiler status, else its contents (`containedFluidTooltip`), a spout's and an item drain's
//! contents (a creative tank shows none), read from what their block entities show clients (`TANK`,
//! `BOILER`).

use super::{BOILER, TANK, tank_in};
use crate::glue::config;
use crate::glue::lang::Shown;
use crate::platform::{ClientHost, Compound, Tag};
use create_engine::Block;
use create_engine::tank::{MAX_HEIGHT, MAX_WIDTH, Multi, Tank};

/// The block entity data of the block at `pos` this client has.
fn data_at(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Compound> {
    let level = host.level(host.dimension())?;
    let entity = host.block_entity(level, pos)?;
    if crate::glue::states::any_alias()
        && crate::glue::states::aliased(level.block_state(host, pos)?).is_some()
        && !crate::glue::kinetics::is_kind(entity.kind(host))
    {
        return None;
    }
    entity.data(host)
}

/// The tank a block entity's data shows.
fn tank_of(data: Compound) -> Option<Multi> {
    tank_in(&data)
}

/// The controller of the tank the tank block at `pos` is part of, and its tank: the corner
/// toward negative x and z of the lowest tank whose tank reaches `pos`, at its own height
/// rather than the lowest one under it, since a tank standing on another tank is its own
/// (`FluidTankBlockEntity.getControllerBE`).
pub(super) fn tank_controller(host: &dyn ClientHost, pos: [i32; 3]) -> Option<([i32; 3], Multi)> {
    controller_of(pos, |p| data_at(host, p).and_then(tank_of))
}

/// The controller whose tank reaches `pos` (`tank_at` gives a controller's tank), nearest above
/// first: the tank the block is part of, not one it stands on.
fn controller_of(
    pos: [i32; 3],
    tank_at: impl Fn([i32; 3]) -> Option<Multi>,
) -> Option<([i32; 3], Multi)> {
    for dy in 0..MAX_HEIGHT {
        for dx in 0..MAX_WIDTH {
            for dz in 0..MAX_WIDTH {
                let c = [pos[0] - dx, pos[1] - dy, pos[2] - dz];
                let Some(m) = tank_at(c) else {
                    continue;
                };
                let w = i32::from(m.width);
                if dx < w && dz < w && dy < i32::from(m.height) {
                    return Some((c, m));
                }
            }
        }
    }
    None
}

/// The boiler the controller's data at `c` shows, if it is one.
pub(super) fn boiler_at(
    host: &dyn ClientHost,
    c: [i32; 3],
) -> Option<create_engine::steam::Boiler> {
    let data = data_at(host, c)?;
    let Some(Tag::IntArray(v)) = data.get(&BOILER.into()) else {
        return None;
    };
    let &[heat, passive, water, engines, whistles, ..] = v.as_slice() else {
        return None;
    };
    Some(create_engine::steam::Boiler {
        active_heat: heat,
        passive_heat: passive != 0,
        water_supply: crate::glue::f32_from_int_bits(water),
        attached_engines: engines,
        attached_whistles: whistles,
        ..Default::default()
    })
}

pub(super) fn tooltip(
    host: &dyn ClientHost,
    pos: [i32; 3],
    block: Block,
    lines: &mut Vec<Vec<(String, u32)>>,
) {
    match block {
        // `FluidTankBlockEntity.addToGoggleTooltip`, by its controller.
        Block::FluidTank => {
            let Some((c, m)) = tank_controller(host, pos) else {
                return;
            };
            let rules = config::told();
            if let Some(b) =
                boiler_at(host, c).and_then(|b| b.tooltip(m.blocks(), &rules.stress, &Shown(host)))
            {
                lines.extend(b);
                return;
            }
            lines.extend(create_engine::tank::tooltip(
                m.tank,
                m.capacity(create_engine::tank::block_capacity(&rules)),
                &Shown(host),
            ));
        }
        // `CreativeFluidTankBlockEntity.addToGoggleTooltip` shows nothing.
        // `SteamEngineBlockEntity.addToGoggleTooltip`: its shaft's generator stats
        // (`PoweredShaftBlockEntity.addToEngineTooltip`), as the shaft shows them.
        Block::SteamEngine => {
            if let Some(l) = engine_lines(host, pos) {
                lines.extend(l);
            }
        }
        // `WhistleBlockEntity.addToGoggleTooltip`: its note, from the extensions above it.
        Block::SteamWhistle => {
            let pitch = create_engine::whistle::pitch(|h| {
                let p = [pos[0], pos[1] + h, pos[2]];
                let level = host.level(host.dimension())?;
                match super::super::client_state(host, level.block_state(host, p)?) {
                    Some((Block::SteamWhistleExtension, info)) => info.extender,
                    _ => None,
                }
            });
            lines.push(create_engine::whistle::tooltip(pitch, &Shown(host)));
        }
        Block::Spout | Block::ItemDrain => {
            let Some(data) = data_at(host, pos) else {
                return;
            };
            let Some(Tag::IntArray(v)) = data.get(&TANK.into()) else {
                return;
            };
            let &[fluid, amount, capacity] = v.as_slice() else {
                return;
            };
            let tank = Tank {
                fluid: create_engine::tank::Codes::fluid(&super::fluid_keys(&data, TANK), fluid),
                amount: super::saved::tank_amount(amount),
            };
            lines.extend(create_engine::tank::tooltip(
                tank,
                capacity.max(0) as u32,
                &Shown(host),
            ));
        }
        _ => {}
    }
}

/// The generator stats of the powered shaft the engine at `pos` drives
/// (`GeneratingKineticBlockEntity.addToGoggleTooltip`): its capacity at the speed it turns.
fn engine_lines(host: &dyn ClientHost, pos: [i32; 3]) -> Option<Vec<Vec<(String, u32)>>> {
    let level = host.level(host.dimension())?;
    let info_at = |p: [i32; 3]| super::super::client_state(host, level.block_state(host, p)?);
    let (_, info) = info_at(pos)?;
    let facing = create_engine::steam::connected_direction(info.face?, info.facing?);
    let shaft = create_engine::steam::shaft_pos(pos, facing);
    let (Block::PoweredShaft, shaft_info) = info_at(shaft)? else {
        return None;
    };
    let data = host.block_entity(level, shaft).and_then(|e| e.data(host));
    let settings = create_engine::parts::Settings {
        steam: data
            .as_ref()
            .map(super::engine::shown_steam)
            .unwrap_or_default(),
        ..Default::default()
    };
    let rules = config::told();
    if rules.disable_stress {
        return None;
    }
    let stress = &rules.stress;
    let part =
        create_engine::parts::parts_with(Block::PoweredShaft, &shaft_info, &settings, stress);
    // Without steam it adds none, and tells none (`Mth.equal(stressBase, 0)`).
    let capacity = part.map(|p| p.capacity).filter(|c| c.abs() >= 1.0e-5)?;
    let (speed, _) = super::super::kinetics::shown_theory(host, level, shaft);
    let generated = data
        .as_ref()
        .and_then(super::super::sources::generated_of)
        .unwrap_or(speed);
    let total = if speed == 0.0 {
        0.0
    } else {
        capacity * generated.abs()
    };
    Some(create_engine::gauge::generator_stats(total, &Shown(host)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(width: u8, height: u8) -> Multi {
        Multi {
            width,
            height,
            ..Multi::default()
        }
    }

    /// The tank a block is in, not the one under it: a single tank on a 2x2, and the tallest
    /// tank (32 high) with another of its width on top, which cannot join it.
    #[test]
    fn the_controller_is_the_tank_the_block_is_in() {
        let mut tanks = std::collections::HashMap::new();
        // A 2x2 tank at y 100, a single one on its north-west corner at y 101.
        tanks.insert([30, 100, 30], one(2, 1));
        tanks.insert([30, 101, 30], one(1, 1));
        // A 3 wide, 2 high tank at y 100 and a 1 wide one on it at y 102.
        tanks.insert([40, 100, 40], one(3, 2));
        tanks.insert([40, 102, 40], one(1, 1));
        let of = |p| tanks.get(&p).copied();
        assert_eq!(
            controller_of([30, 101, 30], of),
            Some(([30, 101, 30], one(1, 1)))
        );
        // A block of the big tank under it, its own tank's corner.
        assert_eq!(
            controller_of([31, 100, 31], of),
            Some(([30, 100, 30], one(2, 1)))
        );
        // The top of the 2x2 tank under the small one.
        assert_eq!(
            controller_of([30, 100, 30], of),
            Some(([30, 100, 30], one(2, 1)))
        );
        assert_eq!(
            controller_of([40, 102, 40], of),
            Some(([40, 102, 40], one(1, 1)))
        );
        assert_eq!(
            controller_of([42, 101, 42], of),
            Some(([40, 100, 40], one(3, 2)))
        );
        // A 32 high tank with another of its width on top.
        let mut tall = std::collections::HashMap::new();
        tall.insert([50, 100, 50], one(1, 32));
        tall.insert([50, 132, 50], one(1, 1));
        let of = |p| tall.get(&p).copied();
        assert_eq!(
            controller_of([50, 131, 50], of),
            Some(([50, 100, 50], one(1, 32)))
        );
        assert_eq!(
            controller_of([50, 132, 50], of),
            Some(([50, 132, 50], one(1, 1)))
        );
        // No controller at all.
        assert_eq!(controller_of([0, 0, 0], of), None);
    }
}
