//! What the redstone blocks keep for a block that rides a moving structure
//! (`Subsystem::carry_out`, Create's block entity NBT): a redstone link's frequencies and what
//! it transmits (`LinkBehaviour.write`), a brass diode's `State` and delay, an analog lever's
//! `State`, a smart observer's filter and `TurnOff` and a threshold switch's settings and filter. Each leaves
//! its network or table as it goes and waits where it goes back as a saved one does.

use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, Host, ItemStack, Tag};
use create_engine::Block;
use create_engine::filter::Filter;
use create_engine::observe::Observer;

const LINK: &str = "LinkFrequency";
const LINK_TRANSMIT: &str = "LinkTransmit";
const DIODE: &str = "Diode";
const LEVER: &str = "Lever";
const OBSERVER: &str = "ObserverFilter";
const OBSERVER_OFF: &str = "ObserverTurnOff";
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
                d.link_shown.push(pos);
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
                l.shown.push(pos);
                Some(x)
            })
            .flatten();
            if let Some(l) = lever {
                let left = super::saved::change_timer(&l, now);
                out.insert(LEVER.into(), Tag::IntArray(vec![i32::from(l.state), left]));
            }
        }
        Block::ContentObserver | Block::StockpileSwitch => {
            let Some((o, s)) = with_world(|w| w.dims[dim].detectors.take(pos)) else {
                return;
            };
            let left = o.as_ref().map_or(0, |o| super::saved::turn_off(o, now));
            if left > 0 {
                out.insert(OBSERVER_OFF.into(), Tag::Int(left));
            }
            if let Some(f) = o.and_then(|o| o.filter).as_ref().and_then(filter_tag) {
                out.insert(OBSERVER.into(), f);
            }
            if let Some(s) = s {
                out.insert(SWITCH.into(), switch_tag(&s));
                if let Some(f) = s.filter.as_ref().and_then(filter_tag) {
                    out.insert(SWITCH_FILTER.into(), f);
                }
            }
        }
        _ => {}
    }
}

/// [`carry_out`] of a block with the saved fields `own`.
pub(super) fn carry_saved(host: &dyn Host, block: Block, own: &Compound, out: &mut Compound) {
    use super::saved;
    let mut keep = |from: &str, to: &str| {
        if let Some(tag @ Tag::Compound(_)) = own.get(&from.into())
            && filters::filter_from_nbt(host, tag).is_some()
        {
            out.insert(to.into(), tag.clone());
        }
    };
    let int = |k: &str| match own.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    match block {
        Block::RedstoneLink => {
            let key = |k: &str| {
                let item = saved::key_from_nbt(Some(host), own.get(&k.into()));
                Tag::String(item.as_str().into())
            };
            let keys = vec![key(saved::FREQUENCY_FIRST), key(saved::FREQUENCY_LAST)];
            out.insert(LINK.into(), Tag::List(keys));
            let transmit = int(saved::TRANSMIT).clamp(0, 15);
            out.insert(LINK_TRANSMIT.into(), Tag::Int(transmit));
        }
        Block::PulseRepeater | Block::PulseExtender | Block::PulseTimer => {
            if own.contains_key(&saved::SCROLL_VALUE.into()) {
                let diode = vec![int(saved::STATE), int(saved::SCROLL_VALUE)];
                out.insert(DIODE.into(), Tag::IntArray(diode));
            }
        }
        Block::AnalogLever => {
            let lever = vec![int(saved::STATE), int(saved::CHANGE_TIMER)];
            out.insert(LEVER.into(), Tag::IntArray(lever));
        }
        Block::ContentObserver => {
            keep(saved::FILTER, OBSERVER);
            if int(saved::TURN_OFF) > 0 {
                out.insert(OBSERVER_OFF.into(), Tag::Int(int(saved::TURN_OFF)));
            }
        }
        Block::StockpileSwitch => {
            keep(saved::FILTER, SWITCH_FILTER);
            let s = saved::switch_of(own, None);
            out.insert(SWITCH.into(), switch_tag(&s));
        }
        _ => {}
    }
}

fn switch_tag(s: &create_engine::observe::Switch) -> Tag {
    let flags = i32::from(s.inverted)
        | i32::from(s.in_stacks) << 1
        | i32::from(s.state) << 2
        | i32::from(s.powered) << 3;
    Tag::IntArray(vec![s.on_above, s.off_below, flags, s.level, s.min, s.max])
}

/// The filter item of an observer or a threshold switch that could not go back, as a broken one
/// drops it (`FilteringBehaviour.destroy`); Create loses it there.
pub(super) fn carry_drops(lv: &ServerLevel<'_>, data: &Compound) -> Vec<ItemStack> {
    let host = &*lv.host;
    [OBSERVER, SWITCH_FILTER]
        .into_iter()
        .filter_map(|k| filters::filter_from_nbt(host, data.get(&k.into())?))
        .filter(Filter::is_filter_item)
        .filter_map(|f| filters::filter_stack(host, &f))
        .collect()
}

/// `BrassDiodeBlockEntity.getProgress` of a diode riding a structure.
pub(super) fn diode_progress(data: &Compound) -> f32 {
    match data.get(&DIODE.into()) {
        Some(Tag::IntArray(v)) if v.len() == 2 => {
            let max = v[1].max(2);
            v[0].clamp(0, max) as f32 / max as f32
        }
        _ => 0.0,
    }
}

/// The frequencies a link riding a structure carried.
pub(super) fn link_key(data: &Compound) -> Option<create_engine::link::Key> {
    let Some(Tag::List(l)) = data.get(&LINK.into()) else {
        return None;
    };
    match l.as_slice() {
        [Tag::String(a), Tag::String(b)] => Some((a.to_string_lossy(), b.to_string_lossy())),
        _ => None,
    }
}

/// A smart observer from the filter and countdown it carried, or none when it carried nothing.
fn observer_from(
    data: &Compound,
    now: i64,
    filter: impl Fn(&Tag) -> Option<Filter>,
) -> Option<Observer> {
    let tag = data.get(&OBSERVER.into());
    let left = match data.get(&OBSERVER_OFF.into()) {
        Some(Tag::Int(left)) => *left,
        _ => 0,
    };
    (tag.is_some() || left > 0).then(|| super::saved::observer(tag.and_then(filter), left, now))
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
                let l = super::saved::lever(state, left, now);
                with_world(|w| w.dims[dim].levers.read(pos, l));
            }
        }
        Block::ContentObserver => {
            if let Some(o) = observer_from(data, now, |t| filters::filter_from_nbt(host, t)) {
                with_world(|w| w.dims[dim].detectors.read_observer(pos, o));
            }
        }
        Block::StockpileSwitch => {
            let Some(&v) = ints(SWITCH).and_then(|v| <&[i32; 6]>::try_from(v).ok()) else {
                return;
            };
            let s = super::saved::switch_from_packed(v, filter(SWITCH_FILTER));
            with_world(|w| w.dims[dim].detectors.read_switch(pos, s));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use create_engine::observe::Switch;

    #[test]
    fn lever_timer_survives_extreme_game_times() {
        use super::super::saved::change_timer;
        let at = |due| create_engine::lever::Lever { state: 0, due };
        assert_eq!(change_timer(&at(Some(i64::MAX)), i64::MIN), 15);
        assert_eq!(change_timer(&at(Some(i64::MIN)), i64::MAX), 0);
        assert_eq!(change_timer(&at(Some(110)), 100), 10);
        assert_eq!(change_timer(&at(None), i64::MAX), 0);
    }

    #[test]
    fn observer_without_its_key_is_not_read() {
        let stub = |_: &Tag| Some(Filter::item("minecraft:stone"));
        assert!(observer_from(&Compound::new(), 0, stub).is_none());
        let data = Compound::from([(OBSERVER.into(), Tag::Byte(0))]);
        assert!(observer_from(&data, 0, stub).is_some_and(|o| o.filter.is_some()));
        assert!(observer_from(&data, 0, |_| None).is_some_and(|o| o.filter.is_none()));
        let lit = Compound::from([(OBSERVER_OFF.into(), Tag::Int(4))]);
        assert_eq!(observer_from(&lit, 10, stub).unwrap().off_at, Some(14));
    }

    fn legacy(redstone: Compound, now: i64) -> super::super::saved::Saved {
        super::super::saved::redstone_from_nbt(now, &redstone, |_| None)
    }

    /// A lever, observer or switch rides, is saved and sits in an older column under the same
    /// bounds: each goes through `saved`'s one decoder.
    #[test]
    fn carried_saved_and_legacy_countdowns_agree_on_every_cap() {
        use super::super::saved::{lever, observer};
        let now = 1_000;
        for left in [i32::MIN, -1, 0, 1, 15, 16, 64, 65, i32::MAX] {
            let want = observer(None, left, now);
            assert!(want.off_at.is_none_or(|t| t > now && t <= now + 64));
            let nums = Tag::IntArray(vec![1, 2, 3, left]);
            let observers = Compound::from([("nums".into(), nums)]);
            let (_, got, _) = legacy(
                Compound::from([("observers".into(), Tag::Compound(observers))]),
                now,
            );
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].1.off_at, want.off_at, "observer countdown {left}");
            for state in [i32::MIN, -4, 0, 7, 15, 99, i32::MAX] {
                let want = lever(state, left, now);
                assert!(want.state <= 15);
                assert!(want.due.is_none_or(|t| t > now && t <= now + 15));
                let levers = Tag::IntArray(vec![1, 2, 3, state, left]);
                let (got, _, _) = legacy(Compound::from([("levers".into(), levers)]), now);
                assert_eq!(got, vec![([1, 2, 3], want)]);
            }
        }
        let capped = observer(None, i32::MAX, now);
        assert_eq!(capped.off_at, Some(now + 64));
        assert_eq!(lever(0, i32::MAX, now).due, Some(now + 15));
        assert_eq!(observer(None, 0, now).off_at, None);
    }

    #[test]
    fn lever_state_and_timer_survive_extreme_game_times() {
        use super::super::saved::lever;
        let l = lever(7, 15, i64::MAX);
        assert_eq!((l.state, l.due), (7, Some(i64::MAX)));
        let l = lever(99, i32::MAX, i64::MIN);
        assert_eq!((l.state, l.due), (15, Some(i64::MIN + 15)));
        let l = lever(-4, 0, 5);
        assert_eq!((l.state, l.due), (0, None));
        assert_eq!(lever(3, 6, 100).due, Some(106));
    }

    /// A pulley's rope end or another mod's value may be any int, below zero too.
    #[test]
    fn carried_and_legacy_switches_keep_every_amount() {
        use super::super::saved::switch_from_packed;
        let amounts = [i32::MIN, -5, -1, 0, 30, 128, i32::MAX];
        for a in amounts {
            let packed = [a, a, 0b1010, a, a, a];
            let want = switch_from_packed(packed, None);
            assert_eq!((want.on_above, want.level, want.max), (a, a, a));
            let nums = Tag::IntArray(vec![1, 2, 3, a, a, 0b1010, a, a, a]);
            let switches = Compound::from([("nums".into(), nums)]);
            let (_, _, got) = legacy(
                Compound::from([("switches".into(), Tag::Compound(switches))]),
                0,
            );
            assert_eq!(got, vec![([1, 2, 3], want)]);
        }
    }

    #[test]
    fn a_switch_is_read_from_its_packed_settings() {
        let packed = super::super::saved::switch_from_packed;
        let s = packed([-30, -40, 0b1101, -35, -64, -20], None);
        assert_eq!(
            (s.on_above, s.off_below, s.level, s.min, s.max),
            (-30, -40, -35, -64, -20)
        );
        assert_eq!(
            (s.inverted, s.in_stacks, s.state, s.powered),
            (true, false, true, true)
        );
        let s = packed([128, 64, 0, -1, 0, 0], None);
        assert_eq!(s, Switch::default());
        let s = packed([30, 10, 2, 20, 0, 64], None);
        assert_eq!((s.on_above, s.off_below, s.level, s.max), (30, 10, 20, 64));
    }

    /// A lever and a link that left with a structure are gone for who sees their old place.
    #[test]
    fn carried_levers_and_links_are_told_gone() {
        use crate::glue::trains::test_server::TestServer;
        use crate::glue::world::with_test_world;
        use create_engine::{lever, link};
        const PLAYER: u128 = 1;
        const LEVER_AT: [i32; 3] = [3, 64, 3];
        const LINK_AT: [i32; 3] = [5, 64, 3];
        let (mut s, world) = TestServer::with_carts(&[], |_| {});
        with_test_world(world, || {
            s.join(PLAYER);
            s.online.push(PLAYER);
            with_world(|w| {
                let d = &mut w.dims[0];
                d.levers.placed(LEVER_AT);
                d.levers.shown.clear();
                let key = ("minecraft:coal".into(), "minecraft:stick".into());
                d.links.links.insert(
                    LINK_AT,
                    link::Link {
                        key,
                        ..Default::default()
                    },
                );
            });
            let mut data = Compound::new();
            carry_out(&s.level(), LEVER_AT, Block::AnalogLever, &mut data);
            carry_out(&s.level(), LINK_AT, Block::RedstoneLink, &mut data);
            super::super::detectors::tick_detectors(&mut s.level());
            super::super::ticks::tick_links(&mut s.level());
            let on = |c: &str| s.sent.iter().find(|m| m.1 == c).map(|m| m.2.clone());
            let levers = lever::decode(&on(lever::CHANNEL).expect("levers told")).unwrap();
            assert_eq!((levers[0].0, levers[0].1), (LEVER_AT, None));
            let links = link::decode(&on(link::CHANNEL).expect("links told"));
            assert_eq!((links[0].0, &links[0].2), (LINK_AT, &link::Key::default()));
        });
    }
}
