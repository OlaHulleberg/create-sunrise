//! Create's connected textures on moving structures (`CTModel` over the contraption's own
//! world): the terrain's rules (`sunrise/connected`) read again for the blocks of a structure,
//! their neighbours those riding with them. A face two joined blocks hide from each other is
//! left out, as `ModelBlockRenderer` culls it.
//!
//! Tanks and vaults join by their controller, pillars by their column, crafters by the inputs they
//! share and brass tunnels by their row.

use super::actors::SHOWN_CARRIED;
use super::draw::Drawn;
use crate::glue::copycat::parts::uv_rectangle;
use crate::glue::decor::RidingGirders;
use crate::glue::logistics::carried::brass_sides_shown;
use crate::glue::names::Named as _;
use crate::glue::processing::carried::crafter_input_shown;
use crate::platform::serde_json::{Value, from_reader};
use crate::platform::{
    BlockEntityDrawContext, BlockState, ClientHost, Compound, Direction, Host,
    HostBlockStates as _, PackType, Tag,
};
use create_engine::Block;
use create_engine::crafter_input::casing_group;
use create_engine::joined::{self, Dir3, Neighbour, Roof, Test};
use create_engine::kinetics::Axis;
use create_engine::tunnel::chain_group;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// A face of a joined block, as `quad` takes it.
pub(super) struct Quad {
    sprite: Rc<str>,
    corners: [[f32; 3]; 4],
    uv: [f32; 4],
}

/// What a block of a structure is drawn as: None as its own model.
pub(super) type Faces = Option<Rc<[Quad]>>;

struct Table {
    tests: Vec<Test>,
    cover: bool,
    grid: [u32; 2],
    tiles: Vec<u32>,
}

enum Connect {
    Block,
    State,
    /// Level with the roof, these blocks sounding as copper.
    Roof(Vec<String>),
}

/// Properties and the values each may have.
type Wanted = Vec<(String, Vec<String>)>;

struct Rule {
    /// The properties a state must have one of these values of, for each block it names.
    blocks: Vec<(String, Wanted)>,
    sprites: Vec<String>,
    faces: [bool; 6],
    connect: Connect,
    group: bool,
    by_texture: bool,
    /// One of several sheets a position picks from.
    random: bool,
    sheet: Rc<str>,
    table: Rc<Table>,
}

type Rules = HashMap<String, Vec<Rc<Rule>>>;

thread_local! {
    static RULES: RefCell<Option<Rc<Rules>>> = const { RefCell::new(None) };
    /// Counts the resource loads: what was worked out from the models before is worked out again.
    static LOADED: Cell<u32> = const { Cell::new(1) };
}

/// The resources changed.
pub(crate) fn forget() {
    RULES.take();
    LOADED.set(LOADED.get().wrapping_add(1).max(1));
}

fn names(v: &Value) -> Vec<String> {
    let text = |v: &Value| v.as_str().map(str::to_owned);
    match v {
        Value::Array(a) => a.iter().filter_map(text).collect(),
        v => text(v).into_iter().collect(),
    }
}

fn faces(v: &Value) -> [bool; 6] {
    let mut on = [false; 6];
    for name in names(v) {
        let which: &[usize] = match name.as_str() {
            "all" => &[0, 1, 2, 3, 4, 5],
            "sides" => &[2, 3, 4, 5],
            "down" => &[0],
            "up" => &[1],
            "north" => &[2],
            "south" => &[3],
            "west" => &[4],
            "east" => &[5],
            _ => &[],
        };
        for i in which {
            on[*i] = true;
        }
    }
    on
}

fn table(v: &Value) -> Option<Table> {
    let numbers = |v: &Value| -> Option<Vec<u32>> {
        v.as_array()?
            .iter()
            .map(|n| u32::try_from(n.as_u64()?).ok())
            .collect()
    };
    let grid = numbers(v.get("grid")?)?;
    Some(Table {
        tests: names(v.get("tests")?)
            .iter()
            .map(|n| joined::test(n))
            .collect::<Option<_>>()?,
        cover: v.get("cover").and_then(Value::as_bool).unwrap_or(false),
        grid: <[u32; 2]>::try_from(grid)
            .ok()
            .filter(|g| !g.contains(&0))?,
        tiles: numbers(v.get("tiles")?)?,
    })
}

fn rule(v: &Value, table: Rc<Table>) -> Option<Rule> {
    let block = |b: &Value| {
        if let Some(name) = b.as_str() {
            return Some((name.to_owned(), Vec::new()));
        }
        let state = b.get("state").and_then(Value::as_object);
        Some((
            b.get("block")?.as_str()?.to_owned(),
            state
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.clone(), names(v)))
                .collect(),
        ))
    };
    let connect = v.get("connect")?;
    Some(Rule {
        blocks: v
            .get("blocks")?
            .as_array()?
            .iter()
            .map(block)
            .collect::<Option<_>>()?,
        sprites: names(v.get("sprites")?),
        faces: faces(v.get("faces")?),
        connect: match connect.as_str() {
            Some("block") => Connect::Block,
            Some("state") => Connect::State,
            _ => Connect::Roof(names(connect.get("height")?.get("of")?)),
        },
        group: v.get("connect_group").is_some(),
        by_texture: v.get("orient").and_then(Value::as_str) == Some("texture"),
        random: v.get("weight").is_some(),
        sheet: v.get("sheet")?.as_str()?.into(),
        table,
    })
}

/// Create's own rules as the client's resources hold them.
fn rules(host: &dyn ClientHost) -> Rc<Rules> {
    if let Some(r) = RULES.with_borrow(Clone::clone) {
        return r;
    }
    let read = |dir: &str| -> Vec<(String, Value)> {
        host.list_resources(PackType::ClientResources, dir, ".json")
            .into_iter()
            .filter(|id| id.namespace() == "create")
            .filter_map(|id| {
                let file = host
                    .open_resource(PackType::ClientResources, &id)
                    .ok()
                    .flatten()?;
                let name = id.path().strip_prefix(dir)?.trim_start_matches('/');
                Some((
                    name.strip_suffix(".json")?.to_owned(),
                    from_reader(file).ok()?,
                ))
            })
            .collect()
    };
    let textures = host.list_resources(PackType::ClientResources, "textures", ".png");
    let sheets: HashSet<String> = textures
        .into_iter()
        .filter_map(|id| {
            let name = id.path().strip_prefix("textures/")?.strip_suffix(".png")?;
            Some(format!("{}:{name}", id.namespace()))
        })
        .collect();
    let all = Rc::new(gather(
        read("sunrise/connected_tables"),
        read("sunrise/connected"),
        |sheet| sheets.contains(sheet),
    ));
    RULES.set(Some(all.clone()));
    all
}

/// Whether `sprite` is a sheet of joined textures: the atlas has a sheet's first tile at most.
pub(crate) fn is_sheet(host: &dyn ClientHost, sprite: &str) -> bool {
    rules(host).values().flatten().any(|r| *r.sheet == *sprite)
}

/// The rules by the block they are for; none whose sheet isn't `there`, which a resource pack can
/// take away: its blocks stay as they are. In the order of their names, however they were listed.
fn gather(
    tables: Vec<(String, Value)>,
    mut rules: Vec<(String, Value)>,
    there: impl Fn(&str) -> bool,
) -> Rules {
    let tables: HashMap<String, Rc<Table>> = tables
        .into_iter()
        .filter_map(|(name, v)| Some((name, Rc::new(table(&v)?))))
        .collect();
    rules.sort_by(|a, b| a.0.cmp(&b.0));
    let mut all = Rules::new();
    for (name, v) in rules {
        let known = v
            .get("table")
            .and_then(Value::as_str)
            .and_then(|t| tables.get(t));
        let Some(r) = known.and_then(|t| rule(&v, t.clone())) else {
            crate::create_log!("[create] connected-texture rule {name} is not one it knows");
            continue;
        };
        if !there(&r.sheet) {
            continue;
        }
        let r = Rc::new(r);
        for (block, _) in &r.blocks {
            let of = all.entry(block.clone()).or_default();
            if !of.iter().any(|o| Rc::ptr_eq(o, &r)) {
                of.push(r.clone());
            }
        }
    }
    all
}

fn index(d: Direction) -> usize {
    match d {
        Direction::Down => 0,
        Direction::Up => 1,
        Direction::North => 2,
        Direction::South => 3,
        Direction::West => 4,
        Direction::East => 5,
    }
}

const OUT: [Dir3; 6] = [
    [0, -1, 0],
    [0, 1, 0],
    [0, 0, -1],
    [0, 0, 1],
    [-1, 0, 0],
    [1, 0, 0],
];

/// A block's own face, before its sheet is picked.
struct Face {
    side: usize,
    sprite: Rc<str>,
    corners: [[f32; 3]; 4],
    uvs: [[f32; 2]; 4],
    /// The side whose neighbour hides it.
    cull: Option<usize>,
}

/// A state as the rules see it.
struct Look {
    name: String,
    rules: Vec<Rc<Rule>>,
    faces: Vec<Face>,
    /// The sides its own faces cover whole.
    full: [bool; 6],
    pane: bool,
    roof: Roof,
}

fn model(host: &dyn ClientHost, state: BlockState) -> Vec<Face> {
    let assets = host.render_assets();
    let Ok(keys) = assets.block_state_models(state) else {
        return Vec::new();
    };
    keys.iter()
        .filter_map(|k| assets.baked_model(k).ok())
        .flat_map(|m| {
            m.quads()
                .map(|q| Face {
                    side: index(q.facing),
                    sprite: q.sprite.into(),
                    corners: *q.positions,
                    uvs: *q.uvs,
                    cull: q.cull.map(index),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn covers(f: &Face) -> bool {
    f.cull == Some(f.side)
        && (0..3).filter(|i| OUT[f.side][*i] == 0).all(|i| {
            let at = |v: f32| f.corners.iter().any(|c| (c[i] - v).abs() < 1e-4);
            at(0.0) && at(1.0)
        })
}

fn look(host: &dyn Host, rules: &Rules, state: BlockState, faces: Vec<Face>) -> Look {
    let name = state.block().name(host);
    let states = host.block_states();
    let property = |k: &str| Some(state.property(&states, k).ok()??.to_owned());
    let fits = |r: &Rc<Rule>| {
        r.blocks.iter().any(|(b, props)| {
            *b == name
                && props
                    .iter()
                    .all(|(k, of)| property(k).is_some_and(|v| of.contains(&v)))
        })
    };
    let rules: Vec<_> = rules
        .get(&name)
        .into_iter()
        .flatten()
        .filter(|r| fits(r))
        .cloned()
        .collect();
    let mut full = [false; 6];
    for f in &faces {
        full[f.side] |= covers(f);
    }
    let top = faces
        .iter()
        .flat_map(|f| f.corners)
        .fold(0.0, |top: f32, c| top.max(c[1]));
    let slab = name.ends_with("_slab");
    Look {
        roof: Roof {
            top,
            copper: false,
            slab: slab.then(|| property("type").as_deref() == Some("bottom")),
        },
        pane: name.ends_with("_pane"),
        name,
        rules,
        faces,
        full,
    }
}

/// The controller of the multiblock a carried block entity's data names.
fn controller(data: &Compound) -> Option<[i32; 3]> {
    data.iter().find_map(|(k, v)| match v {
        Tag::IntArray(at) if k.to_string_lossy() == "Controller" => at.as_slice().try_into().ok(),
        Tag::Compound(c) => controller(c),
        _ => None,
    })
}

/// Whether [`prepare`] has worked them out since the last resource load.
fn known(blocks: &[Drawn]) -> bool {
    let loaded = LOADED.get();
    let of = |b: &Drawn| b.joined.borrow().as_ref().is_some_and(|j| j.0 == loaded);
    blocks.iter().all(of)
}

/// Works out what the blocks of a structure are drawn as, once per structure and resource load.
pub(super) fn prepare(host: &dyn ClientHost, blocks: &[Drawn]) {
    let loaded = LOADED.get();
    if known(blocks) {
        return;
    }
    let rules = rules(host);
    let structure = Structure::of(blocks, |state| {
        (!rules.is_empty()).then(|| look(host, &rules, state, model(host, state)))
    });
    let girders = RidingGirders::of(host);
    for (at, b) in &structure.cells {
        *b.joined.borrow_mut() = Some((loaded, structure.faces(*at, b)));
        let brackets = girders.as_ref().map(|girders| {
            girders.on(b.state, |d| {
                let beside = structure.cells.get(&sum(*at, d.offset()))?;
                Some((beside.state, beside.entity.as_ref()))
            })
        });
        *b.brackets.borrow_mut() = brackets.unwrap_or_default();
    }
    // Two blocks at one offset: the one that lost its cell is drawn as it is.
    for b in blocks {
        b.joined.borrow_mut().get_or_insert((loaded, None)).0 = loaded;
    }
}

struct Structure<'a> {
    cells: HashMap<Dir3, &'a Drawn>,
    looks: HashMap<BlockState, Look>,
    /// Each block's [`Structure::group`], once it was asked.
    groups: RefCell<HashMap<Dir3, Group>>,
}

type Group = Option<[i64; 4]>;

impl<'a> Structure<'a> {
    fn of(blocks: &'a [Drawn], look: impl Fn(BlockState) -> Option<Look>) -> Self {
        let (mut cells, mut looks) = (HashMap::new(), HashMap::new());
        for b in blocks {
            cells.insert(b.at.map(|v| v.round() as i32), b);
            if !looks.contains_key(&b.state)
                && let Some(l) = look(b.state)
            {
                looks.insert(b.state, l);
            }
        }
        Structure {
            cells,
            looks,
            groups: RefCell::default(),
        }
    }

    fn pillar(&self, at: Dir3) -> Option<(Block, Axis)> {
        let (block, info) = self.cells.get(&at)?.create?;
        create_engine::pillar::is_pillar(block).then_some((block, info.axis?))
    }

    /// What tells the multiblock or column of the block at `at`.
    fn group(&self, at: Dir3) -> Group {
        if let Some(known) = self.groups.borrow().get(&at) {
            return *known;
        }
        let group = self.find_group(at);
        self.groups.borrow_mut().insert(at, group);
        group
    }

    fn find_group(&self, at: Dir3) -> Group {
        let b = self.cells.get(&at)?;
        if let Some((block, axis)) = self.pillar(at) {
            let same = |p| Some(self.pillar(p) == Some((block, axis)));
            let ends = create_engine::pillar::column(at, axis, same);
            let g = create_engine::pillar::group(block, axis, ends);
            return Some([1, i64::from_ne_bytes(g.to_ne_bytes()), 0, 0]);
        }
        let carried = |b: &Drawn| match b.entity.as_ref()?.get(&SHOWN_CARRIED.into()) {
            Some(Tag::Compound(c)) => Some(c.clone()),
            _ => None,
        };
        let (kind, [x, y, z]) = match b.create {
            Some((Block::MechanicalCrafter, info)) => {
                let input = crafter_input_shown(&carried(b)?)?;
                let g = casing_group(&HashMap::from([(at, input)]), at, info.facing?)?;
                return Some([3, i64::from_ne_bytes(g.to_ne_bytes()), 0, 0]);
            }
            Some((Block::BrassTunnel, info)) => {
                let row = |p: Dir3| brass_sides_shown(&carried(self.cells.get(&p)?)?);
                (4, chain_group(at, info.axis?, row)?)
            }
            // A structure taken by an older version doesn't tell it.
            Some((Block::ItemVault, info)) => {
                if let Some([x, y, z]) = b.vault {
                    return Some([5, x.into(), y.into(), z.into()]);
                }
                let same = |p| self.cells.get(&p).is_some_and(|o| o.state == b.state);
                (2, joined::vault_at(at, info.axis?, same)?)
            }
            Some((Block::CreativeFluidTank, _)) => (6, b.vault?),
            _ => (0, controller(b.entity.as_ref()?)?),
        };
        Some([kind, x.into(), y.into(), z.into()])
    }

    fn look(&self, at: Dir3) -> Option<&Look> {
        self.looks.get(&self.cells.get(&at)?.state)
    }

    fn faces(&self, at: Dir3, b: &Drawn) -> Faces {
        let own = self.looks.get(&b.state).filter(|l| !l.rules.is_empty())?;
        let mine = own.rules.iter().any(|r| r.group).then(|| self.group(at));
        let mut changed = false;
        let mut out = Vec::new();
        for f in &own.faces {
            let hidden = |side: usize| {
                let beside = self.look(sum(at, OUT[side]));
                // Panes hide each other's ends too (`IronBarsBlock.skipRendering`), tanks only those
                // within their own (`FluidTankModel`).
                beside.is_some_and(|l| l.name == own.name && (own.pane || l.full[side ^ 1]))
                    && mine.is_none_or(|g| g.is_some() && g == self.group(sum(at, OUT[side])))
            };
            if f.cull.is_some_and(hidden) {
                changed = true;
                continue;
            }
            let quad = |sprite: Rc<str>, on: Option<([u32; 2], u32)>| {
                let (corners, uv) = uv_rectangle(&f.corners, &f.uvs)?;
                Some(Quad {
                    sprite,
                    corners,
                    uv: on.map_or(uv, |(grid, tile)| joined::on_tile(uv, grid, tile)),
                })
            };
            let mut fitting = own
                .rules
                .iter()
                .filter(|r| r.faces[f.side] && r.sprites.iter().any(|s| **s == *f.sprite));
            let Some(first) = fitting.next() else {
                out.push(quad(f.sprite.clone(), None)?);
                continue;
            };
            let r = if first.random {
                let all: Vec<_> = std::iter::once(first).chain(fitting).collect();
                let k = at.iter().fold(7_i32, |h, v| h.wrapping_mul(31) ^ v);
                all[k.rem_euclid(all.len() as i32) as usize]
            } else {
                first
            };
            let same = |p: Dir3| {
                let Some(other) = self.cells.get(&p) else {
                    return false;
                };
                let alike = match r.connect {
                    Connect::State => other.state == b.state,
                    _ => self.look(p).is_some_and(|l| l.name == own.name),
                };
                alike && (!r.group || mine.flatten().is_some_and(|g| self.group(p) == Some(g)))
            };
            let joins = |n: &Neighbour| match &r.connect {
                Connect::Roof(copper) => {
                    let roof = |by: Dir3| {
                        self.look(sum(at, by)).map_or(Roof::default(), |l| Roof {
                            copper: copper.contains(&l.name),
                            ..l.roof
                        })
                    };
                    joined::roof_joins(own.roof, n, roof)
                }
                _ => same(sum(at, n.by)),
            };
            let covered = |by: Dir3| {
                let p = sum(at, by);
                r.table.cover && self.look(p).is_some_and(|l| l.full[f.side ^ 1]) && same(p)
            };
            let axes = if r.by_texture {
                joined::texture_axes(&f.corners, &f.uvs)?
            } else if own.pane {
                joined::pane_axes(OUT[f.side])
            } else {
                joined::axes(OUT[f.side])
            };
            let k = joined::outcome(&r.table.tests, OUT[f.side], axes, joins, covered);
            let tile = *r.table.tiles.get(k)?;
            changed = true;
            out.push(quad(r.sheet.clone(), Some((r.table.grid, tile)))?);
        }
        changed.then(|| out.into())
    }
}

fn sum(a: Dir3, b: Dir3) -> Dir3 {
    std::array::from_fn(|i| a[i].saturating_add(b[i]))
}

/// Whether no face of `b` is left to draw.
pub(super) fn hidden(b: &Drawn) -> bool {
    let joined = b.joined.borrow();
    joined
        .as_ref()
        .is_some_and(|j| j.1.as_ref().is_some_and(|f| f.is_empty()))
}

#[cfg(test)]
pub(super) fn hide_for_test(b: &Drawn, hide: bool) {
    *b.joined.borrow_mut() = Some((LOADED.get(), hide.then(|| [].into())));
}

/// Draws the brackets on `b`, a girder (`ConnectedGirderModel`).
pub(super) fn draw_brackets(draw: &mut dyn BlockEntityDrawContext, b: &Drawn) {
    for model in b.brackets.borrow().iter() {
        let _ = draw.model(*model, 0xFF_FFFF);
    }
}

/// Draws `b`: its joined faces, or its own model.
pub(super) fn draw(draw: &mut dyn BlockEntityDrawContext, b: &Drawn) {
    let faces = b.joined.borrow().as_ref().and_then(|j| j.1.clone());
    let Some(faces) = faces else {
        draw.block(b.state);
        return;
    };
    for q in faces.iter() {
        // `quad` knows vanilla's sprites without their namespace.
        let sprite = q.sprite.strip_prefix("minecraft:").unwrap_or(&q.sprite);
        draw.quad(sprite, q.corners, q.uv, 0xFF_FFFF);
    }
}

#[cfg(test)]
mod tests {
    use super::super::actors::SHOWN_VAULT;
    use super::*;
    use crate::glue::trains::test_server::TestServer;
    use crate::platform::serde_json::from_str;

    const CASING: &str = "create:andesite_casing";
    const GLASS: &str = "create:framed_glass";
    const TANK: &str = "create:fluid_tank[bottom=true,shape=plain,top=true]";
    const PANE: &str = "create:framed_glass_pane";
    const CRAFTER: &str = "create:mechanical_crafter[facing=south,pointing=up]";
    const TUNNEL: &str = "create:brass_tunnel[axis=x,shape=cross]";
    const VAULT: &str = "create:item_vault[axis=x,large=false]";
    const WINDOW: &str = "create:weathered_iron_window";
    const CREATIVE_TANK: &str = "create:creative_fluid_tank[bottom=true,shape=plain,top=true]";
    const STATES: [(&str, u16); 9] = [
        (WINDOW, 0),
        (VAULT, 0),
        (CASING, 0),
        (GLASS, 0),
        (TANK, 0),
        (CREATIVE_TANK, 0),
        (PANE, 0),
        (CRAFTER, 0),
        (TUNNEL, 0),
    ];

    /// The repository's own rules.
    fn shipped() -> Rules {
        shipped_with(|_| true)
    }

    /// Those with the sheets that are `there`.
    fn shipped_with(there: impl Fn(&str) -> bool) -> Rules {
        let read = |dir: &str| {
            let at = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/create/sunrise");
            std::fs::read_dir(at.join(dir))
                .unwrap()
                .map(|e| {
                    let path = e.unwrap().path();
                    let text = std::fs::read_to_string(&path).unwrap();
                    let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
                    (name, from_str(&text).unwrap())
                })
                .collect()
        };
        gather(read("connected_tables"), read("connected"), there)
    }

    /// A whole block showing `sprite` on every side, its texture upright as seen from outside.
    fn cube(sprite: &str) -> Vec<Face> {
        OUT.iter()
            .enumerate()
            .map(|(side, out)| {
                let [right, up] = joined::axes(*out);
                let corner = |h: i32, v: i32| {
                    std::array::from_fn(|i| (1 + out[i] + right[i] * h + up[i] * v) as f32 / 2.0)
                };
                Face {
                    side,
                    sprite: sprite.into(),
                    corners: [corner(-1, 1), corner(-1, -1), corner(1, -1), corner(1, 1)],
                    uvs: [[0., 0.], [0., 1.], [1., 1.], [1., 0.]],
                    cull: Some(side),
                }
            })
            .collect()
    }

    fn data(blocks: &[(&str, [i32; 3])], entities: Vec<Compound>) -> Compound {
        let states = blocks.iter().map(|(n, _)| Tag::String((*n).into()));
        Compound::from([
            ("States".into(), Tag::List(states.collect())),
            (
                "Blocks".into(),
                Tag::IntArray(blocks.iter().flat_map(|(_, at)| *at).collect()),
            ),
            (
                "Entities".into(),
                Tag::List(entities.into_iter().map(Tag::Compound).collect()),
            ),
        ])
    }

    /// A face's sheet, tile and corners.
    type Shown = (String, [f32; 4], [[f32; 3]; 4]);

    /// The faces of the first of `blocks`.
    fn first(blocks: &[(&str, [i32; 3])], entities: Vec<Compound>) -> Option<Vec<Shown>> {
        first_of(blocks, entities, cube)
    }

    fn first_of(
        blocks: &[(&str, [i32; 3])],
        entities: Vec<Compound>,
        model: fn(&str) -> Vec<Face>,
    ) -> Option<Vec<Shown>> {
        let (s, _world) = TestServer::with_extra_states(&[], &STATES, |_| {});
        let drawn = super::super::draw::drawn_blocks(&s, &data(blocks, entities), "");
        let rules = shipped();
        let structure = Structure::of(&drawn, |state| {
            let name = state.block().name(&s);
            let sprite = rules[&name][0].sprites[0].clone();
            Some(look(&s, &rules, state, model(&sprite)))
        });
        let faces = structure.faces(blocks[0].1, &drawn[0])?;
        Some(
            faces
                .iter()
                .map(|q| (q.sprite.to_string(), q.uv, q.corners))
                .collect(),
        )
    }

    fn south(faces: &[Shown]) -> (String, [f32; 4]) {
        let f = faces.iter().find(|f| f.2.iter().all(|c| c[2] == 1.0));
        let f = f.unwrap();
        (f.0.clone(), f.1)
    }

    /// `AllCTTypes.OMNIDIRECTIONAL`: two casings side by side share a border, and don't draw the
    /// faces between them; one alone keeps all six, on the sheet's plain tile.
    #[test]
    fn casings_side_by_side_on_a_structure_join() {
        let alone = first(&[(CASING, [0; 3])], vec![]).unwrap();
        assert_eq!(alone.len(), 6);
        let sheet = "create:block/andesite_casing_connected".to_owned();
        assert_eq!(south(&alone), (sheet.clone(), [0., 0., 2., 2.]));
        let two = first(&[(CASING, [0; 3]), (CASING, [1, 0, 0])], vec![]).unwrap();
        assert_eq!(two.len(), 5);
        // A neighbour on the right alone is the sheet's tile 1 (the table's outcome 4).
        assert_ne!(south(&two).1, south(&alone).1);
        assert_eq!(south(&two).0, sheet);
        let other = first(&[(CASING, [0; 3]), (GLASS, [1, 0, 0])], vec![]).unwrap();
        assert_eq!(south(&other), south(&alone));
        assert_eq!(other.len(), 6);
    }

    fn carried(key: &str, of: Tag) -> Compound {
        let own = Compound::from([(key.into(), of)]);
        Compound::from([(SHOWN_CARRIED.into(), Tag::Compound(own))])
    }

    /// `CrafterCTBehaviour.connectsTo`: crafters join those they share an input with.
    #[test]
    fn riding_crafters_join_the_ones_they_share_an_input_with() {
        let input = |v: &[i32]| carried("CrafterInput", Tag::IntArray(v.to_vec()));
        let row = [(CRAFTER, [0; 3]), (CRAFTER, [1, 0, 0])];
        let tile = |entities| south(&first(&row, entities).unwrap()).1;
        let joined = tile(vec![input(&[1, 0, 0, 0, 1, 0, 0]), input(&[0, -1, 0, 0])]);
        let apart = tile(vec![input(&[1, 0, 0, 0]), input(&[1, 0, 0, 0])]);
        assert_ne!(joined, apart);
        assert_eq!(tile(vec![]), apart);
    }

    /// `BrassTunnelCTBehaviour`: the tops of a connected row of tunnels join.
    #[test]
    fn riding_brass_tunnels_join_their_row() {
        use create_engine::tunnel::Brass;
        // Along x, left is north (-z).
        let row = [(TUNNEL, [0; 3]), (TUNNEL, [0, 0, 1])];
        let top = |connected: bool| {
            let side = |connected_left, connected_right| {
                let b = Brass {
                    connected_left,
                    connected_right,
                    ..Brass::default()
                };
                let saved = crate::glue::logistics::brass_to_nbt(&[([0; 3], b.to_saved())]);
                carried("BrassTunnel", saved)
            };
            let faces = first(&row, vec![side(false, connected), side(connected, false)]).unwrap();
            let f = faces.iter().find(|f| f.2.iter().all(|c| c[1] == 1.0));
            f.unwrap().1
        };
        assert_ne!(top(true), top(false));
    }

    /// `GlassPaneCTBehaviour`: a pane's back takes the tile its front does.
    #[test]
    fn a_riding_pane_joins_alike_on_both_sides() {
        let faces = first(&[(PANE, [0; 3]), (PANE, [1, 0, 0])], vec![]).unwrap();
        let tile = |z: f32| {
            let f = faces.iter().find(|f| f.2.iter().all(|c| c[2] == z));
            f.unwrap().1
        };
        assert_eq!(tile(0.0), tile(1.0));
        assert_ne!(tile(1.0), [0., 0., 2., 2.]);
    }

    /// `ConnectivityHandler.isConnected`: tanks join their own multiblock's only.
    #[test]
    fn a_riding_tank_joins_its_own_multiblock() {
        let of = |c: [i32; 3]| {
            let own = Compound::from([("Controller".into(), Tag::IntArray(c.to_vec()))]);
            Compound::from([("FluidTank".into(), Tag::Compound(own))])
        };
        let beside = [(TANK, [0; 3]), (TANK, [1, 0, 0])];
        let one = first(&beside, vec![of([9; 3]), of([9; 3])]).unwrap();
        let two = first(&beside, vec![of([9; 3]), of([10, 9, 9])]).unwrap();
        assert_ne!(south(&one).1, south(&two).1);
        // `RECTANGLE`: one alone is the sheet's lower left.
        assert_eq!(south(&two).1, [0., 12., 4., 16.]);

        let of = |c: [i32; 3]| Compound::from([(SHOWN_VAULT.into(), Tag::IntArray(c.to_vec()))]);
        let beside = [(CREATIVE_TANK, [0; 3]), (CREATIVE_TANK, [1, 0, 0])];
        let creative = |a, b| south(&first(&beside, vec![of(a), of(b)]).unwrap()).1;
        assert_eq!(creative([9; 3], [9; 3]), south(&one).1);
        assert_eq!(creative([9; 3], [10, 9, 9]), south(&two).1);
    }

    #[test]
    fn a_rule_whose_sheet_a_pack_took_away_is_left_out() {
        let casing = "create:block/andesite_casing_connected";
        assert!(shipped().contains_key(CASING));
        let some = shipped_with(|sheet| sheet != casing);
        assert!(!some.contains_key(CASING) && some.contains_key(GLASS));
    }

    #[test]
    fn tanks_and_vaults_that_touch_stay_apart() {
        let tank = |c: [i32; 3]| {
            let own = Compound::from([("Controller".into(), Tag::IntArray(c.to_vec()))]);
            Compound::from([("FluidTank".into(), Tag::Compound(own))])
        };
        let two = [(TANK, [0; 3]), (TANK, [1, 0, 0])];
        let shown = first(&two, vec![tank([9; 3]), tank([10, 9, 9])]).unwrap();
        assert_eq!(shown.len(), 6, "each keeps its own wall");
        let shown = first(&two, vec![tank([9; 3]), tank([9; 3])]).unwrap();
        assert_eq!(shown.len(), 5, "one tank has none within");

        let row = |z| (0..3).map(move |x| (VAULT, [x, 0, z]));
        let told = |z: i32| Compound::from([(SHOWN_VAULT.into(), Tag::IntArray(vec![9, 9, z]))]);
        let one = first(&row(0).collect::<Vec<_>>(), vec![]).unwrap();
        let both: Vec<_> = row(0).chain(row(1)).collect();
        let entities = (0..6).map(|i| told(i / 3)).collect();
        assert_eq!(south(&first(&both, entities).unwrap()), south(&one));
    }

    #[test]
    fn faces_are_worked_out_again_after_a_resource_load() {
        let (s, _world) = TestServer::with_extra_states(&[], &STATES, |_| {});
        let drawn = super::super::draw::drawn_blocks(&s, &data(&[(CASING, [0; 3])], vec![]), "");
        assert!(!known(&drawn));
        *drawn[0].joined.borrow_mut() = Some((LOADED.get(), None));
        assert!(known(&drawn));
        forget();
        assert!(!known(&drawn));
    }

    /// Several sheets for one sprite: each place has its own, and always the same.
    #[test]
    fn a_window_takes_one_of_its_sheets_by_its_place() {
        let sheet = |x| south(&first(&[(WINDOW, [x, 0, 0])], vec![]).unwrap()).0;
        let all: Vec<_> = (0..8).map(sheet).collect();
        assert!(all.iter().any(|s| *s != all[0]), "{all:?}");
        assert_eq!(all, (0..8).map(sheet).collect::<Vec<_>>());
    }

    #[test]
    fn a_block_hides_no_face_it_does_not_cover() {
        fn low(sprite: &str) -> Vec<Face> {
            let mut faces = cube(sprite);
            for c in faces.iter_mut().flat_map(|f| &mut f.corners) {
                c[1] /= 2.0;
            }
            faces
        }
        let two = [(GLASS, [0; 3]), (GLASS, [1, 0, 0])];
        assert_eq!(first(&two, vec![]).unwrap().len(), 5);
        assert_eq!(first_of(&two, vec![], low).unwrap().len(), 6);
    }
}
