//! What a client takes from a server's messages: a place a block can have, an offset a structure's
//! block can have and finite numbers. What else a record holds is drawn as it comes, so one that
//! fails these is left out.

/// Vanilla `Level.isInWorldBounds`: horizontal `Level.MAX_LEVEL_SIZE` and vertical
/// `DimensionType.MIN_Y..=DimensionType.MAX_Y`.
pub fn place(pos: [i32; 3]) -> bool {
    (-30_000_000..30_000_000).contains(&pos[0])
        && (-2032..=2031).contains(&pos[1])
        && (-30_000_000..30_000_000).contains(&pos[2])
}

/// How far a block of a structure is from its anchor at most, or a carriage from the next. A
/// structure's blocks hold together, so a real one is within the most blocks of one.
pub const MAX_OFFSET: u32 = 1 << 15;

pub fn offset(at: [i32; 3]) -> bool {
    at.iter().all(|v| v.unsigned_abs() <= MAX_OFFSET)
}

pub fn finite(numbers: impl IntoIterator<Item = f32>) -> bool {
    numbers.into_iter().all(f32::is_finite)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kinetics::Dir;
    use crate::{arm, chain_conveyor, deployer, depot, ejector, fan, gauge, press};

    const HERE: [i32; 3] = [1, 64, -3];
    const NOWHERE: [[i32; 3]; 4] = [
        [30_000_000, 64, 0],
        [0, 2032, 0],
        [0, i32::MIN, 0],
        [0, 64, i32::MAX],
    ];
    const NOT: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

    #[test]
    fn a_place_and_an_offset_are_bounded() {
        assert!(place(HERE) && place([-30_000_000, -2032, 29_999_999]));
        assert!(NOWHERE.iter().all(|p| !place(*p)));
        assert!(offset([-32768, 0, 32768]) && !offset([0, 32769, 0]) && !offset([i32::MIN; 3]));
    }

    /// How many of a record at `HERE`, some at places that aren't and some with a number that
    /// isn't finite `read` takes from their message: only the first is sound.
    fn sound<T>(record: impl Fn([i32; 3], f32) -> T, read: impl Fn(&[T]) -> usize) {
        let nowhere = NOWHERE.iter().map(|p| record(*p, 1.0));
        let not = NOT.iter().map(|v| record(HERE, *v));
        let all: Vec<T> = nowhere.chain(not).chain([record(HERE, 1.0)]).collect();
        assert_eq!(read(&all), 1);
    }

    #[test]
    fn records_with_a_place_or_number_that_cannot_be_are_left_out() {
        sound(
            |pos, dial| {
                (
                    pos,
                    gauge::Shown {
                        dial,
                        ..Default::default()
                    },
                )
            },
            |all| {
                gauge::encode(all)
                    .iter()
                    .map(|m| gauge::decode(m).len())
                    .sum()
            },
        );
        sound(
            |pos, reach| deployer::Shown {
                pos,
                facing: Dir::Up,
                deployer: Some(deployer::Deployer {
                    reach,
                    ..Default::default()
                }),
            },
            |all| deployer::decode(&deployer::encode(all)).len(),
        );
        sound(
            |pos, lid| ejector::Shown {
                lid,
                ..ejector::Shown::of(pos, &ejector::Ejector::default(), 0.0)
            },
            |all| {
                ejector::encode(all)
                    .iter()
                    .map(|m| ejector::decode(m).len())
                    .sum()
            },
        );
        sound(
            |pos, progress| arm::Shown {
                progress,
                ..arm::Shown::of(pos, &arm::Arm::new(false))
            },
            |all| arm::encode(all).iter().map(|m| arm::decode(m).len()).sum(),
        );
        sound(
            |pos, _| arm::Shown {
                points: vec![(pos, true)],
                ..arm::Shown::of(HERE, &arm::Arm::new(false))
            },
            |all| {
                let taken = arm::encode(&all[..4]);
                taken.iter().map(|m| arm::decode(m).len()).sum::<usize>() + 1
            },
        );
        sound(
            |pos, side_offset| depot::Contents {
                pos,
                held: depot::Held {
                    position: 0.5,
                    from: None,
                    angle: 0,
                    side_offset,
                    locked: false,
                    fan: Default::default(),
                },
                stacks: vec![(0, "minecraft:stone".into(), 1)],
            },
            |all| {
                depot::encode(all)
                    .iter()
                    .map(|m| depot::decode(m).len())
                    .sum()
            },
        );
        sound(
            |pos, speed| fan::Seen {
                pos,
                facing: Dir::Up,
                speed,
                current: Default::default(),
            },
            |all| {
                fan::decode_seen(&fan::encode_seen(all), |_| None)
                    .unwrap()
                    .len()
            },
        );
        sound(
            |pos, _| (pos, press::Press::default()),
            |all| press::decode(&press::encode(&all[..4]).concat()).len() + 1,
        );
        let package = |pos, angle| chain_conveyor::Drawn {
            id: 1,
            item: "minecraft:stone".into(),
            looping: false,
            angle,
            degrees: 0.0,
            at: [0.0; 3],
            velocity: [0.0; 3],
            yaw: 0.0,
            connection: Some(pos),
            chain_pos: 0.0,
        };
        sound(package, |all| {
            let message = chain_conveyor::encode(HERE, all);
            chain_conveyor::decode(&message).unwrap().1.len()
        });
        let lost = chain_conveyor::encode(NOWHERE[0], &[package(HERE, 0.0)]);
        assert!(chain_conveyor::decode(&lost).is_none());
    }
}
