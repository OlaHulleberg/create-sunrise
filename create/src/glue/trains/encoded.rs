//! The trains as the railway's file keeps them, encoded. What a train is built of and carries is
//! most of the file and seldom what changed: each is encoded again only where it isn't what it was
//! at the last write.

use super::super::server::ServerLevel;
use super::super::world_data::encoded_inside;
use super::{cargo, saved};
use crate::glue::contraptions::actors::{self, Load};
use crate::platform::Tag;
use create_engine::nbt_parts;
use create_engine::trains::TrainOnTrack;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;

/// In how many lists and compounds a train is in the file, and what a carriage carries.
const TRAIN: usize = 2;
const CAR: usize = TRAIN + 2;

type Cars = Vec<Vec<([i32; 3], u32)>>;

/// Of a train: what it was, and that encoded.
#[derive(Default)]
struct Parts {
    cars: Option<(Cars, Vec<u8>)>,
    /// By carriage; nothing encoded for one that carries nothing.
    loads: HashMap<usize, (Load, Option<Vec<u8>>)>,
}

thread_local! {
    static PARTS: RefCell<HashMap<u32, Parts>> = RefCell::new(HashMap::new());
}

pub(super) fn forget() {
    PARTS.with_borrow_mut(HashMap::clear);
}

/// `saved::trains_to_nbt` of `trains`, all there are.
pub(super) fn trains(
    lv: &ServerLevel<'_>,
    trains: &[TrainOnTrack],
    mut riders: impl FnMut(u32) -> saved::Riders,
) -> io::Result<Vec<u8>> {
    PARTS.with_borrow_mut(|parts| {
        parts.retain(|id, _| trains.iter().any(|t| t.id == *id));
        let mut all = Vec::with_capacity(trains.len());
        for t in trains {
            let Some(train) = saved::train_to_nbt(t, || riders(t.id)) else {
                continue;
            };
            let mut train = encoded_inside(Tag::Compound(train), TRAIN)?;
            let parts = parts.entry(t.id).or_default();
            if let Some(cargo) = parts.cargo(lv, t)? {
                nbt_parts::insert(&mut train, saved::CARGO, &cargo);
            }
            nbt_parts::insert(&mut train, saved::CARS, parts.cars(lv, t)?);
            all.push(train);
        }
        Ok(nbt_parts::list(&all))
    })
}

impl Parts {
    fn cars(&mut self, lv: &ServerLevel<'_>, t: &TrainOnTrack) -> io::Result<&[u8]> {
        let kept = self.cars.take().filter(|(cars, _)| *cars == t.cars);
        let kept = match kept {
            Some(kept) => kept,
            None => {
                let cars = encoded_inside(saved::cars_to_nbt(&*lv.host, &t.cars), TRAIN + 1)?;
                (t.cars.clone(), cars)
            }
        };
        Ok(&self.cars.insert(kept).1)
    }

    /// `cargo::to_nbt`.
    fn cargo(&mut self, lv: &ServerLevel<'_>, t: &TrainOnTrack) -> io::Result<Option<Vec<u8>>> {
        let mut all = Vec::new();
        for car in 0..t.cars.len() {
            let key = cargo::key(t.id, car);
            if !self
                .loads
                .get(&car)
                .is_some_and(|l| l.0.is_still(lv.dim, key))
            {
                let storage = actors::storage_to_nbt(lv, key);
                let storage = storage.map(|s| encoded_inside(s, CAR + 1)).transpose()?;
                self.loads.insert(car, (Load::of(lv.dim, key), storage));
            }
            let storage = self.loads.get(&car).and_then(|l| l.1.as_deref());
            let Some(rest) = cargo::car_to_nbt(t.id, car, storage.is_some()) else {
                continue;
            };
            let mut car = encoded_inside(Tag::Compound(rest), CAR)?;
            if let Some(storage) = storage {
                nbt_parts::insert(&mut car, cargo::STORAGE, storage);
            }
            all.push(car);
        }
        Ok((!all.is_empty()).then(|| nbt_parts::list(&all)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::assembly::assemble;
    use super::super::assembly::tests::{STATION, kept_rig};
    use super::super::railway_data::{self, flush, mark_loaded, mark_unsaved, peek};
    use super::super::test_server::{TestServer, isolated_assembly};
    use super::*;
    use crate::glue::contraptions::actors::Stored;
    use crate::glue::world::{note_level, with_test_world, with_world};
    use crate::platform::Compound;

    /// The sign's offset in the carriage.
    const SIGN: [i32; 3] = [0, 2, 0];

    /// The file is written: it says what is there now (`railway_data::tests::is_whole`), and
    /// something else than before.
    #[track_caller]
    fn written(s: &mut TestServer, before: &mut Option<Tag>) {
        mark_unsaved();
        assert!(flush(&mut s.level()));
        let now = peek(s).unwrap().remove(&railway_data::TRAINS.into());
        assert!(now.is_some() && now != *before);
        *before = now;
    }

    #[test]
    fn what_a_train_carries_is_written_as_it_is_now() {
        let test = "glue::trains::encoded::tests::what_a_train_carries_is_written_as_it_is_now";
        isolated_assembly(test, || {
            let (mut s, world) = kept_rig();
            with_test_world(world, || {
                note_level(s.level().level, 0);
                mark_loaded();
                assert!(assemble(&mut s.level(), STATION));
                let before = &mut None;
                written(&mut s, before);
                let id = with_world(|w| w.railway.trains[0].id).unwrap();
                let key = cargo::key(id, 0);
                for count in [1, 2] {
                    let slots = vec![None, Some(s.stack("minecraft:stone", count))];
                    let chest = Stored {
                        slots,
                        internal: false,
                        ..Stored::default()
                    };
                    actors::set_carried_storage(0, key, vec![([1, 1, 0], chest)]);
                    written(&mut s, before);
                }
                // One block's data, all of the storage, a block of the carriage.
                actors::forget_carried(0, key, |o| o == SIGN);
                written(&mut s, before);
                actors::set_carried_storage(0, key, Vec::new());
                written(&mut s, before);
                with_world(|w| w.railway.trains[0].cars[0].pop());
                written(&mut s, before);
                with_world(|w| w.railway.trains.clear());
                written(&mut s, before);
                assert!(PARTS.with_borrow(HashMap::is_empty));
            });
        });
    }

    /// What is nested too deep to be read back there leaves the file as it was.
    #[test]
    fn the_file_can_always_be_read_back() {
        let test = "glue::trains::encoded::tests::the_file_can_always_be_read_back";
        isolated_assembly(test, || {
            let (mut s, world) = kept_rig();
            with_test_world(world, || {
                note_level(s.level().level, 0);
                mark_loaded();
                assert!(assemble(&mut s.level(), STATION));
                let id = with_world(|w| w.railway.trains[0].id).unwrap();
                let mut written = Vec::new();
                for deep in 495..510 {
                    let data = (0..deep).fold(Tag::Int(1), |t, _| {
                        Tag::Compound(Compound::from([("a".into(), t)]))
                    });
                    actors::set_carried_data(cargo::key(id, 0), data);
                    mark_unsaved();
                    written.push(flush(&mut s.level()));
                    assert!(peek(&s).is_some(), "{deep}");
                }
                assert!(written[0] && !written[14] && written.is_sorted_by(|a, b| a >= b));
            });
        });
    }
}
