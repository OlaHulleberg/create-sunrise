//! What trains got from the world and gave it while they stood at a stop. The railway's file has
//! the train and a column the chest or the postbox, written at other moments: after a crash what
//! was traded can be in both or in neither. So each trade has a number, as a cart's move has
//! ([`crate::cargo_log`]): the file with the other half names the last one it has, and the
//! railway's file the last of all. As a world opens, a trade the world has and its train lacks is
//! done to the train, and one the train has and the world lacks is undone. What was traded is
//! enough for that, where a cart's log has all that the cart held: a train holds far more than it
//! trades at a stop.

use std::collections::BTreeMap;

type Pos = [i32; 3];

/// A file that has the world's half of a trade, or can have it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum File {
    /// A column of a level.
    Column(usize, [i32; 2]),
    /// The stations' file, for the postbox there while its column is away.
    Mail(usize, Pos),
    /// A player's own.
    Player(u128),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Trade<T> {
    pub id: i64,
    /// The train's lasting key, and the carriage.
    pub train: u128,
    pub car: usize,
    /// The block it was with, and its level.
    pub at: Option<(usize, Pos)>,
    /// Any one of these with it is enough.
    pub files: Vec<File>,
    /// What the train got of each, or gave where that is below 0.
    pub goods: Vec<(T, i64)>,
    /// How much of each the player it was with held as the railway's file got it, or later; none
    /// if not looked at, [`UNKNOWN`] of what can't be told.
    pub held: Vec<i64>,
    /// Read back, and the other files not all looked at: whether the train on disk has it.
    pub aboard: Option<bool>,
    /// Read back, and what `aboard` says waits for the railway's file.
    pub unsure: bool,
    /// Read back, and its block has it, whatever its column names.
    there: bool,
    in_railway: bool,
    in_file: bool,
    /// The saves that ended since both had it.
    saves: u8,
}

impl<T> Trade<T> {
    pub fn new(
        id: i64,
        (train, car): (u128, usize),
        at: Option<(usize, Pos)>,
        files: Vec<File>,
        goods: Vec<(T, i64)>,
    ) -> Self {
        Self {
            id,
            train,
            car,
            at,
            files,
            goods,
            held: Vec::new(),
            aboard: None,
            unsure: false,
            there: false,
            in_railway: false,
            in_file: false,
            saves: 0,
        }
    }

    /// The one player it was with.
    fn player(&self) -> Option<u128> {
        match self.files[..] {
            [File::Player(player)] => Some(player),
            _ => None,
        }
    }

    /// No file names it: more can be told as the same trade.
    fn is_open(&self) -> bool {
        self.aboard.is_none() && !self.in_railway && !self.in_file
    }
}

/// What a player has of something isn't known.
pub const UNKNOWN: i64 = -1;

/// What a train is to get, or to lose where it is below 0, for the files to fit together.
#[derive(Clone, Debug, PartialEq)]
pub struct Owed<T> {
    pub train: u128,
    /// The carriage, block and player of the last trade that says so.
    pub car: usize,
    pub at: Option<(usize, Pos)>,
    pub player: Option<u128>,
    pub good: T,
    pub count: i64,
}

#[derive(Clone, Debug)]
pub struct TradeLog<T> {
    trades: Vec<Trade<T>>,
    /// Whether the log on disk lacks something.
    unfiled: bool,
    /// The last trade there was.
    last: i64,
    /// The last trade each file named as it was read.
    names: BTreeMap<File, i64>,
}

impl<T> Default for TradeLog<T> {
    fn default() -> Self {
        Self {
            trades: Vec::new(),
            unfiled: false,
            last: 0,
            names: BTreeMap::new(),
        }
    }
}

/// `goods` with `count` more of `good`.
pub fn add<T: PartialEq>(goods: &mut Vec<(T, i64)>, good: T, count: i64) {
    match goods.iter_mut().find(|g| g.0 == good) {
        Some(g) => g.1 += count,
        None => goods.push((good, count)),
    }
    goods.retain(|g| g.1 != 0);
}

impl<T: PartialEq> TradeLog<T> {
    /// `trade` happened, which is later than every other. The number its file is to name: that of
    /// one before it, if the two are told as one.
    pub fn traded(&mut self, trade: Trade<T>) -> i64 {
        self.unfiled = true;
        let same = |t: &&mut Trade<T>| {
            t.is_open()
                && (t.train, t.car, t.at) == (trade.train, trade.car, trade.at)
                && t.files == trade.files
        };
        if let Some(t) = self.trades.iter_mut().rev().find(same) {
            for (good, count) in trade.goods {
                add(&mut t.goods, good, count);
            }
            t.held.clear();
            return t.id;
        }
        self.last = self.last.max(trade.id);
        self.trades.push(trade);
        self.last
    }

    /// The last trade there was: what the railway's file names.
    pub fn last(&self) -> i64 {
        self.last
    }

    /// The railway's file was written.
    pub fn railway_written(&mut self) {
        for t in &mut self.trades {
            t.in_railway |= t.aboard.is_none();
        }
    }

    /// `holds` tells what a player has of what they traded, for the trades the railway's file has
    /// and their own lacks, and as it is about to be `written` all theirs lacks. What they put
    /// down since isn't theirs to lose as the game dies. Whether that changed.
    pub fn look(&mut self, written: bool, mut holds: impl FnMut(u128, &T) -> i64) -> bool {
        let has = |t: &Trade<T>| t.in_railway || written;
        let mut looked = Vec::new();
        for (i, t) in self.trades.iter().enumerate() {
            let Some(player) = t.player() else { continue };
            if t.aboard.is_some() || t.in_file || !has(t) {
                continue;
            }
            // What they traded since is undone with the railway's file as it is.
            let since = |good: &T| -> i64 {
                let later = self.trades.iter().filter(|t| t.player() == Some(player));
                let later = later.filter(|t| t.aboard.is_none() && !has(t));
                let same = later.flat_map(|t| &t.goods).filter(|g| g.0 == *good);
                same.map(|g| g.1).sum()
            };
            let held = |good: &T| match holds(player, good) {
                UNKNOWN => UNKNOWN,
                now => (now + since(good)).max(0),
            };
            looked.push((
                i,
                t.goods.iter().map(|g| &g.0).map(held).collect::<Vec<_>>(),
            ));
        }
        let mut changed = false;
        for (i, held) in looked {
            changed |= held != self.trades[i].held;
            self.trades[i].held = held;
        }
        self.unfiled |= changed;
        changed
    }

    /// `player` came with a file that names trade `name`, and `has` tells what they have by it. A
    /// trade it lacks and the train has is undone only as far as they lost by that, or got twice.
    pub fn player_came(&mut self, player: u128, name: i64, mut has: impl FnMut(&T) -> i64)
    where
        T: Clone,
    {
        let theirs = |t: &Trade<T>| {
            let undone = t.id > name && (t.unsure || t.aboard == Some(true));
            undone && t.player() == Some(player) && t.held.len() == t.goods.len()
        };
        let mut all: Vec<(T, i64, i64)> = Vec::new();
        for t in self.trades.iter().filter(|t| theirs(t)) {
            for ((good, count), held) in t.goods.iter().zip(&t.held) {
                match all.iter_mut().find(|a| a.0 == *good) {
                    Some(a) => (a.1, a.2) = (a.1 + count, *held),
                    None => all.push((good.clone(), *count, *held)),
                }
            }
        }
        for (good, net, held) in all {
            let had = has(&good);
            if held == UNKNOWN || had == UNKNOWN {
                continue;
            }
            // What they lost: the train gave it them, or it is with both where that is below 0.
            let lost = (held - had) * -net.signum();
            let mut done = net.abs() - lost.clamp(0, net.abs());
            for t in self.trades.iter_mut().filter(|t| theirs(t)) {
                let same = |g: &&mut (T, i64)| g.0 == good && g.1.signum() == net.signum();
                for g in t.goods.iter_mut().filter(same) {
                    let n = g.1.abs().min(done);
                    g.1 -= n * net.signum();
                    done -= n;
                }
            }
        }
    }

    /// `file` is written, with all that was traded with it. Whether the log has to be on disk
    /// first.
    pub fn written(&mut self, file: File) -> bool {
        let mut any = false;
        for t in self.trades.iter_mut().filter(|t| t.files.contains(&file)) {
            t.in_file |= t.aboard.is_none();
            any = true;
        }
        any && self.unfiled
    }

    /// A save ended, `flushed` when all of it is on the disk: a trade both files have by then is
    /// done with, or one save later.
    pub fn saved(&mut self, flushed: bool) {
        self.trades.retain_mut(|t| {
            if !(t.in_railway && t.in_file) {
                return true;
            }
            t.saves += 1;
            !(flushed || t.saves > 1)
        });
    }

    pub fn is_unfiled(&self) -> bool {
        self.unfiled
    }

    pub fn filed(&mut self) {
        self.unfiled = false;
    }

    pub fn is_empty(&self) -> bool {
        self.trades.is_empty()
    }

    pub fn trades(&self) -> &[Trade<T>] {
        &self.trades
    }

    /// The last trade `file` is to name; none when it has none to.
    pub fn name(&self, file: File) -> Option<i64> {
        let here = self.trades.iter().filter(|t| t.files.contains(&file));
        here.filter(|t| t.aboard.is_none()).map(|t| t.id).max()
    }

    /// A trade read back from the log on disk. New ones come after it.
    pub fn read(&mut self, mut trade: Trade<T>) {
        trade.unsure = trade.aboard.is_none();
        trade.aboard.get_or_insert(false);
        self.last = self.last.max(trade.id);
        self.trades.push(trade);
    }

    /// The railway's file was read after the log, and names trade `last`.
    pub fn railway_read(&mut self, last: i64) {
        self.last = self.last.max(last);
        for t in self.trades.iter_mut().filter(|t| t.unsure) {
            (t.aboard, t.unsure) = (Some(t.id <= last), false);
        }
    }

    /// The files whose names are still to be told.
    pub fn unread(&self) -> impl Iterator<Item = File> {
        let unread = self.trades.iter().filter(|t| t.aboard.is_some());
        let unread = unread.filter(|t| !self.is_there(t));
        let files = unread.flat_map(|t| &t.files);
        files.filter(|f| !self.names.contains_key(*f)).copied()
    }

    /// `file` names trade `name` as its last on disk, 0 for none.
    pub fn on_disk(&mut self, file: File, name: i64) {
        self.names.insert(file, name);
    }

    /// The block at `at` was brought up to what it was after change `id`.
    pub fn brought_up(&mut self, at: (usize, Pos), id: i64) {
        let here = self.trades.iter_mut().filter(|t| t.aboard.is_some());
        for t in here.filter(|t| t.at == Some(at) && t.id <= id) {
            t.there = true;
        }
    }

    fn is_there(&self, trade: &Trade<T>) -> bool {
        let names = |f| self.names.get(f).is_some_and(|name| *name >= trade.id);
        trade.there || trade.files.iter().any(names)
    }

    /// The trades read back whose files were all told of are done with: what their trains are to
    /// get or lose for that, all in all. The trains and the log are to be on disk at once then.
    pub fn settle(&mut self) -> Vec<Owed<T>> {
        let mut owed: Vec<Owed<T>> = Vec::new();
        for t in std::mem::take(&mut self.trades) {
            let there = self.is_there(&t);
            let told = there || t.files.iter().all(|f| self.names.contains_key(f));
            let Some(aboard) = t.aboard.filter(|_| told) else {
                self.trades.push(t);
                continue;
            };
            self.unfiled = true;
            if aboard == there {
                continue;
            }
            let player = t.files.iter().find_map(|f| match f {
                File::Player(player) => Some(*player),
                _ => None,
            });
            for (good, count) in t.goods {
                let count = if aboard { -count } else { count };
                let same = |o: &&mut Owed<T>| o.train == t.train && o.good == good;
                match owed.iter_mut().find(same) {
                    Some(o) => {
                        o.count += count;
                        if o.count.signum() == count.signum() {
                            (o.car, o.at, o.player) = (t.car, t.at, player);
                        }
                    }
                    None => owed.push(Owed {
                        train: t.train,
                        car: t.car,
                        at: t.at,
                        player,
                        good,
                        count,
                    }),
                }
            }
        }
        owed.retain(|o| o.count != 0);
        owed
    }

    /// Train `train` lacks `count` of `good` of what it was to lose: it gave them on to a player
    /// who isn't back yet, and gets so many fewer if they turn out not to have them.
    pub fn lacks(&mut self, train: u128, good: &T, mut count: i64) {
        let waits = self.trades.iter_mut().filter(|t| t.train == train);
        for t in waits {
            let Some(aboard) = t.aboard else { continue };
            for g in t.goods.iter_mut().filter(|g| g.0 == *good) {
                let gets = if aboard { -g.1 } else { g.1 };
                let fewer = gets.clamp(0, count);
                g.1 += if aboard { fewer } else { -fewer };
                count -= fewer;
            }
        }
    }

    /// The postboxes train `train`, which is taken apart, traded with and that may not be on disk.
    pub fn mail_of(&self, train: u128) -> impl Iterator<Item = (usize, Pos)> {
        let mail = |f: &File| matches!(f, File::Mail(..));
        let trades = self.trades.iter().filter(move |t| t.train == train);
        trades
            .filter(move |t| t.files.iter().any(mail))
            .filter_map(|t| t.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAIN: (u128, usize) = (7, 0);
    const BOX: Pos = [3, 64, 5];
    const COLUMN: File = File::Column(0, [0, 0]);
    const MAIL: File = File::Mail(0, BOX);

    fn trade(id: i64, files: &[File], count: i64) -> Trade<&'static str> {
        let goods = vec![("mail", count)];
        Trade::new(id, TRAIN, Some((0, BOX)), files.to_vec(), goods)
    }

    /// What the train that holds `has` of it holds once the world opens with the log and the
    /// files as they name their last trades.
    fn opened(log: &TradeLog<&'static str>, railway: i64, names: &[(File, i64)], has: i64) -> i64 {
        let mut next = TradeLog::default();
        for t in log.trades() {
            next.read(t.clone());
        }
        next.railway_read(railway);
        for (file, name) in names {
            next.on_disk(*file, *name);
        }
        let owed = next.settle();
        assert!(next.is_empty() && next.unread().next().is_none());
        has + owed.iter().map(|o| o.count).sum::<i64>()
    }

    #[test]
    fn mail_is_in_one_place_whichever_files_were_written() {
        for count in [-1, 1] {
            let mut log = TradeLog::default();
            assert_eq!(log.traded(trade(5, &[COLUMN, MAIL], count)), 5);
            let (before, after) = (1, 1 + count);
            for railway in [0, 5] {
                let has = if railway == 5 { after } else { before };
                for (column, mail) in [(0, 0), (0, 5), (5, 0), (5, 5), (9, 0)] {
                    let world_has = column.max(mail) >= 5;
                    let holds = opened(&log, railway, &[(COLUMN, column), (MAIL, mail)], has);
                    assert_eq!(
                        holds,
                        if world_has { after } else { before },
                        "{count} railway {railway} column {column} mail {mail}"
                    );
                }
            }
        }
    }

    /// It gave a player what it had got from a block: the block's column tells first that it
    /// never did.
    #[test]
    fn what_a_train_lacks_it_gets_no_second_time() {
        const PLAYER: File = File::Player(9);
        let mut log = TradeLog::default();
        log.read(trade(5, &[COLUMN], 41));
        log.read(trade(6, &[PLAYER], -61));
        log.railway_read(6);
        log.on_disk(COLUMN, 0);
        let owed = log.settle();
        assert_eq!(owed.iter().map(|o| o.count).collect::<Vec<_>>(), [-41]);
        // It has but 4.
        log.lacks(TRAIN.0, &"mail", 37);
        log.on_disk(PLAYER, 0);
        let owed = log.settle();
        assert_eq!(owed.iter().map(|o| o.count).collect::<Vec<_>>(), [24]);
    }

    /// The railway's file has what a player traded and theirs not: they kept it, put it into a
    /// chest, or had it from one.
    #[test]
    fn a_player_s_trade_is_undone_as_far_as_they_had_it() {
        const PLAYER: File = File::Player(9);
        // What the train got, what the player had by their file and then, and what it is to get.
        for (got, had, held, owed) in [
            (-64, 0, 64, 64),
            (-64, 0, 0, 0),
            (-64, 10, 30, 20),
            (-64, 100, 0, 0),
            (64, 64, 0, -64),
            (64, 0, 0, 0),
            (64, 64, 64, 0),
            (64, 10, 0, -10),
            (64, UNKNOWN, 0, -64),
            (-64, 0, UNKNOWN, 64),
        ] {
            let mut log = TradeLog::default();
            log.traded(trade(5, &[PLAYER], got));
            assert!(!log.look(false, |_, _| 7), "the railway's file lacks it");
            log.look(true, |_, _| 7);
            log.railway_written();
            log.filed();
            log.look(false, |_, _| held);
            assert!(log.is_unfiled());
            let mut next = TradeLog::default();
            next.read(log.trades()[0].clone());
            next.railway_read(5);
            next.player_came(9, 0, |_| had);
            next.on_disk(PLAYER, 0);
            let sum: i64 = next.settle().iter().map(|o| o.count).sum();
            assert_eq!(sum, owed, "got {got}, had {had}, held {held}");
        }
    }

    #[test]
    fn trades_are_told_as_one_until_a_file_names_them() {
        let mut log = TradeLog::default();
        assert_eq!(log.traded(trade(5, &[COLUMN], -4)), 5);
        assert_eq!(log.traded(trade(6, &[COLUMN], -4)), 5);
        assert_eq!(log.trades()[0].goods, [("mail", -8)]);
        assert!(log.written(COLUMN), "the log is to be on disk first");
        log.filed();
        assert!(!log.written(COLUMN));
        assert_eq!(log.traded(trade(7, &[COLUMN], -4)), 7);
        log.railway_written();
        assert_eq!(log.traded(trade(8, &[COLUMN], -4)), 8);
        for (column, gave) in [(0, 0), (5, 8), (7, 12), (8, 16)] {
            for (railway, has) in [(0, 64), (7, 52), (8, 48)] {
                assert_eq!(opened(&log, railway, &[(COLUMN, column)], has), 64 - gave);
            }
        }
    }

    #[test]
    fn one_is_done_with_once_both_files_are_on_disk() {
        let mut log = TradeLog::default();
        log.traded(trade(5, &[COLUMN], 1));
        log.railway_written();
        log.saved(true);
        assert!(!log.is_empty(), "the column may lack it");
        log.written(COLUMN);
        log.saved(false);
        assert!(!log.is_empty(), "the save may not be on disk");
        log.saved(false);
        assert!(log.is_empty());
        assert_eq!(log.last(), 5);
    }

    #[test]
    fn one_with_a_player_who_is_away_waits_and_a_second_crash_changes_nothing() {
        let player = File::Player(1);
        let mut log = TradeLog::default();
        log.traded(trade(5, &[player], 64));
        log.railway_read(4);
        let mut next = TradeLog::default();
        next.read(log.trades()[0].clone());
        next.railway_read(4);
        assert_eq!(next.unread().collect::<Vec<_>>(), [player]);
        assert!(next.settle().is_empty());
        // Another trade, and a save: the railway's file names both, the train lacks the first.
        assert_eq!(next.traded(trade(6, &[COLUMN], 1)), 6);
        next.railway_written();
        next.written(COLUMN);
        next.saved(true);
        next.saved(true);
        assert_eq!(next.trades().len(), 1);
        assert_eq!(next.name(player), None, "they were not asked yet");
        let all = [(player, 5)];
        assert_eq!(opened(&next, 6, &all, 1), 65);
        assert_eq!(opened(&next, 6, &[(player, 0)], 1), 1);
    }

    /// Trains trade with columns, postboxes and players at random, each file is written at random
    /// moments, and the game dies, again while it puts that right: everything is there once.
    #[test]
    fn nothing_is_lost_or_doubled_wherever_the_game_dies() {
        let mut seed = 1_u64;
        let mut pick = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005);
            seed = seed.wrapping_add(1);
            (seed >> 33) % n
        };
        let files = [COLUMN, File::Column(1, [4, 4]), File::Player(3)];
        for world in 0..20_000 {
            let mut log = TradeLog::<&str>::default();
            // What each file's place and the train hold, now and on disk, and the names there.
            let mut now = ([100_i64; 3], 100_i64);
            let mut disk = now;
            let mut names = ([0_i64; 3], 0_i64);
            let mut filed: Vec<Trade<&str>> = Vec::new();
            for id in 1..=pick(40) as i64 {
                match pick(6) {
                    0 => {
                        filed = log.trades().to_vec();
                        log.filed();
                        log.railway_written();
                        (disk.1, names.1) = (now.1, log.last());
                    }
                    1 => {
                        let f = pick(3) as usize;
                        if log.written(files[f]) {
                            filed = log.trades().to_vec();
                            log.filed();
                        }
                        disk.0[f] = now.0[f];
                        names.0[f] = names.0[f].max(log.name(files[f]).unwrap_or(0));
                    }
                    _ => {
                        let f = pick(3) as usize;
                        let n = pick(9) as i64 - 4;
                        now.0[f] -= n;
                        now.1 += n;
                        let goods = vec![("gold", n)];
                        log.traded(Trade::new(id, TRAIN, None, vec![files[f]], goods));
                    }
                }
            }
            for _ in 0..2 {
                let mut next = TradeLog::default();
                filed.iter().for_each(|t| next.read(t.clone()));
                next.railway_read(names.1);
                let mut train = disk.1;
                for (f, file) in files.iter().enumerate() {
                    next.on_disk(*file, names.0[f]);
                    let owed = next.settle();
                    train += owed.iter().map(|o| o.count).sum::<i64>();
                    if pick(3) == 0 {
                        // The railway's file, with the log in it, and then the game dies.
                        (disk.1, names.1) = (train, next.last());
                        filed = next.trades().to_vec();
                        break;
                    }
                }
                if next.is_empty() {
                    assert_eq!(train + disk.0.iter().sum::<i64>(), 400, "world {world}");
                }
            }
        }
    }
}
