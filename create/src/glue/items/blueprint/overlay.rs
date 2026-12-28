//! `BlueprintOverlayRenderer` for a blueprint's section: what a click on it would take from the
//! player, what is missing and what it makes. Only the server can match recipes, so the client
//! asks it when it looks at another section, sneaks or not, and every ten ticks, as often as
//! Create works it out.

use super::{CHANNEL, LOOK, click, sheet_of, targeted};
use crate::glue::items::filters;
use crate::glue::logistics::names;
use crate::glue::overlay::{self, Lit, Output, Slot};
use crate::glue::{items, net};
use crate::platform::{
    ClientHost, Compound, DrawContext, EntityRef, GameMode, Host, ItemStack, PlayerRef, ServerHost,
    Tag,
};
use create_engine::blueprint::RESULT;
use std::cell::RefCell;

/// The stacks of each kind an overlay shows at most.
const SHOWN: usize = 9;
/// The items a filter is shown as, in turn, at most.
const TURNS: usize = 64;

/// A stack as the overlay shows it, with what a filter stands for.
#[derive(Clone)]
struct Wanted {
    stack: ItemStack,
    has: bool,
    turns: Vec<ItemStack>,
}

/// The server's answer.
struct Answer {
    wanted: Vec<Wanted>,
    /// None: the items there make nothing.
    result: Option<ItemStack>,
    craftable: bool,
}

/// What the client looks at (`lastTargetedSection`, `lastSneakState`) and the answer to it.
struct Look {
    at: (u32, usize),
    sneaking: bool,
    answer: Option<Answer>,
}

thread_local! {
    static LOOKED: RefCell<Option<Look>> = const { RefCell::new(None) };
    static TICKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(super) fn reset() {
    LOOKED.set(None);
    overlay::set_blueprint(false);
}

/// `BlueprintOverlayRenderer.tick`.
pub(super) fn client_tick(host: &mut dyn ClientHost) {
    let ticks = TICKS.get().wrapping_add(1);
    TICKS.set(ticks);
    let player = host.local_player();
    let target = player
        .filter(|p| p.game_mode(&*host) != Some(GameMode::Spectator))
        .and_then(|p| Some((p, targeted(&*host)?)));
    let Some((player, (e, section))) = target else {
        reset();
        return;
    };
    let sneaking = items::sneaking(&*host, player);
    let at = (e.id(), section);
    let ask = LOOKED.with_borrow_mut(|l| match l {
        Some(l) if l.at == at => {
            let turned = l.sneaking != sneaking;
            l.sneaking = sneaking;
            turned || ticks.is_multiple_of(10)
        }
        _ => {
            *l = Some(Look {
                at,
                sneaking,
                answer: None,
            });
            true
        }
    });
    overlay::set_blueprint(true);
    if ask {
        let mut out = vec![LOOK];
        out.extend(e.id().to_le_bytes());
        out.extend([section as u8, u8::from(sneaking)]);
        net::send_to_server(host, CHANNEL, &out);
    }
}

/// `insertItemStacked` one item at a time: like stacks grow together.
fn add(host: &dyn Host, to: &mut Vec<ItemStack>, stack: &ItemStack) {
    let max = crate::glue::logistics::items::max_stack(host, stack);
    let like = to
        .iter_mut()
        .find(|s| s.is_stackable_with(stack) && s.count() < max);
    if let Some(s) = like {
        let _ = s.set_count(s.count() + 1);
    } else if let Some(one) = crate::glue::packages::body::with_count(stack, 1) {
        to.push(one);
    }
}

/// `rebuild`, for the player who looks: told to their client.
pub(super) fn answer(
    host: &mut dyn ServerHost,
    player: PlayerRef,
    e: EntityRef,
    index: usize,
    sneaking: bool,
) {
    let Some(sheet) = sheet_of(host, e) else {
        return;
    };
    let Some(section) = sheet.sections.get(index) else {
        return;
    };
    let mut out = Compound::from([
        ("Id".into(), Tag::Int(e.id() as i32)),
        ("Section".into(), Tag::Int(index as i32)),
    ]);
    if section.items[..RESULT].iter().any(Option::is_some) {
        let (shown, stacks) = click::look(&*host, player, section, sneaking);
        let (mut has, mut missing) = (Vec::new(), Vec::new());
        for slot in shown.available {
            add(&*host, &mut has, &stacks[slot]);
        }
        for cell in shown.missing {
            if let Some(s) = &section.items[cell] {
                add(&*host, &mut missing, s);
            }
        }
        let made: u32 = shown.made.iter().map(|m| m.count).sum();
        let result = match shown.made.first() {
            Some(m) => crate::glue::packages::body::with_count(&m.what.output, made),
            None if shown.invalid => None,
            None => section.items[RESULT].clone(),
        };
        let host: &dyn Host = &*host;
        let slots = |list: Vec<ItemStack>| {
            let list = list.into_iter().take(SHOWN);
            Tag::List(list.filter_map(|s| slot_tag(host, &s)).collect())
        };
        out.insert("Has".into(), slots(has));
        out.insert("Missing".into(), slots(missing));
        if let Some(result) = result.and_then(|r| stack_tag(host, &r)) {
            out.insert("Result".into(), Tag::Compound(result));
        }
        out.insert("Craftable".into(), Tag::Byte(i8::from(made > 0)));
    }
    if let Ok(bytes) = Tag::Compound(out).to_network_bytes() {
        let mut message = vec![LOOK];
        message.extend(bytes);
        net::send_to_player(host, player, CHANNEL, &message);
    }
}

/// A stack without data no picture needs.
fn stack_tag(host: &dyn Host, stack: &ItemStack) -> Option<Compound> {
    let mut nbt = stack.to_nbt(host)?;
    names::cut(&mut nbt, names::SHOWN_BYTES);
    Some(nbt)
}

fn slot_tag(host: &dyn Host, stack: &ItemStack) -> Option<Tag> {
    let turns = filters::stands_for(host, stack, TURNS);
    let turns = turns.iter().filter_map(|s| stack_tag(host, s));
    Some(Tag::compound([
        ("Turns", Tag::List(turns.map(Tag::Compound).collect())),
        ("Stack", Tag::Compound(stack_tag(host, stack)?)),
    ]))
}

/// The server's answer, for the section still looked at.
pub(super) fn told(host: &dyn ClientHost, data: &[u8]) {
    let Ok((Tag::Compound(c), _)) = Tag::from_network_bytes(data, None) else {
        return;
    };
    let int = |key: &str| match c.get(&key.into()) {
        Some(Tag::Int(n)) => Some(*n),
        _ => None,
    };
    let (Some(id), Some(section)) = (int("Id"), int("Section")) else {
        return;
    };
    let stack = |t: Option<&Tag>| match t {
        Some(Tag::Compound(c)) => ItemStack::from_nbt(host, c),
        _ => None,
    };
    let read = |key: &str, has: bool| -> Vec<Wanted> {
        let Some(Tag::List(list)) = c.get(&key.into()) else {
            return Vec::new();
        };
        list.iter()
            .filter_map(|t| {
                let Tag::Compound(t) = t else {
                    return None;
                };
                let turns = match t.get(&"Turns".into()) {
                    Some(Tag::List(l)) => l.iter().filter_map(|t| stack(Some(t))).collect(),
                    _ => Vec::new(),
                };
                Some(Wanted {
                    stack: stack(t.get(&"Stack".into()))?,
                    has,
                    turns,
                })
            })
            .collect()
    };
    let mut wanted = read("Has", true);
    wanted.extend(read("Missing", false));
    let answer = Answer {
        wanted,
        result: stack(c.get(&"Result".into())),
        craftable: matches!(c.get(&"Craftable".into()), Some(Tag::Byte(1))),
    };
    LOOKED.with_borrow_mut(|l| {
        if let Some(l) = l
            && l.at == (id as u32, section as usize)
        {
            l.answer = Some(answer);
        }
    });
}

/// `BlueprintOverlayRenderer.renderOverlay`; nothing for an empty section.
pub(in crate::glue::items) fn render(host: &dyn ClientHost, draw: &mut dyn DrawContext) {
    if overlay::covered(host) {
        return;
    }
    LOOKED.with_borrow(|l| {
        let Some(a) = l.as_ref().and_then(|l| l.answer.as_ref()) else {
            return;
        };
        if a.wanted.is_empty() {
            return;
        }
        let turn = TICKS.get() as usize / 10;
        let slots: Vec<Slot> = a
            .wanted
            .iter()
            .map(|w| {
                let mut slot = Slot::wanted(w.stack.clone(), w.has);
                if !w.turns.is_empty() {
                    slot.stack = Some(w.turns[turn % w.turns.len()].clone());
                }
                slot
            })
            .collect();
        let barrier = || crate::glue::packages::body::new_stack(host, "minecraft:barrier", 1);
        let results = [a.result.clone().or_else(barrier)];
        let output = Output {
            results: &results,
            lit: if a.craftable {
                Lit::Craftable
            } else {
                Lit::Dark
            },
            bad: false,
        };
        overlay::render(draw, &slots, Some(&output));
    });
}
