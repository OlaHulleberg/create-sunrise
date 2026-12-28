//! The display link item (`DisplayLinkBlockItem`, `ClickToLinkBlockItem`): a click on any block
//! selects it as the target (`create.display_link.set`), a sneaking click clears the selection,
//! and the link placed with a selection writes there (`TargetOffset`) when within
//! `displayLinkRange` (64) of it. The selection is kept in the stack's custom data under
//! Create's component name (`create:click_to_link_data`).

use super::super::items;
use super::super::server::ServerLevel;
use super::super::world::with_world;
use crate::glue::config;
use crate::glue::names::Named as _;
use crate::glue::outline::Lines;
use crate::platform::{
    ClientHost, Compound, Hand, Host, HostSide, InteractionResult, ItemPart, ItemStack,
    OnBlockPlacedByEvent, PlayerRef, PrepareRenderBuffersEvent, Registrar, RightClickBlockEvent,
    ServerHost, Tag, TriState, UseOnEvent,
};
use create_engine::outline::{Corners, Outliner};
use create_engine::pos::closer_than;
use std::cell::{Cell, RefCell};

const DATA: &str = "create:click_to_link_data";

/// Whether a link can be placed that shows on the block `target` from it.
pub(super) fn reaches(target: [i32; 3]) -> bool {
    closer_than(target, [0; 3], config::rules().display_link_range)
}

pub(super) fn register(r: &mut dyn Registrar) {
    let key = r.item_key("create:display_link");
    r.item_part(key, LinkItem);
}

/// The selection on a stack: position and dimension.
fn selection(stack: &ItemStack) -> Option<([i32; 3], String)> {
    let Some(Tag::Compound(c)) = items::custom(stack).get(&DATA.into()).cloned() else {
        return None;
    };
    let pos = match c.get(&"selected_pos".into()) {
        Some(Tag::IntArray(v)) if v.len() == 3 => [v[0], v[1], v[2]],
        _ => return None,
    };
    let dim = match c.get(&"selected_dim".into()) {
        Some(Tag::String(s)) => s.to_string_lossy(),
        _ => return None,
    };
    Some((pos, dim))
}

fn with_selection(stack: &ItemStack, selected: Option<([i32; 3], &str)>) -> ItemStack {
    let mut stack = stack.clone();
    let value = selected.map(|(pos, dim)| {
        Tag::Compound(Compound::from([
            ("selected_pos".into(), Tag::IntArray(pos.to_vec())),
            ("selected_dim".into(), Tag::String(dim.into())),
        ]))
    });
    items::set_custom(&mut stack, &[(DATA, value)]);
    stack
}

/// A link placed with a selection, waiting for its block: the placing player, the level, where
/// it goes and its target.
struct Placing {
    player: u128,
    hand: Hand,
    dimension: String,
    /// The clicked block (taken when replaceable) and the one on its clicked face.
    at: [[i32; 3]; 2],
    target: [i32; 3],
    /// Where the game placed it; a placing it refused never gets one.
    placed: Option<[i32; 3]>,
}

thread_local! {
    static PLACING: RefCell<Vec<Placing>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn forget() {
    PLACING.with_borrow_mut(Vec::clear);
}

/// The selected target last outlined, and its box as it was when first shown (`lastShownPos`,
/// `lastShownAABB`; for a board, once its size was told).
type Shown = ([i32; 3], Corners);

thread_local! {
    static SHOWN: Cell<Option<Shown>> = const { Cell::new(None) };
    static OUTLINE: RefCell<Outliner<(), Corners>> = RefCell::default();
}

pub(super) fn client_forget() {
    SHOWN.take();
    OUTLINE.take();
}

/// `ClickToLinkBlockItem.clientTick`: the target selected with the link in the main hand stays
/// outlined, in the level it is in.
pub(super) fn client_tick(host: &dyn ClientHost) {
    let target = || {
        let stack = items::held(host, host.local_player()?, Hand::Main)?;
        let (pos, dimension) = selection(&stack).filter(|_| is_link(host, &stack))?;
        let shown = SHOWN.get().filter(|s| s.0 == pos);
        if host.dimension() != dimension {
            return None;
        }
        if let Some(shown) = shown {
            return Some((shown, true));
        }
        let (bb, known) = super::client::target_bounds(host, pos)?;
        Some(((pos, bb), known))
    };
    let shown = target();
    if let Some((shown, known)) = shown {
        SHOWN.set(known.then_some(shown));
    }
    OUTLINE.with_borrow_mut(|o| {
        if let Some(((_, bb), _)) = shown {
            o.show((), bb, 1);
        }
        o.tick();
    });
}

pub(super) fn prepare_render_buffers(event: &mut PrepareRenderBuffersEvent<'_>) {
    let mut lines = Lines::default();
    OUTLINE.with_borrow(|o| lines.outliner(o, event, 1.0 / 16.0, 0xFF_CB74));
    lines.prepare(event);
}

fn is_link(host: &dyn Host, stack: &ItemStack) -> bool {
    stack.item().name(host) == "create:display_link"
}

/// `ClickToLinkBlockItem.linkableItemAlwaysPlacesWhenUsed`: with the link item in hand, the
/// clicked block is not used (but a display link, whose screen opens).
pub(super) fn right_click_block(host: &HostSide, event: &mut RightClickBlockEvent<'_>) {
    let Some(stack) = event.click.stack else {
        return;
    };
    let id = match host {
        HostSide::Server(h) => stack.item().name(&**h),
        HostSide::Client(h) => stack.item().name(&**h),
    };
    if id != "create:display_link" {
        return;
    }
    let clicked = event.click.pos;
    let link = super::super::states::key(create_engine::Block::DisplayLink);
    let state = match host {
        HostSide::Server(h) => h
            .level(event.click.dimension.key().id())
            .and_then(|l| l.block_state(&**h, clicked)),
        HostSide::Client(h) => h
            .level(h.dimension())
            .and_then(|l| l.block_state(&**h, clicked)),
    };
    if state.is_some_and(|s| s.block() == link) {
        return;
    }
    *event.use_block = TriState::False;
}

struct LinkItem;

#[crate::platform::sunrise_part]
impl ItemPart for LinkItem {
    fn use_on(&self, host: HostSide, event: &mut UseOnEvent<'_>) -> Option<InteractionResult> {
        match host {
            HostSide::Server(host) => server_use_on(host, event),
            HostSide::Client(host) => {
                let player = host.local_player()?;
                let sneaking = player.entity().is_shift_key_down(&*host) == Some(true);
                match selection(event.stack) {
                    _ if sneaking && selection(event.stack).is_some() => {
                        Some(InteractionResult::Success)
                    }
                    None => Some(InteractionResult::Success),
                    Some((target, _)) => {
                        let placed = placed_pos(event);
                        let range = config::told().display_link_range;
                        (!closer_than(target, placed, range)).then_some(InteractionResult::Fail)
                    }
                }
            }
        }
    }

    /// The selection goes off the stack as the link is placed (`stack.remove`), so a deployer's
    /// hand keeps none, and the player is told (`.success`).
    fn on_block_placed_by(&self, host: &mut dyn ServerHost, event: &mut OnBlockPlacedByEvent<'_>) {
        let Some(player) = event.placer else {
            return;
        };
        let uuid = player.uuid();
        let Some(hand) = PLACING.with_borrow_mut(|p| {
            let p = p
                .iter_mut()
                .find(|p| p.player == uuid && p.placed.is_none() && p.at.contains(&event.pos))?;
            p.placed = Some(event.pos);
            Some(p.hand)
        }) else {
            return;
        };
        if let Some(stack) = items::held(&*host, player, hand)
            && selection(&stack).is_some()
        {
            let _ = items::set_held(host, player, hand, Some(with_selection(&stack, None)));
        }
        let text = coloured("create.display_link.success", "green");
        let _ = player.action_bar(host, text);
    }
}

/// `pos.relative(face, canBeReplaced ? 0 : 1)`: the game places on the clicked face's side
/// unless the clicked block is replaced; the placement hook finds out which.
fn placed_pos(event: &UseOnEvent<'_>) -> [i32; 3] {
    [
        event.pos[0] + event.face[0],
        event.pos[1] + event.face[1],
        event.pos[2] + event.face[2],
    ]
}

fn server_use_on(
    host: &mut dyn crate::platform::ServerHost,
    event: &mut UseOnEvent<'_>,
) -> Option<InteractionResult> {
    // What this player used before is over: a link not placed by now was refused.
    PLACING.with_borrow_mut(|p| p.retain(|p| p.placed.is_some() || p.player != event.player));
    let player = crate::glue::player_of(&*host, event.player)?;
    let dimension = player.dimension(&*host)?.to_string();
    let sneaking = items::sneaking(&*host, player);
    let selected = selection(event.stack);
    if sneaking && selected.is_some() {
        let cleared = with_selection(event.stack, None);
        if items::set_held(host, player, event.hand, Some(cleared)) {
            items::action_bar(host, player, "create.display_link.clear");
        }
        return Some(InteractionResult::SuccessServer);
    }
    let Some((target, target_dim)) = selected else {
        // `isValidTarget`: any block.
        let set = with_selection(event.stack, Some((event.pos, &dimension)));
        if items::set_held(host, player, event.hand, Some(set)) {
            items::action_bar(host, player, "create.display_link.set");
        }
        return Some(InteractionResult::SuccessServer);
    };
    let placed = placed_pos(event);
    let range = config::rules().display_link_range;
    if !closer_than(target, placed, range) || target_dim != dimension {
        too_far(host, player);
        return Some(InteractionResult::Fail);
    }
    PLACING.with_borrow_mut(|p| {
        p.push(Placing {
            player: event.player,
            hand: event.hand,
            dimension,
            at: [event.pos, placed],
            target,
            placed: None,
        })
    });
    None
}

fn too_far(host: &mut dyn crate::platform::ServerHost, player: PlayerRef) {
    let text = coloured("create.display_link.too_far", "red");
    let _ = player.action_bar(host, text);
}

/// `useOn` writing `TargetOffset` into the placed block entity: each link placed since the last
/// tick takes its target. One the game refused to place is forgotten, and the link already in its
/// way keeps its own.
pub(super) fn take_placed(lv: &mut ServerLevel<'_>) {
    if PLACING.with_borrow(Vec::is_empty) {
        return;
    }
    let mine: Vec<Placing> = PLACING.with_borrow_mut(|p| {
        let (mine, rest) = std::mem::take(p)
            .into_iter()
            .partition(|x| x.dimension == lv.dimension);
        *p = rest;
        mine
    });
    let dim = lv.dim;
    for p in mine {
        let Some(at) = p.placed.filter(|q| super::link_at(lv, *q).is_some()) else {
            continue;
        };
        with_world(|w| {
            let l = w.dims[dim].displays.links.get_mut(&at)?;
            l.target_offset = [0, 1, 2].map(|i| p.target[i] - at[i]);
            l.last = None;
            Some(())
        })
        .flatten();
        super::mark(lv, at);
    }
}

/// `CreateLang.translateDirect(key).withStyle(colour)`.
fn coloured(key: &str, colour: &str) -> crate::platform::Text {
    let mut style = crate::platform::text::TextStyle::default();
    style.color = Some(colour.to_owned());
    crate::platform::Text::translate(key, Vec::new()).with_style(style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glue::trains::test_server::{TestServer, isolated_assembly};
    use create_engine::display::{CHANNEL, Shown, encode};

    /// The box taken once is the whole board's, though the board is there before its size is told.
    #[test]
    fn a_board_s_outline_waits_for_its_size() {
        const BOARD: &str =
            "create:display_board[down=false,facing=north,up=false,waterlogged=false]";
        isolated_assembly(
            "glue::display::link_item::tests::a_board_s_outline_waits_for_its_size",
            || {
                let (mut s, _world) = TestServer::with_extra_states_and_items(
                    &[(BOARD, 0)],
                    &["create:display_link"],
                    |r| {
                        r.block_key("create:display_board");
                    },
                );
                let link = s.stack("create:display_link", 1);
                let link = with_selection(&link, Some(([0, 64, 0], "minecraft:overworld")));
                s.fake.join(1, 101);
                s.act(1, Some(&link));
                s.me = Some(1);
                let width = |s: &TestServer| {
                    client_tick(s);
                    OUTLINE.with_borrow(|o| o.drawn(1.0).next().map(|(b, _)| b.1[0] - b.0[0]))
                };
                assert_eq!(width(&s), None);
                for x in 0..3 {
                    s.place([x, 64, 0], BOARD);
                }
                assert_eq!(width(&s), Some(1.0));
                let mut tell = |x_size, wide| {
                    let told = [Shown::Board {
                        pos: [2, 64, 0],
                        x_size,
                        y_size: 1,
                        lines: Vec::new(),
                        colour: Vec::new(),
                        glowing: Vec::new(),
                    }];
                    let message = encode(&told);
                    assert!(super::super::client::server_message(
                        &mut s, CHANNEL, &message
                    ));
                    assert_eq!(width(&s), Some(wide));
                };
                tell(3, 3.0);
                // Kept from then on.
                tell(2, 3.0);
            },
        );
    }
}
