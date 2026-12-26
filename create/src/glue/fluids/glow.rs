//! The light of what a tank holds, through its windows (`FluidTankBlock.getLightEmission`): each of
//! its blocks keeps its own (`FluidTankBlockEntity.setLuminosity`), which both sides read.

use crate::glue::config;
use crate::glue::server::ServerLevel;
use crate::platform::{Compound, Host, HostFluidStates as _, LightEmissionEvent, Tag};
use create_engine::tank::{self, Fluid, Multi};

/// A tank block's light in its data. One written by an older version has none.
pub(super) const LUMINOSITY: &str = "Luminosity";

/// `FluidTankBlock.getLightEmission`.
pub(super) fn light_emission(host: &dyn Host, event: &LightEmissionEvent) -> Option<u8> {
    let level = host.level(event.dimension.key().id())?;
    let pos = [event.pos.x, event.pos.y, event.pos.z];
    Some(luminosity(&host.block_entity(level, pos)?.data(host)?))
}

fn luminosity(data: &Compound) -> u8 {
    match data.get(&LUMINOSITY.into()) {
        Some(Tag::Int(light)) => (*light).clamp(0, 15) as u8,
        _ => 0,
    }
}

/// `FluidTankBlockEntity.onFluidStackChanged`'s light for the tank at `controller`, which is `m`
/// now. A row whose first block has its light is left alone, unless the tank was just `formed`.
pub(super) fn update(lv: &mut ServerLevel<'_>, controller: [i32; 3], m: &Multi, formed: bool) {
    let light = m.tank.fluid.map_or(0, |f| fluid_light(&*lv.host, f));
    let at = |x: i32, y: i32, z: i32| [controller[0] + x, controller[1] + y, controller[2] + z];
    if light == 0 && !formed && shown(lv, controller) == 0 {
        return;
    }
    let a_block = tank::block_capacity(&config::rules());
    for y in 0..i32::from(m.height) {
        let want = tank::luminosity(m, a_block, light, y as u8);
        if !formed && shown(lv, at(0, y, 0)) == want {
            continue;
        }
        for x in 0..i32::from(m.width) {
            for z in 0..i32::from(m.width) {
                show(lv, at(x, y, z), want);
            }
        }
    }
}

fn fluid_light(host: &dyn crate::platform::ServerHost, fluid: Fluid) -> u8 {
    host.fluid_key(fluid.id())
        .and_then(|key| host.fluid_states().type_properties(key))
        .map_or(0, |p| p.light_level)
}

fn shown(lv: &ServerLevel<'_>, pos: [i32; 3]) -> u8 {
    super::shown_entity(lv, pos)
        .and_then(|e| e.data(&*lv.host))
        .map_or(0, |data| luminosity(&data))
}

fn show(lv: &mut ServerLevel<'_>, pos: [i32; 3], light: u8) {
    if shown(lv, pos) == light {
        return;
    }
    let Some(entity) = super::shown_entity(lv, pos) else {
        return;
    };
    let data = Compound::from([(LUMINOSITY.into(), Tag::Int(i32::from(light)))]);
    let _ = entity.merge_data(&mut *lv.host, data);
    let _ = lv.level.check_light(&mut *lv.host, pos);
}
