//! The goggle and hover texts of blocks whose contents a client isn't told: a client looking at
//! one asks the server ([`Target`]), which answers with the lines ([`Hover`]) for the client to
//! put in its language. Create reads them from what each block entity syncs.

use crate::Block;
use crate::parts::is_kinetic;

const WHITE: u32 = 0xFF_FFFF;
const GRAY: u32 = 0xAA_AAAA;
const DARK_GRAY: u32 = 0x55_5555;
const GREEN: u32 = 0x55_FF55;
const YELLOW: u32 = 0xFF_FF55;
const BLUE: u32 = 0x55_55FF;

/// What a client looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Block([i32; 3]),
    Train(u32),
}

/// A part of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    /// A lang key and its arguments.
    Key(String, Vec<Piece>),
    /// The description name of an item, as the glue names stacks.
    Item(String),
    /// The name of a fluid, by its key ([`crate::tank::Fluid::key`]).
    Fluid(String),
    /// A number (`CreateLang.number`).
    Number(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A line (`forGoggles`): its indent and its coloured parts.
    Line(u8, Vec<(Piece, u32)>),
    /// `TooltipHelper.addHint`: the key of its text; its title's is `<key>.title`.
    Hint(String),
}

/// What a block or train tells.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    /// With goggles worn (`addToGoggleTooltip`).
    pub goggles: Vec<Entry>,
    /// With or without them (`addToTooltip`).
    pub always: Vec<Entry>,
}

/// An item's name and its count.
pub type Stack = (String, u32);

/// What the server knows of the thing looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Facts {
    Basin {
        items: Vec<Stack>,
        /// Each tank's fluid, by its key, and millibuckets.
        fluids: Vec<(String, u32)>,
    },
    Deployer {
        using: bool,
        held: Option<Stack>,
        speed: f32,
        overflow: bool,
    },
    Arm {
        targets: bool,
    },
    HosePulley {
        infinite: bool,
    },
    Chute {
        pull: f32,
        push: f32,
        item: Option<Stack>,
    },
    BrassTunnel {
        stacks: Vec<Stack>,
    },
    Frogport {
        failed_export: bool,
    },
    StockTicker {
        /// The payments by count, for a player who may take them.
        payments: Vec<Stack>,
    },
    Train {
        derailed: bool,
    },
}

/// Whether a client asks for `block`'s texts: some only show with goggles worn.
pub fn asks(block: Block, goggles: bool) -> bool {
    match block {
        Block::Deployer | Block::MechanicalArm | Block::PackageFrogport | Block::StockTicker => {
            true
        }
        Block::Basin
        | Block::HosePulley
        | Block::Chute
        | Block::SmartChute
        | Block::BrassTunnel => goggles,
        _ => false,
    }
}

/// `IHaveHoveringInformation`: with one of these looked at, no train behind the crosshair tells
/// it derailed.
pub fn has_hovering(block: Block) -> bool {
    is_kinetic(block)
        || matches!(
            block,
            Block::PackageFrogport
                | Block::StockTicker
                | Block::AndesiteFunnel
                | Block::BrassFunnel
                | Block::AndesiteBeltFunnel
                | Block::BrassBeltFunnel
        )
}

fn key(key: &str) -> Piece {
    Piece::Key(format!("create.{key}"), Vec::new())
}

fn line(piece: Piece, colour: u32) -> Entry {
    Entry::Line(0, vec![(piece, colour)])
}

fn counted(key: &str, (item, count): Stack) -> Piece {
    Piece::Key(
        format!("create.{key}"),
        vec![Piece::Item(item), Piece::Text(count.to_string())],
    )
}

fn hint(shown: bool, name: &str) -> Vec<Entry> {
    shown
        .then(|| Entry::Hint(format!("create.hint.{name}")))
        .into_iter()
        .collect()
}

/// The texts of `facts`.
pub fn hover(facts: Facts) -> Hover {
    let mut goggles = Vec::new();
    let mut always = Vec::new();
    match facts {
        Facts::Basin { items, fluids } => {
            goggles.extend(items.into_iter().map(|(item, n)| {
                Entry::Line(
                    1,
                    vec![
                        (Piece::Item(item), GRAY),
                        (Piece::Text(format!(" x{n}")), GREEN),
                    ],
                )
            }));
            goggles.extend(fluids.into_iter().map(|(fluid, n)| {
                Entry::Line(
                    1,
                    vec![
                        (Piece::Fluid(fluid), GRAY),
                        (Piece::Text(" ".into()), GRAY),
                        (Piece::Number(n), BLUE),
                        (key("generic.unit.millibuckets"), BLUE),
                    ],
                )
            }));
            if !goggles.is_empty() {
                goggles.insert(0, line(key("gui.goggles.basin_contents"), WHITE));
            }
        }
        Facts::Deployer {
            using,
            held,
            speed,
            overflow,
        } => {
            goggles.push(line(key("tooltip.deployer.header"), WHITE));
            let mode = if using { "using" } else { "punching" };
            goggles.push(line(key(&format!("tooltip.deployer.{mode}")), YELLOW));
            goggles.extend(held.map(|s| line(counted("tooltip.deployer.contains", s), GREEN)));
            always = hint(speed != 0.0 && overflow, "full_deployer");
        }
        Facts::Arm { targets } => always = hint(!targets, "mechanical_arm_no_targets"),
        Facts::HosePulley { infinite } => goggles = hint(infinite, "hose_pulley"),
        Facts::Chute { pull, push, item } => {
            goggles.push(line(key("tooltip.chute.header"), WHITE));
            if pull == 0.0 && push == 0.0 {
                goggles.push(line(key("tooltip.chute.no_fans_attached"), GRAY));
            }
            if pull != 0.0 {
                let way = if pull > 0.0 { "pull_up" } else { "push_down" };
                goggles.push(line(key(&format!("tooltip.chute.fans_{way}")), GRAY));
            }
            if push != 0.0 {
                let way = if push > 0.0 { "push_up" } else { "pull_down" };
                goggles.push(line(key(&format!("tooltip.chute.fans_{way}")), GRAY));
            }
            let down = crate::chute::item_motion(push, pull) < 0.0;
            let way = if down { "down" } else { "up" };
            goggles.push(Entry::Line(
                0,
                vec![
                    (Piece::Text("-> ".into()), YELLOW),
                    (key(&format!("tooltip.chute.items_move_{way}")), YELLOW),
                ],
            ));
            goggles.extend(item.map(|s| line(counted("tooltip.chute.contains", s), GREEN)));
        }
        Facts::BrassTunnel { stacks } => {
            if !stacks.is_empty() {
                goggles.push(line(key("tooltip.brass_tunnel.contains"), WHITE));
                goggles.extend(
                    stacks
                        .into_iter()
                        .map(|s| line(counted("tooltip.brass_tunnel.contains_entry", s), GRAY)),
                );
                goggles.push(line(key("tooltip.brass_tunnel.retrieve"), DARK_GRAY));
            }
        }
        Facts::Frogport { failed_export } => always = hint(failed_export, "blocked_frogport"),
        Facts::StockTicker { payments } => {
            if !payments.is_empty() {
                always.push(line(key("stock_ticker.contains_payments"), WHITE));
                always.extend(payments.into_iter().map(|(item, n)| {
                    Entry::Line(
                        0,
                        vec![
                            (Piece::Item(item), GREEN),
                            (Piece::Text(format!(" x{n}")), GREEN),
                        ],
                    )
                }));
                always.push(line(key("stock_ticker.click_to_retrieve"), GRAY));
            }
        }
        Facts::Train { derailed } => always = hint(derailed, "derailed_train"),
    }
    Hover { goggles, always }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes::<1>().map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.bytes().map(i32::from_le_bytes)
    }

    fn text(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        String::from_utf8(head.to_vec()).ok()
    }

    fn target(&mut self) -> Option<Target> {
        Some(match self.u8()? {
            0 => Target::Block([self.i32()?, self.i32()?, self.i32()?]),
            1 => Target::Train(self.u32()?),
            _ => return None,
        })
    }

    /// A key's arguments hold no keys.
    fn piece(&mut self, keys: bool) -> Option<Piece> {
        Some(match self.u8()? {
            0 => Piece::Text(self.text()?),
            1 => Piece::Item(self.text()?),
            2 if keys => {
                let key = self.text()?;
                let n = self.u8()?;
                let args = (0..n).map(|_| self.piece(false)).collect::<Option<_>>()?;
                Piece::Key(key, args)
            }
            3 => Piece::Fluid(self.text()?),
            4 => Piece::Number(self.u32()?),
            _ => return None,
        })
    }

    fn entries(&mut self) -> Option<Vec<Entry>> {
        let n = self.u8()?;
        (0..n)
            .map(|_| {
                Some(match self.u8()? {
                    0 => {
                        let (indent, n) = (self.u8()?, self.u8()?);
                        let pieces = (0..n)
                            .map(|_| Some((self.piece(true)?, self.u32()?)))
                            .collect::<Option<_>>()?;
                        Entry::Line(indent, pieces)
                    }
                    1 => Entry::Hint(self.text()?),
                    _ => return None,
                })
            })
            .collect()
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
}

fn put_piece(out: &mut Vec<u8>, piece: &Piece) {
    match piece {
        Piece::Text(t) => {
            out.push(0);
            put_text(out, t);
        }
        Piece::Item(t) => {
            out.push(1);
            put_text(out, t);
        }
        Piece::Key(k, args) => {
            out.push(2);
            put_text(out, k);
            out.push(args.len() as u8);
            args.iter().for_each(|a| put_piece(out, a));
        }
        Piece::Fluid(t) => {
            out.push(3);
            put_text(out, t);
        }
        Piece::Number(n) => {
            out.push(4);
            out.extend(n.to_le_bytes());
        }
    }
}

fn put_entries(out: &mut Vec<u8>, entries: &[Entry]) {
    let entries = &entries[..entries.len().min(255)];
    out.push(entries.len() as u8);
    for e in entries {
        match e {
            Entry::Line(indent, pieces) => {
                out.extend([0, *indent, pieces.len() as u8]);
                for (piece, colour) in pieces {
                    put_piece(out, piece);
                    out.extend(colour.to_le_bytes());
                }
            }
            Entry::Hint(k) => {
                out.push(1);
                put_text(out, k);
            }
        }
    }
}

impl Target {
    /// A client's question.
    pub fn encode(self) -> Vec<u8> {
        match self {
            Target::Block(pos) => {
                let mut out = vec![0];
                out.extend(pos.into_iter().flat_map(i32::to_le_bytes));
                out
            }
            Target::Train(id) => {
                let mut out = vec![1];
                out.extend(id.to_le_bytes());
                out
            }
        }
    }

    pub fn decode(data: &[u8]) -> Option<Target> {
        let mut r = Reader(data);
        r.target().filter(|_| r.0.is_empty())
    }
}

impl Hover {
    /// The server's answer about `target`.
    pub fn encode(&self, target: Target) -> Vec<u8> {
        let mut out = target.encode();
        put_entries(&mut out, &self.goggles);
        put_entries(&mut out, &self.always);
        out
    }

    pub fn decode(data: &[u8]) -> Option<(Target, Hover)> {
        let mut r = Reader(data);
        let target = r.target()?;
        let (goggles, always) = (r.entries()?, r.entries()?);
        r.0.is_empty()
            .then_some((target, Hover { goggles, always }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stack(item: &str, n: u32) -> Stack {
        (item.into(), n)
    }

    fn show(entries: &[Entry]) -> Vec<String> {
        fn piece(p: &Piece) -> String {
            match p {
                Piece::Text(t) => t.clone(),
                Piece::Item(i) => format!("<{i}>"),
                Piece::Fluid(f) => format!("<{f}>"),
                Piece::Number(n) => format!("#{n}"),
                Piece::Key(k, args) if args.is_empty() => k.clone(),
                Piece::Key(k, args) => {
                    let args: Vec<_> = args.iter().map(piece).collect();
                    format!("{k}({})", args.join(","))
                }
            }
        }
        entries
            .iter()
            .map(|e| match e {
                Entry::Line(indent, pieces) => {
                    let text: String = pieces.iter().map(|(p, _)| piece(p)).collect();
                    format!("{indent}:{text}")
                }
                Entry::Hint(k) => format!("hint:{k}"),
            })
            .collect()
    }

    #[test]
    fn a_basin_lists_its_items_then_its_fluids_and_nothing_when_empty() {
        let told = hover(Facts::Basin {
            items: vec![stack("minecraft:stone", 5)],
            fluids: vec![("minecraft:water".into(), 1500)],
        });
        assert_eq!(
            show(&told.goggles),
            [
                "0:create.gui.goggles.basin_contents",
                "1:<minecraft:stone> x5",
                "1:<minecraft:water> #1500create.generic.unit.millibuckets",
            ]
        );
        let empty = hover(Facts::Basin {
            items: Vec::new(),
            fluids: Vec::new(),
        });
        assert_eq!(empty, Hover::default());
    }

    #[test]
    fn a_deployer_tells_its_mode_and_hand_and_hints_when_full_and_turning() {
        let of = |using, held, speed, overflow| {
            hover(Facts::Deployer {
                using,
                held,
                speed,
                overflow,
            })
        };
        let told = of(true, Some(stack("a:b", 3)), 16.0, true);
        assert_eq!(
            show(&told.goggles),
            [
                "0:create.tooltip.deployer.header",
                "0:create.tooltip.deployer.using",
                "0:create.tooltip.deployer.contains(<a:b>,3)",
            ]
        );
        assert_eq!(show(&told.always), ["hint:create.hint.full_deployer"]);
        assert!(of(true, None, 0.0, true).always.is_empty());
        assert!(of(true, None, 16.0, false).always.is_empty());
        assert_eq!(
            show(&of(false, None, 0.0, false).goggles)[1..],
            ["0:create.tooltip.deployer.punching"]
        );
    }

    #[test]
    fn a_chute_tells_its_fans_and_the_way_its_items_move() {
        let of = |pull, push| {
            show(
                &hover(Facts::Chute {
                    pull,
                    push,
                    item: None,
                })
                .goggles,
            )[1..]
                .join(" ")
                .replace("0:create.tooltip.chute.", "")
                .replace("create.tooltip.chute.", "")
        };
        assert_eq!(of(0.0, 0.0), "no_fans_attached 0:-> items_move_down");
        assert_eq!(of(0.0, 256.0), "fans_push_up 0:-> items_move_up");
        assert_eq!(of(256.0, 0.0), "fans_pull_up 0:-> items_move_up");
        assert_eq!(of(-256.0, 0.0), "fans_push_down 0:-> items_move_down");
        assert_eq!(of(0.0, -256.0), "fans_pull_down 0:-> items_move_down");
    }

    #[test]
    fn the_rest_tell_only_when_there_is_something() {
        let tunnel = hover(Facts::BrassTunnel {
            stacks: vec![stack("a:b", 2)],
        });
        assert_eq!(tunnel.goggles.len(), 3);
        let none = hover(Facts::BrassTunnel { stacks: Vec::new() });
        assert_eq!(none, Hover::default());
        let paid = hover(Facts::StockTicker {
            payments: vec![stack("a:b", 2), stack("a:c", 1)],
        });
        assert_eq!(
            show(&paid.always),
            [
                "0:create.stock_ticker.contains_payments",
                "0:<a:b> x2",
                "0:<a:c> x1",
                "0:create.stock_ticker.click_to_retrieve",
            ]
        );
        for (facts, name) in [
            (Facts::Arm { targets: false }, "mechanical_arm_no_targets"),
            (
                Facts::Frogport {
                    failed_export: true,
                },
                "blocked_frogport",
            ),
            (Facts::Train { derailed: true }, "derailed_train"),
        ] {
            assert_eq!(
                show(&hover(facts).always),
                [format!("hint:create.hint.{name}")]
            );
        }
        let hose = hover(Facts::HosePulley { infinite: true });
        assert_eq!(show(&hose.goggles), ["hint:create.hint.hose_pulley"]);
        for facts in [
            Facts::Arm { targets: true },
            Facts::Frogport {
                failed_export: false,
            },
            Facts::Train { derailed: false },
            Facts::HosePulley { infinite: false },
            Facts::StockTicker {
                payments: Vec::new(),
            },
        ] {
            assert_eq!(hover(facts), Hover::default());
        }
    }

    #[test]
    fn a_question_and_its_answer_read_back_and_a_damaged_one_reads_as_none() {
        let told = hover(Facts::Deployer {
            using: true,
            held: Some(stack("a:b", 3)),
            speed: 8.0,
            overflow: true,
        });
        let basin = hover(Facts::Basin {
            items: Vec::new(),
            fluids: vec![("minecraft:lava".into(), 1500)],
        });
        let answers = [
            (Target::Block([-1, 64, 7]), told),
            (Target::Block([0; 3]), basin),
            (Target::Train(9), Hover::default()),
        ];
        for (target, told) in answers {
            assert_eq!(Target::decode(&target.encode()), Some(target));
            let data = told.encode(target);
            assert_eq!(Hover::decode(&data), Some((target, told)));
            for cut in 0..data.len() {
                assert_eq!(Hover::decode(&data[..cut]), None);
            }
        }
    }

    #[test]
    fn without_goggles_only_blocks_that_can_hint_are_asked_about() {
        for block in [Block::Deployer, Block::MechanicalArm, Block::StockTicker] {
            assert!(asks(block, false) && asks(block, true), "{block:?}");
        }
        for block in [Block::Basin, Block::HosePulley, Block::BrassTunnel] {
            assert!(!asks(block, false) && asks(block, true), "{block:?}");
        }
        assert!(!asks(Block::Shaft, true));
    }
}
