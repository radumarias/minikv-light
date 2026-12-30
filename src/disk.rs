//! Every step that changes something on the disk goes through here, so that the
//! tests can write the steps down, let one fail, or cut the power between them.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// Makes a file that mustn't be there yet.
pub fn create(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
    #[cfg(test)]
    if let Err(e) = trace::step(&file, trace::Step::Create) {
        fs::remove_file(path)?;
        return Err(e);
    }
    Ok(file)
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

/// The same for the names in a folder.
pub fn sync_dir(dir: &File) -> io::Result<()> {
    #[cfg(test)]
    trace::step(dir, trace::Step::Sync)?;
    dir.sync_all()
}

/// Gives `file`, which is at `from`, the name `to`.
pub fn rename(_file: &File, from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    trace::step(_file, trace::Step::Rename)?;
    fs::rename(from, to)
}

#[cfg(test)]
pub mod trace {
    use std::cell::RefCell;
    use std::fs::File;
    use std::io;
    use std::os::unix::fs::MetadataExt;

    #[derive(Clone, Debug)]
    pub enum Step {
        Create,
        Write(u64, Vec<u8>),
        SetLen(u64),
        Sync,
        Rename,
    }

    #[derive(Default)]
    struct Trace {
        /// Tests that don't ask for it needn't keep it all in memory.
        on: bool,
        steps: Vec<(u64, Step)>,
        fail_at: Option<usize>,
    }

    thread_local!(static TRACE: RefCell<Trace> = RefCell::default());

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
