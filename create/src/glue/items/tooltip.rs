//! Create's item tooltips (`Create.REGISTRATE`'s tooltip modifier, run by
//! `ClientEvents.addToItemTooltip`): every Create item's description (`ItemDescription`: its
//! summary and behaviours under Shift, its controls under Ctrl, "Hold [Shift] for Summary"
//! otherwise) after its name, and a kinetic block's stress impact or capacity
//! (`KineticStats`) at the end, numbers with goggles on.

use super::super::goggles;
use crate::glue::config;
use crate::glue::lang::Shown;
use crate::glue::names::Named as _;
use crate::glue::packages::body;
use crate::glue::states;
use crate::platform::text::{TextContent, TextStyle};
use crate::platform::{ClientHost, ItemTooltipEvent, Text};
use create_engine::language::Language as _;

/// `FontHelper.Palette.STANDARD_CREATE`: the primary and highlight colours.
const PRIMARY: &str = "#C9974C";
const HIGHLIGHT: &str = "#F1DD79";
/// `TooltipHelper.MAX_WIDTH_PER_LINE`.
const MAX_WIDTH: i32 = 200;

fn color_style(color: &str) -> TextStyle {
    let mut style = TextStyle::default();
    style.color = Some(color.to_owned());
    style
}

fn styled(text: impl Into<String>, color: &str) -> Text {
    Text::literal(text).with_style(color_style(color))
}

fn line(parts: Vec<Text>) -> (Text, u32) {
    let mut text = Text::literal("");
    for p in parts {
        text = text.append(p);
    }
    (text, u32::MAX)
}

/// `ItemDescription.getTooltipTranslationKey`: the description id, or the one Create gives
/// a family of items (`useKey`, `referKey`).
fn description_key(host: &dyn ClientHost, item: crate::platform::ItemKey) -> Option<String> {
    let id = item.name(host);
    let name = id.strip_prefix("create:")?;
    let shared = match name {
        "cardboard_helmet" | "cardboard_chestplate" | "cardboard_leggings" | "cardboard_boots" => {
            Some("item.create.cardboard_armor")
        }
        "red_sand_paper" => Some("item.create.sand_paper"),
        "mysterious_cuckoo_clock" => Some("block.create.cuckoo_clock"),
        n if n.ends_with("_postbox") => Some("block.create.package_postbox"),
        n if n.ends_with("_toolbox") => Some("block.create.toolbox"),
        n if n.ends_with("_seat") => Some("block.create.seat"),
        n if n.ends_with("_table_cloth") => Some("block.create.table_cloth"),
        _ => None,
    };
    if let Some(key) = shared {
        return Some(key.to_owned());
    }
    // A `BlockItem`'s description id is its block's.
    Some(match host.item_block(item) {
        Some(block) => {
            let block = block.name(host);
            format!("block.{}", block.replacen(':', ".", 1))
        }
        None => format!("item.create.{name}"),
    })
}

/// `TooltipHelper.cutTextComponent`: `s` broken into lines at most `MAX_WIDTH` wide (an
/// underscore takes no width), each starting with `indent` spaces; every underscore toggles
/// between the primary and the highlight colour, across lines too.
fn cut(host: &dyn ClientHost, s: &str, indent: usize) -> Vec<(Text, u32)> {
    cut_colored(host, s, indent, [PRIMARY, HIGHLIGHT])
}

/// [`cut`] in a palette's primary and highlight colours.
pub(crate) fn cut_colored(
    host: &dyn ClientHost,
    s: &str,
    indent: usize,
    [primary, highlight]: [&str; 2],
) -> Vec<(Text, u32)> {
    let width = |w: &str| host.text_width(&Text::literal(w.replace('_', "")));
    // `BreakIterator.getLineInstance`: a break after each run of spaces and after a hyphen.
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        word.push(c);
        let next = chars.peek().copied();
        let ends = match next {
            None => true,
            Some(n) => (c == ' ' && n != ' ') || (c == '-' && n != ' '),
        };
        if ends {
            words.push(std::mem::take(&mut word));
        }
    }
    let mut lines: Vec<String> = Vec::new();
    let (mut current, mut w) = (String::new(), 0);
    for word in words {
        let nw = width(&word);
        if w + nw > MAX_WIDTH {
            if w > 0 {
                lines.push(std::mem::take(&mut current));
                w = 0;
            } else {
                lines.push(word);
                continue;
            }
        }
        current.push_str(&word);
        w += nw;
    }
    if w > 0 {
        lines.push(current);
    }
    let mut highlighted = false;
    lines
        .into_iter()
        .map(|l| {
            let mut parts = vec![styled(" ".repeat(indent), primary)];
            for part in l.split('_') {
                parts.push(styled(part, if highlighted { highlight } else { primary }));
                highlighted = !highlighted;
            }
            highlighted = !highlighted;
            line(parts)
        })
        .collect()
}

/// `TooltipHelper.holdShift`: "Hold [Shift] for Summary", the key lit while `held`.
pub(crate) fn hold_shift(host: &dyn ClientHost, held: bool) -> (Text, u32) {
    hold(host, "holdForDescription", "keyShift", held)
}

fn hold(host: &dyn ClientHost, key: &str, name: &str, held: bool) -> (Text, u32) {
    let tr = |k| {
        let k = format!("create.tooltip.{k}");
        host.translate(&k).unwrap_or_default()
    };
    let text = tr(key);
    let (before, after) = text.split_once("%1$s").unwrap_or((&text, ""));
    line(vec![
        styled(before, "dark_gray"),
        styled(tr(name), if held { "white" } else { "gray" }),
        styled(after, "dark_gray"),
    ])
}

/// `ItemDescription.create` and `getCurrentLines` for the key held now.
fn description(host: &dyn ClientHost, key: &str) -> Option<Vec<(Text, u32)>> {
    let tr = |k: String| host.translate(&k);
    let summary = tr(format!("{key}.summary"))?;
    let mut on_shift = cut(host, &summary, 0);
    let mut on_ctrl = Vec::new();
    let mut behaviours = Vec::new();
    for i in 1..100 {
        let Some(condition) = tr(format!("{key}.condition{i}")) else {
            break;
        };
        let behaviour = tr(format!("{key}.behaviour{i}")).unwrap_or_default();
        behaviours.push((condition, behaviour));
    }
    if !behaviours.is_empty() {
        on_shift.push((Text::literal(""), u32::MAX));
    }
    for (condition, behaviour) in behaviours {
        on_shift.push(line(vec![styled(condition, "gray")]));
        on_shift.extend(cut(host, &behaviour, 1));
    }
    for i in 1..100 {
        let Some(control) = tr(format!("{key}.control{i}")) else {
            break;
        };
        let action = tr(format!("{key}.action{i}")).unwrap_or_default();
        on_ctrl.push(line(vec![styled(control, "gray")]));
        on_ctrl.extend(cut(host, &action, 1));
    }
    let has_description = !on_shift.is_empty();
    let has_controls = !on_ctrl.is_empty();
    let modifiers = host.modifiers();
    let (shift, ctrl) = (modifiers.shift(), !modifiers.shift() && modifiers.control());
    let mut out = Vec::new();
    if has_description {
        out.push(hold_shift(host, shift));
    }
    if has_controls {
        out.push(hold(host, "holdForControls", "keyCtrl", ctrl));
    }
    // Shift shows the description (or nothing more without one), Ctrl the controls.
    if shift && has_description {
        out.push((Text::literal(""), u32::MAX));
        out.append(&mut on_shift);
    } else if ctrl && has_controls {
        out.push((Text::literal(""), u32::MAX));
        out.append(&mut on_ctrl);
    }
    Some(out)
}

/// `TooltipHelper.makeProgressBar`.
fn bar(filled: usize) -> String {
    format!(
        " {}{} ",
        "\u{2588}".repeat(filled),
        "\u{2592}".repeat(3 - filled)
    )
}

/// `KineticStats.getKineticStats` for a block item whose block is Create's or acts as one of its.
pub(in crate::glue) fn kinetic_stats(
    host: &dyn ClientHost,
    item: crate::platform::ItemKey,
) -> Vec<(Text, u32)> {
    let Some(block) = host.item_block(item) else {
        return Vec::new();
    };
    // `IRotate.hideStressImpact`.
    if super::super::own_speed::is_registered_id(&block.name(host)) {
        return Vec::new();
    }
    let Some(mut block) = (block.name(host).strip_prefix("create:"))
        .and_then(create_engine::Block::from_name)
        .or_else(|| states::aliased_key(block))
    else {
        return Vec::new();
    };
    // Valve handles count as the copper one.
    if block.name().ends_with("valve_handle") {
        block = create_engine::Block::CopperValveHandle;
    }
    let rules = config::told();
    if rules.disable_stress {
        return Vec::new();
    }
    let goggles = host
        .local_player()
        .is_some_and(|p| goggles::is_wearing_goggles(host, p));
    let tr = |k: &str| host.translate(&format!("create.{k}")).unwrap_or_default();
    let rpm = tr("generic.unit.rpm");
    let number = |v: f32| Shown(host).number(f64::from(v));
    let mut out = Vec::new();
    // (level, absolute colour) of `IRotate.StressImpact`: LOW yellow, MEDIUM gold, HIGH red.
    const COLOURS: [&str; 3] = ["yellow", "gold", "red"];
    const NAMES: [&str; 3] = ["low", "medium", "high"];
    let impact = rules.stress.impact(block);
    if impact > 0.0 {
        out.push(line(vec![styled(tr("tooltip.stressImpact"), "gray")]));
        let level = if impact >= rules.high_stress_impact {
            2
        } else if impact >= rules.medium_stress_impact {
            1
        } else {
            0
        };
        let tail = if goggles {
            Text::literal(format!("{}x {rpm}", number(impact)))
        } else {
            Text::literal(tr(&format!("tooltip.stressImpact.{}", NAMES[level])))
        };
        out.push(line(vec![styled(bar(level + 1), COLOURS[level]), tail]));
    }
    let capacity = rules.stress.capacity(block);
    if capacity > 0.0 {
        out.push(line(vec![styled(tr("tooltip.capacityProvided"), "gray")]));
        let level = if capacity >= rules.high_capacity {
            2
        } else if capacity >= rules.medium_capacity {
            1
        } else {
            0
        };
        // The bar takes the opposite impact's colour: much capacity is good.
        let tail = if goggles {
            Text::literal(format!("{}x {rpm}", number(capacity)))
        } else {
            Text::literal(tr(&format!("tooltip.capacityProvided.{}", NAMES[level])))
        };
        out.push(line(vec![styled(bar(level + 1), COLOURS[2 - level]), tail]));
        if goggles && let Some((speed, less)) = generated_rpm(block) {
            let amount = format!("{}{}", number(capacity * speed), tr("generic.unit.stress"));
            let amount = if less {
                tr("tooltip.up_to").replace("%1$s", &amount)
            } else {
                amount
            };
            out.push(line(vec![styled(format!(" -> {amount}"), "dark_gray")]));
        }
    }
    out
}

/// `BlockStressValues.RPM`: the speed a source generates, and whether it may generate less.
fn generated_rpm(block: create_engine::Block) -> Option<(f32, bool)> {
    use create_engine::Block as B;
    Some(match block {
        B::CreativeMotor => (256.0, true),
        B::WaterWheel => (8.0, false),
        B::LargeWaterWheel => (4.0, false),
        B::HandCrank | B::CopperValveHandle => (32.0, false),
        B::SteamEngine => (64.0, true),
        B::WindmillBearing => (16.0, true),
        _ => return None,
    })
}

/// `PackageItem.appendHoverText`: the address in gold, then the first three stacks as
/// "name xN" in gray and "and N more..." in italics for the rest. `stacks` are the contents'
/// non-empty, non-spawn-egg stacks' hover names and counts, in slot order.
fn package_lines(address: Option<&str>, stacks: Vec<(Text, u32)>) -> Vec<(Text, u32)> {
    let mut out = Vec::new();
    if let Some(address) = address {
        out.push((
            Text::literal(format!("\u{2192} {address}")).with_style(color_style("gold")),
            u32::MAX,
        ));
    }
    let skipped = stacks.len().saturating_sub(3);
    for (mut name, count) in stacks.into_iter().take(3) {
        name.style.color = Some("gray".to_owned());
        out.push((
            name.append(Text::literal(" x"))
                .append(Text::literal(count.to_string())),
            u32::MAX,
        ));
    }
    if skipped > 0 {
        let mut more = Text::new(TextContent::Translatable {
            key: "container.shulkerBox.more".to_owned(),
            fallback: Some("and %s more...".to_owned()),
            arguments: vec![Text::literal(skipped.to_string())],
        });
        more.style.italic = Some(true);
        out.push((more, u32::MAX));
    }
    out
}

/// `ClientEvents.addToItemTooltip` for Create's items: the description after the name, the
/// kinetic stats after a blank line at the end.
pub(super) fn item_tooltip(host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
    let item = event.stack.item();
    // `getTooltipLines` runs `appendHoverText` before the event, so a package's lines come
    // first and the description goes in after the name.
    if create_engine::package::is_package(&item.name(host))
        && let Some(stack) = event.stack.project()
    {
        let stacks = body::contents(host, &stack)
            .into_iter()
            .flatten()
            .filter(|s| !body::item_id(host, s).ends_with("_spawn_egg"))
            .map(|s| (host.hover_name(&s).unwrap_or_default(), s.count()))
            .collect();
        for (text, color) in package_lines(body::stored_address(&stack).as_deref(), stacks) {
            let _ = event.lines.push(text, color);
        }
    }
    if !config::client().enable_tooltips {
        return;
    }
    if let Some(key) = description_key(host, item)
        && let Some(lines) = description(host, &format!("{key}.tooltip"))
    {
        let at = 1.min(event.lines.len());
        for (i, (text, color)) in lines.into_iter().enumerate() {
            let _ = event.lines.insert(at + i, text, color);
        }
    }
    let stats = kinetic_stats(host, item);
    if !stats.is_empty() {
        let _ = event.lines.push(Text::literal(""), u32::MAX);
        for (text, color) in stats {
            let _ = event.lines.push(text, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray(name: &str, count: u32) -> (Text, u32) {
        let mut name = Text::literal(name);
        name.style.color = Some("gray".to_owned());
        (
            name.append(Text::literal(" x"))
                .append(Text::literal(count.to_string())),
            u32::MAX,
        )
    }

    /// `KineticStats`: Create reads an addon's block's impact and capacity, which here are those
    /// of the block it acts as.
    #[test]
    fn an_addon_s_block_shows_the_stress_of_the_one_it_acts_as() {
        use crate::glue::trains::test_server::{TestServer, isolated_assembly};
        use crate::platform::Identifier;
        use crate::platform::prelude::*;
        const CREATE_S: [&str; 4] = [
            "create:mechanical_press[facing=north]",
            "create:mechanical_press[facing=south]",
            "create:mechanical_press[facing=west]",
            "create:mechanical_press[facing=east]",
        ];
        const PRESSES: [&str; 4] = [
            "addon:press[facing=north]",
            "addon:press[facing=south]",
            "addon:press[facing=west]",
            "addon:press[facing=east]",
        ];
        const PLAIN: &str = "addon:plain";
        let test =
            "glue::items::tooltip::tests::an_addon_s_block_shows_the_stress_of_the_one_it_acts_as";
        isolated_assembly(test, || {
            let mut states: Vec<_> = PRESSES.into_iter().zip(0..).collect();
            states.extend(CREATE_S.into_iter().zip(0..));
            states.push((PLAIN, 0));
            let items = ["addon:press", PLAIN];
            let (mut s, _) = TestServer::with_extra_states_and_items(&states, &items, |r| {
                crate::glue::kinetics::register_kinetics(r);
                let kind = r
                    .block_entity_type("addon:press")
                    .blocks(&["addon:press"])
                    .build();
                let press = "create:mechanical_press";
                crate::api::blocks::acts_as(r, "addon:press", &kind, press).unwrap();
                r.block_key("addon:plain");
            });
            s.join(1);
            let player = crate::glue::player_of(&s, 1).unwrap();
            let items = [PRESSES[0], PLAIN].map(|state| {
                let block = s.state(state).block();
                let id = state.split('[').next().unwrap();
                let item = s.item_key(&Identifier::parse(id).unwrap()).unwrap();
                s.block_items.push((block, item));
                item
            });
            let client = crate::glue::interaction::TestClient {
                server: s,
                player,
                head: None,
                main_hand: None,
                target: None,
            };
            let [press, plain] = items.map(|item| kinetic_stats(&client, item).len());
            assert_eq!((press, plain), (2, 0));

            // `mediumStressImpact`, the stress and `disableStress` as the server told them.
            let mut client = client;
            let mut told = |rules: &str| {
                use crate::glue::subsystem::Subsystem as _;
                config::Config.server_message(&mut client, "create:config", rules.as_bytes());
                let lines = kinetic_stats(&client, items[0]);
                lines.get(1).map(|(line, _)| line.children[0].clone())
            };
            let bar_of = |level: usize, colour| Some(styled(bar(level), colour));
            assert_eq!(told(""), bar_of(3, "red"));
            assert_eq!(
                told("[kinetics.stats]\nhighStressImpact = 9.0"),
                bar_of(2, "gold")
            );
            let impact = "[kinetics.stressValues.v2.impact]\nmechanical_press = 1.0";
            assert_eq!(told(impact), bar_of(1, "yellow"));
            assert_eq!(told("[kinetics]\ndisableStress = true"), None);
        });
    }

    #[test]
    fn a_package_shows_its_address_in_gold_even_when_empty() {
        for address in ["Home", ""] {
            let lines = package_lines(Some(address), Vec::new());
            assert_eq!(
                lines,
                vec![(
                    Text::literal(format!("\u{2192} {address}")).with_style(color_style("gold")),
                    u32::MAX
                )]
            );
        }
        assert!(package_lines(None, Vec::new()).is_empty());
    }

    #[test]
    fn a_package_lists_three_stacks_then_how_many_more() {
        let stacks = (1..=5)
            .map(|i| (Text::literal(format!("s{i}")), i))
            .collect();
        let lines = package_lines(Some("A"), stacks);
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[1], gray("s1", 1));
        assert_eq!(lines[3], gray("s3", 3));
        let (more, _) = &lines[4];
        assert_eq!(more.style.italic, Some(true));
        assert_eq!(
            more.content,
            TextContent::Translatable {
                key: "container.shulkerBox.more".into(),
                fallback: Some("and %s more...".into()),
                arguments: vec![Text::literal("2")],
            }
        );
    }
}
