//! Draws a scene into the screen: one block entity stands for all of it, as the API draws what moves and turns
//! only in one.

use super::Page;
use super::machines::{self, Machines, word};
use crate::glue::contraptions::draw::{Drawn, draw_models, scene_block};
use crate::glue::copycat::parts::uv_rectangle;
use crate::glue::kinetics::{self, axis_vector};
use crate::glue::redstone::{client::draw_lever, pose};
use crate::glue::sources::waterwheels;
use crate::glue::{gauges, states};
use crate::platform::item::containers::ModBlockEntityFields;
use crate::platform::{
    BlockEntityDrawContext, BlockEntityPart, BlockEntitySubmitEvent, BlockPart, BlockState,
    ClientHost, Compound, DrawContext, Identifier, Registrar, RenderAssets, Scene as Picture,
    SceneBlock, SceneBlockEntity, SceneClock, SceneView, Tag,
};
use create_engine::client::{Draw, Model};
use create_engine::parts::StateInfo;
use create_engine::ponder::outline::{Bar, edges};
use create_engine::ponder::stage::{Cell, Entity, Stage, property};
use create_engine::ponder::view::{Pick, SCALE, TILT, View};
use create_engine::ponder::water::faces;
use create_engine::ponder::{Point, Pos};
use create_engine::track_preview::{Line, cuboid};
use create_engine::waterwheel::{DEFAULT_WOOD, wood_of_planks};
use create_engine::{Block, belt, client, dye};
use std::cell::RefCell;

const KEY: &str = "create_ponder";
/// All white, for the outlines: a dynamic texture isn't drawn in a scene.
const WHITE: &str = "block/lightning_rod_on";
/// The state of a part whose model stands as it was made.
const UPRIGHT: &[(&str, &str)] = &[("facing", "up")];
const WATER: u32 = 0x3F_76E4;

/// Whether a block entity's data says it stands for a scene, and nothing else draws it.
pub(crate) fn stands_for_scene(nbt: &Compound) -> bool {
    super::shown(|_| ()).is_some() && nbt.contains_key(&KEY.into())
}

pub(super) fn register(r: &mut dyn Registrar) {
    kinetics::on_kind(r, |r, kind| {
        if let Err(e) = r.block_entity_part(kind, Shown) {
            crate::create_log!("[create] no scenes of Ponder: {e:?}");
        }
    });
}

/// The resources were loaded anew.
pub(super) fn reloaded() {
    BELTS.with_borrow_mut(Vec::clear);
}

/// The still blocks of each section, until one changes.
#[derive(Default)]
pub(super) struct Still(RefCell<Option<(u32, Vec<Vec<Drawn>>)>>);

impl Still {
    pub fn forget(&mut self) {
        self.0.take();
    }
}

/// Draws scene `i` of `page` into all of the screen, `zoom` times as large about its middle.
pub(super) fn scene(
    draw: &mut dyn DrawContext,
    page: &Page,
    i: usize,
    view: &View,
    zoom: f32,
    sparks: Vec<crate::platform::SceneParticle>,
) {
    let Ok(kind) = Identifier::parse(kinetics::TYPE) else {
        return;
    };
    let partial = page.screen.scene_partial(page.partial);
    let [w, h] = draw.size();
    let fields = ModBlockEntityFields {
        nbt: Compound::from([(KEY.into(), Tag::Int(i as i32))]),
        ..Default::default()
    };
    let all = SceneBlock::new(
        [0; 3],
        page.empty,
        Some(SceneBlockEntity::new(kind, page.empty, fields)),
    );
    let clock = SceneClock::new(i as u32, page.machines[i].now, partial).animate_blocks(false);
    let picture = Picture::new(vec![all])
        .with_clock(clock)
        .with_particles(sparks);
    let center = view.center().map(|v| v as f32);
    let camera = SceneView::new(
        center,
        view.turn as f32 + 180.0,
        TILT as f32,
        SCALE as f32 * zoom,
    );
    let drawn = draw.draw_scene([0.0, 0.0, w, h], &picture, camera);
    if let Err(e) = drawn {
        page.complain(&format!("{e:?}"));
    }
}

/// The block entity that stands for a scene.
struct Shown;

#[crate::platform::sunrise_part]
impl BlockPart for Shown {}

#[crate::platform::sunrise_part]
impl BlockEntityPart for Shown {
    fn block_entity_submit(&self, host: &dyn ClientHost, event: &mut BlockEntitySubmitEvent<'_>) {
        let nbt = event.entity.nbt();
        if !stands_for_scene(nbt) {
            return;
        }
        let Some(Tag::Int(i)) = nbt.get(&KEY.into()) else {
            return;
        };
        let i = *i as usize;
        super::shown(|page| blocks(host, event.draw, page, i));
    }
}

fn blocks(host: &dyn ClientHost, draw: &mut dyn BlockEntityDrawContext, page: &Page, i: usize) {
    let screen = &page.screen;
    let Some(stage) = screen.scenes.get(i) else {
        return;
    };
    let partial = screen.scene_partial(page.partial);
    let at = Moment {
        clock: f64::from(screen.ticks) + f64::from(screen.partial(page.partial)),
        partial,
    };
    still(host, stage, &page.stills[i]);
    let still = page.stills[i].0.borrow();
    let sections = still.iter().flat_map(|(_, all)| all);
    for (section, blocks) in stage.sections.iter().zip(sections) {
        if !section.shown() {
            continue;
        }
        draw.push();
        place(draw, section, partial);
        draw_models(host, draw, blocks);
        for b in blocks {
            let pos = b.at.map(|v| v as i32);
            let Some(cell) = stage.world.get(&pos) else {
                continue;
            };
            draw.push();
            draw.translate(b.at);
            if cell.state.starts_with("minecraft:water") {
                water(draw, stage, pos);
            } else if let (Some((block, info)), Some(entity)) = (&b.create, &cell.entity) {
                let it = Machine {
                    at: pos,
                    block: *block,
                    info,
                    state: b.state,
                    extension: property(&cell.state, "extension") == Some("true"),
                    entity,
                    machines: &page.machines[i],
                };
                it.draw(host, draw, at);
            }
            draw.pop();
        }
        draw.pop();
    }
    bars(draw, &stage.outlines.bars(partial));
    if let Some((pick, _)) = page.pick.as_ref().filter(|_| i == screen.index) {
        selected(host, draw, stage, pick, partial);
    }
}

fn place(
    draw: &mut dyn BlockEntityDrawContext,
    section: &create_engine::ponder::stage::Section,
    partial: f32,
) {
    draw.translate(section.moved(partial).map(|v| v as f32));
    let turn = section.turn.at(partial);
    let center = section.center.map(|v| v as f32);
    for (axis, degrees) in turn.into_iter().enumerate().filter(|(_, d)| *d != 0.0) {
        let mut about = [0.0; 3];
        about[axis] = 1.0;
        draw.rotate_about(about, degrees as f32, center);
    }
}

fn still(host: &dyn ClientHost, stage: &Stage, still: &Still) {
    let mut still = still.0.borrow_mut();
    if still.as_ref().is_some_and(|(r, _)| *r == stage.revision) {
        return;
    }
    let of = |at: &Pos| {
        let cell: &Cell = stage.world.get(at)?;
        Some(scene_block(host, *at, host.block_state_id(&cell.state)?))
    };
    let sections = stage.sections.iter();
    let all = sections.map(|s| s.cells.iter().filter_map(of).collect());
    *still = Some((stage.revision, all.collect()));
}

fn water(draw: &mut dyn BlockEntityDrawContext, stage: &Stage, at: Pos) {
    let level = |at: Pos| {
        let state = &stage.world.get(&at)?.state;
        let water = state.starts_with("minecraft:water");
        let level = property(state, "level");
        water.then(|| level.and_then(|l| l.parse().ok()).unwrap_or(0))
    };
    for f in faces(at, &level) {
        let sprite = match f.flowing {
            true => "block/water_flow",
            false => "block/water_still",
        };
        let tint = [16, 8, 0]
            .map(|s| (((WATER >> s & 0xFF) as f32 * f.shade) as u32) << s)
            .into_iter()
            .sum();
        draw.unlit(true);
        draw.quad(sprite, f.corners, f.uv, tint);
        draw.unlit(false);
    }
}

/// The clock all turning blocks go by, and the part of a tick.
#[derive(Clone, Copy)]
struct Moment {
    clock: f64,
    partial: f32,
}

/// A block with a block entity of Create's.
struct Machine<'a> {
    at: Pos,
    block: Block,
    info: &'a StateInfo,
    state: BlockState,
    extension: bool,
    entity: &'a Entity,
    machines: &'a Machines,
}

impl Machine<'_> {
    fn draw(&self, host: &dyn ClientHost, draw: &mut dyn BlockEntityDrawContext, now: Moment) {
        let source = self.machines.source(self.at, self.entity);
        let speed = self.entity.speed;
        let speeds = [speed; 2];
        for d in client::draws_from_source(self.block, self.info, self.at, speeds, source) {
            self.part(host, draw, &d, source.is_some(), now);
        }
        let eased = self.machines.eased.get(&self.at).copied();
        let eased = eased.unwrap_or_default();
        match (self.block, self.info.facing) {
            (Block::Speedometer | Block::Stressometer, Some(facing)) => {
                let n = eased.needle;
                let to = n.prev + (n.state - n.prev) * now.partial;
                gauges::draw_dials_at(draw, facing, self.info.along_first, to);
            }
            (Block::AnalogLever, Some(facing)) => {
                if let Some(face) = self.info.face {
                    draw_lever(host, draw, eased.lever.at(now.partial), face, facing);
                }
            }
            _ => {}
        }
    }

    fn part(
        &self,
        host: &dyn ClientHost,
        draw: &mut dyn BlockEntityDrawContext,
        d: &Draw,
        driven: bool,
        now: Moment,
    ) {
        let turned = (f64::from(d.phase) + f64::from(d.rpm) * 0.3 * now.clock) % 360.0;
        let angle = match d.model {
            Model::GaugeDial(_) => return,
            Model::CrankHandle(_) => {
                let eased = self.machines.eased.get(&self.at);
                let eased = eased.copied().unwrap_or_default();
                eased.handle + eased.handle_speed * now.partial
            }
            Model::BearingTop(_) | Model::BearingTopMetal(_) => {
                self.entity.angle.at(now.partial - 0.5)
            }
            Model::Own if dye::is_valve_handle(self.block) && !driven => 0.0,
            Model::Belt(..) | Model::CrankBase(_) => 0.0,
            _ => turned as f32,
        };
        draw.push();
        if angle != 0.0 {
            draw.rotate_about(axis_vector(d.axis), angle, [0.5; 3]);
        }
        match d.model {
            Model::Belt(seg, bottom) => self.belt(host, draw, &seg, bottom, now.clock),
            Model::BeltPulley(seg) => {
                pose::apply(draw, &belt::pulley_pose(&seg));
                if let Some(pulley) = states::partial("part_belt_pulley") {
                    states::draw_block(draw, pulley, UPRIGHT);
                }
            }
            model => {
                let wood = word(self.entity, "Material").and_then(wood_of_planks);
                let wood = wood.unwrap_or(DEFAULT_WOOD);
                let wheel = matches!(self.block, Block::WaterWheel | Block::LargeWaterWheel)
                    .then(|| waterwheels::part(self.block, d, self.extension, wood))
                    .flatten();
                let part = wheel.or_else(|| match model {
                    Model::Own => Some(self.state),
                    _ => {
                        let (key, prop) = kinetics::part_model(self.block, model)?;
                        states::resolve(key, prop.as_slice())
                    }
                });
                if let Some(part) = part {
                    draw.block(part);
                }
            }
        }
        draw.pop();
    }

    /// `BeltRenderer`: a half of a segment, its texture running on.
    fn belt(
        &self,
        host: &dyn ClientHost,
        draw: &mut dyn BlockEntityDrawContext,
        seg: &belt::Segment,
        bottom: bool,
        clock: f64,
    ) {
        let Some(name) = belt::partial(seg, bottom) else {
            return;
        };
        let Some(state) = states::partial(name).and_then(|k| states::resolve(k, UPRIGHT)) else {
            return;
        };
        pose::apply(draw, &belt::segment_pose(seg));
        let dye = word(self.entity, "Dye").map(str::to_lowercase);
        let speed = self.entity.speed;
        let Some(offset) = belt::scroll(seg, speed, dye.is_some(), clock, bottom) else {
            draw.block(state);
            return;
        };
        let (_, sprite) = belt::sprite_shift(seg, dye.as_deref(), bottom);
        let sprite = sprite.as_str();
        belt_quads(host, state, |corners, [u0, v0, u1, v1]| {
            // The sprite that runs is twice as high.
            let down = |v: f32| v / 2.0 + offset * 16.0;
            draw.quad(sprite, corners, [u0, down(v0), u1, down(v1)], 0xFF_FFFF);
        });
    }
}

type Quad = ([[f32; 3]; 4], [f32; 4]);

thread_local! {
    /// The quads of the belts' models, by this load of the resources.
    static BELTS: RefCell<Vec<(BlockState, Vec<Quad>)>> = const { RefCell::new(Vec::new()) };
}

fn belt_quads(
    host: &dyn ClientHost,
    state: BlockState,
    mut each: impl FnMut([[f32; 3]; 4], [f32; 4]),
) {
    BELTS.with_borrow_mut(|belts| {
        let i = belts.iter().position(|(s, _)| *s == state);
        let i = i.unwrap_or_else(|| {
            belts.push((state, read_quads(host.render_assets(), state)));
            belts.len() - 1
        });
        for (corners, uv) in &belts[i].1 {
            each(*corners, *uv);
        }
    });
}

fn read_quads(assets: &dyn RenderAssets, state: BlockState) -> Vec<Quad> {
    let Ok(keys) = assets.block_state_models(state) else {
        return Vec::new();
    };
    let models = keys.iter().filter_map(|k| assets.baked_model(k).ok());
    let quads = models.flat_map(|m| m.quads().collect::<Vec<_>>());
    quads
        .filter_map(|q| uv_rectangle(q.positions, q.uvs))
        .collect()
}

/// Bars of light, which thin out as they fade: the API gives a quad no alpha.
fn bars(draw: &mut dyn BlockEntityDrawContext, bars: &[Bar]) {
    draw.unlit(true);
    for b in bars {
        let line = Line {
            from: b.from,
            to: b.to,
            width: b.width,
        };
        for quad in cuboid(&line, b.width * b.alpha) {
            let corners = quad.map(|p| p.map(|v| v as f32));
            draw.quad(WHITE, corners, [0.0, 0.0, 16.0, 16.0], b.rgb);
        }
    }
    draw.unlit(false);
}

/// The outline around the block the mouse is on in identify mode.
fn selected(
    host: &dyn ClientHost,
    draw: &mut dyn BlockEntityDrawContext,
    stage: &Stage,
    pick: &Pick,
    partial: f32,
) {
    let (Some(section), Some(cell)) = (stage.sections.get(pick.section), stage.world.get(&pick.at))
    else {
        return;
    };
    let state = host.block_state_id(&cell.state);
    let Some(b) = state.and_then(|s| machines::bounds(host, s)) else {
        return;
    };
    let corner = |i: usize| -> Point { std::array::from_fn(|k| f64::from(pick.at[k]) + b[i + k]) };
    let edges = edges(corner(0), corner(3)).map(|[from, to]| Bar {
        from,
        to,
        width: 1.0 / 64.0,
        rgb: 0xEF_EFEF,
        alpha: 1.0,
    });
    draw.push();
    place(draw, section, partial);
    bars(draw, &edges);
    draw.pop();
}
