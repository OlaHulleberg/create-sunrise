//! The sounds and particles of running trains on a client (`CarriageSounds`,
//! `CarriageParticles`): [`Aloud`] works them out of where the client has the carriages.
//!
//! Create plays a train's loops from its first carriage's entity on, silent ones too. Here one
//! starts as it can first be heard and stops when it no longer can, so that standing and far
//! trains hold none of the game's sound channels.

use super::super::contraptions::contacts::on_carriage_seat;
use crate::platform::{
    ClientHost, ParticleKey, ParticleOptions, Registrar, SoundPlay, SoundRef, SoundSource,
    SoundState,
};
use create_engine::processing::Rng;
use create_engine::trains::{Aloud, Camera, LOOPS, Loops};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The volume Create's loops start at (`LoopingSound`), too low to hear.
const SILENT: f32 = 1.0e-4;

/// How many ticks pass before a loop that ended as it began is started again: without a sound
/// device none plays, and Create makes each once.
const RETRY: u32 = 100;

/// `BogeyStyle.contactParticle` and `smokeParticle`, as every style of Create's has them, and the
/// smoke of a train off its track.
struct Keys {
    crit: ParticleKey,
    poof: ParticleKey,
    smoke: ParticleKey,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

pub fn register(r: &mut dyn Registrar) {
    let _ = KEYS.set(Keys {
        crit: r.particle_key("minecraft:crit"),
        poof: r.particle_key("minecraft:poof"),
        smoke: r.particle_key("minecraft:campfire_cosy_smoke"),
    });
}

#[derive(Default)]
struct Train {
    aloud: Aloud,
    playing: [Option<SoundRef>; 3],
    /// What its wheels sound as (`closestBogeySound`), Create's until told.
    wheels: Option<String>,
    /// How many ticks each has played.
    played: [u32; 3],
    /// How many ticks until each that could not play is tried again.
    wait: [u32; 3],
    told: Loops,
}

#[derive(Default)]
struct Heard {
    trains: BTreeMap<u32, Train>,
    rng: Option<Rng>,
}

thread_local! {
    static HEARD: RefCell<Heard> = RefCell::new(Heard::default());
}

/// The client left its level, and its sounds ended with it.
pub fn reset() {
    HEARD.take();
}

impl Train {
    fn stop(&mut self, host: &dyn ClientHost) {
        for sound in self.playing.iter_mut().filter_map(Option::take) {
            sound.stop(host);
        }
    }

    /// Its wheels sound as `wheels` (`BogeyStyle.soundEvent`), Create's when none.
    fn roll_as(&mut self, host: &dyn ClientHost, wheels: Option<String>) {
        if self.wheels != wheels {
            self.wheels = wheels;
            if let Some(sound) = self.playing[1].take() {
                sound.stop(host);
            }
        }
    }

    fn play(&mut self, host: &dyn ClientHost, now: Loops) {
        let was = std::mem::replace(&mut self.told, now);
        for (i, slot) in self.playing.iter_mut().enumerate() {
            let (volume, pitch) = (now.volumes[i], now.pitches[i]);
            // `playIfMissing`: one the game ended, as a resource reload does, starts again.
            self.wait[i] = self.wait[i].saturating_sub(1);
            if slot.is_some_and(|s| s.state(host) == Some(SoundState::Stopped)) {
                *slot = None;
                if self.played[i] == 0 {
                    self.wait[i] = RETRY;
                }
            }
            self.played[i] = self.played[i].saturating_add(1);
            let Some(sound) = *slot else {
                if volume > SILENT && self.wait[i] == 0 {
                    let name = match &self.wheels {
                        Some(wheels) if i == 1 => wheels,
                        _ => LOOPS[i],
                    };
                    let play = SoundPlay::at(name, SoundSource::Neutral, now.at)
                        .with_volume(volume)
                        .with_pitch(pitch)
                        .looping(0);
                    *slot = host.play_local_sound(&play, 0);
                    self.played[i] = 0;
                    if slot.is_none() {
                        self.wait[i] = RETRY;
                    }
                }
                continue;
            };
            if volume <= 0.0 {
                sound.stop(host);
                *slot = None;
                continue;
            }
            if now.at != was.at {
                sound.move_to(host, now.at);
            }
            if volume != was.volumes[i] {
                sound.fade(host, volume.max(SILENT), 1);
            }
            if pitch != was.pitches[i] {
                sound.set_pitch(host, pitch);
            }
        }
    }
}

/// The camera's entity, as the carriages hear it.
fn camera(host: &mut dyn ClientHost) -> Option<Camera> {
    let e = host.camera_entity()?;
    Some(Camera {
        eye: e.eye_position(&*host)?,
        at: e.position(&*host)?,
        motion: e.delta_movement(&*host).unwrap_or_default(),
        seated: (e.vehicle(&*host)).is_some_and(|v| on_carriage_seat(host, v.id())),
    })
}

/// `contactParticle` for a spark, else `smokeParticle`: a bogey's `own`, or Create's.
fn thrown_as<'a, K>(spark: bool, own: Option<&'a [K; 2]>, stock: &'a [K; 2]) -> &'a K {
    &own.unwrap_or(stock)[usize::from(!spark)]
}

/// A client tick after the trains moved. While the world stands (paused, frozen) the loops go on
/// as they are, and only those of a train that left this client's level stop.
pub fn tick(host: &mut dyn ClientHost, stands: bool) {
    let trains = super::client::rolling();
    let (mut puffs, mut thrown, mut smoke) = (Vec::new(), Vec::new(), Vec::new());
    // What each bogey threw, with its style's particles when it is another mod's.
    let mut flung = Vec::new();
    if trains.is_empty() && HEARD.with_borrow(|h| h.trains.is_empty()) {
        return;
    }
    let camera = if stands { None } else { camera(host) };
    HEARD.with_borrow_mut(|h| {
        let Heard { trains: heard, rng } = h;
        heard.retain(|id, t| {
            let known = trains.iter().any(|(train, _)| train == id);
            if !known {
                t.stop(&*host);
            }
            known
        });
        let rng = rng.get_or_insert_with(|| Rng::new(0x7EA1));
        for (id, cars) in &trains {
            let first = cars.iter().position(Option::is_some);
            let t = heard.entry(*id).or_default();
            let Some((first, camera)) = first.zip(camera) else {
                if first.is_none() {
                    t.aloud.leave();
                    t.stop(&*host);
                }
                continue;
            };
            let seed = id.wrapping_add(first as u32);
            let mut random = || rng.next_float();
            let now = (t.aloud).tick(cars, seed, &camera, &mut random, &mut puffs, &mut thrown);
            let look = super::client::look_of(*id, first, now.trailing);
            t.roll_as(&*host, look.map(|l| l.sound.clone()));
            t.play(&*host, now);
            for p in thrown.drain(..) {
                let look = super::client::look_of(*id, p.car, p.trailing);
                flung.push((p, look.and_then(|l| l.particles.clone())));
            }
        }
        if !stands {
            smoke = super::client::smoke(&mut || rng.next_float());
        }
    });
    for p in &puffs {
        let play = SoundPlay::at(p.sound, SoundSource::Neutral, p.at)
            .with_volume(p.volume)
            .with_pitch(p.pitch);
        host.play_local_sound(&play, 0);
    }
    let Some(keys) = KEYS.get() else {
        return;
    };
    let stock = [keys.crit, keys.poof].map(ParticleOptions::simple);
    for (p, own) in flung {
        host.add_particle(thrown_as(p.spark, own.as_deref(), &stock), p.at, p.motion);
    }
    for at in smoke {
        let motion = create_engine::trains::SMOKE_MOTION;
        host.add_particle(&ParticleOptions::simple(keys.smoke), at, motion);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::__private::game::{self, BackendRefOf as _};
    use crate::platform::BackendRef;
    use std::cell::Cell;

    #[test]
    fn a_bogey_throws_its_own_particles_else_creates() {
        let stock = ["crit", "poof"];
        let own = Some(["dust", "steam"]);
        assert_eq!([true, false].map(|s| *thrown_as(s, None, &stock)), stock);
        assert_eq!(
            [true, false].map(|s| *thrown_as(s, own.as_ref(), &stock)),
            ["dust", "steam"]
        );
    }

    /// What the sounds were told, in order, and whether the game ended the one that plays.
    #[derive(Default)]
    struct Client(RefCell<Vec<String>>, Cell<bool>);

    crate::platform::__mod_api_impl_host_areas!(Client, except());
    crate::platform::__mod_api_impl_client_host_areas!(Client, except(effects));
    crate::platform::__mod_api_impl_backend_areas!(Client, except(effects));
    impl crate::platform::Host for Client {
        fn backend(&self) -> Option<BackendRef<'_>> {
            Some(BackendRef::of(self))
        }
    }
    impl crate::platform::Backend for Client {}
    impl ClientHost for Client {}
    impl crate::platform::prelude::EffectsClientHost for Client {
        fn play_local_sound(&self, s: &SoundPlay, _: u32) -> Option<SoundRef> {
            self.tell(
                "start",
                format!("{} {} {}", s.identifier, s.volume, s.pitch),
            );
            Some(game::sound_ref(1))
        }
    }
    impl crate::platform::prelude::EffectsClientBackend for Client {
        fn sound_state(&self, _: SoundRef) -> Option<SoundState> {
            let ended = self.1.take();
            Some(if ended {
                SoundState::Stopped
            } else {
                SoundState::Playing
            })
        }
        fn sound_stop(&self, _: SoundRef) -> bool {
            self.tell("stop", String::new())
        }
        fn sound_fade(&self, _: SoundRef, volume: f32, _: u32) -> bool {
            self.tell("fade", volume.to_string())
        }
        fn sound_move_to(&self, _: SoundRef, at: [f64; 3]) -> bool {
            self.tell("move", format!("{at:?}"))
        }
        fn sound_set_pitch(&self, _: SoundRef, pitch: f32) -> bool {
            self.tell("pitch", pitch.to_string())
        }
    }

    impl Client {
        fn tell(&self, what: &str, with: String) -> bool {
            let line = format!("{what} {with}");
            self.0.borrow_mut().push(line.trim_end().into());
            true
        }
    }

    #[test]
    fn a_loop_plays_once_while_it_is_heard_and_is_told_only_what_changed() {
        let client = Client::default();
        let loops = |x: f64, volume, pitch| Loops {
            at: [x, 64.0, 0.0],
            volumes: [0.0, volume, 0.0],
            pitches: [1.0, pitch, 1.0],
            trailing: false,
        };
        let mut train = Train::default();
        let mut told = |now| {
            train.play(&client, now);
            client.0.take()
        };
        assert!(told(loops(0.0, 0.0, 1.0)).is_empty());
        assert_eq!(told(loops(1.0, 0.5, 1.0)), ["start create:train2 0.5 1"]);
        assert!(told(loops(1.0, 0.5, 1.0)).is_empty());
        assert_eq!(
            told(loops(2.0, 0.25, 0.75)),
            ["move [2.0, 64.0, 0.0]", "fade 0.25", "pitch 0.75"]
        );
        client.1.set(true);
        assert_eq!(
            told(loops(2.0, 0.25, 0.75)),
            ["start create:train2 0.25 0.75"]
        );
        assert_eq!(told(loops(2.0, 0.0, 0.75)), ["stop"]);
        assert!(told(loops(3.0, 0.0, 0.75)).is_empty());
        told(loops(3.0, 0.5, 1.0));
        // Wheels of another style sound as it says from the next tick on.
        train.roll_as(&client, Some("mymod:hum".to_owned()));
        assert_eq!(client.0.take(), ["stop"]);
        train.roll_as(&client, Some("mymod:hum".to_owned()));
        train.play(&client, loops(3.0, 0.5, 1.0));
        assert_eq!(client.0.take(), ["start mymod:hum 0.5 1"]);
        train.stop(&client);
        assert_eq!(client.0.take(), ["stop"]);
        train.stop(&client);
        assert!(client.0.take().is_empty());
    }

    /// `CarriageSounds`: only the wheels' loop is the bogey style's (`BogeyStyle.soundEvent`).
    #[test]
    fn only_the_wheels_loop_sounds_as_the_style_says() {
        let client = Client::default();
        let mut train = Train::default();
        let loops = Loops {
            at: [0.0, 64.0, 0.0],
            volumes: [0.5; 3],
            pitches: [1.0; 3],
            trailing: false,
        };
        let mut heard = |wheels: Option<&str>| {
            train.roll_as(&client, wheels.map(str::to_owned));
            train.play(&client, loops);
            client.0.take()
        };
        let start = |name: &str| format!("start {name} 0.5 1");
        assert_eq!(heard(None), LOOPS.map(start));
        // The others play on.
        assert_eq!(
            heard(Some("mymod:hum")),
            ["stop".to_owned(), start("mymod:hum")]
        );
        train.stop(&client);
        client.0.take();
        train.play(&client, loops);
        let [first, _, last] = LOOPS.map(start);
        assert_eq!(client.0.take(), [first, start("mymod:hum"), last]);
    }

    #[test]
    fn a_loop_that_cannot_play_is_not_started_every_tick() {
        let client = Client::default();
        let mut train = Train::default();
        let loops = Loops {
            at: [0.0, 64.0, 0.0],
            volumes: [0.0, 0.5, 0.0],
            pitches: [1.0; 3],
            trailing: false,
        };
        for _ in 0..250 {
            client.1.set(true);
            train.play(&client, loops);
        }
        assert_eq!(client.0.take().len(), 3);
    }
}
