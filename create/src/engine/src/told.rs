//! What clients were told of the blocks they watch. A client merges each update of a block
//! entity into its own copy, so a value taken away on the server must be taken back there,
//! and one that was never told needs no word.

use std::collections::HashMap;

/// The keys told with a value for the block at each position, by column. A position outlasts its
/// block: one replaced by its like between two updates (`/clone`, a structure landing) is the
/// same copy to its clients.
#[derive(Default)]
pub struct Told {
    columns: HashMap<[i32; 2], HashMap<[i32; 3], Vec<&'static str>>>,
}

impl Told {
    /// What to tell of the block at `pos`, of the values it has or hasn't for its keys: each value
    /// it has, and None for one it was told with and has no more. A client that comes later is told
    /// the same, so a key stays told after it was taken back.
    pub fn update<V>(
        &mut self,
        pos: [i32; 3],
        values: impl Iterator<Item = (&'static str, Option<V>)>,
    ) -> Vec<(&'static str, Option<V>)> {
        let column = self.columns.entry([pos[0] >> 4, pos[2] >> 4]).or_default();
        let told = column.entry(pos).or_default();
        values
            .filter(|(key, value)| {
                let known = told.contains(key);
                if value.is_some() && !known {
                    told.push(key);
                }
                value.is_some() || known
            })
            .collect()
    }

    /// Whether clients were sent the block at `pos`, or one that stood there, also one with no
    /// value to tell.
    pub fn knows(&self, pos: [i32; 3]) -> bool {
        let column = self.columns.get(&[pos[0] >> 4, pos[2] >> 4]);
        column.is_some_and(|c| c.contains_key(&pos))
    }

    /// No client watches column `column` any more: the next one gets it whole.
    pub fn column_unloaded(&mut self, column: [i32; 2]) {
        self.columns.remove(&column);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: [i32; 3] = [-1, 64, 17];

    fn update(told: &mut Told, pos: [i32; 3], held: &[&str]) -> Vec<(&'static str, Option<()>)> {
        let keys = ["Speeds", "Mixer", "Filter"];
        told.update(
            pos,
            keys.into_iter()
                .map(|k| (k, held.contains(&k).then_some(()))),
        )
    }

    #[test]
    fn only_a_key_told_before_is_taken_back() {
        let mut told = Told::default();
        let idle = [("Speeds", Some(()))];
        assert_eq!(update(&mut told, AT, &["Speeds"]), idle);
        let running = [("Speeds", Some(())), ("Mixer", Some(()))];
        assert_eq!(update(&mut told, AT, &["Speeds", "Mixer"]), running);
        // Each later update says so, as another player may have been sent the value too.
        for _ in 0..2 {
            let stopped = [("Speeds", Some(())), ("Mixer", None)];
            assert_eq!(update(&mut told, AT, &["Speeds"]), stopped);
        }
        assert_eq!(update(&mut told, [-2, 64, 17], &["Speeds"]), idle);
    }

    #[test]
    fn a_column_sent_anew_takes_nothing_back() {
        let mut told = Told::default();
        assert!(!told.knows(AT));
        update(&mut told, AT, &[]);
        assert!(told.knows(AT));
        update(&mut told, AT, &["Filter"]);
        assert!(told.knows(AT));
        told.column_unloaded([0, 1]);
        assert_eq!(update(&mut told, AT, &[]), [("Filter", None)]);
        told.column_unloaded([-1, 1]);
        assert!(!told.knows(AT));
        assert_eq!(update(&mut told, AT, &[]), []);
    }
}
