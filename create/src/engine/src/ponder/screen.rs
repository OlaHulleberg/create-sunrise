//! The screen around the scenes (`PonderUI`, `PonderProgressBar`, `PonderButton`): what its
//! controls do, where they stand and how they look.

use super::program::Pointing;
use super::stage::{Blocks, Stage};
use super::{Chase, Lerp};
use crate::gauge::mix_colors;

/// Two colours from top to bottom, alpha first.
pub type Shade = [u32; 2];

pub const IDLE: Shade = [0x60C0_C0FF, 0x30C0_C0FF];
pub const HOVER: Shade = [0xF0C0_C0FF, 0xA0C0_C0FF];
const CLICK: Shade = [0xFFFF_FFFF, 0xDDFF_FFFF];

const SKIP_COOLING: u32 = 15;
const FLASH_AFTER: u32 = 30;
const NEXT_UP_AFTER: u32 = 50;
/// Two more ticks for each while a text shows.
const SLOW: u32 = 2;
const AWAY: f32 = 1.0 / 512.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Identify,
    Left,
    Close,
    Right,
    Replay,
    Slow,
    /// To the screen this one was opened from.
    Back,
}

impl Button {
    pub const ALL: [Button; 7] = [
        Button::Identify,
        Button::Left,
        Button::Close,
        Button::Right,
        Button::Replay,
        Button::Slow,
        Button::Back,
    ];

    pub const SIZE: i32 = 20;

    /// The button's corner on a screen of this size.
    pub fn at(self, [w, h]: [i32; 2]) -> [i32; 2] {
        let row = (w - 20) / 2;
        let x = match self {
            Button::Identify => row - 86,
            Button::Left => row - 28,
            Button::Close => row,
            Button::Right => row + 28,
            Button::Replay => row + 86,
            Button::Slow => w - 51,
            Button::Back => 31,
        };
        [x, h - 51]
    }

    /// `BoxWidget.isMouseOver`: its padding and border count.
    pub fn is_over(self, screen: [i32; 2], mouse: [f64; 2]) -> bool {
        let at = self.at(screen);
        (0..2).all(|i| {
            let from = f64::from(at[i]) - 4.0;
            (from..from + f64::from(Self::SIZE) + 8.0).contains(&mouse[i])
        })
    }
}

/// The colours of a button's border.
#[derive(Clone, Copy, Debug)]
struct Look {
    flash: Chase,
    hovered: bool,
    from: Shade,
    to: Shade,
    left: Chase,
}

impl Look {
    fn new() -> Look {
        Look {
            flash: Chase::new(0.0, 0.0, 0.1),
            hovered: false,
            from: IDLE,
            to: IDLE,
            left: Chase::new(0.0, 0.0, 0.6),
        }
    }

    fn go(&mut self, from: Shade, speed: f32) {
        self.from = from;
        self.to = if self.hovered { HOVER } else { IDLE };
        self.left = Chase::new(1.0, 0.0, speed);
        self.left.tick();
    }

    fn plain(&self, partial: f32) -> Shade {
        let w = 1.0 - self.left.at(partial);
        std::array::from_fn(|i| mix_colors(self.from[i], self.to[i], w))
    }
}

/// A place on the progress bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Start,
    Key(usize),
    End,
}

/// Where the progress bar lies: its corner and its width.
pub fn bar_at([w, h]: [i32; 2]) -> [i32; 3] {
    let x = w / 2 - 110;
    [x, h - 27, w - 2 * x]
}

pub fn is_over_bar(screen: [i32; 2], mouse: [f64; 2]) -> bool {
    let [x, y, w] = bar_at(screen).map(f64::from);
    (x..x + w + 4.0).contains(&mouse[0]) && (y - 3.0..y + 21.0).contains(&mouse[1])
}

pub struct Screen {
    pub scenes: Vec<Stage>,
    pub index: usize,
    /// The scene that shows, between two while they slide.
    pub lazy: Chase,
    pub fade: Chase,
    /// The plate's green flash when a scene is over.
    pub flash: Chase,
    flash_in: u32,
    pub next_up: Chase,
    next_up_in: u32,
    pub progress: Chase,
    pub identify: bool,
    /// Where in a tick it stood still.
    paused_at: f32,
    pub slow: bool,
    cooling: u32,
    wait: [u32; 2],
    /// The clock turning blocks go by.
    pub ticks: u32,
    looks: [Look; 7],
}

impl Screen {
    pub fn new(scenes: Vec<Stage>, slow: bool, ticks: u32) -> Screen {
        Screen {
            scenes,
            index: 0,
            lazy: Chase::new(0.0, 0.0, 0.25),
            fade: Chase::new(0.0, 1.0, 0.1),
            flash: Chase::new(0.0, 0.0, 0.1),
            flash_in: 0,
            next_up: Chase::new(0.0, 0.0, 0.4),
            next_up_in: 0,
            progress: Chase::new(0.0, 0.0, 0.5),
            identify: false,
            paused_at: 0.0,
            slow,
            cooling: 0,
            wait: [0; 2],
            ticks,
            looks: [Look::new(); 7],
        }
    }

    pub fn scene(&self) -> &Stage {
        &self.scenes[self.index]
    }

    /// The scene that slides out while this one slides in.
    pub fn other(&self, partial: f32) -> Option<usize> {
        let lazy = self.lazy.at(partial);
        let index = self.index as f32;
        if (lazy - index).abs() <= AWAY {
            None
        } else if lazy < index {
            self.index.checked_sub(1)
        } else {
            Some(self.index + 1).filter(|i| *i < self.scenes.len())
        }
    }

    /// How far to the side a scene stands, in pixels.
    pub fn slide(&self, scene: usize, partial: f32) -> f64 {
        let apart = scene as f64 - f64::from(self.lazy.at(partial));
        (200.0 + 400.0 * apart * apart) * apart
    }

    pub fn tick<B: Blocks>(&mut self, blocks: &mut [B]) {
        self.progress.target = self.scene().progress();
        self.progress.tick();
        for look in &mut self.looks {
            look.flash.tick();
            look.left.tick();
        }
        self.cooling = self.cooling.saturating_sub(1);
        self.lazy.tick();
        self.fade.tick();
        self.flash.tick();
        self.next_up.tick();
        let text = |s: &Stage| {
            let steps = &s.program().steps;
            let is_text = |step: usize| matches!(steps[step], super::program::Step::Text(_));
            s.windows.iter().any(|w| is_text(w.step))
        };
        self.wait[0] = if self.slow && text(self.scene()) {
            SLOW
        } else {
            0
        };
        if self.wait[1] == 0 {
            if !self.identify {
                self.ticks += 1;
                if self.cooling == 0 {
                    self.scenes[self.index].tick(&mut blocks[self.index]);
                }
                if let Some(other) = self.other(1.0) {
                    self.scenes[other].tick(&mut blocks[other]);
                }
            }
            self.wait[1] = self.wait[0];
        } else {
            self.wait[1] -= 1;
        }
        if self.scene().time + 1 == self.scene().total {
            self.flash_in = FLASH_AFTER;
            self.next_up_in = NEXT_UP_AFTER;
        }
        if self.flash_in > 0 {
            self.flash_in -= 1;
            if self.flash_in == 0 {
                self.flash.value = Lerp::still(1.0);
            }
        }
        if self.next_up_in > 0 {
            self.next_up_in -= 1;
            if self.next_up_in == 0 {
                self.next_up.target = 1.0;
            }
        }
        let finished = self.scene().finished;
        if !finished {
            self.next_up.target = 0.0;
        }
        for (button, on) in [
            (Button::Identify, self.identify),
            (Button::Slow, self.slow),
            (Button::Right, finished),
        ] {
            self.looks[button as usize].flash.target = f32::from(u8::from(on));
        }
    }

    /// How far between two of the scene's ticks a frame is (`PonderUI.getPartialTicks`).
    pub fn partial(&self, partial: f32) -> f32 {
        if self.identify {
            return self.paused_at;
        }
        let [length, left] = self.wait;
        (partial + length.saturating_sub(left) as f32) / (length + 1) as f32
    }

    /// The same for the scene itself, which stands still after a skip.
    pub fn scene_partial(&self, partial: f32) -> f32 {
        if self.cooling > 0 {
            0.0
        } else {
            self.partial(partial)
        }
    }

    pub fn toggle_identify(&mut self, partial: f32) {
        self.paused_at = partial;
        self.identify = !self.identify;
    }

    /// To the next scene or the one before; whether there is one.
    pub fn scroll<B: Blocks>(&mut self, forward: bool, blocks: &mut [B]) -> bool {
        let to = if forward {
            Some(self.index + 1).filter(|i| *i < self.scenes.len())
        } else {
            self.index.checked_sub(1)
        };
        let Some(to) = to else {
            return false;
        };
        self.scenes[self.index].fade_out();
        self.index = to;
        self.begin(blocks);
        self.lazy.target = to as f32;
        true
    }

    pub fn replay<B: Blocks>(&mut self, blocks: &mut [B]) {
        self.begin(blocks);
    }

    fn begin<B: Blocks>(&mut self, blocks: &mut [B]) {
        self.identify = false;
        self.scenes[self.index].begin();
        blocks[self.index].clear();
    }

    /// The mark that a click at `x` on the bar goes to.
    pub fn mark_at(&self, screen: [i32; 2], x: f64) -> Option<Mark> {
        let scene = self.scene();
        let last = i64::from(*scene.keyframes.last()?);
        let total = i64::from(scene.total);
        let [left, _, width] = bar_at(screen).map(f64::from);
        let clicked = ((x - left) / (width + 4.0) * total as f64) as i64;
        let to_end = total - clicked;
        if to_end > 0 && to_end < (clicked - last) / 2 {
            return Some(Mark::End);
        }
        let before = scene
            .keyframes
            .iter()
            .take_while(|t| i64::from(**t) <= clicked);
        Some(before.count().checked_sub(1).map_or(Mark::Start, Mark::Key))
    }

    pub fn time_of(&self, mark: Mark) -> u32 {
        match mark {
            Mark::Start => 0,
            Mark::Key(i) => self.scene().keyframes[i],
            Mark::End => self.scene().total,
        }
    }

    pub fn seek<B: Blocks>(&mut self, mark: Mark, blocks: &mut [B]) {
        let time = self.time_of(mark);
        if self.scene().time > time {
            self.replay(blocks);
        }
        let scene = &mut self.scenes[self.index];
        while scene.before(time) {
            scene.tick(&mut blocks[self.index]);
        }
        if time != 0 {
            self.cooling = SKIP_COOLING;
        }
    }

    /// How much of a button is there.
    pub fn button_fade(&self, button: Button, partial: f32) -> f32 {
        let lazy = self.lazy.at(partial);
        let (index, last) = (self.index, self.scenes.len() - 1);
        let at = index as f32;
        match button {
            Button::Left if index == 0 || index == 1 && lazy < at => lazy,
            Button::Right if index == last || index + 1 == last && lazy > at => last as f32 - lazy,
            _ => self.fade.at(partial),
        }
    }

    pub fn hover(&mut self, button: Button, over: bool, partial: f32) {
        let look = &mut self.looks[button as usize];
        if look.hovered != over {
            look.hovered = over;
            look.go(look.plain(partial), 0.6);
        }
    }

    pub fn click(&mut self, button: Button) {
        self.looks[button as usize].go(CLICK, 0.15);
    }

    /// A button's border, its flashing counted.
    pub fn shade(&self, button: Button, partial: f32) -> Shade {
        let look = &self.looks[button as usize];
        let plain = look.plain(partial);
        let flash = look.flash.at(partial);
        if flash <= 0.1 {
            return plain;
        }
        let wave = 0.5 + 0.5 * ((self.ticks as f32 + partial) / 10.0).sin();
        let bright = |c: u32, gray: u32| ((c >> 24) + 150).min(255) << 24 | gray;
        let to = [bright(plain[0], 0xFF_FFFF), bright(plain[1], 0x9B_9B9B)];
        std::array::from_fn(|i| mix_colors(plain[i], to[i], wave * flash))
    }
}

/// Where a text of a scene stands (`TextWindowElement.render`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Words {
    pub x: f32,
    pub y: f32,
    /// A line may be this wide.
    pub width: i32,
}

/// `at` is the place on the screen the text is about; `still` when the scene doesn't turn.
pub fn words_at(screen: [f32; 2], at: [f32; 2], near: bool, still: bool) -> Words {
    let round = |v: f32| if still { v.trunc() } else { v };
    let high = (screen[1] / 2.0 - at[1] - 10.0) / 100.0;
    let side = 0.75 + high * high * (0.625 - 0.75);
    let mut x = screen[0] * side;
    if near {
        x = x.min(at[0] + 50.0);
    }
    let x = round(x);
    Words {
        x,
        y: round(at[1]),
        width: (screen[0] - x).min(180.0) as i32,
    }
}

/// The place a text without one is said to be about.
pub fn words_alone(screen: [f32; 2]) -> [f32; 2] {
    [screen[0] / 2.0, (screen[1] - 200.0) / 2.0 - 8.0]
}

/// A box with an arrow (`PonderUI.renderSpeechBox`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Speech {
    /// The box's corner, from the point.
    pub at: [i32; 2],
    /// The corner of the arrow's square of eight.
    pub arrow: [i32; 2],
    /// Quarter turns to the right of an arrow that points down.
    pub quarters: u8,
    /// The arrow's colour: that of the border where it stands.
    pub arrow_color: u32,
}

pub fn speech_box(pointing: Pointing, [w, h]: [i32; 2], border: Shade) -> Speech {
    let between = mix_colors(border[0], border[1], 0.5);
    let (at, arrow, quarters, arrow_color) = match pointing {
        Pointing::Down => ([-(w / 2), -h - 10], [-4, -9], 0, border[1]),
        Pointing::Left => ([10, -(h / 2)], [1, -4], 1, between),
        Pointing::Right => ([-w - 10, -(h / 2)], [-9, -4], 3, between),
        Pointing::Up => ([-(w / 2), 10], [-4, 1], 2, border[0]),
    };
    Speech {
        at,
        arrow,
        quarters,
        arrow_color,
    }
}

#[cfg(test)]
mod tests {
    use super::super::program::tests::program;
    use super::super::select::Bounds;
    use super::super::stage::World;
    use super::*;

    const SIZE: [i32; 2] = [480, 270];

    #[derive(Default)]
    struct Count(u32, u32);

    impl Blocks for Count {
        fn entity(&self, _: &str) -> Option<String> {
            None
        }
        fn clear(&mut self) {
            self.1 += 1;
        }
        fn start(&mut self) {
            self.0 += 1;
        }
    }

    fn screen(scenes: &[&str]) -> (Screen, Vec<Count>) {
        let one = |s: &&str| Stage::new(program(s), World::new(), Bounds::of([]));
        let all: Vec<Stage> = scenes.iter().map(one).collect();
        let blocks = all.iter().map(|_| Count::default()).collect();
        (Screen::new(all, false, 0), blocks)
    }

    fn play(s: &mut Screen, b: &mut [Count], ticks: u32) {
        (0..ticks).for_each(|_| s.tick(b));
    }

    #[test]
    fn scenes_slide_past_and_the_old_one_fades() {
        let (mut s, mut b) = screen(&["idle 50", "idle 50"]);
        assert!(!s.scroll(false, &mut b));
        play(&mut s, &mut b, 10);
        assert!(s.scroll(true, &mut b) && !s.scroll(true, &mut b));
        assert_eq!((s.index, s.slide(1, 1.0)), (1, 600.0));
        play(&mut s, &mut b, 2);
        assert_eq!(s.other(1.0), Some(0));
        assert!(s.slide(0, 1.0) < 0.0 && s.slide(1, 1.0) > 0.0);
        assert_eq!((b[0].0, b[1].0, b[1].1), (12, 2, 1));
        play(&mut s, &mut b, 30);
        assert_eq!(s.other(1.0), None);
        assert!(b[0].0 < 40);
    }

    #[test]
    fn identifying_stops_the_scene_and_its_clock() {
        let (mut s, mut b) = screen(&["idle 50"]);
        play(&mut s, &mut b, 5);
        s.toggle_identify(0.25);
        play(&mut s, &mut b, 5);
        assert_eq!((s.ticks, b[0].0, s.partial(0.9)), (5, 5, 0.25));
        s.replay(&mut b);
        assert!(!s.identify && s.scene().time == 0);
    }

    #[test]
    fn slow_text_makes_a_tick_three_while_a_text_shows() {
        let (mut s, mut b) = screen(&["idle 5\ntext 20 1\nidle 50"]);
        s.slow = true;
        play(&mut s, &mut b, 6);
        assert_eq!(b[0].0, 6);
        play(&mut s, &mut b, 30);
        assert!((15..=17).contains(&b[0].0), "{}", b[0].0);
        let all: Vec<f32> = (0..3)
            .map(|_| {
                play(&mut s, &mut b, 1);
                s.partial(0.0)
            })
            .collect();
        let mut sorted = all.clone();
        sorted.sort_by(f32::total_cmp);
        assert_eq!(sorted, [0.0, 1.0 / 3.0, 2.0 / 3.0]);
    }

    #[test]
    fn the_end_flashes_and_then_names_the_next_scene() {
        let (mut s, mut b) = screen(&["idle 20\nfinish", "idle 9"]);
        play(&mut s, &mut b, 19);
        assert_eq!(s.flash.at(1.0), 0.0);
        play(&mut s, &mut b, 29);
        assert_eq!(s.flash.at(1.0), 1.0);
        assert_eq!(s.next_up.at(1.0), 0.0);
        play(&mut s, &mut b, 23);
        assert!(s.next_up.at(1.0) > 0.7);
    }

    #[test]
    fn the_bar_leads_to_keyframes_the_start_and_the_end() {
        let (mut s, mut b) = screen(&["idle 20\nkeyframe\nidle 20\nkeyframe\nidle 60"]);
        let [x, _, w] = bar_at(SIZE);
        let at = |part: f64| f64::from(x) + part * f64::from(w + 4);
        let mark = |s: &Screen, part| s.mark_at(SIZE, at(part));
        assert_eq!(mark(&s, 0.1), Some(Mark::Start));
        assert_eq!(mark(&s, 0.25), Some(Mark::Key(0)));
        assert_eq!(mark(&s, 0.5), Some(Mark::Key(1)));
        assert_eq!(mark(&s, 0.9), Some(Mark::End));
        s.seek(Mark::Key(1), &mut b);
        assert_eq!((s.scene().time, b[0].1), (40, 0));
        play(&mut s, &mut b, 14);
        assert_eq!(s.scene().time, 40);
        play(&mut s, &mut b, 1);
        assert_eq!(s.scene().time, 41);
        s.seek(Mark::Key(0), &mut b);
        assert_eq!((s.scene().time, b[0].1), (20, 1));
        s.seek(Mark::Start, &mut b);
        play(&mut s, &mut b, 15);
        assert_eq!(s.scene().time, 1);
        let (s, _) = screen(&["idle 20"]);
        assert_eq!(mark(&s, 0.5), None);
    }

    #[test]
    fn controls_stand_as_in_create() {
        let all = Button::ALL.map(|b| b.at(SIZE)[0]);
        assert_eq!(all, [144, 202, 230, 258, 316, 429, 31]);
        assert_eq!(Button::Close.at(SIZE)[1], 219);
        assert!(Button::Close.is_over(SIZE, [226.0, 215.0]));
        assert!(!Button::Close.is_over(SIZE, [225.0, 215.0]));
        assert!(!Button::Close.is_over(SIZE, [254.0, 220.0]));
        assert_eq!(bar_at(SIZE), [130, 243, 220]);
        assert!(is_over_bar(SIZE, [130.0, 240.0]) && !is_over_bar(SIZE, [130.0, 264.0]));
    }

    #[test]
    fn a_button_that_leads_nowhere_isnt_there() {
        let (mut s, mut b) = screen(&["idle 50", "idle 50"]);
        play(&mut s, &mut b, 200);
        let fades = |s: &Screen| [Button::Left, Button::Right].map(|b| s.button_fade(b, 1.0));
        assert_eq!(fades(&s), [0.0, 1.0]);
        s.scroll(true, &mut b);
        play(&mut s, &mut b, 100);
        assert_eq!(fades(&s), [1.0, 0.0]);
    }

    #[test]
    fn a_button_lights_up_under_the_mouse_and_blinks() {
        let (mut s, mut b) = screen(&["idle 50"]);
        assert_eq!(s.shade(Button::Close, 1.0), IDLE);
        s.hover(Button::Close, true, 1.0);
        play(&mut s, &mut b, 30);
        assert_eq!(s.shade(Button::Close, 1.0), HOVER);
        s.click(Button::Close);
        assert!(s.shade(Button::Close, 0.0)[0] > HOVER[0]);
        s.toggle_identify(0.0);
        play(&mut s, &mut b, 30);
        assert_ne!(s.shade(Button::Identify, 0.0), IDLE);
        assert_eq!(s.shade(Button::Slow, 0.0), IDLE);
    }

    #[test]
    fn a_text_stands_at_the_side_or_near_its_place() {
        let side = words_at([480.0, 270.0], [200.5, 125.0], false, true);
        assert_eq!((side.x, side.y, side.width), (360.0, 125.0, 120));
        let near = words_at([480.0, 270.0], [200.5, 125.5], true, false);
        assert_eq!((near.x, near.y, near.width), (250.5, 125.5, 180));
        let high = words_at([480.0, 270.0], [200.0, 25.0], false, true);
        assert_eq!(high.x, 300.0);
    }

    #[test]
    fn a_speech_boxs_arrow_meets_it() {
        let down = speech_box(Pointing::Down, [24, 24], IDLE);
        assert_eq!((down.at, down.arrow), ([-12, -34], [-4, -9]));
        assert_eq!(down.arrow_color, IDLE[1]);
        let right = speech_box(Pointing::Right, [24, 24], IDLE);
        assert_eq!((right.at, right.arrow), ([-34, -12], [-9, -4]));
    }
}
