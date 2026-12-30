//! `minikv <dir> <command>`: keeps keys and values on disk. See INTERFACE.md.

mod clock;
mod crc;
mod disk;
mod log;
mod net;
mod node;
mod raft;
mod rights;
mod store;
mod wire;

use log::{Stopped, MAX_NODES};
use std::ffi::OsString;
use std::io::{self, BufWriter, ErrorKind, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;
use store::{Change, Part, Trouble, Writer, MAX_KEY, MAX_SECONDS, MAX_VALUE};

const USAGE: &str = "\
usage: minikv <dir> put K V [ttl SECONDS] | swap K OLD NEW | del K | get K | scan [after KEY] [limit N] | count [PREFIX] | compact | load | batch | repair | backup FOLDER
or: minikv <dir> node ID ADDR,ADDR,...";

/// The longest line for `load` that can be right, without its line break.
const MAX_LINE: usize = "put ".len() + MAX_KEY + " ".len() + MAX_VALUE + " ttl 1000000000".len();

/// The most bytes that a `batch` may have, because it has to fit into memory.
const MAX_BATCH: usize = 100_000_000;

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
        [b"put", key, value, b"ttl", seconds] => {
            let seconds = check_seconds(seconds).map_err(Stop::Wrong)?;
            write(dir, checked(Change::PutFor(key, value, seconds))?)?
        }
        [b"swap", key, old, new] => {
            check_swap(key, old, new).map_err(Stop::Wrong)?;
            let Some(n) = store::swap(dir, key, old, new)? else {
                // Not like `get` if nobody listens: exit code 0 would say that it was done.
                let said = io::stdout().write_all(b"no\n").and_then(|()| io::stdout().flush());
                said.map_err(|e| Stop::Trouble(format!("nothing was changed, but can't say `no` on the output: {e}")))?;
                return Ok(1);
            };
            say_ok(n..=n)?;
        }
        [b"del", key] => write(dir, checked(Change::Del(key))?)?,
        [b"get", key] => {
            check_key(key).map_err(Stop::Wrong)?;
            let value = if store::is_node(dir)? { Stopped::open(dir)?.get(key)? } else { store::get(dir, key)? };
            let Some(mut value) = value else { return Ok(1) };
            value.push(b'\n');
            io::stdout().write_all(&value).and_then(|()| io::stdout().flush()).map_err(output)?;
        }
        [b"scan"] => scan(dir, Part::ALL)?,
        [b"scan", b"limit", n] => scan(dir, Part { most: check_limit(n)?, ..Part::ALL })?,
        [b"scan", b"after", key] => scan(dir, Part { after: key, ..Part::ALL })?,
        [b"scan", b"after", key, b"limit", n] => scan(dir, Part { after: key, most: check_limit(n)? })?,
        [b"count"] => count(dir, b"")?,
        [b"count", prefix] => count(dir, prefix)?,
        [b"compact"] => {
            let n = Writer::open(dir)?.compact()?;
            say_ok(n..=n)?;
        }
        [b"backup", folder] if !folder.is_empty() => {
            let n = store::backup(dir, Path::new(std::ffi::OsStr::from_bytes(folder)))?;
            say_ok(n..=n)?;
        }
        [b"load"] => load(dir)?,
        [b"repair"] => {
            let (n, lost) = store::repair(dir)?;
            if let Some(lost) = lost {
                let _ = writeln!(io::stderr(), "minikv: {lost}");
            }
            say_ok(n..=n)?;
        }
        [b"batch"] => batch(dir)?,
        [b"node", id, list] => {
            let (id, list) = check_nodes(id, list).map_err(Stop::Wrong)?;
            node::run(dir, id, list)?
        }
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

fn check_value(value: &[u8]) -> Result<(), String> {
    match value.len() {
        0..=MAX_VALUE => Ok(()),
        n => Err(format!("the value has {n} bytes, but at most {MAX_VALUE} are allowed")),
    }
}

fn check_swap(key: &[u8], old: &[u8], new: &[u8]) -> Result<(), String> {
    check_key(key).and_then(|()| check_value(old)).and_then(|()| check_value(new))
}

fn check_seconds(digits: &[u8]) -> Result<u64, String> {
    let number = std::str::from_utf8(digits).ok().filter(|_| is_digits(digits)).and_then(|d| d.parse().ok());
    number
        .filter(|n| (1..=MAX_SECONDS).contains(n))
        .ok_or_else(|| format!("the seconds behind ttl have to be a whole number from 1 to {MAX_SECONDS}"))
}

/// How many keys to show. No store has more than a number can hold, so a bigger one means all.
fn check_limit(digits: &[u8]) -> Result<usize, Stop> {
    if !is_digits(digits) || digits.iter().all(|b| *b == b'0') {
        return Err(Stop::Wrong("behind limit there has to be a whole number from 1 on".into()));
    }
    Ok(std::str::from_utf8(digits).ok().and_then(|d| d.parse().ok()).unwrap_or(usize::MAX))
}

/// The place of a node, and the list of all addresses.
fn check_nodes<'a>(id: &[u8], list: &'a [u8]) -> Result<(usize, &'a str), String> {
    let list = std::str::from_utf8(list).map_err(|_| "the addresses aren't text")?;
    let nodes: Vec<&str> = list.split(',').collect();
    for (i, node) in nodes.iter().enumerate() {
        let (host, port) = node.rsplit_once(':').unwrap_or_default();
        let port_is_right = is_digits(port.as_bytes()) && port.parse::<u16>().is_ok_and(|p| p > 0);
        if host.is_empty() || host.len() > 255 || host.contains(|c: char| c.is_whitespace()) || !port_is_right {
            return Err(format!("the address `{node}` isn't host:port"));
        }
        if nodes[..i].contains(node) {
            return Err(format!("the address {node} is there twice"));
        }
    }
    if nodes.len() > MAX_NODES {
        return Err(format!("there are {} addresses, but at most {MAX_NODES} nodes are possible", nodes.len()));
    }
    let id = std::str::from_utf8(id).ok().filter(|id| is_digits(id.as_bytes())).and_then(|id| id.parse().ok());
    let id = id.filter(|id| *id < nodes.len());
    Ok((id.ok_or_else(|| format!("the ID has to be a number from 0 to {}", nodes.len() - 1))?, list))
}

fn is_digits(text: &[u8]) -> bool {
    !text.is_empty() && text.iter().all(u8::is_ascii_digit)
}

fn check(change: Change) -> Result<Change, String> {
    let (Change::Put(key, _) | Change::PutFor(key, ..) | Change::Del(key)) = change;
    check_key(key)?;
    if let Change::Put(_, value) | Change::PutFor(_, value, _) = change {
        check_value(value)?;
    }
    Ok(change)
}

fn checked(change: Change) -> Result<Change, Stop> {
    check(change).map_err(Stop::Wrong)
}

fn write(dir: &Path, change: Change) -> Result<(), Stop> {
    let n = Writer::open(dir)?.change([change])?;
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

fn scan(dir: &Path, part: Part) -> Result<(), Stop> {
    let mut out = BufWriter::with_capacity(1 << 16, io::stdout().lock());
    let line = |key: &[u8], value: &[u8]| {
        [key, b"\t", value, b"\n"].iter().try_for_each(|part| out.write_all(part)).map_err(output)
    };
    if store::is_node(dir)? {
        Stopped::open(dir)?.each(part, line)?;
    } else {
        store::scan(dir)?.each(part, line)?;
    }
    out.flush().map_err(output)
}

fn count(dir: &Path, prefix: &[u8]) -> Result<(), Stop> {
    let starts = |key: &&[u8]| key.starts_with(prefix);
    let n = if store::is_node(dir)? {
        Stopped::open(dir)?.keys().filter(starts).count()
    } else {
        store::scan(dir)?.keys().filter(starts).count()
    };
    let mut out = io::stdout();
    writeln!(out, "{n}").and_then(|()| out.flush()).map_err(output)
}

enum Line<'a> {
    Change(Change<'a>),
    Compact,
}

/// Takes `V ttl SECONDS` apart. None if this is all value.
fn split_ttl(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let space = text.iter().rposition(|b| *b == b' ')?;
    let value = text[..space].strip_suffix(b" ttl")?;
    is_digits(&text[space + 1..]).then_some((value, &text[space + 1..]))
}

fn parse(line: &[u8]) -> Result<Line<'_>, String> {
    if line.len() > MAX_LINE {
        return Err("it is too long".into());
    }
    if line == b"compact" {
        return Ok(Line::Compact);
    }
    let change = if let Some(rest) = line.strip_prefix(b"put ") {
        let space = rest.iter().position(|b| *b == b' ').ok_or("there is no space behind the key")?;
        let (key, value) = (&rest[..space], &rest[space + 1..]);
        match split_ttl(value) {
            Some((value, seconds)) => Change::PutFor(key, value, check_seconds(seconds)?),
            None => Change::Put(key, value),
        }
    } else if let Some(key) = line.strip_prefix(b"del ") {
        if key.contains(&b' ') {
            return Err("there is a space in the key".into());
        }
        Change::Del(key)
    } else {
        return Err("it isn't `put K V`, `put K V ttl SECONDS`, `del K` or `compact`".into());
    };
    check(change).map(Line::Change)
}

/// Waits for more input, adds it to `buf` and says how much it was. 0 is the end.
fn read_more(input: &mut impl Read, buf: &mut Vec<u8>) -> Result<usize, Stop> {
    let old = buf.len();
    buf.resize(old + (1 << 20), 0);
    let n = loop {
        match input.read(&mut buf[old..]) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => break other.map_err(|e| Stop::Trouble(format!("can't read the input: {e}")))?,
        }
    };
    buf.truncate(old + n);
    Ok(n)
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
        if read_more(&mut input, &mut buf)? == 0 {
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
    let n = writer.change(changes.iter().copied())?;
    say_ok(n + 1 - changes.len() as u64..=n)?;
    changes.clear();
    Ok(())
}

/// Checks each line as it comes, and carries all of them out when the input has ended.
/// The store isn't touched before that.
fn batch(dir: &Path) -> Result<(), Stop> {
    let wrong = |what: String| Stop::Wrong(format!("{what}. Nothing of the batch was carried out"));
    let mut input = io::stdin().lock();
    let mut buf = Vec::new();
    let (mut checked, mut lines_checked) = (0, 0);
    loop {
        let old = buf.len();
        let ended = read_more(&mut input, &mut buf)? == 0;
        let line_break = buf[old..].iter().rposition(|b| *b == b'\n');
        let end = if ended { buf.len() } else { line_break.map_or(checked, |i| old + i + 1) };
        for line in lines(&buf[checked..end]) {
            lines_checked += 1;
            parse_change(line).map_err(|e| wrong(format!("line {lines_checked}: {e}")))?;
        }
        checked = end;
        if buf.len() - checked > MAX_LINE {
            return Err(wrong(format!("line {}: it is too long", lines_checked + 1)));
        }
        if buf.len() > MAX_BATCH {
            return Err(wrong(format!("the batch has more than {MAX_BATCH} bytes")));
        }
        if ended {
            break;
        }
    }
    let changes = lines(&buf).map(|line| parse_change(line).expect("each line was checked"));
    let n = Writer::open(dir)?.batch(changes)?;
    say_ok(n..=n)
}

/// The last line may have a line break or not.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> + Clone {
    let text = (!text.is_empty()).then(|| text.strip_suffix(b"\n").unwrap_or(text));
    text.into_iter().flat_map(|t| t.split(|b| *b == b'\n'))
}

fn parse_change(line: &[u8]) -> Result<Change<'_>, String> {
    match parse(line)? {
        Line::Change(change) => Ok(change),
        Line::Compact => Err("`compact` can't be part of a batch".into()),
    }
}
