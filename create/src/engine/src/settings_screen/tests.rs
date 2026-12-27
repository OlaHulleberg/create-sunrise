use super::*;

/// Six pixels a letter, as most of the game's letters are.
fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 6.0
}

const SIZE: [f32; 2] = [427.0, 240.0];

fn open(part: Part, table: &str) -> Screen {
    let mut s = Screen {
        access: Access {
            in_world: true,
            may_change: true,
            guest: false,
        },
        ..Screen::default()
    };
    s.open(Page::Menu);
    s.press(Act::Configure, false);
    s.press(Act::Open(part), false);
    let mut at = String::new();
    for name in table.split('.').filter(|n| !n.is_empty()) {
        at = [at.as_str(), name].join(if at.is_empty() { "" } else { "." });
        if s.page != Page::Table(part, at.clone()) {
            s.press(Act::Enter(at.clone()), false);
        }
    }
    s
}

fn index(s: &Screen, name: &str) -> Index {
    let all = &s.values[s.part().unwrap() as usize];
    all.iter().position(|e| e.name == name).unwrap()
}

fn labels(s: &Screen) -> Vec<String> {
    let label = |r| match r {
        Row::Table(t) => format!("[{}]", table_label(&t)),
        Row::Setting(i) => label(s.setting(i).0.name),
    };
    s.rows().into_iter().map(label).collect()
}

#[test]
fn names_read_as_catnip_writes_them() {
    for (key, text) in [
        ("maxBeltLength", "Max Belt Length"),
        ("windmillSailsPerRPM", "Windmill Sails Per RPM"),
        ("adjustable_chain_gearshift", "Adjustable Chain Gearshift"),
        ("v2", "V 2"),
        ("honey", "Honey"),
        ("NO_PICKUP", "NO PICKUP"),
        ("showTrackGraphOnF3", "Show Track Graph On F 3"),
        ("RPMLimit", "RPM Limit"),
    ] {
        assert_eq!(label(key), text);
    }
}

#[test]
fn tables_come_first_and_one_alone_opens_at_once() {
    let s = open(Part::Client, "");
    assert_eq!(s.page, Page::Table(Part::Client, "client".into()));
    assert_eq!(s.title(), "create > client > Client");
    let rows = labels(&s);
    assert_eq!(rows[..3], ["[Goggle Overlay]", "[Sound]", "[Trains]"]);
    assert_eq!(rows[3], "Enable Overstressed Tooltip");

    let mut s = open(Part::Server, "");
    assert_eq!(s.title(), "create > server > root");
    assert_eq!(labels(&s)[0], "[Equipment]");
    s.press(Act::Enter("kinetics".into()), false);
    s.press(Act::Enter("kinetics.stressValues".into()), false);
    assert_eq!(labels(&s), ["[Capacity]", "[Impact]"]);
    // Back skips the table that has only this one.
    assert_eq!(s.back(), Does::Nothing);
    assert_eq!(s.page, Page::Table(Part::Server, "kinetics".into()));
    s.back();
    assert_eq!(s.page, Page::Table(Part::Server, String::new()));
    s.back();
    assert_eq!(s.page, Page::Parts);
    s.back();
    assert_eq!(s.page, Page::Menu);
    assert_eq!(s.back(), Does::Close { out: false });

    let mut client = open(Part::Client, "");
    client.back();
    assert_eq!(client.page, Page::Parts);
    // From the mod list it opens with the parts, and back closes it.
    client.open(Page::Parts);
    assert_eq!(client.back(), Does::Close { out: false });
}

#[test]
fn every_setting_can_be_reached() {
    for part in [Part::Client, Part::Server] {
        let mut s = open(part, "");
        let mut found = Vec::new();
        let mut next = vec![s.page.clone()];
        while let Some(page) = next.pop() {
            s.go(page);
            for row in s.rows() {
                match row {
                    Row::Table(t) => next.push(s.table_page(part, &t)),
                    Row::Setting(i) => found.push(i),
                }
            }
        }
        found.sort();
        let all: Vec<_> = (0..s.defaults[part as usize].len()).collect();
        assert_eq!(found, all);
    }
}

#[test]
fn the_search_goes_by_names_below_the_table_and_forgives_a_slip() {
    let mut s = open(Part::Server, "");
    s.type_search("belt length".into());
    assert_eq!(labels(&s)[0], "Max Belt Length");
    s.type_search("windmil sial".into());
    assert!(labels(&s).contains(&"Minimum Windmill Sails".to_owned()));
    s.type_search("xyzzy".into());
    assert!(s.rows().is_empty());
    s.type_search("  ".into());
    assert_eq!(labels(&s)[0], "[Equipment]");
    let mut trains = open(Part::Server, "trains");
    trains.type_search("belt".into());
    assert!(trains.rows().is_empty(), "belts are no matter of trains");
    assert_eq!(relevance("belt", "maxbeltlength"), 0.0);
    assert_eq!(relevance("bxlt", "maxbeltlength"), 0.25);
    assert_eq!(relevance("bxxt", "maxbeltlength"), 1.0);
}

#[test]
fn numbers_are_read_and_shown_as_java_does() {
    let s = open(Part::Client, "client.goggleOverlay");
    let colour = s.setting(index(&s, "customBackgroundOverlay")).0;
    assert_eq!(shown(colour, &colour.value), "#F0100010");
    for text in ["#F0100010", "0xf0100010", "-267386864"] {
        assert_eq!(parse(colour, text), Some(colour.value.clone()));
    }
    assert_eq!(parse(colour, "0b101"), Some(Datum::Int(5)));
    for text in ["", "#", "#+1", "1.0", "99999999999", "#100000000", "red"] {
        assert_eq!(parse(colour, text), None, "{text}");
    }
    assert_eq!(comment(colour).0, Some("in Hex: #AaRrGgBb"));
    assert_eq!(comment(colour).1.len(), 2);

    let s = open(Part::Server, "kinetics");
    let crank = s.setting(index(&s, "crankHungerMultiplier")).0;
    assert_eq!(shown(crank, &crank.value), "0.01");
    assert_eq!(parse(crank, "0.01"), Some(crank.value.clone()));
    assert_eq!(parse(crank, "1"), Some(Datum::Float(1.0)));
    for text in ["1.1", "-0.1", "nan", "inf", "infinity", "1e99"] {
        assert_eq!(parse(crank, text), None, "{text}");
    }
    let of = |name| bounds(s.setting(index(&s, name)).0);
    let text = |t: &str| Some(t.to_owned());
    assert_eq!(
        of("crankHungerMultiplier"),
        (text("0.0 < "), text(" < 1.0"))
    );
    assert_eq!(of("maxBeltLength"), (text("5 < "), None));
    assert_eq!(java_float(1e10), "1.0E10");
    assert_eq!(java_float(1.5e-5), "1.5E-5");
    assert_eq!(java_float(65535.0), "65535.0");
    assert_eq!(bound("2147483647", 2147483647.0), "2.15E+09");
}

#[test]
fn a_change_is_kept_until_it_is_saved_or_is_none() {
    let mut s = open(Part::Server, "kinetics");
    let (stress, belt) = (index(&s, "disableStress"), index(&s, "maxBeltLength"));
    s.press(Act::Toggle(stress), false);
    s.press(Act::Toggle(stress), false);
    assert_eq!(s.unsaved(), 0, "as it was is no change");
    s.press(Act::Toggle(stress), false);
    s.type_number(belt, "7".into());
    s.type_number(belt, "7000000000000".into());
    assert!(s.is_wrong(belt));
    assert_eq!(
        *s.value(belt),
        Datum::Int(7),
        "what is no number changes nothing"
    );
    s.press(Act::Reset(belt), false);
    assert_eq!((s.number(belt).as_str(), s.unsaved()), ("20", 1));
    s.type_number(belt, "8".into());

    // Down a table and up again: still there. Out of the file: asked.
    s.press(Act::Enter("kinetics.stats".into()), false);
    s.back();
    s.back();
    assert_eq!((s.ask.clone(), s.unsaved()), (None, 2));
    s.back();
    assert_eq!(s.ask, Some(Ask::Leave(Some(Page::Parts))));
    s.press(Act::Answer(Answer::Cancel), false);
    assert_eq!(
        (s.title().as_str(), s.unsaved()),
        ("create > server > root", 2)
    );

    s.press(Act::Save, false);
    let changes = vec![
        change("kinetics", "disableStress", Datum::Bool(true)),
        change("kinetics", "maxBeltLength", Datum::Int(8)),
    ];
    let part = Part::Server;
    let close = false;
    assert_eq!(
        s.press(Act::Answer(Answer::Confirm), false),
        Does::Save {
            part,
            changes,
            close
        }
    );
    assert_eq!((s.unsaved(), s.value(belt)), (0, &Datum::Int(8)));
    // The server didn't take it.
    s.answered(Part::Server);
    assert_eq!(*s.value(belt), Datum::Int(20));
    assert_eq!(s.number(belt), "20", "nor does the field say otherwise");
}

fn change(section: &str, name: &str, value: Datum) -> Change {
    Change {
        section: section.into(),
        name: name.into(),
        value,
    }
}

#[test]
fn escape_asks_before_changes_are_lost() {
    let changed = || {
        let mut s = open(Part::Client, "");
        let i = index(&s, "enableTooltips");
        s.press(Act::Toggle(i), false);
        assert_eq!(s.escape(), Does::Nothing);
        assert_eq!(s.ask, Some(Ask::Leave(None)));
        s
    };
    let mut s = changed();
    assert_eq!(s.escape(), Does::Nothing, "Escape again is Cancel");
    assert_eq!((s.ask.clone(), s.unsaved()), (None, 1));
    let mut s = changed();
    let does = s.press(Act::Answer(Answer::DontSave), false);
    assert_eq!((does, s.unsaved()), (Does::Close { out: true }, 0));
    let does = changed().press(Act::Answer(Answer::Confirm), false);
    assert!(matches!(does, Does::Save { close: true, .. }));
    assert_eq!(open(Part::Client, "").escape(), Does::Close { out: true });
}

#[test]
fn reset_all_goes_over_the_whole_file() {
    let mut s = open(Part::Server, "trains");
    let mut values = Server {
        max_belt_length: 9,
        max_bogey_count: 3,
        ..Server::default()
    };
    s.set_values(Part::Server, values.entries());
    s.press(Act::ResetAll, false);
    s.press(Act::Answer(Answer::Confirm), false);
    assert_eq!(s.unsaved(), 2);
    // Another player set one of them back meanwhile.
    values.max_belt_length = 20;
    s.set_values(Part::Server, values.entries());
    assert_eq!(s.unsaved(), 1);
}

#[test]
fn who_may_not_change_the_rules_can_look_at_them() {
    let mut s = open(Part::Server, "kinetics");
    s.access = Access {
        in_world: true,
        may_change: false,
        guest: true,
    };
    let layout = s.layout(SIZE, &width);
    let on = |act: &Act| {
        let w = layout.widgets.iter().find(|w| w.act == *act);
        w.map(|w| w.on)
    };
    let (stress, belt) = (index(&s, "disableStress"), index(&s, "maxBeltLength"));
    for act in [
        Act::Toggle(stress),
        Act::Number(belt),
        Act::ResetAll,
        Act::Save,
    ] {
        assert_eq!(on(&act), Some(false), "{act:?}");
    }
    assert_eq!(on(&Act::Enter("kinetics.stats".into())), Some(true));
    assert_eq!(on(&Act::Lock), Some(false));
    s.page = Page::Table(Part::Client, "client".into());
    let layout = s.layout(SIZE, &width);
    assert!(layout.rect(&Act::Lock).is_none());
    assert!(
        layout
            .widgets
            .iter()
            .any(|w| matches!(w.act, Act::Toggle(_)) && w.on)
    );

    s.access.in_world = false;
    s.page = Page::Parts;
    let layout = s.layout(SIZE, &width);
    let server = layout.rect(&Act::Open(Part::Server)).unwrap();
    assert_eq!(s.hit(&layout, [server[0] + 5.0, server[1] + 5.0]), None);
}

/// On the smallest screen the game has (320 by 240) and larger ones, nothing lies on anything else.
#[test]
fn nothing_overlaps_on_any_screen() {
    let sizes = [
        [320.0, 240.0],
        SIZE,
        [640.0, 360.0],
        [1280.0, 720.0],
        [331.0, 251.0],
    ];
    for size in sizes {
        for part in [Part::Client, Part::Server] {
            let mut s = open(part, "");
            s.access.guest = true;
            let mut pages = vec![Page::Menu, Page::Parts];
            let tables = s.values[part as usize].iter().map(|e| e.section);
            pages.extend(tables.map(|t| Page::Table(part, t.into())));
            for page in pages {
                s.go(page);
                let layout = s.layout(size, &width);
                for (n, a) in layout.widgets.iter().enumerate() {
                    let [x, y, w, h] = a.rect;
                    assert!(x >= 0.0 && x + w <= size[0], "{a:?} at {size:?}");
                    assert!(
                        a.listed || (y >= 0.0 && y + h <= size[1]),
                        "{a:?} at {size:?}"
                    );
                    // The upper bound is written behind the number's field, before the reset button.
                    if let Act::Number(i) = &a.act {
                        let most = bounds(s.setting(*i).0).1.map_or(0.0, |t| width(&t));
                        let reset = layout.rect(&Act::Reset(*i)).unwrap();
                        assert!(x + w + most <= reset[0], "{a:?} at {size:?}");
                    }
                    for b in &layout.widgets[n + 1..] {
                        let [bx, by, bw, bh] = b.rect;
                        let apart = x + w <= bx || bx + bw <= x || y + h <= by || by + bh <= y;
                        assert!(apart || a.listed != b.listed, "{a:?} on {b:?} at {size:?}");
                    }
                }
                for line in &layout.lines {
                    assert!(line.label >= 40.0, "{line:?} at {size:?}");
                }
            }
        }
    }
}

#[test]
fn what_is_scrolled_out_of_the_list_cant_be_pressed() {
    let mut s = open(Part::Server, "kinetics");
    let layout = s.layout(SIZE, &width);
    let [_, top, _, height] = layout.list;
    for w in layout.widgets.iter().filter(|w| w.listed && w.on) {
        let [x, y, ..] = w.rect;
        let hit = s.hit(&layout, [x + 2.0, y + 2.0]);
        assert_eq!(hit == Some(w.act.clone()), y + 2.0 < top + height);
    }
    s.scroll_by(&layout, -1000.0);
    assert_eq!(s.scroll, layout.most);
    let layout = s.layout(SIZE, &width);
    let last = layout.lines.last().unwrap().rect;
    assert!(last[1] + last[3] <= layout.list[1] + layout.list[3]);
    s.scroll_by(&layout, 1000.0);
    assert_eq!(s.scroll, 0.0);
}

#[test]
fn tab_goes_round_and_scrolls_to_what_it_reaches() {
    let mut s = open(Part::Server, "kinetics");
    let first = s.layout(SIZE, &width);
    let on = first.widgets.iter().filter(|w| w.on).count();
    s.step(&first, false);
    let start = s.focus.clone();
    for _ in 0..on {
        let now = s.layout(SIZE, &width);
        let act = s.focus.clone().unwrap();
        let widget = now.widgets.iter().find(|w| w.act == act).unwrap();
        let ([_, top, _, h], [_, y, _, wh]) = (now.list, widget.rect);
        assert!(
            !widget.listed || (y >= top && y + wh <= top + h),
            "{widget:?}"
        );
        s.step(&now, false);
    }
    assert_eq!(s.focus, start);
    s.step(&first, true);
    assert_eq!(s.focus, Some(Act::ResetAll));
}

#[test]
fn the_menu_s_button_lies_on_no_other() {
    let row = [220.0, 100.0, 200.0, 20.0];
    let at = |offset, others: &[Rect]| {
        let mut all = vec![row];
        all.extend(others);
        menu_button(row, offset, &all, 640.0).map(|r| r[0])
    };
    assert_eq!(at(-4, &[]), Some(196.0));
    assert_eq!(at(4, &[]), Some(424.0));
    assert_eq!(at(0, &[]), Some(420.0));
    // Another mod's stands there: further out, past as many as there are.
    let one = [196.0, 100.0, 20.0, 20.0];
    assert_eq!(at(-4, &[one]), Some(172.0));
    assert_eq!(at(-4, &[one, [170.0, 104.0, 20.0, 20.0]]), Some(146.0));
    // One in the row above is in nobody's way.
    assert_eq!(at(-4, &[[196.0, 76.0, 20.0, 20.0]]), Some(196.0));
    // No room on the left: on the right.
    assert_eq!(at(-4, &[[0.0, 90.0, 219.0, 40.0]]), Some(424.0));
    assert_eq!(at(-4, &[[0.0, 90.0, 640.0, 40.0]]), None);
}
