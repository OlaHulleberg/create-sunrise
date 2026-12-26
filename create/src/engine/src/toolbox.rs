//! Toolboxes (`ToolboxBlockEntity`, `ToolboxInventory`): eight compartments of four stacks
//! (`STACKS_PER_COMPARTMENT`), 32 slots, kept as a container a player opens and hoppers use.
//! Horizon's mod menus are vanilla slot grids: the container has 36 slots for a four-row grid, the
//! four past Create's 32 are hidden from the menu and from hoppers, and the screen shows each
//! compartment by its first stack, as Create's does (its other stacks are filled by hoppers and
//! the screen's deposit button, not by clicks: a slot holds one stack, not a compartment's 256).

use crate::config::Server;
use crate::elevator::Lerped;

/// `ToolboxInventory.STACKS_PER_COMPARTMENT`.
pub const STACKS_PER_COMPARTMENT: usize = 4;
/// Create's slots: 8 compartments.
pub const STORED: usize = 8 * STACKS_PER_COMPARTMENT;
/// The container's slots: as many as a `minecraft:generic_9x4` menu's.
pub const SLOTS: usize = 36;
/// The menu the container opens.
pub const MENU: &str = "create:toolbox";

/// The screen (`ToolboxScreen`): the toolbox's background (`AllGuiTextures.TOOLBOX`, 188 x 171)
/// 30 px in from the window's left, the player's inventory (`PLAYER_INVENTORY`, 176 x 108)
/// overlapping its last 24 px, the player's slots from (8, 165) (`addPlayerSlots(8, 165)`).
pub const SCREEN_WIDTH: f32 = 30.0 + BACKGROUND[0];
pub const SCREEN_HEIGHT: f32 = BACKGROUND[1] + 108.0 - 24.0;
pub const INVENTORY_Y: f32 = 165.0;
pub const INVENTORY_X: f32 = 8.0;
/// `AllGuiTextures.TOOLBOX`'s size.
pub const BACKGROUND: [f32; 2] = [188.0, 171.0];

/// Where the screen shows container slot `slot` (`ToolboxMenu.addSlots`): each compartment's
/// first stack is its one visible slot, round the toolbox's picture; its other three stacks and
/// the slots past Create's 32 are hidden (Create's sit at -10000).
pub fn slot_position(slot: usize) -> Option<[f32; 2]> {
    const X: [f32; 8] = [79.0, 112.0, 145.0, 151.0, 145.0, 112.0, 79.0, 73.0];
    const Y: [f32; 8] = [37.0, 31.0, 37.0, 70.0, 103.0, 109.0, 103.0, 70.0];
    if slot >= STORED || !slot.is_multiple_of(STACKS_PER_COMPARTMENT) {
        return None;
    }
    let compartment = slot / STACKS_PER_COMPARTMENT;
    Some([X[compartment], Y[compartment]])
}

/// `ToolboxHandler.validationTimer`: equipped slots are checked against their toolbox this often.
pub const VALIDATION: u64 = 20;
/// `RadialToolboxMenu`'s centre (unequip) and deposit choices.
pub const UNEQUIP: i32 = -5;
pub const DEPOSIT: i32 = -7;

/// `Item.canFitInsideContainerItems`: false for shulker boxes, toolboxes
/// (`UncontainableBlockItem`), packages and minecart contraptions
/// (`minecartContraptionInContainers`, off by default).
pub fn fits_inside_container_items(item: &str, rules: &Server) -> bool {
    let carts = rules.minecart_contraption_in_containers;
    !(item.ends_with("shulker_box")
        || item.starts_with("create:") && item.ends_with("_toolbox")
        || crate::package::is_package(item)
        || !carts
            && matches!(
                item,
                "create:minecart_contraption"
                    | "create:furnace_minecart_contraption"
                    | "create:chest_minecart_contraption"
            ))
}

/// `ToolboxHandler.distance`: the squared distance from a player at `at` to the toolbox at
/// `pos` (its middle, at its bottom).
pub fn distance(at: [f64; 3], pos: [i32; 3]) -> f64 {
    let d = [
        at[0] - (f64::from(pos[0]) + 0.5),
        at[1] - f64::from(pos[1]),
        at[2] - (f64::from(pos[2]) + 0.5),
    ];
    d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
}

/// `ToolboxHandler.withinRange`, `range` being `toolboxRange`.
pub fn in_range(at: [f64; 3], pos: [i32; 3], range: i32) -> bool {
    distance(at, pos) < f64::from(range) * f64::from(range)
}

/// `tickPlayers`: an equipped hotbar slot is kept at half its stack size (rounded up).
pub fn target_amount(max_stack: u32) -> u32 {
    max_stack.div_ceil(2)
}

/// `RadialToolboxMenu.renderWindow`: the ring slot under the mouse, `d` from the screen's
/// middle (none within 5 pixels or 100 and more away). Slot 0 is up and to the left of the
/// top, going clockwise.
pub fn hovered(d: [f32; 2]) -> Option<usize> {
    let distance = d[0] * d[0] + d[1] * d[1];
    if !(distance > 25.0 && distance < 10000.0) {
        return None;
    }
    let deg = d[1].atan2(d[0]).to_degrees();
    let v = (deg + 360.0 + 180.0 - 22.5).floor() as i32;
    Some((v.rem_euclid(360) / 45) as usize)
}

/// Where ring slot `slot` sits from the middle (`rotateZDegrees(slot * 45 - 45)`, 40 out).
pub fn ring_offset(slot: usize, out: f32) -> [f32; 2] {
    let a = ((slot as f32) * 45.0 - 45.0).to_radians();
    // (0, -out) turned by `a`.
    [out * a.sin(), -out * a.cos()]
}

/// A sound a toolbox's lid makes (`ToolboxBlockEntity.tickAudio`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    LatchOpen,
    LidOpen,
    LidClose,
    LatchClose,
}

/// A toolbox's `lid` and `drawers` on a client, 0 shut and 1 open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lid {
    lid: Lerped,
    drawers: Lerped,
}

impl Lid {
    /// `ToolboxBlockEntity.tick` on a client, with (`open`) or without players looking in: the
    /// sounds it makes, then the lid a fifth of the way on and the drawers a fifth of what is left.
    pub fn tick(&mut self, open: bool) -> [Option<Sound>; 2] {
        let sounds = if self.lid.settled() {
            if open && self.lid.target == 0.0 {
                [Some(Sound::LatchOpen), Some(Sound::LidOpen)]
            } else if !open && self.lid.target == 1.0 {
                [Some(Sound::LidClose), None]
            } else {
                [None; 2]
            }
        } else if !open
            && self.lid.target == 0.0
            && self.lid.previous > 1.0 / 16.0
            && self.lid.value < 1.0 / 16.0
        {
            [Some(Sound::LatchClose), None]
        } else {
            [None; 2]
        };
        let target = if open { 1.0 } else { 0.0 };
        self.lid.chase(target, 0.2, true);
        self.drawers.chase(target, 0.2, false);
        self.lid.tick();
        self.drawers.tick();
        sounds
    }

    /// The lid and the drawers at `partial` of the frame.
    pub fn at(&self, partial: f32) -> (f32, f32) {
        (self.lid.at(partial), self.drawers.at(partial))
    }

    /// Whether both are still, where `open` has them.
    pub fn at_rest(&self, open: bool) -> bool {
        let target = if open { 1.0 } else { 0.0 };
        [self.lid, self.drawers]
            .iter()
            .all(|l| l.target == target && l.settled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lid_opens_for_a_player_and_shuts_after_the_last() {
        let mut l = Lid::default();
        assert!(l.at_rest(false) && !l.at_rest(true));
        assert_eq!(l.tick(false), [None; 2]);
        assert_eq!(l.tick(true), [Some(Sound::LatchOpen), Some(Sound::LidOpen)]);
        assert_eq!(l.at(1.0), (0.2, 0.2));
        assert_eq!(l.tick(true), [None; 2]);
        // The lid goes on evenly, the drawers slower and slower.
        let (lid, drawers) = l.at(1.0);
        assert!((lid - 0.4).abs() < 1e-6 && (drawers - 0.36).abs() < 1e-6);
        let ticks = |l: &mut Lid, open: bool| {
            (0..100)
                .find(|_| l.tick(open) != [None; 2] || l.at_rest(open))
                .unwrap()
        };
        assert!(ticks(&mut l, true) < 60);
        let (lid, drawers) = l.at(0.5);
        assert!(lid == 1.0 && (drawers - 1.0).abs() < 1e-4);
        assert_eq!(l.tick(false), [Some(Sound::LidClose), None]);
        let heard: Vec<Sound> = (0..80).flat_map(|_| l.tick(false)).flatten().collect();
        assert_eq!(heard, [Sound::LatchClose]);
        assert!(l.at_rest(false));
    }

    #[test]
    fn shulker_boxes_toolboxes_packages_and_carts_do_not_fit_in_a_toolbox() {
        for item in [
            "minecraft:shulker_box",
            "minecraft:red_shulker_box",
            "create:brown_toolbox",
            "create:cardboard_package_10x8",
            "create:minecart_contraption",
        ] {
            assert!(
                !fits_inside_container_items(item, &Server::default()),
                "{item}"
            );
        }
        for item in ["minecraft:stone", "create:wrench", "create:belt_connector"] {
            assert!(
                fits_inside_container_items(item, &Server::default()),
                "{item}"
            );
        }
    }

    #[test]
    fn the_ring_counts_clockwise_from_the_top_left() {
        // Up and left (-45 degrees from the top) is slot 0, the top 1, the right 3.
        assert_eq!(hovered([-30.0, -30.0]), Some(0));
        assert_eq!(hovered([0.0, -40.0]), Some(1));
        assert_eq!(hovered([40.0, 0.0]), Some(3));
        assert_eq!(hovered([0.0, 40.0]), Some(5));
        assert_eq!(hovered([-40.0, 0.0]), Some(7));
        assert_eq!(hovered([1.0, 1.0]), None);
        assert_eq!(hovered([200.0, 0.0]), None);
        for slot in 0..8 {
            let o = ring_offset(slot, 40.0);
            assert_eq!(hovered(o), Some(slot), "slot {slot} at {o:?}");
        }
        assert_eq!(target_amount(64), 32);
        assert_eq!(target_amount(1), 1);
        assert_eq!(target_amount(16), 8);
        assert!(in_range([0.5, 0.0, 9.0], [0, 0, 0], 10));
        assert!(!in_range([0.5, 0.0, 10.6], [0, 0, 0], 10));
    }

    #[test]
    fn each_compartment_shows_its_first_stack_round_the_toolbox() {
        // `ToolboxMenu`: x = 79, y = 37, then clockwise from the top left.
        assert_eq!(slot_position(0), Some([79.0, 37.0]));
        assert_eq!(slot_position(4), Some([112.0, 31.0]));
        assert_eq!(slot_position(12), Some([151.0, 70.0]));
        assert_eq!(slot_position(28), Some([73.0, 70.0]));
        assert_eq!(slot_position(1), None);
        assert_eq!(slot_position(31), None);
        assert_eq!(slot_position(32), None);
        assert_eq!((SCREEN_WIDTH, SCREEN_HEIGHT), (218.0, 255.0));
    }
}
