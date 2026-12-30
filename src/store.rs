//! The store: one file, `minikv.data`, that only grows at its end until `compact`.
//!
//! ```text
//! 0     slot 0      a slot: magic, N, end of the log, sum of the log, sum of the slot
//! 2048  the base    made like a slot, and never changed
//! 4096  slot 1
//! 6144  the base once more
//! 8192  the log     records: kind, key length, value length, key, value, sum
//! ```
//!
//! Between them are zeros. The base says what the slots said when the file was new: up to there
//! the log is what was left when the store was made small, and behind that is one write after the
//! other. Only `repair.rs` needs to know. Files from before there was a `repair` have zeros there.
//!
//! In a record with an end, the value starts with the time of that end. When the end
//! comes, nothing is written: whoever reads leaves the key out, and `compact` drops it.
//!
//! The sum of a record goes on from the sum of the one before it, so the last one
//! stands for the whole log. A write takes two steps, each safe on the disk before
//! the next begins:
//!
//! 1. The changes go to the end of the log, and after them a `COMMIT` record with
//!    the bytes of the older slot.
//! 2. The older slot is written over: it now says how far the log goes.
//!
//! What lies behind the end that the newer slot gives was never confirmed and
//! doesn't count. Everything before that end was, so a fault there is damage. If
//! step 2 is cut in the middle, the slot holds a piece of its new bytes and then
//! its old ones. The `COMMIT` record tells what these were, so this can be told
//! from damage, and the write counts.
//!
//! A write that would make the file too big for what is in the store takes another
//! way: it writes a new file with all that is left after it, and puts that in place
//! of the old one, as `compact` does. If that can't be done, it goes the first way.
//!
//! The file of a node (`log.rs`) is made and written in the same way. It has other kinds
//! of records and never gets small.
//!
//! The lock is on the folder, because `compact` puts a new file in place of the old
//! one. The system lets go of it when the program ends, however it ends.

use crate::clock;
use crate::crc;
use crate::disk;
use crate::rights;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher, RandomState};
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::ops::Bound;
use std::os::unix::fs::{fchown, FileExt, MetadataExt};
use std::path::{Path, PathBuf};

pub const MAX_KEY: usize = 1024;
pub const MAX_VALUE: usize = 1_000_000;
pub const MAX_SECONDS: u64 = 1_000_000_000;

/// How big the log may get: so many times what is in the store, and this many bytes.
const TIMES: u64 = 3;
const SPARE: u64 = if cfg!(test) { 300 } else { 1 << 20 };

pub const NAME: &str = "minikv.data";
/// What the folder of a node has instead.
pub const NODE_NAME: &str = "minikv.node";
/// A new file that hasn't got its name yet. It may be left over after a stop.
const UNFINISHED: &str = "minikv.data.unfinished";
/// The same, if it is from `repair`.
const REPAIRING: &str = "minikv.data.repairing";

const MAGIC: &[u8; 8] = b"minikv\x001";
const BLOCK: usize = 4096;
const SLOT: usize = 40;
/// Where the base is, counted from the start of each slot.
const BASE: usize = BLOCK / 2;
const LOG: u64 = 2 * BLOCK as u64;

const PUT: u8 = 1;
const DEL: u8 = 2;
const COMMIT: u8 = 3;
const PUT_UNTIL: u8 = 4;
/// The changes from here to the next `COMMIT` are writes of their own that were only made safe together.
/// Without this, they belong together as in a `batch`, if there are more than one. Files from before
/// there was a `repair` never have it.
const EACH: u8 = 11;

/// The kinds of records in the file of a node, see `log.rs`.
pub const NODE_PUT: u8 = 5;
pub const NODE_DEL: u8 = 6;
pub const NODE_START: u8 = 7;
pub const NODE_STATE: u8 = 8;
pub const NODE_PUT_UNTIL: u8 = 9;
pub const NODE_TIME: u8 = 10;
/// What stands in front of the value in all of them but `NODE_STATE`, and behind that in a
/// `NODE_PUT_UNTIL` and in a `NODE_TIME`.
pub const NODE_FRONT: usize = 24;
pub const NODE_TIMES: usize = 16;
/// The longest key of a `NODE_START` and the longest value of a `NODE_STATE`.
const MAX_GROUP: usize = 8;
const MAX_STATE: usize = 4096;
/// Kind and lengths in front of a record, and the sum behind it.
pub const FRONT: usize = 7;
pub const SUM: usize = 8;
/// The time in front of the value in a `PUT_UNTIL`.
const END: usize = 8;

/// The end of a key that stays. Other ends are in milliseconds since 1970.
pub const NEVER: u64 = u64::MAX;

/// Trouble with the store, in words for the user.
#[derive(Debug)]
pub struct Trouble(pub String);
pub type Result<T> = std::result::Result<T, Trouble>;

/// Says what was being done when an error came up.
pub trait Doing<T> {
    fn doing(self, what: impl Display, path: &Path) -> Result<T>;
}

impl<T> Doing<T> for io::Result<T> {
    fn doing(self, what: impl Display, path: &Path) -> Result<T> {
        self.map_err(|e| Trouble(format!("can't {what} {}: {e}", path.display())))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Change<'a> {
    Put(&'a [u8], &'a [u8]),
    /// The key ends by itself after so many seconds.
    PutFor(&'a [u8], &'a [u8], u64),
    Del(&'a [u8]),
}

impl<'a> Change<'a> {
    fn record(self, now: u64) -> Record<'a> {
        match self {
            Change::Put(key, value) => Record { kind: PUT, key, value, end: NEVER },
            Change::PutFor(key, value, seconds) => Record { kind: PUT_UNTIL, key, value, end: now + seconds * 1000 },
            Change::Del(key) => Record { kind: DEL, key, value: &[], end: NEVER },
        }
    }
}

/// What a slot says: the number of the last write, and the log up to there.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Head {
    n: u64,
    end: u64,
    sum: u64,
}

impl Head {
    fn bytes(self) -> [u8; SLOT] {
        let mut b = [0; SLOT];
        b[..8].copy_from_slice(MAGIC);
        b[8..16].copy_from_slice(&self.n.to_le_bytes());
        b[16..24].copy_from_slice(&self.end.to_le_bytes());
        b[24..32].copy_from_slice(&self.sum.to_le_bytes());
        let sum = crc::update(crc::START, &b[..32]);
        b[32..].copy_from_slice(&sum.to_le_bytes());
        b
    }

    fn parse(b: &[u8; SLOT]) -> Option<Head> {
        let word = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        let head = Head { n: word(8), end: word(16), sum: word(24) };
        (head.bytes() == *b).then_some(head)
    }
}

#[derive(Clone, Copy)]
pub struct Record<'a> {
    pub kind: u8,
    pub key: &'a [u8],
    pub value: &'a [u8],
    /// `NEVER`, but for a `PUT_UNTIL`.
    end: u64,
}

impl<'a> Record<'a> {
    const EACH: Record<'static> = Record { kind: EACH, key: &[], value: &[], end: NEVER };

    /// `end` may be `NEVER`.
    pub fn put(key: &'a [u8], value: &'a [u8], end: u64) -> Self {
        Record { kind: if end == NEVER { PUT } else { PUT_UNTIL }, key, value, end }
    }

    fn commit(old_slot: &'a [u8; SLOT]) -> Self {
        Record { kind: COMMIT, key: &[], value: old_slot, end: NEVER }
    }

    /// One for the file of a node.
    pub fn of_node(kind: u8, key: &'a [u8], value: &'a [u8]) -> Self {
        Record { kind, key, value, end: NEVER }
    }

    fn is_put(&self) -> bool {
        matches!(self.kind, PUT | PUT_UNTIL)
    }

    /// Does it count for N?
    fn is_write(&self) -> bool {
        !matches!(self.kind, COMMIT | EACH)
    }

    /// How many bytes it takes in the log.
    pub fn size(&self) -> u64 {
        let end = if self.kind == PUT_UNTIL { END } else { 0 };
        (FRONT + self.key.len() + end + self.value.len() + SUM) as u64
    }
}

/// Where a record is, and the sum of the log before it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub at: u64,
    pub before: u64,
}

/// Where the log starts.
const START: Place = Place { at: LOG, before: crc::START };

fn encode(out: &mut Vec<u8>, sum: &mut u64, r: Record) {
    let start = out.len();
    let end = r.end.to_le_bytes();
    let end = if r.kind == PUT_UNTIL { &end[..] } else { &[] };
    out.push(r.kind);
    out.extend_from_slice(&(r.key.len() as u16).to_le_bytes());
    out.extend_from_slice(&((end.len() + r.value.len()) as u32).to_le_bytes());
    out.extend_from_slice(r.key);
    out.extend_from_slice(end);
    out.extend_from_slice(r.value);
    *sum = crc::update(*sum, &out[start..]);
    out.extend_from_slice(&sum.to_le_bytes());
}

/// Reads a file from some place on. It doesn't use the position that the file itself has,
/// because several threads may read it.
struct ReadAt<'a> {
    file: &'a File,
    at: u64,
}

impl Read for ReadAt<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = disk::read_at(self.file, buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for ReadAt<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(_) => None, // never used
        };
        self.at = at.ok_or(ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// Reads records one after the other and checks each.
pub struct Walk<'a> {
    from: BufReader<ReadAt<'a>>,
    path: &'a Path,
    pub place: Place,
    /// Is it the file of a node?
    node: bool,
    buf: Vec<u8>,
}

impl<'a> Walk<'a> {
    pub fn new(file: &'a File, path: &'a Path, node: bool, place: Place, buffer: usize) -> Self {
        let from = BufReader::with_capacity(buffer, ReadAt { file, at: place.at });
        Walk { from, path, place, node, buf: Vec::new() }
    }

    /// Goes on to a record further on. The sum of the log before it is the end of the
    /// record before it. If that has changed since it was checked, `next` finds it out.
    fn skip_to(&mut self, at: u64) -> Result<()> {
        if at > self.place.at {
            self.from.seek_relative((at - self.place.at) as i64 - SUM as i64).doing("read", self.path)?;
            let mut before = [0; SUM];
            self.from.read_exact(&mut before).doing("read", self.path)?;
            self.place = Place { at, before: u64::from_le_bytes(before) };
        }
        Ok(())
    }

    /// The next record, which has to end at `end` or before.
    pub fn next(&mut self, end: u64) -> Result<Record<'_>> {
        let (at, path) = (self.place.at, self.path);
        let record = self.next_if_good(end)?;
        record.ok_or_else(|| damaged(path, format!("the record at byte {at} isn't what was written")))
    }

    /// The same, but None if it isn't what was written. An error is only that the disk can't be read.
    fn next_if_good(&mut self, end: u64) -> Result<Option<Record<'_>>> {
        let at = self.place.at;
        if end - at < (FRONT + SUM) as u64 {
            return Ok(None);
        }
        let mut front = [0; FRONT];
        self.from.read_exact(&mut front).doing("read", self.path)?;
        let kind = front[0];
        let key = u16::from_le_bytes([front[1], front[2]]) as usize;
        let value = u32::from_le_bytes(front[3..].try_into().unwrap()) as usize;
        let has_key = (1..=MAX_KEY).contains(&key);
        let sizes_fit = match (kind, self.node) {
            (PUT, false) => has_key && value <= MAX_VALUE,
            (PUT_UNTIL, false) => has_key && (END..=END + MAX_VALUE).contains(&value),
            (DEL, false) => has_key && value == 0,
            (NODE_PUT, true) => has_key && (NODE_FRONT..=NODE_FRONT + MAX_VALUE).contains(&value),
            (NODE_PUT_UNTIL, true) => {
                has_key && (NODE_FRONT + NODE_TIMES..=NODE_FRONT + NODE_TIMES + MAX_VALUE).contains(&value)
            }
            (NODE_TIME, true) => key == 0 && value == NODE_FRONT + 8,
            (NODE_DEL, true) => has_key && value == NODE_FRONT,
            (NODE_START, true) => key <= MAX_GROUP && value == NODE_FRONT,
            (NODE_STATE, true) => key == 0 && value <= MAX_STATE,
            (COMMIT, _) => key == 0 && value == SLOT,
            (EACH, false) => key == 0 && value == 0,
            _ => false,
        };
        let body = key + value;
        let size = (FRONT + body + SUM) as u64;
        if !sizes_fit || size > end - at {
            return Ok(None);
        }
        self.buf.resize(body + SUM, 0);
        self.from.read_exact(&mut self.buf).doing("read", self.path)?;
        let sum = crc::update(crc::update(self.place.before, &front), &self.buf[..body]);
        if sum.to_le_bytes() != self.buf[body..] {
            return Ok(None);
        }
        self.place = Place { at: at + size, before: sum };
        let (key, mut value) = self.buf[..body].split_at(key);
        let mut end = NEVER;
        if kind == PUT_UNTIL {
            let (time, rest) = value.split_at(END);
            (end, value) = (u64::from_le_bytes(time.try_into().unwrap()), rest);
        }
        Ok(Some(Record { kind, key, value, end }))
    }
}

pub fn damaged(path: &Path, what: impl Display) -> Trouble {
    Trouble(format!("{} is damaged: {what}", path.display()))
}

/// Which records of the log are still of use. Of each key it knows only a hash, to be
/// quick and small. The hash has 128 bits and starts anew with random numbers each time,
/// so that even among a billion keys no two will ever have the same one.
#[derive(Default)]
struct Live {
    hashers: [RandomState; 2],
    /// The last `put` of each key.
    puts: HashMap<u128, LastPut, BuildHasherDefault<IsHash>>,
    /// The size of them all, and of those that end at a certain time.
    all: u64,
    ending: BTreeMap<u64, u64>,
}

struct LastPut {
    at: u64,
    size: u64,
    end: u64,
}

/// For keys that are a hash already.
#[derive(Default)]
struct IsHash(u64);

impl Hasher for IsHash {
    fn write_u128(&mut self, hash: u128) {
        self.0 = hash as u64;
    }

    fn write(&mut self, _: &[u8]) {
        unreachable!("only used with u128");
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl Live {
    fn apply(&mut self, r: &Record, at: u64) {
        if !(r.is_put() || r.kind == DEL) {
            return;
        }
        let [a, b] = &self.hashers;
        let key = (a.hash_one(r.key) as u128) << 64 | b.hash_one(r.key) as u128;
        let old = match r.kind {
            PUT | PUT_UNTIL => self.puts.insert(key, LastPut { at, size: r.size(), end: r.end }),
            _ => self.puts.remove(&key),
        };
        if let Some(old) = old {
            self.all -= old.size;
            if old.end != NEVER {
                *self.ending.get_mut(&old.end).unwrap() -= old.size;
            }
        }
        if r.is_put() {
            self.all += r.size();
            if r.end != NEVER {
                *self.ending.entry(r.end).or_default() += r.size();
            }
        }
    }

    /// Where the records are that haven't ended, in their order.
    fn places(&self, now: u64) -> Vec<u64> {
        let mut places: Vec<u64> = self.puts.values().filter(|p| p.end > now).map(|p| p.at).collect();
        places.sort_unstable();
        places
    }

    fn bytes(&self, now: u64) -> u64 {
        self.all - self.ending.range(..=now).map(|(_, size)| size).sum::<u64>()
    }
}

/// A data file that was checked from its first to its last byte.
pub struct Data {
    pub file: File,
    head: Head,
    slots: [[u8; SLOT]; 2],
    /// Which slot `head` is from.
    newer: usize,
    /// That slot was cut while it was written and has to be written again.
    cut: bool,
    /// Only kept up if the file was opened to write.
    live: Live,
}

/// Changes on their way to the end of the log.
pub struct Batch {
    bytes: Vec<u8>,
    /// Where the next record will be.
    pub place: Place,
    count: u64,
}

impl Batch {
    /// Adds a record and says where it will be.
    pub fn add(&mut self, record: Record) -> Place {
        let place = self.place;
        encode(&mut self.bytes, &mut self.place.before, record);
        self.place.at += record.size();
        self.count += record.is_write() as u64;
        place
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }
}

impl Data {
    /// Opens and checks the file of a store, and shows each record with its place.
    /// None if there is no such file.
    fn open(dir: &Path, write: bool, mut each: impl FnMut(Record, Place)) -> Result<Option<Data>> {
        let show = |record: Record, place: Place| {
            each(record, place);
            Ok(())
        };
        Data::open_file(&dir.join(NAME), false, write, show)
    }

    /// The same, also for the file of a node. `each` may find fault with a record.
    pub fn open_file(
        path: &Path,
        node: bool,
        write: bool,
        mut each: impl FnMut(Record, Place) -> Result<()>,
    ) -> Result<Option<Data>> {
        let file = match OpenOptions::new().read(true).write(write).open(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            other => other.doing("open", path)?,
        };
        let len = file.metadata().doing("read", path)?.len();
        if len < LOG {
            return Err(damaged(path, "it is cut short"));
        }
        let (slots, rest) = read_slots(&file).doing("read", path)?;
        if !rest {
            return Err(damaged(path, "its first part isn't what was written"));
        }
        let (newer, head) = match (Head::parse(&slots[0]), Head::parse(&slots[1])) {
            (Some(a), Some(b)) if a.n == b.n && a != b => {
                return Err(damaged(path, "its first part contradicts itself"))
            }
            (Some(a), Some(b)) if b.n > a.n => (1, b),
            (Some(a), _) => (0, a),
            (None, Some(b)) => (1, b),
            (None, None) => return Err(damaged(path, "its first part isn't what was written")),
        };
        if head.end > len {
            return Err(damaged(path, "it is cut short"));
        }

        let mut live = Live::default();
        let mut each = |record: Record, place: Place| {
            if write {
                live.apply(&record, place.at);
            }
            each(record, place)
        };
        let mut walk = Walk::new(&file, path, node, START, 1 << 20);
        while walk.place.at < head.end {
            let place = walk.place;
            each(walk.next(head.end)?, place)?;
        }
        if walk.place != (Place { at: head.end, before: head.sum }) {
            return Err(damaged(path, "its parts don't fit together"));
        }
        let other = 1 - newer;
        if Head::parse(&slots[other]).is_some() {
            return Ok(Some(Data { file, head, slots, newer, cut: false, live }));
        }

        // The other slot is broken. That is fine only if it was cut while it was
        // written, and then the whole write is there, right up to the end of the file.
        let bad_slot = || damaged(path, "its first part isn't what was written");
        let mut n = head.n;
        let mut old = None;
        while walk.place.at < len {
            let place = walk.place;
            let record = walk.next(len).map_err(|_| bad_slot())?;
            if old.is_some() {
                return Err(bad_slot());
            }
            if record.kind == COMMIT {
                old = Some(<[u8; SLOT]>::try_from(record.value).unwrap());
            }
            n += record.is_write() as u64;
            each(record, place)?;
        }
        let old = old.ok_or_else(bad_slot)?;
        let head = Head { n, end: walk.place.at, sum: walk.place.before };
        let (new, found) = (head.bytes(), slots[other]);
        if !(0..=SLOT).any(|cut| found[..cut] == new[..cut] && found[cut..] == old[cut..]) {
            return Err(bad_slot());
        }
        Ok(Some(Data { file, head, slots, newer: other, cut: true, live }))
    }

    /// Is the file at `path` still this one, as it was left?
    fn is_unchanged(&self, path: &Path) -> io::Result<bool> {
        Ok(self.is_at(path)?
            && self.file.metadata()?.len() == self.head.end
            && read_slots(&self.file)? == (self.slots, true))
    }

    pub fn is_at(&self, path: &Path) -> io::Result<bool> {
        same_file(&self.file, path)
    }

    fn write_slot(&mut self, slot: usize) -> io::Result<()> {
        self.slots[slot] = self.head.bytes();
        disk::write_at(&self.file, &self.slots[slot], (slot * BLOCK) as u64)?;
        disk::sync(&self.file)
    }

    /// Makes safe what was found in the file, because whoever wrote it may have been
    /// killed just before that.
    pub fn make_safe(&mut self, path: &Path) -> Result<()> {
        if self.cut {
            self.write_slot(self.newer).doing("write", path)?;
            self.cut = false;
        }
        disk::sync(&self.file).doing("write", path)
    }

    pub fn batch(&self) -> Batch {
        Batch { bytes: Vec::new(), place: Place { at: self.head.end, before: self.head.sum }, count: 0 }
    }

    fn append<'a>(&mut self, records: impl Iterator<Item = Record<'a>>, path: &Path) -> Result<()> {
        let mut batch = self.batch();
        for record in records {
            batch.add(record);
        }
        self.write(batch, path)
    }

    /// Writes all of the batch or nothing, and comes back when it is safe.
    pub fn write(&mut self, batch: Batch, path: &Path) -> Result<()> {
        if self.cut {
            self.write_slot(self.newer).doing("write", path)?;
            self.cut = false;
        }
        let older = 1 - self.newer;
        let end = self.head.end;
        let n = self.head.n + batch.count;
        let Batch { mut bytes, place: Place { before: mut sum, .. }, .. } = batch;
        encode(&mut bytes, &mut sum, Record::commit(&self.slots[older]));

        let first_step = || {
            if self.file.metadata()?.len() != end {
                disk::set_len(&self.file, end)?; // what was never confirmed
            }
            disk::write_at(&self.file, &bytes, end)?;
            disk::sync(&self.file)
        };
        if let Err(e) = first_step() {
            // Only to give the room back. What is left there doesn't count anyway.
            let _ = disk::set_len(&self.file, end);
            return Err(e).doing("write, nothing was changed in", path);
        }
        self.head = Head { n, end: end + bytes.len() as u64, sum };
        self.newer = older;
        self.write_slot(older).doing("finish the write, so either all of it is there or nothing, in", path)
    }
}

/// Is it this file that has that name?
fn same_file(file: &File, path: &Path) -> io::Result<bool> {
    let (mine, there) = (file.metadata()?, fs::metadata(path)?);
    Ok((mine.dev(), mine.ino()) == (there.dev(), there.ino()))
}

/// The two slots, and whether the rest is right: only zeros, but for the base.
fn read_slots(file: &File) -> io::Result<([[u8; SLOT]; 2], bool)> {
    let mut start = [0; LOG as usize];
    file.read_exact_at(&mut start, 0)?;
    let slot = |i: usize| start[i * BLOCK..][..SLOT].try_into().unwrap();
    let rest = |i: usize| &start[i * BLOCK + SLOT..(i + 1) * BLOCK];
    let (before, other) = rest(0).split_at(BASE - SLOT);
    let (base, behind) = other.split_at(SLOT);
    let zeros = |bytes: &[u8]| bytes.iter().all(|b| *b == 0);
    let base_fits = zeros(base) || Head::parse(base.try_into().unwrap()).is_some();
    Ok(([slot(0), slot(1)], rest(0) == rest(1) && zeros(before) && zeros(behind) && base_fits))
}

/// The folder, locked until this is dropped. None if there is no such folder.
pub fn lock(dir: &Path, alone: bool) -> Result<Option<File>> {
    let folder = match File::open(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        other => other.doing("open", dir)?,
    };
    if !folder.metadata().doing("open", dir)?.is_dir() {
        return Err(Trouble(format!("{} isn't a folder", dir.display())));
    }
    loop {
        match if alone { folder.lock() } else { folder.lock_shared() } {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => return other.doing("lock", dir).map(|()| Some(folder)),
        }
    }
}

/// Checks the store and shows it. While this runs, nobody writes. Afterwards the
/// file stays readable as it was, because what is confirmed is never written over.
fn read(dir: &Path, each: impl FnMut(Record, Place)) -> Result<Option<Data>> {
    let Some(_lock) = lock(dir, false)? else { return Ok(None) };
    let data = Data::open(dir, false, each)?;
    if let Some(data) = &data {
        // A write that was killed at its very end may be here but not yet safe.
        // Nobody should see it and then lose it.
        disk::sync(&data.file).doing("read", &dir.join(NAME))?;
    }
    Ok(data)
}

pub fn get(dir: &Path, key: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut found = None;
    read(dir, |r, _| {
        if r.key == key {
            found = r.is_put().then(|| (r.value.to_vec(), r.end));
        }
    })?;
    let now = clock::now(); // only here, because the check may have taken a while
    Ok(found.filter(|(_, end)| *end > now).map(|(value, _)| value))
}

/// Some keys in a row: at most `most` of those that come after a key. An empty one comes before all others.
#[derive(Clone, Copy)]
pub struct Part<'a> {
    pub after: &'a [u8],
    pub most: usize,
}

impl Part<'_> {
    pub const ALL: Part<'static> = Part { after: b"", most: usize::MAX };

    pub fn of<'m, V>(&self, all: &'m BTreeMap<Vec<u8>, V>) -> impl Iterator<Item = (&'m Vec<u8>, &'m V)> + use<'m, V> {
        all.range::<[u8], _>((Bound::Excluded(self.after), Bound::Unbounded)).take(self.most)
    }
}

/// All keys and values at one moment.
pub struct Scan {
    data: Option<Data>,
    path: PathBuf,
    places: BTreeMap<Vec<u8>, (Place, u64)>,
}

pub fn scan(dir: &Path) -> Result<Scan> {
    let mut places = BTreeMap::new();
    let data = read(dir, |r, place| {
        if r.is_put() {
            places.insert(r.key.to_vec(), (place, r.end));
        } else if r.kind == DEL {
            places.remove(r.key);
        }
    })?;
    let now = clock::now();
    places.retain(|_, (_, end)| *end > now);
    Ok(Scan { data, path: dir.join(NAME), places })
}

impl Scan {
    pub fn keys(&self) -> impl Iterator<Item = &[u8]> {
        self.places.keys().map(Vec::as_slice)
    }

    /// Calls `each` with every key and value of this part, sorted by key, until it returns an error.
    pub fn each<E: From<Trouble>>(
        &self,
        part: Part,
        mut each: impl FnMut(&[u8], &[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let Some(data) = &self.data else { return Ok(()) };
        for (_, &(place, _)) in part.of(&self.places) {
            // Checked once more, because it is read once more.
            let mut walk = Walk::new(&data.file, &self.path, false, place, BLOCK);
            let record = walk.next(data.head.end)?;
            each(record.key, record.value)?;
        }
        Ok(())
    }
}

/// Writes what is in the store after some changes, in the order in which it was written.
/// `data.live` knows the changes already, as if they stood at the end of the log.
fn copy<'a>(
    data: &Data,
    path: &Path,
    changes: impl Iterator<Item = Record<'a>>,
    now: u64,
    write: &mut dyn FnMut(Record) -> Result<()>,
) -> Result<()> {
    let end = data.head.end;
    let places = data.live.places(now);
    let (old, new) = places.split_at(places.partition_point(|at| *at < end));
    let mut walk = Walk::new(&data.file, path, false, START, 1 << 20);
    for &at in old {
        walk.skip_to(at)?;
        write(walk.next(end)?)?;
    }
    let (mut new, mut at) = (new.iter().peekable(), end);
    for record in changes {
        if new.next_if_eq(&&at).is_some() {
            write(record)?;
        }
        at += record.size();
    }
    Ok(())
}

/// Is this the folder of a node?
pub fn is_node(dir: &Path) -> Result<bool> {
    there(&dir.join(NODE_NAME))
}

/// Is there something with this name? A link counts too, wherever it leads.
pub fn there(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(false),
        other => other.doing("look at", path).map(|_| true),
    }
}

/// Makes the file of a new node with this record in it. The folder is locked.
pub fn make_node_file(dir: &Path, folder: &File, state: Record) -> Result<()> {
    let w = Writer { dir: dir.into(), path: dir.join(NODE_NAME), data: None, try_again_at: 0 };
    sync_folders_above(dir)?;
    w.replace(folder, New { n: 1, ..New::default() }, |write| write(state))
}

/// Gives the key a new value, but only if it has the old one, and returns the number of that write.
/// Otherwise it is None, and nothing is changed, also if there is no store.
pub fn swap(dir: &Path, key: &[u8], old: &[u8], new: &[u8]) -> Result<Option<u64>> {
    let mut w = Writer { dir: dir.into(), path: dir.join(NAME), data: None, try_again_at: 0 };
    let Some(folder) = w.lock_if_there()? else { return Ok(None) };
    let mut end_of_old = None;
    let each = |r: Record, _| {
        if r.key == key {
            end_of_old = (r.is_put() && r.value == old).then_some(r.end);
        }
    };
    let Some(data) = Data::open(dir, true, each)? else { return Ok(None) };
    let now = clock::now(); // only here, because the check may have taken a while
    if end_of_old.is_none_or(|end| end <= now) {
        disk::sync(&data.file).doing("read", &w.path)?; // for the same reason as in `read`
        return Ok(None);
    }
    w.settle(&folder)?;
    w.write(&folder, data, now, [Change::Put(key, new)], false).map(Some)
}

/// Changes a store. It holds the lock only while it works, not between two calls.
pub struct Writer {
    dir: PathBuf,
    path: PathBuf,
    data: Option<Data>,
    /// After the file couldn't be made small, it isn't tried again before it is this big.
    try_again_at: u64,
}

impl Writer {
    /// Checks the store, or makes a new one.
    pub fn open(dir: &Path) -> Result<Writer> {
        let mut w = Writer { dir: dir.into(), path: dir.join(NAME), data: None, try_again_at: 0 };
        fs::create_dir_all(dir).doing("make the folder", dir)?;
        let folder = w.lock()?;
        w.data = Data::open(dir, true, |_, _| {})?;
        if w.data.is_some() {
            w.settle(&folder)?;
        } else {
            sync_folders_above(dir)?;
            w.replace(&folder, New::default(), |_| Ok(()))?;
        }
        Ok(w)
    }

    /// Carries out the changes one after the other, and returns the number of the last write. If it is
    /// stopped, all are there or none, but after damage `repair` may find some of them.
    pub fn change<'a>(&mut self, changes: impl IntoIterator<Item = Change<'a>, IntoIter: Clone>) -> Result<u64> {
        let folder = self.lock()?;
        let data = self.take_current(&folder)?;
        self.write(&folder, data, clock::now(), changes, true)
    }

    /// The same, but never will there be only some of them.
    pub fn batch<'a>(&mut self, changes: impl IntoIterator<Item = Change<'a>, IntoIter: Clone>) -> Result<u64> {
        let folder = self.lock()?;
        let data = self.take_current(&folder)?;
        self.write(&folder, data, clock::now(), changes, false)
    }

    /// Both of these, when the folder is locked and its data file is checked.
    fn write<'a>(
        &mut self,
        folder: &File,
        mut data: Data,
        now: u64,
        changes: impl IntoIterator<Item = Change<'a>, IntoIter: Clone>,
        each: bool,
    ) -> Result<u64> {
        let changes = changes.into_iter();
        let each = (each && changes.clone().nth(1).is_some()).then_some(Record::EACH);
        let records = each.into_iter().chain(changes.map(|c| c.record(now)));
        let (mut count, mut end) = (0, data.head.end);
        for record in records.clone() {
            data.live.apply(&record, end);
            count += record.is_write() as u64;
            end += record.size();
        }
        let too_big = LOG + TIMES * data.live.bytes(now) + SPARE;
        if count == 0 {
            // The last write may be from another one that was killed before it was safe.
            disk::sync(&data.file).doing("write", &self.path)?;
        } else if end > too_big.max(self.try_again_at) {
            let fill = |write: &mut dyn FnMut(Record) -> _| copy(&data, &self.path, records.clone(), now, write);
            let new = New { n: data.head.n + count, old: Some(&data.file), unnoticed: true, ..New::default() };
            match self.replace(folder, new, fill) {
                Ok(()) => return Ok(data.head.n + count),
                Err(_) if data.is_at(&self.path).unwrap_or(false) => {
                    self.try_again_at = end + end / 4;
                    // It may have failed because the old file can't be read any more.
                    Data::open(&self.dir, false, |_, _| {})?;
                    data.append(records, &self.path)?;
                }
                Err(e) => return Err(Trouble(format!("{}. Either all of the write is there or nothing", e.0))),
            }
        } else {
            data.append(records, &self.path)?;
        }
        Ok(self.data.insert(data).head.n)
    }

    pub fn compact(&mut self) -> Result<u64> {
        let folder = self.lock()?;
        let data = Data::open(&self.dir, true, |_, _| {})?.ok_or_else(|| self.gone())?;
        self.settle(&folder)?;
        let n = data.head.n;
        let none = std::iter::empty();
        let fill = |write: &mut dyn FnMut(Record) -> _| copy(&data, &self.path, none, clock::now(), write);
        self.data = None;
        self.replace(&folder, New { n, old: Some(&data.file), ..New::default() }, fill)?;
        Ok(n)
    }

    fn lock(&self) -> Result<File> {
        self.lock_if_there()?.ok_or_else(|| self.gone())
    }

    fn lock_if_there(&self) -> Result<Option<File>> {
        let folder = lock(&self.dir, true)?;
        if folder.is_some() && is_node(&self.dir)? {
            return Err(Trouble(format!("{} belongs to a node, so only the node writes there", self.dir.display())));
        }
        Ok(folder)
    }

    fn gone(&self) -> Trouble {
        Trouble(format!("{} is gone", self.path.display()))
    }

    /// The data file, checked again if it is a new one or somebody else wrote since the last time.
    /// It has to be put back after it was changed without an error.
    fn take_current(&mut self, folder: &File) -> Result<Data> {
        if let Some(data) = self.data.take() {
            match data.is_unchanged(&self.path) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Err(self.gone()),
                other => {
                    if other.doing("read", &self.path)? {
                        return Ok(data);
                    }
                }
            }
        }
        let data = Data::open(&self.dir, true, |_, _| {})?.ok_or_else(|| self.gone())?;
        self.settle(folder)?;
        self.try_again_at = 0; // it may have been made small since
        Ok(data)
    }

    /// Finishes what another one may have left half done when it was stopped.
    fn settle(&self, folder: &File) -> Result<()> {
        // It may have stopped between giving a new file its name and making that safe.
        disk::sync_all(folder).doing("write to", &self.dir)?;
        self.remove_left_over(UNFINISHED);
        self.remove_left_over(REPAIRING);
        Ok(())
    }

    /// Takes a left over new file away, but only if it is one of ours.
    fn remove_left_over(&self, name: &str) {
        let path = self.dir.join(name);
        if looks_like_ours(&path) {
            let _ = fs::remove_file(&path);
        }
    }

    /// Writes a new data file and puts it in place of the old one in one step.
    fn replace(&self, folder: &File, new: New, fill: impl Fill) -> Result<()> {
        if new.unnoticed && !fs::symlink_metadata(&self.path).doing("read", &self.path)?.is_file() {
            return Err(Trouble(format!("{} is a link", self.path.display())));
        }
        let file = self.make(UNFINISHED, new, fill)?;
        self.put_in_place(&file, UNFINISHED)?;
        disk::sync_all(folder).doing("write to", &self.dir)
    }

    /// Makes a data file with this name, or nothing.
    fn make(&self, name: &str, new: New, fill: impl Fill) -> Result<File> {
        self.remove_left_over(name);
        let path = self.dir.join(name);
        let file = disk::create(&path).doing("make", &path)?;
        if let Err(e) = self.write_new(&file, &path, new, fill) {
            let _ = fs::remove_file(&path);
            return Err(e);
        }
        Ok(file)
    }

    /// Makes the file with this name the data file, or takes it away if that can't be done.
    fn put_in_place(&self, file: &File, name: &str) -> Result<()> {
        let path = self.dir.join(name);
        disk::rename(file, &path, &self.path).doing("write", &self.path).inspect_err(|_| {
            let _ = fs::remove_file(&path);
        })
    }

    fn write_new(&self, file: &File, path: &Path, new: New, fill: impl Fill) -> Result<()> {
        if let Some(old) = new.old {
            let meta = old.metadata().doing("read", &self.path)?;
            // Only root always may do both of these.
            let owner = fchown(file, Some(meta.uid()), Some(meta.gid()));
            let rights = rights::copy(old, file);
            if new.unnoticed {
                owner.and(rights).doing("give the old owner and rights to", path)?;
            }
            file.set_permissions(meta.permissions()).doing("write", path)?;
        }
        let mut sum = crc::START;
        let mut at = 0;
        let mut bytes = vec![0; LOG as usize];
        bytes[..new.mark.len()].copy_from_slice(new.mark);
        if !new.mark.is_empty() {
            disk::write_at(file, new.mark, 0).doing("write", path)?;
            disk::sync(file).doing("write", path)?;
        }
        fill(&mut |record| {
            encode(&mut bytes, &mut sum, record);
            if bytes.len() >= 1 << 20 {
                disk::write_at(file, &bytes, at).doing("write", path)?;
                at += bytes.len() as u64;
                bytes.clear();
            }
            Ok(())
        })?;
        disk::write_at(file, &bytes, at).doing("write", path)?;
        let head = Head { n: new.n, end: at + bytes.len() as u64, sum };
        let mut start = [0; BASE + SLOT];
        start[..SLOT].copy_from_slice(&head.bytes());
        start[BASE..].copy_from_slice(&new.base.unwrap_or(head).bytes());
        for slot in [1, 0] {
            disk::write_at(file, &start, slot * BLOCK as u64).doing("write", path)?;
            disk::sync(file).doing("write", path)?;
        }
        Ok(())
    }
}

/// What a new data file is made for.
#[derive(Default)]
struct New<'a> {
    /// The number of its last write.
    n: u64,
    /// The file whose place it takes, and whose owner and rights it gets.
    old: Option<&'a File>,
    /// Only if it belongs to the same people and is in the same place.
    unnoticed: bool,
    /// Its base, if there are single writes in it already.
    base: Option<Head>,
    /// Stands at the start of the file until all of it is there, less than a slot. It is on the disk first.
    mark: &'a [u8],
}

/// Is this a new data file that was left over after a stop?
fn looks_like_ours(path: &Path) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut start = Vec::new();
    let read = File::open(path).and_then(|f| f.take(8).read_to_end(&mut start));
    // It may have been cut anywhere, and then there are zeros or nothing.
    let ours = |cut: usize| start[..cut] == MAGIC[..cut] && start[cut..].iter().all(|b| *b == 0);
    read.is_ok() && (0..=start.len()).any(ours)
}

/// Hands over the records for a new file, one after the other.
trait Fill: FnOnce(&mut dyn FnMut(Record) -> Result<()>) -> Result<()> {}
impl<F: FnOnce(&mut dyn FnMut(Record) -> Result<()>) -> Result<()>> Fill for F {}

/// Makes the names of the folder and of all folders above it safe, because some of
/// them may be new. Those that can't be opened or synced aren't ours.
fn sync_folders_above(dir: &Path) -> Result<()> {
    let full = dir.canonicalize().doing("open", dir)?;
    for folder in full.ancestors().skip(1) {
        match File::open(folder).and_then(|f| disk::sync_all(&f)) {
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::InvalidInput | ErrorKind::Unsupported
                ) => {}
            other => other.doing("write to", folder)?,
        }
    }
    Ok(())
}

#[path = "backup.rs"]
mod backup;
#[path = "repair.rs"]
mod repair;
pub use backup::backup;
pub use repair::repair;

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
