//! `minikv <dir> <command>`: keeps keys and values on disk. See INTERFACE.md.

mod crc;
mod disk;
mod store;

use std::ffi::OsString;
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;
use store::{Change, Trouble, Writer, MAX_KEY, MAX_VALUE};

const USAGE: &str = "usage: minikv <dir> put K V | del K | get K | scan | compact | load";

/// The longest line for `load` that can be right, without its line break.
const MAX_LINE: usize = "put ".len() + MAX_KEY + " ".len() + MAX_VALUE;

enum Stop {
    /// Typed wrong: exit code 2.
    Wrong(String),
    /// Trouble with the store, or with the input or output: exit code 3.
    Trouble(String),
    /// Whoever reads our output has had enough of it.
    NobodyListens,
}

impl From<Trouble> for Stop {
    fn from(t: Trouble) -> Stop {
        Stop::Trouble(t.0)
    }
}

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (code, message) = match run(&args) {
        Ok(code) => return ExitCode::from(code),
        Err(Stop::Wrong(m)) => (2, m),
        Err(Stop::Trouble(m)) => (3, m),
        Err(Stop::NobodyListens) => return ExitCode::SUCCESS,
    };
    let _ = writeln!(io::stderr(), "minikv: {message}");
    ExitCode::from(code)
}

fn run(args: &[OsString]) -> Result<u8, Stop> {
    let args: Vec<&[u8]> = args.iter().map(|a| a.as_bytes()).collect();
    let (dir, command) = match &args[..] {
        [dir, command @ ..] if !dir.is_empty() => (Path::new(std::ffi::OsStr::from_bytes(dir)), command),
        _ => return Err(Stop::Wrong(USAGE.into())),
    };
    match command {
        [b"put", key, value] => write(dir, checked(Change::Put(key, value))?)?,
        [b"del", key] => write(dir, checked(Change::Del(key))?)?,
        [b"get", key] => {
            check_key(key).map_err(Stop::Wrong)?;
            let Some(mut value) = store::get(dir, key)? else { return Ok(1) };
            value.push(b'\n');
            io::stdout().write_all(&value).and_then(|()| io::stdout().flush()).map_err(output)?;
        }
        [b"scan"] => scan(dir)?,
        [b"compact"] => {
            let n = Writer::open(dir)?.compact()?;
            say_ok(n..=n)?;
        }
        [b"load"] => load(dir)?,
        _ => return Err(Stop::Wrong(USAGE.into())),
    }
    Ok(0)
}

fn check_key(key: &[u8]) -> Result<(), String> {
    match key.len() {
        0 => Err("the key is empty".into()),
        1..=MAX_KEY => Ok(()),
        n => Err(format!("the key has {n} bytes, but at most {MAX_KEY} are allowed")),
    }
}

fn check(change: Change) -> Result<Change, String> {
    let (Change::Put(key, _) | Change::Del(key)) = change;
    check_key(key)?;
    match change {
        Change::Put(_, v) if v.len() > MAX_VALUE => {
            Err(format!("the value has {} bytes, but at most {MAX_VALUE} are allowed", v.len()))
        }
        _ => Ok(change),
    }
}

fn checked(change: Change) -> Result<Change, Stop> {
    check(change).map_err(Stop::Wrong)
}

fn write(dir: &Path, change: Change) -> Result<(), Stop> {
    let n = Writer::open(dir)?.change(&[change])?;
    say_ok(n..=n)
}

fn output(e: io::Error) -> Stop {
    match e.kind() {
        ErrorKind::BrokenPipe => Stop::NobodyListens,
        _ => Stop::Trouble(format!("can't write the output: {e}")),
    }
}

/// Only for writes that are safe on the disk.
fn say_ok(numbers: std::ops::RangeInclusive<u64>) -> Result<(), Stop> {
    let text: String = numbers.map(|n| format!("ok {n}\n")).collect();
    let mut out = io::stdout();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| Stop::Trouble(format!("the write is done, but can't say so on the output: {e}")))
}

fn scan(dir: &Path) -> Result<(), Stop> {
    let scan = store::scan(dir)?;
    let mut out = BufWriter::with_capacity(1 << 16, io::stdout().lock());
    scan.each(|key, value| [key, b"\t", value, b"\n"].iter().try_for_each(|part| out.write_all(part)).map_err(output))?;
    out.flush().map_err(output)
}

enum Line<'a> {
    Change(Change<'a>),
    Compact,
}

fn parse(line: &[u8]) -> Result<Line<'_>, String> {
    if line == b"compact" {
        return Ok(Line::Compact);
    }
    let change = if let Some(rest) = line.strip_prefix(b"put ") {
        let space = rest.iter().position(|b| *b == b' ').ok_or("there is no space behind the key")?;
        Change::Put(&rest[..space], &rest[space + 1..])
    } else if let Some(key) = line.strip_prefix(b"del ") {
        if key.contains(&b' ') {
            return Err("there is a space in the key".into());
        }
        Change::Del(key)
    } else {
        return Err("it isn't `put K V`, `del K` or `compact`".into());
    };
    check(change).map(Line::Change)
}

/// Carries out the lines that are there, makes them safe together, says `ok` for
/// each, and only then waits for more.
fn load(dir: &Path) -> Result<(), Stop> {
    let mut writer = Writer::open(dir)?;
    let mut input = io::stdin().lock();
    let mut lines_done = 0;
    let mut buf = Vec::new(); // starts with the first line that isn't done
    loop {
        let old = buf.len();
        buf.resize(old + (1 << 20), 0);
        let n = loop {
            match input.read(&mut buf[old..]) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                other => break other.map_err(|e| Stop::Trouble(format!("can't read the input: {e}")))?,
            }
        };
        buf.truncate(old + n);
        if n == 0 {
            if !buf.is_empty() {
                carry_out(&mut writer, &buf, &mut lines_done)?; // the last line has no line break
            }
            return Ok(());
        }
        if let Some(i) = buf[old..].iter().rposition(|b| *b == b'\n') {
            carry_out(&mut writer, &buf[..old + i], &mut lines_done)?;
            buf.drain(..=old + i);
        }
        if buf.len() > MAX_LINE {
            return Err(Stop::Wrong(format!("line {}: it is too long", lines_done + 1)));
        }
    }
}

/// Stops at the first line that is wrong. Those before it are done.
fn carry_out(writer: &mut Writer, lines: &[u8], lines_done: &mut u64) -> Result<(), Stop> {
    let mut changes = Vec::new();
    for line in lines.split(|b| *b == b'\n') {
        *lines_done += 1;
        match parse(line) {
            Ok(Line::Change(change)) => changes.push(change),
            Ok(Line::Compact) => {
                write_all(writer, &mut changes)?;
                let n = writer.compact()?;
                say_ok(n..=n)?;
            }
            Err(e) => {
                write_all(writer, &mut changes)?;
                return Err(Stop::Wrong(format!("line {lines_done}: {e}")));
            }
        }
    }
    write_all(writer, &mut changes)
}

fn write_all(writer: &mut Writer, changes: &mut Vec<Change>) -> Result<(), Stop> {
    if changes.is_empty() {
        return Ok(());
    }
    let n = writer.change(changes)?;
    say_ok(n + 1 - changes.len() as u64..=n)?;
    changes.clear();
    Ok(())
}
