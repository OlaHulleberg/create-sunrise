//! Create's blocks in a structure the game places itself (a structure block's, `/place
//! template`'s), turned and mirrored as their own `rotate` and `mirror` say. The game turns
//! `axis` alone and puts a mod block's other properties at their defaults.

use super::states;
use crate::platform::{
    BlockPart, BlockState, MirrorEvent, Registrar, RotateEvent, StructureMirror, StructureRotation,
    WorldgenHost,
};
use create_engine::Block;
use create_engine::schematic::{Mirror, Rotation, TURNED, mirror_state, rotate_state};
use std::collections::BTreeMap;

pub(in crate::glue) fn register(r: &mut dyn Registrar) {
    for block in Block::ALL {
        states::block_part(r, block, Turned(block));
    }
}

pub(in crate::glue) struct Turned(pub(in crate::glue) Block);

impl Turned {
    /// `state` with its properties as `turn` leaves them.
    pub(in crate::glue) fn by(
        &self,
        context: &dyn WorldgenHost,
        state: BlockState,
        turn: impl FnOnce(&str, &mut BTreeMap<String, String>),
    ) -> Option<BlockState> {
        let was: BTreeMap<String, String> = TURNED
            .iter()
            .filter_map(|key| Some(((*key).to_owned(), context.state_property(state, key)?)))
            .collect();
        let mut props = was.clone();
        turn(self.0.name(), &mut props);
        props
            .iter()
            .filter(|(key, value)| was.get(*key) != Some(value))
            .try_fold(state, |state, (key, value)| {
                context.state_with_property(state, key, value)
            })
    }
}

#[crate::platform::sunrise_part]
impl BlockPart for Turned {
    fn rotate(&self, context: &dyn WorldgenHost, event: &mut RotateEvent<'_>) {
        let r = match event.rotation {
            StructureRotation::Clockwise90 => Rotation::Clockwise90,
            StructureRotation::Clockwise180 => Rotation::Clockwise180,
            StructureRotation::Counterclockwise90 => Rotation::Counterclockwise90,
            _ => return,
        };
        if let Some(turned) = self.by(context, event.state, |n, p| rotate_state(n, p, r)) {
            *event.rotated = turned;
        }
    }

    fn mirror(&self, context: &dyn WorldgenHost, event: &mut MirrorEvent<'_>) {
        let m = match event.mirror {
            StructureMirror::LeftRight => Mirror::LeftRight,
            StructureMirror::FrontBack => Mirror::FrontBack,
            _ => return,
        };
        if let Some(turned) = self.by(context, event.state, |n, p| mirror_state(n, p, m)) {
            *event.mirrored = turned;
        }
    }
}
