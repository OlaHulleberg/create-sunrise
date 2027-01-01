use super::*;

/// The values of Create's the port has no rule for, or none that a setting could change.
const LEFT_OUT: &[(&str, &str)] = &[
    (
        "allowCastingBySpout",
        "Tinkers' Construct's casting: that mod isn't on Sunrise",
    ),
    ("displayLogStrippingRecipes", "a page of JEI"),
    (
        "ignoreDeployerAttacks",
        "no mob can turn on a deployer: the game takes no fake player as a target",
    ),
    (
        "syncPlayerPickupHitboxWithContraptionHitbox",
        "a mixin of Create's into the player's item pickup",
    ),
    (
        "vaultCapacity",
        "the API fixes a container's slots when its block is registered",
    ),
    ("explainRenderErrors", "Flywheel's drawing errors"),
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
    // Its common file has one value, which here is in the server's.
    let common = creates(if file == "server" { "common" } else { "" });
    for row in creates(file).chain(common) {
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

fn change(section: &str, name: &str, value: Datum) -> Change {
    Change {
        section: section.into(),
        name: name.into(),
        value,
    }
}

/// `text` with the setting changed, all of it but `from` as it was, and `from` now `to`.
fn only(text: &str, c: Change, from: &str, to: &str) {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    let c = [c];
    let new = Server::read(text).0.changed(&c).unwrap();
    let written = new.write_into(text, &c);
    assert_eq!(written, text.replace(from, to));
    assert_eq!(Server::read(&written).0, new);
}

#[test]
fn a_changed_value_leaves_the_rest_of_the_file_as_its_owner_wrote_it() {
    let text = "\u{feff}# mine\r\n[kinetics]\r\n  maxBeltLength=  7 # as Bob likes\r\nnotCreates = [1,\r\n\
        crushingDamage = 4\r\n[broken\r\ncrushingDamage = 5\r\n[kinetics.stats]\r\nmediumSpeed = 31.0\r\n\
        [recipes]\r\nallowBrewingInMixer = false#no\r\n\r\n# end";
    let belt = || change("kinetics", "maxBeltLength", Datum::Int(9));
    only(text, belt(), "=  7 #", "=  9 #");
    let brewing = change("recipes", "allowBrewingInMixer", Datum::Bool(true));
    only(text, brewing, "false#no", "true#no");
    // Missing: after the last line of its table, with Create's comment.
    let crank = change("kinetics", "crankHungerMultiplier", Datum::Float(0.25));
    only(
        text,
        crank,
        "crushingDamage = 4\r\n",
        "crushingDamage = 4\r\n\t#.\r\n\t#multiplier used for calculating exhaustion from speed when a crank is turned.\r\n\
         \t#Default: 0.009999999776482582\r\n\t#Range: 0.0 ~ 1.0\r\n\tcrankHungerMultiplier = 0.25\r\n",
    );
    // Its table missing as well: at the end.
    let press = change(
        "kinetics.stressValues.v2.impact",
        "mechanical_press",
        Datum::Float(1.5),
    );
    only(
        text,
        press,
        "\r\n# end",
        "\r\n# end\r\n\r\n[kinetics.stressValues.v2.impact]\r\n\t\t\t\tmechanical_press = 1.5\r\n",
    );
    // Named twice, the last one counts.
    let twice = "[kinetics]\nmaxBeltLength = 7\nmaxBeltLength = 8";
    only(twice, belt(), "8", "9");
}

#[test]
fn a_list_over_several_lines_where_one_value_belongs_goes_as_a_whole() {
    let list = "[1, # ]\n  \"]\", [\n],\n\t2 ]";
    let text = format!("[kinetics]\nmaxBeltLength = {list} # mine\ncrushingDamage = 5\n");
    let refused = [Trouble::Refused("kinetics.maxBeltLength".into())];
    assert_eq!(Server::read(&text).1, refused);
    let belt = change("kinetics", "maxBeltLength", Datum::Int(9));
    only(&text, belt.clone(), list, "9");
    // One of another name stays whole, with what is added behind it.
    let text = "[kinetics]\ncrushingDamage = 5\nmine = [\n1,\n]\n[recipes]\n";
    let new = Server::read(text)
        .0
        .changed(std::slice::from_ref(&belt))
        .unwrap();
    let written = new.write_into(text, std::slice::from_ref(&belt));
    assert!(written.contains("mine = [\n1,\n]\n\t#."), "{written}");
    assert!(
        written.ends_with("\tmaxBeltLength = 9\n[recipes]\n"),
        "{written}"
    );
    // And so does the comment behind the list.
    let text = "[kinetics]\nmine = [\n1,\n] # my list\n";
    let new = Server::read(text)
        .0
        .changed(std::slice::from_ref(&belt))
        .unwrap();
    let written = new.write_into(text, &[belt]);
    assert!(written.starts_with(text), "{written}");
}

/// TOML lets no table made by keys with dots have a line of its own.
#[test]
fn a_table_written_with_dots_gets_no_line_of_its_own() {
    let top = "kinetics.maxBeltLength = 9\nkinetics.stats.mediumSpeed = 31.0 # so\n\n[recipes]\n";
    let written = |text: &str, c: Change| {
        let c = [c];
        let new = Server::read(text).0.changed(&c).unwrap();
        let written = new.write_into(text, &c);
        assert_eq!(Server::read(&written), (new, vec![]), "{written}");
        written
    };
    let damage = || change("kinetics", "crushingDamage", Datum::Int(7));
    let out = written(top, damage());
    assert!(
        out.contains("\n\tkinetics.crushingDamage = 7\n\n[recipes]"),
        "{out}"
    );
    assert!(!out.contains("[kinetics]"));
    let fast = || change("kinetics.stats", "fastSpeed", Datum::Float(90.0));
    let out = written(top, fast());
    assert!(
        out.contains("kinetics.stats.fastSpeed = 90.0\n\n[recipes]"),
        "{out}"
    );
    let inside = "[kinetics]\nstats.mediumSpeed = 31.0\n[recipes]\n";
    let out = written(inside, fast());
    assert!(out.contains("\tstats.fastSpeed = 90.0\n[recipes]"), "{out}");
    let out = written(inside, damage());
    assert!(out.contains("\n\tcrushingDamage = 7\n[recipes]"), "{out}");
    // A table inside one made so may have its line.
    let out = written(
        &top.replace("kinetics.stats", "kinetics.fan")
            .replace("fan.mediumSpeed = 31.0", "crushingDamage = 5"),
        fast(),
    );
    assert!(out.contains("[kinetics.stats]\n"), "{out}");
}

/// TOML lets no table in braces have a line of its own either.
#[test]
fn a_table_in_braces_is_read_and_written_into() {
    let set = |text: &str, c: Change, to: &str| {
        let c = [c];
        let new = Server::read(text).0.changed(&c).unwrap();
        assert_eq!(new.write_into(text, &c), to);
        assert_eq!(Server::read(to), (new, vec![]), "{to}");
    };
    let belt = || change("kinetics", "maxBeltLength", Datum::Int(9));
    let damage = || change("kinetics", "crushingDamage", Datum::Int(5));
    let fast = || change("kinetics.stats", "fastSpeed", Datum::Float(90.0));
    let (s, trouble) = Server::read("kinetics = { maxBeltLength = 7, stats.mediumSpeed = 31.0 }");
    assert_eq!((s.max_belt_length, s.medium_speed), (7, 31.0));
    assert_eq!(trouble, []);
    let text = "kinetics = { maxBeltLength = 7 } # mine\n\n[recipes]\n";
    set(text, belt(), &text.replace('7', "9"));
    set(
        text,
        damage(),
        &text.replace("7 }", "7, crushingDamage = 5 }"),
    );
    set(
        text,
        fast(),
        &text.replace("7 }", "7, stats.fastSpeed = 90.0 }"),
    );
    let text = "[kinetics]\nstats = {} # } mine\nmaxBeltLength = 7";
    set(text, fast(), &text.replace("{}", "{ fastSpeed = 90.0 }"));
    let under = Server::read(text).0.changed(&[damage()]).unwrap();
    let under = under.write_into(text, &[damage()]);
    assert!(under.ends_with("7\n\t#.\n\t#Damage dealt by active Crushing Wheels.\n\t#Default: 4\n\t#Range: > 0\n\tcrushingDamage = 5"), "{under}");
    // The innermost one; over several lines, as later versions of TOML have them.
    let text = "kinetics = {\n  contraptions = { movableObsidian = \"MOVABLE\" }, # }\n  stats = { \
                mediumSpeed = 31.0, },\n}\n[recipes]\n";
    set(
        text,
        fast(),
        &text.replace("31.0,", "31.0, fastSpeed = 90.0,"),
    );
    set(
        text,
        damage(),
        &text.replace("31.0, }", "31.0, }, crushingDamage = 5"),
    );
    // What no setting of Create's is stands in no one's way.
    for mine in ["1979-05-27", "0b1", "\"\\u00e9 }\""] {
        let text = format!("kinetics = {{ mine = {mine}, maxBeltLength = 7 }}\n");
        let new = Server::read(&text).0.changed(&[damage()]).unwrap();
        let written = new.write_into(&text, &[damage()]);
        assert_eq!(written, text.replace("7 }", "7, crushingDamage = 5 }"));
        assert_eq!((new.max_belt_length, Server::read(&written).0), (7, new));
    }
    // Where one value belongs, they go as a whole.
    let text = "[kinetics]\nmaxBeltLength = { a = 1 }\n";
    set(text, belt(), "[kinetics]\nmaxBeltLength = 9\n");
    for bad in [
        "{ maxBeltLength 7 }",
        "{ maxBeltLength = 7",
        "{ maxBeltLength = 7 } 8",
    ] {
        let (s, trouble) = Server::read(&format!("kinetics = {bad}\n"));
        assert_eq!((s, trouble.len()), (Server::default(), 1), "{bad}");
    }
    let deep = "a = {".repeat(100_000);
    assert_eq!(Server::read(&deep).0, Server::default());
}

/// `\"` ends no text, and one or two quotes may stand right before the last three.
#[test]
fn a_text_over_several_lines_ends_where_toml_ends_it() {
    let belt = change("kinetics", "maxBeltLength", Datum::Int(9));
    for mine in [
        "\"\"\"\nsay \\\"\"\"\n[recipes]\n\"\"\"",
        "\"\"\"\n\\\\\"\"\"",
        "\"\"\"\nsay \"so\"\"\"\"\"",
        "'''\n\\''''",
        "[ \"\"\"\n] \\\"\"\"\"\"\", 1,\n]",
    ] {
        let text = format!("[kinetics]\nmine = {mine}\n[logistics]\n");
        let new = Server::read(&text)
            .0
            .changed(std::slice::from_ref(&belt))
            .unwrap();
        let written = new.write_into(&text, std::slice::from_ref(&belt));
        assert!(
            written.starts_with(&format!("[kinetics]\nmine = {mine}\n\t#.")),
            "{written}"
        );
        assert!(written.ends_with("\tmaxBeltLength = 9\n[logistics]\n"));
        assert_eq!(Server::read(&written).0, new, "{written}");
    }
}

#[test]
fn every_setting_is_written_into_the_file_it_is_read_from() {
    let mut server = Server::default();
    let mut file = server.file();
    for e in server.entries() {
        let value = match &e.value {
            Datum::Bool(v) => Datum::Bool(!v),
            Datum::Int(_) => Datum::Int(e.range.min.max(-9.0) as i64),
            Datum::Float(_) => Datum::Float(e.range.min),
            Datum::Text(v) => {
                let other = e.names.iter().find(|n| *n != v).unwrap();
                Datum::Text((*other).into())
            }
            Datum::Other => unreachable!(),
        };
        let c = [change(e.section, e.name, value.clone())];
        let new = server.changed(&c).unwrap();
        let written = new.write_into(&file, &c);
        assert_eq!(Server::read(&written), (new.clone(), vec![]), "{}", e.name);
        let differ = written.lines().zip(file.lines()).filter(|(a, b)| a != b);
        assert!(differ.count() <= 1, "{}", e.name);
        assert_eq!(written.lines().count(), file.lines().count());
        (server, file) = (new, written);
    }
    // A client may ask for all of them at once.
    let all = server
        .entries()
        .into_iter()
        .map(|e| change(e.section, e.name, e.value));
    let all: Vec<Change> = all.collect();
    let asked = write_changes(&all);
    assert_eq!(read_changes(asked.as_bytes()), Some(all), "{}", asked.len());
}

#[test]
fn what_a_client_asks_for_is_taken_whole_or_not_at_all() {
    let s = Server::default();
    let ask = |text: &str| read_changes(text.as_bytes()).map(|c| s.changed(&c));
    let good = "[kinetics]\nmaxBeltLength = 7\n[kinetics.stats]\nmediumSpeed = 1\n";
    let new = ask(good).unwrap().unwrap();
    assert_eq!((new.max_belt_length, new.medium_speed), (7, 1.0));
    assert_eq!(read_changes(new.changes().as_bytes()).unwrap().len(), 2);
    for bad in [
        "maxBeltLength = 4",
        "maxBeltLength = 99999999999",
        "maxBeltLength = 7.0",
        "maxBeltLength = \"7\"",
        "maxBeltLength = [7]",
        "crankHungerMultiplier = nan",
        "crankHungerMultiplier = inf",
        "crankHungerMultiplier = 1.1",
        "stats.mediumSpeed = -0.1",
        "stressValues.v2.impact.mechanical_press = inf",
        "stressValues.v2.impact.creative_motor = 1.0",
        "disableStress = 1",
        "contraptions.movableObsidian = \"SOMETIMES\"",
        "nothing = 1",
    ] {
        let name = bad.split(' ').next().unwrap();
        let asked = ask(&format!("{good}[kinetics]\n{bad}\n")).unwrap();
        assert_eq!(asked, Err(format!("kinetics.{name}")), "{bad}");
    }
    assert_eq!(ask("[kinetics]\nmaxBeltLength"), None);
    assert_eq!(read_changes(&[0xff]), None);
    assert_eq!(read_changes(&vec![b'\n'; MOST_ASKED + 1]), None);
}
