//! Create's connected textures (`ConnectedTextureBehaviour`, `AllCTTypes`) as Sunrise's
//! connected-texture rules (`assets/create/sunrise/connected/`), which the game's terrain mesher
//! draws from Create's own `_connected` sheets in the player's jar, by their sprite ids. A rule per
//! block and sheet matches the block and the texture Create shifts, on the faces Create shifts;
//! its table gives, for each outcome of the neighbour tests, the tile Create's index function
//! (`AllCTTypes.getTextureIndex`) takes from the sheet for the context those neighbours stand
//! for. Block models stay Create's: whatever draws a block outside the terrain (a copycat, a
//! moving structure, a block display) shows its plain texture.
//!
//! Faces are oriented as Create's `ConnectedTextureBehaviour.buildContext` (a side's up is up,
//! its right as its texture reads from outside; the top's up is north, the bottom's south), which
//! are a cube's default UVs. Where Create turns a face's directions with the block (pillars,
//! chassis, vaults, encased cogs' sides), so that its sheet reads as its turned texture does, the
//! rule reads the quad's own texture directions (`orient: texture`). The panes' negative faces,
//! whose models run their UVs backwards (`GlassPaneCTBehaviour.reverseUVsHorizontally`), join as
//! Create's with the default orientation. Create's `isBeingBlocked` (a neighbour covered by the same block in
//! front doesn't join) is a table's `cover`. Create's joins that ask more than the block are
//! approximated by the same block state (`connect: state`: encased blocks, trapdoors). Vaults and
//! fluid tanks join only their own multiblock (`connect_group`), by the connection group the glue
//! publishes for each block's controller.
//!
//! The brass tunnels' tops join the tunnels of their row by the group the glue publishes; only
//! the T and cross shapes take the sheet, since Create keeps the plain top of a straight tunnel
//! without distribution and a table tile can't name it.
//!
//! Copper roofs (`ROOF`) join by collision heights (`connect: height`): a neighbour as high
//! whose sound is copper's, a taller one, or one under a block, its sides tested for the
//! orthogonal neighbours as `RoofBlockCTBehaviour.connectsTo` does; upright stairs take
//! `getStairMapping`'s fixed tile. Their copper-sound blocks are the vanilla and Create blocks
//! listed; another mod's copper-sound block is not joined. Pillars (`ConnectedPillarBlock`) join
//! only a column level with theirs, by the group the glue publishes for each column.
//!
//! Left out: the crafters' sides (joined by their block entities), the straight brass tunnels'
//! tops, casings joining the encased blocks of their casing (`CasingConnectivity`: a casing joins
//! only its own block, an encased block its own state). The weathered iron window's four sheets,
//! of which Create picks one at random (`WeatheredIronWindowCTBehaviour`), are a rule each of the
//! same `weight`.

use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Create's CT types the port's blocks use, with their sheet sizes (`AllCTTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CtType {
    HorizontalKryppers,
    /// `HORIZONTAL`.
    Horizontal,
    /// A `VERTICAL` or `HORIZONTAL` sheet whose slit runs along its texture's width, read in
    /// the texture's own directions: its second tile is joined on the texture's left, its third
    /// on its right (the encased cogs' sides, which Create reads in turned directions).
    HorizontalByTexture,
    Vertical,
    Omni,
    Rectangle,
    /// `ROOF`: all eight neighbours.
    Roof,
    /// `ROOF_STAIR`: one tile, from an upright stair's shape and facing alone.
    Fixed(u32),
}

/// `CTContext`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub top_left: bool,
    pub top_right: bool,
    pub bottom_left: bool,
    pub bottom_right: bool,
}

impl CtType {
    pub fn sheet_size(self) -> u32 {
        match self {
            Self::HorizontalKryppers
            | Self::Horizontal
            | Self::HorizontalByTexture
            | Self::Vertical => 2,
            Self::Omni => 8,
            Self::Rectangle | Self::Roof | Self::Fixed(_) => 4,
        }
    }

    /// The name of the type's shared table.
    fn name(self) -> String {
        match self {
            Self::Fixed(tile) => return format!("roof_stair_{tile}"),
            Self::Roof => "roof",
            Self::HorizontalKryppers => "horizontal_kryppers",
            Self::Horizontal => "horizontal",
            Self::HorizontalByTexture => "horizontal_by_texture",
            Self::Vertical => "vertical",
            Self::Omni => "omni",
            Self::Rectangle => "rectangle",
        }
        .to_owned()
    }

    /// `getTextureIndex`.
    pub fn index(self, c: Ctx) -> u32 {
        let b = u32::from;
        match self {
            Self::HorizontalKryppers => match (c.left, c.right) {
                (false, false) => 0,
                (_, false) => 3,
                (false, _) => 2,
                _ => 1,
            },
            Self::Horizontal => b(c.right) + 2 * b(c.left),
            Self::HorizontalByTexture => b(c.left) + 2 * b(c.right),
            Self::Vertical => b(c.up) + 2 * b(c.down),
            Self::Rectangle => {
                let x = match (c.left, c.right) {
                    (true, true) => 2,
                    (true, false) => 3,
                    (false, true) => 1,
                    _ => 0,
                };
                let y = match (c.up, c.down) {
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, true) => 0,
                    _ => 3,
                };
                x + y * 4
            }
            Self::Omni => omni(c),
            Self::Roof => roof(c),
            Self::Fixed(tile) => tile,
        }
    }
}

/// `ROOF.getTextureIndex`.
fn roof(c: Ctx) -> u32 {
    let up_drops = c.down && !c.up && (c.left || c.right);
    let down_drops = !c.down && c.up && (c.left || c.right);
    let left_drops = !c.left && c.right && (c.up || c.down);
    let right_drops = c.left && !c.right && (c.up || c.down);
    if up_drops {
        if left_drops {
            return if c.bottom_right { 0 } else { 5 };
        }
        if right_drops {
            return if c.bottom_left { 2 } else { 5 };
        }
        return 1;
    }
    if down_drops {
        if left_drops {
            return if c.top_right { 8 } else { 5 };
        }
        if right_drops {
            return if c.top_left { 10 } else { 5 };
        }
        return 9;
    }
    if left_drops {
        return 4;
    }
    if right_drops {
        return 6;
    }
    if !c.up || !c.down || !c.left || !c.right {
        return 5;
    }
    if c.bottom_left && c.top_right {
        if c.top_left && !c.bottom_right {
            return 12;
        }
        if c.bottom_right && !c.top_left {
            return 15;
        }
        if !c.bottom_right && !c.top_left {
            return 7;
        }
    }
    if c.bottom_right && c.top_left {
        if c.top_right && !c.bottom_left {
            return 13;
        }
        if c.bottom_left && !c.top_right {
            return 14;
        }
        if !c.bottom_left && !c.top_right {
            return 11;
        }
    }
    5
}

/// `RoofBlockCTBehaviour.getStairMapping` read by `ROOF_STAIR.getTextureIndex`: an upright
/// stair's tile by its `shape` and `facing`.
fn roof_stair(shape: &str, facing: &str) -> u32 {
    const MAPPING: [[u32; 4]; 4] = [[1, 6, 9, 4], [14, 12, 13, 15], [2, 10, 8, 0], [5, 5, 5, 5]];
    // `get2DDataValue`, turned counterclockwise for the left shapes.
    let rot = match facing {
        "south" => 0,
        "west" => 1,
        "north" => 2,
        _ => 3,
    };
    let rot = if shape.ends_with("_left") {
        (rot + 3) % 4
    } else {
        rot
    };
    let kind = match shape {
        "straight" => 0,
        "inner_left" | "inner_right" => 1,
        _ => 2,
    };
    MAPPING[kind][rot]
}

/// `OMNIDIRECTIONAL.getTextureIndex`.
fn omni(c: Ctx) -> u32 {
    let (mut x, mut y): (i32, i32) = (0, 0);
    let borders = [c.up, c.down, c.left, c.right]
        .iter()
        .filter(|j| !**j)
        .count();
    if c.up {
        x += 1;
    }
    if c.down {
        x += 2;
    }
    if c.left {
        y += 1;
    }
    if c.right {
        y += 2;
    }
    if borders == 0 {
        if c.top_right {
            x += 1;
        }
        if c.top_left {
            x += 2;
        }
        if c.bottom_right {
            y += 2;
        }
        if c.bottom_left {
            y += 1;
        }
    }
    let i = i32::from;
    if borders == 1 {
        if !c.right && (c.top_left || c.bottom_left) {
            y = 4;
            x = -1 + i(c.bottom_left) + i(c.top_left) * 2;
        }
        if !c.left && (c.top_right || c.bottom_right) {
            y = 5;
            x = -1 + i(c.bottom_right) + i(c.top_right) * 2;
        }
        if !c.down && (c.top_left || c.top_right) {
            y = 6;
            x = -1 + i(c.top_left) + i(c.top_right) * 2;
        }
        if !c.up && (c.bottom_left || c.bottom_right) {
            y = 7;
            x = -1 + i(c.bottom_left) + i(c.bottom_right) * 2;
        }
    }
    if borders == 2
        && ((c.up && c.left && c.top_left)
            || (c.down && c.left && c.bottom_left)
            || (c.up && c.right && c.top_right)
            || (c.down && c.right && c.bottom_right))
    {
        x += 3;
    }
    (x + 8 * y) as u32
}

// Neighbour bits, in a face's directions.
const U: u8 = 1;
const UR: u8 = 2;
const R: u8 = 4;
const DR: u8 = 8;
const D: u8 = 16;
const DL: u8 = 32;
const L: u8 = 64;
const UL: u8 = 128;

/// The context a mask stands for: a corner joins only with both sides beside it, as Create's
/// `buildContext` tests it.
fn context(mask: u8) -> Ctx {
    let has = |b: u8| mask & b != 0;
    let (up, down, left, right) = (has(U), has(D), has(L), has(R));
    Ctx {
        up,
        down,
        left,
        right,
        top_left: up && left && has(UL),
        top_right: up && right && has(UR),
        bottom_left: down && left && has(DL),
        bottom_right: down && right && has(DR),
    }
}

/// Which faces a rule changes (`HorizontalCTBehaviour`: its shift on the sides, its
/// top shift on the top and bottom), by their direction in the world.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Faces {
    All,
    Sides,
    Ends,
    /// These faces, by their names in a rule's `faces`.
    Some(Vec<&'static str>),
}

/// How a block joins (`connectsTo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Join {
    /// The same block.
    Block,
    /// Any compatible casing appearance. The rule only joins the same block.
    Casing,
    /// The same block state: the same block in the same form (`state == other`, or the axis,
    /// shafts and sides Create compares).
    State,
    /// The same block (`state`: the same state) of the same multiblock
    /// (`ConnectivityHandler.isConnected`), by the connection group the glue publishes.
    Group { state: bool },
    /// `RoofBlockCTBehaviour.connectsTo`: a neighbour whose collision top is level with the
    /// block's and which sounds as copper (`connects`), or `connectsHigh`: for a bottom slab one
    /// higher, else one with collision above it, also beside the block on a side's two sides.
    Roof { bottom_slab: bool },
}

/// `block`'s faces showing `original` take `sheet` (Create's `_connected` sheet
/// path, under `block/`).
struct Rule {
    original: String,
    sheet: String,
    ty: CtType,
    faces: Faces,
    /// Create's `isBeingBlocked`: a neighbour whose face the same block covers doesn't join.
    seams: bool,
    /// The face's directions are its texture's (`orient: texture`), where Create turns them with
    /// the block (`getUpDirection`, `getRightDirection` and the reversed UVs of pillars,
    /// chassis, vaults and encased cogs), not a cube's.
    by_texture: bool,
    /// Create picks one of these sheets per position at random (`WeatheredIronWindowCTBehaviour`):
    /// a rule per sheet, all of the same `weight`, so that each position draws one of them.
    random: Vec<String>,
}

impl Rule {
    fn seams(mut self, seams: bool) -> Self {
        self.seams = seams;
        self
    }

    fn by_texture(mut self) -> Self {
        self.by_texture = true;
        self
    }
}

struct Plan {
    /// The start of its rules' file names.
    name: String,
    /// The block states it matches (`name:prop=value`, without `create:`).
    blocks: Vec<String>,
    join: Join,
    rules: Vec<Rule>,
}

fn rule(original: &str, sheet: &str, ty: CtType, faces: Faces) -> Rule {
    Rule {
        original: format!("create:block/{original}"),
        sheet: sheet.to_owned(),
        ty,
        faces,
        seams: true,
        by_texture: false,
        random: Vec::new(),
    }
}

const WOODS: [&str; 11] = [
    "oak", "spruce", "birch", "jungle", "acacia", "dark_oak", "mangrove", "crimson", "warped",
    "cherry", "bamboo",
];

const STONES: [&str; 14] = [
    "granite",
    "diorite",
    "andesite",
    "calcite",
    "dripstone",
    "deepslate",
    "tuff",
    "asurine",
    "crimsite",
    "limestone",
    "ochrum",
    "scorchia",
    "scoria",
    "veridium",
];

/// The faces whose direction is on `axis` (`true`) or not.
fn faces_of(axis: char, along: bool) -> Faces {
    match (axis, along) {
        ('x', true) => Faces::Some(vec!["east", "west"]),
        ('y', true) => Faces::Ends,
        ('z', true) => Faces::Some(vec!["north", "south"]),
        ('x', false) => Faces::Some(vec!["north", "south", "up", "down"]),
        ('y', false) => Faces::Sides,
        _ => Faces::Some(vec!["east", "west", "up", "down"]),
    }
}

/// The face on `axis` toward its positive (`true`) or negative end.
fn end_face(axis: char, positive: bool) -> &'static str {
    match (axis, positive) {
        ('x', true) => "east",
        ('x', false) => "west",
        ('y', true) => "up",
        ('y', false) => "down",
        ('z', true) => "south",
        _ => "north",
    }
}

/// The blocks whose sound type is `SoundType.COPPER`, which a roof joins at its own height
/// (`RoofBlockCTBehaviour.connects`).
const COPPER_SOUND: &[&str] = &[
    "create:andesite_bars",
    "create:andesite_ladder",
    "create:andesite_scaffolding",
    "create:black_valve_handle",
    "create:blue_valve_handle",
    "create:brass_bars",
    "create:brass_ladder",
    "create:brass_scaffolding",
    "create:brown_valve_handle",
    "create:copper_backtank",
    "create:copper_bars",
    "create:copper_casing",
    "create:copper_ladder",
    "create:copper_scaffolding",
    "create:copper_shingle_slab",
    "create:copper_shingle_stairs",
    "create:copper_shingles",
    "create:copper_table_cloth",
    "create:copper_tile_slab",
    "create:copper_tile_stairs",
    "create:copper_tiles",
    "create:copper_valve_handle",
    "create:creative_fluid_tank",
    "create:cyan_valve_handle",
    "create:encased_fluid_pipe",
    "create:exposed_copper_shingle_slab",
    "create:exposed_copper_shingle_stairs",
    "create:exposed_copper_shingles",
    "create:exposed_copper_tile_slab",
    "create:exposed_copper_tile_stairs",
    "create:exposed_copper_tiles",
    "create:factory_gauge",
    "create:fluid_pipe",
    "create:fluid_tank",
    "create:fluid_valve",
    "create:glass_fluid_pipe",
    "create:gray_valve_handle",
    "create:green_valve_handle",
    "create:hose_pulley",
    "create:item_drain",
    "create:light_blue_valve_handle",
    "create:light_gray_valve_handle",
    "create:lime_valve_handle",
    "create:magenta_valve_handle",
    "create:mechanical_pump",
    "create:orange_valve_handle",
    "create:oxidized_copper_shingle_slab",
    "create:oxidized_copper_shingle_stairs",
    "create:oxidized_copper_shingles",
    "create:oxidized_copper_tile_slab",
    "create:oxidized_copper_tile_stairs",
    "create:oxidized_copper_tiles",
    "create:pink_valve_handle",
    "create:placard",
    "create:portable_fluid_interface",
    "create:purple_valve_handle",
    "create:red_valve_handle",
    "create:smart_fluid_pipe",
    "create:spout",
    "create:steam_engine",
    "create:steam_whistle",
    "create:steam_whistle_extension",
    "create:waxed_copper_shingle_slab",
    "create:waxed_copper_shingle_stairs",
    "create:waxed_copper_shingles",
    "create:waxed_copper_tile_slab",
    "create:waxed_copper_tile_stairs",
    "create:waxed_copper_tiles",
    "create:waxed_exposed_copper_shingle_slab",
    "create:waxed_exposed_copper_shingle_stairs",
    "create:waxed_exposed_copper_shingles",
    "create:waxed_exposed_copper_tile_slab",
    "create:waxed_exposed_copper_tile_stairs",
    "create:waxed_exposed_copper_tiles",
    "create:waxed_oxidized_copper_shingle_slab",
    "create:waxed_oxidized_copper_shingle_stairs",
    "create:waxed_oxidized_copper_shingles",
    "create:waxed_oxidized_copper_tile_slab",
    "create:waxed_oxidized_copper_tile_stairs",
    "create:waxed_oxidized_copper_tiles",
    "create:waxed_weathered_copper_shingle_slab",
    "create:waxed_weathered_copper_shingle_stairs",
    "create:waxed_weathered_copper_shingles",
    "create:waxed_weathered_copper_tile_slab",
    "create:waxed_weathered_copper_tile_stairs",
    "create:waxed_weathered_copper_tiles",
    "create:weathered_copper_shingle_slab",
    "create:weathered_copper_shingle_stairs",
    "create:weathered_copper_shingles",
    "create:weathered_copper_tile_slab",
    "create:weathered_copper_tile_stairs",
    "create:weathered_copper_tiles",
    "create:white_valve_handle",
    "create:yellow_valve_handle",
    "minecraft:chiseled_copper",
    "minecraft:copper_bars",
    "minecraft:copper_block",
    "minecraft:copper_chest",
    "minecraft:copper_door",
    "minecraft:copper_trapdoor",
    "minecraft:cut_copper",
    "minecraft:cut_copper_slab",
    "minecraft:cut_copper_stairs",
    "minecraft:exposed_chiseled_copper",
    "minecraft:exposed_copper",
    "minecraft:exposed_copper_bars",
    "minecraft:exposed_copper_chest",
    "minecraft:exposed_copper_door",
    "minecraft:exposed_copper_trapdoor",
    "minecraft:exposed_cut_copper",
    "minecraft:exposed_cut_copper_slab",
    "minecraft:exposed_cut_copper_stairs",
    "minecraft:exposed_lightning_rod",
    "minecraft:lightning_rod",
    "minecraft:oxidized_chiseled_copper",
    "minecraft:oxidized_copper",
    "minecraft:oxidized_copper_bars",
    "minecraft:oxidized_copper_chest",
    "minecraft:oxidized_copper_door",
    "minecraft:oxidized_copper_trapdoor",
    "minecraft:oxidized_cut_copper",
    "minecraft:oxidized_cut_copper_slab",
    "minecraft:oxidized_cut_copper_stairs",
    "minecraft:oxidized_lightning_rod",
    "minecraft:waxed_chiseled_copper",
    "minecraft:waxed_copper_bars",
    "minecraft:waxed_copper_block",
    "minecraft:waxed_copper_chest",
    "minecraft:waxed_copper_door",
    "minecraft:waxed_copper_trapdoor",
    "minecraft:waxed_cut_copper",
    "minecraft:waxed_cut_copper_slab",
    "minecraft:waxed_cut_copper_stairs",
    "minecraft:waxed_exposed_chiseled_copper",
    "minecraft:waxed_exposed_copper",
    "minecraft:waxed_exposed_copper_bars",
    "minecraft:waxed_exposed_copper_chest",
    "minecraft:waxed_exposed_copper_door",
    "minecraft:waxed_exposed_copper_trapdoor",
    "minecraft:waxed_exposed_cut_copper",
    "minecraft:waxed_exposed_cut_copper_slab",
    "minecraft:waxed_exposed_cut_copper_stairs",
    "minecraft:waxed_exposed_lightning_rod",
    "minecraft:waxed_lightning_rod",
    "minecraft:waxed_oxidized_chiseled_copper",
    "minecraft:waxed_oxidized_copper",
    "minecraft:waxed_oxidized_copper_bars",
    "minecraft:waxed_oxidized_copper_chest",
    "minecraft:waxed_oxidized_copper_door",
    "minecraft:waxed_oxidized_copper_trapdoor",
    "minecraft:waxed_oxidized_cut_copper",
    "minecraft:waxed_oxidized_cut_copper_slab",
    "minecraft:waxed_oxidized_cut_copper_stairs",
    "minecraft:waxed_oxidized_lightning_rod",
    "minecraft:waxed_weathered_chiseled_copper",
    "minecraft:waxed_weathered_copper",
    "minecraft:waxed_weathered_copper_bars",
    "minecraft:waxed_weathered_copper_chest",
    "minecraft:waxed_weathered_copper_door",
    "minecraft:waxed_weathered_copper_trapdoor",
    "minecraft:waxed_weathered_cut_copper",
    "minecraft:waxed_weathered_cut_copper_slab",
    "minecraft:waxed_weathered_cut_copper_stairs",
    "minecraft:waxed_weathered_lightning_rod",
    "minecraft:weathered_chiseled_copper",
    "minecraft:weathered_copper",
    "minecraft:weathered_copper_bars",
    "minecraft:weathered_copper_chest",
    "minecraft:weathered_copper_door",
    "minecraft:weathered_copper_trapdoor",
    "minecraft:weathered_cut_copper",
    "minecraft:weathered_cut_copper_slab",
    "minecraft:weathered_cut_copper_stairs",
    "minecraft:weathered_lightning_rod",
];

/// Every block given connected textures, as Create registers them.
fn plans() -> Vec<Plan> {
    use CtType::*;
    let mut out = Vec::new();
    let mut plan = |name: &str, blocks: &[&str], join: Join, rules: Vec<Rule>| {
        out.push(Plan {
            name: name.to_owned(),
            blocks: blocks.iter().map(|b| (*b).to_owned()).collect(),
            join,
            rules,
        });
    };
    for casing in [
        "andesite_casing",
        "brass_casing",
        "copper_casing",
        "shadow_steel_casing",
        "refined_radiance_casing",
    ] {
        let sheet = format!("{casing}_connected");
        plan(
            casing,
            &[casing],
            Join::Casing,
            vec![rule(casing, &sheet, Omni, Faces::All)],
        );
    }
    plan(
        "railway_casing",
        &["railway_casing"],
        Join::Casing,
        vec![
            rule(
                "railway_casing_side",
                "railway_casing_side_connected",
                Omni,
                Faces::Sides,
            ),
            rule(
                "railway_casing",
                "railway_casing_connected",
                Omni,
                Faces::Ends,
            ),
        ],
    );
    // `EncasedCTBehaviour` and `CasingConnectivity`: an encased block's casing joins on the
    // faces its entry calls valid, those of another block of the same casing whose faces are
    // valid too. Here a block joins the same block in the same state (the same axis and
    // shafts), on the faces that state makes valid.
    for (casing, kinds) in [("andesite_casing", "andesite"), ("brass_casing", "brass")] {
        let sheet = format!("{casing}_connected");
        let shaft = format!("{kinds}_encased_shaft");
        for axis in ['x', 'y', 'z'] {
            // `encasedShaft`: the faces off the shaft's axis.
            let state = format!("{shaft}:axis={axis}");
            plan(
                &format!("{shaft}_{axis}"),
                &[&state],
                Join::State,
                vec![rule(casing, &sheet, Omni, faces_of(axis, false))],
            );
            // `encasedCogwheelBase`: the faces on the cog's axis without a shaft.
            for cog in [
                format!("{kinds}_encased_cogwheel"),
                format!("{kinds}_encased_large_cogwheel"),
            ] {
                for (positive, prop) in [(true, "top_shaft"), (false, "bottom_shaft")] {
                    let state = format!("{cog}:axis={axis}:{prop}=false");
                    plan(
                        &format!("{cog}_{axis}_{prop}"),
                        &[&state],
                        Join::State,
                        vec![
                            rule(
                                casing,
                                &sheet,
                                Omni,
                                Faces::Some(vec![end_face(axis, positive)]),
                            )
                            // `EncasedCogCTBehaviour.reverseUVs`: a horizontal cog's positive faces
                            // read their turned texture.
                            .by_texture(),
                        ],
                    );
                }
            }
            // `EncasedCogCTBehaviour`: a small cog's sides show the cog through their slit,
            // joined along it to the same cog on the same axis. Create turns the sheet by the
            // face (`VERTICAL` on some, `HORIZONTAL` on others, and reversed UVs) so that its
            // slit runs along the texture's width: there it is one row.
            let cog = format!("{kinds}_encased_cogwheel");
            let side = format!("{kinds}_encased_cogwheel_side");
            let state = format!("{cog}:axis={axis}");
            plan(
                &format!("{cog}_{axis}_sides"),
                &[&state],
                Join::State,
                vec![
                    rule(
                        &side,
                        &format!("{side}_connected"),
                        HorizontalByTexture,
                        faces_of(axis, false),
                    )
                    .seams(false)
                    .by_texture(),
                ],
            );
        }
    }
    // The gearbox: the faces on its axis.
    for axis in ['x', 'y', 'z'] {
        let state = format!("gearbox:axis={axis}");
        plan(
            &format!("gearbox_{axis}"),
            &[&state],
            Join::State,
            vec![rule(
                "andesite_casing",
                "andesite_casing_connected",
                Omni,
                faces_of(axis, true),
            )],
        );
    }
    // The encased fluid pipe: each face without a pipe through it.
    for face in ["north", "south", "east", "west", "up", "down"] {
        let state = format!("encased_fluid_pipe:{face}=false");
        plan(
            &format!("encased_fluid_pipe_{face}"),
            &[&state],
            Join::State,
            vec![rule(
                "copper_casing",
                "copper_casing_connected",
                Omni,
                Faces::Some(vec![face]),
            )],
        );
    }
    let glass = "palettes/framed_glass";
    let framed = |faces| rule(glass, "palettes/framed_glass_connected", Omni, faces);
    let horizontal = |faces| {
        rule(
            glass,
            "palettes/horizontal_framed_glass_connected",
            HorizontalKryppers,
            faces,
        )
    };
    let vertical = |faces| {
        rule(
            glass,
            "palettes/vertical_framed_glass_connected",
            Vertical,
            faces,
        )
    };
    plan(
        "framed_glass",
        &["framed_glass"],
        Join::Block,
        vec![framed(Faces::All)],
    );
    plan(
        "horizontal_framed_glass",
        &["horizontal_framed_glass"],
        Join::Block,
        vec![horizontal(Faces::Sides), framed(Faces::Ends)],
    );
    plan(
        "vertical_framed_glass",
        &["vertical_framed_glass"],
        Join::Block,
        vec![vertical(Faces::Sides)],
    );
    plan(
        "framed_glass_pane",
        &["framed_glass_pane"],
        Join::Block,
        vec![framed(Faces::All).seams(false)],
    );
    plan(
        "horizontal_framed_glass_pane",
        &["horizontal_framed_glass_pane"],
        Join::Block,
        vec![horizontal(Faces::All).seams(false)],
    );
    plan(
        "vertical_framed_glass_pane",
        &["vertical_framed_glass_pane"],
        Join::Block,
        vec![vertical(Faces::All).seams(false)],
    );
    // `TrapdoorCTBehaviour`: framed glass, joined to the same trapdoor lying or standing the
    // same way (`TrainTrapdoorBlock.isConnected`).
    plan(
        "framed_glass_trapdoor",
        &["framed_glass_trapdoor"],
        Join::State,
        vec![framed(Faces::All).seams(false)],
    );
    let mut window = |name: &str, ty: CtType| {
        let tex = format!("palettes/{name}");
        let sheet = format!("palettes/{name}_connected");
        plan(
            name,
            &[name],
            Join::Block,
            vec![rule(&tex, &sheet, ty, Faces::Sides)],
        );
        let pane = format!("{name}_pane");
        plan(
            &pane,
            &[&pane],
            Join::Block,
            vec![rule(&tex, &sheet, ty, Faces::All).seams(false)],
        );
    };
    for wood in WOODS {
        window(&format!("{wood}_window"), Vertical);
    }
    window("ornate_iron_window", Vertical);
    window("industrial_iron_window", Rectangle);
    // `WeatheredIronWindowCTBehaviour` and its pane's: each side (never the top or bottom) takes
    // one of four sheets at random.
    let weathered = |faces| {
        let mut r = rule("palettes/weathered_iron_window", "", Rectangle, faces);
        r.random = (1..=4)
            .map(|k| format!("palettes/weathered_iron_window_{k}_connected"))
            .collect();
        r
    };
    plan(
        "weathered_iron_window",
        &["weathered_iron_window"],
        Join::Block,
        vec![weathered(Faces::Sides)],
    );
    plan(
        "weathered_iron_window_pane",
        &["weathered_iron_window_pane"],
        Join::Block,
        vec![weathered(Faces::Sides).seams(false)],
    );
    for stone in STONES {
        let layered = format!("palettes/stone_types/layered/{stone}_cut_layered");
        let pillar = format!("palettes/stone_types/pillar/{stone}_cut_pillar");
        let cap = format!("palettes/stone_types/cap/{stone}_cut_cap");
        let block = format!("layered_{stone}");
        plan(
            &block,
            &[&block],
            Join::Block,
            vec![
                rule(
                    &layered,
                    &format!("{layered}_connected"),
                    HorizontalKryppers,
                    Faces::Sides,
                ),
                rule(&cap, &format!("{cap}_connected"), Omni, Faces::Ends),
            ],
        );
        // `RotatedPillarCTBehaviour`: the pillar's sides and caps turned with its axis, as its
        // turned `cube_column` model is, joined only within the column's group: a column of the
        // same pillar level with it (`ConnectedPillarBlock`, `decor::pillars` in the glue).
        let block = format!("{stone}_pillar");
        plan(
            &block,
            &[&block],
            Join::Group { state: false },
            vec![
                rule(
                    &pillar,
                    &format!("{pillar}_connected"),
                    Rectangle,
                    Faces::All,
                )
                .seams(false)
                .by_texture(),
                rule(&cap, &format!("{cap}_connected"), Omni, Faces::All).by_texture(),
            ],
        );
    }
    // `MetalScaffoldingCTBehaviour`: a horizontal scaffolding's (`bottom`) outside and inside
    // in rows, its casing top joined like the casing; only bottom scaffolding joins (the same
    // state: horizontal scaffolding are all at the template's distance 7, as they never fall).
    for metal in ["andesite", "brass", "copper"] {
        let block = format!("{metal}_scaffolding");
        let state = format!("{block}:bottom=true");
        let side = format!("scaffold/{metal}_scaffold");
        let inside = format!("scaffold/{metal}_scaffold_inside");
        let casing = format!("{metal}_casing");
        plan(
            &block,
            &[&state],
            Join::State,
            vec![
                rule(
                    &side,
                    &format!("{side}_connected"),
                    Horizontal,
                    Faces::Sides,
                )
                .seams(false),
                rule(
                    &inside,
                    &format!("{inside}_connected"),
                    Horizontal,
                    Faces::Sides,
                )
                .seams(false),
                rule(&casing, &format!("{casing}_connected"), Omni, Faces::Ends),
            ],
        );
    }
    // `ChassisCTBehaviour`: the sides joined to the same chassis, the ends (sticky or not) too
    // unless covered, turned with the chassis' axis.
    for (block, side) in [
        ("linear_chassis", "linear_chassis_side"),
        ("secondary_linear_chassis", "secondary_linear_chassis_side"),
    ] {
        let end = |t: &str| rule(t, &format!("{t}_connected"), Omni, Faces::All).by_texture();
        plan(
            block,
            &[block],
            Join::Block,
            vec![
                rule(side, &format!("{side}_connected"), Omni, Faces::All)
                    .seams(false)
                    .by_texture(),
                end("linear_chassis_end"),
                end("linear_chassis_end_sticky"),
            ],
        );
    }
    // `GirderCTBehaviour`: a lone pole's sides, joined to the poles above and below.
    plan(
        "metal_girder",
        &["metal_girder:x=false:z=false"],
        Join::Block,
        vec![
            rule(
                "girder_pole_side",
                "girder_pole_side_connected",
                Vertical,
                Faces::Sides,
            )
            .seams(false)
            .by_texture(),
        ],
    );
    // `ItemVaultCTBehaviour`: each face's sheet of the vault's size (a large vault's when it is
    // 3 wide, else the medium one's), joined to the same vault block in the same state of the
    // same vault.
    for (large, size) in [(false, "medium"), (true, "large")] {
        let state = format!("item_vault:large={large}");
        let rules = ["front", "side", "top", "bottom"]
            .iter()
            .map(|face| {
                let original = format!("vault/vault_{face}_small");
                rule(
                    &original,
                    &format!("vault/vault_{face}_{size}"),
                    Rectangle,
                    Faces::All,
                )
                .seams(false)
                .by_texture()
            })
            .collect();
        plan(
            &format!("item_vault_{size}"),
            &[&state],
            Join::Group { state: true },
            rules,
        );
    }
    // `FluidTankCTBehaviour` (`HorizontalCTBehaviour` of `RECTANGLE` sheets): the sides', the
    // top's and the inside's sheets, joined to the same tank block of the same tank.
    for (block, side, top, inner) in [
        (
            "fluid_tank",
            "fluid_tank",
            "fluid_tank_top",
            "fluid_tank_inner",
        ),
        (
            "creative_fluid_tank",
            "creative_fluid_tank",
            "creative_casing",
            "creative_casing",
        ),
    ] {
        let mut rules = vec![
            rule(side, &format!("{side}_connected"), Rectangle, Faces::Sides),
            rule(top, &format!("{top}_connected"), Rectangle, Faces::Ends),
        ];
        if inner != top {
            rules.push(rule(
                inner,
                &format!("{inner}_connected"),
                Rectangle,
                Faces::Ends,
            ));
        }
        plan(block, &[block], Join::Group { state: false }, rules);
    }
    // `BrassTunnelCTBehaviour`: the T and cross tunnels' tops, joined to the tunnels of their
    // row (the glue's group); the straight ones show their plain top without distribution.
    plan(
        "brass_tunnel",
        &[
            "brass_tunnel:shape=t_left",
            "brass_tunnel:shape=t_right",
            "brass_tunnel:shape=cross",
        ],
        Join::Group { state: false },
        vec![
            rule(
                "tunnel/brass_tunnel_top",
                "tunnel/brass_tunnel_top_connected",
                Vertical,
                Faces::Some(vec!["up"]),
            )
            .seams(false)
            .by_texture(),
        ],
    );
    // `RoofBlockCTBehaviour` on the tops of Create's copper shingles and tiles: an upright
    // stair takes one tile by its shape (`ROOF_STAIR`), the rest join by height (`ROOF`).
    for waxed in ["", "waxed_"] {
        for weather in ["", "exposed_", "weathered_", "oxidized_"] {
            for (kind, piece) in [("shingles", "shingle"), ("tiles", "tile")] {
                let top = format!("copper/{weather}copper_roof_top");
                let sheet = format!("copper/{weather}copper_{kind}_top_connected");
                let name = format!("{waxed}{weather}copper_{kind}");
                let slab = format!("{waxed}{weather}copper_{piece}_slab");
                let stairs = format!("{waxed}{weather}copper_{piece}_stairs");
                let up = || Faces::Some(vec!["up"]);
                plan(
                    &name,
                    &[
                        &name,
                        &format!("{slab}:type=double"),
                        &format!("{slab}:type=top"),
                        &format!("{stairs}:half=top"),
                    ],
                    Join::Roof { bottom_slab: false },
                    vec![rule(&top, &sheet, Roof, up()).seams(false)],
                );
                plan(
                    &slab,
                    &[&format!("{slab}:type=bottom")],
                    Join::Roof { bottom_slab: true },
                    vec![rule(&top, &sheet, Roof, up()).seams(false)],
                );
                let mut by_tile: BTreeMap<u32, Vec<String>> = BTreeMap::new();
                for shape in [
                    "straight",
                    "inner_left",
                    "inner_right",
                    "outer_left",
                    "outer_right",
                ] {
                    for facing in ["north", "south", "west", "east"] {
                        by_tile
                            .entry(roof_stair(shape, facing))
                            .or_default()
                            .push(format!(
                                "{stairs}:half=bottom:shape={shape}:facing={facing}"
                            ));
                    }
                }
                for (tile, states) in by_tile {
                    let states: Vec<&str> = states.iter().map(String::as_str).collect();
                    plan(
                        &format!("{stairs}_{tile}"),
                        &states,
                        Join::Block,
                        vec![rule(&top, &sheet, Fixed(tile), up()).seams(false)],
                    );
                }
            }
        }
    }
    out
}

/// A rule's faces by their names in a rule's `faces`.
fn rule_faces(rule: &Rule) -> Vec<&'static str> {
    match &rule.faces {
        Faces::All => vec!["all"],
        Faces::Sides => vec!["sides"],
        Faces::Ends => vec!["up", "down"],
        Faces::Some(names) => names.clone(),
    }
}

/// A plan's block entry as a rule names it: `name:prop=value` becomes a block with that state.
fn native_block(b: &str) -> serde_json::Value {
    let mut parts = b.split(':');
    let block = format!("create:{}", parts.next().unwrap_or_default());
    let state: serde_json::Map<String, serde_json::Value> = parts
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_owned(), json!([v])))
        .collect();
    if state.is_empty() {
        json!(block)
    } else {
        json!({ "block": block, "state": state })
    }
}

/// The rules, their shared tables and the sheets they draw from. The outcomes use exactly
/// Create's context and sheet index; only ids and neighbour tests are written.
pub(super) fn native_assets() -> (BTreeMap<String, Vec<u8>>, BTreeSet<String>) {
    let mut files = BTreeMap::new();
    let mut sprites = BTreeSet::new();
    for plan in plans() {
        let group = matches!(plan.join, Join::Group { .. });
        let connect = match plan.join {
            Join::Block | Join::Casing | Join::Group { state: false } => json!("block"),
            Join::State | Join::Group { state: true } => json!("state"),
            Join::Roof { bottom_slab } => {
                let high = if bottom_slab { "higher" } else { "above" };
                let mut height = json!({ "same": true, "side": true, "of": COPPER_SOUND });
                height[high] = json!(true);
                json!({ "height": height })
            }
        };
        for (i, rule) in plan.rules.into_iter().enumerate() {
            let faces = rule_faces(&rule);
            let table = if rule.seams {
                rule.ty.name()
            } else {
                format!("{}_uncovered", rule.ty.name())
            };
            files
                .entry(format!(
                    "assets/create/sunrise/connected_tables/{table}.json"
                ))
                .or_insert_with(|| {
                    let grid = rule.ty.sheet_size();
                    let tests: &[(&str, u8)] = match rule.ty {
                        CtType::Horizontal
                        | CtType::HorizontalKryppers
                        | CtType::HorizontalByTexture => &[("left", L), ("right", R)],
                        CtType::Vertical => &[("up", U), ("down", D)],
                        CtType::Rectangle => &[("up", U), ("right", R), ("down", D), ("left", L)],
                        CtType::Fixed(_) => &[],
                        CtType::Omni | CtType::Roof => &[
                            ("up", U),
                            ("up_right", UR),
                            ("right", R),
                            ("down_right", DR),
                            ("down", D),
                            ("down_left", DL),
                            ("left", L),
                            ("up_left", UL),
                        ],
                    };
                    let tiles: Vec<_> = (0..1 << tests.len())
                        .map(|outcome| {
                            let mask = tests
                                .iter()
                                .enumerate()
                                .filter(|(bit, _)| outcome & (1 << bit) != 0)
                                .fold(0, |mask, (_, (_, offset))| mask | offset);
                            rule.ty.index(context(mask))
                        })
                        .collect();
                    crate::pretty(&json!({
                        "tests": tests.iter().map(|(name, _)| name).collect::<Vec<_>>(),
                        "cover": rule.seams,
                        "grid": [grid, grid],
                        "tiles": tiles,
                    }))
                });
            let sheets: Vec<(String, Option<usize>)> = if rule.random.is_empty() {
                vec![(rule.sheet.clone(), None)]
            } else {
                rule.random
                    .iter()
                    .enumerate()
                    .map(|(k, sheet)| (sheet.clone(), Some(k)))
                    .collect()
            };
            for (sheet, pick) in sheets {
                let sheet = format!("create:block/{sheet}");
                sprites.insert(sheet.clone());
                let mut file = json!({
                    "method": "table",
                    "blocks": plan.blocks.iter().map(|b| native_block(b)).collect::<Vec<_>>(),
                    "sprites": [rule.original],
                    "faces": faces,
                    "connect": connect,
                    "sheet": sheet,
                    "table": table,
                });
                if group {
                    file["connect_group"] = json!(true);
                }
                if rule.by_texture {
                    file["orient"] = json!("texture");
                }
                let name = match pick {
                    Some(k) => {
                        file["weight"] = json!(1);
                        format!("{}_{i}_{k}", plan.name)
                    }
                    None => format!("{}_{i}", plan.name),
                };
                files.insert(
                    format!("assets/create/sunrise/connected/{name}.json"),
                    crate::pretty(&file),
                );
            }
        }
    }
    (files, sprites)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(mask: u8) -> Ctx {
        context(mask)
    }

    #[test]
    fn sunrise_tables_keep_create_s_face_directions() {
        let (files, _) = native_assets();
        let table = |name| {
            serde_json::from_slice::<serde_json::Value>(
                &files[&format!("assets/create/sunrise/connected_tables/{name}.json")],
            )
            .unwrap()
        };
        let horizontal = table("horizontal_kryppers");
        assert_eq!(horizontal["tests"], json!(["left", "right"]));
        assert_eq!(horizontal["tiles"], json!([0, 3, 2, 1]));
        let vertical = table("vertical");
        assert_eq!(vertical["tests"], json!(["up", "down"]));
        assert_eq!(vertical["tiles"], json!([0, 1, 2, 3]));
        let omni = table("omni");
        assert_eq!(omni["tiles"][0x82], json!(0)); // two unsupported diagonal neighbours
        assert_eq!(omni["tiles"][0xff], json!(54));
        assert_eq!(omni["cover"], json!(true));
        let pane = table("omni_uncovered");
        assert_eq!(pane["cover"], json!(false));
        let by_texture = table("horizontal_by_texture_uncovered");
        assert_eq!(by_texture["tests"], json!(["left", "right"]));
        assert_eq!(by_texture["tiles"], json!([0, 1, 2, 3]));
    }

    #[test]
    fn rules_name_the_block_texture_faces_and_join() {
        let (files, sheets) = native_assets();
        let rule = |name: &str| {
            serde_json::from_slice::<serde_json::Value>(
                &files[&format!("assets/create/sunrise/connected/{name}.json")],
            )
            .unwrap()
        };
        let casing = rule("andesite_casing_0");
        assert_eq!(casing["blocks"], json!(["create:andesite_casing"]));
        assert_eq!(casing["sprites"], json!(["create:block/andesite_casing"]));
        assert_eq!(casing["faces"], json!(["all"]));
        assert_eq!(casing["connect"], json!("block"));
        assert_eq!(
            casing["sheet"],
            json!("create:block/andesite_casing_connected")
        );
        assert_eq!(casing["table"], json!("omni"));
        // An encased shaft joins its own state on the faces off its axis.
        let shaft = rule("andesite_encased_shaft_x_0");
        assert_eq!(
            shaft["blocks"],
            json!([{ "block": "create:andesite_encased_shaft", "state": { "axis": ["x"] } }])
        );
        assert_eq!(shaft["connect"], json!("state"));
        assert_eq!(shaft["faces"], json!(["north", "south", "up", "down"]));
        // A pillar's sides read its turned texture.
        let pillar = rule("granite_pillar_0");
        assert_eq!(pillar["orient"], json!("texture"));
        assert_eq!(pillar["table"], json!("rectangle_uncovered"));
        let pipe = rule("encased_fluid_pipe_up_0");
        assert_eq!(pipe["faces"], json!(["up"]));
        // The weathered window: a rule of equal weight per sheet, on its sides.
        for k in 0..4 {
            let random = rule(&format!("weathered_iron_window_0_{k}"));
            assert_eq!(random["weight"], json!(1));
            assert_eq!(random["faces"], json!(["sides"]));
            let sheet = format!(
                "create:block/palettes/weathered_iron_window_{}_connected",
                k + 1
            );
            assert_eq!(random["sheet"], json!(sheet));
            assert!(sheets.contains(&sheet));
        }
        assert!(
            !files.contains_key("assets/create/sunrise/connected/weathered_iron_window_0.json")
        );
        assert!(sheets.contains("create:block/brass_casing_connected"));
    }

    #[test]
    fn omni_reads_create_s_sheet() {
        // Alone: Create's top-left tile; all four sides and no corner: (3, 3); joined all round
        // with every corner: (6, 6), the sheet's plain middle.
        assert_eq!(CtType::Omni.index(ctx(0)), 0);
        assert_eq!(CtType::Omni.index(ctx(U | R | D | L)), 3 + 8 * 3);
        assert_eq!(CtType::Omni.index(ctx(0xff)), 6 + 8 * 6);
        // Joined up only: column 1 of row 0; down only: column 2; left only: row 1.
        assert_eq!(CtType::Omni.index(ctx(U)), 1);
        assert_eq!(CtType::Omni.index(ctx(D)), 2);
        assert_eq!(CtType::Omni.index(ctx(L)), 8);
        // Up and left with the corner between: (1 + 3, 1).
        assert_eq!(CtType::Omni.index(ctx(U | L | UL)), 4 + 8);
        // Three sides (not right) and the top-left corner: row 4, column 1.
        assert_eq!(CtType::Omni.index(ctx(U | D | L | UL)), 1 + 8 * 4);
    }

    #[test]
    fn a_corner_joins_only_beside_two_joined_sides() {
        assert_eq!(ctx(UL), Ctx::default());
        assert!(!ctx(U | UL).top_left);
        assert!(ctx(U | L | UL).top_left);
    }

    #[test]
    fn straight_types() {
        use CtType::*;
        let side = |l, r| Ctx {
            left: l,
            right: r,
            ..Ctx::default()
        };
        assert_eq!(HorizontalKryppers.index(side(false, false)), 0);
        assert_eq!(HorizontalKryppers.index(side(true, true)), 1);
        assert_eq!(HorizontalKryppers.index(side(false, true)), 2);
        assert_eq!(HorizontalKryppers.index(side(true, false)), 3);
        let col = |u, d| Ctx {
            up: u,
            down: d,
            ..Ctx::default()
        };
        assert_eq!(Vertical.index(col(true, false)), 1);
        assert_eq!(Vertical.index(col(false, true)), 2);
        // A lone rectangle tile is (0, 3); joined all four ways (2, 1).
        assert_eq!(Rectangle.index(Ctx::default()), 12);
        assert_eq!(Rectangle.index(ctx(U | R | D | L)), 2 + 4);
    }

    #[test]
    fn horizontal_sheets_by_create_and_by_texture() {
        // `HORIZONTAL`: joined right is the second tile; read by texture, joined left is.
        let side = |l, r| Ctx {
            left: l,
            right: r,
            ..Ctx::default()
        };
        assert_eq!(CtType::Horizontal.index(side(false, true)), 1);
        assert_eq!(CtType::HorizontalByTexture.index(side(true, false)), 1);
        assert_eq!(CtType::HorizontalByTexture.index(side(true, true)), 3);
    }

    #[test]
    fn a_roof_drops_where_one_side_is_open() {
        let c = |up, down, left, right| Ctx {
            up,
            down,
            left,
            right,
            ..Ctx::default()
        };
        assert_eq!(roof(c(false, false, false, false)), 5);
        assert_eq!(roof(c(false, true, true, true)), 1);
        assert_eq!(roof(c(true, false, true, true)), 9);
        assert_eq!(roof(c(true, true, false, true)), 4);
        assert_eq!(roof(c(true, true, true, false)), 6);
        assert_eq!(roof(c(false, true, false, true)), 5);
        let corner = Ctx {
            bottom_right: true,
            ..c(false, true, false, true)
        };
        assert_eq!(roof(corner), 0);
        let full = Ctx {
            top_left: true,
            top_right: true,
            bottom_left: true,
            bottom_right: true,
            ..c(true, true, true, true)
        };
        assert_eq!(roof(full), 5);
        assert_eq!(
            roof(Ctx {
                top_left: false,
                bottom_right: false,
                ..full
            }),
            7
        );
    }

    #[test]
    fn a_roof_stair_takes_its_tile_by_shape_and_facing() {
        assert_eq!(roof_stair("straight", "south"), 1);
        assert_eq!(roof_stair("straight", "east"), 4);
        assert_eq!(roof_stair("inner_right", "north"), 13);
        assert_eq!(roof_stair("inner_left", "north"), 12);
        assert_eq!(roof_stair("outer_right", "west"), 10);
        assert_eq!(roof_stair("outer_left", "south"), 0);
    }
}
