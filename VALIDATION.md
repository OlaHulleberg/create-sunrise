# Validation

Checks below were run on branch `cs-integrator-pin-814d486` (Linux x86_64, Rust 1.99.1), pinned in
`create/sunrise-mod.toml` to the Sunrise Dev build at main `814d486a73389a36d02a4e5b1e04e43edd13a439`
(`dev-2026-12-02-814d486`). A Dev build is a test build with no stable mod API. `cargo sunrise-mod` used the release
tool and SDK of `sdk-814d486a73389a36d02a4e5b1e04e43edd13a439`.

In game on `814d486`: see "The pin moved to Dev `814d486`", "`/create debuginfo`" and "A crack on one part of a belt,
wheel or curve" below. `tools/create-fuzz/`'s Rust checks were run on `814d486`; `./run.sh fuzz check` against a
running server was not. Earlier in-game results below are historical, from the builds named in their headings.

## Standing on a moving train (branch `fix/train-player-contact`, #1001), in game on Dev `814d486`

**Every ride of the first three rounds had damage resistance on**, so they show who was lost or slipped, not who was hurt; a rider struck by their own
train kept their health. Single player was played with one carriage only, where the next one can't strike. Health was
watched without resistance in the fourth round, at the end of this section.

A log of each client tick (train, player, floor, boats, messages) showed eight causes:

- **The client's train jumped.** It kept its clock within a tick of the last message, so one that came late drew the train
  back and the next ones forward. `trains::Clock` now runs on, and slows down only if messages stay late two ticks in a row.
- **The server put the player back.** After a stall of over half a second their moves come in at once, the server refuses
  them ("moved too quickly") and has them where it last heard of them, off the train. The client now takes them along
  again, in hops of under 5 blocks a tick, and over a boat that is in the way there (`contact::Trail`; API_GAPS.md).
- **The server's copy of a player it doesn't hear from** stayed behind: the train ran it over, or it was kicked for floating.
  Who has stood on it for 10 ticks is now not run over until they stand on the level's own ground, or for 2 seconds after it last held
  them (fourth round, below), and on a dedicated server has a footing for those and up to 10 while they hang in the air.
- **Boats trailed the train on the client**, up to 4.8 blocks, and pushed the player. The server now says where on a
  structure each boat lies that no player steers, and clients draw it there.
- **The server held the player with the train's speed and a fall that never ended.** It sends that when they are hit: they flew
  off, in single player through the floor. It now holds no motion sideways.
- **Create's collider loses who stands on a fast or climbing carriage.** It takes a player along only after it has found
  them on the carriage where that now is. From about 0.9 blocks a tick who stands near the rear end is not found there, and on
  a slope it gives them the carriage's climb as a jump and leaves them in the air. The port's collider, translated from that
  code, loses them at the same ticks when fed the carriage's recorded places alone. A structure that goes over 0.3 blocks
  sideways in a tick now takes along who stood on it before the collider looks (`contact::carry`). Who jumps is still left behind.
- **The footing came up to the player's feet on a slope** and dragged them along by blocks. It now rises only with the structure.
  Nor does it follow a player over a boat, where it stood in their way down.
- **Some on the track went unhurt**, 4 of 48 on earlier builds of this fix and 1 of 8 on main in single player. Their client had pushed them to the train's speed before
  the server looked, and it hurts by the difference. The server now leaves that push out (`trains::unpushed`), as Create does.

**Where the port differs from Create on purpose**: the clock (`CarriageSyncData` closes a third of the gap a tick), the way back
after a stall, the 2 seconds, the boats' places, and that a fast structure takes a player along first, once even where two
carriages touch them. By its code, Create has none of these.

2026-12-15, a joined client on a dedicated server on one machine, flight not allowed; a proxy delayed or stopped the link
between them. "Before" is the branch #1007 came from (`fix/train-packets`), which lacks only a gantry change of main's at `67b8f983`. Thrown
off / legs of 100 blocks on a level, straight track, one carriage; then the slip on the train of those who stayed (mean / largest, blocks).

| Case, at 30 fps unless said | Before | Now |
|---|---|---|
| On foot, alone | 0 / 8, 0 / 0 | 0 / 8, 0 / 0 |
| Beside a boat | 0 / 8, 0.08 / 0.42 | 0 / 8, 0 / 0 |
| Beside an item and a boat with a zombie that hits them | 1 / 8, 1.43 / 4.27 | 0 / 8, 0.01 / 0.03 |
| Beside an item | Not run | 0 / 8, 0 / 0 |
| Walking ahead and back (one tick of a key is 0.22) | 0 / 8, 0.35 / 0.64 * | 0 / 8, 0.24 / 1.08 |
| 10 fps: alone; beside a boat | 0 / 8, 0 / 0; 0 / 8, 0.49 / 2.07 * | 0 / 8, 0 / 0; 0 / 8, 0 / 0 |
| 10 fps: beside the boat with the zombie | 3 / 4, 1.85 / 1.85 | 0 / 8, 0.05 / 0.25 |
| 10 fps: walking ahead and back | 0 / 8, 0 / 0 * | 0 / 8, 0.03 / 0.21 |
| Stalls of 1 s every 4 s: alone; beside a boat | 4 / 4; 4 / 4 | 0 / 8, 0 / 0; 0 / 8, 0 / 0 |
| Stalls of 1.6 s: alone; beside a boat | 3 / 3; 3 / 3 | 0 / 10, 0 / 0; 0 / 10, 0 / 0 |
| 100 ms each way: alone; beside a boat | Not run; 1 / 5, 0.92 / 3.37 | 0 / 6, 0 / 0; 0 / 6, 0 / 0 |
| Single player: alone; a boat; the boat with the zombie | Not run | 0 / 6, 0 / 0; 0 / 6, 0 / 0; 0 / 6, 0.01 / 0.03 |

\* With flight allowed on the server, which only keeps it from kicking who floats.

**Slope, curve, two carriages, two players.** A train of two carriages over 280 blocks with an S-curve and a slope of 5 blocks up in 24,
and back down, up to 1.1 blocks a tick; two joined clients stand on either carriage, each at 6 random places. "Before" is main at
`67b8f983`:

| | Before | Now |
|---|---|---|
| Up, 30 fps | 12 / 12 (8 on the slope, 4 on the level) | 0 / 12, 0.01 / 0.01 |
| Down, 30 fps | 5 / 12, 1.36 / 2.95 | 0 / 12, 0.04 / 0.32 |
| Up, 10 fps | 6 / 6 (4 on the slope, 2 on the level) | 0 / 6, 0.01 / 0.01 |
| Down, 10 fps | 0 / 6, 0.72 / 0.84 | 0 / 6, 0.01 / 0.01 |

Nobody was lost on the curve. The 0.32 is one player at the front end of the second carriage going down the slope, where the first
carriage's end touches them too.

"Now" in both tables was played before the last change, the one for who is on the track. With it, again on the server at 30 fps: up 0 / 6, 0.11 /
0.63, down 0 / 6, 0.01 / 0.02; on the level alone 0 / 4, 0 / 0, with the zombie 0 / 4, 0.01 / 0.01, walking 0 / 4, 0.32 / 0.43. The
0.63 is one player who drifted by 0.03 to 0.05 a tick; why was not traced.
And once more with main at `395eff75`: up 0 / 4, 0.01 / 0.01, down 0 / 4, 0.01 / 0.01, alone 0 / 4, 0 / 0, with the zombie 0 / 4, 0.01 / 0.02, walking 0 / 4, 0.16 / 0.21;
in single player alone 0 / 6, 0 / 0, beside a boat 0 / 6, 0 / 0, with the zombie 0 / 6, 0.01 / 0.05, walking 0 / 6, 0.18 / 0.43.
10 fps, the stalls, the delay and jumping were not played again after the last change.

A walk is the same on the moving train as on a still one: in every tick of 16 walks (before the last change) the player went as far on
the train as their own step. On the final code everything stays on an elevator at 32 and 256 rpm, a piston up and down and sideways at 64 and a bearing at 8, on the server and
in single player: an item, a zombie, a villager, boats (empty, with a zombie, with a villager) and a player on foot.
Only the player is up to 0.26 blocks off after the piston goes sideways, as before.

Someone on foot on the track is hit, 32 of 32 on the server (before: 23 of 23) and 8 of 8 in single player (before: 7 of 8).

A player who jumps on the moving train is left behind, before and now (2 of 2 each), as Create's collider takes only who touches a
structure along (`ContraptionCollider.java:280-311`).

Left: who hears nothing for over 2 seconds may still be run over. A guest in a LAN world gets no footing, as nobody is kicked there.

**After a review (second round).** The numbers above for stalls are for a level, straight track. Stalls on slopes and curves still lose riders
(#1052): the client's train runs straight on until it hears where the track went. The changes since then, each traced in game first:

- **The way back could go on for ever.** A client that stood still for 2.2 s or more had told of places over 9 blocks apart, found none in
  reach and hung in the air until the server kicked it. Its way back now has a place every few blocks, and it gives up if it isn't back
  after 40 ticks. A rider the server takes back each time may go on.
- **The server's count of ticks in the air ran on.** It goes by the last move it took. The player now stays where they were put for 3 ticks, on their
  footing, before they go on; and the footing reaches as far along a level way as the server lets them go
  (only after a silence since the third round, below).
- **A `/tp` to where the player boarded** within 5 seconds was taken for a put-back. The server now tells the client of it first.
- **A hit moved a rider** by the difference between their client's train and the server's: 0.45 blocks in a tick at 10 fps.
- **Boats** are told by `#minecraft:boat` and vanilla's chest boats by type, no longer by the end of their name.

2026-12-16, the same rig. "First round" is `2968910a`. Kicked or lost / rides:

| Case, dedicated server, level track unless said | Main `395eff75` | First round | Now |
|---|---|---|---|
| Client frozen 1.0 and 1.8 s, lost | Not run | Not run | 0 / 12 |
| Frozen 2.2 s | Not run | kicked 4 / 4 | 0 / 6 lost |
| Frozen 2.6 s | Not run | left behind 4 / 4 | 3 / 6 left behind, none kicked |
| Frozen 4 s | Not run | Not run | 6 / 6 left behind, none kicked |
| `/tp` to the boarding spot after 2.5 to 4.5 s | Not run | dragged to the train 5 / 5 | left there 5 / 5 |
| Stalls of 1 s: alone; a boat; the boat with the zombie | Not run | Not run | 0 / 8 each, 0 |
| 100 ms each way: alone; beside a boat | Not run | 0 / 6; 0 / 8 | 0 / 8; 0 / 8 |
| 10 fps: alone; a boat; the boat with the zombie | Not run | 0 / 8, 0; 0 / 8, 0; 0 / 8, 0.25 at most | 0 / 8 *; 0 / 8 *; 0 / 6, 0 |
| Slope and curve, no stalls, 30 and 10 fps | Not run | Not run | 0 / 8 and 0 / 8, 0.42 at most |
| The same line (four carriages), stalls of 1 and 1.6 s | Not run | lost 7 / 8 (30 fps) | still lost 14 / 16, none kicked |
| The same line, stalls of 1.2 to 4 s, half the time or more, 30 and 10 fps, kicked | 0 / 20 (30 fps only; all soon fell off) | Not run | 1 / 120 |
| Connection dead for 4.4 s from just after a slope, kicked | 10 / 16 | Not run | 1 / 8 |

Jumping: left behind 3 / 3, none kicked. Walking: 0 / 6 lost. Single player, alone and beside a boat: 0 / 6 each. Elevators, pistons and the bearing, on the server and in
single player: everything stays, the player up to 0.26 off after the piston goes sideways. All on the code of `5042f4a9` (but for a type's name), except what has a \*
and the walk, the elevators, pistons and bearing: those before the limit on the way back was last changed.

While a connection stalls, a client draws another rider behind where they stand, as their moves don't arrive: at the first stall by up to 5.6
blocks on main and 5.4 now. Just after it, for half a second, it is up
to 21 now, as the server puts that rider back and they return; on main they are lost.

Left: the last row, and the 1 in 120 is the same: the last move came in the tick after a way down, and then none for 82 ticks. The
server counts from the last move it took, and nobody has a footing there yet.

Not run: a real network, trains with more than four carriages, loops and upright curves, a Create game to compare with.

**After a re-check (third round).** The footing lay up to 10 blocks ahead of every rider on a level way all the time. It stopped a player
who stood a block lower in that line (79 to 137 put-backs a ride, none on main), and one who crossed ahead of a platform on a sideways piston.

- **It now goes as far ahead as the structure went without a move of the rider's**, and stays so for 2 seconds. A fixed number of ticks doesn't
  tell a stall from steady moves: without any stall, gaps of 1 and 2 ticks came at 10 fps and at 100 ms each way.
- **It keeps out of the way of other players**, also as far as a stall of theirs may bring them on.
- **It ends sooner** when the player left the structure by flying, in water or on a ladder: after 2 seconds (at once since the fourth round). By reading, it was up to 10.

2026-12-16, dedicated server, main `87b8f20f` merged in. Lost or kicked / riders, unless said:

| Case | Main `87b8f20f` | Now |
|---|---|---|
| B on the floor 2, 3.5 and 5 blocks ahead of A, who is a block higher, 2 rides each | B never put back; A off the block in 2 of the 6 | B never put back, A stays on |
| The same with A on a single block: B stands, walks across, walks past, 2 rides each | Not run | B never put back, all stay on |
| B walks across A's line, and past A, 2 rides each | B off the train in 1 of the 2 across | B never put back, all stay on |
| The same with A's client frozen twice for 1.5 s, B 5 blocks ahead | A lost 2 / 2 | A back 5 / 5, up to 1.2 off; B never put back |
| B crosses ahead of a sideways piston's platform at 64 and 16 rpm, 2 each | Walks across 4 / 4 | Walks across 4 / 4 |
| Clients frozen 1.0 and 2.2 s | Not run | 0 / 6 and 0 / 6 |
| Stalls of 1 s on level track: alone; beside a boat | Not run | 0 / 8; 0 / 8 |
| 100 ms each way, alone | Not run | 0 / 8 |
| 10 fps beside the boat with the zombie | Not run | 0 / 6 |
| Slopes and curve, 30 fps, no stalls | Not run | 0 / 8, 0.42 off at most |
| Hilly line, stalls of 1.2 to 4 s, kicked, 30 and 10 fps | Not run | 0 / 20 and 0 / 20; all lost, as before (#1052) |
| Elevator at 32 and 256 rpm, piston up and down, bearing, once each | Not run | All stay |
| Piston sideways at 64 rpm, the player | 3 / 3 stay, up to 0.26 off | 4 / 4 stay, up to 0.5 off |

A's 1.2 off comes from the game's own pushing between players: 0.00 off in 5 / 5 rides with a team's `collisionRule` at `never`, and in
4 / 4 without B.

Off the train by flying, and by `/tp` into water and onto a ladder: once each, the footing was gone after 2 seconds. The code before was not played
that way, so whether the ladder's own shape would have done is open.

Left: a piston at 64 rpm that turns from up to down puts its rider back once for 4 ticks, as the re-check found. Not run in this round: single
player, walking and jumping, the dead connection after a slope, the two players at 10 fps or with 100 ms, two clients that stall together on different heights.

**After a play test (fourth round).** In single player the next carriage of their own train struck riders near the end of one: the train's speed was
taken out of the player's (`trains::unpushed`), and who rides was only known on a dedicated server. The rule now, on every kind of server: a train
runs over nobody who is on any of its carriages (up to 3 ticks after the last contact), nor a player who rode a structure for 10 ticks and whom it last held up to
2 seconds ago. Standing on the level's own ground, flying, swimming or climbing ends that at once. Who is in the air isn't struck until they land. In Create
the client spares a player whose feet are over a block of any contraption (`EntityContraptionInteractionMixin`,
`ContraptionCollider.handleDamageFromTrain`); the 2 seconds are the port's own, for a player the server hears from late.

2026-12-16, no resistance, 20 health, nothing healing between, four carriages, 30 fps: level from x 230, a curve, and slopes up and down. Standing at
the rear, middle and front of the second and third carriage. "Before" is `ab08de66`.

| Case | Before | Now: hurt / rides, health |
|---|---|---|
| Single player, standing, up and down | 5 / 5 struck, 3 died | 0 / 36, all 20 |
| LAN, the host and a guest, standing | Not run | 0 / 12, all 20 |
| Dedicated, two clients, standing | Not run | 0 / 24, all 20 |
| Dedicated, one client, standing | Not run | 0 / 2, all 20 |
| Walking to and fro over a gap between carriages, single player | Not run | 2 / 12, by falls: 18; none by the train |
| The same, dedicated | Not run | 2 / 4, by falls: 19 and 18; none by the train |
| Jumping on the spot as the train sets off, single player | Main: 8 / 12, one to 8 at the front end, the others by falls: 18 and 19 | 7 / 12, by falls: 18 and 19; none by the train |
| The same, dedicated, two clients | Not run | 7 / 12, by falls: 18 and 19; none by the train |
| Client frozen for 1 and 2.2 s, level, dedicated (players heal, strikes not logged) | Not run | All 12 aboard, 20 before and after |
| Player beside a boat, with mobs aboard, 2 round trips each in single player and dedicated | Not run | Not hurt on any ride |
| On the track, walking into the front, or put on the track straight from a ride: single player | 2 / 2 on the track | 9 / 9, all died |
| The same, dedicated | Not run | 9 / 9, all died |
| Jumping off the front onto the rails, single player; dedicated | Not run | 6 / 6; 6 / 6, left with 0 to 15 |

A debug log of every strike tells falls from the train. Those who jump land on the carriage's higher blocks or behind it as the train gains speed, and then
come down 4 to 5 blocks onto a deck or the track: 14 of the 14 falls, traced tick by tick. A jump at speed came down on the train again, unhurt, 3 / 3 in single player and
3 / 3 dedicated. The walks crossed each of the three gaps, some riders stood between two carriages for several ticks, and none was struck; 6 of 12 and 1 of 4 were still aboard
at the end, the others had walked or fallen off. Nobody walked the whole length: blocks on the carriages stop a straight walk after one gap. Eight more rides
(four each in single player and dedicated) from the last carriage forward over a gap and then back off the rear end, and four in single player nearer the sides: none struck, three fell to 19.

Riders at the front end drift going down the slopes: each top tosses them up and the end of the carriage ahead pushes them. In single player they ended 1 block off, 3 / 3;
dedicated once 3.3; as LAN host once 6.3, on the carriage ahead. None was hurt. Two players close together slipped up to 2.9 blocks and one alone none;
that they push each other is likely, not traced.

Mobs: villager, husk and pig on the second and third carriage. None aboard was run over. Going up, the villager at the rear slid off unhurt,
and the pig at the rear fell between the carriages onto the track and was run over, each time. On main the villagers went to 5 and 14, and the pig fell off too.
One husk hit the player between two rides.

Not played: flying, swimming or climbing off the train with this rule (a test covers standing on the ground), somebody in a seat (passengers are skipped; by reading), stalls on slopes and with LAN, a guest on another machine, a real network,
and in this round 10 fps, 100 ms, elevators, pistons and bearings. All rides were before main's `0077c12a` was merged in,
which touches how trains are drawn and not who is hurt; only the checks were run with it.

## Addon API: exact spin phase and per-alias renderer and replacement options (branch `addon-api-alias-options`)

`create::api::kinetics::client::spin_phase` turns what is drawn next about an axis through the block's
centre at `rpm * 0.3` degrees a tick from an explicit starting angle in degrees, for renderers that need
more than `rotation_offset(pos, axis, cog)` (for example a powered shaft's extra 180 degrees).
`create::api::blocks::{AliasOptions, acts_as_with}` leaves `acts_as` unchanged and adds two per-alias
options: `keep_own_renderer` stops Create's standing block-entity draws for that alias block state (even when
aliases share a block entity type) while keeping Create's synced update tag, overstress effects, flash
colour and sound scapes, and `with_replacement(block)` picks the block written when Create uncases or
converts the alias with a wrench (encased shafts and cogwheels, encased, glass and fluid pipes),
copying properties shared between the two blocks and applying the conversion's structural properties.
Create's default block is still written when no replacement is set or the named block is absent
when a world opens; an absent replacement logs a warning. Unsupported Create targets and
malformed ids are errors; Create's own private block-entity tags remain internal. See
`docs/addon-alias-options.md`.

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `KineticBlockEntityRenderer.getRotationOffsetForPosition`: `KineticBlockEntityVisual.rotationOffset(state, axis, pos)` plus `KineticBlockEntity.getRotationAngleOffset(axis)` (e.g. `PoweredShaftBlockEntity`'s 180 degrees on even axis coordinates) | `client::spin` still uses `rotation_offset(pos, axis, cog)`; `client::spin_phase(draw, axis, rpm, phase)` takes the full angle in degrees, so a caller can pass `rotation_offset(...) + extra` or an explicit angle. Non-finite `rpm` or `phase` count as `0.0` |
| A `BlockEntityRenderer` or Flywheel visual is chosen by block entity type, so an addon renderer on its own type is the only one drawing it | `acts_as` attaches Create's draws to the alias; `AliasOptions::keep_own_renderer` suppresses Create's standing draws for that alias state while Create's render bounds, kinetic tag sync, effects and carried draws stay on |
| `EncasedShaftBlock`/`EncasedCogwheelBlock.onSneakWrenched` and pipe `onWrenched` always write Create's own block (shaft, cogwheel, glass fluid pipe or fluid pipe), keeping the shared properties | The same Create block by default; `with_replacement` lets an alias choose its own replacement block for those conversions, copying shared properties onto its default state and then applying the conversion's `axis` or pipe sides and `waterlogged`; malformed ids and Create targets that do not uncase or convert are refused |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `87b8f20f` (1008 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1695 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game on Dev `814d486`, in single player with the alias probe mod: the addon registered an encased
shaft and a bare shaft on one block entity type, with its own renderer submitting the encased shaft at
64 RPM from a 13.25 degree phase. Sneak-wrenching it gave the addon shaft, keeping `axis=x` and
`oxidation=weathered`; the next Create shaft reported 64 RPM before and after. The same action on
Create's andesite encased shaft gave `create:shaft` as usual.

In a second single-player run on this branch (Dev `814d486`, the same alias probe), an alias encased
shaft registered with `keep_own_renderer` was attached beside a stone block on a mechanical bearing's
rotating face, driven by a creative motor. After the bearing was assembled the platform turned and the
alias stayed with it and was drawn on the moving structure; two frames a step apart show it turning
with the platform. Not measured visually: the drawn phase angle or overlapping draws, or a pixel
comparison with the standing renderer. Not run in game: a dedicated server. `./run.sh fuzz check`
wasn't run.

## Arms beside belts, and copied arms (branch `fix/arm-belts`, #1060), in game on Dev `814d486`

2026-12-16, in single player and on a dedicated server with a joined client, the same script on main and here. In single
player also on a main whose arms never sleep, which is what Create's do (`ArmBlockEntity.tick`): "awake" below.

| Case | Main | Here |
|---|---|---|
| A lone iron rides past an arm, belt at 8 to 256 rpm, arm at 16, 64 and 256, 8 times each | 0 of 144 taken | 144 of 144, as awake |
| It starts on a stopped belt, which then turns, either way | 0 of 48 | 48 of 48, as awake |
| A press lets it go before the arm | 0 of 18 | 18 of 18, as awake |
| An arm at 256 rpm putting iron on a belt at 8, 16, 32 and 64 rpm, in 800 ticks | 8, 12, 18, 28 | 18, 28, 41, 53 (awake 18, 28, 40, 51) |
| Iron rests in reach, the only output a funnel into a full chest, which is then emptied | Never taken | Taken, as awake |
| Iron on a depot, the only output a powered smart chute, and the power goes (single player) | Never taken | Taken, as awake |
| An arm waits for a segment under a tunnel, which is then taken away | Waits on | Goes on, as awake |
| `/clone` of an arm placed by hand | The copy has no points | It works on the blocks beside it |
| `/clone` of an arm placed with data | Works on the original's blocks | Works on those beside it |
| `/clone` while it holds 16 iron | The copy holds nothing | Both hold and deliver 16, as a copied chest keeps its items |
| `/clone … move` while it holds 16 iron | The iron is gone | 16 delivered |
| Another mod's block as a point (`create::api::arms`): a copy | No points | Its own block, never the original's |

Right on both: depots and chutes that empty, two inputs in each selection mode, three arms at one ejector and a smart chute
given another filter (both single player), restarts with an arm on its way or holding. Two arms holding items landed from a bearing a quarter turned and delivered (single player).
A world saved by main opens here with its arms as they were. A copy main had saved keeps the original's blocks: its
save already has them as its own points.

Cost for 200 arms at 25 running belts, arms and their points only, per tick:

| | Main | Here |
|---|---|---|
| Empty belts, or items at rest in reach with full depots | 1 µs | 1 µs |
| Items riding past, outputs full depots | 0.09 ms | 0.13 ms |
| Items riding past, outputs full millstones, which don't tell when they have room | 0.05 ms | 0.36 ms |
| Items at rest in reach, outputs full millstones | 1 µs | 0.04 ms (0.8 at most) |
| Every second output emptied each second | 4 µs, the arms miss most items | 0.14 ms |

Keeping the game's own copy of an arm's data for `/clone` costs working arms more to save: 200 arms passing stacks between
depots take 0.4 ms a tick on main and 0.7 here at 64 rpm, 0.7 and 1.5 at 256. An arm's progress alone is not copied, so a
copied arm starts the move it is in again. Clients aren't sent the copy (`merge_data_quiet`): each of two clients beside
those arms gets 508 and 686 kB a second on main, the same here, and 623 and 1112 with `merge_data`.

On a dedicated server with two clients, main (`5d442b27`) merged in:

| Case | Result |
|---|---|
| A client that joins late, time frozen | Sees the arms as the other does (3 pixels differ) |
| Stock link, ticker, requester and gauge placed by hand, `/clone`d, then retuned and given another item, amount and address | Copies keep their settings; both clients and a late one hold the same data, as with `merge_data` |
| Two arms holding 16 on a train, through a restart on the way and a curve, taken apart a quarter turned | Each delivers its 16 to its own turned depot |
| A belt shortened and lengthened with wrench and connector, and split, beside a waiting arm | The next lone iron is taken each time |
| A world saved by 0.2.2 | Arms as they were; arms beside belts take the lone iron 0.2.2 let pass |
| Arms whose input, a depot or a chute, stands in the next chunk, filled just before the server stops, 10 arms | Each goes on after the restart |

Not from this branch: an arm can't put a schedule into a station or take one out; Create's station is a depot for
schedules. An arm printed by a schematicannon has no points either, on main and here (single player, four rotations and
mirrors). Not played: vertical belts, the arm's mode changed by hand (a test covers it).
`./run.sh fuzz check` wasn't run.

## Blocks on moving structures keep their parts (branch `fix/moving-parts`, #921), in game on Dev `814d486`

2026-12-15, each block beside the same one at rest. SP is single player; server is a dedicated server with one joined client.

| Case | Before | Now | Played |
| --- | --- | --- | --- |
| Open sliding doors on a train and an elevator | Holes, on both | Slid or folded aside, sliding both ways; the same doors stand open after the train is taken apart | SP, server |
| A sliding door clicked on a turning bearing | Swings open on a hinge | Slides open and turns with it | SP, server |
| Pipes, pumps, valves, smart and glass pipes | Bare block | Arms, rims, casings, pointers, the fluid in glass; a cut pipe ends in a rim | SP: bearing, elevator, cart, train on a curve |
| Toolbox, bells, clock, sticker, lever, diodes, links, handles, crank, backtank, funnels, tunnels, ejector, press, mixer, packager, postbox, frogport, gauges, cloths, hatch, placard, whistle, water wheels | Parts missing | As at rest | SP: bearing, elevator, cart, train on a curve; server: bearing |
| Cogs and shafts | Teeth overlap (from the code and a test, not clear in the shots) | Mesh | SP, server |
| Blaze burner | Faces its front, no hat | Looks at the player, or ahead with a train hat when it runs a moving train; keeps its goggles | SP, server |
| Elevator floor panel | Needle at two of eight places (from the code, not clear in the shots) | Turns as it rides, rests on arrival | SP |

A steam engine shows no piston while it rides, as in Create, which takes its powered shaft as a plain one.

Cost, CPU of the game's main client thread per frame on a busy shared machine, so rough. The whole test world (two 845 block
bearings, small boards, trains): 4.9 to 6.9 ms before, 6.6 to 7.7 ms now looking away from the boards. One such bearing with 338
blocks with parts, added to a world without it and looking away: turning steadily +1.0 ms before, +2.1 ms now; with a harvester
on it, +0.7 before, +2.5 now. Logging showed the steady one drawn once and kept, so its extra cost is the larger kept picture.
One carrying something that moves (an actor, a lit blaze, a door on its way, an invalid signal's blinking light) is redrawn
each frame.

Connected textures still show plain borders on a moving structure (seen: a carriage's railway casings).

Reviewed and played again by another agent: a gantry carrying cogs (main draws none, #865), addon blocks that act as Create's, and on
a server with two clients a train, an elevator, a cart, a curved track and the floor panel, also when joining late and coming back.
Blocks at rest look as on main. It measured the steady bearing at 2.5 ms a frame against 1.8 on main, 2.8 against 1.7 with a harvester,
and no difference for one of plain blocks. A riding signal or lit burner then changed the light of the blocks drawn after it; fixed
since, each block takes its own light again: trains at night and bearings in a dark hall with a signal or a burner are lit as the
plain ones beside them (single player).

Not played: an ejector's landing, a factory gauge riding at night, a lever, toolbox, burner or fluid that changes in the middle of a ride.

## More than a full stack on a belt (branch `fix/belt-losses`, #1051), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a joined client, the same script before and after, with a
small test addon whose belt machine turns one item into 200 gold nuggets. The game refuses an item entity, a player's
slot or a block's slot over a full stack, and the port ignored that. Create's own recipes put several results on a belt,
each a full stack at most, so only an addon or a data pack's outsized result gets there.

| The 200 on the belt | Before | Now |
|---|---|---|
| Thrown off the end, or off it past an item drain or a straight brass tunnel | All 200 lost | 64, 64, 64 and 8 on the ground |
| The belt broken | All 200 lost | The same four stacks |
| Taken by hand | All 200 lost | All in the inventory; what doesn't fit drops |
| A chute pulling up from the belt | All 200 lost | 64 in the chute, the other 136 ride on and off the end (Create's lifts all 200) |
| A brass tunnel sharing out, also broken half way | All 200 lost | All 200 come out |
| A depot or chute at the end | Never goes in, the belt stands still | A full stack at a time |

A funnel into a chest took all 200 before and after, and a basin its 64 before, both in single player only. Saved on a
standing belt, the 200 were there after a restart and came off as four stacks (single player and server, after the fix
only). On the server a full inventory, a tunnel broken half way and a chute at the end were played after the fix only. In
one of three server runs the pulling chute took nothing and all 200 went off the end as four stacks.

**Reversing a belt under a machine loses nothing**, and nothing was changed for it. With the test addon's machine, a press,
a deployer and no machine, the item runs back to the start; a funnel that fed the belt there now faces against it and
puts the item in the chest behind, as Create's does. Without the funnel it drops off the start. The press, the deployer and
the belt with no machine were tried in single player only.

What presses, fans, saws, deployers and crushing wheels throw on the ground is split by the same helper. A unit test
covers it for all but the wheels; none of it was played with an outsized stack.

Not tried: an addon's item with a full stack other than 64, two players, belts on moving structures.

## What clients are shown of a block that lands or is put back (branch `fix/landed-ghosts`), in game on Dev `814d486`

2026-12-15, the same scripts before and after. Before: in single player, and the drain and the track blocks also on a
dedicated server with a joined client. Now: on both, but the signal and the two worlds saved before (a drain's ghost, a
mixer's head) in single player only.

| Block | Before | Now |
|---|---|---|
| A drain whose stack leaves as it lands, client near by or coming back later | The stack stays drawn on it, also after a restart | Nothing is drawn; the stack lies on the ground, once |
| The same drain in a world saved before | | Clears as the world loads |
| Mixer in its cycle that lands without its drive | Its head stays down in the basin | Its cycle ends and the head comes up, as in Create; one saved with its head down comes up as the world loads |
| Tank that lands without its boiler's whistle | Still shown as a boiler in 10 of 30 landings | In none of 17 |
| Station, signal and observer broken and put back on the same place | No mark on the track | The mark |
| Frogport put back | No goggles, turned the wrong way | As placed first |
| Postbox and packager put back | No flag or tray position sent | Sent |

Gauges, portable interfaces, depots, spouts, presses, crafters and basins that landed showed what a newly placed block
with the same contents shows. A gauge that lands without a drive keeps its dial until it is driven, as in Create. A shop's
table cloth mined, blown up and broken by `/setblock .. destroy` was placed again and still sold (server).

Not tried: a datapack that puts another drop before the cloth's (a unit test covers it), two players, trains and minecart
contraptions, the tank saved as a boiler by an older build (it shows as one until its boiler changes).

## What mined toolboxes, backtanks and other blocks keep (branch `fix/drain-and-pick`, #1042), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a joined client, the same scripts before and after, and once
more with toolboxes, backtanks and cannons placed, saved and broken after a restart. The items had a name, lore and
enchantments.

| Block, broken by | Before | Now |
|---|---|---|
| Toolbox, `/setblock .. destroy` and TNT | Loses its name | Keeps name, contents and id |
| Backtank, mined | Keeps its air and Capacity | Keeps everything |
| Backtank, `/setblock .. destroy`, TNT, wrench | A bare one, its air lost | Keeps everything |
| Backtank, put on by hand | Keeps its air and Capacity | Keeps everything |
| Schematicannon, mined, `/setblock .. destroy`, TNT | Loses its options | Keeps them, and has them when placed again |
| A shop's table cloth, TNT | A plain cloth | Still the shop's, as by mining |
| Mechanical arm holding nine gold that lands on bedrock | The gold is lost | The arm and the gold drop, once |

TNT doesn't break a netherite backtank. A clipboard kept everything before too; a copycat and a shaft lose their name, as in
Create. An arm that lands keeps its stack.

A drain with a stack on it, before and after alike: the stack is there after a restart, also on a train that was running. A
train and a minecart contraption land it with the stack on a free place, and on bedrock the drain and the stack drop once.
Where a train's drain lands on another drain the standing one's stack drops; a minecart contraption's loses it (#1031).

Not fixed: a belt's end blown up loses its shaft and a cart assembler its rail, and a toolbox that lands from a structure
loses its name. Not tried: gantries, pulleys, two players.

## Middle-clicking Create's blocks (branch `fix/drain-and-pick`, #1035), in game on Dev `814d486`

2026-12-15, every `getCloneItemStack` in Create's Java at the pin, in single player and on a dedicated server with a
joined client: picked in creative, again with the item in the hotbar, and in survival without it, with it in the hotbar
and with it in the main inventory.

| Block | Before | Now |
|---|---|---|
| Glass and encased fluid pipe, belt funnels, belt, rope, pulley magnet, whistle extension, water wheel's outer part, powered shaft, dyed nixie tube | Nothing | Fluid pipe, funnel, belt connector, rope pulley (both), steam whistle, large water wheel, shaft, nixie tube |
| Elevator contact, dyed sail, unlit blaze burner | Themselves | Redstone contact, white sail, empty burner |
| Encased shaft, encased cogwheel | Themselves | By the face looked at: the shaft or cogwheel, or the casing |
| Copycat step and panel with a material | The copycat | The material; the copycat when sneaking |
| Backtank, clipboard, toolbox | Empty ones | With their air, enchantments and name, pages, or contents and name |
| Glass pipe or encased shaft, its item in a toolbox near by, in survival | Nothing | The toolbox hands it over |

Bogeys, lectern controller, lit burner, piston head and gearboxes gave the right item before and still do. A toolbox
punched into the inventory now keeps its name. The pick carries no face, so the port follows the player's look on the
server. Not tried: an addon's block acting as one of these (a unit test covers the rule), two players.

## What lies on an item drain drops when it goes (branch `fix/drain-and-pick`, #1036), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a joined client, the same scripts before and after. Nine gold
ingots lie on the drain.

| The drain goes by | Before | Now |
|---|---|---|
| Mining in survival, TNT, `/setblock` and `/fill` with `destroy` | The drain drops, the gold is lost | Both drop, once |
| Mining in creative | The gold is lost | The gold drops |
| A sneaking wrench | The drain to the player, the gold lost | The gold drops |
| Plain or `strict` `/setblock` and `/fill` | Nothing drops | Nothing drops, as a chest's, depot's or vault's contents |
| `/clone .. move` | The copy has the gold | The same; a mechanical arm's stack no longer also drops |
| A bearing or mechanical piston takes it | The gold rides and lands with it, then runs off where nothing stands beside, as on any drain | The same |
| A plank or depot lands on it | The gold is lost | It drops, once |
| It lands where bedrock stands | The drain drops, the gold is lost | Both drop (Create loses the gold) |

A damaged, named and enchanted sword keeps its components. The game's piston doesn't move a drain. A drain landing on a
drain still loses the standing one's stack; with #1029 and #1037 merged in, in single player, it dropped once there too,
and nothing in the table or on arms landing on arms dropped twice. Of that merge only the SDK check and the mod's own
tests were run.

Broken with items on the way, by mining, `/setblock .. destroy` and `/fill .. destroy`, every item was found again, before
and after: a belt's start, middle and end, the belt under and the brass tunnel holding a stack it was sharing out, a chute
and a smart chute (the chute also with a stack falling), a weighted ejector with a stack in flight, a spout filling
bottles and the depot or belt under it. Not tried: gantries, pulleys.

## Chain drives placed beside a turning one (branch `fix/chain-drive-join`, #1046), in game on Dev `814d486`

A chain drive or chain gearshift now takes its shape as it is placed (`getStateForPlacement`), and its neighbours take theirs
inside that `setBlock` (`updateShape`): asked by the game for a player's or a command's write, and by the mod itself for each write
of its own, whose neighbours the game asks only after the mod's pass. Before, both were shaped a tick later, after the new drive had looked for its neighbours
and found no chain; the later change of shape is no reason to look again, in Create either.

2026-12-15, pairs placed by a player's right clicks 0.5, 1, 2 and 3 s apart, upwards, downwards and to both sides. A pair has
joined when both drives turn.

| Case | Before | Now |
|---|---|---|
| Beside a turning shaft, single player | 0 of 32 (0.2.2 as released too) | 32 of 32 |
| Beside a turning shaft, dedicated server with a client | 0 of 16 | 16 of 16 |
| The shaft powered after both were placed, single player; server | 32 of 32 (0.2.2 too); 16 of 16 | 32 of 32; 16 of 16 |
| Chains of 2, 3, 4, 5, 7 and 10 from a turning shaft | Only the first turned | All turn |
| A middle drive broken, then put back | Not comparable | The far half stops, then turns again |
| Drive, chain gearshift, drive; signal 15 and off | The last two stood still until the signal changed | 32, 32, 32; 32, 16, 32; 32, 32, 32 |
| `/setblock`, `/fill`, a deployer (0.7 and 2 s apart), a piston landing a drive (16 and 64 RPM) | Only the first turned | All turn |
| The end drive of three wrenched twice, then the middle one | Still after the end one's, all turn after the middle one's | All turn throughout |

The "now" rows from the chains down were seen in single player and on the server, the "before" ones in single player. With the
fix also: chains of 2 to 10 turn after a restart (both), a schematicannon prints a chain of four that turns, and a chain drive of
another mod joins Create's in either order and leaves it again (single player).

Set down by a structure, or taken by one, in single player and on the server with a client:

| A carried drive | Before (single player) | Now (both) |
|---|---|---|
| Lands beside a running chain: gantry at its shaft's end; bearing broken by command or by hand, or without power; piston at its end or broken as it arrives; pulley at its end or broken; minecart at its assembler; train taken apart | Stands still | Turns |
| Lands in the gap of a running chain: piston out, back and broken; elevator clicked or broken; a train's pair of drives | It and all after it stand still | All turn |
| Is put back in the cell it came from: windmill clicked or broken; bearing without power or broken | All turn | All turn |
| Is taken out of a running chain by a piston, windmill, bearing or elevator | The part after it stops, but the drives beside the hole keep their shape (`middle`) | The part after it stops, and they become `end` and `start` |

A trace (removed) showed the game's later question changing nothing after the mod's own writes.

The same fault was looked for elsewhere, placed by hand 0.15, 0.5, 1.5 and 3 s apart in single player on both builds: gantry
shafts, cogwheels encased and opened with a wrench, belts and a shaft on their far pulley, fluid tanks and item vaults came out
right every time, and pipes at 0.15, 0.5 and 1.5 s (at 3 s spilt water pushed the player out of reach).

Landed beside their like by a broken bearing in single player, gantry shafts, girders, pipes, chutes, vaults, encased cogwheels, shafts,
fences, copycat panels, encased girders and scaffolding have the state and speed that commands give them there; a shaft landing at
a steam engine lands powered and a sliding door lands whole. A fluid tank landing under another
does not join it; it doesn't on main either, and this is not the same fault (Create's tank sees that it moved and looks again).

Checks: the SDK check, format, clippy and tests of the mod and the engine, `tools/create-data`'s tests, and
`tools/create-fuzz`'s Rust format, clippy and tests. Six new tests place, land, break and take drives; the test server now asks the
neighbours of the mod's own writes as late as the game does, and the landing ones fail without the fix.

After the rebase on `1ccd0e43`: all checks again, and the gantry, bearing, piston, pulley, windmill, elevator and hand-placed cases in
both, the train on the server.

Not run: `./run.sh fuzz check` against a running server, and belts landing beside a chain.

## Trains near a client that draws few frames (branch `fix/train-packets`, #1007), in game on Dev `814d486`

The game runs one main-thread payload handler a frame and holds every packet behind it. At 10 fps a running train sent more
`create:net` messages than that, the client fell behind, and the server dropped it. A client now takes `create:net` on the
network thread and runs it on the main one, as much a frame as has come. The server sends less: a train's motion every 3 ticks
and only to players who track a carriage, no couplings (clients hang them from the bogeys), and a structure's stand-in at
Create's update interval (3 ticks for a carriage, 40 for the others, but every tick for a gantry).

2026-12-15, dedicated server with a client, two trains running past it; packets counted by a relay over 25 s.

| Case | Before | Now |
|---|---|---|
| 10 fps, three runs of up to 300 s | Dropped after 34, 19 and 19 s | Stayed, at most 77 bytes unread |
| 30 fps, 300 s | Stayed, up to 63 KB unread | Stayed, none unread |
| 10 fps, trains, elevator, bearing and belts in one world, 120 s | Dropped after 18 s | Stayed, none unread |
| Packets a tick: trains | 7.86 (5.3 KB/s) | 5.11 (3.3 KB/s) |
| Packets a tick: a turning bearing | 2.73 (4.8 KB/s) | 0.75 (1.0 KB/s) |
| A moving elevator's stand-in, packets a tick | 1.00 | Under 0.05 |
| Belts and depots; chain conveyors | 0.71; 1.32 | 0.69; 1.32 |
| Change of a drawn train's step from tick to tick at 30 fps, 99th percentile | 0.46 blocks | 0.05 blocks (the same at 10 fps) |
| A rider's seat against its carriage from tick to tick at 30 fps, 99th percentile | 0.24 blocks | 0.04 blocks (the same at 10 fps) |

Seen too, on the server and in single player: the train is drawn where the server has it after the player went 3000 blocks away
and back (twice), died, and came back from the nether, and on the server after rejoining; far away the client has no train.
Couplings hang between the carriages of a moving train. A player rides the elevator up and down twice as before, also at 10 fps.

What is left of the trains' packets is mostly the seats of the villagers on them, which the server moves every tick. Create's riders
sit on the carriage and send nothing.

A player standing on a running train stayed on it for 40 s (three runs at 30 fps, one at 10). There is no fair run before: that
client had not yet taken the teleport onto the train.

The receiver has no unit test; only these runs cover it. After the rebase on `0e8728e0`: all checks pass, and 180 s at 10 fps near
the trains stayed with nothing unread.

An independent review played two clients at once (near, far, swapped, the nether, deaths, rejoining, a server restart), trains
assembled, relocated, derailed and in a portal with couplings, and moving pistons, pulleys, gantries, elevators and bearings.
It found one fault: with the gantry's stand-in updated every 40 ticks, a player riding a gantry whose first shaft had left
their render distance fell through it. The gantry keeps its update every tick for that, unlike Create.

Not run: packet counts in single player, and a client joining a world that sends thousands of messages at once (5,000 at once
still drop a client at 10 fps).

## Blocks that can't land on their place (branch `fix/landing-drops`, #1025, #1026), in game on Dev `814d486`

2026-12-15, on a bearing, a piston, a minecart contraption and a train, in single player and on a dedicated server with a
client in survival. "Blocked" is bedrock on the block's place as the structure lands.

| Case | Before | Now |
|---|---|---|
| Shafts landing at a standing steam engine | A cart lands them and drops them too; the others drop nothing | Land, nothing drops |
| Glass or encased fluid pipe, girder with a shaft, belt funnel, encased shaft or cogwheel, blocked | Nothing drops | A pipe, a girder and a shaft, a funnel, a shaft or cogwheel |
| Elevator contact, standing gearbox, unlit burner, blocked | Drop themselves | Redstone contact, vertical gearbox, empty burner |
| Dyed nixie tube or sail, blocked | Nothing, and the red sail | The plain one |
| Brass tunnel, blocked | Its side filters are lost | They drop, with the tunnel and its items |
| Door or bed, blocked | Two | One, also with only one half blocked |
| Double slab, three candles, blocked | One | Two, three |
| Belt of three whose middle is blocked, on a cart | Two connectors | Three connectors and two shafts, as the others and Create |

A shaft and its engine riding together, rails that pop as their neighbours land, and the pipes, contact, tunnel and
gearboxes landing free lose nothing and drop nothing twice. A filter dropped above a running belt is picked up by it.

Differs from Create: a tunnel's filters drop, as other blocks' do here. A vanilla block drops itself, not its loot
(stone, ore, glass): see `API_GAPS.md`. Not tried: a save from before, a restart on the way, gantries, pulleys, two
players. Create itself was read, not played beside it.

## Four of Create's blocks' own state on a client and a server (#1009, #1010, #997, #1016), in game on Dev `814d486`

Branch `fix/small-023`, from `2541f7e6` (with #1017's chain drops). Checked against Create's source at the pin,
`b62e837`:

| Upstream | Here |
|---|---|
| `FluidTankBlockEntity.addToGoggleTooltip` asks the tank's own controller (`getControllerBE`) | `tank_controller` (`goggles.rs`) looked for a controller only at the lowest tank block under the one looked at, so the top of a column of tanks showed nothing. It now looks at the block's own height first, then further down (`controller_of`) |
| `ItemVaultBlockEntity`'s `onContentsChanged` → `updateComparators` around the whole vault | A write through `ITEMS` (a hopper, a chute, a funnel) tells the game nothing: `contents_changed` fires for the game's own containers, not a mod block entity's slots. The vault's handler therefore queues the whole vault's comparators after a change (`vault_changed`), read from the committed slots after the tick |
| `GantryCarriageBlock.useItemOn` + `GantryCarriageBlockEntity.checkValidGantryShaft`/`queueAssembly` | The port had no click. An empty hand's click, not sneaking, of a player who may build has the carriage look for its shaft and try to start on its next turn (`block_use::gantry_carriage`, `CarriagePart::use_item_on`, `check_gantry_shaft`) |
| `ChainConveyorBlockEntity.remove` on the client: `spawnDestroyParticles` along each connection | A destroyed conveyor showed nothing. `block_moved` now sends the chain effect along each of its connections before it lets go of them, as the wrench's cut already did |

In game, single player and a dedicated server with one joined client, the same script before and after:

| Case | Before | Now |
|---|---|---|
| Goggles on a single tank standing on a 2x2 tank, and on one standing on a 32 high tank | No lines on either small tank; the 2x2 showed 32,000 mB and the 32 high one 256,000 mB | 8,000 mB on each small tank, the tanks under them as before |
| A comparator beside a vault, a hopper filling it (11 items) | `powered=false` | `true` |
| The same, filled through a chute instead (64 items) | `powered=false` | `true` |
| A hopper under the vault taking its 11 items out | `false` before, `false` after | `true` before, `false` after |
| An andesite funnel taking items out, the player collecting them (11 to 9 items) | `false` | `true` (its level stays 1 at 9 to 11 of 20 slots of 64) |
| A gantry carriage blocked by obsidian, the way cleared, then clicked with an empty hand | Stayed at x 24; a speed change to -128 rpm did start it | Started at once and ran to the end of the line at x 34 |
| A chain conveyor with a chain to another `/setblock` away | No particles | Chain particles along the chain, 48 points of a 6 block connection; the server's DEBUG log of the send said so too |

The comparator's `facing` in this build is the side it reads: a redstone block in front of one powers it, behind it
does not (and a repeater with one behind it stays off). So a comparator beside a vault faces the vault
(`facing=west` for a vault to its west). The first rig faced away from the vault and read 0 both builds, whatever was done to the vault; it was thrown
away and every row above is from the rig facing the vault. A barrel filled by a hopper powers a comparator on either
side, so the game's own container path is fine.

The particles and the goggles' lines are from screenshots, the comparators from the client's block state, the
carriage from the blocks at x 22 to 34, and the particle send from a DEBUG log of the effect, since removed. The
funnel's items went to the world and a player collected them; the vault's own count was read with `/data get`.

The addon doc line (#5) is not playable: `docs/addon-api.md` now says a tank of another block entity type than the
one given to `acts_as` loses its fluid when a moving structure takes it, and a vault drops its items.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (903 glue tests: the tank controller's scan, an insert into a vault telling the comparators, the gantry click's rule and its queued start, and a destroyed conveyor's particles) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1661 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |

Each new test fails with its fix taken out: the controller scan finds nothing for the tank on a tank, an insert queues
no analog check, `check_gantry_shaft` queues nothing, and a destroyed conveyor sends no particles. The comparator's
orientation and the gantry's blocked start were taken from the game, not the tests.

Played afterwards on `a287edd2`, in single player and on a dedicated server with one joined client, beside main
`33e21e0e` where a comparison is given:

| Case | Result |
|---|---|
| A conveyor with two chains picked up with the wrench, one mined, one blown up with TNT | Particles along each chain, sent once per chain (from a temporary log line, since removed). In survival the wrench gives 1 conveyor and 4 chains, mining 1 and 2. TNT left 7 of 8 chains; the one at the blast was destroyed |
| A 3x3x3 vault with five comparators, three of them not at the controller | All five read 0 empty, 1 with one item, 8 half full and 15 full, follow hoppers and a funnel, and fit each part after one block is broken. The same after a restart of the server |
| 20 hoppers filling that vault | 4.1 to 6.5 ms a tick, main 6.4 to 10.6; no comparator flickered |
| Another mod's vault and tank | The comparators follow both; goggles show each tank's own fluid on and under Create's |
| Goggles at the top of a 3x3x32 tank | 2,304,000 mB; 39.5 to 39.7 frames a second, as on main |

Not tried in game: goggles on a tank whose controller's block entity is another mod's type, and more than one client.

## Landing on a block of the same kind (branch `fix/landing-items`, #1031), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a client. The host drops nothing where a block was broken and
the same block stands again after the tick, in any state (a chest turned another way too), with a new block entity. It takes one copper chest for another as the same.

| Case | Before | Now |
|---|---|---|
| A double chest, depot and barrel landing on a double chest, depot and barrel, from a bearing, piston and minecart | The 18 dirt in the standing ones gone | All 18 drop, the 42 gold carried lands |
| The same from a train taken apart by `/create_debug station` (outside the level's tick) | 18 dropped | 18 drop |
| On one in the same state, and on one turned (bearing): chest, trapped chest, copper chest, barrel, hopper, dispenser, dropper, furnace, brewing stand, crafter, campfire, lectern, jukebox, chiseled bookshelf, unopened loot chest; depot, vault, basin and its waiting items, millstone, mechanical crafter, chute, smart chute, ejector, deployer's overflow, schematicannon, frogport, postbox | Contents gone | What breaking it by command drops, once; a hopper or basin that lands takes up the stack that falls in it |
| The same: shulker box, toolbox, saw, deployer's hand, packager, arm, stock ticker's payments, chain conveyor, content observer, table cloth | Right | The same |
| A copper chest landing on another of the copper chests (single player) | Contents gone | Drop once |
| Oak planks landing on each of the blocks above; another block of the same block entity type landing (a depot on a vault, millstone on a basin, chute on a smart chute, postbox on one of another colour, trapped chest on a chest and others; single player) | Planks: right; the others not run | Right |
| A single chest landing on half of a double one (single player) | Not run | That half's items drop, the other half keeps its own |

A chain conveyor's package does drop when something lands on it. Where that is inside a block, the package breaks there and
its contents drop, as Create's does; the one seen to vanish had been empty.

Turned ones on the server were only 16 of those. An addon's depot and Create's landing on each other, and the addon's on its own (single player), drop once too. Not run:
belts landing on belts, and a furnace's stored experience, which
is still lost (API_GAPS.md). What an item drain
holds is in its own section (#1036).

## A saw's items on a moving structure (branch `fix/landing-items`, #1030), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a client. Nothing was lost, before this branch or now: the
report gave Create's saw a top-level `Items`, which Create's saw doesn't have (`SawBlockEntity.write` keeps `Inventory`),
so the saw never held them (a debug log showed an empty saw taken). An addon's saw without slots keeps that key as data of
its own, so it showed there again. The unit test is new; no code changed.

- Four saws with items in `Inventory`, on a bearing, piston, train and minecart: 42 of 42 gold landed on each.
- A log and a gold ingot thrown on a turning saw, taken by a bearing in mid-cut: both landed with it.
- Millstone, basin, mechanical crafter, deployer (hand and overflow), toolbox, chute, smart chute, depot, vault, weighted
  ejector, mechanical arm, frogport, postbox and packager on a bearing: each landed with what it held. An item drain's
  stack rode, then ran off where it landed, with no wall to stop it. A press has no items of its own, and a crushing wheel controller
  can't be taken, as in Create.

## What moving structures carry and what data reads replace (branch `fix/carried-data`, #1019, #1020, #1021, #1022, #1038), in game on Dev `814d486`

2026-12-15, in single player and on a dedicated server with a client, with Create's blocks and an addon's that `acts_as`
them (`probe:`).

| Case | Before | Now |
|---|---|---|
| A content observer, with and without a filter, taken by a piston while lit, landed with nothing before it | Lit 10 s later | Dark within its 6 ticks |
| The same left lit in a world an earlier build saved (single player) | Lit | Dark |
| A track signal and track observer on a bearing, landed a quarter turn on | No track | On the track they were turned to |
| The same slid by a piston | Kept their track | The same |
| A hose pulley, spout, item drain or fluid tank landing on one of the other kind (Create's on the addon's, the addon's on Create's) | Landed empty | Lands with what it carried |
| A fluid tank landing on one of its kind | Landed with the other's fluid | Lands with its own |
| A deployer landing on one of either kind | Landed without its item (single player) | Lands with it; the one standing there drops its own |
| A depot, vault or chain conveyor landing on one of either kind | Depot: kept; the others not all run | Land with what they carried |
| A lectern, copycat step and bracketed shaft landing on one of their kind | Not run | Each lands with its own; the other's controller and material drop |
| Any of 21 kinds landing on its own kind in the same state, and gone before the next tick | Left its contents, speed or settings in the empty cell, for the next block put there (12 kinds) | Nothing left, and its contents drop |
| A redstone link, content observer, analog lever, threshold switch, speed controller, backtank, pulse repeater, pulse extender, creative motor and weighted ejector landing on air, then the game or server opened again | Settings or air lost, at once or when reopened | Kept |
| A copper backtank placed where one with air was taken away | Sometimes had the old one's air | Empty |
| An item drain or brass funnel landing on one that `/setblock` put there with data in the same tick | Now and then (drain 2 of 5) landed with the standing one's fluid or filter, its own lost | 10 of 10 kept their own (20 of 20 with the server) |
| `/data merge` of another field on a chain conveyor with two packages | 4 packages, then 8 | 2 |
| `/data remove` of a packager's queue, or a slot of a frogport or postbox | The queue came back, the slot stayed | Gone |

The signal, the track observer and the observers were also kept riding while the game, and the server, was closed and opened
again. A track station can't be taken by a structure, in Create or here.

Hose pulleys, deployers, tanks and spouts were landed on each other by a player's click on the bearing too, the same.

Landing with the other kind passed the unit test and failed in game at first: the host tells of a block change once every
subsystem has ticked, and the belts' tick had forgotten the landing by then. The test now ticks between the two.

Differs from Create: a content observer found lit with no countdown goes dark; Create leaves it.

Every block with settings that a structure takes (67 kinds) was landed on air and on stone by a bearing, and its data read
before, after and once the game or server was opened again. On air all kept their settings; on stone all that landed did, and
nine dropped (below). What differed: clocks and positions, which are made again; a display link's source, as nothing there
gave it one; and a toolbox's id, which is a new one (Create keeps it). 32 kinds were landed on their own kind by a train and by
a cart, and shafts, cogwheels, a tank, a vault and a running belt with an emerald on it landed on air and ran again.

Not right yet, seen here and the same before:

- Brittle blocks drop on anything in the way. On stone: a redstone link, analog lever, placard, pulse repeater, extender and
  timer, smart pipe, clipboard and valve handle; on their own kind at least the lever, placard and repeater. Create's
  `addBlocksToWorld` drops a block only where it has no collision shape and what stands there has one, so of these only the
  lever on stone should.
- A creative crate that a train lands on another loses its item, and a paused schematicannon starts over and takes a
  gunpowder. On a cart both keep theirs.
- An item vault three long lands turned a quarter as three vaults; its items stay.
- A track signal already riding in a world an earlier build saved has no direction saved, and lands without turning it.

What a standing depot, vault or chest loses to one of its own kind, and the saw's items, are in the sections above.

Unit tests only: a frogport's target and animated package, a postbox's station, and a conveyor's chain to another read from
changed data. A train and a cart landing Create's blocks on an addon's,
and the reverse, were played afterwards on the merged branch, in single player and on the server: nothing was lost.

## Lecterns, contacts, cannons and observers on moving structures (branch `fix/carried-settings`, #1012, #1013), in game on Dev `814d486`

What the engine keeps for a block apart from its own data was left behind when a structure took it. The lectern's linked
controller fell where it stood and was there again after landing.

2026-12-15, in single player and on a dedicated server with a client: a lectern with a controller and three keys, a named
elevator contact, a paused schematicannon with fuel and options, and a track observer with a filter, on a piston, a bearing,
a gantry, a train and a minecart contraption. In both, the game or server was closed and opened again while all five rode.

| Case | Before (no restart) | Now |
|---|---|---|
| Lectern | Controller dropped at the start, and an empty one in the lectern after landing | The one controller and its keys ride and land |
| Elevator contact | Name "0", no description, door side all | As set |
| Schematicannon | Options reset, stopped, one gunpowder used to refuel | As set, still paused |
| Track observer | Filter dropped, none in use | Filter kept and in use |
| Drawn while it rides | No controller, no cannon barrel | Both |
| Bearing or cart whose blocks can't land (bedrock) | Not run | One controller, one filter and each block's item drop |
| Bearing or piston broken, or cart killed, on the way | Not run | Everything lands, nothing drops |
| Lectern taken while a player uses it | Not run | The player is let go; it lands unpowered and can be used again |

The bedrock case found another loss: a block Create gives no item (lectern with a controller, bogey, lit blaze burner, piston
head) dropped nothing where it couldn't land, as the game answers air for its item. The first three were seen dropping
`minecraft:lectern`, `create:railway_casing` and `create:empty_blaze_burner` now; the piston head has a unit test only.

Still lost, seen on a server: a millstone, press and drill start their work over, and a chute's item its way down; ones
beside them that stayed put did not. A content observer taken while lit stayed lit, since fixed (#1021, above).

Differs from Create: a lectern or observer that can't land drops its controller or filter too. Create drops the block alone
there (`Block.dropResources` without its block entity) and the rest is lost.

Not run in game: an addon's block that `acts_as` one of these, a contraption picked up as an item, and a block the game
refuses to remove when its structure starts (a unit test covers that one).

## Hose pulleys on moving structures (branch `fix/carried-hose-pulley`, #995), in game on Dev `814d486`

A structure took a hose pulley without its hose and tank, which the engine keeps apart from the block's own data. They now
ride with it, saved with the structure, and the hose is drawn while it rides.

2026-12-15, Create's pulley and an addon's (`probe:pulley`, `acts_as` a hose pulley, with a field of its own), in single
player and on a dedicated server with a client.

| Case | Before | Now |
|---|---|---|
| Piston, bearing, gantry and train, water 500 mB at 2 blocks or lava 1250 mB at 3 | Landed with no hose and an empty tank, the addon's own field kept | Hose, fluid and field as they were |
| The same, the game or server closed and opened again while all four carried them | Not run | The same |
| The hose while it rides | Not drawn | Drawn at its length; before and after the restart |
| Let down by a motor, filled from a pool by a pump (1568 or 1600 mB), pushed off it by a piston, restarted on the way, then pumped out | Not run | All of it lands and comes out into a tank |
| Taken by the piston while its hose runs, 0.11 to 0.72 blocks down (single player) | Not run | Rides at that length, lands at rest on the nearest whole block |

The pumped case found a second loss: a drawn bucket goes past the tank's 1500 mB (Create's `setFluid`, up to 1999), and
reading a saved pulley cut it to 1500. Any save and load did that, moving or not; a unit test covers the read.

Differs from Create: there a hose taken while it runs stays between two blocks after landing. Here a kinetic block's first
speed report rounds it, as it already did when a world loads.

In review (single player only): rope pulley, elevator and minecart contraption, a bearing that tilts a 12-block hose, breaking the
structure on the way, an unloaded chunk and `/clone` all kept up to 1999 mB exact. Landing on a pulley of the other kind
(Create's on an addon's, or the reverse) still loses it (#1019).

Not run in game: a pulley that the game refuses to remove when its structure starts; a unit test covers that it keeps its
hose and fluid and turns on. Nor a pulley of a mod other than the probe.

## Items on moving elevators (branch `fix/elevator-items`, #986), in game on Dev `814d486`

Two causes, both from a log of each tick. An item at rest makes a move of its own every fourth tick only.

- **Any speed, going down after going up.** The server went on looking for an item a structure had carried into another
  16 block section in the section it came from (API_GAPS.md), so only the list of who touched the floor in the last 3
  ticks still found it. Going down an item touches it every fourth tick. The structure now teleports a body for the one tick
  it enters another section, which files it anew. See "On a section's border" below for floors at such a height. Who touches it is remembered for 3 ticks, as in Create. A vehicle with a
  player on it is not teleported: on a train it then slipped 1.1 to 1.4 blocks, against 0.7 at most.
- **Fast, going up.** In a tick the floor rose past the item by more than half their two heights, or than its way out to the side
  between two blocks of the floor, and the collider pushed it out that way. Create's own `ContinuousOBBCollider`, run in Java
  with the numbers from the log, does the same (0.665 up: -0.5851). **Here the port differs from Create on purpose**: a
  floor going straight up takes along what it would have passed (`contact::ride`). We keep that. Above 160 rpm (0.625 a tick)
  the rise alone is more than the collider's way down for an item, so Create very likely loses items there; that is from its
  code, no Create game was run. The review of #996 found it helps boats and mobs too, not only items: at 256 rpm it lifted
  items 60 times and other bodies 31 times, the player on foot never.

2026-12-14, 8 items a run on a 30 block elevator, both ways; single player and a dedicated server on one machine.

| Case | Before | Now |
|---|---|---|
| Up and down again at 32 rpm | All 8 lost on the first way down, on both | 0 lost in 3 round trips, and in 2 on the server |
| Up at 256 rpm | All 8 lost, 4 runs, 1 of them on the server | 0 lost in 3 round trips, and in 2 on the server |
| At 128 and 192 rpm, 3 round trips each, single player | Not run | 0 lost |
| Item, zombie, villager, boats (empty, with a zombie, a villager) on an elevator at 32 rpm, a piston sideways and up and down at 64, a train both ways; in single player also pistons at 16, a bearing at 8 and the elevator at 256 | As now but for items | All stay. Boats shift 0.4 at most on the train |
| 3 items and a zombie on a gantry, 59 blocks sideways and 47 up and down, at 32 (single player), 128 and 256 (up and down) rpm | Not run | All stay where they lay |
| Boat, horse, pig and on foot, ridden by a player, on the piston at 64, the elevator and a train (the pig on the server only on the train) | Drift to 0.7; on foot on the server's train up to 0.74 in 7 legs, and thrown off once | The same, but on foot on the server's train up to 1.27, over 1 in 4 of 17 legs |
| Teleported off a moving elevator, thrown off its side, killed, picked up at the top, dropped onto it as it rises at 256 rpm (single player) | Not run | Gone for good, falls to the ground, gone, picked up, lands on it |
| How a client on the server sees them cross into other sections, at 32 and 256 rpm | - | No jump |

Seen on both builds and not changed: a piston that comes down at 256 rpm leaves boats and its player behind as it lands (3 of
3 runs), and a client sees zombies jump by half a block on an elevator at 256 rpm.

Not run: cart contraptions and pulleys without an elevator, floors of slabs or trapdoors in game (a unit test covers them), high
ping, two clients, `allow-flight` off, striders, camels and chest boats.

**The player's slip on the server's train is not caused by this change.** In the review's logs of #996 the server never
teleported or moved the player: all 240 teleports on the train were of the item and the boat, and on the client the lift
fired in none of 17,400 calls for the player. The build before it throws players off the train too: 4 of 5 times beside the
boat and the item and 1 of 2 alone, against 6 of 6 and 0 of 3 with the fix. That is a bug of its own. How far they slip is too scattered in so few
runs to compare the builds by, so the 1.27 above says nothing of this change; the verdict is from the logs and the code. With
the fix the server log said "moved wrongly" for the player on foot beside the boat twice; it kicked nobody.

### On a section's border, 2026-12-15

With its top at a multiple of 16, a floor puts a body that sank 0.04 by its own move back over a border. That counted as
entering a section: a parked elevator teleported a boat every tick and each item every fourth. Now the structure remembers
where a body was last filed, teleports it from there only once it is 0.1 above or below that section or in another to the
side, and files it as it leaves the structure. The record goes when the body no longer counts as on the structure.

- Ignoring a move in y while the structure stands still, as the review suggested, loses the body: the test below fails with
  it ("lost at 80"), as the body stays filed below and nothing files it again once the structure moves.
- A teleport files a body anew only if that teleport itself enters another section. Seen in game: a first version that
  teleported bodies the server's search missed did so every tick and never filed them.

With temporary log lines, since removed. An elevator of 5 by 5 blocks with floor tops at 180, 192 (border), 204 and 224
(border); 8 items, a boat, a zombie and a villager:

| Case, in single player and on a dedicated server with a client | Result |
|---|---|
| Parked at 192, at 32 and 256 rpm, 8 times 5 to 10 s on each | 0 teleports |
| From that rest up and down, 22 trips at each of 32 and 256 rpm, some over 2 borders | 0 of 11 bodies lost in all 88 trips; one teleport a body and border at most going up, none going down |
| Every teleport | The server's search finds the body where it is right after |
| A player in the boat, with 4 items and a zombie: parked 10 s, 6 trips at 32 and at 256 rpm | 0 teleports while parked, the boat never; nobody lost |
| They get off at 204 after going over a border, then down and up without them | The boat is teleported once as they get off; nobody lost |
| A zombie parked at 192 gets into the boat, then 3 trips | It stays in; nobody lost |
| How the client sees the boat and the rest while parked at 192 | The boat lies still on the floor, in the screenshots looked at (one in single player, two on the server's client); items at 192.0, at times 191.96 |
| A train with its floor top at 192: boat, item and villager, 6 legs of 84 blocks (server) | 0 teleports parked, 5 or 6 a body a leg; all stay. The boat ends each leg 0.41 to one side or 0.28 to the other of where it was put, the villager once 0.73 off; the same with the top at 189 (single player, 4 legs) |

A last fix, not to take a body off what it got into, and a merge of `main` came after these. With them the 44 trips
and the parking were run once more on both, the getting off on the server and the player's boat in single player, with the
same results. The train was not.

The server's first run with a player in the boat at 32 rpm and the first of getting off dropped the bodies before the car
had come, a mistake of the script; both were run twice again with a wait and are what the table says.

Not run there: the build before on the train at 192, gantries, pistons and bearings at a border, high ping, two clients.

Checks: `sunrise-mod check`, `cargo fmt --check`, clippy with `-D warnings` and the tests of the mod and the engine pass.
`an_item_stays_on_a_floor_however_fast_it_rises` fails without the change to `contact::ride`, and
`a_structure_keeps_a_resting_body_through_sections_up_and_down` fails without `enter_section`. Each of these fails with its
part removed: `only_a_floor_going_straight_up_and_not_turned_takes_along_what_it_passed` (the conditions of `raised_past`, each
in turn), `a_body_with_a_player_on_it_is_not_teleported` (the check for a player),
`a_body_on_a_still_floor_at_a_sections_border_is_not_teleported_but_kept` (the 0.1, and where it was filed),
`a_body_on_a_moving_train_is_teleported_once_a_section` (the 0.1, and noticing a body's own moves) and
`a_body_that_leaves_a_floor_at_a_sections_border_is_filed_where_it_is` (filing it as it leaves, but not off what it rides).

## Trains run on while everyone is in the Nether (branch `fix/trains-nether`, #982), in game on Dev `814d486`

The port moved every train in the overworld's level tick. Vanilla ticks the overworld always; this build doesn't while nobody is
there and nothing is force-loaded (seen with temporary DEBUG logs: its chunks stay loaded, can be read and not written, and game
time goes on). The railway now takes the overworld's turn in such a tick without it. The same held for mail between trains and
postboxes and mobs on a train's seats, and by reading the code for contraption controls, a count of who hit what and the
schematic settings' answers, which were not tried in game.

One player on a dedicated server, then single player. A train with a schedule between two stations in the overworld, one in the
Nether, and one of three carriages (10 diamonds and a damaged sword, 5 emeralds, 21 apples, a villager) through a portal. No
chunk was force-loaded while measuring.

| Case | Before | This branch |
|---|---|---|
| Everyone in the Nether for 14 s, server: the two trains on schedules | Both stand where they were | Both go back and forth, as with the player in the overworld |
| The same in single player | not run | The same |
| Overworld to a station in the Nether, player in the Nether | not run | 14.0 s, as with the player in the overworld; 14.5 s in single player |
| `/save-all` and `kill -9` of the server from the Nether | not run | All three trains on the first tick where the save left them, and they go on |
| Restart of the server, or quit and open again, from the Nether, the train with the villager across | not run | All three go on; the villager is on its seat |
| Back to the overworld with the player in the Nether, then the player follows | not run | At its station; taken apart, all items there, the villager too |
| The whole trip with the player in the overworld, who then goes to the Nether | The villager waited at the portal (seen on this branch before its last change) | The villager is on its seat |
| The villager leaves the overworld while it doesn't tick, then the player goes back: the train still in the Nether, or back too | not run | One villager in both, on its seat: the one left behind is removed as the overworld ticks |
| A package for a postbox at an overworld station, the player in the Nether; also with a restart there | not run | In the postbox, not on the train |
| Two signals facing each other on the overworld's line, a player beside them | not run | Red and green as the train passes |
| A track observer lit as the player leaves, its train then gone | not run | Dark when they come back; lights for the next train |

Counted with a temporary DEBUG log, 200 server ticks each, on the server: the railway ran once in every one with only the
overworld ticking, both (the overworld force-loaded), only the Nether, only the Nether at `/tick rate 40`, `/tick freeze` with
either, and nobody online before the server pauses; not at all in the pause. With both ticking the overworld was first.

Most rows were played with temporary DEBUG logs in the build; the counts, the first server run and the restarts with the trains
only are from builds before the last changes to passengers. The commit itself was built again and run once: a trip to the Nether
with nobody in the overworld, a restart, and back, all items and the villager there.

A mob that leaves a level that doesn't tick is the one its seat last read, up to a second old, and the first one stands in
that level until it ticks (API_GAPS.md): a rename or a trade in that second is undone. A crash's blast in a level that doesn't
tick is dropped. The review ran it again on a server: about 8,300 ticks with one railway turn each, also in `/tick step`
and `sprint` and while hopping between levels; the villager and all cargo came through `kill -9` with and without a save
and a clean stop. It found that at a postbox that isn't loaded a train with storage in two carriages lost one package
and doubled another, as before this branch; fixed, with a test. Not tried: two players in different levels, a signal's light or a crash in a level that
doesn't tick, the End.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass |
| `create/` | fmt, clippy, `test --locked` | Pass (839 glue tests and 2 doc tests). Without the calls to `idle_tick` the tests of the trains and of the mail fail |
| `create/` | `test --locked -p create-engine` | Pass (1637 + 1) |

## A replaced spout or drain shows its contents (branch `fix/stale-stores`), in game on Dev `814d486`

`/setblock ... create:spout{500 mB} destroy` over a spout holding 500 mB left one drawn empty until its amount changed;
the same for drains. What clients were shown is now forgotten whenever the block at a place becomes another block,
with or without an addon's blocks loaded. Single player: both show their 500 mB; `/clone` and an empty replacement are
as before. An addon's drain that changes a property as its item leaves no longer keeps drawing the item (glue test
only). Not run on a dedicated server.

`cargo sunrise-mod check`, fmt, clippy, 832 glue tests and 1637 engine tests pass.
## Placed blocks drawn wrong (#922, branch `fix/block-drawing`), in game on Dev `814d486`

Creative, 2026-12-14, the same scene before and after, by screenshot.

| What | Seen |
|---|---|
| Shafts of both pistons, all 6 facings and both shaft axes; riding a bearing | Drawn |
| Filters on content observer and threshold switch (4 facings, wall, floor, ceiling), roller and contraption controls (4 facings), track observer, creative crate | Drawn. Roller, controls and track observer set and cleared by clicking; content observer, controls and crate also riding a bearing |
| A save without the new `FilterShown` key (removed by command, server restarted) | Roller, controls and track observer get it on load |
| Table cloth and shop items, 1 and 4, 4 facings | Stand up and face the camera; blocks lie square |
| Schedule on a station, laid and taken | Shown, gone |
| Blaze burner under a creative fluid tank | Bars as under a fluid tank |
| Hose pulley let down at 16 rpm | Hose joins pulley and nozzle |
| Item drain emptying a water bucket | Stream |
| Plain and smart chute under a fan pulling items up | The item shows on its way up. At rest in a smart chute it is hidden, as in Create |
| Toolbox opened by one player, watched by another | Lid and drawers open and shut |

On a dedicated server with two clients: all rows but the burner and the hose pulley, which were in single player only.

Not told apart by eye: the mixer head's speeds and the small water wheel's turn (unit tests only). Not tried: a package
in a chute, a clipboard pasting a filter, the filter of a roller riding a structure. Not done: the brackets between
girders and their neighbours.

After review, 2026-12-15, in single player and on a dedicated server with one client, by screenshot and `data get`:

| What | Seen |
|---|---|
| Roller, contraption controls and track observer with and without a filter, copied by `/clone` and by a saved structure (`/place template`) | The copies show none, as they hold none; the placed ones still show theirs |
| Roller and controls placed from an item with the block entity's data; `/data merge` of a shown filter on a roller (single player, an earlier build of the branch) | Show none. The track observer's placement failed, so it was not seen this way |
| Creative crate and content observer riding bearings in a world saved by main | Show their filters |
| Plain and smart chute under a fan pulling up | The item shows on its way up |
| Toolbox replaced while open, then opened and closed (single player) | The new one starts shut, opens and shuts |

Server tick with 400 plain chutes holding stacks over full barrels, a world built on main `6fbc0fe0`, 4 alternating runs
of each build with 4 readings each: median P50 13.7 ms here (13.5-14.1), 13.75 ms on main (13.5-15.2); 1.8 ms on both without the
chutes. A chute whose stack waits under a fan pulling up still reads its data each tick, as its item is shown.

Not tried after review: the creative pick-block key itself, a structure block's own load, a toolbox across dimensions.
No test covers the cloth's use of the turn to the camera, only the turn's angle.

## Structures say why they won't start, and sound as they start and stop (#886, branch `fix/structure-messages`), in game on Dev `814d486`

Create's `AssemblyException` at `b62e837` is now what a failed start says for the elevator (no horizontal contact,
too many, another elevator in the column), the piston (no poles, too many) and a structure reaching into an unloaded
chunk, as well as the existing unmovable block, too large and too few sails reasons. They use the same `LastException`
data, wrench/goggle overlay and clearing (`AssemblyException.write`; `LinearActuatorBlockEntity.tick`,
`MechanicalBearingBlockEntity.assemble`, `GantryCarriageBlockEntity.tryAssemble`, `MechanicalPistonBlock.tick`), with
Create's keys and arguments and the exception's position where Create keeps one (no `/create highlight` exists in the
port yet). Bearings, pistons, gantries, pulleys, elevators and clockwork bearings play `CONTRAPTION_ASSEMBLE` and
`CONTRAPTION_DISASSEMBLE` as `playOnServer` does (volume 1, pitch 1, to everyone near), once per start or stop; a rope
pulley, elevator and clockwork bearing start silently in Create and so here, and an elevator arriving at a floor also
sounds at `.75`/`.8`. A chassis glued or unglued with a slime ball, a sticker attached to a block extending or pulling
back, and a piston made sticky play `SLIME_ADDED` at Create's volume and pitch (once per chassis side changed, `.35`
volume on the sticker).

After review: cells above or below the world are passed over, not refused as an unloaded chunk (`moveBlock`'s
`isOutsideBuildHeight`; a retracting piston stops its frontier there, as `addToInitialFrontier` does). A gantry sounds
its stop where it stops (`disassemble` at `blockPosition()`), and a bare rope stops silently (`PulleyBlockEntity` has no
contraption to disassemble). A gantry carriage and a piston no longer start when their structure would run into the
world a block on (`isCollidingWithWorld` in `tryAssemble` and `assemble`): a carriage behind another one used to start
and stop about ten times a second, now with sounds. Pulleys already had the check; bearings turn and have none in
Create. As in Create, such a carriage tries again on a speed change, not when the way clears. Create plays a second stop
sound for bearings and pistons (the block entity's own, at the block); the port plays one.

## A chain conveyor gives its chains back (#1005, branch `fix/chain-conveyor-drops`), in game on Dev `814d486`

Two conveyors 20 blocks apart (8 chains), one package going round each. Each case was played on the unfixed main
(`f3a993b2`) and on the fix, in single player and on a dedicated server with a joined client, with Create's conveyors
and with a probe add-on's acting as them (`acts_as`): the two kinds came out the same. Counted with `/data` on the
items and the player's inventory; every mined or wrenched case is a real break or click by the client.

| Case | Before | After |
|---|---|---|
| Mined in survival; then the other end | No chains | 8 on the ground along where the chain hung; then none |
| Mined in creative | None | None, its package drops |
| Sneak-wrenched in survival; with a full inventory | No chains | 8 in the inventory with the conveyor; 8 on the ground |
| Sneak-wrenched in creative | None | None |
| TNT, `/setblock ... destroy` | No chains | 8 |
| One chain cut with the wrench | 8 to the player | The same |
| `/setblock ... air` (`Clearable`) | No chains, its package drops | No chains, its own package goes with it |
| Create's replaced by the add-on's with `/setblock`, and back | The new one keeps the chain and package | A new conveyor, not joined |
| Six packages on both sides of a turning pair, one end mined | 3 fall, 3 stay | The same, and 8 chains |
| A piston takes one end | The chain is gone, no items | The same: Create's `removeInvalidConnections` gives none back |
| Saved, quit and loaded again | Joined | Joined; 8 chains when then broken |
| One end broken with the other's column not loaded (31 blocks, 12 chains; single player) | The other end comes back still joined | 12 chains; the other end comes back free and gives no more |

An add-on conveyor whose block entity is of another type than the one named (dedicated server) gives its chains back
too; after a restart it has forgotten them, and the conveyor it was joined to gives them when broken.

`create/`: `cargo sunrise-mod check`, and `fmt`, `clippy` and `test` for the mod, the engine and
`tools/create-data` pass. The new tests fail with each part of the fix taken out in turn (nine ways).

A temporary log showed the far column loading at the break, its conveyor freed and saved so: loaded again on the
player's return, it had no connection left. Unlike Create, a conveyor emptied by `/setblock` frees the other end at
once; Create leaves that end joined to nothing until it loads again.

In review, 2026-12-15: a world saved with 0.2.2 (19 conveyors, 21 chains) kept every chain and package over seven starts in
different load orders, in single player and on the server. A drill (single player) and a deployer (server) broke a conveyor:
8 chains, once. A schematicannon printed two conveyors, not joined, and left a joined pair alone (single player). A piston
taking both ends kept them joined. The far end not loaded, on the server: 12 chains, once, also after a restart.

Not tried: a break or wrench refused by another mod or by spawn protection. The chain's break particles as a joined
conveyor goes (`ChainConveyorBlockEntity.remove` on the client) are still not drawn.

## Addon API: extra kinetic connections, a forwarder and propagation locations (branch `addon-api-propagation`)

`create::api::kinetics` gains two ways to connect kinetic parts outside the usual shaft and cog rules,
neither with a second solver. `register_forwarder` passes a shaft through a block with no block entity on
the axes its callback returns (X, Y, Z order; one intervening block only — no corners, chains of
forwarders or forwarded cog meshes; the last registration wins and the block cannot also `register_part`
or `acts_as`). `KineticPart::with_propagation` declares, from a part's usual `register_part` callback, a
driven partner at a relative offset on a namespaced channel: matched pairs (opposite offsets, reciprocal
signed ratios) override ordinary transmission between that pair and count the driven part's impact at its
driven speed, and unmatched declarations leave ordinary connections alone. See `docs/addon-propagation.md`.
Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `RotationPropagator.getRotationSpeedModifier`: a block entity's custom `propagateRotationTo` modifier wins over the stock rules | Extension modifiers take precedence the same way: a matched propagation pair's ratio first, then a forwarder pair two blocks apart; stock shaft and cog pairs keep the ported stock rules |
| Axis-aligned shaft to shaft multiplies the two axis modifiers (plain shafts pass speed and sign unchanged; gearbox faces transform it) | Unchanged, including for a gearbox that sees a forwarder face |
| Cog to cog reverses at −1, large cog to small at −2 and small to large at −0.5, large gear to large gear at ±1 by their relative axis signs | Unchanged for stock pairs; a matched propagation pair uses its declared reciprocal ratios instead |
| `propagateNewSource` destroys the block on opposing signs, a cycle mismatch past epsilon, overspeed, or a flicker score over 128 | The same solver resolves conflicts and overspeed arriving over a forwarder or propagation link; the forwarder's middle holds no speed, stress or network membership |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `67b8f983` (928 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1677 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, on the combined staging stack that carries this change with the four queued behind it (Dev
`814d486`; the code files this change touches are identical in the staging tree and on this branch, so the
change is the same, and the rigs were rerun on the review-fixed code with the same readings): the probe's
rigs, placed by command and queried for speed, not a visual review. A
creative motor at 16 RPM through a shaft and the probe's forwarder cross to a shaft reads 16.0 at the far
shaft. The same motor driving a probe gear whose declared partner three blocks east is geared −5.0/−0.2
reads 16.0 at the source gear and −80.0 at a shaft on the far gear. The same readings in single player
and on a dedicated server (console only), every sample from tick 60 to 320, and on the server again at
tick 10 after a restart with nothing rebuilt.

Not tried in game: driving a propagation pair backwards, a gearbox against a forwarder, and conflicting
or overspeed links (unit tests cover those cases, including a gearbox behind a forwarder whose source
chunk loads late and with the forwarder gone, and a gearbox driven through a link reversing its outputs
per face). `./run.sh fuzz check` wasn't run.

## Addon API: belt and depot processing from below (branch `addon-api-below-belt`)

`create::api::processing` gains `register_belt_processing_below`, for a machine directly below a belt
segment or depot — the side stock Create never checks. `block_pos` is then the registered block one below
the item (two above for `register_belt_processing`, unchanged); only one machine gets the stack per call
and an upper machine takes priority even when it passes. Both positions respect a blocked space above the
item on arrival, not while held. Re-registering a block replaces its callback and offset; a block that
`acts_as` a Create block is refused, and a registered block cannot `acts_as`, as before. See
`docs/addon-api.md`, §6. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `BeltProcessingBehaviour` "only supports placement location 2 spaces above the belt block" | `register_belt_processing_below` is an extension for the block one below; stock Create has no below check |
| `ProcessingResult` PASS, HOLD, REMOVE, asked separately on arrival (`handleReceivedItem`) and while held (`handleHeldItem`) | The same outcomes (plus Convert) through one callback for both offsets; `locked` is held, not arriving |
| `BeltProcessingBehaviour.isBlocked` (a funnel above the space is not blocked), applied by `DepotBehaviour` and the belt inventory only when the item is not locked | The same check at both offsets: a blocked space above the item stops it on arrival, not while held |
| No machine below competes for the stack | Only one machine gets the stack per call, and an upper machine takes priority even when it passes |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `395eff75` (952 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1683 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, on the combined staging stack that carries this change with the rest of the queue (Dev
`814d486`; the code files this change touches are identical there and on this branch, except
`glue/logistics/depot.rs`, which also carries the queued fan change in its fan save/load hunks — the
below-belt code in it is the same): the probe's cutter directly below a depot, placed by command and
summoning two iron ingots onto the depot. The cutter is asked on arrival with `block_pos` at the cutter
below the depot and holds the ingots; once held it converts both, exactly once, in single player and on
a dedicated server (console only), the count unchanged from tick 60 to 320; the rigs were rerun after
the review fix below with the same readings.

In the review it was played with a probe addon, in single player and on a server: a machine below a belt
and below a depot holds, converts, removes and passes as documented; with a machine above as well the
lower one was never asked, also when the upper one passed, for Create's press and deployer too. Breaking
the machine or the belt while an item is held, stopping and resuming the belt, reopening the world and
unloading the chunk lost and doubled nothing. Two item losses found then — a belt reversed while a
machine holds an item, and one conversion returning 200 items on a belt — also happen with a machine
above and in how a belt throws items off its end, and are not from this change.

Not tried in game here: a blocked space above the item (a unit test covers it).
`./run.sh fuzz check` wasn't run.

## Addon API: mechanical arm interaction points for addon blocks (branch `addon-api-arms`)

`create::api::arms::register_point` gives an addon block one arm interaction type, named by its full
block id, with the same block-state predicate used for client prediction and server discovery. The addon
owns its inventory and rules: search and capacity checks get a read-only host, only pickup and delivery a
mutable one, SDK stacks (components included) either way, and a commit must report the actual transfer.
The saved block id is rechecked before transfer, so a replacement block never inherits the point, and
unknown registrations are skipped on load. Create's built-in points keep precedence; `acts_as` aliases
for the belt, depot, deployer, saw and blaze burner do not inherit built-in points and may register their
own. See `docs/addon-arms.md`. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `ArmInteractionPointType.getPrimaryType` sorts types by priority and takes the first whose `canCreatePoint(level, pos, state)` matches | Stock point kinds keep precedence over `register_point`; an addon point's `can_create` is the same block-state predicate for client prediction and server discovery |
| `ArmInteractionPoint.deserialize` returns null for an unknown type id and rechecks `canCreatePoint` at the saved position | Unknown registrations are skipped on load, and the saved block id is rechecked again before transfer, so a replacement block never inherits the point |
| `isValid` rechecks `canCreatePoint` against refreshed state | The same recheck before pickup and delivery |
| Insert and extract go through the block's item handler with a simulate flag; slot counts come from the handler | Addon points: search and capacity checks get a read-only host, only pickup and delivery a mutable one, SDK stacks (components included) either way, and a commit reports the actual transfer |
| Stock types are registered for Create's own blocks (basin, belt, blaze burner, chute, crafter, crushing wheels, deployer, depot, funnel, millstone, packager, saw, and others) | Unchanged for Create's blocks; `acts_as` aliases for the belt, depot, deployer, saw and blaze burner do not inherit those built-in points and may register their own |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `4dbea640` (963 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1685 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, on the combined staging stack that carries this change with the rest of the queue (Dev
`814d486`, single player; the arms transfer code is the same there and on this branch apart from main's
#1045 carry-out lifecycle and its test, which the rig does not exercise): my probe rig's arm turns
cog-driven (block data reads −16.0 from its cog source, queried, not a visual review) between a depot
holding three iron ingots and the probe's pot, but takes nothing there, because a command-placed arm
does not get player-selected points from the rig's saved preset alone. In the review it was played with
a probe addon in single player and on a dedicated server with a client joined, points chosen by
clicking: depot to addon block and back, named and enchanted items, full outputs that free up, blocks
broken or replaced mid-move, a restart mid-move, and two arms landing turned on a bearing — nothing lost
or doubled. An arm placed by `/setblock` also works when its `ArmState` data holds the points.

Two changes to Create's own arms are kept on purpose: a pickup that comes back empty searches again
(Java's arm gets stuck), and choosing a block that was replaced starts over, as in Java.

Not tried in game on this head: the claw's centre aim and the simulated-insert acceptance (unit tests
cover both). `./run.sh fuzz check` wasn't run.

## Addon API: addon blocks on moving contraptions (branch `addon-api-contraptions`)

An addon block need not `acts_as` a Create block to travel on a moving structure.
`create::api::contraptions` registers each behaviour separately in `Hooks::register` on both sides by
full block id, a second registration replacing only that callback: movement behaviour (`MovementEvent`
visits and ticks, with the actor's centre position and motion), `controlled`, a moving interaction for
use while riding, attachment faces toward the support, seats, and simple mounted storage over an unsided
`ITEMS` handler. Bearings, linear structures, minecart contraptions and carriages share the actor path;
Create ticks actors on clockwork bearings too, this port not yet (#1062). See `docs/addon-contraptions.md`.
Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `MovementBehaviour` lifecycle: `startMoving`, `tick`, `visitNewPosition`, `stopMoving`, with `canBeDisabledVia` naming the item that disables it | `MovementEvent` StartMoving/Tick/VisitNewPosition/StopMoving on the same actor path (bearings, linear structures, minecart contraptions and carriages; not clockwork bearings in this port yet, #1062, though Create ticks them there); `controlled(item)` takes that disabling item id as its filter |
| `MovingInteractionBehaviour.handlePlayerInteraction` returns whether the use was handled | `use_panel` receives level, player, hand, local offset and state after reach and spectator checks; true consumes the click and swings the hand, false allows normal handling |
| `SimpleMountedStorageType` mounts a block's unsided item-handler capability (modifiable) | `register_simple_storage` uses the existing simple mounted storage path over an unsided `ITEMS` handler allowing exact extraction and reinsertion; stacks join the structure's shared inventory, and refused stacks drop on landing rather than disappearing |
| Seat actors seat passengers on moving structures (`SeatMovementBehaviour`) | Seats use the same moving passenger and landing rules; no stationary click handler or dyeing is installed |
| (Java behaviours are classes registered per block in `MovementBehaviour.REGISTRY`) | Extension: behaviours register separately by full block id in `Hooks::register` on both sides, without the block acting as a Create block; a second registration replaces only that callback, actors are rebuilt from the structure's blocks rather than saved callback numbers, and ids must be outside `minecraft:` and `create:` |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `044df649` (987 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1687 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, on the combined staging stack that carries this change with the rest of the queue (Dev
`814d486`; the contraptions files this change touches are the same there and on this branch apart from
main's later landing fixes in two glue files, which this rig does not exercise — it never lands): the
probe's bearing rig — a mechanical bearing with planks, the probe's actor block and its seat glued on
top, placed by command. The actor logs StartMoving when the bearing starts, VisitNewPosition as it
turns (visit count 5, 11, 22, 27 at ticks 60–320), and StopMoving when the motor is taken away, in
single player and on a dedicated server (console only), the same readings in both.

Not tried in game here: a passenger seated on the probe seat, use of the moving panel, a controlled
actor stopped or reversed by its item, clockwork bearings, and linear, minecart and carriage structures
(unit tests cover the actor paths). `./run.sh fuzz check` wasn't run.

## Addon API: fan processing types for other mods (branch `addon-api-fan`)

`create::api::fan::register_fan_type` registers an addon fan processing type with a stable id in the
addon's own namespace and a priority (invalid ids and `minecraft:`/`create:` ids are errors;
re-registering replaces priority and handler). Create registers splashing, haunting, smoking and blasting
first at 400/300/200/100, and the highest priority matching at each position wins. The handler answers
catalyst checks (block, block tag or fluid tag), a cheap read-only `can_process`, whole-stack `process`
on completion, and optionally entity and block effects, particles and client air-flow morphing.
Transported stacks and item entities save the type id and countdown, missing types do not resume, and
`Inventory::saved_eq` counts fan progress as a saved change now that the belt format saves it. See
`docs/addon-fan.md`.

For Create's own fan types this change also brings: loose progress survives leaving the air, burning up a
loose item no longer gives the advancement, and named stacks in a depot's outputs keep their name — all
as in Java. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `FanProcessingType`: `isValidAt(level, pos)`, `canProcess(stack, level)`, `process(stack, level)`, plus optional particles, air-flow morphing and entity effects | The same split: `is_valid_at` (catalyst by block, block tag or fluid tag), cheap read-only `can_process`, whole-stack `process` on completion, and optional entity/block effects, particles and client morphing; this port's `affect_block` is a native extension Java does not have |
| Types sorted by priority descending (`FanProcessingTypeRegistry`); the first valid at a position wins (`FanProcessingType.getAt`) | Create's four register first at 400/300/200/100 (splashing, haunting, smoking, blasting); the highest priority matching at each position wins, ties keep registration order, and priorities do not compete across positions along the flow |
| Catalysts are the per-type block/fluid tags (`fan_processing_catalysts/*`); a full collision shape still blocks air unless transparent | The handler's `is_valid_at` decides: it may test a block, or a block or fluid tag of names it chooses (`block_tagged`, `fluid_tagged`; Java's per-type `fan_processing_catalysts` tags are the pattern), and no tag is derived from the type id; transparency is `create:fan_transparent`, as in Create |
| A type id that no longer resolves does not resume (`FanProcessingType.parse` over the registry) | Transported stacks and item entities save type id and countdown; a missing type resets the progress instead of resuming |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `b4936ae6` (1002 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1695 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, on the combined staging stack that carries this change with the rest of the queue (Dev
`814d486`; the code files this change touches are identical there and on this branch apart from a doc
comment in `engine/src/belt.rs` — the `saved_eq` comparison itself is the same): the probe's fan rig —
a creative motor and encased fan blowing through iron bars at a loose iron ingot and a depot holding
two more, with the probe's own gilding type registered at priority 500 over the bars. In single player
both convert (the loose ingot, then the depot's two, logged with their counts; the depot's at about 156
ticks); on a dedicated server (console only) the same scene converted at about 158 ticks. A depot filled
with `data merge` after the load gets items but no held state and is passed by the fan; main does the
same, so that is not from this change.

Not tried in game here: a fan type over a belt (the rig blows at a loose item and a depot), the built-in
types beside the probe's at their priorities, and a world restarted with fan progress saved (unit tests
cover the save/load round-trips, including an unknown type id clearing the progress).
`./run.sh fuzz check` wasn't run.

## Addon API: steam engines, whistles and blaze burners for `acts_as` (branch `addon-api-steam`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:steam_engine`, `create:steam_whistle` and `create:blaze_burner`.
Engine speed, steam, whistle and burner goggles updates are guarded by the existing block entity check, so an
unrelated block entity gets no display data. This adds no lit burner, whistle extensions, custom fuel rules or new
heaters. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `BoilerData` checks the original engine and whistle blocks | Opted-in engines and whistles participate in boiler evaluation, beyond a Java subclass |
| `SteamEngineBlock.isShaftValid` requires Create's own shaft | Unchanged: the shaft must still be Create's |
| The arm's burner interaction requires the original burner | Unchanged: an arm selects only Create's own blaze burner |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `33e21e0e` (911 glue tests; the machine mapping now covers the engine, whistle and burner, extra properties kept; new: an addon whistle rides attached and brittle as Create's, the horn finds addon whistles in both its checks, an arm refuses an addon burner, and steam and burner display data skip unrelated block entities) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1660 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its engine, whistle and burner beside Create's own, on an addon tank column over a
smouldering burner, the whistle facing into the tank — placed by command, queried block entity data, not a visual
or audible review):

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| The tank's boiler counts | One engine, one whistle, passive heat, on both rows | The same |
| Server restarted, nothing rebuilt | Not tried | The same counts retained |

In the reviewer's play before the review fixes: standing still, the addon engine, whistle and burner match Create's
(sustained power with mixed builds, restarts, placing and mining by hand, fuelling a burner by hand, basin heat and
comparators; Create's own unchanged).

The review fixes were played afterwards on the merged head, in single player and on a dedicated server with a client in
survival, each restarted once. A piston carries addon whistles, with extensions or on a tank's side, out and back and
nothing drops. The horn of a train whose only whistle is the addon's awards its advancement; without a whistle it
doesn't. A carried addon burner shows its blaze. An engine, whistle or burner with an unrelated block entity gets no
display data from Create, and Create's own blocks work as before. Such an engine still turns its shaft from its saved
speed after a reload, though the boiler no longer counts it.

Not tried in game: the whistle and the horn by ear, an arm putting fuel in a burner, catching a blaze, bearings, pulleys,
minecart contraptions, two players, and a chunk unloading without a restart. `./run.sh fuzz check` wasn't run.

## Addon API: vaults and tanks for `acts_as` (branch `addon-api-storage`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:item_vault` and `create:fluid_tank`. Each vault block gets its
standard 20 slots from the call (don't register another container); tank display data is guarded like the pipes'.
Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `ConnectivityHandler.partAt` requires the same block entity type, not just a matching shape | The same: registered types map to world-local storage groups (stock storage has no addon group, and the type index is not persisted), checked at the search frontier, in the candidate volume, and when a controller is resolved; membership is cleared on removal (the controller resolved first) and on column unload. Two finishes sharing the addon's type join; neither joins Create's own storage |
| Java registers mounted storage per block; a subclass alone doesn't inherit that registration | `acts_as` includes vaults and tanks as mounted storage with their contents when their block entity matches the registered type. Multiblock attachment reads the mapped state |
| Furnace cart fuel selection distinguishes vaults | In `trains/carts.rs`, the mapped vault check replaces the `create:item_vault` name check and covers both Create's vault and aliases |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `f3a993b2` (889 glue tests; the machine mapping now covers the vault and tank; new: a lit heater taken from under a stock and an addon boiler cools both, storage joins by registered type on placement and reload for vaults and tanks, and addon storage rides a contraption only with its registered block entity type) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1659 + 1; new: vaults form only with the same block entity type, through split, rejoin, controller replacement and column unload) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its vault and tank beside Create's own, placed by command — queried state and block entity
data, not a visual review):

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| Three vault blocks in a row, a fourth of Create's own touching the probe's row at its end | Length 3 on both rows; the probe's row does not take the fourth | The same |
| Middle block taken away, then put back | Length 1, then 3 again, on both rows | The same |
| Three diamonds in slot 19 of each controller | Survived the split and rejoin on both rows | Survived, and the restart |
| Two-high tanks | Height 2 on both rows | The same, retained after the restart |

Not tried in game: filling the vaults or tanks through hoppers and pipes, column unload of a live column, a vault
or tank on a moving contraption, survival placement. The review's boiler case (lit campfires driven out from
under a tank on a piston) was not rerun in game here; the unit test above covers the cells-taken update for both
tank kinds, and each of its three mutations (the own-tank filter restored, the type index unpopulated, the
mounted-storage kind check weakened) fails its test. `./run.sh fuzz check` wasn't run.

## Addon API: conveyors, boards and interfaces for `acts_as` (branch `addon-api-logistics`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:chain_conveyor`, `create:display_board`,
`create:portable_fluid_interface` and `create:portable_storage_interface`. Checked against Create's source at the
pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `ChainConveyorConnectionHandler` requires the original block (`AllBlocks.CHAIN_CONVEYOR`) | The port lets an opted-in conveyor connect (drawing and bounds both read the mapped state, on a type shared with unrelated blocks alike), beyond a Java subclass |
| `PortableStorageInterfaceRenderer` requires the original block | The port renders the fluid interface as fluid from its mapped state, distinguishing it from the item interface, beyond a Java subclass |
| The stock display-board item and its placement helper | Separate from block registration, as upstream: the item still places Create's board |
| Display link sources and targets | Not registered for custom logic by this change |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `546793b6` (886 glue tests; the machine mapping now covers the conveyor, board and both interfaces, extra properties kept; new: beside an addon board the item places Create's with the same facing, a girder holds an addon board above and below, and both conveyor drawing guards accept an addon conveyor) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1657 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its four blocks beside Create's own, placed by command), queried state and block entity
data, not a visual review:

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| Placement and identity | All four placed; the probe's keep their own property, the conveyor and board carry Create's block entity data (chains, shown texts) | The same |
| Server restarted, nothing rebuilt | Not tried | Conveyor chains and interface block entities retained |

Review round, in game in single player: clicking an addon board facing east with Create's board item placed
`create:display_board[facing=east]` beside it (the addon board untouched), and a metal girder placed above an
addon board and above Create's own came out the same (`axis=y`, held top and bottom) on both rows. The board and
girder placement uses are item-use interactions, so they were not repeated on the dedicated server (console
only); the conveyor and interface placements there are unchanged by the review fixes except the drawing-guard
predicate extraction.

Not tried in game: parcel routing on the conveyor, fluid or item transfer through the interfaces, what the board
draws, moving contraptions. `./run.sh fuzz check` wasn't run.

## Addon API: processing machines for `acts_as` (branch `addon-api-machines`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes five more Create blocks: `create:deployer`, `create:mechanical_saw`,
`create:mechanical_roller`, `create:encased_fan` and `create:crushing_wheel`. `acts_as` registers the deployer's
overflow slots under the addon's key (don't register another container or store other data in `Items`); the saw
keeps its processing inventory in Create's state. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `AllArmInteractionPointTypes` requires Create's own saw or deployer | Kept exact: an alias saw or deployer is no arm point |
| `ChuteBlockEntity` counts the stock fan for airflow | A chute only counts Create's own fan for push and pull; a working alias fan still processes items |
| `CrushingWheelBlock` checks its partner by identity | Java does not accept a subclass as a partner. The port deliberately treats alias wheels as partners for the stock controller. |
| `DeployerBlockEntity.getMovementVector` checks the deployer by identity | Beyond upstream, intentionally: the hand uses the replacement's actual facing |
| The saw's, deployer's and fan's ordinary processing, placement ownership and removal drops | The same on an alias, including the saw's inventory spilling when the block is removed |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `520d7499` (878 glue tests; the machine mapping now covers the deployer, saw, roller, fan and crushing wheel; new: an alias roller hangs on behind and pushes nothing in front where Create's own roller pushes, a deployer beside an alias places Create's block with the clicked orientation, an alias saw and deployer are no arm points, only Create's fan blows for a chute and counts above its column, a broken alias saw and deployer spill what they hold, an alias deployer's overflow is registered output-only, and placing an alias deployer keeps its placer as owner) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1655 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its five machines beside Create's own, each driven by a creative motor at 64 rpm; the
deployer facing down, the saw and fan facing east, the crushing wheels at opposing speeds, the roller placed
undriven — all placed by command, queried state and block entity data, not a visual review):

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| Deployer, saw and fan driven at 64 rpm | Speed 64 on both rows, the probe's blocks keeping their own property | The same |
| Crushing wheels at +64 and -64 | Both rows at those speeds, each wheel in its motor's network | The same |
| Roller placed | Present on both rows with its own property kept (no speed: undriven) | Present on both rows |
| Server restarted, nothing rebuilt | Not tried | Deployer, saw and both wheels still at their speeds |

Not tried in game: processing a block with the deployer or saw, a crushing controller formed from two alias wheels
(the rig's wheels sit apart, as in the families rig), the fan blowing items through a chute, survival placement.
A piston-and-roller rig (roller on the side of the pushed block) was attempted in single player but the piston
would not join the motor's network in that rig, so the roller-on-a-structure behaviour rests on the
`BlockMovementChecks` unit test above, which checks both directions for the alias and for Create's own roller.
`./run.sh fuzz check` wasn't run.

## Addon API: belts for `acts_as` (branch `addon-api-belt`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:belt` (another mod's block as a subclass of `BeltBlock`), with
`casing`, `facing`, `part`, `slope` and `waterlogged`. No connector item or casing registry is added: the addon
supplies its own placement, cut collision shape and loot. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `BeltBlock` and `BeltBlockEntity` use exact block checks in chain discovery (`AllBlocks.BELT`) | The port deliberately accepts a complete opted-in chain, aliases included, so it can move items (beyond a Java subclass) |
| The passenger outline is the belt's own shape | Resolved through the matching Create state, not the addon's ordinal, so an alias belt keeps its outline |
| Arm selection and `AssemblyOperatorBlockItem.operatesOn` check the original belt | An alias belt is no arm point and no operator target. A stock connector still builds Create's belt |
| `BeltFunnelBlock.isOnValidBelt` accepts subclasses; `getShapeForPosition` checks the original belt | A funnel stays valid on an alias belt and takes the perpendicular shape (pushing or pulling) |
| `BeltTunnelBlock.isValidPositionForPlacement` and `getTunnelState` check the original belt | Tunnel placement on an alias belt is refused and shaping ignores it |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `670dc5b7` (865 glue tests; new: an alias belt forms a powered three-segment chain, keeps its own property, and is neither an arm point nor an assembly operator's target; an alias belt keeps its outline (through the matching Create state, at a different ordinal), supports a funnel with the perpendicular shape, and refuses tunnel placement; the belt state mapping covers every combination) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1641 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its belt acting as Create's, three segments beside Create's own, a creative motor at 64 rpm
driving each chain south into a depot, all placed by command):

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| Two iron ingots dropped on each belt's start | Each depot held both in slot 0; the probe's belt ran at speed 64 with its own property kept | The same |
| Server restarted, nothing rebuilt | Not tried | Both depots kept the ingots, and the probe's belt still ran at 64 |

The review's funnel case, on a cased middle segment with a funnel above it placed by command: in single player the
funnel stayed an andesite funnel on both rows, `extracting=true` on the probe's belt (the perpendicular shape) and
`false` on Create's, as the unit test's shapes say; on the dedicated server its block entity was present on the
alias row after a restart (the console cannot query the state properties). Tunnel placement is an item-use hook and
slope carrying needs a walking client player, so neither was tried in game; both are covered in code (placement
refusal shares the shaping's own-belt rule, and the slope checks resolve through the same alias-aware segment
lookup as the outline) and the funnel, tunnel and outline behaviour by the unit test named above, each mutation of
which (funnel guard, tunnel guard, outline mapping) fails it.

Not tried in game: slopes and sideways belts, a mixed chain, tunnel placement by item use, carrying a passenger
up a slope, survival placement with the probe's own connector. `./run.sh fuzz check` wasn't run.

## Addon API: depots for `acts_as` (branch `addon-api-depot`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:depot` (another mod's block as a subclass of `DepotBlock`), with
`facing` and `open`. The call registers the standard nine-slot depot inventory for the addon's own block key; only
the held slot accepts input, and the container owns `Items` (no second container). This is not a general inventory
API, and not support for a custom ten-slot depot. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `DepotBehaviour` handles belt input and `SharedDepotBlockMethods` handles items landing on it | Both work on an alias, as on a subclass |
| `AssemblyOperatorBlockItem.operatesOn` and `AllArmInteractionPointTypes.DepotType` check `AllBlocks.DEPOT` by identity | An arm doesn't select an alias depot, and placing an assembly operator on one doesn't move the click two blocks up, in prediction or on the server; processing above an alias depot is not disabled |
| `DepotMountedStorage` uses a depot block entity and a separately registered mounted-storage type | Not exposed: no mounted-storage registry is added, and the port's existing slot transport remains in use on contraptions |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `5b37792f` (841 glue tests; new: the depot alias's nine-slot container is registered for its key (inputs: the held slot only), an empty alias takes a belt item and a full one refuses it, and the alias is neither an assembly operator's target nor an arm's point) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1637 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (its depot acting as Create's, beside Create's own, both placed by command), queried state and
block entity data, not a visual review:

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| Two iron ingots dropped on each depot | Both hold them in slot 0 | Both hold them in slot 0 |
| A belt feeding the depot (creative motor at 64 rpm, three segments) | The ingot rode the belt into the probe's depot, slot 0; Create's row was not rigged this way | Not tried |
| A hopper below each depot | Not tried | Both hoppers extracted the two ingots; both depots emptied |
| A hopper above (two gold ingots), below-hopper then removed | Not tried | Both depots admitted one gold into slot 0 and left the second in the hopper |
| Server restarted, nothing rebuilt | Not tried | Both depots kept the gold in slot 0 |

Not tried in game: an arm or assembly operator click on an alias depot, a depot on a moving contraption, survival
placement. `./run.sh fuzz check` wasn't run.

## Addon API: hose pulleys for `acts_as` (branch `addon-api-hose`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes `create:hose_pulley` (another mod's block as a subclass of `HosePulleyBlock`),
with horizontal `facing`. It uses Create's shaft, hose and fluid handler. Checked against Create's source at the pin,
`b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `HosePulleyBlock` connects the shaft clockwise and the pipe counterclockwise from `facing` | The same, on the alias: the shaft east of a north-facing pulley drives it, the pipe west is its fluid port |
| `FluidTransportBehaviour.getRenderedRimAttachment` asks for the face's fluid capability, then excludes exactly `AllBlocks.HOSE_PULLEY` | A pipe meeting an addon's pulley at its port draws a drain attachment (rim 5); only Create's own pulley gets the special rim (3). Other faces expose no handler, on either |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (859 glue tests, 2 + 1 ignored) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1641 + 1) |
| `create/` | `cargo-sunrise-mod-814d486 sunrise-mod check` | Pass |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |

The new tests fail without the change: the piston and elevator reasons, the clearing on a pole and on a successful
start, the unloaded-chunk position, the assemble and disassemble sounds for a bearing, piston, gantry, pulley, elevator,
elevator floor arrival and clockwork bearing, and the slime sounds for a chassis, sticker and sticky piston. After review,
each of these fails with its fix reverted: a bearing at the top of the world, a sticky piston pulling back from the top
(engine), the gantry's stop sound where it stops, a bare rope's silent stop, and a blocked gantry and a blocked piston
staying still and silent until the way is free (the gantry started ten times in twenty rounds, the piston once).
After the second review, cocoa ahead of a gantry no longer stops it starting (`isCollidingWithWorld` skips cocoa);
the test fails with the fix reverted.

In game, headless, single player and a dedicated server with a client; the text was read with a temporary WARN line in
the client's overlay and the sound calls with one in the sound helper, both removed before this commit:

| Check | Result |
|---|---|
| Single player, a retracted piston with no pole behind it, driven: the client overlay and `/data get` read "The Piston is missing some extension Poles" | The reason is there; a pole placed behind it cleared it at once, before the next start |
| The same piston clicked after the pole: it extended, the sound log showed one assemble and one disassemble at the piston, 1.0/1.0, and no reason was left in the data or on the client | Pass |
| Saved, quit and reopened: the reason of a second piston was still in `/data get` and on the client | Pass |
| Dedicated server with a client: the same piston's reason reached the client and `/data get`; after `save-all`, a server stop/start and a rejoin, both still had it; a pole and a click cleared it and one assemble and one disassemble were logged | Pass |
| A bearing with a motor placed after it: one assemble at the bearing; the motor removed: one disassemble, at the same place | Pass |

After review, on a build with temporary DEBUG logs of the sound calls, the client's received sounds and the start check
(removed before the commit), single player and a dedicated server with a client:

| Check | Result |
|---|---|
| A sticky piston facing up with its head at y319, run out and pulled back | Both ways, no reason; one assemble and one disassemble each; the client heard both |
| A gantry carriage facing up at y319 | Started, ran to the shaft's end, its stop sound there |
| A bearing at y319 facing south with an extended sticker above it; one facing up with nothing above | The first starts and stops with one sound each, no reason; the second has no reason and no sound |
| A gantry run from x22 to x50, the client player at x48 | Stop sound at [50,153,20], heard by the client (the start, 26 blocks away, not heard) |
| Three carriages at the shaft's end, the motor driving them there, 6 s | None moved, no sound on the server or the client, no reason; the start check ran once per carriage |
| The end carriage broken, the motor replaced | The next carriage started, ran one block and stopped, one sound each; the one behind it stayed (checked in the same tick, before the way cleared) |
| An extended piston with a block behind it, driven back for 4 s; then the block gone and the motor replaced | Stayed extended and silent; then pulled back with one sound each |
| A bare rope pulley down and stopped (server and client) | Silent |
| A rope pulley with a block, a bearing, a piston, a gantry: started and stopped | One stop sound each, and one start sound each but the pulley's (Create has none) |

An empty-hand click on a gantry carriage (`GantryCarriageBlock.useItemOn`, which queues a start in Create) does nothing in
the port; that was so before this branch. The screenshots of these runs don't frame the structures; the results come from
block reads and the logs. Not run again after review: the reason texts on screen and the slime sounds.

Not tried in game before review: the gantry, rope pulley and elevator sounds and the elevator floor arrival, the slime sounds, and
whether a second client hears them (unit tests only); the clockwork bearing start (Create has no sound for it). The sound
logs prove the server call, not that a client's speaker played it. The engine target and the staged build were removed
after the run.

| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `6fbc0fe0` (840 glue tests; new: only Create's own pulley has the special rim on its pipe side, over all six faces of both; the fluid-alias mapping test now covers the pulley too) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1637 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (three blocks acting as the spout, drain and pulley, on one shared block entity type) beside
Create's own, both rows placed by command at y=200: a west-facing creative motor (`ScrollValue:-64`) east of the
pulley, a shaft, the pulley facing north, a straight pipe west of it. Queried state and block entity data, not a
visual review:

| Case | Single player | Dedicated server (console only, no client joined) |
|---|---|---|
| The hose extends at 64 rpm | Both rows together, to offset 102.0 when the motors were taken away | Both rows together, to 84.0 |
| The pipe's east rim, at the pulley's port | 5 on the probe's row, 3 on Create's, as expected | The same |
| Saved and reopened / server restarted, nothing rebuilt | Offsets 102.0 and both rims retained | Offsets 84.0 and both rims retained |

Not tried in game: drawing fluid through the extended hose, survival placement. `./run.sh fuzz check` wasn't run.

## Addon API: spouts and item drains for `acts_as` (branch `addon-api-stores`)

`create::api::blocks::acts_as` takes two more Create blocks: `create:spout` and `create:item_drain` (another mod's
block as a subclass of `SpoutBlock` or `ItemDrainBlock`), neither with required state properties. The tank and the
drain's travelling item are Create's state, not an addon inventory. Checked against Create's source at the pin,
`b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `SpoutBlockEntity.registerCapabilities` excludes the bottom; `ItemDrainBlockEntity.registerCapabilities` excludes the top | Pipe attachments ask about the face touching the pipe, including on Create's own stores: a spout takes no pipe from below, a drain none from above |
| `ItemDrainBlockEntity` checks the next block entity by class, not by the registered block | Aliases participate: an alias reads as Create's drain (and spout) to the copycat-style checks, as a subclass would |
| `AssemblyOperatorBlockItem` is an item class | An ordinary addon block item doesn't acquire the spout item's two-block placement helper from the alias |
| What Create draws in a spout or drain (the tank's contents, the drain's travelling stack) comes from the block entity | Only from the block entity type given to `acts_as`, as for #949's pipes; and a changed block's shown data is forgotten, so a replacement store gets its own contents even when the tank it replaced held the same amount |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `55c4cbe7` (832 glue tests, 831 on main; new: a replacement spout and drain get their contents while an unrelated block entity gets nothing, and a pipe attaches to a spout from every face but below and to a drain from every face but above; the fluid-alias mapping test now covers the spout and the drain too) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, and its fmt and clippy | Pass (1637 + 1) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

Not rerun in game on this head. On the combined PR4a stack, whose first change this is, the paired probe rows (the
addon's spout and drain beside Create's, a pump between them at 64 rpm) emptied a water bucket into each drain
(1,000 mB) and pumped it all into each spout, in single player and on a dedicated server (Dev `814d486`). Between
that stack's base and merged main `55c4cbe7` the files this change touches differ only in the guide and one blank
line, so the change is the same. Not tried in game: survival placement, a dedicated-server restart of this head
alone. `./run.sh fuzz check` wasn't run.

## Boats and mounts on moving structures (branch `fix/ridden-boat`), in game on Dev `814d486`

A boat a player sat in sank through a moving structure. Logged each tick: the client stopped
its fall, the server read that fall from the client's last move and sent it back as the boat's velocity, and the client
went on falling from it: 0.08, 0.12, 0.16 a tick and so on. Near a structure the client now goes on from the speed its
own last tick left its vehicle (`contact::kept_velocity`). Second, the server lost a mob a train had carried out of the
map section it came from (API_GAPS.md): after 17 to 22 blocks it fell through the floor, with a rider (pig, strider) or
without (pig, horse). It now keeps who stood on the structure by id.

Survival and creative, 2026-12-14, single player and a dedicated server on one machine. Drift is sideways, against the
structure; "there" and "back" are 20 blocks. The server ran with `allow-flight` on, but for the rows that say so.

| Case | Result |
|---|---|
| Boat, chest boat, raft, horse, pig, strider on a piston at 4, 16, 64 and 128 rpm, there and back; 4 rounds on both | Nobody fell or was hurt. Drift to 0.4 up to 64 rpm and to 0.75 at 128, as on foot; once each on a busy server 1.0 (raft, 64) and 2.0 (raft, 128), and 1.75 on foot |
| Back at 128 and 256 rpm, 10 times each with a boat, on both; a chest boat at 128 | 0 of 50 lost. Before the last change 5 of 24 slid off the trailing edge at 128 |
| The same six on an elevator at 32 rpm, parked, 30 blocks up and down, and on a flat bearing at 8 rpm | No drift |
| Boat, chest boat, raft, horse, pig, strider on a train, 90 blocks each way, 3 times in single player, 2 or 3 on the server | Stay on; 0.7 at most along the train, from where it stopped |
| Getting in and out while it moves; driving on it and off its end | In and out onto the platform; drives 1.5 to 1.9 further than the platform in half a second; falls off the end unhurt |
| Two players in a boat on the server: piston at 16, 64 and 128 rpm, elevator | Both ride along, the same on both clients |
| On foot: piston at 16 and 128, elevator, flat bearing, train | As before: no drift at 16, to 0.5 at 128 |
| `allow-flight` off, survival: on foot, all of the above; boats, chest boats and rafts on the piston and the flat bearing, a boat on the elevator, 8 to 40 s | No kick, no "moved wrongly" or "moved too quickly" |
| `allow-flight` off: a horse on a piston and an elevator; a boat on a train | Carried until the known kick, unhurt; the horse's after 4 s |
| Boat on ground, water and blue ice, far from a moving platform and beside one | The same: 3.0; 11.5 to 12.6; 38 to 43 blocks |

A pig or a strider without its stick wanders with its rider, on plain ground as on a structure, so the last rounds used
ones that can't walk. A camel sat down on the train and stayed on it; it was not run elsewhere. Not tried: high ping on the
final build (an earlier one, 240 ms: nobody fell), mounts driven about, an explosion's push on a ridden boat.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass |
| `create/` | fmt, clippy, `test --locked` | Pass (787 glue tests and 2 doc tests) |
| `create/` | `test --locked -p create-engine` | Pass (1618 + 1). Without `kept_velocity` the boat test fails, without its part for mounts too; without the search by id the glue test fails |

## Derailed trains stay where they are and can be used (branch `fix/derailed-trains`, #900), in game on Dev `814d486`

`Train.crash` leaves a train its speed and takes its graph, so in Create it stands. The port sent clients that speed, and they
ran the train on forever; the wrench refused any train with speed left. A train whose track was removed was in no level: not
sent, no colliders, no chests, its riders let off.

| Create | Before | Now |
|---|---|---|
| `Train.tick` with `graph == null`: the carriages stand at their anchors | A crashed train drove out of sight at 0.5 blocks a tick, with no track it was gone | Stands, for who saw it and who joins later |
| `detachFromTracks`, `reattachToTracks`: the train waits until all its wheels are on one graph again | Only the wheels' places counted, also on two tracks that don't join | One network; navigation is cancelled, the speed kept |
| `TrainRelocator.relocate`: the rear wheel goes on the clicked track, the rest ahead, not over a portal nor into a train | The front bogey went there, through portals and other trains, and carriages on two bogeys were pushed together | As Create, but never into another train (Create skips those off its own track network) |
| `findCollidingTrain` hits a train with no graph | Driven through | Crashes |

Played with a train of one carriage on two bogeys (controls, burner, seat with a villager, chest, barrel, comparator, a schedule)
and a second standing train. "Used" is: both stand on it in survival, open its chest, and the wrench picks it.

| Case | Dedicated server, two clients | Single player |
|---|---|---|
| Two trains crash | Both drawn at the server's place and used, the villager still seated | Same |
| One client leaves and joins | The same for it | - |
| Server restarted, world reopened | Same place, used by both | Same |
| Crashed, then the track under both removed, then opened again | A world main had saved that way: both drawn and used | Same place, used |
| Track removed under a running train (0.78 blocks a tick) | Stands there, used; after a client's rejoin and a restart too | - |
| That track laid again | Runs on by its schedule; with one block left out it waits for it | - |
| Derailed by stress, then restarted | Stands, used; placed by the wrench it runs on | - |
| Wrench, then a track | Put there. Refused into another train, over the end of the track and over 24 blocks away | Put there |
| The free seat of a crashed train, with track and without | Both sit down on it and sneak off; a player seated as the track goes stays seated | - |
| Looking at track with the train picked | Green from the clicked track ahead, the last piece red where the track ends | - |
| Driven with W or by its schedule to a station, taken apart | Chest, barrel and villager as before, nothing on the ground, after each case | Same |

The stress was forced by a command in a test build, as one carriage can't reach it by itself. Not tried in game: a train
across a portal when its track goes and one of several carriages (tests only), and a running Java client. A seated player who
leaves and joins again has lost the seat, on a train on the track too.

| Where | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check`, also in `src/engine` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets --locked -- -D warnings`, also in `src/engine` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (776 + 2) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1623 + 1). Taken out one at a time, eight parts of the fix each fail at least one test |

## Tracks cross, and a curve's end stays a turn (branch `fix/track-crossings`), in game on Dev `814d486`

#962, checked against Create's source at the pin, `b62e837` (`TrackPlacement.placeTracks`, `TrackBlock.overlay`,
`ProperWaterloggedBlock.withWater`): track laid through other track now puts the crossing there, and laying on from a
curve's end leaves that end a turn. The graph already knew the crossing shapes.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (775 glue tests). Both new ones fail without the overlay; the curve's also without its water handling |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1597 + 1): new, every pair of shapes overlaid, and a train straight over both lines of all six crossings |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `test --locked`, `registry --out ../../create --check` | Pass |

In game, headless, single player in survival, tracks laid by clicks and looked at from above:

| Check | Result |
|---|---|
| A line laid through another, all six crossings (`cr_o`, `cr_d`, `cr_pdx`, `cr_pdz`, `cr_ndx`, `cr_ndz`) | The crossing is there and looks right, the preview says "Can Connect", the crossed cell costs no track, its neighbours are unchanged |
| A crossing broken with a pickaxe; another taken with a sneaking wrench | One track back, air left, both lines otherwise as they were |
| The gap laid over again, one line and then the other | One track for the first, none for the second, the crossing is back |
| A curve, then straight track laid on from its end | The end keeps `turn=true` and its curve |
| A scheduled train on a loop that crosses itself at `cr_o`, between stations on either line, 150 seconds | Eleven trips, over both lines, both ways |

On a dedicated server, in review: all six crossings laid by clicks, also through water, and a train ten legs both ways
over all five diagonal shapes.

The review found two older faults that crossings make easy to meet. Both are fixed, each with an engine test that fails
without it; not yet run in game:

- A line laid through the cell beside a parked train's bogey put that wheel on the crossing line, and the train came
  apart when it left. A wheel now only moves to straight track that runs its own way (`TrainMigration.tryMigratingTo`).
- A station, signal or observer lost its place when its track became a crossing. It now stands on the crossing's first
  axis (`TrackTargetingBehaviour.determineGraphLocation`).

## The block sweep's data faults (#941, branch `fix/block-sweep`), in game on Dev `814d486`

`tools/create-data` now emits what Create declares at `b62e837` for four of the five faults of #941:

| What | Create (at `b62e837`) | The port before |
|---|---|---|
| Light | `BlazeBurnerBlock.getLight`: 0/8/15 by `blaze`; `LitBlazeBurnerBlock.getLight`: 12 regular, 9 soul; `AllBlocks.EXPERIENCE_BLOCK` 15; `AllBlocks.REFINED_RADIANCE_CASING` 12; `ElevatorContactBlock.getLight`: 10 while `powering` | No light (the elevator contact was forced to 0) |
| Package names | `PackageItem.getDescriptionId` is `item.create.package` or `item.create.rare_package` (the jar's `en_us`: "Cardboard Package", "Rare Package") | The raw item id, which has no key |
| Four blocks' items | `LIT_BLAZE_BURNER`, `MECHANICAL_PISTON_HEAD`, `SMALL_BOGEY` and `LARGE_BOGEY` have no `.item()` | A block item with no model |
| Saw and drill occlusion | Neither the chain nor the class calls `noOcclusion`, so they occlude | `occludes: false` |

The four blocks without an item are picked and dropped as Create gives them: both bogeys as `create:railway_casing`,
`lit_blaze_burner` as `create:empty_blaze_burner` and `mechanical_piston_head` as `create:piston_extension_pole`
(`Block.getCloneItemStack` and each loot table). The schematicannon needs one `create:railway_casing` for a bogey
(`AbstractBogeyBlock.getRequiredItems`), where it refused one before; the other three still cost nothing, as
`ItemRequirement.defaultOf` refuses them in Create too. One table in the engine (`create/src/engine/src/block_item.rs`)
serves the pick, the drop and the cannon's requirement.

The crushing wheel controller's outline and collision stay as on `origin/main`: an empty outline and
`CRUSHING_WHEEL_CONTROLLER_COLLISION` (13 px from the facing side) for items only, cleared by the existing `Passage`
part (`create/src/glue/processing/crusher.rs`) for the entity the controller holds and the item it let out. A draft had
declared the cube outline and the plate for every entity; in game one left click in creative deleted the controller and a
survival player on a running pair was held on the plate, taking damage, instead of being drawn in. The data has no rule
for a block that is targeted but not attacked or replaced; `BlockPart::destroy_progress` and
`BlockPart::on_destroyed_by_player` can keep such a block, so `API_GAPS.md` gains nothing.

| Where | Check | Result |
|---|---|---|
| `tools/create-data/` | `cargo +1.99.1 fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (73 tests, 4 new: the five light declarations, the saw's and drill's occlusion, the four blocks' missing items, the packages' shared keys; `only_blocks_create_gives_no_shape_have_no_outline` again expects `crushing_wheel_controller`, `fake_track` and `minecart_anchor`) |
| `tools/create-data/` | `compile --create /root/orch/create-java --out ../..` and `registry --out ../../create` leave `create/data` as committed; `git diff origin/main -- create/data/create/sunrise/block/crushing_wheel_controller.json` | Empty |
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (776 glue tests; 3 new: each of the four is picked as its loot, each drops its loot, a bogey costs the cannon a railway casing. Each fails with the table or the requirement taken out) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass (1597 + 1 engine tests; 2 new: the pick and drop table, and the cannon's requirement for a bogey only) |
| `create/` | `cargo-sunrise-mod-814d486 sunrise-mod check` | Pass |

Single player, a new creative world (cheats on), the mod built and staged by `cargo-sunrise-mod-814d486 run`, on the
harness's headless Weston with the GPU renderer. Light read with `sunrise-ctl light` in a roofed stone room, one block
at a time; the elevator contact was powered by a `redstone_contact[facing=south]` at its facing side. The crusher was
two wheels at (44, 100, 44) and (44, 100, 46) `axis=x`, a creative motor on each outer face turning them +16 and −16
rpm, the controller between at (44, 100, 45) and a hopper and chest below it. The light, pick, crusher, survival and
package rows below were read on this build; the belt row was read earlier on this branch, whose data it does not touch.

| Case | Result |
|---|---|
| `blaze_burner[blaze=none]`, `[blaze=smouldering]`, fed a coal (`[blaze=kindled]`) | Block light 0, 8 and 15 |
| `lit_blaze_burner[flame_type=regular]`, `[flame_type=soul]` | 12 and 9 |
| `experience_block`, `refined_radiance_casing` | 15 and 12 |
| `elevator_contact[powering=false]`, and `powering=true` (contact beside it) | 0 and 10 |
| Pick block on `small_bogey`, `large_bogey`, `lit_blaze_burner` and `mechanical_piston_head` in creative | `create:railway_casing` for both bogeys, `create:empty_blaze_burner`, `create:piston_extension_pole` |
| A bare-hand left click at the running controller's cell, then a right click there with 16 cobblestone | The controller stayed `facing=down,valid=true`, no cobblestone was placed and all 16 stayed in hand; 3 cobblestone summoned above became 3 gravel in the hopper and chest |
| A survival player teleported above the running controller | Drawn in and crushed: health 20 → 12.83 → 6 → 0 within three seconds at y 99.6875, death "… was processed by Crushing Wheels" (`create:crush`) |
| A hopper over a 3-long belt at y 102 (16 rpm), its end over a hopper above the controller | 3 gravel in the chest; the same after `save` and reopening the world, with the controller still `facing=down,valid=true` |
| `give @p create:cardboard_package_12x12` and `create:rare_up_package` | "Gave 1 [Cardboard Package]" and "Gave 1 [Rare Package]", also after reopening |

Removing the four items was checked in a world made on the old build (`origin/main` `d26f39ca`) before the change: one
of each in the hotbar and in a chest, and one of each block placed. With the new build `/give create:large_bogey`,
`create:small_bogey`, `create:lit_blaze_burner` and `create:mechanical_piston_head` all answer `unknown item`; the live
hotbar and chest slots read as air; the saved NBT keeps the four ids in the inventory and the chest across a save and
reopen; the four placed blocks keep their states. Nothing is deleted, and the ids would come back if the items were.

Not tried in game: `blaze=fading` and `blaze=seething` by natural fuel (kindled read 15; the declaration's 15 for both is
in the data test), the elevator contact's light after a reload (read before it), the belt ending directly over the
controller (it feeds a hopper above it instead), a schematicannon printing a bogey (glue test), a contraption of one of
the four landing on a refused cell (glue test), and multiplayer.

Found on the way, not changed: the controller takes an item at its tick, so a hopper in the block directly below it can
pull a falling item out of the controller's cell before it is caught (the first rig did, at (44, 99, 45)); with the
hopper two blocks down, every drop was caught. Create starts the crush in `entityInside`, during the item's move.

## A fixed portable interface answers hoppers and pipes (branch `fix/interface-hopper-toolbox-count`, #964), in game on Dev `814d486`

Single player, headless. A vault (64 and 10 gold ingots) or a fluid tank (4 buckets of lava) glued to an interface on a
sticky piston passes a fixed interface. Every item was counted before and after: vault, hoppers, barrels, ground.
Run before the rebase onto #969.

| Check | Here |
|---|---|
| A hopper under the fixed interface, into a barrel; then five more passes, with 20 and 21 ingots added | 74, 94 and 115 in the barrel, nothing left over |
| A second hopper pushing 40 ingots in at the same time | 114 before, 114 after |
| Two interfaces on one structure, a hopper under each | 74: 37 in each barrel |
| The fixed interface powered, or broken, in the middle | 74: 6 in the barrel, 68 in the vault |
| The piston broken, or reversed, in the middle | 74 |
| Quit and reopened in the middle, pulling and pushing | 114 before, 114 after |
| A pump at a fixed fluid interface, out and back in; the piston broken while it drains | 4000 mB each way; 3904 and 96 |
| A cart with a vault, and one with a tank, stopped at a fixed interface with a hopper or a pump | 74 of 74 ingots; 4000 of 4000 mB |
| A packager with a fixed interface behind it, given a package by a hopper | The package stays whole in the hopper, the vault empty |

On a dedicated server, the structure saved while a pump works at the fixed interface (4000 mB, then left to finish). Before,
the saved tank was up to 10 ticks behind what the pump had moved, on main too.

| Check | Before | Here |
|---|---|---|
| Pumping out, server stopped and started | 4000 to 4040 | 4000, twice |
| Pumping out, saved and then `kill -9` | 4000 to 4072 | 4000, twice |
| Pumping out, its chunks unloaded and loaded | 4040 | 4000 |
| Pumping in, server stopped and started | 3944 | 4000, twice |

A smart observer and a threshold switch on an interface read what it hands on (103641 ingots in a full 3x3x9 vault). The
switch looks every 10 ticks, as `lazyTick` does. The review also played a train at a station and a carried toolbox.

## Toolbox refills on the player's screen, and the chain in the hand (branch `fix/interface-hopper-toolbox-count`, #965), in game on Dev `814d486`

Headless, survival, a brown toolbox with 256 cobblestone (512 for the drops) and one slot equipped. Hand, box, ground and
placed blocks were counted on the server, and the hand on the client too. Run before the rebase onto #969.

A temporary DEBUG log showed why the client kept the old count: the game sends inventories after the players' ticks, and
only the slots that differ from what it sent last. A refill in the player's tick put the old count back first, so nothing
was sent. One that would do so now waits a tick. Refilling after the send instead left a toolbox in the Nether unused in
single player: its slots can't be written then (`BlockEntityItemError::Stale`).

| Check | Before | Here |
|---|---|---|
| 5 blocks placed, Overworld, single player | Client 27, server 32, box 5 fewer | Client 32, server 32, box 5 fewer |
| The same in the Nether; on a dedicated server in the Overworld and the Nether, two players | Not run | The same, 256 in all |
| 120 fast drops | Not run | 513 before, 513 after |
| Q, then F a tick later, 7 emeralds in the off hand (6 times) | Not run | 7 emeralds and 64 cobblestone each time |
| Q and F in one tick (6 times) | Not run | The game swaps first: 6 emeralds in hand, 1 on the ground, 64 cobblestone. The client's hand can stay wrong, as it does with no toolbox about |
| Two players at one box of 20, 40 and 100, both hands emptied at once (dedicated) | Not run | 20, 40 and 100 in all |
| One player in the Nether and one in the Overworld, each at a box at the same position, the first losing 10 at a time (dedicated) | Not run | The Nether box pays 10 each time, the Overworld player's hand stays 32 (the Overworld box was not read meanwhile) |
| A chain conveyor clicked with 16 chains, its side and its top (dedicated) | Client 15, server 16 (from the review) | Client 16, nothing placed |
| A lava bucket on a survival player's own fluid tank | Not run; the code of the click is the same | Poured out beside it, tank empty, as `FluidTankBlock.useItemOn` passes on for a player not in creative |

## What trains carry, and clicks on them (branch `fix/train-cargo-blocks`, #908, #956), in game on Dev `814d486`

A train with a sign written on both sides, copycat panel and step, placard, item hatch, chest, barrel, comparator, furnace,
jukebox, lectern and hopper. `data get block` of each before assembling and after taking apart. The second row below is compared
field by field; the others compare the same values without their place (an item in another slot would not show).

| Run | Main | This branch |
|---|---|---|
| Blocks left standing when it assembles | 9 of 12 | 0 |
| Server: 100 blocks, apart, field by field | not run | 12 of 12 the same |
| Server: 100 blocks, restart, save, `kill -9`, reload, apart | not run | 12 of 12 the same |
| Server: `kill -9` at a portal, reload, crossed, apart in the Nether | not run | 12 of 12 the same |
| Server: two carriages, 100 blocks | not run | 17 of 17 the same |
| Single player: 100 blocks, quit on the way, reopened | not run | 12 of 12 the same |
| Server: chest and barrel open, only the overworld loaded | 8 of 8 clicks | 8 of 8 |
| Same, the Nether or the End loaded too | 0 of 16 | 16 of 16 |
| Barrel opens with a player standing behind it | 0 of 4 | 4 of 4 |
| Same, a chest on a cart | 0 of 4 | 4 of 4 |

A player who joined on the way saw the sign's text, the copycats' materials, the sword and the book. After a crash and two
reloads the save held each item and text once. Not run: taking a derailed train apart, a real network.

## Wool sails, the wrench on bearings and pistons, and picking up a cart contraption (branch `fix/sails-wrench-carts`, #943, #912, #875), in game on Dev `814d486`

Single player; the windmill, bearing and piston rows, the cart's save and reload (the server stopped and started), the
load that is too big and the panels were also run on a dedicated server, with the same results. The cart contraption is two planks, a drill and a chest with 37 diamonds,
64 iron and a worn, enchanted sword, on a cart named "Digger".

| Case | Result |
|---|---|
| Windmill of 8, 16 and 32 wool | 1, 2 and 4 rpm, 512, 1024 and 2048 su; the same as with white sails |
| Windmill of 8 copycat panels holding wool (dedicated server) | 1 rpm, 512 su; wrenched, 8 panels back with their wool |
| Wrench on the side of a running windmill, mechanical and clockwork bearing | the bearing turns, the blocks are back, nothing dropped |
| Wrench on an extended piston; on a retracted one | nothing changes; it turns |
| Cart picked up, thrown, picked up off the ground, game closed and opened, placed, taken apart | 1 item, then 5 blocks, 37 diamonds, 64 iron, the sword with its wear and enchantment, the name |
| Full inventory, survival and creative | the item lies on the ground, once; a second click gives nothing |
| Creative with room; four quick clicks | 1 item each |
| Two alike, placed one after the other | a stack of 2, then 1, then none; each cart with its whole load |
| A chest cart with 5 emeralds of its own, four times | 1 item and 1 cart fewer each time; the emeralds on the ground |
| A coupled cart | the first click uncouples it and gives the coupling back, the next picks it up |
| A pig, then the player, on a seat of it | 1 item, the rider off on the ground |
| A spawner in it; a load of 2.4 MB (1.6 MB is picked up) | refused with Create's message; the big load, refused twice and taken apart, was all there |
| The item shift-clicked into a shulker box | stays with the player; a wrench goes in. A hopper still puts it in, as the game doesn't ask the item then |
| An item whose data can't be read, used on a rail | stays in the hand, no cart |
| Dedicated server, two players clicking together, 32 times (one 200 ms ahead to 10 ms behind the other) | always 1 item with one load; each player won some |
| Dedicated server, one has the chest open with 19 diamonds on the cursor, the other picks the cart up | 18 in the item, 19 back with the first, whose screen closes |

In the review, with the 37 diamonds counted after every run: the cart killed, taken apart by a rail or sent to an unloaded
area around the click, the game or server quit, stopped or killed right after it, and a storage interface connected: one
item or one cart each time, nothing lost or doubled. A furnace cart and a deployer holding the wrench work; budding
amethyst is refused.

A packager packs each cart contraption alone (a barrel of iron, two contraptions, gold and a shulker box gave four
packages), and a sneaking click on an item hatch leaves contraptions, toolboxes and shulker boxes with the player but puts
dirt and a package in.

A wrench in the off hand doesn't pick a cart up. Create's `survivalContraptionPickup` setting isn't read: picking up in survival is always on, its default. The contraption item can't be placed by a dispenser yet.

## A blaze burner conducts a train (branch `fix/burner-conductor`), in game on Dev `814d486`

#963, checked against Create's source at the pin, `b62e837` (`ConductorBlockInteractionBehavior.handlePlayerInteraction`,
`CarriageContraption.inControl`, `ScheduleRuntime.returnSchedule`): a click on a lit burner beside a train's controls now
hands it a schedule or takes it back. Burners already counted as conductors; only the click was missing.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (776 glue tests). Three new: the clicks fail without the hook; the side a burner drives and a saved train fail with the sides swapped or burners not counted |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1596 + 1): new, the click's order of decisions |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `test --locked`, `registry --out ../../create --check` | Pass |

In game, headless, single player, a train with a burner beside the controls at each end and nobody aboard:

| Click on the burner | Result |
|---|---|
| A schedule without stops; a blank one; a pickaxe | "does not have any Stops yet"; nothing; nothing |
| A written schedule, two in hand | The train follows it, one is left. In creative it is used up too, as in Create |
| A schedule, a pickaxe or a wrench while the train has one | "Remove current Schedule with an Empty Hand" |
| An empty hand | The schedule is in the hand, at the stop the train was at; handed back, the train goes on from there |
| An empty hand, the schedule from a station | "Auto-Schedule discarded", nothing in hand |
| After driving the train by hand, with a pickaxe | "Schedule resumed" |
| A burner away from the controls; one without a blaze; as a spectator | "Conductor needs to sit in front of a Controls block"; nothing; nothing |

| Check | Result |
|---|---|
| "Skip current Stop" pressed in the schedule's screen, then handed to the burner | The train goes to the second stop first |
| "Schedule resumed" | The train waits its time out and leaves |
| The world left and opened again with the train under way | It keeps running, three more stops watched |
| The train taken apart at a station | The schedule is in the empty hand, the burners are back as they were, one of them fuelled |

Not run: a dedicated server, a train with controls at one end only in game (the glue test has it). Not done: the
conductor's hat on a burner.

## World data saved with everyone in the Nether (branch `fix/world-data`, #981), in game on Dev `814d486`

A train of three carriages (a chest with 10 diamonds and a damaged sword, a barrel with 5 emeralds, a chest with 21 apples,
a villager on a seat) assembled in the overworld after a save, nothing force-loaded; then every player to the Nether.

| Case | Main | This branch |
|---|---|---|
| Dedicated server, two players: `/save-all` and a restart from the Nether | No train, cargo or villager | Train at its station, the villager on it; taken apart, all items |
| Single player: quit in the Nether and open the world again | not run | The same |
| A world main saved from the overworld, opened on this branch | - | The same: read from the overworld's attachment |

The overworld doesn't tick while every player is in the Nether, seen with a temporary DEBUG log; on a dedicated server whose
first players join there, not even once. So the data is read in the save the server starts as a world opens, before any tick.

| Case, dedicated server | Main | This branch |
|---|---|---|
| Session started and ended in the Nether: a station named, two carts coupled, a train with 33 potatoes assembled, restart | All gone | All there |
| A train delivers 7 diamonds to a postbox whose chunk is unloaded; restart, a player joins beside it | The package is gone | In the postbox |
| Two postboxes joined to stations, one with a delivery waiting, a coupling and an assembler's mode; everyone to the Nether, `/save-all`, `kill -9` | not run | All there |
| The same world made by main, opened on this branch (before the read was moved to the opening save) | - | All there |
| `railway.nbt` cut short | - | Left as it is and an error in the log; with the good file back, the train is there |

Not tried: stock counted again after a restart, a full disk, Windows. What 0.2.0 saved into the Nether is not brought back:
nothing says which of the two is newer.

## Packages in blocks a moving structure takes (branch `fix/carried-packages`, #863's third point), in game on Dev `814d486`

A white postbox and a frogport (2 packages in the slots of each), a packager and a re-packager (a held box and 2 queued
each) and two chain conveyors joined by a chain (1 package going round each): 12 packages, set with `/setblock`, the
conveyors standing still. Counted with `create_debug packages`, the ports' slots with `/data`, and the packages and items
on the ground.

| Case | Main | This branch |
|---|---|---|
| Dedicated server: train assembled and disassembled, then driven to the next station; mechanical bearing turned a quarter back | The blocks came back empty, without address; 10 packages on the ground, the rest gone | All 12 in their blocks, none on the ground; addresses kept; the chain kept, turned with the bearing |
| Single player: the same | not run | The same, also on 12 more trips; items found on the ground were kelp from the sea under the rig |
| Both: train and bearing saved while riding, world closed and opened, then put back | not run | All 24 in their blocks |
| Both: the train taken and put back 60 times | not run | 12 packages each time, never one on the ground |
| Server: riding in a world main saved, put back on this branch | - | The ports' 4 packages of each structure are back; what main had dropped already (10 each) still lay there |
| Server: put back onto the same six blocks, full | not run | The landed ones kept their 12, and the other 12 dropped. The 2 that fell from the conveyors died inside the conveyors that landed there |
| Server: bedrock in all six places | not run | 18 entities on the ground right after, the 12 packages and 6 blocks. Empty packages in bedrock die within a second (they suffocate, as in Create); one holding 5 diamonds left the diamonds |
| Server: broken with `/setblock .. air destroy` right after landing | not run | 18 on the ground: 12 packages and 6 blocks |
| Server: `/setblock .. stone` right after landing, then the same blocks again | not run | The new ones are empty |
| Server: `/clone`, 10 packages set with data | The copy holds 10 too | The same |
| Server: `/clone .. replace move` | The copy holds 10, and 7 drop at the source | The same: #863's second point, left |

In the review, on a dedicated server with counted contents: piston, sticky piston, gantry, rope pulley and cart; blocks
taken in the middle of packing, unpacking and a frogport's animation; a turning conveyor with two frogports aimed at it; a
postbox joined to a station with a hopper feeding it; two clients, one with the postbox's screen open. All kept.

It found two faults, both fixed here and run again:

| Case | Before | Now |
|---|---|---|
| A conveyor turning backwards (-16, -64 rpm) is put back, its chain led to one left behind, a package on it | The package was gone with its 9 coal (new on this branch) | It drops; all 24 items there. The same at 16 rpm |
| A conveyor holding a package of 5 diamonds replaced by air or stone, or destroyed | 2 packages, 10 diamonds (on main and in 0.2.0 too) | 1 package, 5 diamonds, 9 of 9 |
| TNT on the six blocks as they land; `/fill .. destroy` and `/setblock` right after | - | 8 of 8 rounds exact; 50 of 50 diamonds each |

So the 10 packages on the ground in main's rows above are 8, two of them twice.

## Standing, walking and jumping on moving structures (branch `fix/ride-contraptions`, #872), in game on Dev `814d486`

On main a structure is a collider of the game's, and the port's own pass set a touching body's vertical speed to 0. A body
that doesn't fall onto the collider again each tick isn't carried by it, so the player never stood on a structure that
moves sideways or turns: hardly ever on the ground (no jump), left behind by all of its way, then off the edge. Going up and down
the player hopped, as the collider trails what the client draws.

Now the structure alone moves the bodies, by the whole of `ContraptionCollider.collideEntities`
(`create_engine::contact::ride`): the client its own player, against the structure as it draws it; the server mobs, items
and the rest. The server moves no player and gives structures no collider. Carts keep the game's collider, as they ride
on an entity of the game's.

Every tick was logged (player, structure as drawn, the server's copy) while real keys were pressed, the same script on both
builds. "Create" is the reference the engine's tests walk: Create's Java maths (b62e837) with vanilla's walking, not a
running Java client. "Drift" is how far the player moves over the structure while standing still.

| Case | Main | This branch | Create |
|---|---|---|---|
| Piston sideways, 16 rpm, standing 1.4 blocks of travel: drift | 1.38, not on the ground | 0.0000 | 0 |
| Same, 128 rpm, 6.5 blocks | 6.25 | 0.0000 | 0 |
| Gantry, 128 rpm, 6.5 blocks | 7.25 (of 7.25), fell off | 0.0000 | 0 |
| Flat bearing, 16 rpm, 4 blocks out, 2.3 s | 0.75, up to 0.35 a tick | 0.0000 | 0 |
| Piston up, 128 rpm: largest change of the step over the structure from one tick to the next | 0.91 | 0.0000 | 0 |
| Elevator up, 32 rpm: same | 0.52 | 0.0000 | 0 |
| Pulley down, 128 rpm, after landing: same | 0.27, hovering, on the ground 3 of 26 ticks | 0.0000 | 0 |
| Cart on powered rails, 0.4 a tick, 17.6 blocks | fell off in the first seconds | 0.00 after landing on it | not worked out |
| Train on a straight, up to 0.8 a tick, 60 blocks | fell off in the first seconds | 0.0000 | 0 |
| Walking 0.35 s with the motion, sideways 128 rpm (1.41 on still ground) | -1.94 | 1.41 | as on still ground |
| Walking 0.35 s against it (-1.40 on still ground) | -3.49 | -1.40 | as on still ground |
| Walking, piston up 128 rpm | 0.43 | 1.41 | as on still ground |
| Jump, sideways 16 rpm: height, landing place | no jump | 1.252, 0.28 behind | 1.252, behind by the structure's way in 10 ticks (0.31) |
| Jump, sideways 128 rpm | no jump from standing | 1.252, 2.5 behind | 1.252, 2.5 behind |
| Jump, piston up 128 rpm: height over the structure | none | 0.25 | 0.25 |
| Reversing, sideways 128 rpm: largest step over the structure | 1.97 | 0.0000 | 0 |
| Reversing from down to up, 128 rpm: same | 1.75 | 0.0000 | 0 |
| Reversing from up to down, 128 rpm | not run alone | thrown 1.8 over it, lands and rides | thrown, as the player keeps the structure's speed |
| Walking across, 0.3 s each way, sideways 128 rpm: how far back along the structure | 6.28 | 0.0000 | 0 |
| Sprinting 0.5 s with the motion, sideways 16 rpm | 1.03 | 2.80 | as on still ground (not run there; 2.80 on an elevator too) |
| Standing as it starts, sideways, up, gantry, flat | left behind at once, up: hopping | 0.0000 | 0 |
| Standing as it stops and turns back into blocks, sideways 16 and 128 | 0.34 and 0.49 along, 0.06 up | 0.34 and up to 0.75 along, 0.06 up | not worked out |
| The camera's turn while standing on a turning bearing | none | none | none |

The jump at 16 rpm is 9 ticks behind instead of 10 because the client's clock repeated a tick in it (logged): the structure
stood still in that tick.
Create's jumps do lose the structure's sideways speed, so landing behind is right. So is standing still when you sneak-walk
on a structure that moves sideways: vanilla's edge check finds no block under you, and Create doesn't change it.

| Also | Result |
|---|---|
| Dedicated server, survival: sideways, up, down and flat at 16 rpm, 13 s each over air; down at 128 rpm, 4 s; a train's 100 blocks | No kick, no "moved wrongly" or "moved too quickly" |
| Pig, villager, item on a piston sideways (32 rpm), up, a pulley down (64) and a flat bearing (8) | Ride along exactly, no damage; items on the fast pulley hop as vanilla only moves a resting item every fourth tick |
| Train into a pig, a zombie and a player | Pig 200 to 188, player 20 to 12 and thrown along (dedicated: 20 to 13). Nothing falls through |
| Riding a train against the wall behind you | Not hit, 100 blocks |
| Dropped 6 blocks onto a moving platform, single player and dedicated | Lands and rides on. An earlier build let the player fall through: the server sends a hurt player its own speed for them. It now keeps that at the structure's |
| Down 10 blocks at 128 rpm, then stopped | Health 20 |
| A chest and a seat on a platform moving sideways at 16 rpm, single player and dedicated | The chest opens from the platform with its 5 diamonds; the player sits, rides along, gets off onto the seat and rides on |
| Merged with #867 (`b5308fe7`) | Sideways at 128 rpm, down at 64, up at 16: no drift, walking as on still ground, jumps 1.252 high and 2.5 behind; reversing 0 down, 0.06 up, sideways the player had jumped off before. Run before the fix for a structure that turned back (below) |

A dedicated server kicks a player it thinks is floating, and no structure is a block to it: without anything it did after
5 s. Create sets the counter back, a mod can't (API_GAPS.md), so a small collider that no client sees goes into the
structure under a player who has stood there for a second. One falling faster than 0.03 a tick gets none.

The table is single player. The dedicated server runs looked at where the player is, kicks and warnings, not at each tick.
Sideways, up and down were run at 16 and 128 rpm, up and down at 16 only on the server and up with #867; the gantry only at 128, the flat bearing at
16, the elevator at 32, the cart at its rail speed, the train while it sped up. An upright bearing was run at 2 rpm: standing
for 48 ticks on the tilting platform the player slid 0.17 up and 0.06 across, and walked 1.41 with and 1.62 against it. That
was not compared with Create.

### After the review of #958

A reviewer lost riders at fast starts and on ramps. "Before" is `a326f77d`; each was logged every tick on both builds.
"Create" is here its own Java (`ContraptionCollider` and `ContinuousOBBCollider` at b62e837, with a vanilla player's
standing) run on the poses the server's train went through. Places are blocks behind the train's leading bogey.

| Case | Before | Now | Create |
|---|---|---|---|
| Standing as a structure sets off, dedicated server, 10 starts each: piston up at 192 and 256 rpm | 4 and 6 fell through | 0, no drift | not run |
| Same, up, down and sideways at 64, 128, 192, 256 and a flat bearing at 32 and 256 rpm | sideways up to 1.5 back at 192 and 256, bearing a tick or more of its turn behind | 0 lost, 0.00 | not run |
| Same, single player, all four at 64, 128, 192, 256 rpm | up 256: 6 of 10 fell through; up 192: 0; sideways 192 and 256: 0.75 and 1 back in 3 of 10 each | 0 lost, 0.00 | not run |
| Train up a ramp of 4 in 20, standing at 2, 4.5, 7 | all three lost | 4.5, 5.6, lost (on a dedicated server 6.8) | 2 to 4.9, 4 to 6.7, 7 lost |
| Train down it, from 2, 4.5, 7 | 2.9, 4.5, 7.0 | 1.8 (against a burner), 4.6, 5.5 | 2.1, 4.1 to 4.3, 5.5 |
| Train up 2 in 20, from 2, 4.5, 7 | 5.5, lost, lost | 4.3, 6.1, 7.3 | 3.5, 4.7 to 5.8, 6.9 |
| Train that speeds up and slows down, on the level: largest change of the rider's step from one tick to the next | 0.5 to 1.7 | 0.08 to 0.31 | the server's train: 0.05 to 0.11 |
| A standing driver, W held, 170 blocks and a curve at 1.05 blocks a tick, then back with S: largest change of step, drift | 1.6 to 2.6 (S: 0.6 to 3.3), 0.00 | 0.27 to 0.42, 0.00 (S: 0.03) | the server's train in the curve: 0.28 to 0.39 |
| Riding a train at more than 0.66 blocks a tick on a dedicated server, where the footing trailed out of reach | kicked for floating in 1 of 3 trips over the ramp and the curve (with the other fixes in), not in 2 of a driver | no kick in 6 trips and 6 of a driver with the way back | never: it sets the count back |

| Also, on a dedicated server with a survival client | Result |
|---|---|
| A driver, 6 turns in single player and 6 on the server | Never lost; nor on the build before (5 turns): the loss in 4 of 16 turns seen while #947 was reviewed was not reproduced |
| Piston up 64 blocks at 256 rpm (130 ticks), twice | No drift, no kick, no "moved wrongly" |
| Sideways, up, down at 128 rpm, flat bearing at 32, upright at 2, gantry at 128 and 256: standing, a jump, walking, turned round | No drift; jumps 1.25 high (0.25 going up, 3.0 going down), behind by the structure's way; going up and turned round the player is thrown 1.8 over it and lands; walking 1.3 in 0.3 s |
| Stepping on from the ground beside a piston going sideways at 32 rpm | Stands and rides at once |
| Rope pulley at 32 rpm turned round or stopped 0.5 to 1.4 s after it set off, 30 times | Nobody fell, no drift |
| Seats on a piston sideways and up and on a gantry at 16 rpm | Sits, rides along, gets off onto the seat and rides on |
| A belt on a platform at 64 rpm | Stands, jumps and walks as on any block |
| Pig, villager and item dropped beside a player with a footing, sideways and up | All ride along; arrows fly through the structure, as Create's `canCollideWith` refuses projectiles |
| Pig, villager, item and player on a piston up and sideways and a pulley down, starting at 256 rpm, single player too | All stay on; with mobs on the same platform going sideways they and the player push each other up to 0.09 a tick |
| Elevator at 32 rpm, 30 blocks up and down, single player too: its chest opened on the way up, contraption controls clicked on the way | No drift; the chest opens with its diamonds; the landing doors open on arrival and the player walks out. Choosing another floor with the controls: not tried, as the harness can't scroll |
| Blocks placed against a wall beside the platform while standing on it with a footing | Placed; an arrow shot through the footing's place flies on |

A client still draws a train a little ahead of where Create's would: it runs on along the two ticks of motion in each message
and closes what a message corrects over three ticks, where Create's client follows its own track graph three ticks behind.
A rider of a horse on a structure, or of a boat on a train, is kicked by a dedicated server (API_GAPS.md). Boats fell
through structures here; see "Boats and mounts on moving structures".

Not tried: two real players at once, high ping, a train faster than 1.1 blocks a tick, a running Java client.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (773 glue tests and 2 doc tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1614 + 1). Taken out one at a time, each fix after the review fails at least one test: the start seen late, the order in `contact::carry`, the two steps and the correction of a train's motion, its updates while the speed changes, and the footing's reach sideways. Main's vertical speed rule fails 3 of the contact tests, not carrying by the point of contact 4, leaving out the structure's vertical speed 1, a footing for a falling player 1 |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (69) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked --release` | Pass (173 + 1). `./run.sh fuzz check` against a Java server: not run |

## Directional blocks face as Create places them, and held keys drive a train (branch `fix/placement-facing`), in game on Dev `814d486`

#852: `create_engine::place::facing` had no case for mechanical pistons, extension poles, gantry shafts, controls and
the creative crate, and nothing placed a packager, so they kept their default facing. Every Create block with a facing
or an axis was then held against its `getStateForPlacement` at `b62e837`; also corrected: fans on chutes, harvesters
and ploughs on the side of another, chassis and palette pillars on their own kind, gantry carriages, schematic tables,
smart pipes, observers, threshold switches, steam engines and a large water wheel in front of another. The test
`every_directional_block_is_placed_by_a_known_rule` fails for a directional block without a rule.

#853: the port cancelled the press of a movement key at the controls, so the game never held the key until it repeated.
The press now goes through, and what it would move is taken out of the movement input instead. Found on the way: with
the train running tail first, left and right were swapped at a junction.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (751 glue tests). Without the input taken out, its test fails |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1585 + 1). With the new facings, the packager's inventory, the neighbours or the steering taken out, one to two fail each |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass |

In game, headless. Expected states were written by reading Create's Java, apart from the port's code; Create itself was not run. Each block was placed
on a floor from four sides and steeply from above, on three walls and under ceilings, and sneaking for five of these.

| Check | Main `18777dea` | Here |
|---|---|---|
| Both pistons, pole, gantry shaft, packager, repackager, controls, creative crate (16 placements each) | 25 of 128 right | 128 of 128 |
| Speedometer, stressometer (as #914 describes) | 32 of 32 right | 32 of 32 |
| About 70 blocks, 1243 placements, before the last rebase | Not run | Right, after blocks placed wrongly by the script were tried again |
| 64 cases beside shafts, chutes, inventories, gantries and the like; casings put on shafts; 16 deployer placements | Not run | 63. A gantry shaft added to a powered line was unpowered a few ticks later (#913); with #950 under this branch it stays powered (review) |
| Ten of these blocks saved as a schematic and printed, straight and turned a quarter | Not run | As saved; turned, they match `rotate` |
| A packager against a portable storage interface | Not run | Refused with Create's message, nothing used |
| `W` held at the controls, no repeats | Stands still | Drives |
| A train with plain held keys: `W`, `S`, the other key to brake, `D` and `A` at a junction, Space into a station, Shift to get off, then walking | Not run | Each does what Create's code says. Space does nothing on a standing train that faces away from the station, as `CarriageContraptionEntity.control` only looks ahead |
| A linked controller in use, `W` `A` `S` `D` Space Shift held | Not run | The player stays put, and walks after putting it away |

The floor, wall and ceiling placements of twelve blocks (132, not sneaking), the 64 cases, the drive and the linked
controller gave the same on a dedicated server with one joined client. On the final code (rebased onto
`18fe8076`) the blocks of #852 (88 of 88, not sneaking) and the drive, Space included, were run again in single player.

Twice in about fifteen approaches with Space, in single player with the machine overloaded, the train ran past the station
and its route was gone. It looked like the keys timing out while the server caught up, as `ControlsServerHandler.TIMEOUT`
lets them, but that wasn't proven, and main wasn't tried with Space repeating, so whether it is new isn't known. It did not happen in three approaches on the server.

Not run: a second player watching, a real keyboard, sliding doors placed beside a signal, trains with more than one
carriage, schematics of the other blocks. The glue that hands the packager and the gantry shaft their surroundings has no
unit test.

## Gantry power, piston clicks, placards, packages and basins (#913, #903, #915), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837` (`GantryShaftBlock.neighborChanged` and `shouldBePowered`, `MechanicalPistonBlock.useItemOn`,
`PlacardBlock.useItemOn`, `BeltBlock.useItemOn`'s package branch, `MechanicalPressBlock.canSurvive`,
`MechanicalMixerBlock.canSurvive`).

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, 634 glue tests: 4 new (a gantry line powered through `tick_inputs`, a piston's empty-hand and slime-ball clicks, a placard holding a package filter, a package on a belt, a press or mixer over a basin), each fails when its fix is undone |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass, 1514 + 1 tests: 3 new (the gantry line's power, the piston's click table, a press or mixer over a basin) |
| `tools/create-data/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests) |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build` | Pass (`made for`) |

Single player, headless (`hz814.sh` with this branch's `create/`), as a player with real clicks, read back with
`sunrise-ctl block`:

| Check | Result |
|---|---|
| A gauge lines up with its shaft, as it did before this branch (#914 was no bug): a speedometer on the top of a vertical shaft, looking down from the side (yaw 161.6°) | `create:speedometer[axis=y,axis_along_first=false,facing=south]`, as `GaugeBlock`: the shaft runs on through it, it faces the player |
| A speedometer on the east end of an x shaft, looking west | `[axis_along_first=true,facing=south]` |
| A speedometer on the south end of a z shaft, looking north | `[axis_along_first=false,facing=east]` |
| A stressometer on a plain stone block, looking down with the player facing north | `[axis_along_first=true,facing=up]` |
| A speedometer on the top of an x shaft (no shaft through that face), and on the north face of a vertical shaft | `[axis_along_first=true,facing=up]` and `[axis_along_first=true,facing=north]`, the clicked face |
| Six gantry shafts along x (start, four middles, end), a creative motor at one end and a carriage with a stone on a middle shaft | The motor turns the line; the carriage takes the stone out of the world and carries it |
| A redstone block beside the far end shaft | All six shafts read `powered=true` (before: only the shaft beside it) and the carriage puts its stone back at x 110 rather than running on to x 115 |
| A second signal on a middle shaft, then the end one taken away, then that one too | The line stays `powered=true` while the middle shaft has a signal, and all six let go only when none has |

Dedicated server with a survival client (`hz814.sh`, the staged build as the server's engine):

| Check | Result |
|---|---|
| A slime ball on the front of a retracted piston, in survival | `create:sticky_mechanical_piston`, one ball used (`slime_ball: -1`, 3 → 2) |
| The same click while sneaking | No change, no ball used |
| A slime ball on any face but the piston's front | No change (a plain piston stays) |
| An empty-hand click on a retracted piston turned by a creative motor at 16 rpm | `state=moving`, then `extended`; the pole behind and the stone in front leave the world with the structure |
| A mechanical press placed on stone, then on a basin | Placed at `create:mechanical_press[facing=south]`; over the basin it is refused and the block above stays air (the same for a mixer) |

In review, by real clicks in single player and on a dedicated server: a list filter and a package filter on a placard each
let their own item through and use nothing up. On a belt made with the connector, a package from a survival hand goes onto
the belt, rides it and ends as a package, and one refused by a busy segment stands on the belt as a package; none was lost
or doubled. A deployer could not put a package on a belt, because its fake player was not found: fixed, seen to work in
game, and in the package test.

Not tried in game: the slime's sound (the headless client has no sound device), a gantry line across an unloaded chunk,
and a press put over a basin by a schematic or contraption. Smaller finds: #957.

## Issue #930: a broken coupled cart frees its neighbour (branch `fix-minecart-coupling-death`), in game on Dev `814d486`

`CapabilityMinecartController.onEntityDeath` and `handleKilledMinecart`: a cart that is removed, and not merely
unloaded, lets go of its couplings from both ends; each ordinary coupling drops one coupling item halfway between the
two carts, a contraption's coupling drops none (`killed` in `create/src/engine/src/coupling.rs`, called from
`create/src/glue/trains/carts.rs`). The API's `entity_leave_level` names no reason, so the cart's chunk is read: still
loaded means it was removed, a gone chunk an unload, and `server_stopping` marks the carts a stopping server takes
with it (`API_GAPS.md`). The cart a coupling held still while its partner was missing now keeps the motion it had
(`MinecartController.StallData`) and gets it back when the coupling goes, instead of staying frozen.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass: 633 glue tests, 5 new (a cart broken between two drops one item each at both midpoints and the same removal heard again drops nothing; two carts broken in one tick drop one; an unloaded cart and a server stopping keep the coupling; a stalled cart resumes its motion when the coupling goes; a contraption's coupling goes without an item). The four kills and the stall resume fail with the call removed (tried) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass: 1511 + 1. One extended (a chain's end and both ends cut, one item per link, the item's midpoint) |
| `tools/create-data/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests, 3674 data overlays, 726 item definitions and 450 visual assets) |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build`, `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |

Single player (creative and survival) and a dedicated server joined by a client in survival, driven with
`sunrise-ctl` (`HZ_ID=cart930`), the carts coupled by right-clicking each with `create:minecart_coupling` and read back
with `/create_debug carts list`, `/data get entity … Pos`/`Motion`, `entities` and, on the server, its console:

| Check | Result |
|---|---|
| Before the fix, an old build (`origin/main` in the same worktree), two carts coupled, one broken | The survivor's `Motion` stayed `[0,0,0]`, the coupling still listed, no item; a `Motion` written into it moved it 0.15 blocks and the coupling's stall stopped it, then it stood at `-1.663119` for 40 ticks |
| Two carts coupled, one broken by a creative left click, both from a stand-off | Coupling gone, one `create:minecart_coupling` item at x `-0.531`, the midpoint of the two, the survivor left |
| The same in survival, punched 12 times | Cart gone, coupling gone, one coupling item dropped at the midpoint (`events`: `create:minecart_coupling` +1 as the player stood on it) |
| `/kill` of the middle cart of three | Coupling gone, one item each at the two midpoints (`-3.22` and `0.16`), the two outer carts left |
| Both carts of a pair killed in one tick (`/kill @e[type=minecraft:minecart]`) | One coupling item at the midpoint, the coupling gone |
| A TNT charge beside the pair | Both carts gone, one coupling item at the midpoint, no second |
| Chunk unload (player teleported 400 blocks away; the rail read `loaded: false` and `@e` found no carts), then back | The coupling listed on both sides before and after; no item; after the reload `/kill` of one dropped one item at the midpoint |
| Save, quit and reopen, the coupling kept | The coupling listed and both carts at their places; `/kill` of one dropped one item at the midpoint and freed the other |
| Dedicated server: `/kill` of a coupled cart | One item at the midpoint, coupling gone, the survivor left |
| Dedicated server stopped (`stop`) and started again with the world kept | The coupling still listed and no item; both carts back on rejoin; `/kill` then dropped one item at the midpoint |
| `create_debug carts list` and the logs | No coupling left behind or duplicated in any run; no Create error, panic or crash report in either log |

In review, on a dedicated server: eight pairs across chunk borders kept their coupling through unloads, long jumps and a
train rolling to the loaded edge; portals and `/execute in` drop one coupling and free the other cart, as Create's source
does. A player who logged out riding a coupled cart came back to it uncoupled: `player_logged_out` now marks the cart, and
the coupling stays. The carts could not be coupled while another dimension had loaded chunks, since the other level's tick
forgot the first cart clicked: a level now only looks at its own players' carts.

Not tried in game: a cart in the void or in lava. Two carts under one contraption can't be assembled yet (#954); in the
glue test, breaking one puts the structure on the other back into the world, as `removeConnection` does.

With those fixes, in game: on a dedicated server a rider logged out and back in three times, and in single player quit to
the title and came back, seated again with the coupling kept and no item dropped. Five pairs out of five coupled by real
clicks with the Nether's chunks loaded and a pair waiting in the overworld, each using one item. Putting the coupling away
between the two clicks starts the choice over. Breaking one of a pair by hand dropped one coupling, and seven pairs came
back after a server restart.

A world already saved with one cart of a coupling dead keeps that dangling coupling and its survivor stalled, as
Create does: from the save alone a missing partner may be dead or unloaded, so the port cannot tell, and it does not
guess (the same still holds for any removal it is not told of). Breaking the survivor then drops one coupling item
again, at its own place (the dead partner's last place is unknown), which is how the world was cleaned up after the
reproduction.

## Using moving structures, and breaking them (branch `t3/fix-contraption-interaction-cleanup`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837` (#868, #870):

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `ContraptionInteractionPacket.handle`: any contraption in reach | The server's reach check did not know where an elevator's car is, so it refused every click on one, since `eca21348` | `lifts::take_lift` answers for elevators |
| `AbstractContraptionEntity.remove`: the structure goes with its entity | The client dropped a structure only when its anchor was drawn without one, which a broken anchor never is; since `eca21348` every click meeting it was cancelled | `draw::forget_gone` each tick, and `draw::pick` skips one whose anchor holds nothing |
| `MountedStorageManager.handlePlayerStorageInteraction` on a minecart contraption | The cart's block numbers were looked up in the wrong table, so a chest did not open, since `dc37a08f` | `mounted_menu::read` uses the cart's own |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (738 + 2) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1551 + 1) |
| `tools/create-data/` | `cargo +1.99.1 test --locked` | Pass (69) |

Each of the three new tests fails with its fix taken out.

In game, headless. "Both" is single player and a dedicated server with a joined survival client.

| Check | Result |
|---|---|
| Elevator: a floor picked on the car at the bottom, middle and top floor, while moving, changed on the way, and from its seat | The car goes there; both |
| Elevator: sit, ride, stand up; open and fill the chest, reload (server: restart) | Works, items kept; both. The chest opened while moving: server |
| Anchor removed by command: bearing, windmill, clock, piston, gantry, rope pulley, elevator | Blocks can be placed where the structure was; both |
| Anchor blown up with TNT (gone before the spot was cleared): all seven | The same; server |
| Anchor dug: bearing, windmill, clock, piston, gantry, elevator; a gantry's first shaft removed under way | The same; single player. Bearing, elevator and rope pulley on the server |
| Anchor removed while the player is 900 blocks away; a rope pulley's load landing out of sight | The same; server |
| A new bearing in the same spot | Its seat works, and nothing is left when it is broken; server |
| Seats on a moving piston, gantry, clock, rope pulley and windmill, on a standing train and cart | Sit and ride; single player |
| Chests on a standing train and cart; a trapped chest and a barrel on a cart; the cart's chest filled and opened again | Open, items kept; single player |
| A chest and a barrel on a cart at full speed, clicked from the cart's seat | Open and take items; server. Some clicks missed |

## When contraptions assemble and move (#663, #665, branch `fix/assembly-timing`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`. In Java the contraption entity's actors run first, then each
anchor's block entity ticks in ticker order: its speed change arrives inside `super.tick()`, then it answers
`assembleNextTick`, then it moves.

| Upstream | Before | Now |
|---|---|---|
| `KineticBlockEntity.tick`, then `assembleNextTick`, in `LinearActuatorBlockEntity.tick` | A piston or rope pulley heard of its speed from the solve after the walk, so it assembled a tick late | It hears of it through `flush_kinetic_callbacks` at its base tick, and assembles in its motor's first tick when the motor ticks first |
| `LinearActuatorBlockEntity.tick`, `ClockworkBearingBlockEntity.tick`: a flagged tick returns before the movement | They moved in the contraptions' level tick, before the walk, so one told of its speed that tick had already moved | All move at their own turn. On a tick with the flag set a piston, a pulley and a clock's hands stand |
| `LinearActuatorBlockEntity.onSpeedChanged`: turned round or stopped, the offset becomes `Math.round(offset * 16) / 16`, an integer division | Kept its fraction | Drops to the whole block below, unless stalled |
| `LinearActuatorBlockEntity.onSpeedChanged`, `MechanicalBearingBlockEntity.onSpeedChanged`: `Contraption.stop` when the speed changes sign | Not ported. With the actors ticking on a structure that waits for its speed to change, a stopped drill went on mining | Every actor stops: a breaker drops its block and the cracks, the stall ends |
| A floor call is saved with its column (`ColumnTarget`) | A call didn't mark the pulley's chunk, and any chunk unloading while the world loaded dropped a call just read | The call marks the pulley's chunk, and a call just read waits for its pulley |
| `LinearActuatorBlockEntity.write` at the save | `Offset` and the sequenced limit were up to 10 ticks old, the gearshift's own progress wasn't: the structure ended a block short | Both are written as they are at the save |
| `MechanicalBearingBlockEntity.tick` doesn't return after `assemble` | The angle stood on the assembling tick | It takes its first step there (4.8° at 16 rpm) |
| `CartAssemblerBlockEntity.tick` | Ran with the carts' level tick, before the walk | Runs at the assembler's turn; the contraption is solid and sent to clients in the same tick |
| `ElevatorPulleyBlockEntity.clicked` | A click on a running elevator waited for the next tick | It comes apart inside the click; a click on a still one assembles it at its turn |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `check --locked`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (743). Four came with the timing: the anchors with the motor ticking first and last, a speed change in mid-move, the elevator's click, the cart assembler's turn. Put on main (`3c737af1`) with the small test hooks they need, those four fail and the other 689 of then pass. On this branch, taking out only the bearing's first step, only the clock's hold or only the drop to a whole block fails the assertion for it. Four came with the fixes after the review (stopped drills, a stalled structure turned round, the saved offsets, the saved call): taking out the stop, the call's mark or a pulley's numbers at the save fails its own |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1558 + 1). The new ones use this branch's API, so they can't be built on main. Taking out the wait for the pulley fails the test for it |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo-sunrise-mod-814d486 check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (69) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --release --locked`, on main and on this branch | Pass (173 + 1 on both). `./run.sh fuzz` was not run: there is no JDK 21 or Create build here. Its driver skips contraption anchors and cart assemblers, so it says nothing about this timing |

In game, headless, on a dedicated server with a joined client, stepped under `/tick freeze`. Each structure is stone or
planks with a chest of 3 diamonds and 2 iron ingots; gearshifts turn the machines round. The motors were placed after
their anchors, so they tick after them.

| Case | Result |
|---|---|
| Motors placed at 411 | At 412 the speeds arrive; at 413 the piston, pulley, bearing and clock assemble: offsets 0, clock hands 0, bearing 4.8° |
| A bearing placed on a motor already running | Assembles and reads 4.8° in its first tick (815) |
| Turned round at 465, piston and pulley 1.6 blocks out | At 466 both stand at 1.0, the hands stand, the bearing turns the other way (249.2°); at 467 they move on |
| Saved in mid-move, server restarted | Piston, pulley, bearing and clock go on assembled, with no set-down. Offsets were then saved every 10 ticks; now as they are at the save |
| Motors removed in mid-move | All four set down on whole blocks, with their items |
| Elevator clicked while travelling, frozen at 2417 | The cabin is back in the world at 2417, between floors, with its items. Turned round and reloaded in mid-travel it arrives whole |
| Minecart over a powered assembler, then an unpowered one, with a restart between | Assembled, carried and set down with its items. The contraption starts turning on the tick after it assembles, as an entity added by a block entity's tick does (`CartAssemblerBlockEntity.java:163`); main turned it one step sooner |
| A survival player on a descending, then rising pulley platform | Carried both ways |

The first build showed a pulley loaded in mid-move one tick behind to clients; fixed, and read again after a second
restart (piston and pulley both 1.4375).

After the review: the branch without its fixes against the branch with them, in single player, and the fixed one again on
a dedicated server with a joined client (a reload is a server restart there).

| Case | Without | With | Server |
|---|---|---|---|
| "Never place" piston and pulley, a drill on iron, motors removed while stalled | Both blocks mined, between 167 and 208 ticks later | Both there after 291 ticks | Both there after 352 |
| Elevator called by a player's button right before quitting, pulley and contact in different chunks | Stays at the old floor, 2 of 2 | Arrives at the called one, 3 of 3; also once with both in one chunk | 2 of 2, read in mid-travel right after the start |
| Eight pistons and two pulleys turned 3 blocks by sequenced gearshifts, reloaded in mid-move | All ten end at 2 blocks in 4 of 6 reloads | At 3 in 7 of 7, but two pistons that stood retracted | At 3 in 3 of 3, read in mid-move right after the start |
| A deployer on the still elevator pulley, on a floor's button, on the assembled pulley | Not run | Assembles; is called and arrives; comes apart with its chest | The same |
| A plain piston, pulley, gantry and cart, once each | Not run | Piston, gantry and cart set their block down; the pulley was still on its way when last read | All four set it down |

A second review found two things worse than on main, both fixed since:

- A piston or pulley saved between a speed change and its next turn never answered after the load (0 of 10 one tick after
  the trigger, main 10 of 10): `assembleNextTick` is now saved with the block entity, which Create doesn't do. In single
  player, saved 1, 1, 20 and 51 ticks after the trigger and twice right at it, 59 of 60 machines ended at 3 blocks (the
  last most likely had a gearshift that hadn't heard its redstone yet, as happens on main); on a dedicated server, 1, 3
  and 20 ticks after it, 30 of 30.
- A player on a rope pulley fell when it was turned round within its first block. It goes back to a whole offset at once,
  and a tick later its blocks were put into the player, who was looked for on its new place alone; now also on the one it
  had a tick before. In single player 0 of 30 reversals threw them, between 0.56 and 1.75 blocks out, and 0 of 10 stops.
  On a dedicated server 0 of 30, between 0.38 and 2 blocks out.

Also seen on this branch and on main: a chest riding a cart isn't drawn (a fresh cart on each build; its items are kept); a running clock's hands aren't saved as
they turn (on main by its code), so after a restart they start from an older angle; a player standing on planks pushed
sideways by a piston isn't carried along (x stayed 2.5 on both while it extended; turned round, it ended at 2.44 here and
1.3 on main).

Not tried: Java Create beside it; a windmill or sticky piston; stopping on overstress; several carts or coupled ones; a
gantry stopped while stalled or reloaded in mid-move; a floor picked at the car's controls before a reload (the car
ignores clicks on main, #868; a pick calls through the same function as a contact). Not ported: a gantry's `Contraption.stop`; the elevator still moves
before the walk.

## The symmetry wand keeps the block you place (branch `fix/symmetry-wand-keeps-block`, #911), in game on Dev `814d486`

The game tells of a placement before it writes the block, and drops the placement if a listener writes to the level. The
mirror images were written right there. They now wait for the level's tick, and are only made if the placed block stands.
What a mirror image costs is now `BlockHelper.findAndRemoveInInventory`'s: the selected slot first, two slabs for a double
slab, one item for each candle, egg, pickle or vine side. It is paid for what the image becomes beside its neighbours, so one
that can't stand there costs nothing and leaves what is there.

Oak stairs placed by hand three blocks beside and one before the mirror, mode chosen in the wand's screen (closed by its
check mark and by Escape), 20 in hand:

| Mode | Blocks | Left in survival | Left in creative |
|---|---|---|---|
| Main `18777dea`, plane | the mirror image only (creative) | | |
| Plane, along Z and along X | 2 | 18 | 20 |
| Two planes, straight and diagonal | 4 | 16 | 20 |
| Three planes | 8 | 12 | 20 |

Each stair was turned as its mirror image should be. That is single player on main `18777dea` with
this fix; on `df4afbf4` all five gave the same counts on a dedicated server with a joined client.

| Also, single player, survival unless said | Result |
|---|---|
| Three stairs, three planes | 3 blocks, none left |
| The last stair | It is placed, no mirror image |
| The last stair in hand, 5 more in another slot | Both placed, 4 left there |
| Stone in the mirror image's place | The stone stays, one stair used |
| Standing in the mirror image's place | No mirror image there, not paid for |
| A slab, then a second one onto it | 2 slabs and 2 used; then the placed one is double, its image stays single (not replaceable, as in Create), 1 used |
| Breaking one of eight | All eight gone; 8 stairs dropped at the broken one. In creative no drops |
| The wand turned off | One block |

In review, on a dedicated server in survival: a door mirrored onto short grass used two doors and removed the grass, a torch
mirrored onto water used two torches and removed the source. Neither costs anything now, and the grass and the water stay
(glue test; not run again in game). A candle, a sponge by water, a press put onto a basin, a frozen server and a working
deployer beside the player did as in Create.

Not tried in game: eggs, pickles and vines (engine test), two players. Two crossing wands give three blocks where Create
gives four (#940).

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (733 glue tests, on main `df4afbf4`. New: a placed block stays and its mirror image is paid for after it; it fails when the images are written at once) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1545 + 1. New: what a mirrored block costs) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (69) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked`, `--release` | Pass (173 + 1). `./run.sh fuzz check` against a Java server: not run |

## Screens that send what was typed when they close (branch `fix/screen-settings-on-close`, #905), in game on Dev `814d486`

On this build the game tells of a closing game menu after the menu is gone: a logged `ScreenClosingEvent` of a frogport's
screen read `id=inventory`, no mod screen, no menu. Every game menu that sends on close checked for its own menu there, so
nothing was sent. The port now remembers the menu of the last drawn frame (`create/src/glue/closing.rs`) and gives it to
every subsystem. Screens that are mod screens were still named and never lost anything.

| Screen | Kind | Main `18777dea` | This branch |
|---|---|---|---|
| Frogport: address, "only send" (`PackagePortScreen.removed`) | Game menu | Address lost, by check mark and by Escape (in game) | Kept by check mark, Escape, and Enter then Escape; "only send" on and off; shown again when reopened |
| Postbox: address | Game menu | Lost (from #905) | Kept, the same three ways |
| Train schedule closed with Escape | Game menu | Lost (from the code; the new test fails there) | The new stop is on the item and shown when reopened |
| Stock keeper: address | Game menu | Kept after Escape and `E`, which send before the screen closes (from the code); lost only where the closing event is all there is, which nobody found in game | Kept after Escape (`PreviousAddress`), shown when reopened. Folded categories: unit test only |
| List filter, package filter | Menu, sends each change at once | Not tried | Deny list and address kept after Escape |
| Redstone requester, factory gauge, threshold switch, station | Mod screen | Not tried | Address, address, threshold and name kept after Escape |

Not tried in game: the attribute filter's, display link's, clipboard's, sequenced gearshift's, worldshaper's and stock
keeper categories' screens (mod screens, or sending each change at once).

A package ordered to an address, with a packager, stock link, stock ticker and its villager, two chain conveyors at 16 rpm
and a frogport at each end, all set by hand through the screens:

| Check | Single player | Dedicated server, joined client |
|---|---|---|
| Ordered to `base`: in the barrel under the frogport named `base` | Yes | Yes |
| After quitting and opening the world again; after a server restart and a rejoin | Addresses kept, the next order arrives | The same |
| `base` set to "only send" | The package goes round, not caught | Setting kept; not tried with a package |
| Set back to receive | The package going round is caught | Setting kept, the next order arrives |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (736 glue tests, on main `df4afbf4`. New: the frogport's, schedule's and stock keeper's screens send when they close, and a closed menu is not remembered for the next screen. The first three fail without the fix) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1544 + 1) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (69) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked`, `--release` | Pass (173 + 1). `./run.sh fuzz check` against a Java server: not run |

Most of the single player checks ran on main `18777dea` with this fix and #911's. On `df4afbf4` the server run was repeated: frogport
address and "only send", an order arriving, and the schedule.

## Addon API: fluid pipes, the pump and the valve for `acts_as` (branch `addon-api-fluids`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes six more Create blocks: `create:fluid_pipe`, `encased_fluid_pipe`,
`glass_fluid_pipe`, `smart_fluid_pipe`, `mechanical_pump` and `fluid_valve` (another mod's block as a subclass of
`FluidPipeBlock`, `EncasedPipeBlock`, `GlassFluidPipeBlock`, `SmartFluidPipeBlock`, `PumpBlock`, `FluidValveBlock`).
The pipe rules ask what a block is (`instanceof`, in the engine as the alias's Create block), so connections, flows,
pressure, open ends, filters, valves and pumps take the alias with no change. Where Create asks for its own block,
checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `EncasingRegistry.addVariant(AllBlocks.FLUID_PIPE, …)`: copper casing encases Create's pipe only (`EncasableBlock.tryEncase` looks the block up exactly) | Create's pipe only: on another mod's pipe the click goes on (`PASS`) and places the casing as a block. Before: any block reading as the pipe was encased into `create:encased_fluid_pipe`, on the server and in the client's prediction |
| `AxisPipeBlock.useItemOn` (`GlassFluidPipeBlock` inherits it): copper casing on any glass pipe writes `AllBlocks.ENCASED_FLUID_PIPE`, with no sound | The same for another mod's glass pipe. Before: encasing any glass pipe, Create's included, played `block.copper.place`, which only `EncasableBlock.tryEncase` (the straight pipe) plays |
| `PumpBlock.getRotatedBlockState`: the wrench turns a pump around, whichever face is clicked | The same for another mod's pump, its block and own properties kept. Before: an alias pump turned about the clicked face, as a plain `DirectionalKineticBlock` |
| `FluidPipeBlock.onWrenched` → `AllBlocks.GLASS_FLUID_PIPE`; `GlassFluidPipeBlock.onWrenched` → `AllBlocks.FLUID_PIPE`; `EncasedPipeBlock.onWrenched` → `AllBlocks.FLUID_PIPE` | The same: Create's blocks are written over the alias, as for any other alias Create replaces |
| `FluidPipeBlock.updateShape`'s rim, `AllBlocks.ENCASED_FLUID_PIPE.has` | Unchanged: an alias encased pipe reads as the encased pipe in the engine, which gives Create's own result here |
| `GlassFluidPipeBlock`/`EncasedPipeBlock.getCloneItemStack` → `AllBlocks.FLUID_PIPE` | Another mod's block picks its own item, as an aliased horizontal gearbox does since #818 (Create's own glass and encased pipes' pick isn't ported: an older gap) |
| A block entity of another type, or none | The block works (it connects, and fluids flow through it), and the game warns once. What Create would draw from the block entity (flows, rims, the filter, the cog and the pointer) isn't drawn from another mod's block entity: before, rims and flows were read from whatever block entity was there, and a filter could be shown from another type's data |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `5f815daf` (749 glue tests, 745 on main. New: copper casing encases Create's pipe and any glass pipe but not another mod's straight pipe, with the sound only on Create's straight pipe; the wrench turns a pump, Create's and another mod's, around from every face; a pipe's filter is shown only from the block entity type given to `acts_as`; the six blocks read as Create's and stay themselves when Create writes them; `acts_as` refuses the fluid tank (`Unsupported`) and the six blocks before Create's are registered (`NoCreate`)) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1577 + 1; the engine is unchanged) |
| `create/` | `cargo +1.99.1 clippy -p create-engine --all-targets --locked -- -D warnings` | Pass |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

Each fix's test fails with the fix reverted alone: `SUPPORTED` without the six blocks, the casing check, the sound,
the pump's reversal and the block entity guard. The mapping test of the six blocks' states passes on the old code
too: it covers the table above.

In game, a probe mod (`fluids`) with seven blocks, each with an `oxidation` property of its own and drawn as glass (the
encased pipe as a copper block) so what Create draws inside shows: `copper_pipe`, `copper_encased_pipe`,
`copper_glass_pipe`, `copper_smart_pipe`, `copper_pump`, `copper_valve` acting as Create's, of a block entity type that
lists them, and `loose_pipe` acting as the pipe with no block entity. The rig: two lines along x, the probe's and
Create's, each from a roofed pool through an open pipe end, a pump at 64 rpm, an open valve, a smart pipe, a glass
pipe, an encased pipe and a pipe into Create's fluid tank; a row of blocks to click; bearings carrying a smart pipe and
a pump.

| Tried | Probe's blocks | Create's |
|---|---|---|
| `acts_as` for the seven; for `create:fluid_tank` | `Ok`; `Unsupported` | |
| The line filling its tank | 6064 mB at t=300; every block entity's data the same as Create's line apart from `id` | 6064 mB |
| Drawn | Rims, the flow in the glass pipe, the pump's cog, the valve's pointer, the smart pipe's filter item | The same |
| Smart pipe filter: lava bucket, then water bucket | Lava: the tank stays empty; water: it fills | The same |
| Wrench on the straight pipe | `create:glass_fluid_pipe[axis=x]` | |
| Wrench on the encased pipe | `create:fluid_pipe` | |
| Wrench on the pump facing north | Facing south, still `apiprobe:copper_pump`, `oxidation` kept | Facing south |
| Copper casing on the straight pipe | Unchanged, a copper casing placed on top of it | `create:encased_fluid_pipe` |
| Copper casing on the glass pipe | `create:encased_fluid_pipe[east,west]` | |
| `loose_pipe` beside a pipe | Connects; the warning logged once | |
| A bearing turning the smart pipe (water filter) and the pump half a turn and putting them back | Put back turned, `apiprobe:copper_smart_pipe` and `copper_pump` with `oxidation`, the filter and the block entity type kept | The same |
| The line's last pipe broken while fluid flows, then put back | The flow stops, then goes on (4895 mB, 10 s later) | 4991 mB |

| Run | Result |
|---|---|
| Single player (`cargo sunrise-mod run --with` this branch, on main `d26f39ca`, headless) | Every row above (`run-FL1`, `run-FL3`) |
| Reopened, nothing rebuilt | The blocks, filters and flows as left; the tanks went on to 8000 mB; drawn the same (`run-FL2`) |
| Dedicated server (`native-build --server-output`, `sunrise-server`, offline, port 25581), the probe run on the server, with a separate client joined | Every row above but the contraption, the clicks made by the client (its prediction the same as the server's result); the lava filters kept both tanks empty, the water filters filled them (`run-FL4`) |
| Server restarted, nothing rebuilt, the client joined again | Tanks at 8000 mB and the water filters kept (`SmartPipe` in both smart pipes' data, the probe's block entity `apiprobe:fluids`); both tanks replaced by new ones refilled to 6256 mB in 10 s; drawn the same (`run-FL5`) |
| Rebased onto main `5f815daf` (#837 and #934; the wrench's bogey sizes from #934 kept beside the pump), single player again | Every block entity's data at t=300 the same as the first run's, line for line; the tanks at 6064 mB; the `loose_pipe` warning once (`run-FL6`) |
| Rebased onto main `f3377e16` (#987), after 0.2.1; conflicts in `VALIDATION.md`, `create/src/glue/items/wrench.rs` and `create/src/glue/trains/test_server.rs` resolved keeping both sides (main's held-by-head guard, bearing tests and `action_bars` beside the pump's turn). Checks rerun, not in game: | fmt and clippy pass for `create/`, the engine and `tools/create-fuzz/rust`; glue tests 831 pass, engine 1637 + 1, fuzz 173 + 1; `cargo sunrise-mod check` passes |

No errors in the logs apart from the headless machine's (no sound card).

Piston recheck (single player, `53bee6fd`, a copy of `run-FL1`): the pistons at (20, 200, 20/22/24) and the three
poles behind each faced east, placed by command. The pistons had `axis_along_first=true`, with creative motors above
facing down. The saved stone test had `ScrollValue:-32`, giving the retracted piston +32 rpm (retraction). With
`ScrollValue:32` (−32 rpm), it pushed the stone from x=21 to x=24. Neither piston pushed a floor-mounted smart pipe
directly (`gather_piston` stops at a brittle block). With each smart pipe on top of its pump instead, both pistons
pushed the pump and pipe from x=21 to x=24. Both kept the water bucket filter and block entity types, and the probe's
blocks kept `oxidation=weathered`.

Not tried in game: survival placement of the probe's blocks or the wrench on a glass pipe. The missing sound on a
glass pipe is checked by the unit test only. Of Create's own blocks only its pump and straight pipe were clicked
beside the probe's. `./run.sh fuzz check` wasn't run.

## Cross signals, bogey sizes and fluid conditions (branch `fix/chain-signals-fluid-condition`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `SignalBlock.java:113`, `SignalBoundary.java:335`: a wrench switches the signal between entry and cross and says which, or that it can't | Nothing happened; a cross signal only came from a save | The same, with both messages |
| `SignalBoundary.java:101`, `SignalBlockEntity.java:139`: the type is the boundary side's, and every signal block on it follows | Each block had its own, and the first by position set the side's | The side's. A signal that joins a side takes its type |
| `SignalPropagator.java:110`: a cross signal looks at the first signal on each way a train can take (`canTravelTo`) | At every way out of the section, also one only reached by turning round | The same as Create |
| `Navigation.java:292`, `Train.java:523`: a train holds the sections past a cross signal until it enters them | Until it had passed the cross signal, so another train could take its way out | Until it enters them, also when track elsewhere changes |
| A cross signal's light follows its chain every tick | Could stay as it was with no train about | Follows |
| `AbstractBogeyBlock.java:242`: a wrench changes a bogey's size, whichever face is clicked, keeping its axis and water | It turned the axis | The same as Create |
| `FluidThresholdCondition.java:43`: every tank of every carriage, through the filter | Always 0 | The same as Create |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (734 glue tests. New: the wrench switches a signal, its block follows, and one off the track can't; a wrenched bogey changes size and keeps axis and water, from every face; a fluid condition adds up two carriages' tanks with no filter, a water and a lava one) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1545 + 1. New: a switched signal holds the next train and lets it go on when switched back; all signals of a side have its type; a train holds its way out until it enters it; a cross signal looks only where a train can go; its light follows its chain with no train; redstone on a chain frees what the train held) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass (173 + 1) |

Each new test fails with the code it covers taken out. Not covered: a fluid threshold too large for a bucket count in
millibuckets.

The checks ran on main `43e54b88`. The game ran on the same change over `18777dea`, and once more over `43e54b88` for a
shorter round: a train waits at the cross signal, goes on when the wrench makes it an entry signal, a bogey changes size
from a side, and the filled train leaves and then waits while full.

In game, headless, single player, creative. Trains were assembled with `/create_debug station`, read with
`/create_debug railway`; signals and bogeys were placed with `/setblock` and wrenched by the player.

| Check | Main (`18777dea`) | This branch |
|---|---|---|
| Wrench on a signal by a track, three times | stays an entry signal | entry, cross, entry, with "Allow passage if section unoccupied" and "Allow passage if section fully traversable". Screenshots: grey trim for entry, brass for cross |
| Wrench on a signal away from any track | not run | "Unable to switch mode of this Signal" |
| Wrench on a bogey | the top turns `axis=x` to `axis=z`, a side does nothing | small to large from a side, large to small from the top, on both axes, one of them waterlogged; axis and water stay. Sneaking still picks it up |
| A train filled through a portable fluid interface, waiting for more than 4 buckets | the tank is full, it never leaves | leaves |
| The same train waiting at the other end for less than 2 buckets | not reached | stays while full, leaves with about 1.8 buckets left, then waits at the first end until it has more than 4 again |

A crossing with a signal on each way in and out, a parked train in the section past the eastern way out, one train
coming from the west and one from the north:

| Check | Result |
|---|---|
| Entry signal before the crossing | The western train stops on the crossing's section, the northern one waits before it. Once the parked train's section is free both go on |
| Switched to a cross signal with the wrench, then the game quit and the world opened again | Still a cross signal. The western train stops before the crossing, the northern one goes through |
| Quit and opened again with the western train waiting | Still waits. Once the parked train is gone it goes through |

Over `35276fc3` (with #910 in), on a dedicated server with a joined client:

| Check | Result |
|---|---|
| A second signal placed by the player on the same side | Takes the side's type; one wrench changes both; both kept over a restart |
| Another train wants the way out a train holds | Waits at its signal while the first is still about 80 blocks away, goes once that has left |
| Redstone on the way out | The cross signal turns red and the train waits before it. Switched on once the train is past the cross signal, it stops at the way out and goes on later |
| Server restarted while the train waits | Still waits |
| A bogey wrenched, then assembled, driven and taken apart | The wheels change size, and stay right while driving and after |
| Adventure mode | Neither a bogey nor a signal changes |
| Tanks with 3 buckets of water and 2 of lava | "exactly 5" of anything and "exactly 2" of lava: leaves. "More than 2" of lava: stays |

After that, engine only: a train lets go of a signal on an edge it crosses within one tick, and of the old way out when
its route changes; a new trip frees what the last one held. Each has a test; none was tried in game.

Not tried in game: a world from 0.2.0 or from Create, a chain through a portal, several carriages with tanks, a filter
item.

## Addon API: boiler heaters (branch `addon-api-heaters`), in game on Dev `814d486`

`create::api::boiler` lets another mod's block heat Create's boilers by a level of its own
(`com.simibubi.create.api.boiler.BoilerHeater`): `register_heater(block, fn(&HeaterQuery) -> f32)`, `HeaterQuery`
(the block's state, properties, position, level and the server), `NO_HEAT`, `PASSIVE_HEAT`, and `blaze_burner`
(`BoilerHeater.BLAZE_BURNER`, for a block with a `blaze` property). Checked against Create's source at the pin,
`b62e837`:

| Upstream (at `b62e837`) | Here |
|---|---|
| `BoilerHeater.getHeat` returns a `float`; "any negative number counts as no heat" | `HeaterFn` returns `f32`; a negative heat (or NaN) is none |
| `BoilerData.updateTemperature`: `heat == 0` passive, `heat > 0` `activeHeat += heat` on an `int` | The engine's `update_temperature` takes the floats and adds each as Java does, through a float and cut toward zero (`(active as f32 + heat) as i32`): 0.5 adds nothing and isn't passive, 1.5 + 1.5 is 2, a sum past the int range stays at `i32::MAX`. The draft summed `i32`s, which wrapped or panicked on a large heat |
| `BoilerHeater.findHeat`: `REGISTRY.get(state)`, a block's own registration before the passive tag's provider (`SimpleRegistry`); Create's burner is one registration in that registry | A block's own registration is asked first, then Create's burner rule, then `create:passive_boiler_heaters` (review: the burner was checked first, which a block acting as the burner would one day have shown; the registry is in `glue/fluids/heaters.rs`, and with nothing registered a heat read neither names the block nor takes its lock). Create's burner keeps its rule. `create:` and `minecraft:` ids are refused, as `register_part` does |
| `SimpleRegistry.register` throws on a second registration | A second call replaces the first, as `register_part`: a mod's registration may run on both sides of one process |
| `BoilerHeaters.blazeBurner` | `boiler::blaze_burner`: none without a blaze, passive smouldering, 1 fading or kindled, 2 seething; a state without a `blaze` value Create knows gives none (Java's `getValue` would throw) |

Left out: feeding Create's own blaze burner (Liquid Fuel's liquid burning sets the burner's heat and burn time
directly, through an accessor mixin; a draft `try_add_fuel` followed Create's item insertion instead, which no port
calls). When a boiler asks its heaters is Create's (`updateShape` from below, `evaluate`, never on load), from
`fix/boiler-heat-reads` (#836), now on main.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main `d26f39ca` (742 glue tests; 670 before, on main after #833 with `fix/boiler-heat-reads` below. New: a heater found and replaced, ids refused, and a registered heater asked with its state and position before the passive tag, whose `lit` is read only on a campfire) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1568 + 1 on `d26f39ca`: new, heats summed as Java's float into int) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings`, as CI runs them | Pass |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (`heaters`) with four blocks: `coil[heat=off|warm|half|one|one_half|three]` (-1, 0, 0.5, 1, 1.5,
3), `liquid_burner[blaze=...]` registered with `boiler::blaze_burner`, `dial`, whose heat is its block entity's
`heat` read through `HeaterQuery::host`, and `plate`, not registered. The rig: a 2×2×3 tank (level 3 at most) with a
steam engine, water from a roofed pool through an open pipe end and a pump at 128 rpm (supply 64), the heaters under
it changed every 100 ticks. Read: the tank's `BoilerState` (`/data get block`), the engine shaft's speed and capacity.

| Under the boiler | `ActiveHeat`, `PassiveHeat` | Engine shaft |
|---|---|---|
| `coil[heat=off]` | 0, false | 0 |
| `coil[heat=warm]` | 0, true | 16 rpm, 2048 su (passive) |
| `coil[heat=one]` / `[heat=three]` | 1 / 3 | 64 rpm, 16384 su |
| `coil[heat=half]` | 0, false (not passive) | 0 |
| Two `coil[heat=one_half]` | 2 | 64 rpm |
| `coil[heat=warm]` beside `coil[heat=one]` | 1, false | 64 rpm |
| `liquid_burner` seething / kindled / smouldering / none | 2 / 1 / passive / 0 | 64 / 64 / 16 / 0 |
| `plate` | 0, false | 0 |
| `dial`, no `heat`; then `heat` 3.0 merged in with no state change | 0: asked once, at placement | 0 |
| `dial` set to another state of itself, its block entity kept | 3: asked again, read 3.0 | 64 rpm |
| `coil[heat=three]`, then its `heat` set to `one` with `BlockUpdateFlags::CLIENTS` alone | 3, then 1 (`updateShape` from below) | 64 rpm |
| `dial`, `heat` 3.0 merged in, then stone set beside the tank | 0: a side neighbour doesn't ask | 0 |
| `coil[heat=three]` placed beside that dial (both asked), then the dial's `heat` set to 1.0 | 6, kept | 64 rpm |
| `register_heater("create:fluid_tank")`, `("minecraft:magma_block")` | `ReservedNamespace` | |

| Run | Result |
|---|---|
| Single player (`cargo sunrise-mod run --with` this branch, headless) | Every row above |
| Reopened, nothing rebuilt | `ActiveHeat` 6, the engine at 64 rpm, the dial not asked (`BoilerData.read`). The build before `fix/boiler-heat-reads`'s load fix asked the dial as the boiler loaded and read 4 |
| Dedicated server (`native-build --server-output`, `sunrise-server`, offline, port 25591), the probe run on the server | Every row above, the same |
| A separate client joined to it | `client::speed` of the engine's shaft 64, as the server |
| Server restarted, nothing rebuilt, the client joined again | `ActiveHeat` 6, the engine at 64 rpm on the server and the client, the dial not asked |
| Review round, rebased on main after #833 with the registry first and in its own module: single player, reopened, dedicated server (port 25874) with a separate client, server restarted and the client joined again | Every read the same as the run before, line for line (`ActiveHeat`, `PassiveHeat`, speed and capacity at each read, and when the dial was asked); 6 and 64 rpm after the reopen and the restart, the dial not asked; the client's shaft at 64 (`run-AH1` to `run-AH3`) |
| Rebased again on `fix/boiler-heat-reads` after its review (a tank's `update_shape` tells the engine at once, no queue): single player, reopened, dedicated server (port 25598) with a separate client, server restarted and the client joined again (`run-AI1` to `run-AI3`) | Every server read the same as the review round's, line for line; the client the same speeds |
| Rebased onto main `d26f39ca` (#836 merged as `816301e2`; its own commits dropped, the change the same line for line): single player, reopened, dedicated server (port 25599) with a separate client, server restarted and the client joined again (`run-AJ1` to `run-AJ3`) | Every server read the same as the run before, line for line; 6 and 64 rpm after the reopen and the restart, the dial not asked; the client's shaft at 64 |

Before the `updateShape` fix (the first in-game run of this branch): after the `CLIENTS`-only write the boiler stayed
at 3, and the stone beside the tank asked the dial again (3). In two runs the pump ran dry (supply 0, the engine
stopped; the heat levels were still as above); in the second, looked at, the open pool had frozen at its intake (a cold
biome from the random seed, at y=201). The pool is roofed since, and no run ran dry after. No errors in the logs apart from the headless machine's (no narrator, no sound card).

Not tried in game: a heater on a contraption (a boiler doesn't run on one), and survival placement of the probe's
blocks.

## A chassis' range and the blocks on a stock network (branch `feat/range-and-network-outline`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `ChassisBlockEntity.java:66`: the value box shows `currentlySelectedRange`, which a board's hovered value changes before it is confirmed | An empty box | The range, also while it is picked; with Ctrl on every chassis of the group |
| `ChassisRangeDisplay`: with the wrench in the main hand, what the chassis looked at holds is outlined for 200 ticks, 20 once the wrench is away; with Ctrl the whole group's. A side that isn't sticky holds nothing | Nothing | The same |
| `BulkScrollValueBehaviour.setValueSettings`, `ValueSettingsBehaviour.readFromClipboard`: a pick sets the one chassis, with Ctrl its group; a clipboard sets the one clicked, and holds the range less one | Every pick and paste set the group; the clipboard held the range itself | As Create. A clipboard filled by an older version of the port pastes a range one higher |
| `LogisticallyLinkedClientHandler.tick`: a tuned item in the main hand outlines each block on its network within reach + 64 blocks, in two blues that swap every 8 ticks; a factory gauge by panel, within 64 | Nothing | The same |
| `LogisticallyLinkedBehaviour.getAllPresent` skips a link at redstone power 15. Create doesn't send clients a power change, so whether such a link is outlined depends on when its data was last sent | (nothing) | A link at 15 isn't outlined, for any client, and is again below 15. This differs from Create on purpose |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (693 glue tests. New: a pick and a Ctrl pick reach the clients of one chassis and of its group; a range loaded with its column or put down by a contraption reaches them; a clipboard sets the one chassis to the same range; the network of links and requesters reaches clients, not at power 15; a client lists links, tickers and gauge panels by the network last told. Seven parts were taken out one at a time (the send at a pick, on load and on put-down, the requesters, the power rule, the single-chassis rule, the clipboard's value), and forgetting a broken link: a test failed each time. How each side draws is checked in game only) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1553 + 1; each display time changed, and the power rule taken out, failed a test) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass (173 + 1) |

In game, headless, every screenshot opened. Single player:

| Check | Result |
|---|---|
| Three linear chassis beside each other, no sticky side, wrench in hand | The looked-at one shows 8, with Ctrl all three do; no outline |
| The same with one side sticky, planks in front | The looked-at chassis' planks are outlined; with Ctrl all three rows as one outline |
| The range board, plain and with Ctrl | The outline follows the value under the cursor; released, the one chassis or all three have the range (`/data get block`) |
| The wrench put away | The outline is gone within two seconds |
| A stack of three radial chassis, range 8 and 1 | The same as the linear ones, alone and as a group |
| Two networks side by side: links, requesters and a ticker, then factory gauges placed with tuned items | Holding an item of either outlines that network's blocks only; a gauge by its panel |
| While outlined: a link added, one broken, one powered with a redstone block, and the power taken away | Each appears or disappears at once |
| The worldshaper, 3×3×3 cuboid, which now draws through the same code | Outlined as before, with Create's line width |

A dedicated server with two clients:

| Check | Result |
|---|---|
| One player sets a range to 11 | The other's box shows 11 at once. Their open outline keeps its length until it shows again, as in Create |
| The players hold items of different networks; a link is added, one broken, two powered, a requester moved to the other network | Both clients follow at once |
| The second player goes 2000 blocks away and back, to the Nether and back, and quits and rejoins; the server restarts | The range and the outlined blocks are the same each time |
| The synced range and network taken off saved blocks, so that only what older versions saved is left | The range is told again as the block reads its data, the networks after a server restart |
| A link, ticker, requester and gauge placed by hand with a tuned item in hand | Each outlined once down |
| A mechanical piston pushes a chassis with range 5 three blocks | It keeps 5, and the box and outline show it there |
| A clipboard copies a chassis at 11 and pastes to another of its group | 11 there; the one between keeps 8 |

Not tried in game (#933): a gauge with panels of two networks, the limit of 64 blocks and the mouse wheel on the range
board (unit tests only). `./run.sh fuzz check` against a running server was not run.

## Train visuals: the assembly highlight, placed bogeys, the track preview (branch `fix/train-visuals`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837` (#848, #849, #850):

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `TrackBlock.prepareAssemblyOverlay`: turned by `AngleHelper.horizontalAngle(direction)`, which negates along x | Turned by the plain yaw, so on an east-west track the highlight ran away from the train, since `7d4439a6` | `track_target::assembly_yaw` |
| `BogeyBlockEntityRenderer.renderSafe`: a placed bogey draws its style's wheels and frame | Only the block's own model; placed bogeys had no block entity | Block entity type `create:bogey`, drawn by `trains/bogey.rs`, with the parts a carriage's bogeys use; also on bearings and pistons |
| `TrackPlacement.clientTick`, `BlueprintOverlayRenderer.displayTrackRequirements`, `TrackPlacementOverlay` | Never ported | `trains/track_preview.rs`: lines, message, hinted ground, cost, sprint's tip. Worked out by the same `tracks::join` as the click |
| `PlaceExtendedCurvePacket`: sprint held lays the widest turn | The server never learned of it | Channel `create:place_extended_curve` |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (692 + 2) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1544 + 1) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |

The highlight's and the assembled bogey's tests fail with their fix taken out.

In game, headless. "Both" is single player and a dedicated server with a joined client, which had the single player
world.

| Check | Result |
|---|---|
| Assembly highlight, assembling east, west, south and north | Runs from the station along the track the train is built on, green under bogeys; single player all four, server west |
| Small and large bogey placed on east-west and north-south track | Wheels and frame, standing on the rails; both (server: east-west) |
| After a reload | Highlight and bogeys as before |
| A train of both bogeys assembled on each axis, driven along x, taken apart | One set of wheels, turning as it drives; the bogeys have theirs again once apart; driven in both |
| A small and a large bogey on a turning mechanical bearing | Turn with their wheels; both |
| Preview: straight, 90° and 45° turns, S-bend, from a north-south and a diagonal track | Lines along the whole join, green, with "Can Connect"; single player, the 90° turn in both |
| Too sharp, over 90 degrees, too few tracks | Orange marks and Create's message; the cost in gold when tracks are missing |
| Cost against what the click took, survival | 22 shown and taken; 21 with sprint, both; 47 stone bricks over a gap |
| Sprint held | Wider curve shown, and laid; both |
| Aim taken away | The lines thin and fade out; single player |
| Creative | No cost shown, none taken; single player |
| A train an older build assembled, taken apart | Its bogeys have wheels; single player |
| A railway casing used on the assembly track, planks placed against the bogey | Small bogey with wheels; planks placed; single player |

A first build could not assemble a train at all: the search took the new block entity for another mod's. That is
fixed, with a test.

Create allows no assembly on diagonal or curved track, and neither does the port, so there is no highlight to check there.

Left out, with an issue: bogeys an older version saved stay bare until placed again (#842), a large bogey's belt doesn't
scroll (#909), trains leave signs, copycats, placards and hatches behind (#908, older than this branch).

Not run: `tools/create-fuzz/` (unchanged); the preview beside ramps, on slopes, in the off hand and through a resource
reload; a bogey on a piston, gantry or cart in game; two players at once; a GPU with a screen.

After review the preview and the click work out the second end in one function (`tracks::placed_at`). Before, aiming
above another track showed no preview while the click laid the run; now neither does anything, as Create. Tried in single
player, on this branch put on top of `fix/track-ramps`: above a track, beside a depot (9 tracks shown, 9 taken), from a
slope (11 and 11). In review a bogey also rode a piston, a gantry and a cart, the last two over a reload.

## Tracks beside tracks, and ramps that can be picked (branch `fix/track-ramps`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Release `0.2.0` | Main (`3c737af1`) | Now |
|---|---|---|---|
| `AllBlocks.java` track, `noOcclusion` | The ground under a track is not drawn: a hole | Right since #834 | Right |
| `TrackBlock.java:178-183`: a track ramps up to a neighbour whose top is sturdy, under no sturdy bottom | A track in front of or behind a track becomes a ramp | The same | It lies flat. The same function on both. Logged on main only: `block_face_sturdy` said the neighbouring track's top is sturdy, as it does for the iron block a track is declared from (API_GAPS.md). A mod's block is now judged by its collision shape |
| `TrackBlock.getFullShape`, `getCollisionShape` (`:478-540`) | The collision shape was the outline too: the middle block of a flat track, and nothing on a ramp, so it could not be looked at, broken or wrenched | The same | Create's outline for each shape, and the collision apart |
| `BigOutlines.pick`: an outline past its block's own cell is picked too | Only within the cell | The same | Ported for tracks |
| `getStateForPlacement` runs on both sides | Server only, after the block was placed | The same | Both sides, by the same rule |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (690 glue tests. New: a track ramps up to a full block, vanilla or a mod's, on each of the four sides, and lies flat beside a track, a ramp and a depot. It fails when a mod's block takes Sunrise's answer) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1542 + 1. New: the track outlines against the Java's formulas, which face of a shape is full, `BigOutlines.pick`) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo-sunrise-mod-814d486 check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check`; `compile` leaves `create/data` as committed | Pass (69. New: a ramp has an outline and no collision, and only the listed blocks have no outline. Both fail with main's `track.json`) |

In game, headless (`hz814.sh`, `HZ_ID=trackramp`), the mod staged by `cargo-sunrise-mod-814d486 run`. Tracks
were placed, broken and wrenched with the mouse. Single player and the dedicated server (one player) gave the same.

| Check | `0.2.0` and main, single player | This branch, single player and dedicated server |
|---|---|---|
| A track, then one in front and one behind, looking north, south, east and west | A ramp, all eight | Flat, all eight |
| A click on the ground just beside a track | not compared | It meets the track's outline, as Create's is as wide, so it selects the track |
| A track against a stone block on each of the four sides | not compared | A ramp to that side |
| The crosshair on a ramp | `0.2.0`: goes through it | Meets it, at its rails outside its own block too |
| That ramp broken by hand in creative and in survival, and taken with the wrench in both, on each side (16) | not possible by crosshair on `0.2.0` | Gone, all 16. By hand: no drop (in survival it needs a pickaxe). Wrench: the track back in survival, nothing in creative |
| A ramp broken with an iron pickaxe in survival | not run | One track drops and is picked up |
| A track beside brass casing, andesite casing, a fluid tank, soul sand | not run | A ramp (single player) |
| Beside a depot, a ramp, a creative motor, and stone with a flat track or stone on top | not run | Flat (single player) |
| A track selected, then a click beside a depot and beside nothing | not run | Joined by flat track. Beside stone or brass casing it isn't joined: the new end would be a ramp (single player) |
| Placed and broken three times over at one spot | not run | A ramp each time |

| Also | Result |
|---|---|
| The client's block from right after the click, and the server's | No other shape shows before the final one, flat and ramp; the server has the same (dedicated server) |
| A station bound to a hand-placed ramp | `bound=true`, so the ramp is in the track graph; `false` once it is broken (single player). Its joins to other track were not checked |
| Flat, diagonal, ramp and crossing tracks over grass, from above, after the chunk was unloaded and loaded (single player) | The grass is drawn under all of them, on main and on this branch |
| A train from flat track straight onto a ramp, no curve between (single player) | It doesn't go, the same for a ramp set by command. Create's `TrackEdge.canTravelTo` refuses a turn that sharp. On flat track the same train runs |

Other blocks whose declared outline is empty: `fake_track` and `minecart_anchor`, as in Create, and
`crushing_wheel_controller`. Create gives the last no `getShape`, so there its undrawn cube stops clicks; here they go
through. Not changed.

Found beside it, the same on main from a copy of the same world, not changed here: a train whose track was removed stays
in the railway without a place. When track is laid there again it is back on it, but not drawn, and right clicks through
it do nothing with any item.

Not tried: a train over a curve from a ramp; a second player watching; the other callers of `block_face_sturdy`, which
still take Sunrise's answer (API_GAPS.md). `tools/create-fuzz` was not run. Not ported, so still different from
Create: `TrackBlockOutline.drawCustomBlockSelection`, which draws a track's selection as one turned box, tinted while
track is held (diagonal tracks and ramps show the outline of their many boxes instead), and `BigOutlines`
for the sliding door, chain conveyor and table cloth.

## Deployers' clicks on the rest of Create's blocks (branch `fix/deployer-clicks`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`. Before, these handlers looked the clicker up among real players
only, so a deployer's click did nothing there, or fell through to its item's own use:

| Upstream (at `b62e837`) | Now |
|---|---|
| `ValueSettingsInputHandler.java:75`: a fake player's click takes a value box on an active side without `testHit`; `FilteringBehaviour.java:294`, `ScrollValueBehaviour.java:182` | Funnels, brass tunnels, smart chutes, smart and train observers, threshold switches, factory gauges and creative crates take the held item as their filter; a scroll value keeps its value and takes the click |
| `LinkHandler.java:52` | A redstone link's frequency |
| `PlacardBlock:122`, `DeskBellBlock:72`, `GirderBlock:100`, `NixieTubeBlock:66`, `FlapDisplayBlock:118`, `BrassDiodeBlock:44`, `ToggleLatchBlock:60`, `MetalLadderBlock:82`, `CartAssemblerBlock:169`, `TrackBlock:440`, `BracketBlockItem:26` | As a survival player's click |
| `StockTickerBlock:61`, `LogisticallyLinkedBlockItem:91` | The payments go to the deployer; its linking items are tuned |
| `StationBlock:106`, `ContraptionControlsBlock:35`, `ElevatorContactBlock:239`, `ThresholdSwitchBlock:84` | The click is taken. No screen opens for a fake player, and a block it holds is no longer placed in front |
| `SeatBlock:133`, `ClipboardBlock.java:131`, `ItemHatchBlock:98` | Refused as in Create: a deployer neither sits nor dyes a seat, takes no clipboard and puts nothing in a hatch |
| `DeployerHandler.java:133`, `DeployerBlockEntity.java:351` | A depot or belt under a deployer isn't clicked, as before |
| `TableClothBlock`, `SailBlock` | Table cloths and sails take the click too: plain cloths were seen in game in review, sails and shop cloths were not |
| `BlazeBurnerBlock:121`, not reached by a sneaking player holding an item | Sneaking with a hopper or a wrench on a stock keeper's burner places the hopper and picks the burner up, instead of opening the stock keeper |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (717 glue tests). With only real players looked up again, 33 fail; with no clicker counted as fake, 16; without the burner's sneaking rule, its test |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1538 + 1) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass |

In game, headless, on a dedicated server with one survival player: `/setblock` deployers at 16 rpm fed by a hopper, read
by `/data get block`. Main was not run for comparison.

| Deployer's target and item | Result |
|---|---|
| Brass funnel, smart chute, smart observer, threshold switch, factory gauge, redstone link, creative crate, item hatch; 3 coal | Filter, frequency or supply is coal; the hatch takes none. 3 coal left |
| Brass tunnel's side, 2 coal | That side's filter is coal, 2 left |
| Train observer, a Filter item | Goes into the slot and comes back on alternate clicks, never lost |
| Placard, 3 coal | One on it, 2 left; later clicks pulse it |
| Nixie tube, display board, 3 red dye | Red, 3 left |
| Cart assembler on a powered rail, 2 rails | Regular rail in it, 1 left, the powered rail with the deployer |
| Track at a station assembling, 2 train casings | Small bogey, 1 left; later clicks change its size |
| Girder, 3 shafts | Encased shaft, 2 left; the next click places a shaft in front, 1 left |
| Shaft, 3 metal brackets | Bracket on it, 2 left |
| Andesite ladder, 3 copper ladders | One below it, 2 left; with no room for another, the next goes in front. With 3 andesite ladders it waits, as `DeployerHandler.java:120` |
| Pulse repeater, powered toggle latch, desk bell, 3 coal | Switches or rings each time, 3 left |
| Stock ticker holding 5 emeralds (put there with `/data merge`), empty hand | 5 emeralds with the deployer, none in the ticker, none twice |
| Stock link, 2 stock tickers | Both tuned, 2 left |
| Seat with 2 red dye; placed clipboard, empty hand | Nothing changes |
| Elevator contact, creative motor, contraption controls, station; 2 cobblestone | Nothing placed, 2 left |
| Depot, deployer above with coal or empty | Untouched |

| Player | Result |
|---|---|
| Brass funnel, redstone link, factory gauge | Nothing is set outside the slot; inside, the funnel's filter and each of the link's frequencies. A click on a gauge with a filter already set changed nothing |
| Placard, girder, ladder, track | One item used each; coal on the track does nothing; a second click there changes the bogey's size, none used |
| Cart assembler | Centre does nothing, off the box swaps the rail and gives the old one back |
| Latch, repeater, ticker's 5 emeralds, nixie tube's dye | Switched, given once, red with no dye used |
| Stock keeper's burner | Coal or empty hands open the stock keeper. Sneaking: coal isn't fed, a hopper is placed, a wrench picks the burner up, empty hands open the stock keeper |

Once the player timed out on a busy machine, with the client some seconds behind. After rejoining in the same place it
kept up, and the cause wasn't looked for.

Not run: payments from a real sale, a station holding a schedule, a clipboard copying onto blocks (unit tested), a
deployer on a contraption against these blocks, taking a bracket off with a wrench (unit tested), clearing a display
board's line, single player. The lookups in the depot, belt and arm code have no unit test, as the test server can't
write a container back. The player was not tried in game on a brass tunnel, smart chute, observers, threshold switch,
station or display board; the tests click the filter slots and the board as one too. The bracket's placing code was
split into a function after the in-game run.

## A client that rejoins is told its Create state again (branch `fix/rejoin-client-state`), in game on Dev `814d486`

The server kept what it last told each player until the world closed, but a client drops its copies when it leaves and
when it changes dimension. What the server keeps per client now ends when the player joins or comes into another
level (`glue::clients`).

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (698 glue tests). New: the mirrors, the addresses nearby, the placement indicator, the train being relocated and the hovered rail, the station markers of maps and the slots equipped from a toolbox are each sent once, again to a player who rejoins within the tick, changes dimension or respawns in another one, not on a respawn in the same one, and never again to a second player who stayed; a new connection gets none of the old one's unsent messages. The tests fail without the fix |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1537 + 1) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass (173 + 1) |

In game, headless, on a dedicated server: a player with a wand of symmetry in the hotbar and a shaft in hand looks at a
shaft, beside a stock keeper and a placed clipboard with the address `#Base`. The client's state can't be read as text,
so both builds had temporary debug lines where the client takes these messages, and screenshots were compared: the
mirror and the indicator in the world, "Base" suggested at the stock keeper's address box.

| What the client is sent | Main (`3c737af1`; the toolbox rows `18777dea`, a docs change later) | This branch |
|---|---|---|
| First join | Mirrors, address, indicator, map markers | The same, and first an empty list of mirrors: main sent none to a player without any |
| Leaves and rejoins | Only the map markers: no mirror, indicator or "Base" on screen | All four, all on screen |
| Client killed (`kill -9`), rejoins | Only the map markers | All four |
| To the Nether | Nothing | Mirrors and map markers |
| Back to the overworld | Address and indicator | All four |
| Dies and respawns in the same level (the client keeps its state) | Nothing | Nothing |
| A second player joins | Nothing to the first | Nothing to the first |
| A slot equipped from a toolbox, to the Nether (2000 blocks off) and back | Nothing; the slot's frame in the hotbar is gone, though the server still has it equipped | The slots both times; the frame is there |
| The same player rejoins | The slots | The slots |

The messages dropped when a player joins are the old connection's only: none waited at any of four joins.

Not tried in game: relocating a train; a map with station markers on it (the table sent was empty); rejoining while the
old connection is still open; a client cut off for falling too far behind, so messages that do wait are dropped in
unit tests only. `./run.sh fuzz check` was not run.

## Deployers with any owner, on Create's own blocks (branch `fix/deployer-fake-player`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `DeployerFakePlayer.java:104`: the fake player acts under its owner's UUID, online or not, else the fallback's | The owner's UUID too, but the game refuses that of an online player, so a placed deployer did nothing while its owner was there. With the owner offline it worked, and the game saved the fake's empty statistics over the owner's | One fake player, Create's fallback profile, for every deployer. The owner is still saved; what other mods and the game can't see of them is in API_GAPS.md |
| `DeployerBlock.java:89`, `TableClothBlock.java:81`, `PackagerLinkBlock.java:106`: what a deployer places is owned by the player it acts as, its owner; checked in `TableClothFilteringBehaviour.java:41`, `GlobalLogisticsManager.java:36` | The owner's, while they were offline | While a deployer acts, the port reads its fake player as its saved owner wherever it stores or checks one: a deployer, shop cloth or stock network it places is its owner's, and the price and locked-network checks would pass for it as for its owner. An ownerless deployer keeps the fallback. Nobody else's UUID is read so, and it ends with the action |
| `BlazeBurnerBlock.java:133-139`: a stock keeper's burner gives the click to its ticker before any fuel, whoever clicks; `DeployerFakePlayer.openMenu` (`:62`) opens nothing | The machines' click handler came first, so the burner took a player's fuel instead of opening the stock keeper | The ticker is asked first; only goggles go on before it. An empty burner has no block entity (`:114`), so it is no keeper. The client sends the off hand's click too, where Create's stops at the main hand's: it is taken and does nothing. For a deployer no screen opens |
| `BlazeBurnerBlock.useItemOn` runs for a fake player, with `forceOverflow = !(player instanceof FakePlayer)` (`:164`) | The click handlers looked the clicker up among real players only, so a deployer's click on a burner was ignored | The clicker is the real player, or the fake one acting. A burner refuses a deployer's fuel while more than 500 ticks of the same remain, and overflows for a real player only |
| The same for the other handlers that take any player | Ignored | Also the millstone, basin, deployer, lit burner, filter slots of the basin, saw and deployer, manual application, casings and girders, chutes, copycats, the fluid blocks' clicks, the hand crank, valve handles and analog lever. The rest are listed in the PR |
| `ValueSettingsInputHandler.java:75`: a fake player's click takes a value box on an active side without `testHit` | (not reached) | The same for those filter slots and the smart fluid pipe's |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (685 glue tests, on main `1e022f94`. New: a deployer acts as the one fake player with its owner online, offline or absent; a burner takes a fake player's coal at 400 ticks, refuses it at 600 and takes a real player's there; a fake player's click on a basin's side sets its filter; the clicker is the real player or the fake one acting. A stock keeper's burner takes a fake player's click and a real one's, and no coal, an empty one does not, goggles still go on, and the off hand's click does nothing; a real player with the deployers' UUID is no deployer to the hive rule; the owner saved for a cloth, a stock network and a deployer that a deployer places, who may price the cloth and use the locked network; who a deployer acts for ends with the action, also when it panics, and is not a nested deployer's or a real player's; a smart pipe's filter. Each fails with its condition taken out, except the order the clicker is looked up in: see below) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1536 + 1) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass (173 + 1) |

In game, headless, the same rigs each time: deployers facing down at 16 rpm, two blocks over their target, fed by a
hopper, read by `/data get block` and `/execute if block` after 25 s. "Placed" is placed by hand by the player, with
`Owner` saved; "command" is `/setblock`. The contraption is a mechanical piston pushing a deployer with four
cobblestone along four blocks.

| Deployer | Target | Main (`1e022f94`), server, owner online | Main, owner offline | This branch: single player; server, owner online; server, owner offline |
|---|---|---|---|---|
| Placed | Blaze burner, 4 coal | nothing, 4 coal left | nothing, 4 coal left | kindled, one coal used, more refused until 500 ticks remain; all three |
| Placed | Lever | never moves | toggles | toggles; all three |
| Placed | Cobblestone | not placed | placed | placed; all three |
| Placed, punching with an iron pickaxe | Stone | not broken | broken | broken, the pickaxe worn by one, the cobblestone kept; all three |
| Placed, on a contraption | Cobblestone | none placed | four placed | four placed; all three |
| Command | Blaze burner, 4 coal | nothing, 4 coal left | nothing, 4 coal left | the same; all three |
| Command | Lever, cobblestone | works | works | works; all three |
| Command, punching | Stone | broken | not repeated | broken in single player and with the player online; not repeated offline |
| Command, on a contraption | Cobblestone | four placed | not repeated | four placed in single player and with the player online; not repeated offline |

| Also | Main | This branch |
|---|---|---|
| The owner's statistics file after the offline run and `save-all` | `"stats": {}`; after they rejoined, `play_time` counted from zero | unchanged (so are their player data and advancements files); after they rejoined, it counts on |
| The owner rejoins the running server | their lever deployer stops | it goes on; their position and their 7 diamonds are as they were |
| Server, owner online, placed deployers | not run | Shears on a full bee nest: three honeycombs, the nest empty, its bee still inside (a player's shears on the same nest let it out). An empty-handed one over a basin with five diamonds, and over a still millstone with five wheat, ends with all five in its hand |
| Single player, `/setblock` deployers | not run | andesite casing encases a shaft (not used up), andesite alloy makes a stripped log a casing (used up), a lava bucket feeds a burner and the empty bucket stays in the deployer's hand, an analog lever goes up |

Ownership and the stock keeper, on a dedicated server with two players, the owner of the deployers and a guest:

| Check | Result |
|---|---|
| A world saved by main with placed deployers (burner, lever, cobblestone, punching, on a contraption), opened on this branch | All five work: the first four with nobody on the server, then the burner, lever, cobblestone and contraption with their owner there. Each `Owner` is as main saved it |
| Deployer with 6 coal over a smouldering burner beside a stock ticker; the same over one without | 6 coal left, still smouldering with no fuel; kindled, one coal used |
| The guest, 5 coal in hand, clicks the stock keeper's burner | The stock keeper opens, 5 coal left. On main, a player's coal goes into the burner and no screen opens |
| A player pays at the stock keeper's burner with a shopping list | One emerald and the list taken, the apple packed, no screen opens |
| The same burner with empty hands, with 5 coal in the main hand, and with 5 in the off hand | The stock keeper opens, the coal is kept, no fuel goes in |
| Flint and steel on an empty burner beside a stock ticker, by the owner and by a deployer | Lit, both |
| A shop cloth placed by the owner's deployer | `Owner` is the owner. The guest's click with a diamond on its price tag sets nothing; the owner's with an emerald sets the price |
| The same by the guest's deployer | `Owner` is the guest; they can set the price, the other player can't |
| The same by a `/setblock` deployer | `Owner` is Create's fallback; neither can set the price |
| A deployer placed by the owner's deployer | `Owner` is the owner |
| A stock link placed by the owner's deployer, a ticker tuned to it | The owner sees the lock in the stock keeper, the guest doesn't. Once the owner locks it, the guest is refused ("direct access has been locked") and the owner still gets in |
| The server restarted | The cloth's price and owner, the placed deployer's owner, and the owner's lock button are kept |

Found beside it, on main too and not changed here: a stock link has no network after a server restart, also one placed
by hand. Its ticker keeps the network.

The burners of the offline run were put back empty (0 ticks) on a server started with nobody on it.

Not tried in game: a deployer clicking a chute, a copycat, a fluid block, a hand crank, a valve handle or a filter slot;
a punching deployer hitting an entity; a bottle on a hive;
spawn protection. No test covers a real player who joins under the UUID
the deployers act as: the acting player comes first for a click by that UUID, and the test server can't hold both.

## A blaze burner's data in Create's keys (branch `fix/burner-data`), in game on Dev `814d486`

Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `BlazeBurnerBlockEntity.write`: `fuelLevel` (`FuelType.ordinal`) and `burnTimeRemaining`, or `isCreative` alone for a creative burner. `read`: `getInt` of each (floored, a long's low bits), `getBoolean("isCreative")` | The port saved and read its own `BurnerState: {Fuel, Remaining}`: `/setblock` or `/data` with Create's keys fed nothing, and `/data get` showed other keys | Create's keys, each 0 when missing. A creative burner holds the heat its block shows (`getHeatLevelFromBlock`). A fuel level past `FuelType` is none, where Java's `values()[i]` throws. The port's old `BurnerState` is read when none of Create's keys is there, and the next save leaves it out. The carry path keeps the port's own key, as the other machines' carried data does |
| `tick`: `updateBlockState` (`setBlockHeat`, only on a change) every tick of normal fuel and when the time runs out; special fuel, or a time left without fuel, leaves the block as it is; a creative burner returns first | The engine reported a heat change only, and a burner whose block changed or whose data was read was set to its fuel's heat at once: a burner read with fuel before it was placed stayed smouldering, and one with special fuel turned seething where Create keeps what its block shows | `Burner::tick` says when Create calls `updateBlockState`; each such heat is written to a block that shows another. A burner whose block changed or that read data smoulders in its next tick only without fuel |
| `BlazeBurnerBlock.newBlockEntity`: none for `blaze=none` (lit later, it gets one; put out, the block stays the same and keeps it) | Every burner had one, so an empty burner set by a command smouldered | The engine keeps no burner for an empty one and reads none of its data. The SDK's block entity types are per block, so `/data get block` still shows the `create:kinetic` block entity's data (API_GAPS.md) |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (673 glue tests, on main `816301e2`. New: a burner saves and reads Create's keys (getInt and getBoolean as Java reads them), a placed burner loads them, an older port's `BurnerState` reads back, the entity data keys are Create's, and a burner's tick after a read sets its block as Create's does: normal fuel kindled at once, special fuel keeps the block (also after a command sets it smouldering), no fuel smoulders, creative keeps the block, an empty burner reads nothing) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1536 + 1. New: a tick says when Create calls `updateBlockState`; an empty burner has no block entity, placed or loaded first, gets one lit and keeps it put out) |
| `create/src/engine/` | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test` | Pass (173 + 1; the driver saves, reads and ticks burners as the glue does). `./run.sh fuzz check` against a Java server: not run |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (`burnerdata`, Create's blocks only) set eight burners with `/setblock` at t=60 and read each
one's state and `/data get block` at t=61, 140, 200, 280 and 400:

| `/setblock` (`create:blaze_burner`) | Create | Main (`816301e2`) | This branch |
|---|---|---|---|
| `[blaze=smouldering]{fuelLevel:1,burnTimeRemaining:300}` | kindled, fading under 125, then smouldering | smouldering, keys unread | kindled, fading at t=280, smouldering at t=400 |
| `[blaze=kindled]{fuelLevel:2,burnTimeRemaining:200}` | kindled throughout; at the end normal fuel, 5000 | smouldering | kindled; at t=280 `fuelLevel: 1`, 4980 |
| `[blaze=kindled]{isCreative:1b}` | kindled, kept | smouldering | kindled, kept |
| `[blaze=kindled]`, then at t=130 `/data merge {fuelLevel:1,burnTimeRemaining:1000}` | smouldering, then kindled | smouldering, keys unread | smouldering, then kindled |
| no state (`blaze=none`) | none, no block entity | smouldering | none, no burner data |
| `[blaze=smouldering]{BurnerState:{Fuel:1,Remaining:3000}}` (the port's old key) | (not Create's) | kindled | kindled, saved as `fuelLevel` and `burnTimeRemaining` |
| `[blaze=seething]{fuelLevel:0,burnTimeRemaining:100}` | seething until the time runs out, then smouldering | smouldering | seething, smouldering by t=200 |
| `[blaze=none]{fuelLevel:1,burnTimeRemaining:500}` | none; the data isn't read | smouldering | none, not read; the keys stay in the block entity's data until it is saved (API_GAPS.md) |

| Run | Result |
|---|---|
| Single player, this branch (`cargo sunrise-mod run --with`, headless), then reopened (`APIPROBE_KEEP`) | The rows above. Reopened, each burner goes on from its saved time |
| Single player on main, reopened on this branch | Main: the rows above. Reopened, a burner main left with Create's keys unread reads them (kindled), a creative one keeps the smouldering block main gave it, special fuel keeps it until it ends; the empty ones main lit (smouldering) read the keys left on them, as Create reads a lit burner's |
| Dedicated server (`native-build --server-output`, `sunrise-server`, offline, port 25598), the probe on the server | The same reads as single player |
| A separate client joined to it | Each burner's state (`sunrise-ctl block`) as the server's |
| That server restarted, nothing rebuilt, the client joined again | The server's reads go on from the saved times; the client sees the same states |

## When a boiler reads its heat (branch `fix/boiler-heat-reads`), in game on Dev `814d486`

Create reads a boiler's heat again in two places only, checked against its source at the pin, `b62e837`:

| Upstream (at `b62e837`) | Before | Now |
|---|---|---|
| `FluidTankBlock.updateShape`: from `DOWN`, a neighbour that isn't the tank's own block → `updateBoilerTemperature` (`needsHeatLevelUpdate`, for an active boiler). `updateShape` runs on every `setBlock` that updates shapes, `UPDATE_CLIENTS` alone included | Read again on a neighbour update of any tank block from any side, and on a blaze burner's change under it. A write without neighbour updates (`UPDATE_CLIENTS` alone) went unseen; a change beside or above the tank read it again | A block part on `create:fluid_tank` and `create:creative_fluid_tank` tells the engine at once (`tank_shape_updated`, Create's rule), as the chute's and the girder's `update_shape` do. A structure's cells leave the world with `KNOWN_SHAPE` and `removeBlocksFromWorld` then updates their neighbours' shapes, which the API can't do for a cell already written (API_GAPS.md): `remove_cells` and `remove_car_cells` tell the engine for each Create tank over a cell taken |
| `BoilerData.evaluate` (`updateBoilerState`): an engine or whistle placed or removed, a tank formed or split; never on load. `FluidTankBlockEntity.read` → `BoilerData.read` keeps the saved heat and `Update` | Every load (the port counts a loaded boiler's engines again, as it keeps their positions) also flagged the heat to be read | A tank, engine or whistle loaded, or a boiler's data read (`read_boiler`, also by `/data`), is counted without reading the heat; a boiler saved with `Update` reads it at its next tick |

The difference shows for a heater whose state changes with a write that skips neighbour updates, for one whose heat
changes with no state change (another mod's), and for a change beside or above a boiler. A boiler told more than once
before its tick (or while the server is frozen) is kept once in the engine's list. `tools/create-fuzz/`'s Rust
driver calls `tank_shape_updated` where its `commit_with` updates shapes, as the glue does.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (667 glue tests, on main after #833, `809ec6d3`. New: a cell taken from under a boiler makes it read its heat, one beside, above or under no tank doesn't, by `remove_cells` (refused: no change) and by a carriage's `remove_car_cells` (refused: no change). The two removal tests fail without the call) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1534 + 1: an engine boiler test now checks that a neighbour update, a burner change, and `updateShape` from a side, from above or from the tank's own block read no heat, and from below does, a boiler told twice kept once; the reloaded boiler test, that a loaded boiler keeps its heat, a `/data` read with `Update` reads it, and a placed engine does). Both fail on the old code |
| `create/src/engine/` | `cargo fmt --check` (as CI runs it), `cargo clippy --all-targets -- -D warnings` | Pass (the first push failed CI's engine `fmt --check` on one line, fixed) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test` | Pass (173 + 1). `./run.sh fuzz check` against a Java server: not run |
| `create/` | `cargo sunrise-mod check` | Pass |

In game, a probe mod (`boilerfix`, Create's and vanilla blocks only) with the rig of the boiler heater probe: a 2×2×3
tank with a steam engine, water from a roofed pool through a pump at 128 rpm (supply 64), one heater under it, changed
every 100 ticks. Read: the tank's `BoilerState` (`/data get block`) and the engine shaft's speed.

| Under the boiler | Main (`50ee0f0d`) | This branch |
|---|---|---|
| `campfire[lit=true]` | passive, 16 rpm | passive, 16 rpm |
| its `lit` set to `false` with `BlockUpdateFlags::CLIENTS` alone | passive, 16 rpm | idle, 0 |
| `campfire[lit=true]` by `/setblock` | passive | passive |
| `create:blaze_burner[blaze=kindled]` with no fuel (its first tick writes `smouldering`) | passive, not level 1 | passive, not level 1 |
| `magma_block`, then stone beside the tank and on it | passive | passive |
| `campfire[lit=false]` | idle | idle |

| Run | Result |
|---|---|
| Single player, this branch and main (`cargo sunrise-mod run --with`, headless) | The rows above |
| Dedicated server (`native-build --server-output`, `sunrise-server`, offline, port 25592), the probe on the server, twice | The rows above, the same each time |
| A separate client joined to it | `client::speed` of the engine's shaft 16 for a lit campfire, 0 for an unlit one, as the server |
| Server restarted with a lit campfire under the boiler, nothing rebuilt, the client joined again | Passive and 16 rpm from the first read, on the server and the client |

Review round (on `809ec6d3`), the probe run on to t=1980 with more rows, each read 80 ticks after its change:

| Under the boiler | Main (`809ec6d3`) | Before the review (`0bec7de1`) | This branch |
|---|---|---|---|
| The rows above | As above | As above | As above |
| `campfire[lit=true]`, then its `lit` set to `false` with `CLIENTS \| KNOWN_SHAPE` (no `updateShape` in Create either) | passive, 16 rpm | passive, 16 rpm | passive, 16 rpm |
| Stone beside the tank and on it, the campfire still unlit unseen | **idle, 0** | passive, 16 rpm | passive, 16 rpm (Create reads only from below) |
| `create:blaze_burner` fed (`BurnerState: {Fuel: 1, Remaining: 300}`): kindled, fading, then out | level 1 and 64 rpm, then passive and 16 | the same | the same: the burner's own write tells the tank at once |
| `campfire[lit=true]`, then a mechanical bearing under it turned by a creative motor: the campfire rides off | idle, 0 | **passive, 16 rpm with air under it** | idle, 0 |
| The motor taken away: the bearing stops and puts the campfire back | passive, 16 rpm | passive | passive, 16 rpm |

| Run | Result |
|---|---|
| Single player, this branch, main and the branch before the review (`run-BA1` to `run-BA3`) | The rows above. Reopened (`APIPROBE_KEEP`), this branch reads passive and 16 rpm from the first read |
| Dedicated server, this branch, port 25597, a separate client joined (`run-BA4`) | The same reads as single player. The client's `client::speed`: 64 while the burner burned, 16 after it, 0 with the campfire carried off, 16 once put back |
| That server restarted, nothing rebuilt, the client joined again (`run-BA5`) | Passive and 16 rpm from the first read, on the server and the client |

The port reads a burner's data as `BurnerState: {Fuel, Remaining}`, not Create's `fuelLevel` and `burnTimeRemaining`,
so the probe feeds it by the port's names. That is so on main too and isn't this branch's.

Another mod's heater whose heat changes with no state change shows the load rule in game; that runs with the boiler
heater API (branch `addon-api-heaters`): reopened, the build before this fix asked it again, this one keeps the saved
heat. No errors in the logs apart from the headless machine's (no narrator, no sound card).

## Addon API: machines over a belt or depot (branch `addon-api-belt-processing`), in game on Dev `814d486`

`create::api::processing::register_belt_processing(block, f)` makes another mod's block a machine over the belt
segment or depot two below it, as Create's press, deployer and spout are (`BeltProcessingBehaviour`). `f` gets a
`&mut ProcessingQuery` (the stack as the game holds it, the space, the block's position, the level, the host, `host_mut`
to change the machine's own state, and `locked`: `handleHeldItem` rather than `handleReceivedItem`) and answers
`Process::Pass`, `Hold`, `Remove` or `Process::convert(held, outputs)`. Checked against Create's source at the pin,
`b62e837`:

| Upstream (at `b62e837`) | What the port does for another mod's machine |
|---|---|
| `ProcessingResult` is `PASS`, `HOLD`, `REMOVE`; a conversion is the callback calling `handleProcessingOnItem` with a `TransportedResult`, and Create's press, spout and deployer then return `HOLD` | `Convert` stands for that pair. `Convert { held: None, outputs: [] }` removes the stack |
| `BeltInventory.handleBeltProcessingAndCheckIfRemoved`: a held stack asked with `handleHeldItem` (none there: unlocked); an arriving one with `handleReceivedItem`, unless `isBlocked`; `HOLD` puts it at the segment's centre plus 1/512, locked | As Create's own machines in the engine; another mod's block is asked once Create's subsystems found nothing over the space |
| `BeltInventory.applyToEachWithin(position, .51)`: a conversion reaches a stack only within .51 of the segment's centre; `heldOutput` goes back at the centre less 1/512; the outputs take its place | **Fixed:** a conversion of an arriving stack was dropped (only the hold counted); now it is applied within .51 of the centre and dropped beyond it, as Java's |
| `TransportedResult.didntChangeFrom`: one output equal to the stack, nothing held, changes nothing | **Fixed** on belts and depots: such an answer only holds the stack |
| `BeltPressingCallbacks.whenItemHeld`: fan processing cleared; outputs `copy()` with `locked = true` and angle 180 if upright else random; the rest (`left`) a `copy()`, unlocked, angle kept | **Fixed:** the held output was locked at a new angle; now it is unlocked with the stack's angle, and outputs are locked at 180 when upright. Fan progress cleared on both |
| `DepotBehaviour.tick`: `heldItem.locked = result == HOLD` | **Fixed:** a `Pass` for a held stack left it locked; a `Hold` also moved it to the centre. Now only the lock changes |
| `DepotBehaviour.applyToAllItems`: the held output, else the first output, becomes the held stack (`setCenteredHeldItem`); the others go into the output slots (`insertItemStacked`), the rest dropped half a block above | **Fixed:** with no held output the depot was left empty and every output went into the slots. The rule is now the engine's `depot::convert`; stacks are named with their components, so a named or enchanted output stacks only with its like |
| The stack a callback sees is the `TransportedItemStack`'s, with all its components | **Fixed:** a belt stack was rebuilt without its sequenced-assembly progress; now `belt_stack`, and outputs come back through `belt_name` |
| The callbacks change their machine's state as they answer (`BeltPressingCallbacks` calls the press's `start`; the spout and deployer set theirs) | Review: the function gets `&mut ProcessingQuery` with `host_mut()`; what it changes is in place before its answer applies. A depot answer is not applied if the depot no longer holds the stack it was asked about (Java's `applyToAllItems` would find no `heldItem`) |
| `TransportedItemStack` and the depot's `heldItem` hold any count | Review: a returned stack was cut to 255. Now split: on a belt into belt items of 255, each piece of `held` put back just before the centre and asked again (round 2: the pieces past the first went with the outputs, past the centre, and a held stack converted was never asked again; the engine's conversion now leaves a list held); on a depot into stacks of the item's stack size, which its slots hold (a bigger held stack was refused by the slot, so the whole conversion was lost), the rest with the outputs |
| `BeltBlock.onRemove` → `BeltBlockEntity.destroy` → `BeltInventory.ejectAll`: a belt broken by a machine over it, during its own tick, drops its items | Review round 2: in game the game tells Create of a mod's own write after the belt's turn, and the break drops the items written back (the old code too). A host telling it during the turn found them taken out for the turn and they were lost; the engine's `belt_turn_done` now drops them then, or keeps them in a controller rewritten during the turn |
| `ItemHandlerBeltSegment.insertItem` → `BeltInventory.canInsertAt` (the live `items` and `toInsert`) and `addItem` (`toInsert`, on from the next tick): a machine's callback can put a stack on the belt it is asked about | Review round 3: the belt's stacks are out of the world for its turn, so an insert from the callback checked an empty inventory, said it took the stack, and the stack was lost at the turn's end. Now the engine asks a machine with the belt as it stands (the stacks already moved, the one asked, those still to move and those waiting), the glue keeps that in the world while another mod's machine is asked, every insert onto the belt (`ITEMS`, a funnel, a chute, a side insert) checks against it, and what was put on waits to go on after the turn. The reviewer's suggestion was to refuse every insert during the turn; Create refuses only where a stack put on that segment from above is still within a block, so the port does that. Still apart from Java: while its machine is asked, the belt's own stacks are not there for `ITEMS` to read or take (documented) |
| A controller rewritten during its turn keeps its `BeltInventory`, `toInsert` included | Review round 3: the queued stacks of the turn (a conversion's held pieces and outputs) were dropped; now kept with the rest |
| A block acting as Create's press is Create's press (`acts_as`) | Review: `register_belt_processing` refuses it (`ActsAsCreate`), and `acts_as` refuses a registered machine |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main after #830 (`50ee0f0d`): 664 glue tests. New: a stack its machine puts on the belt in its turn waits to go on (the first put on, the next refused while it is still where it went on, nothing lost); a belt its machine breaks drops its items, told of the break after the belt's turn or during it; a registered block found and replaced; ids refused; a machine changes its own state as it answers, and the answer applies after; an answer for a stack the machine took out of the depot through `ITEMS` is not applied; a belt stack of 300 comes back as 255 and 45 held and the outputs; pieces of at most 255; `Process::convert`; `acts_as` and `register_belt_processing` refuse each other's blocks |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass: 1534 + 1. New: a machine is asked with the belt as it stands; stacks put on during the turn block and wait to go on; an insert during a belt's turn checks its stacks and waits for its end, and a controller rewritten in the turn keeps them; every stack a conversion leaves held is asked again as it arrives; a conversion as a stack arrives reaches it near the centre and only holds it farther out; a depot conversion holds the held output else the first, stacks the rest, drops what doesn't fit, and leaves an unchanged result alone |
| Old code | The new belt test with the fix taken out | Fails: the stack is held, not converted |
| Old code | The review's tests with the depot re-check taken out, and with the 255 clamp put back | Each fails: the `Hold` locks a stack that is gone; the belt gets 255 iron and the nugget, not 300 |
| Old code | Round 2: the held-pieces engine test with the second piece an output, as before; the belt-break tests with the items not dropped at the turn's end | The first fails (the 45 never asked again, as the reviewer's throwaway test found). Of the second, the one told during the turn fails (no diamond dropped); the one told after it, as the game does, passes |
| Old code | Round 3: the glue test without the belt as it stands, with and without the queue merged at the turn's end; the world test with round 2's turn end | Each fails: every insert said it took the stack (`[1, 1, 1, 1]`); without the merge the stack was lost; the world test lost the 2 gold put on in the turn |
| `create/` | `cargo sunrise-mod check` | Pass (`Made for 814d486`, the same warnings as main) |
| `tools/create-fuzz/rust` | fmt, clippy, `cargo test --locked` | Pass: 173 + 1 (its copies of the press, spout and deployer build the engine's conversion with a list held) |
| Probe mod (`belt-processing`) | `cargo sunrise-mod check --with create` | Pass |
| `tools/create-data/` | Not run: untouched | |

In game, single player (headless, `cargo sunrise-mod run --with` this branch's `create/`, its own game folder and Xvfb
display) and on a dedicated server (`native-build --server-output`, `sunrise-server`) joined by a separate client, with
a probe mod of one block, `energiser`, whose `mode` picks its answer: `press` holds an iron ingot 20 asks, then turns
one of it into 3 gold nuggets (the rest held, as the press leaves it), and passes anything else; `instant` turns an
arriving iron ingot into a nugget; `same` answers a conversion to the same stack; `relay` holds a stack 5 asks, then
hands it back as an output beside a gold nugget and passes after that. A 5-long belt facing east at -64 rpm with an
energiser over its middle segment, a hopper under its end into a chest and stone past it; a depot with an energiser
two above it; a second belt at -256 rpm with an `instant` energiser over its second segment, into its own chest. Each
phase drops an iron ingot (two for `press`) on the belt's start and on the depot:

| Phase | Belt | Depot | Dedicated server + client |
|---|---|---|---|
| `pass` | Asked once as it arrived; 1 iron in the chest | Asked as it arrived each tick, unlocked | The same |
| `hold` | Held at the middle, asked held each tick (171); chest empty | Locked, asked held (186) | The same |
| `remove` | Gone (and the ingot still held from `hold`); chest empty | Gone, `DepotState` empty | The same |
| `press`, two ingots | Held, converted at the 20th held ask (1 iron back + 3 nuggets), the nuggets asked once as held and passed, the iron held and converted again: 6 nuggets in the chest | 1 iron held + 3 nuggets out; then 3 nuggets held (the first output), passed and unlocked; slots `[nugget 3, nugget 3]` | The same |
| `instant` | Converted as it arrived; 1 nugget in the chest | A nugget held, passed, unlocked | The same |
| `same` | Held, asked held; the energiser removed at t=1250: let go, 1 iron in the chest | Locked, still an iron ingot | The same |
| `pass`, a named ingot | The query's stack had `minecraft:custom_name`; the chest got it, name kept | The same | The same |
| `pass`, glass over the belt's space, over the depot's 40 ticks in | Never asked (`isBlocked`); 1 iron in the chest | Asked as it arrived until the glass, then never | The same |
| `relay`, a transitional item (`create:incomplete_precision_mechanism`, `create:sequenced_assembly` step 1, progress 0.067) | Asked with the component; held 5 asks, handed back with a nugget, both passed: the chest got the item with its `id`, `step` and `progress` and the nugget | Held, then the item held again (the first output) with its component and the nugget in a slot; passed and unlocked | The same |
| `instant` on the 256 rpm belt (0.533 of a block a tick, past .51) | Asked as it arrived, answered `Convert`, but too far from the centre: only held. The next tick, asked held, converted; the nugget passed: 1 nugget in that chest | | The same |
| Survival: the energiser placed by a player's hand (`sunrise-ctl place`, a stone beside the space to place against), its default `mode=pass` | Placed at t=2213; the ingot dropped then asked once and passed: 1 iron in the chest | | The same, placed by the client that joined (not an operator) |
| `hold`, then reopened / server restarted with the world kept | Asked held from the first tick, the ingot still at the middle | Locked, asked held | The same; the client that rejoined sees the ingot at the middle |
| Review: `charge` holds an iron ingot and sets its own block to `mode=charged` through `host_mut`; `charged` turns it into a nugget and sets `mode=charge` back | Held, then converted the next tick; the mode flipped both times (`set_block` `Ok(true)`); 1 nugget in the chest | The same: the nugget held, then passed | The same |
| Review: `take` takes the depot's stack out through its `ITEMS` handler, then answers a nugget for it | | Took 1 iron; no nugget: the answer was not applied, the depot empty | The same |
| Review: `heap` answers 300 iron held and a nugget, once | Converted as the ingot arrived: 255 and 45 iron held just before the centre, each asked again as it arrived and passed, and the nugget out, all passed on and queued at the belt's end (the hopper replaced by stone); the hopper drained them into the chest after | 64 iron held, 64, 64, 64 and 44 iron and the nugget in the output slots: all 300 kept | The same |
| Review: then `hold`, reopened / restarted | The belt's stacks of 255 and 45 came back and went on into the chest | Locked, asked held from the first tick | The same |
| Round 3: `put`: the belt rebuilt; the machine holds an iron ingot 3 asks and passes it at the 4th, each time putting a diamond on its own segment through the belt's `ITEMS` | The first put on (`Ok(1)`), the next three refused (`Ok(0)`) while it waited behind the held ingot; once the ingot passed, the diamond was asked as it arrived and went on: 1 iron and 1 diamond in the chest. On the branch before this round every insert said `Ok(1)` and the chest got only the iron: 4 diamonds lost, as the reviewer found | | The same, every phase before it too; the client never asked |
| Round 2: `break`: the belt rebuilt with 5 diamonds on it; the machine sets its own segment to air through `host_mut` as it holds them | The belt broke (its ends shafts, the rest air); the 5 diamonds dropped, thrown along the belt into the hopper past its end: 5 in the chest, none lost. The same on the branch before this round: the game tells Create of the write after the belt's turn | | The same |
| The client | | | Never asked: processing runs on the server |

No loose items were left in any phase, and no errors in the logs apart from the headless machine's (no narrator). The
probe's block has no texture of its own, so the checks are the logged asks and reads. Logs in `create-api-probes`:
`run-V3-belt-sp.log`, `run-V4-belt-sp-reopen.log`, `run-V5-belt-ds-server.log`, `run-V5-belt-ds-client.log`,
`run-V6-belt-ds-restart-server.log`, `run-V6-belt-ds-restart-client.log`; the `relay`, 256 rpm and survival phases
in `run-V7-belt-sp-extra.log` (and `-placer.log`), `run-V8-belt-sp-extra-reopen.log`,
`run-V9-belt-ds-extra-{server,client,placer}.log` and `run-V10-belt-ds-extra-restart-{server,client}.log`;
screenshots `belt-sp-reopen.png`, `belt-ds-held.png`, `belt-ds-restart.png`. The review's phases:
`run-X2-belt-sp-review.log` (and `-placer.log`), `run-X3-belt-sp-review-reopen.log`,
`run-X4-belt-ds-review-{server,client,placer}.log`, `run-X5-belt-ds-review-restart-{server,client}.log`, screenshot
`belt-ds-review.png` (the 255 and 45 stacks queued on the belt). `run-X1-belt-sp-review-depot-heap-dropped.log` is the
first run, in which the depot's slot refused a held stack of 255 and the conversion was lost; that found the depot's
stack-size split. Round 2: `run-Y1-belt-sp-break-old-code.log` (the `break` phase on the branch before round 2),
`run-Y2-belt-sp-round2.log`, `run-Y3-belt-ds-round2-{server,client,placer}.log`; the `heap`, `hold` and `break` phases
alone through the probe's `APIPROBE_SHIFT`, on the server every phase. Round 3: `run-Z0-belt-sp-put-old-code.log` (the
`put` phase on the branch before round 3), `run-Z1-belt-sp-put-round3.log`, `run-Z2-belt-ds-round3-{server,client,placer}.log`.
The first server try (`run-Z2-belt-ds-round3-crashed-first-try/`) stopped at t=1604, in the `pass` phase: Sunrise's
watchdog found one tick of 60 s, in its own mob ticking (`parked_guest_view` under `tick_creatures`, no Create or probe
frame), after a minute of "Can't keep up" with the machine's load near 10 from other work; the fresh run after it went
through every phase.
Earlier runs `V0` to `V2` fixed the
probe's rig (a motor turning the belt the wrong way, then a hopper too slow for an open end), and `W0`, `W1` the
probe's extra phases (a `relay` that started again each time the depot let the stack go, as Java's depot would ask it
too; the stone to place against out of the player's sight), not the branch.

Not tried in game: a contraption carrying the probe's block.

## Heat under a basin from any block's `blaze` property (branch `fix/basin-heat`)

`BasinBlockEntity.getHeatLevelOf` takes `BlazeBurnerBlock.HEAT_LEVEL` from any block state that has it, then a
`#create:passive_boiler_heaters` block that `BlockHelper.isNotUnheated` says is not out (an unlit campfire). The port
read heat only through its own state table, so a heater from another mod gave a basin no heat.

The rule is now `create_engine::basin::heat_of` (with `not_unheated`), and the glue reads the `blaze` property of any
block and a campfire's `lit` only on `#minecraft:campfires`. `Heat::from_name` is shared with the kinetic part table
and the fan catalyst read, and `not_unheated` now also serves the boiler heater lookup, which read `lit` on any
passive heater and ignored a `blaze=none`. A `blaze` property whose values are not Create's heat levels is not
`HEAT_LEVEL` (`hasProperty` is false), so it is read as none and a passive heater with it smoulders. Nothing else
reads a basin's heat (`getHeatLevel` feeds only `BasinRecipe.apply`'s `HeatCondition`), and no other mod's block can
act as Create's blaze burner (`acts_as` takes kinetic blocks and machines), so the property is the only way in.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --locked --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (636 glue tests: the basin's three new tests place a non-Create block with `blaze`, a tagged campfire, and a tagged block whose `blaze` has other values in a test level; the boiler's reads a passive heater's `blaze` and a campfire's `lit`) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1522 engine tests: 2 new for `heat_of`/`not_unheated` and `Heat::from_name`'s round trip) |
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |

With main's `basin_heat` and `boiler_heater` put back, three of the four glue tests fail; the fourth (another
mod's own `blaze` values) passes on both, as a guard.

In game on Dev `814d486`, the probe `create-api-probes/basin-heat`: `apiprobe:liquid_burner` has Create's `blaze`
property and `apiprobe:stove` a `lit` (no campfire); the world pack `apiprobe_tags` puts both in
`#create:passive_boiler_heaters`. Six mixers at 64 rpm over basins over a liquid burner, copper and zinc dropped
in each (cobblestone in one), and a 2x2x3 boiler with one engine whose heater changes every 100 ticks; the
basins' contents, the tank's `BoilerState` and the engine shaft's speed are read from the server.

| Under the basin / boiler | Java | Main | This branch: single player, reopened, dedicated server, server restarted |
|---|---|---|---|
| Basin: `blaze=kindled` | brass | none | 2 brass ingots |
| Basin: `blaze=seething`, cobblestone | lava (superheated) | none | 50 mB lava |
| Basin: `blaze=none`, then `kindled` and two more ingots | none, then brass | none | none, then 4 brass ingots |
| Basin: `blaze=fading` | brass | none | 2 brass ingots |
| Basin: `blaze=smouldering` | none | none | none |
| Basin: `blaze=seething` | brass | none | 2 brass ingots |
| Boiler: `stove[lit=false]` (tagged, no campfire) | passive | none | passive, 16 rpm |
| Boiler: `stove[lit=true]` | passive | passive | passive, 16 rpm |
| Boiler: `campfire[lit=false]` | none | none | none |
| Boiler: `campfire[lit=true]` | passive | passive | passive, 16 rpm |
| Boiler: `liquid_burner[blaze=none]` (tagged) | none | passive | none |
| Boiler: `liquid_burner[blaze=kindled]` (tagged) | passive | passive | passive, 16 rpm |

Reopened in single player and restarted on the server (the probe building nothing), the basins kept their results
and the boiler read passive at once. The dedicated server was a `native-build --server-output` export run by
`sunrise-server` (offline, port 25592), the pack in the world's `datapacks/` before its first start, joined by a
separate client with its own game folder and control socket (it drew the rig). No errors in either log beyond the
headless machine's (no narrator library). Logs in `create-api-probes`: `basin2-fix-sp.log`,
`basin2-fix-sp-reopen.log`, `basin3-main-sp.log`, `basinds-server-1.log`, `basinds-server-2.log`.

## A noOcclusion block shows the faces of its neighbours (branch `fix/track-occlusion`)

`AllBlocks.TRACK` is `noOcclusion`, but the port's declaration occluded, so the track's flat collision box hid
the top face of the block under it: from above the ground showed through between the ties, while from below the
track was solid.

`tools/create-data` declared `occludes: false` from `noOcclusion` only for blocks with no shapes of their own, so
every shaped `noOcclusion` block still occluded. The rule is now unconditional, and a dyed sail's family chain
(`DYED_SAILS`, which no literal block name marks) is read by name. The tool also missed the `noOcclusion` that five
`BuilderTransformers` methods set in Create's chains (`bogey`, `copycat`, `beltTunnel`, `bell` and `packager`); it
now reads them as it read `encasedShaft`, `bearing` and `mechanicalPiston`. The packagers', redstone requester's,
factory gauge's, chain conveyor's and chutes' own `occludes` rules are now the general rule (their declarations are
unchanged). `create/data` is regenerated from Create at `b62e837`: thirty-eight declarations become non-occluding
besides `track`: `andesite_door`, `brass_door`, `copper_door`, `framed_glass_door`, `train_door`,
`crushing_wheel`, `crushing_wheel_controller`, `fake_track`, `flywheel`, `glass_fluid_pipe`, `mechanical_press`,
`package_frogport`, `sail_frame`, `weighted_ejector`, all sixteen sails, `small_bogey`, `large_bogey`,
`copycat_step`, `copycat_panel`, `andesite_tunnel`, `brass_tunnel`, `peculiar_bell` and `haunted_bell`.

Every declaration was compared with Create's chain at `b62e837` (`noOcclusion` in the chain, in a
`BuilderTransformers` method, or from the vanilla block it copies, and `noCollission`, which sets it too): every
block Create makes `noOcclusion` is now non-occluding. The other way round was already so on main and is left as
it is: `shaft`, `powered_shaft`, `cogwheel`, `large_cogwheel`, `metal_girder`, `metal_girder_encased_shaft`
(`iron_chain`'s template), `clipboard`, `placard` (`lever`'s), `minecart_anchor` (`glass`'s) and `train_trapdoor`
(`iron_trapdoor`'s) inherit their template's non-occlusion where Create's occlude, and `mechanical_saw` and
`mechanical_drill` are declared full cubes that don't occlude in place of Create's 12 px casing. No face those
blocks would hide in Create was found that can be seen (their shapes leave the face beside them partly open, or cover it themselves), so this change leaves them.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --locked --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (632 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1520 engine tests) |
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked` | Pass (67 tests) |
| `tools/create-data/` | `run --locked -- compile --create <Create at b62e837> --out ../..`, then `registry --out ../../create --check` | The committed `create/data` unchanged; registry check passes |

The tool's tests: one reads the five transformers' chains as Create writes them (and a shaft's, which occludes),
one calls the declaration for a shaped `noOcclusion` block and a dyed sail and reads nine committed declarations
(one for each way Create sets it). Both fail on the code before this change.

In game on Dev `814d486`, the probe `create-api-probes/occlusion` (each block at y=201 over red concrete, the
camera straight down from 5 blocks above), driven with `sunrise-ctl`; red pixels of the concrete in the 90x90 px
under the camera:

| Block over the concrete | Main (single player) | This branch (single player) | This branch (dedicated server + remote client) |
|---|---|---|---|
| `track[shape=zo]` | 0 | 2832 | 2832 |
| `copycat_panel[facing=up]` of glass | 0 (the sky shows through the glass) | 4622 | 4622 |
| `sail_frame[facing=up]`, `glass_fluid_pipe[axis=y]`, `peculiar_bell` | 3547, 2720, 2892 | the same | the same |
| `minecraft:rail` (control, vanilla `noOcclusion`) | 2616 | 2616 | 2616 |
| `minecraft:oak_slab` (control, occludes) | 0 | 0 | 0 |

The sail frame's, pipe's and bell's shapes don't cover the concrete's top face, so they hide nothing either way.
(A red sail was also placed; its own red cloth makes its count meaningless.) The dedicated server was a
`native-build --server-output` export run by `sunrise-server` (offline, port 25591), joined by a separate client
with its own game folder and control socket, made an operator from the console; no errors in its log. Logs in
`create-api-probes`: `run-occ-fix-sp.log`, `run-occ-main-sp.log`, `run-occ-ds-server.log`.

## Addon API: per-face ratios and chain drives (branch `addon-api-ratios`), in game on Dev `814d486`

`create::api::kinetics` gets `Rotation::Faces` (built with `Rotation::faces(|from, to| ratio)`), a ratio for every
pair of source and output faces, and `KineticPart::with_chain(Chain::new(along, positive, negative).with_modifier(m))`,
which makes a part a chain drive. Checked against Create's source at the pin, `b62e837`:

| Upstream (at `b62e837`) | What the port does for another mod's part |
|---|---|
| `RotationPropagator.getRotationSpeedModifier`, connected by axis: `getAxisModifier(from, d)` times the inverse of `getAxisModifier(to, d.opposite())`, 0 staying 0 | `Faces` is a `getAxisModifier` of the mod's own: `ratios[source][face]`, the source face passing 1, a face with ratio 0 not connected. A part with no source yet passes 1 on every face, as Create's (`hasSource() \|\| isSource()`) |
| `getAxisModifier` for `GearboxBlockEntity` and `SplitShaftBlockEntity` | Unchanged (`Gearbox`, `Split`); a test shows a face table that says what a gearbox says turns everything as `Gearbox` does |
| `fromBlock instanceof ChainDriveBlock && toBlock instanceof ChainDriveBlock`: `areBlocksConnected(stateFrom, stateTo, direction)` from the source's side, then `ChainDriveBlock.getRotationSpeedModifier` (`fromMod / toMod`) | A part with a `Chain` is a chain drive to the engine, Create's or not: the faces its chain reaches, its modifier over theirs. A modifier not above 0 counts as 1 (`ChainGearshiftBlockEntity.getModifier` is 1 to 2) |
| `ChainDriveBlock.updateShape` / `getStateForPlacement`: a neighbour `instanceof ChainDriveBlock` joins the chain | **New:** Create's own drives and gearshifts read another mod's chain part as a drive in their chain (its `positive`/`negative` as `START`/`MIDDLE`/`END`), and are told on every change of its block and on `refresh` (`updateNeighbourShapes`), not on a load or a write with `UPDATE_KNOWN_SHAPE` (review round below). They never write the other mod's block state: that is its mod's |
| `KineticBlockEntity.addPropagationLocations`, `propagateRotationTo` | Not offered: no started port needs a link past a part's neighbours. Create Connected's cross connector forwards through a block with no block entity by that mod's own `IConnectionForwardingBlock` (not in Create at any revision); not offered either. The guide says so |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main after #831 (`a4d35484`): 631 glue tests. New: a face table built from every pair; an addon six-way gearbox turning Create's shafts at 8 and 32 from a 16 RPM motor (`face_speed` too); a chain modifier not above 0 counting as 1; `create:part` round trips of a face table and a chain, and refusals of incomplete or out-of-range ones (35 or 37 ratios, NaN, past the limit, a missing key, a bad axis, a modifier of 0 or below) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass: 1519 + 1. New: face-table ratios (each pair, as a gearbox, scaling the speed past it); another mod's chain read as the drive state it stands for; another mod's drive read but never reshaped; Create's drive taking another mod's drive into its chain (it starts its chain toward it, turns at the addon's modifier over its own, keeps the chain while a drive is beside it, and is alone again once the part goes); an addon drive loading with its chunk leaving a saved chain as it was; Create's drive wrenched beside another mod's drive joining its chain (`ChainDriveBlock.updateAfterWrenched`) and turning at its speed, the addon left as it was |
| Old code | The new world test, on main (`a4d35484`) with only the test added | Fails: Create's drive is left alone (`[]` shape changes) beside another mod's chain part |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build`, `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| Probe mod (`ratios`) | `cargo sunrise-mod check --with create` | Pass |
| `tools/create-data/` | Not run: untouched | |

In game, single player (headless, `cargo sunrise-mod run --with` this branch's `create/`, its own game folder and Xvfb
display) and on a dedicated server joined by a remote client, with a probe mod of four blocks, each driven by a
creative motor at 16 RPM facing east: a six-way gearbox (half speed out of the face opposite its source, twice out of
the other four), a parallel gearbox (`[axis=y]`: a face on the source's side of its axis turns as it does, one on the
other side turns back), a freewheel (`[facing=east]`: from its input the output turns as it does; from its output the
input not at all) and a chain drive (about x, its chain along z, `part` from its state, `modifier` from its block
entity's data, 1 until set):

| Check | Single player | Dedicated server + client |
|---|---|---|
| Six-way gearbox, shafts on all five other faces | East shaft 8, up, down, north and south 32; `face_speed` east 8, up and north 32 | The same |
| Parallel gearbox, shafts east, north, south | East -16, north 16, south -16 (Create's gearbox: -16, -16, 16) | The same |
| Freewheel driven from its input / from its output | The output shaft at 16 / the input shaft at 0 while the freewheel turns at -16 | The same |
| The probe's drive (`part=start`) placed, then Create's encased chain drive south of it | Create's took `part=end`, turned at 16, a shaft east of it too | The same |
| The probe's modifier set to 2 (`refresh`) | Create's drive and its shaft at 32, the probe's at 16. At the refresh's tick both drives read 0, as the part reattaches; 20 ticks later the new speeds | The same |
| The probe's drive removed | Create's back to `part=none`, stopped | The same |
| Create's drive placed first, then the probe's (`part=start`) beside it | Create's took `part=end`, at 16 | The same |
| Create's drive driven by the motor, the probe's (`part=end`) beside it with a shaft | Create's took `part=start`; the probe's and its shaft at 16 | The same |
| The client (`client::face_speed`, `client::speed`) | Six-way W 16, E 8, U 32; parallel W 16, E -16, N 16, S -16; freewheel from its output E -16, W 0; Create's drive 32 after the modifier change, 0 once the probe's went | The same, on the remote client |
| Saved and reopened (single player) / server stopped and started again with the world kept | Every speed and drive state above came back as it was, nothing rebuilt | The same; the client that joined the restarted server read the same faces |

No errors in the logs other than the headless machine's (no narrator library, no sound device). The probe's blocks
have no textures of their own and the player fell from the rig, so screenshots show nothing; the checks are the API's
reads and `execute if block` results in the logs. Logs in `create-api-probes`: `run-T0-ratios-sp-first.log`,
`run-T1-ratios-sp.log`, `run-T2-ratios-sp-reopen.log`, `run-T3-ratios-ds-server.log`, `run-T3-ratios-ds-client.log`,
`run-T4-ratios-ds-restart-server.log`, `run-T4-ratios-ds-restart-client.log`. Run again after the rebase onto main
(8050787c): single player, reopened, dedicated server with a remote client and server restart
(`run-T5-ratios-sp-rebased.log`, `run-T5b-ratios-sp-rebased-reopen.log`, `run-T6-ratios-ds-rebased-server.log`,
`run-T7-ratios-ds-restart-rebased-server.log`, `run-T7-ratios-ds-restart-rebased-client.log`); every probe line matched
the earlier runs' line for line.

Not tried in game: how Create's drive is drawn beside another mod's drive (its block state is right; nothing was
looked at), survival placement of the probe's blocks (`/setblock` only), and a contraption carrying either.

### Review round (#832)

Ola's review, each point against Create at `b62e837`:

| Point | Upstream | Change |
|---|---|---|
| A chain along the part's own axis | `ChainDriveBlock.getConnectionAxis` is always one of the two other axes | `engine_part` drops such a chain (the part is no chain drive); `create:part` with one is a broken save and the part is refused. Guide and rustdoc say so |
| `Chain` grows without breaking mods | | `Chain` is `#[non_exhaustive]`, built with `Chain::new(along, positive, negative)` and `.with_modifier(m)` (1 by default) |
| The modifier's range | `ChainGearshiftBlockEntity.getModifierForSignal`: 1 with no signal, else `1 + (signal + 1) / 16` | Rustdoc and guide name 1 to 2 as Create's range; any value above 0 up to `FIGURE_LIMIT` still works |
| A `ChainAxis` that isn't a byte | | Refused, as a bad axis is (a missing one is still no chain) |
| The order of `Faces` | `Direction.get3DDataValue` | Named in the rustdoc and the guide: Down 0, Up 1, North 2, South 3, West 4, East 5 |
| Reshaping when the part loads | Nothing reshapes on a chunk load; `Level.setBlock` → `updateNeighbourShapes` → `updateShape` on every state change, skipped with `UPDATE_KNOWN_SHAPE` (a contraption taking blocks) | A load (`block_entity_on_load`) now sets the part quietly (`set_addon_part_quietly`): Create's drives keep the chain they were saved with, even a save that doesn't agree with itself. Every other change of the block, and `refresh`, tells Create's drives beside it, the part's chain changed or not, unless the write has `UPDATE_KNOWN_SHAPE`. Before, they were told only when the part's chain changed, and on a load too |

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings`, the same for `-p create-engine` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass: 632 glue tests. New: a chain along the part's own axis dropped (every pair of axes), `Chain::new`'s defaults; `create:part` refusing a `ChainAxis` that is an int, short or float, or the part's own axis. The round trip now uses a chain along z on an x shaft (it used one along x, which Create can't have) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass: 1520 + 1. New: a save whose addon chain reaches Create's lone drive loads as it was; a change to the addon's block with the same part then starts Create's chain; a write with `UPDATE_KNOWN_SHAPE` leaves it; a change to an addon block that is no drive ends the chain toward it (`updateShape`'s non-drive branch). The load test now loads quietly and checks that a placement of the same whole chain changes nothing |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build`, `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| Probe mod (`ratios`) | `cargo sunrise-mod check --with create` | Pass |
| `tools/create-data/`, `tools/create-fuzz/` | Not run: untouched | |

In game, the probe gained two rigs, and its chain drive is built with `Chain::new(...).with_modifier(...)`:

- z=24..26, a mixed chain: Create's adjustable chain gearshift (driven by the motor) and encased chain drive placed
  first, then the probe's drive (`part=middle`) between them. At t=200 a redstone staircase gives the gearshift a
  signal of 14, at t=300 a redstone block on it 15, at t=400 none.
- z=28, a face-ratio gearbox under load: the probe's generator (16 RPM, a capacity per RPM from its block entity, 10
  until set), the probe's `ratio_gearbox` (twice the speed out of the face opposite its source), Create's mechanical
  drill (4 SU per RPM). At t=200 the capacity becomes 6, at t=300 10 again.

| Check | Single player | Dedicated server + client |
|---|---|---|
| Mixed chain placed | The gearshift took `part=start`, Create's drive `part=end`; all three at 16 | The same |
| Gearshift signal 14 (modifier 1.9375) | The probe's drive and Create's at 31, the gearshift at 16 | The same |
| Signal 15 (modifier 2) / none | 32 / 16 again | The same |
| Drill through the ratio gearbox, capacity 160 | The drill at 32, the gearbox and generator at 16; 128 of 160 SU | The same |
| Capacity 96 | Overstressed, as in Create (the drill's 4 SU per RPM at its own 32: 128; at 16 it would be 64), all at 0 | The same |
| Capacity 160 again | The drill back at 32, not overstressed | The same |
| The client | Gearshift chain 31, 32, 16; the drill 32, overstressed `true` at capacity 96, then `false` | It joined at t=400, so saw the last phase (16; the drill 32, `false`). After the restart, with the world kept, changed live: a redstone block on the gearshift gave 32 on the probe's drive and Create's; Create's mechanical press in the drill's place (8 SU per RPM: 256 at 32, over 160, but 128 at 16, under it) read 0 and overstressed `true`; the block gone and the drill back, 16 and 32, `false` |
| Reopened / restarted with the world kept | The chain's `start`/`end` and 16s, the drill at 32 with 128 of 160 (the capacity kept in the block entity), nothing rebuilt | The same, on the server and the client that joined it again |
| The earlier rigs | Every line as before: six-way, parallel gearbox, freewheels, the three chains | The same |

Logs in `create-api-probes`: `run-U4-ratios-sp.log`, `run-U5-ratios-sp-reopen.log`, `run-U6-ratios-ds-server.log`,
`run-U6-ratios-ds-client.log`, `run-U7-ratios-ds-restart-server.log`, `run-U7-ratios-ds-restart-client.log`.

## Backtanks by `#create:pressurized_air_sources` (branch `fix/backtank-tag`)

`BacktankUtil`'s supplier takes every armour stack whose item is in `#create:pressurized_air_sources`, so other
mods' backtanks breathe, pay for tools and count for the netherite diving set like Create's. The port matched only
Create's two item ids. Fire resistance now comes from the stack's `minecraft:damage_resistant` component with
`types` `"#minecraft:is_fire"` (what `fireResistant()` becomes on this version), as `NetheriteDivingHandler` reads
`DataComponents.FIRE_RESISTANT`. An air-using tool's bar is `BacktankUtil.getBarWidth`'s: each worn tank with air
gets its own width and they are averaged (an empty tank no longer pulls it down), in
`create_engine::equipment::bar_width`. The set's legs and boots check the same fire-resistant component in their
slot, as `NetheriteDivingHandler.isNetheriteArmor` does; its helmet is still Create's own, as no API names an
addon's diving helmet.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (775 glue tests: 1 new for `resists_fire`) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1617 + 1 engine tests: 1 new for `Tank::worn`, 1 for `bar_width`) |
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |

In game on Dev `814d486` (single player, driven with `sunrise-ctl`; a world datapack adds
`minecraft:netherite_chestplate` and `minecraft:leather_chestplate` to `#create:pressurized_air_sources`):
- Underwater in survival with `create:copper_diving_helmet`: `create:copper_backtank` pays (900 -> 896 in 80 ticks,
  player air stays 300) both before and after `/reload`; tagged `minecraft:netherite_chestplate` pays (900 -> 896 in
  80 ticks, player air stays 300); untagged `minecraft:diamond_chestplate` is ignored (stays 900, player air drains
  300 -> 241 in 60 ticks).
- Full netherite diving set in lava in survival (`create:netherite_diving_helmet` + legs + boots): `create:netherite_backtank`
  and tagged `minecraft:netherite_chestplate` keep health at 20.0 over 80 ticks while draining air (900 -> 896), and
  `minecraft:diamond_leggings[minecraft:damage_resistant={types:"#minecraft:is_fire"}]` also keeps health at 20.0.
  Non-fire `minecraft:damage_resistant={types:"#minecraft:is_explosion"}` on either a tagged leather chestplate
  (health 10.6 in 60 ticks) or diamond leggings (health 14.0), `minecraft:netherite_leggings[!minecraft:damage_resistant]`
  (health 14.4), and an empty `create:netherite_backtank` (health 13.5) all burn as expected.
- Tool payment with tagged `minecraft:netherite_chestplate` in survival: firing `create:potato_cannon` drains air
  (900 -> 896) with 0 tool wear; breaking dirt with `create:extendo_grip` drains air (900 -> 899) with 0 tool wear.
- Not looked at in game: the rendered tool bar's per-tank average pixel width (covered by the engine test).

## Addon API: `acts_as` for Create's kinetic machines (branch `addon-api-machines-kinetic`), in game on Dev `814d486`

`create::api::blocks::acts_as` takes five more Create blocks: the mechanical press, mixer, drill, harvester and
plough. Checked against Create's source at the pin, `b62e837` (`mc1.21.1/dev`; first read at `1526635`, which differs
from the pin in none of the code below: of the files these checks read, only the basin's output stack limit changed,
and a `@Nullable` annotation in `Contraption` is spelled with its import instead of its full name),
each place that tests these blocks:

| Upstream check (at `b62e837`) | Kind | What the port does for a block acting as Create's |
|---|---|---|
| `DrillBlock.PlacementHelper` (`AllBlocks.MECHANICAL_DRILL::isIn` / `::has`, `DrillBlock.java:170`, `:175`) | exact | Nothing: the port has no drill placement helper at all (older gap, below) |
| `BlockMovementChecksImpl.isNotSupportiveFallback`: `AllBlocks.MECHANICAL_DRILL.has` (`:344`) | exact | Not Create's drill: it pushes the block it faces, as upstream's subclass (was so already, by name; the draft's guide said the opposite and is fixed) |
| `isNotSupportiveFallback` and `isBlockAttachedTowardsFallback`: `instanceof AttachedActorBlock` (`:355`, `:304`) | class | **Fixed:** a harvester or plough hangs on to the block behind it and pushes nothing in front. Before, read by name, it did neither, so it rode a contraption only when glued. (`:355` leaves out `AllBlocks.MECHANICAL_ROLLER` alone, so a roller of another mod must not read as Create's roller there when rollers come: noted at `class_name`) |
| `AttachedActorBlock.getStateForPlacement`: `instanceof AttachedActorBlock` behind the clicked face (`:75`) | class | Nothing: the port's placement never copies that facing, for Create's own either (older gap, below) |
| `MovementBehaviour.canBeDisabledVia`: `new ItemStack(block)` (`:59`), matched by `ContraptionControlsMovement.isSameFilter` (`:44`) | the block's own item | **Fixed:** contraption controls turn the block off by its own item, not Create's. A block with no item has the empty stack, which no filter names: only controls without a filter turn it off (it fell back to Create's item before the review) |
| `ContraptionControlsBlockEntity`'s filter: `#create:contraption_controlled` (`:56`) | tag | **Fixed:** the filter takes any item in the tag. It was a fixed list of Create's 23, which refused every other mod's. A mod can't add to the tag in Sunrise (`API_GAPS.md`); a datapack can |
| `Contraption.containsBlockBreakers`: the actor's `MovementBehaviour` is a `BlockBreakingMovementBehaviour` or `HarvesterMovementBehaviour` (`:1506`) | behaviour | As Create's: the advancement's check (`advancements.rs`, `breakers`) reads the engine's facts for the state, which for a block acting as Create's are Create's block's |
| `ContraptionCollider.isCollidingWithWorld`: a breaker that `canBreak`, or a harvester that can harvest, isn't stopped by the block there (`:689`, `:694`); `BlockBreakingMovementBehaviour.damageEntities` | behaviour | As Create's: by the actor's kind, which is Create's block's (`breaker_clears`, engine `actors`) |
| `MechanicalMixerBlock implements ICogWheel` (`:23`) | interface | As Create's: the kinetic parts are Create's mixer's, a small cog with no shaft. In game the probe's mixer was driven by a cogwheel beside it |
| `AllBlockEntityTypes`' `validBlocks` for the press, mixer and drill (`:723`, `:730`, `:619`) | registration | The block brings its own block entity type, and `acts_as` gives that type what Create gives its own |
| `BasinBlockEntity`: `instanceof MechanicalMixerBlockEntity` (`:268`), `BasinOperatingBlockEntity` (`:498`); `BasinBlock` likewise (`:74`) | block entity class | The same as Create's (the glue reads the block's Create facts). In game the probe's press compacted in a basin and its mixer mixed |
| `PressingRecipe.addRequiredMachines` (`:61`), JEI catalysts, advancements' icons, ponder tags, recipe generation, `RemapHelper`, game tests | display or data | Not ported, or not about the block in the world |

Also in this branch: a contraption keeps a block's own `Items` key when the block acts as Create's and its block entity
has no item slots (the #818 review's first condition for machines). Before, `Items` was dropped for every block on a
contraption.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main after #829 (`d5494c14`): 627 glue tests, 5 new (an alias's own `Items` key on a contraption; every state of the five machines acting as Create's; a machine with other properties than Create's refused; harvester, plough and drill movement checks; an actor's own item, an actor with no item, and the tagged filter). The movement checks and the actors' items fail on the code before the fixes |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` fmt and clippy | Pass: 1511 + 1. Two new (another mod's actor is turned off by its own item; one with no item only by controls without a filter); one removed with the fixed list it checked |
| `tools/create-data/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests) |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build`, `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| Probe mod (`machines`) | `cargo sunrise-mod check --with create` | Pass |

Single player, headless (`cargo sunrise-mod run --with` this branch's `create/`, a game folder of its own on Xvfb),
with a probe mod whose five blocks (stone-textured, with a property of their own, `oxidation=weathered`) act as the
five machines, each beside Create's own:

| Check | Result |
|---|---|
| `acts_as` for the five, and for `create:deployer` | `Ok(())` for each; the deployer `Err(Unsupported)` |
| A press (64 rpm) over an iron ingot on the ground | An iron sheet, the same as Create's press beside it |
| A mixer (64 rpm) over a basin with andesite and an iron nugget | Andesite alloy, the same as Create's |
| A bearing turning a glued column of planks with a harvester and a plough outside the glue, and two drills | Every actor rode, the probe's harvester and plough included (they hang on to the planks). The harvesters harvested the wheat they passed, as Create's did |
| `/create_debug controls` with Create's drill as the filter on each bearing | On the probe's bearing, Create's drill stopped and the probe's drill went on breaking stone; on Create's, both drills stopped |
| The bearings stopped | Every block came back as itself, turned a half turn, with `oxidation=weathered` |
| Save, quit and reopen | The probe's blocks kept their states; the mixers made a second alloy, and the presses pressed fresh ingots |
| The client | Create's press head is drawn under the probe's press, as under Create's |

No errors in the log, other than the missing narrator library of a headless machine. A first run had a wrong rig
(ingots two blocks under the presses, 16 rpm mixers, glue from an air corner): Create's own machines failed there in
the same way. A mixer idles under medium speed, as in Create (`MechanicalMixerBlock`).

A second probe pass (same branch, `d2af0cf6`) added three rigs, in single player and on a dedicated server:

- Pistons: `create:mechanical_piston[facing=east]` at x=20, y=200, three extension poles behind it and a creative motor
  `[facing=down]` on top (16 rpm, extending), pushing a drill or a plough facing east at x=21. Drills with stone at
  x=22 (the probe's at z=20, Create's at z=22); ploughs over dirt at x 21–26, y=199 (the probe's at z=26, Create's at
  z=28). `gamerule random_tick_speed 0`, so that farmland left dry doesn't go back to dirt on its own.
- Contraption controls on a bearing at (6, 200, 20): planks y 201–203, Create's drill at y=201 and the probe's at y=202,
  both facing out, the controls on top, glued; stone where each drill's head reaches. A player clicks the controls'
  filter slot holding the probe's drill item, a motor starts the bearing, and `/create_debug controls 6 200 20 block`
  toggles the actors the controls' own filter names.
- The tag: a world datapack (`datapacks/apiprobe_tags`) adds `apiprobe:copper_drill` to `create:contraption_controlled`.
  A mod can't add to `create:` tags in Sunrise: `cargo sunrise-mod check` refuses the probe's `data/create/tags/...`,
  and with `namespaces = ["create"]` in its `sunrise-mod.toml` the check passes but the game won't start ("mod
  apiprobe claims namespace create, which is the primary namespace of mod create"). Recorded in `API_GAPS.md`. (The next
  round replaced the datapack step with `create::api::contraptions::controlled`, below.)

| Check | Single player | Dedicated server + remote client |
|---|---|---|
| The probe's drill on a piston, stone in front | It pushed the stone along: drill at x=24 and the stone at x=25, no cobblestone. As upstream: `isNotSupportiveFallback` exempts only `AllBlocks.MECHANICAL_DRILL` | The same |
| Create's drill on a piston, stone in front | The piston stalled while it drilled; cobblestone dropped at t=160, the drill ended at x=24 and x=25 stayed air | The same |
| Ploughs on pistons over dirt | Both tilled x 21–24 the same way, tick by tick (farmland at 21–22 at t=100, 23 at t=120, 24 at t=160) | The same |
| After the pistons stopped | Farmland under the poles stays; under the heads (x=23) it goes back to dirt for both. Under the plough (x=24): Create's stays farmland, the probe's goes back to dirt. The probe's block is a full stone cube (template `minecraft:stone`), and vanilla farmland turns to dirt under a solid block; Create's plough isn't solid. Not the port | The same |
| The controls' filter clicked with the probe's drill item, **without the tag** (pack disabled) | Refused: the toggle read the controls' filter as empty, `all actors off` | The same, through the remote client (in survival) |
| The same, **with the tag** (pack enabled, `/reload` in single player) | Taken: `apiprobe:copper_drill off`, the carried `Off` list naming only the probe's drill. Create's drill broke both y=201 stones, the probe's drill (off) left both y=202 stones. Toggled on again, it broke them | The same: `apiprobe:copper_drill off`, Create's y=201 stones broken, the y=202 stones kept |
| All of the first pass's rigs (presses, mixers, bearings with harvesters, ploughs and drills, `/create_debug controls` with Create's drill as filter) | As in the first pass above | The same as single player: an iron sheet from each press, andesite alloy in each basin, every actor rode, both harvesters harvested; on the probe's bearing Create's drill stopped and the probe's broke its stones, on Create's both stopped |
| Server stopped and started again (`stop`, then `run` with the world kept) | | The probe's blocks kept their states (`oxidation=weathered`); both presses pressed new ingots and both mixers made a second alloy (Create's and the probe's alike, later than the probe's t=300 check); the controls bearing came back assembled with the probe's drill still off, and `create_debug controls … block` from the console turned it on (`apiprobe:copper_drill on`), after which it broke both y=202 stones |

How the dedicated server was run: `sunrise-launcher native-build <folder with create/ and the probe> --server-output
<dir> --version dev-2026-12-02-814d486 --allow-jar-downloads --trust-native-code`, then `sunrise-server --dir <run>
init --eula --world mds1 --no-whitelist --offline --yes`, port 25577, `run`; the datapack was put in the world's
`datapacks/` before the first start. The client: `cargo sunrise-mod run --with` this branch's `create/` from the probe
folder, `--server 127.0.0.1:25577`, its own game folder and control socket, on its own Xvfb display; made an operator
from the server console. No errors in either log beyond the headless machine's (no narrator library, no sound device,
a software renderer). The probe's blocks have no textures of their own, so screenshots don't tell them apart; the
checks are block states and command results in the server log. Logs in `create-api-probes`: `run-S3-machines-sp-rigs.log`,
`run-S4-machines-sp-pistons.log`, `run-S5-machines-ds-server.log`, `run-S5-machines-ds-client-game.log`,
`run-S6-machines-ds-reload-server.log`.

After the review's fixes (an actor with no item; the refusal test; docs), a third pass on the same rigs plus presses
over basins (x=4, y=202, 64 rpm, nine snow blocks dropped in each basin), in single player (and the world reopened) and
on a dedicated server joined by a remote client, the server driven from its console:

| Check | Single player | Dedicated server |
|---|---|---|
| A press over a basin with nine snow blocks (compacting) | Ice in the probe's basin, as in Create's | The same |
| On the probe's bearing (its harvester and plough have no item; its drill has one), `create_debug controls … create:mechanical_harvester` | `create:mechanical_harvester off`, and no actor off (`Off: []`): the probe's harvester went on. Before the fix it fell back to Create's item and would have stopped | The same |
| Then `… all` | All four actors off, the probe's harvester and plough included | The same |
| Then `… create:mechanical_drill` | Create's drill on; the probe's harvester, plough and drill stay off, as Java's `ContraptionControlsMovingInteraction` puts the empty stack back in the list, where it reads as all | The same |
| Every other rig of the second pass | As before | As before |

The carried `Actors.Off` read right after a toggle can show the old list until the next sync; each value above was read
a second after the command. Logs: `run-S7-machines-sp-review.log`, `run-S8-machines-sp-review-reopen.log`,
`run-S9-machines-ds-review-server.log`, `run-S9-machines-ds-review-client-game.log`.

After the second review, `create::api::contraptions::controlled(r, item)` lets a mod opt an item in to the controls'
filter, checked next to `#create:contraption_controlled` (`controls_take`), from a list each game's registration
starts anew. The guide drops the datapack step and says the item still isn't in the tag. `API_GAPS.md` keeps only the
general limit (a mod can't add to another namespace's tags). Gates on this round: fmt and clippy clean, 628 glue tests
(one new: an opted-in item is taken without the tag, a second call changes nothing, malformed ids are refused, and the
next game's registration starts with none), 1511 + 1 engine tests, `cargo sunrise-mod check` passes. The probe now
opts in `apiprobe:copper_drill` (and logs `Err(InvalidId)` for `"Copper Drill"`); no datapack in either world
(`/datapack list`: vanilla only):

| Check | Single player | Dedicated server + remote client (survival) |
|---|---|---|
| The controls' filter clicked with the probe's drill item | Taken: `create_debug controls 6 200 20 block` named `apiprobe:copper_drill`; turned off, only it is in `Off` (`[-1, 2, 0]`) | The same, clicked by the remote client |
| The filter clicked with a diamond (not opted in) | Refused: the filter kept the drill | Clicked before the drill; the drill then set the filter |
| Server stopped and started again | | The opt-in registered again; the saved filter still names the drill, and toggling turned it back on |

Logs: `run-S10-machines-sp-controlled.log`, `run-S11-machines-ds-controlled-server.log`,
`run-S11-machines-ds-controlled-client.log`, `run-S12-machines-ds-controlled-restart-server.log`,
`run-S12-machines-ds-controlled-restart-client.log`.

Not tried in game: survival placement of the probe's blocks (no textures or models of their own; `/setblock` only).

Found on the way, older than this branch and left for their own: the port has no drill placement helper
(`DrillBlock.PlacementHelper`), and its harvester and plough placement never takes the facing of an `AttachedActorBlock`
behind the clicked face (`AttachedActorBlock.getStateForPlacement`).

## Addon API: railway reads (`create::api::trains`, branch `addon-api-railway`), in game on Dev `814d486`

Adds `create::api::trains` (`stations`, `trains`, `Station`, `Train`, `Schedule`, `Entry`, `Instruction`, `Phase`) for
other native Sunrise mods to read Create's live railway on the server thread without decoding `create:railway` NBT.
`Schedule::waited` gives how much of the current entry's `dwell` a waiting train has waited (the engine's
`schedule::stayed`, from `ConditionProgress` and `ConditionContext`'s `Time`), so a mod can count a departure down,
also across a reload. Also fixes the #818 review nit so `publish_saved` (both `REPUBLISH` and `changed` loops),
`show_freeze`, and `decor::tick::show` leave wrong-type `acts_as` block entities untouched, and makes
`/create_debug station <pos> assemble` leave assembly mode after a complete assembly, as the station's screen does
(`StationEditPacket`).

To match Java Create (`ScheduleRuntime.write`/`read`, `TimedWaitCondition`), checked against Create's source:

- A train's saved schedule keeps `Completed` and, while waiting, each condition group's progress (`ConditionProgress`,
  `ConditionContext`). Before, a reload restarted a waiting train's delays from 0, and a finished non-cyclic schedule
  came back not completed, so a conductor could start it again.
- `Condition::ticks` multiplies as Java's `int` does (wrapping), so an overflowing saved delay ends at once as in
  Create, instead of panicking `stay_duration` in debug builds.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass, on main after #828 (`3bd85cdf`) (622 glue tests: 4 new in `api::trains` (`waited` among them), 1 new in `trains::saved` (fails on the old code), plus `speeds_are_kept_only_by_the_block_entity_type_given_to_acts_as` covering `publish_saved` `changed`, `REPUBLISH`, and `set_speeds`) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine`, `src/engine/` clippy | Pass (1509 + 1 engine tests: 1 new for the wrapping delay, 1 new for `stayed` counting a waiting train's delays tick by tick as `ScheduledDelay.tickCompletion` does) |
| `tools/create-data/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests) |
| `create/` | `cargo sunrise-mod check`, `cargo sunrise-mod build`, `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| Probe mods (`railway`, `aliases`, `client3`, `client2`, `kinetic-parts`, `edge`, `reload`, `rewrite`) | `cargo sunrise-mod check --with create` | Pass (all 8) |

Single player, headless (`run-local.sh` with the `railway` probe mod, `native-814d486-baa17dd95395`), driven with
`sunrise-ctl`:

| Check | Result |
|---|---|
| Client-thread call (`client_tick_post`) to `trains::stations()` and `trains::trains()` | Returned empty (`0`, `0`), no panic |
| Station placement, rename (`Alpha`, `Beta`, `Gamma`), ordering, and removal (`/setblock ... air`) | All reflected live on the exact tick, sorted by `(dimension, pos)` |
| Train assembly (`/create_debug station ... assemble`) | Reported `id=1`, `at=Some("Alpha")`, `speed=0.0`, `schedule=None` |
| Non-cyclic trip (`/create_debug station ... go ...`) | Signed `speed` (`-` backing out, `+` forward), `InTransit`, `to=Some(...)`, `AfterTransit` on arrival with measured `transit=Some(77)` and `dwell=None` |
| Cyclic auto-schedule (`Rename("Express")`, `Throttle(75)`, `Destination("G*")` + `Delay(2s)`, `Destination("Beta")` + `Delay(2s)`) | `title="Express"` updated live; both legs measured `transit=Some(77)` and `dwell=Some(40)`; 1-tick wrap (`cur=4 -> 0`) observed cleanly |
| Save, quit, and reopen (`APIPROBE_KEEP=1`) | On `t=0`, all 3 stations and the moving train (`speed=0.2475`, `InTransit`, `to=Some("Gamma")`, `title="Express"`, `transit=Some(77)` on both legs, `dwell=Some(40)`) read back cleanly and averaged the next arrival (`61`, then `69`) |
| Package schedule (`/create_debug station ... packages mail*`) | Reported `DeliverPackages` and `FetchPackages("mail*")`, each with `dwell=Some(20)` |
| Train disassembly (`/create_debug station ... disassemble`) | `trains()` immediately dropped to empty |

Not tried in game: cross-dimension (Nether portal) stations and trains, crashed/derailed/unbound trains in game,
re-entrant reads inside a Create callback, or wrong-type `acts_as` block entity `publish_saved` in game (all covered
by unit tests).

First consumer: Sunrise-Mods' Railways Navigator port switched from decoding the saved `create:railway` attachment to
`create::api::trains` (in Sunrise-Mods, not this branch). Its unit tests pass (33) and `cargo sunrise-mod check --with`
this branch passes. In game, single player, headless (`native-814d486-c690335ed134`), with a throwaway probe module in a
copy of the port that built an eastbound line (Alpha, Mid, Beta, Delta) and logged what the Navigator read and
predicted beside the raw `trains()`:

| Check | Result |
|---|---|
| Assembled train with no schedule | Left out by the Navigator (`schedule=None`) |
| `go Mid`, then an auto-schedule picked up at Mid (`Rename`, `Throttle`, `B*` + 30 s, `Delta` + 2 s, not cyclic) | Rename and throttle entries passed to the next stop; heading to `Beta`, then standing at `Beta`, then heading to `Delta`, each on the 20-tick refresh after Create's change |
| Measured times | `transit` 69 to Beta, then 104 to Delta, `dwell` 600 and 40, as `trains()` gave them |
| Beta departure while waiting | Counted down from 600 to 20, and the train left on the predicted tick |
| Schedule swapped at the same phase and entry | The time in the phase restarted (it did not before the fix: 60 ticks carried over; unit test added) |
| Non-cyclic schedule finished | Create pauses the train at entry 0; the Navigator shows it paused, with no calls |
| Save, quit, reopen while waiting at Beta (before the persistence fix above) | Read on the first refresh; transit 69 kept; departure predicted 600 ticks out and the train left 600 ticks after the reopen, as its delay had restarted |

Found on the way, in the port and not in this branch: the port attached its display and clock parts with both
`block_part` and `block_entity_part`, which the game refuses at startup ("attached ... twice"); fixed there, and
placing both blocks and using glow ink on them was checked in game.

A train reversing between stations, single player (`native-814d486-9cd78503bf81`), a throwaway probe driving the
double-ended train with `create_debug station ... go` from each station it stood at to the next: Alpha to Delta
(backwards, east), Delta to Mid (forwards, west), Mid to Beta (backwards), Beta to Alpha (forwards), Alpha to Mid
(backwards), Mid to Alpha (forwards). Every leg read as `InTransit` with the destination and a signed `speed`, then
`AfterTransit` at the station.

| Check | Result |
|---|---|
| Before the debug command's fix | Beta to Alpha stayed in `BeforeTransit`, as did Mid to Alpha and Mid to the same station renamed: `create_debug station ... assemble` left Alpha, where the train was assembled, in assembly mode, and a station in assembly mode is no destination (`GlobalStation.assembling`, `Railway::matching`). `create_debug station 10 200 1 exit` sent the waiting train on at once. The station's screen leaves assembly mode after a complete assembly (`StationEditPacket`), so a player never sees this |
| The earlier attempt's westbound train to a station placed with `TargetDirection:0b` | Right as it was: along an x track `NEGATIVE` makes the east node primary (`TrackGraphHelper.getGraphLocationAt`), and a station takes only trains running toward it (`GlobalStation.canApproachFrom`), so that station takes eastbound trains only |
| After it | All six legs ran, three backwards and three forwards (`run-R2-reverse-sp-fixed.log`) |

Found on the way, not in this branch (pre-existing in the trains engine, against Create's source): the port runs a
schedule on a train with no conductor and drives it either way without a conductor facing that way (Create's
`DestinationInstruction.start` refuses with `missingConductor`, and `findPathTo`/`startNavigation` need
`hasForwardConductor`/`hasBackwardConductor` unless paused); and `Train::find_path` never searches behind a train
rolling forward with no destination, which `findPathTo` doesn't do. The probes' trains have no conductor, so they run
where Create's would wait.

Dedicated server, headless (`sunrise-launcher native-build --server-output`, the same probe copy of the Navigator,
`pause-when-empty-seconds=0`, no player), with the persistence fix:

| Check | Result |
|---|---|
| Same line and schedule as above | Same reads as single player: unnamed train shown as `Unnamed Train` (`create.train.unnamed` from the server's language), auto-schedule taken at Mid, `transit` 69 to Beta, `dwell` 600 and 40 |
| `stop` about 220 ticks into the 600-tick wait at Beta, then `start` (`APIPROBE_KEEP=1`) | Read on the first refresh, still waiting at Beta. The train left about 360 ticks after the restart (arrived by t=300, stopped at t=520, left at t=900): the delay carried on, as in Create; the old code waited 600 more |
| Rest of the trip | `transit` 104 to Delta, then the finished non-cyclic schedule paused at entry 0 and completed (`schedule=(0, BeforeTransit, paused)`) |
| Logs | No `ERROR` or panic in either run |

The Navigator itself still predicted the Beta departure 600 ticks out after the restart, as the API didn't give the
conditions' progress then. With `Schedule::waited` (below) it counts from Create's own count.

With `Schedule::waited`, single player (`run-R3-navigator-waited-1.log`, `run-R4-navigator-waited-reload.log`), the
port taking a waiting train's time at its stop from it (34 port unit tests pass, one new, which fails without it):

| Check | Result |
|---|---|
| Waiting at Beta (600-tick delay) | `waited` 77 at t=360, then 20 more each refresh; the Navigator's departure `600 - waited` (383 at t=500) |
| Quit at t=500, 217 ticks into the wait, and reopen (`KEEP_WORLD=1 APIPROBE_KEEP=1`) | First refresh t=520: `waited` 237 and departure 363, carrying on from before the quit; counted down to 3 at t=880, and the train had left by t=900 (`InTransit` to Delta, `waited` `None`) |
| Logs | No panic; the only `ERROR` is the narrator's missing `libflite` |

## Schematics uploaded from the client (branch `fix/schematic-uploads`), in game on Dev `814d486`

The schematic table sends the chosen file from the client's `schematics/` folder to the server, in single player too,
as Create's `ClientSchematicLoader` and `ServerSchematicLoader` do. Before, the client sent the file's place in its list
and the server looked that up in its own folder. The rules are in `create/src/engine/src/schematic_upload.rs`.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (613 glue tests) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1499 + 1: 9 new) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests) |
| `tools/create-data/` | `run --locked -- compile --create <Create at b62e837> --out ../..` | Only `menu/schematic_table.json` and `menu/schematicannon.json` changed |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |

Dedicated server with a separate client and game folder, headless, survival players who are not operators. Tables and
items were set up from the server's console; other files than the quill's were written by a script into the client's
folder.

| Check | Result |
|---|---|
| A file saved with the quill, which the server's folder didn't have, uploaded, deployed by hand and printed by a cannon | The blank became the schematic; the one block in it printed and was taken from the chest |
| A 164 KB file | Uploaded in about 90 s |
| The screen during a 45 KB upload | "Uploading...", the file's name, the bar filling, the button off |
| The cannon's screen | Shows its fuel and status. Before, its data never reached a client |
| The blank put back in the same screen and the button pressed again | Uploaded |
| A file of 260 KB, and one that isn't gzip | Create's chat lines, nothing sent |
| Random bytes in gzip, and 40 MB of zeros in 39 KB | Refused once whole, the blank kept, nothing stored |
| An eleventh file | The oldest deleted, 10 left |
| Two players with a file of the same name, at two tables at once | Both uploaded, each to their own folder |
| A second player at a table in use | Sees the bar, can't start; the first one's upload finished |

These ran before the upload went on with the screen closed. Since then, with a 45 KB file (25 s) and one survival player;
where the server's or the client's state is named, it was read from a test build that logged it:

| Check | Result |
|---|---|
| The screen closed for 8 s and opened again, then closed until the end | The file's name and the bar were right; the schematic was made |
| To the Nether and back, halfway | Finished after the return |
| The end of the file sent from the Nether, with nobody in the overworld (the player also died there) | The game doesn't tick an empty overworld for mods, so the schematic was made on the return |
| 3000 blocks away until all was sent | The table's chunk unloaded and stayed so; made on the return |
| A second upload at a table there while the first waited | It replaced the first, whose table kept its blank and could be used again |
| The table broken with the screen closed | The blank and the table dropped, the upload ended |
| The blank taken out by hand and the screen closed | The player had it, the upload ended |
| Disconnected with the button, kicked, or the client killed, then rejoined | The blank was in the table. After the button and the kick the same client sent nothing more. A new upload worked |
| The same under `/tick freeze` | The upload was gone after the thaw |
| All of the file sent under `/tick freeze` | Made after the thaw |
| Random bytes in gzip | Create's "corrupt or encoded wrongly" line, the blank kept |
| A test client sending 200 or 2000 bad begin messages a tick | Disconnected by the game after about 10,000 |

A hopper under the table doesn't take the blank. Single player, survival:

| Check | Result |
|---|---|
| A normal upload | Made |
| Paused for 45 s in the middle | The client goes on sending; made as the game resumed |
| The world left in the middle and another opened | Nothing more was sent; a new upload worked there; the first world's blank was kept |
| A 260 KB file and one that isn't gzip tried at a second table during an upload | Create's chat lines; the first upload finished |
| The buttons of the table and the cannon, and a bearing's value box | Their icons show |

The icons were blank on `main` too: #325 named `create:gui/icons` in `atlases/blocks.json`, for the value boxes, and the
GUI atlas then lacks it (`DrawContext::sprite` answered false). `atlases/gui.json` now names it as well.

Engine tests only: messages in the wrong order, of the wrong size or too many, bad names and the timeout, as the client
sends none of these. Glue test only: a file already stored under a name with a control character. Which file is the
oldest is the existing `UploadRetention` test's. Not run: a connection that stalls, a lagging server, `/tick rate`, and
another player taking the blank.

## One changed slot of a large vault (branch `fix/vault-slot-cost`), in game on Dev `814d486`

After a slot changed, each of the vault's blocks read the whole vault again for its comparators. Now the vault is read
once after the tick, and a change itself reads only the block it happened in.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked`, and with `-p create-engine` | Pass (614 glue tests, 1 new; 1490 + 1) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/` | Its checks | Not run on this branch, which doesn't touch them |

Dedicated server with a separate client, headless, a 3x3x9 vault and no cannon. Times come from test builds that logged
them; "before" is `f717904f`.

| One slot changed | Before | Now |
|---|---|---|
| 285 written books of 100 full pages | 25 to 35 ms at the change, 2.4 to 2.8 s after the tick | Under 1 ms, then 33 to 43 ms over nine changes; 92 ms once |
| 1620 stacks of cobblestone | 28 ms | 1.6 ms |
| Empty | 13 ms | 1.5 ms |

Comparators at two of the vault's blocks gave the same power before and after: 0 empty, 1 with one stone, 0 again, 15
full, 14 with one stone among the cobblestone, and 15 for each half once the vault was cut in two.

## What a cannon beside a full vault and an instant save cost (branch `fix/schematic-costs`), in game on Dev `814d486`

A cannon reads the inventories beside it once a tick, and again after it took something. It remembers where each item
lies, and still asks an inventory before counting on an item. Held items are compared without turning each stack into
NBT. The quill's instant save takes a turn like the other schematic work and stops at the first block, state, entity or
data over `Limits::UPLOAD`.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (616 glue tests, 3 new) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1498 + 1, 8 new) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests), on the branch's first commit |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1), on the branch's first commit |

Dedicated server with a separate client, headless, one player (an operator). Times come from test builds that logged
them; "before" is `f717904f`. The vault is 3x3x9; "books" are 285 written books of 100 full pages. The cannon's times
and prints were taken on the branch's first commit, the rows marked * on the last.

| Case | Before | Now |
|---|---|---|
| "Skip missing", 5000 diorite, 1620 stacks of cobblestone | 338 to 343 ms a tick | Under 3 ms |
| "Skip missing", 5000 diorite, books | 13 to 30 s a tick | 28 to 29 ms |
| Placards that want another book, books | 66 to 69 ms a tick | 35 to 37 ms |
| "Skip missing", 5000 belt starts, 1620 stacks of shafts and no connector | 287 to 303 ms a tick on the branch's earlier commits | 3 ms, with the same change in a reviewer's build |
| Instant save, 1.2 million blocks | 2.5 s, memory to 2452 MB, refused | 7 ms, no more memory, refused |
| Instant save, about 4 million blocks | 8.4 s, memory to 6063 MB, refused | 7 ms, no more memory, refused |
| Instant save, 257x201x257, nearly all air | 3.6 s | 2 ms |
| The same box with a block in nearly every section | Saved, not timed | 82 ms, a file of the same size |
| Instant save, 93,150 stone (239 KB)* | 131 MB more, not timed | 166 ms, 130 MB more |
| Instant save, 12 barrels of 324 books* | Refused (338 KB), not timed | Refused (338 KB), 430 ms |

| Check | Result |
|---|---|
| Five diamond blocks printed from a vault with 8 in two slots | 3 left |
| "Skip missing" with stone there, and diorite and diorite slabs not | The 5 stone placed, the rest skipped, 5 of 10 stone left |
| A mechanical crafter holding the block wanted, alone and beside a vault of books | Nothing printed, the crafter keeps it |
| 500 placards that want a book, two such books and two with another title in the vault* | 2 placards printed with their book, the other books left |
| A refused save | The quill is kept; one stopped early shows the red `instant_failed`, not the file's size |
| The 12 barrels asked for 110 times in 15 s* | 4 captures, 4.3 s apart |
| A save asked for while waiting, and the quill put away / kept | Dropped / saved |
| The quill's prompt: Save, and Convert* | Save's file holds the same blocks, data and armor stand as before; Convert gives the schematic |
| `/create_debug schematic save` of the same boxes before and after | Byte for byte the same for two boxes (cave air, void air, a structure void, a chest, an armor stand; one across the world's bottom). The same blocks for 257x201x257* and 58x36x63* |
| A cannon refused a turn after a failed load, and swapping the schematic in its slot | Not tried in game; tested in the engine |

Turns don't come while `/tick freeze` is on.

## Limits on schematic files (branch `fix/schematic-limits`), in game on Dev `814d486`

A schematic file of at most 256 KB, the most a player can upload, is now read under limits (`Limits::UPLOAD` in
`create/src/engine/src/schematic_file.rs`), from its bytes and without a tree for every block. A larger file can only
come from the server's operator and keeps Java's 512 MiB limit. The server does one cannon load, checklist
or table upload a tick, the owners waiting for one take turns, and each then waits ten times as long as theirs took. A
cannon keeps block data, held items and entities as bytes (`Packed`), not as trees.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (613 glue tests with #824 merged: 2 new) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1490 + 1 with #824 merged: 13 new, with each limit at and over its value and the order of turns) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests; the tool is unchanged) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1) |

Reading alone, release build, the same files before and after (time, memory added):

| File (packed) | Before | Now |
|---|---|---|
| A solid cube of 94,336 blocks (242 KB) | 228 ms, 197 MB | 10 ms, 11 MB |
| 240 MB of zeros (233 KB) | 584 ms, 687 MB | Refused, 17 ms, 32 MB |
| 10 million empty compounds (9 KB) | 704 ms, 622 MB | Refused, 18 ms, 10 MB |
| A list of 30 million bytes (29 KB) | 1.90 s, 1861 MB, an empty schematic | 23 ms, 30 MB, an empty schematic |
| 1.3 million records of one block (249 KB) | 6.4 s*, 2675 MB, read | Refused, 19 ms, 33 MB |
| 60 blocks with data of small compounds (3 KB) | 707 ms*, 309 MB | Read, 105 ms, 92 MB |

\* Timed while other builds kept the machine busy: the solid cube took 461 ms in the same run.

Memory of the dedicated server with 12 cannons loaded, over what it had before them. "Before" is this branch at
`7f9ad947`, whose limits these files pass. All of it is freed when the cannons go.

| File (packed) | Before | Now |
|---|---|---|
| 16,384 signs, each 15 nested compounds (45 KB) | 1734 MB | 65 MB |
| 16,384 placards whose items hold nested compounds (49 KB) | 2891 MB | 146 MB |
| 4096 armor stands with nested compounds (6 KB) | 1501 MB | 37 MB |
| 100,000 made-up items on armor stands (224 KB) | 788 MB | 165 MB; 0 MB with #824, which drops them |
| 51,200 blocks, 16,384 of them placards near the byte limit (164 KB), the most found | Not measured | 247 MB |

With #824 merged, measured twice: the armor stands 37 and 34 MB, the signs 67 and 66 MB. The placards and the last file
were not measured again.

Loading the signs file took 217 to 336 ms before and 156 to 376 ms now (4 or 5 loads each, typically 224 and 165).

Dedicated server with a separate client, headless, one player (an operator in creative). Files were written by a script
and copied to the server's folders by hand. Times come from a test build that logged each cannon's turn.

| Check | Result |
|---|---|
| `/create_debug schematic upload` of a small file, then a cannon with a creative crate | Blocks, the sign's text and the armor stand with its stick printed |
| Creative tanks of milk, tea, honey, a splash potion and a made-up fluid | The made-up one prints empty, the others filled. The game has no `minecraft:milk`, so the port's own fluids aren't looked up |
| The table's button clicked over 200 times a second with no schematic in it, and a cannon given a schematic | Loaded in 0.2 s; before, not in 10 s |
| The same with a blank schematic and an unreadable file | A try every 20 ticks, the blank kept; the same player's cannon loaded after 2.1 s |
| Three cannons with a one-block file stopped over and over, and a fourth added | One load a tick, the fourth's after at most three others |

With #824 merged (`b03c64bb`), the same setup, cannons beside a chest with the stone and the stand:

| Check | Result |
|---|---|
| The small file again, with a creative crate | Blocks, the sign's text and the armor stand with its stick printed |
| The small file printed with the creative Print tool | The same |
| A stand with 64 diamond blocks, one in the chest, then 64 | Stopped, only the stone taken; printed, all taken |
| A stand with one diamond block, one in a mechanical crafter, then one in the chest too | Stopped; printed from the chest, the crafter kept its own |
| A stand with two Sharpness III swords, both in one toolbox compartment; another with one sword in the toolbox | Printed, both taken; stopped, the sword kept |

A creative tank's fluid name over 1 KiB is dropped (glue test only). This bounds fluids with components, of which 4096 are
kept at most, but not how many different potions a file's tanks add to memory until the game closes.

Checked in game at `7f9ad947`, before #824 was merged: the zeros, compounds and bytes files are refused in a cannon in
26 to 38 ms; 16,000 copycats (49 KB), the slowest accepted file found, take about 200 ms for the load and checklist; an
armor stand with 5000 passengers prints alone, as in Create.

Not tried in game: two players at once (only in the engine's tests), a large creative print (no turn, one tick), a
survival player's print, a file over 256 KB with more than the upload limits, a quill's save that is refused, single player.

## Printed entities and the items they hold (branch `fix/schematic-entity-items`), in game on Dev `814d486`

A schematicannon charged one of each item an armor stand or item frame held, by id. It now takes whole stacks with the
same components, as `ItemRequirement.of(Entity)` does. As in Create (`SchematicLevel.addFreshEntity`), a held stack keeps
only its enchantments, potion, damage and name, so a filled box or bundle prints, and is charged, empty. A filled map
loses its `map_id` the same way, so the map itself no longer pays for one in a frame. A frame holds
one item. Items the game doesn't have, stacks over 99, slots other than hands and armor, and passengers are left out. Java's
`ArmorItems` and `HandItems` go in their slots. The cannon also counts only items an inventory beside it gives out: a
mechanical crafter's items and a furnace's fuel paid for prints and stayed where they were.

| Where | Check | Result |
|---|---|---|
| `create/`, `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 test --locked` | Pass (611 glue tests: 2 new) |
| `create/src/engine/` | `cargo +1.99.1 test` | Pass (1477 + 1: 4 new) |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass |

Dedicated server, files written by hand into its upload folder, a cannon beside a chest for each. Read with `/data get`.

| Check | Result |
|---|---|
| A stand with 64 diamond blocks and a box of 64 netherite blocks; one stone, stand, diamond block and empty box in the chest | Stopped at the diamond block, only the stone taken. With "skip missing", finished without the stand and took nothing more |
| The same with 64 diamond blocks and the filled box in the chest | Stopped at the box. An empty box added: printed with an empty box; the filled one stayed |
| The same with 64 diamond blocks and an empty box | Printed, all taken |
| A plain stand; a frame with 64 diamonds | Printed; the frame holds one diamond and one was taken |
| A stand with a Sharpness III sword with 100 damage; a plain and a damaged sword in the chest, then (another cannon) the same sword | Stopped; printed and taken. The checklist counts swords by id, as Create's |
| A stand with two swords with 100 damage, one in the chest, then two | Stopped; printed, both taken |
| A stand with 64 diamond blocks in each hand, 64 in the chest | Printed: 128 from 64. Create's code looks for each stack by itself too, so this is kept |
| A stand with made-up items in a hand, on its head, in a box and in a bundle; a glow frame with one | Printed without them; broken, they dropped themselves, an empty box and an empty bundle |
| A stand with a chest minecart and an item riding it and a `DeathLootTable` | Printed alone. Broken it dropped itself, and nothing after `/kill` |
| A chest minecart in the file, one in the chest | Not printed, nothing taken |
| A Java-style stand (`ArmorItems`, `HandItems`) | Helmet and three diamonds in their slots and taken |
| A mechanical crafter with one diamond block, five in the file; a furnace with 64 coal blocks as fuel, a stand holding 64 | Not printed, nothing taken |
| Five diamond blocks from a chest with 7 and from a vault with 7; 64 coal blocks from a chest with 70 | Printed, exactly that many taken |
| 70 s waiting beside a chest, vault, depot and toolbox that don't hold enough | Contents unchanged, 20 TPS |
| Two identical swords in one toolbox compartment | Not paid; fixed since, and paid in the run with #823 merged (above) |

The stands were broken with `/damage ... player_attack by` a joined survival player: the harness's crosshair didn't hit
them. The frame was broken by that player. Not tried in game: a file saved by Java Create itself,
potions, names. The `body` and `saddle` slots were dropped
after this run (engine test only).

## Schematics from plain Save and Java Create (branch `fix/schematic-sources`), in game on Dev `814d486`

The quill's plain Save asks the server for the settings of the blocks it saves, as Create's clients hold them and the
port's don't. The server answers only for chunks that client was sent, one request a tick for the whole server, and
reads only the settings. A sequenced gearshift never set up now gives Create's default instructions, as Create's does;
its data has none. Java Create's names for placard and copycat items, chassis ranges, movement modes, creative tanks and
clipboards are read as the port's when a schematic loads, before the charge and the print. A copycat's material is
turned with the print, and dropped uncharged when its item doesn't give it.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (609 glue tests: 11 new. The Java file and both copycat tests fail without their fixes) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (4 new) |

Dedicated server with a separate client, headless. Files were copied to the server's upload folder by hand, and the
Java-style ones written by hand from Create's `write` methods. Read with `/data get`.

| Check | Result |
|---|---|
| Plain Save of a brass funnel (diamond ×16), two redstone links, a placard, a copycat panel (log, `axis=x`), a linear chassis (range 5) and a bearing (mode 2) | All settings in the client's file |
| That file printed by a schematicannon from a chest | All settings kept. It stopped until an oak log was there (the emerald was added before its turn). One of each block (two links), one log and one emerald taken; no diamonds or ingots |
| A Java-style file turned 90°: chassis range 9999, a running bearing with a network, a placard, two good copycats, a clipboard | Range 16, mode 1 and no structure or old network; emerald, log and gold block charged, without the gold block's name; the log now `axis=z`; the clipboard's text and icon, no copied settings |
| In the same file: a copycat of dirt holding a diamond block, a vault of netherite, a placard of 2147483647 named emeralds, settings of the wrong type | Copycat empty and no diamond block or dirt taken; vault empty; the cannon stopped at that placard and skipped it when told to; the rest printed plain |
| Plain Save of a filtered brass funnel in single player | Filter and amount in the file |
| Cannon: a copycat in a chunk not loaded until later | Material kept, one step and one log taken |
| Print tool (a test build with the tool menu on R): a step over a panel, turned, and a panel over a step | The new item and material kept, the old item dropped once |
| Cannon: a step over a panel | The same, one step and one log taken |
| A copycat turned by a bearing and set down | Item and material kept, nothing dropped |
| Server restart | The two printed copycats, the one set down and the first bearing kept theirs |
| A test client asking 1024 times for one running bearing (1872 linear chassis with saved ranges), every tick | Before: 506 to 537 ms an answer, median tick 530 ms. Now, for 20 s: 2.5 ms an answer (3.7 at most), median tick 13.7 ms (12.2 without it) |
| After that fix, plain Save of a bearing (mode 2), a chassis (range 5), a placard, a filtered funnel and two gearshifts (one set to 45°); in single player, of a filtered funnel | All settings in the files |
| Schematic table, a player's own `plain.nbt` chosen | Nothing with no files in the server's folder; with `aaa.nbt` there, a schematic of `aaa.nbt`. A remote player can't upload their own file yet |

Not tried in game: a file saved by Java Create itself, a Java creative tank, a save of more than 1024 blocks with
settings or while the server doesn't answer, two players saving at once, a client asking about chunks
it wasn't sent (only the chunk record has a test), a second save or leaving the world during the wait (tests only), the
sequenced gearshift click.

## Printed blocks keep their settings (branch `fix/printed-settings`), in game on Dev `814d486`

A print now gives the blocks of `create:safe_nbt` and copycats the settings Create's `read` takes, through the queue
`/setblock` data uses. Only a list of keys per block is read, so a file can't bring a structure, stock or network state.
The cannon also charges what a block holds, as `getRequiredItems` does: a placard's item, a copycat's, a brass funnel's
filter item. A chassis had no block entity, so its range was in no schematic; it has one now.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (597 glue tests: 7 new. The settings test fails without the read, the hostile file test without the key list) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (2 new, for the charging) |

Single player, headless, creative player. A row of two brass funnels (diamond ×16; a list filter set to deny), two
redstone links, a placard, a copycat panel, a linear chassis (range 5), a turning mechanical bearing with a plank, an
analog lever (7), a pulse repeater (40), a creative tank of water and a blank clipboard, saved with
`/create_debug schematic save`. Read with `/data get`.

| Check | Result |
|---|---|
| Schematicannon with a chest of materials | Every setting kept. It stopped for the gold block and the list filter until they were there (the emerald was added before its turn). One of each block, the gold block, emerald and filter taken; no diamond, coal or plank |
| The printed bearing, a running motor under it | Movement mode kept, no structure and no plank |
| Print tool (a test build with the tool menu on R, as `sunrise-ctl` has no Alt) | The same settings, no structure |
| Cannon replacing a funnel, placard, copycat and chassis that held other things | The schematic's settings; nothing dropped |
| Save, quit and reopen after each print | All kept |
| A chassis (range 5) turned by a bearing, set down, then a reload | Drawn while turning; range kept |

Also seen: the quill's plain Save writes only what the client was sent, which has none of these settings but a
placard's and copycat's look. "Save and Upload Immediately" saves on the server and has them. A chassis placed before
this change still has no block entity after a reload; one placed anew does.

Not tried in game: a hostile file, a written clipboard, pulse extender and timer, pistons, rope pulley and cart
assembler, belt funnels, a multi-block creative tank, the advancement owner, schematics made by Java Create, a dedicated
server.

## Copied, printed and other mods' moved kinetic blocks (branch `fix/copied-kinetic-state`), in game on Dev `814d486`

A kinetic block given another's data came up turning with nothing driving it. As in Create (`wasMoved`), a block entity
placed in the level now reads no speed, source, network or belt chain from that data; one loaded with its column
reads all of it as before. The save format is unchanged. A schematic's print and another mod's part put down by a
contraption also drop those keys from the data. A powered shaft's engine is left out too, which Create keeps.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (590 glue tests: 3 new, all failing with the fix turned off) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass; the hash in `worlds_without_another_mods_part_solve_as_before` is unchanged |

Single player, headless, with a probe mod's shaft (`register_part`, not committed). Motors at 16 RPM. Speeds read with
`/create_debug speed`, block entities with `/data get`.

| Check | Before | After |
|---|---|---|
| The probe's shaft lowered 7 blocks by a rope pulley, away from its motor | 16 RPM, 262144 su | 0 RPM; its own `Items` and `Own` kept |
| The same, riding in a world the code before the fix saved | Not run | 0 RPM; its own data kept |
| Survival player, schematicannon with a chest of materials: a running speed controller (77) and sequenced gearshift | Both 16 RPM; the controller's 77 lost, the gearshift's instructions kept | Both 0 RPM; 77 and the instructions kept. With a motor beside it, a large cogwheel over the controller turns at 77, also after a reload |
| `/clone` of a shaft and of the probe's shaft | 16 RPM | 0 RPM |
| `/clone` of a 3-long belt | 16 RPM, its segments naming the old belt's controller | 0 RPM, a belt of its own. With its motor: 16 RPM |
| `/clone` of a whole line with its motor | Not run | 16 RPM |
| `/clone` of a gearshift in the middle of an instruction | Not run | 0 RPM; instruction, timer and progress kept |
| Structure block and `/place template`, overworld | 16 RPM | 0 RPM |
| `/place template` in the Nether | 16 RPM (another height) | 0 RPM (the same coordinates) |
| The template put back at its own place, the motor gone; with the motor still there | Not run | 0 RPM; 16 RPM |
| `/setblock` and a placed item with invented data (64 RPM) | 64 RPM, 1048576 su | 0 RPM |
| `/setblock` of a powered shaft with `Engine` data and no engine | Not run | 0 RPM |
| A running line across a chunk border, the probe's shaft in it: save, quit and reopen | 16 RPM | 16 RPM; also after its chunks unloaded and loaded again |
| A world saved by the code before the fix: lines and a belt across a chunk border | | 16 RPM |

Blocks copied before the fix should keep turning, as their saved state can't be told from a real one (not tried).

Also seen: a printed brass funnel loses its filter. The game doesn't tell the mod of data the mod merges itself, so only
a motor's and speed controller's setting is now read back after a print (since fixed, see above).

Not tried in game: bearings, pistons, gantries, carts and trains carrying another mod's part, another mod's generator,
a world saved by the released 6.0.11-0.2.0 binary itself, a dedicated server.

## A powered shaft picked up by a contraption (branch `fix/powered-shaft-pickup`), in game on Dev `814d486`

`Contraption.capture` (`Contraption.java:623-624`) takes a powered shaft as a shaft; the port kept it powered. A moved
`KineticBlockEntity` also reads no kinetic information (`wasMoved`); the port carried `KineticState` and a powered
shaft's `Engine` and loaded them where the block landed.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check`, `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (587 glue tests: 4 new, each failed without the fix) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1 new, failed without the fix) |

Single player, headless. A steam engine on a 2×2 boiler turned the shaft at 16 RPM (2048 su); a rope pulley lowered it
7 blocks beside a shaft and a speedometer. Speeds read with `/create_debug speed`.

| Check | Before | After |
|---|---|---|
| Powered shaft landed with no engine near | `create:powered_shaft`, 16 RPM, 2048 su; the line beside it turned | `create:shaft`, 0 RPM |
| The same after a save and reload (before: with the old engine removed too) | Still 16 RPM, 2048 su | 0 RPM |
| A plain shaft a creative motor turned, landed away from it | 64 RPM, 1048576 su, also after a reload | 0 RPM, also after a reload |
| The shaft raised again in front of the running engine | Not run | `create:powered_shaft`, 16 RPM |
| The shaft landed in front of an engine without steam; that engine removed | Not run | `create:powered_shaft`, 0 RPM; then `create:shaft` |
| A shaft landed beside a turning line | Not run | Turns with it |
| A glued motor, shaft, cogwheel and fan landed while turning, then a reload | Not run | 48 RPM, all four |

Worlds saved by the code before the fix, opened with it:
- A powered shaft riding the pulley lands as a shaft, 0 RPM.
- A powered shaft already landed keeps its power: as in Create, only a steam engine's removal has it looked at again
  (`SteamEngineBlock.onRemove`, `PoweredShaftBlock.tick`). An engine placed facing it and removed made it a plain,
  still shaft.
- A plain shaft already landed turning stopped once the motor it had been turned by was removed.

Not tried in game: pistons, bearings, gantries, carts and trains (carts and trains have unit tests), a waterlogged
shaft, a dedicated server, the released 6.0.11-0.2.0 binary itself.

## `create::api`: other mods' blocks acting as Create's (branch `addon-api-aliases`), in game on Dev `814d486`

`create::api::blocks::acts_as(r, block, kind, create_block)` makes another mod's block act as one of Create's, as a
block class extending Create's would. The first version takes the shafts, cogwheels and their encased forms,
gearboxes, clutches and gearshifts; it refuses other blocks. A block, or a block entity type, takes either `acts_as`
or `create::api::kinetics::register_part`, not both: each attaches parts to the type, and the registrar refuses the
game's start when a part is attached to a type twice.

### Round 1: the review of #818

From the review:
- A steam engine rewrote another mod's shaft acting as Create's into `create:powered_shaft`, and into `create:shaft`
  when the engine went. The other mod's block and its data were lost. Upstream's `SteamEngineBlock.isShaftValid` takes
  only Create's shaft and powered shaft, so a subclass stays itself and isn't driven. Now an engine's rewrite skips such
  a shaft, and so does placing one in front of an engine. Both go through one check, `transmission::goes_powered`.
- A contraption landing a shaft in front of an engine: upstream's `Contraption.addBlocksToWorld` makes Create's own
  shaft (`AllBlocks.SHAFT.has`) a powered shaft there. The port didn't do this for any shaft. Landing now does it for
  Create's shaft only, through the same check.
- The shaft line's placement helper took only Create's shaft and cog items. Upstream's `getItemPredicate` takes any
  `AbstractSimpleShaftBlock` item, so it now takes another mod's shaft or cog acting as Create's, and places that block.
  Two related differences were also fixed:
  - the line it walks now counts cogwheels, as upstream's `attachedPoles` does;
  - its placement preview shows only on Create's own shafts, as upstream's `getStatePredicate` does (a click on another
    mod's shaft still extends its line, since `ShaftBlock.useItemOn` is inherited).
- `acts_as` can't check that `kind` lists the block: the SDK has no way to read a block entity type's blocks at
  registration. Now a block acting as Create's whose block entity is of another type, or which
  has none, gets a warning in the game's log, once per block. Create's speed fields aren't written into that block
  entity. The block still turns.
- The guide's roadmap is now a link to #814.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (583 glue tests: 4 new) |
| `create/` | `cargo sunrise-mod check` | Pass (the same 544 warnings as main, line for line) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `aliases`, `client3`, `client2`, `kinetic-parts`, `edge`, `reload` and `rewrite` | `cargo sunrise-mod check --with <this branch>/create` | Pass (all 7) |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass |

The new glue tests:
- An engine placed facing a shaft acting as Create's asks for it to be powered, but the shaft stays itself, and stays
  when the engine goes. Without the skip, the test reaches the write and fails.
- A structure landing Create's shaft in front of an engine lands a powered shaft; another mod's shaft acting as it
  lands as itself; Create's shaft away from an engine lands as it is.
- The placement helper's item check takes Create's shaft item and another mod's shaft item, and not the belt
  connector. `goes_powered` is true only for Create's shaft in front of an engine.
- Create's speed fields go into the block entity of the type given to `acts_as`, and not into one of another type.

Each was checked against the code without its fix: each failed.

#### In game

The probe gained:
- an item and a loot table for its copper shaft;
- a copper encased cogwheel acting as `create:andesite_encased_cogwheel`;
- a copper shaft acting as `create:shaft` with a block entity type that doesn't list it;
- six steam engines on fluid tanks at y=200.

Runs:
- Single player.
- A dedicated server with a remote client, each from the same sources.

Logs: `run-P1-review-sp.log`, `run-P2-review-ds-server.log` and `run-P2-review-ds-client.log` in
`create-api-probes`.

| Check | Probe's block | Create's |
|---|---|---|
| A shaft, then an engine facing it (both runs) | Stays `apiprobe:copper_shaft[axis=x,oxidation=weathered]` | Becomes `create:powered_shaft[axis=x]` |
| That engine removed (both runs) | Still the probe's shaft | `create:shaft[axis=x]` again |
| An engine, then a player places a shaft in front of it with its item (both runs; the remote client read the result) | Placed as `apiprobe:copper_shaft[axis=x,oxidation=bare]` | Placed as `create:powered_shaft[axis=x]` |
| A rope pulley lowers a shaft into the cell in front of an engine, and puts it down (both runs) | Lands as the probe's shaft | Lands as `create:powered_shaft[axis=x]` |
| The engines removed after those (dedicated server) | The pulley's probe shaft unchanged | Both `create:shaft[axis=x]` again |
| Breaking the probe's shaft in survival with an iron pickaxe | Drops `apiprobe:copper_shaft` (dedicated server). In single player it dropped nothing: the probe's block, on the iron chain template, needs the right tool, and the probe hadn't put it in `minecraft:mineable/pickaxe`. `/loot … mine` gave the item. With the tag added, it dropped on the server | Create's shaft drops `create:shaft` |
| Middle-click on the probe's shaft (creative, single player) | Picks `apiprobe:copper_shaft` | |
| The probe's shaft item on Create's shaft line (single player) | The helper places `apiprobe:copper_shaft[axis=x]` at the free end of the line | |
| Create's shaft item on the probe's shaft at the end of that line (single player) | The helper places `create:shaft[axis=x]` beyond it | |
| An encased cogwheel on a motor line (single player) | With `top_shaft` and `bottom_shaft` false, it and the shaft after it read 0; so does Create's. With both true, 16 RPM, as Create's. Drawn with its own casing; between two frames the cog moved at the casing's openings, as Create's did | The same |
| A shaft acting as Create's whose block entity type doesn't list it (both runs) | One warning in the game's log when placed. It turns (16 RPM, and the shaft after it). It isn't drawn | |

The game logs show no other warning or error from Create or the probe. The client's narrator library failed to load;
the machine has no speech library.

### Before the review

The branch is on main after #817 (`30e54a1e`). The checks in this table were run after that rebase and the fixes below.

| Where | Check | Result |
|---|---|---|
| `create/`, `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (579 glue tests: 11 new) |
| `create/src/engine/` | `cargo +1.99.1 test` | Pass (1466 + 1; the engine is unchanged) |
| `tools/create-data/` | `cargo +1.99.1 fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass (65 tests + 3674 overlays / 726 items / 450 visual assets) |
| `create/` | `cargo sunrise-mod check` | Pass (exit 0, the same warnings as main) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `aliases`, `client3`, `client2`, `kinetic-parts`, `edge`, `reload` and `rewrite` | `cargo sunrise-mod check --with <this branch>/create` | Pass (all 7) |
| `create/` with `aliases` | `sunrise-launcher native-build`, and again with `--server-output` | Pass |

The new glue tests:
- Each state of a block acting as Create's maps to Create's state with the same values. Its own extra property and
  a different property order make no difference.
- A block missing one of Create's properties is refused, and so is one missing a value Create writes or having a
  value Create lacks.
- A copper clutch acting as Create's clutch, in the fake server:
  - its states get ids of their own, which give the state back and carry Create's clutch's facts;
  - a structure's numbering keeps it;
  - placed, the network has a clutch there;
  - Create's powered clutch written onto it via `set_state` keeps the copper block, waxed;
  - `replace_state` overwrites the alias with Create's own block (for schematicannon, worldshaper and symmetry wand);
  - another block written there replaces it;
  - Create's own clutch is written unchanged.
- `acts_as` refuses bad ids, reserved namespaces, unknown Create blocks, unsupported Create blocks, and `create:kinetic`
  itself. It also refuses a block registered with `register_part`, and another block of that block's type.
  `register_part` refuses a block acting as Create's, another block of that block's type, and `create:kinetic`.
- A copper shaft replaced by `create:shaft` on the same axis is taken out of the network and put in again, so the
  new block entity gets its speed. A change of the copper shaft's own property alone keeps its block entity.
- A copper shaft and a copper large cogwheel are drawn with their own models, not Create's partials.
- Brackets stay on when only a block's own property, such as `oxidation`, changes. They come off when its axis or its
  block changes.
- Middle-click on a block acting as Create's gearbox does not give `create:vertical_gearbox`.
- Create's saved fields are not written onto other blocks sharing a block entity type, nor onto a block that failed
  to act as Create's.
- A structure carries a block's own block entity data, both for a block acting as Create's and for one that failed to,
  sharing its type.

### Fixes before the PR

A second look against the review notes of #815 to #817 found these, now fixed:
- A block acting as Create's shaft or cogwheel was drawn turning with Create's model. Now it is drawn with its own
  model, turning. Its large cogwheel turns at the large cogwheel's phase, and Create's shaft through it is not drawn.
- A block acting as Create's replaced by Create's own block, or by another block acting as the same one, kept the old
  block entity's place in the network. The new block entity got no speed until something else changed. It is now
  taken out and put in again.
- On a structure, a block acting as Create's lost its own block entity data. It is now carried. A block that failed to
  act as Create's, but shares a block entity type with one that did, keeps its data too.
- Middle-click on a block acting as Create's gearbox gave `create:vertical_gearbox`. It now gives nothing, and the
  block's own pick applies.
- Brackets came off when a block acting as Create's changed only a property of its own, such as `oxidation`.
- `acts_as` and `register_part` accepted Create's own block entity type, `create:kinetic`.
- Create's saved fields were written onto other blocks of a shared block entity type.
- The schematicannon, worldshaper and symmetry wand wrote Create's block onto a block acting as it, keeping that block.
  They now place Create's block, as they would over any block.

### In game

The probe is `create-api-probes/aliases`. Each of its blocks has an `oxidation` property that Create's blocks lack:

| Probe's block | Template | Acts as |
|---|---|---|
| `copper_shaft` | iron chain | `create:shaft` |
| `copper_clutch` (with `powered`) | quartz pillar | `create:clutch` |
| `copper_encased_shaft` | quartz pillar | `create:andesite_encased_shaft` |
| `copper_cogwheel` | iron chain | `create:cogwheel` |
| `copper_large_cogwheel` | iron chain | `create:large_cogwheel` |
| `copper_gearbox` | quartz pillar | `create:gearbox` |
| `copper_gearshift` (with `powered`) | quartz pillar | `create:gearshift` |

A bad clutch (glass template) has no `axis`. The probe builds pairs of rigs at y=200, one of its own blocks and one
of Create's, each turned by a creative motor at 16 RPM:
- A line: a copper shaft, a copper clutch, Create's shaft, a copper encased shaft, a copper shaft and the bad clutch.
- Gears: a cogwheel with a cogwheel meshed above it, a gearbox with a shaft out of its side, a gearshift, a shaft,
  and a large cogwheel with a cogwheel meshed diagonally.
- Two shafts three blocks apart, for the belt connector.
- A bearing on a motor, with a copper shaft on top.

Runs:
- Single player, on a private display: once on the branch before the rebase (two builds), once after, and once more
  after the fixes.
- Dedicated server, after the rebase and again after the fixes: `sunrise-server` from the `--server-output` export,
  offline on 127.0.0.1:25575. A remote `sunrise-client --server 127.0.0.1:25575` joined it, with the image built from
  the same sources.

Logs are in `create-api-probes`: `run-O1-sp.log`, `run-O2-ds-server.log`, `run-O2-ds-client.log`, `run-O3-bearing.log`
(the bearing checks below), `run-O4-fixes-sp.log`, `run-O5-ds-fixes-server.log` and `run-O5-ds-fixes-client.log`.

| Check | Probe's blocks | Create's own |
|---|---|---|
| Registration (both runs, both sides) | `acts_as` → `Ok` for all eight. A second call → `AlreadyRegistered`. `create:mechanical_press` → `Unsupported`. `register_part` on a block acting as Create's → `ActsAsCreate`, and on another block of the gears' type → `ActsAsCreate` too | |
| World open | The game log warns, on server and client: ``apiprobe:bad_clutch can't act as create:clutch: it has no property `axis` `` | |
| Turning | All of the line turns at 16 RPM; the bad clutch reads `None` | All 16 RPM |
| Gears (both runs) | Cogwheel 16, meshed cogwheel −16, gearbox 16, its side shaft 16, gearshift −16, shaft −16, large cogwheel −16, its meshed cogwheel 32 | The same at every position |
| Redstone block on the gearshifts (t=200 to 300, both runs) | `apiprobe:copper_gearshift[…,oxidation=weathered,powered=true]`. Downstream reversed: shaft 16, large cogwheel 16, meshed cogwheel −32. Then back | `create:gearshift[…,powered=true]`; the same speeds |
| Redstone block beside the clutches (t=200 to 300) | `apiprobe:copper_clutch[…,oxidation=weathered,powered=true]`; downstream 0, then 16 again | `create:clutch[powered=true]`; the same speeds |
| First shaft broken, then put back (t=400, 460) | Downstream 0, then 16 | The same |
| Belt connector on the two shafts (both runs) | The first click records no shaft on the item, and neither click places a belt: the shafts stay as they were, with air between them | The first click records `create:belt_first_shaft`; the second places `create:belt` start, middle, middle, end |
| A bearing that starts turning with a shaft on it (shaft and bearing placed, then the motor; single player) | Assembles by itself (`assembleNextTick` from `onSpeedChanged`): the copper shaft leaves the world and a `create:stationary_contraption` collider appears | The same with Create's shaft |
| Bearing, clicked with an empty hand on a corner of its top face (both runs) | Assembles: the copper shaft leaves the world. On the contraption it is drawn, turning (frames 0.4 to 0.5 s apart show it at different angles). Clicked again, it is put back as `apiprobe:copper_shaft[axis=x,oxidation=weathered]` | Clicked while turning, it comes apart and puts back `create:shaft` (`run-O3-bearing.log`) |
| Wrench on a shaft's top | `apiprobe:copper_shaft[axis=z,oxidation=weathered]`; it stops turning | `create:shaft[axis=z]` |
| Wrench, sneaking, on the encased shaft | `create:shaft[axis=x]`, as upstream for a subclass | `create:shaft[axis=x]` |
| Andesite casing on a shaft | Not encased (`EncasingRegistry` has no forms for it); the casing is placed as a block above | `create:andesite_encased_shaft` |
| Client reads (both runs) | `create::api::kinetics::client::speed` matches the server at every position, gears included | The same |
| Drawn, after the fixes | Each copper block is drawn with its own model (the iron chain's), turning. Between frames 0.35 s apart, 245 to 339 px changed in each copper shaft's region, 441 at the cogwheel, 499 at its meshed cogwheel and 637 at the large cogwheel; 0 at the still quartz blocks and the floor. On the remote client the same: the changed pixels between two frames lie on the turning shafts and gears only | Turning |
| Drawn, before the fixes | Create's shaft model at the copper shafts, turning (3795 of 7500 px changed in the region) | Turning |
| `/setblock` of `create:shaft` over the second copper shaft, then of the copper shaft over Create's (t=520, 560, after the fixes; both runs) | The new block reads 0 in the tick it is placed and 16 RPM 20 ticks later, both ways. The client reads the same; on the server, the swap was done again by hand while the remote client watched, and it read 16 RPM after each | |
| Wooden bracket on a copper shaft, then `/setblock` to `oxidation=bare` and then to `axis=z` (after the fixes) | The bracket stays through the `oxidation` change; on the axis change it comes off and drops as an item | |
| Bearing with a copper shaft holding `Custom: 42` (set with `/data merge`), assembled and taken apart by clicks (after the fixes) | Put back as `apiprobe:copper_shaft[axis=x,oxidation=weathered]` with `Custom: 42` | |
| Middle-click in creative (after the fixes) | On the copper gearbox: nothing is picked, as the probe's block has no item | On Create's gearbox: `create:vertical_gearbox`, as upstream |
| Save, quit, reopen | Same speeds and states as before | The same |
| Rope pulley carrying a copper shaft down | Put back as `apiprobe:copper_shaft[axis=x,oxidation=weathered]`, also when saved and reopened while it moved | `create:shaft` |

The wrench, casing, save and rope pulley rows, and the drawing before the fixes, are from the runs before the
rebase. The rows marked "after the fixes" are from the single-player run on the branch as it is now, and the server run
where it says so. That server run also repeated the registration, turning, gears, redstone and client rows, with the
same results. The rest were seen after the rebase and before the fixes.

#### Found while testing

On the first build of this branch, a block acting as Create's read with Create's state's id. A structure numbers
its states by that id, so a rope pulley put a copper shaft back as `create:shaft`. This was seen in game on that
build. Now each of the block's states has an id of its own after Create's: the engine's table gives it Create's
state's facts, and `states::state` gives back the block's own state.

After the rebase onto #817, `register_part` attaches Create's overstress effects to the block entity type too. A
block and a block acting as Create's sharing one type would attach them twice, which stops the game's start. Both
calls now refuse a type the other has used.

#### Not tried

- Goggles and the overstress effects on a block acting as Create's. They come from the same attachments as the
  turning, so they reach the block's type, but nothing was overstressed and no goggle overlay was read.
- The encased cogwheels, and Create's brass encased forms.
- A belt connector from Create's shaft to a block acting as one. It takes the same check as the two clicks above.

#### Also seen

On the first runs, the copper shaft placed on the bearing at setup was gone a tick later, and Create's shaft did the
same. That shaft was not lost. The probe placed the motor, the bearing and the shaft in the same tick, and Create's
bearing assembles when it starts turning, so it took the shaft at once. The structure then turned unseen above the
bearing, since the probe's log only reads blocks in the world.

The bearing test then put a new shaft into that structure's space with `/setblock`. So the first click took the
running structure apart. It put the shaft from setup back at its nearest quarter turn, over the new one: on axis z in
single player and axis x on the server, where it looked as if nothing had changed. The next click assembled the new
shaft each time.

Both effects were then made on purpose with fresh bearings, one with the probe's shaft and one with Create's (log
`run-O3-bearing.log`):
- the motor placed last started each bearing, which took its shaft;
- a new shaft was placed into each structure's space, `apiprobe:copper_shaft[axis=y,oxidation=bare]` and
  `create:shaft[axis=y]`;
- a click on each bearing put back its own shaft, `apiprobe:copper_shaft[axis=z,oxidation=weathered]` and
  `create:shaft[axis=x]`.

The placed Create shaft dropped as an item, as upstream's `Contraption.addBlocksToWorld` breaks a block in the way.
The probe's shaft has no item. Both blocks behaved the same, so this is Create's behaviour and not from this
branch.

## `create::api`: other mods' kinetic parts on the client (branch `addon-api-client`), in game on Dev `814d486`

### Round 2: review of #817 and #816 follow-up

Changes from the review of #817 and the follow-up from #816:
- `client::face_speed` now reads `Speeds[1]` for a running `create:sequenced_gearshift`'s non-source face (horizontal
  and vertical), instead of building `Split(0.0)` from `Settings::default()`.
- `synced_keys` (`glue/kinetics.rs`, `synced_speeds`) now includes `Freezes`, so a kept draw first seen while `/tick
  freeze` is active gets a new update tag on `/tick unfreeze` and starts turning again.
- #816 follow-up:
  - `write_addon_fields` drops `KineticState`, `create:part` and `Gen` when there is no part at `pos`, so stale saved
    keys don't outlive the part.
  - When an unsaved addon part (e.g. one saved with `None` whose callback answers a part at the next load) loads in the
    same tick as saved parts of its network, its first kinetic tick waits until after the load walk (`deferred_addons`)
    so it doesn't initialize the network ahead of `init_from_te` (which otherwise still left the line at 96 of 0 SU when
    the load loaded before the shaft and motor).
  - Documented on `PartFn` and `register_part` that a switched-off part should return `Some` with zero figures rather
    than `None`.
  - Saved `Stress`, `Capacity`, `AddedStress` and `AddedCapacity` are clamped to `>= 0.0` in both `saved_from_nbt` and
    `Kinetics::restore_state`.
  - Removed the duplicate `events.append(&mut self.pending_events)` right after `apply_waiting()` in `Kinetics::solve_with`
    (the append at the end of `solve_with` already collects them, preserving pre-#816 event order for Create's blocks).
- Smaller items from #817:
  - `write_addon_fields` and `refresh` (`publish_saved`) now restore `Gen` when a part generates or has capacity (and
    drop stale `Gen` otherwise), so a generator turned by a faster motor keeps its own generated speed after
    `replace_data`.
  - `addon_parts::is_part` checks for a block entity before formatting the aimed block's state string in `hud::aimed`.
  - `sources::indicators::spawn` falls back to `k.part(pos)?.axis` with `KineticBlock`'s default radii `(0.75, 0.65)`
    for addon parts, and `sources::Sources::entity_place` queues indicators for registered addon blocks too.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (568 glue tests: 567 + 1 new, plus expanded `face_speed`, `synced_keys`, `Gen` restore and negative-save assertions) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1466 + 1 engine tests: 1465 + 1 new `negative_saved_stress_and_capacity_shares_clamp_to_zero`; `worlds_without_another_mods_part_solve_as_before` unchanged) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| Mods depending on `create` | `cargo sunrise-mod check --with <this branch>/create` on `client3`, `client2`, `client`, `kinetic-parts`, `rewrite`, `edge`, `reload` | Pass (all 7) |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked` (65 tests), `registry --out ../../create --check` | Pass |

#### In game (single player and dedicated server + remote client)

On Dev `814d486` (native image built with `create/` and throwaway probe `client3`), run twice: once in single player
(`sunrise-client` on Xvfb) and once with a standalone dedicated server (`sunrise-server` on port `25575`) and a separate
remote `sunrise-client --server 127.0.0.1:25575`.

The probe builds two lines in chunk `0, 0` at `y = 200`:
- Line 1: `apiprobe:motor` (16 RPM, 8 SU/RPM, kept draw via `client::spin` + `event.draw.keep()`), `create:shaft`,
  `create:sequenced_gearshift[axis=x,vertical=false]` configured with `TURN_DISTANCE` 128 `BACK_FAST` (`-2x`) triggered
  by a redstone block, `create:shaft`, and `apiprobe:gear` (gearbox about y) with shafts on its sides.
- Line 2: a 64 RPM `apiprobe:motor` driving a 16 RPM `apiprobe:motor` (`slow_gen`); at server tick 180 `slow_gen` calls
  `replace_data({rpm: 16})` (dropping all Create keys) followed by `refresh`.

In both runs the player had never seen chunk `0, 0` before `/tick freeze` (teleported to `30000 120 30000` in single
player; on the dedicated server, `/tick freeze` ran before the remote client joined). The player was then teleported
in front of Line 1 while frozen, screenshots were taken 0.7 s apart, `/tick unfreeze` was run, and two more screenshots
were taken 0.7 s apart.

| Case | Single player (`run-N1-sp.log`) | Dedicated server + remote client (`run-N2-ds-*.log`) |
|---|---|---|
| First seen while frozen -> unfreeze (kept draw) | `submit motor #1 rpm=0 freezes=Some(1) frozen=Some(true)` -> after unfreeze `submit motor #2 rpm=16 freezes=Some(2) frozen=Some(false)`; shafts stand still while frozen and turn together across the 0.7 s thaw frames | The same: `submit motor #1 rpm=0 freezes=Some(1) frozen=Some(true)` -> `submit motor #2 rpm=16 freezes=Some(2) frozen=Some(false)`; shafts stand still in `ds-frozen1/2.png` and rotate in lockstep across `ds-thaw1/2.png` |
| Running sequenced gearshift `client::face_speed` | `[None, None, None, None, Some(16.0), Some(-32.0)]`, matching server `face_speed` (`Some(0.0)` on both shaft faces while frozen) | The same, matching server `face_speed` over the network |
| Addon gearbox `client::face_speed` | `[None, None, Some(32.0), Some(-32.0), Some(-32.0), Some(32.0)]`, matching server `face_speed` | The same, matching server `face_speed` over the network |
| `slow_gen` after `replace_data` + `refresh` | `speed=Some(64.0) theory=Some(64.0) Gen=Some(16.0)` | The same: `speed=Some(64.0) theory=Some(64.0) Gen=Some(16.0)` |
| Overstress & recovery flash | `flash_color` red then green on both `MOTOR` and `GEAR`, `submit motor #3 rpm=0` -> `#4 rpm=16` | Ran on server while frozen before client joined (not observed on remote client) |
| Logs | No error or panic from either mod (only narrator missing `libflite`) | No error or panic on server or client (only narrator missing `libflite` on client) |

Not tried in game in this round: rotation indicator sparks visually through goggles on an addon generator, and reloading
a world after `part = None` (covered by the new unit test).

### Round 1

On main after #816 (`e444c076`), with the same machine, toolchain and SDK.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (567 glue tests: 564 + 3 in `api::kinetics`) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1465 + 1 engine tests: 1464 + 1 in `world`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| Mods depending on `create` | `cargo sunrise-mod check --with <this branch>/create`: the in-game test mod below (an update tag of its own carrying `synced_keys`, a renderer calling `client::spin` and tinting with `client::flash_color`, the client reads), and the first version of it and the four test mods of #816 | Pass |
| `tools/create-data/` | `cargo +1.99.1 run --locked -- registry --out ../../create --check`, `cargo +1.99.1 test --locked` | Pass (65 tests; the tool is unchanged) |

The new tests check that:
- an addon part starts where Create starts its shafts, cogwheels and large cogwheels, on every axis and at several
  positions;
- a registered block's update tag carries exactly Create's keys its clients read: the speeds and the speed it
  generates (`Gen`);
- `client::face_speed` gives each face what the server's `face_speed` gives, for a gearbox, a gearshift and a half
  shaft, from each source face and from none;
- (engine) a generating addon part is queued to tell its clients its speed when it is placed, when its speed
  changes, when it stops generating, and when a change that waited for the solve after a chunk load applies. A new
  capacity alone, or the same part again, queues nothing. Without the queueing in `apply_addon_part`, the test fails
  at its first change.

### What the rebase and a second look found

Rebased onto #816, the branch had one conflict (`addon_parts.rs`, beside #816's `data_replaced`). Read again against
#816's changes, it had these gaps, fixed here:

1. **A generating part's `Gen` could stay stale.** The glue queued an addon generator's `Gen` when it set the part.
   After #816 a change can wait for the solve (a chunk load); one that applied after the queue was read was never
   told, and the goggles then counted capacity at the old speed. The engine now queues the part itself when its
   generated speed changes (`Kinetics::take_addon_generated`), including a waited change. A part that stops
   generating is now told 0.
2. **No per-face read on a client.** `create:source_face` was synced but nothing read it, so an addon gearbox or
   gearshift couldn't draw its ends turning the right way. `client::face_speed` is the server's `face_speed` from what
   the client was sent (`GearboxRenderer`).
3. **No overstress effects.** Create's smoke, cloud and red or green flash (`KineticEffectHandler`) were attached
   only to Create's own kinetic block entity type. Every `KineticBlockEntity` has them upstream, so they are now
   attached to an addon's type with Create's part, and `client::flash_color` gives the flash for its own draws.
4. **Docs.** On a client the part function is asked with the data the client has; the client reads and goggles
   depend on that. An addon with its own update tag must attach its part before `register_part`, or Create's tag
   goes instead.

Checked and left as it was: Create's own update tag also carries `Freezes`, a count that changes at `/tick freeze`
and its end. In game an addon's drawn shaft stopped while frozen and turned again after without it, redrawn each frame
or kept on the animation clock, as Create's shaft beside it did (the branch before these fixes, whose `synced_keys`
lacks it, runs F-old and K-old; and run M4). So `synced_keys` doesn't carry it.

Not fixed, open questions for review: turning machinery's ambient hum and cog clicks play for Create's own blocks only
(upstream every `KineticBlockEntity` hums unless `isNoisy` is false); goggle lines of an addon's own; parts on moving
contraptions.

### In game

On a Linux client of the same build (the native image's `sunrise-client` on a private display, driven with
`sunrise-ctl`), in new creative worlds. The test mod (`client2`): a glass motor at a speed the mod keeps (32 RPM,
8 SU of capacity per RPM) with an update tag of its own, drawing a shaft inside it with `client::spin`; Create's shaft;
the mod's own gearbox (axis y, 1 SU per RPM) with Create's shafts on its sides. At server tick 300 the motor goes to
64 RPM with `refresh`. From 700 to 900 the chunk is unloaded (the player teleported away, the forceload removed) and
the motor's speed set to -16; then it loads again. At 1000 the gearbox's impact goes to 100 SU per RPM
(overstressed), at 1060 back to 1. `/tick freeze` and its end were sent from outside.

| What | This branch (run M4) | Rebased, before these fixes (`22951754`, run M-old) |
|---|---|---|
| Client reads of the motor, every 20 client ticks | 32, then 64, then -16 after the reload, as the server's; 0 while frozen | The same |
| `Gen` in the motor's client data | 32, 64, then -16 after the reload; goggles `256su`, `512su`, then `128su` | The same (the window in fix 1 didn't open in game) |
| `client::face_speed` of the gearbox | The server's on every face, at every reading but the two around the freeze's edges, where the server's last reading was up to 20 ticks old | Not in the API |
| `/tick freeze`, the probe's draw kept (`keep`) | The drawn shaft and Create's stop: two frames 0.6 s apart are identical. After it, both turn again | The same, kept (K-old) or redrawn each frame (F-old) |
| Overstress | `client::flash_color` red (`FFFF3030`) fading to white over about 2 s on both addon blocks, then green (`FF30FFC7`) on recovery | No flash (no effects on an addon's type) |
| The log | No error or panic from either mod | The same |

The screenshots taken for the flash came after it had faded, so the tint itself is shown by the log only.

## `create::api`: other mods' blocks as kinetic parts (branch `addon-api-kinetic-parts`), in game on Dev `814d486`

### Round 3: the second review of #816

The review found that a network's stress and capacity can go wrong around a chunk load and stay wrong: a stress change
between a part's load and Create's first tick counted it twice, and a motor that loaded at a new speed left the old
figures counted. The changes:
- An addon part loads as it was saved: Create saves the part as its network counted it (`create:part`, its shape and
  figures) with its kinetic state, and the loaded part takes that, with the stress figures the saved network counted.
  Addon generators are `Placement` again, not `EveryLoad`.
- The part its mod gives now, and any change to it (`refresh`, a block change, a contraption), waits while its network
  may still hold saved parts that haven't had their first tick: the part itself was loaded and hasn't ticked, or a
  saved part loaded since the last solve's walk (`Kinetics::change_addon_part`, `restore_addon_part`). The solve
  applies it after its walk, in order with any later change. Changes made while nothing is loading apply at once, as
  before.
- A save without `create:part` (none was made by a merged build) loads with the part its mod gives now, at its saved
  speed if nothing drove it.
- `RegisterPartError` prints the SDK's error with `Display`.
- The contraption's `replace_data` asks the addon's mod again only where Create's world holds a part and no Create
  block: two lookups for any other block entity, and no state string.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (exit 0, the same warnings as main) |
| `create/`, `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (564 glue tests: 2 new) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1464 + 1 engine tests: 4 new) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| Four mods depending on `create`: Round 2's three and the new probe below | `cargo sunrise-mod check --with <this branch>/create` | Pass |
| `tools/create-data/` | `registry --out ../../create --check`, `cargo +1.99.1 test --locked` | Pass (65 tests) |

`worlds_without_another_mods_part_solve_as_before` still gives `0x61bc07dd5bc88b79`.

New tests, each checking the network's totals:
- Engine, in `world`:
  - `another_mods_load_changing_as_its_chunk_loads_is_counted_once`: a 16 RPM motor (8 SU per RPM), a shaft and a load
    whose impact goes between 2 and 3 every tick, the first change before Create's first tick after each load; saved
    and loaded 3 times, in both load orders. The stress is the load's impact times 16 and the capacity 128 after
    every tick.
  - `another_mods_motor_loading_at_a_new_speed_leaves_right_totals`: the motor saved and loaded at −16, 8, 32, 16 and
    −4 RPM in turn with a load of 6 SU per RPM, in both orders, read after 20 ticks and again after 200.
  - `another_mods_parts_changing_shape_or_capacity_across_loads_leave_right_totals`: the motor's capacity, shape (a
    shaft end, then a shaft through) and speed changed while unloaded.
  - `another_mods_parts_changing_at_random_across_loads_keep_right_totals`: 200 seeded runs of 60 steps, each step a
    random shape, speed, capacity or impact, some made while unloaded and loaded in either order, some in the tick of
    a load. After each step the parts are the ones the mods gave, nothing broke, and the network's stress and capacity
    are each part's figure at its speed, once, as cached on the part and as summed by the network. Run once at 3,000
    runs: pass.
- API: `an_addon_motor_loading_at_a_new_speed_counts_its_network_once`, the same through the glue's save
  (`write_addon_fields`) and load (`restore_addon_state`), with the part it turns saved too, in both orders, saved and
  loaded five times. Glue: `create:part` round-trips, and a value out of range or a figure that isn't finite or is past
  the limit isn't read.

Run on `79e43922` (the tests added there, the glue load without `restore_addon_part`), all four engine tests and the
API test fail: 192 of 128 SU, overstressed, where 96 of 128 is right; a stress of 48 where 32 is right; a capacity of
128 where 64 is right; a stress of 48 of 128 in the first random run where 24 is right; and the API's 32 where 16 is
right. The random test first failed on this branch before `create:part` was
saved (only the generated speed then): a motor whose shape and capacity both changed while unloaded kept a stale
capacity of 256 on its own part, which the next save carried into the network. Saving the whole part fixed it.

In game, single player on this branch's build (same machine as below), a fourth probe (not committed),
`create-api-probes/reload`, in two runs of one world each. Each line is a motor (8 SU per RPM), Create's shaft and a
load, in forceloaded chunks:
- I: a 16 RPM motor and a load whose own block entity ticker sets its impact between 2 and 3 and calls `refresh` every
  tick, in the level's walk. The second run added I2, the same load changed from `level_tick_pre`, before the walk,
  and I3, changed by the motor's own ticker, as an alternator would.
- J: a load of 6 SU per RPM and a motor whose speed is a setting of its mod's, changed while the chunks are unloaded:
  16, then −16, 64, 16, 8 and −32. The first run had J1 (the motor placed first) and J2 (placed last). The second had
  six lines, the motor first or last and at either end, in two chunks.

The chunks were unloaded (`forceload remove`) and loaded again (`forceload add`) every 100 ticks, five times. Each
line's speeds, stress and capacity were read every 10 ticks and on each of the first 5 ticks after each load, and
checked by `check-K.py`:

| Case | This branch | `79e43922` |
|---|---|---|
| I, every reading, five loads (the first run went on to about 10,600 ticks) | 16 RPM, stress the load's impact that tick times 16 (32 or 48), capacity 128 | The same |
| I2, the first tick after each load | As above | The stress a tick behind (32 where the impact was already 3), right from the next tick |
| I3, and I2 after that tick | As above | The same as this branch |
| Every J line at each new speed, from the first tick after the load | That speed on all three, stress 6 and capacity 8 per RPM of it (96 of 128, 384 of 512, 96 of 128, 48 of 64, 192 of 256), never overstressed | The same as this branch |
| Unloaded | `None` | `None` |

On this branch: 4,641 readings in the first run and 693 in the second, each as expected. On `79e43922`: 240 and 585,
all as expected but those five I2 readings. So in game, these probes didn't open the window the engine tests show
on the old code (a part changed before its own first tick after a load, or a speed change reaching parts before
theirs): the old code's totals didn't grow there. The fix is shown by the engine and API tests above, and the game
shows the fixed branch right in every case. No panic or error in any of the four logs.

### Round 2: the review of #816

The changes:
- A part that changes while it runs now changes the way Create's own block entity does:
  - A new shape (shafts, cogs, a gearbox) leaves the network first and joins again on its next tick, as
    `KineticBlockEntity.switchToBlockState`.
  - A new generated speed alone goes through `GeneratorBlockEntity.updateGeneratedRotation`.
  - New stress figures alone update the network in place, as `updateCapacityFor` and `updateStressFor`, with no
    detach and no flicker.
- An addon generator loads at the speed its mod gives now (`EveryLoad`, as `CreativeMotorBlockEntity`), not at its
  saved one.
- Figures are limited to ±`FIGURE_LIMIT` (1,000,000), and stress figures below 0 count as 0.
- `register_part` refuses an id that isn't `namespace:path`, and the `create` and `minecraft` namespaces. It returns
  `RegisterPartError`, which is `#[non_exhaustive]`.
- A part the solver breaks leaves nothing behind: no entry in the block-entity walk or the column.
- A contraption that puts an addon block back with its data asks the addon's mod for the part again.
- `PartQuery::data`'s doc lists `Freezes`.
- Found by this round's probe on the old code: two `register_part` calls with one block entity type (two blocks of
  one type, which the docs invite, or a block registered twice) attached Create's part to that type twice. The SDK
  then refused the game's start ("`AddonKinetics` is attached to `apiprobe:motor` twice"). Create's part is now
  attached once a type.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/`, `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (562 glue tests: 553 + 8 in `api::kinetics` + 1 in `glue::addon_parts`) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1460 + 1 engine tests: 1443 + 17 in `world`) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| Three mods depending on `create` | `cargo sunrise-mod check --with <this branch>/create` | Pass |
| `tools/create-data/` | `registry --out ../../create --check`, `cargo +1.99.1 test --locked` | Pass (65 tests) |

`worlds_without_another_mods_part_solve_as_before` still gives `0x61bc07dd5bc88b79`.

New engine tests, each also run on the code before this round:
- a running motor turned to another face;
- its stress figures changed;
- a load's impact changed every tick for 400 ticks, its flicker score still 0;
- a driven motor turned away, at −8 on the far face and at 4 facing up;
- a large cog that loses its cog;
- a motor loaded after its mod's speed changed;
- a motor stopped and started in place;
- a driven load that changes shape;
- a column unloaded and loaded;
- a state that isn't a part, and back;
- a part the solver breaks.

Six of them fail on the old `set_addon_part`. The load test fails with `Placement`. The API's load test fails without
`EveryLoad`. The API also tests the limits and the refused ids.

In game, single player on this branch's build (same machine as below), a third probe (not committed) in one world.
Its motor (`apiprobe:motor`, and `apiprobe:motor2` of the same block entity type) is a shaft end at its data's `rpm`
(or exactly `gen`) with `cap` SU per RPM; its load has `impact` SU per RPM. The readings are from the log, 20 ticks
after each change unless the line says otherwise.

| Case | Result |
|---|---|
| `register_part` with `create:shaft`, `minecraft:furnace`, `motor`, `apiprobe:`, `:motor`, `Apiprobe:motor`, `apiprobe:mo tor` | Each refused: the first two "in a namespace another mod can't register parts in", the rest "not a namespaced block id" |
| Then `apiprobe:motor` twice and `apiprobe:motor2`, all with the motor's block entity type, and `apiprobe:load` | `Ok(())` each; the game starts, and `motor2` placed with a shaft turns it at 32 |
| A lone motor at 32 RPM facing east, shafts east (axis x) and above (axis y); `/setblock` to `facing=up`, then back | Motor, east, above: `32, 32, 0`; turned up `32, 0, 32`; back `32, 32, 0` |
| A motor at `gen` 16 driving a shaft into a motor at `gen` 8 facing it; the driven one turned east at −8, then up at 4 | `16, 16, 16`; then `16, 16, -8`; then `16, 16, 4`; never broken |
| A motor and a load of 16 SU per RPM at 32 RPM; `cap` 4, 32, 1, 8, 32 with `refresh` | Overstressed (512 of 128); 512 of 1024 at 32 RPM; over (512 of 32); over (512 of 256); 512 of 1024 at 32 RPM |
| The same line, the load's `impact` between 1 and 2 with `refresh` every tick for 400 ticks | 32 RPM at every reading (every 50 ticks), the load still there at the end, 64 of 256 |
| A 512 RPM motor (`setblock … {rpm:512}`) put on the end of a creative motor's line, 9 times | Gone within a tick each time (the cell air, the read `None`), the line at 16; a load put there afterwards turns at 16 (256 SU) |
| A motor at `rpm` 48 and a load at `impact` 4 at x 4000, `forceload remove`, then `forceload add` | 48 RPM, 192 of 384; unloaded: `None` on all three and the block unreadable; loaded again: 48 RPM, 192 of 384 |
| The same, its `rpm` set to 24 with no `refresh` the tick before `forceload remove` (a third run) | Still 48 until the unload, saved at 48; loaded again at 24 on all three, 96 of 192: the speed its mod gives now |
| A motor at `rpm` 64 pushed one block by a mechanical piston | The piston `extended`, the motor in its new cell, at 64 RPM (capacity 512) |

No panic or error in the log (only the narrator's missing `libflite`).

The same probe on the commit before this round (`7f688c2`), with a copy that skips the refused ids and registers
`apiprobe:motor` once (so `motor2` isn't a part there). With the full probe, that commit's game refused to start, as
above.

| Case | On `7f688c2` |
|---|---|
| The lone motor turned up | `0, 0, 0` and capacity 0, and still 0 after it was turned back east |
| The driven motor turned east at −8 | Destroyed (the read `None`; the later `merge_data` found no block entity) |
| The capacity changes | Capacity 0 and everything at 0 from the first change on, even at `cap` 32 |
| The load's impact changed every tick | Destroyed by t=350; the cell air at the end |
| The 512 RPM motor | As on this branch: gone each time, the line at 16, a load afterwards at 16 |
| The chunk unloaded and loaded | As on this branch, at 48 |
| The `rpm` 24 set with no `refresh`, then the reload | 48: the saved speed, not its mod's |
| The pushed motor at `rpm` 64 | 64, as on this branch: this case doesn't show the contraption's `refresh` is needed |

No panic or error in these logs either.

### Round 1

On main at #815 (`32530f5`), with the same machine, toolchain and SDK. This branch takes #815's review changes as they
are: the server's `speed` and `face_speed` take the server host, and `Stress.impact` is `Stress.applied`. The checks
below are from after the rebase onto `32530f5`, whose tree is the one #815's branch had when the in-game runs below
were made.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (558 glue tests: 553 + 5 in `api::kinetics`) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1449 + 1 engine tests: 1443 + 6 in `world`: five `another_mods_part_*` and `worlds_without_another_mods_part_solve_as_before`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| A mod depending on `create` | `cargo sunrise-mod check --with <this branch>/create`, registering a block of its own with `register_part` and calling `refresh` | Pass |
| `tools/create-data/` | `cargo +1.99.1 run --locked -- registry --out ../../create --check`, `cargo +1.99.1 test --locked` | Pass (65 tests; the tool is unchanged) |

The unit tests cover the engine's side and the API's:
- The engine: another mod's part turns Create's shafts, changes in place, stops what it turned when it goes, leaves
  with its column, and, placed after the level's block-entity walk, turns on its next turn. An addon load of 128 SU on
  an addon motor's 64 overstresses the network (speed 0 on all three parts), and a smaller impact frees it.
- The API: each `KineticPart` builder is the engine part Create builds for its own block of that shape; figures that
  aren't finite count as 0; a network mixing the two reads as Create's own.
- Data the addon rewrote: a save after the addon dropped Create's keys, or left them stale, writes them again from the
  live state and keeps the addon's own key, and a world loads from them turning as before. A load with no keys, a
  `KineticState` that isn't a compound, or one with nothing readable in it, doesn't panic, and the part turns again on
  the next solve.

The hooks between them (`block_changed`, the block entity's load and save, `refresh`) were not exercised: the SDK's
fake host answers no block names.

Worlds without another mod's part solve exactly as on main:
- `worlds_without_another_mods_part_solve_as_before` runs a build of Create's own blocks for 40 game ticks, with two
  lines of motors meeting head-on, a shaft broken and put back, and a motor taken away. It hashes every part's speed,
  network and overstress after each tick, and every event. The expected hash, `0x61bc07dd5bc88b79`, is what the same
  run gives on main's engine (`0df36eb`). It also checks that a world where another mod's part came and went gives
  the same hash.
- At scale, with the scratch binary below: the 32,768-block build, run for 200 ticks with a shaft broken or put back
  each tick, hashes every part's speed, network and overstress and every event to `0x593e3bdcb2dd2cc3` on both main's
  engine and this branch's.

What it costs a game with no part of another mod's: each block change reads one flag twice, and the level's
block-entity walk looks for a part only at a position with no state of Create's, which only another mod's part puts
there. Timed in the engine alone with a scratch binary (not committed): 256 lines of a creative motor and 63 shafts on
two heights (32,768 kinetic blocks), one shaft broken or put back each tick, then the block-entity walk and `tick`;
2,000 ticks a round, ten rounds alternating main's engine and this branch's on one pinned core.

| Per game tick | Main | This branch |
|---|---|---|
| Mean (median of the rounds) | 4.85 ms (rounds 4.79 to 4.98) | 4.88 ms (4.79 to 4.94), +0.6% |
| Median (median of the rounds) | 4.75 ms (4.69 to 4.78) | 4.77 ms (4.69 to 4.83), +0.4% |

The difference is smaller than the spread between rounds.

Runs on 2026-12-07 of Dev `dev-2026-12-02-814d486` on Linux x86_64 (AMD Ryzen 5 5600X), on the branch from #809
(`dfeee7e`) and again after the rebase onto #812 (`0df36eb`): a dedicated server exported by `sunrise-launcher` 1.4.1 (`native-build --server-output`), with this branch's `create/` and a probe mod built
together. The probe declares `apiprobe:motor` (a shaft end on its facing, the block entity's `rpm` or 32, 8 stress
units of capacity per RPM) and registers it. At tick 40 it sets a shaft (axis x) at 1 100 0, a gearbox (axis y) at
2 100 0 and the motor facing east at 0 100 0, then logs the reads every 20 ticks.

| Case | Result |
|---|---|
| `register_part` as the game starts | `Ok(())` |
| The motor placed by `/setblock` | From t=60: 32 RPM on the motor and shaft, `Some(32.0)` and `Some(-32.0)` on the gearbox's west and east, capacity 256, not overstressed |
| At t=200, `rpm` set to 64 in the motor's data, then `refresh` | `refresh` answered `true`; at once 64 RPM, `Some(64.0)` and `Some(-64.0)` on the gearbox, capacity 512 |
| At t=300, the motor set to air | The motor reads `None`, the shaft and gearbox `Some(0.0)`, the capacity 0 |
| The world saved with the motor at 64 RPM, the server started again (the probe's `setblock`s then change nothing) | From t=60: 64 RPM through the gearbox and capacity 512, from the block entity's load alone |
| PR1's read probe on this branch | As on `addon-api-reads` |

The first run, before the last change to `set_addon_part`, failed the placement: the motor, shaft and gearbox read
`Some(0.0)` and the capacity 0 until `refresh`. A part placed outside the level's walk of its block entities (by a
command, or by another mod's tick) was never in that walk, so the kinetic solve, which then ticks only the walk's
late arrivals, never gave it its first tick. `set_addon_part` now registers the part's position in the walk, as a
block entity of Create's own is, and the walk gives a position with a part but no state of Create's its kinetic
turn. The engine test `another_mods_part_placed_after_the_level_walk_turns_on_its_next_turn` fails without the
change. Every case above is from the runs after it, which gave the same results on both bases.

A second probe, after #814, tried data the addon rewrote and an addon load. It ran on the same server build with this
branch, in one world started twice. Its blocks were a motor (32 RPM, 8 SU of capacity per RPM) and a load (16 SU of
impact per RPM until its data said otherwise):

| Case | Result |
|---|---|
| The motor's data replaced with `{rpm: 32}` (`replace_data`), no `refresh` | Its keys were only `rpm` then and 20 ticks later; the reads stayed at 32 RPM and capacity 256 |
| Then `refresh` | `true`; 20 ticks later `KineticState`, `Speeds`, `Theory`, `Over` and `create:source_face` were back |
| The load placed against the gearbox | Overstressed: impact 512 against capacity 256, the motor, shaft and load at 0 |
| The load's `impact` set to 4, then `refresh` | Within 20 ticks 32 RPM again, impact 128 against 256, not overstressed |
| The motor's data replaced again, 20 ticks before `stop` | Its keys were only `rpm` on the last tick before the save |
| The same world started again | As loaded, the motor's data held `KineticState`, `Speeds` and the rest again (written by the save), and it read 32 RPM, impact 128 against 256, from t=60 |

No panic or error in either log.

After the rebase, both probes ran again (changed only to pass the host to `speed` and `face_speed`), in single player
on this branch's build on Dev `814d486` (Linux x86_64, AMD Ryzen 7 7735HS, llvmpipe on a private Xvfb display), so the
server reads ran on the integrated server:
- The first probe: `register_part` `Ok(())`; from t=60 32 RPM on the motor and shaft, `Some(32.0)` and `Some(-32.0)`
  on the gearbox, capacity 256; after `refresh` at t=200, 64 RPM and capacity 512; with the motor set to air at t=300,
  the motor `None` and the rest `Some(0.0)`, capacity 0. As before.
- The second probe, in one world started twice: after `replace_data` only `rpm`, the reads unchanged; `refresh` put
  Create's keys back; the load overstressed the network (`applied: 512.0, capacity: 256.0`) and its impact of 4 freed
  it (`applied: 128.0`); on the second start the motor and load held Create's keys as loaded and read 32 RPM,
  128 against 256, from t=60. As before.

The run with the motor not removed and its world started again was not repeated; the second probe covers a load
from the saved keys.

After the rebase onto `32530f5`, both probes ran once more the same way, the second in one world started twice. Every
line matched the runs above.

Not tried in game: a client (rendering and goggles on another mod's part).

Timed in game on the same server and machine, on `0df36eb`: a probe mod builds 256 lines of a creative motor and 63
shafts (16,384 kinetic blocks) and runs `/tick sprint 1100`. It times 500 whole ticks with only the build turning,
then 500 with a 16x16x16 cube switched between stone and air every tick (4,096 block changes a tick), and that
`/fill` alone. Three variants: main; this branch; and this branch with a probe that registers a part it never
places, so every block change takes the registered path. Three rounds each, interleaved, a new world each time.
Medians of the rounds' medians:

| Per tick | Main | This branch | This branch, a part registered |
|---|---|---|---|
| Whole tick, build only | 3.06 ms | 2.95 ms | 2.97 ms |
| Whole tick, build and 4,096 block changes | 23.33 ms | 22.41 ms | 22.06 ms |
| The 4,096 block changes' `/fill` alone | 15.94 ms | 16.31 ms | 16.15 ms |

The whole ticks show no cost. The `/fill` alone reads 0.2 to 0.4 ms (1 to 2%) slower on this branch in every round,
about 75 ns a block change, with or without a registered part; yet the whole ticks that contain it read faster. Each
round was a new world with its own terrain around the cube.

Again with the world seed fixed (12345) and the server pinned to four cores: main and this branch with no part
registered, five rounds each, interleaved. Medians of the rounds' medians, with their range:

| Per tick | Main | This branch |
|---|---|---|
| Whole tick, build only | 3.06 ms (3.05 to 3.19) | 3.07 ms (3.02 to 3.12) |
| Whole tick, build and 4,096 block changes | 20.86 ms (20.62 to 21.45) | 20.96 ms (20.77 to 21.85) |
| The 4,096 block changes' `/fill` alone | 16.28 ms (16.09 to 16.46) | 16.43 ms (16.29 to 16.52) |

On every line this branch's median is inside main's range. The largest gap is on the `/fill` alone: 0.15 ms for
4,096 block changes, under 1%.

## `create::api`: kinetic reads for other mods (branch `addon-api-reads`) in game on Dev `814d486`

### Round 2: the review of #815

Changes: the client reads count every belt segment and answer `None` for all three before the block entity has sent
anything; `face_speed` answers `None` on a face with no shaft end (the rule is in the engine's
`Kinetics::face_speed`); the server's `speed` and `face_speed` take the server host and answer 0 while the game's
ticking is frozen; `Stress.impact` is now `Stress.applied`; the platform rule's test scans `src/api/`. The checks ran on
the same base and SDK as round 1.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (553 glue tests: 542 + 11 in `api::kinetics`) |
| `create/` | `cargo +1.99.1 test -p create-engine`, and `fmt --check` and `clippy --all-targets -- -D warnings` in `src/engine/` | Pass (1443 + 1 engine tests: one new, `a_shaft_has_no_speed_on_its_sides`, and the gearbox test checks its faces along the axis) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| A probe depending on `create` | `cargo sunrise-mod check --with <this branch>/create`, calling every `create::api` function on both sides | Pass |
| `tools/create-data/` | `cargo +1.99.1 run --locked -- registry --out ../../create --check`, `cargo +1.99.1 test --locked` | Pass (65 tests; the tool is unchanged) |

The `api::kinetics` tests now call the public server functions, with a test host for `/tick freeze`. The client
functions' rule (a kinetic state, and data sent) is tested through the function they share, with every belt
segment; the client's state table can't be built in a unit test, so the full client path is left to the game.

`cargo sunrise-mod check` refuses to package `create/` (`native package exceeds its entry or size limit`) while
`src/engine/target/` exists, so run the engine's tests from `create/` with `-p create-engine`.

In game on 2026-12-07, Dev `dev-2026-12-02-814d486` on Linux x86_64 (AMD Ryzen 7 7735HS, llvmpipe on a private Xvfb
display), Sunrise launcher 1.4.1: this branch's `create/` and a probe that depends on `create`, built together with
`native-build`, in a single-player creative world. So the server reads ran on the integrated server. The probe
built three lines at y 100: a creative motor, shaft and gearbox; a creative motor turning a shaft that a belt
connector then joined to a second shaft 3 blocks away; and a hand crank (256 SU) turning a shaft and three
mechanical presses (768 SU). It logged every read on both sides every 40 ticks. The steps were driven through the
client's control socket (`sunrise-ctl`): laying the belt, holding the crank, `/tick freeze` and `/tick unfreeze`.

| Case | Server | Client (speed, theoretical, overstressed) |
|---|---|---|
| Shaft; gearbox west and east; gearbox top; shaft side | `Some(16.0)`, theoretical `Some(16.0)`; `Some(16.0)` and `Some(-16.0)`; `None`; `None` | `(Some(16.0), Some(16.0), Some(false))` |
| The belt's start and middle segments | `Some(16.0)` each | `(Some(16.0), Some(16.0), Some(false))` each |
| The crank held: its shaft, and a press | speed `Some(0.0)`, theoretical `Some(-32.0)`, `Stress { applied: 768.0, capacity: 256.0, overstressed: true }` | `(Some(0.0), Some(-32.0), Some(true))` each |
| The crank released | speed and theoretical `Some(0.0)`, `applied: 0.0, capacity: 0.0, overstressed: false` | `(Some(0.0), Some(0.0), Some(false))` |
| `/tick freeze` | `tick_rate_is_frozen` `Some(true)`; the shaft, both gearbox faces and the belt `Some(0.0)`; theoretical `Some(16.0)`; the gearbox top `None` | shaft and belt `(Some(0.0), Some(16.0), Some(false))` |
| `/tick unfreeze` | back to ±16 | back to `Some(16.0)` |
| An empty position | `None` | `(None, None, None)` |

No errors or panics in the log. Not covered in game: a block entity before its first update tag, which the client reads
answer `None` for (unit-tested).

### Round 1

The checks ran on the branch from main at #812 (`0df36eb`, 6.0.11-0.2.0), on Linux x86_64 with Rust 1.99.1 and the release tool's
SDK of `sdk-814d486a73389a36d02a4e5b1e04e43edd13a439`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo sunrise-mod check` | Pass (the same warnings as main) |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (548 glue tests: 542 + 6 in `api::kinetics`) |
| `create/src/engine/` | `cargo +1.99.1 test` | Pass (1442 + 1 engine tests; the engine is unchanged) |
| `create/` | `cargo sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| A mod depending on `create` | `cargo sunrise-mod check --with <this branch>/create`, calling every `create::api` function | Pass |

How another mod reaches it: the build's log for that mod shows `create` compiled as a Rust `dylib` and the dependent
mod as a second `dylib` linked against it, so `create_engine` and the glue's thread-local world exist once, in
Create's library, and a dependent's call reads the world Create runs.

Runs on 2026-12-07 of Dev `dev-2026-12-02-814d486` on Linux x86_64 (AMD Ryzen 5 5600X), on the branch from #809
(`dfeee7e`) and again after the rebase onto #812 (`0df36eb`), with the same results each time: a dedicated server exported by `sunrise-launcher` 1.4.1 (`native-build --server-output`), with this branch's `create/` and a probe mod that depends on
`create` built together. At tick 40 the probe forced chunk 0,0 loaded and set a creative motor (facing east) at
0 100 0, a shaft (axis x) at 1 100 0 and a gearbox (axis y) at 2 100 0, then logged the reads every 20 ticks.

| Case | Result |
|---|---|
| `speed` and `theoretical_speed` of the shaft, t=60 to t=400 | `Some(16.0)` each time |
| `face_speed` of the gearbox's west and east faces | `Some(16.0)` and `Some(-16.0)` |
| `stress` of the motor's network | `impact: 0.0, capacity: 262144.0, overstressed: false` |
| `speed` at an empty position | `None` |
| `create::api::VERSION` | `1` |

Not tried in game: the `client` reads, an overstressed network, and a read made from inside one of Create's own
callbacks (the unit tests cover the last two).

## A slow client's outbox is capped (#811) (branch `cs-integrator-outbox-cap`) in game on Dev `814d486`

Checks ran on the branch with the fake connection's backend handles fixed to compile (the patch's two `of` calls are
private in the SDK; the tests use `BackendRefOf` / `BackendMutRefOf`). `cargo-sunrise-mod` was the tool of
`sdk-814d486…`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod check`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo test` | Pass (540 glue tests; 542 on round 2) |
| `create/src/engine/` | `cargo test -p create-engine`, `fmt --check`, `check`, `clippy --all-targets -- -D warnings` | Pass (1442 + 1 engine tests) |
| `create/` | `cargo-sunrise-mod build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass |
| `tools/create-data/` | `fmt --check`, `check --locked`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `registry --out ../../create --check` | Pass |

Without the fix (round 1): main's `net.rs` with only round 1's two tests and a stand-in `send_latest_to_players` that calls
`send_to_players` (and the cap's constant) fails both. The whole-state test delivers `depot 1, train 10, train 20,
depot 2, train 11` where `depot 1, train 20, depot 2, train 11` is expected (the waiting copy of the state is not
dropped). The slow-client test fails `assert_eq!(host.disconnects, 1)` with 0 (nothing disconnects the player).

In game: a dedicated server and Dev `814d486`, one to three headless clients, software Vulkan; 25 station pairs with
carriage trains running between them, 10 encased fans on motors, three belts carrying iron. A temporary `create_log!`
(removed, never committed) in `net::try_send`/`send`/`flush` logged the bytes sent per player and result, the
`Backpressure` count and the peak bytes waiting.

| Case | Result |
|---|---|
| Join with trains, fans and belts running (several joins, no throttle) | Peak bytes waiting 0, `Backpressure` 0 times, over the first minute and after. 4 MiB is more than a normal join needs, by the whole margin: the outbox never held a message |
| A client on a proxy at 20 KB/s each way, the server flooded with carriage motions (disassembling and assembling four 7x10x23 carriages in a loop, about 1 MB/s) | The engine accepted every payload as `Queued`: 7.7 MB in 100 s with no `Backpressure`, peak waiting 0. The client was kicked by vanilla's keep-alive, "Timed out", at 01:04:32, not by Create's reason. Server RSS stayed at 830 to 930 MB (`results/throttle20k-run1-rss.txt`) |
| A client's process suspended (`kill -STOP`) for 15 s with the same flood | 17.2 MB accepted as `Queued`, peak waiting 0, `Backpressure` never; the keep-alive kicked it ("Timed out") 5 s after it resumed, as the keep-alive reply waited behind the backlog. An earlier 20 s stall did the same |
| **The cap itself** | **Not reached in game.** On `814d486` the engine's connection takes at least 17 MB of mod payloads without answering `Backpressure`, and a client that falls behind is dropped by the keep-alive timeout before then. The caps and the coalescing are covered by the unit tests only. Whether `Backpressure` ever fires, and at what depth, is not known from these runs |
| A client with the same flood, rejoined after each kick | Trains, carriages and fans drawn again as on a first join (`01-U-sees-trains.png`, `02-B-sees-trains.png`) |
| Two clients on a straight track, trains running, one train disassembled with the debug command | Both draw the trains and carriages and see them move. Not run: a curve, a wrench removal |
| Encased fan on a motor at 32 rpm, a survival player two blocks in front | Pushed from block 67 to 70 in 4 s. After the player went to the Nether and back, pushed again at the same rate. The motor removed: not pushed (stayed at 67); the motor put back: pushed |
| A station item held over a track | The blue target marker with the station arrow shows on the track block (`03-track-target-highlight.png`). Not run: sweeping along a track |

Round 2 (`38994899`: the owner keeps their queue, `MAX_WAITING_ALL`, constant-time coalescing, chain conveyor and keeper
addresses coalesce): the same checks pass on it (`create/` fmt, clippy `-D warnings`, `cargo test` 542, `cargo test -p
create-engine` 1442 + 1, `cargo-sunrise-mod check`, engine and create-data rows, mod build and `.smod` check). Clippy
refused the 64 KiB `const` test chunk (`large_const_arrays`); it is a `static` now. With main's `net.rs`, the new tests and
a stand-in `send_latest_to_players`, three of the four behaviour tests fail: whole-state coalescing, the single player's
cap and the total cap (nothing is disconnected). The owner test passes on main too, since main never disconnects anyone;
it pins what the cap must not do. No new in-game run: `Backpressure` never fired in game, so with nothing queued every send
still goes straight to the connection.

Not run: coupled minecarts and carriage couplings, a chain conveyor with a second player hanging, a station map with a new
station, a wand of symmetry with a mirror, train removal with a wrench, a curve, a second player seeing the track
target. A flood of 1 MB/s of train motions hung one server tick for 60 s once (the watchdog's report names
`sunrise_sim::mobs::collision_changes`, with 177 dropped items in the world and the four big carriages being
disassembled and assembled in a loop); it is the engine's, not this change's, and was not looked into.

## Carried shulker boxes, dispensers and droppers, and a train carriage's storage open (branch `t3/mounted-storage-shulker-dispenser-carriage`) in game on Dev `814d486`

The checks ran on the branch rebased onto main at #801, after the fixes from #808's review. The first in-game runs
were before the rebase onto #802 (sprint particles, ladder and copycat bars faces, the test server's tag faking; of this
branch's files it touched only `contraptions/mod.rs` and `trains/test_server.rs`). The review's cases (the last
three rows) ran on the branch with its fixes, rebased onto #807 (`HZ_ID=msd-review`); #801 touches none of its files
but VALIDATION.md. The earlier runs were on 2026-12-05 of Dev `dev-2026-12-02-814d486` on the
harness's headless Weston, with the mod staged by `hz814.sh` (`HZ_ID=msd-shulker-disp`). There were two setups: a
single-player creative world, and a dedicated server joined by two survival players. Temporary DEBUG lines followed
menu opens and closes and were removed before the commit. Screenshots are in
`/root/hz/shots/t3-mounted-storage-shulker-dispenser-carriage/`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (538 glue tests) |
| `create/src/engine/` | `cargo +1.99.1 test` | Pass (1442 + 1 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (65 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1 tests) |

| Case | Result |
|---|---|
| A red shulker box (5 diamonds in slot 0, 3 emeralds in slot 26) glued on a bearing, the motor added, the box clicked | "Moving Red Shulker Box" opened with three rows (`01-shulker-open.png`). The diamonds were taken |
| A glued dispenser orbiting on the same bearing (7 gold in slot 0, 2 redstone in slot 8), then the motor removed | Put back turned, with all 9 slots as they were. The shulker box held only the emeralds |
| A dropper on its own bearing, turning, clicked | "Moving Dropper" opened as a 3x3 on the dispenser background (`02-dropper-open.png`). The iron was taken out and 5 diamonds and 6 redstone put in. Disassembled, the dropper held those and the player the iron |
| A drill and an empty dispenser on one bearing, the drill mining cobblestone | 3 cobblestone dropped as items in the world, counted by a command (`03-dispenser-with-drill-empty.png` shows only that count), and the dispenser was put back empty: internal storage is out of the shared inventory |
| A train with a chest (9 diamonds) and a dispenser (3 gold in slot 4) on the deck, the chest clicked | "Moving Chest" opened (`04-carriage-chest-open.png`). The diamonds were taken and 4 iron put in |
| The same train's dispenser clicked | "Moving Dispenser" opened as a 3x3 (`05-carriage-dispenser-open.png`). The gold was taken |
| The game quit and opened again, then the train disassembled | The chest held the 4 iron and the dispenser nothing; the player held the 9 diamonds and 3 gold. No dupe |
| Dedicated server, two players with the turning shulker box open; player A shift-clicked its diamonds out | Player B's menu showed them gone (`06-server-b-sees-a-take.png`) |
| Both players shift-clicked the box's 20 emeralds at the same moment | A got all 20 and B none |
| Player A teleported by the server to 7.34 blocks from the box's centre, then to 8.76 | Open at 7.34 (`07-server-open-at-7.34.png`), closed at 8.76. B's menu stayed open |
| The motor removed while B had the box open | B's menu closed and the box was put back empty |
| A red shulker box holding a blue shulker box (2 diamonds inside) in slot 3 and 4 emeralds, and a double chest (5 iron in the right half's slot 0, 6 gold in the left half's slot 2), glued on a bearing; the turning box clicked, then the motor removed | "Moving Red Shulker Box" showed the blue box with its diamonds (`08-nested-shulker-open.png`). Put back turned half a turn: the blue box was in slot 3 of the red one with its 2 diamonds, the emeralds in slot 5, and each chest half its own stack in its own slot. No item of theirs dropped. Again after the put-back became a transaction that keeps `Items` only when the block entity loads them back as written: the same nested box (emeralds in slot 26) and a barrel (6 gold in slot 7) came back in their slots, nothing dropped |
| A train at a station with a postbox joined to it (blank address, holding a package addressed `elsewhere`); on the carriage a chest with a blank-address package and a dispenser with a blank-address package in slot 4 | The postbox took the chest's package and the chest took the `elsewhere` one. The dispenser kept its package through several transfers (`09-carriage-dispenser-keeps-package.png`) and still held it after disassembly. Before the fix the unit test sees the dispenser's package go to the postbox |

Not tried in game: two players on a carriage's storage (the carriage's write and rollback were tried by one player
only), a dispenser or shulker box on a cart (the same carried-storage path as the cart's chest and barrel), the opening
sounds (the harness has no audio device), and a menu whose slots can't be backed. When the open event gives a menu
handle and its slots can't be backed, that menu is closed; with no handle there is nothing to close. The test server
has no menu backend, so no test covers it. The put-back's write and rollback run in a host transaction, which the test
server hands to the SDK's `FakeHost`; that fake has no `replace_data`, so the unit tests cover the check of the
loaded `Items` (`loads_as_written`), and the game the write. Not ported: Create's `fallback` mounted storage
(`MountedItemStorageFallbackProvider.java:21-23`), which carries any other block whose item handler's class is exactly
NeoForge's `ItemStackHandler` (`FallbackMountedStorage.java:30-31`). The mod API doesn't say what a handler's class is,
so the port can't tell which modded blocks it would cover. API_GAPS had no row for any of these.

## Copper roof and pillar connected textures, packages taken off and hung on chains by hand (branch `t3/lane-17-copper-roof-pillar-chain`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless display (llvmpipe), single-player
(`hz814.sh`, `HZ_ID=lane17`), the mod staged by `cargo-sunrise-mod-814d486 run`. Shots in
`/root/hz/shots/t3/lane-17-copper-roof-pillar-chain/`. Temporary DEBUG lines and experiments (removed before the
commit) logged the client's pick ray and package boxes and drew the chain packages without their rigging. The checks
below ran again on 2026-12-05 after the rebase onto main at #807, with a smoke run on the harness's headless Weston (GPU
renderer): the 16 copper shingle and tile 3 x 3s still hipped (`smoke-rebase/roofs.png`), and a package in a survival
hand hung on a stopped chain by use, leaving the hand (`travelling` 1 to 2; `smoke-rebase/hang_after.png`).

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (529 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1441 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (65 tests) |

`tools/create-data compile` and `tools/create-fuzz` were not run: neither they nor their outputs are touched.

| Case | Result |
|---|---|
| `/create_debug copper_sounds` | 174 blocks written to `copper_sounds.json` (80 vanilla, 94 Create), equal to an earlier one-off dump; copied as `tools/create-data/src/copper_sounds.json`, whose Create half equals the port's declarations sounding as one of the vanilla ids (generator test) |
| Probe rules on the staged assets (not committed): `connect: {height: …}` with `same`, `higher`, `above`, `side` and `of` | `same` joins a neighbour whose collision top equals the block's, `of` limits it to the blocks named, `higher` a taller one, `above` one with a block over it, `side` adds the clockwise and counter-clockwise blocks to an orthogonal test (`probe5_grid.png`, `probe6_grid.png`, `p5/`, `p6/`) |
| A ring of eight copper shingles round a stone, a stone and a copper block beside it | Two-sided blocks keep the plain plate (index 5); the corner beside the copper block takes the dropping tile (index 1): the copper block joins, the stone does not (`roof_ring_top.png`) |
| A 3 x 3 of copper shingles; beside it a row of three bottom shingle slabs before a row of three full shingle blocks (from the final commit) | The 3 x 3 is a hipped roof: diagonal ridges on the corners, scales on the edges, the plain plate in the middle. The slabs join the taller row and take the dropping tile; the full row does not join the lower slabs and keeps the plate (`roof_3x3_and_step.png`) |
| Bottom shingle slabs beside a full shingle block and under a stacked one; upright stairs (straight, `outer_right`) before a row of full blocks | Slabs join the taller block; the stairs take their fixed tiles and the blocks behind them the dropping and ridge tiles (`roof_slabs_stairs_top.png`) |
| A full shingle pair beside a two-high stone-brick wall, one beside a one-high stone brick; a bottom slab pair beside full stone bricks, one beside stone brick slabs | `of` limits only `same`, as Create's `connectsHigh` joins any block: the pair joins the wall (something above it) and the slabs join the taller stone bricks (scales); beside the one-high stone brick and the stone slab they keep the plate (`roof_wall_above.png`, `roof_slab_vs_stone.png`) |
| The staged roof rule's `of` set to tags (not committed) | `#create:metal_scaffolding` and `#minecraft:mineable/pickaxe`: refused at load (`unknown block tag`); `#minecraft:stone_bricks`: loads, but the shingle beside a one-high stone brick keeps the plate (`probe_of_tag_stone_bricks.png`). The rules keep the list |
| A 3 x 3 of each of the 16 shingle and tile blocks (four ages, waxed and not) | Each a hipped roof from its own age's sheet (`roof_weathered_unwaxed.png`, `roof_weathered_waxed.png`) |
| Two andesite pillar columns of equal and unequal height across the x = 15/16 chunk border, and an `axis=x` pair | Equal columns join, unequal do not, the horizontal pair joins (`pillars_before.png`); the same after quitting and loading the world again (`pillars_after_reload.png`); breaking a block to make two columns level joins them (`pillarB_after_break_crop.png`) |
| Two chain conveyors 8 blocks apart, a frogport sending a package addressed `dest` to a frogport at the other; the motor removed while it travelled | The stopped conveyor's package stays where drawn; a use on it with an empty hand puts the package (address kept) in the main hand and empties the chain (`create_debug packages`: `travelling=0`) (`chain_stopped_after.png`) |
| The same with the motor at 16 rpm, use pressed on the package's path while it travelled | Taken at chain position 1.38 into the main hand; neither conveyor keeps it (`chain_moving_after.png`) |
| A package in the main hand (survival), use on a chain point of a stopped chain | The package hangs there and leaves the hand (`create_debug packages`: `travelling=1`; `hang_after.png`) |
| A package hung on a chain | Before: a magenta cube (`hang_after.png`): drawn without its rigging the box is cardboard (`magenta_norig.png`), and with `Fixed` instead of `None` still magenta (`magenta_fixed.png`), so the rigging model's `create:item/package/cardboard` was missing from the block atlas its terrain model samples. After adding it: box and rigging textured (`rigging_fixed.png`). The same package on a placard was already textured (`placard_package.png`) |
| The package seen from straight above its pick target | Before: drawn half a block off the chain in +x and +z (`chain_top.png`), so the ray at the drawn box missed Create's box round the target; after: drawn on the chain at the target (`chain_top_fixed.png`), and a package going round the wheel hangs from its rim (`chain_looping_top2.png`) |
| The conveyor run backwards (a creative motor facing down above it, speed -16), a package sent, then the motor removed | The package travelled and stayed on a chain after the stop (`chain_reversed_stopped.png`). This does not tell the client's old `reversed` from the new: each conveyor draws one strand per connection, and the two strands lie where the other's would, whichever way they are computed |

Not run: a roof beside another mod's copper-sound block (not
joined: rules name the blocks), a click from a second player, a forged far message, riding or aiming a frogport at a stopped conveyor that last ran backwards (where the client's `reversed` shows), a package hung on a moving chain or on a full conveyor (`canAcceptPackagesFor`, engine-tested), and Create's `north`/`south`/`east`/`west` pillar states (not ported: the rules join columns by connection group).

## Carried chests and barrels open on moving structures; seat and tank fixes from #800's review (branch `lane19-carried-storage`) in game on Dev `814d486`

The checks ran on the branch rebased onto main at #804; the in-game runs were before that rebase (#804 changes only
tank-only fluids). Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod staged by
`hz814.sh` (`HZ_ID=lane19`). There were two setups: a single-player creative world, and a dedicated server joined by two
survival players (`HZ_ID=lane19` and a second client on the same staged build). Clicks were the client's right click.
Temporary DEBUG lines were used to follow clicks, seat boarding, stand-in joins and menu opens, and were removed before
the commits. Screenshots are in `/root/hz/shots/lane19-carried-storage/`. `hz_cmd` runs commands through the chat, which
closes an open screen, so the range and disassembly closes were run on the dedicated server with server-side commands.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (524 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1411 engine tests: 1410 + 1) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (62 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1 tests) |

| Case | Result |
|---|---|
| A double chest (the right half at x 40, the left at x 41, facing south; 5 diamonds in the right half's slot 0, 11 redstone put in the left half's slot 3) and a barrel (9 gold in slot 4) glued over a casing on a bearing, the motor added, the turning chest clicked | A "Moving Chest" menu of six rows on vanilla's chest background opened, the right half first and the redstone at slot 30 (`01-double-chest-open-turning.png`). Placing two chests in game showed which half is which: a `left` chest's other half is clockwise of its facing |
| Before this change the same double chest was carried as 54 slots in its first half (both halves' items) and 54 empty slots in the other | Each half now carries its own 27 slots (`ResourceHandler::backing` of the chest's handler). A structure saved by the old build put both halves' items back without loss |
| In the open menu: the diamonds shift-clicked into the hotbar, a water bucket shift-clicked in. Closed, then the motor removed | Put back turned a quarter. The right half held the water bucket and 7 emeralds, the left half 11 redstone in slot 3, the barrel 9 gold in slot 4. The diamonds were only in the player's inventory |
| The turning barrel clicked | "Moving Barrel" with three rows and the gold in slot 4 (`03-barrel-open.png`) |
| 7 emeralds taken from the turning chest, the menu closed, the game quit and opened again, then the motor removed | The emeralds were in the hotbar and not in the chest. No dupe |
| A chest on a cart (13 iron) assembled on a powered assembler and clicked | The menu opened with the iron (`05-cart-chest-open.png`). The iron was taken out and the 5 diamonds put in. Unpowered, the cart put the chest back holding the 5 diamonds |
| The same cart's chest: 7 emeralds put in, the diamonds taken, the game quit and opened again, then the cart disassembled | The chest held the 7 emeralds and the player the diamonds. No dupe |
| A drill on a bearing that also carries a chest, the chest's menu open while the drill mined obsidian | The obsidian appeared in the open menu as it was mined (`06-drill-fills-open-chest.png`) |
| Dedicated server, two players with one turning chest (10 diamonds, 20 emeralds) open. Player A shift-clicked the diamonds out | Player B's menu showed the diamonds gone (`04-player-b-sees-a-take.png`). B's shift-click on that empty slot did nothing |
| Both players shift-clicked the emeralds at the same moment | A got all 20 and B none |
| Player A teleported by the server to 7.05 blocks from the chest's centre, then to 8.2 | Open at 7.05, closed at 8.2. B's menu stayed open |
| The motor removed while B had the chest open | B's menu closed and the chest was placed empty: A held all 30 items |
| A wolf landed on a world seat on a bearing, then the motor added | Before this change the wolf stayed behind: a mechanical bearing's assembly never boarded its seats. Now the wolf rode on the turning seat in the sitting pose (`wolf-boarded.png`) |
| The player went 3000 blocks away and came back | The wolf's stand-in came back with its chunk (`loaded_from_disk`), was let off and removed. The wolf stood on the structure (`wolf-after-reload.png`). Before this change the stand-in stayed for the rest of the session |
| Dedicated server: a player sat on a turning seat, left and joined again | The stand-in came back with the player's file, was let off and removed. The player stood on the structure (`server-rejoin.png`) |
| Single player: sat on the turning seat, the game quit and opened again | The stand-in came back with its chunk and was let off. The player stood on the seat |
| A window tank (1 bucket of water) on a bearing and one on a cart, each assembled and put back | Both held their water (`tank-before.png`, `tank-after.png`, `cart-tank-before.png`, `cart-tank-after.png`). The stale-cell settling never ran (checked with a DEBUG line) |

Not tried in game: a carriage seat on a train (`riding.rs` uses the same sweep; only stand-ins that come back from disk
are swept, and a carriage marks its stand-in seated before its next tick), windmills' and clocks' seat boarding (the same
call as the bearing's), carried storage on a gantry, and the opening and closing sounds (the harness has no audio
device), and a barrel on a cart (the same path as the cart's chest). A carriage's chest, a dispenser's or dropper's
3x3 menu and shulker boxes were left for a follow-up, done in the section above. The contraption
entities answer `ENTITY_ITEMS` only to back the menu's slots; hoppers and hopper minecarts reach entities through
`ENTITY_AUTOMATION`, which they don't answer.

## A tank-only fluid's flowing form (branch `t3/tank-flowing-fluids`)

`create:flowing_tea` and `create:flowing_potion` are now tank-only fluids of their own (`declare_fluid`, no block, no
bucket), and the port no longer rewrites `c:tea`: the jar's own tag lists `create:flowing_tea` and `create:tea`
normally, without `replace: true` or an optional entry. A tank's tea stays keyed by the source, `create:tea`.

Checks in `create/` and `tools/create-data/` on Dev `814d486` with Rust 1.99.1:

| Where | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (522 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1404 engine tests, including `the_tea_tag_binds_its_flowing_form_and_the_source_keys_the_tank`) |
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass (`814d486a73` SDK) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check` and `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `cargo +1.99.1 fmt --check` and `cargo +1.99.1 clippy --locked --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `cargo +1.99.1 test --locked` | Pass (62 tests) |
| `tools/create-data/` | `cargo run --locked -- registry --out ../../create --check` | Pass (3674 data overlays) |

Not run in game. Still to check: the game loads the jar's `c:tea` tag without an unresolved-entry warning and the
tag reads both `create:flowing_tea` and `create:tea`; a tank of builder's tea still stores and draws `create:tea`
(its contents keyed by the source, not the new flowing id); a potion tank still reads its own contents; and a
datapack fluid ingredient naming `create:flowing_tea` now resolves.

## Punching and picking a package (branch `close-gaps-entities-client`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod staged by
`cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=gapsA-entities-client`): a single-player world in creative and
survival, then a survival join on the instance's dedicated server (op, then creative for the punch). Clicks were the
client's own mouse buttons (`mouse left down`/`up`, `mouse middle click`) aimed at a 12x12 package on a stone floor.
Temporary DEBUG lines (removed before the commit) logged the interaction keys, `client_attack_target`,
`player_pick_item`, `entity_travel_to_dimension` and `entity_size`. Shots in
`/root/hz/shots/close-gaps-entities-client/`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (522 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1415 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |

`tools/create-data` and `tools/create-fuzz` were not run: neither they nor their outputs are touched.

| Case | Result |
|---|---|
| Creative, a held left click on a package with stone behind it, before the change | The package breaks and the next tick's held attack mines the stone behind it (33 of 35 left after 1.5 s; `unfixed_before_punch.png`) |
| The same, after the change, single player | The floor stays whole for the wait (289 of 289 at 0.2, 0.4 and 0.6 s), then mining resumes (288 at 0.8 s; `punch_before.png`, `punch_after_held_1_6s.png`); a 0.3 s hold leaves it whole |
| The same on the dedicated server | 289 for 0.45 s, then 288 (`dedicated_creative_punch_after.png`) |
| Vanilla's own wait in survival: a held click into the air, then onto a torch; a click into the air, released, then a held click on a torch | Held: the torch stands for about 0.4 s. Released: it breaks at once, so the wait ends on release as the port's does |
| Middle click on a package | The client's `PickBlock` fired with the package under the crosshair; `player_pick_item` was not told, and the hotbar was unchanged, before the change |
| Creative pick, dirt held in slot 1 | The box goes to slot 2, which is selected |
| Survival pick, the box not carried | Nothing changes |
| Survival pick, the box in the main inventory (slot 20), dirt and stone in slots 1 and 2 | The box moves to slot 3, which is selected; slot 20 is empty (`survival_pick_selects_hotbar_box.png`); picking again from slot 1 selects slot 3 |
| Survival pick on the dedicated server, the box in slot 14 | The box moves to slot 2, selected |
| Third follow-up (the pick reads the main inventory through the player's inventory menu, `MenuRef::slot` and `slot_backing`; a DEBUG line logged each slot's state, removed before the commit): survival, dirt and stone in hotbar slots 0 and 1, the box in slot 20 | The menu reads the two stacks, the box at index 20 and every other slot empty, none unreadable; the box moves to hotbar slot 2, which is selected, and slot 20 is empty |
| Creative, dirt in slot 0, the selected slot 2 empty | The box goes into slot 2 (`getSuitableHotbarSlot` keeps an empty selected slot) |
| `entity_size` for a package placed (ids 395, 467) and one loaded from disk, keyed on the ids `spawn` returned, the package kind and an unresolved kind | Never asked, on either thread |
| A package with a minecart summoned 0.3 blocks into it, then an oak boat (follow-up) | The cart moves from x 2.8 to 2.97 and the boat from z 0.5 to 0.29 within 2 s; a cart and a boat summoned away from the package stay where they were |
| Second follow-up (vehicles' own ticks; DEBUG lines logged each push, `cart_tick` and `boat_tick`, removed before the commit): a minecart summoned 0.3 blocks from a package, on stone | Each tick the cart takes 0.05 and the package 0.0125 the other way (`AbstractMinecart.push`); in 2 s the cart moves from x 100.8 to 101.25 and the package from 100.5 to 100.26 |
| An empty minecart sent along rails at 0.6 into a package standing on them | At speed² 0.0137 the cart's tick boards it (`startRiding` Ok); it rides on with the cart (both at x 108.94 two seconds later) |
| An empty oak boat summoned 0.8 blocks into a package | The boat pushes it once (0.045), then boards it: one passenger, the package riding at the boat's spot |
| An oak chest boat carrying a pig, 0.8 blocks into a package | Known as a chest boat (one seat, full), so its tick pushes instead of boarding; the package moves from x 100.5 to 99.78 while the boat, carrying the pig, stays |
| The same chest boat beside a package on a slab (its bottom at 100.5, the boat's at 100) | No boat push (`AbstractBoat.push`'s bottom check); the package moves only by the pig riding it, a living entity's push |
| Survival middle click on a cow (follow-up) | `player_pick_item` is told with the cow's id, and its pick result (the spawn egg) goes to the toolbox lookup |
| A survival player standing in a nether portal, with `entity_travel_to_dimension` canceled for players | The overlay and the wait play (`portal_wait_overlay_2s.png`); the cancel comes when the wait ends, so it can't stand in for the cooldown |

Not run: a pick next to a toolbox holding the box or a picked entity's item, a full hotbar of enchanted stacks, a pick
with a menu slot that can't be read (no click reaches the pick with another menu open; the engine's tests cover it), and the swing (`swing_hand`) during
the wait.

## Seats on moving structures, deployers put back whole, the packager's plop (branch `t3/moving-structure-deployer-seats-storage`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod staged by
`cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=lane15`). There were two setups: a single-player world with the player
in survival, then a dedicated server joined by two survival players (`HZ_ID=lane15` and a second client). Clicks were the
client's right click. Temporary DEBUG lines (client pick and send, server receipt) were used on the dedicated server and
removed before the commit. Screenshots are in `/root/hz/shots/t3/moving-structure-deployer-seats-storage/`. The checks were run
again after the rebase onto #797 and #798; the in-game runs were before it.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (521 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1404 engine tests: 1403 + 1) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 + 1 tests) |

| Case | Result |
|---|---|
| A north-facing deployer glued to a casing on a bearing: 2 diamonds clicked in, a wrench on its front half (Punch, `Values` mode 1), the motor added, then removed | The structure turned and came back a quarter on, the deployer now facing east. It still held the 2 diamonds in Punch mode (`DeployerState {HeldItem: "minecraft:diamond", Values: [0, 0, 0, 2, 1, 0, 0]}`), and nothing dropped. On the moving structure it was drawn with Punch's fist (`03-deployer-punch-turning.png`). Before this change the hand dropped as an item (#796 section) |
| A second deployer (made to face up by earlier wrench clicks on its back half, which turn it as Create's `onWrenched` does), holding 3 diamonds, its mode set to Punch with `/data merge`, carried half a turn | Put back on the other side holding 3 diamonds in mode 1, nothing dropped |
| Survival player, bearing at 16 rpm, `tick freeze`: a seat on the turning structure clicked | The player sat on it (`04-seated-bearing-turning.png`). After `tick step 20` the rider had moved 96° about the axis at radius 1.0 (4.8° a tick), with the stand-in under them |
| The same bearing's motor removed while seated | Seat, casing and deployer were placed. The player sat on the placed seat (a `create:seat` entity, feet at y 70.8125 for the seat at y 71), and the stand-in was gone (`05-bearing-disassembled-seated.png`). Sneaking stood them up and removed the seat entity |
| Clicked on the turning seat, then sneaking after 10 ticks | Stood up beside the seat, and the stand-in was gone |
| Cart assembler on a powered rail, a minecart carrying a seat, pushed east; the seat clicked as it rolled | Seated. Over 30 stepped ticks the rider's x matched the cart's each time (`06`, `07-seated-on-moving-cart-running.png`) |
| The cart sent back over the unpowered assembler | The seat was placed on the assembler. The player sat on it as a world seat, and the stand-in was gone (`08-cart-put-back-seated.png`) |
| A player sitting on that placed seat when a minecart reaches the powered assembler | The cart assembled with the rider on its seat. The world seat entity was gone and one stand-in was left. Pushed, the rider went along (`09-assembled-with-rider-moving.png`) |
| The game quit (the harness stopped it) while the player sat on the rolling cart, then the world opened again | The cart came back with its seat and no stand-in. The player stood on the seat, not riding |
| A second cart assembler carrying an east-facing deployer and a window tank glued above it. 4 gold were clicked into the deployer, a wrench on its front half set Punch (mode 1), and a water bucket filled the tank (1000 mB, in creative). The cart was rolled east, then sent back over the now unpowered assembler | Both were put back. The deployer still held 4 gold in mode 1, the tank still held 1000 mB of water, and no item dropped (`12-cart-deployer-tank-rolling.png`, `13-cart-put-back-deployer-tank.png`). Before this change the cart's deployer dropped its hand (#796 section) |
| Dedicated server, two players: a bearing carrying a white and a red seat at 16 rpm | Both sat on opposite seats while it turned, and each was drawn seated for the other (`10-two-players-seated-guest-view.png`) |
| The second player, standing, clicked the first player's seat three times (the server received all three) | Refused each time, as Create's `handlePlayerInteraction` refuses a seat held by a player. The second player stayed standing and there was still one stand-in |
| The motor removed with both seated | Both sat on their placed seats: two `create:seat` entities, no stand-ins (`11-two-players-put-back-seated.png`) |

On the dedicated server's first session, clicks on the turning structure under `/tick freeze`, and a lever click at
`/tick rate 2`, did not seat or toggle anything. The server and both clients were then restarted with a rebuilt mod
carrying DEBUG lines, and at the normal tick rate the client picked and sent each click, the server received it, and it
worked. Because the sessions differ, this does not show that the tick rate was the cause. The lever failing too puts it on
the moving-click path, not on seats. Not tried: a player disconnecting and rejoining while seated, a seated mob on a moving seat, a piston or gantry
structure, sounds
(no audio device), and `./run.sh fuzz check` against a server. Opening carried storage on a moving structure is not ported.

## Stations, signals and observers bind to their own pick, curves included (branch `t3/track-targeting-curves`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486`, single player creative on the harness's headless Weston, the mod
staged by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=track-targeting-curves`). The world: straight track
along x at z 170 (x 150 to 180), along z at x 188 (z 178 to 195), and a curve laid between (180,101,170) and
(188,101,178) with the track item. Trains were glued and assembled with `create_debug station`. Debug lines
(`CREATE_DEBUG_LOG`) were used during the runs and removed before the commit. The runs used the head before its
last change (a refresh that builds the railway's graph marks it unsaved, as the trains' tick does); the checks below
were run on the final head.
Screenshots: `/root/hz/shots/t3-track-targeting-curves/`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (524 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1411 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (62 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (174 tests) |

| Case | Result |
|---|---|
| A station item used on straight track, then on the ground two blocks away | "Targeted track selected", then "Successfully bound to targeted track"; the block entity holds `TargetTrack` and `TargetDirection` and no copy of the stack's pick in its components |
| A station item, then an observer item, used with the crosshair on the curve | The curve was picked over the ground under it (`looking-at` read a miss), the server took the pick ("Targeted track selected") and the placed blocks hold `Bezier {Segment, Key}` (segments 9 and 16). The station's overlay and the observer's marker lie on the curve, turned along it (`03-curve-station-observer.png`) |
| At first the curve pick did nothing | The client has no entity view vector on `814d486` (debug line, removed); the look now comes from the player's rotation (`Entity.calculateViewVector`) |
| At first a picked station drew no overlay | With no trains and no signals the railway was idle and its graph never built, so nothing was bound; the station and marker refreshes and the map marker now build it first, as assembly does |
| A train assembled at a station picked on straight track looking east (assembly direction west), sent to the curve station | It ran onto the curve and stopped with its front 5.09 along the curve edge, by the station's point at 5.0 (`(9 + 1) / 2`) (`04-train-at-curve-station.png`) |
| First, a train with controls one way, assembled at a station picked looking west (assembly direction east), sent to stations east of it | It did not move: its schedule was set, it found no route (`nav` none, debug line, removed), and its front stood on the station's edge running west, toward the track's dead end |
| The train sent on from the curve station to a station on the z track | It passed the observer on the curve, which powered (`05-observer-powered.png`) |
| A filled map used on the curve station | Its marker is drawn at the bend, at the curve's point, not at the curve's first block (`06-map-marker.png`) |
| Save, quit and open the world again | The train stood at its station; the picks (`TargetTrack`, `TargetDirection`, `Bezier`) were kept; the overlays and the map marker were drawn as before (`07-reloaded-overlays.png`, `08-reloaded-map.png`) |
| A cart assembler on rails carrying oak planks with a lever on top (glued), rolled east, then back west over the assembler unpowered, with dirt in the planks' cell and cobblestone in the lever's | Put back as other contraptions are: the planks broke the dirt and landed, the lever met the cobblestone and dropped; the dirt and the lever lay as items by the assembler, the cobblestone stayed |

### Review fixes: the curve's outline, dig and wrench, the marker preview, swings for others

Runs on 2026-12-04 and 2026-12-05 of the same Dev build and harness, in the same world (`tt1`), plus a curve laid
between (150,101,210) and (158,101,218) for the tests that take it up. The swings and the wrench's particles were
seen from a second client: a dedicated server (`hz_server_start`) with two clients joined (`HZ_ID=track-targeting-curves`
and a second instance from the same staged app). Debug lines (`CREATE_DEBUG_LOG`) were used and removed before the
commit; the last single-player run (the outline, and F1) used the final head. The machine restarted between the
two days, and Weston, udev, ALSA and X client libraries were installed again with apt.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (524 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1415 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |

`tools/create-data/` and `tools/create-fuzz/` were not run again; this change does not touch them.

| Case | Result |
|---|---|
| The crosshair on the curve, empty hand, then a track in hand | The picked segment's box is drawn black, then red (`10-outline-highlight-observer.png`, `11-red-outline-turn-start.png`); F1 hides it (`19-final-outline.png`, `20-final-f1-no-outline.png`) |
| An observer item, the crosshair on a segment the curve station holds, then on a free one | The server answered "occupied" and nothing was drawn; on segment 13 it answered free and the observer's marker was drawn there, beside the one on segment 16 (`10-outline-highlight-observer.png`). On the dedicated server the check was asked and answered there too |
| A track item used on the curve | "Cannot start connection from a Turn" in red (`11-red-outline-turn-start.png`) |
| Attack held on the curve in creative | The crack (`13-dig-crack.png`), the swing and, after 8 ticks, the curve gone from both ends (`turn=false` at both) |
| Attack held on the curve in survival with an iron pickaxe | The server answered 0.25 a tick (the stone under it 0.133), the crack grew (`15-survival-dig-crack.png`) and the curve broke after 32 ticks, dropping 12 tracks (23 segments) |
| The track block under a curve broken (`break` from the side) | The client forgot the curve: the ground where it lay was picked and mined again |
| A block standing in front of a curve | Picked over the curve and mined (`14-block-before-curve.png`) |
| Stone under the curve, aimed at through it, attack held | The curve was picked (`looking-at` read a miss) and the attack dug at the curve; the stone stayed. Create does the same: `pickCurves` turns any hit farther than the curve into a miss, and an attack on a picked curve is cancelled |
| `/gamerule block_drops false`, then the curve dug in survival | The curve broke and dropped nothing |
| Sneak + wrench on the curve in survival | The curve was taken up and 12 tracks went to the inventory; on the dedicated server the other client saw the particles along the curve (`18-other-sees-wrench-particles.png`) |
| An observer item used on the curve, watched from the second client | The other client saw the arm swing (`17-other-sees-swing-use-a.png`, `17-other-sees-swing-use-b.png`). A track item's use was tried the same way, but its frames are not clear enough to show the swing |

Not tried: sounds (no audio device), girder curves, and whether a rebuilt graph from the map marker is saved (that path
now marks the railway unsaved as the other paths do, untested in game).

## Any fluid id in tanks and pipes; packager transactions (branch `t3/burn-down-lane-11-fluids`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod staged
by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=lane11-fluids`), in a single-player creative world. The
fluid the engine has no name for was a world fluid `create:lane_test_oil` (water sprite, tint `0xFF202020`, a
bucket), declared in a `data/create/sunrise/fluid/` file only for the run and not committed. Debug lines were used
during the runs and removed before the commit.

## Contraption put-back shape updates and station markers' map places (branch `t3/burn-down-train-curves-markers`) in game on Dev `814d486`

One run on 2026-12-04 of Dev `dev-2026-12-02-814d486`, single player creative on the harness's headless Weston (GPU
renderer), the mod staged by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=lane16-train-curves`). The rig is
`/root/hz/a_train_setup.txt`'s track at y 101: a station at (170,101,171), two bogeys, a smooth stone deck at
y 103 (x 170 to 176), controls, an oak door at (173,104) and an oak fence at (176,104), glued and assembled with
`create_debug station`. Debug lines (`CREATE_DEBUG_LOG`) were used during the run and removed before the commit.
The first marker run used a build that also carried station-name changes, since left to #798; the last row is the
final head.
Screenshots: `/root/hz/shots/t3-burn-down-train-curves-markers/`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (517 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1395 engine tests: 1394 + 1) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (174 tests) |

| Case | Result |
|---|---|
| An open pipe end in a pool of `create:lane_test_oil`, a pump, a fluid tank | The tank filled: `FluidName "create:lane_test_oil"`, 4640 then 8000 mB; the pump's pipes carried the same id |
| One source block of the oil before the pipe's open end | The source was taken (air) and the tank got 1000 mB. `FluidStates::definition` on `814d486` answers `TankOnly` for a mod's world fluid (`create:honey` too, while `minecraft:water` is `World`), but `legacy_block` of the fluid's source state gives its block (`create:lane_test_oil`, debug line, removed), so the source block comes from `legacy_block` alone |
| A `create:honey` source in glass before a pipe's open end, a pump (16 rpm), a pipe and a tank | The source was taken (air), the tank held 1000 mB of honey (`honey-pumped-into-tank.png`). The pipes' `instanceof LiquidBlock` check answered true for `create:honey` and `minecraft:water` through `legacy_block` (debug line, removed). At first the pipe at the open end took no pressure: the pipes took Create's own honey (and chocolate) block for a solid one, so a pump's search found no end there; water and the oil were open ends. Fixed: Create's other blocks are open ends as any block is (`isOpenEnd`). A fresh honey rig after the fix: the open end pulled, and the spout took 1000 mB of honey |
| The oil rig's pump turned to push from the tank out of an open end into air | An oil source (`create:lane_test_oil[level=0]`) was placed at the open end, flowing below it; the tank went 8000 → 7000 mB (`reverse-pump-places-oil.png`) |
| A filling recipe naming fluid tag `c:lane_test_oils` (oak planks + 25 mB → dark oak planks), the tag holding only `create:lane_test_oil`; both from throwaway files not committed. A pump fed a spout from an oil source; 2 oak planks dropped on the depot below | The spout took 1000 mB of oil, then filled both: the depot held 2 dark oak planks and the spout 950 mB (`spout-fills-by-fluid-tag.png`, chat) |
| What `c:milk`, `c:honey` hold on `814d486` (debug line, removed) | `c:milk` nothing; `c:honey` `create:flowing_honey`, `create:honey`. The port's own fluids count as members of the tags vanilla, NeoForge and Create put them in (`Fluid::of_tag`), beside the game's |
| `create:mixing/chocolate` (`c:milk`): a milk bucket into a basin over a kindled blaze burner, a mixer at 64 rpm, sugar and cocoa beans dropped in | 250 mB of milk became 250 mB of chocolate in the basin's output (`chocolate-from-milk-tag.png`, chat). At 16 rpm the mixer did not start (below `MEDIUM_SPEED`, as in Create) |
| `create:filling/honey_bottle` (`c:honey`): a glass bottle dropped on a depot under the honey spout | A honey bottle; the spout went 1000 → 750 mB (`honey-bottle-by-spout.png`, chat) |
| `/reload` | The other fluids' facts were learned again (debug count of `source_block` calls, removed); the tank kept 7000 mB of oil |
| A hose pulley (128 rpm) over a 3×3 oil pool, a pump (16 rpm), a pipe and a tank | The pool drained completely; the tank held 8000 mB and the hose 1000 (`oil-tank-full.png`) |
| The tank's window, at noon | The fill drawn dark with the oil's tint (`oil-tank-window-day.png`); the client resolved the id to its fluid key (debug line, removed) |
| A chest of 16 cobblestone and 5 oak planks behind a packager, a redstone pulse, a hopper under it into a second packager facing a chest | The package went through the hopper into the second packager and unpacked into the chest: 16 cobblestone and 5 oak planks (`packager-unpacked-into-chest.png`, chat) |
| `/loot insert` of dirt into the second packager (twice); a hopper of 3 dirt above it | "Dropped 0 items" both times; the hopper kept its 3 dirt and the packager no `Items`. The same `/loot insert` into the chest beside it: "Dropped 1 [Dirt]" (`packager-unpacked-into-chest.png`). Not compared with the build before this change |
| The world quit and relaunched twice | The tank still held 8000 mB `create:lane_test_oil` (`FluidName`, `Tank_fluids`) |

`tools/create-data compile` was not run (no Create jar in this container; nothing generated changed). Screenshots
are in `/root/hz/shots/t3/burn-down-lane-11-fluids/`. Not tried in game: a packager broken inside one transaction
(engine tests for the abort and for the commit into a packager gone), a dedicated server or a second client, and another mod's `.smod` (the fluid came from this mod's data under an id the
engine does not name). Particles of a fluid the engine does not name are not drawn
(`API_GAPS.md`, a fluid's still sprite and tint).

| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1385 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | fmt, clippy `--locked`, `test --locked` (63), `registry --out ../../create --check` | Pass |
| `tools/create-fuzz/rust/` | fmt, `clippy --release --all-targets -D warnings`, `test --release` (173) | Pass |

| Case | Result |
|---|---|
| After assembly, an oak fence set by `/setblock` at (177,104,170), beside the carried fence's cell | It stood with `west=false` |
| Disassembly | Both door halves were back (`half=lower`, `half=upper`). The carried fence landed with `east=true`, fitted to the world fence before it was written. The world fence grew `west=true` from the write's own neighbour shape update. The deck and controls were back (`disassembled_top.png`) |
| An observer at (171,103,169) facing the deck cell (171,103,170), a copper bulb behind it, and an observer at (174,103,169) facing west (its side to the deck), a bulb at its output | On disassembly the first bulb toggled (lit to unlit): the facing observer saw the cell come back, as `setBlock` without `UPDATE_KNOWN_SHAPE` does in Create. The sideways observer's bulb stayed lit, so nothing pulsed it |
| A mechanical bearing on a creative motor carrying planks, oak stairs, an oak fence and a metal girder (glued), assembled by a click and landed by taking the motor away; a world fence set beside where the carried fence would land | It landed turned 180°, so the carried fence was carried with `east=false`. It landed with `east=true` beside the world fence, and the world fence grew `west=true`. The stairs, planks and girder (`axis=y,bottom=true,top=true`) came back, and nothing dropped (`bearing_landed.png`) |
| A filled map (map 0, centre 128,128 on the server) and the station named A clicked with it | Before the fix the client's map read centre `[0, 0]` (logged from `map_decorations`), so the marker fell off the map and wasn't drawn. Now the server places it: the red marker sits on the track (`marker_a_drawn_crop.png`). |
| The final head, the world reopened with a station's marker saved on map 0, a filled map 0 held | The marker is drawn on the track (`final_marker_held_crop.png`) |

Not run in game: a framed map after this change (`decorations` draws held and framed maps alike).

## Sprint particles on moving structures, tags in tests (close-the-gap lane B, branch `t3/close-gap-lane-b-api`) in game on Dev `814d486`

`create$onSpawnSprintParticle` (`EntityContraptionInteractionMixin.java:147-164`) as a client composition: a structure's
blocks with a side open to the air travel to clients in the carrier's synced shape attachment, and after each client
tick every body the client sees on a structure that `canSpawnSprintParticle` allows gets one `TerrainParticle` of the
block 0.2 under its feet (`level_add_terrain_particle`), at Create's position and speed. The box's width and height come
from `bounding_box`: `dimensions` is server-only. The trains' `TestServer` now answers block tags a test sets, so a block
in `create:brittle` by tag alone is tested (`a_block_in_the_brittle_tag_is_brittle`).

Runs on 2026-12-04 through `/root/hz/hz814.sh` with `HZ_ID=lane-b-api` (headless Weston, GPU), a dedicated server
(`hz_server_start`) and a survival client (`hz_join`). Rig from the server console: a 7x7 stone platform glued with
`create_debug glue`, a rope pulley `[axis=x]` on it and a creative motor `[facing=east]` beside it, descending at
0.03125 b/t in the air. Temporary DEBUG lines (`CREATE_DEBUG_LOG`) logged each particle; they were removed before the
commit. Shots and the client log in `/root/hz/shots/t3/close-gap-lane-b-api/`.

| Check | Command | Result |
|---|---|---|
| Sprint on the descending platform | `move forward 0.8 --sprint` | 16 particles, each of `minecraft:stone` at the cell under the feet (`[-3, 0, -2]` from the pulley, world block (-44, 7)), speed `[-4 vx, 1.5, 0]` (`sprint-client.log`) |
| The same, third person | `key f5 tap`, `move forward 0.9 --sprint` | Stone crumbs fly behind the player on the platform with only air under it (`sprint-particles-on-pulley.png`) |
| Walk, then sprint, on a fresh 11x15 platform | `move forward 0.9`, then `move forward 0.9 --sprint` | Walking: 0 particles; sprinting: 19 |
| First build | the same sprint | No particles: `dimensions` answered `None` on the client, so the pass returned; fixed by reading the box |

Not run: single player (the slime-platform pulley rig tried there never moved), other
players or mobs sprinting on a structure, sneaking (unit tested), a turning structure.

Known differences from Create's sprint particle: the shape attachment carries only blocks with a side open to the air,
so a floor block whose every side is taken by a structure block (one under a carpet) gives no particle where Create's
gives one; and no block is left out for an `INVISIBLE` render shape (`BlockStates` has no render-shape read) or for its
own `addRunningEffects`.

### Metal ladder sides through `section_visibility` (review follow-up)

`MetalLadderBlock.skipRendering` skips a horizontal side beside a block that is air or doesn't block motion. 26.3's
`BlockState` has no `blocksMotion` (`strings` on the jar's `BlockBehaviour$BlockStateBase.class` lists `isSolid`,
`isSolidRender` and `legacySolid` only); 1.21.1's is `isSolid` without cobwebs and bamboo saplings, ported as
`create_engine::ladder::blocks_motion` over `BlockStates::is_solid` and the block's key (unit tested). The client's `section_visibility` answer names every metal ladder
in the section with those sides taken away. Dev `814d486` asked the hook only once `refresh_render_visibility` had run:
a DEBUG line at the hook's top stayed silent in single player (13,074 sections meshed) and in a joined client, and after
a refresh at tick 200 every section was asked. So each new client level calls `refresh_render_visibility` once, on
the first client tick after `client_level_load`.

Same harness and `HZ_ID`, dedicated server and joined client. Temporary DEBUG lines logged the hook and each answer,
and a temporary env switch turned the answer off; all were removed before the commit. Shots in the same folder.

| Check | Result |
|---|---|
| Andesite ladders `[facing=north]` on stone: torch west and glass east; poppy west and air east | Answered on join with no other refresh: faces `43` (north and west gone, east kept beside glass) and `11` (north, west and east gone) |
| One ladder, one camera, its west neighbour set to air, `light[level=0]`, then `barrier` | Air and light are pixel-identical in the ladder's crop: the light (not solid) skips the side as the air rule does. The barrier (solid) keeps the west rail's side (`C-west-air-light-barrier.png`) |
| Front view, answer on | Rails and rungs drawn (`ladders-front-masked.png`) |

After the cobweb exception, on a new build (same rig, DEBUG lines again, removed before the commit):

| Check | Result |
|---|---|
| A cobweb west of the ladder | Faces `11`: the west side goes, as beside air |
| Teleported 3,000 blocks away for 15 s and back, same level | The ladders' sections answered again on return with no new refresh (`43`, `11`) |
| To the nether and back | One refresh per new level; the ladders' sections answered again (`43`, `11`) |

Not run: a bamboo sapling beside a ladder (the same exception, unit tested).

### Bars copycat panels side by side (review follow-ups)

`CopycatPanelBlock.hidesNeighborFace`'s bars case (lines 179-181): two panels holding bars that face the same way
hide the face between them. A bars panel draws the `copycat_bars` state's baked quads one by one
(`RenderAssets::block_state_models`, `baked_model`, `BlockEntityDrawContext::quad`, each texture by the name `quad`
takes, vanilla's without its namespace) and leaves out those culled toward a bars panel of the same facing
(`create_engine::copycat::bars_hidden_sides`, unit tested; the UV rectangle unit tested). Each quad goes on the
material's sprite at the same place (`CopycatBarsModel.getCroppedQuads`): the material's particle sprite, or for a
culled quad of a vertical panel or culled up or down, the sprite of its first unculled quad facing up. The hidden
sides are worked out on the server and sent in the copycat's block entity data (`Hidden`), and a copycat placed,
changed or broken shows its six neighbouring copycats again, so a neighbour's change gives the panel new data and
its kept draw goes. On a moving structure it hides the sides toward the bars panels riding with it (below). The whole model is drawn instead only when the state has
no model or no quad, or none of the quads it doesn't leave out draws; a quad left out otherwise logs one warning
(`log::warn!`, which the SDK's own crates use; `mod_api` re-exports no logger).

Same harness and `HZ_ID`, dedicated server, joined creative client. Panels given their bars with `interact`.
Temporary DEBUG lines logged each panel's hidden sides and sprites, and a temporary env switch drew the whole model
as before; both were removed before the commit. Shots in the same folder.

| Check | Result |
|---|---|
| Panels `[facing=north]` at -34, -33 and -30 (y 64, z -7), iron bars | Hidden sides: east for -34, west for -33, none for -30 |
| The first build | Nothing drew: `quad` refused `minecraft:block/iron_bars` (false for each quad); fixed by the name without `minecraft:` |
| Same camera, whole model vs quads | The lone panel's crop is pixel-identical. The pair loses the edge faces at its seam and draws as one panel (`bars-pair-whole-vs-quads.png`, `bars-lone-whole-vs-quads.png`) |
| Break B (-33), then place it again and give it bars | A's (-34) hidden sides go from east to none, and back to east; its end shows, then the seam joins again (`bars-break-place-zoom.png`) |
| A pair of copper bars panels `[facing=north]` | Drawn on `block/copper_bars`, joined (hidden east and west) |
| A pair `[facing=up]` side by side along x, a pair `[facing=east]` along z | Hidden east and west; south and north. Each pair joins (`bars-variants.png`) |

After the hidden sides moved to the server (fifth review), on a new build: the server's `show` and every client
draw of a bars panel logged by temporary DEBUG lines, and an env switch forcing two warnings on each draw; all
removed before the commit.

| Check | Result |
|---|---|
| Join | The server sends east, west and none for -34, -33 and -30; the client draws each bars panel once in 6 s (kept) |
| Break B (-33) | The server sends A (-34) `Hidden` none; A is drawn once again, with its end showing (`kept-2-broken.png`) |
| Place B again and give it bars | A and B are sent east and west and drawn once each, joined (`kept-3-placed.png`); then no draw in 5 s idle |
| The forced warnings (14 asked) | One line in the game log: `[Render thread/WARN]: [create::glue::copycat::parts] create: a bars copycat panel left out a quad` |

Checks after it, all pass: in `create/`, `cargo-sunrise-mod-814d486 check`, `fmt --check`, `clippy --all-targets -- -D
warnings`, `test` (526), `test -p create-engine` (1425), `build` and the `.smod` check (`made for` 814d486); in
`tools/create-data` (a doc comment changed), `fmt --check`, `clippy` and `test` (63).

Checks on the final tree (Rust 1.99.1), all pass: in `create/`, `cargo-sunrise-mod-814d486 check`, `fmt --check`,
`clippy --all-targets -- -D warnings`, `test` (523 glue tests, rebased on `5a902a9e`), `test -p create-engine` (1404), `cargo-sunrise-mod-814d486
build` and the `.smod` check (`made for` 814d486); in `create/src/engine/`, `fmt --check` and `clippy`. `tools/create-data`
and `tools/create-fuzz` were not run: nothing of theirs changed.

### Bars copycat panels on moving structures (#802 follow-up, branch `t3/carried-bars-copycats`)

Before a moving structure takes its blocks, a new `Subsystem::carry_begin` hook gets every position it will take.
The copycat subsystem works out each carried bars panel's hidden sides from the neighbours riding with it. `carry_out`
stores the mask as `CopycatHidden` beside the carried material, and the moving-structure draw reads it from `Carried`.
A copycat placed, changed or broken now re-shows only the neighbours that are bars panels, so other copycats around it
aren't sent new data or redrawn.

Same harness, `HZ_ID` and server. Temporary DEBUG lines (removed before the commit) logged each `carry_begin`'s masks on
the server and the carried draw's mask on the client. Shots in `/root/hz/shots/t3/close-gap-lane-b-api/`.

| Check | Result |
|---|---|
| A creative motor, a mechanical bearing at (-19,65,-22), stone at y 66 for x -19..-16, iron bars panels `[facing=north]` at -19 and -18 (a pair) and -16 (alone) at y 67, z -22; glued, then assembled by placing the motor again | The server's `carry_begin` took 7 positions with masks east for -19 and west for -18, none for -16 |
| The client's carried draws while it turned | Hidden `0b100000`, `0b010000` and `0b000000` for the three panels |
| Looking up at the turning structure | The pair draws as one panel with no frame between them, and the lone panel keeps its whole frame (`carried-bars-1.png`) |

Not checked in game on its own: that a copycat that isn't a bars panel beside a changed one gets no new `show`.

After the game run, `bars_panel` checks the copycat's material before its block state, so positions that aren't
copycats skip the state read. The tests that carry blocks without registered keys need this too.

Checks on the final tree (Rust 1.99.1), all pass: in `create/`, `cargo-sunrise-mod-814d486 check`, `fmt --check`,
`clippy --all-targets -- -D warnings`, `test` (526), `test -p create-engine` (1425), `build` and the `.smod` check
(`made for` 814d486); in `create/src/engine/`, `fmt --check` and `clippy`.

## Carried display boards in the world's text, brass tunnel seam (#785 follow-ups, branch `t3/carried-boards-brass-tunnels`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), single-player creative
(`hz814.sh`, `HZ_ID=carried-boards`), the mod staged by `cargo-sunrise-mod-814d486 run`. Text was put on the boards with a
name tag while a creative motor turned them at 64 rpm through a cogwheel, then the motor and cog were removed. Shots in
`/root/hz/shots/t3/carried-boards-brass-tunnels/`. A temporary DEBUG line (removed before the commit) logged each frame's
cart rider position.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (515 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1382 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |

`tools/create-data compile` and `tools/create-fuzz` were not run: neither they nor their outputs are touched.

| Case | Result |
|---|---|
| A train (two bogeys, controls, a 4 x 1 board reading `TRAIN`) sent between stations, a fixed camera beside the track | The text stays on the board's top line in each frame as the carriage passes (`train_moving_frames_10_13_bright.png`, brightened crops of `train_move_10..13.png`). At rest in daylight its brightest glyph pixel is (184, 174, 164) over the board's (61, 61, 63) (`train_rest.png`), as #785's plain line at .85 alpha read (186, 175, 165), where opaque read (211, 198, 186) |
| A minecart contraption (cart assembler, planks, a 1 x 1 board reading `CART`) on straight rail, pushed west past a fixed camera | The text stays on the board's face as the cart runs (`cart_moving_frames_1_5_bright.png`) |
| The cart's rider position from `EntityRef::position_at(partial)` in the world pass, against the renderer's last `EntityRenderState.position` (DEBUG line, two runs) | Equal in 2027 of 2045 frames; in the other 18 the renderer's last position was 0.0007 to 0.26 blocks behind along the cart's run (`cart_position_debug_log.txt`) |
| A 1 x 1 board reading `SPIN` on a turning mechanical bearing, seen through a spyglass from 80.5 blocks | The text turns with the board (`bearing_board_80_blocks_1.png`); before, carried boards were cut at 64 blocks |
| A brass tunnel row across three belts: a T (a depot beside it), then two straight tunnels, all connected (`ConnectedLeft`/`ConnectedRight`) | The T's top takes the joined tile, open toward the straight tunnel, which keeps its plain top and its border: a seam (`tunnel_mixed_row.png`, `tunnel_seam_zoom.png`). Create joins the whole row, as a connected straight tunnel has distribution. Not fixed: the straight tunnel would need the sheet only while connected, and no rule tile keeps the plain sprite for a lone one (the sheet's lone tile carries the distribution mark, 35 of 256 pixels differ from the plain top) |

Not run: a cart on a curve or slope (its turn is the replayed pose's, unit-tested by
`a_cart_board_stands_where_its_block_is_replayed`), an elevator's or a clockwork bearing's board, a carriage cut by a
portal, and the frame time with many boards.

## Clicks on moving deployers, depots, clock hands and carts (branch `t3/mounted-storage-deployer-depot-clicks`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (llvmpipe, CPU renderer), the mod
staged by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=t3-mounted-clicks`), a creative single-player world.
Clicks were the client's right click (`mouse right click`) aimed at the block's current place. Debug lines were used
during the runs and removed before the commit. Screenshots are in `/root/hz/shots/t3/mounted-storage-deployer-depot-clicks/`.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (516 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1385 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --all-targets -- -D warnings`, `test` | Pass (173 + 1 tests) |

| Case | Result |
|---|---|
| Bearing at 2 rpm carrying a lever, a depot and a deployer; 3 iron ingots in hand, the depot clicked | The depot took them, the hand emptied (`bearing_depot_ingots.png`); clicked again with an empty hand, they came back |
| The same bearing's deployer, 2 diamonds in hand | The deployer held them; a wrench turned it to Punch and stayed in hand; an empty hand took the diamonds back |
| The same bearing's lever | `powered=true` in the structure's states |
| Clockwork bearing, a lever and a depot on the hour hand | The depot took 5 iron ingots, the lever turned on (`clock_hour_hand_lever_depot.png`) |
| Cart assembler on a powered regular rail, a minecart carrying a lever, a depot and a deployer; the depot, lever and deployer clicked | Gold on the depot, the lever flipped and redrew, diamonds in the deployer (`cart_lever_depot_deployer.png`, `cart_lever_toggled.png`) |
| The same cart pushed along the rail and clicked as it rolled | The depot swapped emerald for gold as it left the assembler's block, then the deployer gold for diamonds three blocks on |
| Plain stone on a moving structure | No message sent; the click is cancelled (Create's `event.setCanceled(true)`) |
| A bearing at 1 rpm carrying a deployer and a depot: 3 iron clicked into the deployer, a wrench on it, 2 gold clicked onto the depot; the game quit (it saves) and the world opened again | The gold still showed on the depot (`bearing_before_reload.png`, `bearing_after_reload.png`); empty-handed clicks took back the 3 iron from the deployer and the 2 gold from the depot |
| The cart after the game was quit and reopened | Empty-handed clicks took back the 4 gold from its deployer and the 3 emeralds from its depot |
| The cart pushed back over its assembler, now unpowered, after the items were clicked back in and a wrench clicked on the deployer | It put its blocks back: the depot with its 3 emeralds (`Items`). The deployer stood with an empty hand, and its 4 gold dropped as an item |
| The bearing's motor removed, after clicks on its moving deployer | The bearing put its blocks back; the deployer stood with an empty hand, and its 3 iron dropped as an item |
| Control, not clicked while moving: 2 diamonds put into a standing deployer by a right click, the deployer assembled on a bearing, the motor removed | The same: the 2 diamonds dropped and the deployer stood empty-handed. So a deployer's hand already drops when its structure is put back, whatever put the item there |

The deployer's mode can't be read in game: the wrench clicks were made, but the mode left no trace after a reload. A deployer put back lost its hand and mode until branch `t3/moving-structure-deployer-seats-storage`. Not tried: a piston or gantry structure (the same anchored path as the bearing), the clock's minute hand, a dedicated
server or second player, sounds (no audio device), `create-data compile`, and `./run.sh fuzz check` against a server.
## The chain tag, keeper close, ejector glider and map marker nits (Part of #294, branch `t3/burn-down-lane12`) in game on Dev `814d486`

The review follow-ups on #788, #791, #793 and #794: `RIDEABLE` reads `create:chain_rideable` through `host.tags()`
(and the hover that starts a ride reads the same tag, while sneaking to take a chain off reads `c:tools/wrench`, as
`ChainConveyorInteractionHandler.isWrench`); the dedicated server's refusal is a translated key the
client sets with `set_translations`; the other arm's roll is `hanging_other_roll(left, time)` rather than a cached
per-player value; `wears_elytra` reads the chest item's `minecraft:glider` component; girder tracks share one
helper and the water tick is scheduled even when a neighbour can't be read; the keeper's order packet uses
`net::configurable(.., 20)` and closes the open menu as `PackageOrderRequestPacket.applySettings` does; station markers keep the station's name, check the
256 limit before a same-target replacement, and unmark only on target and name.

Checks on the final head (Rust 1.99.1), all pass: in `create/`, `cargo-sunrise-mod-814d486 check`, `fmt --check`,
`check`, `clippy --all-targets -- -D warnings`, `test` (518 glue tests) and `test -p create-engine` (1386 tests);
`cargo-sunrise-mod-814d486 build` and the `.smod` check (`made for` 814d486); in `create/src/engine/`, `fmt --check`,
`check` and `clippy --all-targets -- -D warnings`; `tools/create-data` (fmt, check, clippy, 63 tests,
`registry --check`: 3675 overlays, 726 item definitions, 213 visual assets); `tools/create-fuzz/rust` (fmt,
clippy, 173 tests). `./run.sh fuzz check` was not run.

Two runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod
staged by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=chain-lane12`): a single-player creative world
(`lane12`, and the `hzcd` world from the #788 run copied in for the stations), then a dedicated server joined as a
survival player (`refusal`). Screenshots are under `/root/hz/shots/chain-lane12/` and were not opened; the results
below are the log, `/data get` and block-state reads.

| Check | Result |
|---|---|
| Wrench in the main hand, `/execute if items entity @s container.0 #create:chain_rideable` | Pass: "Test passed. Count: 1" |
| Use on the chain with the wrench | Pass: "Press Left Shift to dismount", x 5.02 → 6.00 while hanging |
| Dedicated server, survival rider (`refusal.png`) | Pass: "Chain riding needs flight on a dedicated server", y 71 unchanged and `fall_flying` false over 1.5 s, no kick |
| Leather chestplate with `minecraft:glider={}` in the chest slot, standing on a 16 rpm weighted ejector facing east | Pass: `fall_flying` true, pitch -35, y 70.54 → 71.16 |
| The same with a plain leather chestplate | Pass: `fall_flying` false |
| Chest at [200,69,200], packager facing east at [201,69,200] with a `face=floor` stock link above, stock ticker [204,69,200], blaze burner [205,69,200], one `/create_debug network Storage` (`keeper-configure.png`) | Pass: stock 17 oak log and 8 iron ingot; clicking the burner with a redstone requester opened the keeper; one oak log and Configure closed the screen and `SelectedItem` held `AutoRequest` with 1 oak log |
| World `hzcd`: stations "Main3" [30,100,11] (target [30,100,10]) and "Track Station" [10,100,1] (target [10,100,0]), map id 0 (`map-marker.png`) | Pass: the save's `station_markers` read `names: ["Main3", "Track Station"], markers: [0, 2, 0, 30, 100, 11, 30, 100, 10, 0, 10, 100, 1, 10, 100, 0]`; clicking each again dropped it (`[]`, then one left) |

The full-map same-target refusal and the name equality on unmark are covered by the station map engine tests
(`the_map_keeps_at_most_256_markers`, `a_moved_target_drops_the_marker`); filling 256 tracked markers in game was
not practical. The girder water tick and the other-arm roll were left to the code and the engine tests: the roll's
helper equals the posed arm for either side, and a shape update that cannot read a neighbour now schedules the
water tick before it gives up.

## The stock keeper's request screen as a mod menu (branch `t3/stock-keeper-mod-menu-jei`) in game on Dev `814d486`

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` on the harness's headless Weston (GPU renderer), the mod staged
by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=skjei`): a dedicated server with two survival players, and
a single-player world for the JEI runs. A chest (later a double chest, 54 kinds) behind a packager with a stock
link, and a stock ticker beside a blaze burner, on one network (`/create_debug network`). Debug lines were used
during the runs and removed before the commit.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (509 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1356 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |
| `tools/create-data/` | `run --locked -- compile --create <Create at b62e837> --out ../..` | Only `create/data/create/sunrise/menu/stock_keeper_request.json` added |

| Case | Result |
|---|---|
| Survival player clicks the blaze burner | The `create:stock_keeper_request` menu opens as a container screen, the world dimmed and blurred behind it; the stock follows and refreshes while open (`open-survival.png`) |
| Clicks on oak log (twice) and iron, then `e` typed into the search | Order 2 oak log, 1 iron; the screen stayed open and `e` went into the search (`order-and-search.png`) |
| Search `dia`, address `Storage`, Send | Only the diamond listed; the request went out: 2 oak log and 1 iron left the network's count, "Order Up!" (`search-address.png`, `sent.png`) |
| Wheel up twice on an item | 2 on the order (`wheel.png`) |
| Esc, then the burner again | Closed; reopened with the address `Storage` kept and the lock shown to the network's owner (`reopened.png`) |
| `e` with nothing focused | Closed |
| 54 kinds of stock, wheel down twice over the list | The list scrolled two rows, the bar moved (`long-list.png`, `scrolled.png`) |
| A second survival player opens the same keeper | Each player kept their own order (flint, 2 oak log). The second player's Send reached the server: the order sat in the packager's `QueuedExitingPackages` behind the first package. The first player's screen kept refreshing (`second-player.png`, `first-player-after-second-sent.png`) |
| The rebased head, same world | Opens, orders, closes (`rebased-open.png`) |
| Four categories made in the ticker's editor (one a list filter of four logs), then the burner | The names came in the channel's `4` message after the menu opened, with the screen already up; `Logs3` grouped its logs above `Unsorted` (`categories.png`). Opening bytes 29, the categories' message 361 |
| `Logs3` folded, Esc, the burner again | Still folded (`categories-folded-reopened.png`) |
| A clipboard with two item entries in hand | The order filled from it, "Click 'Send' to request all available items from your checklist" (`clipboard-list.png`); opening bytes 124 |
| The burner broken (`setblock … air destroy`) with the screen open | The screen closed |
| Search `dia`, a click left of the window, `x` typed | The search lost focus, `x` went nowhere; `e` then closed (`final-search-outside.png`) |
| Wheel inside the window after the input change | The list scrolled (`final-scrolled.png`) |
| The server's close (`StockKeeperCategoryMenu.stillValid`), `/tp` along the ticker's row | Open at 7.8 blocks from the ticker's box, closed at 8.8 (block reach 4.5 + 4) |
| A second player with the screen open, the ticker set to air, the burner left | Their screen closed (`ticker-broken-p2.png`) |
| A redstone requester in hand, an oak log clicked, Configure | The screen closed and the requester held the order of one oak log (`encode-open.png`, `encode-sent.png`) |

JEI, in throwaway builds with a required `jei` dependency that was not committed (without one the builtin JEI is
off and not listed under Mods). The first five rows are from the first build, in a single-player world, with a
probe calling `transfer_recipe_check` and a `menu_transfer` part on the menu; the last three from a second build of
this head on the dedicated server:

| Case | Result |
|---|---|
| JEI's ingredient list beside the open keeper screen | Shown to the right, clear of the window (`jei-beside-keeper.png`) |
| A crafting recipe opened from JEI over the keeper menu | No "+" (`jei-recipe-over-keeper-no-plus.png`); over a crafting table the same recipe view has one (`spike-recipe-crafting-table.png`). JEI never asked the menu's `menu_transfer` part |
| `transfer_recipe_check("minecraft:oak_planks")` called from Create's client tick with the menu open | The part was asked (`menu=create:stock_keeper_request pos=Some([2, 66, -7]) dry=true`) and its answer came back (`Missing`, `missing_cells: [0]`): the core path works, the builtin JEI just does not take it for a mod menu |
| Typing `oak` into JEI's filter with the menu open | JEI filtered its list; a `panel_event` listener in Create heard nothing (no positive control was run for that listener) |
| Esc from JEI's recipe view | Back to the world, as from a crafting table's |
| A click on JEI's filter with the keeper open, `a` typed | `a` in JEI's filter, the keeper's search empty (`jei-filter-a.png`) |
| `e` with JEI's filter focused | `is_input_captured` was true and the key was passed on; the screen closed, as a crafting table's does with JEI's filter focused (`jei-crafting-b.png`) |
| Wheel over JEI's list with the keeper open | JEI paged its list; the keeper's list stayed put (`jei-wheel-before.png`, `jei-wheel-after.png`) |

Not run: a window resize with the screen open, the lock toggle, and a redstone requester or table cloth in hand.

Unlike Create's `mouseScrolled`, which scrolls the list on any unhovered spot of the screen, a wheel or click
outside the window is passed on, so JEI's list beside it pages and its filter takes focus; keys go on while another
widget has the keyboard (`is_input_captured`).

A stock link lost its network after a dedicated-server restart and had to be placed and tuned again; not checked
against `main`, and this branch does not touch the links' saving.

Screenshots: `/root/hz/shots/t3-stock-keeper-mod-menu-jei/`.

## Ejector elytra, diving boots' swim hold, girder `updateShape` and watched chutes (branch `t3/port-small-movement-block-gaps`) in game on Dev `814d486`

One run on 2026-12-04 of Dev `dev-2026-12-02-814d486`, single player on the harness's headless Weston (GPU renderer),
the mod staged by `cargo-sunrise-mod-814d486 run` (`hz814.sh`, `HZ_ID=smb2`), a stone platform at y 99. Debug lines
(`CREATE_DEBUG_LOG`) were used during the run and removed before the commit.

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (500 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1333 engine tests, with `a_chute_woken_while_it_waits_still_waits_once`) |
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass |

| Case | Result |
|---|---|
| A horizontal girder (axis x), an iron chain set above it, then removed | `top` true with the chain, false once it went (`updateVerticalProperty`, then the empty support shape). The hook's level view read every neighbour's collision shape and sturdy face |
| A girder encased shaft, an iron chain set below it, then removed | `bottom` true, then false |
| A girder on z with `x=true`, stone to its east, then the stone removed | `x` kept while the stone stood, false once it went (`isConnected` on neither side) |
| A waterlogged girder in glass, the glass beside it removed | Water flowed out (`water[level=1]` beside it): the water tick is still scheduled |
| A chute under a chest over a chest, 3 iron put in the upper chest by `/item replace` | The watch registered from the level tick; the chest's notice woke the chute and the 3 iron were in the lower chest the next tick |
| Survival, sprinting forward in water 8 deep, without and with copper diving boots | Without: sprinting and swimming (eye height 0.4). With: not sprinting, upright (eye 1.62), walking the floor (`diving-boots-no-swim.png`) |
| A weighted ejector at 16 rpm, target 19 east and 1 down, survival player stepping on it | Without an elytra: landed at x 22.5 on the target. With one: gliding on the client and the server from the launch, looking east (`toYRot` of its `facing=east`) at pitch -35, and still gliding 3 s later at y 150 (`ejector-elytra-launch.png`, `ejector-elytra-glide.png`) |
| Walking through a factory panel | Not run: the gauge could not be tuned from the control socket (the stock link answered "Connected to existing network" and the gauge stayed untuned), so none could be placed. This branch changes only the comment there |

Screenshots: `/root/hz/shots/t3-port-small-movement-block-gaps/`.

## Basins, spouts, drains and hose pulleys answer `FLUIDS`; pumps reach other blocks' handlers (branch `t3/create-fluids-capability-pumps`) in game on Dev `814d486`

Basins (`CombinedTankWrapper` of inputs and outputs, `enforceVariety`), spouts (all sides but down), item drains (all
but up, no insertion) and hose pulleys (no side or the pipe side, `HosePulleyFluidHandler` with its infinite source)
answer `FLUIDS`, journaled per store (`Store::{Basin, Spout, Drain, Hose}`) so an abort puts them back and a save meanwhile
writes the committed contents. A pump's end that is none of Create's blocks but has a block entity whose `FLUIDS`
answers on that side is a tank to the pipe network (`FluidPropagator.hasFluidCapability`); a cauldron, with no block
entity, stays an open end. The creative tank's fill and drain, the boiler's water-only check (`isWater`) and
`BOILER_CAPACITY`, and the insert pre-check moved into the engine (`fluid_handler.rs`).

Checks on the final head (Rust 1.99.1), all pass: in `create/`, `cargo-sunrise-mod-814d486 check`, `fmt --check`,
`check`, `clippy --all-targets -- -D warnings`, `cargo test` (513 glue tests, including
`a_basin_fills_its_inputs_and_an_abort_empties_them_again`, `a_spout_takes_and_gives_and_an_item_drain_only_gives`,
`a_pump_fills_and_drains_another_block_s_tank_through_its_handler`, `a_block_without_a_block_entity_is_no_handler`) and
`cargo test -p create-engine` (1364 engine tests, including
`a_hose_pulley_s_tank_goes_back_on_an_abort_and_a_save_meanwhile_writes_it_as_committed` and
`a_basin_fills_through_an_input_index_and_never_an_output_one`); in `create/src/engine/`,
`fmt --check`, `check` and `clippy`; `cargo-sunrise-mod-814d486 build` and the `.smod` check (`made for` 814d486);
`tools/create-data` (fmt, check, clippy, 63 tests, `registry --check`); `tools/create-fuzz/rust` (fmt, clippy, 173
tests). `./run.sh fuzz check`: not run.

One world on 2026-12-04 of Dev `dev-2026-12-02-814d486`, single player (creative), headless Weston with the GPU
renderer (`hz814.sh`, `HZ_ID=t3-fluids-capability-pumps`), reloaded twice. A temporary `/create_debug fluidprobe`
(removed before the commit) drove `FLUIDS` through the game's capability lookup: a nested transaction that commits
inside a root that aborts, then a committed insert of 500 and extract of 200. Each pump rig: source, pipe, pump, pipe,
target, driven by a creative motor through a cogwheel.

| Case | Result |
|---|---|
| `fluidprobe` on a basin | 4 tanks; the nested insert undone by the root abort; committed: input tank holds 300 |
| `fluidprobe` on a spout; from below | the same pattern; no `FLUIDS` on the down side |
| `fluidprobe` on an empty item drain | insert 0, extract 0 |
| `fluidprobe` on a hose pulley's pipe side; its north side | nested `(500, 300)` undone by the abort, insert 500, extract 200; north: no `FLUIDS` |
| Pump: creative water tank into a basin | `Input [{water 1000}, {}]`, kept after the reloads |
| Pump: creative water tank into a spout | `SpoutTank water 1000`, kept after the reloads |
| Pump: creative water tank into an item drain | the drain stays empty (no insertion, as Create) |
| Pump: an item drain holding 1500 water into a fluid tank | the tank holds 1500, the drain 0 |
| Pump: creative water tank into a tank under a steam engine | `BoilerState Supply: 8.0` |
| Pump: a full water cauldron into a tank | the cauldron empties, the tank holds 1000 |
| Pump: creative water tank into an empty cauldron | stays empty (no block entity, not replaceable: Create pumps nothing into it) |
| Pump: a hose pulley over a 75-block lava pool into a tank | 9 blocks cleared, 66 sources left, 7864 in the tank and 1128 in the hose |

Over a water pool the sources seemed endless: DEBUG logs showed each bucket clearing a block, which vanilla refills
between sources over a source floor; lava, which doesn't, showed the count. The hose's tank can hold more than 1500
after a pull, as `drainInternal`'s `setFluid`.

After review, pipes meet Create's stores only on the sides their `FLUIDS` answers (`FluidPipeBlock.canConnectTo`,
`PumpBlockEntity.hasReachedValidEndpoint`): rerun in the same world on the new head.

| Case | Result |
|---|---|
| A pipe set under a spout, one beside it | under: `up=false`; beside: `west=true` |
| A pipe set over an item drain, one beside it | over: `down=false`; beside: `west=true` |

Screenshots under `/root/hz/shots/t3/create-fluids-capability-pumps/`: `hose-lava-pump-tank.png`,
`rigs-basin-spout-drain-boiler.png`, `spout-drain-pipe-sides.png`.

Not done: another mod's tank or pipe (none installed; the foreign handler is covered by the `FakeHost` tests); fluids
from other mods carried by the engine (a fluid id the engine doesn't know isn't moved; rendering them needs no new API);
the packager edge cases (unpacking at once or refusing a second package, `can_place_item` for the legacy slots, saving
the committed state, a packager broken mid-transaction); a hopper into a packager twice in one tick.

## A cart's contraption encoded at save (branch `t3/attachment-codecs-contraption-shape-updates`)

The cart rider's structure attachment now holds the live structure and is encoded by its codec when the rider is
saved (`writeAdditional`), naming states and items through the `CodecContext`
(`create/src/glue/trains/carts.rs`).

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486`, single player (creative, cheats on), headless Weston with the GPU
renderer, the mod built and staged with `cargo-sunrise-mod-814d486`. States read with server-side `execute if block`.

| Case | Build | Result |
|---|---|---|
| The world saved on `main` (`5103c9db`), opened with this branch | branch | The old cart decodes: `3 blocks ... stored 24` |
| A cart of planks, chest (damaged named sword, 23 oak logs, 64 andesite alloy), andesite casing and `oak_stairs[facing=east,half=top]`; game quit and reopened | `58a1257e` | `5 blocks ... stored 88` after the reload; disassembled, every block came back with its properties and the chest held the sword with `minecraft:damage 17` and its name, the logs and the alloy |
| A cart of planks, barrel (damaged named iron pickaxe, 41 cobblestone) and `oak_stairs[facing=south]`; quit and reopened | head | `4 blocks ... stored 42` after the reload; disassembled, the blocks and both stacks (with `minecraft:damage 40` and the name) came back |

The neighbours of a leaving structure (Create's `markAndNotifyBlock`, `Contraption.java:1075-1101`):

| Case | Build | Result |
|---|---|---|
| Cart assembly with an oak fence and a cobblestone wall beside its planks; bearing assembly with a fence beside its planks | `main` | Fence kept `north=true` / `west=true`, wall kept `east=low`, beside air |
| The same, with a pass fitting each neighbour of a cleared cell by `update_from_neighbour_shapes` | `58a1257e` | Fences and walls lost their arms, but an observer beside a cleared cell facing *away* from it (a copper bulb on its output) pulsed on the bearing's assembly, as did one facing the cell |
| The same observers, without the pass | head | Neither pulsed (each bulb read twice before the motor went in, unchanged after) |
| Fresh cart beside a fence | head | Fence keeps `north=true`, as on `main` |

The pass was withdrawn: `update_from_neighbour_shapes` asks all six sides and queues their ticks, where Create asks
each neighbour from the one side that changed. That and the indirect update stay in API_GAPS.md. Create would pulse
the observer facing the cell; the port pulses neither.

Screenshots under `/root/hz/shots/t3-attachment-codecs-contraption-shape-updates/`: `c4-baseline-cart.png` (main: the
fence's arm still reaching the cart's planks) and `c2-cart-disassembled-after-reload.png` (`58a1257e`: the chest's
contents in chat after the reload and disassembly). The block states above are the record.

Checks: `create/` (Rust 1.99.1): `cargo-sunrise-mod-814d486 check` on the committed tree, `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo test` (490 glue tests, including
`a_saved_stack_is_written_as_the_host_writes_it`), `cargo test -p create-engine` (1309 engine tests), the `.smod`
check against `814d486` (`made for`); `create/src/engine/`: `fmt --check` and `clippy`; `tools/create-data/`:
`fmt --check`, `clippy --locked`, `test --locked` (61 tests), `registry --check`; `tools/create-fuzz/rust/`:
`fmt --check`, `clippy --release`, `test --release` (173 tests). All pass. `./run.sh fuzz check` was not run.

Not done: a dedicated server.

## Tanks' `FLUIDS`, packager and port automation, toolbox compartments in host transactions (branch `t3/capability-journal-tanks-packages-toolbox`) in game on Dev `814d486`

Fluid tanks and creative fluid tanks answer `FLUIDS`, their contents journaled under the controller's store journal
(`Store::Tank`); the packager's handler writes its held box and a package put in under its own journal, unpacked at the
outermost commit; a port learns at the root commit what automation wrote to its slots; a toolbox answers
`can_place_item` per compartment from its saved kinds.

Checks, every row of the Checks table on the final head (Rust 1.99.1), all pass: in `create/`,
`cargo-sunrise-mod-814d486 check`, `fmt --check`, `check`, `clippy --all-targets -- -D warnings`, `cargo test` (499 glue
tests, including `a_root_abort_takes_back_what_a_committed_nested_fill_and_drain_wrote`,
`a_creative_tank_takes_anything_and_gives_its_fluid_without_running_out`,
`a_root_abort_gives_back_the_box_a_committed_nested_take_took`,
`the_hook_lets_one_tool_s_damages_share_a_compartment_without_a_host`) and `cargo test -p create-engine` (1314 engine
tests, including `an_aborted_tank_fill_and_drain_put_the_tank_back_and_tell_no_one`,
`an_aborted_boiler_fill_takes_back_its_supply_and_a_boiler_gives_nothing`,
`a_reverted_take_and_put_leave_the_packager_as_it_was_and_tell_no_one`); in `create/src/engine/`, `fmt --check`, `check`
and `clippy`; `cargo-sunrise-mod-814d486 build` and the `.smod` check (`made for` 814d486); `tools/create-data` (fmt,
check, clippy, 61 tests, `registry --check`); `tools/create-fuzz/rust` (fmt, clippy, 173 tests). `./run.sh fuzz check`:
not run.

One run on 2026-12-04 of Dev `dev-2026-12-02-814d486`, a new single-player world on the harness's headless Weston with the
GPU renderer (`hz814.sh`, `HZ_ID=cs-capability-journal`), the world reloaded once. No vanilla block reaches a tank's
`FLUIDS` (dispensers keep their own bucket behaviour), so a temporary `/create_debug fluidprobe` and `itemprobe` (removed
before the commit) drove `FLUIDS` and `ITEMS` through the game's capability lookup and host transactions: a nested
transaction that commits, inside a root that aborts, then a committed one.

| Case | Result |
|---|---|
| Fluid tank, `fluidprobe` three times | `size 1 cap 8000`; the nested drain took 0, 500, 1000 (the tank read 0 inside), and after the root abort the tank held 0, 500, 1000 again; each committed fill took 500 water and 0 lava; saved `Amount: 1500`, the window drawing the water |
| Pump between two tanks (engine path, not `FLUIDS`) | 1500 water moved from one tank to the other (548 + 944 a few seconds in, 0 + 1500 after the reload) |
| Hopper into a brown toolbox: 3 diamonds, 2 copper ingots, an iron pickaxe at damage 10, a new one, a shulker box | diamonds in slot 0, copper in slot 4, both pickaxes in compartment 2 (slots 8, 9); the shulker box stayed in the hopper. The hopper used the toolbox's `ITEMS` handler (DEBUG log) |
| Dropper into the toolbox: an iron pickaxe at damage 50 | slot 10, with the other pickaxes (also the `ITEMS` handler) |
| `/loot insert` an emerald block, then a diamond block | the `can_place_item` hook (DEBUG log, slots 5 to 15 refused for the diamond block): slot 12, slot 16, each an empty compartment; the kinds stayed after the reload |
| Packager facing east, 5 cobblestone in the chest behind, a pulse | the box held; the hopper below took it (packager journal committed), into the chest under it |
| The package into a hopper above the packager | unpacked at the commit: 5 cobblestone back in the chest behind, the hopper and the chest below empty |
| Frogport, a package with no address | refused, as `PackagePortAutomationInventoryWrapper` (a blank filter matches a blank address) |
| Frogport, a package for "Elsewhere" | into slot 0; at the commit the port's `Inventory` held it; kept after the reload |
| `/loot insert` an iron pickaxe, compartment 2 holding pickaxes at damage 10, 0 and 50 | the hook read the item's limits `(1, 250)` (DEBUG log): slots 0 to 7 refused, 8 to 11 admitted; into slot 11, beside the others |
| A world saved with a copy of the held box in a packager's slot 0 (staged with `/item replace`, reloaded) | slot 0 emptied, `HeldBox` kept |
| An empty packager with a package of 7 oak planks in slot 1 (staged, reloaded) | both slots emptied, the 7 oak planks unpacked into the chest behind |
| After the packager journal moved into the engine: a hopper below, then the package into a hopper above | the hopper took the held box into the chest under it; put back above, unpacked at the commit, 5 cobblestone in the chest behind |
| `itemprobe` on the packager holding a box | nested take 1 (inside 0), after the root abort 1; the box still drawn |
| `itemprobe` on the frogport | nested insert into slot 1 (inside `[1, 1, 0]`), after the root abort `[1, 0, 0]`, the port's `Inventory` unchanged |

Screenshots under `shots/t3/capability-journal-tanks-packages-toolbox/` (copied from `shots/cs-capability-journal/`):
`tank-fluids-probe.png`, `pump-into-tank.png`, `toolbox-hopper-dropper-loot.png`, `packager-frogport-probes.png`,
`packager-reconcile-hoppers.png`.

Not done: another mod's pipe or tank (none installed). The port's abort is checked in game only (`itemprobe`): the test
host has no block entity item slots. Pumps reach no other block's `FLUIDS`, and Create's other fluid holders (basins,
spouts, drains, hoses) don't answer `FLUIDS` here: both are port work still to do.
## Data and declarations the port did not ship (branch `t3/gaps-c-data-declarations`) in game on Dev `814d486`

The data the port did not ship is now produced by `tools/create-data`: its damage types
(`data/create/damage_type`), the one fluid tag the port has to change (`c:tea`, with `create:flowing_tea` optional),
the rose quartz lamp's `state_light`, and the sliding doors', stock link's, nixie tubes' and fluid valve's shapes.
The cuckoo clock's blast
carries `create:cuckoo_surprise`, and a crushed mob's drops are stilled and read two extra looting levels. The jar's
other fluid, item and damage-type tags bind as they are, so the port does not copy them.

One run on 2026-12-04 of Dev `dev-2026-12-02-814d486`, a new creative world (single player, cheats on) on the
harness's headless Weston with the GPU renderer (Intel BMG G21, Vulkan, DiscreteGpu), the mod built and staged by
`cargo-sunrise-mod-814d486 run`:

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (489 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1310 engine tests, including `a_crushed_death_reads_looting_two_higher`) |
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass (`814d486a73` SDK) |
| `create/` | `cargo-sunrise-mod-814d486 build` | Pass (native library and `.smod`, staged into the game) |
| `tools/create-data/` | `cargo +1.99.1 fmt --check` and `cargo +1.99.1 clippy --locked --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `cargo +1.99.1 test --locked` | Pass (63 tests) |
| `tools/create-data/` | `cargo run --locked -- registry --out ../../create --check` | Pass (3675 data overlays) |

| Case | Result |
|---|---|
| Rose quartz lamp light | A lamp enclosed in stone read block light 0 with `powering=false`; a redstone block beside it set `powered=true,powering=true` and the same cell read block light 15 (`f`). Screenshot `rose-quartz-lamp-powered.png`. |
| Capacity in an enchanting table | A backtank in a table with 15 bookshelves: its clues were `minecraft:protection 1`, `minecraft:protection 2`, `create:capacity 2` at costs 3/13/30. With no bookshelves the same backtank only got vanilla armour enchantments, as Capacity's `min_cost` of 15 needs the table's power. Screenshot `enchant-table-capacity.png`. |
| Potato Recovery in an enchanting table | A potato cannon in the same table offered `minecraft:power 1`, `minecraft:unbreaking 2` and `create:potato_recovery 1` at costs 7/13/30. Screenshot `enchant-table-potato-recovery.png`. |
| Damage-type tags | With full diamond armour, `create:cuckoo_surprise` 8 removed 1.407 health; with Blast Protection IV it removed 0.448, so the jar's `is_explosion` tag binds. `create:crush` 4 removed 4.0 through the same armour (`bypasses_armor`), `create:fan_fire` 4 removed 4.0 without and 0.8 with Fire Protection IV (`is_fire`). The jar's `data/minecraft/tags/damage_type` files therefore bind, and the port ships no copies. |
| Death message from a Create damage type | `/damage @s 100 create:crush` in survival killed the player: the death screen and chat said "Player07776 was processed by Crushing Wheels" (jar's `death.attack.create.crush`), and the death event's cause was `create:crush`. `/damage @s 1 create:mechanical_saw` and `create:cuckoo_surprise` were accepted; `create:nope` was refused as an unknown `minecraft:damage_type`. Screenshot `death-crush.png`. |
| Cuckoo clock blast | A turning `create:mysterious_cuckoo_clock` at 18:34 exploded at the surprise's progress 50 and killed the player standing beside it: death cause `create:cuckoo_surprise`, "Player07776 was blown up by tampered cuckoo clock". Screenshot `death-cuckoo-surprise.png`. |
| Crushed-mob drops | Ten cows killed by `/damage ... create:crush` dropped 19 leather and 30 beef, with both item entities at the exact death point `(-60.5, 120, 4.5)` (no scatter): the stilled drop motion and the two looting levels. A cow summoned into a turning crushing-wheel pair was killed by the wheels in about five seconds. |
| The tea fluid tag | A temporary `tags_updated` DEBUG line read `c:tea -> Members([create:flowing_tea, create:tea])` at `ServerDataLoad` and at the client's `ClientPacketReceived` on both main `5103c9db` and this head. The port's `replace: true` tag is the only copy it ships; the jar's `c:honey`, `c:chocolate`, `create:bottomless/allow` and fan-catalyst fluid tags bind as they are. |
| The `in_enchanting_table` warning | The same DEBUG line read `in_enchanting_table -> Members([..., create:capacity, create:potato_recovery])` at `ServerDataLoad` and `ClientPacketReceived` on main and this head. The startup warning comes from the world-gen preload's early tag snapshot, before the datapack enchantment registry entries are attached; the authoritative snapshots have both Create enchantments and the table offers them. |
| The multi-property shapes | The blocks loaded without a declaration warning. A sliding door's upper half answered the crosshair at `face: east`, `x = -47.8125` (the panel's sliding side, not the iron-door template's z-side); a fluid valve with `facing=up, axis_along_first=false` answered at `x = -43.0`, the full pole end of `FLUID_VALVE`; a wall nixie tube answered at `(-45.667, 101.895, 2.0)`, inside `NIXIE_TUBE_WALL`. |

## Client and display ports (`t3/client-display-ports`) in game on Dev `814d486`

Freeze, the station flag's sounds, the scoreboard and death-count display sources, the station's map marker (through
two saves and reloads), display item names, the link screen's scoreboard layout and `/create debuginfo`'s system
lines. One run on 2026-12-04 of Dev `dev-2026-12-02-814d486` (`hz814.sh`, `HZ_ID=client-display`), a single-player
creative world on the harness's headless Weston with the GPU renderer, the mod built from this branch and staged by
`cargo-sunrise-mod-814d486 run`. The `final2-` captures are after the rebase onto main at `0777a490`; the `r1-`
captures and their log lines were before it, and before the marker identity changed from x/z to x/y/z. The target-move
run below used the final format.

Screenshots under `/root/hz/shots/client-display/`: `final-freeze-1.png` and `final-freeze-2.png` (a cogwheel on a
creative motor, a second apart with `/tick freeze` on), `final-map-frame.png` (a filled map in an item frame and in
the hand, the station's marker on both), `r1-map-first-reload.png` and `r1-map-second-reload.png` (the marker after
one and after two save/reload cycles), `r1-link-screen.png` (the scoreboard's objective box and its Format control on
the row below), `r1-flag-first-seen-final.png`, `r1-flag-settled.png`, `flag-up.png` and `flag-down.png`.

| Case | Result |
|---|---|
| A creative motor at (0,100,0) turning a shaft and cogwheel, `/tick freeze` for a second | The cogwheel's screen area is pixel-identical between the two frozen frames (`ImageChops` bbox `None`) and changes before and after the freeze; the client logged its `tick_rate().frozen` read flipping true and false |
| `/create debuginfo` | The report's `System Information` section read `Operating System: linux`, `Architecture: x86_64`, `Threads: 14` |
| A command block with a display link to an oak sign, objective `test` with Alice 5 and Bob 12 | The sign read `Bob 12`, `Alice 5` (largest first) |
| The same link's screen | `Scoreboard` selected, the objective box showing `test`, and the `Shortened` Format control on the row below it |
| A respawn anchor with a display link to a sign, the `death_count` source | The sign read `Player58618 0`; after `/kill @p` and respawn it read `Player58618 1`, and `/scoreboard players get` on `create_auto_deaths` agreed |
| A station on straight track clicked with a filled map (map id 0), the map put in an item frame, then save/quit, reload, rename the station, save/quit, reload | The station's red marker is drawn at the track on the framed and held maps after both reloads (`r1-map-first-reload.png`, `r1-map-second-reload.png`); the second save wrote the marker again, and the reload read it back |
| A marker added at target `[30, 100, 12]`, saved and reloaded, then the station's adjacent track moved from z=12 to z=10 and the world saved and reloaded | The reload read `target: [30, 100, 12]`; the `checkStations` refresh dropped the marker, the save wrote `IntArray` with no markers (`[]`), and the next load read `{}` |
| A depot holding a gold-named "Fancy Planks", a display link to a sign with the `item_names` source (`Combine Item Names`) | The sign read `Fancy Planks`, the stack's hover name, not `Oak Planks` from its id |
| A station saved in assembly mode, then reloaded | The first client tick played `create:contraption_disassemble` at volume 1, pitch 2 once and the flag rose from rest; leaving assembly played `create:contraption_assemble` at 0.75, 1.5 as it settled |

The freeze and sound evidence came from temporary `DEBUG` lines that were removed before the commit. The map markers
also have a unit test that writes two saves in a row without touching the markers
(`the_markers_survive_a_second_save_that_does_not_touch_them`). Not run: the train controls' `set_down` capture (this
branch only corrects the module doc; the capture is `sync_movement_capture`'s existing code).

Checks on this branch, in `create/`: `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D
warnings`, `cargo +1.99.1 test` (507 glue tests) and `cargo +1.99.1 test -p create-engine` (1342 engine tests) pass;
`cargo-sunrise-mod-814d486 check`, `build` and the `.smod` check (`made for` 814d486) pass. In `create/src/engine/`,
`fmt --check` and `clippy --all-targets -- -D warnings` pass. In `tools/create-data/`, `fmt --check`, `clippy --locked
--all-targets -- -D warnings`, `test --locked` (63) and `registry --out ../../create --check` pass. In
`tools/create-fuzz/rust/`, `fmt --check`, `clippy --release --all-targets -- -D warnings` and
`CREATE_HORIZON_DIR=... test --release` (173) pass; `./run.sh fuzz check` was not run.

## Create's package entity (branch `t3/package-entity-port`, part of #294) in game on Dev `814d486`

A dropped, thrown or placed package is now Create's package entity (`create:package`, a general entity row), not an
item: `create/src/engine/src/package_entity.rs` holds its rules, `create/src/glue/packages/entity.rs` its glue.

## Copycat sounds and friction by level, clicks on moving blocks, machines keep an over-limit rest (branch `t3/copycat-contraption-port-gaps`) in game on Dev `814d486`

One run on 2026-12-04 of Dev `dev-2026-12-02-814d486`, a creative single-player world (`cc_test`) on the harness's
headless Weston with the GPU renderer, the mod built and staged by `cargo-sunrise-mod-814d486 run`
(`hz814.sh`, `HZ_ID=copycat-contraption`), `CREATE_DEBUG_LOG` on with temporary DEBUG lines (removed before the
commit).

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (500 glue tests, on the head rebased on #785) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1332 engine tests, 16 in `package_entity`) |
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass (`814d486a73` SDK) |
| `create/` | `cargo-sunrise-mod-814d486 build`, then `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `check`, `clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `fmt --check`, `check --locked`, `clippy --locked --all-targets -- -D warnings`, `test --locked`, `run --locked -- registry --out ../../create --check` | Pass (63 tests) |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release --all-targets -- -D warnings`, `test --release` | Pass (173 tests) |

Runs on 2026-12-04 in a creative world (single player, cheats on; survival where noted) on the harness's headless
Weston with the GPU renderer, the mod built and staged by `hz_build`/`hz_stage`. Some runs had temporary DEBUG logs
(the package's position, box, velocity and whether `LevelRef::entities_in` finds it), which are removed.

| Case | Result |
|---|---|
| Drop a 12×12 package (5 diamonds) | A package entity, not an item; drawn as its box; a second dropped onto it stands on it |
| `/give` of a package | Stays in the inventory (no entity from the fake item) |
| Right-click a package with an empty hand | The box goes to the hand and the entity goes |
| Hold use and release (throw) | Flies an arc (`v` 1.0 up, 1.7 forward at full strength), drags and falls as a living entity; lands in water and pops, dropping its contents |
| Use on a block | Placed at the clicked point (12×12 and 10×8) |
| Sneak-use in survival | Opened: the box goes, 3 gold ingots given |
| Punch (survival), an arrow from above, TNT two blocks off | Broken, the contents dropped |
| `/damage` `in_fire`, then `on_fire` | Set burning; then 0.15 a hit, gone after about 30 hits counting the burning's own, the contents dropped |
| Drop onto a depot | Drawn to its middle, then held by the depot (`HeldItem` the package) |
| Drop onto a chute over a chest | In the chest |
| Drop onto a floor funnel over a chest | In the chest |
| Drop onto a running belt | Drawn in, onto the belt, carried to its end, and thrown off it as a package again |
| Drop onto a seat | Seated, at 63.506 on a seat at y 63 (the seat's height and Create's 3/32) |
| Survival throw (full strength, pitch 80) from a block beside a chute into it, on the rebased head | The package used up; in the chest; chat "Player52972 has reached the goal [Nothing but net]" and the toast (`10-chute-throw-advancement.png`) |
| A package falling from section y 4 into y 3 | Before the fix, `entities_in` around it no longer found it; with a re-file on a section change, it does (the first version teleported out and back; since the review, see below) |
| The final build (no DEBUG logs): place, then right-click with an empty hand | Placed at (1.5, 63, 116.41); taken back into the hand |
| Teleported into a lava source | Before the fix nothing happened; with `lavaHurt` ported it is gone within 20 waits and its contents dropped |
| Placed on a stone block over a lava source's spot, the stone then set to lava | Stays standing on the lava (recorded in `API_GAPS.md`); with the stone set to air it falls |
| Placed in a fire block | Not set burning after 20 waits (the fire's `entityInside` doesn't reach it) |
| Placed on a magma block | Not hurt after 200 waits |
| Dropped through two cobwebs | On the floor below within 12 waits; a pig in the same kind of webs stays stuck at y 65.8 |

After the review of #783 (on the fix commit; the checks above re-run on it and pass with the counts shown). The
style's box now drives the port's own checks (in-wall, standing on and pushing packages, the blocks it is in,
placing); the section it is filed under is kept and, at the end of a tick that leaves it in another, it is set back
and teleported once; sneak-opening draws ten crumbs on the client; the state is written only when it changes. Runs
marked "probe" were on builds with temporary DEBUG logs, removed since; the others on the committed build.

| Case | Result |
|---|---|
| 12×12, 10×12, 10×8, 12×10 and a rare package placed against a two-high wall's lower block (probe) | None pops; they stand at x 25.625 (12 wide) and 25.6875 (10 wide), the style's half width off the wall |
| The same styles placed against the underside of a one-high ceiling (probe) | None pops; all come to rest on the floor under it (`21-ceiling.png`) |
| 10×8, 12×10, 10×12 placed against a two-high wall's upper block | None pops, but each hangs at y 64, on the lower block, with a gap under it (`26-wall-final.png`): the level's 1×1 box overlaps the wall by 3/16. With the blocks under that overlap removed it falls to the floor. Recorded under `entity_size` in `API_GAPS.md` |
| Two placements in the same column 1.5 s apart | Both placed; clicked at once, the second is refused while the first is still in its scan box, as Create's `useOn` scan does |
| A 10×8 placed to fall onto a 12×12 | Rests at y 63.75, the 12×12's own top (`24-stacked.png`) |
| A full throw from z 102.5 to 112.5 (across a section border) | A box search around where it landed finds it |
| Sneak-use of a package, survival (probe) | Opened; the client's DEBUG log shows ten item particles added, half a block along the look; too small and fast for the screenshot. The look is read from the rotation: `view_vector` is server-only, which a first probe showed |
| Sneak-use of a package, survival | Opened: 4 redstone given |
| An `entity_size` listener (probe) | Asked for mobs from world load; never for a package loaded, placed, dropped or thrown, on either thread, matched by the ids `spawn` returned. The listener is left out; recorded in `API_GAPS.md` as a Sunrise bug against the hook's doc |
| F3+B (probe) | No outline is drawn for a package. No other entity was in view to compare, so this isn't recorded as a gap |

Not tried since the review: a package carried across a section border by a block's centring alone (the re-file
runs at the end of every tick, whatever moved it).

After the second review (rebased on #786, then #787; the checks above re-run and pass with the counts shown). A riding package
isn't re-filed (a teleport would take it off its seat): it forgets its section and is filed again once off. Its
section is known from its spawn. Spawn eggs in a box hatch. The cases below ran on a build whose only difference from
the commit is two DEBUG lines in the spawn egg code, removed since.

| Case | Result |
|---|---|
| A package dropped onto a seat on a train's deck, the train assembled at station A and sent to B (`create_debug station ... go B`) | It rides at seat height (y ≈ 104.4) from x 177 to 222.5, across the section borders at x 176, 192 and 208, and stays with the train |
| The train disassembled at B | The package sits on the placed seat (222.5, 104.506); a box search three blocks wide finds it. With the seat removed it drops onto the deck and is still found |
| A full throw across z 112 | A box search limited to z ≥ 112 finds it |
| Sneak-open of a box holding 2 pig spawn eggs, a cow egg named "Bessie" and 3 stone (on that build, before eggs took their own data) | One pig at the block before the player (27.5, 63, 105.5); one pig egg, the named cow egg and the stone given back. The log showed the pig egg's default `minecraft:entity_data` as `{id: "minecraft:pig"}` and the cow egg's own `minecraft:custom_name` |
| A box holding a chicken egg broken by `/damage` | A chicken at the box's block, no egg dropped |
| The committed head, rebased on #787: a full throw, then sneak-open of a box with a sheep egg and 2 apples | Found past z 112; a sheep at the block before the player, the apples given back |

After the third review: an egg hatches as `EntityType.spawn(level, stack, ...)` makes it. Its kind is the stack's own
`minecraft:entity_data` `id`, else the item's default; the mob takes the stack's `minecraft:custom_name`
(`set_custom_name`) and its data without `id` and `UUID` (`merge_nbt`). Checks re-run and pass with the counts
above. In game on the build of the fix (the commit differs only by `cargo fmt`):

| Case | Result |
|---|---|
| Sneak-open of a box holding a cow egg named "Bessie", a pig egg with `{id: "minecraft:pig", NoAI: 1b}`, a sheep egg with `{id: "minecraft:sheep", Age: -24000}` and a pig egg with `{id: "minecraft:chicken"}` | A cow named Bessie, a pig with `NoAI` 1b, a baby sheep (`Age` -23968 when read), and a chicken (no second pig); all four eggs used up |

Screenshots under `shots/t3-package-entity-port/`: `01-dropped-stack.png`, `02-thrown.png`, `03-placed.png`,
`04-punched-open.png`, `05-burning.png`, `06-depot.png`, `07-seat.png`, `08-belt.png`,
`10-chute-throw-advancement.png`, `11-final-build.png`, `12-fire-block.png`, `13-lava.png`; since the review
`21-ceiling.png`, `24-stacked.png`, `26-wall-final.png` (`20-wall.png` shows four 12×12s, and the particles aren't visible in `22`).

Found in game and recorded in `API_GAPS.md`: `entity_size` is never asked for the package (a pig is), so every
package has the type's 1×1 box; the blocks' `step_on`, `fall_on` and `entity_inside` don't fire for it (a pig on the
same depot fires `step_on`), so fire blocks, magma and cobwebs leave it alone; `move_by` leaves it in its old entity
section, and a teleport to the spot it is at doesn't move it to the new one.

Not done: a chain conveyor's drop (`Out::Fell`; hanging a package on a chain isn't ported), an ejector with a package
on its plate, and a dedicated server with a second player were not tried. Fans, crushing wheels, saws, drills and
deployers were not audited for packages (Create's own entity paths there). `./run.sh fuzz check` was not run.

| `create/` | `cargo +1.99.1 test` | Pass (489 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1315 engine tests, including the six `moving_use` tests) |
| `create/` | `cargo-sunrise-mod-814d486 check`, `build`, `check target/sunrise-mod/create.smod --build 814d486…` | Pass (`made for`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |

| Case | Result |
|---|---|
| Top-half copycat steps at (2, 82, 2): ice in the overworld, white wool in the Nether, standing and walking on each | Friction read from the block entity on both sides: overworld `minecraft:ice` 0.98 (server and client), Nether `minecraft:white_wool` 0.6 (server and client); a neighbour without a material reads `create:copycat_base` 0.6. Step sounds `block.glass.place` (overworld) and `block.wool.place` (Nether) |
| Breaking the Nether copycat (creative) | Break sound read with the block entity still there: `block.wool.place` |
| Mining the overworld ice copycat in survival | 23 hit sounds `block.glass.hit`, break sound glass |
| `ItemPlace::ItemEntity` + `extract` of 1 from an item summoned with 99 cobblestone (limit 64; a summon of 128 is clamped to 1 by the game) | 99 → 98, `/data get entity` shows `count: 98` |
| An andesite funnel on a chest with room for 10 cobblestone, a 99-cobblestone item dropped in | The chest took 10; one item entity keeps `count: 89` (before: 64 kept and 25 beside) |
| A mechanical bearing turning at 16 rpm with a floor lever on its axis, right-clicked from the side | Client picked offset (0, 2, 0); server in reach; `powered` true, then false on the second click (pitch 0.6, then 0.5); the anchor's `Contraption.States` and `Rev` (4 → 5) and the saved structure changed |
| A glued column on a turning bearing: oak fence gate, oak trapdoor, oak door, each clicked | Gate and trapdoor `open=true` (trapdoor sounds); the door's two halves `open=true` (`wooden_door.open`); all in the anchor's data and the saved structure |
| A click on the structure's planks while holding wool | Nothing sent, nothing placed (`outcome=None`) |
| After review: a 13-block glued arm along +z on a bearing at 1 rpm (`creative_motor{ScrollValue:1}`), a floor lever 11 blocks out, the player 4 blocks past the lever's circle at 345° and a stone wall between them and the bearing | Clicked as the arm came round at 347.7°: `powered` false → true (and back on a second pass). Server reach with Create's swept bounds: x and z −13..14, y 1..3, `d` 39 (5 + 10 + 27 − 3 without line of sight), distance 15.4, in reach; the earlier offset-extent reach would have been 14 and refused it |
| After review: 99 ender pearls (limit 16) landing on an empty depot, with an in-place `ItemPlace::ItemEntity` take tried in `set_lent` | The extract inside the landing hook took 0 (`Err(Aborted(Ok(0)))`): the entity's stack is lent to the hook. The depot holds 16; the rest lay as 16, 16, 16, 16, 16 and 3 |
| Second review: the take of an item past its stack limit deferred from `item_after_vertical_collision` to `entity_tick_post` (`ServerLevel::land`, `take_landed`); 99 ender pearls landing on an empty depot and on an empty basin | Depot holds 16 and basin 16; on each the rest stays one entity of `count: 83`. Each later tick is deferred again and takes nothing more. 10 cobblestone landing on another depot are taken in the hook as before (no deferral) |

Logs and shots under `shots/t3/copycat-contraption-port-gaps/`: `copycat_e7_debug.log`, `contraption_click_debug.log`,
`bearing_reach_debug.log`, `depot_inplace_probe_debug.log`, `landing_after_tick_debug.log`, `nether_wool_step.png`, `moving_lever_on.png`,
`moving_gate_trapdoor_door_open.png`, `bearing_arm_top.png`.

Not tried: a sliding (train) door's double on a moving structure (unit-tested only), a dedicated server with a second
player hearing the click sound.

## Riding a chain conveyor (branch `t3/chain-conveyor-player-riding`) in game on Dev `814d486`

A use on a chain conveyor's wheel or chain with a wrench in either hand gets on
(`ChainConveyorInteractionHandler.onUse`, `ChainConveyorRidingHandler`); a sneaking use takes the chain off
(`ChainConveyorConnectionPacket`). The rules are `create_engine::chain_riding` and `create_engine::server_speed`, the
glue `create/src/glue/packages/riding.rs`. Each client picks the arm a rider hangs by in `humanoid_setup_anim`
(`PlayerSkyhookRenderer.afterSetupAnim`) and moves both arms where `setHangingPose` puts them there, poses them
with two registered arm poses (`get_arm_pose`, `arm_pose_transform`) so the items in both hands are drawn in them, and
hangs the body from the hanging arm in `living_model_posed`. A dedicated
server refuses the ride to a player who can't fly (see `API_GAPS.md`).

Two rounds on 2026-12-04 with the harness (`HZ_ID=chain-riding`, headless Weston, GPU renderer): the mod staged by
`cargo-sunrise-mod-814d486 run`, a dedicated server, two clients joined as survival players (the second with
`HZ_ID=chain-riding-2` pointed at the first instance's server). Two conveyors 8 blocks apart at y 72 joined with
`/create_debug chain`, a creative motor (16 rpm) under the first. Screenshots in
`/root/hz/shots/chain-riding/`.

Checks: in `create/`, `fmt --check`, `clippy --all-targets -D warnings`, `test` (509 glue tests, on the head rebased on `6d72305c`),
`cargo-sunrise-mod-814d486 check`, `build` and the `.smod` check (`made for` 814d486); in `create/src/engine/`,
`fmt --check`, clippy, `test` (1366 engine tests, including the `chain_riding` and `server_speed` tests); `tools/create-data`
fmt, clippy, 63 tests and `registry --check`; `tools/create-fuzz/rust` fmt, clippy and 173 tests. All pass.

Round 1, the first build, with the server's `allow-flight = true` unless the row says otherwise:

| Case | Result |
|---|---|
| Wrench in the main hand, use on the chain from the ground (`02-aim.png`) | Pass. The action bar reads "Press Left Shift to dismount" (`mount.onboard`); the player is pulled up under the chain (y 67 → 69.8) and moves along it at about 0.89 blocks a second (16 rpm / 360 × 20), then goes onto the far wheel (`04-riding.png`) |
| The same ride with `allow-flight` off (the default) | Fail: the server kicks the rider a few seconds into the ride ("kicked for floating too long", "Flying is not enabled on this server"). Create's packet zeroes `aboveGroundTickCount`; no mod API write reaches it |
| The second client watches, front view, rider still on the chain (`14-still-front.png`) | Pass for the body: the right (main) arm is raised to the chain, the body, head and legs hang below it and swing; a worn chestplate follows the pose. The wrench was drawn at the waist (fixed in round 2) |
| Side views while moving (`10-side.png`, `13-still-side.png`) | The hanging pose is drawn |
| Sneak while riding | Pass. The ride ends (the player drops to y 65) and the watcher draws them standing again (`15-dismounted.png`) |
| Switch the hotbar off the wrench while riding | Pass. The ride ends and the player drops |
| On the wheel, then the motor turned the other way (moved to the top, facing down) | Pass. The rider keeps going round the wheel the other way, then leaves along the chain on its other side (x −20.78, as the reversed connection's stats put it) |
| Frogport held, use on the chain in mid-air (`16-frogport-target.png`) | Pass. The point is chosen through the use key now (no block under the crosshair needed); the dust line and "Too far away" show from the block looked at |

Round 2, the build at this branch's head unless the row says otherwise, with `allow-flight` off (the default):

| Case | Result |
|---|---|
| Probe build: `set_on_ground(true)` on the rider every server tick, survival | Fail: the write answered Ok on all 101 ticks of the log and the server kicked the rider anyway, about five seconds in. The probe was removed |
| Probe build: singleplayer survival world (a copy of the server's) | Pass: rode the loop for over 70 seconds without a kick |
| Singleplayer survival, no probe | Pass: rode for about 40 seconds before the world was opened to LAN, then on (next row) |
| The same world opened to LAN (`/publish`), the second client joined as a survival guest, no probe | Pass: the guest rode for 65 seconds and the owner about four minutes in all, neither kicked |
| Dedicated server, survival rider (`r3-refused-bar.png`) | Pass: the ride is refused on the client before it pulls the rider up: the action bar reads "Chain riding needs flight on a dedicated server", the player stays at y 67, takes no damage (no `hurt` event) and isn't kicked over 30 seconds. An earlier build that refused only on the server let the rider rise to y 70 before the answer came, and the drop hurt 2 to 5 |
| Dedicated server, creative rider (build before the client-side refusal) | Pass: rode for 70 seconds without a kick; the watcher draws them hanging with the wrench raised (`r2-dedz-1.png`) |
| Watcher on the LAN guest's client, the owner riding with the wrench in the main hand (`r2-cz-3.png`), then in the off hand (`r2-offz-2.png`) (build before the client-side refusal) | Pass: the hanging pose is drawn, so `humanoid_setup_anim` fires for remote players. The wrench is in the raised hand and nothing is drawn at the waist |
| Dedicated server, creative rider with the wrench in the main hand and a frogport in the off hand, watched, on the build before the other arm's pose (`r3-twohand-3zz.png`) | Fail for the frogport: the wrench is in the raised hand, but the frogport is drawn between the legs, where vanilla's pose puts the off hand, not in the swung arm |
| The same with the other arm's pose (`r4-farz-4.png` from the front, `r4-farz-1.png` from the side, the watcher on a block at the rider's height) | Pass: the frogport is in the swung arm's hand. A DEBUG log (removed) showed, per frame, `get_arm_pose` for both hands, then `arm_pose_transform` with the same player, then `humanoid_setup_anim` with the arms at their bind positions (±5, 2) |
| The same ride in third person on the rider's own client (`r3-f5.png`) | The local rider is drawn hanging below the chain, seen from beneath |
| Sneaking use with a wrench on the chain, survival, after a ride and a sneak dismount (build before the client-side refusal) | Pass: the chain comes off, on the server (`Chains: [I; 0]`) and on the client (`r2-unhooked.png`), and 3 iron chains come back, `getChainCost` of an 8-block chain |
| The same with the break effect, watched (`r4-break-1.png` before, `r4-break-2.png` 0.3 s after) | Pass: the chain is gone and chain block particles fall along where both strands hung (`spawnDestroyParticles`) |
| The same in creative | Pass: the chain comes off and no chains are given |

## A removal and a collision keyed by level (branch `cs-dimension-keyed-lookups`) in game on Dev `814d486`

The deployer's removal record and the crushing wheel's controller lookup are now the record of the level the
`pre_remove_side_effects` call and the `CollisionQuery` name (`create/src/glue/processing/mod.rs`,
`create/src/glue/processing/crusher.rs`), keyed through `LevelRandomHost::dimension` and `CollisionQuery::dimension`.

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486`, a new creative world (single player, cheats on) on the
harness's headless Weston with the GPU renderer, the mod built and staged by `cargo-sunrise-mod-814d486 run`:

| Check | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (456 glue tests, including `a_removal_reads_the_record_of_its_own_level`, `a_controller_holds_the_entity_of_its_own_level`, `a_level_key_names_the_index_of_its_level`, `a_level_is_found_by_name_without_opening_a_second_copy`, `a_level_named_inside_a_write_is_found_only_once_opened`) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1272 engine tests) |
| `create/` | `cargo-sunrise-mod-814d486 check` | Pass (`814d486a73` SDK) |

A stone platform at y 99 in the overworld and in the Nether, the two levels' blocks at the same coordinates. Each
deployer was filled by right-clicking its front face (facing up), then broken at the same place; each crushing wheel
pair (two wheels at x 44, y 100, z 44 and 46, `axis=x`, a creative motor on the outer face of each, the controller
between) was fed a summoned item stack.

| Case | Result |
|---|---|
| Deployer at (40, 100, 40) in the overworld, holding a diamond, broken | Its own diamond dropped: `drops {"minecraft:diamond":1}`, on the ground at (40.98, 100, 41.05) |
| Deployer at (40, 100, 40) in the Nether, holding two emeralds, broken | Its own two emeralds dropped: `drops {"minecraft:emerald":2}`, on the ground at (39.61, 100, 40.92); the overworld's diamond was not touched |
| Crusher at (44, 100, 44)-(44, 100, 46) in the Nether, controller at (44, 100, 45) `valid=true`, fed 2 cobblestone | 2 gravel out at (42.00, 100, 45.5) in the Nether; its own item |
| The same crusher in the overworld, `valid=true`, fed 3 cobblestone | 3 gravel out at (42.43, 100, 45.5) in the overworld; the Nether's 2 gravel stayed in the Nether |
| Back in the Nether after the overworld crush and the overworld deployer's break | Still 2 emeralds and 2 gravel, at the same coordinates, all in the Nether |

Screenshots under `shots/cs-dimension-keyed-lookups/`: `overworld-deployer-held.png` and `nether-deployer-held.png`
(each deployer holding its item), `overworld-deployer-drop.png` and `nether-deployer-drop.png` (the drops on the
ground), `overworld-crusher-items.png` and `nether-crusher-items.png` (each crusher with its own results),
`nether-keeps-its-own-items.png` and `nether-after-overworld-deployer.png` (the Nether's items after the overworld's
crusher and deployer ran).

Not done: a removal with side effects skipped (`UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`, which lets a record from one
level survive into another level's call) was not staged; both removals in this run were their own level's.

## `/create debuginfo` reports the build commit (#773, branch `cs-integrator-debuginfo-commit`)

Commit `6753dd5a` (the patch applied unchanged), on Dev `814d486` (`dev-2026-12-02-814d486`), 2026-12-04, headless Xvfb with software Vulkan, driven by the control socket. The mod was built and staged by `cargo sunrise-mod run` with Create 6.0.10's jar by its pinned sha512. The report was read from the game's clipboard (`sunrise-ctl status`, `debug.clipboard`), and the chat showed "Collecting debug information..." and "Debug information has been copied to your clipboard." each time.

| Case | Build | Create section of the report |
|---|---|---|
| Single player, creative with cheats | `CREATE_GIT_COMMIT=6753dd5a08c63d2da91c648dfd301a91b9feef3a` (`git rev-parse HEAD`) | `Client Info` and `Server Info` both read `Mod Version: 6.0.11-0.1.0`, `Mod Git Commit: 6753dd5a08c63d2da91c648dfd301a91b9feef3a`, `Minecraft Version: 26.3`: the line sits between the first and the last |
| Single player, variable unset | the same source, rebuilt | both blocks read `Mod Git Commit: unknown`. Cargo recompiled `create` on each change of the variable (`Compiling create` in the build log), and `libcreate.so` holds the sha only in the first build |
| Dedicated server as a survival player | server engine's `create` built with the variable set, client's with it unset | `Client Info`: `Mod Git Commit: unknown`; `Server Info`: `Mod Git Commit: 6753dd5a08c63d2da91c648dfd301a91b9feef3a`. The server block lists only GeckoLib as another mod, as in the `cs-port-debuginfo` run |

Checks on this branch, `create/` (Rust 1.99.1): `cargo sunrise-mod check`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` (489 glue tests) pass; `cargo test -p create-engine` passes (1309 engine tests). Only `create/src/glue/debug_info.rs` changed in code, so the other rows of the Checks table were not run.

Not run: the release workflow, which `cargo sunrise-mod release` writes and which sets nothing.

## Checks

In a fresh clone run `cargo sunrise-mod check` first: it fetches the SDK into `create/.sunrise/`, and the other
`create/` commands fail without it (`no matching package named sunrise-mod-api`).

| Where | Command | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/` | `cargo +1.99.1 check` and `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test` | Pass (451 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1275 engine tests) |

| `create/` | `cargo +1.99.1 test` | Pass (460 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1277 engine tests) |

| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1267 engine tests) |

| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1272 engine tests) |

| `create/` | `cargo +1.99.1 test` | Pass (474 glue tests) |
| `create/` | `cargo +1.99.1 test -p create-engine` | Pass (1287 engine tests) |
| `create/` | `cargo sunrise-mod check` | Pass (`814d486a73` SDK) |
| `create/` | `cargo sunrise-mod build` | Pass (native library and `.smod` package) |
| `create/` | `cargo sunrise-mod check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass (`made for`) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check` | Pass |
| `create/src/engine/` | `cargo +1.99.1 check` and `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `cargo +1.99.1 fmt --check` | Pass |
| `tools/create-data/` | `cargo +1.99.1 check --locked` and `cargo +1.99.1 clippy --locked --all-targets -- -D warnings` | Pass |
| `tools/create-data/` | `cargo +1.99.1 test --locked` | Pass (60 tests) |
| `tools/create-data/` | `cargo run --locked -- registry --out ../../create --check` | Pass |
| `tools/create-fuzz/rust/` | `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --release --all-targets -- -D warnings` | Pass |
| `tools/create-fuzz/rust/` | `cargo +1.99.1 test --release` with `CREATE_HORIZON_DIR` set to the checkout | Pass (173 tests) |
| `tools/create-fuzz/` | `./run.sh fuzz check cases/*.json` against a running server | Not run on `814d486` |

## Contact effects of collider boxes (Part of #294, branch `t3/collider-box-contact-effects`)

`ContraptionCollider.collideEntities`' own tick code at b62e837 (`:202-273`, `bounceEntity` `:486-501`), ported to
`create_engine::contact` with `ContinuousOBBCollider.collideMany`. The glue runs it after a server level's tick for
the bodies other than players, and after each client tick for the bodies the client sees but other players (its own
player once). The SDK's collider still resolves solidity, so the pass's `setPos` push out of the boxes is not ported;
the climb's `+0.1` is a `move_by`. A body's own move, noted in `entity_move` before the collider stops it, is the
motion it hit with. Clients learn each structure's boxes, its bouncy, slippery and climbable blocks and its turn from
synced attachments on its carrier, and find the carriers through a synced list on the level: a client's
`visit_entities_in` does not visit the general-entity stand-ins (an armor stand summoned at a stand-in was visited, the
stand-in was not). Which bodies it touches is `canCollideWith` (`contact::can_collide`): not those without physics,
hanging entities, seats, projectiles, riders, the carrier's own vehicles or bodies pistons don't push normally (other
structures' stand-ins read `IgnoreEntity`), and minecarts only when the structure isn't a cart's. A client tells
projectiles by `#minecraft:impact_projectiles` and the vanilla projectiles outside it, since `projectile()` narrows
only on the server. Where Create sets a hard collision's vertical speed to the structure's (`:258-260`), the port sets
0: the SDK's collider already carries the body with its boxes. Create's time-of-impact vertical speed (`:238-245`) is
left out because the SDK's collider stops the body's move at the boxes. The server marks the bodies on a structure's
surface or bounced by it, and those whose next move does so (the structure's next pose), and `living_fall` counts no fall for
them: Create's game never lands a body on a structure, and its pass zeroes `fallDistance` on each tick of contact.

Runs on 2026-12-04 of Dev `dev-2026-12-02-814d486` through `/root/hz/hz814.sh` with `HZ_ID=collider-contact`
(headless Weston on the GPU, 1280x720). The server was dedicated (`hz_server_start`) and a survival client joined it
(`hz_join`). The rigs were rope pulleys at 16 rpm (0.03125 b/t down) and mechanical bearings with a horizontal axis,
built from the server console. Temporary DEBUG lines (`CREATE_DEBUG_LOG`) logged each contact; they were removed
before the commit. The logs and screenshots are in `/root/hz/shots/t3/collider-box-contact-effects/`. A run on the
first commit repeated the slime drop and the ladder; a later build with the `canCollideWith` filter ran the rising
platform, the rejoin and the cart. The review build (vertical speed 0, `living_fall`, kinds by key) ran the rows marked
"review build" and repeated the slime drop, the cart and the rise with no DEBUG lines.

| Case | Result |
|---|---|
| Slime bounce: a 5x5 slime platform on a descending pulley; the player dropped from 6 blocks above it | It bounces. The player meets the platform at -0.84 b/t and leaves at +0.46 (`bounceEntity`: the motion against the contact point's, -0.81, mirrored with factor 0.8). The next read, after the tick's gravity, is +0.37. A second bounce goes -0.55 to +0.28, then the player settles. Health stays 20. On the first commit's build it met the platform at -0.84 b/t and read +0.359 on the next tick (`slime-bounce-final.png`). |
| Slime bounce on the server: a pig dropped onto the same kind of platform | It bounces on the server: -1.30 b/t in, +0.73 out, then -0.69 in, +0.36 out (`contact-run4.log`) |
| Ladder climb: a pulley carrying a stone column with ladders facing south over a 3x3 stone platform, the player facing the ladder holding forward | At 1 rpm the player rises 0.8 blocks every 0.3 s (0.1 b/t, Create's lift) to the top of the column at y 206 (`ladder-climb.png`). At 16 rpm the rise is 0.55 every 0.3 s, which is 0.069 b/t in the world, 0.1 relative to the sinking column (`ladder-descending.png`). Standing in the ladder's cell without pressing forward, the player only rode down with the column; the log shows the lift computed on 255 of 264 ticks without lifting the player. |
| Slide: a packed ice plate and a stone plate (3x7) on mechanical bearings facing east at 1 rpm; the player on the side going down | On ice the player slides 1.15 blocks downhill in 2.6 s. The log shows `on_ground: false` and the velocity pushed along the slope (about 0.12 b/t) on every contact. On stone the player moves 0.22, with `on_ground: true` and no slide (`ice-slide-off.png`, `stone-stays.png`). On the rising side both players drift toward the axis, and only the ice one is slid (`ice-slide.png`). |
| Riding down: a stone platform on a pulley at 64 rpm (0.125 b/t) | Over 27 blocks down, health 20, `on_ground` true and vertical speed pinned to -0.125. It stays 20 after the pulley stops (`ride-down-no-damage.png`). On the review build, with the player's height above the carrier logged each tick, it held -0.62 on 176 of 191 descending ticks; the rest were the start and the stop (`r2-cl.log`). |
| Riding up (first commit, vertical speed pinned to the structure's): the same platform reversed (-64 rpm) from y 192 to 200, the player standing on it | Twenty rises with no tick where the player rose more than 0.2 blocks past the platform (`rA.log` to `rD.log`), but while the server also wrote a DEBUG line per entity per tick, 5 of 6 rises with the pass showed one-tick hops of 0.25 to 0.38 blocks (`noground2-run.log`, `rejoin-run.log`), and 3 rises without writes had none. The review found the cause: the pinned speed carried the body on top of the SDK's carry. |
| Riding up, review build (vertical speed 0) | Three rises with the player's height above the carrier logged each tick: -0.49 on 169 of 178 rising ticks, the other 9 the first ticks of each rise, which the no-writes baseline shares (`r2-cl.log`). Two more rises without DEBUG lines, sampled through the socket: no hop past the start and the stop, `on_ground` true on 72 and 73 samples, health 20 (`ride-up-final.png`). |
| Rejoin: the client quit and joined again while a slime platform kept descending, without restarting the server | The next drop bounces: -0.905 b/t in, +0.531 out, health 20 (`slime-after-rejoin.png`) |
| Cart: a minecart contraption assembled on vanilla rail with a cart assembler, a slime block on top, and a second minecart 3 blocks away | Both sides read the structure as a cart's (`mounted=true` in `cart-srv.log` and `cart-cl.log`), and the server leaves the other minecart alone. A drop onto the slime bounces: -0.844 b/t in, +0.506 out, health 20 (`cart-slime.png`). |
| Review build: a pig dropped 20 blocks onto a stone platform descending at 16 rpm, beside the pulley | It lands and rides down with health 10 of 10. The log shows a contact the tick before landing (fall distance reset; 0.754 at the landing) and `living_fall` 0.754 -> 0 (`r2-srv.log`). A first try dropped the pig on the rope pulley block itself, a world block, and it died as it would in Create. |
| Review build: a pig dropped 22 blocks onto the slime platform descending at 4 rpm | Five bounces, then it settles with health 10. `living_fall` read 33.08 at the settling landing and counted 0: Create's bounce skips the fall reset (`continue` before `fallDistance = 0`), so the distance adds up over the bounces, and the settling landing is the first the game counts; Create's game never lands a body on a structure. That explains the 4 health the first commit's pig lost. |
| Review build: the player dropped onto the moving slime platform; the cart drop again | -0.966 -> +0.567 b/t, health 20 (`slime-final2.png`); the cart -0.844 -> +0.506, health 20 (`cart-final2.png`) |
| Second review build: only surface and bounce contacts spare a fall (`contact::spares_fall`; Create zeroes `fallDistance` only inside `if (surfaceCollision)`, `:294-296`). A fresh 5x5 stone platform on a pulley at 4 rpm; a pig summoned flush beside its side (0.002 gap) 11 blocks above stone ground, and a pig dropped 20 blocks onto its top | The side pig falls past the moving platform and lands on the world's stone with 2 of 10 health; the top pig lands and rides down with 10 of 10 (`side-fall.png`). In the earlier side runs on the old rig both pigs died on landing, from 12 blocks. |
| Falling onto a moving stone platform from 6.3 blocks | The player takes 3 damage. Create does too: `ClientMotionPacket.handle` calls `causeFallDamage(sender.fallDistance)` when the client reports it on the ground. |

Not run: beds (bounce 0.528), sneaking to stop a bounce (unit tested), an item slowed on a platform, a moving cart, a
train carriage, single player, and the slime sound, which the control socket can't hear.

One difference from Create remains:
- **Step sounds.** These come from Create's mixin into `Entity.move` (sunrise#1909, still in API_GAPS.md). Sprint
  particles are ported since (see "Sprint particles on moving structures, tags in tests").

## Rendering declarations: metal ladder face rules, weathered window sheets, CT schema findings (Part of #294, branch `t3/rendering-declarations-and-draws-port`)

In game on Dev `814d486` (`hz814.sh`, `HZ_ID=rendering-decl`; the boards' rows before the ghost fix on a build with the temporary DEBUG line, GPU Weston, single-player creative then spectator), shots in
`/root/hz/shots/t3/rendering-declarations-and-draws-port/`. Connected-texture rule edits were tried on the staged copy only and reloaded with F3+T.

| Check | Result |
|---|---|
| Metal ladders: a stack of three brass ladders, an oak ladder under a copper one, a lone andesite one, on stone bricks | Only the top ladder of a stack draws its hoops (`MetalLadderBlock.skipRendering` UP below a `LadderBlock`); the copper ladder over the oak one keeps them (`ladders_front.png`, `ladders_side.png`) |
| A brass ladder `/setblock` with air behind it beside one with glass behind it | Beside air its rails' sides are skipped; beside glass they are drawn (`ladder_glass_vs_air.png`, `ladder_air_behind_east.png`), so the rule's `facts.is_air` is read |
| Panes in rows and columns (horizontal framed glass, industrial iron window), both sides; the rule without and with `orient: texture` | Both join along the row from every side and draw the same (`panes_grid.png`, `before_grid.png`, `after_grid.png`); a different table on the same rule changed the drawing (`reload_check_table.png`), so the reload applied. The panes keep the default orientation |
| A wall of 28 weathered iron windows, four lone ones, and a row of three weathered panes with the generated rules | Each position draws one of the four sheets, joined across sheets (`weathered_compare.png`, `weathered_weight_probe.png`) |
| Display link on a target block, bound to a nixie tube (`create_debug display_link`), `tick freeze`, rebind, `tick step 1` and `3` | The bulb glows additively one tick after the pulse and is gone four ticks later (`bulb_compare.png`) |
| Clockwork bearing on a creative motor, two planks and a stone glued, day time 9000, 12000, 13500 | The top turns with the hour hand: 45° between 12000 and 13500, flush with the planks (`clockwork_compare.png`, `clockwork_top_compare.png`) |
| Brass tunnels on real belts (belt connector): a pair of T tunnels across each axis, the T/cross rule with `orient` `default`, `axis` and `texture` | Only `texture` joins both pairs (`tunnel_orient_default.png`, `tunnel_orient_axis.png`, `tunnel_orient_texture.png`) |
| The generated `brass_tunnel_0` rule with the glue's groups: both T pairs after a world reload; one tunnel of a pair broken; the depots beside the belts removed | Each pair draws one joined top (`tunnel_groups_after_load.png`); the lone T keeps the lone tile with its distribution mark, as Create's (`tunnel_lone_after_break.png`); the straight tunnels, a connected pair and a lone one, keep the plain top (`tunnel_straight.png`): the pair doesn't join, the remaining gap |
| A table's `tiles` given `-1`, `null`, `"original"` and `4` (2 x 2 sheet) | Refused: not a `u16`, or outside the sheet (`ct_schema_probe_log.txt`); no tile keeps the face's own sprite |
| A 3 x 2 display board (32 rpm, a link's `Label`), a glow-inked line and a plain one, `tick freeze`, the same camera before and after; the brightest glyph pixel of each line | Before: opaque, (211, 198, 186) (`board_before_plain.png`, `board_before_glow.png`); after: the glowing line (206, 194, 182), the plain one (186, 175, 165) (`board_after_two_lines.png`), .975 and .85 of the cream over the board. A temporary DEBUG line (removed) logged `0xf8d3c6ba` full bright and `0xd8d3c6ba` at light `0xf0`. The text reads the right way round |
| A 1 x 1 board with text on a mechanical bearing (a kept, spun turn) | The text turns with the board, on its face, in four frames (`bearing_board_turn_strip.png`); the DEBUG line logged it from the world pass at the bearing's anchor with `0xd8d3c6ba` |
| A 1 x 1 board with text on a mechanical piston | The text glides with the board (`piston_board_glide_strip.png`, shots only: the sampled DEBUG line never fell in the two-second glide), and stands on the board where the piston put it down |
| The bearing under the turning board broken (`setblock … air`) | First build: the text kept turning in the air beside the board put down. Fixed (a structure's boards are drawn only while its anchor's block entity holds it): only the standing board's text is left (`bearing_fix_compare.png`) |
| Time 18000, eye level, a plain board (GLID) and a glow-inked one (SPIN) | The plain line dims from (186, 175, 165) by day to (145, 137, 152) (`board_day_plain.png`, `board_night_plain.png`); the glowing one stays (206, 194, 182) (`board_night_now.png`) |
| CT rule loader errors for unknown keys and values (`ct_schema_probe_log.txt`) | Rule fields `method` (only `table`), `blocks`, `tag`, `sprites`, `faces`, `connect`, `connect_group`, `orient` (`default`, `axis`, `texture`), `sheet`, `table`, `weight` (i32); `connect` is `block`, `state` or objects of `tag`, `same`, `height` (`same`, `higher`, `lower`, `above`, `side`, `of`); tables `tests`, `cover`, `grid`, `tiles` |

Checks after the review's tunnel round: `tools/create-data/` fmt, clippy, test (61) and `registry --check`; `create/` `cargo sunrise-mod check`, fmt, clippy and test (489); `cargo test -p create-engine` (1310); `create/src/engine/` fmt and clippy; the mod built and staged with `cargo sunrise-mod run` (814d486). All pass.

Checks after the boards' alpha and the ghost fix, rebased on `996d68c5`: `create/` `cargo sunrise-mod check`, `build` and `check target/sunrise-mod/create.smod --build 814d486…` (`made for`), fmt, clippy and test (490); `cargo test -p create-engine` (1310); `create/src/engine/` fmt and clippy; `tools/create-data/` fmt, clippy, test (61) and `registry --check`. All pass.

Not checked for the boards' alpha: an elevator's or a clockwork bearing's board (their poses are the glide's and the turn's), a board on a cart or a train (drawn by the recording the cart replays, opaque as before), a row mixing a T tunnel with a straight one, and the frame time with a large board.

## Quill follow-ups: one too-large text, a silent convert, no stale glue (#774, #775 notes, branch `cs-integrator-quill-followups`)

Stacked on `cs-integrator-client-quill-glue`. The debug command's and the table's too-large lines are now built from the same key/English parts as the chat lines (`too_large_parts`); a convert while the quill isn't held says nothing, as `handleInstantSchematic` returns without a word (the failed bar stays for a failed export); the client forgets the glue it was told when the main hand holds neither glue nor quill and on a change of level.

| Case | Result |
|---|---|
| Unit test: the plain lines equal the English text and size the chat lines carry, with the same keys | Pass. |
| A convert packet with no quill held, in game | Not run: the client only sends it after its own quill save. |
| Stale glue after putting the quill away or changing level, in game | Not run. |

## A client's quill save crops the glue it sees to the area (#772, branch `cs-integrator-client-quill-glue`)

In game on Dev `814d486`: the host world opened to LAN, a second client as a creative non-host guest. A row of planks (x 128 to 135, y 157, z 72 to 74) with three glue boxes made by `create_debug glue`: A (128..129, z 72), B (130..132, z 74) and C (134..135, z 72). The guest held the quill, selected (128,157,72) to (131,158,74) and saved locally as `cg8.nbt`; the file was read back.

| Case | Result |
|---|---|
| Glue inside the selection | A is in the file whole (blocks x 128 to 129). |
| Glue partly inside | B is in the file cropped to blocks x 130 to 131 (its box was blocks 130 to 132). |
| Glue outside | C is not in the file. |
| Saves with no glue at all | Not a fault: those saves (`t1`, `t2`, `t9`, `t10`) held 0 blocks too. The corners were clicked on the top face of the planks, which selected the air above them. Saves with the corners clicked on the planks' sides (`cg8`, `t3`, `t5` to `t8`, `u1` to `u3`) held 12 blocks and the glue, wherever the guest stood when saving. |
| Glue outlines with super glue in hand (32 and 16 blocks) | Not run: a screenshot of the second client does not update. |
| Loading the file at the table or printing it | Not run; the file's entities were read back instead. |

## A printed glue box is cropped to the print (#771 follow-up, branch `cs-integrator-print-glue`)

Ola's review: a file's glue box (`From`, `To`, `pos`) was trusted, so a hand-edited upload could hold one area covering the whole dimension, and a huge `pos` overflowed the block-number cast. `load` now crops each glue entity to the blocks the print covers (the template's corners, turned and mirrored, at the anchor) in `f64`, before any cast, and replaces it by a canonical `id`/`From`/`To` entity; one with nothing left (or one block) is dropped before it costs a `Damage` use or reaches the checklist. A print whose area is already in the dimension does not add it again. A saved flight now holds only that canonical form.

| Case | Result |
|---|---|
| Engine test: `To` 1e12, `pos` very negative, huge, `MIN`, NaN, an edge-only box, an honest turned box | Cropped to the print, or dropped, no panic; the honest box is unchanged by its crop. |
| In game: the three honest boxes printed again by a cannon (guest upload) | Same three boxes as before (2 blocks each), no turn. |
| In game: the uploaded file hand-edited so every glue entity's `To` is 1e12 | The print landed two glue boxes, both inside the print (x 154..158, y 157..159, z 72..75: the whole print, and its upper layer), none beyond it. The third entity, now identical to one already placed, was not added again. |
| Instant print | Not run: it needs Alt, which the control tool cannot press, and `create_debug schematic save ... instant` only saves a file. A flight across save and reload also not run. |

## A printed schematic places its super glue (#771, branch `cs-integrator-print-glue`)

In game on Dev `814d486`: the host world opened to LAN, a second client as a non-op creative guest. A 4 by 2 by 3 area (planks, one stone, one cobblestone, one bricks) with three glue boxes (two blocks long, and one standing two high), converted and uploaded by the guest with "Convert and upload". Each print was a schematicannon with a chest of planks, stone, bricks and cobblestone, one super glue, and gunpowder, then the printed area saved with `create_debug schematic save` and read back (blocks, and glue boxes with the blocks each covers).

| Case | Result |
|---|---|
| The guest's upload | The file holds all three glue entries, cropped to the area. |
| Print, no turn | The 24 blocks and all three glue boxes landed; the box over the stone covers the stone, the one over the bricks covers the bricks. The glue item read `damage: 3`: one point per box. |
| Turned 90, 180, 270 degrees clockwise, mirrored front-back, mirrored left-right | Each landed with all three boxes, and in each the first box covers the stone and the second covers the bricks, in the turned or mirrored positions of those blocks. |
| Cannon with no glue | Placed the 24 blocks, then paused on "missingBlock" naming `create:super_glue`, and stayed paused. |
| Same, with skip-missing on | Placed the blocks and finished; no glue box was placed. |
| A creative crate beside the cannon | Placed the blocks and all three glue boxes. |
| Instant print as an ordinary creative player, and as an op | Not run: the instant print is the schematic's Print tool, chosen with Alt and the scroll wheel, which `sunrise-ctl` cannot press. |
| The material checklist (book) listing the glue | Not run in game; covered by the engine test. |
| A cannon flight in the air across a save and reload | Not run. |
| Another entity, such as an armor stand, printing as before | Not run. |

## A broken basin and deployer drop their items as Create does (#737, branch `cs-integrator-removal-drops`)

In game on Dev `814d486`, with the game's tick frozen and stepped one at a time. Items were read back one tick after the block was broken with `setblock ... destroy`, as offsets from the block.

| Case | Result |
|---|---|
| Basin with a spout buffer (`Overflow`: 5 cobblestone, 4 dirt), broken 10 times | Read two ticks after the break (one tick stepped, then the read): every stack lay within a quarter block of the middle in each axis plus that much flight, low, with a small random hop (x 0.23 to 0.90, y 0.40 to 0.90, z 0.21 to 0.83 from the block's corner). No stack at the exact middle. |
| Deployer holding 8 dirt, broken 8 times | The stack was thrown from 0.48 above the block's floor (0.3 below the fake player's eyes), in a different horizontal direction each time (x 0.07 to 1.0, z -0.94 to 0.10 from the block after the tick stepped). |
| Deployer's second stack (16 cobblestone in slot 0) | Thrown together with the first in the one run it was set up. |
| Pickup delay | A basin's popped stack was picked up by the player standing there after exactly 10 ticks, as `Block.popResource` gives, and read `PickupDelay` 10. A deployer's thrown stacks read 40 less the ticks since the break (38 two reads in), as `Player.drop` gives: `entity_join_level` gives each recorded throw `set_pickup_delay(40)` (the removal effects' spawns do reach it, and `item_entity` gives a handle during the join). Before this, they read 10. A pickup of a thrown stack was not timed: it flies out of reach. |
| Pops measured after two ticks with the buffer set earlier | Some stacks sat at the block's middle: that run let the basin tick with the data first, so it is not a measure of the pop. |

## A quill upload over the size limit says why, as Create does (#770, branch `cs-integrator-quill-too-large`)

In game on Dev `814d486`: the host world opened to LAN, a second client as a survival non-host guest. A 3 by 2 by 3 area with a chest holding 14 stacks, each with 30,000 random characters in `custom_data` (so that the server's file does not compress under the limit, and the guest's own copy holds no chest items), converted with "Convert and upload".

| Case | Result |
|---|---|
| Over-size upload | Chat showed "Your schematic exceeds limitations specified by the server. (315 KB)." and "The maximum allowed schematic file size is: 256 KB". The action bar stayed empty (no red `instant_failed`). No file was written and the guest kept the quill. |
| Same area with a chest of 10 identical stacks (the file compresses to under 1 KB) | Uploaded; the quill became `create:schematic` (`big1.nbt`). |
| A failure that is not a size one (no quill in hand) still shows the red `instant_failed` | Not run: the convert dialog only opens with the quill held. |
| The client's own local over-size refusal | Not run. |

## Stress derails need a real coupling stress (#750 follow-up, branch `cs-integrator-derail-kinds`)

In game on Dev `814d486`: a track of 21 blocks, the tightest curve the game accepts (radius 8, from (620,500) to (628,508)), an S-bend (4 across, 10 along), a slope (3 up over 12), and two stations (`shots/derail-kinds/`). The train is three two-bogey carriages. The coupling stress was logged from a temporary line in `Train::travel`, not committed.

| Case | Result |
|---|---|
| Station A to station B through the curve, the S-bend and the slope at top speed | Arrived on the slope at B. The largest coupling stress was 0.31 (0.34 for a second train over the same track). No stress derail. |
| Return trip B to A, and two or more laps | Not run, and not this change: after arriving at B, `create_debug station ... go A` returned true and the train stayed (`derailed`, `nav` and `speed` unchanged, `station` still B). Origin/main `afbfd276` on the same rig does exactly the same, so the debug command's second leg does not start with or without this branch. |
| Portal crossing both ways at top speed | A round trip through the nether link ended with the train back at its station; I did not see it in transit. The engine test for the portal run passes. |
| Two trains crash (the second runs into the first standing at B) | Both derailed and crashed. |
| Save, quit, reload (twice) | Both trains read back derailed and crashed, with no station reported while crashed. |
| Wrench on a crashed train, and on a moving train | Not run: the control tool's crosshair never lands on a carriage (`looking-at` reports no entity), so a wrench click cannot be sent. The change is that a derailed train is no longer refused for the speed its crash left (0.5); a moving train that is not derailed is still refused, as before. |
| Stress derail with three carriages across a junction | Not run (covered by the engine test). |

## A handler insert takes the tunnel's slot at the outermost commit (#741 follow-up, branch `cs-integrator-tunnel-commit`)

In game on Dev `814d486`: two parallel belts under a connected brass tunnel pair, a hopper (or a chute fed by a hopper) above one tunnel.

| Case | Result |
|---|---|
| Hopper with 8 cobblestone over the pair | All 8 came out, 4 on each belt. |
| Hopper into a chute over the tunnel | All 8 delivered; the chute no longer stays Busy (7 and 1 on the two belts: single items go to the first target). |
| Belt carries 4 cobblestone through the tunnel, hopper above empty | All 4 pass. |
| Same, hopper holding 8 stone | All 4 cobblestone pass and the 8 stone come out too. |
| Same, hopper holding 8 cobblestone | All 12 come out. |
| Quit with one item held in the tunnel, reload | The held item went out after the reload: all 8 present, 4 per belt. |
| Belt-end funnel or arm into the tunnel | Not run: a funnel beside a tunnel over a belt is a belt funnel, and no arm was set up. |

## An uploaded schematic keeps the area's full data (#757, branch `cs-integrator-quill-upload`)

In game on Dev `814d486`: host client plus a second client as a survival non-host guest; a 3 by 2 by 3 area holding planks, a chest with 5 diamonds and more planks, converted with "Convert and upload".

| Case | Result |
|---|---|
| Guest converts and uploads | The quill became `create:schematic` (`File: up757.nbt`, `Owner: Guest`, `Bounds: [3,2,3]`). The server's `uploaded/Guest/up757.nbt` holds the chest's diamond; the guest's own local file (the one the quill saves) does not. |
| Printing that guest's upload still filters | Not run in game (covered by the engine tests). |
| Super glue cropped to the area | Not run in game at the time. Run since for a client's own save under #772: see the section on a quill save cropping the glue it sees. |
| An over-size upload's two chat lines | Not run. |

## A hopper over a distributing brass tunnel pair hands its item out (#741, branch `cs-integrator-tunnel-insert`)

In game on Dev `814d486`: two parallel belts under a pair of connected brass tunnels (`ConnectedRight`, two targets), a hopper above one tunnel holding 8 cobblestone.

| Case | Result |
|---|---|
| Hopper over the pair | The hopper emptied and all 8 cobblestone came out onto the two belts, 4 each, through the tunnels' distribution (`shots/tunnel-insert/tunnel_pair.png`). The same insert before the fix left the stack in the tunnel's slot. |

## A filling hose drops the block it replaces (row T, branch `t3/fluid-filler-drop-resources`)

Checks in `create/` at `05d6ba2f` with Rust 1.99.1:

| Command | Result |
|---|---|
| `cargo +1.99.1 fmt --check` | Pass |
| `cargo +1.99.1 clippy --all-targets -- -D warnings` | Pass |
| `cargo +1.99.1 test` | Pass (455 glue tests) |
| `cargo +1.99.1 test -p create-engine` | Pass (1278 engine tests) |
| `cargo-sunrise-mod-814d486 check` | Pass (`814d486a73` SDK) |

In game on Dev `814d486` (headless Weston, Intel BMG via `/dev/dri/renderD128`, single-player creative, driven by the control socket through `/root/hz/hz814.sh` with `HZ_ID=fluid-filler`). One rig: a hose pulley at (103, 113, 100) facing south, its hose down to (103, 111, 100); its pipe side east to a mechanical pump at (104, 113, 100) facing west and a creative fluid tank at (105, 113, 100) holding water; the pump turned at 200 rpm by a creative motor (`data merge block 102 114 100 {ScrollValue:200}`), the hose pulley at 16 rpm by another motor; the floor is stone at y 110. The hose's end is a whole block above the floor, so its root is the cell being tested.

| Case | main `433f1006` | branch |
|---|---|---|
| One torch at the hose's end, the pump started from a dry area: the first bucket | the cell became `minecraft:water[level=0]` and no torch item existed (`entities 128 item`: none); the block vanished without its drop. Before `shots/fluid-filler/main_root_before.png`, after `shots/fluid-filler/main_root_after.png` | the cell became `minecraft:water[level=0]` and one `minecraft:torch` item appeared at the cell; before `shots/fluid-filler/branch_root2_before.png`, at the replacement `shots/fluid-filler/branch_root2_fill_10.png`, after `shots/fluid-filler/branch_root2_after.png` |
| Break particles and break sound at that replacement | none: the filler wrote the fluid state straight over the block | none: `drop_resources` sends no break particles, sound or `block_destroy` event. `branch_root2_fill_10.png` shows the water source and the torch item with no particle burst. The filler's own bucket fill sound plays, as Create's `playEffect` does |
| Torches and flowers around the end, pump at 16 rpm | all five blocks (two torches, a dandelion, a poppy, a cornflower) dropped, but only when the placed source's water reached them: their cells were left as `minecraft:water[level=8]` flowing water (`shots/fluid-filler/after_water_main.png`) | the filler's own replacements keep their drop; a cell the source's flow reaches first still breaks with the game's effect, as on main (`shots/fluid-filler/after_water_branch.png`) |

The last case is the limit found: the port's placed source still flows, because the write is `UPDATE_ALL` and the port has no equivalent of Create's `serverTickList.clearArea` after it. Writing with Create's `CLIENTS | KNOWN_SHAPE` (`2 | 16`) alone did not stop it in game (tried on this branch: the target cells still became level-8 flow). That belongs to the fluid write, not to the replacement call, and is not changed here.

Unit test: `a_filled_over_block_drops_its_resources_without_breaking` — a torch replaced by the water state drops `minecraft:torch` at the block's centre, `destroy_block` is never called, and the cell holds the water state.

## A double click's gather leaves the ghost-item menus alone (#737 row U, branch `ghost-menu-pick-all-guard`)

Checks in `create/` on 814d486: `cargo sunrise-mod check` pass, `cargo +1.99.1 fmt --check` pass,
`cargo +1.99.1 clippy --locked --all-targets -- -D warnings` pass, `cargo +1.99.1 test --locked`
pass (460 glue tests), `cargo +1.99.1 test --locked -p create-engine` pass (1282 engine tests,
including `a_hotbar_slot_holds_the_menu_only_while_it_is_the_selected_one`),
`cargo-sunrise-mod-814d486 build` pass.

In game on Dev `814d486`, a headless Xvfb client (llvmpipe, 1280x720, GUI scale 3) in a creative world.
A double click needs two window mouse presses within 250 ms, and `sunrise-ctl click-slot`/`click-at`
send one click each, so the two presses were sent with XTest (`libXtst` through Python `ctypes`) at the
slot's window pixels. The mod menus were opened from the hand, their ghost slots filled with a click on a
carried stack, and the player kept a 64 and a 5 stack of oak planks (or two filters, two controllers, two
schedules) for the gather.

Create at `b62e837`: `GhostItemMenu.canTakeItemForPickAll` (`foundation/gui/menu/GhostItemMenu.java:41`)
returns `slotIn.container == playerInventory`, so a ghost slot never feeds the gather;
`HeldItemGhostItemMenu.canTakeItemForPickAll` (`HeldItemGhostItemMenu.java:40-42`) also refuses
`isInSlot(slot.index)`, the hotbar slot holding the item the menu was opened for; and the attribute filter
refuses its selected slot 37 (`AttributeFilterMenu.java:100-104`). The menus at `b62e837` are
`FilterMenu.java:15`, `AttributeFilterMenu.java:25` and `PackageFilterMenu.java:14` (all through
`AbstractFilterMenu.java:12`), the held-item `LinkedControllerMenu.java:16` and `ScheduleMenu.java:16`, and
the plain ghost menus `BlueprintMenu.java:33`, `FactoryPanelSetItemMenu.java:20` and
`RedstoneRequesterMenu.java:25`.

The port opens four of them as menus (`create/data/create/sunrise/menu/`): `create:filter`,
`create:attribute_filter`, `create:linked_controller` and `create:schedule`. The package filter is the stock
glue's own screen with no menu, and the blueprint, requester and factory-panel menus are not ported, so
there is no ghost slot there to guard.

On `main` before the change every ghost menu already kept its ghost items on a double click, because
`menu_slot_rules` sets `may_pickup = false` for the menu's `Main` container
(`items/filter_screen.rs:544-555`, `items/controller_screen.rs:88-97`, `trains/schedule_screen.rs:388-398`).
The game asks `canTakeItemForPickAll` only after that pickup rule allows the slot: a temporary debug line in
`pick_all_keeps_the_held` showed the hook asked for the player slots (`create:filter` slot 3,
`create:attribute_filter` slot 5, `create:linked_controller` slot 3, `create:schedule` slot 5) and never for
the ghost slots, on the client's prediction thread; the line was removed. What `may_pickup` does not cover is
the slot holding the item itself: `HeldItemGhostItemMenu` refuses it, and a filter, attribute filter or
schedule stacks, so the client's predicted gather takes it until the server's own click (which already
refuses it, `ghost_menu::Menu::pickup_all`) corrects the menu. `create:linked_controller` has
`max_stack_size: 1` (`data/create/sunrise/item/linked_controller.json`), so a gather can never add one and
never asks.

The change: `menu_pick_all` on the filter and attribute filter menus (`FilterScreen`) and on the schedule
(`ScheduleMenu`) refuses the gather from the player slot the player's hotbar holds. Both it and the server's
own click ask the engine's `ghost_menu::keeps_held` (`HeldItemGhostItemMenu.isInSlot`), so the prediction and
the server decide the held slot with one rule.

| Case | Result |
|---|---|
| List filter, ghost plank 1, 64 and 5 oak planks, empty cursor, double click the 5 | Cursor 64, the 64 stack 5, the ghost plank 1: the ghost slot gave nothing up, and an ordinary gather still works (`shots/ghost-pick-all/01-filter-before.png`, `02-filter-after.png`) |
| Attribute filter, reference ghost plank 1 and selected ghost name tag 1, the same two stacks, double click the 5 | Cursor 64, the 64 stack 5, both ghost slots kept (`05-attribute-before.png`, `06-attribute-after.png`) |
| Linked controller, ghost plank 1, 64 and 5 planks, double click the 5 | Cursor 64, the 64 stack 5, the ghost plank 1 (`07-controller-ghost-before.png`, `08-controller-ghost-after.png`) |
| List filter with a second filter in the inventory, double click the second | Cursor 1 filter, the second slot empty, the held filter still in the hotbar: the gather left it (`03-filter-held-before.png`, `04-filter-held-after.png`) |
| Schedule with a second schedule in the inventory, double click the second | Cursor 1 schedule, the held schedule still in the hotbar (`13-schedule-held-before.png`, `14-schedule-held-after.png`). The menu's item-condition ghost slots were not populated: the editor's item slot needs an item instruction, and the shared `menu_slot_rules` refuses the menu's `Main` slots as the other menus do |
| Linked controller with a second controller in the inventory, double click the second | Cursor 1 controller, the held controller kept (`09-controller-held-before.png`, `10-controller-held-after.png`): an unstackable item's gather has no room, so no slot is asked |

Not run: a second client and real network latency (the prediction was checked in single player); the
attribute filter's held item (the same `FilterScreen` path as the filter); the schedule's ghost slots while
editing an item instruction; the package filter (no menu); the blueprint, requester and factory-panel menus
(not ported).

## Netherite diving boots in lava (#737, branch `t3/netherite-diving-boots-lava`)

Checks: `cargo-sunrise-mod-814d486 check`, `fmt --check`, `clippy --all-targets -- -D warnings` (in `create/` and
`create/src/engine/`), `cargo +1.99.1 test` (453 glue tests), `cargo +1.99.1 test -p create-engine` (1277 engine tests, rebased on 433f1006),
`cargo-sunrise-mod-814d486 build` and the `.smod` check (`made for` 814d486), `tools/create-data` (fmt, clippy, 61 tests,
`registry --check`) and `tools/create-fuzz/rust` (fmt, clippy, 173 tests): all pass. `./run.sh fuzz check`: not run.

In game on Dev `814d486` (Intel BMG, Vulkan, headless Weston): a dedicated server and a survival client joined to it,
`hz814.sh` with its own `HZ_ID`. A pool of lava sources 3 deep (eyes under), one 1 deep (eyes out), both on glass, and a pool of water 7 deep.
Fire Resistance, view along +x, `sunrise-ctl move forward 3` (`--sprint`, `--jump`). Per-tick positions came from a
temporary `create_log!` DEBUG line in the client's player tick and in the hook (removed before the commit).

| Case | Result |
|---|---|
| Lava, no boots | 2.31 blocks in 3 s; 0.0392 a tick once settled |
| Lava, netherite diving boots | 8.31 blocks; 0.1567 a tick once settled, 4.0 times as far. Create's 1.75 after the move and vanilla's 0.5 after it give 8 × 0.0196 = 0.1568. On release it slowed by 0.875 (1.75 × 0.5) a tick |
| Lava, boots, sprinting | 12.47–12.73 blocks, still rising at 0.259 a tick toward 0.2613 (1.85) |
| Lava 3 deep, no boots, jumping (heights sampled about once a tick through `sunrise-ctl state`) | Swims up 0.04 a tick, 71.36 after 3 s |
| Lava 3 deep, boots, jumping | Up 0.52 on the first airborne tick, peak 72.09, then back to the floor and again: 8.59 blocks forward. The hook saw grounded before the move, airborne after, jumping, eyes in lava: y velocity set to 1.0, 0.48 after vanilla's drag and gravity the next tick (Create's `(eyeInFluid ? 1 : 0.5) / yMotion`), then 1.3 while rising |
| Lava 1 deep, jumping: no boots, then boots | Peak 69.97 without; with them hops repeating to 70.26 (9.21 blocks forward, 2.75 without). The eyes-out case (0.5) was not followed tick by tick |
| The same build of `main` (8df0da76), lava with the boots | 2.31 blocks: the boots did nothing in lava before |
| Water, boots: this branch and `main` | Both ended at x -18.95432843612021 on the floor (11.83 blocks): unchanged. Without boots the player floated, 5.68 blocks |
| Server agrees | `data get entity … Pos` equal to the client's position; no "moved wrongly" in the server log. The server also fires the hook for the player (its own simulation) and reads its cache there |
| Mobs wearing the boots | Not run |

Shots in `/root/hz/shots/netherite-diving-boots-lava/` (each a view from inside the 3-deep pool, Fire Resistance on):
`lava-noboots-start.png` (no armour bar), `lava-start.png` and `lava-boots-jump-walk.png` (one armour point, the boots, at
the start and after a jumping walk), `lava-boots-walk-end.png` (the same run a moment later, the glass floor below).
## A pipe drains a basin's input tanks too (#754, branch `cs-integrator-basin-drain`)

In game on Dev `814d486`: a 3000 mB tea tank, a mechanical pump driven by a creative motor through a cogwheel, two pipes and a basin.

| Case | Result |
|---|---|
| Pump toward the basin | The basin's input tank filled with `create:tea` (512, 552, 584, 616 mB per 100 ticks) while the tank fell 2496, 2464, 2432, 2392. |
| Pump reversed | The basin's input tank drained into the tank: 632, 592, 560, 520, 488, 448, 416, 376, 344, 304 mB while the tank rose from 2368 to 2680. The sum stays 3000 less what the pipes hold. Before the fix the same rig moved nothing (#736 check). Shot `shots/tea-fluid/basin_drained.png`. |

## Fish and Create's seat offsets (#737) in game on Dev `814d486` (branch `t3/create-seat-custom-offset`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486` (headless Weston, Intel BMG, Vulkan), a dedicated server
(survival, world `seatfish`) with the staged mod as its engine and a survival client joined to it. Five seats at y 100
on a stone platform at y 99, 2 apart along x. Each fish was summoned 2.2 blocks above its free seat, without water, and
read from the server's entity list 1.2 s later. `SeatEntity.positionRider` puts the feet at the seat's y + 1/16 + 0.35
+ `getCustomEntitySeatOffset` less the rider's vehicle attachment point (0 for a pig and each fish, 0.6 for a player).

| Case | Create | Port |
|---|---|---|
| A cod | 100 + 1/16 + 0.35 + 1/8 = 100.5375 | 100.53749999403954 (`shots/cs-seat-fish-offsets/fish_row_04.png`) |
| A salmon | the same + 1/24 = 100.45417 | 100.45416666194797 (`shots/cs-seat-fish-offsets/fish_row_03.png`) |
| A tropical fish | the same + 1/16 = 100.475 | 100.47499999403954 (`fish_row_04.png`) |
| A pufferfish | the same + 1/16 = 100.475 | 100.47499999403954 (`fish_row_04.png`) |
| A pig, for a rider with no offset | the same + 0 = 100.4125 | 100.41249999403954 (`shots/cs-seat-fish-offsets/pig_seat_00.png`) |
| A player clicking the seat | the same - 0.6 = 99.8125 | 99.81249999403954 (`shots/cs-seat-fish-offsets/player_and_cod_00.png`) |

The port seated a mob only from `entity_inside` at the end of the level's tick. On the build before the `fall_on`
landing note, a cod dropped onto a seat flopped between y 100.8 and 101.2 and never sat, while a pig did sit (a pig
does not leave the ground on landing). `fall_on` now notes the landing, as `SeatBlock.updateEntityAfterFallOn` seats,
and every fish sat on its first landing. The shots were taken within 2 s of the drops: fish die out of water after
about 15 s, and a minute later the seats held raw fish items. Not run: the same drops on a build with the landing note
but without the offsets (they would put every fish at 100.4125), a rider on a moving structure or a train, and fish
under water.

Rechecked on 2026-12-04 after rebasing onto `main`: the same rig gave cod 100.53749999403954, salmon
100.45416666194797, tropical fish and pufferfish 100.47499999403954, the pig 100.41249999403954 and a player clicking
the cyan seat 99.81249999403954 (`shots/cs-seat-fish-offsets/final_player_00.png`). The four fish landed and sat;
`shots/cs-seat-fish-offsets/final_row_00.png` shows them on their seats.

## Builder's tea and the potion draw in tanks (#736, branch `cs-integrator-tea-fluid`)

In game on Dev `814d486`, a tank of each in a stone-floored test area.

| Case | Result |
|---|---|
| Tank of tea | Draws `create:fluid/tea_still` (shot `shots/tea-fluid/model_three.png`). |
| Tank of a swiftness potion | Draws `potion_still` tinted with the potion's colour (`shots/tea-fluid/model_potion.png`). |
| Cause of the earlier missing texture | `declare_fluid` gave the keys and the looks matched, but the sprites were never stitched into the block atlas: an atlas line in the mod's `blocks.json` alone did not stitch them, while a model naming the texture does (as milk's and the other fluids' do). One standalone model, `fluid_sprites`, now names the tea's and potion's still and flowing sprites (#760). |
| `c:tea` warning at load | Still logged (the flowing id, #748). |
| Basin fills with tea | A tank of 3000 mB tea, a mechanical pump driven by a creative motor through a cogwheel, two pipes and a basin (`shots/tea-fluid/basin_tea.png`). The basin's input tank held `create:tea` and rose 408, 448, 488, 528 mB while the tank fell 2616, 2576, 2528, 2488 (the pipes held the difference), and stopped at the basin's 1000 mB while the tank kept 2000: nothing lost. |
| Basin empties | Not by pumping: the port's pipe code drains only a basin's output tanks (#754; Create's basin exposes both), so the pump reversed with the basin full moved nothing. The same pump and pipes fed a spout over a depot instead: three glass bottles on the depot became three `create:builders_tea` (250 mB each, the builders tea filling recipe) and I took them out by hand; the tank went from 2000 to 250 mB, the spout kept 1000 and the bottles took 750. |

## Tea's and potion's sprites stitched by one standalone model (#760, branch `t3/fix-tea-potion-fluid-sprite`)

On Dev `814d486`: a dedicated server (`hz_server_start`) with a client joined in survival (`hz_join`), on a stone
platform at y 90; Vulkan on Intel BMG at 1280 by 720. The two hidden part blocks are gone; the standalone model
`fluid_sprites` names the tea's and potion's still and flowing sprites, and the tanks, spouts, drains and basins
draw with the sprites the fluid looks name.

| Case | Result |
|---|---|
| Tank of tea | Draws `create:fluid/tea_still`, the tea's salmon colour (`shots/fix-tea-potion-fluid-sprite/tanks_row_clean.png`, zoom `tanks_tea_zoom.png`). |
| Tank of a normal potion (`minecraft:potion|minecraft:swiftness`) | Draws `potion_still` tinted the swiftness cyan (`tanks_row_clean.png`, zoom `tanks_potion_zoom.png`). |
| Tank of a splash potion (`minecraft:splash_potion|minecraft:swiftness`) | The same cyan (the third tank in `tanks_row_clean.png`). |
| Tank of a custom colour | A red `custom_color` (16711680) draws red (`tanks_row_clean.png`, zoom `tanks_custom_zoom.png`). |
| A drain of tea and one of the potion | Each draws its fluid through the drain's grate (`drains_basins_full.png`, zoom `drains_basins_zoom.png`). The drains' tanks were set with `/data merge block` (`DrainTank`). |
| A basin of tea and one of the potion | Each shows its fluid at the basin's top (`drains_basins_full.png`, zooms `basin_tea_zoom.png` and `basin_potion_zoom.png`); `/data merge block` set `BasinTanks`, and `BasinFluids` to what the client draws. |
| A spout filled with tea | The tea shows through the spout's window (`spout_zoom.png`); `/data merge block` set `SpoutTank`. |
| A custom-colour potion through a real item | `/give Player40386 minecraft:potion[minecraft:potion_contents={potion:"minecraft:swiftness",custom_color:16711680}]`, right-clicked into a drain: the potion became a glass bottle and the drain held `minecraft:potion|minecraft:swiftness;16711680;;;` (250 mB), drawn red through the grate (`drain_custom_potion.png`, zoom `drain_custom_zoom.png`). |
| Tanks after the part blocks were removed | Every one of the four tanks, both drains, both basins and the spout drew its fluid: no `missingno` and no missing-texture warning in the client or server log. The `c:tea` tag warning from #748 is still logged. |

Not run: the flowing sprites (`tea_flow`, `potion_flow`; no tank-only fluid flows in this build, the model names them
for the block sprites); a pump moving a potion between a tank and a drain, a spout or a basin (the fluids were put in
the blocks' data, and the custom-colour potion went in as a real item through the drain).

Checks on this branch: in `create/`, `cargo +1.99.1 fmt --check`, `cargo +1.99.1 clippy --all-targets -- -D
warnings`, `cargo +1.99.1 test` (453 glue tests), `cargo +1.99.1 test -p create-engine` (1274 engine tests) and
`cargo-sunrise-mod-814d486 check`; in `create/src/engine/`, `fmt --check`; in `tools/create-data/`, `fmt --check`,
`clippy --locked --all-targets -- -D warnings`, `test --locked` (61, with the Create jar at hand) and `registry
--out ../../create --check`; `cargo-sunrise-mod-814d486 build` made the `.smod` the run staged.

## The railway and logistics networks written when the world starts saving (#737, branch `railway-save-start`)

In game on Dev `814d486` (`hz814.sh`, `HZ_ID=railway-save-start`): a dedicated server (staged app, client resources) and a
survival client on the GPU (Intel BMG, Vulkan, headless Weston). Rig from the server console: 250 blocks of track along x
at y 101, stations A (170,101,171) and B (390,101,171), a two-bogey carriage with controls at both ends, assembled at A,
driven with `create_debug station … go A|B`; area forceloaded. A temporary DEBUG build logged each `world_save_start`
(`wait`), the trains' first wheel point and speed as written and as read back, and the networks' saved data written and
read (`CREATE_DEBUG_LOG`; the logs are `run*.log` beside the screenshots); it was removed before the commit. "Kill" is `kill -9` of the server's engine process; the
supervisor restarts it.

| Case | Result |
|---|---|
| The hook | Fires on the server's main thread: the initial save on open (`wait=true`, before the railway is read: nothing written), every `/save-all` (`wait=true`), every autosave (`wait=false`), the stop's final save |
| `/save-all` with the train moving, kill after it stopped at A | Written: front x 319.683, speed 0.9825. Killed at x≈162 (standing at A). Read back: x 319.683, speed 0.9825; the train went on from there (x 294, 230, 185…) |
| `/save-all` with the train standing at B, `go A`, kill once it stood at A | Written and read: front x 384.522, speed 0. After the restart the train stands at B and A's track is empty (`/root/hz/shots/railway-save-start/01a-at-B-saved.png`, `01b-at-A-before-kill.png`, `01c-reloaded-at-B.png`, `01d-reloaded-A-empty.png`) |
| An autosave with the train moving, then `go A` and kill while it ran (x≈275, heading for A) | Autosave (`wait=false`) wrote front x 360.985, speed −0.6. Read back: x 360.985, speed −0.6; the train went on to B, not A (`02-autosave-kill-reload.png`) |
| Clean stop with the train moving | The stop's final save wrote front x 233.365, speed −0.9675; read back identical on the next start, and the train went on |
| Logistics networks: a stock link set at (200,101,165), `create_debug network 200 101 165 testnet`, `/save-all`, kill | The save wrote `LogisticsNetworks` (one network, the link at 200 101 165, unlocked); read back on restart byte-identical. Without a change, saves write nothing (`dirty=false`) |
| `world_save_start callback refused` in the server log | None in the last engine run's `latest.log` (earlier runs' logs were overwritten) |
| Head (`tick_trains` marks the railway changed on every tick with a train, as `Train.tick`'s `markTracksDirty`; no DEBUG logs; rebased on main): `/save-all` with the train standing at B, `go A`, kill once it stood at A | After the restart the train stands at B (`03-head-reloaded-at-B.png`) |
| A single-player world quit and reopened | Not run |

The server pauses after 60 s with no player (`Server empty for 60 seconds, pausing`); trains then stand still until a
player joins. Seen on main too (no save involved), so the runs kept a client connected.

## Stock blocks placed or moved with their data keep it (branch `fix/stock-placed-data`)

The stock subsystem handled a block change in the level's tick, after the game had already loaded the data of the block
placed, and put an empty link, ticker or requester over it. On a dedicated server the order is: the block change's
notice, at once; `load_additional`; at the end of the level's tick the fields are read, then the subsystem ticked. The
mod's own writes (a moving structure's) are the exception, their notice comes near the level's tick, after the data.

Now a change is applied when its notice comes: what was there goes, with any data loaded for it and not read yet, and
the new block starts empty without replacing data it already has. A block taken with
`BlockUpdateFlags::SKIP_BLOCK_ENTITY_SIDE_EFFECTS` (`/setblock`, `/clone … move`; `Clearable.tryClear`) drops nothing it
held. A moving structure takes each block's data and puts it back; a link riding one stays in its network, unloaded
(`LinkBehaviour.unload` without `destroy`), and `create:logistics_networks` names where it was taken from under `Riding`
until it lands.

`/clone` copies the data the game holds for a block entity and doesn't ask the mod's `saveAdditional`, so a block placed
by hand was copied without its fields whatever the order. The four stock blocks now put what they save into that data
too, whenever it changes. Other blocks of Create's are in API_GAPS.md.

With that flag a gauge of several panels drops no extra gauges either. Create at the pin drops them there, as only its
ticker is `Clearable` (`StockTickerBlockEntity.java:60`): with `/clone … move` it would double them.

In game on Dev `814d486` (`hz814.sh`, `HZ_ID=stockdata`): a dedicated server with a joined client, blocks placed by
command unless noted. The ticker holds seven diamonds as payments and a filter as category. Main was run with debug logs
added.

| Case | Main `3c737af1` | This branch |
|---|---|---|
| `/setblock` with data: link, ticker, requester | All empty | All kept |
| `/clone` of the three | Copies empty | Copies like the originals; nothing dropped |
| `/clone` of the three and a gauge placed by hand and tuned | Copies empty; the gauge's copy disappears at once | All copies on the network, also after a restart |
| `/clone … move` of a gauge placed by hand | Not run | Its panel moved with it; also after a restart |
| `/clone … move` of the ticker | Copy empty, diamonds and filter dropped | Copy holds them, nothing dropped |
| A function: placed with data, `air`, placed plain | Empty | Empty |
| A link with data replaced by a plain one within a function | Empty | Empty |
| A ticker with data replaced by a plain link, two commands | Not run | Empty, nothing dropped |
| A requester with data over a link | Not run | Its own data |
| Ticker and requester on slime, turned by a bearing and put back | Both empty, diamonds and filter dropped at the pickup | Both kept, nothing dropped, twice in a row |
| The same, server stopped and started while they ride | Not run | Both kept once put back, also after another restart |
| A link placed with data, and one cloned, then `/save-all flush`, nothing else placed | Not run | Both are in the saved network, also after the restart |
| Ticker with data broken by hand | Not run | Diamonds and filter drop once |
| `/setblock … air destroy` on it | Not run | Diamonds, filter and the ticker drop once |

The server and client logs of these runs have no panic, refused callback or borrow error.

A stock link doesn't ride at all yet, on main or here: its declaration uses the grindstone's template and takes its
piston reaction, which refuses to be moved, so a moving structure leaves the link behind (Create's link is
`PushReaction.NORMAL`). A factory gauge has the same template (not tried). Also, `movement_checks::brittle` exempts the
link as `create:packager_link`, but its id is `create:stock_link`, so a link counts as brittle. Neither is fixed here.
To try a riding link, the run was repeated with `"push_reaction": "PUSH_PULL"` written into a staged copy of
`stock_link.json`: the link rode, the saved network named it under `Riding`, also after a restart on the way, and once
put back it had its network and stood under `Links`, also after another restart.

Unit tests (`saved_link_tests`): placed with data, replaced within a tick, taken by a command or a player, and carried
(link, ticker, requester and gauge). Each fails with its part of the fix taken out: changes handled in the tick as
before, a new block replacing data already there, data of the block before kept, the command's flag ignored, the claim
of a riding link not made or not ended, the saved networks not marked as changed, and the game's own data not kept up.

Not tried in game: a factory gauge on a moving structure, a command taking a gauge of several panels, a ticker's
payments spent and then cloned (unit test only), the repair of a link two networks name (below) on this branch, single
player, other dimensions, a structure that never lands, trains and carts, and a schematic printed over one of these
blocks. A printed link, requester or ticker still starts without settings, as before. A `/setblock` of a ticker over a
ticker keeps what it held, where Create's is emptied, also as before.

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (694) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1538 + 1) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | fmt, clippy, `test --locked`, `registry --out ../../create --check` | Pass (67) |
| `tools/create-fuzz/rust/` | fmt, clippy, `test --locked` | Pass (173 + 1); the fuzzer itself was not run |

## Stock links and redstone requesters keep their network over a reload (branch `fix/stock-network-restart`)

A stock link and a redstone requester had no block entity (`create_engine::world::keeps_state` left them out), and their
saved fields are written into one. A link lost its `Freq` and `Power`, a requester its `Freq`, order, address and flags,
whenever their column unloaded: a server restart, a world reopened, or a chunk unload. Present in 0.2.0. The networks' own
saved data (`create:logistics_networks`: link positions, owner, lock, promises) was not lost, so a link an older version
saved without its network takes it back from there (`create_engine::stock::rejoin`) each time its column loads. Such a
link has no block entity, also after its signal changed, so `/data` can't show it; one placed anew has.

In game on Dev `814d486` (`hz814.sh`, `HZ_ID=stocknet`): a dedicated server with a joined client, and single player. Rig,
placed by hand: a link alone; a link on a packager over a chest of iron; a second link, a ticker, a requester and two
gauges tuned from it by item; the network locked from the keeper's screen; an anvil promise made by a gauge.

| Case | Main `1e022f94` | 0.2.0 | This branch |
|---|---|---|---|
| `/data get block` on a placed link or requester | "not a block entity" | The same (link) | `StockLink` with `Freq` and `Power`; `Requester` with network, order and address |
| Server: clean stop and start | Links and requester: "no network there". Ticker and gauges keep the network, which finds no links; gauges wait for links forever. Owner, lock and promises kept | Links and requester the same, the ticker's network finds no links; gauges, lock and promises not tried | All kept, the stock found, gauges not waiting, promises counted on |
| Server: `/save-all flush`, `kill -9` of the engine, restart | Links lost | Not tried | All kept, also a link placed just before and a link at full power (`Power` 15) |
| Server: column unloaded and loaded again, no restart | Link and requester lost | Not tried | All kept |
| Single player: quit and reopen | Link lost | Not tried | Links, ticker and requester kept, also after a column unload |
| Requester pulsed after the restart | Not tried | Not tried | Request succeeded |
| Locked keeper after the restart | Not tried | Not tried | Another player is refused; the owner's screen opens, locked |
| A world that lost its networks on main (server, single player) or 0.2.0 (server), opened with this branch, then once more | | | Links back on their networks each time, gauges stop waiting. The requester stays without network, order and address: place it again |
| The same, started with the player far away, so the column loads later; then unloaded and loaded again | | | Links back both times |
| The same, after a lost link was replaced on main and lost again | | | On the same network: back. On a new network: two networks name its position, so it joins neither; place it again. Run afterwards at `9e136723` on a dedicated server: through three openings of the world, saves, stops and a column reload both networks were kept, the new one with its owner, lock and promises (a second player was refused at the keeper). To repair it, tune a new link at the ticker first, then break the dead link and place the tuned one, without a restart in between: owner and lock stayed, also over the next restart. With a restart between the two they were lost, and whoever places the link owns the network, unlocked. The item the dead link drops is untuned, so by the code it would start another network (not tried) |

Not tried: links in another dimension, links moved by a contraption, a lost link that was broken and not replaced before
the update (unit test only: its stale entry is dropped).

| Where | Check | Result |
|---|---|---|
| `create/` | `cargo +1.99.1 fmt --check`, `check --locked`, `clippy --all-targets --locked -- -D warnings` | Pass |
| `create/` | `cargo +1.99.1 test --locked` | Pass (677 glue tests, 4 new: `every_block_with_saved_fields_has_a_block_entity_type` fails without the fix, naming both blocks) |
| `create/` | `cargo +1.99.1 test --locked -p create-engine` | Pass (1537 + 1, 1 new) |
| `create/src/engine/` | `cargo +1.99.1 fmt --check`, `check`, `clippy --all-targets -- -D warnings` | Pass |
| `create/` | `cargo sunrise-mod check`, `build`, `check target/sunrise-mod/create.smod --build 814d486a73389a36d02a4e5b1e04e43edd13a439` | Pass |
| `tools/create-data/` | `fmt --check`, `check`, `clippy`, `test --locked` (67), `registry --out ../../create --check` | Pass |
| `tools/create-fuzz/rust/` | `fmt --check`, `clippy --release`, `test --release` (173 + 1) | Pass |
| `tools/create-fuzz/` | `./run.sh fuzz check cases/*.json` against a running server | Not run |

## A Schematic and Quill saves a local file with the entities in the area (#378, branch `cs-integrator-client-quill`)

In game on Dev `814d486`: host client plus a second client (`--server`, its own `--game-dir`), a 3 by 1 by 3 area holding an oak planks block and an armor stand.

| Case | Result |
|---|---|
| Host: two corner clicks, a third click, a typed name, Enter | `sunrise-mod-data/create/schematics/<name>.nbt` written in the host's game folder: size 3, 1, 3, one `oak_planks` and one `armor_stand` in `entities`. Nothing else was written under the game folder |
| Non-host survival guest: the same | The file was written in the guest's own game folder (`gq1.nbt`: the same size, block and entity) and nothing in the host's folder or the world's |
| The "Convert and upload" button | Not run |
| A selection one block high on the first try | Both clicks took the same block (my aim, not the code); aiming from above gave the 3 by 3 area |

## Potato cannon shots on Dev `814d486`: damage, shot against shot, fire (branch `t3/potato-projectile-sunrise-port`)

A dedicated server (`hz814.sh`, Intel BMG GPU through headless Weston) with two survival clients, Alpha and Bravo, on
one server. The build was this branch's code with temporary DEBUG lines (`CREATE_DEBUG_LOG`) in the shot's tick,
sweep, hit, hurt and draw, removed before the commit. Alpha fired apples, Bravo carrots from the off hand, 70 blocks
apart and facing each other at pitch -14, so the two shots are at the top of their arcs where they meet.

| Case | Result |
|---|---|
| Two cannons fire at each other | The shots meet at age 13-14 ticks: `hit` of one shot by the other, `hurt` with `create:potato_cannon`, both shots gone (no tick after). Both players get `create:potato_cannon_collide` ("Veggie Fireworks", `shots/potato-projectile-h/collide_bravo.png`). Done twice |
| Shots under 10 ticks old | Not reached in a run: the shots met at 13-14 ticks. The rule has an engine test |
| An apple into a zombie with no AI, 15 blocks away | Health 20 to 15.08 (5 damage, less its armour) |
| `/damage` on a flying shot with `minecraft:in_fire`, then `minecraft:on_fire` | "Target is invulnerable to the given damage type", the hurt refused (`fire=true`); the shot flies on |
| `/damage` on the shot with `minecraft:generic` | Applied; the shot pops and is gone |
| A shot through a row of fire blocks (7 long, on netherrack) at a zombie behind it | Three ticks inside the fire, then it hits the zombie (15.08 to 10.16). No hurt reached the shot from the fire blocks (`shots/potato-projectile-h/fire_row_flight.png`) |
| Bravo's client and Alpha's shot | Not drawn: it spawned 68 blocks away, beyond its 4-chunk tracking range, and it was gone before the next update |

`set_pos` in place of `teleport_to` was tried for the flight and dropped: once the shot left the entity section it
spawned in, `visit_entities_in` around it returned nothing, not even the shot itself, and the two shots flew through
each other (`teleport_to` in the same run: both found every tick). See `API_GAPS.md`.

### Follow-up: update interval 1, a hurt shot's effects, draw distance

The same setup (server view distance 10; clients at render distance 12, entity distance 100%), on a stone platform at
y 119. Temporary DEBUG lines (`CREATE_DEBUG_LOG`) logged the server's flight, sweep, hurt, hit sound and crumbs, and
each draw call on the clients; they were removed before the commit. Screenshots are in `/root/hz/shots/pp752/`.

| Case | Result |
|---|---|
| Bravo, 12 blocks to the side, watches Alpha's potato (update interval 1) | Drawn at a new place every frame (age 2.08, 2.58, 3.08 ... 8.42; x 4.44, 4.83, 5.27 ... 14.94), about 2.5-3 ticks behind the server's position. With interval 20 (the run above) it stood still for 20 ticks at a time. `watch_bravo.png` |
| The same flight, further out | The last draw was 18.9 blocks from Bravo's camera; nothing after. Vanilla's `Entity.shouldRenderAtSqrDistance` draws a box of 0.25 to 0.25 × 64 × the view scale (here `clamp(10 / 8)` = 1.25), so 20 blocks; Create's shot is an `AbstractHurtingProjectile`, which multiplies the box by 4 (80 blocks, so its 4-chunk tracking range ends it first) |
| Bravo 39 blocks from the flight (teleported to y 120 off the platform, it fell during the flight) | No draw call (`far_bravo_40.png`) |
| Two cannons: Alpha's potato, Bravo's carrot from the off hand, 70 blocks apart | The potato's sweep at age 13 found the carrot (age 14), the hurt was accepted, both shots were gone, and both players got "Veggie Fireworks". Of two earlier tries without the sweep logged, one crossed 1.2 blocks apart (a plain miss); the other crossed about 0.3 apart and also missed, and the cause wasn't established |
| `/damage` on a flying shot with `minecraft:generic` | Hurt accepted, `create:potato_hit` played (`played=true`), no crumbs sent; the shot is gone. Create's `pop` sends its crumbs with `level().addParticle`, which does nothing on a server level, so Create plays only the sound for a hurt such as `/damage` (`damage_generic_bravo.png`) |
| `/damage` with `minecraft:in_fire`, then `minecraft:on_fire` | "Target is invulnerable to the given damage type"; the shots flew on |
| A shot into the floor | Crumbs sent and the hit sound played, as before |
| Bravo's client: sound and particle hooks (`play_sound`, `client_particle_add`) | Neither reported the server's hit sound or crumbs, not even for the floor hit, so the client side was checked through the server's own results only |

## The placing items' obstruction test in game on Dev `814d486` (branch `t3/use-sunrise-isobstructed`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486`: a dedicated server (`hz_server_start`) whose engine is the
staged branch build, and two clients, each on its own headless Weston (GPU, `--backend=headless --renderer=gl`),
joined with `--server 127.0.0.1:<port>`. A stone platform sits at y 99 around `0 100 0`; the placing client is
creative and holds `create:vertical_gearbox`, placed through the control socket's `place X Y Z`, which replies with
the block after the click.

| Case | Result |
|---|---|
| Zombie (`NoAI`) at `3.5 100 4.5`, target `3 100 4` | Refused: `changed: false`, the cell stays air (`shots/isunobstructed/mob_refused.png`) |
| Survival player `Target` at `3.5 100 4.5` (`data get entity Target Pos`: `[3.5d, 100.0d, 4.5d]`), target `3 100 4` | Refused: `changed: false`, air (`shots/isunobstructed/player_refused.png`) |
| The same player switched to spectator, unchanged position | Placed `create:gearbox[axis=z]` (`changed: true`); the player stayed at `[3.5, 100.0, 4.5]` before and after (`shots/isunobstructed/spectator_allowed.png`). A spectator is not drawn to a non-spectator, so only the placed block shows |
| Oak boat at `0.5 100 1.5`, target `0 100 1`, placed with `--sneak` | Refused: air (`shots/isunobstructed/boat_refused.png`) |
| The same cell after the boat was killed | Placed `create:gearbox[axis=x]`, then mined |
| Empty cell `4 100 1` | Placed `create:gearbox[axis=z]`, then mined |

The local player cannot be used for the player case: the control tool itself refuses to click a cell the ctl player
stands in ("the player is standing in that cell"), so a second client stood in the target cell. Without `--sneak` the
same click boards the boat instead of reaching the block, so the boat case sneaks past the entity interaction.

## The saw's, crushing wheel's, deployer's, depot's, ejector's and toolbox's handlers in the host's transactions (#740) in game on Dev `814d486` (branch `cs-store-journals`)

Dedicated server (`sunrise-server`, survival world `stores740`) running the staged build of `9d2224fe`, a survival client joined over GPU Weston (`/root/hz/hz814.sh`, `HZ_ID=cs-store-journals`). Rigs built with `/setblock` on a stone floor at y 199, sources in hoppers facing down unless said. Counts read with `data get block`; `execute as @e[type=item,…]` over the rigs listed every loose item. Screenshots `/root/hz/shots/cs-store-journals/01-mid-flow.png`, `02-after-restart.png` (the survival HUD), `03-saw-holding.png` (the rigs, a log on the saw).

| Case | Result |
|---|---|
| A hopper (16 oak logs) over a saw facing up at 16 rpm; its cuts land on hoppers into chests | **Pass.** 16 logs in, 16 stripped logs out; once more with 4 logs: 20 in all |
| A hopper (16 cobblestone) over a crushing wheel controller (wheels at −16 and 16 rpm), a hopper under it into a chest | **Pass.** 16 gravel in the chest (milling's 1 gravel). Iron, which has no recipe, is destroyed, as `applyRecipe`'s `inventory.clear()` does in Create |
| A hopper (64 iron) into a deployer facing down, a hopper under it pulling from its hand into a chest | **Pass.** 64 in the chest |
| A hopper (64 iron) into a depot, a hopper under it into a chest; an extracting andesite funnel under a chest (32 copper) onto a second depot, a hopper under it into a chest | **Pass.** 64 iron and 32 copper in the chests |
| A hopper (64 gold) into a charged weighted ejector (16 rpm, `incoming` while it holds a stack), launched onto a hopper into a chest | **Pass.** 64 gold in the chest |
| A hopper (64 iron) into a brown toolbox, a hopper under it into a chest | **Pass.** 64 in the chest |
| A 3-long belt (64 iron from a hopper, a hopper under its end into a chest), on the store journals now shared with the belt | **Pass.** 64 in the chest. A first try at +16 rpm ran the belt west and its iron fell off the far end, as Create does |
| Re-run on the follow-up build (a belt broken mid-transaction drops what it held before; the toolbox's kind seed sent to clients at the outermost commit): a fresh brown toolbox fed 32 iron and 32 gold, `save-all flush` and a restart mid-flow | **Pass.** 32 iron and 32 gold in the chest; `Compartments` seeded with iron and gold, kept across the restart. Screenshot `04-toolbox-filling.png` |
| The belt's end segment broken (`setblock … air`) while a hopper (24 iron) feeds it and its drain is blocked | **Pass.** Before: 22 in the hopper, 2 on the belt; after: 22 and 2 loose iron, nothing else. Screenshot `05-belt-broken.png` |
| `save-all flush` and a server restart mid-flow on all eight rigs | **Pass.** At the save: saw 4 in the hopper, 1 in the saw, 11 out; crusher 10, 1 in the controller, 1 in its hopper, 3 + 1 falling; ejector 18, 1, 44 + 1 in flight; belt 21, 1 on the belt, 42. After the restart every rig ended with its full count in its chest and no loose items |

## A belt's handler in the host's transactions (#562) in game on Dev `814d486` (branch `cs-belt-journal`)

Dedicated server (`sunrise-server`, survival world `belt562`) running the staged build of `9ced67f6` (the fix commit before a rebase that changed only VALIDATION.md; now `3039309d`), a survival client joined over GPU Weston (`/root/hz/hz814.sh`, `HZ_ID=cs-belt-journal`). Rigs built with `/setblock` on a stone floor at y 199: 5-long belts facing east at y 200, placed under `/tick freeze`, a creative motor at −16 rpm, stone past both ends, a hopper under the end segment into a chest or vault. Counts read with `data get block`; `execute if entity @e[type=item,…]` over the rigs found no loose items after each run. Screenshot `/root/hz/shots/cs-belt-journal/01-rigs-flowing.png`.

| Case | Result |
|---|---|
| A hopper (64 iron, `ITEMS` insert), an andesite funnel facing down under a chest (16 copper) and a chute fed by a hopper (32 gold) over one belt, drained by a hopper (`ITEMS` extract) | **Pass.** 112 in, 112 in the chest: 64 iron, 32 gold, 16 copper; the belt empty |
| Two belts under two connected brass tunnels, a hopper (64 iron) upstream on one belt | **Pass.** The tunnels split the iron 32 and 32 into the two belts' chests |
| A lone brass tunnel (no distribution) with a hopper (64 gold) on it: inserts pass to the belt below | **Pass.** 64 gold in the end chest |
| An item vault (64 copper) over a hopper into the belt's first segment; the end hopper into a second vault | **Pass.** 64 copper in the second vault; the first vault, the hoppers and the belt empty |
| `save-all flush` and a server restart while two rigs move 64 iron each | **Pass.** After the restart, 55 in the source hopper, 1 in the drain hopper, 7 in the chest and 1 on the belt (64); on the split rig 55, 1, 3 + 3 and 1 + 1 on the belts (64) |
| A hopper above a distributing brass tunnel (the pair above) | **Fails, also on the base `00c7f149`.** The tunnel's slot takes 1 iron and the tunnel never hands it out (`DistributionProgress: -1`); not caused by this change |

## A crack on one part of a belt, wheel or curve, drawn on the others, in game on Dev `814d486` (branch `cs-crumbling`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486` on the GPU (headless Weston, its own instance, GL renderer), the
mod built by `cargo-sunrise-mod-814d486` and staged by `/root/hz/hz814.sh` (`HZ_ID=cs-crumbling`), Create 6.0.10's jar
by its pinned sha512. A survival single-player world (the instance's dedicated server crashed at start before the
harness was finished, so no dedicated server was used), mining fatigue for a slow dig, the attack button held through
the control socket.

| Case | Create | Port |
|---|---|---|
| Mining one segment of a 9-long belt | every segment shows the crack (`BeltBlock.java:739`, `BeltVisual.java:172`) | every segment's halves show it at the dig's stage (progress 0.72): `shots/cs-crumbling/belt_before.png`, `belt_cracked.png`. Broken, the whole belt goes and no crack is left on the shafts (`belt_broken.png`) |
| Mining a frame cell of a large water wheel | the wheel shows the crack (`WaterWheelStructuralBlock.java:193`, `WaterWheelVisual.java:72`) | the whole wheel shows it (progress 0.66): `wheel_before.png`, `wheel_cracked.png` |
| Mining one end of a curved track | the track the curve joins and the curve show it (`TrackBlock.java:786`, `TrackVisual.java:136`) | rails and ties of the whole curve to its far end show it (progress 0.75), and it clears when the button is let go: `track_before.png`, `track_cracked.png`, `track_released.png` |

Not run: a dedicated server with a second player's crack, a girder curve, a small water wheel, a cased belt, a dyed or
moving belt.

## Review items in game on Dev `814d486`: ejector landing and a non-host survival player (branch `cs-integrator-pin-814d486`)

Host client in creative (single player, `publish` opened it to LAN) plus a second client (`--server 127.0.0.1:<port> --name Guest`, own `--player-dir`, `--home` and control socket) switched to survival with `gamemode survival Guest`. The second client connected and played on `814d486` with no failure; it needs its own `SUNRISE_HOME/jars` copy of the Create jar, or it crashes at start (`create: create 6.0.10: .../jars/<hash>.jar`). `cargo sunrise-mod run` fails on this build with `geckolib 5.0.0: ... sunrise-native-mods/geckolib: No such file or directory`; the game was started from the staged folder after copying the SDK's `sunrise-native-mods` packages in (`/box/work/gv/rungame2.sh`).

| Case | Result |
|---|---|
| Weighted ejector facing east, default range (target cell is the block one east), creative host | Landed at x 41.78, inside the target cell (41..42), on the floor of the target; the same as before the fix |
| The same ejector, survival non-host | Landed at x 41.30, in the target cell; client and server positions agree, no snap-back |
| Fan current (creative motor, `encased_fan`), survival non-host | Pushed east steadily, 47.7 to 48.55 in 40 ticks; server 48.59; no step against the current |
| 8-long belt at 16 rpm, survival non-host | Carried the full length, every step in the belt's direction, stopped at the belt's end; no step against it |
| Mechanical drill on a mechanical piston extending into the survival non-host | The drill hurt the player (20 to 17.5) and threw it; the client moved it 0.5 up and 0.6 aside and it settled at once, no snap-back |
| Train at top speed (about 0.9 a tick) over a zombie (summoned on the track, slowness 100) | Killed: `create:run_over`, 16 times the speed difference, doubled for a monster |
| Train at top speed over the survival non-host | Hurt by 14 (14.9 to 0.9 on one hit), thrown ahead and up in an arc, x rising every sample, no step back; it landed, the carriage caught it again and a second run-over killed it, as the Java does for an entity that is not in `collidingEntities` |
| Train under 0.35 per tick (the player 12 blocks from the start): nothing happens | No run-over; the carriage pushed the player along and it took 1 point of `in_wall` damage twice (the game's collider, not Create's damage) |
| Creative non-host in the train's path | Not hurt and not thrown (20 health); the carriage pushed it along, with one 2.5-block step back at the moment of contact (x 76.45 to 73.91 for 0.1 s) |
| Potato shot at the edge of loaded chunks | Not run |

The run-over never fired at first. The game's collider carries an entity out of the carriage's blocks and ahead of it, so the entity was never inside a block and `entities_in` over the carriage's box never returned it (Create looks in `bounds.inflate(2)`, `ContraptionCollider.collideEntities`); and by the time the check ran the entity's `on_ground` was false because the push had moved it. `run_over` now looks in the carriage's box inflated by 2, counts an entity that stood in a block one carriage move ago, and accepts one that stood on the ground last tick.

A train reloaded from a save does not move until its stations' blocks are placed again (`go` returned true, the train stayed still): after loading the world the graph knew no path. Not looked into further.

## A player on a belt, moved in Create's order (branch `cs-belt-slope-lift`) in game on Dev `814d486`

Runs on 2026-12-03 on my own instance of the 814d486 harness (`HZ_ID=cs-belt-slope-lift`): the mod built and staged
with the tool of `sdk-814d486…`, a dedicated server in survival running it, and a survival client that joined it on a
headless Weston (GPU). Two rigs on a stone platform: a lone belt facing east rising 5 blocks at 45° (stone at the top,
level with the belt's top end), and a chain of a 5-long flat belt, a belt rising 5 and a 5-long flat belt, each with
its own creative motor. Positions were read from the client about every 50 ms; rates below are from those positions
(blocks a tick along x, and up), not from the velocity. Every row "After" is from the final build of this branch.

| Case | Before (base `cs-integrator-pin-814d486`) | After |
|---|---|---|
| Up the slope, 64 rpm (belt 0.133 a tick) | The old push: x 5.8 to 10 in 3.4 s (about 0.06 a tick), never off the ground | 0.19 a tick, never off the ground; onto the stone at the top with no stop |
| Up the slope, 128 rpm (0.267) | Not run | 0.25 a tick; about 0.27 into the air off the top (the slope's motion, `BeltMovementHandler.java:198`), lands on the stone |
| Down the slope, 64 and 128 rpm | Not run | 0.23 and 0.46 a tick, not lifted |
| Up the chain (flat, slope, flat), 64 rpm | Not run | 0.13, 0.19, 0.13 a tick; one or two reads off the ground at each join; no stop |
| Up the chain, 128 rpm | Not run | 0.25, 0.25, 0.27 a tick; lands on the flat belt after the hop off the slope |
| Down the chain, 64 rpm | Not run | 0.13, 0.23, 0.14 a tick, through both joins to the end |
| Slope onto a flat belt | Not run on base; on this branch before the contact fix, the player stopped on the flat belt's first block (a temporary debug log: no contact, as the slope's top end holds the player at 13/16 and the flat belt's start is lower there, so the exact support clip missed) | Carried on by the flat belt (`:80-86`: the belt in the player's own block carries) |
| Walking against the belt, centred and off-centre | Not run | On a flat belt the player gets along against it at 0.06 to 0.08 a tick. Walking down a slope that runs up, the player is held near its top (the motion set each tick, `:198`, and the belt's move) |
| The server's copy of the player | Not moved by the belt (only its client moved it) | Moved the same way (a temporary debug log on the server showed a carry up the slope each tick). Client and server positions read in pairs agree but for one tick of travel (the server is read just after the client); 0.3 off the middle standing, both pull the player to the middle together. Walking, the client does not pull the player to the middle and the server does (it does not read the player's input): 0.043 apart at 0.3 off, 0.26 apart at 0.65 off, and the client's position stands at its next packet. No line with "moved" in the server log over all the runs, and the client's positions never stepped back |
| A second player watching (both clients on Xvfb) | Not run | The rider seen climbing in 68 reads with no step back (steps of 0.2 to 1 block between reads, as the server's tracking sends them), `final_watcher_midclimb.png` |

0.65 off the middle with the feet over the stone beside the belt, the client finds no belt under its feet and does not
carry the player while the server does: the narrowed `entity_inside` row in API_GAPS.md. The player's health stayed at
20 over the final runs. Screenshots and position logs are in `/root/hz/shots/cs-belt-slope-lift/` (not committed):
`base_climb.png`, `base_top.png` (before), `final_climb.png`, `final_top.png`, `final_slope_to_flat.png`,
`final_watcher_midclimb.png`, `final_*.txt`, `pair_*.txt`, with the scripts that read them (`ride.sh`, `pair.sh`,
`rate.py`, `pair.py`).

Not run: Create itself for comparison (so the slope rates above the belt's speed, the hop at 128 rpm and the hold when
walking down an up-running slope are what Create's code does by my reading of it, not measured against Create), a belt
facing north or south, a cased belt, a mob on a belt, a player sneaking or in diving boots on a belt, and two clients
on one GPU compositor (with a second client running, the first stopped ticking, its main thread waiting on its
compositor, so the watched run used Xvfb for both).

## A copycat's new material lights at once (branch `cs-port-copycat-light-appearance`) in game on Dev `814d486`

Two runs on 2026-12-03 of the Linux build of Dev `dev-2026-12-02-814d486` (GPU: headless Weston, `weston
--backend=headless --renderer=gl`), each on a dedicated server (`hz_server_start`) with the client joined as a
survival player (`hz_join`), driven by the control socket. The light rows are from the first run, on the branch's
earlier build that also published an appearance, with the same light code; screenshots under
`/root/hz/shots/cs-port-copycat-light-appearance/`.
The connected-texture rows are from the second run, on this branch's head with no appearance published;
screenshots under `/root/hz/shots/copycat-panel-faces/`.

For the light rows, a sealed room of stone (11x7x11, air inside) so only block light was read; the copycat was
set with `/setblock` and given its material by a survival right click with the block item in hand. Glowstone
removes the material when wrenched, so each material was clicked onto an empty copycat. For the
connected-texture rows, the wall stood in the open on a stone floor at noon, built with `/fill` and `/setblock`,
and each side was shot from a few blocks away, looking at the panel's cell.

| Case | Create | Port |
|---|---|---|
| Glowstone clicked into an empty copycat panel in a dark room (`mouse right click`, survival) | `CopycatBlockEntity.updateLight` sets the material's light at once (`CopycatBlockEntity.java:116-119`) | The copycat's cell read block light `0` before the click and `f` after it, on the client, with no rejoin; the room lights up (`light_before.png`, `light_after.png`). The client asks the light again at its next tick, so a read in the same instant as the click still shows the old value |
| The wrench takes the material off again | `onWrenched` sets the base material, `updateLight` asks again | block light `0` again, no rejoin |
| The same click on a build without the client re-ask (control) | — | The copycat held glowstone (read back by `create_debug copycat`) but its cell stayed at the room's other glowstone's `a`; only after the client rejoined and its chunk was sent again did it read `f`. So the server's light edit alone does not reach the client's stored light |
| A 5x3 wall of framed glass at z=-9 with a copycat panel in the middle cell (`create:copycat_panel[facing=south]`), framed glass clicked in (`interact`, survival; `create_debug copycat` read it back), seen from the south | The glass draws its south faces, the side the panel's front is set back 13 px from; `CopycatPanelBlock.isIgnoredConnectivitySide` presents the material only to `facing.getOpposite()` (north) faces (`CopycatPanelBlock.java:100-101`), so the border around the panel's cell stays | The border around the panel's cell stays, as in Create (`south_glass.png`) |
| The same wall seen from the north | The glass draws its north faces, flush with the panel's back, so the material joins them and the glass draws no border toward the panel's cell | The border around the panel's cell stays (`north_glass.png`): the appearance mask names the panel's sides that face the drawn block, not the drawn face, so any side that joined here would also join from the south. The port publishes no appearance (`API_GAPS.md`) |

Not run: a copycat step's material (the port publishes none, as for a panel); a copycat beside a casing; a
copycat on a moving structure; a second client.

## The pin moved to Dev `814d486` (branch `cs-integrator-pin-814d486`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486` (headless Xvfb, software Vulkan, driven by the control socket), the mod built by `cargo sunrise-mod run` with the tool of `sdk-814d486…` and Create 6.0.10's jar by its pinned sha512. A new creative world on a stone platform at y 99.

| Case | Result |
|---|---|
| A world loads | Loads; first frame after 4.8 s. The log has `couldn't bind fluid tag c:tea: missing required member` twice, which I did not check against the old pin. No panic |
| A kinetic network turns | Creative motor, three shafts and a cogwheel: speed 16 on the cogwheel, network of 5 |
| A fan pushes the player | Motor onto an encased fan facing east, the player at the fan's front: pushed east once, smoothly (velocity 0.038 falling to 0.007 over two seconds, 22.68 to 23.42 in 1.7 s), the same on two tries. Not compared with the old pin or a second push: no build of main on this SDK |
| A belt carries the player | An 8-long belt at 64 rpm: the player standing on it is carried to the end of the belt (x 2.97 to 0.03 in about 1 s) and stops there |
| A turntable carries the player | At 16 rpm: standing at its middle the player's yaw turns 37° every 0.3 s; standing at its edge (x 33.04) the player is carried round (z 17.5 to 17.13, x 33.04 to 32.95) until its middle is on the turntable |
| An ejector launches the player | Weighted ejector facing east with a motor at 16 rpm, a redstone block beside it: the player goes from x 40.5 to 41.78 and lands. The launch is short (the ejector's default range); the arc and the set position were not recorded |
| A potato cannon hits | A zombie with no AI 8 blocks away, three shots: health 19 to 13.1 to 7.2 to 0.2 (the cannon's damage per hit) |
| A train runs A to B | A 7-block carriage assembled at a station, sent to a second station 18 blocks along: the second station reports the train present (`p: 1b`). Screenshot `shots/pin-814d486/train_at_b.png` |

The tool of the old pin staged the game without the built-in packages the new executable exports (`sunrise_controllers`, `sunrise_video_plus`, `geckolib`) and the game refused to start; the tool of `sdk-814d486…` did the same, and I copied `runtime/sunrise-native-mods/*` from the SDK cache into the run's `app/sunrise-native-mods` by hand before starting the staged game. A `cargo sunrise-mod run` that does not do this cannot start the game on this build.

Not run: a fan pushing a player on the old pin to compare, a second player, an arm, a press, a deployer, drills or saws throwing a player, a train running a mob over, the crusher, the nozzle on a fan, the chorus potato, the cardboard sword, the worldshaper, a seat or a cart on fire.

## Carried block entities drawn by their own renderers (#737, row 26) in game on Dev `814d486` (branch `cs-port-detached-be`)

One run on 2026-12-03 of `dev-2026-12-02-814d486`: a dedicated server (`hz_server_start world`) with a survival player who is server op, joined through `/root/hz/hz814.sh` with `HZ_ID=cs-port-detached-be`, headless Weston on the GPU (Vulkan, Intel BMG G21, Mesa 25.0.7, 1280×720). The mod staged by `cargo-sunrise-mod-814d486` from the branch.

The structure: a mechanical bearing facing north on a stone platform at y 102, its blocks super-glued, a creative motor at 16 rpm through one shaft turning it (`/create_debug speed 0 102 1` reads `-16 rpm`). It carries a vanilla chest (a diamond sword and a golden apple in slots 0 and 5), an oak sign (`/data merge block 0 101 -1 {front_text:{messages:["Hello Create","on a bearing","",""]}}`), a blue banner, a depot with an iron ingot, and a one-block window fluid tank with 1000 mB of water (a water bucket right-clicked on it).

| Case | Create | Port |
|---|---|---|
| A bearing carrying a chest, turning | the chest is built from the block's own update tag and drawn closed by `ChestRenderer` (`ClientContraption.readBlockEntity`, `Contraption.getBlockEntityNBT`) | the chest draws closed in every frame (`shots/cs-port-detached-be/clean_01.png`, `final_00.png` to `final_15.png`) |
| A sign with text, turning | `SignRenderer` draws both lines from the carried tag | both lines draw on the spinning sign (`shots/cs-port-detached-be/sheet_t2.png`, from a sign carried alone at 16 rpm) |
| A banner, turning | `BannerRenderer` draws the pole and flag | the blue flag and pole draw (`clean_01.png`, `final_05.png`) |
| A depot holding an ingot, turning | the depot's item is drawn from its carried slot | the depot and the iron ingot on it draw (`final_06.png`) |
| A window tank, turning | the window shows the carried level | the copper tank and its water window draw (`final_00.png`); the drawn level is still the eased one (`draw_carried` returns `fluids::client::easing` unchanged), and a full tank shows no step over the frames (`sheet_ease.png`) |
| The bearing stopped | the blocks go back turned by the quarter and are drawn by the world | the five blocks return to the cells a quarter turn away and draw in the world (`clean_stopped.png`); the sign keeps "Hello Create"/"on a bearing" and the chest its two stacks (menu slots 300 and 305) |

Not drawn by the game's renderers: Create's own carried block entities (a depot's item, a tank's fluid, a belt) still go through the mod's own `Subsystem::draw_carried`; only blocks that are not Create's go to `BlockEntityDrawContext::block_entity`.

An earlier take of this run set the sign's text with `sunrise-ctl signedit` and saw an empty sign carried; `/data merge block` writes the same data and the text then rides and comes back, so the blank sign was the harness's editor path, not the carry.

Not run: another mod's block entity on a contraption (none is installed), a chest's lid animating while carried, a carried sign on a train carriage, a banner with patterns (the `/give` component list for `minecraft:banner_patterns` came back empty in this build, so the banner rode plain).

## Fire on non-living bodies and the turning collider push (branch `cs-port-pin-fixed-entries`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486` through `/root/hz/hz814.sh` instanced as
`HZ_ID=cs-port-pin-fixed-entries` (headless Weston on the GPU, 1280x720), the mod built by
`cargo-sunrise-mod-814d486` and staged by `hz_stage`. The fire case ran in a creative single-player world; the two
collider cases ran on a dedicated server (`hz_server_start`, `hz_join`) with a survival player. The rigs were stone
platforms in the air (y 149 to 199), built and driven with `/setblock`, `/summon`, `/tp` and `/create_debug glue` from
the control socket and the server console.

| Case | Result |
|---|---|
| A boat and an arrow in front of an open lava pipe | A mechanical pump at 1 rpm, its back in a one-block lava well, its front an open end. Its tank held 164 of 1000 mB and no lava block was in front (`execute if block … lava` failed). The boat's `Fire` was 57 and the arrow's 60 after 0.35 s, then 58 and 56 after 1 s: the open pipe lit both, as Create's `LavaEffectHandler` ignites every entity that isn't fire immune. Both were made `Invulnerable` to keep them alive for the read; a boat and an arrow without it burned away within a few seconds, the boat leaving its item. Screenshots `shots/cs-port-pin-fixed-entries/fire-open-lava-pipe.png` and `fire-open-lava-pipe-clean.png` |
| A turning mechanical bearing into a zombie and a survival player | A mechanical bearing at 16 rpm with a three-block arm held by super glue (plain stone did not join the structure; the glue did), on the dedicated server. A no-AI, invulnerable zombie 2.5 blocks from the axis: server position x -32.0 to -35.81, z -14.5 to -16.73 over 4 s. The survival player standing in the arm's path at x -32.0: -32.0 to -32.43 and z -14.5 to -16.61; an earlier spot at x -36.7 moved to -36.46. The zombie is moved by the server; the player move is the client's own prediction of the shove, which is what the API's `Collider` doc describes. Screenshots `push-bearing-1s.png`, `push-bearing-3s.png`, `push-player.png` |
| An elevator pulley lifting a standing player | Elevator pulley at -16 rpm, a glued 3x3 platform with a redstone contact facing the column, one column contact at y 159, assembled by a right click with an empty hand. Powering the upper contact lifted the survival player from y 156.0 to 160.0 in steps of 0.43 to 0.62 a read and stopped at 160.0 with no overshoot: 156.0, 156.43, 156.94, 157.56, 158.06, 158.56, 159.06, 159.56, 160.01, 160.0, 160.0. Screenshot `elevator-lift.png` |

Not run: the same cases on the old pin (no ba1f24e build of this branch), a projectile other than an arrow, a turning
gantry or train carriage shoving a body (only the mechanical bearing), and a passenger or the down trip on the
elevator.

## `/create debuginfo` (row 35, PR L) in game on Dev `814d486` (branch `cs-port-debuginfo`)

One run on 2026-12-03 of Dev `dev-2026-12-02-814d486`, the mod built with `cargo-sunrise-mod-814d486` and staged by
`hz_stage`, Create 6.0.10's jar by its pinned sha512, driven by the control socket. Single player: a creative world
under the instance's headless Weston (Intel BMG, GPU). Dedicated server: `hz_server_start hz_debuginfo_srv` with the
staged app as engine, and a client joined with `--server` as a survival player.

| Case | Result |
|---|---|
| `/create debuginfo` in single player | The chat shows "Collecting debug information..." and "Debug information has been copied to your clipboard." (the second in lime); `shots/cs-port-debuginfo/singleplayer_weston.png`, `singleplayer_x11.png` |
| The report on the clipboard, single player | `Client Info` and `Server Info`, each with Create 6.0.11-0.1.0, Minecraft 26.3, Sunrise 0.1.0 and Other Mods: Sunrise Controllers 0.1.0, Video+ 0.1.0, GeckoLib 5.0.0; saved as `shots/cs-port-debuginfo/singleplayer_report.txt` |
| `/create debuginfo` as a survival player on the dedicated server | The same two chat lines; `shots/cs-port-debuginfo/dedicated_survival_x11.png` |
| The report on the clipboard, dedicated server | The same `Client Info`; `Server Info` lists only GeckoLib, because the other two packages are the client's (the API's package list for each side); `shots/cs-port-debuginfo/dedicated_report.txt` |
| `/create debuginfo` from the dedicated server's console | vanilla's "A player is required to run this command here" (`permissions.requires.player`), nothing sent; the review replaced the earlier line, not re-run in game |

How the clipboard was read: the harness's Weston is headless and has no seat, so `wl-paste` refuses it ("the
compositor does not seem to implement seat"), and the game's clipboard backend (arboard) falls back from Wayland
data-control to X11, where the session has no `DISPLAY`; the copy cannot be checked there, and Create's chat line does
not look at the result. For the readback the same staged client ran under Xvfb (`DISPLAY=:77`, llvmpipe) and
`DISPLAY=:77 xclip -selection clipboard -o` printed the report. The chat there shows "copied" above "Collecting";
Create shows the server's line first, because here the server's chat line is delivered after the payload.

Checks on this branch: `cargo-sunrise-mod-814d486 check` and `build` pass, the built `.smod` reads `made for`
`814d486a73`; `cargo +1.99.1 fmt --check`, `clippy --all-targets -- -D warnings` and `test` pass in `create/`
(462 glue tests) and in `create/src/engine/` (1282 engine tests); `tools/create-data`'s fmt, check, clippy, tests
(60) and `registry --check` pass.

Not run: a second player running the command at once, and `/create debuginfo` on a server whose client has no Create
(the payload is simply missed).

## What a client keeps per level, sent when a player enters one (#731) in game on Dev `ba1f24e` (branch `cs-integrator-entered-level`)

| Case | Create | Port |
|---|---|---|
| A player comes into a level (a portal, a teleport, a respawn) | block entities sync with the chunk, so the client has them in any level | Arms and ejectors, display tubes and boards, running presses, deployers, depots, belts, fans and redstone links and levers are each sent through `player_entered_level`, the same function as on join. Nixie tubes beside a powered block in the Nether show their number after a walk through the portal from the overworld (`shots/entered-level/after_nether.png`) |

A creative motor on an encased fan facing east in the Nether, an apple held in place (`NoGravity`) at the fan's front, read for its position after 4 seconds:

| Where | Apple |
|---|---|
| Nether, after walking in through the portal | pushed east, 58.5 to about 61.1; the air-flow particles show (`shots/entered-level/fan_nether.png`) |
| Overworld (no fan), after walking back | stays at 58.5 |
| Nether again, after walking in through the portal | pushed again, 58.5 to about 61.1 |

The apple was pushed by the fan after each entry; I did not test the player being pushed by the air.

Not run: an arm, press, deployer, belt with an item, or a powered redstone link (none was set up, kinetics take long on this rig); a respawn in another level; and a before and after of the nixie tubes (the build without this change was not run, so I cannot say they were missing before). The depot had no item. Only the nixie tubes were seen.

## A train straddling a portal, seen from each level (#727) in game on Dev `ba1f24e` (branch `cs-integrator-straddling-draw`)

| Case | Create | Port |
|---|---|---|
| A player who walks through the portal (or `tp`s between levels) while a train stands straddling it | the carriage is drawn on both sides (every client knows every train, `GlobalRailwayManager.playerLogin`, `AddTrainPacket`) | Before the fix: an empty carriage in the new level, both ways, though the server had a pose for it in both (temp log: client `carriage_now` returned None right after arriving in the Nether). It was sent only on join and on train events. After the fix (the `player_changed_dimension` and `player_respawned` hooks send the level's trains whole to the player, as `player_joined` does; first made as per-tick polling in `31e6ff0d`, replaced by the hooks in the next commit): the Nether shows the carriage after a `tp` through the portal from the overworld, and the overworld shows it after the way back (`shots/straddling-draw/hook_ne.png`, `hook_ow.png`) |
| A 7 block carriage (bogeys 6 apart, wool of a colour per block, a tank, controls, a seat) stopped straddling at N5, then one block further at N7 | each level draws its side | Overworld 4 then 3 blocks, Nether 3 then 4: 7 together, none twice, none missing, the carriage a block further each time |
| The seam | a purple stained glass block (`CarriageClientContraption.getRenderedBlocks`) | A temp log showed the seam block made (`glass=true`, offset 3,1,0) on loading into the Nether. In the screenshots I could not see it against the portal and its frame, so the glass is not confirmed by eye |

Not run: the train facing the other way (a train that came back from a station further on faced the other way and sat whole in the Nether, so it did not straddle); a train driving through with the camera on it (the captures missed it); a player in the Nether when the train arrives (the capture showed a train that was already there); the overworld-side seam. After a quit and load, routes across the portal were gone until the portal track was laid again (the link was dropped by my own edit of the Nether frame, not tried again). No unit test: the hooks have no seam in the glue's tests, the walk through the portal is the check.

## A station's train for its comparator (#729) in game on Dev `ba1f24e` (branch `cs-integrator-present-train`)

| Case | Create | Port |
|---|---|---|
| A comparator reading a station, a train arrives and leaves | `StationBlock.getAnalogOutputSignal` reads `trainPresent`; the block entity notifies when it changes | Overworld, two stations on one track: 15 when the train arrives, 0 when it leaves, at each station. Nether, two stations: 15 on arrival at the second, 0 when it left again |
| The change is noticed without the train reaching or leaving a station | `StationBlockEntity.tick` compares `trainPresent` every tick | `Railway::present_changes` compares each station's answer to the last one each tick, so a derail, an unbind or a nearer train also update the comparator (engine test only) |

An earlier note said a comparator beside N5 read 0 with the train stopped there. That comparator faced the wrong way: a comparator reads the block it faces, not the one behind it. Faced right, the Nether reads as the overworld does. A freshly placed comparator reads 0 until its input changes, as in vanilla.

Not run: the station screen showing an arriving train as imminent, and disassembling at a station after a portal crossing. The rig world's trains were derailed after the world was copied and loaded (all three read `derailed`), so the checks used trains assembled in the session.

## Tank level easing (#721) in game on Dev `ba1f24e` (branch `cs-integrator-tank-easing`)

| Case | Create | Port |
|---|---|---|
| Window tank filled by a bucket (1000 mB), 14 screenshots about 0.07 s apart | the surface rises by halves each tick, no jump | the window goes from empty to a thin line of water over the frames, no jump (`shots/tank-easing/ease_00.png` to `ease_13.png`); the steps are too small to read per tick |
| Tank formed (a second tank placed) | `ForceFluidLevel` is sent when a tank is formed | the tank data carries `ForceFluidLevel` (1 and 8 on two tanks formed in the world), seen in `data get` |
| A full tank broken and an empty one placed at the same spot | starts at its fill | empty in the first frame and stays so (`shots/tank-easing/replaced_00.png` to `replaced_05.png`); unit test `a_tank_replaced_at_the_same_spot_and_size_starts_at_its_fill` |
| A second tank placed on a full one | forming does not ease | shows its half fill in the first frame (`merge_00.png`, `merge_05.png`) |
| Mechanical bearing (motor below, redstone block) carrying a window tank, assembled and turning | the tank draws and turns with the structure | draws and turns, window not blank or frozen (`bearing_00.png`, `bearing_03.png`); the bucket fill before assembling was not confirmed by `data get`, so how much water it carried was not read |
| Filled tank (8000 mB) in the world loaded again | shows its fill at once | shows water in its window after the load (`join_full.png`, taken about 20 s after join, so the first frame was not caught) |
| A structure carrying a tank is kept again once the tank settles | the contraption is not redrawn every tick | bearing carrying a window tank, assembled and turning: the keep decision logged once, `easing=false`, then no more draws (the tank was full before assembling, so it was never easing). Unit test `a_carried_block_is_easing_only_while_its_tank_is` (a flywheel or engine never counts as easing, a tank only until it settles). A bearing's carried tank cannot be changed in game (no interface engages it), so that path is covered by the unit test only |
| Cart carrying a window tank, a flywheel and a portable fluid interface, parked at a stationary interface fed by a pump from a source tank (8000 mB, drains about 330 mB a second) | the carried tank's level eases after each sync and then settles | with a temporary log of `p.easing` at each recording of the structure: `easing=true` for 3 recordings after each sync, then `easing=false` until the next one (cooldown), repeated each time; the flywheel never made it true. The structure is still recorded every tick, because the carried interface is an actor, so "kept again" shows in the flag, not in the recording count |

Not run: the boiler gauge (the shared chase is unit tested), a bearing carrying a spout or an engine.

## A powered interface on a train carriage (#724) on Dev `ba1f24e` (branch `cs-integrator-powered-interface`)

| Case | Create | Port |
|---|---|---|
| Powered stationary interface in the first block ahead of a carried one, an unpowered one in the second | `getStationaryInterfaceAt` returns null for a powered one, so `findStationaryInterface` goes on to the second | unit test `a_powered_stationary_interface_is_passed_over_for_the_next_one`: the carried interface pairs with the second. The cart path (`interface_at` in `actors.rs`) already passes over a powered one, so only the train search changed |

Not run: in game (the unit test and Checks only).

## A fluid interface on a train carriage (#719) in game on Dev `ba1f24e` (branch `cs-integrator-fluid-interface-carriage`)

| Case | Create | Port |
|---|---|---|
| Train parked with a tank carriage and a portable fluid interface, a stationary interface with a pump and a source tank | the interface engages and the pump fills the carried tank | engages; the source went 2856 to 560 mB in about 16 s and then to 0, the drawn tank holds water (`shots/fluid-interface-carriage/train_drain_13.png`). Before the fix a carriage's fluid interface never connected |
| Stationary interface placed next to the carriage's interface (no gap) | n/a | did not engage; it engaged with one block of gap (the lookup is `centre + 1.85 * facing`), as the item interface does |
| Pump reversed (motor facing south) on the train | the carried tank drains into the source | not shown: the source stayed 0. A temporary log in `pfi_offer` was never hit during the run, so the pump never asked the interface for fluid: it is the pump or network side, not the engagement. The cart drain case was not re-run |
| Item interface and fluid interface on a carriage | each meets its own kind | unit test `a_carried_interface_finds_the_stationary_one_of_its_own_block` |
| Two stand-ins of one carriage (either side of a portal) after a tank changed | each sends the change once | unit tests `each_entity_showing_a_structure_sends_a_change_once` and the cooldown test; a carriage going away takes its per-stand-in state with it in `prune` (the shared mark dies with `retain_storage`). Not run across a real portal |

Not run: the `can_transfer` log on the cart; drain on the parked cart; a real portal.

## Carried tank data sent as it changes (#717) in game on Dev `ba1f24e` (branch `cs-integrator-carried-data-sync`)

| Case | Create | Port |
|---|---|---|
| Minecart contraption (fluid tank and portable fluid interface) parked at a stationary interface fed by a pump from a source tank; shots of the tank's window while it fills | the carried tank's fluid rises on the drawn cart | source 5000 mB to 0 in about 20 s; the window goes from a thin line of water to nearly full (`shots/carried-data-sync/fill_00.png`, `fill_15.png`) |
| The same full tank left alone, 20 s apart | nothing is re-sent | window unchanged in `full_idle_a.png` and `full_idle_b.png`; the `Rev` was not logged, so flicker was judged by eye only |
| Pump reversed with the cart parked and re-driven into the interface | the carried tank drains | the source stayed at 0 and the window stayed full (`drain_00.png` to `drain_15.png`): not shown. Whether the pump pulling from the interface is a port gap was not traced |

Not run: a train carriage with a tank (a fluid interface on a carriage never connects: `glue/trains/cargo.rs` `tick_interfaces` only matches the item interface, on `main` too); the cart engaging a stationary interface when it was already parked before the pump had fluid (it did not; it engages on arrival); the fill pass while driving through (it engaged on only some of the passes).

## One renderer for moving structures (#696) in game on Dev `ba1f24e` (branch `cs-integrator-one-renderer`)

| Case | Create | Port |
|---|---|---|
| Parked carriage draws blocks and block entities (chest, tank with water, nixie, drill, deployer, controls, bogeys) | drawn by the contraption renderer | draws, lit by day and by sea lanterns (`shots/one-renderer/at_a3.png`) |
| Carriage parked at the far station | drawn | draws, wheels on the rails (`at_b.png`) |
| Reload of a saved world | no block displays | zero `block_display` entities after reload; carriage draws again |
| Ridden A to B and back (seated), `go B` after exit at both stations | rider travels with the train | seat and rider moved 54.5 to 196.5 in ~15 s, back to 54.5 in ~20 s; same on `main` was not compared because my rig left its train at B |
| Player and pigs inside the 16x16 stand-in box next to a parked carriage | n/a | pigs not pushed; player walking in stopped only at the carriage's own collider (z 201.3) |
| Large carriage 10x3x3 stone, controls, seat | drawn | draws (`large.png`) |
| World saved on `main` with a train, loaded on the branch | drawn | zero `block_display`; carriage draws as on `main` (`om_loaded2.png` against `om_main.png`, same picture) |
| Nobody seated, `go`: train leaves and a player on the roof rides along | the stand-in carries riders | with the stand-in saved: left at once, stand-in and roof rider moved 193.5 to 51.5 together; with it unsaved the train never left |
| Chest minecart with a plank and a `mechanical_drill[facing=east]` glued on it, assembled by a powered assembler, run over a straight, an ascending rail and a curve, two stones in the drill's line | Cart draws with its blocks and follows the rails | Drew and followed straight, slope (y 149 to 150) and the curve to z 203.4 (`shots/one-renderer/cart_00..30.png`); no jitter seen. The drill did not break the stones, and neither does `main` on the same rig (the drill has no rotation source), so that is a rig fact |
| Minecart contraption's rider is 16x16: crosshair on a block 2 blocks behind the moving cart's rail, on a pig behind it, on a pig beside it (cart frozen mid-run at x 74.4, rider alive) | rider is 1.0 | `looking-at` hits the gold block (4.1 away), the far pig and the near pig, never the rider (`shots/one-renderer/rb_block.png`, `rb_mob_far.png`, `rb_mob_near.png`) |
| Attack the near and the far pig from the same spot | mob takes damage | both health 10 to 9: the rider's box takes no swing. The 1.0 size was not run for comparison |
| Train with controls east and west, seat: sit, click the west controls, hold W 4 s, on `main` `b495a777` and on the branch | W drives the train | seated and "Now controlling: Unnamed Train" (`main_ctl_1.png`), stand-in stays at 193.52 on `main` and on the branch: not the branch; whether `ctl key w` reaches Create's controls is not settled |

Not run: levers and wheels (controls engage, "Now controlling", but W held 5 s did not move the train under `sunrise-ctl`; main behaves the same under the control tool), inverted controls, portal, minecart and its drill, doors, culling at the screen edge, light in a tunnel, synced size of the large carriage.

## The railway as world data (#711) in game on Dev `ba1f24e` (branch `cs-integrator-railway-world-data`)

| Case | Create | Port |
|---|---|---|
| Train sent A to B over 610 blocks of track, player teleported 1500 blocks the other way at once (route chunks unloaded, checked with `execute if loaded`) | the train runs on and arrives | Train at B after 32 s. The same run on `main` (separate world, same build): after 243 s the train was at neither station and its carriage entities were still at the start (x 51.5), so it was stuck |
| Quit with the train mid-route (neither station holds it, player far away), reload | it still arrives | Train at B after the reload |
| World saved on main with a train standing at A, loaded on the branch | the train is there once | Train at A; sent to B it left A empty (one train); reloaded twice more, one train each time |
| World saved on `main` with a train in the Nether (station names NA, NB) and the player logged out there, loaded on the branch | the train is there with its names | One train at NA; `go NB` found the name and the train arrived at NB; after a second quit and load, one train at NB and the names still worked |
| Player seated on the carriage, train ran to A, quit and reload | still seated | Same seat (vehicle at the carriage's seat position, x 54.46), train at A |

Not run: cargo changed on a parked train then reload (the control tool has no way to open a carriage's chest, and an interface rig was not built); a portal crossing with riders (covered on the portal branch before this merge). The first 60-block try of case 1 was too short to tell and is not counted. A main run once closed its server after the teleport ("entity pass is lifted"); not seen on the branch.

## Portal tracks (#294) in game on Dev `ba1f24e` (branch `cs-integrator-portal-tracks`)

| Case | Create | Port |
|---|---|---|
| Far end laid in a world where the far level was never loaded; forced chunk released after | link at once | Link at once; `forceload query` empty afterwards |
| Train A to B across the portal (no rider) | the train crosses | Train present at B in the Nether |
| Bound pair and train after quit and reload | kept | Both ends `turn=true`, train 1 present at B |
| Exit blocked | a chat line says why, the track is removed | `Cannot place portal track:` / `Target location blocked`, track destroyed |
| Seated player crossing (yaw 90 before) | `dismountPlayer` puts them off on the far side, they sit again, `train_portal` is awarded | Rode to the portal, crossed, was seated again on the same seat at the far end, yaw stayed 90, `train_portal` awarded (`advancements={create:train_portal=true}` passed) |
| Mob on the second seat (pig, leashed to the player, seated before assembly) | crosses with the seat and sits again | Crossed A→B and B→A, each time `sit_entity` returned true on the far side |
| Train after the crossing | arrives whole at B | Arrived at B only when the overworld chunks near the portal were loaded (see below) |

Train stops short with its rear still in the overworld when no one is near the overworld end (the train is ticked by the chunk column it is in, which was unloaded); after `forceload add` there it reached B. Not changed here. Not run: quit with a link pending then reload, the train drawn on both sides mid-crossing (a train is not an entity, the control tool showed nothing).

## Curved track keeps its block entity (#706) in game on Dev `ba1f24e` (branch `cs-integrator-track-has-be`)

| Case | Create | Port |
|---|---|---|
| Two straight tracks joined into an S curve (24 by 8), then quit and load the world | the curve is still there | Curve (`fake_track` blocks, 17 of them) and both end tracks present after loading |
| A train from A to B over the curve after the reload | runs | Assembled, `go B` over the curve, train at B |

Not run: a curve joined before the fix on an old save; the first attempt at 16 by 8 was refused with "Turn too sharp", as Create's limit says.

## Package tooltip (round 3) in game on Dev `ba1f24e` (branch `cs-integrator-postbox-tidy`)

| Case | Create | Port |
|---|---|---|
| Hover a package with an address and contents: inventory, creative tab, chest | address in gold, first three stacks, "and N more..." | Not seen: the control tool's screenshots draw no mouse cursor, so no hover tooltip could be captured. The package was given and shown in the creative screen and hotbar. |

Checks (fmt, check, clippy, tests, mod build) are all 0. The tooltip's lines are covered only by the unit test of `package_lines`.

## Click predictions that wait for the server's answer (round 3) in game on Dev `ba1f24e` (branch `cs-integrator-predict-answers`)

| Case | Create | Port |
|---|---|---|
| Crank: wrench sneaking | dismantles | block removed |
| Crank: empty hand, stone sneaking, wrench | turns once, nothing placed | crank stays, nothing placed above; the turn itself was not read |
| Valve handle: dye | recolours | `copper_valve_handle` became `red_valve_handle` |
| Valve handle: empty, wrench, adventure | turns / nothing | block kept; sneaking wrench removed it |
| Toolbox: sneaking empty hand | nothing, no menu | no screen |
| Toolbox: empty hand | opens menu | container screen opened |
| Toolbox: dye | recolours | `brown_toolbox` became `red_toolbox` |
| Pulse repeater: click | toggles `inverted` | toggled |
| Pulse repeater: sneak, adventure | no toggle | no change |
| Pulse repeater: wrench | rotates | `facing` north to east |
| Powered latch: click / sneak / wrench / adventure | toggles / none / rotates / none | same |

Not run: analog lever red dust at max and min and the wrench toggle (dust is not visible through the control tool; clicks sent no error and the block was unchanged); the crank's rotation; a powered latch held by inputs letting the held item be used; a held item with the block in hand while sneaking on the valve handle.

## Client state reads (round 3) in game on Dev `ba1f24e` (branch `cs-integrator-client-state-reads`)

| Case | Create | Port |
|---|---|---|
| Creative motor, shaft, speedometer, stressometer on a line | kinetic network forms, gauges read | shaft and gauges joined the network (source set); speedometer reads 16 rpm (`Gauge` 0.24 / 16), stressometer capacity 262144 |

Not run: a value box and a valve handle on this build (the refactor is mechanical and Checks are green); gauge needle drawing was not screenshotted.

## Postbox menu (#294) in game on Dev `ba1f24e` (branch `cs-integrator-postbox`)

Runs on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.11's jar by its pinned sha512; the mod is `create/` of this branch, with the generated `menu/package_port.json`. A creative world, the packages tried in survival. Screenshot: `/box/shared/create-sunrise/port-294-2026-12-02/shots/postbox/open.png`. Compared with `PackagePortMenu`, `PackagePortScreen`, `PostboxBlockEntity` and `PackagePortConfigurationPacket` in Create's Java at `b62e837`.

| Case | Create | Port |
|---|---|---|
| Right click a red postbox | The menu opens with 18 package slots over the inventory, the model opens | The screen opens with the address header and 18 slots in two rows; block state `open=true` |
| A package shift-clicked in, taken out by click, put in the inventory, shift-clicked in again, screen closed, reopened | One package, where it was left | Server inventory plus port held 4 the whole time (`clear @s ... 0` read 4, then 3 with 1 in the port); reopened with the package in slot 0 |
| Close with Esc | The postbox shuts | `open=false` after the close |
| Break a postbox holding one package | The package drops once | One `create:cardboard_package_12x12` item and one postbox item |
| Settings edit (address, mode) and a close with nothing changed | The packet returns early when nothing changed | The three changes of `client_message` (unchanged returns, range 20, no spectators or adventure players) compile and pass Checks; the edit itself was not driven in game |

Found, then fixed: while the glue opened the menu itself (`player.open_menu`), the client's main inventory showed copies of the hotbar stacks 18 slots further on after every open (the server's inventory was right). The schematic cannon and table, which the game opens itself through `ModContainer.menu`, did not do it, because their template is `minecraft:barrel`. The postbox and frogport are now declared on the barrel too (`create-data` `blocks.rs`), their use handler returns `None` so the game opens the menu, and the ghosts are gone (hotbar 0, 1 and 4 held, the main inventory stayed empty across opens, shown in `shots/postbox/native-open.png`). Checked on that build against the waxed copper grate they had before:

| Case | Port |
|---|---|
| Light through a postbox, a frogport, a waxed copper grate and a stone block between a glowstone and a measured cell (`sunrise-ctl light`, in a stone tunnel) | `edc` (14, 13, 12) for the postbox, the frogport and the grate, `000` behind stone: light passes as before |
| Torch and oak sign placed on the sides of a postbox and a frogport (sneaking, as Create's blocks use the click) | A wall torch holds on the postbox's west and east faces and the frogport's west face; a wall sign holds on the frogport's east face. The postbox's east face was already taken by a torch, so a sign there was not tried |
| `waterlogged=true` on a postbox | State kept (`waterlogged=true`); a water bucket aimed at the top of a postbox or frogport placed water above it, not in it, as with a block Create does not let hold water. The frogport has no waterlogging in Create (its `default_states.json` row is empty) and now has none |
| `open` on a postbox while a player has the menu open | `open=true` while open, `open=false` after Esc, set by the game |

Changes beyond the merge: the postbox and frogport on `minecraft:barrel` in `create-data` with their regenerated data (from `b62e837`; the frogport now carries the barrel's `facing` and `open`, never read) and a use handler that returns `None`; the generated `package_port.json` from `create-data compile` (only that file of its output; the rest of what it writes differs from the committed data and was not committed); in `port_screen`, `client_message` returns when address and mode are unchanged, accepts within 20 blocks and refuses spectators and adventure players (`Player::game_mode` was readable), and `open` returns when the menu is refused.

Sneaking and off-hand clicks (empty hands, a package in hand, on both blocks): the postbox and frogport answer `Fail`, as Create's `PASS_TO_DEFAULT` opens nothing; nothing opened with a sneaking click, empty or with a package. `open`: with the glue's write disabled, the barrel template left `open=false` while the menu was open, so the game does not drive it and the glue's `set_postbox_open` (write and sound) is kept; the sound itself was not heard (headless).

Also run: a stone block by click and by shift-click is refused (carried stays, port unchanged); a package shift-clicked from the inventory lands in the first free slot.

Not run: the open and close sounds (headless); two viewers at once (one client only); a disconnect with it open; a funnel or a train moving packages while the menu is open; the frogport head; the clipboard click; editing the address (the typed text did not reach the screen's field through `sunrise-ctl`).
## Belt passengers (#294) in game on Dev `ba1f24e` (branch `cs-integrator-belt-passengers`)

One run on 2026-12-02 of Dev `dev-2026-11-26-ba1f24e` (headless, `cargo sunrise-mod run`): three 8-long east-facing flat belts at 16 rpm from creative motors, built while `tick freeze`d; pigs and a `NoAI` cow summoned on them. The first build of this branch carried no mob at all: the port turns an empty belt only when it holds items, and the passengers map is made by that turn, so an entity on an empty belt never joined. Create ticks every belt every tick. Now a passenger on a turning belt opens the map and keeps the belt turning (`Passengers::open`, `controller_turn`).

| Case | Create | Port |
|---|---|---|
| Pig on an empty belt | Carried at the belt's speed | Moved west 0.83 per second from x 5.77 to 0 (same as main) |
| The same pig with a cow standing in front of it | `transportEntity` zeroes its motion while the cow blocks | Stopped at x 4.6 behind the cow and stayed for 6 s |
| The cow removed | It carries on | Moved again, 4.57 to 2.47 in 3 s |
| A pig on the belt | `addEffect(MOVEMENT_SLOWDOWN, 10, 1)` | Slowness, amplifier 1, duration 10, no particles or icon |

Not run: a belt wrench-split with a mob on the first half, a connector lengthening it with a mob riding, a slope, a mob carried off the end (the 2 and 4 tick coast), a player blocked by a mob, and the cased belt.

## Belt collision by rider (#294) in game on Dev `ba1f24e` (branch `cs-integrator-belt-collision`)

One run on 2026-12-02 of Dev `dev-2026-11-26-ba1f24e` (headless, `cargo sunrise-mod run`, control socket), Create 6.0.10's jar by its pinned sha512, main merged. Three 6-long east-facing belts at 16 rpm from a creative motor: flat (z 15), rising slope (z 25) and flat cased (z 35); positions read with `sunrise-ctl state` and `entities` every few ticks. Screenshot: `shots/belt-collision/belts.png` in the work folder.

| Case | Create | Port |
|---|---|---|
| Player standing on the flat belt | `BeltBlock.entityInside` joins it, `BeltMovementHandler.transportEntity` carries it at `speed / 480` | Moves 0.0333 per tick, on ground, y 149.812 every tick, no steps back (4.5 to 3.63 over 25 samples) |
| The same sneaking | `entityInside` returns for a sneaking player (not carried) | x unchanged over 40 ticks |
| Player in copper diving boots | `DivingBootsItem.isWornBy` (`BeltBlock.java:194`): not carried | x unchanged over 40 ticks; the same player without the boots moves 1.43 in 40 ticks |
| Cased flat belt | Whole outline for a rider | Carried at the same 0.0333 per tick, y 149.812, on ground |
| Rising slope, player from the upper end to the foot | Carried down, standing on the slope outline | Smooth descent (y 153.0 to 149.8) at the belt's speed, one one-tick on-ground blip at x 2.66; no rubber-banding |
| Pig set down on the flat, the cased and the sloped belt | Carried by `transportEntity` | Carried at 0.0333 per tick on all three; set down on the slope's upper end it walks down |
| Pig in copper diving boots on the flat belt | Not carried (`entityInside` returns) | **Was carried on the author's head** (the boots test only decided who joined the passengers, not who was moved); now stays at x 4.5 for the whole run |

Not run: a second client (rubber-banding was looked for only on the local player, in one client), vertical belts and their endings, a belt that stops under a mob, belt slicing under a rider, full cardboard armour, a flying player, the collision height compared for rider and non-rider at a slope's upper end.

Integrator fixes beyond the review's four: `transport_passengers` skips an entity that does not ride (`rides` false) before joining or carrying it.

## Station clicked with a filled map (#294) in game on Dev `ba1f24e` (branch `cs-integrator-station-map`)

On the client-predict branch (the client answers the main hand), `sunrise-ctl interact` on a `create:track_station`, survival or creative:

| Case | Create | Port |
|---|---|---|
| A filled map in the main hand, off hand empty or a stone | Toggles a station marker and ends the click | Nothing opens and the off hand is not tried (Create's marker has no port: API_GAPS.md) |
| Empty main hand, a filled map in the off hand; both hands empty | Opens the station screen | Opened (`mod` screen) in both |

Not run: a map's marker (no port), sneaking with a map.

## Client prediction (#294) in game on Dev `ba1f24e` (branch `cs-integrator-client-predict`)

One run on 2026-12-02 of Dev `dev-2026-11-26-ba1f24e` (headless, `cargo sunrise-mod run`), `sunrise-ctl interact` on blocks set by `/setblock`, in survival, each click once. This is a spot check of the review lists, not all of them. The last five rows ran on the station-map build, which is this branch plus one line.

| Case | Create | Port |
|---|---|---|
| Sliding door, empty hands | One click toggles it once | Opened once (`open=true`, upper half in step) |
| Train trapdoor, empty hands | Toggles once | `open` went false to true once |
| Toolbox, empty hands; sneaking | Opens its menu once; sneaking opens nothing | `container` screen once; sneaking left `playing` |
| Desk bell, empty hands | Rings once | `powered=true` after one click |
| Depot, a stone in the main hand | Takes the stone once | One `HeldItem`, the stone gone from the inventory |
| Station, empty hands; a stone in the off hand; sneaking | Opens its screen once; sneaking passes | Screen opened once in both; sneaking opened none |
| Bucket of water on a fluid tank | Fills the tank, the bucket is not also used on the world | The water bucket became an empty bucket, no water placed |
| Mechanical bearing, empty hands, with and without a stone in the off hand | Acts once | No screen and no second toggle seen; the block itself shows nothing to count |
| Wrench on a shaft and on a cogwheel, twice each | Rotates one step per click | `axis` x to y and back to x, one step per click, on both |
| Sneak-wrench on a shaft | Picks it up once | The block went to air and one shaft was in the inventory |
| Seat, empty hands; a stone in the off hand | One seat entity, sat on once | One seat entity after each click (`/say` as each `create:seat`); whether the player was riding was not confirmed (`execute on vehicle` printed nothing) |
| Valve handle, empty hands, two clicks | One 90 degree turn per click | The first click set `TargetAngle` 90 and `TotalUseTicks` 7; the second, 1.8 s later, changed nothing more, so no double turn is visible but the second turn did not show either |
| Hand crank, empty hands | A click turns it while held | No state change from one `interact` (it needs a held click), so no double turn seen |

Not run: the off hand with the sliding door and trapdoor (the control's visibility check refused the face with a stone below), a chute (the click gives nothing to count), the empty hand on a track, observer, chassis, windmill, rope and elevator pulley, elevator contact, controls, nixie tube, display link, stock ticker, requester, packager and frogport, the wrench on any of them, a block on a track, the crafter, lectern controller and display board, the postbox with a clipboard, a valve handle recoloured by a dye, the brass diode and the other redstone blocks (the id I tried does not exist), a copycat, planks on a water wheel's frame cell, a placard, clipboard, hatch and girder.

## Checked hand and inventory writes (#675) in game on Dev `ba1f24e` (branch `cs-integrator-checked-writes`)

One run on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged). Survival, with the item set in the main hand by `/item replace`. The branch makes the callers of a hand or inventory write refuse their action when the write is refused, so most of its cases are refusals the engine tests cover; in game only the accepted paths were run, to see nothing regressed.

| Case | Create | Port |
|---|---|---|
| An iron ingot right-clicked on the top of a depot | `SharedDepotBlockMethods.onUse`: the item moves onto the depot, the hand empties | The depot's `Items` holds the ingot and the inventory is empty |
| A lava bucket right-clicked on a blaze burner with a smouldering blaze | `BlazeBurnerBlock.tryInsert`: fuel taken, an empty bucket back in the hand | `blaze=kindled`, `BurnerState {Fuel: 1, Remaining: 19968}`, inventory one `minecraft:bucket` |
| Chain conveyors 20 cells apart (cost 8 chains): hotbar slot 1 holds 3 chains, slot 2 (selected) 5, slot 3 holds 3; the second conveyor clicked | `getChainsFromInventory`: the other slots in order, then the selected slot | Slots 1 and 3 empty, the selected one left with 3 (it paid last, 2 chains) |
| The same with 3 in slot 1, 4 in the selected slot and 6 in the off hand | Other slots, the selected one, then the off hand | Slot 1 empty, the selected slot empty, the off hand 5 |
| Two track ends 11 cells apart (9 tracks to lay), 4 tracks in slot 1 and 20 in the selected slot, the second end clicked | Paid from the other slots first, then the selected one | Slot 1 emptied, the selected stack 20 → 15; the run is 11 tracks |
| An iron ingot right-clicked on a weighted ejector | `EjectorBlock.useItemOn` `:149-152` uses the shared depot `onUse`, which accepts only while `state == CHARGED` (`EjectorBlockEntity.java:125`) | The ejector took nothing and the ingot stayed in hand, with a motor beside it at 16 rpm and 200 ticks of wind-up. The same on `origin/main` (`92bb5c72`), so it is not a change of this branch |

Not run: the shop's hotbar lists, toolbox equip and dispose with a full inventory, package port take and put, sandpaper, basin and millstone clicks with a full inventory (an empty hand with a full inventory cannot be set up in survival: the item goes back to the empty selected slot), backtank pickup, crafter insert, lectern controller, belt slicer cost, chain conveyor, the shop. A weighted ejector launching an item at an obstacle could not be set up, since it never took an item by hand on either build.

## Cart assembler clicks (#688) in game on Dev `ba1f24e` (branch `cs-integrator-cart-assembler`)

One run on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged). An `east_west` regular-rail assembler on a stone floor, clicked from above on its top face. The issue's clicks had aimed at the middle of a side face, which is the Cart Movement Mode setting box (`ValueSettingsInputHandler.java:50-79`).

| Case | Create | Port |
|---|---|---|
| Survival: `powered_rail` (5) clicked on the assembler | `CartAssemblerBlock.useItemOn` `:169-192`: `rail_type` set, one item used, the old rail given back | `rail_type=powered_rail`, inventory 4 `powered_rail` and 1 `rail` |
| Then 2 `detector_rail` | The same, the powered rail comes back | `rail_type=detector_rail`; 1 `detector_rail`, 1 `powered_rail`, 1 `rail` |
| Creative: `powered_rail`, `activator_rail`, `detector_rail` in turn | `rail_type` follows each | `rail_type` followed each; no ghost rail in the screenshot |
| Wrench, twice | `shape` north_south, then east_west with `backwards` flipped | `shape=north_south,backwards=false`, then `shape=east_west,backwards=true` |
| Sneak and wrench | `onSneakWrenched`: the assembler is picked up, the rail stays | An assembler item in the inventory and `minecraft:detector_rail[shape=north_south]` left (the rail it then was) |
| A controller rail wrenched over stone | `ControllerRailBlock.onWrenched`: turned and `backwards` flipped when stable | `shape=east_west,backwards=true` |

Not run: a controller rail wrenched over air (a rail placed over air breaks at once, so there was nothing to wrench); the middle of the north or south face opening the value box (the crosshair never reached that face on this thin block).

## Mixer speed and live operator reads (branch `cs-integrator-mixer`) in game on Dev `ba1f24e`

One run on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged). The branch keeps the mixer's one medium-speed constant (`gauge::MEDIUM_SPEED`) and has a live operator's data re-read set only the fields Create's `read` sets. It fixes no player-visible bug seen in game: main behaves the same in cases 1 and 2.

| Case | Create | Port |
|---|---|---|
| 1. Basin with 1 andesite and 1 iron nugget, a mixer two cells above, a cog beside the mixer on a vertical axis driven by a creative motor at 16 rpm | `MechanicalMixerBlock.getMinimumRequiredSpeedLevel` is medium (30 rpm): the mixer never starts | `Speed -16`, `Running 0b`, the basin unchanged after 200 ticks |
| 2. The same at 32 rpm | The head goes down, mixes `andesite_alloy` and comes back | `Running` went 1, then 0; the basin holds `create:andesite_alloy` (two after the second batch) |
| 3. A mechanical press (`facing=north`, a motor at its south end) over a depot with an iron ingot | `iron_sheet` | The depot holds `create:iron_sheet` (`Ticks 242`) |
| 4. The same press over a basin with an egg, sugar and cinder flour | The compacting recipe `blaze_cake_base` | The basin holds `create:blaze_cake_base` |
| 5. A deployer (`facing=down`) driven by a motor beside it, a cobblestone clicked into its hand | It deploys the held block | `HeldItem` cobblestone; after 200 ticks a cobblestone block stands in the cell below |
| 6. A blaze burner fed coal by right-click | Takes the fuel | `BurnerState {Fuel: 1, Remaining: 1553}`, `blaze=kindled` |

Notes: a mixer is driven from a cog beside it (its rotation axis is Y, `MechanicalMixerBlock.java:44-45`), and a pump the same way, not from a shaft at its end (`KineticBlock.hasShaftTowards` is false). `tick step N` returns before the ticks have run, so each wait polled the game time.

Not run: an ejector launching at an obstacle (an item right-clicked onto the weighted ejector did not appear in its data, so no launch could be set up), a brass tunnel splitting items, a mechanical arm moving items. These stay with the engine tests of the changed reads (`world.rs`). The ejector read now clears `tracked` because Create compares it by identity (`EjectorBlockEntity.java:314`); no in-game check of that.

## Tracks (#687) in game on Dev `ba1f24e` (branch `cs-integrator-tracks`)

One run on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged). Survival, with `create:track` items, on a smooth stone floor.

| Case | Create | Port |
|---|---|---|
| A curve (A=(10,149,30), B=(13,149,42), both `shape=zo`) laid, then laid a second time between the same joined ends | The second connection costs no tracks (`TrackPlacement`, already connected) | First lay 64 → 52 (12 tracks); second lay 52 → 52, the S-curve unchanged |
| A straight run of 11 cells, A=(20,149,30) to B=(20,149,40), with a poppy at z=34 and a dandelion at z=36 | The replaceable flowers are replaced by tracks and charged | 64 → 55 (9 intermediate tracks); both flowers became `create:track[shape=zo]` |
| A track item (not selected) right-clicked on a junction track (`cr_pdx`) | The red message `track.junction_start` and nothing selected (`TrackBlockItem.useOn`) | Red "Cannot start connection from a Junction" on the action bar, no selection |
| A selected track item (glint, `create:track_connecting_from` set), sneak-right-clicked in the air | `clearSelection`: "Selection Cleared", the selection removed | "Selection Cleared" shown, the item back to a plain track with no components |

Not a defect: a first attempt at an S-curve 6 across and 6 along answered "Turn too sharp", as Create's limits do. Not run: curves over other replaceable blocks; the sound of the sneak-click.

## Direction indexing (#685) in game on Dev `ba1f24e` (branch `cs-integrator-dir-index`)

## Held-item and block writes (#679) in game on Dev `ba1f24e` (branch `cs-integrator-held-items`)

One run on 2026-12-02 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged).

| Case | Create | Port |
|---|---|---|
| A world with a driven mechanical bearing carrying a stone, a driven rope pulley with a drill, and a mechanical arm, saved and loaded again | The structures keep turning and extending, the arm stays | After the reload the bearing's contraption was back (`Angle` 230.4°, `Rpm` 16, its stone in `States`), the pulley kept extending (offset 24.47, `PerTick` 0.03125) and the arm block was there |

The note in the round plan about dropping the dead `finite_f32` call-site guards: after merging main there is none left near `limit_from_nbt`/`saved_limit` (the bearings' and gantries' limit readers), so there was nothing to drop. Not run: other directions of arm and pulley; a chunk unloaded and reloaded while moving.

| A wrench right-clicked on an x-axis `shaft` and on an x-axis `gearshift` | The block turns to another axis | Both turned: `shaft[axis=x]` → `axis=y`, `gearshift[axis=x]` → `axis=y` |
| A stone right-clicked on a `copycat_step` (creative, then survival with 5 stone) | The copycat takes the block as its material, one item used (none in creative) | Material `minecraft:stone` in both; survival went 5 → 4; a second item (oak planks) on the dressed copycat changed nothing |
| A clipboard right-clicked on the floor while sneaking (survival), then opened with an empty hand and "buy cogs" typed | The clipboard block is placed, the item used; the page keeps the text | Placed at the floor (`clipboard[face=floor,written=false]`), item gone from the inventory; after typing and closing the block read `written=true` with the page text "buy cogs" |
| A `copycat_step` in creative with 5 stone in hand | The material is taken, the stack stays | Material stone, stack still 5 |
| A water bucket, then a glass bottle, right-clicked on the top of an empty `basin` (survival) | The bucket empties into the basin (1000), the bottle fills from it (250) | Basin 1000 water, bucket back as `minecraft:bucket`; then the basin read 750 and the hand held a `minecraft:potion`. (On the basin's side the click sets its filter slot instead, as in Create) |
| A water bucket on an `item_drain` (survival) | The drain fills, the empty bucket comes back | Drain 1000 water, hand `minecraft:bucket` |
| An `empty_blaze_burner` on a blaze, and on a `spawner` of blazes, with 1 burner and with 2 (survival) | The blaze (or the spawner's) is captured, one empty burner used | Blaze: gone, 1 → `blaze_burner`, 2 → one burner + one empty left. Spawner: the same counts, the spawner stays |
| A `filter` set into a `brass_funnel`, a `brass_tunnel` (side filter) and a `content_observer` (survival), then an `attribute_filter` on each | One item used each time, the old filter handed back | All three took the filter (item gone), then each took the attribute filter and returned the filter |
| A shopping list checked out at a stock ticker | The list leaves the hand, payment taken once | **Not run**: needs a table-cloth shop, a stock ticker, a packager and stock link on one network with stock, and a list bound to that network; too much to build here |

Not run: the cased-belt pulley wrench (a shaft on a cased belt); a refused write on any of these (the write refusals are covered by the unit tests); other held-item uses.

## Carts and portable storage (#680) in game on Dev `ba1f24e` (branch `cs-integrator-trains-storage`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch plus the uncommitted
tag file of #359. Rails along x, a regular cart assembler powered by a redstone block (`getActionForCart`: a powered regular
assembler assembles), an unpowered `powered_rail` further along as the brake.

| Case | Create | Port |
|---|---|---|
| A plain minecart pushed over the assembler carrying an `item_vault` (64 cobblestone) with a `portable_storage_interface` glued to it | The cart is assembled and carries the vault with its items | `create_debug carts list` read `3 blocks ... stored 64`, and the cart stopped on the brake rail |
| A cart (3 blocks: vault with 64 cobblestone, interface on its +z side facing south, glued with `create_debug glue`) rolling east and stopping on an unpowered rail at x=22, with a stationary interface facing north in the cell 2 beyond the cart's interface (z+3: the moving interface looks 1.85 blocks ahead, so its search starts at that cell) and a hopper under it over a chest | The stationary interface connects to the contraption's and the hopper/chute pulls the stored items | A stationary interface one cell from the cart's (z+2) never connects, which is also Create's rule (the search runs from the cell 1.85 ahead). At z+3 it connected and the chest took all 64 cobblestone (`stored 0` after). |
| The same, but the cart assembled at rest on the assembler (redstone block placed under a standing cart) with the stationary interface already in place, on the branch before the commit that lets an interface trigger on its first movement (`feb1255b`) | Connects at rest (`shouldActorTrigger` ignores motion for a `PortableStorageInterfaceMovement`) | Nothing reached the chest (the interface found the stationary one every tick but never visited it: `working` stayed none) |
| The same at rest, with that commit (`91465295`) | As above | The chest took all 64 cobblestone |
| Disassembly: the powered signal removed and the cart pushed over the assembler after the drain | The contraption is put back, its storage as it is | Vault and interface back in place, vault empty, chest 64, no cobblestone item on the ground: nothing lost or doubled |

The gap was older than this PR: the trigger (`engine/actors.rs` `trigger`) is the same on `origin/main`, where a cart at rest never visits its interface. (I did not run the cart-at-rest case on a build of main: main has no lending of the cart's storage to interfaces at all, so it cannot drain either way.)

Not run: the vault saved and reloaded while the chute pulls; the chest-only cart; the fluid interface with a tank cart. These stay with the unit tests.

## Slot writes (#681) in game on Dev `ba1f24e` (branch `cs-integrator-slot-writes`)

One run on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch (main merged).

| Case | Create | Port |
|---|---|---|
| Mechanical press over a depot holding 4 iron ingots, creative motor beside it | The press turns the ingots into iron sheets in the depot | Pass: 4 `iron_ingot` became 4 `create:iron_sheet`, read back by empty-hand clicks on the depot |
| Items put into a basin (a thrown/summoned item entity over it) | The basin takes them | Pass: the basin data lists the andesite and the iron nugget |
| Mechanical mixer (cog-driven, speed 16) over that basin with andesite + iron nugget | `mixing/andesite_alloy` gives an andesite alloy | **Not observed**: after 40 s the mixer read `Running: 0`, the items stayed in the basin and no alloy came out, with the mixer both at 2 and at 1 cells above the basin. The same setup on a build of `origin/main` (without this branch) also does not mix (`Running: 0`, mixer turning at speed 16), so it is not a regression of the slot writes; an older gap, filed as #689 |
| A block item right-clicked on the basin | Placed beside the basin (PASS: `BasinBlock.useItemOn` returns PASS for a non-fluid item) | Expected: Create's `BasinBlock.useItemOn` passes for a non-fluid item, so a block item is placed beside the basin; items go in by throwing them |
| Mechanical crafters, a 2×2 chain of four, one oak plank put into each by hand, a redstone-block pulse beside one, driven through a cogwheel (the crafter is a cog, no shaft) | The ingredients go and one crafting table comes out | Pass: the four planks were gone and one `crafting_table` dropped. A first, mis-pointed chain made two 2-plank chains and gave 2×4 sticks: nothing lost or doubled either way |
| Encased fan at speed 16 blowing through a lava block onto a depot holding 4 raw iron | Smelted to ingots on the depot | Pass: after about 6 s the depot held 4 `iron_ingot` (count kept, no stray item) |
| Spout filling a bottle on a depot from a tank | One filled bottle, the tank down by the amount | **Not run**: a spout takes fluid only from pipes or a pump; a tank beside or above does not feed it, and the mechanical pump did not take rotation from a motor or shaft at its ends or sides in this build (speed 0), so no fluid reached the spout. Not tried on `origin/main`; may be a gap in the pump |
| Deployer whose output cannot be placed or stored (overflow) | The overflow is kept in the deployer | **Not run**: a deployer with 16 honey bottles in hand, powered, in use mode on air, did nothing in 15 s, so I found no cheap way to make an overflow; the unit tests cover the list |

Not run: the schematicannon fed from a belt (needs a schematic file); the unit tests cover the belt walk.

## Minecart contraptions (#678) in game on Dev `ba1f24e` (branch `cs-integrator-carts-baseline`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch plus the uncommitted
tag file of #359. A creative world, rails laid along x, carts given a push with `Motion`.

| Case | Create | Port |
|---|---|---|
| A cart assembler item used on a rail | `CartAssemblerBlockItem` puts the assembler in the rail's place with its shape | `create:cart_assembler[backwards=true,powered=false,rail_type=regular,shape=east_west]` |
| A wrench, then a powered, an activator, a detector and a plain rail used on that assembler (in creative, and a powered rail in survival) | `onWrenched` turns its shape; `CartAssemblerBlock.useItemOn` sets `rail_type` to the held rail (`CartAssemblerBlock.java:169-190`) | **Nothing changed**, in either gamemode, with the click on the assembler (looking_at its position, face north) and no log line. The same wrench click turned a shaft. A build of current `main` (`origin/main`) behaves the same, so this is not new in this branch |
| A furnace minecart pushed along the rails over an assembler powered by a redstone block (a regular assembler assembles when powered, `getActionForCart`), a barrel of 16 coal and a plank block glued above it | The cart passes, the contraption is assembled onto it, and the furnace cart burns coal from the contraption's storage | `create_debug carts list` read `3 blocks ... stored 15` after it passed (16 coal to 15), the structure left the rail position, the cart's `Fuel` read 2866 s and it ran to the end of the rails |
| A chest minecart pushed over the same assembler with a `mechanical_drill[facing=east]` and a plank block glued above it, a row of stone in its way | The drill mines the stone and the drops go into the chest cart's own inventory (`addExtraInventories`) | One `minecraft:cobblestone` in the chest minecart's `Items` after it hit the first stone (the cart left the rails after that and did not mine more) |

Not run: an assembler with a swapped rail type in game (see the second row); the other rail types' behaviour; disassembly on an unpowered assembler; Java Create; the survival give-back of the swapped rail.

## Contraption actors (#412-#417, #421, #423-#426, #456, #475-#477, #481, #482, #484) in game on Dev `ba1f24e` (branch `cs-integrator-actors`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch plus the uncommitted
tag file of #359. Screenshots: `/box/shared/create-sunrise/issues-2026-12-01/shots/actors/`.

| Case | Create | Port |
|---|---|---|
| Mechanical piston `facing=east` on a creative motor (three poles behind it), two `mechanical_drill[facing=east]` and a `contraption_controls` glued in front, obsidian in the drills' way; once the contraption stalled (`Actors.S: 1b`), the controls clicked with `/create_debug controls <piston> block` | `ContraptionControlsMovingInteraction.handlePlayerInteraction` toggles all actors of the contraption off with the status line `All Actors: Off` and the lower click sound (`ContraptionControlsBlock.java:35-43`); the drills stop breaking | The reply was `all actors off`, the action bar read `All Actors: Off`, `CtlOff` held both drills and the controls, `Off` the cells, and the stall flag fell to `S: 0b` (shots `crack_on`/`crack_off`; the drills carry on into the cell, as Create's piston does once nothing stalls it) |
| Mechanical piston `facing=east` on a creative motor (three poles behind it) carrying a `deployer[facing=east]` that held a diamond pickaxe and was set to punching with the wrench's click on its front face; a stone block in its way, a `minecraft:diamond` item lying beside it. `/execute if entity @e[type=item,nbt={Item:{id:"minecraft:diamond"}}]` before and after (#423) | `DeployerMovementBehaviour` in `Mode.PUNCH` breaks the block it reaches and collects only that block's drops; an item lying nearby is not picked up (`DeployerMovementBehaviour.activate`) | Before: `Test passed. Count: 1`. After the contraption ran: the same count of 1, and the item list held exactly one `minecraft:cobblestone` plus the original diamond; the stone was gone |
| The same piston with a `mechanical_roller[facing=east]` (a roller only works moving the way it faces: `RollerMovementBehaviour.isActive`), a barrel of 64 cobblestone glued on top, the roller's filter set to cobblestone by a right click on its filter slot, ground two blocks below it (#424) | The roller paves the cell it passes over with its filter block, taking one item from the contraption's storage per placed block, in `straight_fill` and in `tunnel_pave` | In both modes four cells at y=148 along the path became `minecraft:cobblestone` and the barrel went from 64 to 60 |
| A stick as the roller's filter | `RollerBlockEntity.isValidMaterial` refuses an item whose paving state is air (`RollerBlockEntity.java:69-83`) | A right click with a stick on the filter slot left the roller with `no material` (cobblestone at the same spot set it): refused, as Create does. So the non-block filter case cannot be reached from the game |

Left to the unit tests: the cracks clearing on both drills and the controls' click sound (a crack stage was not visible in the shots and the control socket has no audio). The controls were clicked with `/create_debug controls`, because a real click on the moving controls did not reach the contraption through the control socket.

Not run: rollers across a chunk boundary after save/reload (a roller's mode is not readable without changing it); Java Create; survival.

## Generated block tags (#359, #486, #492) in game on Dev `ba1f24e` (branch `cs-integrator-docs-data`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512. The mod is `git archive` of `create/` of this branch, with no hand-added tag file.

| Case | Create | Port |
|---|---|---|
| Build and start the mod from this branch | Create's block tags reference `#c:barrels`; a missing tag stops the game's tag load | The branch ships the generated `data/c/tags/block/barrels.json`; the game started, Create loaded, and there was no "unresolved block tags" stop. The jar's block tags reference only `#c:barrels` among `c:` tags, so none are missing |
| `/setblock` a `create:gearbox` and read it back | The block exists and keeps its state | It set and read back as `create:gearbox` |

Not run: the item and fluid `c:` tags beyond reading the jar's references; Java Create; survival.

## Belt connector and wrench on waterlogged ends (#677, #673) in game on Dev `ba1f24e` (branch `cs-integrator-fuzz-belts`)

Same run, build and screenshots as the belt-baseline section (this branch is stacked on it).

| Case | Create | Port |
|---|---|---|
| A three-segment belt (shafts at x=10 and 12, `axis=z`) with water source blocks at x=13 and 14; the belt connector right-clicked on the end belt's outer edge | `BeltSlicer.useConnector` ("Attach at end"): the cell beyond the end takes the new end segment with `ProperWaterloggedBlock.withWater`, so it is waterlogged (`BeltSlicer.java:267-330`) | x=12 became a middle segment and x=13 a `part=end` belt with `waterlogged=true` |
| The same belt, a wrench right-clicked on the new waterlogged end's outer edge | `BeltSlicer.useWrench` shortens the belt; the freed end cell keeps its water | x=13 read `minecraft:water[level=0]` and the belt ended at x=12 as `part=end,waterlogged=false` (shot `belt_shorten`; the cell at x=14 turned to ice on its own in this snowy biome) |

Not run: shortening a belt whose end segment is dry (the unit tests cover it); a belt over a water source from the fuzz harness (needs the private Java server).

## Belt breaking and casing (#676) in game on Dev `ba1f24e` (branch `cs-integrator-belt-baseline`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of `cs/fuzz-belts` (this branch plus
#677) and the uncommitted tag file of #359. Screenshots: `/box/shared/create-sunrise/issues-2026-12-01/shots/belt-baseline/`.

| Case | Create | Port |
|---|---|---|
| Five waterlogged belt segments (start, three middle, end, `facing=east`) set under `tick freeze`; the middle one at x=12 broken with a left click | Breaking a belt breaks the chain: the pulleys (start, end) are replaced by a shaft and the other segments by air; with water in them, `ProperWaterloggedBlock` leaves the shafts waterlogged and the cells water | x=10 and x=14 became `create:shaft[axis=z,waterlogged=true...]`, x=11..13 `minecraft:water[level=0]` (shots `belt_water_before`/`after`; break particles are not asserted) |
| An andesite casing, a wrench, a brass casing, a wrench used on a middle segment | `BeltBlock.useItemOn` casing and `onWrenched` (`BeltBlock.java:313-352`): the casing property turns on with a casing item and off with the wrench | `casing=true`, `casing=false`, `casing=true`, `casing=false` in that order |

Not run: Java Create; survival; the break particles on each segment.

## Gantry carriage (#667, #668) in game on Dev `ba1f24e` (branch `cs-integrator-gantry`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), launcher
1.3.7, Create 6.0.10's jar by its pinned sha512; the mod is `git archive` of `create/` of this branch plus the uncommitted
tag file of #359. Creative world, `tick freeze` for exact setup.

| Case | Create | Port |
|---|---|---|
| A carriage on a five-shaft gantry (x 10..14, stone glued on top), the shaft under it removed | `GantryCarriageBlock.neighborChanged`/`canSurvive`: without its shaft the carriage breaks and drops itself | The cell became air and one `create:gantry_carriage` item appeared; the stone stayed |
| A moving carriage with a stone and planks glued above it on a 13-shaft gantry (motor at the east end of x 9..22 pulling west), run 4 s, `save`, quit, relaunch | The carriage is a contraption that moves along the shafts and is placed back where it stands on disassembly or load | While moving, the carriage cells read air (as in Create). After the reload (game time 2041 -> 3794) the carriage, stone and planks stood stacked at x=10 (the start end), y 151/152/153, nothing lost or duplicated |

Not run: #669's debug log; Java Create; survival; the carriage stalled against another block.

## Contraption structure (#427, #430, #431, #432, #434, #495, #497) in game on Dev `ba1f24e` (branch `cs-integrator-structure`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7 and Create 6.0.10's jar by its pinned sha512. The mod is `git archive` of `create/` at
`9209b75e` plus the one uncommitted tag file of #359 (`data/c/tags/block/barrels.json`), built by
`sunrise-launcher native-build`. A creative world, `tick freeze` and `tick step N` for exact counts, blocks set with
`/setblock` (single belts only survive when placed under `tick freeze`), contraptions glued with `/create_debug glue`.
Screenshots: `/box/shared/create-sunrise/issues-2026-12-01/shots/structure/`.

| Case | Create | Port |
|---|---|---|
| Two belt chains (a start and an end each) glued to stones on a mechanical bearing `facing=east` at 16 rpm (a creative motor behind it), one chain `facing=south` and one `facing=east`, both `slope=horizontal`; the bearing turned a quarter turn about x (the stones moved up to south: +90°) and the motor taken away so it set the structure down | `BeltBlock.transform` goes to `transformInner` for a rotation about a non-Y axis (`BeltBlock.java:633-641`). A bearing angle of 90 is `StructureTransform`'s `COUNTERCLOCKWISE_90`, three quarter turns (`StructureTransform.java:87-96`). Per loop (`:652-686`): the south horizontal belt (axis z, not the rotation axis x) becomes `vertical` and its direction flips to north at the second turn; the east horizontal belt (axis x, the rotation axis) becomes `sideways`. After three turns: `facing=north,slope=vertical` and `facing=east,slope=sideways`. | The south chain stood at (11,149,10) start and (11,148,10) end as `create:belt[facing=north,part=start|end,slope=vertical]`; the east chain at (12,150,11) and (13,150,11) as `create:belt[facing=east,part=start|end,slope=sideways]`. The stones moved with them. This is the three-turn result for both, and not the one-turn one (`south,vertical`). |
| A rope pulley (axis x, creative motor at 16 rpm) carrying a `mechanical_drill[facing=down]` down onto obsidian two blocks below the drill | The drill stalls the contraption while it mines the obsidian (`BlockBreakingMovementBehaviour`, `context.stall`); `AbstractContraptionEntity.isStalled` is sent to clients (`ContraptionStallPacket`), which then stop moving it | The pulley's `Contraption` data went from `PerTick: 0.03125f` to `PerTick: 0.0f, Offset: 7.875f` as the drill met the obsidian (the value the client draws from), and back to `PerTick: 0.03125f, Offset: 7.90625f` a few seconds after `/setblock … air` took the obsidian away. Two shots 2 s apart of the stalled drill differ in 1,840 of 921,600 pixels, two of the running one in 21,795 (`04`/`05` and `06`/`07`; clouds and bobbing off, chat hidden) |

Not run: the minecart contraption carrying a vertical belt turned and set down; an elevator stalled against a block; a
chassis group past 256 cells (#427) and the carried-range clamps (#431, #432) beyond the unit tests; Java Create;
survival; `main`'s build.

## Track placement and paving (#638) in game on Dev `ba1f24e` (branch `create-lead-tracks-baseline-462`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless: Xvfb and software Vulkan, driven by the
control socket), with launcher 1.3.7 (`launcher@1.3.7`, checked against its `SHA256SUMS`), the resources prepared by the
build's `sunrise-prepare` and Create 6.0.10's jar by its pinned sha512. The mod is `git archive` of `create/` plus the
one uncommitted tag file of #359 (`data/c/tags/block/barrels.json`; without it the game stops at "unresolved block
tags"), built by `sunrise-launcher native-build` at each head the runs went through: `647b4e30`
(`native-ba1f24e-7d672170965d`), `2038d717` (`b27868e59b4d`), `00730f32` (`0d96c1d5d090`) and `9ccdd99e`
(`70a90f74c827`), the head of this section. The three differences below were found on the earlier heads and fixed by the
commits named with them. The rows say which head they ran on: the paving and payment rows on `00730f32` (the paving
costs were the same on `647b4e30`), and the off-hand, save/reload and regression rows on `9ccdd99e`. The host's logs that were kept (the
last eight launches; the older ones rotated out) hold no `panicked`, `disabled`, `Mod callback` or `ERROR` line. One new world `tracks638` (seed 1). Its smooth stone platform at y 100 (x 140..220,
z 140..220) has a hole under each rig, so that the cells the paver fills are air. The tracks were set with `/setblock`
on the hole's edges. Picks and joins are right clicks in survival with `create:track` in hotbar slot 0 (selected), each
rig built fresh. Counts are read from `ctl inventory`, blocks from `ctl blocks`, and messages from the action bar.
Compared with Create's code at `37ea4af` (the `mc1.21.1/dev` checkout in the references; the line numbers match
`b62e837`'s as quoted in the review). Java Create was not run. Screenshots `NN-…` were taken at each step and can be shared on PR #638.

Checks on `9ccdd99e` (Rust 1.99.1, release tool and SDK of `sdk-ba1f24e…`): the table above all pass. That is 368
glue tests, 1176 engine tests and 57 `create-data` tests, and `registry --check`: "3664 data overlays, 726 verified
item definitions and 204 visual assets". `cargo sunrise-mod build` refuses with "native package exceeds its entry or
size limit" while `src/engine/target/` (the engine rows' build output, 227 MB) is in the tree, and passes once it is
removed; the same on `647b4e30` and `00730f32`, where the rest of the table also passed.

Rigs: a flat 90° turn, track (161,101,161) `zo` picked from the south and joined to (171,101,171) `xo` from the east.
A rising one: the same with the second track a block higher, at (171,102,196). A straight run: (201,101,161) `zo` to
(201,101,167) `zo`. Paver `minecraft:stone` or `minecraft:stone_slab`, 64 in the off hand and 64 in inventory slot 9.

| Check | Result |
|---|---|
| 1. A curve paved with a full block and with slabs, against a straight run | **Pass, as Create.** Flat turn, stone: 54 stones laid at y 100. That is 18 under the two straight runs (3 wide, `end1Extent`/`end2Extent` 2, plus the curve's 1) and 36 on the curve. 90 stones paid, 16 tracks paid: 4 straight and 12 for the curve (`02`). Removing the curve left 12 item entities, its tracks. Flat turn, stone slab: the same 54 cells, all `type=double`, 108 paid (`03`). Rising turn, stone: 54 stones (40 at y 100, 14 at y 101), 90 paid (`04`). Rising turn, slab: 67 slabs, 108 paid (`05`). That is 18 straight doubles, 23 curve columns as doubles, and 13 columns as a `type=bottom` half at y 101 over a `type=top` half at y 100. Straight run, stone: 21 cells (x 200..202, z 161..167), 21 paid, 5 tracks; slab: 21 doubles, 42 paid (`06`). As `paveStraight`'s `itemsNeeded += slabLike ? 2 : 1` (`TrackPaver.java:79-80`, the paver's double slab, `:38-39`). And as `paveCurve`'s `itemsNeeded += !placeSlab ? 2 : 1` (`:164-165`), 2 for any full block of a paver that is no slab, with `placeSlab = slabLike && yValue - floor >= .5` (`:153`) and the top half below `itemsNeeded++` (`:166-171`). Flat: 18 + 36 × 2 = 90, and 18 × 2 + 36 × 2 = 108. Rising slab: 36 + 23 × 2 + 13 × (1 + 1) = 108. Tracks: `placeTracks`' `requiredTracks++` for each replaceable cell (`TrackPlacement.java:523-532`) plus `(getSegmentCount() + 1) / 2` for the curve (`:564-567`), the same count `spawnItems` drops. |
| 2. Refused payments (flat stone turn, which needs 16 tracks and 90 stones) | **Pass, as Create.** 15 tracks, 90 stones: "Not holding enough tracks". 15 and 89: "Not holding enough tracks". 16 and 89: "Not holding enough pavement blocks", with the 16 tracks back in the main hand (`07`). 64 stones in the off hand alone: "Not holding enough pavement blocks". 16 and 90: laid, with every stack emptied. Tracks in the off hand: 8 in the main hand and 7 in the off hand, "Not holding enough tracks"; 8 and 8, laid, with both emptied. In every refusal nothing is laid, the inventory is as before and the stack keeps its pick. As `tryConnect`'s simulate pass: it counts the other slots, then the selected slot, then the off hand (`:414-451`), and returns `not_enough_tracks` before `not_enough_pavement` (`:453-465`). `useOn` returns on `!info.valid` before the pick is cleared (`TrackBlockItem.java:114-117`). |
| 3. An off-hand track click | **Pass, as Create.** Main hand empty, 5 tracks in the off hand. A click on the platform's top placed `create:track[shape=zo]` (looking south), 1 taken, the stack with no marker or glint (`13`). A click on the top of track (161,101,161) placed nothing and took nothing (`14`). As `useOn`'s `if (pContext.getHand() == InteractionHand.OFF_HAND) return super.useOn(pContext)` (`TrackBlockItem.java:66-67`), with `TrackBlock.canSurvive`'s `reader.getBlockState(pos.below()).getBlock() != this` (`TrackBlock.java:472-475`). A track on the platform kept its state through `/setblock` changes beside and below it, and so did one set on another track with `/setblock`, as `TrackBlock.updateShape` checks only portals (`:311-331`). Every main-hand click on a track in rows 1, 2 and 4 picked it: `create:track_connecting_from` and `enchantment_glint_override` on the stack. |
| 4. Save/reload with a pending pick | **Pass, as Create.** Picked (161,101,161): the stack holds `create:track_connecting_from {pos: [I; 161, 101, 161], axis: [0.0d, 0.0d, 1.0d], normal: [0.0d, 1.0d, 0.0d], end: [161.5d, 101.0d, 162.0d]}` and the glint (`10`). Quit and relaunch: the same. The click on (171,101,171) joined the two, 16 tracks paid, the marker and glint gone (`11`). Picked again, quit and relaunch: a click on the platform at (166,100,158) went to the join and was refused, "Turn too sharp", nothing placed or paid, the pick kept (`12`). As `select`'s `heldItem.set(AllDataComponents.TRACK_CONNECTING_FROM, new ConnectingFrom(pos, axis, normal, end))` (`TrackBlockItem.java:164`), read back by `tryConnect` (`TrackPlacement.java:154-160`). For the platform click, `useOn`'s `getPlacementState` and `tryConnect` (`TrackBlockItem.java:100-117`): the two are parallel and offset, with `t` 2 under `targetT = u * 2` = 10, so `too_sharp` (`TrackPlacement.java:229-253`). |
| Regression on `9ccdd99e` | The flat stone turn: 16 tracks and 89 stones, "Not holding enough pavement blocks" with nothing taken; 16 and 90, laid, both stacks emptied. |

Differences from Create, found on earlier heads and fixed:

1. **The off hand was counted and paid twice** (`647b4e30`; fixed by `2038d717`). The player's inventory view also
   lists the armour and off-hand slots (36 to 40), so `count_offhand_kind` and `pay_item` took the off hand both as
   slot 40 and as the off hand. Flat stone turn (90 needed) with stone in the off hand only: 64 laid it and paid 26
   (38 left), 45 laid it and paid all 45, 44 was refused (`01`). With a stack in slot 9 as well (the rising stone turn, both slab turns),
   the charge came out at Create's 90 and 108. Create pays from `inv.items` (36 slots) and then `inv.offhand` once (`:414-451`).
   `2038d717` reads slots below 36, then the off hand: on it, 89 refused and 90 laid with 0 left.
2. **With both short, the port asked for pavement** (`2038d717`; fixed by `00730f32`). With 15 tracks and 89 stones it
   said "Not holding enough pavement blocks", where Create's simulate pass returns `not_enough_tracks` first
   (`:453`). `00730f32` pays the tracks, then the pavement, and refunds the tracks when the pavement is short (row 2).
3. **A pick did not outlast a save, and an off-hand click stacked a track on a track** (`00730f32`; fixed by `9ccdd99e`
   and `f02201c7`). The pick was kept per player in memory, which closing the world cleared, while the stack kept its
   marker and glint. After a relaunch, a click on the second track picked it afresh (nothing laid). A click on the
   platform placed a plain track and paid 1, with the stale marker left on the stack (`15`-`17`). `9ccdd99e` keeps the whole pick
   on the stack as `ConnectingFrom`'s fields (row 4). An off-hand click on the top of a track placed a second track on
   it and took 1 (`09`), where `TrackBlock.canSurvive` refuses it. `f02201c7` gives the track block that `can_survive` (row 3).

Found on the way:
- `ctl look-at block X Y Z up` finds no visible face of a track; `ctl look-at X Y+0.05 Z` (the centre of its top) puts
  the crosshair on it. A click that misses goes to the block behind and places a track there.
- `/item replace … with ITEM 89` is refused above the stack size (64), and the case ran with no paver: then nothing is
  paved and only the 16 tracks are paid.
- `gamerule doDaylightCycle` does not exist here; `gamerule advance_time false` does.
- With the chat shown, the action bar sits behind it; the shots were taken with `chatVisibility` 2 (set back to 0).

Not run: Java Create; a girder or wall paver; a slab paver's half columns on a straight slope; a curve over water or
flowers (`canBeReplaced() || is(FLOWERS)`, `:530`); sneaking to clear a pick; the extended curve (sprint,
`TRACK_EXTENDED_CURVE`); the client's placement preview and its requirement overlay; sound (audio off); `main`'s build.

## Overstressed bearings (#661) in game on Dev `ba1f24e` (branch `fix/bearing-overstress`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `88b7bfc2` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-19af5779b90a`, the instance's selected build. No DEBUG build was made: the branch's DEBUG log
(`gv-debug-666-run{1,2,3}-debug.log` beside the screenshots) holds one line a launch, and the one reading that differed
(difference 1) never came back. Three launches of one new creative world `bear666` on a smooth stone platform at y 148
(x −8..60, z −10..70): run 1 from the build, runs 2 and 3 its relaunches for the reloads. The host's log
(`logs/latest.log` of the game home, kept as `gv-666-run{1,2,3}-host.log`) has no `panicked`, `disabled`, `Mod callback`
or `ERROR` line in any of the three. One kinetic network. Its source: a windmill bearing (10,150,10) `facing=up` on
`create:gearbox[axis=x]` (10,149,10), a sail frame (10,151,10) and 8 `create:white_sail[facing=up]` around it
(`Gen: 1.0f`, `Network: {Capacity: 512.0f}`: `CStress.setCapacity(512.0)`, `AllBlocks.java:1184`, times the 1 rpm of
`getGeneratedSpeed`'s `Mth.clamp(sails, 1, 16)`, `WindmillBearingBlockEntity.java:65-74`). Its stress: four
large-to-small cogwheel pairs on axis z from the gearbox's south face (`create:large_cogwheel[axis=z]` (10,149,11),
`create:cogwheel[axis=z]` (11,150,11), a shaft (11,150,12), large (11,150,13), small (12,151,13), shaft (12,151,14),
large (12,151,15), small (13,152,15), shaft (13,152,16), large (13,152,17), small (14,153,17), shaft (14,153,18): −1,
2, 2, −4, −4, 8, 8, −16 rpm, `RotationPropagator.getRotationSpeedModifier`'s `-2f` and `-.5f`, `:99-105`) and
`create:mechanical_press[facing=south]` in a row at (14,153,19–21) at −16 rpm, 128 SU each (`CStress.setImpact(8.0)`,
`AllBlocks.java:717`): `Stress: 400.0f`, `Over: 0b`, `Size: 40`. A fourth press at (14,153,22) makes `Stress: 528.0f`
over `Capacity: 512.0f`, `Over: 1b`, `Size: 41`; removing it clears the stress. On the gearbox's north face, through
`create:shaft[axis=z]` and a `create:gearbox[axis=x]` under each: a mechanical bearing A (10,150,6) `facing=up`, a
clockwork bearing (10,150,1) `facing=up`, a mechanical bearing B (10,150,-4) `facing=up` and a mechanical bearing C
(10,150,-9) `facing=up`, at ±1 rpm, 4 SU each (`CStress.setImpact(4.0)`, `:1194`, `:1204`). A and B carry a stone, oak
planks and a chest `facing=north` of 3 diamonds and 2 iron ingots, glued (`/create_debug glue`); C a stone; the clock's
hour hand a stone (10,151,1) with planks (11,151,1) glued to it, its minute hand the chest (10,152,1). After the first
set-down A's and B's structures stood at 180° (stone (10,151,z), planks (9,151,z), chest (8,151,z) `facing=south`),
where the readings below take them up. B's movement mode was set on its board (`00e`, `00h`): `ScrollOption: 1`, "Only
Place near Initial Angle" (`ROTATE_PLACE_RETURNED`). Under `tick freeze`, `tick step N` (it returns at once and runs its
N ticks over the next N ticks), the bearing clicks made while the game runs (`tick unfreeze`, `ctl mouse right click`,
`tick freeze`). The clock of a reading is `/time query gametime`, the same as the port's `Since`. `/data get block`
shows `Theory` (the `speed` field, `getTheoreticalSpeed`), `Speeds` (`getSpeed`), `Over`, `Network` and `Contraption`
(`Angle` at `Since`, `Rpm`), the last written when the turn changes, so an angle is read at the next speed change.
Pixel counts are over whole 1280×720 shots with `renderClouds` and `bobView` off (set back after the run): two shots of
a still rig 1 s apart then differ in 0 pixels. The camera stood on the platform; the chat was hidden. Compared with
Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots `b666-NN-…` are in `/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 1. A running bearing, then overstress the network | **Pass, as Create.** The windmill clicked on at 12460 with four presses: the network overstressed from its first solve, and every bearing took its structure standing still (row 5). The fourth press removed at 12714: A `Over: 0b`, `Speeds: [-1.0f, 0.0f]`, `Rpm: -1.0f`, turning (`08`). The fourth press placed at T: at 12818 `Over: 1b`, `Speeds: [0.0f, 0.0f]`, `Theory: -1.0f`, `Contraption {Blocks: [0, 1, 0, -1, 1, 0, -2, 1, 0], Angle: -31.0f, Since: 12818, Rpm: 0.0f}`, its three cells air, no item entity (`09`); 101, 201 and 301 ticks later still `Angle: -31.0f, Since: 12818` (`10`, `11`, `12`); 0 of 921,600 pixels differ between two shots 100 stepped ticks apart (`12`, `13`). Looked at, the bearing shows "Overstressed — It appears that this contraption is overstressed. Add more sources or slow down the components with a high stress impact." (`32`, on C; the goggles icon on A in `33`), Create's goggles tooltip for an overstressed block (`KineticBlockEntity.addToTooltip`, `:417-430`, `gui.stressometer.overstressed`, `gui.contraptions.network_overstressed`). As `updateFromNetwork`'s `onSpeedChanged(prevSpeed)` when `overStressed` changes (`KineticBlockEntity.java:163-168`), which rounds the angle and stops the turn (`angle = Math.round(angle); applyRotation(); movedContraption.getContraption().stop(level)`, `MechanicalBearingBlockEntity.java:128-134`), and `tick`'s `if (speed == 0 && (canDisassemble || …))` (`:237-248`): false, since overstress leaves the `speed` field (`speed = compound.getFloat("Speed")`, `KineticBlockEntity.java:254`; only `getSpeed()` returns 0, `:289-293`), so the structure is kept and turned at `getAngularSpeed()`, 0 while `getSpeed() == 0` (`:142-151`). The windmill, the source, the same: `Contraption {Angle: 31.0f, Since: 12818, Rpm: 0.0f}` to 13119, on from 31.0 at 13120 and 62.0 at 13224, as `WindmillBearingBlockEntity.onSpeedChanged` keeps the flag (`:39-44`). |
| 2. Clear the stress | **Pass, as Create.** The fourth press removed at T: at 13120 `Over: 0b`, `Speeds: [-1.0f, 0.0f]`, `Contraption {Angle: -31.0f, Since: 13120, Rpm: -1.0f}` (`14`); 100 ticks later 61,441 of the 336,000 pixels of the rig's 840×400 region differ (`15`), and the next overstress, at 13224, found `Angle: -62.0f`: −31 − 0.3 × 104. As `onSpeedChanged` at the change and `tick`'s `angle + getAngularSpeed()` (`:259-266`). |
| 3. Overstress again, then remove the source | **Pass, as Create.** Overstressed at 15015 with A at −322.0°; the windmill bearing `/setblock`ed to air at 15017: A `Speeds: [0.0f, 0.0f]`, `Theory: 0.0f`, no contraption, stone (10,151,6), planks (9,151,6), chest (8,151,6) `facing=south` with its 3 diamonds and 2 iron ingots (`24`, `26`): 0°, the quarter nearest −322°; C's stone back at (10,151,-9); the sails back where they were built, unrotated (`28`), the bearing's cell air. As `remove()`'s `disassemble()` (`:69-74`) and `KineticBlockEntity.remove` (`:199-206`): `KineticNetwork.remove`'s `be.updateFromNetwork(0, 0, 0)` (`KineticNetwork.java:84`) and `detachKinetics()`, which leave the members at `speed = 0` through `removeSource` (`:326-335`, whose `onSpeedChanged` sets the flag), then `tick`'s `speed == 0 && canDisassemble` with `ROTATE_PLACE` and `disassemble()` (`:237-248`), `makeStructureTransform` (`ControlledContraptionEntity.java:216-222`) with `StructureTransform`'s `Math.round(yRotation / 90) * 90` (`:70-85`). |
| 4. "Only Place near Initial Angle" (`ROTATE_PLACE_RETURNED`), stopped by overstress away from its start, then its source removed | **Pass, as Create.** B stopped by the overstress at 15015 at `Contraption {Angle: -322.0f, Rpm: 0.0f}`, `ScrollOption: 1`; the source removed at 15017: still assembled, `Contraption {Angle: -322.0f, Since: 15017, Rpm: 0.0f}`, 3 blocks, its cells air, `Speeds: [0.0f, 0.0f]` (`25`); 100 stepped ticks later the same, 0 of the 36,000 pixels of its structure's 200×180 region differ (`29`, `30`; the 4,919 pixels that differ elsewhere in the frame are the bearing's break particles, which stand in the air under `tick freeze`). As `tick`'s `canDisassemble = movementMode.get() == RotationMode.ROTATE_PLACE \|\| (isNearInitialAngle() && movementMode.get() == RotationMode.ROTATE_PLACE_RETURNED)` (`:238-239`) with `isNearInitialAngle`'s `Math.abs(angle) < 22.5 \|\| Math.abs(angle) > 360 - 22.5` (`:272-274`): false at 322°, so `disassemble()` is not called. The same at the run's first click-off (12428, some 700 running ticks in): B kept its structure at −212.0° while A and C put theirs back, until a click. |
| 5. A bearing placed with a stone in front on a network that is stopped, then overstressed (this is how the run began) | **Pass, as Create.** C (10,150,-9) with the stone (10,151,-9), A, B and the clock's hands standing in the world, the fourth press placed, nothing turning (`03`, `04`); the windmill clicked on at 12460: `Stress: 528.0f`, `Over: 1b` from the first solve, and C took the stone: `Contraption {Blocks: [0, 1, 0], Angle: 0.0f, Since: 12460, Rpm: 0.0f}`, `Theory: 1.0f`, `Speeds: [0.0f, 0.0f]` (`05`, `06`); A, B and the hands were taken the same way (`05`, `07`); 200 stepped ticks on, every `Angle: 0.0f`. Also the other way round: the source back with three presses (the network running), C clicked down, its stone removed, C clicked (nothing to take), the stone placed: C stood apart with the stone in front (`31`, the HUD "Update Bearing — Right-click the bearing with an empty hand to attach the structure you just built in front of it.", `create.hint.empty_bearing.title`); the fourth press placed at T: `Over: 1b` and C `Contraption {Angle: 0.0f, Since: 15158, Rpm: 0.0f}`, the stone's cell air, "Overstressed" on the HUD (`32`), still 100 ticks later. As `onSpeedChanged`'s `assembleNextTick = true` (`:123-126`), called by `updateFromNetwork` when `overStressed` changes (`KineticBlockEntity.java:163-168`) and by `RotationPropagator` as the speed reaches the block (`:258`, `:282`, `:295`), and `tick`'s `if (speed == 0 && !isWindmill()) return; assemble();` (`:249-253`): the field is 1.0 under overstress, so the stone is taken and stands still. |
| 6. A clockwork bearing with hands | **Pass, as Create**, except for two readings of the minute hand's angle (difference 1). Overstressed from the start: the hands taken at 12460, `Contraption {Blocks: [0, 1, 0, 1, 1, 0], Blocks2: [0, 2, 0], Angle: 0.0f, Angle2: 0.0f, Speed: 0.0f, Speed2: 0.0f}` (`07`). The stress cleared at 12714: `Speed2: -0.3f`, the hour hand still at its 12:00 target (`getHourTarget`'s `-360 / 12f * (hours % 12)`, `:182-192`); `Angle2: -30.89997f` at 12818, 0.3° a tick (`getAngularSpeed`'s `-Math.abs(getSpeed() * 3 / 10f)`, `:206-211`). Overstressed 100 stepped ticks: still, 42 of 921,600 pixels differ between two shots, all in the hotbar and the held hand (`22`, `23`). Cleared at 13880 and overstressed again at 13932: `Angle: -23.099966f, Angle2: -46.199932f, Speed: 0.0f, Speed2: 0.0f`, exactly 0.15° and 0.3° a tick for 51 ticks from (−15.449985, −30.89997). Cleared at 13954: `Speed2: -0.3f`, the hands turning (`21`); at 14056 `Angle: -30.0f` (the 13:00 target reached; `Speed: 0.0f` at the next clear) and `Angle2: -76.500015f`, 101 ticks. The source removed at 15017: no contraption, stone (10,151,1), planks (11,151,1), chest (10,152,1) `facing=north` back in a line (`27`). As `onSpeedChanged`'s `assembleNextTick = true` (`ClockworkBearingBlockEntity.java:349-353`), `tick`'s `if (speed == 0 && …) { … disassemble(); }` and its `return` (`:80-95`), false for the field under overstress; `getMinuteArmSpeed`'s `Math.max(speed, shortestAngleDiff)` and `Math.min(-speed, shortestAngleDiff)` (`:170-176`); `disassemble`'s `hourAngle = 0; minuteAngle = 0; applyRotations();` (`:274-292`). |
| 7. Save/reload while a bearing is overstressed and assembled | **Pass.** Overstressed at 13224 with A at −62.0° (`16`, `17`); quit and relaunch (loaded at 13276): A `Contraption {Blocks: [0, 1, 0, -1, 1, 0, -2, 1, 0], Angle: -62.0f, Since: 13276, Rpm: 0.0f}`, `Over: 1b`, `Speeds: [0.0f, 0.0f]`, `Theory: -1.0f`, its cells air, the storage holding the chest's 3 diamonds and 2 iron ingots; B the same at −62.0° with `ScrollOption: 1`, C at 62.0°, the hands and the sails still taken; after 197 running ticks and 100 stepped ones the same, 0 of 921,600 pixels differ between two shots 100 stepped ticks apart (`19a`, `19c`; `18`, taken right after the relaunch, differs all over from them, see below). The fourth press removed at 13674: `Over: 0b`, `Speeds: [-1.0f, 0.0f]`, `Contraption {Angle: -62.0f, Since: 13674, Rpm: -1.0f}` (`20`), on from where it stood: −93.0° at the next overstress (13778). A second relaunch (loaded at 14677) the same: every bearing, the hands and the sails at their angles, overstressed and still. As `write`/`read`'s `Running` and `Angle` (`MechanicalBearingBlockEntity.java:76-108`) and `KineticBlockEntity.read`'s `overStressed = capacity < stress && StressImpact.isEnabled()` (`:261-270`). |

Differences from Create:

1. **The clock's minute hand read two angles that 0.3° a tick cannot reach; twice in runs 1 and 2, not again in run 3,
   not traced.** Cleared at 13120 with `Angle2: -30.89997f` (written at 12818) and overstressed again at 13224:
   `Angle: 0.0f, Angle2: 7.1525574f`, a travel of 38.05°, where `getMinuteArmSpeed` allows at most 0.3° × 103 = 31.2°
   (`speed = Math.max(speed, shortestAngleDiff)` … `speed = Math.min(-speed, shortestAngleDiff)`, `:170-176`, with
   `getAngularSpeed`'s `-Math.abs(getSpeed() * 3 / 10f)`, `:206-211`). The reading survived the relaunch
   (`Since: 13276`). Cleared again at 13674 from (0.0, 7.1525574) and overstressed at 13778:
   `Angle: -15.449985f, Angle2: -30.89997f`: the hour hand exactly 0.15° × 103, the minute hand 38.05° again, back on
   the value it had at 12818. So the minute hand's angle was 6.85° off its 0.3° grid, once each way, while the hour
   hand moved exactly its ticks. In the ten other cleared periods of the run (1 to 103 ticks, two after a relaunch)
   each hand's angle was what `toward` gives for its ticks (`-23.099966f, -46.199932f` after 51;
   `-30.0f, -76.500015f` after 101; `-60.0f, -157.80057f` after 101; `-30.0f, -137.40063f` after 103), and before
   and after every overstressed period that was read at both ends both angles were the same; the overstressed period
   from 12818 to 13120 was not read at its end, so whether the 6.85° was added there or in the cleared period after it
   is not known. By my reading nothing in the branch writes a running clock's angles but `Clock::tick`
   (`engine/src/clock.rs:134-138`, `toward` bounded by that speed; `glue/contraptions/lifts.rs:397`; `:445`, `:502`,
   `:2155` and `engine/src/lifts.rs:176` set a clock's hands, assemble or load it), so how the angle left the grid is
   not known. It does not touch the overstress decision, and it did not come back in run 3, so no DEBUG build was
   made; the branch's DEBUG log has no line for a clock.

Found on the way:
- The staircase's first large cogwheel has to lie against the gearbox's side with its axis along that face's normal:
  `create:large_cogwheel[axis=x]` on the south face of a `gearbox[axis=x]` joined nothing (the windmill's first click
  turned the line alone, `Size: 25`, `Stress: 16.0f`, `00`, `01`, `02`), `[axis=z]` did, as `GearboxBlock.hasShaftTowards`
  is `face.getAxis() != state.getValue(AXIS)` (`:60-62`) and a cogwheel's shaft runs along its own axis. `04` shows the
  staircase as run.
- `ctl look-at block X Y Z FACE` aims at the face's centre; `ctl turn 0 -10` after it puts the crosshair at the top edge
  (y 150.94 on a bearing at y 150) for the assemble click, which is answered while the game runs only. `look-at x y z`
  (a point) missed the block at 2.5 blocks. `tp` into a cell that holds a block is refused without a word: the player
  stays where it was.
- A bearing's board: `ctl mouse right down` at the centre of a face opens "Movement Mode" (`00e`); 26 px of
  `mouse-move` (1.8° of yaw) took the cursor from the first icon to the second (`00h`); `mouse right up` sets
  `ScrollOption: 1`.
- A windmill clicked off after some 700 running ticks leaves a `ROTATE_PLACE_RETURNED` bearing that has turned past
  22.5° assembled and stopped (−212.0°) while the `ROTATE_PLACE` ones put their structures back at the nearest quarter;
  click it to get it down.
- `tick step N` returns at once and its N ticks run over the next N ticks, so a reading N/20 s later can still be a tick
  old. `ctl state`'s `ticks` counts client ticks; `/time query gametime` is the server's clock and equals the port's
  `Since`. `time query daytime` and `gamerule doDaylightCycle` do not exist here; `time set` does.
- With clouds and view bobbing on, two shots of a still rig 1 s apart differ in 3,440 of 336,000 pixels (clouds,
  outlines); with `options-set renderClouds false` and `bobView false`, in 0 of 921,600. Both set back to `true`.
- Right after a relaunch the first screenshot differs from later ones in 758,883 of 921,600 pixels though the scene is
  the same; the second already matches the third exactly (`18` against `19a`, `19c`).
- The HUD overlay of a looked-at bearing: "Overstressed — It appears that this contraption is overstressed…" (Create's
  goggles tooltip for an overstressed block, `KineticBlockEntity.addToTooltip`, `:417-430`) and "Update Bearing —
  Right-click the bearing with an empty hand to attach the structure you just built in front of it." for one standing
  apart with a structure in front (`00i`, `31`). Under `tick freeze` its text fades on the client's clock: `33`–`35`
  keep the goggles icon alone.
- A block removed with `/setblock … air` leaves its break particles standing in the air under `tick freeze` (`24`–`30`);
  a network that turns on again shows white particles along its shafts (`14`, `20`).

Not run: Java Create; survival; goggles worn (the overlay of a looked-at block was read instead); a windmill driven by
another source and overstressed as a structure (`WindmillBearingBlockEntity.onSpeedChanged`'s kept flag, `:39-44`; here
it was the source); the hands' other arrangements; a `ROTATE_NEVER_PLACE` bearing overstressed (by `:238-239` it keeps its structure like `ROTATE_PLACE_RETURNED`); a
sequenced gearshift's turn angle; `main`'s build.

## Anchor assembly order and piston flags (#649, #653) in game on Dev `ba1f24e` (branch `fix/piston-assembly-order`)

Re-check on 2026-12-01, after `a26c8ff0` and `9f3256fa` fixed the panic the section below found, of the Linux build of
Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control socket), with launcher 1.3.7. The
branch's own build is `git archive` of `create/` at `9f3256fa` plus the tag file of #359, `native-ba1f24e-1b59126053c3`,
for the first four launches. **No panic and no "Mod callback disabled" at any point**: the host's log (`logs/latest.log`
of the game home, kept per launch as `gv-664b-run{1,3,4,5,6,7}-host.log`; run 2's was read and not kept) has no
`panicked`, `disabled` or `Mod callback` line in any of the seven launches and no `ERROR` line in the six kept, through
a piston extending and retracting five times in a row and reversing in mid-move, a pulley rising, descending and
reversing in mid-move, and six relaunches. The first difference's cause was read on two DEBUG builds of the same code,
not committed: `native-ba1f24e-432b77c9a18f` (runs 5 and 6: a line in `gantries_to_nbt` and one in `entity_data::save`)
and `cf74c9b2e78a` (run 7: each moving gantry's step and stop); their logs are `gv-debug-664b-run5-debug.log` and
`gv-debug-664b-run7-debug.log` beside the screenshots. One new creative world `anchor664b` on a smooth stone platform at
y 148 (x −8..60, z −10..70), relaunched for each reload. Rigs as in the section below:
`create:piston_extension_pole[facing=east]` (x−1),
`create:mechanical_piston[facing=east,axis_along_first=true,state=retracted]` (x) and a creative motor `[facing=down]`
above, its default extending it; the chests `facing=north` with 3 diamonds and 2 iron ingots; glue with `/create_debug
glue`. A motor was reversed on its value box with a clipboard (`copied_values.Speed`): a motor `[facing=down]` or
`[facing=west]` generates its default 16 as `Gen: -16.0f` (`KineticBlockEntity.convertToDirection`, `:506-508`), so
`Speed {Value: 16, Row: 1}` is that default and `{Value: 16, Row: 0}` reverses it. Under `tick freeze`, `tick step N`,
with the pastes and the bearing clicks made while the game runs. The camera flew (creative flight's double tap of jump),
since `tp` sets the player down on the ground; the chat was hidden for the shots. Compared with Create 6.0.11
(`b62e837`) by its code: Java Create was not run. Screenshots `b664b-NN-…` are in `/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 1. Short grass and a poppy in front of an extending piston | **Pass, as Create, on the branch's build.** Rigs at x 20–22 on z 0, 2, 4 and 6, short grass at (22,149,0) and (22,149,4), poppies at (22,149,2) and (22,149,6) (`01`); the four motors set frozen at T: T+1 `Speeds: [-16.0f, 0.0f]`, still `retracted`; T+2 `moving`, the poles gone, the four plants standing (`02`); T+11 the same (`03`); the motors of the z 4 and z 6 rigs removed at T+11: T+13 both `retracted` with their poles back and the grass and the poppy standing (`04`); the z 0 and z 2 rigs `moving` to T+33 and `extended` at T+34, 32 ticks after their assembly, `create:mechanical_piston_head[facing=east,type=normal]` in both plants' cells, one poppy item at (22.77, 149.85, 2.48) and nothing from the short grass (`05`, `06`). As the section below quotes: `PistonContraption.customBlockRemoval`'s `66 | 16` (`:225`), `Contraption.addBlocksToWorld`'s `world.destroyBlock(targetPos, shouldDropBlocks)` (`:1148`) and `LinearActuatorBlockEntity.tick`'s `if (getSpeed() == 0) tryDisassemble()` (`:95-110`). |
| Re-check: a piston out and in several times, and reversed in mid-move | **Pass.** Pole (20,149,10), piston (21,149,10), a stone at (22,149,10): the motor placed, `extended` with the head at 22 and the stone at 23 (`12`); `Row 0`: `retracted`, the pole back, the stone left at 23 (`13`); `Row 1`: `extended` (`14`); `Row 0`: `retracted` (`15`); `Row 1`: `extended` (`16`); then `Row 0` at tick 16509 and `Row 1` at 16529, 18 ticks into the retraction: `moving` at 16535 and `extended` with its head again by 16549, never `retracted` (`17`). An `extended` piston whose motor is set again, to extend, stays `extended`, as `MechanicalPistonBlockEntity.assemble`'s "Check if not at limit already" (`:68-74`). |
| 2. A lone belt segment in front of a piston or a bearing, by ticker order | **Pass, as Create.** Piston (1,149,10) with its pole (0,149,10) and motor (1,150,10) placed at T, its segment `/setblock`ed at (2,149,10) at T+1: T+2 `moving` with `States: [head, pole, create:belt[…]]` and the segment's cell air, taken in the piston's turn; at T+34 `extended`, the head at (2,149,10) and the segment at (3,149,10); at T+35 its cell air with a connector at (3.58, 149.32, 10.38) and a shaft at (3.5, 149.66, 10.5) (`07`–`09`). Segment (2,149,12) placed first, then the pole, piston and motor: at T+1 its cell air with a connector at (2.32, 149.25, 12.62) and a shaft at (2.5, 149.5, 12.5), and the piston out at T+34 with its head alone, (3,149,12) air (`08`, `09`). Bearing (30,150,20) `facing=up` on a motor (30,149,20), its segment at (30,151,20) placed at T+1: T+2 `Contraption {States: ["create:belt[…part=start…]"], Blocks: [0, 1, 0], Since: 6431L, Rpm: 16.0f}`; its motor removed at T+36: T+37 `Speeds: [0.0f, 0.0f]` with no contraption, T+38 the cell air with a connector at (30.46, 151.68, 20.39) and a shaft at (30.5, 151.78, 20.5) (`10`, `11`). Segment (30,151,22) first, then the motor (30,149,22) and the bearing (30,150,22): at T+1 its cell air with a connector at (30.34, 151.18, 22.58) and a shaft at (30.5, 151.5, 22.5), the bearing at `Speeds: [16.0f, 0.0f]` with no contraption (`10`, `11`). As `LinearActuatorBlockEntity.tick` (`:95-110`), `MechanicalBearingBlockEntity.tick` (`:228-252`) and `BeltBlock.initBelt`'s `if (beltChain.size() < 2) { world.destroyBlock(currentPos, true); return; }` (`:443-445`), run from `BeltBlockEntity.tick` (`:111-114`) at a segment's first tick. |
| 3. Regression: each anchor assembles, moves and places back stone + planks + a chest of items | **Pass, as Create.** Piston: pole (0,149,30), piston (1,149,30), stone (2), planks (3), chest (4) (`18`); the motor at T″, T″+2 `moving` with the three cells air, the contraption holding head, pole, stone, planks and chest (`20`); T″+34 `extended`, head (2), stone (3), planks (4), chest (5) with the items (`21`); its motor removed while extended: `Speeds: [0.0f, 0.0f]`, still `extended`, as `tick`'s `if (getSpeed() != 0) assemble()` under a `running` of false (`:102-106`); set again and reversed: `retracted`, the pole back at (0,149,30), the structure left at 3–5, a normal piston pulling nothing; extended again and the motor removed 6 ticks after the paste: `retracted`, stone (2), planks (3), chest (4) with the items (`22`); removed 26 ticks after the paste: `extended` with the structure at 3–5, as `getGridOffset`'s `clamp((int) (offset + .5f), 0, getExtensionRange())` (`:179-181`). Sticky piston (1,149,32) with the same structure: `extended` with its head `type=sticky` (2), stone (3), planks (4), chest (5) with the items (`23`); its motor reversed: `retracted`, the pole back, the stone back at 2, the planks and the chest, unglued, where they were at 4 and 5 with the items (`24`), as `PistonContraption.addToInitialFrontier`'s `if (offset == 1 && retracting) return true` (`:165`). Mechanical bearing (10,150,40) `facing=up` on a motor (10,149,40), stone (10,151,40), planks (11,151,40), chest (12,151,40) glued (`19`): an empty-hand click at (10.5, 150.9, 40.0), the top edge of its north face, and one stepped tick: `Contraption {Blocks: [0, 1, 0, 1, 1, 0, 2, 1, 0], Since: 18678L, Rpm: 16.0f}`, the cells air; 19 stepped ticks (`25`); the click again, one stepped tick: no contraption, stone (10,151,40), planks (10,151,39), chest (10,151,38) `facing=west` with the items (`26`). Windmill bearing (20,150,50) `facing=up` on `create:gearbox[axis=x]` (20,149,50), a sail frame (20,151,50), 8 `create:white_sail[facing=up]`, the stone (20,152,50) on the frame, planks (21,152,50) and chest (22,152,50) glued to it (`create_debug glue 20 151 50 22 152 50`): an empty-hand click at (20.5, 150.7, 50.0) and one stepped tick: `Gen: 1.0f`, `Speeds: [1.0f, 0.0f]`, `sails: [9, 1, 0, 0]`, 12 states in `Contraption`, the gearbox at 1 rpm in a network of `Size: 2`; 100 stepped ticks: the sails and the structure turned 30° (`27`); 160: 48° (`28`); the click again, one stepped tick: `Speeds: [0.0f, 0.0f]`, frame, 8 sails, stone, planks and chest `facing=north` back where built, with the items (`29`), as `MechanicalBearingBlockEntity.disassemble`'s `angle = 0; … if (isWindmill()) applyRotation();` before `movedContraption.disassemble()` (`:208-216`). Clockwork bearing (40,150,50) `facing=up`, the hour hand a stone (40,151,50) with planks (41,151,50) glued to it, the minute hand the chest (40,152,50) on the axis: the motor (40,149,50) at T, T+2 `Contraption {Blocks: [0, 1, 0, 1, 1, 0], Blocks2: [0, 2, 0], Since: 18869L}`, the cells air, the storage holding the chest's items; running at daytime 13000, `Angle: 150.0f` with `Speed: 0.0f` (19:00 on the 12-hour dial of `getHourTarget`'s `-360 / 12f * (hours % 12)`, `:182-192`), the chest at 0°; `time set 18000`: `Speed: -2.4f`, `Angle: 147.6f`, then `Angle: 0.0f`; the motor removed: stone (40,151,50), planks (41,151,50), chest (40,152,50) `facing=north` with the items (`31`), as `ClockworkBearingBlockEntity.disassemble`'s `hourAngle = 0; minuteAngle = 0; applyRotations();` (`:278-280`). Gantry: `create:gantry_shaft[facing=east]` (31–36,149,60), a carriage `facing=up` (32,150,60) with stone (32,151,60), planks (33,151,60) and chest (34,151,60) glued (`32`); a motor `[facing=east]` (30,149,60) under `tick freeze`: 3 stepped ticks and the carriage and the three cells are air, the shaft under the carriage holding `Contraption {Blocks: [0, 0, 0, 0, 1, 0, 1, 1, 0, 2, 1, 0], PerTick: -0.03125f, Dir: [1, 0, 0]}`; the carriage at (31,150,60), the shaft's start, with the structure at x 31–33 and the items (`34`): DEBUG (run 7) `gantry tick: start [32, 150, 60] offset -0.46875 move -0.03125 (game time 31851)` then `gantry stop: … offset -0.5 -> carriage [31, 150, 60] (game time 31852)`, 16 ticks, as `GantryContraptionEntity.checkPinionShaft` reads the shaft under the carriage's centre and disassembles once `canAssembleOn()` is false there, a `START` at a negative pinion speed (`:129-142`; `GantryShaftBlockEntity.canAssembleOn` `:82-100`, `getPinionMovementSpeed` `:103-108`). A motor `[facing=west]` (37,149,60) instead: `PerTick: 0.03125f`, still moving at 43 (`33`) and 123 ticks (`35`), then the carriage at (36,150,60), the shaft's end, with the structure at x 36–38 and the items (4.5 blocks, between 123 and 163 ticks); the east motor again: back to (31,150,60) with the structure at 31–33, 5 blocks, between 123 and 163 ticks. Rope pulley (40,154,60) `[axis=x]`, two ropes, a magnet, the stone glued to it, the planks and the chest (`36`): a motor `[facing=west]` (41,154,60), 3 stepped ticks: `Speeds: [-16.0f, 0.0f]`, the ropes and the magnet gone, `Contraption {Blocks: [0, 0, 0, 1, 0, 0, 2, 0, 0], Rope: 1b, Min: 0.0f, Max: 217.0f, Dir: [0, -1, 0], PerTick: -0.03125f, Offset: 3.0f}`; by 103 stepped ticks `Stop(0)`: stone (40,153,60), planks (41,153,60), chest (42,153,60) with the items, no rope or magnet (`38`); a motor `[facing=east]` (39,154,60) instead: `Speeds: [16.0f, 0.0f]`, `PerTick: 0.03125f`, descending (`39`); reversed in mid-move, `Row 0` at tick 38322 (`Speeds: [-16.0f, 0.0f]`, `PerTick: -0.03125f`, rising) and `Row 1` at 38400 (`PerTick: 0.03125f`): moving at 38469 and set down by 38505 at `Stop(4)`, magnet (40,150,60), rope (40,151–153,60), stone (40,149,60) on the platform, planks, chest with the items (`40`, `41`), as `PulleyBlockEntity.assemble`'s `getSpeed() > 0 ? Direction.DOWN : Direction.UP` (`:138`). |
| 3 (continued). Save/reload once | **Pass for the piston, the windmill, the clockwork, the pulley and the bearing; the gantry's carriage and structure are lost (difference 1).** (a) Frozen with the piston (1,149,30) `moving`, carrying head, pole, stone, planks and chest (`42`), the clockwork assembled and the windmill assembled (`43`); after quit and relaunch the piston `extended` with head (2), stone (3), planks (4), chest (5) and the items (`44`), the clockwork still assembled (`Angle: -90.0f`), the windmill still assembled (`Angle: 4.5f, Since: 26451`, the gearbox at 1 rpm); the clockwork's motor removed and the windmill clicked: both set down with the items (`45`). (b) Quit with the game running while the pulley was on its way up (`Speeds: [-16.0f, 0.0f]`, `PerTick: -0.03125f`, the magnet's and the stone's cells air) and the gantry carriage on its way east (no carriage cell, `Contraption` on the shaft at (31,149,60)); after the relaunch the pulley went on rising to `Stop(0)` (`PulleyRest: 0`, stone (40,153,60), planks, chest with the items), and the gantry's shaft stood empty: no carriage, stone, planks or chest in the world, no drop (`46`). (c) The bearing assembled by a click (`Blocks: [0, 1, 0, 0, 1, -1, 0, 1, -2]`), quit; after the relaunch still assembled (`Angle: 124.8f, Since: 29031`, `Speeds: [16.0f, 0.0f]`, the cells air, `47`); its motor removed: no contraption, stone (10,151,40), planks (10,151,41), chest (10,151,42) `facing=east` with the items, the quarter nearest its angle at the removal (`48`), as in the #652 section. A gantry that had stopped before its quit (carriage at (36,150,60), structure at 36–38) reloaded whole with the items. |

Differences from Create:

1. **A gantry saved while its carriage moves loses the carriage and its structure.** Unchanged from the section below on
   `9f3256fa` (the two commits touch neither path). DEBUG (`gv-debug-664b-run5-debug.log`, build `432b77c9a18f`; a
   carriage moving east from (31,150,60), `ctl save`): every half second `gantries_to_nbt: entry at start [31, 150, 60]
   (cell block id 0, carriage_facing Up), 4 blocks, offset 0.03125` … `1.96875` and `entity_data::save chunk [1, 3]:
   entry at [31, 150, 60] dropped: block id 0 is no Create block`. The moving gantry is written as a column entry at
   `pos = g.start` (`gantries_to_nbt`, `bearings.rs:1791`), the carriage's own cell, which is air while the carriage is
   carried, and `entity_data::save` keeps only the entries whose cell holds a Create block
   (`glue/entity_data.rs:235-236`), so nothing is written: after the reload no carriage, stone, planks or chest, no
   contraption on any shaft and no item entity (`46`). In Create the carriage and its blocks belong to the
   `GantryContraptionEntity`, saved with it: `AbstractContraptionEntity.addAdditionalSaveData` → `writeAdditional`'s
   `compound.put("Contraption", contraption.writeNBT(registries, spawnPacket))` (`:612-618`). The same code is on
   `main`: `gantries_to_nbt` and `entity_data.rs` are identical at `b338b215` and `9f3256fa`.

Found on the way:
- **A gantry carriage whose shaft is gone stays.** A `create:gantry_carriage[facing=down]` set above a shaft (its shaft
  side pointing at air) and one `facing=up` whose shaft (32,149,60) was then removed both stayed, no drop (run 6).
  Create destroys it: `GantryCarriageBlock.canSurvive` wants a gantry shaft at `pos.relative(FACING.getOpposite())`
  (`:35-40`), `neighborChanged`'s `if (updatePos.equals(pos.relative(state.getValue(FACING).getOpposite())) &&
  !canSurvive(state, world, pos)) world.destroyBlock(pos, true)` (`:80-85`) and `GantryCarriageBlockEntity.initialize`'s
  `if (!getBlockState().canSurvive(level, worldPosition)) level.destroyBlock(worldPosition, true)` (`:52-56`). The port
  has no `can_survive` for the carriage (read in the code, not traced with DEBUG); outside this PR. A carriage's
  `facing` points away from its shaft (`getFacingForPlacement` is the clicked face, `GantryCarriageBlock.java:54-55`):
  `facing=up` on top of a shaft, `axis_along_first=true` for a shaft along x (`getValidGantryShaftAxis`, `:111-121`);
  the `facing=down` one above a shaft stays at `Speeds: [0.0f, 0.0f]` and never assembles.
- The section below's "not traced" paste: a motor's stored speed is 16 by default and `convertToDirection` negates it
  for `facing=down` and `facing=west`, so `Speed {Value: 16, Row: 1}` changes nothing on such a motor and `{Value: 16,
  Row: 0}` reverses it. `ctl select` right after `/give` can run before the hotbar syncs: the click then goes out with
  an empty hand and breaks the motor (one motor lost that way and set again).
- Under `tick freeze` a click on a bearing is not answered: click while the game runs, and with an empty hand (a right
  click with the clipboard in hand copies).
- The host's `logs/` keeps the last seven logs of a day, named as they are rotated: this run's launches pushed the
  section below's two oldest (07:46) out and renamed the rest, whose copies are kept beside the screenshots as
  `gv-debug-664-host-2026-12-01-N.log.gz`.
- `tp` puts the player on the heightmap's ground through command-placed pillars: a stone pillar set with `/fill` or
  `/setblock` does not hold the player here, where the section below's camera stood on one. Creative flight (two taps of
  jump) keeps the camera where `tp` sets it.
- Each `sunrise-ctl` call is two or three game ticks: a paste, `ctl wait 10`, a read and a `/setblock` removed the motor
  26 ticks after the paste.
- The block data of a moving piston, bearing or clockwork under `tick freeze` is written when its turn changes, not each
  tick (`Offset: 0.0f` at T+11, `Angle: 0.3f` after 100 stepped ticks of a windmill).

Not run: Java Create; survival; an elevator, a cart assembler (#663) and the pistons' other movement modes; a gantry's
or a bearing's speed change in mid-move (a piston's and a pulley's were); a gantry saved while moving after a fix;
`main`'s build.

## Anchor assembly order and piston flags (#649, #653) in game on Dev `ba1f24e` (branch `fix/piston-assembly-order`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The branch's own build is `git archive` of `create/` at `d84254c0` plus the one
uncommitted tag file of #359 (`data/c/tags/block/barrels.json`), `native-ba1f24e-4b1697c90e4d`. **It panics inside its
level tick at a piston's first turn after its assembly, and the host then disables that hook for the session: nothing
Create does in a level tick runs any more (first difference below).** Rows 2 and 3, and row 1's second half, were
therefore taken on DEBUG builds of the same code with that one nested borrow undone, not committed:
`native-ba1f24e-83ac8f0f2ea3` (DEBUG lines: each `world_running` change, each solve, each moving piston's inputs, each
assembly turn, each block write with its flags), `500bc023afb4` (a backtrace when `with_world` is entered while
borrowed), `90bb61abf34e` (the undo: `piston_turn` and `pulley_turn` read `keeps_loaded_limit` on the world they
already hold), `e8601dccfce2` (the pulley's per-tick state) and `17c4cc54d0ef` (the gantry's). Their logs are
`gv-debug-664-run1` (world `anchor664d`, stepped), `run2` (its reload, with the backtrace), `run4`–`run7` (world
`anchor664w`), each `-debug.log`, and `gv-debug-664-host-errors.log` beside the screenshots.
Worlds: `anchor664` for the branch's build, `anchor664d` for the first DEBUG runs and `anchor664w` for the rest (the
first two removed afterwards), all new creative worlds on a smooth stone platform at y 148. Pistons:
`create:piston_extension_pole[facing=east]` (x−1),
`create:mechanical_piston[facing=east,axis_along_first=true,state=retracted]` (x) and a creative motor `[facing=down]`
above, its default −16 at the piston extending it (16 rpm is 0.03125 blocks a tick, 32 ticks a block); the plants at
x+1 on the platform. Belts were placed with `/setblock` under `tick freeze`; the bearings, the windmill and the
structures with stone, oak planks and a chest `facing=north` of 3 diamonds and 2 iron ingots, glued with
`/create_debug glue`; the camera stood on stone pillars, since `tp` sets the player down on the ground; the chat was
hidden for the shots. Compared with Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots
`b664-NN-…` are in `/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 1. Short grass and a poppy in front of an extending piston | **Pass, as Create, on the DEBUG builds; the branch's build gets two ticks in.** The branch's build, world `anchor664`: grass at (2,149,0) and (2,149,4), poppies at (2,149,2) and (2,149,6) (`01`); the four motors set frozen at T, T+1: `Speeds: [-16.0f, 0.0f]`, still `retracted`; T+2: `moving`, the poles gone, the four plants standing (`02`); T+3 and T+12 the same (`03`, which already shows the host's notice of the first difference), and still at T+42 and 190 running ticks later, no head ever placed. DEBUG build `90bb61abf34e`, world `anchor664w`: the rig at x 20–22 (`06`); motors at T′, T′+2: `moving`, poles gone, plants standing (`07`); T′+11 the same (`08`); the motors of the z 4 and z 6 rigs removed at T′+11, T′+13: both `retracted` with their poles back and the grass and the poppy standing (`09`); the z 0 and z 2 rigs `moving` to T′+34, T′+35: `extended`, `create:mechanical_piston_head[facing=east,type=normal]` in both plants' cells, one poppy item at (22.43, 149.59, 1.24) and nothing from the short grass (`10`). DEBUG writes: `set_state [21, 149, z] -> "…state=moving" flags BlockUpdateFlags(82)`, the pole's removal 114, and at the end `[21, 149, z] -> "…state=extended" flags BlockUpdateFlags(19)` with `[22, 149, z] -> head flags BlockUpdateFlags(67)`; the stop short `[20, 149, z] -> pole flags BlockUpdateFlags(67)` and `[21, 149, z] -> "…state=retracted" flags BlockUpdateFlags(19)`. As `PistonContraption.customBlockRemoval`'s `world.setBlock(pos, blockState.setValue(MechanicalPistonBlock.STATE, PistonState.MOVING), 66 | 16)` (`:225`), `Contraption.addBlocksToWorld`'s `world.destroyBlock(targetPos, shouldDropBlocks)` (`:1148`, the drop only where a block lands) and `setBlock(targetPos, state, Block.UPDATE_MOVE_BY_PISTON | Block.UPDATE_ALL)` (`:1160`), `MechanicalPistonBlockEntity.disassemble`'s `3 | 16` (`:99-100`), `customBlockPlacement`'s (`:213-214`), and `LinearActuatorBlockEntity.tick`'s `if (getSpeed() == 0) tryDisassemble()` (`:95-110`). A piston extended by one pole leaves the pole's cell air: the pole lands in the piston's own cell, where `customBlockPlacement` places nothing. |
| 2. A lone belt segment in front of a piston or a bearing, by ticker order | **Pass, as Create (DEBUG build `90bb61abf34e`).** Piston (1,149,10) with its pole and motor placed at T, its segment `/setblock`ed at (2,149,10) at T+1, after the flag: T+2 `set_state [2, 149, 10] -> "minecraft:air" flags BlockUpdateFlags(114)` in the piston's own turn, before any `initBelt`, the piston `moving` with the segment; at its end the head at (2,149,10) and the segment landed at (3,149,10), where it broke as a lone segment: a connector at (3.17, 149.47, 10.03) and a shaft at (3.5, 149.83, 10.5) (`11`). Segment (2,149,12) placed first, then the pole, piston and motor: at T+1 its cell air with a connector and a shaft at (2.49, 149.43, 12.31) and (2.5, 149.66, 12.5), and the piston then out with its head alone, (3,149,12) air (`11`). Bearing (30,150,20) `facing=up` on a motor, its segment at (30,151,20) placed at T+1: T+2 `Contraption {States: ["create:belt[…part=start…]"], Blocks: [0, 1, 0], Since: 1693, Rpm: 16.0f}`; its motor removed: no contraption, the segment's cell air, a connector and a shaft at its cell (`12`). Segment (30,151,22) first, then the motor and bearing: at T+1 its cell air with a connector and a shaft, the bearing at 16 rpm with no contraption (`12`). As `LinearActuatorBlockEntity.tick` (`:69-100`) and `MechanicalBearingBlockEntity.tick` (`:228-252`), each answering `assembleNextTick` in its own ticker before a segment registered after it, and `BeltBlockEntity.initBelt` (`:443-444`) destroying a lone segment at its first tick, as #646 found for one set down. |
| 3. Regression: each anchor still assembles, moves and places back stone + planks + a chest of items | **Pass on the DEBUG builds, except the gantry's save (second difference).** Pistons: pole (0,149,30), piston (1,149,30), stone (2), planks (3), chest (4) (`13`); the motor at T″, T″+12 `moving` with the three cells air; the motor removed at T″+12, T″+14 `retracted` and the three blocks back at 2–4 with the items. Sticky piston (1,149,32) with the same structure (`14`): `extended` at T″+35, head (2), stone (3), planks (4), chest (5) with the items; its motor's setting reversed on its value box (`hz_motor`): `piston_turn … rpm=16`, `set_state [2, 149, 32] -> air 114`, `[3, 149, 32] -> air 114` (the head and the stone), then `[1, 149, 32] -> "…state=extended" 19`, `[0, 149, 32] -> pole 67`, `[2, 149, 32] -> stone 67`, `[1, 149, 32] -> "…state=retracted" 19`: the stone back at 2, the planks and the chest, unglued, where they were, with the items (`15`), as `PistonContraption.addToInitialFrontier`'s `if (offset == 1 && retracting) return true` (`:165`). Mechanical bearing (10,149,40) `facing=up` on a motor, the structure glued above: taken at T+2 (`Blocks: [0, 1, 0, 1, 1, 0, 2, 1, 0]`, `Since: 2390`); an empty-hand click at (10.5, 149.9, 40.0), the top edge of its north face, at 2409 (19 ticks, 91.2°), one stepped tick: stone (10,150,40), planks (10,150,39), chest (10,150,38) `facing=west`, the items kept, the writes 67 (`17`; `16` is the turning chest close up). Windmill bearing (20,149,50) `facing=up` on `create:gearbox[axis=x]`, a sail frame, 8 `create:white_sail[facing=up]`, the stone on the frame glued to it and the planks and chest glued to it (`18`): an empty-hand click at (20.5, 149.8, 50.0) and one stepped tick: `Gen: 1.0f`, 12 blocks in `Contraption`, `sails: [9, 1, 0, 0]`, the gearbox at 1 rpm in a network of `Size: 2`; 100 ticks 30° (`19`), 160 ticks 48.0° (`20`); a second click at (20.28, 149.62, 50.0) and one stepped tick: all 12 back where they were built, the chest `facing=north` with the items (`21`), as `MechanicalBearingBlockEntity.disassemble`'s `angle = 0; … if (isWindmill()) applyRotation();` before `movedContraption.disassemble()` (`:208-225`). Clockwork bearing (40,149,50) `facing=up` on a motor, the hour hand a stone with planks glued beside it and the minute hand the chest on the axis: taken at T+2 (`Blocks: [0, 1, 0, 1, 1, 0] Speed: 2.4f`, `Blocks2: [0, 2, 0] Speed2: 4.8f`); at 2612 `Angle: 90.0f, Angle2: 30.0f, Speed: 0.0f, Speed2: 0.0f` (09:00), at 2624 `Angle2: 24.0f` following the time (`22`); the motor removed, two stepped ticks: stone, planks and the chest `facing=north` back in a line with the items (`23`), as `ClockworkBearingBlockEntity.disassemble`'s `hourAngle = 0; minuteAngle = 0; applyRotations();` (`:274-292`). Gantry: `create:gantry_shaft[facing=east]` (31–36,149,60), a carriage `facing=up` on 32 with the stone glued to it, the planks and the chest (`24`); a motor `[facing=east]` at (30,149,60): three stepped ticks and the carriage and the three blocks are gone (writes 114); 20 more and the carriage at (31,150,60), the shaft's start, with stone, planks and chest at x 31–33 and the items, the writes 67 (`25`); a motor `[facing=west]` at (37,149,60) instead: `start=[31, 150, 60]`, `shaft=Some((East, Start, false))`, `Move(0.03125)` a tick to `Stop` at (36,150,60) with the blocks at x 36–38 (`33`), as `GantryCarriageBlockEntity.tick` (`:63-72`) and `tryAssemble`. Rope pulley (40,154,60) `[axis=x]`, two ropes, a magnet, the stone glued to it, the planks and the chest (`26`): a motor above it does nothing, its shafts are on its `axis` faces (`PulleyBlock extends HorizontalAxisKineticBlock`); a motor `[facing=west]` at (41,154,60): three stepped ticks and `Speeds: [-16.0f, 0.0f]`, the ropes and the magnet gone with writes 66, the structure with 114, `Contraption {Blocks: [0, 0, 0, 1, 0, 0, 2, 0, 0], Rope: 1b, Min: 0.0f, Max: 217.0f, Dir: [0, -1, 0], PerTick: -0.03125f}`; it rose: `offset=1.03125` at 2769, `Stop(0)` at 2801, stone (40,153,60), planks (41), chest (42) with the items, no rope or magnet (`28`); a motor `[facing=east]` at (39,154,60) instead: `Speeds: [16.0f]`, it descended to `Stop(4)`: magnet (40,150,60), rope (40,151–153,60) with writes 66, stone (40,149,60) on the platform, planks, chest with the items (`34`), as `PulleyBlockEntity.assemble`'s `getSpeed() > 0 ? Direction.DOWN : Direction.UP` (`:138`) and `disassemble`'s rope and magnet under `if (offset > 0)`. |
| 3 (continued). Save/reload | **Pass, except the gantry (second difference).** (a) Frozen with the piston (1,149,30) `moving`, carrying head, pole, stone, planks and chest (`29`), the clockwork assembled (`Angle: 30.0f, Angle2: -72.0f`) and the windmill assembled (12 blocks, `Since: 3834`); after quit and relaunch the piston `extended` with head (2), stone (3), planks (4), chest (5) and the items (`30`), the clockwork still assembled (`Angle2: -100.8f, Speed2: -1.2f`), the windmill still assembled (12 blocks, `Angle: 22.8f, Since: 3909`); the clockwork's motor removed and the windmill clicked, two stepped ticks: both set down with the items. (b) Frozen with the bearing assembled (3 blocks, `Since: 3976`), the pulley on its way down and the gantry carriage on its way east (`31`); after the relaunch (`gv-debug-664-run6`): the loaded pistons answered their load flags at their turns without changing (`piston_turn [1, 149, 0] … running=None … state=extended`), the pulley re-flagged at 4382 and went on (`offset 0.59375` → `Stop(4)`, `34`), the bearing still assembled (`Angle: 105.6001f, Since: 4373`) and set down a quarter on from where it was taken by its motor's removal, stone (10,150,40), planks (9,150,40), chest (8,150,40) `facing=south` with the items (`35`); the gantry's carriage, stone, planks and chest were gone (`32`). The pulley's rise in the row above went over a reload too: saved moving, `offset=1.03125` at 2769 on the load, `Stop(0)` at 2801 (`gv-debug-664-run5`). |

Differences from Create:

1. **The branch's build panics at a piston's first turn after its assembly, and Create's level tick stops for the
   session.** What a player sees: the piston's head slides out on the screen while the world's cells stay `moving`
   and the head is never placed (`03`, `04`); the host's red notice "Mod callback disabled — create panicked in
   level_tick_post" (`03`); a creative motor placed afterwards never gets a speed (`Speed: 0.0f, NeedsSpeedUpdate: 1b`
   870 ticks later); a lone belt segment never breaks; the same on loading a world saved with a piston mid-move.
   DEBUG (`gv-debug-664-run1`, stepped): the motor at 1348, at 1349 `solve at game time 1349: events=2,
   piston_checks=[[1, 149, 0]]`; at 1350 `assembly_turn [1, 149, 0] MechanicalPiston … answered=Some(true)`,
   `piston_turn … rpm=-16 running=None`, `set_state [0, 149, 0] -> "minecraft:air" flags BlockUpdateFlags(114)`,
   `set_state [1, 149, 0] -> "…state=moving" flags BlockUpdateFlags(82)`; at 1351 `tick_pistons [1, 149, 0] …
   flagged=false … piston=Some((false, 0.0, 1)) rpm=-16`, then `solve at game time 1351: events=1,
   piston_checks=[[1, 149, 0]]`: the piston's own `moving` write, now made after its base tick, detaches and re-attaches
   its kinetic part (`Kinetics::set`, `engine/src/kinetics.rs:846-851`, "Detached, it has no speed until its next tick
   attaches it again"), and the solve reports a Speed event for it; at 1352 `tick_pistons … flagged=true …
   piston=Some((false, 0.03125, 1))`, `assembly_turn … 1352`, `piston_turn [1, 149, 0] at 1352: …
   running=Some((false, 0.03125, 1))`, and no solve line after it. `piston_turn` reaches
   `super::keeps_loaded_limit(dim, pos)` inside its own `with_world` closure
   (`glue/contraptions/bearings.rs:1135-1144`), a second `with_world` on the same `RefCell`:
   the host's log has `[Server thread/ERROR]: [mod_vocab::runtime] mod create panicked in hook level_tick_post and has
   been disabled for this hook for the rest of the session: RefCell already borrowed`. The backtrace (`run2`, a world
   loaded with that piston mid-move: `piston_turn … at 8219 … running=Some((false, 0.0, 1))`): `0:
   create::glue::contraptions::keeps_loaded_limit`, `2: create::glue::world::with_world::<…,
   create::glue::contraptions::bearings::piston_turn::{closure#1}>`, `3: …bearings::piston_turn`, `4:
   …contraptions::assembly_turn`, `5: …logistics::belt::tick_transport`, `6: …Logistics::level_tick`,
   `7: <create::Create as Hooks>::level_tick_post`. `pulley_turn` has the same closure (`lifts.rs:649-657`), and so has
   `main`'s `tick_pistons` (`bearings.rs:1080-1089`), where by its code only a speed change of a moving piston or
   pulley reaches it (`main`'s build was not run). The same Speed event also costs the piston the next tick's movement
   (full at T′+35, 33 ticks after its assembly, where Create's takes 32). In Create `customBlockRemoval`'s write
   carries `UPDATE_KNOWN_SHAPE` (`66 | 16`), the flag that keeps a write from updating neighbour shapes; it is
   `KineticBlock.updateIndirectNeighbourShapes` that clears a kinetic block's information (`kbe.warnOfMovement();
   kbe.clearKineticInformation(); kbe.updateSpeed = true;`), and `KineticBlockEntity.tick` that then runs
   `attachKinetics()` (`:98-100`) and so `onSpeedChanged`. With Create's flags the piston's own write doesn't raise
   its `assembleNextTick`, and `LinearActuatorBlockEntity.tick` goes straight on with `offset + getMovementSpeed()`.
   The PR's tests don't reach the panic: the test
   `assembly_order_tests::grass_in_front_of_an_extending_piston_stays_until_the_head_lands`
   loops `Contraptions::level_tick` and `Logistics::level_tick` without `CreateWorld::tick`, so no solve follows the
   assembly turn.
2. **A gantry saved while its carriage moves loses the carriage and its structure.** After the reload the shaft stood
   empty (`32`): no carriage, stone, planks or chest in the world, no drop, and no gantry turn in the engine's list
   (`gv-debug-664-run7`: no gantry line at all, where the same build logs one a tick for a moving gantry). Cause: a
   moving gantry is written as a column entry at `pos = g.start` (`gantries_to_nbt`, `bearings.rs:1805`), the carriage's
   own cell, which is air while the carriage is carried; `entity_data::save` drops an entry whose cell holds no Create
   block (`glue/entity_data.rs:235-236`, `with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten()?`). So nothing is
   written: with a gantry moving, `ctl save` left chunk (1, 3)'s `sunrise:attachments` with `create_glue` alone. The
   same code is on `main` (the PR doesn't touch these files). In Create the carriage and its blocks belong to the
   `GantryContraptionEntity`, saved with it (`AbstractContraptionEntity.addAdditionalSaveData`, `:612`).

Found on the way:
- A second `/fill` of the platform (the client had not drawn the first one) broke the plants above it with their drops
  and overwrote the blocks at y 148, two motors among them: a `fill` re-sets every block and sends neighbour updates,
  and this engine breaks a plant on one, as #645 found for `/setblock`. The plants' and the bearings' rows were built
  again elsewhere and the motors re-placed; fill before placing anything on a platform.
- `GV_DEBUG` has to be set before `env.sh` is sourced: it fixes `CREATE_DEBUG_LOG` there. With the default name the
  existing `gv-debug.log` is not opened again and nothing is logged (the first reload of `anchor664w` has no log for
  that reason).
- The host's panic line is in `logs/latest.log` of the game home (shown by `sunrise-ctl logs` until the next launch),
  not in `play.log`.
- One launch of a DEBUG build left the world about 30 s after it loaded, with nothing in either log, as the #644 run
  saw once; the next launch ran on.
- Under `tick freeze` the client draws a moving piston's head out on its own clock while the server's cells stay
  `moving` (`03`, `04`).
- A windmill bearing at y 149 under its north sail is clicked from 4.5 blocks away: `look-at 20.5 149.8 50.0`, and
  `20.28 149.62 50.0` once the sails are turned.
- A bearing whose motor stayed after it was clicked down doesn't take its structure again on the same `/setblock`
  (no speed change): Create's `assembleNextTick` comes from `onSpeedChanged` or a click; click it.
- A rope pulley is driven from its `axis` faces; `getSpeed() < 0` raises it and at offset 0 its set-down places no
  rope or magnet.
- `hz_motor`'s standpoints (feet a block below the motor, 3 blocks off) don't reach a motor at platform level beside
  the shaft line or one 5 blocks up; a hand paste of `Speed {Value: 16, Row: 0}` or `Row: 1` at the centre of the north
  face of the gantry's and the pulley's motors (facing east and west) left them at `Gen: -16.0f` with the shaft and
  the pulley unchanged, where the piston's motor (facing down) took `hz_motor`'s paste; not traced. A motor turned the
  other way round the shaft line (`convertToDirection`) reversed both.
- A motor's block data doesn't show a pasted change by itself: the sticky piston's motor read `Speed: 16.0f` after
  the paste that reversed its piston (`piston_turn … rpm=16`).

Not run: Java Create; survival; the branch's own build past a piston's first turn after its assembly (so rows 2 and 3
and the stop short of row 1 are the DEBUG builds' with the borrow undone); a pulley's or gantry's speed change mid-move
on the branch's build (the same nested closure); an elevator, a cart assembler (#663) and the pistons' other movement
modes; a clockwork's hand arrangements; `main`'s build.

## Bearing speed-change timing (#652) in game on Dev `ba1f24e` (branch `fix/bearing-speed-changed-now`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `803913f7` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-1185121c5bd1`, the instance's selected build. No DEBUG build was made: nothing differed. A new creative
world `bear652` on a smooth stone platform at y 148 (x −8..60, z −10..70). Rig: a creative motor (10,149,20) facing
up, `/setblock`ed at its default 16 rpm or pasted to 1 or −16 rpm with a clipboard (`copied_values.Speed`) as in #644;
a mechanical bearing (10,150,20) facing up; above it a stone (10,151,20), oak planks (11,151,20) and a chest
(12,151,20) facing north with 3 diamonds and 2 iron ingots, glued (`/create_debug glue 10 151 20 12 151 20`). Under
`tick freeze`, `tick step N`: a motor `/setblock`ed at T is applied at T+1 and the bearing takes the structure at T+2
(`Contraption.Since`); 16 rpm is 4.8° a tick and 1 rpm 0.3°, so the angle at T+2+k is what k ticks give; `Contraption`
(`Angle` at `Since`, `Rpm`) is written when the turn changes, not each tick, and a read right after a step can be a
tick old. The camera stood on stone pillars at (13,149..151,24) and (17,149..151,35), since `tp` sets the player down
on the ground; the chat was hidden for the shots. Compared with Create 6.0.11 (`b62e837`) by its code: Java Create was
not run. Screenshots `b652-NN-…` are in `/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 1. The motor removed, frozen and stepped (`ROTATE_PLACE`, the default) | **Pass, as Create.** (a) Assembled at game time 3744; at 3753 (9 ticks, 43.2°, `02`) `setblock 10 149 20 air`, one stepped tick (3754): stone (10,151,20), planks (11,151,20), chest (12,151,20) `facing=north`, its 3 diamonds and 2 iron in it, `Speeds: [0.0f, 0.0f]`, no contraption: 0° (`03`). (b) Assembled again at 3756; at 3766 (10 ticks, 48.0°, `04`) the motor removed, one tick (3767): stone (10,151,20), planks (10,151,19), chest (10,151,18) `facing=west`, the items kept: 90° (`05`). (c) Either side of the boundary, at 1 rpm: the motor took the structure at 9256 and a left click with the clipboard `Speed {Value: 1, Row: 1}` on its north face set it to 1 rpm (`Angle: 0.3f, Since: 9257, Rpm: 1.0f`); at 9404 (148 × 0.3 = 44.4°, `35`) the motor removed, one tick: back in the orientation it was taken in, stone (10,151,20), planks (10,151,21), chest (10,151,22) `facing=east`, 0° (`36`). Assembled at 9407 the same way; at 9556 (149 × 0.3 = 44.7°, `37`) removed, one tick: stone (10,151,20), planks (11,151,20), chest (12,151,20) `facing=north`, 90° (`38`). As `onSpeedChanged` at the change, with the angle as the bearing's last tick left it (`angle = Math.round(angle)`, `:128-132`: 43.2 → 43, 44.4 → 44, 44.7 → 45), then `tick`'s `disassemble` (`:235-248`) and `makeStructureTransform` (`ControlledContraptionEntity.java:216-222`) with `StructureTransform`'s `Math.round(yRotation / 90) * 90` (`:70-85`: 44 → 0, 45 → 90). |
| 2. "Only Place near Initial Angle" (`ROTATE_PLACE_RETURNED`), stopped at 48.0° | **Pass, as Create.** Set on the bearing's board: a right click held at the centre of its north face opened "Movement Mode" (`14`), the mouse turned right put the cursor on the third icon (`15`), back left onto the middle one (`16`), released: `ScrollOption: 1`, the box's icon changed (`17`). The structure stood at 180° (stone (10,151,20), planks (9,151,20), chest (8,151,20) `facing=south`); assembled at 7372, 48.0° at 7382 (`18`), the motor removed: one tick (7383) `Contraption {Angle: 48.0f, Since: 7383, Rpm: 0.0f}`, the saved turn `[48.0, 7383, 0, 0.0]`, `Speeds: [0.0f, 0.0f]`, its cells air and its storage holding the chest's items (`19`). After 20 stepped ticks and 165 running (7403, 7568) still `Angle: 48.0f, Since: 7383`; three screenshots 1 s apart with the game running differ in 0 of the 91,200 pixels of the rig's 380×240 region (`20`–`22`). As `onSpeedChanged` (`:128-132`: 47.999996 rounds to 48), `canDisassemble` false at 48° (`isNearInitialAngle`, `:272-274`) and `getAngularSpeed()` 0 (`:142-151`). |
| 3. The motor reversed on its value box mid-turn | **Pass, as Create.** From the 90° orientation (stone (10,151,20), planks (10,151,19), chest (10,151,18) `facing=west`) assembled at 3974; at 3983 (9 ticks, 43.2°, `06`) `Speed {Value: 16, Row: 0}` pasted with a left click on the motor's north face, the motor `Speed: -16.0f`; one stepped tick (3984): `Speeds: [-16.0f, 0.0f]`, `Contraption {Angle: 38.2f, Since: 3984, Rpm: -16.0f}` (`07`): `round(43.2) − 4.8`, rounded to the whole degree at the change and turned back from there; by the turn 14.2° five ticks later (`08`) and 335.8° four more (`09`). As `onSpeedChanged` (`:128-132`) and `tick`'s `angle + getAngularSpeed()` (`:259-266`). With the angle taken a tick later, as before #652, it read `round(48.0) − 4.8`, 43.2. |
| 4. The bearing broken mid-turn (an empty-hand left click near the top edge of its north face) | **Pass, as Create.** (a) Reversed as in 3, at 4007 (287.8° of that turn, `10`): the click, one stepped tick (4008): stone (10,151,20), planks (11,151,20), chest (12,151,20) `facing=north`, the items kept, the bearing's cell air: 270°, the nearest quarter (`11`). (b) The bearing `/setblock`ed again, assembled at 4010 at −16 rpm from the 0° orientation; at 4039 (29 ticks, 220.8°, `12`): the click, one tick (4040): stone (10,151,20), planks (9,151,20), chest (8,151,20) `facing=south`, the items kept: 180° (`13`). As `remove` → `disassemble` (`:70-74`, `:208-225`): the entity keeps the angle as the bearing's last tick left it, whole degree or not, and `makeStructureTransform` rounds it to the quarter (`:216-222`, `StructureTransform.java:70-85`). |
| 5. A windmill with sails; save/quit/reload with a bearing stopped assembled | **Pass.** A windmill bearing (20,150,30) facing up on `create:gearbox[axis=x]` (20,149,30), a sail frame (20,151,30) and 8 `create:white_sail` `facing=up` around it (`23`); an empty-hand right click near the top edge of its north face at 7574 assembled it at 7575: `Gen: 1.0f`, `Speeds: [1.0f, 0.0f]`, 9 sail blocks with the frame, `Contraption {Angle: 0.0f, Since: 7575, Rpm: 1.0f}`, 0.3° at 7576 (`24`), the gearbox at 1 rpm in a network of `Size: 2`. 100 stepped ticks later (7677) the sails stand turned 30° (`25`); running, three screenshots 1 s apart differ in 28,992 and 29,071 of the 72,000 pixels of the wheel's 400×180 region (`26`–`28`). Save/quit/relaunch with 2's bearing stopped assembled: before the quit `Contraption {Angle: 48.0f, Since: 7383, Rpm: 0.0f}`, `turn [48.0, 7383, 0, 0.0]`, `ScrollOption: 1` (`29`); after the relaunch (loaded at 8299) `Contraption {Angle: 48.0f, Since: 8299, Rpm: 0.0f}`, `turn [48.0, 8299, 0, 0.0]`, `ScrollOption: 1`, the storage with the chest's items, the cells air (`30`), 0 of 91,200 pixels differ 1 s apart with the game running (`31`, `32`), the windmill still assembled. A motor `/setblock`ed again (16 rpm) at 9199: `Angle: 52.8f, Since: 9201, Rpm: 16.0f` (`33`, `34`), on from where it stood. |

Differences from Create: none found in these checks.

Found on the way:
- A motor `/setblock`ed beside a stopped assembled bearing turns it on one tick after the motor's block change, with
  or without a reload: stopped at `Angle: 24.0f, Since: 11615`; the motor at 11615, the turn `[24.0, 11615, 0, 0]`
  still at 11616, `Angle: 28.8f, Since: 11617, Rpm: 16.0f` at 11617; after the reload 9199 → 9201 the same. A bearing
  apart takes the structure two ticks after the `/setblock`, as in the #644 run. Java's block entities tick in an order
  of their own (`KineticBlockEntity.tick` → `attachKinetics`, `:98-100`, before or after the bearing's own `tick`), so
  either tick is Create's.
- A `ScrollOptionBehaviour`'s board is a bar with its icons 10 GUI pixels apart, the cursor starting on the current
  one and moving 2.2 pixels per degree of turn (`engine/src/board.rs`, `glue/interaction/board.rs`): 7° to the right
  took the third option (`39`), 4.5° back the second (`40`).
- Under `tick freeze` a turning bearing's `Contraption` is written when its turn changes, not each tick, and the
  break particles of a block stand still in the air (`11`, `13`).

Not run: `ROTATE_NEVER_PLACE`, a `ROTATE_PLACE_RETURNED` bearing stopped within 22.5° of its start, a stalled structure
(`onSpeedChanged`'s `isStalled`, `:129-131`), a sequenced gearshift's turn angle (`sequencedAngleLimit`, `:133-139`,
`:261-264`), an overstressed or counter-driven windmill (`WindmillBearingBlockEntity.onSpeedChanged`, `:40-44`), a
clockwork bearing, survival, Java Create.

## Belt set-down parity (#647) in game on Dev `ba1f24e` (branch `fix/set-down-diffs`)

Runs on 2026-12-01 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `f764f303` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-ee5e4c5f280c`, the instance's selected build. No DEBUG build was made: nothing differed. A new creative
world `belt647` on a smooth stone platform at y 148 (x −8..60, z −10..70): item B's belts facing east at x 0–2 on
z 0, 5 and 15 with a shaft north of the START and a creative motor facing south; item C at (20..23, 149, 30) and
(28..31, 149, 28..31); item D at z 40 and z 44–45; the #646 rigs at z 50–52, (10, 149..151, 20–22) and z 42. Belts
were placed with `/setblock` under `tick freeze`, then `tick step 6`; items were summoned above them; the camera stood
on stone pillars, since `tp` sets the player down on the ground; the chat was hidden for the shots. Compared with
Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots `b647-NN-…` are in
`/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| B. A powered 3-long belt whose controller is rewritten in place to face the other way | **Pass, as Create.** START (0,149,15), MIDDLE (1,149,15), END (2,149,15) facing east, 16 rpm, 2 iron at belt position 1.26 and 1 gold at 2.08 on their way to the START (`positive: 0`, `09`). `/setblock 0 149 15 create:belt[facing=west,slope=horizontal,part=start]`: the block entity stays (`Length: 3`, `Controller` itself, `Speed: 16.0f`, the inventory), and at the next tick `positive: 1` with the list reversed. Both items now hang west of the START and move on west (`10`, `11`); the gold leaves at position 3, the iron follows (`12`–`14`), and both lie at (−3.29, 149, 15.5). As `KineticBlock.onPlace`, which keeps the speed for kinetically equivalent states (`KineticBlock.java:24-43`, `BeltBlock.java:113-116`), `BeltInventory.tick`, which reverses the items when `getDirectionAwareBeltMovementSpeed` changes sign (`BeltInventory.java:79-82`, `BeltBlockEntity.java:318-324`, `:383-390`), and `BeltHelper.getVectorForOffset`, which sets an item `offset − 0.5` along the facing it reads now (`BeltHelper.java:84-105`): the iron at 1.31 stands at x −0.31 (`07`), and the way out is `getBeltChainDirection`, west for an east–west belt at +16 (`eject`, `BeltInventory.java:434-449`). The MIDDLE and END keep `facing=east` and `Controller [0,149,15]`; the belts rewritten the same way on z 0 and z 5 still read `facing=west`, their own controller and `positive: 1` after the reload. |
| C. Two belts whose chains touch, after save/quit/reload | **Pass, as Create.** Two shapes. (1) A [START (20,149,30), END (21,149,30)] and B [START (22,149,30), END (23,149,30)], facing east, each on its own shaft and motor, a diamond on A and an emerald on B (`20`). After quit and relaunch: START (20) `Controller [20,149,30]`, `Length: 2`, `Index: 0`, END (21) `Controller [20,149,30]`, `Index: 1`; START (22) `Controller [22,149,30]`, `Length: 2`, `Index: 0`, END (23) `Controller [22,149,30]`, `Index: 1`; all `Speed: 16.0f`. The saved items were carried off while the world loaded: the diamond lies west of A's START, the emerald beside it, since `eject` throws it west from B's START at x 22 and it fell on A's END, which took it (`BeltBlock.entityInside`, `:184`); a new diamond and a new emerald are taken by A's and B's own controller (`23`). (2) Seed 150447's shape: P [START (30,149,31), END (30,149,30)] facing north on its shaft and motor, formed; then `/setblock 30 149 30 …facing=east,part=start` and `/setblock 31 149 30 …facing=east,part=end` on their own shaft and motor: Q forms with `Controller [30,149,30]` and P's START keeps `Length: 2`, `Index: 0`, `Controller` itself, so P's chain leads into Q's controller (`21`). After the reload: (30,149,31) `Controller [30,149,31]`, `Length: 2`, `Index: 0`; (30,149,30) `Controller [30,149,30]`, `Length: 2`, `Index: 0`; (31,149,30) `Controller [30,149,30]`, `Index: 1`; all `Speed: 16.0f`. P's saved iron left its START southward (`getBeltChainDirection` of a north-facing belt at +16) and lies at (30.5, 149, 33.29), Q's gold west of its START at (28.71, 149, 30.5); a new iron is carried by P and a new gold by Q (`24`). As `BeltBlockEntity.read`: a segment whose `IsController` is set names itself (`:227-228`), the others read `Controller` (`:234-235`). |
| D. A lone segment set down beside a powered network, so that `initBelt` breaks it at its first tick | **Pass, as Create.** (1) Motor (8,149,40) facing east, shafts (9,149,40) and (10,149,40), a gap, a shaft (12,149,40) and a cogwheel (13,149,40): `Size: 3`, `Stress: 0.0f`, 16 rpm, the far shaft and the cog at 0 (`30`). A START facing north at (11,149,40), in line with the shafts, under `tick freeze`: after one stepped tick its cell is air, `Size: 3`, `Stress: 0.0f`, 16 rpm and the far shaft and the cog still 0; a connector and a shaft lie on the ground there, and the readings are the same after 41 ticks (`31`). (2) Motor (14,149,44), shaft (15,149,44), a belt [START (16,149,44), END (16,149,45)] facing south, a shaft (18,149,44): `Size: 4`, `Stress: 0.0f`, the far shaft 0 (`32`). A START facing north at (17,149,44), beside the belt's START along its axis: broke at its first tick with a connector and a shaft, `Size: 4`, `Stress: 0.0f`, 16 rpm, the far shaft 0, after 1 and 41 ticks (`33`); a diamond summoned on the belt is carried off its END (`34`). With Engineer's Goggles on the motor the overlay reads "Generator Stats: Kinetic Stress Capacity: 262,144su at current speed" (`35`); the size and stress were read with `/data get block` (`Network: {Size, Stress, Capacity}`), as `/create_debug` has no kinetics page. As `BeltBlockEntity.tick` (`:111-116`), `initBelt` (`:443-444`) and `hasShaftTowards` (`BeltBlock.java:119-124`, `hasPulley`, `BeltBlockEntity.java:326-330`). |
| Regression: a whole belt pushed by a piston keeps its items and runs (#641) | **Pass.** Pole (0,149,50), piston (1,149,50) facing east, a belt facing south at x 2 with 2 iron and 1 gold (`40`); motor (1,150,50) facing down: `state=extended`, the belt at x 3 with `Controller [3,149,50]`, `Length: 3`, `Index` 0–2, the iron and the gold at their positions, nothing dropped (`41`). Shaft (4,149,50) and motor (5,149,50) facing west: −16 rpm, `Size: 5`, the iron off its START northward to (3.5, 149, 48.71), the gold after it (`42`, `43`). |
| Regression: a lone START set down by a bearing drops connector and shaft (#642) | **Pass.** Motor (10,149,20) facing up, bearing (10,150,20), a belt facing south at (10,151,20..22) with 2 iron and 1 gold (`60`), `minecraft:light` at (8..9,151,20) and (11..12,151,20). The bearing assembled when the motor was set; 19 stepped ticks (`61`); an empty-hand click near the top edge of its north face set it down at 90°: START (10,151,20), MIDDLE (11,151,20), END (12,151,20). The START's cell is air with a connector, a shaft, the 2 iron and the gold, the shaft and the iron resting on the bearing; the refused MIDDLE and END dropped a connector each at (11,151,20) and (12,151,20), which fell to the ground (`62`–`64`). As `Contraption.java:1130-1139`, `initBelt` (`:443-444`) and `BeltBlock.getDrops` (`:143-150`). |
| Regression: a MIDDLE broken by hand leaves shafts at the ends | **Pass.** A 4-long belt (20..23,149,42) facing east with 2 iron (`50`); the MIDDLE (21,149,42) broken in survival in 25 ticks: a connector and the 2 iron, no shaft; (20,149,42) and (23,149,42) `create:shaft[axis=z]`, (21,149,42) and (22,149,42) air (`51`, `52`), as `onRemove` (`BeltBlock.java:473-509`). |

Differences from Create: none found in these checks.

Found on the way:
- Under `tick freeze` the screen does not stand still with the server: the client ticks its own copy of a moving
  belt's items (`logistics/client.rs`, the busy belts), so they go on and are ejected on the screen while the server's
  inventory keeps them (`07`, `08`: after 11 stepped ticks the server held the iron at 1.61 and the gold at 2.43, and
  nothing was drawn). Item B was therefore taken in a running game (`09`–`14`).
- A member's cached `Size` can lag behind its network: the belt of the B row read `Size: 3` on its START, 4 on its
  MIDDLE and 5 on its END once it had formed, where the belts on z 0 and z 5, whose motors were set with them, read 5 on
  all three. Create does the same by its code: `KineticNetwork.add` updates the member it adds (`:58-64`) and
  `updateNetwork` syncs the rest only when stress or capacity change (`:123-131`).
- `data get block` on the bearing read `Angle: 0.0f` right after the 19 stepped ticks, with the structure standing
  turned (`61`); its data after the click was current.
- The driven player picks summoned items up from about 3 blocks away.

Not run: a START joining a belt at its END and then rewritten, the fuzz seeds' own shape; a rewritten controller on a
sloped or vertical belt; a lone MIDDLE or END beside a network; a self-breaking segment on the far side of a shaft
network; Java Create.

## Movement checks (#645) in game on Dev `ba1f24e` (branch `fix/unmovable-destroy-speed`)

One run on 2026-11-30 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `df2a1748` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-a9b08a47d3a7`, the instance's selected build. The DEBUG lines of the difference below were read on a
second build of the same code (`set_state` logged in `glue/server.rs`, not committed,
`native-ba1f24e-7d09e7da97f0`); its log is `gv-debug-645-run3-debug.log` beside the screenshots. A new creative world
`move645` on a smooth stone platform at y 148. Pistons: `create:piston_extension_pole[facing=east]` (0,148,z),
`create:mechanical_piston[facing=east,axis_along_first=true,state=retracted]` (1,148,z) and a creative motor
`[facing=down]` above them, its setting pasted with a clipboard (`copied_values.Speed`): 16 extends the piston and −16
retracts it (`MechanicalPistonBlockEntity.java:123-134`). A bearing was asked to assemble by an empty-hand click near
the top edge of its north face: on this branch, which carries `main`'s bearing code, a speed change on the motor's value
box drops the bearing's flag (#644; `fix/bearing-stop-disassemble` fixes it). With Engineer's Goggles on and the
crosshair on the piston or bearing beside its value box, the overlay shows the last assembly exception. Compared with
Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots `b645-NN-…` are in
`/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 6. A piston pushing toward `minecraft:light`, `barrier`, `bedrock`, `obsidian` | **Pass, refused.** Each in turn at (3,148,0) with a stone at (2,148,0), the motor set to extend: the piston `state=retracted`, the stone at x 2, the block at x 3, the piston's `LastException: {Args: ["3", "148", "0"], Block: …, Key: "unmovableBlock"}`, the overlay "This Contraption was unable to assemble: Unmovable Block (Light / Barrier / Bedrock / Obsidian) at [3,148,0]" (`01`–`04`; side views `05`, `06`). The same for `create:track` (`07`; `ITrackBlock`, `BlockMovementChecksImpl.java:212-213`), `create:schematic_table` (`08`; `SchematicTableBlock.java:45-46` returns `PushReaction.BLOCK`, `:216`) and a running mechanical bearing in front (`09`, `10`; `isRunning`, `:192-196`). Controls: dirt at x 3 is pushed with the stone to x 3 and 4 (`11`, `12`), as is glazed terracotta (`13`). |
| 7. A bearing structure with a light or a bedrock | **Pass, as Create.** Bedrock in front of the bearing (10,149,20): the click refuses, `LastException: {Args: ["10", "150", "20"], Block: "minecraft:bedrock", Key: "unmovableBlock"}`, the overlay under the "Update Bearing" hint (`14`; `Contraption.moveBlock`, `:326-327`). Light in front: nothing moves and there is no exception (`:324-325` passes over what needn't move, and `BearingContraption.assemble` returns on no blocks, `:46-47`). A stone in front with a light beside it: the stone is taken alone, the light stays (`15`); so with a bedrock beside it (`:407-411`: an unmovable neighbour is passed over when `forcedDirection` is null; by its code Create passes a glued one over too, that check coming before `faceHasGlue`, `:413-414`). A bedrock that an extended sticker glued to the stone points at refuses the assembly: `LastException: {Args: ["10", "152", "20"], Block: "minecraft:bedrock", Key: "unmovableBlock"}` (`16`; `:344-350` adds it to the frontier, `:326-327` refuses); with a light there the stone and the sticker are taken and the light stays. |
| 8. Tall grass in front of a piston | **Pass, not carried; it goes when the piston starts moving, not when the head lands (difference 1).** `minecraft:short_grass` at (2,148,5) (`17`); the motor placed, the piston extends and its head stands in the cell (`18`); after a retract the cell is air and no item entity is within 32 blocks. Frozen and stepped: the grass still there at the first stepped tick, air by the eleventh while the piston read `moving`, the head placed at the forty-second. |
| 9. A sticky piston against glazed terracotta and a gearbox | **Pass.** Three `create:sticky_mechanical_piston` at z 10, 12 and 14 extended; an orange glazed terracotta, `create:gearbox[axis=y]` and a stone set at (3,148,z) in front of the heads (`19`); the motors set to retract: all three retracted, the terracotta and the gearbox stayed at x 3, the stone came back to x 2 (`20`). As `PistonContraption.addToInitialFrontier` `:184-185` (`retracting && PUSH_ONLY`), `Contraption.moveBlock` `:420-423` and `GearboxBlock.java:32`. |
| 10. A bearing structure with a door, a bed, a bell and a ladder | **Pass.** A bearing (10,149,30) facing up on a motor; stones (10..12,150,30) glued; an oak door `facing=north,hinge=left` on the first, lower and upper half; a red bed on the second, its foot (11,151,30) `facing=north` glued to the stone and its head (11,151,29); a floor bell on the third; a ladder `facing=east` at (13,150,30) on the last stone (`21`). A click takes all 9 (the door's lower half, the bell and the ladder attached as `isBlockAttachedTowardsFallback` has them, `:256-257`, `:266-269`, `:313-319`; the bed by glue, `:271-276` giving it to its other half). 19 ticks, 91.2° (`22`); a click: all 9 back at 90° without a break or a drop: stones (10,150,28..30), the door (10,151,30) and (10,152,30) `facing=west,hinge=left`, the bed's foot (10,151,29) and head (9,151,29) `facing=west`, the bell (10,151,28) `attachment=floor,facing=west`, the ladder (10,150,27) `facing=north` (`23`), as `StructureTransform.apply` turns about Y (`:174-183`). After save/quit/reload the same 9 states, no item entity. |
| 11. Regression: stone, planks and a belt with items still move | **Pass.** Piston (1,148,40), stone (2,148,40), oak planks (3,148,40), a belt facing east at x 4–6 holding 1 iron ingot in its inventory with 2 items resting on it (`24`): extended, stone at 3, planks at 4, the belt at 5–7 with `Controller [5,148,40]`, `Length: 3`, the ingot kept, the 2 items on it (`25`). Bearing (20,149,40) on a motor, stone (20,150,40), planks (21,150,40), a 2-segment belt at (22..23,150,40) facing east holding a diamond with an emerald resting on it, glued: a click, 19 ticks (`26`), a click: stone (20,150,40), planks (20,150,39), the belt facing north with `Controller [20,150,38]`, `Length: 2`, the diamond kept, the emerald at (20.5,150.81,38.5) (`27`). |

Differences from Create:

1. **Tall grass in front of a piston goes when the piston starts moving.** Create's head moves through the grass (an
   empty collision shape that can be replaced is no obstacle, `ContraptionCollider.isCollidingWithWorld`,
   `ContraptionCollider.java:678-708`) and the grass is destroyed where the head is set down at full extension
   (`world.destroyBlock(targetPos, shouldDropBlocks)`, `Contraption.java:1148`, with a drop); a piston stopped short
   leaves it. The port writes the piston's `moving` state with `update_all()` (`set_property(pos, "state", "moving",
   update_all())` in `bearings.rs`: flags 3, `UPDATE_NEIGHBORS | UPDATE_CLIENTS`) where
   `PistonContraption.customBlockRemoval` writes `66 | 16` (`:220-228`: `UPDATE_MOVE_BY_PISTON | UPDATE_CLIENTS`
   `| UPDATE_KNOWN_SHAPE`, no neighbour updates). The neighbour update reaches the grass, and this engine removes a
   plant when a block beside it changes. DEBUG: at the paste
   `set_state [0, 148, 5] -> "minecraft:air" flags BlockUpdateFlags(114)` and
   `set_state [1, 148, 5] -> "create:mechanical_piston[…state=moving]" flags BlockUpdateFlags(3)`, no glue write
   at (2,148,5) until the head,
   `set_state [2, 148, 5] -> "create:mechanical_piston_head[facing=east,type=normal]" flags BlockUpdateFlags(67)`
   7.5 s later. With no Create block near, `/setblock` of a stone beside a short grass (at (4,148,5) or (6,148,5))
   or above it (5,149,5) left air at the grass's cell, as beside a poppy; a stone two cells away left it. The end is
   Create's (the cell is the head's, no grass carried; no item was seen, where short grass drops seeds an eighth of
   the time), but a piston stopped before the grass's cell would leave it in Create and not here.
2. **The message names the light's cell.** For the light in the piston's way Create's exception takes the pushed
   block's position with the light's name (`throw AssemblyException.unmovableBlock(pos, state)`,
   `Contraption.java:409`), so its overlay would read `[2,148,0]`; the port's reads `[3,148,0]`, as the PR lists. The
   barrier, the bedrock and the obsidian are refused from `addToInitialFrontier` with their own cell in both
   (`:179-183`).

Found on the way:
- `/setblock` of single belt segments one after another breaks each at its first tick, as the #646 section notes: the
  belts here were placed under `tick freeze`, then `tick step 5`.
- A clipboard pasting `Speed {Value: 0, Row: 1}` onto a creative motor left it `Gen: -1.0f`; not traced.
- A sticker set on the stone in front of a bearing stayed behind with the bedrock above it until it was glued to
  the stone; then the bearing refused the assembly for the bedrock (row 7).

Not run: ropes, pulley magnets, track stations, cart assemblers, the crushing-wheel controller and the water wheel's
cells as the block in the way; `c:relocation_not_supported`; a running clockwork bearing or rope pulley inside a
structure; a radial chassis and carpets; a piston head facing the frontier; the pistons' other movement modes; a
gantry, a cart or a schematic as the carrier; trains; survival.

## Bearing at speed 0 (#644) in game on Dev `ba1f24e` (branch `fix/bearing-stop-disassemble`)

One run on 2026-11-30 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `b1231b2c` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-5ac87447353e`, the instance's selected build. The DEBUG lines below were read on a second build of the
same code (`create_log!` in `tick_bearings`, `eprintln!` in the engine, not committed,
`native-ba1f24e-de427e4a6e8c`); its logs are `gv-debug-644-run4-debug.log` (glue) and
`gv-debug-644-run4-debug-engine.log` beside the screenshots. A new creative world `bear644` on a smooth stone platform
at y 148. Rig A: a creative motor (10,149,20) facing up, its setting pasted with a clipboard (`copied_values.Speed`) as
the earlier runs did; a mechanical bearing (10,150,20) facing up; above it a stone (10,151,20), oak planks (11,151,20)
and a chest (12,151,20) facing north with 3 diamonds and 2 iron ingots, glued (`/create_debug glue 10 151 20 12 151 20`).
16 rpm is 4.8° a tick. Under `tick freeze`, `tick step N` returns at once and the steps run over the next N ticks, and
a block or block entity read right after a command can be one tick old: both were read again after a wait. Compared
with Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots `b644-NN-…` are in
`/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| 1. The motor removed mid-turn (`ROTATE_PLACE`, the default) | **Pass.** Running: the structure turning at 16 rpm (`02`, `03`: 3.1 % of the view's pixels differ 1 s apart), `setblock 10 149 20 air`, and within the same second the structure stood back at its start orientation, 0°: stone (10,151,20), planks (11,151,20), chest (12,151,20) facing north, its 3 diamonds and 2 iron in it, no item entity, the bearing `Speeds: [0.0f, 0.0f]` with no contraption (`04`). Frozen and stepped: at 48.0° (game time 22989, `05`) the motor removed, no step: still assembled; one stepped tick (22990): stone (10,151,20), planks (10,151,19), chest (10,151,18) `facing=west`, 90°, the items kept, `Speeds: [0.0f, 0.0f]` (`06`). The structure built again and turned to 24.0° (`07`): one tick after the removal it stood at 0° (`08`). DEBUG, another bearing (10,153,20) on a motor (10,152,20) with a stone (10,154,20) and planks (10,155,20): `/setblock … air` at 46778, then in tick 46779 `apply_block_change [10, 152, 20] CreativeMotor -> #0`, `speed notification [10, 153, 20] previous 16 speed 0`, `bearing [10, 153, 20] check at game time 46779, previous Some(16.0), unsolved false` → `running true rpm 0 mode RotatePlace angle 9.6 -> Disassemble` → `set_state [10, 154, 20] -> "minecraft:stone"`, `[10, 155, 20] -> "minecraft:oak_planks"`. As `onSpeedChanged` (`MechanicalBearingBlockEntity.java:123-126`) and `tick` (`:235-248`). |
| 2. "Rotate and Place when Returned" (`ROTATE_PLACE_RETURNED`; the port's board reads "Only Place near Initial Angle"), turned away from the start, motor removed | **Pass.** Set on the bearing's value box: a right click held at the centre of its north face opens the board "Movement Mode" with three icons ("Always Place when Stopped", "Only Place near Initial Angle", "Only Place when Anchor Destroyed"); the crosshair moved onto the middle one (`09`) and the button released: `ScrollOption: 1` in the bearing's data, the box's icon changed (`10`). Motor placed at 25832, assembled at 25834, 48.0° at 25844 (`11`), motor removed: one tick later (25845) the cells air, `Contraption {Angle: 53.0f, Since: 25845, Rpm: 0.0f}`, `Speeds: [0.0f, 0.0f]`. Running on, three screenshots 1 s apart (`13`, `14`, `15`): the only differing pixels in the structure's 340×210 region are in its top 9 rows (clouds), none on the structure, and the angle is still 53.0 after 56 ticks. |
| 3. The motor's speed reversed on its value box mid-turn | **Pass.** Frozen at 29637 (168.2° by the turn); `Speed {Value: 16, Row: 0}` pasted on the motor; at the next tick (29638) `Angle: 173.0f, Since: 29638, Rpm: -16.0f`, `Speeds: [-16.0f, 0.0f]` (`20`), the angle rounded to a whole degree as `onSpeedChanged` (`:128-132`). Ten ticks later 125° (`21`), 20: 77° (`22`), 30: 29° (`23`): the structure turns back. |
| 4. Save/quit/reload while stopped assembled | **Pass.** After quit and relaunch: `Contraption {Angle: 53.0f, Since: 27602, Rpm: 0.0f}`, the saved turn `[53.0, 25845, 0, 0.0]`, `ScrollOption: 1`, the structure's storage holding the chest's 3 diamonds and 2 iron, its cells air, no movement 1 s apart (`16`, `17`). A motor `/setblock` again (16 rpm, the default) turned it on from where it stood: `Angle: 53.0f, Since: 28563, Rpm: 16.0f`, 12,411 pixels of the rig's region differ 1 s apart (`18`, `19`). |
| 5. A windmill bearing with sails; overstressed | **Pass.** A windmill bearing (20,149,30) facing up on `create:gearbox[axis=x]`, a sail frame above it and 8 `create:white_sail` `facing=up` around it. With the sails' default `facing=north` a click found only 3 sail blocks where 8 is the minimum (`LastException: {Args: ["3", "8"], Key: "not_enough_sails"}`), as `isNotSupportiveFallback`'s sail rule has them push nothing along their facing (`:361-363`). An empty-hand click near the top edge of its north face assembled it: `Gen: 1.0f`, `Speeds: [1.0f, 0.0f]`, `Network: {Capacity: 512.0f}`, through a staircase of four large-to-small cogwheel pairs at 2, −4, 8 and −16 rpm. Turning (`24`, `25`: 110 ticks, 33°, 17,567 of the 42,000 pixels of the wheel's region differ). Five `create:mechanical_press[facing=south]` in a row at 16 rpm: `Stress: 640.0f` over `Capacity: 512.0f`, `Over: 1b`, `Speeds: [0.0f, 0.0f]` down the chain, the bearing's turn `Angle: 284.0f, Since: 41229, Rpm: 0.0f`, still assembled; 111 ticks between `26` and `27`, 0 of its 42,000 pixels differ. Four presses removed: `Over: 0b`, `Angle: 284.0f, Since: 42743, Rpm: 1.0f`, turning again (`28`, `29`: 112 ticks, 17,490 differ). As `WindmillBearingBlockEntity.onSpeedChanged` (`:40-44`, the flag kept) and `getAngularSpeed` (`:142-151`, 0 while `getSpeed()` is 0). |

Differences from Create:

1. **The angle is taken a tick later.** Create rounds and holds the angle in `onSpeedChanged`, at the change (`angle =
   Math.round(angle); applyRotation()`, `:128-132`), and sets the structure down from it (`StructureTransform`:
   `Math.round(yRotation / 90) * 90`, `:70-85`). The port takes the angle at the bearing's next tick, one tick's turn
   further: removed at 48.0°, the stopped bearing reads 53.0° (`53 = round(48 + 4.8)`), and a structure removed
   between 40.2° and 44.5° would come back at 90° where Create's comes back at 0°. Both runs above were clear of that.

Found on the way:
- A motor `/setblock` where a bearing's structure stands ready turns at its default 16 rpm (`DEFAULT_SPEED`,
  `CreativeMotorBlockEntity.java:33`, `:60`) and the bearing takes the structure two ticks later: DEBUG,
  `/setblock` at 46775, in tick 46776 `apply_block_change [10, 152, 20] #0 -> CreativeMotor` and
  `speed notification [10, 153, 20] previous 0 speed 16`, in tick 46777 `bearing [10, 153, 20] check … previous
  Some(0.0)` → `Assemble`. On `main`'s bearing code, which the #650 branch carries, that first flag is dropped with
  #644: there the structure waited for a click on the bearing.
- A clipboard pasted under `tick freeze` clicked with an empty hand (the hotbar had not synced) and broke the motor:
  paste while the game runs.
- One launch of the DEBUG build left the world about 40 s after it loaded, with no crash report and no panic in the
  log; the next launch ran on.

Not run: `ROTATE_NEVER_PLACE`, a `ROTATE_PLACE_RETURNED` bearing stopped near its start angle, a stalled structure,
a sequenced gearshift's turn angle, a clockwork bearing, an item frame on the structure, survival.

## Belt set-down and drops (#646) in game on Dev `ba1f24e` (branch `fix/belt-init-on-landing`)

One run on 2026-11-30 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the
control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `7cbc8ae5` plus the one uncommitted tag
file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as
`native-ba1f24e-c56c025c29dd`, the instance's selected build. The two differences below were read on a second build of
the same code with DEBUG lines (`create_log!` and `eprintln!`, not committed), `native-ba1f24e-09601c5391b1`; its logs
are `gv-debug-646-run1.log` (glue) and `gv-debug-646-run1-engine.log` beside the screenshots. A new creative world
`belt646` on a smooth stone platform at y 148: two piston rigs at z 0–2 and z 5–7 (pole (0,149,z), piston (1,149,z)
facing east, the belt at x 2, a 16 rpm motor above the piston), a bearing at (10,149,20) with its motor below at
(10,148,20), and set-down and break tests at x 20–24, z 30–47. Belts were placed with `/setblock` under `tick freeze`,
then `tick step`; the bearing was clicked with an empty hand, `tick step 19` (86–91° at 16 rpm), clicked again, so it
landed at exactly 90°. Compared with Create 6.0.11 (`b62e837`) by its code: Java Create was not run. Screenshots
`b646-NN-…` are in `/mnt/lanes/game-val/game/`.

| Area | Result |
|---|---|
| A whole 3-segment belt pushed one block by a piston (#641) | **Pass.** Pole (0,149,0), piston (1,149,0) facing east, a belt facing south at x 2 with 2 iron and 1 gold (`01`, `02`), then the motor above the piston: pushed with its items (`03`) to x 3, where the segments read `Controller [3,149,0]`, `Length: 3`, `Index` 0–2 and the controller's `Inventory` the 2 iron and the gold; nothing dropped and the items are drawn (`05`, `06`). A shaft (4,149,0) and a motor (5,149,0) facing west turned it at −16 rpm and it carried all three off at its START (`09`, `10`, `11`). Create's `removeBlocksFromWorld` and `wasMoved` lead to the same `initBelt` over the landed cells (`Contraption.java:1053-1061`, `BeltBlockEntity.java:233-239`, `BeltBlock.java:441-468`). |
| The same after save/quit/reload | **Pass.** A second belt pushed the same way at z 5–7 kept its items too (`07`, `08`); after quit and relaunch both belts read as before (`17`), and a shaft and a motor like the first one carried the second belt's items off (`19`, `20`). |
| The same belt turned exactly 90° by a bearing | **Pass.** The belt facing south with its START on the bearing, 2 iron and 1 gold (`12`). Assembled by a click, 19 ticks (`13`), landed by a click: START (10,150,20), MIDDLE (11,150,20), END (12,150,20), all facing east, `Controller [10,150,20]`, `Length: 3`, the 3 items (`14`, `15`, `16`); DEBUG `init_belt [10, 150, 20] forms controller [10, 150, 20] chain [[10, 150, 20], [11, 150, 20], [12, 150, 20]] items 3`. After the reload (`18`) a shaft (10,150,19) and a motor (10,150,18) facing south turned it at 16 rpm and it carried the items west off its START to (8.4, 149, 20.5), the new way (`21`, `23`). |
| A lone START, MIDDLE and END carried and set down | **Pass, by bearing.** A piston no longer takes a lone segment (second difference below), so each landed from the bearing rig with `minecraft:light` in the cells the other two would land in. START alone with its inventory (`32`, `33`): its cell reads air, a connector and a shaft lie at (10.5, 150.9, 20.5) and its 2 iron and gold beside them. MIDDLE alone (`35`, `36`): a connector, no shaft. END alone (`37`, `38`): a connector and a shaft. Each refused segment dropped a connector. As `BeltBlock.getDrops` (`:143-150`), `initBelt`'s `destroyBlock(currentPos, true)` (`:443-444`), `BeltBlockEntity.destroy` (`:194-198`) and `addBlocksToWorld`'s `Block.dropResources(state, world, targetPos, null)` (`Contraption.java:1130-1140`). |
| A lone START landing in front of a standing belt; a lone MIDDLE landing behind one (#641) | **Set down with `/setblock`**: a piston cannot take a lone segment (second difference below), and from a bearing the segments behind the landed START land on the standing belt's cells and replace them. A START at (20,149,45) in front of a belt [START (20,149,46), END (20,149,47)] holding 2 diamonds: one belt of 3, `Controller [20,149,45]`, `Length: 3`, no drops; the diamonds stay in the old controller's inventory and are not carried, as the old controller's `inventory` stays on its block entity in Create (`30`). A MIDDLE at (24,149,45) behind a belt [START (24,149,46), END (24,149,47)] holding 2 emeralds: it broke and dropped a connector, the standing START became `create:shaft[axis=x]` and its emeralds dropped, but its END was destroyed with a shaft item instead of staying a shaft block (`31`; first difference below). Create: `initBelt`'s backward walk (`:424-431`) and `onRemove` (`:483-508`). |
| `/setblock` a single segment; break a START/END | **Pass for the segment itself; its neighbours differ (first difference below).** A lone START, MIDDLE and END set with `/setblock` each broke at their first tick: connector + shaft, connector, connector + shaft (`24`, `25`). `setblock air destroy` on the START of a 3-long belt: connector, shaft and its diamond (`27`); on an END: connector, shaft and the controller's emerald. In survival, a left-click break of a START: connector, shaft and the redstone on the belt (`28`, `29`). |
| A refused landing write (#637) | **Pass.** Light at (12,150,20); the belt turned 90° east (`39`): START and MIDDLE landed, the END's write was refused and it dropped a connector, and a 2-long belt formed with `Length: 2` and the 3 items (`40`, `41`), the gold at its carried position 2.5 drawn past the end until the belt moves, as `BeltInventory.java:141-146` leaves it. Powered at 16 rpm it carried the 3 items off its START (`42`, `43`). The standing belts with 2 diamonds at (8,150,19)–(8,150,18) and with 2 emeralds at (13,150,20)–(14,150,20) kept their controllers and items. |

Differences from Create, both outside the set-down paths this PR ports:

1. **`onRemove`'s cascade does not leave shaft blocks.** After a belt segment is removed by hand or by a command, the
   pulley segments next to it end as air with a drop each (a connector and a shaft, or the shaft of the block the
   cascade had just placed) where Create leaves a shaft block; a MIDDLE next to it becomes air without a drop, as in
   Create. `setblock air` on the START of [START, MIDDLE, END]
   gave air in all three cells with a connector and a shaft at the END; `air destroy` on the MIDDLE gave three empty
   cells and two shaft items; the survival break of a START gave air at the END with a shaft item. In Create
   `BeltBlock.onRemove` runs inside the `setBlock` that removed the segment, before any block entity ticks and with
   no drops: `world.removeBlockEntity(currentPos)` and `world.setBlock(currentPos, ProperWaterloggedBlock.withWater(world,
   hasPulley ? shaftState : Blocks.AIR.defaultBlockState(), currentPos), Block.UPDATE_ALL)` (`BeltBlock.java:502-506`).
   DEBUG, the plain `setblock air` on the START: `block_changed [20, 149, 41]: belt? old true new false` →
   `belt_removed [20, 149, 41] … belt_breaks [[21, 149, 41]]`; next tick `break_cascade takes [[21, 149, 41]]` →
   `replace_belt (onRemove cascade) [21, 149, 41] shaft_axis None`, and in the walk of that tick
   `init_belt [21, 149, 41] -> Some([21, 149, 41]) (backward walk left the belt)` and
   `init_belt [22, 149, 41] -> Some([22, 149, 41])` → `DestroyBelt turn at [22, 149, 41]` →
   `block_drops belt at [22, 149, 41] … pulley_drop true`; the `block_changed [21, 149, 41]` of the cascade's own
   write comes after the walk. `belt_removed` has taken every member of the chain out of `belt_of`, the cascade's
   replacement is in the world but not yet in the engine's `states`, and `init_belt` destroys the still-standing
   neighbours as lone segments. For the MIDDLE: `replace_belt (onRemove cascade) [24, 149, 46] shaft_axis Some(X)` and
   `[24, 149, 47] shaft_axis Some(X)`, then `init_belt [24, 149, 47] -> Some([24, 149, 47]) (backward walk left the
   belt)` → `DestroyBelt turn at [24, 149, 47]`: the END's fresh shaft block is destroyed and drops a shaft.
2. **A piston assembles after the block-entity walk.** Lone segments `/setblock` in front of pistons whose motors
   were placed two ticks earlier were destroyed at their cells with their drops (`24`) before the pistons took them:
   the port runs `assemble_piston` in `level_tick_post`, after the walk of the tick (logged after `block-entity walk
   starts`), so the segment's first `init_belt` comes first. In Create `assemble()` runs inside the piston's own
   `tick()`, in `blockEntityTickers` order (`LinearActuatorBlockEntity.java:69-70`, `:95-99`), before a segment
   registered after it ticks. A formed belt in front of the piston is taken as before (first row).

Found on the way, not among these fixes:
- #644 again: a running bearing whose motor is removed stays assembled at `Speeds: [0.0f, 0.0f]` (`44`); an
  empty-hand click still sets it down, at whatever angle it has reached. The click needs an empty hand
  (`MechanicalBearingBlock.java:29`), and the driven player picks up drops in creative too, which cost a few clicks.
- A creative motor has its shaft only on the face it faces (`CreativeMotorBlock.java:43-45`), as in Create: one set
  facing away from the shaft turned nothing, and one turned in place with `/setblock` kept its old speed until it was
  placed again.
- The belt draws as a frame nearly a block tall with the items on top of it (`14`, `16`), as on `287bc105`; not
  looked into. An item ejected onto a new belt rested on it until the bearing took it, as `287bc105` saw.
- Pistons that extended into cells where the dropped connectors and shafts lay took 60 to 100 ticks, where an empty
  one took about 30; not traced.

Not run: a gantry or a cart as the carrier, a schematic set-down, a piston retracting with a belt, a sticky piston,
cased belts, funnels or tunnels on a carried belt, a vertical belt, the slicer on a landed belt, the bearing's other
rotation modes, the 2-long lead belt over a reload, multiplayer.

### Re-check after the cascade fix (`8ec3ed3f`)

2026-11-30, the same game build and launcher. The mod is `git archive` of `create/` at `8ec3ed3f` plus the tag file,
built as `native-ba1f24e-6a7ea145938e`. A new creative world `belt646b` on a smooth stone platform at y 148
(x −8..40, z −8..60): the piston rig of the first row at z 0–2, and break tests on belts facing east at x 20–23, z 30–42.
Belts were placed under `tick freeze`, then `tick step 5`; items were summoned onto them. The drops were read within
seconds of each break, since item entities despawn after five minutes. Screenshots `b646b-NN-…` are in
`/mnt/lanes/game-val/game/`.

| Check | Result |
|---|---|
| A lone MIDDLE `/setblock` behind a standing 2-long belt (`01`, `02`, `02b`, `02c`) | **Pass, as Create.** START (20,149,30), END (21,149,30), facing east, 2 diamonds; the MIDDLE at (19,149,30). It broke and dropped a connector; the START and the END became `create:shaft[axis=z]` blocks (the rotation axis of an east belt, `:127-133`, `:503-504`), the diamonds were ejected, and no shaft item dropped. The first difference above is gone. |
| The START of a 3-long belt broken by hand in survival (`03`, `04`) | **Pass.** Cells (20..22,149,34), 1 redstone; the break took 24 ticks. Connector, shaft and the redstone on the ground; the MIDDLE air; the END (22,149,34) a shaft block; nothing else dropped and nothing was picked up. |
| The same START with `/setblock … air destroy` (`05`, `06`) | **Pass.** Cells (20..22,149,38), 1 emerald: connector, shaft and the emerald; the MIDDLE air; the END a shaft block. |
| A MIDDLE of a 4-long belt broken by hand in survival (`07`, `08`) | **Pass, as Create.** Cells (20..23,149,42), 2 iron. Breaking (21,149,42) dropped a connector and the 2 iron, no shaft (`hasPulley` is false for a MIDDLE, `BeltBlockEntity.java:326-330`); the START and the END are shaft blocks and both MIDDLEs air, as `onRemove` runs on from each segment it clears (`:484-508`). |
| Regression: a whole 3-segment belt pushed one block by a piston (`09`–`12`) | **Pass.** As the first row above, at z 0–2: at 50 ticks the piston is `extended` and the belt reads `Controller [3,149,0]`, `Length: 3`, 2 iron and 1 gold, nothing dropped (`10`). A shaft (4,149,0) and a motor (5,149,0) facing west turned it at −16 rpm (`11`, `11b`, `11c`) and it carried all three off its START (`12`, `12b`). |
| Regression: a lone START set down by a bearing (`13`, `14`, `14b`, `16`, `16b`) | **Pass.** Motor (10,148,20), bearing (10,149,20), the belt facing south above it with 2 iron and 1 gold, `minecraft:light` at (11,150,20) and (12,150,20). The bearing assembled when the motor was placed; 19 ticks later an empty-hand click set it down at 90°. The START's cell (10,150,20) reads air; a connector, a shaft, the 2 iron and the gold dropped at its cell, the shaft and the iron resting on the bearing (`16`), and the refused MIDDLE and END dropped a connector each at (11,150,20) and (12,150,20) (`Contraption.java:1137-1139`). `15` and `15b` show it on the DEBUG build named below. |

Found on the way:
- A right click at the centre of a bearing's side face does not reach `useItemOn` (`MechanicalBearingBlock.java:24-42`):
  the "Movement Mode" tip shows there (`16b`), and Create takes a click on a value box before the block
  (`ValueSettingsInputHandler.onBlockActivated`, `testHit`, `:76-80`). A click near the top edge of the face does.
  DEBUG lines in `MechanicalBearingPart::use_item_on` (build `native-ba1f24e-972585e782ad`, not committed;
  `gv-debug-646b-bearing-click.log` beside the screenshots) showed no call for the face's centre, for
  `mouse right click`, `interact` and `use` alike, and `disassembled, quarter 90` for (10.5, 149.9, 20.0).
- #644 again: with its motor removed, the turning bearing stayed assembled at `Speeds: [0.0f, 0.0f]`.

## #571 in game on Dev `ba1f24e` (branch `cleanup/two-port-model`, main `e0d06a7b`)

One run on 2026-11-28 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7. The mod is `create/` of this branch's #571 commit (only a glue test and a doc changed after the run) plus the one uncommitted tag file of #359
(`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as `native-ba1f24e-be782473a614`, the
instance's selected build. The change is structural (one kinetic part per position, as Create; `SourcePort` no longer
written), so this checks that existing worlds still turn. The world is a copy of the instance's `gameval` world, last
saved on 2026-11-27 by a build from before this change. Details and screenshots are not kept in the repository.

| Area | Result |
|---|---|
| Machines in a world saved by main (#571) | **Turn after load.** A 4 rpm motor, a shaft, a clutch and a shaft at (0..3, 121, 12) each read `Speeds: [4.0f, 0.0f]`, the chain's `Source` naming the block before each. The sequenced gearshift at (2, 121, 8) turns at 4, idle after its `END`, and the clutch past its output face stands still. The 32 rpm motors at (5, 120, 22) and (14, 122, 10) carry a stress of 128 on their networks. The cogwheels move between two screenshots 0.7 s apart. Each `KineticState` is written again as `{0: {...}}` with no `SourcePort`. |
| Reloading the world this build saved | **Turns.** After save and quit, a second load reads the same speeds and sources. |

The fuzzer ran from this checkout on one dedicated server (7 GB available): `check cases/*.json` 262 matched, 0 differed;
`fuzz-lane 0 327680 173 256` 1280 matched; `fuzz-lane 0 65536 2 256` 256 matched; `fuzz 0 4000` 4000 matched, 0 differed,
0 java-unstable, 0 driver-unsupported.

## #558 in game on Dev `ba1f24e` (branch `fix/motor-paste`, main `21a6e5fb`)

One run on 2026-11-28 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7. The mod is `create/` at `207bd9cc` plus the one uncommitted tag file of #359
(`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as `native-ba1f24e-8defdb7d7a9f`, the
instance's selected build. The port's behaviour is unchanged: the branch adds an engine test. A creative world on a smooth
stone platform at y 199: four motors set to 32 rpm on the value board to copy from, six to paste onto, one network each.
Compared with Create 6.0.11 (`b62e837`) by its code and data, and by running it in create-fuzz (below). Details and
screenshots are not kept in the repository.

| Area | Result |
|---|---|
| A clipboard's speed pasted on a motor facing up, down, north or east (#558) | **As in Create.** A right click with a clipboard on a motor set to 32 rpm copies `Speed: {Value: 32, Row: 1}` whichever way that motor faces. Pasting it with a left click sets `ScrollValue: 32` on a motor facing up, down, north, east, west or south ("Applied settings to Creative Motor"); the speed it turns at (`Gen`, `Speeds`, `Theory`, the saved `Speed`) is +32 facing up, south or east and −32 facing down, north or west. The report's own paste, `Row: 1, Value: 1` on the north face of a downward-facing motor, reads `ScrollValue: 1, Gen: -1.0f`, and `Gen: 1.0f` on an east-facing one. `Row: 0` pastes give −1 and −32 the same way, column 0 gives 1 rpm, and a freshly placed motor reads `Gen: -16.0f` facing down and `16.0f` facing east. The value box shows 32 without a sign, and the board opens on 32 clockwise on the down-facing motor as on the east-facing one. Create does the same: a paste hands the row and value to `KineticScrollValueBehaviour.setValueSettings`, which sets `row == 0 ? -value : value` without looking at the block (`ValueSettingsBehaviour.java:66-76`, `KineticScrollValueBehaviour.java:34-40`), and `CreativeMotorBlockEntity.getGeneratedSpeed` negates it for a facing against its axis (`CreativeMotorBlockEntity.java:73-78`, `KineticBlockEntity.java:506-508`). Run in create-fuzz on one server from this checkout (a one-off case, not kept: its `speed_setting` is that `setValueSettings` on six motors, and the engine matched), Create saves `ScrollValue: 1` on all six with `Speed: -1.0f` on the down, north and west ones and `1.0f` on the others. |

The fuzzer has no clipboard events, so the engine test stands for the rule and the fuzzer is a regression only, on one
dedicated server from this checkout (9 GB available): `check cases/*.json` 250 matched, 0 differed; `fuzz 0 4000` 4000
matched, 0 differed, 0 java-unstable, 0 driver-unsupported, as on main.

Not run: pasting onto a rotation speed controller, which shares the motor's behaviour and clipboard key.

## #355 in game on Dev `ba1f24e` (branch `fix/multiblock-cracks`, main `1e73b019`)

One run on 2026-11-28 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7. The mod is `create/` at `7e2b85b0` plus the one uncommitted tag file of #359
(`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as `native-ba1f24e-2481d5650192`, the
instance's selected build. The runs that read each crack were made with two earlier builds of the same code with
DEBUG lines (`create_log!`, not committed) that log every crack `client_break_progress` is told and every
`set_client_break_progress`: `native-ba1f24e-0e330ae1baf3`, and for one row `native-ba1f24e-77c9e9f840f3`, whose
parts go by the breaker's own id. A creative world on a smooth stone platform at y 149, the player in survival to
dig. Compared with Create 6.0.11 (`b62e837`) by its code and data: Java Create was not run. Details and screenshots
are not kept in the repository.

| Area | Result |
|---|---|
| The hook | In single player `client_break_progress` is told twice a frame for the local player's dig (its stage every tick, -1 when it stops or the block breaks) and once for a machine's stage (a drill's clear comes as 255), on the main thread. The hook lends a host to read only, so the parts' cracks are set just after it, in `render_frame_pre`: they show in the frame the broken block's own crack does. None of the 1148 `set_client_break_progress` calls the first DEBUG build logged returned false. |
| A track curve (#355) | **Passes.** Laid with the track item from (10, 150, 10) east to (19, 150, 19) north, the curve joins (11, 150, 10) and (19, 150, 18), 11.3 blocks apart, and each end's block entity data names the other (`Connected`). Dug in survival at (19, 150, 18): every stage is set on the far end too (`set_client_break_progress` true), and the break's -1 takes it away. Then a drill on a 1 rpm motor facing down over the same end: stages 1 to 9 four seconds apart, then the clear. While it cracks, the far end under the crosshair and in a view of the whole curve shows the same crack pattern as the end under the drill; after the break both are clean. Seen again in the committed build. |
| A belt chain (#355) | **The cracks are set, none is drawn.** 20 belts from (2, 151, 0) to (21, 151, 0), the first broken by a drill on a 1 rpm motor: each stage is set on the other 19 and the clear (255) on all of them again, `set_client_break_progress` true every time, for the belt 19 blocks away too. No belt shows a crack, not the broken one by the game's own path: a close-up of the far end is the same before and while (1 of 243200 pixels differ). On this build a crack is drawn from the models of a block whose render shape is `Model` (a track, Create's andesite casing) and on the game's own block entities (a vanilla chest), and on nothing a mod draws: a Create shaft does not under the player's own dig, nor a belt under a drill's, nor the large water wheel under the crack set on it. So `set_client_break_progress` has no radius cap; a belt's crack stays unseen for the reason in `API_GAPS.md`. |
| A large water wheel's frame cell (#355) | **The crack is set on the wheel, none is drawn.** A large wheel at (30, 152, 4) on the z axis, placed with its item; its frame cell above it, (30, 153, 4) facing down, dug in survival: stages 0 to 9 in 2.8 s, each set on the wheel (true), and the break's -1 takes it away. A dig let go at stage 7 clears it too. No crack is drawn on the wheel (83 to 123 of 540000 pixels differ from the frame before: the arm), for the reason in the row above. |
| A part's own breaker id | With the breaker's own id on the part, the crack leaves the end under the drill for the far end of the curve: the game keeps one crack per breaker id, so each part shows under an id of its own. |
| A fluid tank, an item vault | No part is named for them, as Create's mixin leaves them: nothing is set. |

The fuzzer cannot see a crack, so it is a regression only, on one dedicated server from this checkout (9 GB
available): `check cases/*.json` 250 matched, 0 differed; `fuzz 0 4000` 4000 matched, 0 differed, 0 java-unstable,
0 driver-unsupported, as on main.

Not run: another player's crack on a remote server (a machine's cracks reached the hook by the server's packet), a
belt with a casing, a track junction, contraptions, sound; a belt or a wheel cannot be seen cracked on this build.
Found on the way, not among these fixes: later in the session the control socket's `tp` was undone by the server
within a second, while `tp @s` run as a command held; a clipboard pasted on a downward-facing creative motor's north
face set −1 rpm where it sets +1 on an east-facing one (not traced).

## #538 and #540 in game on Dev `ba1f24e` (branch `fix/basin-entity-hand`, main `d0ffeba2`)

One run on 2026-11-27 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7. The mod is a copy of `create/` at `ab765baf` (after the run, #540's commit only had the
private constants of its message renamed) plus the one uncommitted tag file of #359
(`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as `native-ba1f24e-26ba47cc3317`, in a fresh
creative world on a smooth stone platform at y 149. Compared with Create 6.0.11 (`b62e837`) Java. Details and screenshots
are not kept in the repository.

| Area | Result |
|---|---|
| An item entity past its stack limit on a basin (#538) | **Passes.** A `/summon`ed entity of 64 snowballs (limit 16) falls into a basin under a press on a 16 rpm motor: 2 s later the basin's input holds 16 and three item entities of 16 each lie where it landed. As the press compacts, they top the input up; 72 s after the summon no item entity is left and the basin holds 7 snow blocks and 1 ice, the press idle (64 snowballs are 16 snow blocks, 9 of which are one ice). An entity of 16 is consumed at once. Before the fix, on a build with DEBUG lines (not committed): the basin took 16 and handed 48 back, the next landing read 64 again, and the game's log said why, `mod create hook item_after_vertical_collision output stack refused: CountExceeded { maximum: 16 }`, the item keeping all it had. A depot takes 16 of 64 and three entities of 16 lie on it. The basin draws as its block template on this build, so its contents were read with `/data get`, not seen. |
| A deployer's hand with its motor removed mid-stroke (#540) | **Passes.** An empty-handed deployer facing down on a 16 rpm motor, the motor taken off at `EXPANDING` timer 680: the server reads 680 after 11 s and after 22 s, and two screenshots 11 s apart have the same 7124 pixels of pole and hand in the same place, where the stroke's frame before differs in 9290 and the frame 0.2 s after the motor's return in 6986 (the hand 31 px further out, the server at timer 456). It goes on to the bottom, back up, and strokes on. Its place follows `getHandOffset`: frozen at timers 872, 360 and 200 and at the stroke's end, the hand's tip is 427, 490, 506 and 519 px down the frame, 91 px for 0.872 of a stroke of reach 1.25 (1.09 blocks, beside the deployer's face at 80 px a block). |

Not run: a punching deployer or one holding an item (its hand is 3/16 or 4/16 long), a fist bump, a deployer on a contraption, an over-limit item on a saw, a millstone, a drain, a funnel, sand paper or a press in the world, multiplayer.

## Deployers (#529) in game on Dev `ba1f24e` (main `7669a8e6`)

One run on 2026-11-27 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `7669a8e6` plus the uncommitted
`data/c/tags/block/barrels.json` (#359), built by `sunrise-launcher native-build` as `native-ba1f24e-0877052fa42e`, in a
fresh creative world. Deployers were placed with `/setblock` and by the player; items were handed over by clicking the
deployer's front, the mode changed with the wrench, and the state read with `/data get` (`DeployerState`'s `Values`:
state, timer, reach, count, mode, locked, damage). One later build added temporary DEBUG lines (`eprintln!`, not
committed) to trace the last row. Details and screenshots are not kept in the repository.

| Area | Result |
|---|---|
| Punch with an iron pickaxe (#404) | Facing north on a 16 rpm motor, stone two ahead: within a few strokes it breaks it, the cobblestone goes to the fake player's inventory and then the overflow (`DeployerBlockEntity.tick`, `:200-219`), the pickaxe takes 1 damage, and no item entity is in the world. While the overflow holds it the deployer idles at a timer of 320 (`getTimerSpeed() * 10`, `:195-197`). A hopper below pulls the cobblestone and then the pickaxe: with no filter the hand can be extracted (`DeployerItemHandler.extractItem`, `:101-103`). |
| Punch with an empty hand | Strokes keep coming; the stone never breaks and nothing drops, as in Create (`DeployerHandler.java:257`, `if (stack.isEmpty()) return` before any progress). |
| Using deployer placing blocks | Holding 16 cobblestone, it places one two ahead and then stops while that block stays (`shouldActivate`, `DeployerHandler.java:120-124`). |
| Over a depot (#402) | With an empty hand it strokes over the empty depot. Holding andesite alloy, three stripped oak logs put on the depot by hand become three andesite casings, one alloy and one log per stroke (`item_application/andesite_casing_from_log`), the results in the depot's output (`BeltDeployerCallbacks.whenItemHeld` starts the stroke and `activate` applies the recipe to one of the stack at the start of `RETRACTING`, `convertToAndLeaveHeld`, `:65-131`). |
| Over a belt | Holding alloy, it waits over the empty belt (`shouldActivate` false: held item, facing down, a belt below). Two logs stop under it and are held, it strokes twice, and each casing rides on while the rest of the stack stays held until the last; 8 alloys become 6 (`whenItemHeld`, `activate`). |
| Locked by redstone | With a block of redstone placed beside it, `Values` reads locked: four logs and four alloys stay as they are; when the block is broken it resumes and makes casings (`redstoneUpdate`; on a depot or belt `BeltDeployerCallbacks.onItemReceived` and `whenItemHeld` return `PASS` while locked, `:50-51`, `:89-90`). |
| Reach (#403) | Hands caught at the start of `RETRACTING`: over farmland and over a depot the hand stops at their tops, two above the floor it reaches much further, and with stone two ahead it touches the stone's face. With stone directly in front and air two ahead, the hand goes through that stone, as Create's ray from 1.5 blocks ahead gives (`start()`, `:258-272`). `Reach` is synced, not saved, so `/data get` always reads 0 there; the exact values (0.5625, 0.6875, 0.501) cannot be read in game. |
| Placement two above (#408) | The deployer item, clicked sneaking on top of a depot or a basin (without sneaking the depot takes the stack, as `SharedDepotBlockMethods.onUse` does) and without sneaking on top of a belt, goes two above facing down (`AssemblyOperatorBlockItem.place`, `getFacingForPlacement`). |
| Placement helper (#408) | The deployer item clicked on a deployer places a second one beside it on the free side nearest the hit, with the same facing and axis: on the underside of a downward one, north of it; on the front of a horizontal one holding cobblestone, above it, and the cobblestone stays in the first deployer's hand (`DeployerBlock.useItemOn`, `:104-108`, `PlacementHelper`). A click on the middle of a side took its filter slot instead and set the filter to the held deployer stack, count 6 kept, as `FilteringBehaviour.onShortInteract` does (`toApply` is a copy of the hand, `setCount(1)` only for filter items, `:294-317`). |
| Owner (#407) | Every player-placed deployer reads `Owner` equal to the player's `UUID`; one placed with `/setblock` has none (`setPlacedBy`, `:86-90`). After two reloads they still read it (`Owner`, `:406-407`). A sneak-placed one over a new depot, given a motor and alloy from a hopper, turns a log into a casing. The fake player's UUID itself is not visible in game. |
| Broken holding a stack (#405) | Holding 16 sticks after its strokes, broken by the player: the sticks lie in front, at about the fake player's place (`discardPlayer`, `:466-474`, eyes at its feet, `DeployerFakePlayer.java:73-74`). The throw is the known API gap. In an earlier try, with cobblestone the deployer had placed where its fake player stood, the 15 cobblestone ended up at z 341.1, south of where the deployer had stood; that position was not traced. `/setblock air` drops nothing, but on this game build that is also true of a vanilla chest; `/setblock ... destroy` drops. |
| Hopper into the hand (#406) | A hopper above an unfiltered, unpowered deployer moves 10 sticks into its hand (the hand draws them); above one whose filter is the deployer item they stay in the hopper (`insertItem`, `isItemValid`). |
| Saved mid-stroke | At 1 rpm, quit with a log on the depot and the deployer `EXPANDING` at timer 776: after reload it reads `EXPANDING` at 728, runs on, and the log becomes a casing (alloy 4 to 3) (`write`/`read`: `State`, `Timer`, `:375-377`, `:403-404`). The DEBUG run showed a reloaded stroke sent to the client with `at` 0, `Reach` not being saved (#403). At 16 rpm the reloaded stroke had already ended by the time it could be read, also with the casing made. |
| Motor removed mid-stroke | **Differs.** In Create the hand stays where it was (`getHandOffset`, `:531-551`: at speed 0 the client's `tick` returns before `timer` moves, and the offset is clamped to `0..1` of the reach and to 21/16). In the port the hand keeps moving: removed at `EXPANDING` timer 296, the server keeps `EXPANDING` 232 while the hand passes into the floor within a second and is gone by 15 s. DEBUG lines showed the server's last `create:deployer` message was the stroke's start (`at` 0, `per_tick` 0.04), with nothing more after the stop (`deployer_turn`: `Deployer::turn` reports no change at 0 rpm, so `send_deployer_changes` has nothing to send), and the client's `draw_deployer` drawing `at + per_tick * elapsed` unclamped: 1.0, 2.6, 3.4 blocks. |

Not observable in game: the exact reach values, the fake player's UUID and name, and the turn order within a tick. Not run:
deployers facing up, east, south or west, a fist bump, filters set by other means than the slot click above,
contraptions, multiplayer, sound.

## #458 in game on Dev `ba1f24e` (branch `fix/operator-reload`, main `54e58817`)

One run on 2026-11-27 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, driven by the control socket), with launcher 1.3.7. The mod is `git archive` of `create/` at `ce7bd129` plus the one uncommitted tag file of #359 (`data/c/tags/block/barrels.json`), built by `sunrise-launcher native-build` as `native-ba1f24e-e1ba491cbedf`. Two rigs on a stone platform, a mixer over a basin and a press over a basin, each on a creative motor at 64 rpm, built in one session, then saved and reloaded. Items go in as summoned item entities of at most one stack. Details and screenshots are not kept in the repository.

| Area | Result |
|---|---|
| Mixer and press after a reload (#458) | **Passes**, where the same row of the next section failed. New inputs dropped in after a reload: the mixer's basin went from 2 to 4 `andesite_alloy`, the press's from 2 to 3 snow blocks; 32 andesite and 32 iron nuggets made 15 more alloy and 64 snowballs 13 more snow blocks in the 12 s before the frames. The whisk, down in the basin, differs between frames 0.3 s apart (2206 and 2422 of the 17850 pixels of its region; 1 at rest), and the press head is up in one frame and down at the basin half a second later. |
| Saved mid-cycle | Saved with the mixer `Running` 1, `Ticks` 20 and the press `Running` 1, `Ticks` 208, and once more at `Ticks` 232: within 3 s of the reload both read `Running` 1 each time, and the frames of the second show them moving (2747 and 3547 pixels). Each run ended on its inputs alone: 16 andesite and 16 iron nuggets gave 16 alloy, 32 snowballs 8 snow blocks; the next time 44 snowballs and 9 snow blocks gave 2 ice and 2 snow blocks. Snowball entities waiting in the basin at the save were there after it. |
| Full output | With 64 `andesite_alloy` in its basin the mixer stops (`Running` 0) and leaves its 20 andesite and 20 iron nuggets: the outputs must fit (`BasinRecipe.apply`, `acceptItemOutputsIntoBasin`). |

Not run: #460 in game, which was read from Java and is proven by the fuzzer's cases. Found on the way, not among these fixes: an item entity holding more of an item than its stack limit (made here with `/summon`) is an endless source for a basin. 64 snowballs in one entity (limit 16) kept `count: 64` while the basin under the press filled: 49 snow blocks and 7 ice three minutes later. An entity of one stack is consumed exactly. `basin_take` (`glue/processing/basin.rs`) hands the rest back as `BasinBlock.updateEntityAfterFallOn` does; why the entity's count stays is not traced.

## Basin, sequenced gearshift and drill/saw fixes in game on Dev `ba1f24e` (main `f5f2449d`)

One run on 2026-11-27 of the Linux build of Dev `dev-2026-11-26-ba1f24e` (headless, software Vulkan, driven by the control
socket), with launcher 1.3.7 (`launcher@1.3.7`, checked against its `SHA256SUMS`). The mod is `git archive` of `create/`
at `f5f2449d`, built by `sunrise-launcher native-build` as `native-ba1f24e-9d1e11a56f2d`, with Create 6.0.10's jar by its
pinned sha512. Details and screenshots are not kept in the repository.

As committed, the mod does not start on `ba1f24e` (#359): the jar's `create:single_block_inventories` names the block tag
`#c:barrels`, which nothing in the merged content defines. The rows after the first ran on the committed code plus one
uncommitted file, `data/c/tags/block/barrels.json` holding `minecraft:barrel` (the vanilla barrel, as the repository's
own item tag `c:barrels/wooden`), and most of them also on builds with temporary DEBUG lines (`create_log!` and
`eprintln!`, not committed) added while tracing the differences below.

| Area | Result |
|---|---|
| Startup as committed | **Fails** (#359): `Sunrise: unresolved block tags` before the title screen. Without the mod the same client reaches its first frame; with the one tag file above the game starts. |
| Mixer over a basin (#345) | At 32 and 64 rpm, andesite and an iron nugget make `andesite_alloy`, the head staying down (`Ticks` 20) while the recipe still fits; at 16 rpm the head stays up, as in Create (`MechanicalMixerBlock` needs medium speed). Emptying the basin by hand (`BasinBlock.useItemOn` → `onEmptied`) and breaking it mid-mix both read `Running` 0, `Ticks` 0 one tick later, head up (`BasinOperatingBlockEntity.tick` → `onBasinRemoved`, then `runningTicks >= 40` in `MechanicalMixerBlockEntity.tick`). |
| Spout output (#346) | A raised basin under a mixer spouts its alloy onto a depot below: the depot holds one, the next two wait in the basin's `Overflow` (a depot does not merge: `DepotBehaviour.canMergeItems`). Into a basin below: 3 alloys. The turn order within a tick is not visible in game. |
| Press over a basin (#347) | A new press over 5 iron nuggets stays idle; 4 more nuggets and it presses an iron ingot (from the basin's block data; the screenshot does not show the press). The 231-tick backup check was not observed. |
| Mixer saved mid-mix (#348) | At 32 rpm with `Running` 1, `Ticks` 20, after quit and reload it reads `Running` 1, `Ticks` 20 and finishes the cycle in 82 turns (1 + 1 + 61 processing + 18 up + 1, as `MechanicalMixerBlockEntity.tick` from an unsaved `processingTicks` 0). `currentRecipe` is not saved, so that cycle makes nothing (`applyBasinRecipe` returns on a null recipe, `BasinOperatingBlockEntity.java:110-112`), and the basin's items are left; see the next row. |
| Mixer and press after a reload | **Fails.** A loaded mixer or press over a basin never looks at its basin again: items added later stay, a speed change does nothing; a freshly placed one works. A DEBUG log shows `persist::load_entity` inserting the saved mixer or press (`glue/processing/persist.rs`, `Block::MechanicalMixer`, `Block::MechanicalPress`) before the engine knows the block (`block_at` None), so `CreateWorld::place` (`engine/src/world.rs`, `!d.mixers.contains_key`, `!d.presses.contains_key`) creates no operator and `schedule_basin_check` finds none. In Create every operator has its `basinChecker` (`BasinOperatingBlockEntity.addBehaviours`, `:40-44`), which a change of the basin's contents schedules (`BasinBlockEntity.java:357-361`), as does `onSpeedChanged` (`:47-53`). |
| Sequenced gearshift's screen | Opens on use; the mouse wheel set Turn 180° forward, Turn 90° reversed, End, saved as `Instructions` the way `Instruction.serialize` writes them. A lever goes on it only sneaking: `SequencedGearshiftBlock.useItemOn` opens the screen for any item but a kinetic block. |
| Powered and unpowered | 16 rpm motor: instruction 0 turns the far cog at 16, instruction 1 at −16, then it is idle with state 2 while powered (`run` keeps the state while `hasNeighborSignal`) and state 0 once unpowered. Unpowered mid-sequence it runs to its End, then state 0. Powered with no rotation it stays idle (`onRedstoneUpdate` returns at speed 0). |
| Hand crank (#341) | Crank held, then the signal: the sequence runs, instruction 0 at the crank's −32 and instruction 1 at 32 (twice out of twice). Signal first, then the crank: it stays idle (three of three). #341's case, the crank's first turn and the signal between the same two ticks, was not reproduced: no try was tick-stamped. |
| Clutch in the line | **Fails** (not among these fixes; the earlier "In game" run below passed it). A clutch acts one change late: powered, the cog keeps turning (two screenshots a second apart differ); unpowered, it stops; also with no sequenced gearshift in the line. DEBUG lines show `reattach_scheduled_transmissions` re-attaching the clutch on the engine's old state (`powered` false after a rising signal, true after a falling one), with the mod's `block_changed` for the clutch's own `powered` write arriving after it. In Create `ClutchBlock.neighborChanged` writes `POWERED` before it detaches (`ClutchBlock.java:17-28`), and `ClutchBlockEntity.getRotationSpeedModifier` reads the block state. Same code path as #371 (detach and re-attach back to back in `tick_inputs`). The sequence kept its timing: no `onSpeedChanged` reached the gearshift when the clutch switched. |
| Lever on a sequenced gearshift | **Differs, expected from the Java, not confirmed in Create's game**: a lever on top of it powers a clutch beside it in the port. Create overrides `SequencedGearshiftBlock.shouldCheckWeakPower` to return false (`:56-59`), which is meant to keep the gearshift from passing that power on. |
| Sequenced gearshift saved mid-instruction | At 4 rpm (`Timer` 65 of 152): after quit and reload `InstructionIndex` 0, `Timer` and `InstructionProgress` are kept; it finishes instruction 0, runs 1 and ends (`SequencedGearshiftBlockEntity.write/read`). |
| Drill on a motor (#384) | At 16 rpm it cracks and breaks stone, an oak log and a column of three sand (each falling block in turn); bedrock and water stay (`NextTick` −1, `isBreakable`). Facing down works. Stone placed by the player in front of an idle drill reads `Progress` 1 two ticks later, without waiting for a lazy tick (`DrillBlock.neighborChanged` → `destroyNextTick`). |
| Drill broken mid-crack (#385) | The cracks go with it (`BlockBreakingKineticBlockEntity.invalidate`). |
| Drill saved mid-break (#386) | At 4 rpm with `Progress` 5: after quit and reload `Progress` 5 and the same crack stage, then it breaks the stone. |
| Motor stopped and restarted | Stopped mid-break, `Progress` and the cracks stay; restarted, it goes on and breaks the block. |
| Saw | A horizontal saw (shaft from behind, `SawBlock.hasShaftTowards`) cuts an oak's lowest log and the whole tree comes down: 5 logs and 35 leaves gone; logs, saplings, sticks and an apple drop. Against stone it does nothing (`SawBlockEntity.canBreak`). |

Not observable in game: #341's same-tick case, #346's order within a tick, #347's backup check, #387's lazy tick. Not run: a vertical sequenced gearshift (the shape of #341's case), belts or funnels at a basin's spout, a heated mixer, fluids in a basin, the saw's recipes, contraptions, multiplayer, sound.

## Dev build `6a02076` in game

One run of the Linux build of draft Dev `6a02076` (headless, software Vulkan, driven by the control socket), from the mod
folder `create-data prepare` writes, with Create 6.0.10's jar by its pinned sha512. Details and screenshots are not kept in
the repository.

| Area | Result |
|---|---|
| Startup | No error or panic; no `render pipeline ... refused` line, so the seven named pipelines and the 23 `create:steam_jet/N` pipelines built on the GLSL shader. The tag and entity-renderer warnings are those of the `bdad86d` run. |
| Worldshaper outline (`create:checkered`) | Checkered faces and edges drawn. |
| Super glue area (`create:glue`) | The selection preview draws with the glue texture; gluing works. |
| Value box (`create:icons`) | The creative motor's hover frame and its speed icon draw. |
| Display link and nixie tubes | The link targets the nixie tube and the tubes light; no side-by-side comparison. Signal glow not looked at. |
| Operators on top of a depot or basin | Sneak-clicking the top face puts the press, spout and deployer (on a depot) and the mixer (on a basin) two above. With the wand of symmetry active the press is mirrored once. Not observed: belts as the base, the advancement and the kinetic indicator. |
| Block drops (survival) | A door drops one door, a double slab 2, a horizontal gearbox `vertical_gearbox`; shaft and zinc ore (`raw_zinc`) drop correctly. |
| Kinetics | A large cog drives a small cog at 32 rpm and the mixer meshing it makes `andesite_alloy` from an iron nugget and andesite; two stacked mechanical crafters make 4 sticks from two planks. |
| Redstone link | Transmitter and receiver switch a lamp on and off. |
| Deployer | **Fails.** It runs at 16 rpm with a block in hand but places nothing: `perform_action_scoped` returns `Busy` on every stroke (checked with a temporary `eprintln!` in `act_with`, not committed). |

Not run: funnels, cart assembler, trains, schematic save and reload, the glow of signals, multiplayer, sound.

## #275 (press and brass tunnel) in game on Dev `3d34bbe` (main `3e0a710`)

Main now pins Dev `bdad86d` (#276 moved it to that API), so the build is #275's merge `3e0a710`, the last main commit on
`3d34bbe`. From there to `fc2f541`, `engine` is unchanged; in the glue `press.rs`, `depot.rs` and `tunnel.rs` are
unchanged, and `belt.rs` changed only its `collision_boxes` call. Built with `sunrise-launcher` 1.2.0 `native-build` for
`dev-2026-11-24-3d34bbe`, in the creative world `press275` on smooth stone at y 149, driven by `sunrise-ctl`, read back
with `/data get` (the depot's `Locked`, belt `Inventory`, `BrassTunnel`) and stepped with `/tick freeze` and
`/tick step 1`, then saved, quit and relaunched. Motor speeds and tunnel modes were set by pasting clipboards. Compared
with Create 6.0.11 (`b62e837`) Java. Screenshots are in `/mnt/lanes/game-main/game/`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | #270 press over a depot | Pass | 11 iron ingots on the depot under a 16 rpm press were pressed one per cycle (6 sheets before they were taken off). With the press running on an ingot, the ingot was swapped for 2 diamonds: locked on arrival (`onItemReceived`: `HOLD` while running), unlocked for exactly one tick when the head was at its lowest point (stepped at 16 rpm, and at 1 rpm: steps 120 and 242 of a 240-tick cycle), locked again the next tick, and unlocked for good when the cycle ended. This is `whenItemHeld` returning `PASS` at `runningTicks == CYCLE / 2` when `tryProcessOnBelt` finds no recipe, and `DepotBehaviour.tick` setting `locked = result == HOLD`. Diamonds put on the idle press did not start it and stayed unlocked. After the relaunch in item 3, an ingot swapped in for the let-go diamonds locked and came out as a sheet. See `275-01-press-depot-sheets.png` to `275-04-diamonds-alone-press-idle.png`. |
| 2 | Press over a belt | Pass | 3 iron ingots on a 6-long belt: one was locked under the press and came out as a sheet while the other 2 waited, and a single ingot later did the same. Diamonds alone rode under the idle press unlocked. Diamonds following an ingot queued behind it while it was pressed and then passed unlocked. See `275-07-belt-press-iron.png`. |
| 3 | Press save and reload mid-cycle | **Differs** (not from #275) | Saved at 1 rpm with the diamonds locked and the press 48 cycle ticks in. After the relaunch the press was idle (head up) and the depot unlocked the diamonds in the first tick. A temporary DEBUG log in `depot_turn` showed `running true ticks 48` before the save and `running false ticks 0` after. Java saves the cycle (`PressingBehaviour.write`: `Running`, `Finished`, `Ticks`; `read` restores them), so it would keep the stack locked and finish the cycle. The port keeps presses in `World::presses` and makes a `Press::default()` when the block loads (`engine/src/world.rs`, `Block::MechanicalPress`); the press's `/data get` shows no cycle fields, and `persist.rs` and `kinetics.rs` name none. An ingot put on after the relaunch was pressed normally. See `275-05-before-save-press-mid-cycle.png`, `275-06-after-reload-press-stopped.png` and `275-13-after-reload-ingot-pressed.png`. |
| 4 | #271 side belt into a synchronized brass tunnel | Pass | Two brass tunnels on side-by-side belts (one placed by hand, one by `/setblock` on a cased segment), set to synchronize. A 4-long side belt ends against the east tunnel's segment. The east tunnel held 4 gold waiting for its group, and 3 copper on the side belt waited at its end. With 5 emeralds behind the gold on the east belt, 2 iron went into the west tunnel. Stepped tick by tick: the group synced (step 48), the east tunnel handed out its gold (50), and the copper went in the next tick with both tunnels still `SyncedOutput: 1b` (51). The emeralds on the tunnel's own belt waited until the group cleared (87) and went in at 88. This matches `tryInsertingFromSide`, which asks only `getStackToDistribute().isEmpty()` and the flap filter; `canTakeItems` is for items on the tunnel's own belt. To make the state last (both tunnels placed by hand by then, after item 6), the west belt's motor was removed while that tunnel held iron. A stopped belt is no output and its tunnel does not tick, so the group stays active (`tick` :147-158: neither all empty nor all full). Copper from the side kept going in and through while 5 emeralds on the east belt waited. See `275-09-tunnel-holding-side-waits.png` and `275-10-synced-empty-side-in-own-waits.png`. |
| 5 | Unsynced tunnel, tunnel holding a stack | Pass | Pasted split onto the group: side copper went into the empty east tunnel and was split across both belts, and so were emeralds from its own belt. With a stack in the tunnel, side items waited at the side belt's end (item 4). |
| 6 | Break and place tunnels | Pass, one difference | Breaking the east tunnel by hand left its cased segment and disconnected the west one. Placing it again by hand gave `t_right`, connected both, and it took the group's synchronize mode. **Differs** (not from #275): `/setblock` of a brass tunnel on an uncased belt dropped it as an item at once. Java's `canSurvive` (casing needed) runs only from `neighborChanged` when the block below changes, and a `/setblock` reaches only `onPlace`, so by that code Java keeps it (read, not run). In the port every new tunnel state goes to `tunnel_fresh`, and `shape_tunnel` breaks it without casing (`glue/logistics/tunnel.rs`). Placing by hand cases the belt first, so players do not meet this. |
| 7 | Tunnel save and reload | Pass | Saved with the west belt stopped and its tunnel holding 2 iron, the east tunnel empty, both `SyncedOutput: 1b`, and 5 emeralds waiting on the east belt. After the relaunch all of that was kept, connections and mode included, and 6 copper from the side went in and through. With the west motor placed again, the iron was handed out, the group cleared and the emeralds went in. See `275-11-after-reload-synced.png` and `275-12-west-restarted-emeralds-in.png`. |

Neither difference was fixed here. The press one needs saving and loading the cycle on main's `bdad86d` API, which this
instance cannot run.

## Dev build `bdad86d` in game (historical)

Two runs on the Linux build of Dev `bdad86d` (headless, software Vulkan, driven by the control socket). Only the second had
Create's local `create-data prepare` output; the first had none, so its missing wand icon and sprite warnings and its slow
schematic preview after relaunch likely came from that. The first run met a startup crash: 26.3 has no `minecraft:block_state_property` loot
condition (it has `match_block`), and 79 generated block loot tables used it. #277 changed `tools/create-data` to emit
`match_block` and regenerated them. The second run is on main with #277 and no loot edits.

| Area | Result |
|---|---|
| Startup | No error or panic in three launches. |
| Block drops (survival) | Doors drop one door from either half, a double slab drops 2, a horizontal gearbox drops `vertical_gearbox` and a vertical one `gearbox`; shaft, cogwheel, seat, toolbox and zinc ore drop correctly. |
| Motor and shafts, belt to depot, pump with tank and valve, bearing and windmill, press, millstone | Pass in the first run, not repeated in the second. |
| Mechanical crafter, mixer with basin (32 rpm), redstone link, display link (nixie tube shows the cuckoo clock's time) | Pass. |
| Funnels | A belt funnel on the belt and an upward-facing brass funnel at the belt's end fill a chest. A horizontal funnel at a belt's end takes nothing, as `supportsDirectBeltInput` says. |
| Cart assembler | The planks ride in the cart and it rolls along powered rails. |
| Schematic save, deploy, relaunch; wand of symmetry | Pass (second run, after prepare). |
| Filter, toolbox and postbox menus; potato cannon; save and relaunch | Pass in the first run, not repeated in the second. |
| Deployer | **Fails.** Its strokes cycle, but every `perform_action_scoped` call is refused with `Busy`, so it places and uses nothing. Earlier Devs (`3d34bbe`) did this work. Logging at the refusal shows an open host transaction when it acts, and the game wraps `level_tick_post` listeners in one; whether removing the wrap fixes it is not tested: sunrise-org/sunrise#5750. |
| Trains | Not exercised: the track pieces could not be connected through the driver. |

Warnings that remain at startup: the jar's tags `c:tea`, `c:teleporting_not_supported` and `create:ignore_seat` name
members the port does not declare (see API_GAPS.md), and five entity types have no renderer.

Not tried: schematicannon, mechanical arm, steam, multiplayer, sound, a toolbox's contents when dropped.

## #261-#264 and #266 in game on Dev `3d34bbe` (main `46eb2c2`)

Built with `sunrise-launcher` 1.2.0 `native-build` for `dev-2026-11-24-3d34bbe`, resources prepared for that build with
its `sunrise-prepare`. In the creative world `ari266`, on a smooth stone platform at y 149, driven by `sunrise-ctl`,
read back with `/data get`, `sunrise-ctl container` and `sunrise-ctl entities`, then saved, quit and relaunched.
Compared with Create 6.0.11 (`b62e837`) Java. Screenshots are in `/mnt/lanes/game-main/game/`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | #261 deployer calm hive harvest | Pass | An east-facing deployer from `/setblock`, given shears by hand, on a full beehive holding 2 bees: `honey_level` went to 0, 3 honeycomb popped out, both bees stayed in the hive and the shears took 1 damage (0 → 1 on a single harvest, repeated). A north-facing deployer placed by hand while sneaking, given 3 glass bottles, on a full bee nest holding 3 bees: the bees stayed, the bottles went 3 → 2 with a honey bottle in its overflow; it then waited until a hopper below drained the overflow (`DeployerBlockEntity.tick`: `if (!overflowItems.isEmpty()) { timer = ...; return; }`), and the last bottle left the honey bottle in its hand (the PR's `shrink` then `set_held` path). A player shearing a full hive with bees, as the control, still released them all. This matches `BeehiveBlockMixin` (`original \|\| player instanceof DeployerFakePlayer`). The held shears, their damage and the held honey bottle were kept over the reload. See `261-01-shears.png` to `261-03-player-control.png`. |
| 2 | #262 knockback through `LivingRef::knockback` | Pass | Cardboard sword on a pig, four hits from three directions: pushed straight away from the player by 5.17 blocks each time. A simulation of `LivingEntity.knockback(1.0, ...)` with vanilla friction (`2 * 0.5` from `CardboardSwordItem.knockback`) gives 5.173. A fifth hit, after the relaunch, pushed the pig 5.3 blocks and gave it slowness amplifier 9 for 60 ticks (55 left when read), as in `CardboardSwordItem`. An earlier try is not counted, because the pig's position at the hit was not read. Potato cannon at 5 blocks: the pig lost 5 health and was pushed 5.6 blocks along the shot, close to the hurt knockback 0.4 plus `knockback * 0.6` = 0.9 from `PotatoProjectileEntity.onHitEntity` (`target.hurt`, then `livingentity.knockback(knockback * 0.6, ...)`; the potato type's `knockback` is 1.5) (5.69 in the same simulation; the pig also panics after the hit). Without Create's knockback, hurt's 0.4 alone would push it 2.07 blocks. See `262-02-potato-pig.png`. |
| 3 | #263 cog helper before the crafter | Pass | A north-facing idle crafter from `/setblock`: a cogwheel used off-centre on its front face went beside it, at the east with `axis=z`, and the crafter stayed empty; used at the centre (the shaft, `hitOnShaft`) it went into the crafter. A crafter placed by hand (`facing=west`): a large cogwheel used off-centre went to the diagonal `(16,151,21)` with `axis=x`, as `DiagonalCogHelper` picks (`closest`, then the nearest other side). A cogwheel on a millstone's top went beside it at the nearest side with `axis=y`. This is `CogwheelBlockItem.onItemUseFirst` running before `MechanicalCrafterBlock.useItemOn`. The crafter kept its cog over the reload. Breaking it then dropped that cog, and breaking the helper-placed cog left the crafter in place. See `263-01-crafter-offcentre-centre.png` and `263-01-crafter-cogs.png`. |
| 4 | #264 schematic block preview | Pass | Selected a 3x3x3 build with the schematic and quill, saved it as `ghosttest.nbt` with the prompt's convert button, and deployed the creative-given schematic: its blocks were drawn at the anchor, matching the original block for block. A copy turned `CLOCKWISE_90` drew log, bricks, glass and wool turned a quarter clockwise. A `FRONT_BACK` copy drew them with x flipped. A deployed schematic held in hand through a save and relaunch drew again at once. Switching straight between two hotbar schematics of the same file keeps the first one's placement, as Java's `SchematicHandler.tick` only calls `init` when `!active` or the file differs; going through an empty slot shows the other. The turned and mirrored copies were made with `/give`, since `sunrise-ctl` has no Alt key for the tool menu. The schematic table and schematicannon flows and block-entity previews were not tried. See `264-01-quill-selection.png` to `264-08-after-reload.png`. |
| 5 | #266 funnel inventory from its first tick | Pass | A 6-long belt from the connector into an upward brass funnel on a depot: 16 iron ingots went through into the depot while playing. Then 20 gold ingots waited at the belt's end (position 5.75) behind the iron and were saved there. After the relaunch they were still at 5.75 and went in once a hopper drained the depot. Replacing the depot with a chest (the block behind the funnel changed) let 24 copper ingots in. A `/setblock` andesite funnel on a chest took 5 thrown diamonds. A brass funnel placed by hand on a chest was extracting (`FunnelBlock.getStateForPlacement`: `EXTRACTING, !sneak`); placed while sneaking, it took 7 thrown emeralds. Belt funnels placed by hand on chests beside the belt: an extracting one pushed 10 redstone onto the belt and a sneak-placed inserting one downstream took all 10. Saved with 30 lapis mid-belt and coal and quartz still in the source chest; after the relaunch all 90 reached the inserting funnel's chest. Breaking the inserting belt funnel by hand let 9 flint ride on to the belt-end funnel. The one-tick wait itself is too short to see in game. The fuzz regression test was not run here. See `266-01-gold-waiting-before-save.png` and `266-02-after-reload-chest.png`. |

Found along the way, and not from these PRs: a broken deployer drops its held item by id and count only
(`Deployer.held` into `deployer_drops` in `engine/src/world.rs`, unchanged since `b3b56ed`), so shears with 1 damage dropped as new shears. Java
drops the fake player's own stacks: `DeployerBlockEntity.discardPlayer` calls `player.getInventory().dropAll()`.

## PR #243 processing on the Dev APIs in game (main `43aa858`)

Built with `sunrise-launcher` 1.2.0 for `dev-2026-11-22-7cfdf81`. In the creative world `proc243`, placed the
millstone by hand, set the other fixtures with `/setblock`, and changed the motors' speeds with clipboards.
Checked held items and timers with `/data get` and loose items with `sunrise-ctl entities`. Compared with
Create 6.0.11 (`b62e837`) Java. Screenshots are in `/mnt/lanes/agent-procgame/game/`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | Millstone admission | Pass | At 16 rpm, all 4 dirt stayed in the hopper. Swapping to 4 cobblestone filled the input and produced 4 gravel in the output. Dirt thrown by hand stayed a loose item. An inserting andesite funnel admitted all 3 cobblestone while 3 dirt stayed loose on the funnel, as in `MillstoneInventoryHandler.isItemValid` and `MillstoneBlock.updateEntityAfterFallOn`. See `01-millstone-dirt.png`, `03-millstone-gravel.png` and `14-millstone-funnel.png`. |
| 2 | Crushing wheel exits | Pass | With opposite 128 rpm motors, cobblestone dropped from above produced gravel below the downward controller at (8,105,0). Cobblestone thrown horizontally into the controller at (18,106,0) yielded gravel north at z≈−1.99 and south at z≈2.74 after reversing the motors. The results remained loose outside the controller. With the controller facing up and fed by a hopper removed after intake, gravel rose and settled directly on top at (8.5,106,0.5). This follows `CrushingWheelControllerBlockEntity.tick` and the tagged-item collision rule in `CrushingWheelControllerBlock.getCollisionShape`. See `04-crusher-up.png` through `07-crusher-south.png`. |
| 3 | Controller and saw removal spills | Pass | Breaking a wheel at 16 rpm removed the controller and spilled all 12 cobblestone it held with the recipe still unapplied. Breaking the powered upward saw at −16 rpm with 31 of 50 ticks left spilled its uncut oak log. An intact run yielded a stripped oak log. Both spills match the Java removal paths through `ItemHelper.dropContents`. See `10-crusher-spill.png` and `15-saw-powered-spill.png`. |
| 4 | Save, quit, relaunch mid-process | Pass | Saved with 2 cobblestone and 4 gravel in the millstone (timer 218 before save) and 12 cobblestone in the crusher (remaining time about 240.36). After reopening, both retained those stacks and their timers counted down (millstone 125 → 95, crusher 206.80 → 197.52). The millstone finished with 6 gravel and the crusher ejected 12 gravel. This agrees with both Java block entities' inventory and timer serialization. See `11-before-save.png` through `13-reloaded-output.png`. |

The three `committed_assets` tests passed, including the comparison with the cached Create jar.

## Dev build `7cfdf81` in game (branch `pin/dev-7cfdf81`)

Built with `sunrise-launcher` 1.2.0 `native-build` against `dev-2026-11-22-7cfdf81`, the profile switched from the
nightly, a creative world, driven by `sunrise-ctl`, read back with `/data get`. Rows 1-6 ran on `9880110`, the rest on
`b680a0f`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | Creative motor turning shafts | Pass | 16 rpm on the shafts, capacity 262144 |
| 2 | Belt carrying a diamond onto a depot | Pass | 5-long belt made with the connector; the depot at its west end holds the diamond after about 5 s |
| 3 | Pump filling a tank | Pass | 8 mB a tick, 1592 → 2400 → 3216 → 4024 mB, then 8000 |
| 4 | Fluid valve opened | Pass | Pointer `Value: 1.0f`, `enabled=true` |
| 5 | Vault and tank connection groups (#213, sunrise#3875) | Pass | Two touching 2x2 vaults each join into one texture with a seam between them; a 3x3 vault (`large=true`) joins as one; two touching 2x2 tanks show separate joined tops |
| 6 | Save, quit, relaunch | Pass | Speeds, the depot's diamond, the valve, the full tank and every vault and tank join kept |
| 7 | Overstress flash (sunrise#3383) | Pass | A held hand crank drives 512 SU of millstones on 256 SU: the goggles say overstressed, smoke puffs out and the crank's cog draws tinted red, fading |
| 8 | Haunted bell souls (sunrise#3400) | Pass | A rung bell raises souls on the dark blocks of each ring, upright and turned to the camera, edge-on from above, their bases flat on the ground; a glowstone placed among them clears them. Create's code-defined particles (souls, rotation indicators, air flow, cannon air) were sent with an untyped `ParticleOptions`, which this build drops; `b680a0f` sends their typed options |
| 9 | Fluid particles (sunrise#3399) | Pass | Water pouring from an open pipe end falls as blue-tinted crumbs |
| 10 | Rotation indicators, fan air, cannon air | Pass | With goggles a new shaft's sparks show green; a turning fan blows white air-flow wisps; a fired potato cannon puffs air ahead of the barrel |
| 11 | Wand screen model (sunrise#3404) | Pass | Sneak-using the symmetry wand opens its screen with the wand drawn tilted in 3D beside it |
| 12 | Bearing structure light (sunrise#3501) | Pass | Turning planks at noon read 80-94% of still planks' brightness as their faces turn (directional shading), not the half they drew before |
| 13 | Filter menus (sunrise#3767) | Pass | A list filter opens from the hand; replacing it in that hand, or selecting another slot, closes the menu |
| 14 | Item-group attribute (sunrise#3577, #3572) | Pass | An attribute filter on a cogwheel offers "is in group 'Create'" |
| 15 | Toolbox inserts (sunrise#3610) | Pass | A hopper fills a toolbox: 40 cobblestone in compartment 0, then 3 dirt in compartment 1 (slot 4) |
| 16 | Belt blocking (sunrise#3751, client) | Pass | A player riding a belt stops 0.4 blocks short of an armor stand and stays there; an area effect cloud (pistons ignore it) lets the player ride on to the belt's end |
| 17 | Ejector nudge on the server (sunrise#3751), cart passengers (sunrise#3865) | Not tried | Not set up in game on this build |

## Saved minecart riders on `9425651`

The stock package passed `tools/check-cart-rider.py`: the same rider UUID stayed aboard across chunk unload and reopen, a coupled cart moved back toward its original separation, and activator disassembly, lethal damage and `/kill` restored blocks. Main- and off-hand placement each spent one item. An obstructed vault did not overwrite the three diamonds in the stationary vault.

Run the test on Linux with Xvfb, signed Nightly client and `sunrise-ctl`, a private prepared resource tree and the verified jar directory. From the repository root, with `GAME`, `CTL`, `RESOURCES` and `JARS` set to absolute paths:

```sh
(cd create && xvfb-run -a cargo sunrise-mod run --game "$GAME" --resources "$RESOURCES" --jars "$JARS" -- --frames 1)
xvfb-run -a python3 tools/check-cart-rider.py --ctl "$CTL" \
  --game create/target/sunrise-mod/run/app/sunrise-client --resources "$RESOURCES" \
  --jars "$JARS" --scratch target/cart-smoke
```

In a **disposable checkout**, apply `git apply tools/fixtures/cart-rider.patch`, repeat the staging command, and append `--refusal-fixture` to the test. The fixture does not ship. It refuses a mount and item joins, swaps the exact rider for a pig in one callback, checks tank contents, and runs the actual server wrench handler once with both kinds of link. It also seeds a legacy level save: the ordinary link and nondefault assembler mode survive reopen, but the obsolete link pays no refund and the old payload does not create a rider. These tests do not assert exact occupied-cart rail physics or cross-chunk passenger saves with a loaded non-ticking root.

## Registry package smoke test on `ed3ac19`

From a clean `git archive` of the registry data commit, with the signed release SDK and no `create-data prepare`
outputs: `cargo sunrise-mod build`, `cargo sunrise-mod check` and `cargo sunrise-mod check` on the `.smod` passed.
The package carries `LICENSE` and `NOTICE.md`. The `[[jar]]` entry references the player's verified Create
1.21.1-6.0.10 jar; no jar is in the package. `cargo sunrise-mod run --resources <vanilla resources> -- <game args>`
under Xvfb and llvmpipe, without the launcher, staged the package's data and assets unchanged and opened a new
creative world. `/give @s create:cogwheel`, and the same command for `create:zinc_ingot` and `create:wrench`,
all succeeded. The cogwheel, motor and depot drew in the world, and the cogwheel and zinc ingot drew in the hotbar.
At that point the wrench occupied a slot but had no icon or held model. The visual test below verifies the
replacement item model and other assets migrated off local preparation.

## Repeat the toolbox smoke test

On Linux with Python 3.9+ and a display (or Xvfb), set `nightly`, `resources` and `jars` to absolute paths
for the pinned Nightly, a private copy of its prepared resources, and the directory containing the verified
Create jar named by SHA-512. From the repository root, stage the native app with a one-frame run, then start
the test using that app:

```sh
(cd create && xvfb-run -a cargo sunrise-mod run --game "$nightly/sunrise-client" \
    --resources "$resources" --jars "$jars" -- --frames 1)
xvfb-run -a python3 tools/check-toolbox.py "$nightly/sunrise-ctl" \
    create/target/sunrise-mod/run/app/sunrise-client "$resources" "$jars"
```

The script launches its own game with an isolated `SUNRISE_HOME`, `--game-dir` and control socket, then shuts
it down and removes those temporary files. It checks indexed compartment kinds, contents and UUID before
and after breaking and re-placing the sole drop. It does not drive `STORAGE`.

## Registry visuals on `ed3ac19`

Built and checked a second `.smod` from a clean checkout with no `create-data prepare` outputs. The 5,916 staged
manifest and resource entries matched the `.smod` byte for byte. Ran it without a launcher with the player's
pinned jar under Xvfb and llvmpipe:

| Scene | Observed |
|---|---|
| Nixie tube, display link, stock link | The original composite parts drew, including the nixie glass and numerals. |
| Two minecarts linked using a coupling item | Attachments, rings and textured link drew. |
| Steam whistle on a tank over a lit campfire, powered by a redstone block | The whistle blew; successive steam frames drew using the packaged shader and still drew after a resource reload. |
| Two connected chain conveyors driven by a creative motor | The motor drove the conveyors at 16 rpm and the chain texture scrolled between frames. |
| Wrench, potato cannon, handheld worldshaper | Hotbar icons and held models drew. In fixed item frames the gear, cog and accelerator changed angle while the bodies stayed still. |

Local `prepare` still supplies connected textures, tinted models, model-derived placement ghosts and other
unmigrated assets. The package does not replace them; the checkerboard, glue and icon pipelines still log
missing sprites without local `prepare`.

## Declared shapes and piston heads on `ed3ac19`

In the registry smoke-test world, placed a torch and a standing sign on a metal girder, and a wall sign on the
full declared face of a mechanical piston head. The attachments stayed in place. A creative motor extended a
mechanical piston through two poles. The new head was present and `/data get block` reported no block entity;
the same command on a vanilla player head returned `minecraft:skull`. Reversing the motor retracted the piston
and removed its head.

## In game

A local developer base built from Sunrise at the pin, the mod built by the launcher's `native-build` from
`create-data prepare` of Create 1.21.1-6.0.10's jar, fresh creative worlds, driven by `horizon-ctl` (player clicks,
commands, screenshots read back, `/data get` and the mod's `create_debug` readouts).

### Features

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | Stock ticker category editor | Pass | Cards added (list and attribute filters, typed names), renamed, deleted (filter refunded), moved down; same after reload |
| 2 | Stock keeper screen | Pass | Categories fold; search by name, `@create`, `#logs`; wheel scroll clipped to the list; lock toggles; addresses offered from a held and a placed clipboard; seated villager drawn facing the cursor; Send made a 2 iron + 1 diamond package to `Storage` |
| 3 | Signs as addresses | Pass | Sneak-placed sign "Bakery" stays on a packager, its package is addressed `Bakery`; wall signs stay on a frogport and a postbox |
| 4 | Potions through drain, pipe, tank, spout, bottle, open end | Pass | Custom colour and effects (jump boost II) kept to the filled bottle and given by the open end; tank and glass pipe drawn magenta |
| 5 | Harvester, roller, portable storage and fluid interfaces | Pass | Moving parts drawn placed, on a bearing and on a train |
| 6 | Actor heads on a bearing and a train | Pass | Drill, saw, harvester, roller turn between frames; deployer drawn |
| 7 | Contents on moving structures | Pass | Depot item, tank and basin water drawn on a turning bearing; depot item on a train |
| 8 | State across a piston move and a bearing stop | Pass | Depot items, tank and basin fluid, motor speed equal in `/data get` before and after; link frequencies and funnel filter still drawn |
| 9 | Elevator contacts and floors | Pass | Doors open for All, one side and None as set; contraption controls call a floor |
| 10 | Sloped belts | Pass | Sloped outline; items ride up and down |
| 11 | Station summary and factory gauge status sources | Pass | Board shows `now / Unnamed Train / Zeta`; gauge board shows `9 ▪ Diamond` (boards need 30 rpm, as Create's) |
| 12 | Clipboard copy and paste | Pass, after fixes | Funnel filter and count, chassis range, brass tunnel side filter (per side), steam engine direction, table cloth price copied and pasted, read back by copying again. Fixed: filter items on east and west value boxes were drawn inside the block (`0f4bd3b`); a chassis' range board did not open with the wrench, which turned it instead (`de419ed`) |
| 13 | Glass pipe flow and drips | Pass | Flow grows from the pump, drips at the open end, clears when the pump stops (as Create) |
| 14 | Open pipe ends | Pass | Milk clears poison, tea gives haste, potions their effect; water puts out fire and burning mobs and places a source, lava sets fire and places a source |

### Families

| Family | Variants | Result | Evidence |
|---|---|---|---|
| Shafts | andesite, brass, girder encased, 3 axes | Pass | Motor drives all, 16 rpm |
| Cogwheels | small, large, encased, shafted | Pass | Speeds pass; cog on shaft extends it |
| Gearboxes | gearbox, vertical gearbox | Pass | Reverses straight through |
| Clutch, gearshift, sequenced gearshift | powered and not | Pass | Clutch stops, gearshift reverses, sequence turns 90° |
| Speed controller | | Pass | Large cog above takes its speed |
| Motors, crank, valve handles | creative motor, crank, copper + 16 dyed valves | Pass | Crank 32 rpm 256 su; valve turns 90°; dyeing |
| Water wheels | small, large, 12 woods | Pass | 8 rpm 256 su / 4 rpm 512 su |
| Windmills | bearing, frame, 16 sails | Pass | 16 sails 2 rpm 1024 su, drawn turning |
| Steam engine and boiler | 5 engine faces, boiler sizes | Pass | Level 1 boiler, 64 rpm 16384 su |
| Gauges | speed, stress, 24 states | Pass | Dials on Create's faces, needle reads |
| Belts | lengths, slopes, casings | Pass | Items carried to a funnel |
| Funnels | andesite, brass, 24 states, belt funnels | Pass | Insert and extract; filter drawn |
| Tunnels | andesite, brass | Pass | Items pass; side filters |
| Chutes | 20 states, smart chute | Pass, after fix | A chute fed by a hopper never let the item fall (`8f9a74c`) |
| Depots, ejectors | | Pass | Ejector throws onto a depot |
| Mechanical arms | floor, ceiling | Pass | 16 apples moved depot to depot |
| Item vaults | 2×2, 3×3 | Pass | Hopper fills |
| Observers, switches | content observer, stockpile switch | Pass | Powered by chest contents |
| Press | | Pass | Iron sheets |
| Mixer, basin | | Pass | Andesite alloy at 32 rpm, idle at 16; basin output and filter |
| Blaze burner | states, coal, cake | Pass | Kindled, fading, smouldering, seething |
| Saw | 24 states | Pass | Stripped log |
| Drill | | Pass | Breaks stone |
| Millstone | | Pass | Flour |
| Crushing wheels | | Pass | Gravel |
| Fans | washing, smoking, blasting, haunting | Pass | All four recipes |
| Deployer | 12 states | Pass | Filter, crafting cogwheels |
| Crafter | 16 states | Pass | Planks |
| Pumps, pipes, valves | shapes, encased, glass, smart pipe, valve, 6 pump facings | Pass | Flows and filters |
| Tanks | 2×2×2, 3×3×3, 1×4, creative | Pass | Fill drawn, kept on reload |
| Spout, drain | | Pass | Buckets and bottles filled; drain takes a bucket |
| Hose pulley | | Pass | Drains a pool into a tank |
| Bearings | mechanical, windmill, clockwork | Pass | Assemble, turn, clock hands |
| Pistons | normal, sticky, poles | Pass | Push, retract, pull |
| Pulleys, elevators | rope, elevator | Pass | Load lowered; floors |
| Gantry | carriage, shafts | Pass | Runs both ways |
| Carts | assembler, cart contraption, couplings | Pass | Drill cart assembled, coupling drawn |
| Trains, stations, signals | track, curves, stations, bogeys, signals, observers | Pass, after fix | Carriages lost their glue and controls' settings when taken apart (`09011b2`); trains run between stations, signals and observers react |
| Moving actors, glue, sticker, seats, controls | harvester, plough, roller, drill, saw, interfaces | Pass, after fix | Glue clicked on a deployer or depot used the block (`26d0af2`); actors break, cut, harvest; interfaces move items |
| Packages, frogports, chains | packager, repackager, frogport, chain conveyor, cardboard | Pass | Placed and drawn; packager makes addressed packages |
| Stock | link, ticker, gauge, requester, table cloth shops | Pass | Rows 1, 2, 11, 12 |
| Redstone | links, latches, pulse diodes, analog lever, contacts, nixies (16), display link and board | Pass | Link pair transmits; latch holds; extender extends; facing contacts power; nixie shows `15` |
| Postboxes | 16 colours, 4 facings | Pass | Drawn; keep signs |
| Decor, stone, copycats | casings, 14 stones × cuts, ladders, bars, scaffolds, windows, doors, cloths, toolboxes, seats | Pass | Drawn; doors open; seats, toolboxes dye; copycats take blocks |
| Equipment | goggles, wrench, grip, potato cannon, wands, backtanks, diving gear, cardboard armour, foods | Pass | Drawn; goggles overlay on a motor |
| Schematics | table, cannon, schematic items | Pass | Screens open |

### Kinetics against Create's Java

The [create-fuzz](https://github.com/OlaHulleberg/create-fuzz) differential fuzzer runs random kinetic networks in
Create 6.0.11 (NeoForge 1.21.1) and in the engine and compares where they settle. Since the kinetic propagation was
ported from Create (#9: sources, networks and Create's order) and its state is saved and loaded as Create does (#10),
10299 of seeds 0-10299 match, comparator signals included; the one left is #7, which waits on the mod API. With network membership and sizes observed too (#12), blocks changed in place (#13, #15) and the day time set per case, 19996 of seeds 0-19999 match with none unstable; the four left (5215, 6655, 15359, 19199) are #7. Each fix, tried in game on the build
above:

| Change | Result | Evidence |
|---|---|---|
| A cog loop whose ratios disagree, nothing turning | Pass | Two small and two large cogs placed with `/setblock`: none breaks (one did before) |
| A motor placed facing a turning motor | Pass | Placed by the player and with `/setblock`: both stay; the second shows `Gen: -16`, turning at 16 with the first; the shaft turns between frames; same after reload |
| Three large cogs at right angles, then a motor | Pass | The x and z cogs break and drop, the y cog stays still, as in Create |
| A motor's speed set to overspeed the cogs it drives (#2) | Pass | Small and large cog, motor on the large one; 183 rpm pasted onto it from a clipboard: the large cog breaks, the motor runs at 183 |
| Kinetic propagation ported (#9) | Pass | Press line at 16; member motors placed by the player and with `/setblock` (`Gen: -16`, turning at 16); three large cogs: x and z break, y stays still; motor pasted to 183 breaks the conveying cog |
| A gauge's comparator after its network stops (#11) | Pass | Hand crank on a speedometer read by a comparator: 7 while turning at 32, 0 once the crank stops |
| A split shaft is one network member (#12) | Not gameplay-visible | Network size has no in-game readout and clutches and gearshifts add no stress; checked by the fuzzer (5299 of 5300, the other #7) and `split_shaft_is_one_network_entity` |
| A kinetic block's state changed in place (#13) | Pass | Motor at 16 facing north, `/setblock` to facing south beside a shaft: it keeps -16 and the shaft stays still, as in Create; after reload it turns at 16 and drives the shaft (`CreativeMotorBlockEntity.initialize`). A player's wrench, clicked outside the value box, turns a motor from east to down: 16 becomes -16 on the next tick (`switchToBlockState`'s `reActivateSource`) and stays -16 after reload |
| A speed change never re-enrols a detached member (247556e) | No gameplay path known | `KineticBlockEntity.setSpeed`/`onSpeedChanged` leave the network alone; `detached_member_speed_change_does_not_enroll_it_again` fails without it; fuzzer seeds 0-10299 unchanged |
| A motor changed in place to another axis (#15) | Pass | Motor up at -32, `/setblock` to west, then 32 pasted from a clipboard: turns at -32 with network capacity 0 and added capacity 16384, as in Create; after reload capacity 524288 (`initFromTE`, `addSilently`, `updateCapacity`). Right after the `/setblock` the saved data has no `Network`, as Create's `write` (it was merged, keeping the old one); reload turns at -16 in a fresh network |
| A block entity's owned data written whole (#16) | Pass | A table cloth given `Shop` and `Price` with `/data merge`, then an apple put on it by the player: its saved `TableCloth` is rewritten as Create writes it, without them (a merge kept them). Motor `/setblock` up → west: no `Network` left in `KineticState`; reload turns at -16 |
| A busy valve handle's value box (#22) | Pass | Copper valve on stone, turned at 32 by an empty-hand use, then red dye clicked on its centre while it turns: it becomes red (`showValue` hides the box while in use). The first build crashed on launch (a nested client-table borrow in `render_gui_post`), fixed before this check |
| A sequence context cleared when its run ends (#19) | Pass | Copper valve handle used once (45°): saved `Sequence` while turning at 32; once the use expires it stops and has no `Sequence` (it kept one before, `HandCrankBlockEntity.tick`) |
| A valve handle recoloured while turning (#21) | Pass | Copper valve on a shaft, used and dyed red within its use (ticks frozen across the two clicks): handle and shaft keep turning at 32 after the use ends, as Create in the same input (create-fuzz); dyed after the use ends, both stop. Still 32 after reload (not compared with Create) |
| A sequencer's next instruction attaches on the following tick (#20) | Pass | Motor, sequenced gearshift (default program) and shaft, powered by a redstone block: the shaft turns at 16, stops when the 90° turn ends, and the gearshift keeps state 1 while powered (`run(-1)`); the one-tick attach timing itself is checked by create-fuzz |
| An adjustable chain gearshift's flicker under signal changes (#18) | Pass | Motor and adjustable chain gearshift, a redstone block above toggled every 4 ticks (`/tick freeze`, `step 4`): it breaks at the 21st toggle, as Create does for the same input (create-fuzz) |
| Default states from Create (#17) | Pass | `/setblock` with no properties: encased chain drive `axis=y,axis_along_first=true,part=none`, clutch `axis=y,powered=false`, as Create's runtime defaults; a player-placed chain drive keeps `axis_along_first=true` after reload; fresh worlds load without errors |
| A pulley put into a driven belt (#24) | Pass | Motor, two x shafts joined by the belt connector (four segments, 16 rpm), a shaft used on the second segment: it becomes a pulley and the segments keep turning at 16 with network capacity 262144 (it was 0) |
| A belt's break cascade (#23) | Pass | Four-segment belt made with the connector, a pulley in the second segment, the start broken with ticks frozen: one tick later air, shaft, air, shaft, as Create for the same input (create-fuzz); the same after reload |
| Empty running belts tick (#25) | Not separately visible | A 1/8-block start offset and a one-tick handoff; checked by create-fuzz (both cases match, 129 seeds changed to match, none newly differ) |
| A depot used with the same item (#26) | Pass | 16 iron put on a depot, then one more iron used on it: the depot holds 17 and the hand is empty, as Create (`SharedDepotBlockMethods.onUse` gives back before placing) |
| A belt stack behind one that enters a depot (#27) | Not separately visible | One tick of follow-on movement; checked by create-fuzz (the three item cases match, 129 seeds changed to match, none newly differ) |
| A gearbox's and a split shaft's own speed (#28) | Pass | Motor east into a gearbox: the gearbox's saved speed is the incoming 16, the side shaft 16, the far shaft -16, the same signs as Create for that input (create-fuzz), and the same after reload |
| A crank's or valve's use saved and restored (#29) | Partly in game | A crank turned with ticks frozen saves `HandleState` with `InUse: 8` while turning at 32 (written only when it changes), and the world reloads without errors; the 8 ticks run out while the world loads, so the restore itself is checked by `crank_use_survives_cold_load`, `valve_use_survives_cold_load` and create-fuzz's reload cases |
| Saved network figures from the entity's cache (#33) | Pass | Motor and two shafts, one shaft removed, saved and reloaded: saved `Size` 1 on the motor, 3 then 2 on the shafts, the same after reload, exactly what Create saves for that input (create-fuzz: each entity's `networkSize` changes only when its network syncs) |
| Reloads keep depots' held items and network members (#30, #34) | Pass | A motor driving two shafts and a depot holding two diamonds (put on by the player), saved and reloaded: speeds 16, saved sizes 1 and 3, the depot still holding both diamonds, no errors; the sliding position and the transient member counts are checked by create-fuzz's reload cases |
| A loaded belt forms its controller before its first tick (#31) | Pass | A six-segment belt made with the connector, iron dropped on it, saved and reloaded: `BeltState` (controller, index, length 6) and speed 16 kept, no errors; item positions on the first tick after load are checked by create-fuzz's reload cases |
| Entity state published after every subsystem's tick (#32, #35) | Pass | A sequenced gearshift running its default turn, ticks frozen and stepped by 3: its saved `Timer` 3, 6, 9 and `InstructionProgress` 14.4, 28.8, 43.2 follow the live run each step (it was saved every 10 ticks); a depot filled by a belt is published after the belt phase, checked by create-fuzz's reload cases |
| A belt's saved inventory follows its items (#36) | Not separately visible | Belt items live in the column attachment, which `/data` can't show; checked by create-fuzz (the case matches: saved positions follow the moving items, published only when changed) |
| Loaded entities: sequencer timing and first-tick network enrolment (#37, #38) | Partly in game | A sequencer saved at tick 8 of its 21-tick turn reloads and ends its turn normally (the rest runs out while the world loads), with no errors; the continued timing and the enrolment order are checked by create-fuzz's reload cases, all matching |
| Fluid tanks split and reform as Create (#39, #40) | Pass | A 2x2x3 tank made with `/fill`, a lower corner broken: the upper 2x2x2 reforms as one tank (bottom at y+1, top at y+2) and the remaining lower block stands alone, as Create; window flags stay per member (create-fuzz) |
| Chain drives after a break, chain gearshift signal on load (#44, #48) | Pass | Three chain drives (start, middle, end), the middle one broken with ticks frozen: both ends are `part=none` after one tick, as `ChainDriveBlock.updateShape`; the saved signal on load is checked by create-fuzz's reload cases |
| Network caches of loaded entities (#43, #45) | Not separately visible | Cached network figures after a load (a ghost-only network, a handle expiring on its first tick); checked by create-fuzz (both cases match, 218 seeds changed to match); a world with a crank reloads without errors |
| Depots and belts tick in entity order; first empty-belt direction (#46, #47) | Pass | A 3-long belt at 16 rpm feeding a depot registered after it, ticks frozen and stepped: the arriving ingot is at `Pos` 0.125 on its first tick (it slid in the same tick, as `DepotBehaviour.tick` after the belt) and settles at 0.498; saved mid-slide at 0.219, it reloads and finishes its slide with no errors; the depot-first order and the empty belt's direction are checked by create-fuzz (both cases match, 49 seeds changed to match) |
| Fluid valve pointer: placed state and saves (#41) | Pass | A valve set with `enabled=true` and no rotation starts at `Pointer` 0 and is `enabled=false` after its first tick, as `FluidValveBlockEntity`'s constructor and `tick`; turned by a 16 rpm motor to 0.55, the motor removed (pointer stops at 0.6), saved and reloaded: `Pointer` still 0.6, the valve still shut, no errors; create-fuzz checks the reload case (matches, 19 seeds changed to match) |
| Interactions published when accepted (#42, #53) | Pass | Ticks frozen, a creative motor driving a shaft set from 16 to 96 rpm with a clipboard: the motor's and the shaft's saved `Speed` read 96 at once; saved and quit without a tick, the world reloads with both at 96 (before, the save kept 16); create-fuzz: 147 seeds of 0-1999 changed to match, none newly differ |
| A handle reloaded mid-use runs out as Create (#50, #54) | Pass | A copper valve handle on a shaft, used with ticks frozen: after 3 ticks `InUse` 4, network capacity 256; saved and reloaded, the use runs out and the shaft stops with no capacity left (before, 256 stayed); #54 was a create-fuzz driver bug (fixed there); create-fuzz: seeds 298, 314, 490, 506 changed to match, none newly differ |
| Tank reconnection and valve opening on the entity's tick (#51, #52) | Pass | A 2x2x2 tank from `/fill`, a lower corner broken with ticks frozen: one tick later the upper layer is one 2x2x1 tank and the lower blocks stand alone, as `removeController` → `updateConnectivity` on the next tick; a valve on a 16 rpm motor opens (`enabled=true`, `Pointer` 1.0) within a second, no errors; create-fuzz: seeds 182, 744, 1128, 1320, 1586, 1704 changed to match, none newly differ |
| Sequence, depot motion and generator updates across reloads (#56, #57, #58) | Pass | Ticks frozen: an item put on a depot is saved at once with `HeldItem` `Pos` 0.25 and, after a reload, finishes sliding to 0.498; a valve handle used is saved at once with `Sequence {Value 45, Run 0}` and `InUse` 7, and reloads without errors; #57 (facing motors reapplied before a reload) checked by create-fuzz; seeds 1322, 1338 changed to match, none newly differ |
| Directed speed modifiers along a chain (#55) | Pass | A creative motor (16 rpm) driving gearshift, drive, gearshift, drive, gearshift (axis z, chained along x): unpowered all 16; the first gearshift powered, the rest 32; both ends powered, 16 32 32 32 16; only the last powered, 16 16 16 16 8; no block breaks, no errors; which block a conflict destroys is checked by create-fuzz (the case matches; seeds 684, 700, 812, 828 changed to match) |
| Pending tank connectivity and network admission across reloads (#59, #60) | Pass | Ticks frozen, a player places a fluid tank on another: both stand alone (`top=true,bottom=true`) with connectivity pending; saved and reloaded, they form one 1x2 tank (`bottom=true,top=false` / `bottom=false,top=true`), as `Uninitialized` → `updateConnectivity`; network admission after an early reload checked by create-fuzz (both witnesses match, seeds 1256 and 1328 changed to match, none newly differ) |
| A valve handle recoloured mid-use keeps its source tree (#69) | Pass | A copper valve handle on a shaft, used (`InUse` 7, shaft 32 rpm), then dyed red with ticks frozen: it becomes `red_valve_handle`, keeps `InUse` 7 at 32 rpm, and the shaft's `Source` is still the handle; saved and reloaded, it stays red and comes to rest once the use runs out, no errors; the same-tick recolour and reload checked by create-fuzz (1386, 1402 changed to match, none newly differ) |
| Pipes connect to vanilla fluid targets (#67) | Pass | A fluid pipe placed by a player on the floor east of an empty cauldron becomes a straight east-west pipe (`east=true,west=true`, others false), as Create's connectivity to vanilla fluid targets; create-fuzz's witness matches; no seed changed status |
| Fluid machines in block-entity order; depot hold boundary (#65, #66) | Pass | A water bucket used on an item drain: the drain's tank reads 1000 of 1500 mB of water, no errors; the shared registration-order walk for drains, spouts, pumps and belts, the depot's held-item lock and drain turn timing are checked by create-fuzz (drain seeds 147 and others from 67 to 36 differing fields, none newly wrong; no seed changed status; pressure fields await #68) |
| Pipe connections with stored pressure (#61-#64, #68) | Pass | A creative motor drives a mechanical pump (facing east) through a cogwheel; a water source west of the pump through a pipe, a fluid tank east through a pipe: the pump's east connection saves `Pressure [0, 16]` with a flow in progress, and the tank fills 192 → 992 → 1000 mB of water within seconds while the source drains; saved and reloaded, the tank keeps 1000 mB; create-fuzz: 109 seeds of 0-1999 changed to match, none newly differ. Separate: with water placed in front of the pump's outlet the integrated server disconnects (also on 5dddd33, before this change), filed on its own |
| Drawn contents published only when they change (#70) | Pass | The test world that disconnected about 55 s after every load (a settled depot republishing its redraw marker every tick, 940 identical updates before the keep-alive timed out) stays connected past 120 s; the depot's `Shown` snapshot is unchanged between reads; a depot and a belt still redraw when diamonds are swapped for emeralds (agent's instance, 291 s connected) |
| Valve speed callbacks published before a save (#72) | Pass | Ticks frozen, a fluid valve set `enabled=true` beside a turning creative motor: after one tick its `Pointer` chases target 1.0 at 0.05; saved and reloaded it keeps target 1.0, reaches 1.0 and stays `enabled=true`, as Create's `onSpeedChanged` → `pointer.chase`; create-fuzz: both cases and seeds 7989, 7990, 7993, 10292-10297 match, no seed changed status in 0-1999 |
| Pipe pressure kept across a reload (#73) | Pass | Two mechanical pumps in series, each turned through a cogwheel by a creative motor, a pipe between: the pipe's connections hold `Pressure [0, 32]` / `[32, 0]`; saved and reloaded they read the same, and still the same 10 s later (before, a reload doubled them); create-fuzz: seeds 13810 and 17330 match, no seed changed status in 0-1999 |
| Sunrise nightly pin (2d81263) | Pass | Official nightly client, fresh world: a creative motor turns a shaft at 16 rpm, a belt carries a diamond onto a depot, a pump fills a fluid tank to 8000 mB, a valve opens (pointer 1); saved and reloaded, all four keep their state and the tank keeps filling |
| Clutch and gearshift placed beside power (#7) | Pass | Nightly game: a clutch and a gearshift placed by the player and by /setblock beside a powered block place `powered=true`; one set `powered=true` with no signal unpowers on its next tick; create-fuzz main 62f53ab: `fuzz 0 2000` 2000 matched, the 13 `powered` seeds of the 42c51d2 sweep fixed |
| Nightly APIs, blocks and world | Pass | Lava beside honey/chocolate (source → obsidian, flowing → limestone/scoria), by /setblock and bucket, kept on reload; drill and deployer breaks and a water wheel's material change play the destroy-block effect; symmetry wand mirrors fit fences and walls; wrench turns fit neighbours and survive reload; hand crank, valve handle, placard and factory gauge break when their support is removed, survive against fence collision in all four facings; factory gauge outlines kept on reload; requester placed by a deployer keeps its address; toolbox, backtank and roller placed facing south and east keep their states over two reloads; schematic export and print keep item frames and paintings |
| Nightly APIs, items, entities and client | Pass | Schematicannon shift-click sends a schematic, books and 64 gunpowder to slots 0, 2 and 4, kept on reload; deployer with a diamond sword hits a cow for 7 (full charge); cardboard sword hit stops a sprint; `/tick freeze` + `/tick step 5` keep a turning shaft at rest, `/tick unfreeze` resumes; fan pushes faster at 256 rpm; depot and belt draw stone 3D and diamonds flat; extendo grip pose with a block in the main hand; turning bearing, piston and clockwork bearing structures lit by the world around them; a bearing stopped mid-turn keeps its angle (43.2°) over a reload (fixed in 296b723). Not observable here (no audio device): bonk and fan pitch |
| A windmill's angle saved (#80) | Pass | Nightly game: a windmill (16 sails) turning at 2 rpm keeps its angle over two save/reloads (208° then 351°, on its 0.6°-a-tick line); taken apart after a reload its sails go back unturned, also with a glued drill; a mechanical bearing reversed 8 → −16 rpm rounds its angle to a whole degree (276.00012 → 276), and stopped in never-place mode it keeps −46° over a reload; create-fuzz `fuzz 0 2000` 2000 matched |
| Chain drives join and re-link in the block change (#94, #97, #98) | Pass | Nightly game: breaking a drive's chain partner re-links it with the drive above at once (start/end along y); a lone drive wrenched into line with a gearshift becomes x/end and the gearshift start in the same tick, both turning; gearshift, drive, gearshift placed by a player join as start, middle, end at once; breaking the middle drive leaves both ends `part=none`; all kept over a save and reload; create-fuzz (kgap-network) `fuzz 0 2000`: 54 seeds fixed, none newly differing, the six issue cases match |
| Generators keep their state over a reload (#89, #90, #91) | Pass | Nightly game (ed3ac19): a flowing water wheel (8 rpm, `FlowScore 1`, network 256/1), a large water wheel (4 rpm, network 512/1, 8 frame cells) and a steam engine on a 2×2 boiler with 4 kindled burners (64 rpm, network 16384/1, `EnginePower 1.0`) come back the same after save/quit/reload (the boiler's supply is re-sampled, as Create's); breaking a large wheel's frame corner with ticks frozen and stepped: the wheel goes the next tick, the four cells beside it the tick after, the corners the tick after that, as `WaterWheelStructuralBlock.updateShape`/`tick` decide; create-fuzz (kgap-generators) `fuzz 0 2000`: 2000 matched, 86 seeds fixed, none newly differing |
| A sneak-use with an item is the block's own use on cranks, valve handles and levers (#96) | Pass | Nightly game (ed3ac19): a hand crank, a valve handle and an analog lever each used with an empty hand, a shaft and an extendo grip (sneaking and not) and the wrench: sneaking with an item turns the crank and the valve backwards and lowers the lever, nothing is placed from the held stack, the wrench keeps its own use; states kept over a save and reload, clicks still work after it; create-fuzz `fuzz 0 2000`: 31 seeds fixed (the held-crank family), none newly differing |
| Bearings assemble on a speed change, not on a reload (#106) | Pass | Nightly game (ed3ac19): a mechanical bearing assembles when powered, comes apart by an empty-hand right-click (aimed off the side faces' value box, where Create puts it), and stays apart over a reload while still powered (before, every reload re-assembled what stood in front of it); assembled again by right-click; reloaded while turning it keeps `Rpm: 16` and comes apart; a windmill keeps `Rpm: 3` over a reload; a player-placed bearing and a glue box assemble; create-fuzz `fuzz 0 2000` 2000 matched |
| A wrench clicks an analog lever without sneaking (#111) | Pass | Nightly game (ed3ac19), the lever's level read from a redstone wire beside it: a standing wrench clicks it up (7 → 8 → 9), a sneaking wrench leaves it (7), an empty hand or a stick clicks up standing and down sneaking; the lever is never picked up; its level survives a save and reload (7, then 9); create-fuzz `fuzz 0 2000` 2000 matched |
| Sequenced gearshifts run from their scheduled block ticks (#99, #100) | Pass | Nightly game (ed3ac19): two sequenced gearshifts in a line powered by one `/fill`: the first starts (`state=1`, instruction 0), the second stays idle (`state=0`, `InstructionIndex -1`, `Duration -1`, `PrevPowered 1b`), as Create's `willTickThisTick` decides; a programmed gearshift run to its end, unpowered, saved, reloaded and repowered restarts its program (`state=1`, instruction 0, its far half turning); player placement and `/setblock` give the same state and data; create-fuzz (network inputs): the 31 `sequencer_pair` seeds fixed, none newly differing |
| Network size around reloads and between opposed motors (#95, #101) | Pass | Nightly game (520fc48): a shaft placed between two motors turning against each other breaks with its drop, and both networks keep ±16 rpm with their sources and size 2; a gearshift powered after a reload flips its output to -16 with the input at 16, and a relaunch with the power in place keeps `powered=true` and +16/+16/-16; create-fuzz `fuzz 0 2000` 2000 matched |
| Belt slicer follows BeltSlicer (#130, #131 except f2b, #132, #133) | Pass | Nightly game (520fc48): a belt shortened from its START and END with the wrench, lengthened and split in creative (the cut-off half stays still while the driven half carries its items) and joined again with the connector after a save and reload; a survival split is refused without a connector; create-fuzz `fuzz 0 2000` with main's driver unchanged from main |
| Belt tunnels, funnels, chutes, inventory and item handler (#134-#140) | Pass | Nightly game (520fc48): wrench-closed andesite and brass tunnel windows stay closed through 60 ticks and a neighbour change; breaking a segment takes its belt and four tunnels in one tick; a belt funnel fills a depot and the rest queue; a hopper inserts into a belt and stops when the segment is blocked; stacked chutes fill an empty depot and wait in the middle over a full one; items picked off a stopped belt are gone within 3 ticks; all kept across a save and reload; create-fuzz `fuzz 0 2000` fixes 21 seeds, none newly differing |
| A large water wheel's frame cell hands the sneak wrench to its wheel (#165) | Pass | Nightly game (520fc48): a sneak wrench on an edge frame cell takes the wheel into the inventory and the frame goes a moment later; a small wheel turned beside flowing water reads flow 0, speed 0 and keeps it across a relaunch; create-fuzz `fuzz 0 2000` 2000 matched |
| Sequenced gearshifts tick in block-entity order (#173) | Fuzz only | create-fuzz case and seeds 2356, 4788, 7220, 9652, 12084 match; not reproduced in game on `9425651` (see that smoke test, item 7) |
| Brass tunnels, funnels and the logistics tick order (#143-#149, #154) | Pass | Nightly game (`9425651`): see that smoke test, item 8; create-fuzz `fuzz 0 2000` fixes 26 seeds |
| Kinetic state saved and loaded (#10) | Pass | Two member-motor pairs keep their roles over two save/reload cycles; a world saved before #10 loads with both pairs intact and keeps them after saving again |

Known differences left: the category editor's inventory shows the inventory as it was at the last change made in
it, so items picked up while it is open appear after the next change (Create's menu syncs them at once). The game
dropped to the title screen ("End of stream") five times across three test sessions with no panic or crash report;
none reproduced.

## Potato projectile on `9425651`

`tools/check-potato-projectile.py` passed with the stock native package, the signed SDK, and the verified Create jar. A potato took a pig from 10 to 5 health and consumed one round; with no backtank, the cannon's existing wear stayed unchanged (see `API_GAPS.md`). A shallow shot planted one crop. An offhand cake took a pig to 2 health and used only the cake.

The disposable fixture checks ten cases. The join callback sees initialized ammo. A join veto keeps the dual-wield turn, and changing the selected slot at join leaves both the cannon and main-hand ammo unspent. Changing it on the ammo debit leaves the pickaxe alone; that callback sees the turn marker on the original cannon and four air already taken from the backtank. A sky shot keeps flying when `clip` gives no answer. A hit from an absent shooter has the shot's direct source but no causing entity; a second shot whose shooter returns before impact has both. Flight keeps the same shot and owner UUIDs on reopen and resumes at the independently calculated next position and velocity. Two in-game screenshots from opposite oblique angles show the face of the synced potato, rather than its edge. A sticky cake drops one round into the world with the inventory full, follows its target one block sideways and hits a second pig after reopen without recovering another round. Both the full and partially vetoed sweet-berry volleys hit on their first step, spend one berry and recover at most one, on the first admitted shot.

To reproduce on Linux, set `GAME`, `CTL`, `RESOURCES` and `JARS` to absolute paths for the signed Nightly client and matching control tool, a private prepared resource tree, and the verified jar directory. From the repository root:

```sh
(cd create && xvfb-run -a cargo sunrise-mod run --game "$GAME" --resources "$RESOURCES" --jars "$JARS" -- --frames 1)
xvfb-run -a python3 tools/check-potato-projectile.py --ctl "$CTL" \
  --game create/target/sunrise-mod/run/app/sunrise-client --resources "$RESOURCES" \
  --jars "$JARS" --scratch target/potato-smoke
```

In a **disposable checkout**, apply `git apply tools/fixtures/potato-projectile.patch`, repeat the staging command with that checkout, and append `--fixture` to the test (or `--fixture --case flight` for the two billboard screenshots). Do not ship the instrumented build or publish the screenshots. Dedicated multiplayer, a free camera and flight prediction were not checked.

## Issue #459: clutch and gearshift power in game on Dev `ba1f24e` (branch `fix/clutch-power`)

Built with launcher 1.3.7 `native-build` against `dev-2026-11-26-ba1f24e`, a fresh creative world, driven by `sunrise-ctl`:
a creative motor, a shaft, a clutch (and beside it a gearshift), a shaft and a cog, each with a lever on top flipped by the
player. Speeds read back with `/data get` right after each click; a temporary debug log (removed before the build below)
showed the clutch's state write delivered inside the neighbour change and the re-attach in the next tick's block ticks.

| Check | Result | Evidence |
|---|---|---|
| Clutch powered | Pass | The cog reads 0 rpm right after the click and stands still across frames |
| Clutch unpowered | Pass | The cog reads 16 rpm right after the click and turns |
| Gearshift powered and unpowered | Pass | The cog reads −16 rpm, then 16 rpm, right after each click |
| Save and reload | Pass | Powered clutch and gearshift reload as they were (0 and −16 rpm); after it, each still follows its lever at once |

## Fixes #227-#234 in game on `9425651` (main `11c43ca`)

Built with `sunrise-launcher native-build` against `nightly-2026-11-20-9425651`, a fresh creative world, driven by
`sunrise-ctl`, read back with `/data get`, `/tick freeze` and `step`, and the entity list. #228 is above; #230, #232 and
#233 change only the fuzzer and docs.

| PR | Item | Result | Evidence |
|---|---|---|---|
| #227 | Tunnel placement | Pass | An andesite tunnel is refused on stone and on an upward belt segment; on a flat belt, with ticks frozen, the segment is `casing=true` at once, saved `Casing: "andesite"`, kept over a reload |
| #227 | Brass tunnel group | Pass | Two brass tunnels on side-by-side belts placed with ticks frozen save `ConnectedRight`/`ConnectedLeft` at once; saved and reloaded before a tick, both kept |
| #227 | Lost side's filter | Pass | A depot beside the belt opens the tunnel `t_left`; breaking it shapes the tunnel `straight`: a diamond side filter goes, a `create:filter` one drops as an item |
| #227 | Funnel filter change | Pass | A brass funnel on a chest with `TransferCooldown` 400, its filter clicked to cobblestone by the player: 380 after 20 ticks, the chest untouched until it ran out |
| #227 | Live countdowns over a reload | Pass | Ticks frozen: funnel `TransferCooldown` 336, burner `Remaining` 1566, drain `ProcessingTicks` 8 (20 → 8 as it drained a bucket) saved; after the reload's 13 ticks 323 and 1553, the drain done with 1000 mB |
| #227 | Fan after a reload | Pass | An ingot in front of a 16 rpm fan reloads moving at 0.021 a tick and keeps being pushed |
| #227 | Depot to a pulling funnel | Pass | A belt-fed depot under a pulling brass belt funnel: the gold slides 0.125, 0.219, 0.289 … 0.45 and is in the chest on the 9th tick, still sliding. A spout above could not be filled by `/data merge` or a bucket, so the order against it was not seen |
| #227 | Slicer at the end | Pass | Redstone on the end segment of a 16 rpm belt, the end cut off with the wrench: thrown at (−0.125, 0.125), the belt's way |
| #227 | Ejector nudge | Pass | A gravity-free stick inside an ejector's block rises 151.5 → 151.625 as a landing ingot activates it; the ingot launches the next tick |
| #231 | Pump into a junction over a tank | Pass | Cauldron, pipe, pump, pipe, junction beside a tank, pipe (the fuzz case's layout): the tank fills 80 → 656 → 1000 mB; reloaded 8 mB into a refill, it goes on 2144 → 2496 → 2992 |
| #234 | Hopper into millstone, crusher, saws | Pass | Wheat milled to flour and seeds; dirt is taken too (`API_GAPS.md`). Crusher wheels turning down take one cobblestone at a time, 3 gravel out below (turning up, results are shot up into the hopper and crushed again, as Java). An upward saw takes one log at a time and throws stripped logs; an east-facing saw takes one and holds it |
| #234 | Breaking a saw or crusher | Pass | The east-facing saw drops its cobblestone in its block; a wheel broken mid-crush drops the controller's cobblestone |
| #234 | Reload mid-process | Fail | An upward saw reloaded mid-cut keeps its log while turning at −16 and never cuts it: `saw_turn` is never called for it (a temporary debug log; a saw filled after the load is called every tick). Repro: saw `facing=up` driven at 16, a hopper above with one oak log, save and quit within 2 s, relaunch. The crusher finished across a reload |
| — | Millstone progress over a reload | Fail, not from these merges | 104 of 150 ticks done at the save, the flour came about 155 ticks after it: the port saves no millstone `Timer` (`MillstoneBlockEntity.write`); `millstone.rs` is unchanged by #227-#234 |
| — | Hopper into a depot | Fail, not from these merges | The stack lands in slot 0 but the depot never holds it (no `HeldItem`, not drawn, a pulling funnel leaves it): at the commit `depot_contents_changed` reads slot 0 empty (a temporary debug log); unchanged since `b7b000d` |

## Fixes #203-#224 in game on `9425651` (main `c6f9470`)

Built with `sunrise-launcher native-build` against `nightly-2026-11-20-9425651`, a fresh creative world (survival where
noted), driven by `sunrise-ctl`, read back with `/data get`, screenshots and the player's state.

| PR | Item | Result | Evidence |
|---|---|---|---|
| #203 | Spout fill across a reload | Pass | Ticks frozen mid-fill at `ProcessingTicks` 16 (started tick 354), saved and reloaded: the next fill started at tick 375, so the first ran its 20 ticks, not restarted; all four bottles filled |
| #203 | Press over a depot | Pass | Three iron pressed one at a time into three sheets, held at `Pos` 0.5 |
| #206 | Ejector incoming stacks | Pass | Redstone-held ejector turning at 16 holding 5 iron, a hopper above, ticks stepped: each arrival sits in `Incoming` from `Pos` 0.125 to the centre, then joins (5, 6, 7 … 10) |
| #208 | Rest of a pressed belt stack | Pass | Four iron on a belt under a press all became sheets and moved on to the end depot |
| #208 | Funnel cooldown across a reload | Pass | `TransferCooldown` 400 set with `/data merge`, saved and reloaded: the next extraction came 14-20 s later (8 ticks without the saved cooldown) |
| #208, #209 | Brass tunnel targets and clicks | Pass | Two grouped tunnels: holding 16 iron it saved `Targets` for both; a standing wrench click took the 16 into the inventory, `shape=straight` kept; targets and shape kept over a reload |
| #210 | Fan progress cleared by a fill | Pass | A glass bottle on a depot in a blasting current (`FanProcessingTime` 111 and falling), filled by the spout: the water bottle restarted at 150 |
| #214 | Interfaces on a bearing | Pass | A glued arm with an interface and a chest docks once a turn with a stationary interface; a chute above put 128 cobblestone into the arm's chest, and the arm kept turning. Not tried on a cart |
| #215 | Standing on and riding structures | Fail | Stood on a turning bearing and on a cart (after a reload). A piston lift (2 poles, 16 rpm) carried the player up 152.0 → 153.875, then pushed them off sideways as it stopped: the rider is 1/8 below the top when the blocks are placed, and Create's `moveCollidedEntitiesOnDisassembly` (`AbstractContraptionEntity.java:690`) has no port. A cart assembled at rest left its structure and collider at the assembler when pushed |
| #216 | Belt lengthening | Pass | A 5-long belt driven at its end, lengthened at its start in creative: the motor and the end save size 6, the new segment 7; middle segments 6 to 3 in chain order (checked by create-fuzz) |
| #217 | Copycat friction and light | Fail | Sticks slide the same 1.3 blocks on ice copycat steps and empty ones (7.8 on ice). The friction hook gets no block entity data, so it reads air. A glowstone copycat made by a player gives block light 0 until a reload (15 after) |
| #217 | Deployer harvest | Pass | Punching stone two blocks ahead: a stick leaves it, an iron pickaxe breaks it and drops cobblestone |
| #217 | Diving helmet and boots | Pass | Survival, under water with a backtank holding `create:backtank_air` 900: air held at 300 for 15 s while the tank went 897 → 884. Boots sink at −0.21 per tick, −0.025 without |
| #217 | Coupled carts | Not tried | `sunrise-ctl` can't target minecarts |
| #218 | Boots on a sloped belt | Pass | 5-long upward belt: carried with no boots and with cardboard boots, not carried with diving boots |
| #218 | Toolbox fed by a hopper | Pass | Stone, dirt and a shulker box: stone to slot 0, dirt to slot 4, the shulker box stays |
| #219 | Basin recipes | Pass | Pressed: 4 honey bottles to a honey block and 4 glass bottles (slots 9, 10); 18 nuggets to 2 ingots |
| #220 | Filter screen | Pass | A ghost slot copies one diamond and the cursor keeps 5; shift-click fills the next ghost slot; clicking the held filter does nothing; deny saved; all kept over a reload |
| #220 | Campfire smoke on a cart | Fail | A lit campfire on an assembled minecart contraption, moving and stopped, before and after a reload: no smoke |
| #221 | Old world migration | Pass | A world saved on `7b4c440` (motor 64 rpm, depot 5 diamonds, tank 2000 mB water, glowstone copycat, basin 1 iron) opened with all of it in entity data (`create:fields`), the same after a second reload; light 15 at the copycat |
| #221 | `/data merge` | Pass | Reached a spout (`SpoutTank`), a funnel (`TransferCooldown`), a motor (`ScrollValue`, applied as Create's `read` does: the next change) and copycats |
| #221 | Placing with data | Fail | A brass funnel with `Filter` diamond filters at once, but its record has no `Filter` and after a reload it lets dirt through. A blaze burner with `BurnerState` places smouldering |
| #222 | Drops from broken blocks | Pass | Survival: an andesite casing broken by hand drops nothing; with an iron pickaxe it drops itself |
| #222 | Belt eject | Pass | Items off the end of a running belt with no receiver land just past its end (x −1.29) |
| #224 | Steam engine across a reload | Pass | 2×2 boiler, kindled burner, pump supply 48: engine at −64, capacity 16384; saved and reloaded the same, `Remaining` fuel 1387 → 1362 |

The four failures above were fixed in #228 and tried again in game on `9425651`, on a clean build of that branch:

| PR | Item | Result | Evidence |
|---|---|---|---|
| #228 | Piston lift rider | Pass | The same lift: the rider stays on the plank at y 154.0 when it stops (`moveCollidedEntitiesOnDisassembly`); nearby items and carts untouched |
| #228 | Copycat friction | Pass | A stick slides 7.8 blocks on ice copycat steps, 1.3 on empty ones; both sides read `minecraft:ice`. Light: the server answers 15 at once; the client shows it after a chunk resend (API_GAPS) |
| #228 | Campfire smoke on a cart | Pass | `campfire_cosy_smoke` at rest, rising from the moving campfire, and after a reload; a planks cart gets its collider boxes |
| #228 | Placing with data | Pass | The funnel with `Filter` diamond passes only diamonds from its first tick, keeps `Filter` and still holds back dirt after a reload; the burner places `kindled` with `BurnerState` read |

## In-game smoke test on `9425651` (main `684e89b`)

Built with `sunrise-launcher native-build` against `nightly-2026-11-20-9425651`, resources prepared by that build's
`sunrise-prepare` (output format 5; the format-4 resources crash its client with `missing field 'build'`), a fresh
creative world, driven by `sunrise-ctl`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | Creative motor turning shafts | Pass | 16 rpm on both shafts; motor `Speed: 16.0f`, capacity 262144 |
| 2 | Belt carrying a diamond onto a depot | Pass | 5-long belt made with the connector by a player; the depot holds the diamond after about 4 s |
| 3 | Pump filling a tank | Pass | 8 mB per tick from a pool, 2288 → 3448 mB, then full; a single source gives 1000 mB and becomes air; a bucket puts 1000 mB in; with air ahead the pump places a source |
| 4 | Fluid valve opened | Pass | Pointer `Value: 1.0f`, `enabled=true` |
| 5 | Bearing and windmill | Pass | 4 glued planks turn at 16 rpm; a 24-sail windmill at 3 rpm, 1536 SU |
| 6 | Player placement and breaking | Pass | Shaft (`axis=x`), gearbox (`axis=y`) and cogwheel (`axis=z`) placed against turning blocks turn at 16 rpm; broken in 1-2 ticks with the neighbour still turning; placed again and turning |
| 7 | Sequenced gearshifts saved at a program's last tick (#173) | Not reproduced | After a relaunch every block read 0 rpm and 0 SU, the second gearshift with no network. Java's 256 SU needs the run to end on the reloaded tick; here about 21 ticks passed before the first read and the crank may have stopped before the save. The fuzz case for #173 matches |
| 8 | Brass tunnels and funnels (#143-#149, #154) | Pass | Split, round robin and synchronize each delivered in Create's order to three depots; a tunnel replaced in a synchronizing group took its mode; a belt funnel pushed a chest onto a belt and waited when it backed up; a funnel over a depot pushed one ingot and kept the rest; a pulling funnel took a depot's item into a chest |
| 9 | Save, quit, relaunch | Pass | Speeds, depot items, valve, bearing and windmill (still turning), tunnel modes and funnel shapes kept, and all went on working; the tank went on filling |

Game log: no mod errors or crash reports once the resources matched the build. Unconfirmed: a sneak-placed funnel came
out extracting (Create's `FunnelBlock.getStateForPlacement` makes it non-extracting, as the port's placement does);
whether `ctl place` sent the sneak was not checked.

## In-game smoke test on `520fc48` (main `6373106`)

Built with `sunrise-launcher native-build` (launcher 1.1.1; 1.0.1 rejects the scaffolding data's
`context_collision` field) against `nightly-2026-11-19-520fc48`, a fresh creative world, driven by `sunrise-ctl`.

| # | Item | Result | Evidence |
|---|---|---|---|
| 1 | Creative motor turning a shaft | Pass | `create_debug speed`: 16 rpm, stress 0 / 262144 su; motor and shaft `Speed: 16.0f` |
| 2 | Belt carrying a diamond onto a depot | Pass | 5-long belt at -16 rpm; depot `Items: [{count: 1, id: "minecraft:diamond"}]` |
| 3 | Mechanical pump filling a tank | Pass | One source: 1000 mB; refilling pool: 48 → 544 → 1048 → 1544 → 2040 → 2544 mB at 3 s intervals, then 8000 (full) |
| 4 | Fluid valve opened | Pass | Closed: tank 0 for 8 s; driven at 16 rpm: `Pointer` value 1.0, `enabled=true`, tank 824 → 2302 mB |
| 5 | Bearing and windmill | Pass | Super-glued planks assembled at 16 rpm; 8-sail windmill at 1 rpm, 512 su; both seen turning |
| 6 | Player placement and breaking | Pass | Shaft, cogwheel, gearbox and side shaft placed against blocks turn at 16 rpm; breaking the cogwheel stops the gearbox, re-placing restarts it |
| 7 | Save, quit, relaunch | Pass | All 14 speeds read back the same; depot keeps its diamond and takes the next once emptied; tanks keep 1000/8000 mB, a two-high tank goes on filling; bearing (`Angle: 48.0f`) and windmill keep turning |

Game log: no panics, crash reports or Create errors.

## Issue #17: declared-property defaults only (2026-11-17)

Branch `fix/issue-17-declared`, based on `f4a7f18`, leaves the held `fix/issue-17`
branch at `681df08`. Only properties declared by a block take their default from
Create's runtime measurement. The measurement is byte-identical to the one documented
in `41e60e4`: create-fuzz's server writes `work/default-states.json` at startup.
Main's existing partial `TEMPLATE_PROPERTIES` table and lookup are unchanged, and every
emitted override for its known inherited properties was compared against main: no changes.
No vanilla-report extract or new template facts are included.

Two exact pending lists contain one reason per block/property pair, each awaiting the
owner's template-data decision: **975 unlisted properties across 263 blocks**, and
**9 differing inherited defaults across 9 blocks**. The first includes the previously
identified 61 modelling omissions and properties the partial table cannot resolve.
These lists do not emit defaults or change main's inherited-property handling.

Default keys must exist among a block's declarations or main's table. Shape references
are checked there too, with explicitly tracked unresolved Create runtime properties
remaining pending. Spout, turntable and frogport shapes are constant as their Java
`getShape` methods specify; they need no artificial state selector.

- Rust 1.99.1 formatting and Clippy (`--all-targets -- -D warnings`) pass for engine
  and generator; generator Clippy/tests use `--locked`.
- All 691 engine tests and 49 generator tests pass, including both asset licence checks.
- The chain placement regression fails with main's old declarations; the property-key
  regression rejects the held branch's invalid pillar defaults; the domain-order
  regression fails when declared defaults revert to first-value selection. All pass
  with the narrower fix.
- Issue #17's shrunk case matches Java, including all checkpoints. The current fuzzer
  was copied to scratch, with its hardcoded chain default replaced by the generated
  declaration's value. Shared create-fuzz and its server were not edited or restarted.
  The full seed sweep was not repeated for this narrower follow-up.
- `hz_rebuild` succeeded. With no live non-zombie game process present, `FRESH=1
  hz_launch t17b` reached `screen=playing`, joined the local world and advanced to tick 19.
  No new crash report appeared during launch or after `hz_quit`. The tested declarations
  match the final generated declarations exactly.
