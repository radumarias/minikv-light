//! Runs the real program.

use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::TempDir;

const DATA: &str = "minikv.data";

fn minikv(dir: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_minikv"));
    c.arg(dir);
    c
}

fn run<A: AsRef<OsStr>>(dir: &Path, args: &[A]) -> Output {
    minikv(dir).args(args).output().unwrap()
}

/// Checks the output and the exit code, and that nothing is said on stderr if all is well.
#[track_caller]
fn says(out: &Output, code: i32, stdout: impl AsRef<[u8]>) {
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(code), "{err}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(stdout.as_ref()));
    assert_eq!(err.is_empty(), code < 2, "{err}");
}

fn load(dir: &Path, input: &[u8]) -> Output {
    feed(spawn(dir, "load"), input)
}

fn batch(dir: &Path, input: &[u8]) -> Output {
    feed(spawn(dir, "batch"), input)
}

fn feed(mut child: Child, input: &[u8]) -> Output {
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|s| {
        s.spawn(move || drop(stdin.write_all(input)));
        child.wait_with_output().unwrap()
    })
}

fn spawn(dir: &Path, command: &str) -> Child {
    minikv(dir).arg(command).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
}

fn oks(numbers: std::ops::RangeInclusive<u64>) -> String {
    numbers.map(|n| format!("ok {n}\n")).collect()
}

fn store() -> (TempDir, std::path::PathBuf) {
    let top = tempfile::tempdir().unwrap();
    let dir = top.path().join("shop");
    (top, dir)
}

#[test]
fn the_commands() {
    let (_top, dir) = store();
    says(&run(&dir, &["put", "milk", "2"]), 0, "ok 1\n");
    says(&run(&dir, &["get", "milk"]), 0, "2\n");
    says(&run(&dir, &["put", "milk", "3"]), 0, "ok 2\n");
    says(&run(&dir, &["get", "milk"]), 0, "3\n");
    says(&run(&dir, &["del", "nothing"]), 0, "ok 3\n");
    says(&run(&dir, &["put", "bread", ""]), 0, "ok 4\n");
    says(&run(&dir, &["get", "bread"]), 0, "\n");
    says(&run(&dir, &["scan"]), 0, "bread\t\nmilk\t3\n");
    says(&run(&dir, &["compact"]), 0, "ok 4\n");
    says(&run(&dir, &["scan"]), 0, "bread\t\nmilk\t3\n");
    says(&run(&dir, &["del", "milk"]), 0, "ok 5\n");
    says(&run(&dir, &["get", "milk"]), 1, "");
    says(&run(&dir, &["get", "nothing"]), 1, "");
}

#[test]
fn typed_wrong() {
    let (_top, dir) = store();
    let (long_key, key) = ("k".repeat(1025), "k".repeat(1024));
    let wrong: [&[&str]; 50] = [
        &[],
        &["put"],
        &["put", "a"],
        &["put", "a", "b", "c"],
        &["put", "", "b"],
        &["put", &long_key, "b"],
        &["put", "a", "ttl", "5"],
        &["put", "a", "b", "ttl"],
        &["put", "a", "b", "TTL", "5"],
        &["put", "a", "b", "ttl", ""],
        &["put", "a", "b", "ttl", "0"],
        &["put", "a", "b", "ttl", "+5"],
        &["put", "a", "b", "ttl", "-5"],
        &["put", "a", "b", "ttl", "1.5"],
        &["put", "a", "b", "ttl", "5 "],
        &["put", "a", "b", "ttl", "1000000001"],
        &["put", "a", "b", "ttl", "18446744073709551617"],
        &["put", "a", "b", "ttl", "5", "5"],
        &["swap"],
        &["swap", "a"],
        &["swap", "a", "b"],
        &["swap", "", "b", "c"],
        &["swap", &long_key, "b", "c"],
        &["swap", "a", "b", "c", "d"],
        &["swap", "a", "b", "c", "ttl", "5"],
        &["del"],
        &["del", ""],
        &["del", "a", "b"],
        &["get"],
        &["get", &long_key],
        &["scan", "a"],
        &["scan", "limit"],
        &["scan", "after"],
        &["scan", "limit", "0"],
        &["scan", "limit", "00"],
        &["scan", "limit", ""],
        &["scan", "limit", "-1"],
        &["scan", "limit", "+1"],
        &["scan", "limit", "1.5"],
        &["scan", "after", "a", "limit"],
        &["scan", "after", "a", "limit", "x"],
        &["scan", "limit", "2", "after", "a"],
        &["compact", "a"],
        &["batch", "a"],
        &["repair", "a"],
        &["count", "a", "b"],
        &["backup"],
        &["backup", ""],
        &["backup", "a", "b"],
        &["nonsense"],
    ];
    for args in wrong {
        says(&run(&dir, args), 2, "");
    }
    says(&Command::new(env!("CARGO_BIN_EXE_minikv")).output().unwrap(), 2, "");
    assert!(!dir.exists());
    says(&run(&dir, &["put", &key, "b"]), 0, "ok 1\n");
}

#[test]
fn no_store_yet() {
    let (_top, dir) = store();
    says(&run(&dir, &["get", "a"]), 1, "");
    says(&run(&dir, &["scan"]), 0, "");
    says(&run(&dir, &["swap", "a", "", "1"]), 1, "no\n");
    says(&run(&dir, &["repair"]), 3, "");
    says(&run(&dir, &["count"]), 0, "0\n");
    says(&run(&dir, &["scan", "after", "a", "limit", "1"]), 0, "");
    assert!(!dir.exists());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("notes.txt"), "mine").unwrap();
    says(&run(&dir, &["get", "a"]), 1, "");
    says(&run(&dir, &["scan"]), 0, "");
    says(&run(&dir, &["swap", "a", "", "1"]), 1, "no\n");
    says(&run(&dir, &["repair"]), 3, "");
    says(&run(&dir, &["count", "a"]), 0, "0\n");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

    says(&run(&dir, &["put", "a", "1"]), 0, "ok 1\n");
    says(&run(&dir, &["compact"]), 0, "ok 1\n");
    assert_eq!(fs::read(dir.join("notes.txt")).unwrap(), b"mine");

    let (_top, dir) = store();
    says(&run(&dir.join("deep/er"), &["compact"]), 0, "ok 0\n");
    says(&load(&dir.join("other"), b""), 0, "");
    says(&run(&dir.join("other"), &["del", "a"]), 0, "ok 1\n");
}

#[test]
fn the_folder_is_a_file() {
    let (_top, path) = store();
    fs::write(&path, "mine").unwrap();
    let swap = &["swap", "a", "1", "2"];
    for args in [
        &["put", "a", "1"][..],
        swap,
        &["get", "a"],
        &["scan"],
        &["count"],
        &["compact"],
        &["load"],
        &["batch"],
        &["repair"],
    ] {
        says(&run(&path, args), 3, "");
    }
    assert_eq!(fs::read(&path).unwrap(), b"mine");
}

#[test]
fn a_damaged_file_stops_every_command() {
    let (_top, dir) = store();
    run(&dir, &["put", "a", "1"]);
    run(&dir, &["put", "b", "2"]);
    let good = fs::read(dir.join(DATA)).unwrap();
    let mut changed = good.clone();
    let i = changed.iter().rposition(|b| *b == b'b').unwrap();
    changed[i] = b'c';
    for bad in [&changed[..], &good[..good.len() - 1], &[], b"something else"] {
        fs::write(dir.join(DATA), bad).unwrap();
        let swaps = [&["swap", "a", "1", "2"][..], &["swap", "a", "x", "2"]];
        for args in [
            &["put", "a", "1"][..],
            &["del", "a"],
            &["get", "a"],
            &["scan"],
            &["scan", "limit", "1"],
            &["count", "x"],
            &["compact"],
        ]
        .iter()
        .chain(&swaps)
        {
            let out = run(&dir, args);
            says(&out, 3, "");
            assert!(String::from_utf8_lossy(&out.stderr).contains("minikv.data is damaged"));
        }
        says(&load(&dir, b"put a 1\n"), 3, "");
        says(&batch(&dir, b"put a 1\n"), 3, "");
        says(&batch(&dir, b""), 3, "");
        assert_eq!(fs::read(dir.join(DATA)).unwrap(), bad);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    }
}

#[test]
fn load_lines() {
    let (_top, dir) = store();
    says(
        &load(&dir, b"put a  1 2 \ndel b\nput c \ncompact\nput d \xff\t\r\ndel a"),
        0,
        "ok 1\nok 2\nok 3\nok 3\nok 4\nok 5\n",
    );
    let out = run(&dir, &["scan"]);
    assert_eq!(out.stdout, b"c\t\nd\t\xff\t\r\n");
    says(&load(&dir, b"put a  1 2 "), 0, "ok 6\n");
    says(&run(&dir, &["get", "a"]), 0, " 1 2 \n");
}

#[test]
fn load_stops_at_a_wrong_line() {
    let long = |k: usize, v: usize| [b"put ", &vec![b'k'; k][..], b" ", &vec![b'v'; v][..]].concat();
    let long_ttl = |zeros: usize| [&long(1024, 1_000_000)[..], b" ttl ", &vec![b'0'; zeros], b"1000000000"].concat();
    let wrong: [&[u8]; 20] = [
        b"",
        b"put",
        b"put a",
        b"put  a",
        b"del",
        b"del ",
        b"del a b",
        b"del a ",
        b"compact ",
        b" put a b",
        b"get a",
        b"PUT a b",
        b"put a b ttl 0",
        b"put a b ttl 1000000001",
        b"put a b ttl 99999999999999999999999999",
        &[&long(1, 1_000_001)[..], b" ttl 5"].concat(),
        &long_ttl(1),
        &long(1025, 1),
        &long(1, 1_000_001),
        &long(1, 5_000_000),
    ];
    for line in wrong {
        let (_top, dir) = store();
        let out = load(&dir, &[b"put x 1\nput y 2\n", line, b"\nput z 3\n"].concat());
        says(&out, 2, "ok 1\nok 2\n");
        assert!(String::from_utf8_lossy(&out.stderr).contains("line 3"));
        says(&run(&dir, &["scan"]), 0, "x\t1\ny\t2\n");
    }
    let (_top, dir) = store();
    says(&load(&dir, &long(1024, 1_000_000)), 0, "ok 1\n");
    assert_eq!(run(&dir, &["get", &"k".repeat(1024)]).stdout.len(), 1_000_001);
    says(&load(&dir, &long_ttl(0)), 0, "ok 2\n");
    assert_eq!(run(&dir, &["get", &"k".repeat(1024)]).stdout.len(), 1_000_001);
}

#[test]
fn load_lines_with_a_time() {
    let (_top, dir) = store();
    // Only the first four have one.
    let lines = "put a 1  2 ttl 1000\nput b  ttl 007\nput c x ttl 5 ttl 1000\nput d ttl ttl 1000000000\n\
        put e ttl 1\nput f x ttl 1 \nput g x ttl  1\nput h x ttl +1\nput i x ttl 1s\nput j x\tttl 1\nput k xttl 1";
    says(&load(&dir, lines.as_bytes()), 0, oks(1..=11));
    let scan = "a\t1  2\nb\t\nc\tx ttl 5\nd\tttl\n\
        e\tttl 1\nf\tx ttl 1 \ng\tx ttl  1\nh\tx ttl +1\ni\tx ttl 1s\nj\tx\tttl 1\nk\txttl 1\n";
    says(&run(&dir, &["scan"]), 0, scan);
}

#[test]
fn keys_end_by_themselves() {
    let (_top, dir) = store();
    says(&run(&dir, &["put", "session", "old"]), 0, "ok 1\n");
    says(&run(&dir, &["put", "session", "anna", "ttl", "3"]), 0, "ok 2\n");
    says(&load(&dir, b"put a 1 ttl 3\nput b 2 ttl 1000\nput c 3 ttl 1\nput c 4"), 0, oks(3..=6));
    says(&run(&dir, &["get", "session"]), 0, "anna\n");
    says(&run(&dir, &["compact"]), 0, "ok 6\n");
    says(&run(&dir, &["scan"]), 0, "a\t1\nb\t2\nc\t4\nsession\tanna\n");
    std::thread::sleep(Duration::from_millis(3100));
    says(&run(&dir, &["get", "session"]), 1, "");
    says(&run(&dir, &["scan"]), 0, "b\t2\nc\t4\n");
    says(&run(&dir, &["compact"]), 0, "ok 6\n");
    let bytes = fs::read(dir.join(DATA)).unwrap();
    assert!(!bytes.windows(4).any(|w| w == b"anna"));
    says(&run(&dir, &["del", "session"]), 0, "ok 7\n");
}

/// `first-version.data` was written by the program as it was before keys could end.
#[test]
fn an_old_store_keeps_working() {
    let (_top, dir) = store();
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(DATA), include_bytes!("data/first-version.data")).unwrap();
    let old = "bread\t3\neggs\t12\nlogin\tanna ttl 5\nmilk\t2\nold\ttext ttl 5x\n";
    says(&run(&dir, &["scan"]), 0, old);
    says(&run(&dir, &["get", "login"]), 0, "anna ttl 5\n");
    says(&run(&dir, &["put", "zoo", "1", "ttl", "1000"]), 0, "ok 9\n");
    says(&run(&dir, &["scan"]), 0, format!("{old}zoo\t1\n"));
    says(&run(&dir, &["compact"]), 0, "ok 9\n");
    says(&run(&dir, &["scan"]), 0, format!("{old}zoo\t1\n"));
}

#[test]
fn load_says_ok_before_it_waits_and_lets_others_in() {
    let (_top, dir) = store();
    let mut child = spawn(&dir, "load");
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut answer = |input: &str| {
        stdin.write_all(input.as_bytes()).unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        line
    };
    assert_eq!(answer("put a 1\n"), "ok 1\n");
    says(&run(&dir, &["get", "a"]), 0, "1\n");
    says(&run(&dir, &["put", "b", "2"]), 0, "ok 2\n");
    assert_eq!(answer("put c 3\nput d"), "ok 3\n"); // and the start of the next line
    says(&run(&dir, &["compact"]), 0, "ok 3\n");
    says(&run(&dir, &["del", "a"]), 0, "ok 4\n");
    assert_eq!(answer(" 4\n"), "ok 5\n");
    assert_eq!(answer("compact\n"), "ok 5\n");
    says(&run(&dir, &["scan"]), 0, "b\t2\nc\t3\nd\t4\n");
    assert_eq!(answer("del b\n"), "ok 6\n");
    drop(stdin);
    assert!(child.wait().unwrap().success());
}

#[test]
fn any_bytes() {
    let (_top, dir) = store();
    let bytes: Vec<u8> = (1..=255).collect();
    let arg = OsStr::from_bytes(&bytes);
    says(&run(&dir, &[OsStr::new("put"), arg, arg]), 0, "ok 1\n");
    assert_eq!(run(&dir, &[OsStr::new("get"), arg]).stdout, [&bytes[..], b"\n"].concat());
    assert_eq!(run(&dir, &["scan"]).stdout, [&bytes[..], b"\t", &bytes, b"\n"].concat());
    // Sorted by bytes, not by letters.
    run(&dir, &[OsStr::new("del"), arg]);
    says(&load(&dir, "put é 1\nput z 2\nput Z 3\nput zz 4\n".as_bytes()), 0, oks(3..=6));
    says(&run(&dir, &["scan"]), 0, "Z\t3\nz\t2\nzz\t4\né\t1\n");
}

#[test]
fn many_keys() {
    let (_top, dir) = store();
    let n = 100_000;
    let input: String = (1..=n).map(|i| format!("put key{i:06} value {i}\n")).collect();
    let start = Instant::now();
    says(&load(&dir, input.as_bytes()), 0, oks(1..=n));
    let dels: String = (1..=n).filter(|i| i % 100 != 0).map(|i| format!("del key{i:06}\n")).collect();
    let big = fs::metadata(dir.join(DATA)).unwrap().len();
    assert!(load(&dir, dels.as_bytes()).status.success());
    says(&run(&dir, &["compact"]), 0, format!("ok {}\n", n + n / 100 * 99));
    assert!(fs::metadata(dir.join(DATA)).unwrap().len() < big / 50);
    let left: String = (1..=n / 100).map(|i| format!("key{:06}\tvalue {}\n", i * 100, i * 100)).collect();
    says(&run(&dir, &["scan"]), 0, left);
    assert!(start.elapsed() < Duration::from_secs(60), "{:?}", start.elapsed());
}

#[test]
fn many_at_the_same_time() {
    let (_top, dir) = store();
    std::thread::scope(|s| {
        for t in 0..8 {
            let dir = &dir;
            s.spawn(move || {
                for i in 0..10 {
                    assert!(run(dir, &["put", &format!("{t}-{i}"), "v"]).status.success());
                    if i % 4 == t % 4 {
                        assert!(run(dir, &["compact"]).status.success());
                    }
                    says(&run(dir, &["get", &format!("{t}-{i}")]), 0, "v\n");
                }
            });
        }
    });
    says(&run(&dir, &["del", "x"]), 0, "ok 81\n");
    assert_eq!(run(&dir, &["scan"]).stdout.iter().filter(|b| **b == b'\n').count(), 80);
}

#[test]
fn swap_sets_only_what_is_there() {
    let (_top, dir) = store();
    says(&run(&dir, &["put", "seat", "free"]), 0, "ok 1\n");
    says(&run(&dir, &["swap", "seat", "free", "anna"]), 0, "ok 2\n");
    for (key, old) in [("seat", "free"), ("seat", "ann"), ("seat", ""), ("seat", "anna "), ("sea", "anna"), ("x", "")] {
        says(&run(&dir, &["swap", key, old, "ben"]), 1, "no\n");
    }
    says(&run(&dir, &["get", "seat"]), 0, "anna\n");
    // A `no` has no number. The same value once more has one.
    says(&run(&dir, &["swap", "seat", "anna", "anna"]), 0, "ok 3\n");
    says(&run(&dir, &["swap", "seat", "anna", ""]), 0, "ok 4\n");
    says(&run(&dir, &["swap", "seat", "", " a\tb\n"]), 0, "ok 5\n");
    says(&run(&dir, &["swap", "seat", " a\tb\n", "ttl 1"]), 0, "ok 6\n");
    says(&run(&dir, &["del", "seat"]), 0, "ok 7\n");
    says(&run(&dir, &["swap", "seat", "ttl 1", "x"]), 1, "no\n");

    // The new value has no time, and one that has ended is gone.
    says(&load(&dir, b"put a 1 ttl 2\nput b 1 ttl 2\nput c 1 ttl 2\n"), 0, oks(8..=10));
    says(&run(&dir, &["swap", "a", "1", "2"]), 0, "ok 11\n");
    says(&run(&dir, &["swap", "b", "1", "1"]), 0, "ok 12\n");
    std::thread::sleep(Duration::from_millis(2100));
    says(&run(&dir, &["swap", "c", "1", "2"]), 1, "no\n");
    says(&run(&dir, &["scan"]), 0, "a\t2\nb\t1\n");

    // Not in `load` and `batch`.
    says(&load(&dir, b"swap a 2 3\n"), 2, "");
    says(&batch(&dir, b"put x 1\nswap a 2 3\n"), 2, "");
    says(&run(&dir, &["scan"]), 0, "a\t2\nb\t1\n");
}

/// Each time all want the same, and one gets it.
#[test]
fn only_one_swap_wins() {
    let (_top, dir) = store();
    for round in 1..=10 {
        says(&run(&dir, &["put", "seat", "free"]), 0, format!("ok {}\n", 2 * round - 1));
        let children: Vec<_> = (0..10)
            .map(|i| {
                let mut c = minikv(&dir);
                c.args(["swap", "seat", "free", &format!("client {i}")]);
                c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
            })
            .collect();
        let mut winners = Vec::new();
        for (i, child) in children.into_iter().enumerate() {
            let out = child.wait_with_output().unwrap();
            if out.status.success() {
                says(&out, 0, format!("ok {}\n", 2 * round));
                winners.push(i);
            } else {
                says(&out, 1, "no\n");
            }
        }
        assert_eq!(winners.len(), 1);
        says(&run(&dir, &["get", "seat"]), 0, format!("client {}\n", winners[0]));
    }
}

/// `minikv shop scan | minikv shop load`: neither may wait for the other for ever.
#[test]
fn scan_into_load() {
    let (_top, dir) = store();
    let input: String = (0..20_000).map(|i| format!("put k{i:05} {}\n", "v".repeat(50))).collect();
    assert!(load(&dir, input.as_bytes()).status.success());
    let mut scan = minikv(&dir).arg("scan").stdout(Stdio::piped()).spawn().unwrap();
    let mut out = BufReader::new(scan.stdout.take().unwrap());
    let mut count = 0;
    let mut line = String::new();
    while out.read_line(&mut line).unwrap() > 0 {
        if count % 4000 == 0 {
            assert!(run(&dir, &["del", line.split('\t').next().unwrap()]).status.success());
            assert!(run(&dir, &["compact"]).status.success());
        }
        count += 1;
        line.clear();
    }
    assert!(scan.wait().unwrap().success());
    assert_eq!(count, 20_000);
}

#[test]
fn killed_while_it_loads() {
    let (_top, dir) = store();
    let mut done = 0;
    for round in 0..40u64 {
        let mut child = spawn(&dir, "load");
        let mut stdin = child.stdin.take().unwrap();
        let writer = std::thread::spawn(move || {
            for i in done + 1.. {
                // A `compact` now and then, and values of many sizes.
                let extra = if i % 50 == 0 { "compact\n" } else { "" };
                let line = format!("put k{} {i} {}\n{extra}", i % 100, "v".repeat((i * 37 % 3000) as usize));
                if stdin.write_all(line.as_bytes()).is_err() {
                    return;
                }
            }
        });
        std::thread::sleep(Duration::from_millis(3 + round * 7 % 50));
        child.kill().unwrap();
        let mut out = String::new();
        child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        child.wait().unwrap();
        writer.join().unwrap();
        let confirmed =
            out.split_inclusive('\n').rfind(|l| l.ends_with('\n')).map_or(done, |l| l[3..].trim().parse().unwrap());

        // Everything up to some line is there, and it isn't before the last `ok`.
        let out = run(&dir, &["scan"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let scan = String::from_utf8(out.stdout).unwrap();
        let mut found: Vec<u64> = scan.lines().map(|l| l.split(['\t', ' ']).nth(1).unwrap().parse().unwrap()).collect();
        found.sort();
        let last = found.last().copied().unwrap_or(0);
        assert!(last >= confirmed, "{last} is there, but {confirmed} was confirmed");
        assert_eq!(found, (last.saturating_sub(99).max(1)..=last).collect::<Vec<_>>());
        done = last;
    }
    assert!(done > 500, "{done}");
    says(&run(&dir, &["put", "end", ""]), 0, format!("ok {}\n", done + 1));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn output_that_fails() {
    let (_top, dir) = store();
    let full = || fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let code = |args: &[&str]| minikv(&dir).args(args).stdout(full()).output().unwrap().status.code();
    assert_eq!(code(&["put", "a", "1"]), Some(3));
    assert_eq!(code(&["get", "a"]), Some(3));
    assert_eq!(code(&["scan"]), Some(3));
    assert_eq!(code(&["count"]), Some(3));
    assert_eq!(code(&["swap", "a", "2", "3"]), Some(3));
    // Nobody may take a `no` for an `ok`, also if the output is closed.
    let mut child =
        minikv(&dir).args(["swap", "a", "2", "3"]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    drop(child.stdout.take());
    assert_ne!(child.wait().unwrap().code(), Some(0));
    says(&run(&dir, &["get", "a"]), 0, "1\n");
    // `scan | head`: whoever has seen enough may go.
    let mut child = minikv(&dir).arg("scan").stdout(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn compact_keeps_who_may_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let (_top, dir) = store();
    run(&dir, &["put", "secret", "1"]);
    fs::set_permissions(dir.join(DATA), fs::Permissions::from_mode(0o600)).unwrap();
    says(&run(&dir, &["compact"]), 0, "ok 1\n");
    assert_eq!(fs::metadata(dir.join(DATA)).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_batch() {
    let (_top, dir) = store();
    says(&batch(&dir, b"put old:7 anna\nput x 1"), 0, "ok 2\n");
    says(&batch(&dir, b"del old:7\nput new:7 anna\n"), 0, "ok 4\n");
    says(&run(&dir, &["scan"]), 0, "new:7\tanna\nx\t1\n");
    // In their order, with and without a time.
    says(
        &batch(&dir, b"put a 1\nput a 2\ndel x\nput x  3 \nput b 1\ndel b\nput c 5 ttl 1000\nput d 5 ttl 5s"),
        0,
        "ok 12\n",
    );
    says(&run(&dir, &["scan"]), 0, "a\t2\nc\t5\nd\t5 ttl 5s\nnew:7\tanna\nx\t 3 \n");
    says(&run(&dir, &["del", "a"]), 0, "ok 13\n");
}

#[test]
fn an_empty_batch() {
    let (_top, dir) = store();
    says(&batch(&dir, b""), 0, "ok 0\n");
    run(&dir, &["put", "a", "1"]);
    let before = fs::read(dir.join(DATA)).unwrap();
    says(&batch(&dir, b""), 0, "ok 1\n");
    assert_eq!(fs::read(dir.join(DATA)).unwrap(), before);
}

#[test]
fn a_wrong_line_stops_the_whole_batch() {
    let long = [&b"put a "[..], &vec![b'v'; 1_000_001]].concat();
    let longer = [&b"put a "[..], &vec![b'v'; 5_000_000]].concat();
    let wrong: [&[u8]; 10] =
        [b"", b"compact", b"put a", b"del ", b"del a b", b"get a", b"put a b ttl 0", b"put  a", &long, &longer];
    for line in wrong {
        let (_top, dir) = store();
        for (input, number) in [
            ([b"put x 1\nput y 2\n", line, b"\nput z 3\n"].concat(), 3),
            ([b"put x 1\n", line, b"\n"].concat(), 2),
            ([line, b"\ncompact\n"].concat(), 1),
        ] {
            let out = batch(&dir, &input);
            says(&out, 2, "");
            assert!(String::from_utf8_lossy(&out.stderr).contains(&format!("line {number}:")));
            assert!(!dir.exists());
        }
        run(&dir, &["put", "a", "1"]);
        let before = fs::read(dir.join(DATA)).unwrap();
        says(&batch(&dir, &[b"del a\n", line, b"\n"].concat()), 2, "");
        assert_eq!(fs::read(dir.join(DATA)).unwrap(), before);
    }
}

#[test]
fn a_big_batch() {
    let (_top, dir) = store();
    let lines: String = (0..500_000).map(|i| format!("put k{i:06} {i}\n")).collect();
    says(&batch(&dir, lines.as_bytes()), 0, "ok 500000\n");
    let long = [b"put ", &[b'k'; 1024][..], b" ", &vec![b'v'; 1_000_000], b" ttl 1000000000"].concat();
    says(&batch(&dir, &[&long[..], b"\ndel k000000\n", &long].concat()), 0, "ok 500003\n");
    let out = run(&dir, &["scan"]);
    assert_eq!(out.stdout.iter().filter(|b| **b == b'\n').count(), 500_000);

    // 100,000,000 bytes are allowed, and not one more.
    let (_top, dir) = store();
    let mut lines = [&b"put k "[..], &vec![b'v'; 999_993], b"\n"].concat().repeat(100);
    lines.push(b'\n');
    let out = batch(&dir, &lines);
    says(&out, 2, "");
    assert!(!dir.exists());
    lines.pop();
    says(&batch(&dir, &lines), 0, "ok 100\n");
}

#[test]
fn others_can_work_until_the_batch_is_there() {
    let (_top, dir) = store();
    let mut child = spawn(&dir, "batch");
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"put a batch\nput b batch\n").unwrap();
    says(&run(&dir, &["put", "a", "1"]), 0, "ok 1\n");
    says(&run(&dir, &["scan"]), 0, "a\t1\n");
    says(&run(&dir, &["compact"]), 0, "ok 1\n");
    drop(stdin);
    says(&child.wait_with_output().unwrap(), 0, "ok 3\n");
    says(&run(&dir, &["scan"]), 0, "a\tbatch\nb\tbatch\n");

    // A wrong line is told at once, not only when the input has ended.
    let mut child = spawn(&dir, "batch");
    child.stdin.as_mut().unwrap().write_all(b"put a 1\nnonsense\n").unwrap();
    let stdin = child.stdin.take();
    says(&child.wait_with_output().unwrap(), 2, "");
    drop(stdin);
}

/// Each batch moves all keys from one list to the other. Some are killed. Whoever
/// looks meanwhile finds one list, whole.
#[test]
fn nobody_finds_half_a_batch() {
    let (_top, dir) = store();
    let list = |name: char, round: usize| -> String {
        (0..1000).map(|i| format!("{name}{i:03}\t{round} {}\n", "v".repeat(900))).collect()
    };
    let input = |round: usize| -> String {
        let (from, to) = if round.is_multiple_of(2) { ('b', 'a') } else { ('a', 'b') };
        let lines = list(to, round).lines().map(|l| format!("put {}\n", l.replacen('\t', " ", 1))).collect::<String>();
        (0..1000).map(|i| format!("del {from}{i:03}\n")).collect::<String>() + &lines
    };
    let mut round = 0;
    says(&batch(&dir, input(round).as_bytes()), 0, "ok 2000\n");
    let (mut there, mut not_there) = (0, 0);
    for i in 0..60u64 {
        let next = round + 1;
        let mut child = spawn(&dir, "batch");
        child.stdin.take().unwrap().write_all(input(next).as_bytes()).unwrap();
        if i % 3 > 0 {
            std::thread::sleep(Duration::from_micros(i * 211 % 12_000));
            child.kill().unwrap();
        }
        let is_list = |round: usize| list(if round.is_multiple_of(2) { 'a' } else { 'b' }, round);
        let scan = run(&dir, &["scan"]);
        assert!(scan.status.success());
        assert!(scan.stdout == is_list(round).as_bytes() || scan.stdout == is_list(next).as_bytes());
        let out = child.wait_with_output().unwrap();
        let scan = run(&dir, &["scan"]);
        if scan.stdout == is_list(next).as_bytes() {
            round = next;
            there += 1;
        } else {
            assert!(scan.stdout == is_list(round).as_bytes());
            assert!(out.stdout.is_empty() && !out.status.success());
            not_there += 1;
        }
        says(&run(&dir, &["del", "x"]), 0, format!("ok {}\n", 2000 * (round as u64 + 1) + i + 1));
        if i % 4 == 0 {
            assert!(run(&dir, &["compact"]).status.success());
        }
    }
    assert!(there >= 20 && not_there > 0, "{there} {not_there}");
}

/// How big the folder gets while `work` is done.
fn biggest(dir: &Path, work: impl FnOnce()) -> u64 {
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let watch = s.spawn(|| {
            let mut most = 0;
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                let files = fs::read_dir(dir).into_iter().flatten().flatten();
                most = files.filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum::<u64>().max(most);
                std::thread::sleep(Duration::from_micros(200));
            }
            most
        });
        work();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        watch.join().unwrap()
    })
}

fn size(dir: &Path) -> u64 {
    fs::metadata(dir.join(DATA)).unwrap().len()
}

/// The same 1 MB again and again, in all four ways.
#[test]
fn the_folder_stays_small() {
    let lines = |round: usize| -> String {
        (0..1000).map(|i| format!("put k{i:03} {round:04}{}\n", "v".repeat(990))).collect()
    };
    let (_top, dir) = store();
    let most = biggest(&dir, || {
        let all: String = (0..40).map(lines).collect();
        says(&load(&dir, all.as_bytes()), 0, oks(1..=40_000));
        says(&batch(&dir, all.as_bytes()), 0, "ok 80000\n");
        for round in 40..60 {
            assert!(batch(&dir, lines(round).as_bytes()).status.success());
        }
    });
    assert!((1_000_000..6_000_000).contains(&most), "{most}");
    let scan = lines(59).replace("put ", "").replace(' ', "\t");
    assert_eq!(run(&dir, &["scan"]).stdout, scan.as_bytes());

    // Commands of their own, and at last all is taken away.
    let most = biggest(&dir, || {
        for i in 0..100u64 {
            says(&run(&dir, &["put", "k", &"v".repeat(100_000)]), 0, format!("ok {}\n", 100_001 + i));
        }
        let dels: String = (0..1000).map(|i| format!("del k{i:03}\n")).collect();
        assert!(load(&dir, dels.as_bytes()).status.success());
        says(&run(&dir, &["del", "k"]), 0, "ok 101101\n");
    });
    assert!(most < 6_000_000, "{most}");
    assert!(size(&dir) < 1_200_000, "{}", size(&dir));
    says(&run(&dir, &["scan"]), 0, "");
}

/// Everything ends in a store that is only read. Reading changes nothing, the next write does.
#[test]
fn ended_keys_take_no_room_after_the_next_write() {
    let (_top, dir) = store();
    let lines: String = (0..3000).map(|i| format!("put k{i} {} ttl 1\n", "v".repeat(1000))).collect();
    assert!(batch(&dir, lines.as_bytes()).status.success());
    std::thread::sleep(Duration::from_millis(1100));
    let before = fs::read(dir.join(DATA)).unwrap();
    says(&run(&dir, &["scan"]), 0, "");
    says(&run(&dir, &["get", "k1"]), 1, "");
    assert!(before.len() > 3_000_000 && fs::read(dir.join(DATA)).unwrap() == before);
    says(&run(&dir, &["put", "a", "1"]), 0, "ok 3001\n");
    assert!(size(&dir) < 9000);
}

/// Where the file can't be replaced without anybody noticing, it stays, and writes work.
#[test]
fn writes_that_cant_tidy() {
    let (_top, dir) = store();
    let value = "v".repeat(100_000);
    let write = || {
        for _ in 0..15 {
            let out = run(&dir, &["put", "a", &value]);
            assert_eq!((out.status.code(), out.stderr.len()), (Some(0), 0));
        }
    };
    run(&dir, &["put", "b", "1"]);
    fs::write(dir.join("minikv.data.unfinished"), "my own notes").unwrap();
    write();
    assert!(size(&dir) > 1_500_000);
    assert_eq!(fs::read(dir.join("minikv.data.unfinished")).unwrap(), b"my own notes");
    fs::remove_file(dir.join("minikv.data.unfinished")).unwrap();

    fs::rename(dir.join(DATA), dir.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("elsewhere", dir.join(DATA)).unwrap();
    write();
    assert!(size(&dir) > 3_000_000);
    assert!(fs::symlink_metadata(dir.join(DATA)).unwrap().is_symlink());

    // Now nothing is in the way.
    fs::rename(dir.join("elsewhere"), dir.join(DATA)).unwrap();
    write();
    assert!(size(&dir) < 1_500_000);
    says(&run(&dir, &["get", "a"]), 0, value + "\n");
    says(&run(&dir, &["get", "b"]), 0, "1\n");
}

/// How long tidying takes hangs on the number of keys. It may only be a few times as long as
/// reading the file once, as every command does.
#[test]
fn tidying_many_keys_is_quick() {
    use rand::{rngs::StdRng, seq::SliceRandom, SeedableRng};
    let (_top, dir) = store();
    run(&dir, &["compact"]);
    let mut keys: Vec<u32> = (0..200_000).collect();
    let mut rng = StdRng::seed_from_u64(1);
    fs::write(dir.join("minikv.data.unfinished"), "in the way of tidying").unwrap();
    for _ in 0..4 {
        keys.shuffle(&mut rng);
        let lines: String = keys.iter().map(|k| format!("put key{k:07} {}\n", "v".repeat(60))).collect();
        assert!(batch(&dir, lines.as_bytes()).status.success());
    }
    fs::remove_file(dir.join("minikv.data.unfinished")).unwrap();
    let big = fs::read(dir.join(DATA)).unwrap();
    let time = |args: &[&str]| {
        let start = Instant::now();
        assert!(run(&dir, args).status.success());
        start.elapsed()
    };
    // Here it is about 2 times. With a sorted map of all keys it was 5 to 8.
    let times = (0..5).map(|_| {
        fs::write(dir.join(DATA), &big).unwrap();
        let read = time(&["get", "key0000001"]);
        let tidy = time(&["put", "a", "1"]);
        assert!(size(&dir) < big.len() as u64 / 3);
        tidy.as_secs_f64() / read.as_secs_f64()
    });
    let best = times.fold(f64::MAX, f64::min);
    assert!(best < 4.5, "{best} times as long");
}

/// Changes one byte of the last place where this text is in the file.
fn damage(dir: &Path, text: &str) -> Vec<u8> {
    let mut bytes = fs::read(dir.join(DATA)).unwrap();
    let i = bytes.windows(text.len()).rposition(|w| w == text.as_bytes()).unwrap();
    bytes[i] ^= 1;
    fs::write(dir.join(DATA), &bytes).unwrap();
    bytes
}

/// It says `ok`, and on stderr what was lost.
#[track_caller]
fn repairs(dir: &Path, n: u64, lost: &str) {
    let out = run(dir, &["repair"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), String::from_utf8_lossy(&out.stdout)),
        (Some(0), format!("ok {n}\n").into()),
        "{err}"
    );
    assert!(err.starts_with(&format!("minikv: {lost}")) && err.lines().count() == 1, "{err}");
}

#[test]
fn repair_brings_back_what_was_before_the_damage() {
    use std::os::unix::fs::PermissionsExt;
    let (_top, dir) = store();
    for i in 1..=10 {
        says(&run(&dir, &["put", &format!("k{i}"), &format!("value{i}")]), 0, format!("ok {i}\n"));
    }
    fs::set_permissions(dir.join(DATA), fs::Permissions::from_mode(0o600)).unwrap();
    says(&run(&dir, &["repair"]), 0, "ok 10\n");
    let first = damage(&dir, "value7");
    says(&run(&dir, &["get", "k1"]), 3, "");
    repairs(&dir, 6, "the writes after 6 are lost. The last one was 10. The damaged file is ");
    let list: String = (1..=6).map(|i| format!("k{i}\tvalue{i}\n")).collect();
    says(&run(&dir, &["scan"]), 0, &list);
    says(&run(&dir, &["put", "k7", "again"]), 0, "ok 7\n");
    assert_eq!(fs::metadata(dir.join(DATA)).unwrap().permissions().mode() & 0o777, 0o600);

    // A batch is one thing, and what the first repair has put away stays.
    says(&batch(&dir, b"put a one\nput b two\ndel k1\n"), 0, "ok 10\n");
    let second = damage(&dir, "two");
    repairs(&dir, 7, "the writes after 7 are lost. The last one was 10.");
    says(&run(&dir, &["scan"]), 0, format!("{list}k7\tagain\n"));

    // What `compact` has left is one thing too, and without it nothing can be brought back.
    says(&run(&dir, &["compact"]), 0, "ok 7\n");
    says(&run(&dir, &["put", "last", "one"]), 0, "ok 8\n");
    damage(&dir, "lastone");
    repairs(&dir, 7, "the writes after 7 are lost. The last one was 8.");
    let bad = damage(&dir, "value3");
    let out = run(&dir, &["repair"]);
    says(&out, 3, "");
    assert!(String::from_utf8_lossy(&out.stderr).contains("no moment can be brought back for sure"));
    assert!(fs::read(dir.join(DATA)).unwrap() == bad);
    assert!(fs::read(dir.join("minikv.data.damaged-1")).unwrap() == first);
    assert!(fs::read(dir.join("minikv.data.damaged-2")).unwrap() == second);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
}

#[test]
fn repair_when_not_even_the_first_write_is_left() {
    let (_top, dir) = store();
    says(&load(&dir, &b"put a 1\n".repeat(1000)), 0, oks(1..=1000));
    for i in 0..10 {
        run(&dir, &["put", "a", &format!("{i}")]);
    }
    let mut bytes = fs::read(dir.join(DATA)).unwrap();
    bytes[8192..12288].fill(0);
    fs::write(dir.join(DATA), &bytes).unwrap();
    repairs(&dir, 0, "the writes after 0 are lost. The last one was 1010.");
    says(&run(&dir, &["scan"]), 0, "");
    says(&run(&dir, &["put", "a", "1"]), 0, "ok 1\n");
}

/// Each line of a `load` is a write of its own, also if many of them were made safe together.
#[test]
fn repair_keeps_the_lines_before_the_damage() {
    let (_top, dir) = store();
    let lines: String = (1..=10).map(|i| format!("put k{i} value{i}\n")).collect();
    says(&load(&dir, lines.as_bytes()), 0, oks(1..=10));
    damage(&dir, "value7");
    repairs(&dir, 6, "the writes after 6 are lost. The last one was 10.");
    let list: String = (1..=6).map(|i| format!("k{i}\tvalue{i}\n")).collect();
    says(&run(&dir, &["scan"]), 0, list);
    says(&run(&dir, &["put", "k7", ""]), 0, "ok 7\n");
}

/// A `load` that waits for its next line meanwhile goes on in the repaired store.
#[test]
fn repair_while_a_load_waits() {
    let (_top, dir) = store();
    let mut child = spawn(&dir, "load");
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut answer = |input: &str| {
        stdin.write_all(input.as_bytes()).unwrap();
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        line
    };
    assert_eq!(answer("put a first\n"), "ok 1\n");
    assert_eq!(answer("put b second\n"), "ok 2\n");
    damage(&dir, "second");
    repairs(&dir, 1, "the writes after 1 are lost.");
    assert_eq!(answer("put c third\n"), "ok 2\n");
    drop(stdin);
    assert!(child.wait().unwrap().success());
    says(&run(&dir, &["scan"]), 0, "a\tfirst\nc\tthird\n");
}

#[test]
fn a_backup() {
    let (top, dir) = store();
    for i in 1..=10 {
        says(&run(&dir, &["put", &format!("k{i}"), &format!("value{i}")]), 0, format!("ok {i}\n"));
    }
    let bytes = fs::read(dir.join(DATA)).unwrap();
    fs::write(dir.join("minikv.data.damaged-1"), "old").unwrap();
    let copy = top.path().join("monday");
    let arg = copy.to_str().unwrap();
    says(&run(&dir, &["backup", arg]), 0, "ok 10\n");
    says(&run(&copy, &["get", "k3"]), 0, "value3\n");
    assert_eq!(run(&copy, &["scan"]).stdout, run(&dir, &["scan"]).stdout);
    assert_eq!(fs::read_dir(&copy).unwrap().count(), 1);
    says(&run(&copy, &["swap", "k3", "value3", "x"]), 0, "ok 11\n");
    says(&run(&dir, &["get", "k3"]), 0, "value3\n");
    assert!(fs::read(dir.join(DATA)).unwrap() == bytes);

    // Never over something else, and nothing without a store.
    let before = fs::read(copy.join(DATA)).unwrap();
    for there in [arg, dir.to_str().unwrap(), dir.join(DATA).to_str().unwrap(), "/", ".", ".."] {
        says(&run(&dir, &["backup", there]), 3, "");
    }
    assert!(fs::read(copy.join(DATA)).unwrap() == before);
    let missing = top.path().join("not/mounted");
    says(&run(&dir, &["backup", missing.to_str().unwrap()]), 3, "");
    let new = top.path().join("new");
    says(&run(&top.path().join("nothing"), &["backup", new.to_str().unwrap()]), 3, "");
    says(&run(top.path(), &["backup", new.to_str().unwrap()]), 3, "");
    damage(&dir, "value7");
    says(&run(&dir, &["backup", new.to_str().unwrap()]), 3, "");
    assert_eq!(fs::read_dir(top.path()).unwrap().count(), 2);

    // Other ways to write the place.
    let here = |to: &str| minikv(&copy).args(["backup", to]).current_dir(top.path()).output().unwrap();
    says(&here("tuesday"), 0, "ok 11\n");
    says(&here("./wednesday/"), 0, "ok 11\n");
    says(&here("monday/inside"), 0, "ok 11\n");
    says(&run(&top.path().join("wednesday"), &["get", "k3"]), 0, "x\n");
    assert_eq!(fs::read_dir(top.path()).unwrap().count(), 4);
}

/// Each batch writes all keys anew. A copy that is made meanwhile has one of them, whole. Some
/// backups are killed, and then there is no copy, or a whole one.
#[test]
fn backups_while_others_write() {
    let (top, dir) = store();
    let lines =
        |round: u64| -> String { (0..2000).map(|i| format!("put k{i:04} {round} {}\n", "v".repeat(500))).collect() };
    says(&batch(&dir, lines(1).as_bytes()), 0, "ok 2000\n");
    let done = std::sync::atomic::AtomicBool::new(false);
    let relaxed = std::sync::atomic::Ordering::Relaxed;
    let (mut whole, mut none, mut last) = (0, 0, 0);
    std::thread::scope(|s| {
        let writer = s.spawn(|| {
            let mut round = 1;
            while !done.load(relaxed) {
                round += 1;
                says(&batch(&dir, lines(round).as_bytes()), 0, format!("ok {}\n", 2000 * round));
            }
            round
        });
        for i in 0..60u64 {
            let to = top.path().join("copy");
            let mut child = minikv(&dir);
            let mut child = child.arg("backup").arg(&to).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
            if i % 3 > 0 {
                std::thread::sleep(Duration::from_micros(i * 1009 % 25_000));
                child.kill().unwrap();
            }
            let out = child.wait_with_output().unwrap();
            if !to.exists() {
                if out.status.code() == Some(3) {
                    // The last one was killed when its copy was whole, but hadn't got its name yet.
                    let left = top.path().join("copy.unfinished");
                    assert!(
                        String::from_utf8_lossy(&out.stderr).contains("in the way")
                            && run(&left, &["scan"]).status.success()
                    );
                    fs::remove_dir_all(left).unwrap();
                    continue;
                }
                assert!(out.stdout.is_empty() && out.status.code().is_none());
                none += 1;
                continue;
            }
            let n: u64 = String::from_utf8(run(&to, &["batch"]).stdout).unwrap()[3..].trim().parse().unwrap();
            assert!(n.is_multiple_of(2000) && n >= last);
            assert!(out.stdout.is_empty() || out.stdout == format!("ok {n}\n").as_bytes());
            let expected =
                lines(n / 2000).replace("put ", "").replace(&format!(" {} ", n / 2000), &format!("\t{} ", n / 2000));
            assert!(run(&to, &["scan"]).stdout == expected.as_bytes());
            fs::remove_dir_all(&to).unwrap();
            (whole, last) = (whole + 1, n);
        }
        done.store(true, relaxed);
        let round = writer.join().unwrap();
        assert!(round > 3 && whole >= 20 && none > 5, "{round} {whole} {none}");
        says(&run(&dir, &["del", "x"]), 0, format!("ok {}\n", 2000 * round + 1));
    });
}

#[test]
fn count_keys() {
    let (_top, dir) = store();
    says(&load(&dir, b"put milk 1\nput milkshake 2\nput eggs 3"), 0, oks(1..=3));
    says(&run(&dir, &["count"]), 0, "3\n");
    says(&run(&dir, &["count", "milk"]), 0, "2\n");
    says(&load(&dir, b"put milk 4\nput x milk\ndel x\nput mil 5 ttl 1"), 0, oks(4..=7));
    says(&run(&dir, &["count"]), 0, "4\n");
    says(&run(&dir, &["count", "mil"]), 0, "3\n");
    std::thread::sleep(Duration::from_millis(1100));
    says(&run(&dir, &["count"]), 0, "3\n");
    for (prefix, n) in [("", 3), ("mil", 2), ("milks", 1), ("milkshakes", 0), ("Milk", 0), ("e", 1), ("ilk", 0)] {
        says(&run(&dir, &["count", prefix]), 0, format!("{n}\n"));
    }
    // Byte for byte, also in the middle of a letter, and longer than any key.
    says(&load(&dir, "put é 1\nput è 2\n".as_bytes()), 0, oks(8..=9));
    for (prefix, n) in [(&b"\xc3"[..], 2), ("é".as_bytes(), 1), (b"\xff", 0), (&[b'k'; 5000], 0)] {
        says(&run(&dir, &[OsStr::new("count"), OsStr::from_bytes(prefix)]), 0, format!("{n}\n"));
    }
}

#[test]
fn a_list_in_parts() {
    let (_top, dir) = store();
    says(&load(&dir, b"put d 4\nput b 2\nput a 1\nput c 3"), 0, oks(1..=4));
    let scan = |args: &str| String::from_utf8(run(&dir, &args.split(' ').collect::<Vec<_>>()).stdout).unwrap();
    assert_eq!(scan("scan limit 2"), "a\t1\nb\t2\n");
    assert_eq!(scan("scan after b limit 2"), "c\t3\nd\t4\n");
    says(&run(&dir, &["scan", "after", "d", "limit", "2"]), 0, "");
    assert_eq!(scan("scan after b"), "c\t3\nd\t4\n");
    for all in [
        "scan",
        "scan limit 4",
        "scan limit 99999999999999999999999",
        "scan after ",
        "scan after  limit 9",
        "scan after A",
    ] {
        assert_eq!(scan(all), "a\t1\nb\t2\nc\t3\nd\t4\n", "{all}");
    }
    // A key that isn't there, or that begins like others.
    assert_eq!(scan("scan after bb limit 007"), "c\t3\nd\t4\n");
    assert_eq!(scan("scan after ab limit 1"), "b\t2\n");
    assert_eq!(scan(&format!("scan after {}", "c".repeat(5000))), "d\t4\n");

    // Any bytes, keys that are gone, and keys with the names of the words.
    says(
        &load(&dir, b"put \xff\xfe 1\nput \xff 2\nput limit 3\nput after 4\nput e 5 ttl 1\ndel a\nput b\t 6"),
        0,
        oks(5..=11),
    );
    std::thread::sleep(Duration::from_millis(1100));
    let after = |key: &[u8], n: &str| {
        run(
            &dir,
            &[OsStr::new("scan"), OsStr::new("after"), OsStr::from_bytes(key), OsStr::new("limit"), OsStr::new(n)],
        )
        .stdout
    };
    assert_eq!(after(b"\xff", "3"), b"\xff\xfe\t1\n");
    assert_eq!(after(b"limit", "1"), b"\xff\t2\n");
    assert_eq!(scan("scan after after limit 2"), "b\t2\nb\t\t6\n");
    assert_eq!(after(b"b\t", "3"), b"c\t3\nd\t4\nlimit\t3\n");
}

/// Part by part, as in the request, while keys come and go. Those that stay all come, once.
#[test]
fn all_parts_together_are_the_list() {
    let (_top, dir) = store();
    let lines: String = (0..500).map(|i| format!("put k{:03} {i}\n", i * 7 % 500)).collect();
    assert!(load(&dir, lines.as_bytes()).status.success());
    let whole = run(&dir, &["scan"]).stdout;
    for n in [1, 7, 499, 500, 501] {
        let (mut all, mut last, mut parts) = (Vec::new(), String::new(), 0);
        loop {
            let part = run(&dir, &["scan", "after", &last, "limit", &n.to_string()]).stdout;
            if part.is_empty() {
                break;
            }
            let lines = part.iter().filter(|b| **b == b'\n').count();
            assert!(lines == n || n != 7 && lines == 500 % n || n == 7 && lines < 7);
            last = String::from_utf8_lossy(&part).lines().last().unwrap().split('\t').next().unwrap().into();
            all.extend(part);
            parts += 1;
            if n == 7 {
                let changes =
                    format!("put k{:03}x new\ndel k{:03}x\ncompact\n", parts * 11 % 500, (parts * 11 + 489) % 500);
                assert!(load(&dir, changes.as_bytes()).status.success());
            }
        }
        if n == 7 {
            let stayed = String::from_utf8(all)
                .unwrap()
                .lines()
                .filter(|l| !l.contains('x'))
                .map(|l| format!("{l}\n"))
                .collect::<String>();
            all = stayed.into_bytes();
            let news: String = (0..500).map(|i| format!("del k{i:03}x\n")).collect();
            assert!(load(&dir, news.as_bytes()).status.success());
        }
        assert!(all == whole, "{n}");
    }
}
