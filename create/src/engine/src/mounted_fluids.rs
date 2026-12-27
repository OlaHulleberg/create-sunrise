//! Mounted fluid storage and portable fluid interfaces (Create's `MountedStorageManager` and
//! `PortableStorageInterfaceMovement`): what one carried tank holds and accepts, which of a
//! structure's tanks an interface reaches, and which portable interfaces pair.

use crate::tank::{Fluid, Tank};

/// The storage kind shared with Create's own mounted fluid tanks and interfaces. A registered
/// storage or interface with no kind of its own uses this scope.
pub const DEFAULT_KIND: u32 = 0;

/// One fluid tank a moving structure carries: Create's own fluid tank, or an addon block's
/// tank snapshotted through its `FLUIDS` capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MountedTank {
    /// What it holds.
    pub tank: Tank,
    /// The most it holds, in millibuckets.
    pub capacity: u32,
    /// The storage kind an interface reaches; [`DEFAULT_KIND`] for Create's own tanks and
    /// registered storage in Create's scope.
    pub kind: u32,
    /// Its contents can't be read as an engine fluid (a fluid whose mod is gone, a potion with
    /// no contents, or another value the capability can't map). It is kept in the block's saved
    /// data and restored at landing but no interface sees or changes it.
    pub opaque: bool,
    /// A creative tank's (`CreativeSmartFluidTank`): it gives its fluid without end, and takes
    /// any fluid and keeps none.
    pub endless: bool,
}

impl MountedTank {
    /// One block of a creative tank giving `fluid`, `capacity` at a time.
    pub fn endless(capacity: u32, fluid: Option<Fluid>) -> Self {
        Self {
            tank: Tank {
                fluid,
                amount: fluid.map_or(0, |_| capacity),
            },
            endless: true,
            ..Self::empty(capacity, DEFAULT_KIND)
        }
    }

    /// An empty tank of `capacity` in `kind`.
    pub fn empty(capacity: u32, kind: u32) -> Self {
        Self {
            tank: Tank::default(),
            capacity,
            kind,
            opaque: false,
            endless: false,
        }
    }

    /// A tank of `capacity` in `kind` whose contents are kept only in the block's saved data.
    pub const fn opaque(capacity: u32, kind: u32) -> Self {
        Self {
            tank: Tank {
                fluid: None,
                amount: 0,
            },
            capacity,
            kind,
            opaque: true,
            endless: false,
        }
    }

    /// `FluidTank.fill`: as much of `amount` of `fluid` as fits, if `accepts` (the tank's own
    /// fluid filter) passes it and the tank is not opaque; what went in.
    pub fn fill(&mut self, fluid: Fluid, amount: u32, accepts: bool) -> u32 {
        if !accepts || self.opaque {
            return 0;
        }
        if self.endless {
            return amount;
        }
        self.tank.fill_amount(fluid, amount, self.capacity)
    }

    /// Whether some of `fluid` would go in, but for its filter.
    pub fn takes(&self, fluid: Fluid) -> bool {
        self.endless
            || self.tank.amount < self.capacity && self.tank.fluid.is_none_or(|held| held == fluid)
    }

    /// `FluidTank.drain` of `fluid`: up to `amount`; what came out.
    pub fn drain(&mut self, fluid: Fluid, amount: u32) -> u32 {
        if self.opaque || self.tank.fluid != Some(fluid) {
            return 0;
        }
        if self.endless {
            return amount.min(self.tank.amount);
        }
        self.tank.drain_amount(amount).map_or(0, |d| d.1)
    }

    /// Whether a portable interface of storage kind `kind` reaches this tank: the kinds match
    /// and its contents are readable by the engine.
    pub fn reached(&self, kind: u32) -> bool {
        !self.opaque && self.kind == kind
    }
}

/// A portable storage interface's kind and pairing identity (`PortableStorageInterfaceMovement`,
/// `getStationaryInterfaceAt`): an item or fluid interface, whose block it is, and the storage
/// kind it reaches. `identity` is `0` for Create's own interfaces and blocks acting as them
/// without a registration, which pair with one another; a registered interface has its own
/// identity and pairs only with the same block. `kind` is [`DEFAULT_KIND`] for Create's own
/// interfaces and plain aliases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Interface {
    pub fluid: bool,
    pub identity: u32,
    pub kind: u32,
}

impl Interface {
    /// Create's item interface.
    pub const ITEM: Self = Self {
        fluid: false,
        identity: 0,
        kind: DEFAULT_KIND,
    };
    /// Create's fluid interface.
    pub const FLUID: Self = Self {
        fluid: true,
        identity: 0,
        kind: DEFAULT_KIND,
    };

    /// An interface of kind `fluid`, with pairing identity `identity`, reaching
    /// [`DEFAULT_KIND`].
    pub const fn new(fluid: bool, identity: u32) -> Self {
        Self {
            fluid,
            identity,
            kind: DEFAULT_KIND,
        }
    }

    /// An interface of kind `fluid`, with pairing identity `identity`, reaching storage `kind`.
    pub const fn scoped(fluid: bool, identity: u32, kind: u32) -> Self {
        Self {
            fluid,
            identity,
            kind,
        }
    }
}

/// What `amount` of `fluid` the reached tanks can give, the first fluid among them that `only`
/// admits (any when `None`), capped to `amount`: `InterfaceFluidHandler.drain`'s simulated offer.
pub fn offer(
    tanks: &[MountedTank],
    only: Option<Fluid>,
    amount: u32,
    kind: u32,
) -> Option<(Fluid, u32)> {
    let fluid = tanks
        .iter()
        .filter(|t| t.reached(kind))
        .find_map(|t| t.tank.fluid.filter(|f| only.is_none_or(|want| want == *f)))?;
    let have = tanks
        .iter()
        .filter(|t| t.reached(kind) && t.tank.fluid == Some(fluid))
        .fold(0u32, |n, t| n.saturating_add(t.tank.amount));
    Some((fluid, have.min(amount)))
}

/// Fills the reached tanks in order from `amount` of `fluid` (`CombinedTankWrapper.fill`):
/// `accepts(i)` is tank `i`'s own filter, asked only for a tank that could take some. Returns how much went in.
pub fn fill(
    tanks: &mut [MountedTank],
    fluid: Fluid,
    amount: u32,
    kind: u32,
    mut accepts: impl FnMut(usize) -> bool,
) -> u32 {
    let mut left = amount;
    for (i, tank) in tanks.iter_mut().enumerate() {
        if left == 0 {
            break;
        }
        if !tank.reached(kind) || !tank.takes(fluid) || !accepts(i) {
            continue;
        }
        left -= tank.fill(fluid, left, true);
    }
    amount - left
}

/// Drains `fluid` from the reached tanks in order, up to `amount`; what came out.
pub fn drain(tanks: &mut [MountedTank], fluid: Fluid, amount: u32, kind: u32) -> u32 {
    let mut left = amount;
    for tank in tanks.iter_mut().filter(|t| t.reached(kind)) {
        if left == 0 {
            break;
        }
        left -= tank.drain(fluid, left);
    }
    amount - left
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tank(fluid: Option<Fluid>, amount: u32, capacity: u32, kind: u32) -> MountedTank {
        MountedTank {
            tank: Tank { fluid, amount },
            capacity,
            kind,
            opaque: false,
            endless: false,
        }
    }

    #[test]
    fn a_creative_tank_gives_without_end_and_takes_any_fluid() {
        let of = |f| MountedTank::endless(8_000, f);
        let was = [of(Some(Fluid::Lava)), of(None)];
        let mut tanks = was;
        assert_eq!(offer(&tanks, None, 100_000, 0), Some((Fluid::Lava, 8_000)));
        for _ in 0..3 {
            assert_eq!(drain(&mut tanks, Fluid::Lava, 5_000, 0), 5_000);
        }
        assert_eq!(drain(&mut tanks, Fluid::Water, 500, 0), 0);
        assert_eq!(fill(&mut tanks, Fluid::Water, 9_000, 0, |_| true), 9_000);
        assert_eq!(tanks, was);
    }

    #[test]
    fn a_tank_fills_only_when_its_filter_accepts_and_within_capacity() {
        let mut t = MountedTank::empty(8_000, DEFAULT_KIND);
        assert_eq!(t.fill(Fluid::Water, 500, false), 0);
        assert_eq!(t.tank.fluid, None);
        assert_eq!(t.fill(Fluid::Lava, 5_000, true), 5_000);
        assert_eq!(t.fill(Fluid::Lava, 5_000, true), 3_000);
        assert_eq!(t.fill(Fluid::Water, 1_000, true), 0);
        assert_eq!((t.tank.fluid, t.tank.amount), (Some(Fluid::Lava), 8_000));
        assert_eq!(t.drain(Fluid::Water, 100), 0);
        assert_eq!(t.drain(Fluid::Lava, 2_000), 2_000);
        assert_eq!(t.drain(Fluid::Lava, 9_000), 6_000);
        assert_eq!((t.tank.fluid, t.tank.amount), (None, 0));
    }

    #[test]
    fn a_tank_reaches_only_its_own_kind_and_opaque_tanks_reach_none() {
        let water = tank(Some(Fluid::Water), 1_000, 8_000, DEFAULT_KIND);
        let lava = tank(Some(Fluid::Lava), 2_000, 8_000, 7);
        let empty = MountedTank::empty(8_000, 7);
        let opaque = MountedTank::opaque(8_000, DEFAULT_KIND);
        assert!(water.reached(DEFAULT_KIND) && !water.reached(7));
        assert!(!lava.reached(DEFAULT_KIND) && lava.reached(7));
        assert!(!empty.reached(DEFAULT_KIND) && empty.reached(7));
        assert!(!opaque.reached(DEFAULT_KIND) && !opaque.reached(7));
        let mut opaque = opaque;
        assert_eq!(opaque.fill(Fluid::Lava, 100, true), 0);
        assert_eq!(opaque.drain(Fluid::Lava, 100), 0);
    }

    #[test]
    fn interfaces_pair_only_with_their_own_kind_and_identity() {
        let create = Interface::FLUID;
        let addon_a = Interface::scoped(true, 1, DEFAULT_KIND);
        let addon_b = Interface::scoped(true, 2, DEFAULT_KIND);
        let other_scope = Interface::scoped(true, 1, 7);
        assert_eq!(create, Interface::FLUID);
        assert_eq!(create, Interface::new(true, 0));
        assert_ne!(create, Interface::ITEM);
        assert_ne!(create, addon_a);
        assert_eq!(addon_a, Interface::scoped(true, 1, DEFAULT_KIND));
        assert_ne!(addon_a, addon_b);
        assert_ne!(addon_a, other_scope);
        assert_ne!(Interface::ITEM, addon_a);
        assert_ne!(Interface::new(false, 1), addon_a);
    }

    #[test]
    fn fill_skips_unreached_and_refused_tanks_and_continues_to_the_next() {
        let mut tanks = [
            tank(Some(Fluid::Water), 7_000, 8_000, DEFAULT_KIND),
            MountedTank::empty(8_000, 7),
            tank(Some(Fluid::Lava), 6_000, 8_000, 7),
        ];
        let mut asked = Vec::new();
        let took = fill(&mut tanks, Fluid::Lava, 4_000, 7, |i| {
            asked.push(i);
            i == 1
        });
        assert_eq!(took, 4_000);
        assert_eq!(asked, vec![1]);
        assert_eq!(
            (tanks[0].tank.fluid, tanks[0].tank.amount),
            (Some(Fluid::Water), 7_000)
        );
        assert_eq!(
            (tanks[1].tank.fluid, tanks[1].tank.amount),
            (Some(Fluid::Lava), 4_000)
        );
        assert_eq!(
            (tanks[2].tank.fluid, tanks[2].tank.amount),
            (Some(Fluid::Lava), 6_000)
        );
        // Create's fluid interface skips storage in another kind and reaches only its own.
        let mut all = [
            tank(Some(Fluid::Water), 7_000, 8_000, DEFAULT_KIND),
            MountedTank::empty(8_000, 7),
        ];
        let mut asked = Vec::new();
        let took = fill(&mut all, Fluid::Lava, 2_000, DEFAULT_KIND, |i| {
            asked.push(i);
            true
        });
        assert_eq!(took, 0);
        assert!(asked.is_empty());
        assert_eq!(
            (all[0].tank.fluid, all[0].tank.amount),
            (Some(Fluid::Water), 7_000)
        );
        assert_eq!((all[1].tank.fluid, all[1].tank.amount), (None, 0));
    }

    #[test]
    fn offer_and_drain_follow_the_interface_scope() {
        let mut tanks = [
            tank(Some(Fluid::Water), 1_000, 8_000, DEFAULT_KIND),
            tank(Some(Fluid::Lava), 600, 8_000, 7),
            tank(Some(Fluid::Lava), 700, 8_000, 7),
        ];
        assert_eq!(
            offer(&tanks, None, 500, DEFAULT_KIND),
            Some((Fluid::Water, 500))
        );
        assert_eq!(offer(&tanks, Some(Fluid::Lava), 5_000, DEFAULT_KIND), None);
        assert_eq!(
            offer(&tanks, Some(Fluid::Lava), 5_000, 7),
            Some((Fluid::Lava, 1_300))
        );
        assert_eq!(offer(&tanks, Some(Fluid::Water), 5_000, 7), None);
        assert_eq!(drain(&mut tanks, Fluid::Lava, 1_000, 7), 1_000);
        assert_eq!(tanks[0].tank.amount, 1_000);
        assert_eq!(tanks[1].tank.amount, 0);
        assert_eq!(tanks[1].tank.fluid, None);
        assert_eq!(tanks[2].tank.amount, 300);
        // The default tank is never drained by another kind, nor another kind by the default.
        assert_eq!(drain(&mut tanks, Fluid::Water, 1_000, 7), 0);
        assert_eq!(drain(&mut tanks, Fluid::Lava, 300, DEFAULT_KIND), 0);
        assert_eq!(drain(&mut tanks, Fluid::Water, 400, DEFAULT_KIND), 400);
        assert_eq!(tanks[0].tank.amount, 600);
    }
}
