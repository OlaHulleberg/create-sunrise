# Goggles predicates, items, addon tooltips and overlay icons

Use `create::api::goggles` to let custom items or player predicates count as engineers' goggles, to
query whether a player is wearing goggles, and to add goggle or hovering tooltip lines and custom
overlay icons to addon blocks.

## Wearing goggles (`GogglesItem.addIsWearingPredicate`, `isWearingGoggles`)

Register wearable head items or custom player predicates during `Hooks::register` on the client (or
on both sides):

```rust
use create::api::goggles::{
    add_is_wearing_predicate, add_wearing_item, WearingQuery,
};
use mod_api::Hand;

// Any item worn in EquipmentSlot::Head by its id:
add_wearing_item("example:brass_goggles")?;

// Or a custom predicate inspecting the player:
fn holding_scanner(q: &WearingQuery<'_>) -> bool {
    q.host()
        .living(q.player().entity())
        .and_then(|l| l.with_hand_item(q.host(), Hand::Main, |s| s.project()).flatten())
        .is_some_and(|s| s.item().id(q.host()) == Some("example:scanner"))
}

add_is_wearing_predicate(holding_scanner);
```

`is_wearing_goggles(host, player)` returns `true` when `create:goggles` or an item added with
`add_wearing_item` is in the head armour slot, or when any predicate added with
`add_is_wearing_predicate` returns `true`. Create's goggle overlay, item kinetic stats tooltips, and
rotation indicator sparks all query this check.

- Duplicate function pointers passed to `add_is_wearing_predicate` and duplicate ids passed to
  `add_wearing_item` are ignored.
- Re-entrant calls to `is_wearing_goggles` from inside a predicate return `false` rather than
  recursing. No registry lock is held while a predicate runs.

## Addon block goggle tooltips (`IHaveGoggleInformation.addToGoggleTooltip`)

Register a tooltip callback for your block during `Hooks::register` on the client (or on both
sides). Format lines with `for_goggles(text, indent)` so they clear the goggles icon by four leading
spaces plus `indent` (a `u8`):

```rust
use create::api::goggles::{for_goggles, register_goggle_tooltip, TooltipQuery};
use mod_api::Text;

fn capacitor_tooltip(q: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
    let charge = match q.data.get(&"Charge".into()) {
        Some(mod_api::Tag::Int(v)) => *v,
        _ => 0,
    };
    lines.push(for_goggles(Text::literal("Capacitor Info:"), 0));
    lines.push(for_goggles(Text::literal(format!("Stored: {charge} FE")), 1));
    true
}

register_goggle_tooltip("example:capacitor", capacitor_tooltip)?;
```

`Charge` in this example is whatever the addon's block entity puts in its synced client update tag
(see [Syncing update tags](addon-api.md#syncing-update-tags-synced_keys)); otherwise `q.data` has no
`Charge` entry.

- Works on plain addon blocks (with or without a block entity; `q.data` is empty without one),
  kinetic parts registered with `kinetics::register_part`, and blocks registered with
  `blocks::acts_as`.
- For kinetic parts and `acts_as` blocks, Create's own goggle lines appear first and your callback
  appends its lines afterwards.
- **Difference from Java:** returning `false` discards the lines added by that call, but Create's
  own lines for kinetic parts and `acts_as` blocks stay, and the overlay still shows them. Create's
  `GoggleOverlayRenderer` instead combines the result with hovering information and only returns
  early when both are present and both said no: a Java block that adds lines and returns `false`
  still shows them, and a kinetic block with hovering information returning `false` with no warning
  hides the whole overlay. An addon port that adds lines and returns `false` in Java should return
  `true` here to keep them.
- Registering the same block id again replaces the previous callback.
- Blocks in `create:` or `minecraft:` and malformed ids are refused.

## Un-gated hovering tooltips (`IHaveHoveringInformation.addToTooltip`)

Use `register_hovering_tooltip` for blocks whose overlay lines should appear even when the player
is not wearing engineers' goggles:

```rust
use create::api::goggles::{for_goggles, register_hovering_tooltip, TooltipQuery};
use mod_api::Text;

fn vendor_hover(q: &TooltipQuery<'_>, lines: &mut Vec<Text>) -> bool {
    lines.push(for_goggles(Text::literal("Price: 12 Cogs"), 0));
    true
}

register_hovering_tooltip("example:vendor", vendor_hover)?;
```

- Uses the same `TooltipQuery` and `GoggleTooltipFn` as `register_goggle_tooltip`, and works on
  the same blocks (with or without a block entity, kinetic parts and `acts_as` blocks).
- **Difference from Java:** when the block already shows lines (Create's kinetic stats or warnings
  such as overstressed/too slow, or `register_goggle_tooltip`), a blank line and then the hovering
  lines follow, also without goggles. Java's `addToTooltip` for a subclass adds warnings and
  hovering lines in one call without a blank line.
- **Difference from Java:** returning `false` discards the lines this callback added, but Create's
  or `register_goggle_tooltip` lines stay and the overlay still shows them. Java's
  `GoggleOverlayRenderer` only returns early when both goggle and hovering information are present
  and both said no; a Java callback that adds lines and returns `false` must return `true` here to
  keep them.
- Registering the same block id again replaces the previous callback; malformed ids and blocks in
  `create:` or `minecraft:` are refused.

## Custom overlay icons (`IHaveCustomOverlayIcon.getIcon`)

Use `register_overlay_icon` to replace Create's corner goggles item icon with an item of the
block's own:

```rust
use create::api::goggles::{register_overlay_icon, TooltipQuery};
use mod_api::{Identifier, ItemKey};

fn vendor_icon(q: &TooltipQuery<'_>) -> Option<ItemKey> {
    let id = Identifier::parse("example:cog_coin").ok()?;
    q.host().item_key(&id)
}

register_overlay_icon("example:vendor", vendor_icon)?;
```

- The callback receives the same `TooltipQuery` as tooltips (a superset of Java's boolean
  `isPlayerSneaking`) and returns an `ItemKey`; `None` falls back to Create's default
  `create:goggles` icon. Any item count or components are not drawn, only the item's icon.
  Java's `getIcon` returns an `ItemStack` and is called on a block entity; here the callback works
  for plain addon blocks too and Create draws the item key's icon.
- Works on the same blocks as the tooltip callbacks; registering the same block id again replaces
  the previous callback, and malformed ids or blocks in `create:` or `minecraft:` are refused.
- **Difference from Java:** only asked when the overlay has lines to show; Java calls `getIcon`
  every time, even when the tooltip is empty.
- Proxy hovering targets (`IProxyHoveringInformation`) are not exposed yet.

A panic in any of these callbacks drops only that registration, as described under
[a callback that panics](addon-api.md#a-callback-that-panics).
