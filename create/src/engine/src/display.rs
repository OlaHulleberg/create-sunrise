//! Create's display links (`DisplayLinkBlock`, `DisplayLinkBlockEntity`, `DisplaySource`,
//! `DisplayTarget` and their subclasses), the targets they write to (nixie tubes, signs, display
//! boards: `NixieTubeBlockEntity`, `FlapDisplayBlockEntity`, `FlapDisplayLayout`,
//! `FlapDisplaySection`) and the text each source makes, formatted as Create formats it.
//!
//! A link refreshes only when its source's interval comes round or a signal ends (no counter
//! ticks per link): the links keep the game tick each one is next due at, sorted.

use crate::Block;
use crate::kinetics::Dir;
use crate::outline::Corners;
use std::collections::{BTreeSet, HashMap};

/// Nixie tubes' and display boards' text, server to clients.
pub const CHANNEL: &str = "create:display";

// ---------------------------------------------------------------------------------------------
// Language

/// English text from Create's generated `en_us.json` (MIT), for pure engine tests.
#[cfg(test)]
fn en_us(key: &str) -> Option<&'static str> {
    Some(match key {
        "create.generic.unit.rpm" => "RPM",
        "create.generic.unit.stress" => "su",
        "create.generic.daytime.am" => "am",
        "create.generic.daytime.pm" => "pm",
        "create.flap_display.cycles.alphabet" => {
            " ;A;B;C;D;E;F;G;H;I;J;K;L;M;N;O;P;Q;R;S;T;U;V;X;Y;Z"
        }
        "create.flap_display.cycles.numeric" => " ;0;1;2;3;4;5;6;7;8;9",
        "create.flap_display.cycles.instant" => " ; ",
        "create.flap_display.cycles.pixel" => "\u{2588};\u{2593};\u{2592}",
        "create.display_source.kinetic_speed" => "Rotation Speed (RPM)",
        "create.display_source.kinetic_stress" => "Network Stress",
        "create.display_source.redstone_power" => "Redstone Power",
        "create.display_source.time_of_day" => "Time of Day",
        "create.display_source.stop_watch" => "Stopwatch",
        "create.display_source.combine_item_names" => "Combine Item Names",
        "create.display_source.nixie_tube" => "Copy Nixie Tubes",
        "create.display_source.count_items" => "Amount of matching Items",
        "create.display_source.list_items" => "List matching Items",
        "create.display_source.fluid_amount" => "Amount of matching Fluids",
        "create.display_source.list_fluids" => "List matching Fluids",
        "create.display_source.fill_level" => "Container Fill Level",
        "create.display_source.fill_level.display" => "Display Format",
        "create.display_source.fill_level.percent" => "Percent",
        "create.display_source.fill_level.progress_bar" => "Progress Bar",
        "create.display_source.entity_name" => "Entity Name",
        "create.display_source.accumulate_items" => "Accumulate Item Count",
        "create.display_source.max_enchant_level" => "Max Enchanting Cost",
        "create.display_source.item_throughput" => "Item Throughput",
        "create.display_source.item_throughput.interval" => "Interval",
        "create.display_source.item_throughput.interval.second" => "per Second",
        "create.display_source.item_throughput.interval.minute" => "per Minute",
        "create.display_source.item_throughput.interval.hour" => "per Hour",
        "create.display_source.value_list.display" => "Value Display",
        "create.display_source.value_list.shortened" => "Shortened",
        "create.display_source.value_list.full_number" => "Full Number",
        "create.display_source.value_list.thousand" => "k",
        "create.display_source.value_list.million" => "m",
        "create.generic.unit.millibuckets" => "mB",
        "create.generic.unit.buckets" => "B",
        "create.flap_display.cycles.shortened_numbers" => " ;K;M",
        "create.flap_display.cycles.fluid_units" => "mB;B ",
        "create.display_link.success" => "Successfully bound to targeted position",
        "create.display_link.invalid" => "Link has no valid target, try placing it again",
        "create.display_link.too_far" => "Targeted position is too far from here",
        "create.display_link.no_source" => "Not a Display Source",
        "create.display_source.boiler_status" => "Boiler Status",
        "create.display_source.boiler.not_enough_space" => "Not enough space ",
        "create.display_source.boiler.for_boiler_status" => "for Boiler Status",
        "create.display_source.current_floor" => "Elevator Location",
        "create.display_source.train_status" => "Train Schedule Status",
        "create.display_source.observed_train_name" => "Detected Train Name",
        "create.display_source.read_package_address" => "Read Package Address",
        "create.display_source.station_summary" => "Train Station Summary",
        "create.display_source.station_summary.filter" => "Station name filter",
        "create.display_source.station_summary.minutes" => " min",
        "create.display_source.station_summary.now" => "now",
        "create.display_source.station_summary.platform_column" => "Platform column size",
        "create.display_source.station_summary.seconds" => "%1$ss",
        "create.display_source.station_summary.train_name_column" => "Train column size",
        "create.display_source.gauge_status" => "Factory gauge status",
        "create.flap_display.cycles.arrival_time" => "   ; min;now;15s;30s;45s",
        "create.train.unnamed" => "Unnamed Train",
        "create.boiler.status" => "Boiler Status:  %1$s",
        "create.boiler.status_short" => "Boiler:  %1$s",
        "create.boiler.passive" => "Passive",
        "create.boiler.idle" => "Idle",
        "create.boiler.max_lvl" => "Max",
        "create.boiler.lvl" => "Lvl %1$s",
        "create.boiler.size" => "Size",
        "create.boiler.size_dots" => "....... ",
        "create.boiler.water" => "Water",
        "create.boiler.water_dots" => "... ",
        "create.boiler.heat" => "Heat",
        "create.boiler.heat_dots" => "...... ",
        "create.schedule.condition.delay.status" => "Departs in %1$s",
        "create.schedule.condition.idle.status" => "Cargo Idle for %1$s",
        "create.schedule.condition.player_count.status" => "Passengers: %1$s/%2$s",
        "create.schedule.condition.powered.status" => "Waiting for redstone",
        "create.schedule.condition.threshold.status" => "Cargo: %1$s/%2$s %3$s",
        "create.schedule.condition.threshold.items" => "Items",
        "create.schedule.condition.threshold.stacks" => "Stacks",
        "create.schedule.condition.threshold.buckets" => "Buckets",
        "create.schedule.condition.time_of_day.status" => "Departs at ",
        "create.schedule.condition.time_of_day.digital_format" => "%1$s:%3$s %4$s",
        "create.generic.daytime.minute" => "Minute",
        "create.generic.daytime.second" => "Second",
        "create.generic.unit.minutes" => "Minutes",
        "create.generic.unit.seconds" => "Seconds",
        _ => return None,
    })
}

/// A component resolved in the game's language, with its key and literal arguments.
pub type Resolve<'a> = &'a dyn Fn(&str, &[&str]) -> String;

/// Lang lookups: the game's language first (`resolve`), else en_us, else the key itself
/// (`Component.translatable` of an unknown key).
pub struct Lang<'a> {
    pub resolve: Resolve<'a>,
}

impl Lang<'_> {
    #[cfg(test)]
    const EN_US: Lang<'static> = Lang {
        resolve: &|key, args| {
            args.iter()
                .enumerate()
                .fold(en_us(key).unwrap_or(key).to_owned(), |text, (i, arg)| {
                    text.replace(&format!("%{}$s", i + 1), arg)
                })
        },
    };

    pub fn get(&self, key: &str) -> String {
        self.format(key, &[])
    }

    pub fn format(&self, key: &str, args: &[&str]) -> String {
        (self.resolve)(key, args)
    }
}

/// `CreateLang.number` (`LangNumberFormat.format`): `Mth.equal(d, 0)` reads as 0, then grouped
/// thousands and at most two decimals.
pub fn number(v: f64) -> String {
    let v = if (v as f32).abs() < 1.0e-5 { 0.0 } else { v };
    crate::gauge::number(v)
}

// ---------------------------------------------------------------------------------------------
// Sources

/// The display sources the port has the blocks for (`AllDisplaySources`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    KineticSpeed,
    KineticStress,
    RedstonePower,
    TimeOfDay,
    StopWatch,
    ItemNames,
    NixieTube,
    CountItems,
    ListItems,
    CountFluids,
    ListFluids,
    FillLevel,
    EntityName,
    AccumulateItems,
    ItemThroughput,
    EnchantPower,
    /// A fluid tank's boiler (`BoilerDisplaySource`).
    Boiler,
    /// An elevator contact's floor (`CurrentFloorDisplaySource`).
    CurrentFloor,
    /// A station's train's schedule status (`TrainStatusDisplaySource`).
    TrainStatus,
    /// A track observer's train (`ObservedTrainNameSource`).
    ObservedTrainName,
    /// A smart observer's package's address (`PackageAddressDisplaySource`).
    PackageAddress,
    /// The trains coming to stations (`StationSummaryDisplaySource`).
    StationSummary,
    /// The factory gauges a link is joined to (`FactoryGaugeDisplaySource`).
    GaugeStatus,
    /// A scoreboard objective's holders and scores (`ScoreboardDisplaySource`).
    Scoreboard,
    /// The players' death counts (`DeathCounterDisplaySource`).
    DeathCount,
    /// Another mod's display source (`create::api::display::register_source`).
    Addon,
}

impl Source {
    pub const ALL: [Source; 26] = [
        Source::KineticSpeed,
        Source::KineticStress,
        Source::RedstonePower,
        Source::TimeOfDay,
        Source::StopWatch,
        Source::ItemNames,
        Source::NixieTube,
        Source::CountItems,
        Source::ListItems,
        Source::CountFluids,
        Source::ListFluids,
        Source::FillLevel,
        Source::EntityName,
        Source::AccumulateItems,
        Source::ItemThroughput,
        Source::EnchantPower,
        Source::Boiler,
        Source::CurrentFloor,
        Source::TrainStatus,
        Source::ObservedTrainName,
        Source::PackageAddress,
        Source::StationSummary,
        Source::GaugeStatus,
        Source::Scoreboard,
        Source::DeathCount,
        Source::Addon,
    ];

    /// Its registry id's path (`create:<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Source::KineticSpeed => "kinetic_speed",
            Source::KineticStress => "kinetic_stress",
            Source::RedstonePower => "redstone_power",
            Source::TimeOfDay => "time_of_day",
            Source::StopWatch => "stopwatch",
            Source::ItemNames => "item_names",
            Source::NixieTube => "nixie_tube",
            Source::CountItems => "count_items",
            Source::ListItems => "list_items",
            Source::CountFluids => "count_fluids",
            Source::ListFluids => "list_fluids",
            Source::FillLevel => "fill_level",
            Source::EntityName => "entity_name",
            Source::AccumulateItems => "accumulate_items",
            Source::ItemThroughput => "item_throughput",
            Source::EnchantPower => "enchant_power",
            Source::Boiler => "boiler",
            Source::CurrentFloor => "current_floor",
            Source::TrainStatus => "train_status",
            Source::ObservedTrainName => "observed_train_name",
            Source::PackageAddress => "read_package_address",
            Source::StationSummary => "station_summary",
            Source::GaugeStatus => "gauge_status",
            Source::Scoreboard => "scoreboard",
            Source::DeathCount => "death_count",
            Source::Addon => "addon",
        }
    }

    /// `DisplaySource.get`: by id, with or without `create:`, legacy names included.
    pub fn from_id(id: &str) -> Option<Source> {
        let id = id.strip_prefix("create:").unwrap_or(id);
        Source::ALL.into_iter().find(|s| s.id() == id).or(match id {
            "redstone_power_display_source" => Some(Source::RedstonePower),
            "enchant_power_display_source" => Some(Source::EnchantPower),
            "nixie_tube_source" => Some(Source::NixieTube),
            "belt_source_combine_item_names"
            | "depot_source_combine_item_names"
            | "weighted_ejector_source_combine_item_names" => Some(Source::ItemNames),
            "cuckoo_clock_source_time_of_day" => Some(Source::TimeOfDay),
            "cuckoo_clock_source_stop_watch" => Some(Source::StopWatch),
            "speedometer_source_kinetic_speed" => Some(Source::KineticSpeed),
            "stressometer_source_kinetic_stress" => Some(Source::KineticStress),
            "content_observer_source_count_items" => Some(Source::CountItems),
            "content_observer_source_list_items" => Some(Source::ListItems),
            "content_observer_source_count_fluids" => Some(Source::CountFluids),
            "content_observer_source_list_fluids" => Some(Source::ListFluids),
            "stockpile_switch_source_fill_level" => Some(Source::FillLevel),
            _ if id.ends_with("_seat_source_entity_name") => Some(Source::EntityName),
            "andesite_tunnel_source_accumulate_items" | "brass_tunnel_source_accumulate_items" => {
                Some(Source::AccumulateItems)
            }
            "andesite_tunnel_source_item_throughput" | "brass_tunnel_source_item_throughput" => {
                Some(Source::ItemThroughput)
            }
            "fluid_tank_source_boiler_status" => Some(Source::Boiler),
            "elevator_contact_source_current_floor" => Some(Source::CurrentFloor),
            "track_station_source_station_summary" => Some(Source::StationSummary),
            "track_station_source_train_status" => Some(Source::TrainStatus),
            "track_observer_source_observed_train_name" => Some(Source::ObservedTrainName),
            "factory_gauge_source_gauge_status" => Some(Source::GaugeStatus),
            "scoreboard_display_source" => Some(Source::Scoreboard),
            "death_count_display_source" => Some(Source::DeathCount),
            _ => None,
        })
    }

    /// `getName`'s lang key (`create.display_source.` + `getTranslationKey`).
    pub fn name_key(self) -> &'static str {
        match self {
            Source::KineticSpeed => "create.display_source.kinetic_speed",
            Source::KineticStress => "create.display_source.kinetic_stress",
            Source::RedstonePower => "create.display_source.redstone_power",
            Source::TimeOfDay => "create.display_source.time_of_day",
            Source::StopWatch => "create.display_source.stop_watch",
            Source::ItemNames => "create.display_source.combine_item_names",
            Source::NixieTube => "create.display_source.nixie_tube",
            Source::CountItems => "create.display_source.count_items",
            Source::ListItems => "create.display_source.list_items",
            Source::CountFluids => "create.display_source.fluid_amount",
            Source::ListFluids => "create.display_source.list_fluids",
            Source::FillLevel => "create.display_source.fill_level",
            Source::EntityName => "create.display_source.entity_name",
            Source::AccumulateItems => "create.display_source.accumulate_items",
            Source::ItemThroughput => "create.display_source.item_throughput",
            Source::EnchantPower => "create.display_source.max_enchant_level",
            Source::Boiler => "create.display_source.boiler_status",
            Source::CurrentFloor => "create.display_source.current_floor",
            Source::TrainStatus => "create.display_source.train_status",
            Source::ObservedTrainName => "create.display_source.observed_train_name",
            Source::PackageAddress => "create.display_source.read_package_address",
            Source::StationSummary => "create.display_source.station_summary",
            Source::GaugeStatus => "create.display_source.gauge_status",
            Source::Scoreboard => "create.display_source.scoreboard",
            Source::DeathCount => "create.display_source.player_deaths",
            Source::Addon => "create.display_source.addon",
        }
    }

    /// `getPassiveRefreshTicks`: 100, the stopwatch 20, the tunnels' counts 200, a track
    /// observer's train name 400 (every source here resets passively).
    pub fn refresh_ticks(self) -> i64 {
        match self {
            Source::StopWatch => 20,
            Source::ObservedTrainName => 400,
            Source::AccumulateItems | Source::ItemThroughput => 200,
            _ => 100,
        }
    }

    /// `SingleLineDisplaySource.allowsLabeling` (a list, `ValueListDisplaySource`, has no
    /// label).
    pub fn allows_labeling(self, target: Target) -> bool {
        match self {
            Source::NixieTube => target != Target::Nixie,
            Source::ListItems
            | Source::ListFluids
            | Source::GaugeStatus
            | Source::Scoreboard
            | Source::DeathCount => false,
            // No `SingleLineDisplaySource`.
            Source::StationSummary => false,
            // `allowsLabeling` false; the boiler is no `SingleLineDisplaySource`.
            Source::CurrentFloor | Source::TrainStatus | Source::Boiler => false,
            // Unless its line says so ([`AddonLine`]).
            Source::Addon => false,
            _ => true,
        }
    }

    /// Whether it gives one line (`SingleLineDisplaySource`), not a list
    /// (`ValueListDisplaySource`).
    pub fn single_line(self) -> bool {
        !matches!(
            self,
            Source::ListItems
                | Source::ListFluids
                | Source::Boiler
                | Source::StationSummary
                | Source::GaugeStatus
                | Source::Scoreboard
                | Source::DeathCount
                | Source::Addon
        )
    }
}

/// The settings a link's screen gives its source (`sourceConfig`): `Label`, `Directional`
/// (speed), `Mode` (stress, redstone power), `Cycle` (time of day), `StartTime` (stopwatch).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub label: String,
    pub directional: i32,
    pub mode: i32,
    pub cycle: i32,
    pub start_time: Option<i64>,
    /// A list's `Format`: 0 shortens its numbers.
    pub format: i32,
    /// A tunnel's `Collected` items (`AccumulatedItemCountDisplaySource`).
    pub collected: i32,
    /// `ItemThroughputDisplaySource`: its `Interval` (per second, minute, hour) and what it
    /// keeps of the items it was told of.
    pub interval: i32,
    pub throughput: Throughput,
    /// `StationSummaryDisplaySource`: its station name `Filter` (`*` any text: the rest is the
    /// platform), and the train name's and platform's columns (`NameColumn` in percent,
    /// `PlatformColumn` in characters); None until `populateData` sets them.
    pub filter: Option<String>,
    /// `ScoreboardDisplaySource`'s objective name (`Objective`), blank until one is typed.
    pub objective: Option<String>,
    pub name_column: Option<i32>,
    pub platform_column: Option<i32>,
}

/// `ItemThroughputDisplaySource`'s source config: `LastReceived`, `LastReceivedAmount`,
/// `PrevRates` (`POOL_SIZE` of them, -1 unset), `Index`, `Rate` and `Inactive`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Throughput {
    pub last_received: Option<i64>,
    pub last_amount: i32,
    pub rates: Vec<f32>,
    pub index: i32,
    pub rate: Option<f32>,
    pub inactive: bool,
}

/// `ItemThroughputDisplaySource.POOL_SIZE`.
pub const POOL_SIZE: usize = 10;

impl Throughput {
    /// `itemReceived`: `amount` items at game time `now`; the rate is the mean of the last ten
    /// arrivals' items per tick.
    pub fn received(&mut self, amount: i32, now: i64) {
        let Some(previous) = self.last_received else {
            self.last_received = Some(now);
            return;
        };
        if self.rates.len() != POOL_SIZE {
            self.rates = vec![-1.0; POOL_SIZE];
        }
        let index = self.index.rem_euclid(POOL_SIZE as i32) as usize;
        self.rates[index] = (f64::from(amount) / now.wrapping_sub(previous) as f64) as f32;
        let valid: Vec<f32> = self.rates.iter().copied().filter(|r| *r >= 0.0).collect();
        self.rate = (!valid.is_empty()).then(|| valid.iter().sum::<f32>() / valid.len() as f32);
        self.inactive = false;
        self.last_amount = amount;
        self.last_received = Some(now);
        self.index = index as i32 + 1;
    }

    /// `provideLine`: the rate per interval (`20 * 60^interval` ticks); 0 once no items came
    /// for twice the time one stack takes at that rate.
    pub fn line(&mut self, interval: i32, now: i64) -> String {
        if self.inactive {
            return "0".to_owned();
        }
        let ticks = 20.0 * 60f64.powi(interval);
        let rate = f64::from(self.rate.unwrap_or(0.0)) * ticks;
        if rate > 0.0 {
            let diff = now.wrapping_sub(self.last_received.unwrap_or(0)) as i32;
            if diff > 0 && f64::from(diff) > f64::from(self.last_amount) / rate * 2.0 {
                self.inactive = true;
            }
        }
        number(rate)
    }
}

impl Config {
    /// One `Key=value` of the screen; false for a key no source here reads.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let int = || value.parse::<i32>().unwrap_or(0);
        match key {
            "Label" => self.label = value.to_owned(),
            "Directional" => self.directional = int(),
            "Mode" => self.mode = int(),
            "Cycle" => self.cycle = int(),
            "Format" => self.format = int(),
            "Interval" => self.interval = int(),
            "Filter" => self.filter = Some(value.to_owned()),
            "Objective" => self.objective = Some(value.to_owned()),
            "NameColumn" => self.name_column = Some(int()),
            "PlatformColumn" => self.platform_column = Some(int()),
            _ => return false,
        }
        true
    }
}

/// The display targets (`AllDisplayTargets`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Nixie,
    Sign {
        hanging: bool,
    },
    Board,
    /// A lectern's book (`LecternDisplayTarget`): a page a line.
    Lectern,
    /// Another mod's display target (`create::api::display::register_target`).
    Addon,
}

/// `DisplayTargetStats`: rows and columns a target shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub rows: i32,
    pub columns: i32,
}

/// What a source reads from the world at a refresh, typed, so a refresh whose reading didn't
/// change formats nothing.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// A speedometer's speed (None: not a speedometer).
    Speed(Option<f32>),
    /// A stressometer's network stress and capacity.
    Stress(Option<(f32, f32)>),
    /// `max(getDirectSignalTo(source), its POWER property)`.
    Power(i32),
    /// The level's day time, whether its dimension is natural, whether the cuckoo clock turns,
    /// and the two random numbers an unnatural dimension shows (`nextInt(70)`, `nextInt(40)`).
    Time {
        day_time: i64,
        natural: bool,
        running: bool,
        random: [i32; 2],
    },
    /// The game time and whether the cuckoo clock turns.
    Watch { now: i64, running: bool },
    /// Plain-text lines from an addon display source (`create::api::display`).
    Addon(Vec<String>),
    /// The line of an addon's `SingleLineDisplaySource` (None: `EMPTY_LINE`).
    AddonLine(Option<String>, AddonLine),
    /// Each item [`name`] along the line of depots, belts and ejectors (`ItemNameDisplaySource`).
    Names(Vec<String>),
    /// A nixie tube's full text (None: not a nixie tube).
    Nixie(Option<String>),
    /// The matching items an observed inventory holds (None: no inventory).
    Count(Option<i64>),
    /// The matching fluid an observed tank holds, in mB (None: no tank).
    Fluid(Option<i64>),
    /// Amounts and [`name`]s, unsorted (an observed inventory's items or tank's fluids).
    Entries(Vec<(i64, String)>),
    /// A scoreboard's amounts and holder names, unsorted (`ScoreboardDisplaySource`).
    Scores(Vec<(i64, String)>),
    /// A threshold switch's fill level (None: not a switch).
    Fill(Option<f32>),
    /// A line of text (None: `EMPTY_LINE`): the name of who sits on a seat.
    Text(Option<String>),
    /// The game time (a tunnel's counts are kept in the link's config).
    Now(i64),
    /// A fluid tank's boiler (None: not a tank).
    Boiler(Option<BoilerView>),
    /// The arrivals the station summary's filter matches, soonest first and as many as the
    /// board has rows (`GlobalTrainDisplayData.prepare`).
    Summary(Vec<Arrival>),
}

/// What an addon's single-line source is (`create::api::display`), which `Source::Addon` alone
/// doesn't say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AddonLine {
    /// `allowsLabeling`.
    pub labels: bool,
    pub section: AddonSection,
}

/// The board section an addon's line is written in (`createSectionForValue`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddonSection {
    /// `SingleLineDisplaySource`'s.
    #[default]
    Text,
    /// `NumericSingleLineDisplaySource`'s.
    Number,
    /// `PercentOrProgressBarDisplaySource`'s while its bar is active.
    Bar,
}

/// `TrainDeparturePrediction` as the summary shows it: ticks until it is there (-1 unknown),
/// the train's name, the schedule's title and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    pub ticks: i32,
    pub train: String,
    pub title: String,
    pub destination: String,
}

impl Arrival {
    /// `getCompareTicks`.
    fn compare_ticks(&self) -> i32 {
        if self.ticks == -1 {
            i32::MAX
        } else if self.ticks < 200 {
            0
        } else {
            self.ticks
        }
    }
}

/// `GlobalTrainDisplayData.prepare`: the arrivals at destinations matching `filter`, sorted by
/// their time (soon ones together, unknown ones last), then by train name, at most `max`.
pub fn prepare_arrivals(
    by_destination: &HashMap<String, Vec<Arrival>>,
    filter: &str,
    max: usize,
) -> Vec<Arrival> {
    let mut all: Vec<Arrival> = by_destination
        .iter()
        .filter(|(d, _)| crate::schedule::station_matches(filter, d))
        .flat_map(|(_, a)| a.iter().cloned())
        .collect();
    all.sort_by(|a, b| {
        a.compare_ticks()
            .cmp(&b.compare_ticks())
            .then_with(|| plain(&a.train).cmp(&plain(&b.train)))
    });
    all.truncate(max);
    all
}

/// `StationSummaryDisplaySource.provideFlapDisplayText`: each arrival's minutes and time
/// sections, train name, title and (with a `*` in the filter) its platform, padded with empty
/// rows to the board's.
pub fn station_summary_text(
    arrivals: &[Arrival],
    filter: &str,
    rows: i32,
    lang: &Lang,
) -> Vec<Vec<String>> {
    let platform = filter.contains('*');
    let mut list: Vec<Vec<String>> = Vec::new();
    for a in arrivals {
        let mut lines = Vec::new();
        if a.ticks == -1 || a.ticks >= 12000 - 15 * 20 {
            lines.push(" ".to_owned());
            lines.push(" ~ ".to_owned());
        } else if a.ticks < 200 {
            lines.push(" ".to_owned());
            lines.push(lang.get("create.display_source.station_summary.now"));
        } else {
            let mut min = a.ticks / 1200;
            let mut sec = (a.ticks / 20) % 60;
            sec = (sec as f32 / 15.0).ceil() as i32 * 15;
            if sec == 60 {
                min += 1;
                sec = 0;
            }
            lines.push(if min > 0 {
                min.to_string()
            } else {
                " ".to_owned()
            });
            lines.push(if min > 0 {
                lang.get("create.display_source.station_summary.minutes")
            } else {
                lang.format(
                    "create.display_source.station_summary.seconds",
                    &[&sec.to_string()],
                )
            });
        }
        lines.push(a.train.clone());
        lines.push(a.title.clone());
        if platform {
            let mut p = a.destination.clone();
            for part in filter.split('*') {
                if !part.is_empty() {
                    p = p.replace(part, "");
                }
            }
            lines.push(p.replace('*', "?").trim().to_owned());
        }
        list.push(lines);
    }
    let empty: Vec<String> = [" ", " . ", " ", " ", " "]
        .iter()
        .take(if platform { 5 } else { 4 })
        .map(|s| (*s).to_owned())
        .collect();
    while (list.len() as i32) < rows {
        list.push(empty.clone());
    }
    list
}

/// `StationSummaryDisplaySource.loadFlapDisplayLayout` for a board `x_size` wide.
pub fn load_summary_layout(layout: &mut Layout, config: &Config, x_size: i32) {
    let column = config.name_column.unwrap_or(50);
    let column2 = config.platform_column.unwrap_or(3);
    let platform = config.filter.as_deref().unwrap_or("").contains('*');
    let key = format!("StationSummary{column}{platform}{column2}");
    if layout.is_layout(&key) {
        return;
    }
    let time_width = 20.0f32;
    let gap = 8.0f32;
    let mut platform_width = column2 as f32 * MONOSPACE;
    let minutes = Section::new(MONOSPACE, Cycle::Numeric, false, false);
    let time = Section::new(time_width, Cycle::ArrivalTime, true, true);
    let mut total = x_size as f32 * 32.0 - 4.0 - gap * 2.0;
    total = total - time_width - MONOSPACE;
    platform_width = platform_width.min(total - gap);
    platform_width = (platform_width / MONOSPACE) as i32 as f32 * MONOSPACE;
    if platform {
        total = total - gap - platform_width;
    }
    if platform_width == 0.0 && platform {
        total += gap;
    }
    let name_width = ((column as f32 / 100.0) * total / MONOSPACE) as i32;
    let destination_width = ((1.0 - column as f32 / 100.0) * total / MONOSPACE).round() as i32;
    let name = Section::new(
        name_width as f32 * MONOSPACE,
        Cycle::Alphabet,
        false,
        name_width > 0,
    );
    let destination = Section::new(
        destination_width as f32 * MONOSPACE,
        Cycle::Alphabet,
        false,
        platform && destination_width > 0 && platform_width > 0.0,
    );
    let mut sections = vec![minutes, time, name, destination];
    if platform {
        sections.push(Section::new(platform_width, Cycle::Numeric, false, false).right_aligned());
    }
    layout.configure(&key, sections);
}

/// What `BoilerDisplaySource` reads of a boiler (`BoilerData` after `calcMinMaxForSize`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoilerView {
    pub passive: bool,
    pub active_heat: i32,
    pub for_size: i32,
    pub for_water: i32,
}

impl BoilerView {
    /// `getHeatComponent`'s level: 1 while passive.
    fn heat(&self) -> i32 {
        if self.passive { 1 } else { self.active_heat }
    }

    fn min(&self) -> i32 {
        self.heat().min(self.for_water.min(self.for_size))
    }

    fn max(&self) -> i32 {
        self.heat().max(self.for_water.max(self.for_size))
    }

    /// `getHeatLevelTextComponent`.
    fn level_text(&self, lang: &Lang) -> String {
        let level = self.active_heat.min(self.for_water.min(self.for_size));
        // `isPassive()`: after `calcMinMaxForSize`.
        if self.passive && self.for_size > 0 && self.for_water > 0 {
            lang.get("create.boiler.passive")
        } else if level == 0 {
            lang.get("create.boiler.idle")
        } else if level == 18 {
            lang.get("create.boiler.max_lvl")
        } else {
            lang.format("create.boiler.lvl", &[&level.to_string()])
        }
    }

    /// `blockComponent`: the board's blocks.
    fn blocks(&self, level: i32) -> String {
        let (min, max) = (self.min(), self.max());
        let n = |k: i32| k.max(0) as usize;
        format!(
            "{}{}{}",
            "\u{2588}".repeat(n(min)),
            "\u{2592}".repeat(n(level - min)),
            "\u{2591}".repeat(n(max - level))
        )
    }

    /// `barComponent`: the bars, dark green to the minimum, green at it, dark green to the
    /// level, dark red to the maximum, dark grey to the next five (in `coloured` runs).
    fn bars(&self, level: i32) -> String {
        let (min, max) = (self.min(), self.max());
        let run = |k: i32, rgb: u32| coloured(&"|".repeat(k.max(0) as usize), rgb);
        [
            run(min - 1, DARK_GREEN),
            run(i32::from(min > 0), GREEN),
            run(level - min, DARK_GREEN),
            run(max - level, DARK_RED),
            run((18 - max).min((max / 5 + 1) * 5 - max), DARK_GRAY),
        ]
        .concat()
    }

    /// The size, water and heat rows: (label key, level).
    fn rows(&self) -> [(&'static str, i32); 3] {
        [
            ("size", self.for_size),
            ("water", self.for_water),
            ("heat", self.heat()),
        ]
    }
}

/// `TrainStatusDisplaySource.provideLine` for the train at a station: None (`EMPTY_LINE`)
/// without a schedule, paused, not waiting at a station, or on a schedule's last entry that
/// doesn't loop; else `ScheduleRuntime.getWaitingStatus`, the status of the first condition
/// group's current condition (empty when there is none). `day_time` is the level's.
pub fn train_status(
    schedule: Option<&crate::schedule::Schedule>,
    runtime: &crate::schedule::Runtime,
    players: i32,
    day_time: i64,
    lang: &Lang,
) -> Option<String> {
    use crate::schedule::{Condition, Op, State, rotation_ticks};
    let schedule = schedule?;
    if runtime.paused || runtime.state != State::PostTransit {
        return None;
    }
    if runtime.current + 1 == schedule.entries.len() && !schedule.cyclic {
        return None;
    }
    let conditions = &schedule.entries.get(runtime.current)?.conditions;
    let (Some(list), Some(&(progress, time))) = (conditions.first(), runtime.progress.first())
    else {
        return Some(String::new());
    };
    let Some(condition) = list.get(progress) else {
        return Some(String::new());
    };
    let status = |id: &str, args: &[&str]| {
        lang.format(&format!("create.schedule.condition.{id}.status"), args)
    };
    Some(match *condition {
        // TimedWaitCondition.getWaitingStatus.
        Condition::Delay { value, unit } | Condition::Idle { value, unit } => {
            let left = Condition::ticks(value, unit) - time;
            let minutes = left >= 20 * 60;
            let num = if minutes {
                (left as f32 / (20.0 * 60.0)).floor() as i32
            } else {
                ((left as f32 / 100.0).ceil() * 5.0) as i32
            };
            let key = match (minutes, num == 1) {
                (true, true) => "create.generic.daytime.minute",
                (true, false) => "create.generic.unit.minutes",
                (false, true) => "create.generic.daytime.second",
                (false, false) => "create.generic.unit.seconds",
            };
            status(condition.id(), &[&format!("{num} {}", lang.get(key))])
        }
        Condition::PlayerCount { count, .. } => {
            status("player_count", &[&players.to_string(), &count.to_string()])
        }
        Condition::Powered => status("powered", &[]),
        Condition::RedstoneLink { .. } => status("redstone_link", &[]),
        Condition::Unloaded => status("unloaded", &[]),
        // `ItemThresholdCondition.getWaitingStatus` and `FluidThresholdCondition`'s: empty until the
        // cargo was counted.
        Condition::ItemThreshold { op, threshold, .. }
        | Condition::FluidThreshold { op, threshold, .. } => {
            let Some(counted) = runtime.counted else {
                return Some(String::new());
            };
            let wants = match op {
                Op::Greater => threshold.wrapping_add(1),
                Op::Less => threshold.wrapping_sub(1),
                Op::Equal => threshold,
            };
            let unit = match *condition {
                Condition::ItemThreshold { stacks: true, .. } => "stacks",
                Condition::ItemThreshold { .. } => "items",
                _ => "buckets",
            };
            let unit = lang.get(&format!("create.schedule.condition.threshold.{unit}"));
            status(
                "threshold",
                &[&counted.to_string(), &wants.max(0).to_string(), &unit],
            )
        }
        Condition::Addon(_) => String::new(),
        // TimeOfDayCondition.getWaitingStatus.
        Condition::TimeOfDay {
            hour,
            minute,
            rotation,
        } => {
            let rotation = rotation_ticks(rotation) as i32;
            let now = (day_time % i64::from(rotation)) as i32;
            let target = ((((hour + 18) % 24) * 1000) as f32
                + (minute as f32 / 60.0 * 1000.0).ceil()) as i32
                % rotation;
            let mut diff = target - now;
            if diff < 0 {
                diff += rotation;
            }
            let departure = ((day_time + i64::from(diff)) as i32) % 24000;
            let h = (departure / 1000 + 6) % 24;
            let m = (departure % 1000) * 60 / 1000;
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            let half = lang.get(if h > 11 {
                "create.generic.daytime.pm"
            } else {
                "create.generic.daytime.am"
            });
            let digital = lang.format(
                "create.schedule.condition.time_of_day.digital_format",
                &[&h12.to_string(), &h.to_string(), &format!("{m:02}"), &half],
            );
            format!("{}{digital}", status("time_of_day", &[]))
        }
    })
}

// ---------------------------------------------------------------------------------------------
// Coloured runs

/// Marks a run of text coloured `0xRRGGBB`: this character, six hex digits, the run, then
/// `END`. What a source styles (`withStyle`) survives to the targets that draw styles (signs,
/// lecterns' books); boards and nixie tubes take the `plain` text, as Create's take
/// `getString()`.
pub const COLOUR: char = '\u{E000}';
/// Ends a coloured run.
pub const END: char = '\u{E001}';
/// `ChatFormatting`'s colours.
pub const DARK_GREEN: u32 = 0x00AA00;
pub const GREEN: u32 = 0x55FF55;
pub const DARK_RED: u32 = 0xAA0000;
pub const DARK_GRAY: u32 = 0x555555;

/// Begins a name each client reads in its own language: what it is the name of, [`NAMED`], its
/// text in the server's language, [`NAME_END`].
pub const NAME: char = '\u{E002}';
/// Ends what a name is of.
pub const NAMED: char = '\u{E003}';
/// Ends a name.
pub const NAME_END: char = '\u{E004}';
/// Starts each text filled into a name, between its key and `NAMED`.
pub const ARG: char = '\u{E005}';
/// Names inside names past this are read as the server wrote them.
const NAME_DEPTH: usize = 8;

/// `text`, the server's, as the name of `of`: a translation key, or `#` and a fluid's id.
pub fn name(of: &str, text: &str) -> String {
    name_with(of, &[], text)
}

/// [`name`] with `args` filled in, names themselves or plain.
pub fn name_with(of: &str, args: &[&str], text: &str) -> String {
    let args: String = args.iter().map(|a| format!("{ARG}{a}")).collect();
    format!("{NAME}{of}{args}{NAMED}{text}{NAME_END}")
}

/// The name `text` starts after its `NAME` with (its key, what is filled in, the server's
/// words) and the rest behind its end.
fn split_name(text: &str) -> (&str, Vec<&str>, &str, &str) {
    let mut depth = 0;
    let (mut starts, mut named, mut end) = (Vec::new(), None, None);
    for (i, c) in text.char_indices() {
        match c {
            NAME => depth += 1,
            NAME_END if depth == 0 => {
                end = Some(i);
                break;
            }
            NAME_END => depth -= 1,
            ARG if depth == 0 && named.is_none() => starts.push(i),
            NAMED if depth == 0 && named.is_none() => named = Some(i),
            _ => {}
        }
    }
    let (inside, rest) = match end {
        Some(i) => (&text[..i], &text[i + NAME_END.len_utf8()..]),
        None => (text, ""),
    };
    let Some(named) = named else {
        return ("", Vec::new(), inside, rest);
    };
    let of = &text[..starts.first().copied().unwrap_or(named)];
    let ends = starts.iter().skip(1).copied().chain([named]);
    let args = (starts.iter().zip(ends))
        .map(|(from, to)| &text[from + ARG.len_utf8()..to])
        .collect();
    (of, args, &inside[named + NAMED.len_utf8()..], rest)
}

/// `text` with each name in it as `read` gives it from its key and what is filled in (already
/// read), else as the server wrote it.
pub fn read_names(text: &str, read: impl Fn(&str, &[String]) -> Option<String>) -> String {
    read_names_in(text, &read, NAME_DEPTH)
}

fn read_names_in(
    text: &str,
    read: &dyn Fn(&str, &[String]) -> Option<String>,
    depth: usize,
) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(NAME) {
        out.push_str(before);
        let (of, args, text, after) = split_name(after);
        let own = (depth > 0)
            .then(|| {
                let args: Vec<String> = args
                    .iter()
                    .map(|a| read_names_in(a, read, depth - 1))
                    .collect();
                read(of, &args)
            })
            .flatten();
        out.push_str(&own.unwrap_or_else(|| unmarked(text)));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// `text` without the marks of its runs and names: what a player or another mod wrote.
pub fn unmarked(text: &str) -> String {
    text.chars()
        .filter(|c| !(COLOUR..=ARG).contains(c))
        .collect()
}

/// `text` as a run coloured `rgb` (nothing for empty text).
pub fn coloured(text: &str, rgb: u32) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!("{COLOUR}{:06X}{text}{END}", rgb & 0xFF_FFFF)
}

/// An addon source's `lines` as they go to the targets: at most `rows` of `columns` characters (a
/// block's saved text has a size the game can't write past), without the marks of a coloured run.
pub fn addon_lines(lines: Vec<String>, rows: usize, columns: usize) -> Vec<String> {
    let text = |l: String| unmarked(&l).chars().take(columns).collect();
    lines.into_iter().take(rows).map(text).collect()
}

/// `text`'s runs, its names in the server's language: each piece and its colour (None: the
/// text's own).
pub fn spans(text: &str) -> Vec<(String, Option<u32>)> {
    runs(&read_names(text, |_, _| None))
}

fn runs(text: &str) -> Vec<(String, Option<u32>)> {
    let mut out: Vec<(String, Option<u32>)> = Vec::new();
    let mut colour = None;
    let mut piece = String::new();
    let mut chars = text.chars().peekable();
    let flush = |piece: &mut String, colour, out: &mut Vec<(String, Option<u32>)>| {
        if !piece.is_empty() {
            out.push((std::mem::take(piece), colour));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            COLOUR => {
                flush(&mut piece, colour, &mut out);
                let hex: String = chars.by_ref().take(6).collect();
                colour = u32::from_str_radix(&hex, 16).ok();
            }
            END => {
                flush(&mut piece, colour, &mut out);
                colour = None;
            }
            c => piece.push(c),
        }
    }
    flush(&mut piece, colour, &mut out);
    out
}

/// A piece of a text whose reader's own game reads the names (a book's page).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text {
        text: String,
        colour: Option<u32>,
    },
    /// A [`name_with`]: `text` is the server's.
    Name {
        of: String,
        args: Vec<String>,
        text: String,
        colour: Option<u32>,
    },
}

/// `text` in [`Part`]s; what is filled in is marked text of its own.
pub fn parts(text: &str) -> Vec<Part> {
    let mut out = Vec::new();
    let mut colour = None;
    let mut rest = text;
    while !rest.is_empty() {
        let at = rest.find([COLOUR, END, NAME]).unwrap_or(rest.len());
        if at > 0 {
            let text = unmarked(&rest[..at]);
            out.push(Part::Text { text, colour });
        }
        let mut after = rest[at..].chars();
        let mark = after.next();
        rest = after.as_str();
        match mark {
            Some(COLOUR) => {
                let hex: String = after.by_ref().take(6).collect();
                colour = u32::from_str_radix(&hex, 16).ok();
                rest = after.as_str();
            }
            Some(NAME) => {
                let (of, args, text, end) = split_name(rest);
                out.push(Part::Name {
                    of: of.to_owned(),
                    args: args.into_iter().map(str::to_owned).collect(),
                    text: plain(text),
                    colour,
                });
                rest = end;
            }
            _ => colour = None,
        }
    }
    out
}

/// `text` without its colours (`getString()`).
pub fn plain(text: &str) -> String {
    spans(text).into_iter().map(|(t, _)| t).collect()
}

/// `text` without its colours, its names left for each client to read.
pub fn uncoloured(text: &str) -> String {
    runs(text).into_iter().map(|(t, _)| t).collect()
}

/// The first `n` characters of `text`'s plain text, keeping their colours.
pub fn truncate(text: &str, n: usize) -> String {
    let mut left = n;
    let mut out = String::new();
    for (t, c) in spans(text) {
        if left == 0 {
            break;
        }
        let piece: String = t.chars().take(left).collect();
        left -= piece.chars().count();
        match c {
            Some(rgb) => out.push_str(&coloured(&piece, rgb)),
            None => out.push_str(&piece),
        }
    }
    out
}

/// `BoilerDisplaySource.provideText` (`stats.maxRows`, a lectern's book in one page) and
/// `provideFlapDisplayText` (a board `columns` wide): the lines for other targets, and the
/// board's (each its sections), and whether the board's are the boiler's own (`Boiler` layout on
/// all but the first line) or only "not enough space".
pub fn boiler_text(
    boiler: Option<&BoilerView>,
    target: Target,
    stats: Stats,
    lang: &Lang,
) -> (Vec<String>, Vec<Vec<String>>, bool) {
    let space = lang.get("create.display_source.boiler.not_enough_space");
    let for_status = lang.get("create.display_source.boiler.for_boiler_status");
    let flap_no_space = vec![vec![space.clone()], vec![for_status.clone()]];
    let text = if stats.rows < 2 {
        vec![format!("{space}{for_status}")]
    } else if stats.rows < 4 {
        vec![space.clone(), for_status.clone()]
    } else {
        match boiler {
            // `Stream.of(EMPTY)`: one entry of no lines.
            None => vec![String::new()],
            Some(b) => {
                let mut lines =
                    vec![lang.format("create.boiler.status_short", &[&b.level_text(lang)])];
                for (label, level) in b.rows() {
                    // `componentHelper(.., forGoggles, .., RESET)`: the label as it is, the
                    // dots dark grey.
                    lines.push(format!(
                        "{}{}{}",
                        lang.get(&format!("create.boiler.{label}")),
                        coloured(&lang.get(&format!("create.boiler.{label}_dots")), DARK_GRAY),
                        b.bars(level)
                    ));
                }
                if target == Target::Lectern {
                    vec![lines.join("\n")]
                } else {
                    lines
                }
            }
        }
    };
    if stats.rows < 4 {
        return (text, flap_no_space, false);
    }
    let Some(b) = boiler else {
        return (text, vec![vec![]], false);
    };
    let labels: Vec<String> = b
        .rows()
        .iter()
        .map(|(l, _)| lang.get(&format!("create.boiler.{l}")))
        .collect();
    // `labelWidth`: of the server's words.
    let length = |l: &String| plain(l).chars().count();
    let width = labels.iter().map(length).max().unwrap_or(0);
    let mut flap = vec![vec![
        lang.format("create.boiler.status", &[&b.level_text(lang)]),
    ]];
    for ((_, level), label) in b.rows().iter().zip(&labels) {
        let pad = " ".repeat(width - length(label));
        flap.push(vec![format!("{pad}{label}"), b.blocks(*level)]);
    }
    let bar = flap[1][1].chars().count() as f32;
    if (stats.columns as f32) * MONOSPACE < 6.0 * MONOSPACE + bar * WIDE_MONOSPACE {
        return (text, flap_no_space, false);
    }
    (text, flap, true)
}

/// What a line is where its source alone doesn't say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineKind {
    #[default]
    Plain,
    /// `flapDisplayContext`: a nixie tube's text that reads as an integer.
    Number,
    /// An addon's `SingleLineDisplaySource`.
    Addon(AddonLine),
}

impl LineKind {
    /// Whether `source`'s line takes the link's label on `target` (`allowsLabeling`).
    fn labels(self, source: Source, target: Target) -> bool {
        match self {
            Self::Addon(line) => line.labels,
            _ => source.allows_labeling(target),
        }
    }
}

/// One line a source gives: None is `EMPTY_LINE`.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: Option<String>,
    pub kind: LineKind,
    /// A list's entries, largest first and as many as the target shows
    /// (`ValueListDisplaySource.provideEntries`).
    pub entries: Option<Vec<(i64, String)>>,
    /// A source of several lines (the boiler): the lines for signs, tubes and books, and the
    /// board's with whether they are its own layout (`boiler_text`).
    pub rows: Option<(Vec<String>, Vec<Vec<String>>, bool)>,
}

/// `TimeOfDayDisplaySource.EMPTY_TIME`.
pub const EMPTY_TIME: &str = "--:--";

/// `PercentOrProgressBarDisplaySource.provideLine`'s bar, or the number.
fn percent_or_bar(
    source: Source,
    config: &Config,
    progress: Option<f32>,
    target: Target,
    stats: Stats,
    lang: &Lang,
) -> Option<String> {
    let raw = progress?;
    let bar = match source {
        Source::KineticStress => config.mode == 0,
        _ => config.mode != 0,
    };
    if !bar {
        return Some(match source {
            // RedstonePowerDisplaySource.formatNumeric.
            Source::RedstonePower => ((raw * 15.0) as i32).to_string(),
            // PercentOrProgressBarDisplaySource.formatNumeric.
            Source::FillLevel => format!("{}%", ((raw * 100.0) as i32).clamp(0, 100)),
            // KineticStressDisplaySource.formatNumeric: mode 1 is the percentage.
            _ if config.mode == 1 => format!("{}%", ((raw * 100.0) as i32).clamp(0, 100)),
            _ => {
                let space = if target == Target::Board { " " } else { "" };
                format!(
                    "{}{space}{}",
                    number(f64::from(raw)),
                    lang.get("create.generic.unit.stress")
                )
            }
        });
    }
    progress_bar(&config.label, raw, target, stats)
}

/// `PercentOrProgressBarDisplaySource.provideLine`'s bar beside the link's `label`; None
/// (`EMPTY_LINE`) without room for it.
pub fn progress_bar(label: &str, progress: f32, target: Target, stats: Stats) -> Option<String> {
    let label_size = if label.is_empty() {
        0
    } else {
        label.chars().count() as i32 + 1
    };
    let mut length = (stats.columns - label_size).min(128);
    if matches!(target, Target::Sign { .. }) {
        length = (length as f32 * 6.0 / 9.0) as i32;
    }
    if target == Target::Board {
        // sizeForWideChars: MONOSPACE / WIDE_MONOSPACE.
        length = (length as f32 * MONOSPACE / WIDE_MONOSPACE) as i32;
    }
    let level = progress.clamp(0.0, 1.0);
    let filled = (level * length as f32) as i32;
    if length < 1 {
        return None;
    }
    let empty = length - filled;
    let mut s = "\u{2588}".repeat(filled.max(0) as usize);
    s.push_str(&"\u{2592}".repeat(empty.max(0) as usize));
    Some(s)
}

/// `provideLine` of each source, from its reading. The stopwatch starts on its first reading
/// (`onSignalReset` when `StartTime` is missing).
pub fn provide_line(
    source: Source,
    config: &mut Config,
    reading: &Reading,
    target: Target,
    stats: Stats,
    lang: &Lang,
) -> Line {
    let mut kind = LineKind::Plain;
    let text = match (source, reading) {
        // KineticSpeedDisplaySource: `number(speed) RPM`, absolute unless `Directional`.
        (Source::KineticSpeed, Reading::Speed(speed)) => Some(match speed {
            None => "0".to_owned(),
            Some(s) => {
                let s = if config.directional == 0 { s.abs() } else { *s };
                format!(
                    "{} {}",
                    number(f64::from(s)),
                    lang.get("create.generic.unit.rpm")
                )
            }
        }),
        // KineticStressDisplaySource.getProgress.
        (Source::KineticStress, Reading::Stress(stress)) => {
            let progress = stress.map(|(stress, capacity)| {
                if capacity == 0.0 {
                    return 0.0;
                }
                match config.mode {
                    0 | 1 => stress / capacity,
                    2 => stress,
                    3 => capacity,
                    4 => capacity - stress,
                    _ => 0.0,
                }
            });
            percent_or_bar(source, config, progress, target, stats, lang)
        }
        (Source::RedstonePower, Reading::Power(p)) => {
            percent_or_bar(source, config, Some(*p as f32 / 15.0), target, stats, lang)
        }
        (
            Source::TimeOfDay,
            Reading::Time {
                day_time,
                natural,
                running,
                random,
            },
        ) => Some(if *running {
            time_of_day(*day_time, *natural, config.cycle == 0, *random, lang)
        } else {
            EMPTY_TIME.to_owned()
        }),
        (Source::StopWatch, Reading::Watch { now, running }) => Some(if *running {
            let started = *config.start_time.get_or_insert(*now);
            stopwatch(*now - started)
        } else {
            EMPTY_TIME.to_owned()
        }),
        // ItemNameDisplaySource: the names one after another (never EMPTY_LINE itself).
        (Source::ItemNames, Reading::Names(names)) => Some(names.concat()),
        (Source::NixieTube, Reading::Nixie(text)) => {
            // `Integer.valueOf(line)`: a sign, then decimal digits that fit an int.
            if text
                .as_deref()
                .is_some_and(|t| plain(t).parse::<i32>().is_ok())
            {
                kind = LineKind::Number;
            }
            text.clone()
        }
        // ItemCountDisplaySource and EnchantPowerDisplaySource: `ZERO` without an inventory or
        // an enchanting table.
        (Source::CountItems | Source::EnchantPower, Reading::Count(n)) => {
            Some(n.unwrap_or(0).to_string())
        }
        // FluidAmountDisplaySource: `FluidFormatter.asString(collected, false)`.
        (Source::CountFluids, Reading::Fluid(n)) => n.map(|v| fluid_string(v, false, lang)),
        // FillLevelDisplaySource.getProgress.
        (Source::FillLevel, Reading::Fill(p)) => {
            percent_or_bar(source, config, *p, target, stats, lang)
        }
        (Source::EntityName, Reading::Text(t)) => t.clone(),
        (Source::AccumulateItems, _) => Some(config.collected.to_string()),
        (Source::ItemThroughput, Reading::Now(now)) => {
            let interval = config.interval;
            Some(config.throughput.line(interval, *now))
        }
        // ValueListDisplaySource.provideEntries: the largest first, as many as the target has
        // rows (a lectern's eight to a page).
        (Source::Boiler, Reading::Boiler(b)) => {
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: None,
                rows: Some(boiler_text(b.as_ref(), target, stats, lang)),
            };
        }
        (Source::Addon, Reading::AddonLine(text, line)) => {
            kind = LineKind::Addon(*line);
            text.clone()
        }
        // `DisplaySource.transferData`: an empty list becomes one empty line.
        (Source::Addon, Reading::Addon(lines)) => {
            let lines = if lines.is_empty() {
                vec![String::new()]
            } else {
                lines.clone()
            };
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: None,
                rows: Some((
                    lines.clone(),
                    lines.iter().map(|l| vec![l.clone()]).collect(),
                    false,
                )),
            };
        }
        // CurrentFloorDisplaySource, TrainStatusDisplaySource, ObservedTrainNameSource and
        // PackageAddressDisplaySource: their text, or `EMPTY_LINE`.
        (
            Source::CurrentFloor
            | Source::TrainStatus
            | Source::ObservedTrainName
            | Source::PackageAddress,
            Reading::Text(t),
        ) => t.clone(),
        // StationSummaryDisplaySource: a board's rows only (`provideText` is `EMPTY`).
        (Source::StationSummary, Reading::Summary(arrivals)) => {
            if target != Target::Board {
                return Line {
                    text: None,
                    kind: LineKind::Plain,
                    entries: None,
                    rows: None,
                };
            }
            let filter = config.filter.clone().unwrap_or_default();
            let shown = &arrivals[..arrivals.len().min(stats.rows.max(0) as usize)];
            let flap = station_summary_text(shown, &filter, stats.rows, lang);
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: None,
                rows: Some((vec![String::new()], flap, true)),
            };
        }
        // FactoryGaugeDisplaySource.provideEntries: the joined panels in their order.
        (Source::GaugeStatus, Reading::Entries(e)) => {
            let rows = stats.rows.max(0) as usize
                * if target == Target::Lectern {
                    ENTRIES_PER_PAGE
                } else {
                    1
                };
            let mut e = e.clone();
            e.truncate(rows);
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: Some(e),
                rows: None,
            };
        }
        (Source::ListItems | Source::ListFluids, Reading::Entries(e)) => {
            let rows = stats.rows.max(0) as usize
                * if target == Target::Lectern {
                    ENTRIES_PER_PAGE
                } else {
                    1
                };
            let mut e = e.clone();
            e.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            e.truncate(rows);
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: Some(e),
                rows: None,
            };
        }
        // ScoreboardDisplaySource (and the death counter's synthetic objective): the largest first,
        // as many as the target has rows (a lectern's eight to a page).
        (Source::Scoreboard | Source::DeathCount, Reading::Scores(e)) => {
            let rows = stats.rows.max(0) as usize
                * if target == Target::Lectern {
                    ENTRIES_PER_PAGE
                } else {
                    1
                };
            let mut e = e.clone();
            // Create's `IntAttached.comparator` is by value, largest first, and its sort is
            // stable over `listPlayerScores` order; the name tie-break is the port's own.
            e.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            e.truncate(rows);
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: Some(e),
                rows: None,
            };
        }
        _ => None,
    };
    Line {
        text,
        kind,
        entries: None,
        rows: None,
    }
}

/// `EnchantmentHelper.getEnchantmentCost` of a diamond pickaxe (enchantability 10) for the
/// third slot with `power` bookshelves (at most 15), from two random draws `a` in 0..8 and `b`
/// in 0..=power.
pub fn enchant_cost(power: i32, a: i32, b: i32) -> i32 {
    let power = power.min(15);
    let j = a + 1 + (power >> 1) + b;
    j.max(power * 2)
}

/// `EnchantingTableBlock.BOOKSHELF_OFFSETS`: the ring two blocks out, at its height and one up.
pub fn bookshelf_offsets() -> Vec<[i32; 3]> {
    let mut out = Vec::new();
    for x in -2..=2 {
        for y in 0..=1 {
            for z in -2..=2 {
                if i32::abs(x) == 2 || i32::abs(z) == 2 {
                    out.push([x, y, z]);
                }
            }
        }
    }
    out
}

/// `ValueListDisplaySource.ENTRIES_PER_PAGE`.
pub const ENTRIES_PER_PAGE: usize = 8;

/// `FluidFormatter.asComponents`: tenths of buckets when shortened from a bucket up, else mB.
pub fn fluid_components(amount: i64, shorten: bool, lang: &Lang) -> (String, String) {
    if shorten && amount >= 1000 {
        return (
            format!("{:.1}", amount as f64 / 1000.0),
            lang.get("create.generic.unit.buckets"),
        );
    }
    (
        amount.to_string(),
        lang.get("create.generic.unit.millibuckets"),
    )
}

/// `FluidFormatter.asString`.
pub fn fluid_string(amount: i64, shorten: bool, lang: &Lang) -> String {
    let (a, b) = fluid_components(amount, shorten, lang);
    format!("{a} {b}")
}

/// `ValueListDisplaySource.shorten`: thousands and millions with their suffix.
fn shorten(number: i64, lang: &Lang) -> (String, String) {
    if number >= 1_000_000 {
        return (
            (number / 1_000_000).to_string(),
            format!("{} ", lang.get("create.display_source.value_list.million")),
        );
    }
    if number >= 1000 {
        return (
            (number / 1000).to_string(),
            format!("{} ", lang.get("create.display_source.value_list.thousand")),
        );
    }
    (number.to_string(), " ".to_owned())
}

/// `createComponentsFromEntry` of a list: the number (and its unit or suffix) and the name.
pub fn entry_components(
    source: Source,
    config: &Config,
    entry: &(i64, String),
    lang: &Lang,
) -> Vec<String> {
    let shortened = config.format == 0;
    let name = format!("{} ", entry.1);
    if source == Source::ListFluids {
        let (a, unit) = fluid_components(entry.0, shortened, lang);
        return vec![a, unit, name];
    }
    // ScoreboardDisplaySource and DeathCounterDisplaySource: `valueFirst` false, the name
    // before the number (the death counter never shortens).
    if matches!(source, Source::Scoreboard | Source::DeathCount) {
        let shortened = shortened && source == Source::Scoreboard;
        if shortened {
            let (n, suffix) = shorten(entry.0, lang);
            return vec![name, n, suffix];
        }
        return vec![name, format!("{} ", entry.0)];
    }
    // ItemListDisplaySource: the value first.
    if shortened {
        let (n, suffix) = shorten(entry.0, lang);
        return vec![n, suffix, name];
    }
    vec![format!("{} ", entry.0), name]
}

/// `TimeOfDayDisplaySource.provideLine` for a turning clock: 12-hour (`c12`) with am/pm, or
/// 24-hour; minutes in fives; nonsense in a dimension without a day.
pub fn time_of_day(
    day_time: i64,
    natural: bool,
    c12: bool,
    random: [i32; 2],
    lang: &Lang,
) -> String {
    let day = (day_time % 24000) as i32;
    let mut hours = (day / 1000 + 6) % 24;
    let mut minutes = (day % 1000) * 60 / 1000;
    let suffix = lang.get(if hours > 11 {
        "create.generic.daytime.pm"
    } else {
        "create.generic.daytime.am"
    });
    minutes = minutes / 5 * 5;
    if c12 {
        hours %= 12;
        if hours == 0 {
            hours = 12;
        }
    }
    if !natural {
        hours = random[0] + 24;
        minutes = random[1] + 60;
    }
    let mut s = format!(
        "{}{hours}:{}{minutes}{}",
        if hours < 10 { " " } else { "" },
        if minutes < 10 { "0" } else { "" },
        if c12 { " " } else { "" }
    );
    if c12 {
        s.push_str(&suffix);
    }
    s
}

/// `StopWatchDisplaySource.provideLine`: hours only once there are any.
pub fn stopwatch(diff: i64) -> String {
    let diff = diff as i32;
    let hours = diff / 60 / 60 / 20;
    let minutes = (diff / 60 / 20) % 60;
    let seconds = (diff / 20) % 60;
    let head = if hours == 0 {
        String::new()
    } else {
        format!("{}{hours}:", if hours < 10 { " " } else { "" })
    };
    let pad = if minutes < 10 {
        if hours == 0 { " " } else { "0" }
    } else {
        ""
    };
    format!(
        "{head}{pad}{minutes}:{}{seconds}",
        if seconds < 10 { "0" } else { "" }
    )
}

/// `SingleLineDisplaySource.provideText`: the label before the line, `EMPTY` for no line.
pub fn provide_text(
    source: Source,
    config: &Config,
    line: &Line,
    target: Target,
    lang: &Lang,
) -> Vec<String> {
    if let Some((text, _, _)) = &line.rows {
        return text.clone();
    }
    if let Some(entries) = &line.entries {
        return list_text(source, config, entries, target, lang);
    }
    let Some(text) = &line.text else {
        return vec![String::new()];
    };
    if line.kind.labels(source, target) && !config.label.is_empty() {
        return vec![format!("{} {text}", config.label)];
    }
    vec![text.clone()]
}

/// `ValueListDisplaySource.provideText`: each entry's parts in one line; a lectern's eight to a
/// page.
pub fn list_text(
    source: Source,
    config: &Config,
    entries: &[(i64, String)],
    target: Target,
    lang: &Lang,
) -> Vec<String> {
    let lines: Vec<String> = entries
        .iter()
        .map(|e| entry_components(source, config, e, lang).concat())
        .collect();
    if target != Target::Lectern {
        return lines;
    }
    lines
        .chunks(ENTRIES_PER_PAGE)
        .map(|page| page.join("\n"))
        .collect()
}

/// `SingleLineDisplaySource.provideFlapDisplayText`: the label and the value as two sections; a
/// list's entries' parts (`ValueListDisplaySource.provideFlapDisplayText`).
pub fn provide_flap_text(
    source: Source,
    config: &Config,
    line: &Line,
    lang: &Lang,
) -> Vec<Vec<String>> {
    if let Some((_, flap, _)) = &line.rows {
        return flap.clone();
    }
    if let Some(entries) = &line.entries {
        return entries
            .iter()
            .map(|e| entry_components(source, config, e, lang))
            .collect();
    }
    if line.kind.labels(source, Target::Board) && !config.label.is_empty() {
        return vec![vec![
            format!("{} ", config.label),
            line.text.clone().unwrap_or_default(),
        ]];
    }
    provide_text(source, config, line, Target::Board, lang)
        .into_iter()
        .map(|t| vec![t])
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Display boards

/// `FlapDisplaySection.MONOSPACE`, `WIDE_MONOSPACE`.
pub const MONOSPACE: f32 = 7.0;
pub const WIDE_MONOSPACE: f32 = 9.0;

/// The flap cycles the sections here use (`create.flap_display.cycles.<key>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cycle {
    Alphabet,
    Numeric,
    Instant,
    Pixel,
    /// A list's numbers (`"number"`: no lang entry, so one flap option, its key).
    Number,
    ShortenedNumbers,
    FluidUnits,
    /// The station summary's time (` min`, `now`, `15s`...).
    ArrivalTime,
}

impl Cycle {
    pub const ALL: [Cycle; 8] = [
        Cycle::Alphabet,
        Cycle::Numeric,
        Cycle::Instant,
        Cycle::Pixel,
        Cycle::Number,
        Cycle::ShortenedNumbers,
        Cycle::FluidUnits,
        Cycle::ArrivalTime,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Cycle::Alphabet => "alphabet",
            Cycle::Numeric => "numeric",
            Cycle::Instant => "instant",
            Cycle::Pixel => "pixel",
            Cycle::Number => "number",
            Cycle::ShortenedNumbers => "shortened_numbers",
            Cycle::FluidUnits => "fluid_units",
            Cycle::ArrivalTime => "arrival_time",
        }
    }

    pub fn from_key(key: &str) -> Option<Cycle> {
        Cycle::ALL.into_iter().find(|c| c.key() == key)
    }

    /// `getFlapCycle`: the lang entry split at `;`.
    pub fn options(self, lang: &Lang) -> Vec<String> {
        lang.get(&format!("create.flap_display.cycles.{}", self.key()))
            .split(';')
            .map(str::to_owned)
            .collect()
    }
}

/// `FlapDisplaySection`: its width in pixels, its cycle, its flags and the text it was given
/// (`component`); `transition` is `sendTransition`.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub size: f32,
    pub cycle: Cycle,
    pub single_flap: bool,
    pub has_gap: bool,
    pub right_aligned: bool,
    pub wide: bool,
    pub text: Option<String>,
    pub transition: bool,
}

impl Section {
    pub fn new(size: f32, cycle: Cycle, single_flap: bool, has_gap: bool) -> Section {
        Section {
            size,
            cycle,
            single_flap,
            has_gap,
            right_aligned: false,
            wide: false,
            text: None,
            transition: false,
        }
    }

    pub fn wide(mut self) -> Section {
        self.wide = true;
        self
    }

    pub fn right_aligned(mut self) -> Section {
        self.right_aligned = true;
        self
    }

    /// `spinning.length`: one flap a monospace character, or one for a single flap.
    pub fn flaps(&self) -> usize {
        if self.single_flap {
            1
        } else {
            ((self.size / MONOSPACE) as i32).max(0) as usize
        }
    }

    /// `setText`.
    pub fn set_text(&mut self, text: &str) {
        self.text = Some(text.to_owned());
        self.transition = true;
    }
}

/// `FlapDisplayLayout`: a line's sections under a layout key.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub key: String,
    pub sections: Vec<Section>,
}

impl Layout {
    /// `new FlapDisplayLayout(maxCharCount)`.
    pub fn new(max_chars: i32) -> Layout {
        let mut l = Layout {
            key: String::new(),
            sections: Vec::new(),
        };
        l.load_default(max_chars);
        l
    }

    /// `loadDefault`: one alphabet section across the line.
    pub fn load_default(&mut self, max_chars: i32) {
        self.configure(
            "Default",
            vec![Section::new(
                max_chars as f32 * MONOSPACE,
                Cycle::Alphabet,
                false,
                false,
            )],
        );
    }

    pub fn is_layout(&self, key: &str) -> bool {
        self.key == key
    }

    pub fn configure(&mut self, key: &str, sections: Vec<Section>) {
        self.key = key.to_owned();
        self.sections = sections;
    }
}

/// A display board block's own state (`FlapDisplayBlockEntity`); only a controller has lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Board {
    pub controller: bool,
    pub x_size: i32,
    pub y_size: i32,
    /// None until asked for (`lines = null`, `initDefaultSections`).
    pub lines: Option<Vec<Layout>>,
    /// Each line's dye (`DyeColor` id; None white), glow and manual text.
    pub colour: Vec<Option<u8>>,
    pub glowing: Vec<bool>,
    pub manual: Vec<bool>,
}

impl Default for Board {
    fn default() -> Board {
        Board {
            controller: false,
            x_size: 1,
            y_size: 1,
            lines: None,
            colour: vec![None; 2],
            glowing: vec![false; 2],
            manual: vec![false; 2],
        }
    }
}

impl Board {
    /// `getMaxCharCount(gaps)`.
    pub fn max_chars_with(&self, gaps: i32) -> i32 {
        ((self.x_size as f32 * 16.0 - 2.0 - 4.0 * gaps as f32) / 3.5) as i32
    }

    pub fn max_chars(&self) -> i32 {
        self.max_chars_with(0)
    }

    /// `getLines`.
    pub fn lines(&mut self) -> &mut Vec<Layout> {
        let max = self.max_chars();
        let n = (self.y_size * 2) as usize;
        self.lines
            .get_or_insert_with(|| (0..n).map(|_| Layout::new(max)).collect())
    }

    /// `DisplayBoardTarget.provideStats`.
    pub fn stats(&self) -> Stats {
        Stats {
            rows: self.y_size * 2,
            columns: self.max_chars(),
        }
    }

    /// `getLineIndexAt`: the line at height `y` of a controller at height `top` (within its
    /// lines; Create's own clamp lets the board's bottom edge read one past the last).
    pub fn line_index_at(&self, top: i32, y: f64) -> usize {
        let n = (self.y_size * 2).max(1);
        ((2.0 * (f64::from(top) - y + 1.0)).floor() as i32).clamp(0, n - 1) as usize
    }

    /// `applyTextManually`: a line's text set by hand (its default layout, the manual flag), or
    /// cleared (None). Whether the line exists.
    pub fn apply_text_manually(&mut self, line: usize, text: Option<&str>) -> bool {
        let max = self.max_chars();
        let lines = self.lines();
        let Some(layout) = lines.get_mut(line) else {
            return false;
        };
        if !layout.is_layout("Default") {
            layout.load_default(max);
        }
        if let Some(s) = layout.sections.first_mut() {
            s.set_text(text.unwrap_or(""));
        }
        if let Some(m) = self.manual.get_mut(line) {
            *m = text.is_some();
        }
        true
    }

    /// `setColour`: white is no colour.
    pub fn set_colour(&mut self, line: usize, colour: crate::dye::DyeColor) {
        let id = crate::dye::DyeColor::ALL
            .iter()
            .position(|c| *c == colour)
            .and_then(|i| u8::try_from(i).ok());
        if let Some(c) = self.colour.get_mut(line) {
            *c = id.filter(|_| colour != crate::dye::DyeColor::White);
        }
    }

    /// `setGlowing`.
    pub fn set_glowing(&mut self, line: usize) {
        if let Some(g) = self.glowing.get_mut(line) {
            *g = true;
        }
    }

    /// `updateControllerStatus` once the new values are known: true when anything changed.
    pub fn set_status(&mut self, controller: bool, x_size: i32, y_size: i32) -> bool {
        if self.controller == controller && self.x_size == x_size && self.y_size == y_size {
            return false;
        }
        self.controller = controller;
        self.x_size = x_size;
        self.y_size = y_size;
        let n = (y_size * 2) as usize;
        self.colour.resize(n, None);
        self.glowing.resize(n, false);
        self.manual = vec![false; n];
        self.lines = None;
        true
    }
}

/// A display board's block state, as far as its rules look at it (`HORIZONTAL_FACING`, `UP`,
/// `DOWN`, `WATERLOGGED`); two are the same state when all four match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BoardState {
    pub facing: Dir,
    pub up: bool,
    pub down: bool,
    pub waterlogged: bool,
}

/// `Direction.getClockWise` about y (horizontal directions only).
pub fn clockwise(d: Dir) -> Dir {
    match d {
        Dir::North => Dir::East,
        Dir::East => Dir::South,
        Dir::South => Dir::West,
        Dir::West => Dir::North,
        other => other,
    }
}

fn step(pos: [i32; 3], d: Dir, n: i32) -> [i32; 3] {
    let o = d.offset();
    [pos[0] + o[0] * n, pos[1] + o[1] * n, pos[2] + o[2] * n]
}

/// `FlapDisplayBlock.updateColumn`: whether a board facing `facing` at `pos` joins the boards
/// below and above it: every board of its row, both ways, has one there too. `facing_at` gives
/// the facing of the board at a position (None for anything else or an unloaded block).
pub fn column_connections(
    pos: [i32; 3],
    facing: Dir,
    facing_at: impl Fn([i32; 3]) -> Option<Dir>,
) -> (bool, bool) {
    let axis = clockwise(facing).axis();
    let joins = |at: [i32; 3]| at == pos || facing_at(at) == Some(facing);
    let mut out = [true, true];
    for (i, connection) in [Dir::Down, Dir::Up].into_iter().enumerate() {
        'moves: for movement in [Dir::from_axis(axis, false), Dir::from_axis(axis, true)] {
            let mut current = pos;
            for _ in 0..1000 {
                let col1 = joins(current);
                let col2 = facing_at(step(current, connection, 1)) == Some(facing);
                current = step(current, movement, 1);
                if !col1 && !col2 {
                    break;
                }
                if col1 && col2 {
                    continue;
                }
                out[i] = false;
                break 'moves;
            }
        }
    }
    (out[0], out[1])
}

/// `FlapDisplayBlockEntity.updateControllerStatus`'s new values: a board with none above it and
/// not continuing the one on its left controls the boards right of it (up to 32) and those
/// joined below it (up to 32).
pub fn controller_status(
    pos: [i32; 3],
    state: BoardState,
    state_at: impl Fn([i32; 3]) -> Option<BoardState>,
) -> (bool, i32, i32) {
    let left = clockwise(state.facing);
    let controller = !state.up && state_at(step(pos, left, 1)) != Some(state);
    let (mut x, mut y) = (1, 1);
    if controller {
        for xo in 1..32 {
            if state_at(step(pos, left.opposite(), xo)) != Some(state) {
                break;
            }
            x += 1;
        }
        for yo in 0..32 {
            if !state_at(step(pos, Dir::Down, yo)).is_some_and(|s| s.down) {
                break;
            }
            y += 1;
        }
    }
    (controller, x, y)
}

/// `FlapDisplayBlockEntity.getController`'s walk: up the joined boards, then along the row,
/// to the position of the board that may be the controller.
pub fn controller_pos(
    pos: [i32; 3],
    facing: Dir,
    state_at: impl Fn([i32; 3]) -> Option<BoardState>,
) -> Option<[i32; 3]> {
    let side = clockwise(facing);
    let mut cur = pos;
    for _ in 0..64 {
        if state_at(cur).is_some_and(|s| s.up) {
            cur = step(cur, Dir::Up, 1);
            continue;
        }
        if state_at(step(cur, side, 1)).is_some_and(|s| !s.up) {
            cur = step(cur, side, 1);
            continue;
        }
        return Some(cur);
    }
    None
}

/// `SingleLineDisplaySource.loadFlapDisplayLayout` (and `NumericSingleLineDisplaySource`,
/// `PercentOrProgressBarDisplaySource`, the clock sources' and the nixie source's overrides):
/// the line's layout for this source, kept when it already is that layout.
pub fn load_flap_layout(
    layout: &mut Layout,
    source: Source,
    config: &Config,
    kind: LineKind,
    max_chars: i32,
) {
    let progress_bar = match source {
        Source::KineticStress => config.mode == 0,
        Source::RedstonePower => config.mode != 0,
        _ => false,
    };
    let progress_bar = progress_bar || source == Source::FillLevel && config.mode != 0;
    let numeric = kind == LineKind::Number;
    // An addon's own `createSectionForValue`.
    let addon = match kind {
        LineKind::Addon(line) => line.section,
        _ => AddonSection::Text,
    };
    let progress_bar = progress_bar || addon == AddonSection::Bar;
    let key = match source {
        _ if addon == AddonSection::Bar => "Progress",
        _ if addon == AddonSection::Number => "Number",
        Source::KineticSpeed
        | Source::ItemNames
        | Source::CountItems
        | Source::AccumulateItems
        | Source::ItemThroughput
        | Source::EnchantPower => "Number",
        Source::KineticStress | Source::RedstonePower | Source::FillLevel if progress_bar => {
            "Progress"
        }
        Source::KineticStress | Source::RedstonePower | Source::FillLevel => "Number",
        Source::CountFluids | Source::EntityName | Source::ListItems | Source::ListFluids => {
            "Default"
        }
        Source::TimeOfDay | Source::StopWatch => "Instant",
        Source::NixieTube if numeric => "Number",
        Source::NixieTube
        | Source::CurrentFloor
        | Source::TrainStatus
        | Source::ObservedTrainName
        | Source::PackageAddress
        | Source::Boiler
        | Source::StationSummary
        | Source::GaugeStatus
        | Source::Scoreboard
        | Source::DeathCount
        | Source::Addon => "Default",
    };
    let value = |size: i32| -> Section {
        let width = size as f32 * MONOSPACE;
        match source {
            _ if progress_bar => Section::new(width, Cycle::Pixel, false, false).wide(),
            _ if addon == AddonSection::Number => Section::new(width, Cycle::Numeric, false, false),
            Source::KineticSpeed
            | Source::KineticStress
            | Source::RedstonePower
            | Source::FillLevel
            | Source::CountItems
            | Source::AccumulateItems
            | Source::ItemThroughput
            | Source::EnchantPower => Section::new(width, Cycle::Numeric, false, false),
            Source::NixieTube if numeric => Section::new(width, Cycle::Numeric, false, false),
            Source::TimeOfDay | Source::StopWatch => {
                Section::new(width, Cycle::Instant, false, false)
            }
            _ => Section::new(width, Cycle::Alphabet, false, false),
        }
    };
    let label = &config.label;
    if !kind.labels(source, Target::Board) || label.is_empty() {
        if !layout.is_layout(key) {
            layout.configure(key, vec![value(max_chars)]);
        }
        return;
    }
    let len = label.chars().count() as i32;
    let name = format!("{len}_Labeled_{key}");
    if layout.is_layout(&name) {
        return;
    }
    let label_section = Section::new(
        max_chars.min(len + 1) as f32 * MONOSPACE,
        Cycle::Alphabet,
        false,
        false,
    );
    if len + 1 < max_chars {
        layout.configure(&name, vec![label_section, value(max_chars - len - 1)]);
    } else {
        layout.configure(&name, vec![label_section]);
    }
}

/// `BoilerDisplaySource.loadFlapDisplayLayout` for the `index`th line of its text: the first
/// line, and any while there is not enough space (`own` false), the default layout; the others
/// a label `label` characters wide and wide pixel flaps for the rest (`getMaxCharCount(1)`).
pub fn load_boiler_layout(
    layout: &mut Layout,
    index: usize,
    own: bool,
    label: i32,
    max_chars: i32,
    max_chars_gap: i32,
) {
    if index == 0 || !own {
        if !layout.is_layout("Default") {
            layout.load_default(max_chars);
        }
        return;
    }
    if layout.is_layout("Boiler") {
        return;
    }
    let label_width = (label as f32 * MONOSPACE) as i32 as f32;
    let space = max_chars_gap as f32 * MONOSPACE;
    layout.configure(
        "Boiler",
        vec![
            Section::new(label_width, Cycle::Alphabet, false, true),
            Section::new(space - label_width, Cycle::Pixel, false, false).wide(),
        ],
    );
}

/// `ValueListDisplaySource.loadFlapDisplayLayout` (items: the value first) and
/// `FluidListDisplaySource.loadFlapDisplayLayout`, for a list whose largest amount is
/// `highest`.
pub fn load_list_layout(
    layout: &mut Layout,
    source: Source,
    config: &Config,
    highest: i64,
    max_chars: i32,
    lang: &Lang,
) {
    let shortened = config.format == 0;
    // `ValueListDisplaySource`: the scoreboard's name goes before its number; the death
    // counter never shortens (`shortenNumbers` false).
    let name_first = matches!(source, Source::Scoreboard | Source::DeathCount);
    let shortened = shortened && source != Source::DeathCount;
    if source == Source::ListFluids {
        let length = fluid_string(highest, shortened, lang).chars().count() as i32;
        let key = format!("FluidList_{length}");
        if layout.is_layout(&key) {
            return;
        }
        let number = max_chars.min(3.max(length - 2));
        let name = (max_chars - number - 2).max(0);
        let sections = vec![
            Section::new(MONOSPACE * number as f32, Cycle::Number, false, false).right_aligned(),
            Section::new(MONOSPACE * 2.0, Cycle::FluidUnits, true, true),
            Section::new(MONOSPACE * name as f32, Cycle::Alphabet, false, false),
        ];
        layout.configure(&key, sections);
        return;
    }
    // `1 + (int) Math.log10(highest)`: no digits for 0 (log10 is -infinity there).
    let digits = if highest > 0 {
        1 + (highest as f64).log10() as i32
    } else {
        i32::MIN
    };
    let format = if shortened { 0 } else { 4.max(digits) };
    let value_first = !name_first;
    let key = format!("ValueList_{value_first}_{format}");
    if layout.is_layout(&key) {
        return;
    }
    let number = max_chars.min(3.max(format));
    let name = (max_chars - number - i32::from(shortened)).max(0);
    // `FlapDisplaySection(.., false, !valueFirst)`: the name keeps a gap when it comes first.
    let name = Section::new(MONOSPACE * name as f32, Cycle::Alphabet, false, name_first);
    let value = Section::new(
        MONOSPACE * number as f32,
        Cycle::Number,
        false,
        !shortened && value_first,
    )
    .right_aligned();
    if shortened {
        let suffix = Section::new(MONOSPACE, Cycle::ShortenedNumbers, false, value_first);
        let sections = if value_first {
            vec![value, suffix, name]
        } else {
            vec![name, value, suffix]
        };
        layout.configure(&key, sections);
        return;
    }
    let sections = if value_first {
        vec![value, name]
    } else {
        vec![name, value]
    };
    layout.configure(&key, sections);
}

/// `DisplayBoardTarget.acceptFlapText` on a running board: from `line` down, while the lines
/// aren't reserved by another link or set by hand (`reserved`); a single-line source stops
/// past its text, a list clears the lines past its entries (`applyTextManually(.., null)`).
/// The controller's lines change; true when any section's text did.
#[allow(clippy::too_many_arguments)]
pub fn accept_flap_text(
    board: &mut Board,
    line: usize,
    text: &[Vec<String>],
    source: Source,
    config: &Config,
    kind: LineKind,
    highest: i64,
    lang: &Lang,
    reserved: impl Fn(usize) -> bool,
) -> bool {
    let max = board.max_chars();
    let max_list = board.max_chars_with(1);
    let single_line = source.single_line() || matches!(kind, LineKind::Addon(_));
    let x_size = board.x_size;
    let mut manual = board.manual.clone();
    let lines = board.lines();
    let mut changed = false;
    let mut i = 0;
    while i + line < lines.len() {
        if i > 0 && (reserved(i + line) || manual.get(i + line).copied().unwrap_or(false)) {
            break;
        }
        let Some(row) = text.get(i) else {
            if single_line {
                break;
            }
            let layout = &mut lines[i + line];
            let before = layout.clone();
            if !layout.is_layout("Default") {
                layout.load_default(max);
            }
            if let Some(s) = layout.sections.first_mut() {
                s.set_text("");
            }
            if let Some(m) = manual.get_mut(i + line) {
                *m = false;
            }
            changed |= *layout != before;
            i += 1;
            continue;
        };
        let layout = &mut lines[i + line];
        let before = layout.clone();
        if source == Source::Boiler {
            // Its own text is four lines, the label padded to the widest (`labelWidth`).
            let own = text.len() == 4;
            let label = text
                .get(1)
                .and_then(|r| r.first())
                .map_or(0, |l| plain(l).chars().count() as i32);
            load_boiler_layout(layout, i, own, label, max, max_list);
        } else if source == Source::StationSummary {
            load_summary_layout(layout, config, x_size);
        } else if source == Source::Addon || single_line {
            load_flap_layout(layout, source, config, kind, max);
        } else {
            load_list_layout(layout, source, config, highest, max_list, lang);
        }
        for (section, t) in layout.sections.iter_mut().zip(row) {
            section.set_text(t);
        }
        changed |= *layout != before;
        i += 1;
    }
    board.manual = manual;
    changed
}

/// A section on a client (`FlapDisplaySection`'s client half): the text shown and the flaps
/// still spinning toward it.
#[derive(Clone, Debug, PartialEq)]
pub struct ShownSection {
    pub section: Section,
    pub shown: String,
    pub spinning: Vec<bool>,
    pub spinning_ticks: i32,
    pub options: usize,
}

impl ShownSection {
    /// `FlapDisplaySection.load` / `update` on a client.
    pub fn new(section: Section, options: usize) -> ShownSection {
        let n = section.flaps();
        let mut s = ShownSection {
            shown: " ".repeat(n),
            spinning: vec![false; n],
            spinning_ticks: 0,
            options,
            section,
        };
        let t = s.section.transition;
        s.refresh(t);
        s
    }

    /// `FlapDisplaySection.update`: the same section told anew. An empty text clears it (Java's is
    /// `""` as JSON); only none leaves it as it is.
    pub fn update(&mut self, new: Section) {
        if new.text.is_some() {
            self.section.text = new.text;
        }
        self.refresh(new.transition);
    }

    /// `refresh(transition)`: the flaps whose character changes start spinning.
    fn refresh(&mut self, transition: bool) {
        let Some(text) = self.section.text.clone() else {
            return;
        };
        let n = self.spinning.len();
        let new: String = if !self.section.single_flap {
            let t = if self.section.right_aligned {
                text.trim().to_owned()
            } else {
                text
            };
            let upper: Vec<char> = t.to_uppercase().chars().take(n).collect();
            let pad = " ".repeat(n - upper.len());
            let body: String = upper.into_iter().collect();
            let new = if self.section.right_aligned {
                format!("{pad}{body}")
            } else {
                format!("{body}{pad}")
            };
            if !self.shown.is_empty() {
                for ((spin, a), b) in self
                    .spinning
                    .iter_mut()
                    .zip(self.shown.chars())
                    .zip(new.chars())
                {
                    *spin |= transition && a != b;
                }
            }
            new
        } else {
            if !self.shown.is_empty()
                && let Some(spin) = self.spinning.first_mut()
            {
                *spin |= transition && text != self.shown;
            }
            text
        };
        self.shown = new;
        self.spinning_ticks = 0;
    }

    /// `tick(instant, random)`: how many flaps turned this tick. `next_int(bound)` is the
    /// level's random.
    pub fn tick(&mut self, instant: bool, next_int: &mut impl FnMut(i32) -> i32) -> i32 {
        let max = 4.max((self.options as f32 * 1.75) as i32);
        if self.spinning_ticks > max {
            return 0;
        }
        self.spinning_ticks += 1;
        if self.spinning_ticks <= max && self.spinning_ticks < 2 {
            return if self.spinning_ticks == 1 {
                0
            } else {
                self.spinning.len() as i32
            };
        }
        let mut spinning = 0;
        let n = self.spinning.len();
        for i in 0..n {
            let chance = (8 - self.spinning_ticks).clamp(1, 10);
            let mut cont = !instant && next_int(chance * max / 4) != 0;
            cont &= max > 5 || self.spinning_ticks < 2;
            self.spinning[i] &= cont;
            if i > 0 && next_int(3) > 0 {
                self.spinning[i - 1] &= cont;
            }
            if i < n - 1 && next_int(3) > 0 {
                self.spinning[i + 1] &= cont;
            }
            if self.spinning_ticks > max {
                self.spinning[i] = false;
            }
            if self.spinning[i] {
                spinning += 1;
            }
        }
        spinning
    }

    /// No tick left to animate.
    pub fn settled(&self) -> bool {
        self.spinning_ticks > 4.max((self.options as f32 * 1.75) as i32)
    }
}

// ---------------------------------------------------------------------------------------------
// Nixie tubes

/// `DoubleFaceAttachedBlock.DoubleAttachFace`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Floor,
    Wall,
    WallReversed,
    Ceiling,
}

impl Face {
    pub fn read(v: &str) -> Option<Face> {
        Some(match v {
            "floor" => Face::Floor,
            "wall" => Face::Wall,
            "wall_reversed" => Face::WallReversed,
            "ceiling" => Face::Ceiling,
            _ => return None,
        })
    }
}

/// Every colour of nixie tube (`AllBlocks.ORANGE_NIXIE_TUBE`, `NIXIE_TUBES`).
pub fn is_nixie(b: Block) -> bool {
    matches!(
        b,
        Block::NixieTube
            | Block::WhiteNixieTube
            | Block::LightGrayNixieTube
            | Block::GrayNixieTube
            | Block::BlackNixieTube
            | Block::BrownNixieTube
            | Block::RedNixieTube
            | Block::YellowNixieTube
            | Block::LimeNixieTube
            | Block::GreenNixieTube
            | Block::CyanNixieTube
            | Block::LightBlueNixieTube
            | Block::BlueNixieTube
            | Block::PurpleNixieTube
            | Block::MagentaNixieTube
            | Block::PinkNixieTube
    )
}

/// A nixie tube's state as far as rows go (`areNixieBlocksEqual` ignores the colour).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NixieState {
    pub facing: Dir,
    pub face: Face,
    pub waterlogged: bool,
}

/// `AABB.expandTowards`.
fn expand_towards((min, max): Corners, by: [i32; 3]) -> Corners {
    let by = by.map(f64::from);
    (
        std::array::from_fn(|i| min[i] + by[i].min(0.0)),
        std::array::from_fn(|i| max[i] + by[i].max(0.0)),
    )
}

/// `AABB.move` from block `from` to block `to`.
fn moved((min, max): Corners, from: [i32; 3], to: [i32; 3]) -> Corners {
    let by: [f64; 3] = std::array::from_fn(|i| f64::from(to[i]) - f64::from(from[i]));
    let add = |v: [f64; 3]| std::array::from_fn(|i| v[i] + by[i]);
    (add(min), add(max))
}

/// `DisplayBoardTarget.getMultiblockBounds`: the whole board of the one at `pos`, whose shape's
/// box is `shape`. Its `controller`, at its upper corner, has the block state's `facing` and is
/// `size` boards wide and high.
pub fn board_bounds(
    shape: Corners,
    pos: [i32; 3],
    controller: [i32; 3],
    facing: Dir,
    size: [i32; 2],
) -> Corners {
    // `getDirection` is against the state's facing.
    let across = clockwise(facing.opposite())
        .offset()
        .map(|v| v * (size[0] - 1));
    expand_towards(
        moved(shape, pos, controller),
        [across[0], 1 - size[1], across[2]],
    )
}

/// `NixieTubeDisplayTarget.getMultiblockBounds`: the whole `row` ([`walk_nixies`]) of the tube at
/// `pos`, whose shape's box is `shape`.
pub fn row_bounds(shape: Corners, pos: [i32; 3], row: &[[i32; 3]]) -> Corners {
    let (Some(first), Some(last)) = (row.first(), row.last()) else {
        return shape;
    };
    expand_towards(
        moved(shape, pos, *first),
        std::array::from_fn(|i| last[i] - first[i]),
    )
}

/// `NixieTubeBlock.getLeftNixieDirection`.
pub fn left_nixie(s: NixieState) -> Dir {
    match s.face {
        Face::Wall => Dir::Up,
        Face::WallReversed => Dir::Down,
        _ => s.facing.opposite(),
    }
}

/// `NixieTubeBlock.walkNixies` (no computers): the row through `start`, leftmost first; each
/// tube's place in it is its index.
pub fn walk_nixies(
    start: [i32; 3],
    nixie_at: impl Fn([i32; 3]) -> Option<NixieState>,
) -> Vec<[i32; 3]> {
    let Some(state) = nixie_at(start) else {
        return Vec::new();
    };
    let left = left_nixie(state);
    let mut cur = start;
    while nixie_at(step(cur, left, 1)) == Some(state) {
        cur = step(cur, left, 1);
    }
    let mut row = vec![cur];
    while nixie_at(step(cur, left.opposite(), 1)) == Some(state) {
        cur = step(cur, left.opposite(), 1);
        row.push(cur);
    }
    row
}

/// A nixie tube's custom text (`NixieTubeBlockEntity.customText`, `nixieIndex`); without one it
/// shows its redstone strength.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Nixie {
    pub custom: Option<String>,
    pub index: i32,
    pub redstone: i32,
}

impl Nixie {
    /// `displayCustomText`: false (nothing happens) when it already shows that text.
    pub fn display_custom_text(&mut self, text: &str, index: i32) -> bool {
        if self.custom.as_deref() == Some(text) {
            return false;
        }
        self.custom = Some(text.to_owned());
        self.index = index;
        true
    }

    /// `clearCustomText`: back to showing its redstone strength. False when it had no text.
    pub fn clear_custom_text(&mut self) -> bool {
        self.index = 0;
        self.custom.take().is_some()
    }

    /// `updateRedstoneStrength` (only for a tube that `reactsToRedstone`, without custom
    /// text): false when it already showed `strength`.
    pub fn update_redstone_strength(&mut self, strength: i32) -> bool {
        let cleared = self.clear_custom_text();
        let changed = cleared || self.redstone != strength;
        self.redstone = strength;
        changed
    }

    /// `getFullText`.
    pub fn full_text(&self) -> String {
        self.custom
            .clone()
            .unwrap_or_else(|| self.redstone.to_string())
    }

    /// `updateDisplayedStrings`: the two characters the tube shows.
    pub fn displayed(&self) -> (String, String) {
        match self.custom.as_deref().map(plain) {
            Some(t) => {
                let at = |i: i32| -> String {
                    t.chars()
                        .nth(i as usize)
                        .map_or_else(|| " ".to_owned(), String::from)
                };
                (at(self.index * 2), at(self.index * 2 + 1))
            }
            None => (
                if self.redstone < 10 { "0" } else { "1" }.to_owned(),
                (self.redstone % 10).to_string(),
            ),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Links

/// A display link's block entity: where it writes (`targetOffset`, `targetLine`), its source
/// and settings, and the game tick it is next due (`refreshTicks` as a deadline).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub target_offset: [i32; 3],
    pub target_line: i32,
    pub source: Option<Source>,
    /// The selected addon source's id when `source` is `Source::Addon`.
    pub addon_source: Option<String>,
    pub config: Config,
    pub due: Option<i64>,
    /// The last reading and the text it made, kept so an unchanged reading formats nothing.
    pub last: Option<(Reading, Target, Stats, Line)>,
    /// `factoryPanelSupport.getLinkedPanels`: the factory gauge panels joined to it (position
    /// and slot), in the order they were joined.
    pub panels: Vec<([i32; 3], u8)>,
}

impl Link {
    /// `getTargetPosition`.
    pub fn target(&self, pos: [i32; 3]) -> [i32; 3] {
        [
            pos[0] + self.target_offset[0],
            pos[1] + self.target_offset[1],
            pos[2] + self.target_offset[2],
        ]
    }

    /// The line for a reading: the one made last time when nothing it depends on changed.
    pub fn line(&mut self, reading: Reading, target: Target, stats: Stats, lang: &Lang) -> Line {
        if let Some((r, t, s, line)) = &self.last
            && *r == reading
            && *t == target
            && *s == stats
            // The stopwatch's text follows the clock, not only its reading.
            && self.source != Some(Source::StopWatch)
        {
            return line.clone();
        }
        let Some(source) = self.source else {
            return Line {
                text: None,
                kind: LineKind::Plain,
                entries: None,
                rows: None,
            };
        };
        let line = provide_line(source, &mut self.config, &reading, target, stats, lang);
        self.last = Some((reading, target, stats, line.clone()));
        line
    }
}

/// `DisplayLinkBlockEntity.getSourcePosition`: the block it is attached to (behind `facing`).
pub fn source_pos(pos: [i32; 3], facing: Dir) -> [i32; 3] {
    step(pos, facing.opposite(), 1)
}

/// One dimension's display links and targets.
#[derive(Default)]
pub struct Displays {
    pub links: HashMap<[i32; 3], Link>,
    /// (due tick, link) for every link with a source; stale entries are skipped.
    due: BTreeSet<(i64, [i32; 3])>,
    /// Links to schedule at the next tick (just placed, loaded or given a source).
    pub fresh: Vec<[i32; 3]>,
    /// Links to refresh now (`tickSource`: a source told them, `notifyGatherers`).
    pub pulses: Vec<[i32; 3]>,
    /// Links whose neighbours changed (`powered` may follow).
    pub checks: Vec<[i32; 3]>,
    pub nixies: HashMap<[i32; 3], Nixie>,
    /// Tubes placed or whose neighbours changed: they read their redstone power after the tick
    /// (`onPlace`, `neighborChanged` -> `tick`: `updateDisplayedRedstoneValue`).
    pub nixie_checks: Vec<[i32; 3]>,
    pub boards: HashMap<[i32; 3], Board>,
    /// Boards placed, removed or turned: their rows join again.
    pub board_checks: Vec<[i32; 3]>,
    /// `DisplayTarget.reserve`: (target, line) to the link that writes it.
    pub reserved: HashMap<([i32; 3], i32), [i32; 3]>,
    /// Nixie tubes and boards whose clients must be told again.
    pub shown: Vec<[i32; 3]>,
    /// Display positions whose clients must forget them.
    pub forgotten: Vec<[i32; 3]>,
}

impl Displays {
    /// A display block's state placed, loaded or changed (`CreateWorld::place`): links and
    /// tubes keep what was saved; a new board joins its neighbours.
    pub fn placed(&mut self, pos: [i32; 3], block: Block) {
        match block {
            // Its own `powered` changing finds it scheduled already.
            Block::DisplayLink if self.links.get(&pos).is_none_or(|l| l.due.is_none()) => {
                self.link_placed(pos)
            }
            Block::DisplayBoard if !self.boards.contains_key(&pos) => self.board_placed(pos),
            b if is_nixie(b) => self.nixie_placed(pos),
            _ => {}
        }
    }

    /// A display block gone (or turned into another block): true when it had saved state.
    pub fn removed(&mut self, pos: [i32; 3], block: Block) -> bool {
        match block {
            Block::DisplayLink => self.links.remove(&pos).is_some(),
            Block::DisplayBoard => {
                self.board_removed(pos);
                true
            }
            b if is_nixie(b) => {
                let had = self.nixies.get(&pos).is_some_and(|n| n.custom.is_some());
                self.nixie_removed(pos);
                had
            }
            _ => false,
        }
    }

    /// A link placed or loaded (its block found): kept as saved, scheduled at the next tick.
    pub fn link_placed(&mut self, pos: [i32; 3]) {
        self.links.entry(pos).or_default();
        self.fresh.push(pos);
        self.checks.push(pos);
    }

    /// `DisplayLinkBlockEntity.read`: `link` is what the one at `pos` holds now, its source read as
    /// long after the last time as its interval asks (`refreshTicks` goes on).
    pub fn link_read(&mut self, pos: [i32; 3], mut link: Link) {
        if let Some(was) = self.links.get(&pos)
            && let (Some(due), Some(old), Some(new)) = (was.due, was.source, link.source)
        {
            let due = due - old.refresh_ticks() + new.refresh_ticks();
            link.due = Some(due);
            self.due.insert((due, pos));
        }
        self.links.insert(pos, link);
        self.fresh.push(pos);
    }

    pub fn link_removed(&mut self, pos: [i32; 3]) {
        self.links.remove(&pos);
    }

    /// A tube placed or loaded: kept as saved; a new one is shown to clients and reads its
    /// power.
    pub fn nixie_placed(&mut self, pos: [i32; 3]) {
        if let std::collections::hash_map::Entry::Vacant(e) = self.nixies.entry(pos) {
            e.insert(Nixie::default());
            self.shown.push(pos);
        }
        self.nixie_checks.push(pos);
    }

    pub fn nixie_removed(&mut self, pos: [i32; 3]) {
        if self.nixies.remove(&pos).is_some() {
            self.forgotten.push(pos);
        }
    }

    pub fn board_placed(&mut self, pos: [i32; 3]) {
        self.boards.entry(pos).or_default();
        self.board_checks.push(pos);
    }

    pub fn board_removed(&mut self, pos: [i32; 3]) {
        if self.boards.remove(&pos).is_some() {
            self.forgotten.push(pos);
        }
        self.board_checks.push(pos);
    }

    /// Schedules a link `refresh_ticks` from `now` (`refreshTicks = 0`); none without a source.
    pub fn schedule(&mut self, pos: [i32; 3], now: i64) {
        let Some(link) = self.links.get_mut(&pos) else {
            return;
        };
        link.due = link.source.map(|s| now + s.refresh_ticks());
        if let Some(t) = link.due {
            self.due.insert((t, pos));
        }
    }

    /// The links due by `now` (`tick`: `refreshTicks` reached the source's interval), the fresh
    /// ones scheduled first. Nothing is looked at for links not due.
    pub fn take_due(&mut self, now: i64) -> Vec<[i32; 3]> {
        for pos in std::mem::take(&mut self.fresh) {
            if self.links.get(&pos).is_some_and(|l| l.due.is_none()) {
                self.schedule(pos, now);
            }
        }
        let mut out = Vec::new();
        while let Some(&(t, pos)) = self.due.first() {
            if t > now {
                break;
            }
            self.due.pop_first();
            if self.links.get(&pos).is_some_and(|l| l.due == Some(t)) {
                out.push(pos);
            }
        }
        out
    }

    /// Whether anything waits for this tick (the cheap test before the glue looks further).
    pub fn idle(&self, now: i64) -> bool {
        self.fresh.is_empty()
            && self.pulses.is_empty()
            && self.checks.is_empty()
            && self.nixie_checks.is_empty()
            && self.board_checks.is_empty()
            && self.shown.is_empty()
            && self.forgotten.is_empty()
            && self.due.first().is_none_or(|&(t, _)| t > now)
    }

    /// `DisplayLinkBlock.notifyGatherers`: links attached to `pos` with a source refresh.
    pub fn notify_gatherers(&mut self, pos: [i32; 3], facing_of: impl Fn([i32; 3]) -> Option<Dir>) {
        for d in Dir::ALL {
            let at = step(pos, d, 1);
            let Some(facing) = facing_of(at) else {
                continue;
            };
            // `getDirection() == d.getOpposite()`: it is attached to `pos`.
            if facing != d {
                continue;
            }
            if self.links.get(&at).is_some_and(|l| l.source.is_some()) {
                self.pulses.push(at);
            }
        }
    }

    /// `DisplayTarget.isReserved` without the clean-up: another link that is still a link
    /// (`is_link`) writes that line.
    pub fn is_reserved(
        &mut self,
        target: [i32; 3],
        line: i32,
        link: [i32; 3],
        is_link: impl Fn([i32; 3]) -> bool,
    ) -> bool {
        match self.reserved.get(&(target, line)) {
            None => false,
            Some(&by) if by != link && is_link(by) => true,
            Some(_) => {
                self.reserved.remove(&(target, line));
                false
            }
        }
    }

    /// `DisplayTarget.reserve` (line 0 is never reserved). True when that is news to save with the
    /// target.
    pub fn reserve(&mut self, target: [i32; 3], line: i32, link: [i32; 3]) -> bool {
        line != 0 && self.reserved.insert((target, line), link) != Some(link)
    }

    /// The block entity at `target` is gone, and the lines reserved in its data with it. True when
    /// it had any.
    pub fn target_gone(&mut self, target: [i32; 3]) -> bool {
        let had = self.reserved.len();
        self.reserved.retain(|(p, _), _| *p != target);
        self.reserved.len() < had
    }

    /// The lines reserved at the targets of a column, to save with it: (target, line, link).
    pub fn reserved_in(&self, cx: i32, cz: i32) -> Vec<([i32; 3], i32, [i32; 3])> {
        let mut out: Vec<_> = (self.reserved.iter())
            .filter(|((p, _), _)| (p[0] >> 4, p[2] >> 4) == (cx, cz))
            .map(|((target, line), link)| (*target, *line, *link))
            .collect();
        out.sort_unstable();
        out
    }

    /// Forgets a column (`chunk_unload`).
    pub fn column_unloaded(&mut self, cx: i32, cz: i32) {
        let inside = |p: &[i32; 3]| (p[0] >> 4, p[2] >> 4) == (cx, cz);
        self.links.retain(|p, _| !inside(p));
        self.nixies.retain(|p, _| !inside(p));
        self.boards.retain(|p, _| !inside(p));
        self.reserved.retain(|(p, _), _| !inside(p));
        self.due.retain(|(_, p)| !inside(p));
        for list in [
            &mut self.fresh,
            &mut self.pulses,
            &mut self.checks,
            &mut self.board_checks,
            &mut self.shown,
            &mut self.forgotten,
        ] {
            list.retain(|p| !inside(p));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Messages

/// What a client is told of a nixie tube or a board.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    /// A tube's custom text and place in its row (None: its redstone strength).
    Nixie {
        pos: [i32; 3],
        text: Option<String>,
        index: i32,
        redstone: i32,
    },
    /// A controller's size and lines (`FlapDisplayBlockEntity.write` for a client).
    Board {
        pos: [i32; 3],
        x_size: i32,
        y_size: i32,
        lines: Vec<Layout>,
        colour: Vec<Option<u8>>,
        glowing: Vec<bool>,
    },
    Forget {
        pos: [i32; 3],
    },
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    let b = &s.as_bytes()[..s.len().min(u16::MAX as usize)];
    out.extend_from_slice(&(b.len() as u16).to_le_bytes());
    out.extend_from_slice(b);
}

fn put_pos(out: &mut Vec<u8>, pos: [i32; 3]) {
    for v in pos {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

pub fn encode(shown: &[Shown]) -> Vec<u8> {
    let mut out = Vec::new();
    for s in shown {
        match s {
            Shown::Nixie {
                pos,
                text,
                index,
                redstone,
            } => {
                out.push(0);
                put_pos(&mut out, *pos);
                out.extend_from_slice(&index.to_le_bytes());
                out.extend_from_slice(&redstone.to_le_bytes());
                out.push(u8::from(text.is_some()));
                put_str(&mut out, text.as_deref().unwrap_or(""));
            }
            Shown::Board {
                pos,
                x_size,
                y_size,
                lines,
                colour,
                glowing,
            } => {
                out.push(1);
                put_pos(&mut out, *pos);
                out.extend_from_slice(&x_size.to_le_bytes());
                out.extend_from_slice(&y_size.to_le_bytes());
                out.push(lines.len() as u8);
                for (i, l) in lines.iter().enumerate() {
                    out.push(colour.get(i).copied().flatten().unwrap_or(255));
                    out.push(u8::from(glowing.get(i).copied().unwrap_or(false)));
                    put_str(&mut out, &l.key);
                    out.push(l.sections.len() as u8);
                    for s in &l.sections {
                        out.extend_from_slice(&s.size.to_le_bytes());
                        out.push(s.cycle as u8);
                        out.push(
                            u8::from(s.single_flap)
                                | u8::from(s.has_gap) << 1
                                | u8::from(s.right_aligned) << 2
                                | u8::from(s.wide) << 3
                                | u8::from(s.transition) << 4
                                | u8::from(s.text.is_some()) << 5,
                        );
                        put_str(&mut out, s.text.as_deref().unwrap_or(""));
                    }
                }
            }
            Shown::Forget { pos } => {
                out.push(2);
                put_pos(&mut out, *pos);
            }
        }
    }
    out
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let (a, b) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f32(&mut self) -> Option<f32> {
        Some(f32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn pos(&mut self) -> Option<[i32; 3]> {
        Some([self.i32()?, self.i32()?, self.i32()?])
    }
    fn str(&mut self) -> Option<String> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().ok()?);
        Some(String::from_utf8_lossy(self.take(usize::from(n))?).into_owned())
    }
}

/// The most blocks a board sent to clients is wide or high: [`controller_status`] stops at 33.
const MAX_BOARD: i32 = 64;

/// The widest section sent to clients, in pixels: four times the 1024 of a summary over 32 blocks.
const MAX_SECTION: f32 = 4096.0;

pub fn decode(data: &[u8]) -> Vec<Shown> {
    let mut r = Reader(data);
    let mut out = Vec::new();
    let one = |r: &mut Reader| -> Option<Shown> {
        Some(match r.u8()? {
            0 => {
                let pos = r.pos()?;
                let index = r.i32()?;
                let redstone = r.i32()?;
                let has = r.u8()? != 0;
                let text = r.str()?;
                Shown::Nixie {
                    pos,
                    text: has.then_some(text),
                    index,
                    redstone,
                }
            }
            1 => {
                let pos = r.pos()?;
                let mut size = || r.i32().filter(|n| (1..=MAX_BOARD).contains(n));
                let (x_size, y_size) = (size()?, size()?);
                let n = r.u8()?;
                let (mut lines, mut colour, mut glowing) = (Vec::new(), Vec::new(), Vec::new());
                for _ in 0..n {
                    let c = r.u8()?;
                    colour.push((c != 255).then_some(c));
                    glowing.push(r.u8()? != 0);
                    let key = r.str()?;
                    let m = r.u8()?;
                    let mut sections = Vec::new();
                    for _ in 0..m {
                        let size = r.f32()?.clamp(-MAX_SECTION, MAX_SECTION);
                        let cycle = *Cycle::ALL.get(usize::from(r.u8()?))?;
                        let f = r.u8()?;
                        let text = r.str()?;
                        sections.push(Section {
                            size,
                            cycle,
                            single_flap: f & 1 != 0,
                            has_gap: f & 2 != 0,
                            right_aligned: f & 4 != 0,
                            wide: f & 8 != 0,
                            transition: f & 16 != 0,
                            text: (f & 32 != 0).then_some(text),
                        });
                    }
                    lines.push(Layout { key, sections });
                }
                Shown::Board {
                    pos,
                    x_size,
                    y_size,
                    lines,
                    colour,
                    glowing,
                }
            }
            2 => Shown::Forget { pos: r.pos()? },
            _ => return None,
        })
    };
    while !r.0.is_empty() {
        match one(&mut r) {
            Some(s) => out.push(s),
            None => break,
        }
    }
    out
}

/// One string `NixieTubeRenderer` draws: its pose from the block's corner in font pixels (x
/// right, y down, a glyph 8 high, as `Font.drawInBatch` takes the pose stack), and its colour.
#[derive(Clone, Debug, PartialEq)]
pub struct TubeText {
    pub pose: crate::math::Mat4,
    pub text: String,
    pub color: u32,
}

/// `DyeHelper.getDyeColors`: a dye's bright and dark colours.
pub fn dye_colors(c: crate::dye::DyeColor) -> (u32, u32) {
    use crate::dye::DyeColor::*;
    match c {
        Black => (0x45403B, 0x21201F),
        Red => (0xB13937, 0x632737),
        Green => (0x208A46, 0x1D6045),
        Brown => (0xAC855C, 0x68533E),
        Blue => (0x5391E1, 0x504B90),
        Gray => (0x5D666F, 0x313538),
        LightGray => (0x95969B, 0x707070),
        Purple => (0x9F54AE, 0x63366C),
        Cyan => (0x3EABB4, 0x3C7872),
        Pink => (0xD5A8CB, 0xB86B95),
        Lime => (0xA3DF55, 0x4FB16F),
        Yellow => (0xE6D756, 0xE9AC29),
        LightBlue => (0x69CED2, 0x508AA5),
        Orange => (0xEE9246, 0xD94927),
        Magenta => (0xF062B0, 0xC04488),
        White => (0xEDEAE5, 0xBBB6B0),
    }
}

/// Catnip's `Color.mixColors`: each channel `a + (b - a) * w`.
pub(crate) fn mix_colors(a: u32, b: u32, w: f32) -> u32 {
    let ch = |c: u32, s: u32| ((c >> s) & 255) as f32;
    [16, 8, 0].into_iter().fold(0, |out, s| {
        let v = ch(a, s) + (ch(b, s) - ch(a, s)) * w;
        out | ((v as i32).clamp(0, 255) as u32) << s
    })
}

/// Catnip's `AngleHelper.horizontalAngle`.
pub fn horizontal_angle(d: Dir) -> f32 {
    let y = match d {
        Dir::South => 0.0,
        Dir::West => 90.0,
        Dir::North => 180.0,
        Dir::East => 270.0,
        _ => return 0.0,
    };
    if d.axis() == crate::kinetics::Axis::X {
        -y
    } else {
        y
    }
}

/// `NixieTubeRenderer.renderSafe` without a signal: each tube's character (`left` 4 px to its
/// left, `right` 4 px right) drawn front and back with their shadows (`drawTube`), full bright.
/// `width` is the font's width of a string. Without flicker: `nixie_flickering`'s with none.
pub fn nixie_texts(
    face: Face,
    facing: Dir,
    colour: crate::dye::DyeColor,
    left: &str,
    right: &str,
    width: impl Fn(&str) -> f32,
) -> Vec<TubeText> {
    nixie_flickering(face, facing, colour, [left, right], width, [0.0; 2])
}

/// `nixie_texts` with each tube's front flickering `flicker` (`random.nextFloat()`, drawn anew
/// each frame) of a quarter of the way toward the dark colour.
pub fn nixie_flickering(
    face: Face,
    facing: Dir,
    colour: crate::dye::DyeColor,
    chars: [&str; 2],
    width: impl Fn(&str) -> f32,
    flicker: [f32; 2],
) -> Vec<TubeText> {
    let [left, right] = chars;
    use crate::math::{Mat4, Vec3};
    use Face as DoubleFace;
    let y_rot = horizontal_angle(facing) - 90.0
        + if face == DoubleFace::WallReversed {
            180.0
        } else {
            0.0
        };
    let x_rot: f32 = match face {
        DoubleFace::Wall => -90.0,
        DoubleFace::WallReversed => 90.0,
        _ => 0.0,
    };
    // center, rotateY, rotateZ, uncenter, then center again.
    let base = Mat4::from_translation(Vec3::splat(0.5))
        * Mat4::from_rotation_y(y_rot.to_radians())
        * Mat4::from_rotation_z(x_rot.to_radians());
    let height = if face == DoubleFace::Ceiling {
        5.0
    } else {
        3.0
    };
    let scale = 1.0 / 20.0;
    let (bright, dark) = dye_colors(colour);
    let shadow = 0.5;
    let mut out = Vec::new();
    for (k, (dx, c)) in [(-4.0 / 16.0, left), (4.0 / 16.0, right)]
        .into_iter()
        .enumerate()
    {
        let tube = base
            * Mat4::from_translation(Vec3::new(dx, 0.0, 0.0))
            * Mat4::from_scale(Vec3::new(scale, -scale, scale));
        let w = width(c);
        let lift = Mat4::from_translation(Vec3::new((w - shadow) / -2.0, -height, 0.0));
        let front = tube * lift;
        out.push(TubeText {
            pose: front,
            text: c.to_owned(),
            color: mix_colors(bright, dark, flicker[k] / 4.0),
        });
        out.push(TubeText {
            pose: front * Mat4::from_translation(Vec3::new(shadow, shadow, -1.0 / 16.0)),
            text: c.to_owned(),
            color: dark,
        });
        let back = tube * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)) * lift;
        out.push(TubeText {
            pose: back,
            text: c.to_owned(),
            color: dark,
        });
        out.push(TubeText {
            pose: back * Mat4::from_translation(Vec3::new(-shadow, shadow, -1.0 / 16.0)),
            text: c.to_owned(),
            color: mix_colors(dark, 0, 0.35),
        });
    }
    out
}

/// One string `FlapDisplayRenderer` draws: its pose from the controller's corner in font pixels
/// (as `TubeText`), its ARGB colour and whether it glows (full bright).
#[derive(Clone, Debug, PartialEq)]
pub struct FlapText {
    pub pose: crate::math::Mat4,
    pub text: String,
    pub color: u32,
    pub full_bright: bool,
}

/// `FlapDisplayBlockEntity.getLineColor`: a dyed line's bright colour, else the flaps' cream.
pub fn line_color(colour: Option<u8>) -> u32 {
    colour
        .and_then(|c| crate::dye::DyeColor::ALL.get(usize::from(c)).copied())
        .map_or(0xFF_D3C6BA, |c| dye_colors(c).0 | 0xFF00_0000)
}

/// A board's lines as `FlapDisplayRenderer.renderSafe` draws them from its controller facing
/// `facing`, `x_size` blocks wide: each line centred across the board, 16 px under the last; its
/// sections one after another (`size`, then 8 px for a gap, else 1); a section of separate flaps
/// draws each character centred in its flap (7 px, 9 wide), a single flap its text as one string.
/// A line's colour (`line_color`) is drawn at alpha .85, .975 and full bright when it glows.
/// Flaps still spinning (`FlapDisplayRenderOutput.accept`) show their cycle's characters, the
/// half-turned `-` and `_`, dimmed to .75; a single flap cycles its options every 3 ticks. `ticks`
/// is the client's tick count (the time a spinning flap is at: Create's frame time, taken at the
/// tick), `running` whether the board turns fast enough to animate (stopped flaps hold still).
/// `options` are each cycle's flap options (`Cycle::ALL` order); `width` the font's width of a
/// string. Spaces draw nothing.
#[allow(clippy::too_many_arguments)]
pub fn board_texts(
    facing: Dir,
    x_size: i32,
    lines: &[(String, Vec<ShownSection>)],
    colour: &[Option<u8>],
    glowing: &[bool],
    options: &[Vec<String>],
    running: bool,
    ticks: i64,
    width: impl Fn(&str) -> f32,
) -> Vec<FlapText> {
    use crate::math::{Mat4, Vec3};
    let t = |x: f32, y: f32, z: f32| Mat4::from_translation(Vec3::new(x, y, z));
    let scale = 1.0 / 32.0;
    // center, rotateY, uncenter, back 3 px; up a block and out to the front; to font pixels.
    let base = t(0.5, 0.5, 0.5)
        * Mat4::from_rotation_y(horizontal_angle(facing).to_radians())
        * t(-0.5, -0.5, -0.5)
        * t(0.0, 0.0, -3.0 / 16.0)
        * t(0.0, 1.0, 1.0)
        * Mat4::from_scale(Vec3::new(scale, -scale, scale))
        * t(0.0, 0.0, 0.5);
    let (paused_ticks, time) = if running {
        (ticks, ticks as f32)
    } else {
        (0, 0.0)
    };
    let channel =
        |c: u32, s: u32, dim: f32| ((((c >> s) & 255) as f32 / 255.0 * dim) * 255.0) as u32;
    let mut out = Vec::new();
    for (j, (_, sections)) in lines.iter().enumerate() {
        let base_color = line_color(colour.get(j).copied().flatten());
        let glows = glowing.get(j).copied().unwrap_or(false);
        let alpha = ((if glows { 0.975f32 } else { 0.85 }) * 255.0) as u32;
        let color = |dim: f32| {
            alpha << 24
                | channel(base_color, 16, dim) << 16
                | channel(base_color, 8, dim) << 8
                | channel(base_color, 0, dim)
        };
        let gap = |s: &ShownSection| s.section.size + if s.section.has_gap { 8.0 } else { 1.0 };
        let w: f32 = sections.iter().map(gap).sum();
        let mut at =
            base * t(0.0, 16.0 * j as f32, 0.0) * t(x_size as f32 * 16.0 - w / 2.0 + 1.0, 4.5, 0.0);
        for (i, s) in sections.iter().enumerate() {
            let cycle = options
                .get(s.section.cycle as usize)
                .map_or(&[][..], Vec::as_slice);
            let spinning = |k: usize| s.spinning.get(k).copied().unwrap_or(false);
            let mut push = |x: f32, text: String, dim: f32| {
                out.push(FlapText {
                    pose: at * t(x, 0.0, 0.0),
                    text,
                    color: color(dim),
                    full_bright: glows,
                })
            };
            if !s.section.single_flap {
                let standard = if s.section.wide {
                    WIDE_MONOSPACE
                } else {
                    MONOSPACE
                };
                for (k, c) in s.shown.chars().enumerate() {
                    let (glyph, dim) = if spinning(k) && !cycle.is_empty() {
                        let speed = if s.spinning_ticks > 5 && s.spinning_ticks < 20 {
                            1.75
                        } else {
                            2.5
                        };
                        let turn = time / speed + k as f32 * 16.83 + j as f32 * 0.75;
                        let partial = turn % 1.0;
                        let flap = cycle[turn as usize % cycle.len()]
                            .chars()
                            .next()
                            .unwrap_or(' ');
                        let glyph = if !running || partial <= 0.5 {
                            flap
                        } else if partial > 0.75 {
                            '_'
                        } else {
                            '-'
                        };
                        (glyph, 0.75)
                    } else {
                        (c, 1.0)
                    };
                    if glyph == ' ' {
                        continue;
                    }
                    let g = glyph.to_string();
                    let gw = width(&g);
                    push(k as f32 * standard + (standard - gw) / 2.0, g, dim);
                }
            } else if spinning(0) && !cycle.is_empty() {
                // `cyclingOptions[(ticks / 3 + i * 13) % length]`, each glyph swapped for a dash
                // or a dot by its width two ticks in three, dimmed then.
                let text = &cycle[(ticks.max(0) as usize / 3 + i * 13) % cycle.len()];
                let mut x = 0.0;
                for c in text.chars() {
                    let gw = width(&c.to_string());
                    let phase = paused_ticks.rem_euclid(3);
                    let glyph = match phase {
                        0 if gw == 6.0 => '-',
                        0 if gw == 1.0 => '\'',
                        2 if gw == 6.0 => '_',
                        2 if gw == 1.0 => '.',
                        _ => c,
                    };
                    if glyph != ' ' {
                        push(x, glyph.to_string(), if phase == 1 { 1.0 } else { 0.75 });
                    }
                    x += gw;
                }
            } else if !s.shown.trim().is_empty() {
                push(0.0, s.shown.clone(), 1.0);
            }
            at *= t(gap(s), 0.0, 0.0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(section: Section, text: &str) -> ShownSection {
        let mut s = section;
        s.text = Some(text.into());
        ShownSection::new(s, 4)
    }

    #[test]
    fn a_boiler_reads_as_boiler_display_source_writes_it() {
        let lang = Lang::EN_US;
        // A 4-block tank on lava with one engine and no water: passive heat, size 1.
        let b = BoilerView {
            passive: true,
            active_heat: 0,
            for_size: 1,
            for_water: 0,
        };
        let sign = Stats {
            rows: 4,
            columns: 15,
        };
        let (text, _, _) = boiler_text(Some(&b), Target::Sign { hanging: false }, sign, &lang);
        assert_eq!(text[0], "Boiler:  Idle");
        // min 0, max 1: no green, the size's one level dark green, four greys.
        assert_eq!(plain(&text[1]), "Size....... |||||");
        assert_eq!(plain(&text[3]), "Heat...... |||||");
        assert_eq!(
            spans(&text[1]),
            vec![
                ("Size".to_string(), None),
                ("....... ".to_string(), Some(DARK_GRAY)),
                ("|".to_string(), Some(DARK_GREEN)),
                ("||||".to_string(), Some(DARK_GRAY)),
            ]
        );
        assert_eq!(
            truncate(&text[1], 13),
            "Size\u{E000}555555....... \u{E001}\u{E000}00AA00|\u{E001}"
        );
        let board = Stats {
            rows: 4,
            columns: 22,
        };
        let (_, flap, _) = boiler_text(Some(&b), Target::Board, board, &lang);
        assert_eq!(flap[0], vec!["Boiler Status:  Idle".to_string()]);
        assert_eq!(flap[1], vec![" Size".to_string(), "\u{2592}".to_string()]);
        assert_eq!(flap[2], vec!["Water".to_string(), "\u{2591}".to_string()]);
        // Too few rows: the two lines of "not enough space".
        let small = Stats {
            rows: 2,
            columns: 22,
        };
        let (text, flap, _) = boiler_text(Some(&b), Target::Board, small, &lang);
        assert_eq!(text, vec!["Not enough space ", "for Boiler Status"]);
        assert_eq!(flap.len(), 2);
        let one = Stats {
            rows: 1,
            columns: 22,
        };
        let (text, _, _) = boiler_text(Some(&b), Target::Nixie, one, &lang);
        assert_eq!(text, vec!["Not enough space for Boiler Status"]);
    }

    #[test]
    fn boiler_status_is_localized_with_its_level_as_an_argument() {
        let lang = Lang {
            resolve: &|key, args| match key {
                "create.boiler.idle" => {
                    assert!(args.is_empty());
                    "En veille".into()
                }
                "create.boiler.status_short" => {
                    assert_eq!(args, ["En veille"]);
                    format!("{} : chaudière", args[0])
                }
                _ => key.to_owned(),
            },
        };
        let b = BoilerView {
            passive: true,
            active_heat: 0,
            for_size: 1,
            for_water: 0,
        };
        let (text, _, _) = boiler_text(
            Some(&b),
            Target::Sign { hanging: false },
            Stats {
                rows: 4,
                columns: 15,
            },
            &lang,
        );
        assert_eq!(text[0], "En veille : chaudière");
        assert!(plain(&text[1]).starts_with("create.boiler.size"));
    }

    #[test]
    fn a_waiting_train_tells_its_status() {
        use crate::schedule::{Condition, Entry, Runtime, Schedule, State, TimeUnit};
        let lang = Lang::EN_US;
        let schedule = Schedule {
            entries: vec![
                Entry::station(
                    "A",
                    vec![vec![Condition::Delay {
                        value: 30,
                        unit: TimeUnit::Seconds,
                    }]],
                ),
                Entry::station("B", vec![vec![Condition::Powered]]),
            ],
            cyclic: true,
            saved_progress: 0,
        };
        let mut r = Runtime {
            state: State::PostTransit,
            progress: vec![(0, 100)],
            ..Runtime::default()
        };
        // 500 ticks left: 25 seconds.
        assert_eq!(
            train_status(Some(&schedule), &r, 0, 0, &lang).as_deref(),
            Some("Departs in 25 Seconds")
        );
        r.current = 1;
        assert_eq!(
            train_status(Some(&schedule), &r, 0, 0, &lang).as_deref(),
            Some("Waiting for redstone")
        );
        r.state = State::InTransit;
        assert_eq!(train_status(Some(&schedule), &r, 0, 0, &lang), None);
        assert_eq!(train_status(None, &r, 0, 0, &lang), None);
    }

    #[test]
    fn a_train_waiting_on_its_cargo_tells_how_much_it_has() {
        use crate::schedule::{Condition, Entry, Op, Runtime, Schedule, State};
        let status = |condition: Condition, counted| {
            let schedule = Schedule {
                entries: vec![Entry::station("A", vec![vec![condition]])],
                cyclic: true,
                saved_progress: 0,
            };
            let r = Runtime {
                state: State::PostTransit,
                progress: vec![(0, 1)],
                counted,
                ..Runtime::default()
            };
            train_status(Some(&schedule), &r, 0, 0, &Lang::EN_US)
        };
        let items = |op, threshold, stacks| Condition::ItemThreshold {
            op,
            threshold,
            stacks,
            item: Vec::new(),
        };
        let fluid = Condition::FluidThreshold {
            op: Op::Equal,
            threshold: 8,
            item: Vec::new(),
        };
        for (condition, counted, says) in [
            (items(Op::Greater, 10, false), Some(4), "Cargo: 4/11 Items"),
            (items(Op::Less, 10, true), Some(12), "Cargo: 12/9 Stacks"),
            (items(Op::Less, 0, false), Some(3), "Cargo: 3/0 Items"),
            (fluid, Some(5), "Cargo: 5/8 Buckets"),
            (items(Op::Greater, 10, false), None, ""),
        ] {
            assert_eq!(status(condition, counted).as_deref(), Some(says));
        }
    }

    #[test]
    fn boards_draw_their_flaps_as_flap_display_renderer_does() {
        let at = |m: crate::math::Mat4| m.transform_point3(crate::math::Vec3::ZERO);
        let near =
            |a: crate::math::Vec3, b: [f32; 3]| (a - crate::math::Vec3::from(b)).length() < 1e-5;
        let options: Vec<Vec<String>> =
            Cycle::ALL.iter().map(|c| c.options(&Lang::EN_US)).collect();
        // A board one block wide facing south: four flaps (28 px); "AB" settled, two lines.
        let line = |t: &str| {
            (
                "Default".to_owned(),
                vec![shown(Section::new(28.0, Cycle::Alphabet, false, false), t)],
            )
        };
        let lines = vec![line("ab"), line("C")];
        let texts = board_texts(
            Dir::South,
            1,
            &lines,
            &[None, Some(14)],
            &[false, true],
            &options,
            true,
            100,
            |_| 5.0,
        );
        let chars: Vec<&str> = texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            chars,
            ["A", "B", "C"],
            "upper case, spaces drawn as nothing"
        );
        // Centred: 16 - (28 + 1) / 2 + 1 = 2.5 px in, each character in the middle of its 7 px
        // flap (a glyph 5 wide: 1 px in); 4.5 px down; 1/32 a block a px, in front of the face.
        let z = 1.0 - 3.0 / 16.0 + 0.5 / 32.0;
        assert!(
            near(at(texts[0].pose), [3.5 / 32.0, 1.0 - 4.5 / 32.0, z]),
            "{}",
            at(texts[0].pose)
        );
        assert!(near(at(texts[1].pose), [10.5 / 32.0, 1.0 - 4.5 / 32.0, z]));
        // The second line 16 px lower.
        assert!(near(at(texts[2].pose), [3.5 / 32.0, 1.0 - 20.5 / 32.0, z]));
        // Cream at .85, or a red dye's bright colour at .975, full bright, for a glowing line.
        assert_eq!((texts[0].color >> 24, texts[0].full_bright), (216, false));
        let rgb = |c: u32| [(c >> 16) & 255, (c >> 8) & 255, c & 255];
        for (got, want) in rgb(texts[0].color).into_iter().zip(rgb(0xD3C6BA)) {
            assert!(got.abs_diff(want) <= 1, "{:x}", texts[0].color);
        }
        assert_eq!((texts[2].color >> 24, texts[2].full_bright), (248, true));
        for (got, want) in rgb(texts[2].color).into_iter().zip(rgb(0xB13937)) {
            assert!(got.abs_diff(want) <= 1, "{:x}", texts[2].color);
        }
        // Facing north the board turns half round: the text runs from the east side.
        let north = board_texts(Dir::North, 1, &lines, &[], &[], &options, true, 0, |_| 5.0);
        assert!(
            near(
                at(north[0].pose),
                [1.0 - 3.5 / 32.0, 1.0 - 4.5 / 32.0, 1.0 - z]
            ),
            "{}",
            at(north[0].pose)
        );
        // Sections side by side: a 14 px one with a gap, then a single flap with its text as one
        // string: the line is 14 + 8 + 14 + 1 wide.
        let two = vec![(
            "Labeled".to_owned(),
            vec![
                shown(Section::new(14.0, Cycle::Alphabet, false, true), "x"),
                shown(Section::new(14.0, Cycle::Instant, true, false), "Hi there"),
            ],
        )];
        let texts = board_texts(Dir::South, 1, &two, &[], &[], &options, true, 0, |_| 6.0);
        assert_eq!(texts.len(), 2);
        assert_eq!(texts[1].text, "Hi there");
        let start = 16.0 - 37.0 / 2.0 + 1.0;
        assert!(near(
            at(texts[0].pose),
            [(start + 0.5) / 32.0, 1.0 - 4.5 / 32.0, z]
        ));
        assert!(near(
            at(texts[1].pose),
            [(start + 22.0) / 32.0, 1.0 - 4.5 / 32.0, z]
        ));
    }

    #[test]
    fn spinning_flaps_show_their_cycle_dimmed() {
        let options: Vec<Vec<String>> =
            Cycle::ALL.iter().map(|c| c.options(&Lang::EN_US)).collect();
        // "A" turning to "B" (a transition): its first flap spins.
        let mut s = shown(Section::new(7.0, Cycle::Alphabet, false, false), "A");
        s.section.set_text("B");
        s.refresh(true);
        assert!(s.spinning[0]);
        let lines = vec![("Default".to_owned(), vec![s])];
        let draw = |running: bool, ticks: i64| {
            board_texts(
                Dir::South,
                1,
                &lines,
                &[],
                &[],
                &options,
                running,
                ticks,
                |_| 5.0,
            )
        };
        // Running at tick 5: two turns of 2.5 ticks, the third option (the first is a blank),
        // dimmed to .75.
        let third = options[0][2].chars().next().unwrap().to_string();
        let t = draw(true, 5);
        assert_eq!(t[0].text, third);
        assert!(((t[0].color >> 16) & 255) < 0xD3 * 3 / 4 + 1);
        // At tick 0, the blank: nothing drawn.
        assert!(draw(true, 0).is_empty());
        // At tick 2 the flap is 0.8 of the way round its turn: `_`.
        assert_eq!(draw(true, 2)[0].text, "_");
        // At tick 4, 0.6 of the way round: `-`.
        assert_eq!(draw(true, 4)[0].text, "-");
        // Stopped: the flap holds its first option (the blank) whatever the tick.
        assert!(draw(false, 2).is_empty() && draw(false, 5).is_empty());
        // Settled, it shows its text.
        let mut done = lines.clone();
        done[0].1[0].spinning[0] = false;
        let t = board_texts(Dir::South, 1, &done, &[], &[], &options, true, 2, |_| 5.0);
        assert_eq!(t[0].text, "B");
        assert!(
            ((t[0].color >> 16) & 255) >= 0xD2,
            "not dimmed: {:x}",
            t[0].color
        );
    }

    #[test]
    fn nixie_tubes_draw_each_character_four_times_in_their_tube() {
        use crate::dye::DyeColor;
        let t = nixie_texts(Face::Floor, Dir::North, DyeColor::Orange, "1", "5", |_| 5.0);
        assert_eq!(t.len(), 8);
        assert_eq!((t[0].text.as_str(), t[0].color), ("1", 0xEE9246));
        assert_eq!((t[1].color, t[2].color), (0xD94927, 0xD94927));
        assert_eq!(t[3].color, mix_colors(0xD94927, 0, 0.35));
        assert_eq!(t[4].text, "5");
        // On the floor facing north the tubes' x turns onto z: the two lie along z, 8 px apart.
        let at = |m: crate::math::Mat4| m.transform_point3(crate::math::Vec3::ZERO);
        let (a, b) = (at(t[0].pose), at(t[4].pose));
        assert!((a.x - b.x).abs() < 1e-5, "{a} {b}");
        assert!(((a.z - b.z).abs() - 0.5).abs() < 1e-5, "{a} {b}");
        // 3 font px above the centre, at 1/20 a block a px.
        assert!((a.y - (0.5 + 3.0 / 20.0)).abs() < 1e-5, "{a}");
        assert_eq!(mix_colors(0xFF0000, 0, 0.5), 0x7F0000);
    }

    const BOARD: Stats = Stats {
        rows: 2,
        columns: 9,
    };
    const NIXIE: Stats = Stats {
        rows: 1,
        columns: 4,
    };
    const SIGN: Stats = Stats {
        rows: 4,
        columns: 15,
    };

    fn line(
        source: Source,
        config: &mut Config,
        reading: Reading,
        target: Target,
        stats: Stats,
    ) -> Option<String> {
        provide_line(source, config, &reading, target, stats, &Lang::EN_US).text
    }

    #[test]
    fn speed_is_formatted_as_create_does() {
        let mut c = Config::default();
        let speed = |c: &mut Config, s: f32| {
            line(
                Source::KineticSpeed,
                c,
                Reading::Speed(Some(s)),
                Target::Nixie,
                NIXIE,
            )
        };
        // CreateLang.number(speed).space().translate("generic.unit.rpm"), absolute by default.
        assert_eq!(speed(&mut c, -16.0).as_deref(), Some("16 RPM"));
        assert_eq!(speed(&mut c, 1234.5).as_deref(), Some("1,234.5 RPM"));
        assert_eq!(speed(&mut c, 0.333).as_deref(), Some("0.33 RPM"));
        c.directional = 1;
        assert_eq!(speed(&mut c, -16.0).as_deref(), Some("-16 RPM"));
        assert_eq!(speed(&mut c, -0.000001).as_deref(), Some("0 RPM"));
        // Not a speedometer: ZERO.
        assert_eq!(
            line(
                Source::KineticSpeed,
                &mut c,
                Reading::Speed(None),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("0")
        );
        // The label, with a space, before the line.
        c.label = "Speed".into();
        let l = provide_line(
            Source::KineticSpeed,
            &mut c,
            &Reading::Speed(Some(32.0)),
            Target::Sign { hanging: false },
            SIGN,
            &Lang::EN_US,
        );
        assert_eq!(
            provide_text(
                Source::KineticSpeed,
                &c,
                &l,
                Target::Sign { hanging: false },
                &Lang::EN_US,
            ),
            vec!["Speed 32 RPM".to_string()]
        );
        assert_eq!(
            provide_flap_text(Source::KineticSpeed, &c, &l, &Lang::EN_US),
            vec![vec!["Speed ".to_string(), "32 RPM".to_string()]]
        );
    }

    #[test]
    fn stress_modes_and_bars() {
        let mut c = Config::default();
        let r = Reading::Stress(Some((256.0, 1024.0)));
        // Mode 0: a bar as wide as the target's columns, on a sign 6/9 of them (10, 2 filled).
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Sign { hanging: false },
                SIGN
            )
            .as_deref(),
            Some(
                "\u{2588}\u{2588}\u{2592}\u{2592}\u{2592}\u{2592}\u{2592}\u{2592}\u{2592}\u{2592}"
            )
        );
        // On a nixie row of 4 characters: one of four filled.
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("\u{2588}\u{2592}\u{2592}\u{2592}")
        );
        // On a board of 9 columns: 7 wide characters (9 * 7 / 9).
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Board,
                BOARD
            )
            .map(|s| s.chars().count()),
            Some(7)
        );
        c.mode = 1;
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("25%")
        );
        c.mode = 2;
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("256su")
        );
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Board,
                BOARD
            )
            .as_deref(),
            Some("256 su")
        );
        c.mode = 3;
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("1,024su")
        );
        c.mode = 4;
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                r.clone(),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("768su")
        );
        // No capacity: 0 whatever the mode.
        assert_eq!(
            line(
                Source::KineticStress,
                &mut c,
                Reading::Stress(Some((5.0, 0.0))),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("0su")
        );
        // Not a stressometer: EMPTY_LINE, an empty text.
        let l = provide_line(
            Source::KineticStress,
            &mut c,
            &Reading::Stress(None),
            Target::Nixie,
            NIXIE,
            &Lang::EN_US,
        );
        assert_eq!(
            provide_text(Source::KineticStress, &c, &l, Target::Nixie, &Lang::EN_US),
            vec![String::new()]
        );
    }

    #[test]
    fn redstone_power_number_or_bar() {
        let mut c = Config::default();
        assert_eq!(
            line(
                Source::RedstonePower,
                &mut c,
                Reading::Power(7),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("7")
        );
        c.mode = 1;
        c.label = "P".into();
        // 15 columns less the label and its space, 6/9 of that on a sign: 8, half filled at 8/15.
        assert_eq!(
            line(
                Source::RedstonePower,
                &mut c,
                Reading::Power(8),
                Target::Sign { hanging: false },
                SIGN
            )
            .as_deref(),
            Some("\u{2588}\u{2588}\u{2588}\u{2588}\u{2592}\u{2592}\u{2592}\u{2592}")
        );
    }

    #[test]
    fn time_of_day_and_stopwatch() {
        let lang = Lang::EN_US;
        // Day time 0 is 6:00 am; minutes in fives.
        assert_eq!(time_of_day(0, true, true, [0, 0], &lang), " 6:00 am");
        assert_eq!(time_of_day(0, true, false, [0, 0], &lang), " 6:00");
        assert_eq!(
            time_of_day(18000 + 24000 * 3, true, true, [0, 0], &lang),
            "12:00 am"
        );
        assert_eq!(time_of_day(6000, true, true, [0, 0], &lang), "12:00 pm");
        assert_eq!(time_of_day(13_570, true, false, [0, 0], &lang), "19:30");
        // A dimension without a day: random hours 24..93 and minutes 60..99.
        assert_eq!(time_of_day(0, false, false, [10, 5], &lang), "34:65");
        // A clock that does not turn shows EMPTY_TIME.
        let mut c = Config::default();
        let r = Reading::Time {
            day_time: 0,
            natural: true,
            running: false,
            random: [0, 0],
        };
        assert_eq!(
            line(Source::TimeOfDay, &mut c, r, Target::Nixie, NIXIE).as_deref(),
            Some(EMPTY_TIME)
        );
        // Stopwatch: started at its first reading.
        assert_eq!(stopwatch(0), " 0:00");
        assert_eq!(stopwatch(20 * 65), " 1:05");
        assert_eq!(stopwatch(20 * 60 * 12 + 20 * 3), "12:03");
        assert_eq!(stopwatch(20 * 3600 * 2 + 20 * 61), " 2:01:01");
        let r = |now| Reading::Watch { now, running: true };
        assert_eq!(
            line(Source::StopWatch, &mut c, r(100), Target::Nixie, NIXIE).as_deref(),
            Some(" 0:00")
        );
        assert_eq!(c.start_time, Some(100));
        assert_eq!(
            line(
                Source::StopWatch,
                &mut c,
                r(100 + 20 * 75),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some(" 1:15")
        );
        assert_eq!(Source::StopWatch.refresh_ticks(), 20);
        assert_eq!(Source::TimeOfDay.refresh_ticks(), 100);
    }

    #[test]
    fn item_names_and_nixie_copies() {
        let mut c = Config::default();
        let r = Reading::Names(vec!["Iron Ingot".into(), "Dirt".into()]);
        assert_eq!(
            line(Source::ItemNames, &mut c, r, Target::Nixie, NIXIE).as_deref(),
            Some("Iron IngotDirt")
        );
        // No item: an empty line, not EMPTY_LINE.
        assert_eq!(
            line(
                Source::ItemNames,
                &mut c,
                Reading::Names(vec![]),
                Target::Nixie,
                NIXIE
            )
            .as_deref(),
            Some("")
        );
        let l = provide_line(
            Source::NixieTube,
            &mut c,
            &Reading::Nixie(Some("12".into())),
            Target::Board,
            BOARD,
            &Lang::EN_US,
        );
        assert_eq!(l.kind, LineKind::Number);
        let l = provide_line(
            Source::NixieTube,
            &mut c,
            &Reading::Nixie(Some("1a".into())),
            Target::Board,
            BOARD,
            &Lang::EN_US,
        );
        assert_eq!(l.kind, LineKind::Plain);
        // Copied onto other nixie tubes, the label is left out.
        c.label = "L".into();
        assert_eq!(
            provide_text(Source::NixieTube, &c, &l, Target::Nixie, &Lang::EN_US),
            vec!["1a".to_string()]
        );
        assert_eq!(
            provide_text(Source::NixieTube, &c, &l, Target::Board, &Lang::EN_US),
            vec!["L 1a".to_string()]
        );
    }

    #[test]
    fn links_refresh_only_when_due() {
        let mut d = Displays::default();
        let pos = [0, 64, 0];
        d.link_placed(pos);
        d.checks.clear();
        // No source: never due.
        assert!(d.take_due(0).is_empty());
        assert!(d.take_due(1000).is_empty());
        d.links.get_mut(&pos).unwrap().source = Some(Source::KineticSpeed);
        d.links.get_mut(&pos).unwrap().due = None;
        d.fresh.push(pos);
        // Scheduled 100 ticks on: nothing before, then once.
        assert!(d.take_due(10).is_empty());
        assert!(d.idle(109));
        assert!(!d.idle(110));
        assert!(d.take_due(109).is_empty());
        assert_eq!(d.take_due(110), vec![pos]);
        assert!(
            d.take_due(500).is_empty(),
            "taken once until scheduled again"
        );
        d.schedule(pos, 110);
        assert!(d.idle(209));
        assert_eq!(d.take_due(210), vec![pos]);
        // A pulse rescheduling it makes the old deadline stale.
        d.schedule(pos, 210);
        d.schedule(pos, 250);
        assert!(d.take_due(310).is_empty());
        assert_eq!(d.take_due(350), vec![pos]);
        // The stopwatch every 20.
        d.links.get_mut(&pos).unwrap().source = Some(Source::StopWatch);
        d.schedule(pos, 350);
        assert_eq!(d.take_due(370), vec![pos]);
        // Removed: never again.
        d.schedule(pos, 370);
        d.link_removed(pos);
        assert!(d.take_due(10_000).is_empty());
    }

    #[test]
    fn an_unchanged_reading_formats_nothing_again() {
        let mut l = Link {
            source: Some(Source::KineticSpeed),
            ..Default::default()
        };
        let a = l.line(
            Reading::Speed(Some(8.0)),
            Target::Nixie,
            NIXIE,
            &Lang::EN_US,
        );
        assert_eq!(a.text.as_deref(), Some("8 RPM"));
        assert!(l.last.is_some());
        let b = l.line(
            Reading::Speed(Some(8.0)),
            Target::Nixie,
            NIXIE,
            &Lang::EN_US,
        );
        assert_eq!(a, b);
        let c = l.line(
            Reading::Speed(Some(16.0)),
            Target::Nixie,
            NIXIE,
            &Lang::EN_US,
        );
        assert_eq!(c.text.as_deref(), Some("16 RPM"));
    }

    #[test]
    fn nixie_text_spreads_two_characters_a_tube() {
        // A row of three tubes on the floor facing north: left is south.
        let s = NixieState {
            facing: Dir::North,
            face: Face::Floor,
            waterlogged: false,
        };
        let tubes = [[0, 0, 0], [0, 0, 1], [0, 0, 2]];
        let at = |p: [i32; 3]| tubes.contains(&p).then_some(s);
        assert_eq!(left_nixie(s), Dir::South);
        // From the middle, the row starts at its left end (most south).
        let row = walk_nixies([0, 0, 1], at);
        assert_eq!(row, vec![[0, 0, 2], [0, 0, 1], [0, 0, 0]]);
        // Another facing breaks the row.
        let other = |p: [i32; 3]| match p {
            [0, 0, 2] => Some(NixieState {
                facing: Dir::South,
                ..s
            }),
            p if tubes.contains(&p) => Some(s),
            _ => None,
        };
        assert_eq!(walk_nixies([0, 0, 0], other), vec![[0, 0, 1], [0, 0, 0]]);
        // On a wall, left is up.
        assert_eq!(
            left_nixie(NixieState {
                face: Face::Wall,
                ..s
            }),
            Dir::Up
        );
        assert_eq!(
            left_nixie(NixieState {
                face: Face::WallReversed,
                ..s
            }),
            Dir::Down
        );
        // "16 RPM" across the row: each tube shows its two characters, spaces past the end.
        let mut tubes: Vec<Nixie> = vec![Nixie::default(); 3];
        for (i, t) in tubes.iter_mut().enumerate() {
            assert!(t.display_custom_text("16 RPM!", i as i32));
        }
        let shown: Vec<(String, String)> = tubes.iter().map(Nixie::displayed).collect();
        assert_eq!(
            shown,
            vec![
                ("1".into(), "6".into()),
                (" ".into(), "R".into()),
                ("P".into(), "M".into())
            ]
        );
        let mut t = Nixie {
            custom: Some("ab".into()),
            index: 0,
            redstone: 0,
        };
        assert!(
            !t.display_custom_text("ab", 3),
            "the same text changes nothing"
        );
        assert_eq!(t.index, 0);
        assert_eq!(t.displayed(), ("a".into(), "b".into()));
        // Past the text: spaces.
        let t = Nixie {
            custom: Some("abc".into()),
            index: 1,
            redstone: 0,
        };
        assert_eq!(t.displayed(), ("c".into(), " ".into()));
        // Without custom text, its redstone strength.
        let t = Nixie {
            custom: None,
            index: 0,
            redstone: 12,
        };
        assert_eq!(t.displayed(), ("1".into(), "2".into()));
        assert_eq!(t.full_text(), "12");
    }

    #[test]
    fn display_board_layout_and_controller() {
        // A wall of boards facing south, 3 wide (x 0..3) and 2 high (y 0..2).
        let facing = Dir::South;
        let boards: Vec<[i32; 3]> = (0..3)
            .flat_map(|x| (0..2).map(move |y| [x, y, 0]))
            .collect();
        let facing_at = |p: [i32; 3]| boards.contains(&p).then_some(facing);
        for &p in &boards {
            let (down, up) = column_connections(p, facing, facing_at);
            assert_eq!((down, up), (p[1] == 1, p[1] == 0), "{p:?}");
        }
        let state_at = |p: [i32; 3]| {
            boards.contains(&p).then(|| BoardState {
                facing,
                up: p[1] == 0,
                down: p[1] == 1,
                waterlogged: false,
            })
        };
        // Clockwise of south is west: the controller is the top board at the east end... its
        // left (west) neighbour differs only where none is; Create's own rule.
        let left = clockwise(facing);
        assert_eq!(left, Dir::West);
        let top_west = [0, 1, 0];
        let (c, x, y) = controller_status(top_west, state_at(top_west).unwrap(), state_at);
        assert_eq!((c, x, y), (true, 3, 2));
        let (c, _, _) = controller_status([1, 1, 0], state_at([1, 1, 0]).unwrap(), state_at);
        assert!(!c);
        let (c, _, _) = controller_status([0, 0, 0], state_at([0, 0, 0]).unwrap(), state_at);
        assert!(!c, "a board joined above is never a controller");
        // Every board finds it.
        for &p in &boards {
            assert_eq!(controller_pos(p, facing, state_at), Some(top_west), "{p:?}");
        }
        // A row with a gap below one board does not join down.
        let ragged: Vec<[i32; 3]> = vec![[0, 1, 0], [1, 1, 0], [0, 0, 0]];
        let ragged_at = |p: [i32; 3]| ragged.contains(&p).then_some(facing);
        assert_eq!(
            column_connections([0, 1, 0], facing, ragged_at),
            (false, false)
        );
        assert_eq!(
            column_connections([0, 0, 0], facing, ragged_at),
            (false, false)
        );

        // Three boards wide: (48 - 2) / 3.5 = 13 characters; two lines a board high.
        let mut b = Board::default();
        assert!(b.set_status(true, 3, 2));
        assert_eq!(b.max_chars(), 13);
        assert_eq!(b.max_chars_with(1), 12);
        assert_eq!(
            b.stats(),
            Stats {
                rows: 4,
                columns: 13
            }
        );
        assert_eq!(b.lines().len(), 4);
        assert!(!b.set_status(true, 3, 2));

        // Speed labelled "Mix": a label section of 4 and a numeric section of the rest.
        let config = Config {
            label: "Mix".into(),
            ..Default::default()
        };
        let text = provide_flap_text(
            Source::KineticSpeed,
            &config,
            &Line {
                text: Some("64 RPM".into()),
                kind: LineKind::Plain,
                entries: None,
                rows: None,
            },
            &Lang::EN_US,
        );
        assert!(accept_flap_text(
            &mut b,
            1,
            &text,
            Source::KineticSpeed,
            &config,
            LineKind::Plain,
            0,
            &Lang::EN_US,
            |_| false
        ));
        let line = &b.lines()[1];
        assert_eq!(line.key, "3_Labeled_Number");
        assert_eq!(line.sections.len(), 2);
        assert_eq!(line.sections[0].size, 4.0 * MONOSPACE);
        assert_eq!(line.sections[0].cycle, Cycle::Alphabet);
        assert_eq!(line.sections[1].size, 9.0 * MONOSPACE);
        assert_eq!(line.sections[1].cycle, Cycle::Numeric);
        assert_eq!(line.sections[1].text.as_deref(), Some("64 RPM"));
        assert!(line.sections[1].transition);
        // The others keep their default layout.
        assert_eq!(b.lines()[0].key, "Default");
        // The same text again: the layout is the same, only `sendTransition` is set again.
        for s in &mut b.lines()[1].sections {
            s.transition = false;
        }
        assert!(accept_flap_text(
            &mut b,
            1,
            &text,
            Source::KineticSpeed,
            &config,
            LineKind::Plain,
            0,
            &Lang::EN_US,
            |_| false
        ));
        // Unlabelled progress: wide pixel flaps.
        let mut l = Layout::new(13);
        load_flap_layout(
            &mut l,
            Source::KineticStress,
            &Config::default(),
            LineKind::Plain,
            13,
        );
        assert_eq!(l.key, "Progress");
        assert!(l.sections[0].wide);
        assert_eq!(l.sections[0].cycle, Cycle::Pixel);
        // A label too long for the line keeps only the label.
        let long = Config {
            label: "A very long label".into(),
            ..Default::default()
        };
        load_flap_layout(&mut l, Source::TimeOfDay, &long, LineKind::Plain, 13);
        assert_eq!(l.key, "17_Labeled_Instant");
        assert_eq!(l.sections.len(), 1);
        assert_eq!(l.sections[0].size, 13.0 * MONOSPACE);
    }

    #[test]
    fn an_item_list_sorts_shortens_and_lays_out_its_entries() {
        let stats = Stats {
            rows: 2,
            columns: 13,
        };
        let mut config = Config::default();
        let reading = Reading::Entries(vec![
            (5, "Redstone".into()),
            (1024, "Cobblestone".into()),
            (20, "Oak Planks".into()),
        ]);
        let line = provide_line(
            Source::ListItems,
            &mut config,
            &reading,
            Target::Board,
            stats,
            &Lang::EN_US,
        );
        // The largest first, as many as the target has rows.
        let entries = line.entries.clone().unwrap();
        assert_eq!(
            entries,
            vec![(1024, "Cobblestone".into()), (20, "Oak Planks".into())]
        );
        let flap = provide_flap_text(Source::ListItems, &config, &line, &Lang::EN_US);
        assert_eq!(flap[0], vec!["1", "k ", "Cobblestone "]);
        // A sign reads them in one line each; a full number keeps its digits.
        config.format = 1;
        let text = provide_text(
            Source::ListItems,
            &config,
            &line,
            Target::Sign { hanging: false },
            &Lang::EN_US,
        );
        assert_eq!(text, vec!["1024 Cobblestone ", "20 Oak Planks "]);
        // ValueList_true_0: three digits right-aligned, a suffix, then the name.
        let mut b = Board::default();
        b.set_status(true, 3, 1);
        let config = Config::default();
        assert!(accept_flap_text(
            &mut b,
            0,
            &flap[..1],
            Source::ListItems,
            &config,
            LineKind::Plain,
            1024,
            &Lang::EN_US,
            |_| false
        ));
        let l = &b.lines()[0];
        assert_eq!(l.key, "ValueList_true_0");
        assert_eq!(l.sections.len(), 3);
        assert!(l.sections[0].right_aligned);
        assert_eq!(l.sections[0].cycle, Cycle::Number);
        assert_eq!(l.sections[1].cycle, Cycle::ShortenedNumbers);
        // The line past the list is cleared.
        assert_eq!(b.lines()[1].sections[0].text.as_deref(), Some(""));
    }

    #[test]
    fn a_scoreboard_sorts_smallest_first_and_puts_the_name_first() {
        let stats = Stats {
            rows: 2,
            columns: 13,
        };
        let reading = Reading::Scores(vec![
            (5, "Bob".into()),
            (2, "Alice".into()),
            (9, "Carol".into()),
        ]);
        // The largest first, as many as the target has rows.
        let mut config = Config::default();
        let line = provide_line(
            Source::Scoreboard,
            &mut config,
            &reading,
            Target::Board,
            stats,
            &Lang::EN_US,
        );
        let entries = line.entries.clone().unwrap();
        assert_eq!(entries, vec![(9, "Carol".into()), (5, "Bob".into())]);
        // `valueFirst` false: the name, then the (shortened) number.
        let flap = provide_flap_text(Source::Scoreboard, &config, &line, &Lang::EN_US);
        assert_eq!(flap[0], vec!["Carol ", "9", " "]);
        // A full number keeps its digits after the name.
        config.format = 1;
        let text = provide_text(
            Source::Scoreboard,
            &config,
            &line,
            Target::Sign { hanging: false },
            &Lang::EN_US,
        );
        assert_eq!(text, vec!["Carol 9 ", "Bob 5 "]);
        // ValueList_false_0: the name first, a gap, then the number and its suffix.
        let mut b = Board::default();
        b.set_status(true, 3, 1);
        let shortened = Config::default();
        assert!(accept_flap_text(
            &mut b,
            0,
            &flap[..1],
            Source::Scoreboard,
            &shortened,
            LineKind::Plain,
            9,
            &Lang::EN_US,
            |_| false
        ));
        let l = &b.lines()[0];
        assert_eq!(l.key, "ValueList_false_0");
        assert_eq!(l.sections.len(), 3);
        assert_eq!(l.sections[0].cycle, Cycle::Alphabet);
        assert!(l.sections[0].has_gap);
        assert!(l.sections[1].right_aligned);
        assert_eq!(l.sections[2].cycle, Cycle::ShortenedNumbers);
    }

    #[test]
    fn the_death_counter_reads_full_numbers_after_the_name() {
        let mut config = Config::default();
        let line = provide_line(
            Source::DeathCount,
            &mut config,
            &Reading::Scores(vec![(20, "Steve".into())]),
            Target::Sign { hanging: false },
            Stats {
                rows: 1,
                columns: 15,
            },
            &Lang::EN_US,
        );
        // `shortenNumbers` false, whatever the format says.
        assert_eq!(
            provide_text(
                Source::DeathCount,
                &config,
                &line,
                Target::Sign { hanging: false },
                &Lang::EN_US
            ),
            vec!["Steve 20 "]
        );
    }

    #[test]
    fn fluids_read_in_buckets_once_shortened() {
        assert_eq!(fluid_string(1500, true, &Lang::EN_US), "1.5 B");
        assert_eq!(fluid_string(1500, false, &Lang::EN_US), "1500 mB");
        assert_eq!(fluid_string(999, true, &Lang::EN_US), "999 mB");
    }

    #[test]
    fn a_tunnel_s_throughput_averages_its_arrivals_and_goes_quiet() {
        let mut t = Throughput::default();
        t.received(4, 0);
        assert_eq!(t.rate, None, "the first only marks the time");
        t.received(4, 20);
        t.received(4, 40);
        // 4 items every 20 ticks: 4 a second, 240 a minute.
        assert_eq!(t.line(0, 40), "4");
        assert_eq!(t.line(1, 40), "240");
        // Long after the last stack: the rate once more, then 0.
        assert_eq!(t.line(0, 400), "4");
        assert_eq!(t.line(0, 400), "0");
    }

    /// Its numbers can come from a file: they wrap as Java's do.
    #[test]
    fn a_throughput_takes_any_time_and_amount() {
        for last in [i64::MIN, -1, 0, i64::MAX] {
            for (now, rate, index) in [(0, 0.5, i32::MIN), (i64::MAX, f32::MAX, i32::MAX)] {
                let mut t = Throughput {
                    last_received: Some(last),
                    last_amount: i32::MIN,
                    rates: vec![f32::MAX; POOL_SIZE],
                    index,
                    rate: Some(rate),
                    inactive: false,
                };
                for interval in [i32::MIN, 0, i32::MAX] {
                    t.line(interval, now);
                }
                t.received(i32::MIN, now);
                t.received(64, now);
                assert_eq!(t.last_received, Some(now));
            }
        }
    }

    #[test]
    fn an_enchanting_table_s_cost_follows_its_bookshelves() {
        assert_eq!(bookshelf_offsets().len(), 32);
        assert_eq!(enchant_cost(15, 0, 0), 30);
        assert_eq!(enchant_cost(20, 7, 15), 30);
        assert_eq!(enchant_cost(0, 7, 0), 8);
    }

    #[test]
    fn a_board_line_takes_its_colour_glow_and_text_by_hand() {
        let mut b = Board::default();
        b.set_status(true, 2, 2);
        assert_eq!(b.line_index_at(10, 10.9), 0);
        assert_eq!(b.line_index_at(10, 10.2), 1);
        assert_eq!(b.line_index_at(10, 9.6), 2);
        assert_eq!(
            b.line_index_at(10, 9.0),
            3,
            "the bottom edge stays on the board"
        );
        b.set_colour(1, crate::dye::DyeColor::Red);
        b.set_colour(2, crate::dye::DyeColor::White);
        assert!(b.colour[1].is_some());
        assert_eq!(b.colour[2], None);
        b.set_glowing(3);
        assert!(b.glowing[3]);
        assert!(b.apply_text_manually(0, Some("Hello")));
        assert!(b.manual[0]);
        assert_eq!(b.lines()[0].sections[0].text.as_deref(), Some("Hello"));
        assert!(b.apply_text_manually(0, None));
        assert!(!b.manual[0]);
        assert!(!b.apply_text_manually(9, None));
    }

    #[test]
    fn flaps_spin_to_new_text_then_settle() {
        let mut s = Section::new(4.0 * MONOSPACE, Cycle::Numeric, false, false);
        s.text = Some("12".into());
        let mut shown = ShownSection::new(s.clone(), 11);
        assert_eq!(shown.shown, "12  ");
        // Loaded with a transition: every changed flap spins.
        s.set_text("13");
        let mut shown2 = ShownSection {
            section: s.clone(),
            ..shown.clone()
        };
        shown2.refresh(true);
        assert_eq!(shown2.shown, "13  ");
        assert_eq!(shown2.spinning, vec![false, true, false, false]);
        // Lower case goes up, text past the flaps is cut.
        let told = |text: Option<&str>| Section {
            text: text.map(str::to_owned),
            transition: false,
            ..s.clone()
        };
        shown.update(told(Some("abcdef")));
        assert_eq!(shown.shown, "ABCD");
        // Told of no text it keeps its own, an empty one clears it.
        let mut cleared = shown.clone();
        cleared.update(told(None));
        assert_eq!(cleared.shown, "ABCD");
        cleared.update(told(Some("")));
        assert_eq!(cleared.shown, "    ");
        assert_eq!(shown.spinning, vec![false; 4]);
        // Ticks: the first turns nothing, then fewer flaps each tick, then none.
        let mut seed = 7u32;
        let mut next = |bound: i32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            ((seed >> 16) as i32).rem_euclid(bound.max(1))
        };
        assert_eq!(shown2.tick(false, &mut next), 0);
        let mut ticks = 1;
        while !shown2.settled() {
            shown2.tick(false, &mut next);
            ticks += 1;
        }
        // max(4, 11 * 1.75) = 19 ticks of spinning.
        assert_eq!(ticks, 20);
        assert_eq!(shown2.spinning, vec![false; 4]);
        // Instant (over 128 rpm): every flap stops at the second tick.
        let mut s3 = shown.clone();
        s3.spinning = vec![true; 4];
        s3.spinning_ticks = 0;
        assert_eq!(s3.tick(true, &mut next), 0);
        assert_eq!(s3.tick(true, &mut next), 0);
        assert_eq!(s3.spinning, vec![false; 4]);
    }

    #[test]
    fn messages_round_trip() {
        let mut b = Board::default();
        b.set_status(true, 2, 1);
        b.lines()[0].sections[0].set_text("HI");
        let shown = vec![
            Shown::Nixie {
                pos: [1, 2, 3],
                text: Some("16 RPM".into()),
                index: 2,
                redstone: 0,
            },
            Shown::Nixie {
                pos: [1, 2, 4],
                text: None,
                index: 0,
                redstone: 9,
            },
            Shown::Board {
                pos: [-5, 70, 9],
                x_size: 2,
                y_size: 1,
                lines: b.lines().clone(),
                colour: vec![Some(3), None],
                glowing: vec![false, true],
            },
            Shown::Forget { pos: [0, 0, 0] },
        ];
        assert_eq!(decode(&encode(&shown)), shown);
    }

    #[test]
    fn sources_by_id_and_legacy_name() {
        for s in Source::ALL {
            assert_eq!(Source::from_id(s.id()), Some(s));
            assert_eq!(Source::from_id(&format!("create:{}", s.id())), Some(s));
        }
        assert_eq!(
            Source::from_id("speedometer_source_kinetic_speed"),
            Some(Source::KineticSpeed)
        );
        assert_eq!(Source::from_id("nope"), None);
        let mut c = Config::default();
        assert!(c.set("Label", "Hi there"));
        assert!(c.set("Mode", "2"));
        assert!(!c.set("Other", "1"));
        assert_eq!((c.label.as_str(), c.mode), ("Hi there", 2));
    }

    /// `getMultiblockBounds` of a board and of a nixie row, from any of their blocks.
    #[test]
    fn a_board_or_row_is_outlined_whole() {
        let at = |p: [i32; 3]| -> Corners {
            let p = p.map(f64::from);
            (
                [p[0], p[1], p[2] + 0.25],
                [p[0] + 1.0, p[1] + 1.0, p[2] + 0.75],
            )
        };
        // Three wide and two high, its controller at its upper corner.
        let controller = [5, 70, 3];
        for (facing, whole) in [
            (Dir::North, ([3.0, 69.0, 3.25], [6.0, 71.0, 3.75])),
            (Dir::South, ([5.0, 69.0, 3.25], [8.0, 71.0, 3.75])),
        ] {
            for pos in [controller, [5, 69, 3]] {
                let bounds = board_bounds(at(pos), pos, controller, facing, [3, 2]);
                assert_eq!(bounds, whole, "{facing:?} {pos:?}");
            }
        }
        let row = [[4, 64, 0], [3, 64, 0], [2, 64, 0]];
        for pos in row {
            let bounds = row_bounds(at(pos), pos, &row);
            assert_eq!(bounds, ([2.0, 64.0, 0.25], [5.0, 65.0, 0.75]));
        }
        assert_eq!(row_bounds(at([1, 2, 3]), [1, 2, 3], &[]), at([1, 2, 3]));
    }

    /// #1571: a link given other data (`/data merge`) goes on being read when it would have been.
    #[test]
    fn a_link_read_again_is_still_due() {
        let of = |source| Link {
            source: Some(source),
            ..Link::default()
        };
        let (often, seldom) = (Source::StopWatch, Source::KineticStress);
        let (soon, later) = (often.refresh_ticks(), seldom.refresh_ticks());
        assert!(soon < later);
        let (a, b, c) = ([0; 3], [1; 3], [2; 3]);
        let mut d = Displays::default();
        for (pos, source) in [(a, seldom), (b, often)] {
            d.links.insert(pos, of(source));
            d.schedule(pos, 0);
        }
        // Read again and again before its time, it is not put off.
        for now in 1..5 {
            d.link_read(a, of(seldom));
            assert!(d.take_due(now).is_empty());
        }
        d.link_read(b, of(seldom));
        d.link_read(c, of(often));
        d.take_due(5);
        assert_eq!(d.take_due(soon), [] as [[i32; 3]; 0]);
        assert_eq!(d.take_due(5 + soon), [c]);
        assert_eq!(d.take_due(later), [a, b]);
    }

    #[test]
    fn reserved_lines_stop_a_board_and_gatherers_hear_their_source() {
        let mut d = Displays::default();
        let (board, a, b) = ([0, 0, 0], [5, 0, 0], [6, 0, 0]);
        // Line 0 is never reserved; line 1 by link `b` while it is a link.
        assert!(!d.reserve(board, 0, a));
        assert!(d.reserved.is_empty());
        assert!(d.reserve(board, 1, b));
        assert!(!d.reserve(board, 1, b), "saved already");
        assert_eq!(d.reserved_in(board[0] >> 4, board[2] >> 4), [(board, 1, b)]);
        assert!(d.reserved_in((board[0] >> 4) + 1, board[2] >> 4).is_empty());
        assert!(d.is_reserved(board, 1, a, |_| true));
        assert!(!d.is_reserved(board, 1, b, |_| true), "not for itself");
        assert!(
            !d.is_reserved(board, 1, a, |_| false),
            "a link gone frees it"
        );
        assert!(d.reserved.is_empty());
        // A multi-row text written from line 0 stops at a reserved line.
        let mut bd = Board::default();
        bd.set_status(true, 2, 2);
        let text = vec![vec!["A".to_string()], vec!["B".to_string()]];
        accept_flap_text(
            &mut bd,
            0,
            &text,
            Source::ItemNames,
            &Config::default(),
            LineKind::Plain,
            0,
            &Lang::EN_US,
            |l| l == 1,
        );
        assert_eq!(bd.lines()[0].sections[0].text.as_deref(), Some("A"));
        assert_eq!(bd.lines()[1].sections[0].text, None);
        // Lines set by hand are kept too.
        bd.manual[1] = true;
        accept_flap_text(
            &mut bd,
            0,
            &text,
            Source::ItemNames,
            &Config::default(),
            LineKind::Plain,
            0,
            &Lang::EN_US,
            |_| false,
        );
        assert_eq!(bd.lines()[1].sections[0].text, None);
        // A tube that changes tells the links attached to it (and with a source) to refresh.
        let tube = [0, 64, 0];
        for (p, s) in [
            ([0, 65, 0], Some(Source::NixieTube)),
            ([1, 64, 0], None),
            ([0, 64, 1], Some(Source::NixieTube)),
        ] {
            d.links.insert(
                p,
                Link {
                    source: s,
                    ..Default::default()
                },
            );
        }
        let facing = |p: [i32; 3]| match p {
            [0, 65, 0] => Some(Dir::Up),
            [1, 64, 0] => Some(Dir::East),
            [0, 64, 1] => Some(Dir::North),
            _ => None,
        };
        d.notify_gatherers(tube, facing);
        assert_eq!(
            d.pulses,
            vec![[0, 65, 0]],
            "only the one on it with a source"
        );
        // Placed and removed by block.
        d.placed([9, 9, 9], Block::DisplayLink);
        assert!(d.links.contains_key(&[9, 9, 9]) && d.fresh.contains(&[9, 9, 9]));
        d.placed([8, 8, 8], Block::NixieTube);
        assert!(d.nixies.contains_key(&[8, 8, 8]));
        assert!(d.removed([9, 9, 9], Block::DisplayLink));
        assert!(
            !d.removed([8, 8, 8], Block::NixieTube),
            "no custom text to save"
        );
        assert_eq!(d.forgotten, vec![[8, 8, 8]]);
    }

    #[test]
    fn station_summary_rows() {
        let a = |ticks: i32, dest: &str| Arrival {
            ticks,
            train: "Express".into(),
            title: "Docks".into(),
            destination: dest.into(),
        };
        let rows = station_summary_text(
            &[
                a(150, "Main"),
                a(323, "Main"),
                a(1300, "Main"),
                a(-1, "Main"),
            ],
            "Main",
            5,
            &Lang::EN_US,
        );
        assert_eq!(rows[0][..2], [" ".to_owned(), "now".to_owned()]);
        assert_eq!(rows[1][..2], [" ".to_owned(), "30s".to_owned()]);
        assert_eq!(rows[2][..2], ["1".to_owned(), " min".to_owned()]);
        assert_eq!(rows[3][..2], [" ".to_owned(), " ~ ".to_owned()]);
        assert_eq!(rows[4], vec![" ", " . ", " ", " "]);
        // 45 s rounds up to the next minute, 11 min 45 s and later is unknown.
        let rows = station_summary_text(&[a(1100, "M"), a(11_800, "M")], "M", 0, &Lang::EN_US);
        assert_eq!(rows[0][..2], ["1".to_owned(), " min".to_owned()]);
        assert_eq!(rows[1][1], " ~ ");
        // A filter with `*` adds the platform: the destination without the filter's text.
        let rows = station_summary_text(
            &[a(400, "Main Platform 2")],
            "Main Platform *",
            2,
            &Lang::EN_US,
        );
        assert_eq!(rows[0][4], "2");
        assert_eq!(rows[1], vec![" ", " . ", " ", " ", " "]);
    }

    #[test]
    fn arrivals_sort_soon_first_then_by_name() {
        let mut map = HashMap::new();
        let a = |ticks: i32, train: &str| Arrival {
            ticks,
            train: train.into(),
            title: String::new(),
            destination: "Main".into(),
        };
        map.insert(
            "Main".to_owned(),
            vec![a(-1, "A"), a(500, "B"), a(150, "Z"), a(20, "C")],
        );
        map.insert("Other".to_owned(), vec![a(10, "D")]);
        let got: Vec<String> = prepare_arrivals(&map, "Ma*", 3)
            .into_iter()
            .map(|x| x.train)
            .collect();
        assert_eq!(got, vec!["C", "Z", "B"]);
    }

    #[test]
    fn station_summary_layout() {
        let mut l = Layout::new(26);
        let config = Config {
            filter: Some("North".into()),
            name_column: Some(50),
            platform_column: Some(3),
            ..Config::default()
        };
        load_summary_layout(&mut l, &config, 6);
        assert_eq!(l.key, "StationSummary50false3");
        let sizes: Vec<f32> = l.sections.iter().map(|s| s.size).collect();
        assert_eq!(sizes, vec![7.0, 20.0, 70.0, 70.0]);
        assert_eq!(l.sections[1].cycle, Cycle::ArrivalTime);
        assert!(l.sections[1].single_flap);
        let config = Config {
            filter: Some("North *".into()),
            name_column: Some(48),
            platform_column: Some(4),
            ..Config::default()
        };
        load_summary_layout(&mut l, &config, 6);
        assert_eq!(l.key, "StationSummary48true4");
        // 145 - 8 - 28 = 109 left for the names.
        let sizes: Vec<f32> = l.sections.iter().map(|s| s.size).collect();
        assert_eq!(sizes, vec![7.0, 20.0, 49.0, 56.0, 28.0]);
        assert!(l.sections[4].right_aligned);
    }

    fn board_of(x_size: i32, y_size: i32, size: f32) -> Shown {
        Shown::Board {
            pos: [1, 2, 3],
            x_size,
            y_size,
            lines: vec![Layout {
                key: "Default".into(),
                sections: vec![Section::new(size, Cycle::Alphabet, false, false)],
            }],
            colour: vec![None],
            glowing: vec![false],
        }
    }

    #[test]
    fn an_addon_sources_text_has_a_size_and_no_colour_marks() {
        let marked = format!("{COLOUR}FF0000red{END} {COLOUR}");
        let mut lines = vec!["\u{20ac}".repeat(100_000), marked];
        lines.resize(1000, "x".to_owned());
        let out = addon_lines(lines, 256, 1024);
        assert_eq!(out.len(), 256);
        assert_eq!(out[0].chars().count(), 1024);
        assert_eq!(out[1], "FF0000red ");
        assert_eq!(spans(&out[1]), [("FF0000red ".to_owned(), None)]);
    }

    #[test]
    fn a_name_is_read_by_who_shows_it() {
        let honey = name("#create:honey", "Honey");
        let row = format!("12 {} ", coloured(&honey, GREEN));
        assert_eq!(plain(&row), "12 Honey ");
        assert_eq!(truncate(&row, 6), format!("12 {}", coloured("Hon", GREEN)));
        let kept = uncoloured(&row);
        let read = |of: &str, _: &[String]| (of == "#create:honey").then(|| "Honig".to_owned());
        assert_eq!(read_names(&kept, read), "12 Honig ");
        assert_eq!(read_names(&name("other", "Other"), read), "Other");
        let cut = format!("{NAME}a{NAMED}b");
        assert_eq!((plain(&cut), unmarked(&cut)), ("b".into(), "ab".into()));
        // A tube holds the whole name, for its client to take its two characters from.
        let tube = Nixie {
            custom: Some(honey),
            index: 1,
            redstone: 0,
        };
        assert_eq!(tube.displayed(), ("n".into(), "e".into()));
    }

    #[test]
    fn what_is_filled_into_a_name_is_read_with_it() {
        let head = name("block.head", "Head");
        let whose = name_with("head.named", &["Notch", &head], "Notch's Head");
        assert_eq!(plain(&whose), "Notch's Head");
        let read = |of: &str, args: &[String]| match of {
            "block.head" => Some("Kopf".to_owned()),
            "head.named" => Some(format!("{} von {}", args[1], args[0])),
            _ => None,
        };
        assert_eq!(
            read_names(&format!("1 {whose}!"), read),
            "1 Kopf von Notch!"
        );
        let text = |t: &str, colour| Part::Text {
            text: t.to_owned(),
            colour,
        };
        let part = Part::Name {
            of: "head.named".into(),
            args: vec!["Notch".into(), head.clone()],
            text: "Notch's Head".into(),
            colour: Some(GREEN),
        };
        assert_eq!(
            parts(&format!("1 {}!", coloured(&whose, GREEN))),
            [text("1 ", None), part, text("!", None)]
        );
        // Names in names without end are the server's words, not a deep call.
        let mut deep = "x".to_owned();
        for _ in 0..100 {
            deep = name_with("head.named", &["y", &deep], "server");
        }
        assert!(read_names(&deep, read).contains("server"));
    }

    #[test]
    fn a_translated_boiler_s_labels_line_up() {
        let named = Lang {
            resolve: &|key, args| {
                let args: Vec<String> = args.iter().map(|a| plain(a)).collect();
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                name_with(key, &args, &Lang::EN_US.format(key, &args))
            },
        };
        let boiler = BoilerView {
            passive: false,
            active_heat: 4,
            for_size: 4,
            for_water: 4,
        };
        let stats = Stats {
            rows: 4,
            columns: 30,
        };
        let rows = |lang| boiler_text(Some(&boiler), Target::Board, stats, lang).1;
        let plain_rows = |rows: Vec<Vec<String>>| -> Vec<Vec<String>> {
            (rows.iter())
                .map(|r| r.iter().map(|t| plain(t)).collect())
                .collect()
        };
        assert_eq!(plain_rows(rows(&named)), rows(&Lang::EN_US));
    }

    #[test]
    fn an_addon_source_gives_its_lines_as_they_are() {
        assert_eq!(Source::Addon.refresh_ticks(), 100);
        assert!(!Source::Addon.allows_labeling(Target::Sign { hanging: false }));
        assert!(!Source::Addon.allows_labeling(Target::Board));
        let lines = vec!["420 FE/t".to_owned(), "Online".to_owned()];
        let mut config = Config {
            label: "Ignored".into(),
            ..Config::default()
        };
        let mut link = Link {
            source: Some(Source::Addon),
            ..Default::default()
        };
        let line = link.line(
            Reading::Addon(lines.clone()),
            Target::Sign { hanging: false },
            Stats {
                rows: 4,
                columns: 15,
            },
            &Lang::EN_US,
        );
        assert_eq!(
            provide_text(Source::Addon, &config, &line, Target::Nixie, &Lang::EN_US),
            lines
        );
        assert_eq!(
            provide_flap_text(Source::Addon, &config, &line, &Lang::EN_US),
            lines.iter().map(|l| vec![l.clone()]).collect::<Vec<_>>()
        );
        // An empty list is one empty line, as `DisplaySource.transferData` gives a target.
        let empty = provide_line(
            Source::Addon,
            &mut config,
            &Reading::Addon(Vec::new()),
            Target::Nixie,
            Stats {
                rows: 1,
                columns: 2,
            },
            &Lang::EN_US,
        );
        assert_eq!(
            provide_text(Source::Addon, &config, &empty, Target::Nixie, &Lang::EN_US),
            [""]
        );
        let mut layout = Layout::new(12);
        load_flap_layout(&mut layout, Source::Addon, &config, LineKind::Plain, 12);
        assert_eq!(layout.key, "Default");
    }

    #[test]
    fn an_addon_source_uses_the_default_flap_layout_on_a_board() {
        let stats = Stats {
            rows: 2,
            columns: 26,
        };
        let mut config = Config::default();
        let shown = provide_line(
            Source::Addon,
            &mut config,
            &Reading::Addon(vec!["Energy Output 0".into()]),
            Target::Board,
            stats,
            &Lang::EN_US,
        );
        let flap = provide_flap_text(Source::Addon, &config, &shown, &Lang::EN_US);
        let mut board = Board::default();
        board.set_status(true, 6, 1);
        assert!(accept_flap_text(
            &mut board,
            0,
            &flap,
            Source::Addon,
            &config,
            LineKind::Plain,
            0,
            &Lang::EN_US,
            |_| false,
        ));
        let lines = board.lines();
        assert_eq!(lines[0].key, "Default");
        assert_eq!(lines[0].sections.len(), 1);
        assert_eq!(lines[0].sections[0].size, 26.0 * MONOSPACE);
        assert_eq!(
            lines[0].sections[0].text.as_deref(),
            Some("Energy Output 0")
        );
        assert_eq!(lines[1].key, "Default");
        assert_eq!(lines[1].sections[0].text.as_deref(), Some(""));
    }

    /// `SingleLineDisplaySource`, `NumericSingleLineDisplaySource` and
    /// `PercentOrProgressBarDisplaySource` of an addon.
    #[test]
    fn an_addon_s_single_line_takes_its_label_and_section() {
        let stats = Stats {
            rows: 2,
            columns: 26,
        };
        let mut config = Config {
            label: "Mix".into(),
            ..Config::default()
        };
        let mut shown = |labels, section, text: Option<&str>| {
            let reading =
                Reading::AddonLine(text.map(str::to_owned), AddonLine { labels, section });
            let line = provide_line(
                Source::Addon,
                &mut config,
                &reading,
                Target::Board,
                stats,
                &Lang::EN_US,
            );
            let sign = Target::Sign { hanging: false };
            let written = provide_text(Source::Addon, &config, &line, sign, &Lang::EN_US);
            let flap = provide_flap_text(Source::Addon, &config, &line, &Lang::EN_US);
            let mut board = Board::default();
            board.set_status(true, 6, 1);
            board.lines()[1].sections[0].set_text("Kept");
            accept_flap_text(
                &mut board,
                0,
                &flap,
                Source::Addon,
                &config,
                line.kind,
                0,
                &Lang::EN_US,
                |_| false,
            );
            // Not a list: the line below isn't cleared.
            let below = board.lines()[1].sections[0].text.clone();
            assert_eq!(below.as_deref(), Some("Kept"));
            (written, board.lines()[0].clone())
        };
        let text = |line: &Layout| -> Vec<String> {
            let texts = line.sections.iter().map(|s| s.text.clone());
            texts.map(Option::unwrap_or_default).collect()
        };

        let (written, line) = shown(true, AddonSection::Text, Some("Online"));
        assert_eq!(written, ["Mix Online"]);
        assert_eq!(line.key, "3_Labeled_Default");
        assert_eq!(text(&line), ["Mix ", "Online"]);
        assert_eq!(line.sections[1].cycle, Cycle::Alphabet);

        let (written, line) = shown(false, AddonSection::Number, Some("42"));
        assert_eq!(written, ["42"]);
        assert_eq!(
            (&*line.key, line.sections[0].cycle),
            ("Number", Cycle::Numeric)
        );

        let (_, line) = shown(true, AddonSection::Bar, Some("\u{2588}"));
        assert_eq!(line.key, "3_Labeled_Progress");
        assert_eq!(line.sections[1].cycle, Cycle::Pixel);
        assert_eq!(line.sections[1].size, 22.0 * MONOSPACE);

        // `EMPTY_LINE`: no label on a sign, the label alone on a board.
        let (written, line) = shown(true, AddonSection::Text, None);
        assert_eq!(written, [""]);
        assert_eq!(text(&line), ["Mix ", ""]);
    }

    #[test]
    fn a_progress_bar_fits_its_target() {
        let bar = |label, progress, target, columns| {
            progress_bar(label, progress, target, Stats { rows: 1, columns })
        };
        let of =
            |full: usize, empty: usize| Some("\u{2588}".repeat(full) + &"\u{2592}".repeat(empty));
        assert_eq!(bar("", 0.5, Target::Addon, 10), of(5, 5));
        assert_eq!(bar("Mix", 0.5, Target::Addon, 10), of(3, 3));
        assert_eq!(bar("", 0.5, Target::Sign { hanging: false }, 15), of(5, 5));
        assert_eq!(bar("", 0.5, Target::Board, 26), of(10, 10));
        assert_eq!(bar("", 1.0, Target::Addon, 500), of(128, 0));
        assert_eq!(bar("", -3.0, Target::Addon, 4), of(0, 4));
        assert_eq!(bar("", 9.0, Target::Addon, 4), of(4, 0));
        assert_eq!(bar("Long", 1.0, Target::Addon, 5), None);
    }

    #[test]
    fn station_summary_only_builds_rows_for_boards() {
        let arrival = Arrival {
            ticks: 20,
            train: "Express".into(),
            title: "Docks".into(),
            destination: "Main".into(),
        };
        let mut config = Config::default();
        let huge = Stats {
            rows: i32::MAX,
            columns: i32::MAX,
        };
        let line = provide_line(
            Source::StationSummary,
            &mut config,
            &Reading::Summary(vec![arrival.clone()]),
            Target::Addon,
            huge,
            &Lang::EN_US,
        );
        assert!(line.rows.is_none());
        assert_eq!(
            provide_text(
                Source::StationSummary,
                &config,
                &line,
                Target::Addon,
                &Lang::EN_US
            ),
            [""]
        );
        let line = provide_line(
            Source::StationSummary,
            &mut config,
            &Reading::Summary(vec![arrival]),
            Target::Board,
            Stats {
                rows: 2,
                columns: 26,
            },
            &Lang::EN_US,
        );
        let rows = line.rows.expect("a board gets its rows").1;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][1], "now");
        assert_eq!(rows[1], vec![" ", " . ", " ", " "]);
    }

    /// The flaps of a section are allocated from its width.
    #[test]
    fn a_board_wider_than_any_is_refused_and_a_section_is_cut() {
        let largest = board_of(32, 33, 1024.0);
        assert_eq!(decode(&encode(std::slice::from_ref(&largest))), [largest]);
        for (x, y) in [(65, 1), (1, 65), (0, 1), (1, -1), (i32::MAX, i32::MAX)] {
            assert_eq!(decode(&encode(&[board_of(x, y, 1.0)])), []);
        }
        for size in [f32::MAX, f32::INFINITY, f32::MIN, f32::NAN] {
            let shown = decode(&encode(&[board_of(1, 1, size)]));
            let [Shown::Board { lines, .. }] = &shown[..] else {
                panic!("{shown:?}");
            };
            assert!(lines[0].sections[0].flaps() <= 1024);
        }
    }
}
