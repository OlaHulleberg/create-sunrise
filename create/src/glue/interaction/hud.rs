//! What the HUD shows of the block under the crosshair: a scroll value's tip over the hotbar
//! (`ValueSettingsClient.render`) and, with goggles on, its kinetic stats
//! (`GoggleOverlayRenderer`).

use super::super::items::{self, Item};
use super::board::{self, block_at};
use super::hover;
use crate::glue::config;
use crate::glue::lang::{Shown, translated};
use crate::platform::{ClientHost, CrosshairTarget, DrawContext};
use create_engine::gauge;
use create_engine::kinetics::Dir;

enum OverlayLine {
    Runs(Vec<(String, u32)>),
    Text(Box<crate::platform::Text>),
}

/// The block under the crosshair, when it is Create's, another mod's registered part, or has an
/// addon goggle or hovering tooltip.
fn aimed(host: &dyn ClientHost) -> Option<([i32; 3], crate::platform::BlockState)> {
    let Some(CrosshairTarget::Block { pos, state, .. }) = host.crosshair_target() else {
        return None;
    };
    let pos = [pos.x, pos.y, pos.z];
    // Hot: one lookup for any other block, and a block-entity check only once a mod has
    // registered a part.
    if super::super::states::id(state).is_none()
        && !super::super::addon_parts::is_part(host, pos, state)
        && !super::super::goggles::has_tooltip(host, state)
    {
        return None;
    }
    Some((pos, state))
}

/// `ValueSettingsClient.render` for the value box under the crosshair (`ScrollValueRenderer`
/// and `showHoverTip`): its label and "Click and hold to edit", centred over the hotbar, fading
/// in over five ticks once looked at for six.
pub(super) fn value_tip(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    let now = host
        .level(host.dimension())
        .and_then(|l| l.game_time(host))
        .unwrap_or(0);
    // A clipboard in hand tells its actions instead (`ClipboardValueSettingsHandler.clientTick`
    // shows its tip after the box's); a factory gauge's panel shows its own label, stock and tips
    // (`FactoryPanelBehaviour`); another value box its title in Create's yellow, the rest white.
    let tinted = |pos: [i32; 3], tip: Vec<String>| {
        let lines = tip
            .into_iter()
            .enumerate()
            .map(|(i, t)| (t, if i == 0 { 0xFB_DC7D } else { 0xFF_FFFF }))
            .collect::<Vec<(String, u32)>>();
        (pos, lines)
    };
    let hovered = if let Some((pos, tip)) =
        super::super::redstone::clipboard_values::hover_tip(host)
    {
        Some(tinted(pos, tip))
    } else {
        match crate::glue::stock::gauge_client::hover_lines(host) {
            Some(lines) => match host.crosshair_target() {
                Some(CrosshairTarget::Block { pos, .. }) => Some(([pos.x, pos.y, pos.z], lines)),
                _ => None,
            },
            None => board::hovered_box(host)
                .or_else(|| edge_tip(host))
                .map(|(pos, tip)| tinted(pos, tip)),
        }
    };
    let Some((pos, lines)) = hovered else {
        TIP.set(None);
        return;
    };
    let since = match TIP.get() {
        Some((at, t)) if at == pos => t,
        _ => {
            TIP.set(Some((pos, now)));
            now
        }
    };
    // `hoverWarmup`: six ticks before it shows, then five to fade in.
    let shown = now - since - 6;
    if shown < 0 {
        return;
    }
    let alpha = ((shown as f32 + 1.0) / 5.0).min(1.0);
    let a = ((alpha * 255.0) as u32).max(5) << 24;
    let [width, height] = draw.size();
    let mut y = height - 75.0 - lines.len() as f32 * 12.0;
    for (text, rgb) in &lines {
        let w = draw.text_width(text);
        draw.text(text, [(width / 2.0 - w / 2.0).floor(), y], a | rgb, true);
        y += 12.0;
    }
}

/// The tip of a crafter's edge (`EdgeInteractionRenderer.tick`).
fn edge_tip(host: &dyn ClientHost) -> Option<([i32; 3], Vec<String>)> {
    let edge = crate::glue::processing::edge_looked_at(host)?;
    let click = if edge.joined {
        "click_to_separate"
    } else {
        "click_to_merge"
    };
    let line = |key| translated(host, &format!("create.logistics.crafter.{key}"));
    Some((edge.pos, vec![line("connected"), line(click)]))
}

std::thread_local! {
    /// The value box looked at, and since when (game time).
    static TIP: std::cell::Cell<Option<([i32; 3], i64)>> = const { std::cell::Cell::new(None) };
}

/// Vanilla's colours for a tooltip's box, the background at three quarters of its alpha
/// (`COLOR_VANILLA_BACKGROUND`, `COLOR_VANILLA_BORDER`): it, the border's top and its bottom.
const OVERLAY_COLOURS: [u32; 3] = [0xB410_0010, 0x5050_00FF, 0x5028_007F];

/// The box behind a tooltip's text at `[x, y, w, h]` (`TooltipRenderUtil`), in `background` and
/// vanilla's border colours, all at `fade` of their alpha.
pub(crate) fn tooltip_box(draw: &mut dyn DrawContext, at: [f32; 4], background: u32, fade: f32) {
    let [_, top, bottom] = OVERLAY_COLOURS;
    coloured_box(draw, at, [background, top, bottom], fade);
}

fn coloured_box(draw: &mut dyn DrawContext, [x, y, w, h]: [f32; 4], colours: [u32; 3], fade: f32) {
    let alpha = |argb: u32| {
        let a = ((argb >> 24) as f32 * fade).round() as u32;
        (a << 24) | (argb & 0xFF_FFFF)
    };
    let [background, top, bottom] = colours.map(alpha);
    draw.fill([x - 3.0, y - 4.0, w + 6.0, 1.0], background);
    draw.fill([x - 3.0, y + h + 3.0, w + 6.0, 1.0], background);
    draw.fill([x - 3.0, y - 3.0, w + 6.0, h + 6.0], background);
    draw.fill([x - 4.0, y - 3.0, 1.0, h + 6.0], background);
    draw.fill([x + w + 3.0, y - 3.0, 1.0, h + 6.0], background);
    // The sides' borders fade from the top colour to the bottom one.
    draw.fill_gradient([x - 3.0, y - 2.0, 1.0, h + 4.0], top, bottom);
    draw.fill_gradient([x + w + 2.0, y - 2.0, 1.0, h + 4.0], top, bottom);
    draw.fill([x - 3.0, y - 3.0, w + 6.0, 1.0], top);
    draw.fill([x - 3.0, y + h + 2.0, w + 6.0, 1.0], bottom);
}

/// The overlay's box for text `w` wide and `h` high, `offset` from the middle of the screen, and where the text begins.
/// It is kept on screen, and slides in from 8 px further out while it fades in.
pub(in crate::glue) fn overlay_box(
    draw: &mut dyn DrawContext,
    offset: [f32; 2],
    [w, h]: [f32; 2],
    fade: f32,
) -> [f32; 2] {
    let [width, height] = draw.size();
    let choices = config::client();
    let slide = (1.0 - fade).powi(3) * (offset[0] + 0.5).signum() * 8.0;
    let pos_x = (width / 2.0 + offset[0]).min(width - w - 20.0).floor() + slide;
    let pos_y = (height / 2.0 + offset[1]).min(height - h - 20.0).floor();
    // RemovedGuiUtils.drawHoveringText at the point given: the box 12 right and 12 up of it.
    let (x, y) = (pos_x + 12.0, (pos_y - 12.0).max(4.0));
    let colours = match choices.custom_colors_overlay {
        true => [
            choices.custom_background_overlay as u32,
            choices.custom_border_top_overlay as u32,
            choices.custom_border_bot_overlay as u32,
        ],
        false => OVERLAY_COLOURS,
    };
    coloured_box(draw, [x, y, w, h], colours, fade);
    [x, y]
}

/// `GoggleOverlayRenderer` for kinetic and addon blocks: with goggles worn
/// (`GogglesItem.isWearingGoggles`), the block under the crosshair tells its stress
/// (`KineticBlockEntity.addToGoggleTooltip`: impact × speed; `GeneratingKineticBlockEntity`:
/// capacity × speed), what each subsystem adds (`Subsystem::goggle_tooltip`), and any addon
/// goggle tooltip (`IHaveGoggleInformation.addToGoggleTooltip`), in a tooltip right of the
/// crosshair; an overstressed network's warning shows with or without them. Addon hovering
/// tooltips (`IHaveHoveringInformation.addToTooltip`) show with or without goggles, and an addon
/// overlay icon (`IHaveCustomOverlayIcon.getIcon`) replaces the corner goggles item.
pub(super) fn goggle_overlay(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if crate::glue::overlay::hud_hidden_or_spectating(host) {
        return;
    }
    let Some((pos, lines, icon)) = collect_overlay(host, &|s| draw.text_width(s)) else {
        HOVER.set(None);
        return;
    };
    // `hoverTicks`: how long this block has been looked at, for the fade in.
    let now = host
        .level(host.dimension())
        .and_then(|l| l.game_time(host))
        .unwrap_or(0);
    let since = match HOVER.get() {
        Some((at, start)) if at == pos => start,
        _ => {
            HOVER.set(Some((pos, now)));
            now
        }
    };
    let fade = ((now - since) as f32 / 24.0).clamp(0.0, 1.0);
    let line_width = |draw: &dyn DrawContext, l: &OverlayLine| -> f32 {
        match l {
            OverlayLine::Runs(runs) => runs.iter().map(|(t, _)| draw.text_width(t)).sum(),
            OverlayLine::Text(text) => draw.text_width_styled(text),
        }
    };
    let w = lines
        .iter()
        .map(|l| line_width(draw, l))
        .fold(0.0f32, f32::max)
        .ceil();
    // The title line, then a gap of two, then ten a line.
    let h = 8.0
        + if lines.len() > 1 {
            2.0 + (lines.len() - 1) as f32 * 10.0
        } else {
            0.0
        };
    let choices = config::client();
    let offset = [choices.overlay_offset_x, choices.overlay_offset_y].map(|v| v as f32);
    let [x, y] = overlay_box(draw, offset, [w, h], fade);
    // The block's custom icon or Create's goggles over the box's corner (z 450 over the tooltip's
    // 400).
    if let Some(icon) = icon.or_else(|| items::key(Item::Goggles)) {
        draw.item(icon, [x - 2.0, y - 4.0], 16.0);
    }
    let text_alpha = ((255.0 * fade) as u32).max(5) << 24;
    for (i, line) in lines.iter().enumerate() {
        let ty = y + i as f32 * 10.0 + if i > 0 { 2.0 } else { 0.0 };
        match line {
            OverlayLine::Runs(runs) => {
                let mut dx = 0.0;
                for (text, rgb) in runs {
                    draw.text(text, [x + dx, ty], text_alpha | rgb, true);
                    dx += draw.text_width(text);
                }
            }
            OverlayLine::Text(text) => {
                let _ = draw.draw_gui(&mut |canvas| {
                    canvas.text(text, [x, ty], text_alpha | 0xFF_FFFF, true)?;
                    Ok(())
                });
            }
        }
    }
}

type Overlay = ([i32; 3], Vec<OverlayLine>, Option<crate::platform::ItemKey>);

fn collect_overlay(host: &dyn ClientHost, text_width: &dyn Fn(&str) -> f32) -> Option<Overlay> {
    // `TrainRelocator.addToTooltip`, after a block's own lines.
    let train = hover::told_train()
        .map(|t| hover::lines(host, &t.always, &|s| cut_hint(text_width, s)))
        .filter(|l| !l.is_empty());
    let block = block_overlay(host, text_width);
    let Some(train) = train else {
        return block;
    };
    let (pos, mut lines, icon) = block.unwrap_or(([i32::MIN; 3], Vec::new(), None));
    lines.extend(train.into_iter().map(OverlayLine::Runs));
    Some((pos, lines, icon))
}

/// `IProxyHoveringInformation.getInformationSource`: a large water wheel's frame tells what the
/// wheel does.
fn proxied(
    host: &dyn ClientHost,
    pos: [i32; 3],
    state: crate::platform::BlockState,
) -> ([i32; 3], crate::platform::BlockState) {
    use create_engine::waterwheel::{frame_holds, master};
    let Some((create_engine::Block::WaterWheelStructure, info)) =
        super::super::client_state(host, state)
    else {
        return (pos, state);
    };
    let level = host.level(host.dimension());
    let state_at = |p| level.and_then(|l| l.block_state(host, p));
    let info_at = |p| super::super::client_state(host, state_at(p)?);
    info.facing
        .filter(|f| frame_holds(pos, *f, false, &info_at))
        .and_then(|f| master(pos, f, &info_at))
        .and_then(|(p, ..)| Some((p, state_at(p)?)))
        .unwrap_or((pos, state))
}

fn block_overlay(host: &dyn ClientHost, text_width: &dyn Fn(&str) -> f32) -> Option<Overlay> {
    let player = host.local_player()?;
    let (pos, state) = aimed(host)?;
    let (pos, state) = proxied(host, pos, state);
    // A value box looked at (its outline highlighted, not passive) hides the overlay.
    if board::hovered_box(host).is_some() || !frames(host).is_empty() {
        return None;
    }
    let goggles = super::super::goggles::is_wearing_goggles(host, player);
    let kinetic = super::super::client_table(host, |t| {
        let (block, info) = t.get(block_at(host, pos))?;
        // A powered shaft tells nothing itself; its engine does (`addToEngineTooltip`).
        if block == create_engine::Block::PoweredShaft {
            return Some((Some(block), 0.0, 0.0, true));
        }
        let stress = &config::told().stress;
        let part = create_engine::parts::parts_with(block, info, &Default::default(), stress)
            // `calculateStressApplied` of a pump that turns by itself: none.
            .filter(|_| !super::super::own_speed::is_registered(host, state));
        Some(part.map_or((Some(block), 0.0, 0.0, false), |p| {
            (Some(block), p.impact, p.capacity, true)
        }))
    })
    .flatten()
    .or_else(|| {
        // Another mod's registered part: what it says it is.
        let level = host.level(host.dimension())?;
        let p = super::super::addon_parts::client_part(host, level, pos)?;
        Some((None, p.impact, p.capacity, true))
    });
    let addon_tooltip = if goggles {
        super::super::goggles::tooltip_of(host, state)
    } else {
        None
    };
    let addon_hovering = super::super::goggles::hovering_tooltip_of(host, state);
    if kinetic.is_none() && addon_tooltip.is_none() && addon_hovering.is_none() {
        return None;
    }
    let addon_icon = super::super::goggles::overlay_icon_of(host, state);
    let has_addon = addon_tooltip.is_some() || addon_hovering.is_some() || addon_icon.is_some();
    let addon_level = host.level(host.dimension());
    let state_text = if has_addon {
        host.block_state_string(state).unwrap_or_default()
    } else {
        String::new()
    };
    let (block_id, properties) = super::super::states::split(&state_text);
    let addon_data = if has_addon {
        addon_level
            .and_then(|level| host.block_entity(level, pos))
            .and_then(|data| data.data(host))
            .unwrap_or_default()
    } else {
        crate::platform::Compound::new()
    };
    let addon_query = if has_addon {
        addon_level.map(|level| {
            crate::api::goggles::TooltipQuery::new(
                host,
                level,
                pos,
                state,
                &properties,
                &addon_data,
                super::super::items::sneaking(host, player),
            )
        })
    } else {
        None
    };
    let rules = config::told();
    // `getTheoreticalSpeed`: what the network turns it at, overstressed or not.
    let (speed, overstressed) = if kinetic.is_some_and(|(.., turns)| turns) {
        host.level(host.dimension()).map_or((0.0, false), |l| {
            super::super::kinetics::shown_theory(host, l, pos)
        })
    } else {
        (0.0, false)
    };
    // Create's tooltip: a header, then each stat indented by four spaces and its value by one
    // more; a line may change colour along the way.
    let mut lines: Vec<OverlayLine> = Vec::new();
    let told = kinetic
        .and_then(|(block, ..)| block)
        .and_then(|_| hover::told(create_engine::hover::Target::Block(pos)))
        .unwrap_or_default();
    let shown = |entries: &[create_engine::hover::Entry]| {
        hover::lines(host, entries, &|s| cut_hint(text_width, s))
            .into_iter()
            .map(OverlayLine::Runs)
    };
    if let Some((block, impact, capacity, _)) = kinetic
        && goggles
    {
        // `DeployerBlockEntity.addToGoggleTooltip`: its own header, a blank line, its stress.
        let deployer = block == Some(create_engine::Block::Deployer);
        if deployer {
            lines.extend(shown(&told.goggles));
        }
        if impact != 0.0 && !rules.disable_stress {
            lines.push(OverlayLine::Runs(if deployer {
                Vec::new()
            } else {
                let title = translated(host, "create.gui.goggles.kinetic_stats");
                vec![(format!("    {title}"), 0xFFFFFF)]
            }));
            let stats = gauge::stress_impact(impact * speed.abs(), &Shown(host));
            lines.extend(stats.into_iter().map(OverlayLine::Runs));
        }
        if capacity != 0.0 && !rules.disable_stress {
            // `GeneratingKineticBlockEntity.addToGoggleTooltip`: the capacity at the speed it
            // generates (`stressBase *= generated / speed`), none while its network is still.
            let generated = host
                .level(host.dimension())
                .and_then(|l| host.block_entity(l, pos))
                .and_then(|e| e.data(host))
                .and_then(|d| super::super::sources::generated_of(&d))
                .unwrap_or(speed);
            let total = if speed == 0.0 {
                0.0
            } else {
                capacity * generated.abs()
            };
            let stats = gauge::generator_stats(total, &Shown(host));
            lines.extend(stats.into_iter().map(OverlayLine::Runs));
        }
        if let Some(block) = block {
            let mut sub_lines = Vec::new();
            for s in super::super::SUBSYSTEMS {
                s.goggle_tooltip(host, pos, block, &mut sub_lines);
            }
            lines.extend(sub_lines.into_iter().map(OverlayLine::Runs));
            if !deployer {
                lines.extend(shown(&told.goggles));
            }
        }
    }
    if let (Some(callback), Some(query)) = (addon_tooltip, addon_query.as_ref()) {
        let added = super::super::goggles::lines(
            super::super::addon_calls::Role::GoggleTooltip,
            block_id,
            callback,
            query,
        );
        lines.extend(added.into_iter().map(|t| OverlayLine::Text(Box::new(t))));
    }
    if let Some((block, ..)) = kinetic {
        // `KineticBlockEntity.addToTooltip` (shown with or without goggles): an overstressed
        // network's warning, after a blank line.
        let before = lines.len();
        if overstressed && config::client().enable_overstressed_tooltip {
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            let title = translated(host, "create.gui.stressometer.overstressed");
            lines.push(OverlayLine::Runs(vec![(format!("    {title}"), 0xFFAA00)]));
            lines.extend(
                cut_hint(
                    text_width,
                    &translated(host, "create.gui.contraptions.network_overstressed"),
                )
                .into_iter()
                .map(OverlayLine::Runs),
            );
        } else if let Some(required) = host
            .level(host.dimension())
            .and_then(|l| super::super::addon_parts::minimum_speed(host, l, pos, block, &rules))
        {
            // `notFastEnough`: turning (`getSpeed`), but slower than its speed level asks.
            let turning = host.level(host.dimension()).map_or(0.0, |l| {
                super::super::kinetics::shown_speeds(host, l, pos)[0]
            });
            if turning != 0.0 && turning.abs() < required {
                if !lines.is_empty() {
                    lines.push(OverlayLine::Runs(Vec::new()));
                }
                let title = translated(host, "create.tooltip.speedRequirement");
                lines.push(OverlayLine::Runs(vec![(format!("    {title}"), 0xFFAA00)]));
                let id = host.block_state_string(state).unwrap_or_default();
                let name = block_name(host, super::super::states::split(&id).0);
                lines.extend(
                    cut_hint(
                        text_width,
                        &translated(host, "create.gui.contraptions.not_fast_enough")
                            .replace("%1$s", &name),
                    )
                    .into_iter()
                    .map(OverlayLine::Runs),
                );
            }
        }
        // The rest comes when neither warning does (`super.addToTooltip`).
        let warned = lines.len() > before;
        if let Some(block) = block
            && !warned
            && !told.always.is_empty()
            && !hover::hidden(host, block)
        {
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            lines.extend(shown(&told.always));
        }
        // `MechanicalBearingBlockEntity.addToTooltip`: a bearing that hasn't taken the structure
        // in front of it says how to.
        if !warned && block.is_some_and(|b| bearing_hint(host, pos, b)) {
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            let title = translated(host, "create.hint.empty_bearing.title");
            lines.push(OverlayLine::Runs(vec![(format!("    {title}"), 0xFFAA00)]));
            lines.extend(
                cut_hint(text_width, &translated(host, "create.hint.empty_bearing"))
                    .into_iter()
                    .map(OverlayLine::Runs),
            );
        }
    }
    if let (Some(callback), Some(query)) = (addon_hovering, addon_query.as_ref()) {
        let added = super::super::goggles::lines(
            super::super::addon_calls::Role::HoveringTooltip,
            block_id,
            callback,
            query,
        );
        if !added.is_empty() {
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            lines.extend(added.into_iter().map(|t| OverlayLine::Text(Box::new(t))));
        }
    }
    if let Some((block, ..)) = kinetic {
        // `IDisplayAssemblyExceptions.addExceptionToTooltip`: why its last assembly failed.
        if block.is_none_or(assembles)
            && let Some(text) = assembly_exception(host, pos)
        {
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            let title = translated(host, "create.gui.assembly.exception");
            lines.push(OverlayLine::Runs(vec![(format!("    {title}"), 0xFFAA00)]));
            for l in text.split('\n') {
                lines.extend(cut_hint(text_width, l).into_iter().map(OverlayLine::Runs));
            }
        }
        // With goggles, a piston's pole tells the length of the poles it is in.
        if goggles && block == Some(create_engine::Block::PistonExtensionPole) {
            let poles = pole_length(host, pos)?;
            if !lines.is_empty() {
                lines.push(OverlayLine::Runs(Vec::new()));
            }
            let label = translated(host, "create.gui.goggles.pole_length");
            lines.push(OverlayLine::Runs(vec![(
                format!("    {label} {poles}"),
                0xFFFFFF,
            )]));
        }
    }
    if lines.is_empty() {
        return None;
    }
    let icon = match (addon_icon, addon_query.as_ref()) {
        (Some(callback), Some(query)) => super::super::goggles::icon(block_id, callback, query),
        _ => None,
    };
    Some((pos, lines, icon))
}

/// The data of the block entity at `pos` on this client.
fn data_at(host: &dyn ClientHost, pos: [i32; 3]) -> Option<crate::platform::Compound> {
    let level = host.level(host.dimension())?;
    host.block_entity(level, pos)?.data(host)
}

/// Whether the bearing at `pos` hints at taking its structure (`addToTooltip`): not while the
/// player sneaks, a mechanical bearing only while it turns, not while running, and only with a
/// block in front of it that placing would not replace.
fn bearing_hint(host: &dyn ClientHost, pos: [i32; 3], block: create_engine::Block) -> bool {
    use create_engine::Block as B;
    if !matches!(block, B::MechanicalBearing | B::WindmillBearing) {
        return false;
    }
    let sneaking = host
        .local_player()
        .is_some_and(|p| items::sneaking(host, p));
    if sneaking {
        return false;
    }
    let Some(data) = data_at(host, pos) else {
        return false;
    };
    let speed = match data.get(&super::super::kinetics::SPEEDS.into()) {
        Some(crate::platform::Tag::List(l)) => match l.first() {
            Some(crate::platform::Tag::Float(bits)) => {
                crate::glue::finite_f32(f32::from_bits(*bits))
            }
            _ => 0.0,
        },
        _ => 0.0,
    };
    if block == B::MechanicalBearing && speed == 0.0 {
        return false;
    }
    let running = matches!(
        super::super::kinetics::synced(&data, super::super::contraptions::draw_key()),
        Some(crate::platform::Tag::Compound(_))
    );
    if running {
        return false;
    }
    let Some(facing) = super::super::client_table(host, |t| {
        t.get(block_at(host, pos)).and_then(|(_, i)| i.facing)
    })
    .flatten() else {
        return false;
    };
    let o = facing.offset();
    let front = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
    let Some(level) = host.level(host.dimension()) else {
        return false;
    };
    level
        .block_state(host, front)
        .and_then(|s| crate::platform::HostBlockStates::block_states(host).replaceable(s))
        == Some(false)
}

/// `GoggleOverlayRenderer`'s piston poles: the poles in line with the one at `pos` (on its
/// axis), when a mechanical piston is at either end; None without one.
fn pole_length(host: &dyn ClientHost, pos: [i32; 3]) -> Option<u32> {
    use create_engine::Block as B;
    let at = |p: [i32; 3]| {
        super::super::client_table(host, |t| {
            t.get(block_at(host, p)).map(|(b, i)| (b, i.facing))
        })
        .flatten()
    };
    let axis = at(pos)?.1?.axis();
    let mut poles = 1;
    let mut piston = false;
    for d in create_engine::kinetics::Dir::ALL
        .into_iter()
        .filter(|d| d.axis() == axis)
    {
        let o = d.offset();
        let mut n = 1;
        loop {
            let p = [0, 1, 2].map(|i| pos[i] + o[i] * n);
            match at(p) {
                Some((B::PistonExtensionPole, Some(f))) if f.axis() == axis => n += 1,
                found => {
                    piston |= matches!(
                        found,
                        Some((B::MechanicalPiston | B::StickyMechanicalPiston, _))
                    );
                    break;
                }
            }
        }
        poles += n as u32 - 1;
    }
    piston.then_some(poles)
}

/// Whether `block` takes up a structure and tells why it could not
/// (`IDisplayAssemblyExceptions`).
fn assembles(block: create_engine::Block) -> bool {
    use create_engine::Block as B;
    matches!(
        block,
        B::MechanicalBearing
            | B::WindmillBearing
            | B::ClockworkBearing
            | B::GantryCarriage
            | B::CartAssembler
            | B::MechanicalPiston
            | B::StickyMechanicalPiston
            | B::RopePulley
            | B::ElevatorPulley
    )
}

/// The name of block id `block` in the client's language, else the id.
pub(crate) fn block_name(host: &dyn ClientHost, block: &str) -> String {
    block
        .split_once(':')
        .and_then(|(ns, path)| host.translate(&format!("block.{ns}.{path}")))
        .unwrap_or_else(|| block.to_owned())
}

/// The message of the last assembly the block at `pos` failed (`AssemblyException`), its
/// arguments filled in (an unmovable block's name in the client's language).
fn assembly_exception(host: &dyn ClientHost, pos: [i32; 3]) -> Option<String> {
    use crate::platform::Tag;
    let data = data_at(host, pos)?;
    let Some(Tag::Compound(c)) =
        super::super::kinetics::synced(&data, super::super::contraptions::LAST_EXCEPTION)
    else {
        return None;
    };
    let text = |k: &str| match c.get(&k.into()) {
        Some(Tag::String(s)) => Some(s.to_string_lossy()),
        _ => None,
    };
    let key = text("Key")?;
    let mut args: Vec<String> = match c.get(&"Args".into()) {
        Some(Tag::List(l)) => l
            .iter()
            .filter_map(|t| match t {
                Tag::String(s) => Some(s.to_string_lossy()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if let Some(block) = text("Block") {
        args.push(block_name(host, &block));
    }
    let mut message = host.translate(&format!("create.gui.assembly.exception.{key}"))?;
    for (i, a) in args.iter().enumerate() {
        message = message.replace(&format!("%{}$s", i + 1), a);
    }
    Some(message)
}

std::thread_local! {
    /// The block the goggles' overlay shows, and the game time it was first shown.
    static HOVER: std::cell::Cell<Option<([i32; 3], i64)>> = const { std::cell::Cell::new(None) };
}

/// `TooltipHelper.cutTextComponent` with `GRAY_AND_WHITE`, as goggle lines: words wrapped at
/// 200 pixels, the parts between underscores white, the rest grey.
fn cut_hint(text_width: &dyn Fn(&str) -> f32, text: &str) -> Vec<Vec<(String, u32)>> {
    const MAX_WIDTH_PER_LINE: f32 = 200.0;
    let mut lines: Vec<String> = Vec::new();
    let (mut line, mut width) = (String::new(), 0.0);
    for word in text.split_inclusive(' ') {
        let w = text_width(&word.replace('_', ""));
        if width + w > MAX_WIDTH_PER_LINE {
            if width > 0.0 {
                lines.push(std::mem::take(&mut line));
                width = 0.0;
            } else {
                lines.push(word.to_owned());
                continue;
            }
        }
        line.push_str(word);
        width += w;
    }
    if width > 0.0 {
        lines.push(line);
    }
    let mut highlighted = false;
    lines
        .into_iter()
        .map(|l| {
            let mut out = vec![("    ".to_owned(), 0xAAAAAA)];
            for part in l.split('_') {
                out.push((
                    part.to_owned(),
                    if highlighted { 0xFFFFFF } else { 0xAAAAAA },
                ));
                highlighted = !highlighted;
            }
            highlighted = !highlighted;
            out
        })
        .collect()
}

/// `ValueBox.render` of the highlighted box (`passive(false)`), the white lines: the hovered
/// gauge panel's outline, or the frame round the box where the icon atlas has no world pipeline
/// (`value_box_outline` draws the frame with it).
pub(super) fn prepare_render_buffers(
    host: &dyn ClientHost,
    event: &mut crate::platform::PrepareRenderBuffersEvent<'_>,
) {
    use crate::platform::{WorldDepth, WorldLine};
    let mut panel = Vec::new();
    if crate::glue::stock::gauge_client::hover_outline(host, &mut panel) {
        crate::glue::subsystem::prepare_lines(event, &panel);
        return;
    }
    if crate::glue::pipelines::resolve(host, crate::glue::pipelines::Textured::Icons).is_some() {
        return;
    }
    let lines: Vec<WorldLine> = frames(host)
        .iter()
        .flat_map(|(f, _)| {
            let corner = |i: usize| {
                let (x, y) = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)][i % 4];
                f.world([x, y, -0.004])
            };
            [0, 1, 2, 3].map(|i| {
                WorldLine::new(
                    corner(i),
                    corner(i + 1),
                    0xFFFF_FFFF,
                    2.0,
                    WorldDepth::Tested,
                )
            })
        })
        .collect();
    crate::glue::subsystem::prepare_lines(event, &lines);
}

/// The value boxes looked at that are not passive, and their frames' icons: a scroll value's
/// (`wideOutline`), a filter slot's (`ItemValueBox.getOutline`), and a link's frequency slot's.
fn frames(host: &dyn ClientHost) -> Vec<(BoxFrame, [f32; 2])> {
    let mut out = Vec::new();
    if let Some(slot) = super::board::hovered_slot(host)
        && let Some(f) = BoxFrame::of(host, slot.pos, slot.side, slot.at, slot.scale)
    {
        out.push((f.turned(slot.turn), VALUE_BOX_HOVER_6PX));
    }
    if let Some(e) = crate::glue::processing::edge_looked_at(host)
        && let Some(f) = BoxFrame::of(host, e.pos, e.face, e.slot, 0.5)
    {
        out.push((f, VALUE_BOX_HOVER_6PX));
    }
    let icon = |filled| {
        if filled {
            VALUE_BOX_HOVER_6PX
        } else {
            VALUE_BOX_HOVER_4PX
        }
    };
    if let Some(l) = super::filter_slots::looked_at(host) {
        out.push((BoxFrame::posed(l.pos, &l.pose), icon(l.filled)));
    }
    if let Some(l) = crate::glue::redstone::client::looked_at(host) {
        out.push((BoxFrame::posed(l.pos, &l.pose), icon(l.filled)));
    }
    out
}

/// `ValueBox.render` of the box looked at (`passive(false)`): the frame round it, and an option
/// box's icon (`IconValueBox.renderContents`). A number is its block entity's to draw
/// (`value_text`).
pub(super) fn value_box_outline(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    if crate::glue::stock::gauge_client::hover_outline(host, &mut Vec::new()) {
        return;
    }
    let icons = crate::glue::pipelines::resolve(host, crate::glue::pipelines::Textured::Icons);
    let mut quads = Vec::new();
    if icons.is_some() {
        for (f, icon) in frames(host) {
            // `scale(-2.01, -2.01, 2.01)`, `translate(-8 / 16, -8 / 16, -0.5 / 16)`.
            let at = |x: f64, y: f64| f.world([-2.01 * (x - 0.5), -2.01 * (y - 0.5), -2.01 / 32.0]);
            quads.push(icon_quad(at, icon));
        }
    }
    // The option's icon on the box of the face looked at (`ScrollValueRenderer` draws the box
    // of the face looked at, hovered or not).
    if let Some(icons) = icons
        && let Some(crate::platform::CrosshairTarget::Block { pos, hit, .. }) =
            host.crosshair_target()
        && let Some(side) = Dir::from_offset(hit.face)
    {
        let pos = [pos.x, pos.y, pos.z];
        let block = super::super::client_table(host, |t| {
            t.get(super::board::block_at(host, pos)).map(|(b, _)| b)
        })
        .flatten();
        let cells = block.map_or(&[][..], super::values::option_icons);
        let cell = super::board::seen(host, pos).and_then(|v| cells.get(usize::try_from(v).ok()?));
        // Read before borrowing the table: `client_active` borrows it itself.
        let active = super::values::client_active(host, pos);
        let slot = super::super::client_table(host, |t| {
            super::values::value_box_slot(
                t,
                |p| super::board::block_at(host, p),
                crate::glue::logistics::client::ejector_charged,
                pos,
                side,
                active,
            )
        })
        .flatten();
        if let (Some(cell), Some(slot)) = (cell, slot)
            && let Some(f) = BoxFrame::of(host, pos, side, slot, 0.5)
        {
            quads.push(option_quad(&f, *cell));
        }
        if !quads.is_empty() {
            let _ = event.draw.pipeline_quads(icons, &quads);
        }
    } else if let Some(icons) = icons
        && !quads.is_empty()
    {
        let _ = event.draw.pipeline_quads(icons, &quads);
    }
}

/// `IconValueBox.renderContents`: an option's icon on its value box.
fn option_quad(f: &BoxFrame, cell: [f32; 2]) -> crate::platform::PipelineQuad {
    // `fontScale` (-1/64), then `scale(32)`, `translate(-0.5, -0.5, 5 / 32)`.
    let s = -1.0 / 64.0 * 32.0;
    let at = |x: f64, y: f64| f.world([s * (x - 0.5), s * (y - 0.5), s * 5.0 / 32.0]);
    icon_quad(at, cell)
}

/// Draws the icon at `cell` as the option picked in an addon block's value box.
pub(super) fn option_icon(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
    frame: &BoxFrame,
    cell: [f32; 2],
) {
    if let Some(icons) =
        crate::glue::pipelines::resolve(host, crate::glue::pipelines::Textured::Icons)
    {
        let _ = event
            .draw
            .pipeline_quads(icons, &[option_quad(frame, cell)]);
    }
}

/// `AllIcons.VALUE_BOX_HOVER_6PX`'s and `VALUE_BOX_HOVER_4PX`'s cells in the icon atlas.
const VALUE_BOX_HOVER_6PX: [f32; 2] = [32.0, 128.0];
const VALUE_BOX_HOVER_4PX: [f32; 2] = [48.0, 128.0];

/// `AllIcons.render`: the icon at `cell` on the unit square `at` maps, white, full bright.
fn icon_quad(at: impl Fn(f64, f64) -> [f64; 3], cell: [f32; 2]) -> crate::platform::PipelineQuad {
    let (u0, v0) = (cell[0] / 256.0, cell[1] / 256.0);
    let (u1, v1) = ((cell[0] + 16.0) / 256.0, (cell[1] + 16.0) / 256.0);
    crate::platform::PipelineQuad::new(
        [at(0.0, 0.0), at(0.0, 1.0), at(1.0, 1.0), at(1.0, 0.0)],
        [[u0, v0], [u0, v1], [u1, v1], [u1, v0]],
        0xFFFF_FFFF,
    )
}

/// A value box's frame (`ValueBoxTransform.transform`): the box's centre, turned `yaw` about y,
/// `pitch` about x and then `roll` about z, at the transform's scale (Create's boxes use 0.5).
pub(super) struct BoxFrame {
    centre: [f64; 3],
    yaw: f64,
    pitch: f64,
    roll: f64,
    scale: f64,
}

impl BoxFrame {
    fn posed(pos: [i32; 3], pose: &create_engine::filter_box::Pose) -> BoxFrame {
        let [yaw, pitch, roll] = pose.turn.map(f64::from);
        BoxFrame {
            centre: [0, 1, 2].map(|i| f64::from(pos[i]) + f64::from(pose.at[i])),
            yaw,
            pitch,
            roll,
            scale: f64::from(pose.scale),
        }
    }

    pub(super) fn of(
        host: &dyn ClientHost,
        pos: [i32; 3],
        side: Dir,
        slot: [f64; 3],
        scale: f32,
    ) -> Option<BoxFrame> {
        let mut diode = false;
        let mut facing = None;
        if let Some((block, info)) = super::super::client_table(host, |t| {
            t.get(super::board::block_at(host, pos))
                .map(|(b, i)| (b, i.facing))
        })
        .flatten()
        {
            diode = matches!(
                block,
                create_engine::Block::PulseRepeater
                    | create_engine::Block::PulseExtender
                    | create_engine::Block::PulseTimer
            );
            facing = info;
        }
        let horizontal = |d: Dir| -> f64 {
            match d {
                Dir::South => 0.0,
                Dir::East => 90.0,
                Dir::North => 180.0,
                Dir::West => 270.0,
                Dir::Up | Dir::Down => 0.0,
            }
        };
        let (yaw, pitch) = if diode {
            (horizontal(facing.unwrap_or(Dir::North)), 90.0)
        } else {
            let pitch = match side {
                Dir::Up => 90.0,
                Dir::Down => 270.0,
                _ => 0.0,
            };
            (horizontal(side), pitch)
        };
        Some(BoxFrame {
            centre: [0, 1, 2].map(|i| f64::from(pos[i]) + slot[i]),
            yaw: yaw + 180.0,
            pitch,
            roll: 0.0,
            scale: f64::from(scale),
        })
    }

    /// The frame turned `degrees` more about the vertical axis.
    pub(super) fn turned(mut self, degrees: f32) -> BoxFrame {
        self.yaw += f64::from(degrees);
        self
    }

    /// A point of the box's own space (before the transform's scale) in the world.
    pub(super) fn world(&self, local: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = local.map(|v| v * self.scale);
        let (sr, cr) = self.roll.to_radians().sin_cos();
        let (x, y) = (x * cr - y * sr, x * sr + y * cr);
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let (y1, z1) = (y * cp - z * sp, y * sp + z * cp);
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (x2, z2) = (x * cy + z1 * sy, -x * sy + z1 * cy);
        [
            self.centre[0] + x2,
            self.centre[1] + y1,
            self.centre[2] + z2,
        ]
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::api::goggles::{
        TooltipQuery, add_is_wearing_predicate, add_wearing_item, for_goggles,
        register_goggle_tooltip,
    };
    use crate::api::kinetics::{KineticPart, register_part};
    use crate::glue::interaction::board::tests::Drawn;
    use crate::glue::trains::test_server::{TestServer, game_kinds, isolated_assembly};
    use crate::platform::__private::game::BackendRefOf;
    use crate::platform::HudMode;
    use crate::platform::prelude::*;
    use crate::platform::{
        BackendRef, BlockEntityRef, BlockEntityTypeKey, BlockHit, BlockKey, BlockPos, BlockState,
        BlockStateError, BlockStateRange, Compound, EntityRef, EquipmentSlot, FluidKey, Hand,
        Identifier, ItemKey, ItemStack, ItemStackView, LevelRef, LivingRef, PlayerRef, Tag, Text,
    };
    use std::cell::Cell;

    pub(in crate::glue) struct TestClient {
        pub(in crate::glue) server: TestServer,
        pub(in crate::glue) player: PlayerRef,
        pub(in crate::glue) head: Option<ItemStack>,
        pub(in crate::glue) main_hand: Option<ItemStack>,
        pub(in crate::glue) target: Option<CrosshairTarget>,
    }

    crate::platform::__mod_api_impl_host_areas!(
        TestClient,
        except(
            block_entities,
            block_states,
            config,
            entities,
            items,
            living,
            players,
            tags,
            text
        )
    );
    crate::platform::__mod_api_impl_client_host_areas!(
        TestClient,
        except(client_input, client_view, config, menus, services)
    );
    crate::platform::__mod_api_impl_backend_areas!(
        TestClient,
        except(
            block_entities,
            block_states,
            entity_position,
            entity_sight,
            entity_stance,
            keys,
            level_blocks,
            level_time,
            living,
            player_modes,
            player_world
        )
    );

    impl crate::platform::Host for TestClient {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl crate::platform::Backend for TestClient {}
    impl ClientHost for TestClient {}
    impl TextHost for TestClient {
        fn text_string(&self, text: &crate::platform::Text) -> String {
            self.server.text_string(text)
        }
    }
    impl ClientInputClientHost for TestClient {
        fn modifiers(&self) -> crate::platform::ClientModifiers {
            crate::platform::ClientModifiers::default()
        }
        fn vanilla_key_mapping(
            &self,
            _: &str,
        ) -> Result<crate::platform::VanillaKeyMappingRef, crate::platform::MappingError> {
            Err(crate::platform::MappingError::Unavailable)
        }
    }
    impl PlayersHost for TestClient {
        fn player(&self, uuid: u128) -> Option<PlayerRef> {
            PlayersHost::player(&self.server, uuid)
        }
    }
    impl ConfigHost for TestClient {
        fn dimension(&self) -> &'static str {
            "minecraft:overworld"
        }
    }
    impl ServicesClientHost for TestClient {
        fn client_session(&self) -> &dyn crate::platform::ClientSession {
            &English
        }
    }
    struct English;
    impl crate::platform::ClientSession for English {
        fn client_language(&self) -> Option<std::sync::Arc<str>> {
            Some("en_us".into())
        }
    }
    impl ConfigClientHost for TestClient {
        fn translate(&self, key: &str) -> Option<String> {
            if let Some(name) = key.strip_prefix("setprobe.lang.") {
                return Some(name.to_uppercase());
            }
            if key == "create.gui.contraptions.not_fast_enough" {
                return Some("%1$s is slow".to_owned());
            }
            key.starts_with("create.gui.assembly.exception.")
                .then(|| key.to_owned())
        }
        fn set_setting(
            &mut self,
            _: crate::platform::SettingKey,
            _: crate::platform::SettingValue,
        ) -> Result<bool, crate::platform::SettingAccessError> {
            Err(crate::platform::SettingAccessError::Unavailable)
        }
        fn set_translations(&self, _: &str, _: Vec<(String, String)>) -> Option<usize> {
            None
        }
        fn clear_translations(&self) {}
    }
    impl EntitiesHost for TestClient {
        fn level(&self, dimension: &str) -> Option<LevelRef> {
            self.server.level(dimension)
        }
    }
    impl BlockStatesHost for TestClient {
        fn fluid_key(&self, id: &str) -> Option<FluidKey> {
            BlockStatesHost::fluid_key(&self.server, id)
        }
        fn item_crafting_remainder(&self, stack: &ItemStack) -> Option<ItemStack> {
            BlockStatesHost::item_crafting_remainder(&self.server, stack)
        }
        fn block_state_id(&self, name: &str) -> Option<BlockState> {
            BlockStatesHost::block_state_id(&self.server, name)
        }
        fn block_state_string(&self, state: BlockState) -> Option<String> {
            BlockStatesHost::block_state_string(&self.server, state)
        }
        fn block_state_default(&self, block: BlockKey) -> Option<BlockState> {
            BlockStatesHost::block_state_default(&self.server, block)
        }
        fn block_item(&self, block: BlockKey) -> Option<ItemKey> {
            BlockStatesHost::block_item(&self.server, block)
        }
        fn item_block(&self, item: ItemKey) -> Option<BlockKey> {
            BlockStatesHost::item_block(&self.server, item)
        }
    }
    impl TagsHost for TestClient {
        fn tags(&self) -> &dyn crate::platform::Tags {
            TagsHost::tags(&self.server)
        }
    }
    impl ItemsHost for TestClient {
        fn item_key(&self, id: &Identifier) -> Option<ItemKey> {
            ItemsHost::item_key(&self.server, id)
        }
        fn item_burn_time(&self, item: ItemKey) -> Option<i32> {
            ItemsHost::item_burn_time(&self.server, item)
        }
        fn max_stack_size(&self, item: ItemKey) -> Option<u32> {
            ItemsHost::max_stack_size(&self.server, item)
        }
    }
    impl BlockEntitiesHost for TestClient {
        fn block_entity(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockEntityRef> {
            BlockEntitiesHost::block_entity(&self.server, level, pos)
        }
    }
    impl PlayerWorldBackend for TestClient {
        fn player_level(&self, player: PlayerRef) -> Option<LevelRef> {
            self.server.player_level(player)
        }
    }
    impl LivingHost for TestClient {
        fn living(&self, entity: crate::platform::EntityRef) -> Option<LivingRef> {
            (entity == self.player.entity()).then(|| LivingRef::new(entity))
        }
    }
    impl KeysBackend for TestClient {
        fn block_key_id(&self, block: BlockKey) -> Option<&str> {
            KeysBackend::block_key_id(&self.server, block)
        }
        fn item_key_id(&self, key: ItemKey) -> Option<&str> {
            KeysBackend::item_key_id(&self.server, key)
        }
        fn block_entity_type_key_id(&self, key: BlockEntityTypeKey) -> Option<&str> {
            KeysBackend::block_entity_type_key_id(&self.server, key)
        }
    }
    impl BlockStatesBackend for TestClient {
        fn block_metadata_property(
            &self,
            state: BlockState,
            name: &str,
        ) -> Result<Option<&str>, BlockStateError> {
            BlockStatesBackend::block_metadata_property(&self.server, state, name)
        }
        fn block_metadata_name(&self, block: BlockKey) -> Result<&str, BlockStateError> {
            BlockStatesBackend::block_metadata_name(&self.server, block)
        }
        fn block_states_of(&self, block: BlockKey) -> Option<BlockStateRange> {
            BlockStatesBackend::block_states_of(&self.server, block)
        }
    }
    impl BlockEntitiesBackend for TestClient {
        fn block_entity_kind(&self, entity: BlockEntityRef) -> Option<BlockEntityTypeKey> {
            BlockEntitiesBackend::block_entity_kind(&self.server, entity)
        }
        fn block_entity_position(&self, entity: BlockEntityRef) -> Option<[i32; 3]> {
            BlockEntitiesBackend::block_entity_position(&self.server, entity)
        }
        fn block_entity_viewers(&self, entity: BlockEntityRef) -> Option<Vec<PlayerRef>> {
            BlockEntitiesBackend::block_entity_viewers(&self.server, entity)
        }
        fn block_entity_data(&self, entity: BlockEntityRef) -> Option<Compound> {
            BlockEntitiesBackend::block_entity_data(&self.server, entity)
        }
    }
    impl LevelBlocksBackend for TestClient {
        fn level_block(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockKey> {
            LevelBlocksBackend::level_block(&self.server, level, pos)
        }
        fn level_block_state(&self, level: LevelRef, pos: [i32; 3]) -> Option<BlockState> {
            LevelBlocksBackend::level_block_state(&self.server, level, pos)
        }
        fn level_block_property(&self, level: LevelRef, pos: [i32; 3], key: &str) -> Option<&str> {
            LevelBlocksBackend::level_block_property(&self.server, level, pos, key)
        }
    }
    impl LivingBackend for TestClient {
        fn living_attribute_value(&self, living: LivingRef, id: &str) -> Option<f64> {
            self.server.living_attribute_value(living, id)
        }
        fn living_equipment(
            &self,
            living: LivingRef,
            slot: EquipmentSlot,
            read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
        ) -> Option<()> {
            if living.entity() != self.player.entity() {
                return None;
            }
            if slot == EquipmentSlot::Head
                && let Some(stack) = &self.head
            {
                read(ItemStackView::from_stack(stack));
            }
            Some(())
        }
        fn living_hand_item(
            &self,
            living: LivingRef,
            hand: Hand,
            read: &mut dyn for<'a> FnMut(ItemStackView<'a>),
        ) -> Option<()> {
            if living.entity() != self.player.entity() {
                return None;
            }
            if hand == Hand::Main
                && let Some(stack) = &self.main_hand
            {
                read(ItemStackView::from_stack(stack));
            }
            Some(())
        }
    }
    impl EntityPositionBackend for TestClient {
        fn entity_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
            self.server.entity_position(entity)
        }

        fn entity_rotation(&self, entity: EntityRef) -> Option<[f32; 2]> {
            self.server.entity_rotation(entity)
        }
    }
    /// A client has no view vector of a player's.
    impl EntitySightBackend for TestClient {
        fn entity_eye_position(&self, entity: EntityRef) -> Option<[f64; 3]> {
            self.server.entity_eye_position(entity)
        }
    }
    impl EntityStanceBackend for TestClient {
        fn entity_spectator(&self, entity: EntityRef) -> Option<bool> {
            self.server.entity_spectator(entity)
        }

        fn entity_is_shift_key_down(&self, entity: EntityRef) -> Option<bool> {
            self.server.entity_is_shift_key_down(entity)
        }
    }
    impl LivingClientBackend for TestClient {}
    impl LevelTimeBackend for TestClient {
        fn level_game_time(&self, level: LevelRef) -> Option<i64> {
            self.server.level_game_time(level)
        }
    }
    impl PlayerModesBackend for TestClient {
        fn player_game_mode(&self, player: PlayerRef) -> Option<crate::platform::GameMode> {
            self.server.player_game_mode(player)
        }
        fn player_is_spectator(&self, player: PlayerRef) -> Option<bool> {
            self.server.player_is_spectator(player)
        }

        fn player_is_creative(&self, player: PlayerRef) -> Option<bool> {
            self.server.player_is_creative(player)
        }

        fn player_may_build(&self, player: PlayerRef) -> Option<bool> {
            self.server.player_may_build(player)
        }

        fn player_is_secondary_use_active(&self, player: PlayerRef) -> Option<bool> {
            self.server.player_is_secondary_use_active(player)
        }
    }
    thread_local! {
        static HUD: Cell<HudMode> = const { Cell::new(HudMode::AllVisible) };
    }
    impl MenusClientHost for TestClient {
        fn local_player(&self) -> Option<PlayerRef> {
            Some(self.player)
        }
    }
    impl ClientViewClientHost for TestClient {
        fn hud_mode(&self) -> HudMode {
            HUD.get()
        }
        fn camera_entity(&self) -> Option<EntityRef> {
            Some(self.player.entity())
        }
        fn crosshair_target(&self) -> Option<CrosshairTarget> {
            self.target
        }
        fn tick_rate(&self) -> Option<crate::platform::ClientTickRate> {
            None
        }
    }

    /// What the overlay shows `client`, a line each.
    pub(in crate::glue) fn overlay_text(client: &TestClient) -> Vec<String> {
        collect_overlay(client, &|s| s.len() as f32)
            .map(|(_, lines, _)| text_strings(&lines))
            .unwrap_or_default()
    }

    fn text_strings(lines: &[OverlayLine]) -> Vec<String> {
        lines
            .iter()
            .map(|l| match l {
                OverlayLine::Runs(runs) => runs.iter().map(|(s, _)| s.as_str()).collect(),
                OverlayLine::Text(t) => flatten_text(t),
            })
            .collect()
    }

    fn flatten_text(t: &Text) -> String {
        let mut out = match &t.content {
            crate::platform::text::TextContent::Literal(s) => s.clone(),
            crate::platform::text::TextContent::Translatable { key, fallback, .. } => {
                fallback.clone().unwrap_or_else(|| key.clone())
            }
            _ => String::new(),
        };
        for child in &t.children {
            out.push_str(&flatten_text(child));
        }
        out
    }

    fn capacitor_tip(q: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
        if q.property("enabled") == Some("false") {
            return false;
        }
        let charge = match q.data.get(&"Charge".into()) {
            Some(Tag::Int(v)) => *v,
            _ => 0,
        };
        lines.push(for_goggles(Text::literal("Capacitor Info:"), 0));
        lines.push(for_goggles(
            Text::literal(format!("Stored: {charge} FE")),
            1,
        ));
        if q.sneaking {
            lines.push(for_goggles(Text::literal("Sneaking detail"), 1));
        }
        true
    }

    fn motor_extra_tip(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
        lines.push(for_goggles(Text::literal("Extra Motor Line"), 0));
        true
    }

    fn holding_compass_wearing(q: &crate::api::goggles::WearingQuery<'_>) -> bool {
        q.host()
            .living(q.player().entity())
            .and_then(|l| {
                l.with_hand_item(q.host(), Hand::Main, |s| s.project())
                    .flatten()
            })
            .is_some_and(|s| s.item().id(q.host()) == Some("minecraft:compass"))
    }

    /// Whether anything stands beside the crosshair.
    pub(in crate::glue) fn tells(client: &TestClient) -> bool {
        collect_overlay(client, &|s| s.len() as f32).is_some()
    }

    pub(in crate::glue) fn block_target(
        pos: [i32; 3],
        state: crate::platform::BlockState,
    ) -> CrosshairTarget {
        CrosshairTarget::Block {
            pos: BlockPos {
                x: pos[0],
                y: pos[1],
                z: pos[2],
            },
            state,
            hit: BlockHit::new(
                [
                    f64::from(pos[0]) + 0.5,
                    f64::from(pos[1]) + 1.0,
                    f64::from(pos[2]) + 0.5,
                ],
                [0, 1, 0],
                false,
            ),
        }
    }

    #[test]
    fn addon_goggle_tooltip_renders_on_plain_addon_block_and_respects_predicates() {
        isolated_assembly(
            "glue::interaction::hud::tests::addon_goggle_tooltip_renders_on_plain_addon_block_and_respects_predicates",
            || {
                const ON: &str = "mymod:capacitor[enabled=true]";
                const OFF: &str = "mymod:capacitor[enabled=false]";
                let (mut server, _) = TestServer::with_extra_states_and_items(
                    &[(ON, 0), (OFF, 1)],
                    &["mymod:brass_goggles", "minecraft:compass"],
                    |r| {
                        r.block_key("mymod:capacitor");
                        game_kinds(r, &["mymod:capacitor"]);
                        add_wearing_item("mymod:brass_goggles").unwrap();
                        add_is_wearing_predicate(holding_compass_wearing);
                        register_goggle_tooltip("mymod:capacitor", capacitor_tip).unwrap();
                    },
                );
                let pos = [1, 64, 1];
                server.game_entity(
                    pos,
                    ON,
                    "mymod:capacitor",
                    Compound::from([("Charge".into(), Tag::Int(420))]),
                );
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let on_state = server.state(ON);
                let off_state = server.state(OFF);
                let brass_goggles = ItemStack::of(
                    server
                        .item_key(&Identifier::parse("mymod:brass_goggles").unwrap())
                        .unwrap(),
                );
                let compass = ItemStack::of(
                    server
                        .item_key(&Identifier::parse("minecraft:compass").unwrap())
                        .unwrap(),
                );

                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, on_state)),
                };

                // Without goggles: no lines.
                assert!(collect_overlay(&client, &|s| s.len() as f32).is_none());

                // Wearing custom registered item: shows addon lines with data and properties.
                client.head = Some(brass_goggles);
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert!(icon.is_none());
                assert_eq!(
                    text_strings(&lines),
                    vec!["    Capacitor Info:", "     Stored: 420 FE"]
                );

                // Callback returning false suppresses the overlay.
                client.server.place(pos, OFF);
                client.target = Some(block_target(pos, off_state));
                assert!(collect_overlay(&client, &|s| s.len() as f32).is_none());

                // Clear head slot, satisfy custom predicate with held compass, restore ON state.
                client.server.place(pos, ON);
                client.target = Some(block_target(pos, on_state));
                client.head = None;
                client.main_hand = Some(compass);
                let (_, lines, _) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(
                    text_strings(&lines),
                    vec!["    Capacitor Info:", "     Stored: 420 FE"]
                );

                // One that panics shows none of its lines, and is not asked again.
                static ASKED: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(0);
                fn bad(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    lines.push(Text::literal("half a tooltip"));
                    panic!("boom")
                }
                register_goggle_tooltip("mymod:capacitor", bad).unwrap();
                for _ in 0..3 {
                    assert!(collect_overlay(&client, &|s| s.len() as f32).is_none());
                }
                assert_eq!(ASKED.load(std::sync::atomic::Ordering::Relaxed), 1);
            },
        );
    }

    #[test]
    fn addon_goggle_tooltip_appends_after_kinetic_part_stats() {
        isolated_assembly(
            "glue::interaction::hud::tests::addon_goggle_tooltip_appends_after_kinetic_part_stats",
            || {
                const MOTOR: &str = "mymod:custom_motor[facing=east]";
                static KIND: std::sync::OnceLock<BlockEntityTypeKey> = std::sync::OnceLock::new();
                let (mut server, _) =
                    TestServer::with_extra_states_and_items(&[(MOTOR, 0)], &[], |r| {
                        r.block_key("mymod:custom_motor");
                        let kind = r
                            .block_entity_type("mymod:custom_motor")
                            .blocks(&["mymod:custom_motor"])
                            .build();
                        let _ = KIND.set(kind);
                        register_part(r, "mymod:custom_motor", &kind, |_| {
                            Some(
                                KineticPart::half(crate::platform::Direction::East)
                                    .generating(32.0, 8.0),
                            )
                        })
                        .unwrap();
                        register_goggle_tooltip("mymod:custom_motor", motor_extra_tip).unwrap();
                        add_wearing_item("create:goggles").unwrap();
                    });
                let pos = [2, 64, 2];
                server.with_entity(
                    pos,
                    MOTOR,
                    *KIND.get().unwrap(),
                    Compound::from([
                        (
                            crate::glue::kinetics::THEORY.into(),
                            Tag::Float(32.0f32.to_bits()),
                        ),
                        (
                            crate::glue::sources::GENERATED.into(),
                            Tag::Float(32.0f32.to_bits()),
                        ),
                        (crate::glue::kinetics::OVER.into(), Tag::Byte(1)),
                    ]),
                );
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let goggles = ItemStack::of(
                    server
                        .item_key(&Identifier::parse("create:goggles").unwrap())
                        .unwrap(),
                );

                let state = server.state(MOTOR);
                let client = TestClient {
                    server,
                    player,
                    head: Some(goggles),
                    main_hand: None,
                    target: Some(block_target(pos, state)),
                };
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert!(icon.is_none());
                let rendered = text_strings(&lines);
                assert_eq!(rendered[0], "    create.gui.goggles.generator_stats");
                assert_eq!(rendered[1], "    create.tooltip.capacityProvided");
                assert_eq!(
                    rendered[2],
                    "     256create.generic.unit.stress create.gui.goggles.at_current_speed"
                );
                assert_eq!(rendered[3], "    Extra Motor Line");
                assert_eq!(rendered[4], "");
                assert_eq!(rendered[5], "    create.gui.stressometer.overstressed");
            },
        );
    }

    /// `KineticBlockEntity.addToTooltip` of a part that asks a speed level: the warning while it
    /// turns slower, with or without goggles, none at rest or once it is fast enough.
    #[test]
    fn an_addons_part_too_slow_for_its_speed_level_says_so() {
        use crate::api::kinetics::SpeedLevel;
        use crate::glue::subsystem::Subsystem;
        isolated_assembly(
            "glue::interaction::hud::tests::an_addons_part_too_slow_for_its_speed_level_says_so",
            || {
                const SLICER: &str = "mymod:slicer[needs=medium]";
                static KIND: std::sync::OnceLock<BlockEntityTypeKey> = std::sync::OnceLock::new();
                let (mut server, _) =
                    TestServer::with_extra_states_and_items(&[(SLICER, 0)], &[], |r| {
                        r.block_key("mymod:slicer");
                        let kind = r
                            .block_entity_type("mymod:slicer")
                            .blocks(&["mymod:slicer"])
                            .build();
                        let _ = KIND.set(kind);
                        register_part(r, "mymod:slicer", &kind, |_| {
                            let part = KineticPart::shaft(crate::api::kinetics::Axis::Y);
                            Some(part.with_minimum_speed(SpeedLevel::Medium))
                        })
                        .unwrap();
                    });
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let (pos, state) = ([2, 64, 2], server.state(SLICER));
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, state)),
                };
                for (rpm, warned) in [
                    (16.0f32, true),
                    (-29.0, true),
                    (30.0, false),
                    (0.0, false),
                    // Then the server says 16 is medium.
                    (-16.0, false),
                    (15.0, true),
                ] {
                    if rpm == -16.0 {
                        let told = b"[kinetics.stats]\nmediumSpeed = 16.0\n";
                        assert!(config::Config.server_message(&mut client, "create:config", told));
                    }
                    let speeds = Tag::List(vec![Tag::Float(rpm.to_bits()); 2]);
                    let data = Compound::from([
                        (crate::glue::kinetics::SPEEDS.into(), speeds),
                        (
                            crate::glue::kinetics::THEORY.into(),
                            Tag::Float(rpm.to_bits()),
                        ),
                    ]);
                    client
                        .server
                        .with_entity(pos, SLICER, *KIND.get().unwrap(), data);
                    let shown = collect_overlay(&client, &|s| s.len() as f32);
                    let lines = shown.map(|(_, lines, _)| text_strings(&lines));
                    assert_eq!(lines.is_some(), warned, "{rpm}: {lines:?}");
                    if let Some(lines) = lines {
                        assert_eq!(lines[0], "    create.tooltip.speedRequirement");
                        assert!(lines[1].contains("mymod:slicer"), "{lines:?}");
                    }
                    let level = client.level(client.dimension()).unwrap();
                    let fast = crate::api::kinetics::client::speed_requirement_fulfilled(
                        &client, level, pos,
                    );
                    assert_eq!(fast, Some(!warned && rpm != 0.0), "{rpm}");
                }
            },
        );
    }

    /// `GeneratingKineticBlockEntity.addToGoggleTooltip`: a shaft its engine gives no steam adds no
    /// capacity, and nothing is told of it.
    #[test]
    fn an_engine_without_steam_tells_no_stress() {
        isolated_assembly(
            "glue::interaction::hud::tests::an_engine_without_steam_tells_no_stress",
            || {
                const ENGINE: &str = "create:steam_engine[face=wall,facing=east,waterlogged=false]";
                const SHAFT: &str = "create:powered_shaft[axis=z,waterlogged=false]";
                let (mut server, _) = TestServer::with_extra_states_and_items(
                    &[(ENGINE, 0), (SHAFT, 0)],
                    &["create:goggles"],
                    |r| {
                        crate::glue::kinetics::register_kinetics(r);
                        crate::api::goggles::add_wearing_item("create:goggles").unwrap();
                    },
                );
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let goggles = server.stack_of("create:goggles", 1);
                let (pos, shaft) = ([2, 64, 2], [4, 64, 2]);
                server.place(pos, ENGINE);
                let target = Some(block_target(pos, server.state(ENGINE)));
                let mut client = TestClient {
                    server,
                    player,
                    head: Some(goggles),
                    main_hand: None,
                    target,
                };
                for (efficiency, told) in [(0.0f32, false), (1.0, true)] {
                    let steam = vec![1, efficiency.to_bits() as i32, 5];
                    let data = Compound::from([
                        (
                            crate::glue::fluids::engine::STEAM.into(),
                            Tag::IntArray(steam),
                        ),
                        (
                            crate::glue::kinetics::THEORY.into(),
                            Tag::Float(16.0f32.to_bits()),
                        ),
                    ]);
                    let kind = crate::glue::kinetics::kind().unwrap();
                    client.server.with_entity(shaft, SHAFT, kind, data);
                    let shown = collect_overlay(&client, &|s| s.len() as f32);
                    let lines = shown.map(|(_, lines, _)| text_strings(&lines));
                    assert_eq!(lines.is_some(), told, "{efficiency}: {lines:?}");
                }
            },
        );
    }

    /// The warning names a block that stands in for Create's mixer by its own name
    /// (`I18n.get(getBlockState().getBlock().getDescriptionId())`).
    #[test]
    fn a_slow_block_acting_as_the_mixer_is_named_itself() {
        isolated_assembly(
            "glue::interaction::hud::tests::a_slow_block_acting_as_the_mixer_is_named_itself",
            || {
                const STIRRER: &str = "mymod:stirrer";
                static KIND: std::sync::OnceLock<BlockEntityTypeKey> = std::sync::OnceLock::new();
                let states = [("create:mechanical_mixer", 0), (STIRRER, 0)];
                let (mut server, _) = TestServer::with_extra_states_and_items(&states, &[], |r| {
                    crate::glue::kinetics::register_kinetics(r);
                    r.block_key(STIRRER);
                    let kind = r.block_entity_type(STIRRER).blocks(&[STIRRER]).build();
                    let _ = KIND.set(kind);
                    crate::api::blocks::acts_as(r, STIRRER, &kind, "create:mechanical_mixer")
                        .unwrap();
                });
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let (pos, state) = ([2, 64, 2], server.state(STIRRER));
                let slow = Tag::Float(16.0f32.to_bits());
                let data = Compound::from([
                    (
                        crate::glue::kinetics::SPEEDS.into(),
                        Tag::List(vec![slow.clone(); 2]),
                    ),
                    (crate::glue::kinetics::THEORY.into(), slow),
                ]);
                server.with_entity(pos, STIRRER, *KIND.get().unwrap(), data);
                let client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, state)),
                };
                let (_, lines, _) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                let lines = text_strings(&lines);
                assert!(lines[1].contains("mymod:stirrer is slow"), "{lines:?}");
            },
        );
    }

    #[test]
    fn addon_hovering_tooltip_and_custom_overlay_icon_work_with_and_without_goggles() {
        use crate::api::goggles::{register_hovering_tooltip, register_overlay_icon};
        isolated_assembly(
            "glue::interaction::hud::tests::addon_hovering_tooltip_and_custom_overlay_icon_work_with_and_without_goggles",
            || {
                const VENDOR: &str = "mymod:vendor[open=true]";
                const CLOSED: &str = "mymod:vendor[open=false]";

                fn vendor_hover(
                    q: &crate::api::goggles::TooltipQuery<'_>,
                    lines: &mut Vec<Text>,
                ) -> bool {
                    if q.property("open") != Some("true") {
                        return false;
                    }
                    lines.push(for_goggles(Text::literal("Price: 12 Cogs"), 0));
                    true
                }

                fn vendor_goggles(
                    _: &crate::api::goggles::TooltipQuery<'_>,
                    lines: &mut Vec<Text>,
                ) -> bool {
                    lines.push(for_goggles(Text::literal("Stock: 4"), 0));
                    true
                }

                fn vendor_icon(
                    q: &crate::api::goggles::TooltipQuery<'_>,
                ) -> Option<crate::platform::ItemKey> {
                    if q.property("open") != Some("true") {
                        return None;
                    }
                    q.host()
                        .item_key(&Identifier::parse("mymod:cog_coin").unwrap())
                }

                fn vendor_icon_alt(
                    q: &crate::api::goggles::TooltipQuery<'_>,
                ) -> Option<crate::platform::ItemKey> {
                    if q.property("open") != Some("true") {
                        return None;
                    }
                    q.host()
                        .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                }

                let (mut server, _) = TestServer::with_extra_states_and_items(
                    &[(VENDOR, 0), (CLOSED, 1)],
                    &["mymod:cog_coin"],
                    |r| {
                        r.block_key("mymod:vendor");
                        register_hovering_tooltip("mymod:vendor", vendor_hover).unwrap();
                        register_goggle_tooltip("mymod:vendor", vendor_goggles).unwrap();
                        register_overlay_icon("mymod:vendor", vendor_icon).unwrap();
                        add_wearing_item("create:goggles").unwrap();
                    },
                );
                let pos = [1, 64, 1];
                server.place(pos, VENDOR);
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let open_state = server.state(VENDOR);
                let closed_state = server.state(CLOSED);
                let coin = server
                    .item_key(&Identifier::parse("mymod:cog_coin").unwrap())
                    .unwrap();
                let diamond = server
                    .item_key(&Identifier::parse("minecraft:diamond").unwrap())
                    .unwrap();
                let goggles = ItemStack::of(
                    server
                        .item_key(&Identifier::parse("create:goggles").unwrap())
                        .unwrap(),
                );

                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, open_state)),
                };

                // Without goggles: hovering tooltip and custom icon still show.
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(text_strings(&lines), vec!["    Price: 12 Cogs"]);
                assert_eq!(icon, Some(coin));

                // With goggles: goggle lines first, then hovering lines, still with custom icon.
                client.head = Some(goggles.clone());
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(
                    text_strings(&lines),
                    vec!["    Stock: 4", "", "    Price: 12 Cogs"]
                );
                assert_eq!(icon, Some(coin));

                // Re-registering the icon draws the second callback's item.
                register_overlay_icon("mymod:vendor", vendor_icon_alt).unwrap();
                let (_, _, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(icon, Some(diamond));

                // When icon callback returns None and hovering returns false, goggle lines still
                // show with default goggles icon (None).
                client.server.place(pos, CLOSED);
                client.target = Some(block_target(pos, closed_state));
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(text_strings(&lines), vec!["    Stock: 4"]);
                assert_eq!(icon, None);

                // Without goggles on the closed block, hovering returns false and nothing shows.
                client.head = None;
                assert!(collect_overlay(&client, &|s| s.len() as f32).is_none());

                // Panicking hovering and icon callbacks drop only their own registrations;
                // goggle lines remain and the default icon is used.
                static HOVER_ASKS: std::sync::atomic::AtomicU32 =
                    std::sync::atomic::AtomicU32::new(0);
                static ICON_ASKS: std::sync::atomic::AtomicU32 =
                    std::sync::atomic::AtomicU32::new(0);
                fn bad_hover(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    HOVER_ASKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    lines.push(Text::literal("half a hovering line"));
                    panic!("boom")
                }
                fn bad_icon(_: &TooltipQuery<'_>) -> Option<ItemKey> {
                    ICON_ASKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    panic!("boom")
                }
                client.head = Some(goggles);
                client.server.place(pos, VENDOR);
                client.target = Some(block_target(pos, open_state));
                register_hovering_tooltip("mymod:vendor", bad_hover).unwrap();
                register_overlay_icon("mymod:vendor", bad_icon).unwrap();
                for _ in 0..3 {
                    let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                    assert_eq!(text_strings(&lines), vec!["    Stock: 4"]);
                    assert_eq!(icon, None);
                }
                assert_eq!(HOVER_ASKS.load(std::sync::atomic::Ordering::Relaxed), 1);
                assert_eq!(ICON_ASKS.load(std::sync::atomic::Ordering::Relaxed), 1);
            },
        );
    }

    #[test]
    fn addon_hovering_tooltip_alone_renders_without_goggles() {
        use crate::api::goggles::register_hovering_tooltip;
        isolated_assembly(
            "glue::interaction::hud::tests::addon_hovering_tooltip_alone_renders_without_goggles",
            || {
                const HOVER: &str = "mymod:hover_only[open=true]";

                fn hover(_: &crate::api::goggles::TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    lines.push(for_goggles(Text::literal("Hovering only"), 0));
                    true
                }

                let (mut server, _) =
                    TestServer::with_extra_states_and_items(&[(HOVER, 0)], &[], |r| {
                        r.block_key("mymod:hover_only");
                        register_hovering_tooltip("mymod:hover_only", hover).unwrap();
                    });
                let pos = [1, 64, 1];
                server.place(pos, HOVER);
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let state = server.state(HOVER);
                let mut client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, state)),
                };
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(text_strings(&lines), vec!["    Hovering only"]);
                assert!(icon.is_none());

                // With goggles and no goggle or kinetic lines, it is still just the hovering line.
                let goggles = ItemStack::of(
                    client
                        .server
                        .item_key(&Identifier::parse("create:goggles").unwrap())
                        .unwrap(),
                );
                client.head = Some(goggles);
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert_eq!(text_strings(&lines), vec!["    Hovering only"]);
                assert!(icon.is_none());

                let shown = |client: &TestClient| {
                    let mut drawn = Drawn::default();
                    goggle_overlay(client, &mut drawn);
                    drawn.boxes > 0
                };
                assert!(shown(&client));
                HUD.set(HudMode::AllHidden);
                assert!(!shown(&client));
            },
        );
    }

    #[test]
    fn addon_hovering_tooltip_comes_before_assembly_exception() {
        use crate::api::goggles::register_hovering_tooltip;
        isolated_assembly(
            "glue::interaction::hud::tests::addon_hovering_tooltip_comes_before_assembly_exception",
            || {
                const MOTOR: &str = "mymod:custom_motor[facing=east]";
                static KIND: std::sync::OnceLock<BlockEntityTypeKey> = std::sync::OnceLock::new();
                fn hover(_: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
                    lines.push(Text::literal("    Addon hovering line"));
                    true
                }
                let (mut server, _) =
                    TestServer::with_extra_states_and_items(&[(MOTOR, 0)], &[], |r| {
                        r.block_key("mymod:custom_motor");
                        let kind = r
                            .block_entity_type("mymod:custom_motor")
                            .blocks(&["mymod:custom_motor"])
                            .build();
                        let _ = KIND.set(kind);
                        register_part(r, "mymod:custom_motor", &kind, |_| {
                            Some(KineticPart::half(crate::platform::Direction::East))
                        })
                        .unwrap();
                        register_hovering_tooltip("mymod:custom_motor", hover).unwrap();
                    });
                let pos = [2, 64, 2];
                server.with_entity(
                    pos,
                    MOTOR,
                    *KIND.get().unwrap(),
                    Compound::from([(
                        crate::glue::contraptions::LAST_EXCEPTION.into(),
                        Tag::Compound(Compound::from([
                            ("Key".into(), Tag::String("noPistonPoles".into())),
                            ("Args".into(), Tag::List(Vec::new())),
                        ])),
                    )]),
                );
                server.fake.join(1, 1);
                let player = server.fake.player(1).unwrap();
                let state = server.state(MOTOR);
                let client = TestClient {
                    server,
                    player,
                    head: None,
                    main_hand: None,
                    target: Some(block_target(pos, state)),
                };
                let (_, lines, icon) = collect_overlay(&client, &|s| s.len() as f32).unwrap();
                assert!(icon.is_none());
                let rendered = text_strings(&lines);
                let hovering = rendered
                    .iter()
                    .position(|line| line == "    Addon hovering line")
                    .expect("hovering line");
                let assembly = rendered
                    .iter()
                    .position(|line| line == "    create.gui.assembly.exception")
                    .expect("assembly exception");
                assert!(
                    hovering < assembly,
                    "hovering should precede assembly exception: {rendered:?}"
                );
                assert_eq!(
                    rendered.get(hovering + 1).map(String::as_str),
                    Some(""),
                    "blank line after hovering before assembly exception: {rendered:?}"
                );
            },
        );
    }
}
