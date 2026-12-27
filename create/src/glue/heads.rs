//! A player head's skin (`minecraft:profile`) is fetched after the head is first drawn. Create's
//! renderers draw each frame, so it shows once it is there; a block entity whose drawing would be
//! kept is drawn anew for a while first ([`waits`]).

use crate::platform::{Compound, JavaString, Tag};
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

const PROFILE: &str = "minecraft:profile";
/// [`PROFILE`] in a stack's name, whose data is written in hex (`logistics::names::push_hex`).
const PROFILE_HEX: &str = "6d696e6563726166743a70726f66696c65";

/// How long a block is drawn anew for the heads it holds. A skin that isn't there by then is most
/// likely not to be had (no such player, or no connection).
const WAIT: Duration = Duration::from_secs(60);

thread_local! {
    /// The heads (hashed) each block holds, and since when.
    static HEADS: RefCell<HashMap<[i32; 3], (u64, Instant)>> = RefCell::default();
}

/// Whether the block entity at `pos` with data `nbt` holds a head whose skin may still come.
pub fn waits(pos: [i32; 3], nbt: &Compound, now: Instant) -> bool {
    let mut hash = DefaultHasher::new();
    let mut found = false;
    for (k, v) in nbt {
        found |= look(is_profile(k), v, &mut hash);
    }
    HEADS.with_borrow_mut(|h| {
        if !found {
            h.remove(&pos);
            return false;
        }
        let heads = hash.finish();
        let seen = h.entry(pos).or_insert((heads, now));
        if seen.0 != heads {
            *seen = (heads, now);
        }
        now.saturating_duration_since(seen.1) < WAIT
    })
}

/// Hashes each profile in `tag`, or all of it if it `is_one`; whether there was any.
fn look(is_one: bool, tag: &Tag, hash: &mut DefaultHasher) -> bool {
    let named = |b: &[u8]| has(b, PROFILE.as_bytes()) || has(b, PROFILE_HEX.as_bytes());
    match tag {
        Tag::Compound(c) => {
            let mut found = is_one;
            for (k, v) in c {
                found |= look(is_one || is_profile(k), v, hash);
            }
            found
        }
        Tag::List(l) => l.iter().fold(false, |f, t| f | look(is_one, t, hash)),
        Tag::String(s) => {
            let s = s.to_string_lossy();
            let found = is_one || named(s.as_bytes());
            if found {
                s.hash(hash);
            }
            found
        }
        Tag::ByteArray(b) => {
            let found = is_one || named(b);
            if found {
                b.hash(hash);
            }
            found
        }
        Tag::IntArray(v) if is_one => {
            v.hash(hash);
            true
        }
        _ => is_one,
    }
}

fn is_profile(key: &JavaString) -> bool {
    key.modified_utf8_len() == PROFILE.len() && *key == PROFILE.into()
}

fn has(data: &[u8], word: &[u8]) -> bool {
    data.windows(word.len()).any(|w| w == word)
}

pub fn forget(pos: [i32; 3]) {
    HEADS.with_borrow_mut(|h| h.remove(&pos));
}

pub fn retain(there: &dyn Fn([i32; 3]) -> bool) {
    HEADS.with_borrow_mut(|h| h.retain(|p, _| there(*p)));
}

/// The client left its world.
pub fn client_reset() {
    HEADS.with_borrow_mut(HashMap::clear);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compound(k: &str, v: Tag) -> Compound {
        Compound::from([(k.into(), v)])
    }

    fn head(name: &str) -> Tag {
        let profile = compound(PROFILE, Tag::String(name.into()));
        Tag::Compound(compound("components", Tag::Compound(profile)))
    }

    /// A stack is told as its item NBT, or by a name that holds its components in hex, by itself or
    /// among a machine's bytes.
    #[test]
    fn a_block_waits_for_the_skin_of_a_head_however_it_is_told() {
        let mut name = "minecraft:player_head#0a".to_owned();
        crate::glue::logistics::names::push_hex(&mut name, PROFILE.as_bytes());
        let now = Instant::now();
        for (i, held) in [
            compound("Item", head("Notch")),
            compound("G", Tag::List(vec![head("Notch")])),
            compound("id", Tag::String(name.as_str().into())),
            compound("Shown", Tag::List(vec![Tag::ByteArray(name.into_bytes())])),
        ]
        .into_iter()
        .enumerate()
        {
            assert!(waits([i as i32, 0, 0], &held, now), "{held:?}");
        }
        let plain = compound("id", Tag::String("minecraft:player_head".into()));
        assert!(!waits([0; 3], &plain, now));
        client_reset();
    }

    #[test]
    fn it_waits_a_while_for_each_head_and_then_no_more() {
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        let (one, other) = (
            compound("Item", head("Notch")),
            compound("Item", head("jeb_")),
        );
        assert!(waits([1; 3], &one, at(0)));
        assert!(waits([1; 3], &one, at(59)));
        assert!(!waits([1; 3], &one, at(61)));
        assert!(waits([1; 3], &other, at(62)), "another head");
        assert!(waits([1; 3], &other, at(121)));
        assert!(!waits([1; 3], &other, at(123)));
        client_reset();
    }
}
