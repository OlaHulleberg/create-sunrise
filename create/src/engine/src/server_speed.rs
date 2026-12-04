//! `ServerSpeedProvider`: the server beats every [`SYNC_INTERVAL`] ticks, and a client measures
//! the server's speed as a share of its own from the client ticks between beats.

use crate::chase::ExpChase;

/// `tickrateSyncTimer` (Create's default).
pub const SYNC_INTERVAL: u32 = 20;

/// `ServerSpeedProvider.serverTick`: whether clients are sent a beat this tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct SpeedBeat(u32);

impl SpeedBeat {
    pub fn tick(&mut self) -> bool {
        self.0 += 1;
        if self.0 > SYNC_INTERVAL {
            self.0 = 0;
            return true;
        }
        false
    }
}

/// `ServerSpeedProvider` on the client: the server's speed as a share of the client's, from
/// how many client ticks pass between the server's beats.
#[derive(Clone, Copy, Debug)]
pub struct ServerSpeed {
    modifier: ExpChase,
    now: f64,
    timer: i32,
    initialized: bool,
}

impl Default for ServerSpeed {
    fn default() -> Self {
        ServerSpeed {
            modifier: ExpChase::starting_at(0.0, 0.0),
            now: 0.0,
            timer: 0,
            initialized: false,
        }
    }
}

impl ServerSpeed {
    /// `clientTick` (not while a single-player game is paused).
    pub fn tick(&mut self) {
        self.now += 1.0;
        self.timer += 1;
    }

    /// The server's beat (`Packet.handle`).
    pub fn beat(&mut self) {
        if !self.initialized {
            self.initialized = true;
            self.timer = 0;
            return;
        }
        let target = SYNC_INTERVAL as f32 / self.timer.max(1) as f32;
        self.modifier.chase(target.min(1.0), 0.25, self.now);
        self.timer = -1;
    }

    /// `get`.
    pub fn get(&mut self) -> f32 {
        self.modifier.shown(self.now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_measures_the_servers_speed_between_beats() {
        let mut s = ServerSpeed::default();
        assert_eq!(s.get(), 0.0);
        s.beat();
        let mut beat = SpeedBeat::default();
        for _ in 0..200 {
            if beat.tick() {
                s.beat();
            }
            s.tick();
        }
        assert!((s.get() - 1.0).abs() < 1e-3, "{}", s.get());
    }
}
