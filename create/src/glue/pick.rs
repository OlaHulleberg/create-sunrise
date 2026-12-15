//! What a middle click on Create's blocks gives (`getCloneItemStack`).

use super::names::Named as _;
use super::states;
use super::world::{level_index, with_world};
use crate::platform::{
    BlockFace, BlockPart, BlockState, CloneItemStackEvent, Host, Identifier, ItemStack, Registrar,
};
use create_engine::{Block, block_item, dye};

/// Attaches the pick to every block Create gives a `getCloneItemStack`.
pub(super) fn register(r: &mut dyn Registrar) {
    let prop = |key: &str| match key {
        "blaze" => Some("none"),
        "axis" => Some("x"),
        _ => None,
    };
    for block in Block::ALL {
        if holds(block)
            || block_item::picked(&format!("create:{}", block.name()), prop, None).is_some()
        {
            states::block_part(r, block, Pick);
        }
    }
}

/// Whether `block`'s pick reads what it holds.
fn holds(block: Block) -> bool {
    matches!(
        block,
        Block::CopperBacktank
            | Block::NetheriteBacktank
            | Block::Clipboard
            | Block::CopycatPanel
            | Block::CopycatStep
    ) || dye::is_toolbox(block)
}

struct Pick;

#[crate::platform::sunrise_part]
impl BlockPart for Pick {
    fn clone_item_stack(
        &self,
        host: &dyn Host,
        event: &mut CloneItemStackEvent<'_>,
    ) -> Option<ItemStack> {
        let pos = [event.pos.x, event.pos.y, event.pos.z];
        if keeps_own(host, event.state) {
            return None;
        }
        let block = states::id(event.state)
            .and_then(|id| with_world(|w| w.table.get(id).map(|(b, _)| b)).flatten())?;
        let dim = level_index(event.dimension.key().id());
        match block {
            Block::CopperBacktank | Block::NetheriteBacktank => {
                let entity = host.block_entity(event.player.level(host)?, pos);
                super::equipment::picked(host, entity, dim?, pos, block)
            }
            Block::Clipboard => super::decor::picked_clipboard(host, dim?, pos),
            Block::CopycatPanel | Block::CopycatStep => {
                let sneaking = event.player.entity().is_shift_key_down(host) == Some(true);
                let material = super::copycat::material_at(dim?, pos).filter(|_| !sneaking)?;
                own(host, material, None).or_else(|| item_of(host, material))
            }
            _ if dye::is_toolbox(block) => {
                let level = event.player.level(host)?;
                super::processing::toolbelt::picked(host, host.block_entity(level, pos)?, block)
            }
            _ => own(host, event.state, face(host, event)),
        }
    }
}

/// Another mod's block acting as one of Create's is picked as its own item when it has one.
fn keeps_own(host: &dyn Host, state: BlockState) -> bool {
    states::aliased(state).is_some() && item_of(host, state).is_some()
}

/// `Block.asItem`, None for air.
fn item_of(host: &dyn Host, state: BlockState) -> Option<ItemStack> {
    let item = host.block_item(state.block())?;
    (item.name(host) != "minecraft:air").then(|| ItemStack::new(item, 1))?
}

/// The item `state` is picked as where Create's isn't the block's own, looked at on the axis
/// `face`.
fn own(host: &dyn Host, state: BlockState, face: Option<&str>) -> Option<ItemStack> {
    let text = host.block_state_string(state)?;
    let (name, props) = states::split(&text);
    let create = states::aliased(state).map(|b| format!("create:{}", b.name()));
    let prop = |key: &str| props.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let item = block_item::picked(create.as_deref().unwrap_or(name), prop, face)?;
    ItemStack::new(host.item_key(&Identifier::parse(item).ok()?)?, 1)
}

/// The axis of the face the player looks at; the pick itself carries no face.
fn face(host: &dyn Host, event: &CloneItemStackEvent<'_>) -> Option<&'static str> {
    let hit = event.player.entity().pick(host, 64.0, false)?;
    if hit.miss || hit.block != [event.pos.x, event.pos.y, event.pos.z] {
        return None;
    }
    Some(match hit.face {
        BlockFace::West | BlockFace::East => "x",
        BlockFace::Down | BlockFace::Up => "y",
        BlockFace::North | BlockFace::South => "z",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{keeps_own, own};
    use crate::glue::names::Named as _;
    use crate::glue::states::add_alias;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use crate::glue::world::with_test_world;
    use create_engine::Block;

    const GLASS: &str = "create:glass_fluid_pipe[axis=x,waterlogged=false]";
    const SHAFT: &str = "create:andesite_encased_shaft[axis=x]";
    const GEARBOXES: [&str; 2] = ["create:gearbox[axis=x]", "create:gearbox[axis=y]"];
    const ALIASES: [&str; 2] = ["mymod:gearbox[axis=x]", "mymod:bare_gearbox[axis=x]"];

    /// `getCloneItemStack`, by the state and the axis of the face looked at.
    #[test]
    fn a_block_is_picked_as_create_gives() {
        isolated_assembly(
            "glue::pick::tests::a_block_is_picked_as_create_gives",
            || {
                let [lying, standing] = GEARBOXES;
                let extra = [
                    (GLASS, 0),
                    (SHAFT, 0),
                    (lying, 0),
                    (standing, 1),
                    ("create:gearbox[axis=z]", 2),
                    (ALIASES[0], 0),
                    ("mymod:gearbox[axis=y]", 1),
                    ("mymod:gearbox[axis=z]", 2),
                    (ALIASES[1], 0),
                    ("mymod:bare_gearbox[axis=y]", 1),
                    ("mymod:bare_gearbox[axis=z]", 2),
                ];
                let items = [
                    "create:fluid_pipe",
                    "create:shaft",
                    "create:andesite_casing",
                    "create:vertical_gearbox",
                    "mymod:gearbox",
                ];
                let (mut s, world) = TestServer::with_extra_states_and_items(&extra, &items, |r| {
                    for name in ["mymod:gearbox", "mymod:bare_gearbox"] {
                        add_alias(r, name, Block::Gearbox).unwrap();
                    }
                });
                let block = s.state(ALIASES[0]).block();
                let item = s.stack("mymod:gearbox", 1).item();
                s.block_items.push((block, item));
                with_test_world(world, || {
                    for (state, face, item) in [
                        (GLASS, None, Some("create:fluid_pipe")),
                        (SHAFT, Some("x"), Some("create:shaft")),
                        (SHAFT, Some("z"), Some("create:andesite_casing")),
                        (SHAFT, None, Some("create:shaft")),
                        (lying, Some("x"), Some("create:vertical_gearbox")),
                        (standing, Some("x"), None),
                        (ALIASES[1], None, Some("create:vertical_gearbox")),
                    ] {
                        let name = own(&s, s.state(state), face).map(|i| i.item().name(&s));
                        assert_eq!(name.as_deref(), item, "{state} {face:?}");
                        assert!(!keeps_own(&s, s.state(state)), "{state}");
                    }
                    assert!(keeps_own(&s, s.state(ALIASES[0])));
                });
            },
        );
    }
}
