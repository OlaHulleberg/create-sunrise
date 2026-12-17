//! What the redstone blocks keep in their block entities: redstone links, brass diodes, analog
//! levers, smart observers and threshold switches. An older version kept them with the column
//! (`links`, `diodes`, `create_redstone`), read once by [`load`].

use crate::glue::entity_data::Entities;
use crate::glue::items::filters;
use crate::glue::server::ServerLevel;
use crate::glue::world::with_world;
use crate::platform::{Compound, Tag};
use create_engine::Block;
use create_engine::filter::Filter;
use create_engine::lever::Lever;
use create_engine::observe::{Observer, Switch};

/// What an older version saved with the column, before the column's blocks are found.
pub(super) fn load(lv: &mut ServerLevel<'_>, data: &Compound) {
    let dim = lv.dim;
    let now = lv.game_time();
    let links = links_from_nbt(data);
    let diodes = diodes_from_nbt(data);
    let redstone = match data.get(&"create_redstone".into()) {
        Some(Tag::Compound(c)) => Some(redstone_from_nbt(now, c, |t| filter_from_nbt(lv, t))),
        _ => None,
    };
    with_world(|w| {
        if !links.is_empty() {
            w.load_links(dim, links.into_iter());
        }
        if !diodes.is_empty() {
            w.load_diodes(dim, diodes.into_iter());
        }
        if let Some((levers, observers, switches)) = redstone {
            let d = &mut w.dims[dim];
            d.levers.load(levers.into_iter());
            d.detectors
                .load(observers.into_iter(), switches.into_iter());
        }
    });
}

const FREQUENCY_FIRST: &str = "FrequencyFirst";
const FREQUENCY_LAST: &str = "FrequencyLast";
const TRANSMIT: &str = "Transmit";
const STATE: &str = "State";
const SCROLL_VALUE: &str = "ScrollValue";
const CHANGE_TIMER: &str = "ChangeTimer";
const FILTER: &str = "Filter";
const TURN_OFF: &str = "TurnOff";
const SWITCH_KEYS: [&str; 10] = [
    FILTER,
    "OnAboveAmount",
    "OffBelowAmount",
    "Inverted",
    "CurrentAmount",
    "CurrentMinAmount",
    "CurrentMaxAmount",
    "InStacks",
    "Powered",
    "PoweredAfterDelay",
];

/// The keys a redstone block entity of `block` saves.
/// How long a lever, an observer and a diode still wait.
pub(super) fn steady(block: Block, fields: &mut Compound) {
    use crate::glue::entity_data::strip;
    match block {
        Block::AnalogLever => strip(fields, &[CHANGE_TIMER]),
        Block::ContentObserver => strip(fields, &[TURN_OFF]),
        b if create_engine::world::diode_kind(b).is_some() => strip(fields, &[STATE]),
        _ => {}
    }
}

pub(super) fn saved_keys(block: Block) -> &'static [&'static str] {
    match block {
        Block::RedstoneLink => &[FREQUENCY_FIRST, FREQUENCY_LAST, TRANSMIT],
        Block::AnalogLever => &[STATE, CHANGE_TIMER],
        Block::ContentObserver => &[FILTER, TURN_OFF],
        Block::StockpileSwitch => &SWITCH_KEYS,
        b if create_engine::world::diode_kind(b).is_some() => &[STATE, SCROLL_VALUE],
        _ => &[],
    }
}

/// The longest an analog lever's change timer runs (`ChangeTimer`, 0 to 15).
const LEVER_TIMER: i32 = 15;
/// The longest a smart observer's `TurnOff` countdown runs.
const OBSERVER_TIMER: i32 = 64;

/// `AnalogLeverBlockEntity.write`'s `ChangeTimer` at game time `now`.
pub(super) fn change_timer(l: &create_engine::lever::Lever, now: i64) -> i32 {
    l.due.map_or(0, |t| {
        t.saturating_sub(now).clamp(0, i64::from(LEVER_TIMER)) as i32
    })
}

/// `SmartObserverBlockEntity.write`'s `TurnOff` at game time `now`.
pub(super) fn turn_off(o: &create_engine::observe::Observer, now: i64) -> i32 {
    if let Some(n) = o.sustained {
        return i32::from(n);
    }
    o.off_at.map_or(0, |t| {
        t.saturating_sub(now).clamp(0, i64::from(OBSERVER_TIMER)) as i32
    })
}

/// The game time a saved countdown of `left` ticks (at most `cap`) ends, from `now`; none at 0.
fn deadline(now: i64, left: i32, cap: i32) -> Option<i64> {
    (left > 0).then(|| now.saturating_add(i64::from(left.min(cap))))
}

/// A threshold switch's saved amount: `-1` is the floor (no inventory), as `update_level` sets.
fn amount(v: i32) -> i32 {
    v.max(-1)
}

/// The analog lever every path reads (the save loader, the carry path, the older column): a
/// state of 0 to 15 and a change pending while `left` is above 0, ending at most
/// [`LEVER_TIMER`] ticks from `now`.
pub(super) fn lever(state: i32, left: i32, now: i64) -> Lever {
    Lever {
        state: state.clamp(0, 15) as u8,
        due: deadline(now, left, LEVER_TIMER),
    }
}

/// The smart observer every path reads: its filter and a `TurnOff` countdown of `left` ticks
/// (0 for none), ending at most [`OBSERVER_TIMER`] ticks from `now`.
pub(super) fn observer(filter: Option<Filter>, left: i32, now: i64) -> Observer {
    Observer {
        filter,
        sustained: None,
        off_at: deadline(now, left, OBSERVER_TIMER),
    }
}

/// The threshold switch every path reads, once its layout is turned into a [`Switch`]: its
/// levels, bounds and thresholds are item or fluid amounts (`Switch::update_level`, the switch
/// screen's ranges), none below -1 (no inventory read yet).
pub(super) fn switch(s: Switch) -> Switch {
    Switch {
        on_above: amount(s.on_above),
        off_below: amount(s.off_below),
        level: amount(s.level),
        min: amount(s.min),
        max: amount(s.max),
        ..s
    }
}

/// A switch from the packed ints of the carry path and the older column
/// (`on_above, off_below, flags, level, min, max`, flags being inverted, in stacks, state and
/// powered as bits 0 to 3), through [`switch`].
pub(super) fn switch_from_packed(
    [on_above, off_below, flags, level, min, max]: [i32; 6],
    filter: Option<Filter>,
) -> Switch {
    switch(Switch {
        on_above,
        off_below,
        inverted: flags & 1 != 0,
        in_stacks: flags & 2 != 0,
        state: flags & 4 != 0,
        powered: flags & 8 != 0,
        filter,
        level,
        min,
        max,
    })
}

/// The timers [`save`] writes, from the live lever or observer at `pos` at game time `now`.
pub(super) fn live_fields(
    dim: usize,
    now: i64,
    pos: [i32; 3],
    block: Block,
    fields: &mut Compound,
) {
    let left = with_world(|w| {
        let d = &w.dims[dim];
        match block {
            Block::AnalogLever => d
                .levers
                .levers
                .get(&pos)
                .map(|l| (CHANGE_TIMER, change_timer(l, now))),
            Block::ContentObserver => d
                .detectors
                .observers
                .get(&pos)
                .map(|o| (TURN_OFF, turn_off(o, now))),
            _ => None,
        }
    })
    .flatten();
    if let Some((key, left)) = left {
        fields.insert(key.into(), Tag::Int(left));
    }
}

/// `RedstoneLinkBlockEntity.write`, `BrassDiodeBlockEntity.write`,
/// `AnalogLeverBlockEntity.write`, `SmartObserverBlockEntity.write` and
/// `ThresholdSwitchBlockEntity.write` of column `chunk`'s block entities.
pub(super) fn save(lv: &ServerLevel<'_>, chunk: [i32; 2], out: &mut Entities) {
    let dim = lv.dim;
    let now = lv.game_time();
    let Some((links, diodes, levers, (observers, switches))) = with_world(|w| {
        let d = &w.dims[dim];
        (
            w.column_links(dim, chunk[0], chunk[1]),
            w.column_diodes(dim, chunk[0], chunk[1]),
            d.levers.column(chunk[0], chunk[1]),
            d.detectors.column(chunk[0], chunk[1]),
        )
    }) else {
        return;
    };
    for (pos, key, transmit) in links {
        out.entry(pos).or_default().extend([
            (FREQUENCY_FIRST.into(), frequency_to_nbt(&key.0)),
            (FREQUENCY_LAST.into(), frequency_to_nbt(&key.1)),
            (TRANSMIT.into(), Tag::Int(transmit)),
        ]);
    }
    for (pos, state, max) in diodes {
        out.entry(pos).or_default().extend([
            (STATE.into(), Tag::Int(state)),
            (SCROLL_VALUE.into(), Tag::Int(max)),
        ]);
    }
    for (pos, l) in levers {
        let left = change_timer(&l, now);
        out.entry(pos).or_default().extend([
            (STATE.into(), Tag::Int(i32::from(l.state))),
            (CHANGE_TIMER.into(), Tag::Int(left)),
        ]);
    }
    for (pos, o) in observers {
        let left = turn_off(&o, now);
        out.entry(pos).or_default().extend([
            (FILTER.into(), filter_to_nbt(lv, o.filter.as_ref())),
            (TURN_OFF.into(), Tag::Int(left)),
        ]);
    }
    for (pos, x) in switches {
        let flag = |b: bool| Tag::Byte(i8::from(b));
        out.entry(pos)
            .or_default()
            .extend(SWITCH_KEYS.into_iter().map(Into::into).zip([
                filter_to_nbt(lv, x.filter.as_ref()),
                Tag::Int(x.on_above),
                Tag::Int(x.off_below),
                flag(x.inverted),
                Tag::Int(x.level),
                Tag::Int(x.min),
                Tag::Int(x.max),
                flag(x.in_stacks),
                flag(x.state),
                flag(x.powered),
            ]));
    }
}

/// The `read`s of the block entities [`save`] writes.
pub(super) fn load_entity(lv: &mut ServerLevel<'_>, pos: [i32; 3], block: Block, tag: &Compound) {
    let dim = lv.dim;
    let now = lv.game_time();
    let int = |k: &str| match tag.get(&k.into()) {
        Some(Tag::Int(v)) => *v,
        _ => 0,
    };
    let flag = |k: &str| matches!(tag.get(&k.into()), Some(Tag::Byte(b)) if *b != 0);
    let filter =
        |lv: &ServerLevel<'_>| tag.get(&FILTER.into()).and_then(|t| filter_from_nbt(lv, t));
    match block {
        Block::RedstoneLink => {
            let key = (
                key_from_nbt(Some(&*lv.host), tag.get(&FREQUENCY_FIRST.into())),
                key_from_nbt(Some(&*lv.host), tag.get(&FREQUENCY_LAST.into())),
            );
            let transmit = int(TRANSMIT).clamp(0, 15);
            with_world(|w| w.read_link(dim, pos, key, transmit));
        }
        Block::AnalogLever => {
            let lever = lever(int(STATE), int(CHANGE_TIMER), now);
            with_world(|w| w.dims[dim].levers.read(pos, lever));
        }
        Block::ContentObserver => {
            let o = observer(filter(lv), int(TURN_OFF), now);
            with_world(|w| w.dims[dim].detectors.read_observer(pos, o));
        }
        Block::StockpileSwitch => {
            let s = switch(Switch {
                on_above: int(SWITCH_KEYS[1]),
                off_below: int(SWITCH_KEYS[2]),
                inverted: flag(SWITCH_KEYS[3]),
                level: int(SWITCH_KEYS[4]),
                min: int(SWITCH_KEYS[5]),
                max: int(SWITCH_KEYS[6]),
                in_stacks: flag(SWITCH_KEYS[7]),
                state: flag(SWITCH_KEYS[8]),
                powered: flag(SWITCH_KEYS[9]),
                filter: filter(lv),
            });
            with_world(|w| w.dims[dim].detectors.read_switch(pos, s));
        }
        b if create_engine::world::diode_kind(b).is_some() => {
            let (state, max) = (int(STATE), int(SCROLL_VALUE));
            with_world(|w| w.read_diode(dim, pos, state, max));
        }
        _ => {}
    }
}

/// `BlockPos.asLong()` for `LastKnownPosition`.
pub(super) fn pos_as_long([x, y, z]: [i32; 3]) -> i64 {
    (i64::from(x) & 0x3FF_FFFF) << 38 | (i64::from(z) & 0x3FF_FFFF) << 12 | (i64::from(y) & 0xFFF)
}

/// Encodes a frequency key (`id` or `id#hex` from `logistics::items::key_of`) into an `ItemStack`
/// NBT compound without needing the item registry.
pub(super) fn key_to_nbt(item: &str) -> Tag {
    if item.is_empty() {
        return Tag::Compound(Compound::new());
    }
    if let Some((_, hex)) = item.split_once('#')
        && hex.len().is_multiple_of(2)
        && let Some(bytes) = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
            .collect::<Option<Vec<u8>>>()
        && let Ok((Tag::Compound(mut c), _)) = Tag::from_network_bytes(&bytes, None)
    {
        c.entry("count".into()).or_insert(Tag::Int(1));
        return Tag::Compound(c);
    }
    // A potion named by its contents is saved as the bottle item holding them, as Java saves
    // one, so the id is always a real item id.
    if let Some((bottle, contents)) = create_engine::tank::split_potion_item(item)
        && let Some(contents) = create_engine::potion::Contents::decode(contents)
        && let Some(potion) = crate::glue::logistics::items::contents_tag(&contents)
    {
        return Tag::Compound(Compound::from([
            ("id".into(), Tag::String(bottle.into())),
            (
                "components".into(),
                Tag::Compound(Compound::from([(
                    "minecraft:potion_contents".into(),
                    potion,
                )])),
            ),
            ("count".into(), Tag::Int(1)),
        ]));
    }
    Tag::Compound(Compound::from([
        ("id".into(), Tag::String(item.into())),
        ("count".into(), Tag::Int(1)),
    ]))
}

/// Decodes a saved frequency stack compound (`FrequencyFirst` / `FrequencyLast`) into the key
/// `logistics::items::key_of` names it by, without needing the item registry: the saved `id`,
/// and its components' network bytes after `#`. A stack whose only component is its potion
/// contents is named by its potion, as `key_of` does. With `host`, the stack is parsed and its
/// colour (`minecraft:dyed_color`) kept exactly.
pub(super) fn key_from_nbt(host: Option<&dyn crate::platform::Host>, tag: Option<&Tag>) -> String {
    let Some(Tag::Compound(c)) = tag else {
        return String::new();
    };
    if c.is_empty() {
        return String::new();
    }
    if let Some(host) = host
        && c.contains_key(&"components".into())
        && let Some(stack) = crate::platform::ItemStack::from_nbt(host, c)
    {
        return super::frequency_key(host, Some(&stack));
    }
    let id = match c.get(&"id".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => return String::new(),
    };
    let Some(Tag::Compound(components)) = c.get(&"components".into()) else {
        return id;
    };
    // The saved compound is the stack's network encoding with `count` added back by
    // `key_to_nbt`; removing it and encoding again gives the same bytes `key_of` hex-encodes.
    let mut nbt = c.clone();
    nbt.remove(&"count".into());
    let Ok(bytes) = Tag::Compound(nbt).to_network_bytes() else {
        return id;
    };
    if bytes.is_empty() {
        return id;
    }
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let potion = potion_name_from_nbt(&id, components);
    if components.len() == 1
        && components.contains_key(&"minecraft:potion_contents".into())
        && let Some(potion) = potion
    {
        return potion;
    }
    format!("{}#{hex}", potion.unwrap_or(id))
}

/// The name `key_of` gives a potion stack of `id` (`tank::potion_item`): the item and its
/// `potion_contents` (none when absent), without the item registry. None for other items.
fn potion_name_from_nbt(id: &str, components: &Compound) -> Option<String> {
    create_engine::tank::Bottle::of_item(id)?;
    let contents = components
        .get(&"minecraft:potion_contents".into())
        .map(crate::glue::logistics::items::contents_of_tag)
        .unwrap_or_default();
    Some(create_engine::tank::potion_item(id, &contents.encode()))
}

/// `LinkBehaviour.write`'s frequency slot: the item's stack, empty for none.
fn frequency_to_nbt(item: &str) -> Tag {
    key_to_nbt(item)
}

/// The `links` an older version saved with a column.
fn links_from_nbt(data: &Compound) -> Vec<([i32; 3], (create_engine::link::Key, i32))> {
    let Some(Tag::List(list)) = data.get(&"links".into()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|b| {
            let Tag::Compound(b) = b else { return None };
            let Some(Tag::IntArray(pos)) = b.get(&"pos".into()) else {
                return None;
            };
            let item = |k: &str| match b.get(&k.into()) {
                Some(Tag::String(s)) => s.to_string_lossy(),
                _ => String::new(),
            };
            Some((
                [*pos.first()?, *pos.get(1)?, *pos.get(2)?],
                (
                    (item("FrequencyFirst"), item("FrequencyLast")),
                    (*pos.get(3)?).clamp(0, 15),
                ),
            ))
        })
        .collect()
}

/// The `diodes` an older version saved with a column: position, then `State` and the delay.
fn diodes_from_nbt(data: &Compound) -> Vec<([i32; 3], (i32, i32))> {
    let Some(Tag::IntArray(v)) = data.get(&"diodes".into()) else {
        return Vec::new();
    };
    v.as_chunks::<5>()
        .0
        .iter()
        .map(|c| ([c[0], c[1], c[2]], (c[3], c[4])))
        .collect()
}

/// A detector's filter as saved: its stack (`filters::filter_to_nbt`), or "" for none.
fn filter_to_nbt(lv: &ServerLevel<'_>, f: Option<&Filter>) -> Tag {
    f.and_then(|f| filters::filter_to_nbt(&*lv.host, f))
        .unwrap_or_else(|| Tag::String("".into()))
}

/// What `filter_to_nbt` wrote, read as a filter item is (`filters::filter_from_nbt`).
fn filter_from_nbt(lv: &ServerLevel<'_>, tag: &Tag) -> Option<Filter> {
    filters::filter_from_nbt(&*lv.host, tag)
}

pub(super) type Saved = (
    Vec<([i32; 3], Lever)>,
    Vec<([i32; 3], Observer)>,
    Vec<([i32; 3], Switch)>,
);

/// The `create_redstone` an older version saved with the column, for the blocks found as the
/// column loads (at game time `now`).
pub(super) fn redstone_from_nbt(
    now: i64,
    data: &Compound,
    filter_of: impl Fn(&Tag) -> Option<Filter>,
) -> Saved {
    let part = |key: &str| -> Option<(Vec<i32>, Vec<Option<Filter>>)> {
        let Some(Tag::Compound(c)) = data.get(&key.into()) else {
            return None;
        };
        let nums = match c.get(&"nums".into()) {
            Some(Tag::IntArray(v)) => v.clone(),
            _ => return None,
        };
        let filters = match c.get(&"filters".into()) {
            Some(Tag::List(l)) => l.iter().map(&filter_of).collect(),
            _ => Vec::new(),
        };
        Some((nums, filters))
    };
    let levers = match data.get(&"levers".into()) {
        Some(Tag::IntArray(v)) => v
            .as_chunks::<5>()
            .0
            .iter()
            .map(|c| ([c[0], c[1], c[2]], lever(c[3], c[4], now)))
            .collect(),
        _ => Vec::new(),
    };
    let observers = part("observers")
        .map(|(nums, filters)| {
            nums.as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let o = observer(filters.get(i).cloned().flatten(), c[3], now);
                    ([c[0], c[1], c[2]], o)
                })
                .collect()
        })
        .unwrap_or_default();
    let switches = part("switches")
        .map(|(nums, filters)| {
            nums.as_chunks::<9>()
                .0
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let filter = filters.get(i).cloned().flatten();
                    let s = switch_from_packed([c[3], c[4], c[5], c[6], c[7], c[8]], filter);
                    ([c[0], c[1], c[2]], s)
                })
                .collect()
        })
        .unwrap_or_default();
    (levers, observers, switches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_keys_round_trip_through_nbt_without_a_host() {
        let dyed = {
            let c = Compound::from([
                ("id".into(), Tag::String("minecraft:leather_boots".into())),
                (
                    "components".into(),
                    Tag::Compound(Compound::from([(
                        "minecraft:dyed_color".into(),
                        Tag::Compound(Compound::from([("rgb".into(), Tag::Int(0xFF0000))])),
                    )])),
                ),
            ]);
            let bytes = Tag::Compound(c).to_network_bytes().unwrap();
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            format!("minecraft:leather_boots#{hex}")
        };
        let potion = create_engine::tank::potion_item("minecraft:potion", "minecraft:swiftness");
        for key in ["minecraft:coal", dyed.as_str(), potion.as_str()] {
            let saved = key_to_nbt(key);
            assert_eq!(key_from_nbt(None, Some(&saved)), key, "{key}");
            assert_eq!(
                key_from_nbt(None, Some(&key_to_nbt(&key_from_nbt(None, Some(&saved))))),
                key
            );
        }
        assert_eq!(key_from_nbt(None, None), "");
        assert_eq!(
            key_from_nbt(None, Some(&Tag::Compound(Compound::new()))),
            ""
        );
    }

    #[test]
    fn timers_saturate_on_extreme_game_times() {
        let lever = |due| Lever { state: 0, due };
        assert_eq!(change_timer(&lever(Some(i64::MAX)), i64::MIN), 15);
        assert_eq!(change_timer(&lever(Some(i64::MIN)), i64::MAX), 0);
        assert_eq!(change_timer(&lever(Some(10)), 4), 6);
        assert_eq!(change_timer(&lever(None), 4), 0);
        let observer = |off_at| Observer {
            filter: None,
            sustained: None,
            off_at,
        };
        assert_eq!(turn_off(&observer(Some(i64::MAX)), i64::MIN), 64);
        assert_eq!(turn_off(&observer(Some(i64::MIN)), i64::MAX), 0);
        assert_eq!(turn_off(&observer(Some(30)), 10), 20);
    }

    #[test]
    fn deadlines_saturate_and_cap() {
        assert_eq!(deadline(i64::MAX, 15, 15), Some(i64::MAX));
        assert_eq!(deadline(i64::MIN, i32::MAX, 15), Some(i64::MIN + 15));
        assert_eq!(deadline(100, 200, 64), Some(164));
        assert_eq!(deadline(100, 0, 64), None);
        assert_eq!(deadline(100, i32::MIN, 64), None);
    }

    #[test]
    fn switch_amounts_floor_at_minus_one() {
        assert_eq!(amount(i32::MIN), -1);
        assert_eq!(amount(-2), -1);
        assert_eq!(amount(-1), -1);
        assert_eq!(amount(0), 0);
        assert_eq!(amount(i32::MAX), i32::MAX);
    }
}
