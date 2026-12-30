//! The store: one file, `minikv.data`, that only grows at its end until `compact`.
//!
//! ```text
//! 0     slot 0, then zeros     a slot: magic, N, end of the log, sum of the log, sum of the slot
//! 4096  slot 1, then zeros
//! 8192  the log: records       a record: kind, key length, value length, key, value, sum
//! ```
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
//! The lock is on the folder, because `compact` puts a new file in place of the old
//! one. The system lets go of it when the program ends, however it ends.

use crate::clock;
use crate::crc;
use crate::disk;
use std::collections::BTreeMap;
use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, ErrorKind, Read, Seek, SeekFrom};
use std::os::unix::fs::{fchown, FileExt, MetadataExt};
use std::path::{Path, PathBuf};

pub const MAX_KEY: usize = 1024;
pub const MAX_VALUE: usize = 1_000_000;
pub const MAX_SECONDS: u64 = 1_000_000_000;

const NAME: &str = "minikv.data";
/// A new file that hasn't got its name yet. It may be left over after a stop.
const UNFINISHED: &str = "minikv.data.unfinished";

const MAGIC: &[u8; 8] = b"minikv\x001";
const BLOCK: usize = 4096;
const SLOT: usize = 40;
const LOG: u64 = 2 * BLOCK as u64;

const PUT: u8 = 1;
const DEL: u8 = 2;
const COMMIT: u8 = 3;
const PUT_UNTIL: u8 = 4;
/// Kind and lengths in front of a record, and the sum behind it.
const FRONT: usize = 7;
const SUM: usize = 8;
/// The time in front of the value in a `PUT_UNTIL`.
const END: usize = 8;

/// The end of a key that stays. Other ends are in milliseconds since 1970.
const NEVER: u64 = u64::MAX;

/// Trouble with the store, in words for the user.
#[derive(Debug)]
pub struct Trouble(pub String);
type Result<T> = std::result::Result<T, Trouble>;

/// Says what was being done when an error came up.
trait Doing<T> {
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

struct Record<'a> {
    kind: u8,
    key: &'a [u8],
    value: &'a [u8],
    /// `NEVER`, but for a `PUT_UNTIL`.
    end: u64,
}

impl<'a> Record<'a> {
    fn put(key: &'a [u8], value: &'a [u8], end: u64) -> Self {
        Record { kind: if end == NEVER { PUT } else { PUT_UNTIL }, key, value, end }
    }

    fn is_put(&self) -> bool {
        matches!(self.kind, PUT | PUT_UNTIL)
    }
}

/// Where a record is, and the sum of the log before it.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    at: u64,
    before: u64,
}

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

/// Reads records one after the other and checks each.
struct Walk<'a> {
    from: BufReader<&'a File>,
    path: &'a Path,
    place: Place,
    buf: Vec<u8>,
}

impl<'a> Walk<'a> {
    fn new(file: &'a File, path: &'a Path, place: Place, buffer: usize) -> Result<Self> {
        let mut from = BufReader::with_capacity(buffer, file);
        from.seek(SeekFrom::Start(place.at)).doing("read", path)?;
        Ok(Walk { from, path, place, buf: Vec::new() })
    }

    /// The next record, which has to end at `end` or before.
    fn next(&mut self, end: u64) -> Result<Record<'_>> {
        let at = self.place.at;
        let bad = || damaged(self.path, format!("the record at byte {at} isn't what was written"));
        if end - at < (FRONT + SUM) as u64 {
            return Err(bad());
        }
        let mut front = [0; FRONT];
        self.from.read_exact(&mut front).doing("read", self.path)?;
        let kind = front[0];
        let key = u16::from_le_bytes([front[1], front[2]]) as usize;
        let value = u32::from_le_bytes(front[3..].try_into().unwrap()) as usize;
        let sizes_fit = match kind {
            PUT => (1..=MAX_KEY).contains(&key) && value <= MAX_VALUE,
            PUT_UNTIL => (1..=MAX_KEY).contains(&key) && (END..=END + MAX_VALUE).contains(&value),
            DEL => (1..=MAX_KEY).contains(&key) && value == 0,
            COMMIT => key == 0 && value == SLOT,
            _ => false,
        };
        let body = key + value;
        let size = (FRONT + body + SUM) as u64;
        if !sizes_fit || size > end - at {
            return Err(bad());
        }
        self.buf.resize(body + SUM, 0);
        self.from.read_exact(&mut self.buf).doing("read", self.path)?;
        let sum = crc::update(crc::update(self.place.before, &front), &self.buf[..body]);
        if sum.to_le_bytes() != self.buf[body..] {
            return Err(bad());
        }
        self.place = Place { at: at + size, before: sum };
        let (key, mut value) = self.buf[..body].split_at(key);
        let mut end = NEVER;
        if kind == PUT_UNTIL {
            let (time, rest) = value.split_at(END);
            (end, value) = (u64::from_le_bytes(time.try_into().unwrap()), rest);
        }
        Ok(Record { kind, key, value, end })
    }
}

fn damaged(path: &Path, what: impl Display) -> Trouble {
    Trouble(format!("{} is damaged: {what}", path.display()))
}

/// A data file that was checked from its first to its last byte.
struct Data {
    file: File,
    head: Head,
    slots: [[u8; SLOT]; 2],
    /// Which slot `head` is from.
    newer: usize,
    /// That slot was cut while it was written and has to be written again.
    cut: bool,
}

impl Data {
    /// Opens and checks the file, and shows each record with its place.
    /// None if there is no such file.
    fn open(dir: &Path, write: bool, mut each: impl FnMut(Record, Place)) -> Result<Option<Data>> {
        let path = &dir.join(NAME);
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

        let start = Place { at: LOG, before: crc::START };
        let mut walk = Walk::new(&file, path, start, 1 << 20)?;
        while walk.place.at < head.end {
            let place = walk.place;
            each(walk.next(head.end)?, place);
        }
        if walk.place != (Place { at: head.end, before: head.sum }) {
            return Err(damaged(path, "its parts don't fit together"));
        }
        let other = 1 - newer;
        if Head::parse(&slots[other]).is_some() {
            return Ok(Some(Data { file, head, slots, newer, cut: false }));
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
            } else {
                n += 1;
            }
            each(record, place);
        }
        let old = old.ok_or_else(bad_slot)?;
        let head = Head { n, end: walk.place.at, sum: walk.place.before };
        let (new, found) = (head.bytes(), slots[other]);
        if !(0..=SLOT).any(|cut| found[..cut] == new[..cut] && found[cut..] == old[cut..]) {
            return Err(bad_slot());
        }
        Ok(Some(Data { file, head, slots, newer: other, cut: true }))
    }

    /// Is the file at `path` still this one, as it was left?
    fn is_unchanged(&self, path: &Path) -> io::Result<bool> {
        let (mine, now) = (self.file.metadata()?, fs::metadata(path)?);
        Ok((mine.dev(), mine.ino()) == (now.dev(), now.ino())
            && now.len() == self.head.end
            && read_slots(&self.file)? == (self.slots, true))
    }

    fn write_slot(&mut self, slot: usize) -> io::Result<()> {
        self.slots[slot] = self.head.bytes();
        disk::write_at(&self.file, &self.slots[slot], (slot * BLOCK) as u64)?;
        disk::sync(&self.file)
    }

    fn append<'a>(&mut self, changes: impl IntoIterator<Item = Change<'a>>, path: &Path) -> Result<()> {
        if self.cut {
            self.write_slot(self.newer).doing("write", path)?;
            self.cut = false;
        }
        let older = 1 - self.newer;
        let end = self.head.end;
        let mut sum = self.head.sum;
        let mut n = self.head.n;
        let mut bytes = Vec::new();
        let now = clock::now();
        for change in changes {
            n += 1;
            let record = match change {
                Change::Put(key, value) => Record::put(key, value, NEVER),
                Change::PutFor(key, value, seconds) => Record::put(key, value, now + seconds * 1000),
                Change::Del(key) => Record { kind: DEL, key, value: &[], end: NEVER },
            };
            encode(&mut bytes, &mut sum, record);
        }
        if bytes.is_empty() {
            // The last write may be from another one that was killed before it was safe.
            return disk::sync(&self.file).doing("write", path);
        }
        encode(&mut bytes, &mut sum, Record { kind: COMMIT, key: &[], value: &self.slots[older], end: NEVER });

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

/// The two slots, and whether there are only zeros behind each.
fn read_slots(file: &File) -> io::Result<([[u8; SLOT]; 2], bool)> {
    let mut start = [0; LOG as usize];
    file.read_exact_at(&mut start, 0)?;
    let slot = |i: usize| start[i * BLOCK..][..SLOT].try_into().unwrap();
    let zeros = |i: usize| start[i * BLOCK + SLOT..(i + 1) * BLOCK].iter().all(|b| *b == 0);
    Ok(([slot(0), slot(1)], zeros(0) && zeros(1)))
}

/// The folder, locked until this is dropped. None if there is no such folder.
fn lock(dir: &Path, alone: bool) -> Result<Option<File>> {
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

/// Where the value of each key is, and when the key ends.
type Index = BTreeMap<Vec<u8>, (Place, u64)>;

/// Goes through the whole log. What has ended by now is left out.
fn index(open: impl FnOnce(&mut dyn FnMut(Record, Place)) -> Result<Option<Data>>) -> Result<(Option<Data>, Index)> {
    let mut places = Index::new();
    let data = open(&mut |r, place| {
        if r.is_put() {
            places.insert(r.key.to_vec(), (place, r.end));
        } else if r.kind == DEL {
            places.remove(r.key);
        }
    })?;
    let now = clock::now();
    places.retain(|_, (_, end)| *end > now);
    Ok((data, places))
}

/// All keys and values at one moment.
pub struct Scan {
    data: Option<Data>,
    path: PathBuf,
    places: Index,
}

pub fn scan(dir: &Path) -> Result<Scan> {
    let (data, places) = index(|each| read(dir, each))?;
    Ok(Scan { data, path: dir.join(NAME), places })
}

impl Scan {
    /// Calls `each` with every key and value, sorted by key, until it returns an error.
    pub fn each<E: From<Trouble>>(
        &self,
        mut each: impl FnMut(&[u8], &[u8]) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        self.records(|r| each(r.key, r.value))
    }

    fn records<E: From<Trouble>>(
        &self,
        mut each: impl FnMut(Record) -> std::result::Result<(), E>,
    ) -> std::result::Result<(), E> {
        let Some(data) = &self.data else { return Ok(()) };
        for &(place, _) in self.places.values() {
            // Checked once more, because it is read once more.
            let mut walk = Walk::new(&data.file, &self.path, place, BLOCK)?;
            each(walk.next(data.head.end)?)?;
        }
        Ok(())
    }
}

/// Changes a store. It holds the lock only while it works, not between two calls.
pub struct Writer {
    dir: PathBuf,
    path: PathBuf,
    data: Option<Data>,
}

impl Writer {
    /// Checks the store, or makes a new one.
    pub fn open(dir: &Path) -> Result<Writer> {
        let mut w = Writer { dir: dir.into(), path: dir.join(NAME), data: None };
        fs::create_dir_all(dir).doing("make the folder", dir)?;
        let folder = w.lock()?;
        w.data = Data::open(dir, true, |_, _| {})?;
        if w.data.is_some() {
            w.settle(&folder)?;
        } else {
            sync_folders_above(dir)?;
            w.data = Some(w.replace(&folder, 0, None, |_| Ok(()))?);
        }
        Ok(w)
    }

    /// Carries out the changes, all or none, and returns the number of the last write.
    pub fn change<'a>(&mut self, changes: impl IntoIterator<Item = Change<'a>>) -> Result<u64> {
        let folder = self.lock()?;
        let path = self.path.clone();
        let data = self.current(&folder)?;
        data.append(changes, &path)?;
        Ok(data.head.n)
    }

    pub fn compact(&mut self) -> Result<u64> {
        let folder = self.lock()?;
        let (data, places) = index(|each| Data::open(&self.dir, true, each))?;
        let data = data.ok_or_else(|| self.gone())?;
        self.settle(&folder)?;
        let n = data.head.n;
        let scan = Scan { data: Some(data), path: self.path.clone(), places };
        let old = scan.data.as_ref().map(|d| &d.file);
        self.data = Some(self.replace(&folder, n, old, |write| scan.records(write))?);
        Ok(n)
    }

    fn lock(&self) -> Result<File> {
        lock(&self.dir, true)?.ok_or_else(|| self.gone())
    }

    fn gone(&self) -> Trouble {
        Trouble(format!("{} is gone", self.path.display()))
    }

    /// The data file, checked again if somebody else wrote since the last time.
    fn current(&mut self, folder: &File) -> Result<&mut Data> {
        let unchanged = match &self.data {
            Some(data) => match data.is_unchanged(&self.path) {
                Err(e) if e.kind() == ErrorKind::NotFound => return Err(self.gone()),
                other => other.doing("read", &self.path)?,
            },
            None => false,
        };
        if !unchanged {
            self.data = Data::open(&self.dir, true, |_, _| {})?;
            self.settle(folder)?;
        }
        if self.data.is_none() {
            return Err(self.gone());
        }
        Ok(self.data.as_mut().unwrap())
    }

    /// Finishes what another one may have left half done when it was stopped.
    fn settle(&self, folder: &File) -> Result<()> {
        // It may have stopped between giving a new file its name and making that safe.
        disk::sync_dir(folder).doing("write to", &self.dir)?;
        self.remove_unfinished();
        Ok(())
    }

    /// Takes a left over new file away, but only if it looks like one of ours.
    fn remove_unfinished(&self) {
        let path = self.dir.join(UNFINISHED);
        if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return;
        }
        let mut start = Vec::new();
        let read = File::open(&path).and_then(|f| f.take(8).read_to_end(&mut start));
        // It may have been cut anywhere, and then there are zeros or nothing.
        let ours = |cut: usize| start[..cut] == MAGIC[..cut] && start[cut..].iter().all(|b| *b == 0);
        if read.is_ok() && (0..=start.len()).any(ours) {
            let _ = fs::remove_file(&path);
        }
    }

    /// Writes a new data file and puts it in place of the old one in one step.
    fn replace(&self, folder: &File, n: u64, old: Option<&File>, fill: impl Fill) -> Result<Data> {
        self.remove_unfinished();
        let path = self.dir.join(UNFINISHED);
        let file = disk::create(&path).doing("make", &path)?;
        let written = self.write_new(file, &path, n, old, fill).and_then(|data| {
            disk::rename(&data.file, &path, &self.path).doing("write", &self.path)?;
            Ok(data)
        });
        if written.is_err() {
            let _ = fs::remove_file(&path);
        }
        let data = written?;
        disk::sync_dir(folder).doing("write to", &self.dir)?;
        Ok(data)
    }

    fn write_new(&self, file: File, path: &Path, n: u64, old: Option<&File>, fill: impl Fill) -> Result<Data> {
        if let Some(old) = old {
            let old = old.metadata().doing("read", &self.path)?;
            let _ = fchown(&file, Some(old.uid()), Some(old.gid())); // only root always may
            file.set_permissions(old.permissions()).doing("write", path)?;
        }
        let mut sum = crc::START;
        let mut at = 0;
        let mut bytes = vec![0; LOG as usize];
        fill(&mut |record| {
            encode(&mut bytes, &mut sum, record);
            if bytes.len() >= 1 << 20 {
                disk::write_at(&file, &bytes, at).doing("write", path)?;
                at += bytes.len() as u64;
                bytes.clear();
            }
            Ok(())
        })?;
        disk::write_at(&file, &bytes, at).doing("write", path)?;
        let head = Head { n, end: at + bytes.len() as u64, sum };
        let mut data = Data { file, head, slots: [head.bytes(); 2], newer: 0, cut: false };
        data.write_slot(0).doing("write", path)?;
        data.write_slot(1).doing("write", path)?;
        Ok(data)
    }
}

/// Hands over the records for a new file, one after the other.
trait Fill: FnOnce(&mut dyn FnMut(Record) -> Result<()>) -> Result<()> {}
impl<F: FnOnce(&mut dyn FnMut(Record) -> Result<()>) -> Result<()>> Fill for F {}

/// Makes the names of the folder and of all folders above it safe, because some of
/// them may be new. Those that can't be opened or synced aren't ours.
fn sync_folders_above(dir: &Path) -> Result<()> {
    let full = dir.canonicalize().doing("open", dir)?;
    for folder in full.ancestors().skip(1) {
        match File::open(folder).and_then(|f| disk::sync_dir(&f)) {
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

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
