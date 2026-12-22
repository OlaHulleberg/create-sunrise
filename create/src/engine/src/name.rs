//! The name of a stack a machine holds: its item's id and, after a `#`, its components as text.
//! That is megabytes for a box of written books, and what holds one is copied and compared each
//! tick, so copies of a name share its text.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

#[derive(Clone, Eq)]
pub struct Name(Arc<str>);

impl Name {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether both are copies of one name, whose text was not read to tell.
    pub fn shares(&self, other: &Name) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl PartialEq for Name {
    fn eq(&self, other: &Name) -> bool {
        self.shares(other) || self.0 == other.0
    }
}

impl PartialEq<str> for Name {
    fn eq(&self, other: &str) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&str> for Name {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == **other
    }
}

impl PartialEq<String> for Name {
    fn eq(&self, other: &String) -> bool {
        *self.0 == **other
    }
}

impl Deref for Name {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl From<&str> for Name {
    fn from(name: &str) -> Name {
        Name(name.into())
    }
}

impl From<String> for Name {
    fn from(name: String) -> Name {
        Name(name.into())
    }
}

impl From<&String> for Name {
    fn from(name: &String) -> Name {
        Name(name.as_str().into())
    }
}

impl From<Name> for String {
    fn from(name: Name) -> String {
        name.as_str().to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_share_the_text_and_equal_names_need_not() {
        let name = Name::from("minecraft:stone");
        assert!(name.clone().shares(&name));
        let other = Name::from("minecraft:stone".to_owned());
        assert!(!other.shares(&name));
        assert_eq!(other, name);
        assert_ne!(Name::from("minecraft:dirt"), name);
        assert_eq!(name, "minecraft:stone");
    }
}
