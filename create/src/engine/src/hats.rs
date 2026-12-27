//! The hats of conductors and stock keepers (`EntityHats`, `CreateHatArmorLayer`, `TrainHatInfo`).

/// `TrainHatInfo`: where one kind of mob wears a hat, as Create's `train_hat_info` tells.
#[derive(Clone, Debug, PartialEq)]
pub struct HatInfo {
    /// The model part it sits on, by its path of names; empty for the head.
    pub part: String,
    pub cube: usize,
    /// In texels.
    pub offset: [f32; 3],
    pub scale: f32,
}

impl Default for HatInfo {
    fn default() -> Self {
        HatInfo {
            part: String::new(),
            cube: 0,
            offset: [0.0; 3],
            scale: 1.0,
        }
    }
}

/// `PartialModel getHatFor`: which hat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hat {
    Train,
    Logistics,
}

impl Hat {
    /// `shouldRenderTrainHat`, then `getLogisticsHatFor`: one on a conductor's seat, if the train
    /// runs a schedule or it is a player; else one on a seat beside exactly one stock ticker.
    pub fn on_train(conductor_seat: bool, scheduled: bool, player: bool) -> Option<Hat> {
        (conductor_seat && (scheduled || player)).then_some(Hat::Train)
    }

    pub fn beside(tickers: usize) -> Option<Hat> {
        (tickers == 1).then_some(Hat::Logistics)
    }

    /// The blocks where [`Hat::beside`] counts, from the wearer's.
    pub fn sides() -> impl Iterator<Item = [i32; 3]> {
        [[0, -1], [0, 1], [-1, 0], [1, 0]]
            .into_iter()
            .flat_map(|[x, z]| [[x, 0, z], [x, 1, z]])
    }
}

/// `getHeadPart` and `getAdjustedPart`: the part of a model the hat of `info` sits on. `child` is a
/// part's child by name, `named` any part by name. A part the model has not is passed over.
pub fn part_of(
    info: &HatInfo,
    root: usize,
    child: impl Fn(usize, &str) -> Option<usize>,
    named: impl Fn(&str) -> Option<usize>,
) -> usize {
    let head = ["head_parts", "head"].into_iter().find_map(&named);
    let mut path = info.part.split('/').filter(|p| !p.is_empty());
    let Some(first) = path.next() else {
        return head.unwrap_or(root);
    };
    let from = child(root, first)
        .or_else(|| child(head?, first))
        .or_else(|| named(first))
        .or(head)
        .unwrap_or(root);
    path.fold(from, |at, name| child(at, name).unwrap_or(at))
}

/// Where the hat sits on the part's box from `min` to `max`, in blocks, and its size.
pub fn seat(info: &HatInfo, min: [f32; 3], max: [f32; 3]) -> ([f32; 3], f32) {
    let [x, y, z] = info.offset;
    let wide = (max[0] - min[0]).max(max[2] - min[2]);
    (
        [x, min[1] - max[1] + y, z].map(|v| v / 16.0),
        wide / 8.0 * info.scale,
    )
}

/// Who wears a hat in a player's level, for that player's client.
pub const CHANNEL: &str = "create:hats";

pub fn encode(hats: &[(u32, Hat)]) -> Vec<u8> {
    hats.iter()
        .flat_map(|(id, hat)| {
            let [a, b, c, d] = id.to_le_bytes();
            [a, b, c, d, u8::from(*hat == Hat::Logistics)]
        })
        .collect()
}

pub fn decode(data: &[u8]) -> Option<Vec<(u32, Hat)>> {
    let (rows, rest) = data.as_chunks::<5>();
    rest.is_empty().then_some(())?;
    rows.iter()
        .map(|&[a, b, c, d, hat]| {
            let hat = match hat {
                0 => Hat::Train,
                1 => Hat::Logistics,
                _ => return None,
            };
            Some((u32::from_le_bytes([a, b, c, d]), hat))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conductors_and_keepers_wear_theirs() {
        assert_eq!(Hat::on_train(true, true, false), Some(Hat::Train));
        assert_eq!(Hat::on_train(true, false, true), Some(Hat::Train));
        assert_eq!(Hat::on_train(true, false, false), None);
        assert_eq!(Hat::on_train(false, true, true), None);
        assert_eq!(
            [0, 1, 2].map(Hat::beside),
            [None, Some(Hat::Logistics), None]
        );
        assert_eq!(Hat::sides().count(), 8);
        assert!(Hat::sides().all(|[x, y, z]| x.abs() + z.abs() == 1 && (0..2).contains(&y)));
    }

    #[test]
    fn a_hat_finds_its_part_by_path_and_else_the_head() {
        // (name, parent)
        const PARTS: [(&str, usize); 8] = [
            ("root", 9),
            ("body", 0),
            ("neck", 1),
            ("head", 1),
            ("head", 0),
            ("real_head", 4),
            ("tip", 4),
            ("tip", 1),
        ];
        let find = |part: &str| {
            let info = HatInfo {
                part: part.into(),
                ..HatInfo::default()
            };
            part_of(
                &info,
                0,
                |at, name| PARTS.iter().position(|p| *p == (name, at)),
                |name| PARTS.iter().rposition(|p| p.0 == name),
            )
        };
        assert_eq!(find(""), 4);
        assert_eq!(find("body"), 1);
        assert_eq!(find("body/head"), 3);
        assert_eq!(find("body/none/head"), 3);
        assert_eq!(find("real_head"), 5);
        assert_eq!(find("tip"), 6);
        assert_eq!(find("neck"), 2);
        assert_eq!(find("none"), 4);
        let bare = part_of(&HatInfo::default(), 0, |_, _| None, |_| None);
        assert_eq!(bare, 0);
    }

    #[test]
    fn a_hat_sits_on_its_box_as_wide_as_that() {
        let info = HatInfo {
            offset: [1.0, 2.0, -4.0],
            scale: 0.5,
            ..HatInfo::default()
        };
        let (at, size) = seat(&info, [-4.0, -8.0, -4.0], [4.0, 0.0, 12.0]);
        assert_eq!(at, [0.0625, -0.375, -0.25]);
        assert_eq!(size, 1.0);
    }

    #[test]
    fn hats_cross_the_wire() {
        let hats = [(7, Hat::Train), (u32::MAX, Hat::Logistics)];
        assert_eq!(decode(&encode(&hats)), Some(hats.to_vec()));
        assert_eq!(decode(&[]), Some(Vec::new()));
        assert_eq!(decode(&[1, 0, 0, 0]), None);
        assert_eq!(decode(&[1, 0, 0, 0, 2]), None);
    }
}
