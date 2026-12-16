# Goggles predicates, items and addon tooltips

Use `create::api::goggles` to let custom items or player predicates count as engineers' goggles, to
query whether a player is wearing goggles, and to add goggle tooltip lines to addon blocks.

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
- Only goggle-gated block tooltips (`IHaveGoggleInformation.addToGoggleTooltip`), `for_goggles`, and
  wearing checks/items are included here. Non-goggle hovering tooltips
  (`IHaveHoveringInformation`), custom overlay icons (`IHaveCustomOverlayIcon`), and proxy blocks
  (`IProxyHoveringInformation`) are not exposed.
