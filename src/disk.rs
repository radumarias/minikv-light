//! Every step that changes something on the disk goes through here, so that the
//! tests can write the steps down, let one fail, or cut the power between them.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileExt};
use std::path::Path;

/// Makes a file that mustn't be there yet.
pub fn create(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
    #[cfg(test)]
    if let Err(e) = trace::step(&file, trace::Step::Create(trace::name(path))) {
        fs::remove_file(path)?;
        return Err(e);
    }
    Ok(file)
}

/// The only thing here that changes nothing. The tests can make a part of the disk unreadable.
pub fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<usize> {
    #[cfg(test)]
    if trace::UNREADABLE.get().is_some_and(|bad| (at..at + buf.len() as u64).contains(&bad)) {
        return Err(io::Error::from_raw_os_error(5)); // input/output error
    }
    file.read_at(buf, at)
}

/// Makes a folder that mustn't be there yet. Only this user may look into it.
pub fn create_dir(path: &Path) -> io::Result<File> {
    fs::DirBuilder::new().mode(0o700).create(path)?;
    let folder = File::open(path);
    #[cfg(test)]
    let folder = folder.and_then(|f| trace::step(&f, trace::Step::Create(trace::name(path))).map(|()| f));
    folder.inspect_err(|_| {
        let _ = fs::remove_dir(path);
    })
}

pub fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    #[cfg(test)]
    if let Err(e) = trace::step(file, trace::Step::Write(at, bytes.to_vec())) {
        file.write_all_at(&bytes[..bytes.len() / 2], at)?;
        return Err(e);
    }
    file.write_all_at(bytes, at)
}

pub fn set_len(file: &File, len: u64) -> io::Result<()> {
    #[cfg(test)]
    trace::step(file, trace::Step::SetLen(len))?;
    file.set_len(len)
}

/// Comes back when everything written to the file so far is safe.
pub fn sync(file: &File) -> io::Result<()> {
    #[cfg(test)]
    trace::step(file, trace::Step::Sync)?;
    file.sync_data()
}

/// The same for the names in a folder, or for a file with its rights.
pub fn sync_all(file: &File) -> io::Result<()> {
    #[cfg(test)]
    trace::step(file, trace::Step::Sync)?;
    file.sync_all()
}

/// Gives `file`, which is at `from`, the name `to`.
pub fn rename(_file: &File, from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    trace::step(_file, trace::Step::Rename(trace::name(from), trace::name(to)))?;
    fs::rename(from, to)
}

/// Gives it one more name, which mustn't be there yet. Not all file systems can do that.
pub fn link(_file: &File, from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    trace::step(_file, trace::Step::Link(trace::name(to)))?;
    fs::hard_link(from, to)
}

#[cfg(test)]
pub mod trace {
    use std::cell::RefCell;
    use std::fs::File;
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    #[derive(Clone, Debug)]
    pub enum Step {
        Create(String),
        Write(u64, Vec<u8>),
        SetLen(u64),
        Sync,
        Rename(String, String),
        Link(String),
    }

    pub fn name(path: &Path) -> String {
        path.file_name().unwrap().to_str().unwrap().into()
    }

    #[derive(Default)]
    struct Trace {
        /// Tests that don't ask for it needn't keep it all in memory.
        on: bool,
        steps: Vec<(u64, Step)>,
        fail_at: Option<usize>,
    }

    thread_local!(static TRACE: RefCell<Trace> = RefCell::default());

    // The place of a byte, in any file.
    thread_local!(pub static UNREADABLE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) });

    /// Starts anew. The step with the number `fail_at` will fail.
    pub fn start(fail_at: Option<usize>) {
        TRACE.set(Trace { on: true, steps: Vec::new(), fail_at });
    }

    /// What was done since the start, each step with the inode of its file.
    pub fn steps() -> Vec<(u64, Step)> {
        TRACE.with_borrow(|t| t.steps.clone())
    }

    pub fn step(file: &File, step: Step) -> io::Result<()> {
        let inode = file.metadata()?.ino();
        TRACE.with_borrow_mut(|t| {
            if !t.on {
                return Ok(());
            }
            t.steps.push((inode, step));
            if t.fail_at == Some(t.steps.len() - 1) {
                return Err(io::Error::from_raw_os_error(28)); // no space left
            }
            Ok(())
        })
    }
}
