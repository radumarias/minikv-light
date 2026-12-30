//! Brings back the last moment before the first damage in a data file.
//!
//! The log is read from its start for as long as its sums are right. The base has to be whole. Behind
//! that, each `COMMIT` on the way ends a write, and behind an `EACH` each record is one. The last of them is
//! where the repaired store ends. The slots aren't needed for that, so a fault in them loses nothing.
//! Where the base ends is said at the start of the file. In files that are older than `repair` it stands
//! only in the first two `COMMIT` records.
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
    if backup::is_unfinished(&w.path) {
        return Err(damaged(
            &w.path,
            "it is an unfinished copy by `backup`. The store that it was made from has all of it",
        ));
    }
    let old = File::open(&w.path).doing("open", &w.path)?;
    let left = left_of(&old, &w.path)?;
    let n = left.last.n;

    let fill = |write: &mut dyn FnMut(Record) -> _| {
        let mut walk = Walk::new(&old, &w.path, false, START, 1 << 20);
        while walk.place.at < left.last.end {
            write(walk.next(left.last.end)?)?;
        }
        // Those behind the damage may have had a common `COMMIT` with those in front of it. What stands in
        // it is never asked for, because this file says its base itself.
        if left.ends_a_write {
            Ok(())
        } else {
            write(Record::commit(&left.base.bytes()))
        }
    };
    let new = New { n, old: Some(&old), base: Some(left.base), ..New::default() };
    let new = w.make(REPAIRING, new, fill)?;
    let put_away = w.put_away(&folder, &old).inspect_err(|_| w.remove_left_over(REPAIRING))?;
    if let Err(e) = w.put_in_place(&new, REPAIRING) {
        put_away.undo();
        return Err(e);
    }
    let unsure = |e: Trouble| Trouble(format!("{}. The store is repaired now, or damaged as before", e.0));
    disk::sync_all(&folder).doing("write to", dir).map_err(unsure)?;
    Ok((n, Some(format!("{}. The damaged file is {} now", left.lost, put_away.damaged.display()))))
}

pub(super) struct Left {
    base: Head,
    last: Head,
    /// The log ends with a `COMMIT` there, or with the base.
    ends_a_write: bool,
    /// What is known about the writes that aren't there any more.
    lost: String,
}

/// What can be brought back of a damaged file.
pub(super) fn left_of(file: &File, path: &Path) -> Result<Left> {
    let len = file.metadata().doing("read", path)?.len().max(LOG);
    let mut start = Vec::new();
    ReadAt { file, at: 0 }.take(LOG).read_to_end(&mut start).doing("read", path)?;
    start.resize(LOG as usize, 0); // it may be cut even there
    let head = |at: usize| Head::parse(start[at..][..SLOT].try_into().unwrap());
    let slots = [head(0), head(BLOCK)];
    let known = slots.iter().flatten().max_by_key(|head| head.n);
    let slots_are_good = slots.iter().all(Option::is_some);
    // What lies behind the end was never confirmed. But if one of the slots is broken, it may have been that
    // one which said otherwise.
    let end = known.filter(|_| slots_are_good).map_or(len, |head| head.end.clamp(LOG, len));
    let base = match head(BASE).or(head(BLOCK + BASE)) {
        Some(base) => Some(base),
        None => old_base(file, path, end)?.or(slots.into_iter().flatten().min_by_key(|head| head.end)),
    };

    let mut walk = Walk::new(file, path, false, START, 1 << 20);
    let mut last = None;
    let (mut n, mut each, mut ends_a_write) = (0, false, true);
    loop {
        let is_base = |base: &Head| walk.place == Place { at: base.end, before: base.sum };
        if let (None, Some(base)) = (last, base.filter(is_base)) {
            (last, n) = (Some(base), base.n);
        }
        let Some(record) = walk.next_if_good(end)? else { break };
        let kind = record.kind;
        n += record.is_write() as u64;
        match kind {
            EACH => each = true,
            COMMIT => each = false,
            _ => {}
        }
        if last.is_some() && (kind == COMMIT || each && kind != EACH) {
            last = Some(Head { n, end: walk.place.at, sum: walk.place.before });
            ends_a_write = kind == COMMIT;
        }
    }
    // Only to see whether the disk can read the rest. If not, the user wants to look after that first.
    io::copy(&mut ReadAt { file, at: walk.place.at }, &mut io::sink()).doing("read", path)?;

    let (Some(base), Some(last)) = (base, last) else {
        return Err(damaged(
            path,
            "no moment can be brought back for sure, because the damage goes back to what was there when the file \
             was last made small. Nothing was changed",
        ));
    };
    let n = last.n;
    let lost = match known {
        Some(known) if known.n > n => {
            let at_least = if slots_are_good { "" } else { "at least " };
            format!("the writes after {n} are lost. The last one was {at_least}{}", known.n)
        }
        _ if slots_are_good || last.end == end => {
            format!("no write is lost as far as the file shows. The last one is {n}")
        }
        _ => format!("what was written after {n} is lost, and it can't be read how much that was"),
    };
    Ok(Left { base, last, ends_a_write, lost })
}

/// The base of a file from before there was a `repair`, out of its first or second `COMMIT`. The one where
/// the damage is may be skipped, if its lengths are still right.
///
/// Never look for it anywhere else in the file: a value may hold a copy of another one.
fn old_base(file: &File, path: &Path, end: u64) -> Result<Option<Head>> {
    let mut walk = Walk::new(file, path, false, START, 1 << 20);
    let mut skipped = false;
    loop {
        let place = walk.place;
        match walk.next_if_good(end)? {
            Some(record) if record.kind == COMMIT => return Ok(Head::parse(record.value.try_into().unwrap())),
            Some(_) => {}
            None if skipped => return Ok(None),
            None => {
                let Some(next) = behind(file, place, end).doing("read", path)? else { return Ok(None) };
                walk = Walk::new(file, path, false, next, 1 << 20);
                skipped = true;
            }
        }
    }
}

/// The place behind a damaged record, going by the lengths that it says.
fn behind(file: &File, place: Place, end: u64) -> io::Result<Option<Place>> {
    if end - place.at < (FRONT + SUM) as u64 {
        return Ok(None);
    }
    let mut front = [0; FRONT];
    ReadAt { file, at: place.at }.read_exact(&mut front)?;
    let key = u16::from_le_bytes([front[1], front[2]]) as u64;
    let value = u32::from_le_bytes(front[3..].try_into().unwrap()) as u64;
    let at = place.at + (FRONT + SUM) as u64 + key + value;
    if at > end {
        return Ok(None);
    }
    let mut before = [0; SUM];
    ReadAt { file, at: at - SUM as u64 }.read_exact(&mut before)?;
    Ok(Some(Place { at, before: u64::from_le_bytes(before) }))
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
            disk::sync_all(folder).doing("write to", &self.dir)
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
