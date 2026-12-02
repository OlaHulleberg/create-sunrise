#!/usr/bin/env python3
"""Splits create/src/engine/src/trains.rs into the trains/ module, one file per Create concern.

Run once from the repository root; the output was committed and trains.rs is gone, so the script
is kept only as the record of where each item went. It cuts by item and writes each piece verbatim
(an item's doc comment and attributes with it, `impl Train`, `impl Railway` and `impl TrainOnTrack`
member by member, the tests one by one). It adds only the module docs, the `#[cfg(test)] mod tests`
wrappers and mod.rs; imports and visibility are fixed by hand in the commit after.
"""

import re
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "create/src/engine/src"
OLD = SRC / "trains.rs"
NEW = SRC / "trains"

# file -> (module doc, Create classes it follows)
FILES = {
    "geometry": "Vector helpers the train code shares (Create's `Vec3` operations).",
    "train": (
        "The train and its tick (`Train`, `Train.tick`, `Train.getNavigationPenalty`): its wheel points on the\n"
        "//! graph, its speed, what it was assembled facing and its schedule."
    ),
    "carriage": (
        "A train's carriages and their bogeys (`Carriage`, `CarriageBogey`, `AbstractBogeyBlock`): how the\n"
        "//! wheel points move together (`Carriage.travel`) and where each carriage and bogey stands."
    ),
    "dimensional": (
        "A carriage in each level it is in (`Carriage.DimensionalCarriageEntity`): its anchors, the portal it\n"
        "//! crosses by, what of it shows (`CarriageContraptionEntity` cutoffs) and who rides it."
    ),
    "navigation": (
        "Path search and driving to a station (`Navigation`, `Train.Penalties`, `TravellingPoint`'s junction\n"
        "//! choices): the search, the signal scout, the nearest station a driver may approach."
    ),
    "signals": (
        "Signals (`SignalBoundary`, `SignalEdgeGroup`, `SignalBlockEntity.SignalState`): which sections are\n"
        "//! held, each boundary side's state and the light of its blocks."
    ),
    "observers": "Track observers (`TrackObserver`, `TrackObserverBlockEntity`).",
    "assembly": (
        "Assembling a train at a station (`StationBlockEntity.assemble`, `AssemblyException`,\n"
        "//! `CarriageContraption.assemble`)."
    ),
    "relocate": "Putting a derailed train back on the track (`TrainRelocator`).",
    "collision": "Trains meeting (`Train.collideWithOtherTrains`, `Train.findCollidingTrain`, `VecHelper`).",
    "motion": (
        "A train's motion as clients get it (`TrainPacket`, `CarriageContraptionEntity`'s synced position and\n"
        "//! rotation): the poses, their message, when to send them."
    ),
    "controls": (
        "A player's hold on a train (`CarriageContraptionEntity.control`, `ControlsServerHandler`,\n"
        "//! `manualTrainSpeedModifier`)."
    ),
    "railway": (
        "The railway (`GlobalRailwayManager`): the track, stations and signals the world has, the graph built\n"
        "//! from them, its trains and the tick that runs them."
    ),
    "saved": "What a railway and its trains save (`RailwaySavedData`, `Train.write`, `GlobalStation.write`).",
}

TOP = {
    "geometry": "sub add scale mid length distance distance_between unit",
    "train": "TOP_SPEED TURN_TOP_SPEED ACCELERATION Placed Train Run CarBlocks TrainOnTrack",
    "carriage": "BogeySize CarriageShape WHEEL_SPACING",
    "dimensional": "Dimensional LocalRange block_coord bogey_coord",
    "navigation": (
        "Nav Found STATION STATION_WITH_TRAIN IDLE_TRAIN ARRIVING_TRAIN WAITING_TRAIN ANY_TRAIN RED_SIGNAL "
        "REDSTONE_RED_SIGNAL Frontier SearchContext signal_penalty search Scouted slows follow steer Control"
    ),
    "signals": "Occupancy SignalState LIGHT_DARK LIGHT_RED LIGHT_BLINK SignalBlock",
    "observers": "OBSERVER_KEEP_ALIVE ObserverBlock",
    "assembly": "MAX_ASSEMBLY_LENGTH MAX_BOGEY_COUNT AssemblyError Structure Layout layout",
    "collision": "intersect_xz intersect_sphere stretch_hit Crash",
    "motion": (
        "Event CURVE_UPDATE_TICKS CHANNEL SIGNAL_CHANNEL yaw_pitch Pose CarPose Motion HEADINGS "
        "MAX_SENT_BLOCKS put_pose get_pose"
    ),
    "controls": "Manual MANUAL_SPEED",
    "railway": "DEFAULT_STATION_NAME Railway",
    "saved": "SavedStation SavedMotion",
}

# Members of the types whose impls are cut member by member: (type, method) -> file.
MEMBERS = {
    "Train": {
        "train": "on_bogeys remember bind leading can_disassemble travel passed tick crash",
        "carriage": (
            "anchor last_bogey ends carriage_pose carriage_ends bogey_pose bogey_dim bogey_stress ends_dim "
            "anchor_diff carriage_travel"
        ),
        "dimensional": (
            "level_pose level_bogey_pose level_range rider_leaves across_to in_levels "
            "present_in_multiple_dimensions manage manage_entities dimensional lifted_anchor update_anchors "
            "pivoted find_pivot"
        ),
        "navigation": "scout reserve_chain find_path start",
        "assembly": "assembled",
        "relocate": "relocated relocation relocate",
        "controls": "drive",
    },
    "TrainOnTrack": {
        "train": "navigation_penalty position level",
        "motion": "motion due",
    },
    "Railway": {
        "railway": (
            "set_track set_portal add_station remove next_id curves_changed present_in homed_in ensure "
            "station_index matching idle tick"
        ),
        "signals": "add_signal set_signal_target refresh_forced tick_signal_states",
        "observers": "add_observer set_observer_filtered occupy_observers tick_observers",
        "saved": "saved_stations load_stations trains_to_save load_trains",
        "navigation": "navigate nearest_approachable",
        "collision": "collide",
        "controls": "drive start_controlling release control",
    },
}

# Tests by the file whose code they exercise; helpers used by more than one file go to test_support.
TESTS = {
    "signals": (
        "a_signal_state_gives_both_its_indicator_and_its_nixie_lights a_signal_only_lets_trains_through_from_its_side "
        "redstone_holds_a_signal_red signals_without_trains_work_once_per_change a_cross_signal_waits_for_its_whole_chain "
        "a_train_reserves_the_section_it_is_about_to_enter signalled search_from"
    ),
    "saved": "a_saved_trains_motion_reads_back_as_written",
    "train": (
        "a_train_runs_the_curve_to_a_station_and_stops_there a_long_straight_run_reaches_top_speed "
        "a_train_runs_over_a_portal_link_into_the_other_level_at_its_speed"
    ),
    "navigation": (
        "pathfinding_takes_the_branch_that_leads_to_the_station a_train_waits_before_a_signal_whose_section_is_held "
        "a_train_finds_a_station_beyond_a_portal_and_stops_there"
    ),
    "railway": (
        "a_scheduled_train_shuttles_between_stations trains_are_found_again_when_the_graph_is_built_anew "
        "removing_a_portal_track_names_the_track_it_was_bound_to"
    ),
    "motion": "a_motion_carries_which_bogeys_each_carriage_stands_on clients_get_the_pose_and_its_turn_on_a_curve",
    "assembly": "a_station_assembles_carriages_by_create_s_rules",
    "carriage": "carriages_follow_a_curve_without_drifting_apart a_bogey_over_a_portal_is_in_no_level_and_is_not_stressed",
    "collision": (
        "trains_meeting_head_on_crash_and_stop trains_at_the_same_coordinates_of_two_levels_do_not_crash "
        "trains_meeting_beyond_a_portal_crash_in_the_level_they_meet_in"
    ),
    "dimensional": (
        "in_level straddling_train near a_carriage_over_a_portal_is_in_both_levels_with_its_anchors_beyond_the_portal "
        "a_level_a_carriage_has_left_is_dropped_after_a_few_ticks a_level_with_no_display_yet_is_dropped_at_once "
        "the_blocks_a_cutoff_hides_are_those_outside_it_and_on_its_seam a_range_holds_its_ends_which_a_cutoff_hides "
        "a_rider_leaves_a_level_whose_range_no_longer_holds_its_seat_for_the_other_level "
        "a_range_that_changed_is_told_only_for_the_tick_it_changed_in "
        "a_block_is_along_the_carriage_by_the_way_its_train_faced_and_a_bogey_by_create_s_sign "
        "a_carriage_over_a_portal_has_a_pose_in_each_level_it_is_in a_carriage_in_two_levels_cannot_go_on_over_a_second_portal"
    ),
    "controls": (
        "controls_drive_and_steer_a_train_by_hand the_hud_s_throttle_caps_the_speed_by_hand "
        "a_player_s_keys_drive_the_train_as_create_s_controls"
    ),
    "relocate": "a_train_relocates_onto_a_track_facing_the_look",
    "observers": "an_observer_is_lit_while_a_train_passes_over_it a_train_assembled_over_an_observer_lights_it",
}
SUPPORT = "UP at line l_shape l_curves assemble straight structure three_carriage_layout push portal_railway"

ITEM = re.compile(r"^(?:pub(?:\([a-z]+\))? )?(fn|struct|enum|const|static|type|trait|impl|mod|use)\b ?(.*)")
NAME = re.compile(r"(\w+)")


def table(spec):
    out = {}
    for file, names in spec.items():
        for n in names.split():
            assert n not in out, f"{n} mapped twice"
            out[n] = file
    return out


def read_chunks(lines, i, end, indent):
    """The items from `i` to `end` at `indent` spaces: (first line, head line, last line)."""
    pad = " " * indent
    out = []
    while i < end:
        if not lines[i].strip():
            i += 1
            continue
        first = i
        while lines[i].startswith(pad + "///") or lines[i].startswith(pad + "#["):
            i += 1
        head = i
        last = i
        if not (lines[i].rstrip().endswith(";") or lines[i].rstrip().endswith("{}")):
            while lines[last] not in (pad + "}", pad + "};"):
                last += 1
        out.append((first, head, last))
        i = last + 1
    return out


def item_name(head):
    kind, rest = ITEM.match(head.strip()).groups()
    return kind, rest


def impl_target(rest):
    after = rest.split("{")[0]
    if " for " in after:
        after = after.split(" for ", 1)[1]
    return NAME.findall(after)[0]


def main():
    lines = OLD.read_text().split("\n")
    assert lines.pop() == ""
    module_doc = []
    i = 0
    while lines[i].startswith("//!"):
        module_doc.append(lines[i])
        i += 1

    top = table(TOP)
    tests = table(TESTS)
    support = set(SUPPORT.split())
    members = {t: table(m) for t, m in MEMBERS.items()}

    blocks = defaultdict(list)  # file -> (source line, text)
    member_blocks = defaultdict(lambda: defaultdict(list))  # file -> type -> [(line, text)]
    placed = set()
    tests_chunk = None

    for first, head, last in read_chunks(lines, i, len(lines), 0):
        kind, rest = item_name(lines[head])
        if kind == "use":
            continue
        if kind == "mod":
            assert rest.startswith("tests")
            tests_chunk = (head, last)
            continue
        if kind == "impl":
            target = impl_target(rest)
            if target in members:
                for mfirst, mhead, mlast in read_chunks(lines, head + 1, last, 4):
                    name = NAME.search(item_name(lines[mhead])[1]).group(1)
                    file = members[target][name]
                    placed.add((target, name))
                    member_blocks[file][target].append((mfirst, "\n".join(lines[mfirst : mlast + 1])))
                continue
            name = target
        else:
            name = NAME.match(rest).group(1)
        placed.add(name)
        blocks[top[name]].append((first, "\n".join(lines[first : last + 1])))

    wanted = set(top) | {(t, n) for t, m in members.items() for n in m}
    assert placed == wanted, f"unplaced {wanted - placed}, unmapped {placed - wanted}"

    head, last = tests_chunk
    test_uses = [l for l in lines[head : last + 1] if l.startswith("    use ") and "super" not in l]
    test_blocks = defaultdict(list)
    support_blocks = []
    placed_tests = set()
    for mfirst, mhead, mlast in read_chunks(lines, head + 1, last, 4):
        kind, rest = item_name(lines[mhead])
        if kind == "use":
            continue
        name = NAME.match(rest).group(1)
        text = "\n".join(lines[mfirst : mlast + 1])
        placed_tests.add(name)
        if name in support:
            support_blocks.append(text)
        else:
            test_blocks[tests[name]].append(text)
    assert placed_tests == set(tests) | support, "tests"

    NEW.mkdir(exist_ok=True)
    for file, doc in FILES.items():
        items = list(blocks[file])
        for target, ms in member_blocks[file].items():
            body = "\n\n".join(t for _, t in ms)
            items.append((ms[0][0], f"impl {target} {{\n{body}\n}}"))
        text = "\n\n".join(t for _, t in sorted(items))
        out = f"//! {doc}\n\n{text}\n"
        if file in test_blocks:
            body = "\n\n".join(test_blocks[file])
            uses = "\n".join(test_uses)
            out += f"\n#[cfg(test)]\nmod tests {{\n    use super::*;\n{uses}\n\n{body}\n}}\n"
        (NEW / f"{file}.rs").write_text(out)

    dedented = "\n\n".join(
        "\n".join(l[4:] if l.startswith("    ") else l for l in t.split("\n")) for t in support_blocks
    )
    (NEW / "test_support.rs").write_text(
        "//! Railways the train tests build and the helpers that put trains on them.\n\n" + dedented + "\n"
    )

    mods = sorted(FILES)
    mod_rs = "\n".join(module_doc) + "\n\n"
    mod_rs += "".join(f"mod {m};\n" for m in mods)
    mod_rs += "#[cfg(test)]\nmod test_support;\n\n"
    # A module with no free item (only impls and tests) has nothing to re-export; geometry is private.
    mod_rs += "".join(f"pub use {m}::*;\n" for m in mods if blocks[m] and m != "geometry")
    (NEW / "mod.rs").write_text(mod_rs)
    OLD.unlink()


if __name__ == "__main__":
    sys.exit(main())
