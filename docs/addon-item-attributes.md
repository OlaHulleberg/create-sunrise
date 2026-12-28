# Item attributes (`create::api::attributes`)

Use `create::api::attributes` to let players filter by something only your mod knows about its items, as Some Assembly
Required does for what is in a sandwich (`ItemAttributeType`, `ItemAttribute`). Lay the item in an attribute filter and
the screen offers your attributes after Create's own; each can be added as it is or inverted. Every attribute filter
then tests them: funnels, belts' tunnels, arms, deployers, a value box, and [`create::api::filter`](addon-filter.md).
From the release after `6.0.11-0.2.12`.

```rust
use create::api::attributes::{AttributeType, Shown, register_attribute};

// Inside Hooks::register, on both sides:
register_attribute(
    "mymod:is_sandwich",
    AttributeType::flag("mymod_is_sandwich", |host, stack| is_sandwich(host, stack)),
)?;
register_attribute(
    "mymod:has_filling",
    AttributeType::valued(
        "mymod_has_filling",
        // The values the screen offers for this stack.
        |host, stack| fillings(host, stack),
        // Whether a stack has the value a filter saved.
        |host, stack, value| fillings(host, stack).iter().any(|f| f == value),
    )
    .shown_as(|_, value| Shown::Key(format!("item.{}", value.replace(':', ".")))),
)?;
```

## Names

An attribute reads `create.item_attributes.<key>`, inverted `create.item_attributes.<key>.inverted`, as Create builds
every attribute's name (`ItemAttribute.format`). Put both in your lang file, with your mod id in the key:

```json
{
  "create.item_attributes.mymod_has_filling": "contains %s",
  "create.item_attributes.mymod_has_filling.inverted": "does not contain %s"
}
```

`%s` is the value as saved, or what `shown_as` answers: a text, or a lang key each client translates.

## What to know

- **Saved:** a filter keeps the attribute's id and value (`{attribute: {type, value}, inverted}`), so both must mean the
  same after an update. A value is a text: save an id rather than a name.
- **Asked often:** a filter on a belt asks for every item that passes. Read the stack's components and answer; change
  nothing. The callbacks may run while Create holds its world, where the other `create::api` reads answer `None`.
- **Both sides:** the server decides, and answers what the screen offers and shows. A client translates the names, so it
  needs your lang file; it asks `applies` only if an addon tests a filter there.
- **Gone:** a filter that saved an attribute whose mod is no longer installed is tested without it, as Create leaves
  out an attribute it can't read. The item keeps it until the filter's screen is
  next opened: closing it saves the filter without that attribute, for good, also after a panic. A deny list or one that asks
  for all its attributes, with nothing left to test, passes everything. A callback that panics
  [drops its attribute](addon-api.md#a-callback-that-panics), with the same effect.
- **Limits:** the screen offers the first 256 values of an attribute (`MAX_VALUES`), without those over 1024 bytes
  (`MAX_VALUE`); what `shown_as` answers is cut there. All of one item's options
  together are at most 1 MB; those past it aren't offered. Keep values short.
- **Ids** are `namespace:path`, outside `create:` and `minecraft:`; registering one again replaces it.
