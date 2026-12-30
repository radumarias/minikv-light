//! Makes a copy of a store in a new folder.
//!
//! The copy is built in a folder beside that, with `.unfinished` behind its name, and that gets the right
//! name in one step when all of it is safe. Until then its data file starts with `MARK`. So every command
//! takes it for damaged, and a later `backup` knows for sure that it may take it away.

use super::*;
use crate::log::Stopped;
use std::fs::{Permissions, TryLockError};
use std::os::unix::fs::PermissionsExt;

const MARK: &[u8] = b"an unfinished copy by minikv";

/// Copies what is in the store, or in the folder of a node that is stopped, and returns the number of
/// the last write in it.
pub fn backup(dir: &Path, to: &Path) -> Result<u64> {
    let is_there = || Trouble(format!("{} is there already. A copy needs a new folder", to.display()));
    let exists = || if there(to)? { Err(is_there()) } else { Ok(()) };
    exists()?;
    let name = to.file_name().ok_or_else(is_there)?;
    let above = to.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder_above = File::open(above).doing("put the copy into", above)?;
    let to = &above.join(name);

    let from = File::open(dir).doing("open", dir)?;
    let source = Source::open(dir)?;
    // What the source holds never changes from here on, so others may write to the store.
    let mut unfinished = name.to_owned();
    unfinished.push(".unfinished");
    let path = above.join(unfinished);
    let folder = new_folder(&path)?;
    let copy = || {
        let new = New { n: source.n(), mark: MARK, ..New::default() };
        let w = Writer { path: path.join(NAME), dir: path.clone(), data: None, try_again_at: 0 };
        let file = w.make(NAME, new, |write| source.records(write))?;
        give_rights(source.file(), &file, 0o600).doing("look at", &w.path)?;
        give_rights(&from, &folder, 0o700).doing("look at", &path)?;
        disk::sync_all(&file).doing("write", &w.path)?; // the rights too
        disk::sync_all(&folder).doing("write to", &path)?;
        exists()?;
        disk::rename(&folder, &path, to).doing("make", to)
    };
    if let Err(e) = copy() {
        let _ = fs::remove_file(path.join(NAME));
        let _ = fs::remove_dir(&path);
        return Err(e);
    }
    let unsure = |e: Trouble| Trouble(format!("{}. The copy is whole, but may not outlast a power cut yet", e.0));
    disk::sync_all(&folder_above).doing("write to", above).map_err(unsure)?;
    Ok(source.n())
}

/// All that is there at one moment.
enum Source {
    Store { data: Data, path: PathBuf, now: u64 },
    Node(Stopped),
}

impl Source {
    fn open(dir: &Path) -> Result<Source> {
        if is_node(dir)? {
            return Stopped::open(dir).map(Source::Node);
        }
        let mut live = Live::default();
        let data = read(dir, |record, place| live.apply(&record, place.at))?;
        let mut data = data.ok_or_else(|| Trouble(format!("there is no store in {}", dir.display())))?;
        data.live = live;
        Ok(Source::Store { data, path: dir.join(NAME), now: clock::now() })
    }

    fn n(&self) -> u64 {
        match self {
            Source::Store { data, .. } => data.head.n,
            Source::Node(node) => node.n,
        }
    }

    fn file(&self) -> &File {
        match self {
            Source::Store { data, .. } => &data.file,
            Source::Node(node) => node.file(),
        }
    }

    fn records(&self, each: &mut dyn FnMut(Record) -> Result<()>) -> Result<()> {
        match self {
            Source::Store { data, path, now } => copy(data, path, std::iter::empty(), *now, each),
            Source::Node(node) => node.records(each),
        }
    }
}

/// An empty folder at this path, locked. If there is one already, it may only be that of a `backup` that was stopped.
fn new_folder(path: &Path) -> Result<File> {
    let in_the_way = || {
        Trouble(format!("{} is in the way. It holds something else than an unfinished copy, maybe a whole one that only didn't get its name. Rename or delete it", path.display()))
    };
    let made = disk::create_dir(path);
    let is_old = made.as_ref().is_err_and(|e| e.kind() == ErrorKind::AlreadyExists);
    if is_old && !fs::symlink_metadata(path).doing("look at", path)?.is_dir() {
        return Err(in_the_way());
    }
    let folder = if is_old { File::open(path).doing("open", path)? } else { made.doing("make", path)? };
    match folder.try_lock() {
        Err(TryLockError::WouldBlock) => {
            return Err(Trouble(format!("{} is in use, maybe by another backup to the same place", path.display())))
        }
        Err(TryLockError::Error(e)) => return Err(e).doing("lock", path),
        Ok(()) => {}
    }
    // It may have been another one's until just now.
    if !same_file(&folder, path).doing("look at", path)? {
        return Err(in_the_way());
    }
    for file in fs::read_dir(path).doing("read", path)? {
        let file = file.doing("read", path)?.path();
        if file.file_name() != Some(NAME.as_ref()) || !is_unfinished(&file) {
            return Err(in_the_way());
        }
        fs::remove_file(&file).doing("take away", &file)?;
    }
    Ok(folder)
}

/// Is it a data file that `backup` hasn't finished?
fn is_unfinished(path: &Path) -> bool {
    // As long as the mark isn't safe, there is nothing else in the file.
    let ours = |start: &[u8]| start.len() <= MARK.len() && start.iter().zip(MARK).all(|(b, m)| [0, *m].contains(b));
    is_marked(path) || start_of(path).is_some_and(|start| ours(&start))
}

/// The same, and it surely isn't anything else.
pub(super) fn is_marked(path: &Path) -> bool {
    start_of(path).is_some_and(|start| start.starts_with(MARK))
}

/// Its first bytes, if it is a file that can be read.
fn start_of(path: &Path) -> Option<Vec<u8>> {
    let mut start = Vec::new();
    fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    File::open(path).and_then(|f| f.take(MARK.len() as u64 + 1).read_to_end(&mut start)).ok()?;
    Some(start)
}

/// Gives a copy the owner, the group and the rights of the old one, as far as that goes, and never lets
/// more people in. Its owner may do at least what `owner` says. Some disks know no rights at all.
fn give_rights(old: &File, new: &File, owner: u32) -> io::Result<()> {
    let meta = old.metadata()?;
    if fchown(new, Some(meta.uid()), Some(meta.gid())).is_err() {
        let _ = fchown(new, None, Some(meta.gid()));
    }
    let mut mode = meta.mode() & 0o7777 | owner;
    if rights::copy(old, new).is_err() {
        mode &= 0o700;
    } else if new.metadata()?.gid() != meta.gid() {
        // Whoever is in one of the two groups gets only what all others get too.
        let both = mode >> 3 & mode & 7;
        mode = mode & 0o700 | both << 3 | both;
    }
    let _ = new.set_permissions(Permissions::from_mode(mode));
    Ok(())
}
