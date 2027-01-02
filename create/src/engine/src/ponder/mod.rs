//! Ponder's scenes (Ponder and Catnip, MIT): what a scene does ([`program`]), playing it tick by
//! tick ([`stage`]), its outlines ([`outline`]), how it is seen ([`view`]) and what the screen
//! around it lays out ([`screen`]); [`water`] is how water in it looks. Nothing here knows Create or the game: blocks are their state's
//! text, and what a block entity is comes from [`stage::Blocks`].

pub mod hold;
pub mod outline;
pub mod program;
pub mod screen;
pub mod select;
pub mod stage;
pub mod view;
pub mod water;

pub type Pos = [i32; 3];
pub type Point = [f64; 3];

/// A value and the one it had a tick ago.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lerp<T> {
    pub last: T,
    pub now: T,
}

impl<T: Copy> Lerp<T> {
    /// The same a tick ago.
    pub fn still(now: T) -> Self {
        Lerp { last: now, now }
    }

    /// `LerpedFloat.setValue`.
    pub fn set(&mut self, to: T) {
        self.last = self.now;
        self.now = to;
    }
}

impl Lerp<f32> {
    pub fn at(self, partial: f32) -> f32 {
        self.last + (self.now - self.last) * partial
    }
}

impl Lerp<Point> {
    pub fn at(self, partial: f32) -> Point {
        lerp(self.last, self.now, f64::from(partial))
    }
}

/// A value that goes a part of what is left each tick (`LerpedFloat` with `Chaser.EXP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chase {
    pub value: Lerp<f32>,
    pub target: f32,
    speed: f32,
}

impl Chase {
    pub fn new(start: f32, target: f32, speed: f32) -> Self {
        Chase {
            value: Lerp::still(start),
            target,
            speed,
        }
    }

    pub fn tick(&mut self) {
        let now = self.value.now;
        let left = self.target - now;
        self.value.set(if left.abs() < 1.0e-5 {
            self.target
        } else {
            now + left * self.speed
        });
    }

    pub fn at(&self, partial: f32) -> f32 {
        self.value.at(partial)
    }
}

pub(crate) fn lerp(from: Point, to: Point, by: f64) -> Point {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * by)
}

pub(crate) fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] + b[i])
}
