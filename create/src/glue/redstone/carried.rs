//! What the redstone blocks keep for a block that rides a moving structure
//! (`Subsystem::carry_out`, Create's block entity NBT): a redstone link's frequencies and what
//! it transmits (`LinkBehaviour.write`), a brass diode's `State` and delay, an analog lever's
//! `State`, a smart observer's filter and a threshold switch's settings and filter. Each leaves
//! its network or table as it goes and waits where it goes back as a saved one does.

use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use create_engine::Block;
use create_engine::filter::Filter;
use create_engine::lever::Lever;
use create_engine::observe::{Observer, Switch};
use mod_api::{Compound, Tag};

const LINK: &str = "LinkFrequency";
const LINK_TRANSMIT: &str = "LinkTransmit";
const DIODE: &str = "Diode";
const LEVER: &str = "Lever";
const OBSERVER: &str = "ObserverFilter";
const SWITCH: &str = "Switch";
const SWITCH_FILTER: &str = "SwitchFilter";

pub(super) fn carry_out(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, out: &mut Compound) {
    let dim = lv.dim;
    let now = lv.game_time();
    let host = &*lv.host;
    let filter_tag = |f: &create_engine::filter::Filter| filters::filter_to_nbt(host, f);
    match block {
        Block::RedstoneLink => {
            let link = with_world(|w| {
                let d = &mut w.dims[dim];
                let l = d.links.links.get(&pos).cloned()?;
                // `LinkBehaviour.unload`: it leaves its network.
                let changed = d.links.remove(pos);
                d.link_changes.extend(changed);
                Some(l)
            })
            .flatten();
            if let Some(l) = link {
                out.insert(
                    LINK.into(),
                    Tag::List(vec![
                        Tag::String(l.key.0.as_str().into()),
                        Tag::String(l.key.1.as_str().into()),
                    ]),
                );
                out.insert(LINK_TRANSMIT.into(), Tag::Int(l.transmit));
            }
        }
        Block::PulseRepeater | Block::PulseExtender | Block::PulseTimer => {
            let diode = with_world(|w| {
                let d = &mut w.dims[dim];
                let x = d.diodes.remove(&pos)?;
                d.diode_running.retain(|p| *p != pos);
                Some((x.state, x.max))
            })
            .flatten();
            if let Some((state, max)) = diode {
                out.insert(DIODE.into(), Tag::IntArray(vec![state, max]));
            }
        }
        Block::AnalogLever => {
            let lever = with_world(|w| {
                let l = &mut w.dims[dim].levers;
                let x = l.levers.remove(&pos)?;
                if let Some(t) = x.due {
                    l.due.remove(&(t, pos));
                }
                Some(x)
            })
            .flatten();
            if let Some(l) = lever {
                let left = lever_left(l.due, now);
                out.insert(LEVER.into(), Tag::IntArray(vec![i32::from(l.state), left]));
            }
        }
        Block::ContentObserver | Block::StockpileSwitch => {
            let taken = with_world(|w| {
                let d = &mut w.dims[dim].detectors;
                let o = d.observers.get(&pos).cloned();
                let s = d.switches.get(&pos).cloned();
                // Gone from its target's watchers; its filter does not drop.
                d.removed(pos);
                d.dropped.retain(|(p, _)| *p != pos);
                (o, s)
            });
            let Some((o, s)) = taken else {
                return;
            };
            if let Some(f) = o.and_then(|o| o.filter).as_ref().and_then(filter_tag) {
                out.insert(OBSERVER.into(), f);
            }
            if let Some(s) = s {
                let flags = i32::from(s.inverted)
                    | i32::from(s.in_stacks) << 1
                    | i32::from(s.state) << 2
                    | i32::from(s.powered) << 3;
                out.insert(
                    SWITCH.into(),
                    Tag::IntArray(vec![s.on_above, s.off_below, flags, s.level, s.min, s.max]),
                );
                if let Some(f) = s.filter.as_ref().and_then(filter_tag) {
                    out.insert(SWITCH_FILTER.into(), f);
                }
            }
        }
        _ => {}
    }
}

/// What a lever has left of its change timer at game time `now` (`ChangeTimer`, 0 to 15).
/// Game times come from the saved world, so the difference saturates.
fn lever_left(due: Option<i64>, now: i64) -> i32 {
    due.map_or(0, |t| t.saturating_sub(now).clamp(0, 15) as i32)
}

/// The lever [`carry_out`] wrote: a state of 0 to 15 and a change pending when `left` is above 0.
fn lever_from(state: i32, left: i32, now: i64) -> Lever {
    Lever {
        state: state.clamp(0, 15) as u8,
        due: (left > 0).then(|| now.saturating_add(i64::from(left.min(15)))),
    }
}

/// A smart observer from the filter it carried, or none when it carried nothing: a block that
/// rode without a filter keeps what it has where it lands (as the switch and the link do).
fn observer_from(data: &Compound, filter: impl Fn(&Tag) -> Option<Filter>) -> Option<Observer> {
    let tag = data.get(&OBSERVER.into())?;
    Some(Observer {
        filter: filter(tag),
        ..Observer::default()
    })
}

/// The switch [`carry_out`] wrote. Its levels, bounds and thresholds are item or fluid amounts
/// (`Switch::update_level`, the switch screen's ranges), none below -1 (no inventory read yet).
fn switch_from(
    [on_above, off_below, flags, level, min, max]: [i32; 6],
    filter: Option<Filter>,
) -> Switch {
    Switch {
        on_above: on_above.max(-1),
        off_below: off_below.max(-1),
        inverted: flags & 1 != 0,
        in_stacks: flags & 2 != 0,
        state: flags & 4 != 0,
        powered: flags & 8 != 0,
        filter,
        level: level.max(-1),
        min: min.max(-1),
        max: max.max(-1),
    }
}

pub(super) fn carry_in(lv: &ServerLevel<'_>, pos: [i32; 3], block: Block, data: &Compound) {
    let dim = lv.dim;
    let now = lv.game_time();
    let host = &*lv.host;
    let ints = |k: &str| match data.get(&k.into()) {
        Some(Tag::IntArray(v)) => Some(v.as_slice()),
        _ => None,
    };
    let filter = |k: &str| {
        data.get(&k.into())
            .and_then(|t| filters::filter_from_nbt(host, t))
    };
    match block {
        Block::RedstoneLink => {
            let Some(Tag::List(key)) = data.get(&LINK.into()) else {
                return;
            };
            let text = |i: usize| match key.get(i) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            let transmit = match data.get(&LINK_TRANSMIT.into()) {
                Some(Tag::Int(v)) => (*v).clamp(0, 15),
                _ => 0,
            };
            with_world(|w| w.read_link(dim, pos, (text(0), text(1)), transmit));
        }
        Block::PulseRepeater | Block::PulseExtender | Block::PulseTimer => {
            if let Some(&[state, max]) = ints(DIODE) {
                with_world(|w| w.read_diode(dim, pos, state, max));
            }
        }
        Block::AnalogLever => {
            if let Some(&[state, left]) = ints(LEVER) {
                let l = lever_from(state, left, now);
                with_world(|w| w.dims[dim].levers.read(pos, l));
            }
        }
        Block::ContentObserver => {
            if let Some(o) = observer_from(data, |t| filters::filter_from_nbt(host, t)) {
                with_world(|w| w.dims[dim].detectors.read_observer(pos, o));
            }
        }
        Block::StockpileSwitch => {
            let Some(&v) = ints(SWITCH).and_then(|v| <&[i32; 6]>::try_from(v).ok()) else {
                return;
            };
            let s = switch_from(v, filter(SWITCH_FILTER));
            with_world(|w| w.dims[dim].detectors.read_switch(pos, s));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lever_timer_survives_extreme_game_times() {
        assert_eq!(lever_left(Some(i64::MAX), i64::MIN), 15);
        assert_eq!(lever_left(Some(i64::MIN), i64::MAX), 0);
        assert_eq!(lever_left(Some(110), 100), 10);
        assert_eq!(lever_left(None, i64::MAX), 0);
        let l = lever_from(7, 15, i64::MAX);
        assert_eq!((l.state, l.due), (7, Some(i64::MAX)));
        let l = lever_from(99, i32::MAX, i64::MIN);
        assert_eq!((l.state, l.due), (15, Some(i64::MIN + 15)));
        assert_eq!(
            lever_from(-4, 0, 5),
            Lever {
                state: 0,
                due: None
            }
        );
        assert_eq!(lever_from(3, 6, 100).due, Some(106));
    }

    #[test]
    fn observer_without_its_key_is_not_read() {
        let stub = |_: &Tag| Some(Filter::item("minecraft:stone"));
        assert!(observer_from(&Compound::new(), stub).is_none());
        let data = Compound::from([(OBSERVER.into(), Tag::Byte(0))]);
        assert!(observer_from(&data, stub).is_some_and(|o| o.filter.is_some()));
        assert!(observer_from(&data, |_| None).is_some_and(|o| o.filter.is_none()));
    }

    #[test]
    fn switch_settings_never_fall_below_their_floor() {
        let s = switch_from([i32::MIN, -5, 0b1101, i32::MIN, i32::MIN, i32::MIN], None);
        assert_eq!(
            (s.on_above, s.off_below, s.level, s.min, s.max),
            (-1, -1, -1, -1, -1)
        );
        assert_eq!(
            (s.inverted, s.in_stacks, s.state, s.powered),
            (true, false, true, true)
        );
        let s = switch_from([128, 64, 0, -1, 0, 0], None);
        assert_eq!(s, Switch::default());
        let s = switch_from([30, 10, 2, 20, 0, 64], None);
        assert_eq!((s.on_above, s.off_below, s.level, s.max), (30, 10, 20, 64));
    }
}
