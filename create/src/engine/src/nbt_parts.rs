//! NBT in its network form (`NbtIo.writeAnyTag`: a tag's type, then its payload), put together from
//! tags that are in it already.

const COMPOUND: u8 = 10;
const LIST: u8 = 9;

/// `value` goes into `compound` at `key`, where it has nothing yet.
pub fn insert(compound: &mut Vec<u8>, key: &str, value: &[u8]) {
    debug_assert!(compound.first() == Some(&COMPOUND) && compound.last() == Some(&0));
    let (Some((kind, payload)), Ok(len)) = (value.split_first(), u16::try_from(key.len())) else {
        return;
    };
    // The compound's end moves behind it.
    compound.pop();
    compound.push(*kind);
    compound.extend(len.to_be_bytes());
    compound.extend(key.as_bytes());
    compound.extend(payload);
    compound.push(0);
}

/// The list of `compounds`.
pub fn list(compounds: &[impl AsRef<[u8]>]) -> Vec<u8> {
    let compounds = compounds.iter().map(AsRef::as_ref);
    debug_assert!(compounds.clone().all(|c| c.first() == Some(&COMPOUND)));
    let count = compounds.len() as i32;
    let mut list = vec![LIST, if count == 0 { 0 } else { COMPOUND }];
    list.extend(count.to_be_bytes());
    compounds.for_each(|c| list.extend(&c[1..]));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compound_takes_a_tag_before_its_end() {
        // `{a:1b}` and the int 5.
        let mut c = vec![10, 1, 0, 1, b'a', 1, 0];
        insert(&mut c, "bc", &[3, 0, 0, 0, 5]);
        let both = [10, 1, 0, 1, b'a', 1, 3, 0, 2, b'b', b'c', 0, 0, 0, 5, 0];
        assert_eq!(c, both);
    }

    #[test]
    fn a_list_names_its_type_once() {
        let one = [10, 1, 0, 1, b'a', 1, 0];
        let two = [9, 10, 0, 0, 0, 2, 1, 0, 1, b'a', 1, 0, 0];
        assert_eq!(list(&[&one[..], &[10, 0]]), two);
        assert_eq!(list(&[[0u8; 0]; 0]), [9, 0, 0, 0, 0, 0]);
    }
}
