//! What a click on a block that conducts a train does
//! (`ConductorBlockInteractionBehavior.handlePlayerInteraction`).

/// What the clicking player holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InHand {
    Nothing,
    /// Not a schedule.
    Other,
    /// A schedule with that many stops; None: one never written (`ScheduleItem.getSchedule`).
    Schedule(Option<usize>),
}

/// The schedule a train has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnTrain {
    pub paused: bool,
    pub completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConductorClick {
    /// No controls beside the block along the train.
    NotInControl,
    /// The schedule, paused by a driver, runs on.
    Continue,
    RemoveWithEmptyHand,
    /// The schedule comes off the train into the hand.
    TakeBack,
    NoStops,
    HandOver,
    /// Taken, with nothing to do.
    Nothing,
    /// Not taken.
    Pass,
}

pub fn conductor_click(
    in_control: bool,
    on_train: Option<OnTrain>,
    hand: InHand,
) -> ConductorClick {
    if !in_control {
        return ConductorClick::NotInControl;
    }
    match (on_train, hand) {
        (Some(s), _) if s.paused && !s.completed => ConductorClick::Continue,
        (Some(_), InHand::Nothing) => ConductorClick::TakeBack,
        (Some(_), _) => ConductorClick::RemoveWithEmptyHand,
        (None, InHand::Nothing | InHand::Other) => ConductorClick::Nothing,
        (None, InHand::Schedule(None)) => ConductorClick::Pass,
        (None, InHand::Schedule(Some(0))) => ConductorClick::NoStops,
        (None, InHand::Schedule(Some(_))) => ConductorClick::HandOver,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_a_conducting_block_is_decided_in_creates_order() {
        use ConductorClick as C;
        let hands = [
            InHand::Nothing,
            InHand::Other,
            InHand::Schedule(None),
            InHand::Schedule(Some(0)),
            InHand::Schedule(Some(2)),
        ];
        let train = |paused, completed| Some(OnTrain { paused, completed });
        for (on_train, want) in [
            (
                None,
                [C::Nothing, C::Nothing, C::Pass, C::NoStops, C::HandOver],
            ),
            (train(true, false), [C::Continue; 5]),
            (
                train(false, false),
                [
                    C::TakeBack,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                ],
            ),
            (
                train(true, true),
                [
                    C::TakeBack,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                    C::RemoveWithEmptyHand,
                ],
            ),
        ] {
            for (hand, want) in hands.into_iter().zip(want) {
                assert_eq!(
                    conductor_click(true, on_train, hand),
                    want,
                    "{on_train:?} {hand:?}"
                );
                assert_eq!(conductor_click(false, on_train, hand), C::NotInControl);
            }
        }
    }
}
