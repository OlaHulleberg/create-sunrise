## A fluid interface on a train carriage (#719) in game on Dev `ba1f24e` (branch `cs-integrator-fluid-interface-carriage`)

| Case | Create | Port |
|---|---|---|
| Train parked with a tank carriage and a portable fluid interface, a stationary interface with a pump and a source tank | the interface engages and the pump fills the carried tank | engages; the source went 2856 to 560 mB in about 16 s and then to 0, the drawn tank holds water (`shots/fluid-interface-carriage/train_drain_13.png`). Before the fix a carriage's fluid interface never connected |
| Stationary interface placed next to the carriage's interface (no gap) | n/a | did not engage; it engaged with one block of gap (the lookup is `centre + 1.85 * facing`), as the item interface does |
| Pump reversed (motor facing south) on the train | the carried tank drains into the source | not shown: the source stayed 0. A temporary log in `pfi_offer` was never hit during the run, so the pump never asked the interface for fluid: it is the pump or network side, not the engagement. The cart drain case was not re-run |
| Item interface and fluid interface on a carriage | each meets its own kind | unit test `a_carried_interface_finds_the_stationary_one_of_its_own_block` |
| Two stand-ins of one carriage (either side of a portal) after a tank changed | each sends the change once | unit tests `each_entity_showing_a_structure_sends_a_change_once` and the cooldown test; a carriage going away takes its per-stand-in state with it in `prune` (the shared mark dies with `retain_storage`). Not run across a real portal |

Not run: the `can_transfer` log on the cart; drain on the parked cart; a real portal.

