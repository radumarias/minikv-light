//! What a node keeps on its disk: the file `minikv.node`, made like that of a store (see
//! `store.rs`), so a stop at any moment does no harm and damage is found.
//!
//! It holds the entries of the log that all nodes of the group share, and a `NODE_STATE`
//! record for what else the node must not forget. The entries have the numbers 1, 2, 3
//! and so on, called `index` here. An entry whose index was there before takes the place
//! of the older one and of all behind that. In memory are the keys, and where the value of
//! each is in the file. There is also a hash of 64 bits of each value, so that a `swap` can compare
//! without waiting for the disk. It starts anew with random numbers each time the node starts, so no
//! two values that anybody compares will ever have the same one.
//!
//! The value of an entry starts with its index, its term and N, 8 bytes each.
//!
//! The log has a time of its own: the latest one that is in any entry so far. A key has ended when the
//! log has reached its end, and not before that, whatever any clock says. So it ends at the same place
//! among the writes for all nodes and for ever. A bit later it is dropped from memory. `raft.rs` says how the
//! time gets into the log.

use crate::clock;
use crate::store::{
    self, damaged, Batch, Data, Doing, Part, Place, Record, Result, Trouble, Walk, FRONT, NEVER, NODE_DEL, NODE_FRONT,
    NODE_NAME, NODE_PUT, NODE_PUT_UNTIL, NODE_START, NODE_STATE, NODE_TIME, NODE_TIMES, SUM,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs::{self, File};
use std::hash::{BuildHasher, RandomState};
use std::io::ErrorKind;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_NODES: usize = 7;

/// Term and index of an entry. The bigger one is from the log that knows more.
pub type Position = (u64, u64);

/// In `State::vote`.
pub const NO_VOTE: u8 = 255;
/// This node may have voted in this term, but doesn't know for whom.
pub const VOTE_LOST: u8 = 254;

/// There is a place in memory for one entry of so many.
const MARK_EVERY: u64 = 64;

/// So many keys that have ended are dropped with each entry. Millions may end at once, and dropping them
/// all together would hold up the group.
const DROP: usize = 4;

/// What a node must not forget, beside the entries.
#[derive(Clone, PartialEq, Debug)]
pub struct State {
    pub me: u8,
    /// The addresses of all nodes, as they were typed.
    pub list: String,
    /// A random number for this folder.
    pub folder: u64,
    /// The folder of each node when that node first took part, or 0.
    pub known: [u64; MAX_NODES],
    /// Does this node take part already? See `raft.rs`.
    pub member: bool,
    pub term: u64,
    pub vote: u8,
    /// Entries up to this index are confirmed for ever.
    pub commit: u64,
    /// The node had an older folder, and the entries that it confirmed there go no further than this.
    pub floor: Position,
}

impl State {
    pub fn new(me: usize, list: &str, folder: u64) -> State {
        State {
            me: me as u8,
            list: list.into(),
            folder,
            known: [0; MAX_NODES],
            member: false,
            term: 0,
            vote: NO_VOTE,
            commit: 0,
            floor: (0, 0),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut b = vec![self.me, self.member as u8, self.vote];
        for word in [self.folder, self.term, self.commit, self.floor.0, self.floor.1].iter().chain(&self.known) {
            b.extend(word.to_le_bytes());
        }
        b.extend(self.list.as_bytes());
        b
    }

    fn parse(b: &[u8]) -> Option<State> {
        let (front, rest) = b.split_at_checked(3)?;
        let (words, list) = rest.split_at_checked(8 * (5 + MAX_NODES))?;
        let word = |i: usize| word_at(words, i);
        Some(State {
            me: front[0],
            member: front[1] == 1,
            vote: front[2],
            folder: word(0),
            term: word(1),
            commit: word(2),
            floor: (word(3), word(4)),
            known: std::array::from_fn(|i| word(5 + i)),
            list: String::from_utf8(list.into()).ok()?,
        })
    }
}

/// The word with this number.
fn word_at(bytes: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(bytes[8 * i..][..8].try_into().unwrap())
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What<'a> {
    Put(&'a [u8], &'a [u8]),
    /// The key ends by itself. Both times are in milliseconds since 1970, `time` is that of the write.
    PutUntil {
        key: &'a [u8],
        value: &'a [u8],
        time: u64,
        end: u64,
    },
    Del(&'a [u8]),
    /// It is this late now, so some keys have ended.
    Time(u64),
    /// Each node that begins to decide writes one. In the very first one is a random number for the group.
    Start(&'a [u8]),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Entry<'a> {
    pub index: u64,
    pub term: u64,
    /// How many writes there are up to here.
    pub n: u64,
    pub what: What<'a>,
}

impl<'a> Entry<'a> {
    /// The entry in a record of the file. None if the record is something else.
    fn of(r: Record<'a>) -> Option<Entry<'a>> {
        if r.kind == NODE_STATE || r.value.len() < NODE_FRONT {
            return None;
        }
        let (front, rest) = r.value.split_at(NODE_FRONT);
        let what = match r.kind {
            NODE_PUT => What::Put(r.key, rest),
            NODE_PUT_UNTIL => {
                What::PutUntil { key: r.key, value: &rest[NODE_TIMES..], time: word_at(rest, 0), end: word_at(rest, 1) }
            }
            NODE_DEL => What::Del(r.key),
            NODE_TIME => What::Time(word_at(rest, 0)),
            NODE_START => What::Start(r.key),
            _ => return None,
        };
        Some(Entry { index: word_at(front, 0), term: word_at(front, 1), n: word_at(front, 2), what })
    }

    /// The kind, key and value for its record. The other way round.
    fn record(&self) -> (u8, &'a [u8], Vec<u8>) {
        let (kind, key, times, value): (_, _, &[u64], _) = match &self.what {
            What::Put(key, value) => (NODE_PUT, *key, &[], *value),
            What::PutUntil { key, value, time, end } => (NODE_PUT_UNTIL, *key, &[*time, *end], *value),
            What::Del(key) => (NODE_DEL, *key, &[], &b""[..]),
            What::Time(time) => (NODE_TIME, &b""[..], &[*time], &b""[..]),
            What::Start(group) => (NODE_START, *group, &[], &b""[..]),
        };
        let mut full = Vec::with_capacity(NODE_FRONT + NODE_TIMES + value.len());
        for word in [self.index, self.term, self.n].iter().chain(times) {
            full.extend(word.to_le_bytes());
        }
        full.extend(value);
        (kind, key, full)
    }
}

/// An entry that isn't confirmed yet, without its value.
struct Coming {
    term: u64,
    n: u64,
    /// The time of the log up to here.
    time: u64,
    kind: u8,
    key: Vec<u8>,
    /// If it is a `put`.
    kept: Option<Kept>,
}

/// What is in memory of a value.
#[derive(Clone, Copy)]
pub struct Kept {
    pub found: Found,
    hash: u64,
    end: u64,
}

impl Coming {
    fn changes(&self) -> bool {
        self.kept.is_some() || self.kind == NODE_DEL
    }

    fn ends(&self) -> bool {
        self.kept.is_some_and(|kept| kept.end != NEVER)
    }
}

/// Where the value of a key is: the index of its entry, and the place of that.
pub type Found = (u64, Place);

/// The part that is known from reading the file from its start to its end.
struct Known {
    state: State,
    /// The confirmed keys, also some that have ended a short while ago.
    keys: BTreeMap<Vec<u8>, Kept>,
    /// Those of them that will end, sorted by that.
    ending: BTreeSet<(u64, Vec<u8>)>,
    /// The time of the log up to the last confirmed entry.
    commit_time: u64,
    hasher: RandomState,
    /// Term and N of the last confirmed entry, or 0.
    commit_term: u64,
    commit_n: u64,
    /// The random number of the group, or 0 if this node doesn't know it yet.
    group: u64,
    /// What isn't confirmed yet, right behind `state.commit`.
    coming: VecDeque<Coming>,
    /// How many of them have an end.
    coming_ends: usize,
    /// The keys that those change, each with the index of the last such entry. Only there from the first
    /// `swap` on until nothing is coming any more.
    changing: Option<HashMap<Vec<u8>, u64>>,
    /// Some entries and their places: every 64th, and each that took the place of an older one. Between
    /// two of them the entries stand in their order in the file.
    marks: BTreeMap<u64, Place>,
}

impl Known {
    fn last(&self) -> u64 {
        self.state.commit + self.coming.len() as u64
    }

    fn time(&self) -> u64 {
        self.coming.back().map_or(self.commit_time, |c| c.time)
    }

    /// Takes in an entry, which is at that place. It isn't confirmed yet.
    fn add(&mut self, Entry { index, term, n, what }: Entry, place: Place) {
        if index <= self.last() {
            self.coming.truncate((index - self.state.commit - 1) as usize);
            self.coming_ends = self.coming.iter().filter(|c| c.ends()).count();
            self.changing = None;
            self.marks.split_off(&index);
            self.marks.insert(index, place);
        } else if index % MARK_EVERY == 1 {
            self.marks.insert(index, place);
        }
        let keep = |value: &[u8], end| Some(Kept { found: (index, place), hash: self.hasher.hash_one(value), end });
        let (kind, key, kept, time) = match what {
            What::Put(key, value) => (NODE_PUT, key, keep(value, NEVER), 0),
            What::PutUntil { key, value, time, end } => (NODE_PUT_UNTIL, key, keep(value, end), time),
            What::Del(key) => (NODE_DEL, key, None, 0),
            What::Time(time) => (NODE_TIME, &b""[..], None, time),
            What::Start(group) => (NODE_START, group, None, 0),
        };
        let coming = Coming { term, n, time: time.max(self.time()), kind, key: key.into(), kept };
        if let Some(changing) = self.changing.as_mut().filter(|_| coming.changes()) {
            changing.insert(coming.key.clone(), index);
        }
        self.coming_ends += coming.ends() as usize;
        self.coming.push_back(coming);
    }

    /// Confirms the next entry.
    fn confirm(&mut self) {
        let entry = self.coming.pop_front().expect("only what is there gets confirmed");
        self.coming_ends -= entry.ends() as usize;
        self.state.commit += 1;
        (self.commit_term, self.commit_n) = (entry.term, entry.n);
        if self.coming.is_empty() {
            self.changing = None;
        } else if let Some(changing) = &mut self.changing {
            if changing.get(&entry.key) == Some(&self.state.commit) {
                changing.remove(&entry.key);
            }
        }
        if entry.changes() {
            let old =
                if entry.kept.is_some() { self.keys.get(&entry.key).copied() } else { self.keys.remove(&entry.key) };
            if let Some(Kept { end, .. }) = old.filter(|old| old.end != NEVER) {
                self.ending.remove(&(end, entry.key.clone()));
            }
        }
        if let Some(kept) = entry.kept {
            if kept.end != NEVER {
                self.ending.insert((kept.end, entry.key.clone()));
            }
            self.keys.insert(entry.key, kept);
        } else if entry.kind == NODE_START && self.state.commit == 1 && entry.key.len() == 8 {
            self.group = word_at(&entry.key, 0);
        }
        self.commit_time = entry.time;
        for _ in 0..DROP {
            if self.ending.first().is_none_or(|(end, _)| *end > self.commit_time) {
                break;
            }
            let (_, key) = self.ending.pop_first().expect("it was there");
            self.keys.remove(&key);
        }
    }

    /// What a key holds after the last confirmed entry.
    fn get(&self, key: &[u8]) -> Option<Kept> {
        self.keys.get(key).copied().filter(|kept| kept.end > self.commit_time)
    }

    /// What a key holds after the last entry, whether that is confirmed or not. None if it has ended.
    fn newest(&mut self, key: &[u8]) -> Option<Kept> {
        let time = self.time();
        let (first, coming) = (self.state.commit + 1, &self.coming);
        let changing = self.changing.get_or_insert_with(|| {
            let changes = (first..).zip(coming).filter(|(_, entry)| entry.changes());
            changes.map(|(index, entry)| (entry.key.clone(), index)).collect()
        });
        let kept = match changing.get(key) {
            Some(index) => coming[(index - first) as usize].kept,
            None => self.keys.get(key).copied(),
        };
        kept.filter(|kept| kept.end > time)
    }

    /// Takes in a record of the file. The error says what is wrong with it.
    fn read(&mut self, r: Record, place: Place) -> std::result::Result<(), &'static str> {
        match r.kind {
            NODE_STATE => {
                let new = State::parse(r.value).ok_or("it isn't a state")?;
                let old = self.state.commit;
                if new.commit < old || new.commit > self.last() {
                    return Err("it confirms what isn't there");
                }
                for _ in old..new.commit {
                    self.confirm();
                }
                self.state = new;
            }
            _ => {
                let Some(entry) = Entry::of(r) else { return Ok(()) };
                if entry.index <= self.state.commit || entry.index > self.last() + 1 {
                    return Err("it is out of its order");
                }
                self.add(entry, place);
            }
        }
        Ok(())
    }
}

/// Reads the file from its start. None if there is none.
fn read_file(path: &Path, write: bool) -> Result<Option<(Data, Known)>> {
    let mut known = Known {
        state: State::new(0, "", 0),
        keys: BTreeMap::new(),
        ending: BTreeSet::new(),
        commit_time: 0,
        hasher: RandomState::new(),
        commit_term: 0,
        commit_n: 0,
        group: 0,
        coming: VecDeque::new(),
        coming_ends: 0,
        changing: None,
        marks: BTreeMap::new(),
    };
    let data = Data::open_file(path, true, write, |record, place| {
        known.read(record, place).map_err(|what| damaged(path, format!("the record at byte {}: {what}", place.at)))
    })?;
    match data {
        Some(_) if known.state.folder == 0 => Err(damaged(path, "it doesn't say whose it is")),
        data => Ok(data.map(|data| (data, known))),
    }
}

/// Several threads can read values from the file while the node writes at its end.
#[derive(Clone)]
pub struct Values {
    file: Arc<File>,
    path: Arc<PathBuf>,
}

impl Values {
    /// Calls `each` with the key and value of the entry at a place, after checking them.
    pub fn at<T>(&self, (index, place): Found, each: impl FnOnce(&[u8], &[u8]) -> T) -> Result<T> {
        let mut walk = Walk::new(&self.file, &self.path, true, place, 4096);
        match Entry::of(walk.next(u64::MAX)?) {
            Some(Entry { index: i, what: What::Put(key, value) | What::PutUntil { key, value, .. }, .. })
                if i == index =>
            {
                Ok(each(key, value))
            }
            _ => Err(damaged(&self.path, format!("the record at byte {} isn't the one that was there", place.at))),
        }
    }
}

/// The confirmed keys of a node that is stopped, for `get` and `scan`.
pub struct Stopped {
    /// The number of the last write.
    pub n: u64,
    keys: BTreeMap<Vec<u8>, Kept>,
    values: Values,
}

impl Stopped {
    pub fn open(dir: &Path) -> Result<Stopped> {
        only_node(dir)?;
        let path = dir.join(NODE_NAME);
        let lock = File::open(&path).doing("open", &path)?;
        match lock.try_lock_shared() {
            Err(fs::TryLockError::WouldBlock) => return Err(runs(dir)),
            Err(fs::TryLockError::Error(e)) => return Err(e).doing("lock", &path),
            Ok(()) => {}
        }
        let (data, mut known) = read_file(&path, false)?.ok_or_else(|| gone(&path))?;
        // Some keys may have ended since the last entry.
        let now = clock::now().max(known.commit_time);
        known.keys.retain(|_, kept| kept.end > now);
        // What is confirmed is never written over, so the lock isn't needed any more.
        let n = known.commit_n;
        Ok(Stopped { n, keys: known.keys, values: Values { file: Arc::new(data.file), path: Arc::new(path) } })
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.keys.get(key).map(|kept| self.values.at(kept.found, |_, value| value.to_vec())).transpose()
    }

    pub fn keys(&self) -> impl Iterator<Item = &[u8]> {
        self.keys.keys().map(Vec::as_slice)
    }

    /// Calls `each` with every key and value of this part, sorted by key, until it returns an error.
    pub fn each<E: From<Trouble>>(
        &self,
        part: Part,
        mut each: impl FnMut(&[u8], &[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        part.of(&self.keys).try_for_each(|(_, kept)| self.values.at(kept.found, &mut each)?)
    }

    /// Calls `each` with every key as a record for an ordinary store, in the order in which they were written.
    pub fn records(&self, each: &mut dyn FnMut(Record) -> Result<()>) -> Result<()> {
        let mut all: Vec<&Kept> = self.keys.values().collect();
        all.sort_unstable_by_key(|kept| kept.found.0);
        all.into_iter().try_for_each(|kept| self.values.at(kept.found, |k, v| each(Record::put(k, v, kept.end)))?)
    }

    pub fn file(&self) -> &File {
        &self.values.file
    }
}

fn only_node(dir: &Path) -> Result<()> {
    if store::there(&dir.join(store::NAME))? {
        let what = "holds an ordinary store, and a node needs a folder of its own. It can start with an empty one";
        return Err(Trouble(format!("{} {what}", dir.display())));
    }
    Ok(())
}

fn runs(dir: &Path) -> Trouble {
    Trouble(format!("the node of {} is running", dir.display()))
}

fn gone(path: &Path) -> Trouble {
    Trouble(format!("{} is gone, or another file has taken its place", path.display()))
}

/// The log of a running node. What was added is on the disk after `flush`.
pub struct Log {
    data: Data,
    path: PathBuf,
    known: Known,
    batch: Batch,
    /// So many bytes of values were compared since the last `flush`.
    compared: usize,
    values: Values,
    /// `known.state` as it is in the file.
    saved: State,
    /// Terms that were looked up in the file, by index.
    looked_up: VecDeque<Position>,
    /// Nobody else may use the file while this is open.
    _lock: File,
}

impl Log {
    /// Opens the folder of a node, or makes it. `folder` is a random number for a new one.
    pub fn open(dir: &Path, me: usize, list: &str, folder: u64) -> Result<Log> {
        fs::create_dir_all(dir).doing("make the folder", dir)?;
        let path = dir.join(NODE_NAME);
        let dir_lock = store::lock(dir, true)?.ok_or_else(|| gone(&path))?;
        only_node(dir)?;
        if !store::there(&path)? {
            let state = State::new(me, list, folder).bytes();
            store::make_node_file(dir, &dir_lock, Record::of_node(NODE_STATE, b"", &state))?;
        }
        let lock = File::open(&path).doing("open", &path)?;
        let start = Instant::now();
        while let Err(e) = lock.try_lock() {
            match e {
                // A `get` may be looking.
                fs::TryLockError::WouldBlock if start.elapsed() < Duration::from_secs(2) => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                fs::TryLockError::WouldBlock => return Err(runs(dir)),
                fs::TryLockError::Error(e) if e.kind() == ErrorKind::Interrupted => {}
                fs::TryLockError::Error(e) => return Err(e).doing("lock", &path),
            }
        }
        // Whoever made the file may have been stopped before its name was safe.
        crate::disk::sync_all(&dir_lock).doing("write to", dir)?;
        let (mut data, known) = read_file(&path, true)?.ok_or_else(|| gone(&path))?;
        let State { me: old_me, list: old_list, .. } = &known.state;
        if (*old_me as usize, &old_list[..]) != (me, list) {
            return Err(Trouble(format!(
                "{} belongs to node {old_me} of {old_list}, not to node {me} of {list}",
                dir.display()
            )));
        }
        data.make_safe(&path)?;
        let file = data.file.try_clone().doing("open", &path)?;
        Ok(Log {
            batch: data.batch(),
            compared: 0,
            values: Values { file: Arc::new(file), path: Arc::new(path.clone()) },
            saved: known.state.clone(),
            looked_up: VecDeque::new(),
            _lock: lock,
            data,
            path,
            known,
        })
    }

    pub fn state(&self) -> &State {
        &self.known.state
    }

    /// To change it. The entries are confirmed with `confirm` only.
    pub fn state_mut(&mut self) -> &mut State {
        &mut self.known.state
    }

    pub fn values(&self) -> Values {
        self.values.clone()
    }

    pub fn group(&self) -> u64 {
        self.known.group
    }

    /// Where the value is that a key has after the last confirmed entry.
    pub fn get(&self, key: &[u8]) -> Option<Found> {
        self.known.get(key).map(|kept| kept.found)
    }

    /// The time of the log after its last entry.
    pub fn time(&self) -> u64 {
        self.known.time()
    }

    /// Does the key end by that time, and the log doesn't say so yet? Now and then this is true for a key
    /// that has just got another value.
    pub fn ends_by(&mut self, key: &[u8], time: u64) -> bool {
        // As long as no key with an end is coming, it needn't know what is.
        let kept = if self.known.coming_ends == 0 { self.known.keys.get(key).copied() } else { self.known.newest(key) };
        kept.is_some_and(|kept| kept.end <= time && kept.end > self.time())
    }

    /// Does the key have this value after the last entry, whether that is confirmed or not?
    /// It never waits for the disk, because then the whole group would wait too.
    pub fn holds(&mut self, key: &[u8], value: &[u8]) -> bool {
        self.compared += value.len();
        self.known.newest(key).is_some_and(|kept| kept.hash == self.known.hasher.hash_one(value))
    }

    #[cfg(test)]
    pub fn keys(&self) -> &BTreeMap<Vec<u8>, Kept> {
        &self.known.keys
    }

    /// The last entry.
    pub fn last(&self) -> Position {
        let last = self.known.last();
        (self.known.coming.back().map_or(self.known.commit_term, |c| c.term), last)
    }

    /// Adds an entry behind the last one, and says its index and N.
    pub fn add(&mut self, term: u64, what: What) -> (u64, u64) {
        let n = self.known.coming.back().map_or(self.known.commit_n, |c| c.n);
        let n = n + !matches!(what, What::Start(_) | What::Time(_)) as u64;
        let index = self.known.last() + 1;
        self.put(Entry { index, term, n, what });
        (index, n)
    }

    /// Adds an entry in place of all from its index on. They mustn't be confirmed.
    pub fn put(&mut self, e: Entry) {
        assert!(e.index > self.known.state.commit && e.index <= self.known.last() + 1);
        let (kind, key, value) = e.record();
        let place = self.batch.add(Record::of_node(kind, key, &value));
        self.looked_up.retain(|(_, index)| *index < e.index);
        self.known.add(e, place);
    }

    /// Confirms the next entry.
    pub fn confirm(&mut self) {
        self.known.confirm();
    }

    /// About how much work there was since the last `flush`: the bytes that wait for it, and those
    /// that were compared.
    pub fn work(&self) -> usize {
        self.batch.len() + self.compared
    }

    /// Makes everything safe, all of it or nothing. That something is confirmed is no reason to
    /// write, but goes along with the rest or if `all`.
    pub fn flush(&mut self, all: bool) -> Result<()> {
        self.compared = 0;
        let state = &self.known.state;
        let commit = if all { self.saved.commit } else { state.commit };
        if self.batch.is_empty() && *state == (State { commit, ..self.saved.clone() }) {
            return Ok(());
        }
        if !self.data.is_at(&self.path).unwrap_or(false) {
            return Err(gone(&self.path));
        }
        if *state != self.saved {
            self.saved = state.clone();
            self.batch.add(Record::of_node(NODE_STATE, b"", &self.saved.bytes()));
        }
        let empty = self.data.batch(); // only to have something in its place
        self.data.write(std::mem::replace(&mut self.batch, empty), &self.path)?;
        self.batch = self.data.batch();
        Ok(())
    }

    /// The term of an entry that is there, or 0 for index 0.
    pub fn term_at(&mut self, index: u64) -> Result<u64> {
        let commit = self.known.state.commit;
        if index == 0 {
            return Ok(0);
        } else if index == commit {
            return Ok(self.known.commit_term);
        } else if index > commit {
            return Ok(self.known.coming[(index - commit - 1) as usize].term);
        }
        if let Some((term, _)) = self.looked_up.iter().find(|(_, i)| *i == index) {
            return Ok(*term);
        }
        let mut term = 0;
        self.read(index, 0, |e| term = e.term)?;
        self.remember((term, index));
        Ok(term)
    }

    fn remember(&mut self, position: Position) {
        self.looked_up.push_front(position);
        self.looked_up.truncate(2 * MAX_NODES);
    }

    /// Where the entry is in the file. It has to be there already.
    pub fn place(&self, index: u64) -> Result<Place> {
        let (&mark, &start) = self.known.marks.range(..=index).next_back().expect("the first one has a mark");
        let (mut at, mut place) = (mark, start);
        let read = |buf: &mut [u8], at| self.data.file.read_exact_at(buf, at).doing("read", &self.path);
        loop {
            // Only the sizes. Whoever reads the entry then checks the whole of it.
            let mut front = [0; FRONT];
            read(&mut front, place.at)?;
            if matches!(front[0], NODE_PUT | NODE_PUT_UNTIL | NODE_DEL | NODE_TIME | NODE_START) {
                if at == index {
                    break;
                }
                at += 1;
            }
            let key = u16::from_le_bytes([front[1], front[2]]) as u64;
            let value = u32::from_le_bytes(front[3..].try_into().unwrap()) as u64;
            place.at += (FRONT + SUM) as u64 + key + value;
        }
        if place != start {
            let mut before = [0; SUM];
            read(&mut before, place.at - SUM as u64)?;
            place.before = u64::from_le_bytes(before);
        }
        Ok(place)
    }

    /// Reads entries in their order from the file, starting with `index`, which has to be there. Stops
    /// after `most` bytes, but not before the first entry.
    pub fn read(&self, mut index: u64, most: u64, mut each: impl FnMut(Entry)) -> Result<()> {
        let start = self.place(index)?;
        let mut walk = Walk::new(&self.data.file, &self.path, true, start, (most as usize).clamp(4096, 1 << 18));
        let mut done = 0;
        while index <= self.known.last() {
            if let Some(mark) = self.known.marks.get(&index).filter(|m| **m != walk.place) {
                // Either records of other kinds stand before it, or older entries that don't count any more.
                walk = Walk::new(&self.data.file, &self.path, true, *mark, 1 << 16);
            }
            let at = walk.place.at;
            let record = walk.next(u64::MAX)?;
            let size = record.size();
            let Some(e) = Entry::of(record) else { continue };
            if e.index != index {
                return Err(damaged(&self.path, format!("the record at byte {at} is out of its order")));
            }
            done += size;
            each(e);
            index += 1;
            if done >= most {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "log_tests.rs"]
mod tests;
