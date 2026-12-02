//! Vector helpers the train code shares (Create's `Vec3` operations).

use crate::bezier::Vec3;

pub(super) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(super) fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(super) fn scale(a: Vec3, f: f64) -> Vec3 {
    [a[0] * f, a[1] * f, a[2] * f]
}

pub(super) fn mid(a: Vec3, b: Vec3) -> Vec3 {
    [
        (a[0] + b[0]) / 2.0,
        (a[1] + b[1]) / 2.0,
        (a[2] + b[2]) / 2.0,
    ]
}

pub(super) fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

pub(super) fn distance(a: Vec3, b: Vec3) -> f64 {
    length(sub(a, b))
}

pub(super) fn distance_between(a: Vec3, b: Vec3) -> f64 {
    distance(a, b)
}

pub(super) fn unit(d: Vec3) -> Vec3 {
    let l = length(d);
    if l < 1.0e-6 {
        [1.0, 0.0, 0.0]
    } else {
        [d[0] / l, d[1] / l, d[2] / l]
    }
}
