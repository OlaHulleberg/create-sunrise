//! Nixie tubes and display boards on a client (`NixieTubeRenderer`, `FlapDisplayRenderer`,
//! `FlapDisplayBlockEntity.tick`): what the server sent of each (`create:display`), the boards'
//! flaps turning toward their text with their sounds, and the text drawn in the world: a tube's
//! through its block entity's draw context, a board's as world text in its alpha
//! (`submit_boards`).

use crate::glue::addon_calls::Role;
use crate::glue::config;
use crate::glue::kept::Kept;
use crate::glue::pipelines::{Pose, Textured};
use crate::glue::redstone::pose;
use crate::glue::{client_state, kinetics, models, nearby, states};
use crate::platform::{
    BlockEntityDrawContext, BlockEntityPart, BlockEntityRenderBoundingBoxEvent, BlockPart,
    ClientHost, Compound, Registrar, SoundPlay, Tag, Text,
};
use create_engine::Block;
use create_engine::display::{self, Board, Face, Shown};
use create_engine::kinetics::Dir;
use std::cell::RefCell;
use std::collections::HashMap;

pub(super) fn register(r: &mut dyn Registrar) {
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, DisplayEntity) {
            crate::create_log!("[create] the display block entity's part was refused: {e:?}");
        }
    });
}

/// A board on a client: its lines' sections spinning toward their text.
#[derive(Clone, Debug, Default)]
struct ClientBoard {
    x_size: i32,
    y_size: i32,
    lines: Vec<(String, Vec<display::ShownSection>)>,
    colour: Vec<Option<u8>>,
    glowing: Vec<bool>,
    /// Whether it turns fast enough for its flaps to move (`isSpeedRequirementFulfilled`), as
    /// last ticked.
    running: bool,
    /// Its speed and facing as last drawn.
    speed: f32,
    facing: Option<Dir>,
}

/// What a client knows of tubes and boards.
#[derive(Default)]
struct ClientDisplays {
    /// Each tube's two characters.
    nixies: Kept<(String, String)>,
    boards: Kept<ClientBoard>,
    /// Boards with flaps still turning.
    active: Vec<[i32; 3]>,
    /// Each cycle's flap options in the client's language, read once.
    options: Option<Vec<Vec<String>>>,
    rng: Option<create_engine::processing::Rng>,
}

thread_local! {
    static DISPLAYS: RefCell<ClientDisplays> = RefCell::new(ClientDisplays::default());
}

pub(super) fn reset() {
    DISPLAYS.with_borrow_mut(|d| *d = ClientDisplays::default());
}

/// `columns` left this client's view, or are told anew.
pub(super) fn forget_columns(columns: &nearby::Columns) {
    DISPLAYS.with_borrow_mut(|d| {
        d.nixies.forget_columns(columns);
        d.boards.forget_columns(columns);
        d.active.retain(|p| !columns.contains(&nearby::column(*p)));
    });
}

/// Each cycle's flap options, in the client's language.
fn options(host: &dyn ClientHost) -> Vec<Vec<String>> {
    DISPLAYS.with_borrow_mut(|d| {
        d.options
            .get_or_insert_with(|| {
                super::with_language(host, |lang| {
                    display::Cycle::ALL
                        .iter()
                        .map(|c| c.options(lang))
                        .collect()
                })
            })
            .clone()
    })
}

/// `text` with each [`display::name`] in the client's language.
pub(super) fn read_names(host: &dyn ClientHost, text: &str) -> String {
    display::read_names(text, |of, args| match of.strip_prefix('#') {
        Some(fluid) => Some(host.fluid_name(fluid)),
        None if args.is_empty() => host.translate(of),
        None => host.translate(of).map(|_| {
            let args = args.iter().map(|a| Text::literal(a.as_str())).collect();
            host.text_string(&Text::translate(of, args))
        }),
    })
}

/// What a board's lines hold on a client: a line's key and sections, each with its text and flaps.
fn board_bytes(lines: &[display::Layout]) -> usize {
    let section = |s: &display::Section| {
        std::mem::size_of::<display::ShownSection>()
            + s.text.as_ref().map_or(0, String::len)
            + 2 * s.flaps()
    };
    (lines.iter())
        .map(|l| l.key.len() + l.sections.iter().map(section).sum::<usize>())
        .sum()
}

/// `NixieTubeBlockEntity.read` / `FlapDisplayBlockEntity.read` on a client.
pub(super) fn server_message(host: &mut dyn ClientHost, channel: &str, data: &[u8]) -> bool {
    if channel != display::CHANNEL {
        return false;
    }
    let counts: Vec<usize> = options(&*host).iter().map(Vec::len).collect();
    DISPLAYS.with_borrow_mut(|c| {
        for s in display::decode(data) {
            match s {
                Shown::Nixie {
                    pos,
                    text,
                    index,
                    redstone,
                } => {
                    let n = display::Nixie {
                        custom: text.map(|t| read_names(host, &t)),
                        index,
                        redstone,
                    };
                    let shown = n.displayed();
                    let bytes = shown.0.len() + shown.1.len();
                    c.nixies.insert(pos, shown, bytes);
                }
                Shown::Board {
                    pos,
                    x_size,
                    y_size,
                    mut lines,
                    colour,
                    glowing,
                } => {
                    for section in lines.iter_mut().flat_map(|l| &mut l.sections) {
                        section.text = section.text.take().map(|t| read_names(host, &t));
                    }
                    let Some(b) = c.boards.slot(pos, board_bytes(&lines)) else {
                        continue;
                    };
                    // A new size forgets the lines (`lines = null`).
                    if b.x_size != x_size || b.y_size != y_size {
                        let max = Board {
                            x_size,
                            ..Board::default()
                        }
                        .max_chars();
                        let fresh = display::Layout::new(max);
                        b.lines = (0..lines.len())
                            .map(|_| {
                                let n = counts[fresh.sections[0].cycle as usize];
                                (
                                    fresh.key.clone(),
                                    fresh
                                        .sections
                                        .iter()
                                        .map(|s| display::ShownSection::new(s.clone(), n))
                                        .collect(),
                                )
                            })
                            .collect();
                    }
                    b.x_size = x_size;
                    b.y_size = y_size;
                    b.colour = colour;
                    b.glowing = glowing;
                    b.lines.resize_with(lines.len(), Default::default);
                    for (shown, layout) in b.lines.iter_mut().zip(lines) {
                        if shown.0 != layout.key || shown.1.len() != layout.sections.len() {
                            // FlapDisplayLayout.read: another layout's sections are new.
                            shown.0 = layout.key;
                            shown.1 = layout
                                .sections
                                .into_iter()
                                .map(|s| {
                                    let n = counts[s.cycle as usize];
                                    display::ShownSection::new(s, n)
                                })
                                .collect();
                        } else {
                            for (old, new) in shown.1.iter_mut().zip(layout.sections) {
                                old.update(new);
                            }
                        }
                    }
                    if b.lines.iter().any(|l| l.1.iter().any(|s| !s.settled()))
                        && !c.active.contains(&pos)
                    {
                        c.active.push(pos);
                    }
                }
                Shown::Forget { pos } => {
                    c.nixies.remove(&pos);
                    c.boards.remove(&pos);
                    c.active.retain(|p| *p != pos);
                }
            }
        }
    });
    true
}

/// Whether the board at `pos` has flaps turning on a running board: drawn again every frame
/// (`FlapDisplayRenderer` turns them by the render time), its last frame kept once they settle.
pub(super) fn animated(pos: [i32; 3], entity: crate::platform::BlockEntityDataView<'_>) -> bool {
    speed_of(entity.nbt()).abs() >= config::told().medium_speed
        && DISPLAYS.with_borrow(|d| d.active.contains(&pos))
}

/// `FlapDisplayBlockEntity.tick` on a client, for boards with flaps still turning (while
/// running: `isSpeedRequirementFulfilled`): instant over 128 rpm; the flaps' sounds.
pub(super) fn tick(host: &mut dyn ClientHost) {
    let active = DISPLAYS.with_borrow(|d| d.active.clone());
    if active.is_empty() {
        return;
    }
    let mut keep = Vec::new();
    for pos in active {
        let ticked = DISPLAYS.with_borrow_mut(|d| {
            let mut rng = d
                .rng
                .take()
                .unwrap_or_else(|| create_engine::processing::Rng::new(0x9E37_79B9));
            let mut next = |n: i32| (rng.next_float() * n.max(1) as f32) as i32;
            let out = d.boards.get_mut(&pos).map(|b| {
                let speed = b.speed;
                b.running = speed.abs() >= config::told().medium_speed;
                if !b.running {
                    // Spinning flaps stop where they are and start again with the board.
                    return (0, false, (b.x_size, b.y_size), b.facing);
                }
                let instant = speed.abs() > 128.0;
                let mut flaps = 0;
                for l in &mut b.lines {
                    for s in &mut l.1 {
                        flaps += s.tick(instant, &mut next);
                    }
                }
                let settled = b.lines.iter().all(|l| l.1.iter().all(|s| s.settled()));
                (flaps, settled, (b.x_size, b.y_size), b.facing)
            });
            d.rng = Some(rng);
            out
        });
        let Some((flaps, settled, size, facing)) = ticked else {
            continue;
        };
        if !settled {
            keep.push(pos);
        }
        if flaps == 0 {
            continue;
        }
        // At the middle of the board: `getDirection().getClockWise()` by xSize / 2, down by
        // ySize / 2.
        let side = display::clockwise(facing.unwrap_or(Dir::North).opposite()).offset();
        let middle = [
            f64::from(pos[0] + side[0] * (size.0 / 2)),
            f64::from(pos[1] - size.1 / 2),
            f64::from(pos[2] + side[2] * (size.0 / 2)),
        ];
        let volume = (flaps as f32 / 20.0).clamp(0.25, 1.5);
        let bg = (flaps as f32 / 40.0).clamp(0.25, 1.0);
        let at = |id: &str, volume: f32, pitch: f32| {
            SoundPlay::at(id, crate::platform::SoundSource::Blocks, middle)
                .with_volume(volume)
                .with_pitch(pitch)
        };
        for (id, volume, pitch) in
            create_engine::sound::entry(&create_engine::sound::SCROLL_VALUE, volume, 0.56)
        {
            let sound = SoundPlay::at(id, crate::platform::SoundSource::Players, middle);
            host.play_local_sound(&sound.with_volume(volume).with_pitch(pitch), 0);
        }
        host.play_local_sound(&at("minecraft:block.calcite.hit", 0.35 * bg, 1.95), 0);
    }
    DISPLAYS.with_borrow_mut(|d| d.active = keep);
}

/// The first part's speed the kinetic block entity's data holds (`Speeds`).
fn speed_of(nbt: &crate::platform::Compound) -> f32 {
    match nbt.get(&"Speeds".into()) {
        Some(Tag::List(l)) => match l.first() {
            Some(Tag::Float(bits)) => crate::glue::finite_f32(f32::from_bits(*bits)),
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// The width of `s` in font pixels.
fn width(draw: &dyn BlockEntityDrawContext, s: &str) -> f32 {
    draw.text_width(&Text::literal(s))
}

/// Draws `text` at `pose` (font pixels from the block's corner), `rgb`, glowing or not.
fn draw_text(
    draw: &mut dyn BlockEntityDrawContext,
    pose_at: &create_engine::math::Mat4,
    text: &str,
    rgb: u32,
    glowing: bool,
) {
    draw.push();
    pose::apply(draw, pose_at);
    let _ = draw.text(
        &Text::literal(text),
        [0.0, 0.0],
        rgb & 0xFF_FFFF,
        glowing,
        None,
    );
    draw.pop();
}

/// The tubes' and boards' renderers, on the kinetic block entity type.
struct DisplayEntity;

#[crate::platform::sunrise_part]
impl BlockPart for DisplayEntity {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for DisplayEntity {
    fn block_entity_submit(
        &self,
        host: &dyn ClientHost,
        event: &mut crate::platform::BlockEntitySubmitEvent<'_>,
    ) {
        let Some(event) = &mut crate::glue::Submit::of(event) else {
            return;
        };
        let Some((block, info)) = client_state(host, event.state) else {
            return;
        };
        let facing = info.facing;
        let pos = event.pos;
        if display::is_nixie(block) {
            let Some(facing) = facing else {
                return;
            };
            draw_nixie(host, event.draw, event.state, block, facing, pos);
        } else if block == Block::DisplayBoard {
            let speed = speed_of(event.entity.nbt());
            // The text is drawn in the world (`submit_boards`), with its alpha.
            DISPLAYS.with_borrow_mut(|d| {
                if let Some(b) = d.boards.get_mut(&pos) {
                    b.speed = speed;
                    b.facing = facing;
                }
            });
        }
    }

    /// A controller draws across its whole board: `xSize` along it and `ySize` down.
    fn block_entity_render_bounding_box(
        &self,
        _host: &dyn ClientHost,
        event: &mut BlockEntityRenderBoundingBoxEvent<'_>,
    ) {
        let size = DISPLAYS.with_borrow(|d| d.boards.get(&event.pos).map(|b| (b.x_size, b.y_size)));
        if let Some((x, y)) = size {
            let (x, y) = (x as f32, y as f32);
            let b = &mut *event.bounds;
            b[0] -= x;
            b[2] -= x;
            b[3] += x;
            b[5] += x;
            b[1] -= y;
        }
    }
}

/// `NixieTubeRenderer`: the tube's two characters, front and back with their shadows.
fn draw_nixie(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    state: crate::platform::BlockState,
    block: Block,
    facing: Dir,
    pos: [i32; 3],
) {
    if draw_nixie_signal(host, draw, state, facing, pos) {
        return;
    }
    signal_gone(pos);
    let Some((left, right)) = DISPLAYS.with_borrow(|d| d.nixies.get(&pos).cloned()) else {
        return;
    };
    draw_nixie_text(host, draw, state, block, facing, &left, &right);
}

/// `DisplayLinkBlockItem.getSelectionBounds`: the box of the target at `pos` a link item outlines,
/// a display board's or nixie row's whole or an addon target's own, and whether it is known: a
/// board's size is told after its blocks.
pub(super) fn target_bounds(
    host: &dyn ClientHost,
    pos: [i32; 3],
) -> Option<(create_engine::outline::Corners, bool)> {
    let shape = crate::glue::outline::block_bounds(host, pos);
    let level = host.level(host.dimension())?;
    let name = level.block_state(host, pos)?.block().id(host);
    if let Some((name, target)) = name.and_then(|n| Some((n, crate::api::display::target_of(n)?))) {
        let own = target
            .bounds
            .and_then(|bounds| Role::DisplayTarget.call(name, "bounds", || bounds(host, pos)))
            .flatten()
            .map(|b| (b.min, b.max))
            .filter(|(min, max)| min.iter().chain(max).all(|v| v.is_finite()));
        let block = pos.map(f64::from);
        // One that gives none yet, or none any more, is asked again.
        let known = target.bounds.is_none() || own.is_some();
        let bounds = own.or(shape);
        return Some((bounds.unwrap_or((block, block.map(|v| v + 1.0))), known));
    }
    let shape = shape?;
    let block_at = |p| {
        let state = level.block_state(host, p)?;
        let (block, info) = client_state(host, state)?;
        let property = move |key: &str| level.block_property(host, p, key).map(str::to_owned);
        Some((block, info.facing?, info.waterlogged, property))
    };
    let (block, facing, ..) = match block_at(pos) {
        Some(found) => found,
        None => return Some((shape, true)),
    };
    if display::is_nixie(block) {
        let row = display::walk_nixies(pos, |p| {
            let (block, facing, waterlogged, property) = block_at(p)?;
            display::is_nixie(block).then_some(())?;
            Some(display::NixieState {
                facing,
                face: Face::read(&property("double_face")?)?,
                waterlogged,
            })
        });
        return Some((display::row_bounds(shape, pos, &row), true));
    }
    if block != Block::DisplayBoard {
        return Some((shape, true));
    }
    let controller = display::controller_pos(pos, facing, |p| {
        let (block, facing, waterlogged, property) = block_at(p)?;
        (block == Block::DisplayBoard).then(|| display::BoardState {
            facing,
            up: property("up").as_deref() == Some("true"),
            down: property("down").as_deref() == Some("true"),
            waterlogged,
        })
    });
    let whole = controller.and_then(|at| {
        let size = DISPLAYS.with_borrow(|d| d.boards.get(&at).map(|b| [b.x_size, b.y_size]))?;
        Some(display::board_bounds(shape, pos, at, facing, size))
    });
    Some((whole.unwrap_or(shape), whole.is_some()))
}

/// `NixieTubeBlockEntity.tick` on a client (`signalState`): the state of the train signal the
/// tube at `pos` is on (behind it, against `getFacing`), if it is on one.
fn signal_behind(
    host: &dyn ClientHost,
    pos: [i32; 3],
    face: Face,
    facing: Dir,
) -> Option<create_engine::trains::SignalState> {
    let getfacing = match face {
        Face::Ceiling => Dir::Down,
        Face::Floor => Dir::Up,
        _ => facing,
    };
    let o = getfacing.opposite().offset();
    let at = [pos[0] + o[0], pos[1] + o[1], pos[2] + o[2]];
    let level = host.level(host.dimension())?;
    client_state(host, level.block_state(host, at)?).filter(|(b, _)| *b == Block::TrackSignal)?;
    let data = host.block_entity(level, at)?.data(host)?;
    Some(crate::glue::trains::signal_state_of(&data))
}

/// `NixieTubeRenderer.renderAsSignal`: on a train signal, the tube shows the signal's panel
/// (`AllPartialModels.SIGNAL_PANEL`); its lights (the red tube while it is red or blinking
/// invalid, the yellow or white one while it is yellow or green) and their glows are drawn
/// additively by [`render_signal_glows`] from the pose noted here. Whether it drew as a signal.
fn draw_nixie_signal(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    state: crate::platform::BlockState,
    facing: Dir,
    pos: [i32; 3],
) -> bool {
    let text = host.block_state_string(state).unwrap_or_default();
    let (_, props) = states::split(&text);
    let Some(face) = props
        .iter()
        .find(|(k, _)| *k == "double_face")
        .and_then(|(_, v)| Face::read(v))
    else {
        return false;
    };
    let Some(signal) = signal_behind(host, pos, face, facing) else {
        return false;
    };
    let getfacing = match face {
        Face::Ceiling => Dir::Down,
        Face::Floor => Dir::Up,
        _ => facing,
    };
    let y_rot = display::horizontal_angle(facing) - 90.0
        + if face == Face::WallReversed {
            180.0
        } else {
            0.0
        };
    let x_rot = match face {
        Face::Wall => -90.0,
        Face::WallReversed => 90.0,
        _ => 0.0,
    };
    let centre = [0.5f32; 3];
    draw.push();
    draw.rotate_about([0.0, 1.0, 0.0], y_rot, centre);
    draw.rotate_about([0.0, 0.0, 1.0], x_rot, centre);
    if getfacing == Dir::Down {
        draw.rotate_about([0.0, 0.0, 1.0], 180.0, centre);
    }
    let invert = getfacing == Dir::Down || face == Face::WallReversed;
    if let Some(panel) = states::partial("part_signal_panel") {
        crate::glue::states::draw_block(&mut *draw, panel, &[("facing", "up")]);
    }
    let mut pose = Pose::at(pos.map(f64::from))
        .rotate([0.0, 1.0, 0.0], f64::from(y_rot), [0.5; 3])
        .rotate([0.0, 0.0, 1.0], f64::from(x_rot), [0.5; 3]);
    if getfacing == Dir::Down {
        pose = pose.rotate([0.0, 0.0, 1.0], 180.0, [0.5; 3]);
    }
    let pose = pose.translate([0.5, 7.5 / 16.0, 0.5]);
    SIGNALS.with_borrow_mut(|s| {
        s.insert(
            pos,
            SignalLights {
                pose,
                invert,
                horizontal: getfacing.axis() != create_engine::kinetics::Axis::Y,
                signal,
            },
        )
    });
    draw.pop();
    true
}

thread_local! {
    static FLICKER: std::cell::Cell<u64> = const { std::cell::Cell::new(0x9E37_79B9_7F4A_7C15) };
}

/// `random.nextFloat()` for a tube's flicker, drawn anew each frame.
fn flicker() -> f32 {
    FLICKER.with(|r| {
        let mut x = r.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        r.set(x);
        (x >> 40) as f32 / (1u64 << 24) as f32
    })
}

/// A nixie signal's lights as its block entity last drew it.
struct SignalLights {
    /// The pose at the middle between the two tubes.
    pose: Pose,
    invert: bool,
    /// `NixieTubeBlock.getFacing` is horizontal.
    horizontal: bool,
    signal: create_engine::trains::SignalState,
}

thread_local! {
    static SIGNALS: RefCell<HashMap<[i32; 3], SignalLights>> = RefCell::new(HashMap::new());
}

/// The nixie tube at `pos` no longer shows a signal.
fn signal_gone(pos: [i32; 3]) {
    SIGNALS.with_borrow_mut(|s| s.remove(&pos));
}

/// `GLOW_VIEW_DISTANCE`: the glows show within 96 blocks of the eye.
const GLOW_VIEW_DISTANCE: f64 = 96.0;

/// `renderAsSignal`'s lights, each frame (the red one blinks): for each lit light, within 96
/// blocks the white cube (`SIGNAL_WHITE_CUBE`, translucent) and the glow (`SIGNAL_*_GLOW`,
/// additive) stretched along it, and the tube (`SIGNAL_*`, additive, scaled by 17/16), full
/// bright and without diffuse shading: Create's models (read by `models`) as quads of the
/// glue's pipelines. Drawn after opaque terrain and before translucent terrain, as Create's
/// block entity buffers are: the tube's glass (translucent terrain, which writes depth) then
/// blends over the lights inside it instead of hiding them.
pub(super) fn render_signal_glows(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let time = event.view.game_time as f64 + f64::from(event.view.partial_tick);
    let eye = event.view.camera_position();
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let model = |id| crate::glue::models::get(host, id);
    let (Some(white_cube), Some(red_glow), Some(yellow_glow), Some(white_glow)) = (
        model(models::SIGNAL_WHITE_CUBE),
        model(models::SIGNAL_RED_GLOW),
        model(models::SIGNAL_YELLOW_GLOW),
        model(models::SIGNAL_WHITE_GLOW),
    ) else {
        return;
    };
    let (Some(red), Some(yellow_tube), Some(white)) = (
        model(models::SIGNAL_RED),
        model(models::SIGNAL_YELLOW),
        model(models::SIGNAL_WHITE),
    ) else {
        return;
    };
    let (mut cubes, mut glows, mut glows2) = (Vec::new(), Vec::new(), Vec::new());
    SIGNALS.with_borrow_mut(|s| {
        s.retain(|pos, l| {
            let block = level
                .block_state(host, *pos)
                .and_then(|state| client_state(host, state))
                .map(|(block, _)| block);
            if !block.is_some_and(|b| create_engine::dye::NIXIE_TUBES.contains(&b)) {
                return false;
            }
            let d2: f64 = (0..3)
                .map(|i| (f64::from(pos[i]) + 0.5 - eye[i]).powi(2))
                .sum();
            let near = d2 < GLOW_VIEW_DISTANCE * GLOW_VIEW_DISTANCE;
            let white_color = 0xFFFF_FFFFu32;
            for first in [true, false] {
                use create_engine::trains::SignalState;
                let yellow = l.signal == SignalState::Yellow;
                let lit = if first {
                    l.signal.red_light_at(time)
                } else {
                    yellow || l.signal == SignalState::Green
                };
                if !lit {
                    continue;
                }
                let flip = first == l.invert;
                let at = l
                    .pose
                    .translate([if flip { 4.0 / 16.0 } else { -4.0 / 16.0 }, 0.0, 0.0]);
                // The yellow light's glow and tube sample `signal_glow_2`, the others
                // `signal_glow`.
                let out = if !first && yellow {
                    &mut glows2
                } else {
                    &mut glows
                };
                if near {
                    let vert = first ^ l.horizontal;
                    let (long, long_glow) = if yellow { (1.0, 2.0) } else { (4.0, 5.125) };
                    let cube = at.scale(if vert {
                        [long, 1.0, 1.0]
                    } else {
                        [1.0, long, 1.0]
                    });
                    models::quads(&cube, &white_cube, white_color, &mut cubes);
                    let glow = at.scale(if vert {
                        [long_glow, 2.0, 2.0]
                    } else {
                        [2.0, long_glow, 2.0]
                    });
                    let glow_model = if first {
                        &red_glow
                    } else if yellow {
                        &yellow_glow
                    } else {
                        &white_glow
                    };
                    models::quads(&glow, glow_model, white_color, out);
                }
                let tube = at.scale([1.0 + 1.0 / 16.0; 3]);
                let tube_model = if first {
                    &red
                } else if yellow {
                    &yellow_tube
                } else {
                    &white
                };
                models::quads(&tube, tube_model, white_color, out);
            }
            true
        });
    });
    for (t, quads) in [
        (Textured::SignalCube, cubes),
        (Textured::SignalGlow, glows),
        (Textured::SignalGlow2, glows2),
    ] {
        if !quads.is_empty()
            && let Some(p) = crate::glue::pipelines::resolve(host, t)
        {
            let _ = event.draw.pipeline_quads(p, &quads);
        }
    }
}

/// `NixieTubeRenderer`: the tube's two characters, `left` and `right`, in its colour, each
/// flickering toward its dark colour (`drawTube`).
fn draw_nixie_text(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    state: crate::platform::BlockState,
    block: Block,
    facing: Dir,
    left: &str,
    right: &str,
) {
    let Some(i) = create_engine::dye::NIXIE_TUBES
        .iter()
        .position(|b| *b == block)
    else {
        return;
    };
    let text = host.block_state_string(state).unwrap_or_default();
    let (_, props) = states::split(&text);
    let Some(face) = props
        .iter()
        .find(|(k, _)| *k == "double_face")
        .and_then(|(_, v)| Face::read(v))
    else {
        return;
    };
    let colour = create_engine::dye::DyeColor::ALL[i];
    let texts = {
        let draw = &*draw;
        let flicker = [flicker(), flicker()];
        display::nixie_flickering(
            face,
            facing,
            colour,
            [left, right],
            |s| width(draw, s),
            flicker,
        )
    };
    for t in texts {
        draw_text(draw, &t.pose, &t.text, t.color, true);
    }
}

/// `FlapDisplayRenderer`: the lines of the boards within 64 blocks, laid out from their
/// controllers, as world text in their colour and alpha (`.85`, `.975` glowing), lit as the
/// controller is or full bright when glowing. A settled board's drawing is kept, so its text is
/// drawn here each frame rather than by its block entity.
pub(super) fn submit_boards(
    host: &dyn ClientHost,
    event: &mut crate::platform::SubmitCustomGeometryEvent<'_>,
) {
    let cam = event.view.camera.position;
    let Some(level) = host.level(host.dimension()) else {
        return;
    };
    let options = options(host);
    let ticks = event.view.game_time;
    let boards: Vec<([i32; 3], Dir)> = DISPLAYS.with_borrow(|d| {
        d.boards
            .iter()
            .filter_map(|(p, b)| Some((*p, b.facing?)))
            .collect()
    });
    for (pos, facing) in boards {
        let d2: f64 = (0..3)
            .map(|i| (cam[i] - f64::from(pos[i]) - 0.5).powi(2))
            .sum();
        if d2 > 4096.0 {
            continue;
        }
        let here = level
            .block_state(host, pos)
            .filter(|state| !states::keeps_renderer(*state))
            .and_then(|state| client_state(host, state))
            .map(|(block, _)| block);
        if here != Some(Block::DisplayBoard) {
            continue;
        }
        let draw = &mut *event.draw;
        let texts = DISPLAYS.with_borrow(|d| {
            let b = d.boards.get(&pos)?;
            let draw = &*draw;
            Some(display::board_texts(
                facing,
                b.x_size,
                &b.lines,
                &b.colour,
                &b.glowing,
                &options,
                b.running,
                ticks,
                |s| draw.text_width(&Text::literal(s)),
            ))
        });
        let light = light_at(host, &level, pos);
        let origin = pos.map(f64::from);
        draw_world_texts(
            draw,
            origin,
            &create_engine::math::Mat4::IDENTITY,
            &texts.unwrap_or_default(),
            light,
        );
    }
}

/// The light at `pos` as world text takes it: sky light in the high four bits, block light in
/// the low four.
pub(crate) fn light_at(
    host: &dyn ClientHost,
    level: &crate::platform::LevelRef,
    pos: [i32; 3],
) -> u8 {
    level
        .brightness(host, crate::platform::LightLayer::Sky, pos)
        .zip(level.brightness(host, crate::platform::LightLayer::Block, pos))
        .map_or(0xF0, |(sky, block)| {
            ((sky & 0xF) << 4 | (block & 0xF)) as u8
        })
}

/// Draws a board's `texts` at `origin` under `base` (block-local to the world, relative to
/// `origin`): each in its `0xAARRGGBB` colour, in `light` or, glowing, full bright
/// (`LightTexture.FULL_BRIGHT`).
pub(crate) fn draw_world_texts(
    draw: &mut dyn crate::platform::WorldDrawContext,
    origin: [f64; 3],
    base: &create_engine::math::Mat4,
    texts: &[display::FlapText],
    light: u8,
) {
    for t in texts {
        let c = (*base * t.pose).to_cols_array_2d();
        let pose: [f32; 12] = std::array::from_fn(|i| c[i % 4][i / 4]);
        let options = crate::platform::WorldTextOptions::default()
            .with_color(t.color)
            .with_light(if t.full_bright { 0xFF } else { light });
        let _ = draw.text(origin, pose, &Text::literal(&t.text), options);
    }
}

/// The two characters of a tube that carried `c`: of its own text in the client's language, else
/// the ones it showed.
fn carried_nixie(host: &dyn ClientHost, c: &Compound) -> Option<(String, String)> {
    use super::carried::{NIXIE, NIXIE_INDEX, SHOWN};
    let Some(Tag::List(shown)) = c.get(&SHOWN.into()) else {
        return None;
    };
    if let Some(Tag::String(text)) = c.get(&NIXIE.into()) {
        let index = match c.get(&NIXIE_INDEX.into()) {
            Some(Tag::Int(i)) => *i,
            _ => 0,
        };
        let tube = display::Nixie {
            custom: Some(read_names(host, &text.to_string_lossy())),
            index,
            redstone: 0,
        };
        return Some(tube.displayed());
    }
    let text = |i: usize| match shown.get(i) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => String::new(),
    };
    Some((text(0), text(1)))
}

/// A nixie tube riding a moving structure: the characters it showed when the structure took it
/// (`NixieTubeRenderer` in `renderBlockEntities`).
pub(super) fn draw_carried(
    host: &dyn ClientHost,
    block: Block,
    event: &mut crate::glue::Submit<'_>,
) {
    let carried = crate::glue::contraptions::actors::SHOWN_CARRIED;
    let entity = event.entity;
    let Some(Tag::Compound(c)) = entity.nbt().get(&carried.into()) else {
        return;
    };
    if !display::is_nixie(block) {
        return;
    }
    let Some((left, right)) = carried_nixie(host, c) else {
        return;
    };
    let Some(facing) = client_state(host, event.state).and_then(|(_, info)| info.facing) else {
        return;
    };
    draw_nixie_text(host, event.draw, event.state, block, facing, &left, &right);
}

/// The text of a controlling board in `state` that rides a structure, from what it carried
/// (`c`), laid out as [`display::board_texts`] lays it out.
pub(crate) fn carried_board_texts(
    host: &dyn ClientHost,
    state: crate::platform::BlockState,
    c: &crate::platform::Compound,
    ticks: i64,
    width: impl Fn(&str) -> f32,
) -> Option<Vec<display::FlapText>> {
    let b = super::carried::board_of(c)?;
    let facing = client_state(host, state).and_then(|(_, info)| info.facing)?;
    let options = options(host);
    let lines: Vec<(String, Vec<display::ShownSection>)> = b
        .lines
        .unwrap_or_default()
        .into_iter()
        .map(|l| {
            let sections = l
                .sections
                .into_iter()
                .map(|mut s| {
                    s.transition = false;
                    s.text = s.text.map(|t| read_names(host, &t));
                    let n = options.get(s.cycle as usize).map_or(1, Vec::len);
                    display::ShownSection::new(s, n)
                })
                .collect();
            (l.key, sections)
        })
        .collect();
    Some(display::board_texts(
        facing, b.x_size, &lines, &b.colour, &b.glowing, &options, false, ticks, width,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use create_engine::tank::Fluid;

    #[test]
    fn a_board_and_a_tube_show_names_in_the_client_s_language() {
        isolated_assembly(
            "glue::display::client::tests::a_board_and_a_tube_show_names_in_the_client_s_language",
            || {
                let (mut s, _world) = TestServer::with_extra_states(&[], &[], |_| {});
                let honey = super::super::fluid_text(Fluid::Honey);
                assert_eq!(display::plain(&honey), "Honey");
                let mut line = display::Layout::new(20);
                line.sections[0].set_text(&honey);
                let pos = [1, 64, 1];
                let told = [
                    Shown::Board {
                        pos,
                        x_size: 3,
                        y_size: 1,
                        lines: vec![line],
                        colour: vec![None],
                        glowing: vec![false],
                    },
                    Shown::Nixie {
                        pos,
                        text: Some(honey),
                        index: 0,
                        redstone: 0,
                    },
                ];
                server_message(&mut s, display::CHANNEL, &display::encode(&told));
                // The test client's name of a fluid is its id.
                DISPLAYS.with_borrow(|d| {
                    let board = d.boards.get(&pos).unwrap();
                    assert_eq!(board.lines[0].1[0].shown.trim(), "CREATE:HONEY");
                    assert_eq!(d.nixies.get(&pos), Some(&("c".into(), "r".into())));
                });
            },
        );
    }

    #[test]
    fn an_item_s_name_is_sent_by_its_key_and_a_player_s_as_written() {
        let (s, _world) = TestServer::with_extra_states(&[], &[], |_| {});
        let names_in = |t: &Text| super::super::names_in(&s, t);
        let key = Text::translate("item.minecraft.dirt", Vec::new());
        assert_eq!(
            names_in(&key.clone().append(Text::literal(" "))),
            display::name("item.minecraft.dirt", "item.minecraft.dirt") + " "
        );
        let whose = Text::translate("head.named", vec![Text::literal("Notch"), key]);
        let key = display::name("item.minecraft.dirt", "item.minecraft.dirt");
        assert_eq!(
            names_in(&whose),
            display::name_with("head.named", &["Notch", &key], "head.named")
        );
        let own = display::name("item.minecraft.dirt", "Mine");
        assert_eq!(names_in(&Text::literal(&own)), "item.minecraft.dirtMine");
        // So are Create's own words, with what is filled into them.
        let words = super::super::with_names(&s, |l| l.format("some.words", &["8"]));
        let read = |of: &str, args: &[String]| Some(format!("{of} {args:?}"));
        assert_eq!(display::read_names(&words, read), "some.words [\"8\"]");
    }

    #[test]
    fn a_riding_tube_shows_a_name_in_the_client_s_language() {
        use super::super::carried::{NIXIE, NIXIE_INDEX, SHOWN};
        let (s, _world) = TestServer::with_extra_states(&[], &[], |_| {});
        let text = |t: &str| Tag::String(t.into());
        let mut c = Compound::from([(SHOWN.into(), Tag::List(vec![text("n"), text("e")]))]);
        let of = |c: &Compound| carried_nixie(&s, c);
        assert_eq!(of(&c), Some(("n".into(), "e".into())));
        let honey = super::super::fluid_text(Fluid::Honey);
        c.insert(NIXIE.into(), text(&honey));
        c.insert(NIXIE_INDEX.into(), Tag::Int(1));
        // "create:honey", the test client's name of it.
        assert_eq!(of(&c), Some(("e".into(), "a".into())));
        assert_eq!(of(&Compound::new()), None);
    }
}
