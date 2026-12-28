//! Attributes of an addon's own for Create's attribute filter (`ItemAttributeType`,
//! `ItemAttribute`): what the filter's screen offers for the item laid in it, and what every
//! attribute filter then tests, wherever Create tests one.
//!
//! See `docs/addon-item-attributes.md`.

use crate::glue::addon_calls::Role;
use crate::platform::{Host, ItemStack};
use std::sync::{Arc, RwLock};

/// The longest value a filter's screen offers, in bytes.
pub const MAX_VALUE: usize = 1024;

/// How many values of one attribute a filter's screen offers for an item.
pub const MAX_VALUES: usize = 256;

/// Whether a stack has the attribute with the value given (`ItemAttribute.appliesTo`).
pub type AppliesFn = fn(&dyn Host, &ItemStack, &str) -> bool;

/// The values of the attribute a stack has, in the order the screen offers them
/// (`ItemAttributeType.getAllAttributes`): the first [`MAX_VALUES`], without those over
/// [`MAX_VALUE`].
pub type ValuesFn = fn(&dyn Host, &ItemStack) -> Vec<String>;

/// A value as the screen and the filter's tooltip show it.
pub type ShownFn = fn(&dyn Host, &str) -> Shown;

/// What fills the `%s` of the attribute's name (`ItemAttribute.getTranslationParameters`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Shown {
    /// As it is.
    Text(String),
    /// A lang key each client translates (`item.mymod.bread`).
    Key(String),
}

#[derive(Clone, Copy)]
enum Test {
    Flag(fn(&dyn Host, &ItemStack) -> bool),
    Valued {
        values: ValuesFn,
        applies: AppliesFn,
        shown: Option<ShownFn>,
    },
}

/// A kind of attribute, for [`register_attribute`].
#[derive(Clone)]
pub struct AttributeType {
    key: Arc<str>,
    test: Test,
}

impl AttributeType {
    /// An attribute a stack has or not (`SingletonItemAttribute`), named by the lang keys
    /// `create.item_attributes.<key>` and `create.item_attributes.<key>.inverted`
    /// (`ItemAttribute.getTranslationKey`), as Create's own are: put them in your lang file.
    pub fn flag(key: impl Into<String>, applies: fn(&dyn Host, &ItemStack) -> bool) -> Self {
        Self {
            key: key.into().into(),
            test: Test::Flag(applies),
        }
    }

    /// An attribute with a value, as Create's "has enchantment %s": the filter saves the value
    /// chosen, and `applies` tests a stack for it. Named as [`flag`](Self::flag), with the value
    /// for its `%s`.
    pub fn valued(key: impl Into<String>, values: ValuesFn, applies: AppliesFn) -> Self {
        Self {
            key: key.into().into(),
            test: Test::Valued {
                values,
                applies,
                shown: None,
            },
        }
    }

    /// Shows a value as `shown` says rather than as it is saved. No effect on a flag.
    pub fn shown_as(mut self, show: ShownFn) -> Self {
        if let Test::Valued { shown, .. } = &mut self.test {
            *shown = Some(show);
        }
        self
    }
}

/// Why [`register_attribute`] refused an attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// Not a `namespace:path` id.
    InvalidId { id: String },
    /// In `create:` or `minecraft:`.
    ReservedNamespace { id: String },
}

impl std::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidId { id } => write!(f, "`{id}` is not a namespaced id"),
            Self::ReservedNamespace { id } => {
                write!(f, "`{id}` is in a namespace addons can't register in")
            }
        }
    }
}

impl std::error::Error for RegisterError {}

static TYPES: RwLock<Vec<(String, AttributeType)>> = RwLock::new(Vec::new());

/// Registers attribute type `id` (`CreateBuiltInRegistries.ITEM_ATTRIBUTE_TYPE`), offered after
/// Create's own in the order of registration. `id` is what a filter saves, beside the value.
///
/// Call it from `Hooks::register`, on both sides: the server names and tests the attributes, and a
/// client that tests a filter tests them too. Registering `id` again replaces its type where it
/// stands. The callbacks must change nothing and be cheap: a filter on a belt tests every item
/// that passes. They may be asked while Create holds its world, where the other `create::api`
/// reads answer `None`.
///
/// A filter that saved an attribute no longer registered, or one whose callback panicked, is
/// tested without it, as Create leaves out an attribute it can't read.
pub fn register_attribute(id: &str, attribute: AttributeType) -> Result<(), RegisterError> {
    if !super::is_id(id) {
        return Err(RegisterError::InvalidId { id: id.into() });
    }
    if matches!(id.split_once(':'), Some(("create" | "minecraft", _))) {
        return Err(RegisterError::ReservedNamespace { id: id.into() });
    }
    Role::Attribute.registered(id);
    let mut types = TYPES.write().unwrap_or_else(|e| e.into_inner());
    match types.iter_mut().find(|(known, _)| known == id) {
        Some(known) => known.1 = attribute,
        None => types.push((id.to_owned(), attribute)),
    }
    Ok(())
}

fn type_of(id: &str) -> Option<AttributeType> {
    if Role::Attribute.dropped(id) {
        return None;
    }
    let types = TYPES.read().unwrap_or_else(|e| e.into_inner());
    types.iter().find(|(k, _)| k == id).map(|(_, t)| t.clone())
}

/// Whether attribute type `id` can be tested: it is registered and hasn't panicked.
pub(crate) fn registered(id: &str) -> bool {
    type_of(id).is_some()
}

/// Whether `stack` has attribute `id` with `value`.
pub(crate) fn applies(host: &dyn Host, stack: &ItemStack, id: &str, value: Option<&str>) -> bool {
    let answer = type_of(id).and_then(|t| match t.test {
        Test::Flag(applies) => Role::Attribute.call(id, "applies", || applies(host, stack)),
        Test::Valued { applies, .. } => {
            let value = value?;
            Role::Attribute.call(id, "applies", || applies(host, stack, value))
        }
    });
    answer == Some(true)
}

/// Every registered attribute `stack` has, each a type and its value.
pub(crate) fn all_of(host: &dyn Host, stack: &ItemStack) -> Vec<(String, Option<String>)> {
    let types = TYPES.read().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = Vec::new();
    for (id, t) in types {
        match t.test {
            Test::Flag(_) => {
                if applies(host, stack, &id, None) {
                    out.push((id, None));
                }
            }
            Test::Valued { values, .. } => {
                let values = Role::Attribute.call(&*id, "values", || values(host, stack));
                let values = values.unwrap_or_default().into_iter();
                let values = values.filter(|v| v.len() <= MAX_VALUE).take(MAX_VALUES);
                out.extend(values.map(|v| (id.clone(), Some(v))));
            }
        }
    }
    out
}

/// Attribute `id`'s name key and what fills it for `value`.
pub(crate) fn line(
    host: &dyn Host,
    id: &str,
    value: Option<&str>,
) -> Option<(Arc<str>, Option<Shown>)> {
    let t = type_of(id)?;
    let shown = match (t.test, value) {
        (
            Test::Valued {
                shown: Some(show), ..
            },
            Some(v),
        ) => Role::Attribute.call(id, "shown", || show(host, v)),
        _ => None,
    };
    let shown = shown.or_else(|| value.map(|v| Shown::Text(v.to_owned())));
    Some((t.key, shown))
}
