//! Brings back the last moment before the first damage in a data file.
//!
//! The log is read from its start for as long as its sums are right. Each `COMMIT` record on the way ends
//! a write, and the last one is where the repaired store ends. The slots aren't needed for that, so a
//! fault in them loses nothing. If there is no `COMMIT` before the damage, what is left is the base, as
//! long as it is whole. Where that ends is said at the start of the file, and also in the first two
//! `COMMIT` records, for files that are older than `repair`.
//!
//! The repaired log is the old one up to there, in a new file. The damaged file gets one more name, and
//! only when that is safe, the new one takes its place. So at each moment there is a data file.

use super::*;

/// What the user finds the damaged files under, with a number behind it.
const DAMAGED: &str = "minikv.data.damaged-";

/// Makes a damaged store work again. Returns the number of the last write that is left, and in words for
/// the user what was done, or None if nothing had to be done.
pub fn repair(dir: &Path) -> Result<(u64, Option<String>)> {
    let w = Writer { dir: dir.into(), path: dir.join(NAME), data: None, try_again_at: 0 };
    let nothing = || Trouble(format!("there is no store in {}, so there is nothing to repair", dir.display()));
    let folder = w.lock_if_there()?.ok_or_else(nothing)?;
    match Data::open(dir, false, |_, _| {}) {
        Ok(None) => return Err(nothing()),
        Ok(Some(data)) => {
            disk::sync(&data.file).doing("read", &w.path)?; // for the same reason as in `read`
            return Ok((data.head.n, None));
        }
        // What is wrong is found out once more below, also if the file just can't be read.
        Err(_) => {}
    }
    let old = File::open(&w.path).doing("open", &w.path)?;
    let left = left_of(&old, &w.path)?;
    let n = left.last.n;

    let fill = |write: &mut dyn FnMut(Record) -> _| {
        let mut walk = Walk::new(&old, &w.path, false, Place { at: LOG, before: crc::START }, 1 << 20);
        while walk.place.at < left.last.end {
            write(walk.next(left.last.end)?)?;
        }
        Ok(())
    };
    let new = New { n, old: Some(&old), unnoticed: false, base: Some(left.base) };
    let new = w.make(REPAIRING, new, fill)?;
    let put_away = w.put_away(&folder, &old).inspect_err(|_| w.remove_left_over(REPAIRING))?;
    if let Err(e) = w.put_in_place(&new, REPAIRING) {
        put_away.undo();
        return Err(e);
    }
    let unsure = |e: Trouble| Trouble(format!("{}. The store is repaired now, or damaged as before", e.0));
    disk::sync_dir(&folder).doing("write to", dir).map_err(unsure)?;
    Ok((n, Some(format!("{}. The damaged file is {} now", left.lost, put_away.damaged.display()))))
}

struct Left {
    base: Head,
    last: Head,
    /// What is known about the writes that aren't there any more.
    lost: String,
}

/// What can be brought back of a damaged file.
fn left_of(file: &File, path: &Path) -> Result<Left> {
    let hopeless = || {
        damaged(
            path,
            "no moment can be brought back for sure, because the damage goes back to what was there when the file \
             was last made small. Nothing was changed",
        )
    };
    let len = file.metadata().doing("read", path)?.len().max(LOG);
    let mut start = Vec::new();
    ReadAt { file, at: 0 }.take(LOG).read_to_end(&mut start).doing("read", path)?;
    start.resize(LOG as usize, 0); // it may be cut even there
    let slots = [0, BLOCK].map(|at| Head::parse(start[at..][..SLOT].try_into().unwrap()));
    let known = slots.iter().flatten().max_by_key(|head| head.n);
    // What lies behind the end was never confirmed. But if one of the slots is broken, it may have been that
    // one which said otherwise.
    let end = known.filter(|_| slots.iter().all(Option::is_some)).map_or(len, |head| head.end.clamp(LOG, len));

    let mut walk = Walk::new(file, path, false, Place { at: LOG, before: crc::START }, 1 << 20);
    // The start of each record before the first `COMMIT`, and the end of the last one. The base ends at one of them.
    let mut places = vec![walk.place];
    let mut left: Option<(Head, Head)> = None;
    let mut count = 0;
    while let Some(record) = walk.next_if_good(end)? {
        if record.kind != COMMIT {
            count += 1;
            if left.is_none() {
                places.push(walk.place);
            }
            continue;
        }
        let (base, before) = match left {
            Some((base, last)) => (base, last.n + count),
            None => {
                let base = Head::parse(record.value.try_into().unwrap()).ok_or_else(hopeless)?;
                let i = place_of(&places, &base).ok_or_else(hopeless)?;
                (base, base.n + (places.len() - 1 - i) as u64)
            }
        };
        left = Some((base, Head { n: before, end: walk.place.at, sum: walk.place.before }));
        count = 0;
    }
    // Only to see whether the disk can read the rest. If not, the user wants to look after that first.
    io::copy(&mut ReadAt { file, at: walk.place.at }, &mut io::sink()).doing("read", path)?;
    let (base, last) = match left {
        Some(left) => left,
        None => {
            // A value may hold an older copy of this file, with an older base in it.
            let bases = heads(file, path)?.into_iter().filter(|head| place_of(&places, head).is_some());
            let base = bases.max_by_key(|head| head.n).ok_or_else(hopeless)?;
            (base, base)
        }
    };
    let n = last.n;
    let lost = match known {
        Some(known) if known.n > n => format!("the writes after {n} are lost. The last one was {}", known.n),
        _ if last.end == end => format!("no write is lost as far as the file shows. The last one is {n}"),
        _ => format!("what was written after {n} is lost, and it can't be read how much that was"),
    };
    Ok(Left { base, last, lost })
}

/// Which of the places is the end that the head speaks of?
fn place_of(places: &[Place], head: &Head) -> Option<usize> {
    places.binary_search_by_key(&head.end, |place| place.at).ok().filter(|i| places[*i].before == head.sum)
}

/// All that looks like a slot, anywhere in the file.
fn heads(file: &File, path: &Path) -> Result<Vec<Head>> {
    let mut heads = Vec::new();
    let mut from = ReadAt { file, at: 0 };
    let mut buf = Vec::new();
    while from.by_ref().take(1 << 20).read_to_end(&mut buf).doing("read", path)? > 0 {
        let found = buf.windows(SLOT).filter(|b| b.starts_with(MAGIC));
        heads.extend(found.filter_map(|b| Head::parse(b.try_into().unwrap())));
        buf.drain(..buf.len().saturating_sub(SLOT - 1));
    }
    Ok(heads)
}

/// The other names that files have got.
struct PutAway {
    damaged: PathBuf,
    /// The damaged file didn't have that name before.
    is_new: bool,
    /// What a stopped `compact` had left over: its old and its new name.
    unfinished: Option<(PathBuf, PathBuf)>,
}

impl PutAway {
    /// Only as long as the damaged file still has its old name too.
    fn undo(&self) {
        if self.is_new {
            let _ = fs::remove_file(&self.damaged);
        }
        if let Some((old, new)) = &self.unfinished {
            let _ = fs::rename(new, old);
        }
    }
}

impl Writer {
    /// Gives the damaged file another name beside its old one, and what a stopped `compact` has left over
    /// gets a new one, because the next write would delete it. Afterwards the names are safe.
    fn put_away(&self, folder: &File, old: &File) -> Result<PutAway> {
        let mut names = (1u64..).map(|i| self.dir.join(format!("{DAMAGED}{i}")));
        let mut free_name = |old: Option<&File>| loop {
            let path = names.next().expect("there are enough numbers");
            // An earlier `repair` may have been stopped when it had got this far.
            let is_it = old.is_some_and(|old| same_file(old, &path).unwrap_or(false));
            if is_it || !there(&path)? {
                return Ok((path, !is_it));
            }
        };
        let (damaged, is_new) = free_name(Some(old))?;
        if is_new && disk::link(old, &self.path, &damaged).is_err() {
            self.copy_to(old, &damaged)?;
        }
        let mut put_away = PutAway { damaged, is_new, unfinished: None };
        let mut others = || {
            let path = self.dir.join(UNFINISHED);
            if looks_like_ours(&path) {
                let (new, _) = free_name(None)?;
                let file = File::open(&path).doing("open", &path)?;
                disk::rename(&file, &path, &new).doing("rename", &path)?;
                put_away.unfinished = Some((path, new));
            }
            disk::sync_dir(folder).doing("write to", &self.dir)
        };
        if let Err(e) = others() {
            put_away.undo();
            return Err(e);
        }
        Ok(put_away)
    }

    /// For file systems where a file can have only one name.
    fn copy_to(&self, old: &File, to: &Path) -> Result<()> {
        let mut part = to.as_os_str().to_owned();
        part.push(".unfinished");
        let part = PathBuf::from(part);
        let _ = fs::remove_file(&part);
        let copy = || {
            let file = disk::create(&part)?;
            file.set_permissions(old.metadata()?.permissions())?;
            let (mut from, mut at, mut buf) = (ReadAt { file: old, at: 0 }, 0, Vec::new());
            while from.by_ref().take(1 << 20).read_to_end(&mut buf)? > 0 {
                disk::write_at(&file, &buf, at)?;
                at += buf.len() as u64;
                buf.clear();
            }
            disk::sync(&file)?;
            disk::rename(&file, &part, to)
        };
        copy().doing("put the damaged file away as", to).inspect_err(|_| {
            let _ = fs::remove_file(&part);
        })
    }
}
