//! Participating in Create's Redstone Link networks from another mod's block or controller
//! (`com.simibubi.create.content.redstone.link.LinkBehaviour`, `IRedstoneLinkable`,
//! `RedstoneLinkNetworkHandler`, `RedstoneLinkFrequencySlot`, `LinkHandler`, `LinkRenderer`).
//!
//! Register a block with [`register_link`] from `Hooks::register` on both sides, after declaring
//! its block entity type. Each block state returns [`LinkParticipant::transmitter`] or
//! [`LinkParticipant::receiver`] (or `None` to opt out). Create handles frequency slot tuning,
//! rendering the two frequency items on the block, clipboard cloning, linked-controller binding,
//! network propagation within the server's `linkRange` ([`RANGE`] blocks by default), chunk unload
//! cleanup, and NBT persistence.
//! Addon controller binding extends Java's `LinkedControllerItem`, which binds only to Create's
//! own link. `FrequencyFirst`, `FrequencyLast` and `LastKnownPosition` come from Java's
//! `LinkBehaviour`; `Transmit` and `Receive` come from `RedstoneLinkBlockEntity`.
//!
//! Call [`notify_signal_change`] when a transmitter's signal changes without a block-state or
//! neighbour-block change (for example, from block entity logic or clicks), or [`refresh`] when
//! block entity data changes the block's mode or slot layout.
//!
//! Controllers and blocks without on-block slots can also inspect and tune any link
//! ([`frequencies`], [`set_frequency`], [`received_signal`], [`transmitted_signal`],
//! [`has_loaded_power`], [`is_listened`]) or manage virtual transmitters
//! ([`add_virtual_transmitter`], [`update_virtual_transmitter`], [`remove_virtual_transmitter`]).

#[doc(inline)]
pub use crate::glue::redstone::addon_links::{
    Frequencies, FrequencySlot, LINK_RANGE as RANGE, LinkFn, LinkMode, LinkParticipant, LinkQuery,
    LinkSlots, RegisterLinkError, SignalCallback, SignalChange, SignalFn, SignalQuery,
    VirtualLinkId, add_virtual_transmitter, frequencies, has_loaded_power, is_listened,
    notify_signal_change, received_signal, refresh, register_link, remove_virtual_transmitter,
    set_frequency, transmitted_signal, update_virtual_transmitter,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::Direction;

    fn tx_zero(_: &SignalQuery<'_>) -> i32 {
        0
    }

    fn rx_noop(_: &mut SignalChange<'_>) {}

    #[test]
    fn slots_and_participant_builders_match_defaults() {
        let s = FrequencySlot::new([0.2, 0.5, 0.1], Direction::South);
        assert_eq!(s.offset, [0.2, 0.5, 0.1]);
        assert_eq!(s.facing, Direction::South);
        assert!((s.scale - 0.4975).abs() < 1e-6);
        assert_eq!(s.rotation, None);

        let sanitized = s.with_scale(-1.0).with_rotation(f32::NAN, 90.0);
        assert!((sanitized.scale - 0.4975).abs() < 1e-6);
        assert_eq!(sanitized.rotation, None);

        let custom = s.with_scale(0.4).with_rotation(45.0, 0.0);
        assert!((custom.scale - 0.4).abs() < 1e-6);
        assert_eq!(custom.rotation, Some([45.0, 0.0]));

        let rl = LinkSlots::redstone_link(Direction::Up);
        assert!(rl.first.is_some() && rl.last.is_some());
        let none = LinkSlots::none();
        assert!(none.first.is_none() && none.last.is_none());

        let tx = LinkParticipant::transmitter(rl, tx_zero);
        assert!(matches!(tx.mode, LinkMode::Transmit(_)));
        let rx = LinkParticipant::receiver(none, rx_noop);
        assert!(matches!(rx.mode, LinkMode::Receive(_)));
        assert_eq!(Frequencies::new(None, None), Frequencies::default());
    }
}
