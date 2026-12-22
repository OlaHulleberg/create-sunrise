//! Gives back what the hands of riding deployers lost in a world saved by an older version
//! ([`create_engine::lost_hands`]). What a structure carries is marked as it is saved, so what an
//! older version saved is told apart, and the world remembers whether that version lost hands: a
//! structure in a column nobody comes to is read many versions later.

use crate::glue::logistics::items;
use crate::glue::processing;
use crate::glue::world_data;
use crate::platform::{Compound, ModMismatchEvent, ServerHost, Tag};
use create_engine::deployer::{Deployer, Stack};
use create_engine::lost_hands::world_lost_hands;
use std::sync::Mutex;

const FILE: &str = "lost_hands.nbt";
const LOST: &str = "Lost";
/// Marks what a structure carries as saved by a version that rides such a hand whole.
const WHOLE: &str = "whole";

/// The version the world was saved by, when it isn't this one: the hook can come on another
/// thread than the world's.
static SAVED_BY: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct World {
    lost: bool,
    kept: bool,
}

thread_local! {
    static WORLD: std::cell::Cell<Option<World>> = const { std::cell::Cell::new(None) };
}

/// The versions a world being opened was saved by.
pub(crate) fn mod_mismatch(event: &ModMismatchEvent<'_>) {
    let version = event.mismatches.iter().find(|m| m.mod_id == "create");
    if let Ok(mut saved_by) = SAVED_BY.lock() {
        *saved_by = version.map(|m| m.saved_version.to_string());
    }
}

/// The open world, read once. None while it can't be told, and nothing is given back then.
fn world(host: &dyn ServerHost) -> Option<World> {
    if let Some(world) = WORLD.get() {
        return Some(world);
    }
    let file = match world_data::read_file(host, FILE)? {
        Ok(file) => file,
        Err(e) => {
            log::warn!("create: {FILE} can't be read, so no lost item is given back: {e}");
            let unread = World {
                lost: false,
                kept: true,
            };
            WORLD.set(Some(unread));
            return Some(unread);
        }
    };
    let kept = file.map(|c| matches!(c.get(&LOST.into()), Some(Tag::Byte(1))));
    let saved_by = SAVED_BY.lock().ok()?.clone();
    let lost = world_lost_hands(kept, saved_by.as_deref());
    let world = World {
        lost,
        kept: kept == Some(lost),
    };
    WORLD.set(Some(world));
    Some(world)
}

/// With the save that names this version as the one the world was saved by.
pub(super) fn world_save_start(host: &dyn ServerHost) {
    let Some(world) = world(host).filter(|w| !w.kept) else {
        return;
    };
    let data = Compound::from([(LOST.into(), Tag::Byte(i8::from(world.lost)))]);
    let kept = world_data::write_file(host, FILE, data);
    WORLD.set(Some(World { kept, ..world }));
}

pub(super) fn forget() {
    WORLD.set(None);
    if let Ok(mut saved_by) = SAVED_BY.lock() {
        *saved_by = None;
    }
}

pub(super) fn mark(held: &mut Compound) {
    held.insert(WHOLE.into(), Tag::Byte(1));
}

/// Puts back what the hand of `deployer` lost, read from `held` with its block entity's `own`
/// data. A hand that has taken something else since keeps that, and the lost item is among what
/// it has besides, which goes into the structure's storage or drops when it next acts.
pub(super) fn give_back(
    host: &dyn ServerHost,
    held: &Compound,
    own: Option<&Compound>,
    deployer: &mut Deployer,
) {
    let marked = held.contains_key(&WHOLE.into());
    let Some(lost) = own.filter(|_| !marked).and_then(arms_item) else {
        return;
    };
    // The copy can be a tick old: its count and wear may differ from what the hand still holds.
    let id = |d: &Deployer| d.held.as_ref().map(|(item, _)| item.clone());
    let still_held = id(deployer) == id(&lost) && deployer.held_components == lost.held_components;
    if still_held || !world(host).is_some_and(|w| w.lost) {
        return;
    }
    let Some((item, count)) = lost.held else {
        return;
    };
    if deployer.held.is_none() {
        deployer.held = Some((item, count));
        deployer.held_damage = lost.held_damage;
        deployer.held_components = lost.held_components;
    } else {
        let slot = deployer.inventory.iter().map(|(s, _)| *s).max();
        let lost = Stack {
            item,
            count,
            damage: lost.held_damage,
            components: lost.held_components,
        };
        deployer
            .inventory
            .push((slot.unwrap_or(0).saturating_add(1), lost));
    }
}

/// The deployer `own` saved, if its hand held an item under the name an arm gave a stack with
/// data of its own: the only ones that were lost.
fn arms_item(own: &Compound) -> Option<Deployer> {
    let Some(Tag::Compound(saved)) = own.get(&"DeployerState".into()) else {
        return None;
    };
    let Some(Tag::String(name)) = saved.get(&"HeldItem".into()) else {
        return None;
    };
    let name = name.to_string_lossy();
    (items::base(&name) != name).then(|| processing::saved_deployer(saved))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::contraptions::actors;
    use crate::glue::deployer_clicks::run;
    use crate::glue::logistics::items::key_of;
    use crate::glue::server::ServerLevel;
    use crate::glue::temp_dir::TempDir;
    use crate::glue::trains::test_server::TestServer;
    use create_engine::deployer::Deployer;

    const KEY: [i32; 3] = [1, 70, 1];

    fn text(s: &str) -> Tag {
        Tag::String(s.into())
    }

    /// The id an arm gave a stone named "One".
    fn named_stone(s: &TestServer) -> String {
        let mut stone = s.stack("minecraft:stone", 1);
        let name = Compound::from([("minecraft:custom_name".into(), text("One"))]);
        stone.set_components(name).unwrap();
        key_of(s, &stone)
    }

    /// What a structure carried whose deployer was taken holding `took` and holds `holds` now, as
    /// a version up to 6.0.11-0.2.7 saved it.
    fn saved(took: &str, holds: &str) -> Tag {
        let hand = |item: &str, mut v: Vec<i32>, values: &str| {
            v.extend([0, 0, 0, i32::from(!item.is_empty()), 0, 0, 0]);
            Compound::from([
                ("HeldItem".into(), text(item)),
                (values.into(), Tag::IntArray(v)),
            ])
        };
        let own = Compound::from([(
            "DeployerState".into(),
            Tag::Compound(hand(took, vec![], "Values")),
        )]);
        let held = Compound::from([
            ("block".into(), text("deployer")),
            ("own".into(), Tag::Compound(own)),
            (
                "deployer".into(),
                Tag::List(vec![Tag::Compound(hand(holds, vec![0; 3], "pos"))]),
            ),
        ]);
        Tag::List(vec![Tag::Compound(Compound::from([
            ("pos".into(), Tag::IntArray(vec![0; 3])),
            ("items".into(), Tag::List(Vec::new())),
            ("held".into(), Tag::Compound(held)),
        ]))])
    }

    /// The riding deployer read from `tag`, and what is saved of it again.
    fn read(lv: &ServerLevel<'_>, tag: &Tag) -> (Deployer, Tag) {
        actors::storage_from_nbt(lv, KEY, Some(tag));
        let again = actors::storage_to_nbt(lv, KEY).unwrap();
        (actors::riding_deployer(lv.dim, KEY, [0; 3]).unwrap(), again)
    }

    fn open(s: &mut TestServer, saved_by: Option<&str>) {
        forget();
        *SAVED_BY.lock().unwrap() = saved_by.map(str::to_owned);
        world_save_start(s);
    }

    #[test]
    fn a_hand_lost_in_an_older_version_is_given_back_once() {
        run(
            "glue::contraptions::lost_hands::tests::a_hand_lost_in_an_older_version_is_given_back_once",
            &[],
            &["minecraft:stone", "minecraft:diamond"],
            |s| {
                s.world = Some(TempDir::new("create-lost-hands"));
                let named = named_stone(s);
                assert!(named.contains('#'));
                open(s, Some("6.0.11-0.2.6"));
                let lv = s.level();
                let stone = Some(("minecraft:stone".to_owned(), 1));
                let (d, again) = read(&lv, &saved(&named, ""));
                assert_eq!(d.held, stone);
                assert!(!d.held_components.is_empty(), "its name");

                // Used up since: the save of this version says so.
                let Tag::List(blocks) = &again else { panic!() };
                let mut blocks = blocks.clone();
                let Tag::Compound(block) = &mut blocks[0] else {
                    panic!()
                };
                let Tag::Compound(mut held) = block.remove(&"held".into()).unwrap() else {
                    panic!()
                };
                let Tag::List(old) = saved(&named, "") else {
                    panic!()
                };
                let Tag::Compound(old) = &old[0] else {
                    panic!()
                };
                let Some(Tag::Compound(old)) = old.get(&"held".into()) else {
                    panic!()
                };
                let empty = old.get(&"deployer".into()).unwrap().clone();
                held.insert("deployer".into(), empty);
                block.insert("held".into(), Tag::Compound(held));
                let (d, _) = read(&lv, &Tag::List(blocks));
                assert_eq!(d.held, None);

                // A hand still whole, and one a player's click or nobody filled.
                let (d, _) = read(&lv, &saved(&named, &named));
                assert_eq!((d.held, d.inventory.len()), (stone.clone(), 0));
                // The same with a stone more than in the copy.
                let mut two = saved(&named, &named);
                let Tag::List(blocks) = &mut two else {
                    panic!()
                };
                let Tag::Compound(block) = &mut blocks[0] else {
                    panic!()
                };
                let Some(Tag::Compound(held)) = block.get_mut(&"held".into()) else {
                    panic!()
                };
                let Some(Tag::List(hands)) = held.get_mut(&"deployer".into()) else {
                    panic!()
                };
                let Tag::Compound(hand) = &mut hands[0] else {
                    panic!()
                };
                let Some(Tag::IntArray(values)) = hand.get_mut(&"pos".into()) else {
                    panic!()
                };
                values[6] = 2;
                let (d, _) = read(&lv, &two);
                assert_eq!(d.held, Some(("minecraft:stone".to_owned(), 2)));
                assert_eq!(d.inventory.len(), 0);
                for took in ["minecraft:stone", ""] {
                    assert_eq!(read(&lv, &saved(took, "")).0.held, None);
                }
                // One that took a diamond from the storage since keeps it, the stone besides.
                let (d, again) = read(&lv, &saved(&named, "minecraft:diamond"));
                assert_eq!(d.held, Some(("minecraft:diamond".to_owned(), 1)));
                assert_eq!(d.inventory.len(), 1);
                assert_eq!(d.inventory[0].1.item, "minecraft:stone");
                assert_eq!(read(&lv, &again).0.inventory.len(), 1);
            },
        );
    }

    #[test]
    fn only_a_world_whose_version_lost_hands_gets_them_back() {
        run(
            "glue::contraptions::lost_hands::tests::only_a_world_whose_version_lost_hands_gets_them_back",
            &[],
            &["minecraft:stone"],
            |s| {
                let named = named_stone(s);
                // The versions a world was saved by each time it was opened, and what it gets.
                for (opened, back) in [
                    (&[None][..], false),
                    (&[Some("6.0.11-0.2.7")], false),
                    (&[Some("6.0.11-0.2.6")], true),
                    (&[Some("6.0.11-0.2.6"), None, Some("6.0.11-0.2.8")], true),
                    (&[Some("6.0.11-0.2.6"), Some("6.0.11-0.2.7"), None], false),
                    (&[Some("6.0.11-0.2.7"), Some("6.0.11-0.2.6")], false),
                ] {
                    s.world = Some(TempDir::new("create-lost-hands"));
                    for by in opened {
                        open(s, *by);
                    }
                    let (d, _) = read(&s.level(), &saved(&named, ""));
                    assert_eq!(d.held.is_some(), back, "{opened:?}");
                }
            },
        );
    }
}
