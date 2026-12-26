use super::*;

/// The values of Create's the port has no rule for, or none that a setting could change.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "bulkPressing",
        "the port's press takes one item of a stack at a time",
    ),
    (
        "bulkCutting",
        "the port's saw takes one item of a stack at a time",
    ),
    (
        "allowCastingBySpout",
        "Tinkers' Construct's casting: that mod isn't on Sunrise",
    ),
    ("displayLogStrippingRecipes", "a page of JEI"),
    (
        "ignoreDeployerAttacks",
        "mobs turn on a deployer's stand-in as on any player; the port doesn't choose which",
    ),
    (
        "stabiliseStableContraptions",
        "the port keeps a bearing upright only on what turns, and on carts",
    ),
    (
        "syncPlayerPickupHitboxWithContraptionHitbox",
        "a mixin of Create's into the player's item pickup",
    ),
    (
        "vaultCapacity",
        "the API fixes a container's slots when its block is registered",
    ),
    ("poweredTrainTopSpeed", "the port's trains take no fuel"),
    (
        "poweredTrainTurningTopSpeed",
        "the port's trains take no fuel",
    ),
    ("poweredTrainAcceleration", "the port's trains take no fuel"),
    (
        "disableWorldGen",
        "ores are data of the game's own kinds, which reads no setting",
    ),
    ("explainRenderErrors", "Flywheel's drawing errors"),
    (
        "filterItemRenderDistance",
        "the port draws a slot's item as far as its block's other parts",
    ),
    ("mainMenuConfigButtonRow", "no button in the menu"),
    ("mainMenuConfigButtonOffsetX", "no button in the menu"),
    ("ingameMenuConfigButtonRow", "no button in the menu"),
    ("ingameMenuConfigButtonOffsetX", "no button in the menu"),
    (
        "ignoreFabulousWarning",
        "the port draws the same at each graphics setting and warns of none",
    ),
    ("honey", "the port's honey and chocolate have no fog"),
    ("chocolate", "the port's honey and chocolate have no fog"),
    ("syncRecipeViewerSearch", "searches of JEI, REI and EMI"),
    (
        "showTrackGraphOnF3",
        "the port has no debug drawing of the track graph",
    ),
    (
        "showExtendedTrackGraphOnF3",
        "the port has no debug drawing of the track graph",
    ),
    ("showTrainMapOverlay", "trains on the maps of other mods"),
    ("trainMapColorTheme", "trains on the maps of other mods"),
];

/// Create's own table, read from its Java: name, default, range of each value.
fn creates(file: &str) -> impl Iterator<Item = Vec<&'static str>> {
    let all = include_str!("create_defaults.txt").lines();
    let rows = all
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split(' ').collect::<Vec<_>>());
    let file = file.to_owned();
    rows.filter(move |r| r[0] == file).map(|r| r[1..].to_vec())
}

fn as_in_create(file: &str, ours: Vec<Entry>) {
    let mut ours = ours.into_iter();
    for row in creates(file) {
        let [section, name, kind, default, min, max] = row[..] else {
            panic!("{row:?}");
        };
        if LEFT_OUT.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let e = ours.next().unwrap_or_else(|| panic!("{name} is missing"));
        assert_eq!((e.section, e.name), (section, name));
        let value = match kind {
            "bool" => Datum::Bool(default == "true"),
            "int" => Datum::Int(default.parse().unwrap()),
            "float" => Datum::Float(f64::from(default.parse::<f32>().unwrap())),
            _ => Datum::Text(default.into()),
        };
        assert_eq!(e.value, value, "{name}");
        let end = |s: &str, none| match s {
            "-" => none,
            "max" => f64::from(f32::MAX),
            s => f64::from(s.parse::<f32>().unwrap()).max(f64::from(i32::MIN)),
        };
        // A bound of an int is read as one, as an f32 would round it.
        let end = |s: &str, none| s.parse::<i32>().map_or_else(|_| end(s, none), f64::from);
        assert_eq!(
            (e.range.min, e.range.max),
            (end(min, ANY.min), end(max, ANY.max)),
            "{name}"
        );
    }
    assert_eq!(ours.next(), None, "not in Create, or not in its order");
}

#[test]
fn names_defaults_and_ranges_are_creates() {
    as_in_create("server", Server::default().table());
    as_in_create("client", Client::default().table());
}

#[test]
fn what_is_left_out_is_not_in_the_table() {
    for (name, reason) in LEFT_OUT {
        assert!(!reason.is_empty());
        let named = |e: &Entry| e.name == *name;
        assert!(!Server::default().entries().iter().any(named), "{name}");
        assert!(!Client::default().entries().iter().any(named), "{name}");
        let known = ["server", "common", "client"]
            .iter()
            .any(|f| creates(f).any(|r| r[1] == *name));
        assert!(known, "{name} is not Create's");
    }
}

#[test]
fn every_table_of_the_file_has_creates_comment() {
    for e in [Server::default().entries(), Client::default().entries()].concat() {
        assert!(SECTIONS.iter().any(|(s, _)| *s == e.section), "{e:?}");
    }
}

#[test]
fn the_written_file_reads_as_what_was_written() {
    let mut s = Server {
        max_belt_length: 7,
        crank_hunger_multiplier: 0.25,
        movable_spawners: Movement::Unmovable,
        disable_stress: true,
        ..Server::default()
    };
    s.stress.impact[Block::MechanicalPress as usize] = 3.5;
    assert_eq!(Server::read(&s.file()), (s.clone(), vec![]));
    assert_eq!(Server::read(&s.changes()), (s, vec![]));
    let default = Server::default();
    assert_eq!(Server::read(&default.file()), (Server::default(), vec![]));
    assert_eq!(default.changes(), "");
    assert_eq!(Client::read(&Client::default().file()).1, []);
}

#[test]
fn the_file_looks_as_create_writes_it() {
    let file = Server::default().file();
    let start = "#.\n#The Backbone of Create\n[infrastructure]\n\t#.\n\t#[in Ticks]\n";
    assert!(file.starts_with(start), "{file}");
    for part in [
        "\t#Default: 20\n\t#Range: > 5\n\ttickrateSyncTimer = 20\n\n#.\n#Packmakers'",
        "\n\t#.\n\t#Moving Contraptions\n\t[kinetics.contraptions]\n\t\t#.\n\t\t#Maximum amount of blocks",
        "\t\t#Default: UNMOVABLE\n\t\t#Allowed Values: MOVABLE, NO_PICKUP, UNMOVABLE\n\t\tmovableObsidian = \"UNMOVABLE\"\n",
        "\t#Range: 0.0 ~ 1.0\n\tcrankHungerMultiplier = 0.009999999776482582\n",
        "\n\t[kinetics.stressValues]\n",
        "\n\t\t\t[kinetics.stressValues.v2.impact]\n\t\t\t\tadjustable_chain_gearshift = 0.0\n",
        "\n\t\t\t\tcopper_valve_handle = 8.0\n",
    ] {
        assert!(file.contains(part), "{part}\nin\n{file}");
    }
}

#[test]
fn a_bad_value_costs_only_itself() {
    let text = "
[kinetics]
maxBeltLength = 3 # too short
maxRotationSpeed = \"fast\"
minimumWindmillSails = 4
nonsense
notCreates = 1
contraptions.movableObsidian = 'movable'
stressValues.v2.impact.mechanical_press = 1
	[kinetics.stats]
	mediumSpeed = nan
	fastSpeed = 1e9
[kinetics.\"stressValues\".v2.capacity]
hand_crank = -4.0
shaft = 1.0
[broken
maxBeltLength = 9
[logistics]
linkRange = 1_000
psiTimeout = 1.5
mechanicalArmRange = [1, 2]
";
    let (s, trouble) = Server::read(text);
    assert_eq!((s.max_belt_length, s.max_rotation_speed), (5, 256));
    assert_eq!(s.minimum_windmill_sails, 4);
    assert_eq!(s.movable_obsidian, Movement::Movable);
    assert_eq!((s.medium_speed, s.fast_speed), (30.0, 65535.0));
    assert_eq!(s.stress.impact(Block::MechanicalPress), 1.0);
    assert_eq!(s.stress.capacity(Block::HandCrank), 0.0);
    assert_eq!((s.link_range, s.psi_timeout), (1000, 60));
    assert_eq!(s.mechanical_arm_range, 5);
    use Trouble::*;
    assert_eq!(
        trouble,
        [
            Clamped("kinetics.maxBeltLength".into()),
            Refused("kinetics.maxRotationSpeed".into()),
            Line(6),
            Unknown("kinetics.notCreates".into()),
            Refused("kinetics.stats.mediumSpeed".into()),
            Clamped("kinetics.stats.fastSpeed".into()),
            Clamped("kinetics.stressValues.v2.capacity.hand_crank".into()),
            Unknown("kinetics.stressValues.v2.capacity.shaft".into()),
            Line(16),
            Refused("logistics.psiTimeout".into()),
            Refused("logistics.mechanicalArmRange".into()),
        ]
    );
}
