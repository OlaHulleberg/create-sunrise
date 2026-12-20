//! Railways the train tests build and the helpers that put trains on them.

use super::assembly::{Layout, Structure, layout};
use super::railway::Railway;
use super::train::{Train, TrainOnTrack};
use crate::bezier::Vec3;
use crate::network::Place;
use crate::schedule::Runtime;
use crate::track::TrackShape;
use crate::track_curves::{Curves, Saved};
use std::collections::HashMap;

const UP: Vec3 = [0.0, 1.0, 0.0];

pub(super) fn at(pos: [i32; 3]) -> Place {
    Place { dim: 0, pos }
}

pub(super) fn line(
    tracks: &mut HashMap<[i32; 3], TrackShape>,
    from: [i32; 3],
    step: [i32; 3],
    n: i32,
    shape: TrackShape,
) {
    for i in 0..n {
        tracks.insert(
            [
                from[0] + step[0] * i,
                from[1] + step[1] * i,
                from[2] + step[2] * i,
            ],
            shape,
        );
    }
}

/// An L: x from -40 to 2 at z = 0, a quarter turn to the south, x = 10 from z = 8 to 50.
pub(super) fn l_shape() -> Railway {
    let mut r = Railway::default();
    let mut t = HashMap::new();
    line(&mut t, [-40, 64, 0], [1, 0, 0], 43, TrackShape::Xo);
    line(&mut t, [10, 64, 8], [0, 0, 1], 43, TrackShape::Zo);
    for (p, s) in t {
        r.set_track(at(p), s);
    }
    r
}

pub(super) fn l_curves() -> Curves {
    let mut c = Curves::default();
    c.add(Saved {
        from: [2, 64, 0],
        to: [10, 64, 8],
        starts: [[3.0, 64.0, 0.5], [10.5, 64.0, 8.0]],
        axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0]],
        normals: [UP, UP],
        girder: false,
        material: crate::track::STOCK_MATERIAL.to_owned(),
    });
    c
}

pub(super) fn assemble(r: &mut Railway, under: &[[i32; 3]], front: Vec3) -> usize {
    let on: Vec<Place> = under.iter().map(|p| at(*p)).collect();
    let train = Train::on_bogeys(&r.net, &on, front).expect("on the track");
    let id = r.next_id();
    let key = r.next_key(0x1234_5678_9abc_def0);
    r.trains.push(TrainOnTrack {
        id,
        key,
        train,
        cars: vec![Vec::new(); under.len()],
        heading: [1, 0],
        schedule: None,
        runtime: Runtime::new(),
        idle: 0,
        sent: Default::default(),
        way: Default::default(),
        fresh: true,
        name: String::new(),
        icon: 0,
        players: 0,
        probes: Default::default(),
        // Driven both ways, as its controls allow (`double_ended`).
        conductors: vec![[true, true]; under.len()],
        block_conductors: Vec::new(),
    });
    r.trains.len() - 1
}

/// A straight run of track along x from x = 0 to `n - 1` at z = 0.
pub(super) fn straight(n: i32) -> Railway {
    let mut r = Railway::default();
    let mut t = HashMap::new();
    line(&mut t, [0, 64, 0], [1, 0, 0], n, TrackShape::Xo);
    for (p, s) in t {
        r.set_track(at(p), s);
    }
    r
}

pub(super) fn structure(blocks: usize, bogeys: &[i32], forward: bool) -> Structure {
    Structure {
        blocks,
        bogeys: bogeys.to_vec(),
        forward,
        ..Structure::default()
    }
}

/// Bogeys at 0, 3, 8 and 13 along a station's track: the first two carry one carriage (two
/// bogeys), the others one each; controls in the first face forward.
pub(super) fn three_carriage_layout() -> Layout {
    layout(&[0, 3, 8, 13], |i| match i {
        0 => structure(6, &[0, 3], true),
        2 => structure(3, &[8], false),
        _ => structure(2, &[13], false),
    })
    .expect("assembles")
}

pub(super) fn push(r: &mut Railway, train: Train) -> usize {
    let id = r.next_id();
    let mut on = TrainOnTrack::new(id, train);
    // Driven both ways, as its controls allow (`double_ended`).
    on.conductors = vec![[true, true]; on.train.carriages.len()];
    r.trains.push(on);
    r.trains.len() - 1
}

/// Level 0 east along x from 0 to 40 with a portal track at 40 (its portal at 41), level 1
/// from 100 to 140 with a portal track at 100 (its portal at 99), the two bound together.
pub(super) fn portal_railway() -> Railway {
    let mut r = Railway::default();
    for x in 0..40 {
        r.set_track(at([x, 64, 0]), TrackShape::Xo);
    }
    for x in 101..141 {
        r.set_track(
            Place {
                dim: 1,
                pos: [x, 64, 0],
            },
            TrackShape::Xo,
        );
    }
    let (a, b) = (
        at([40, 64, 0]),
        Place {
            dim: 1,
            pos: [100, 64, 0],
        },
    );
    r.set_track(a, TrackShape::Te);
    r.set_track(b, TrackShape::Tw);
    r.set_portal(a, Some(b));
    r.set_portal(b, Some(a));
    let curves = Curves::default();
    r.ensure([(0, &curves), (1, &curves)].into_iter());
    r
}
