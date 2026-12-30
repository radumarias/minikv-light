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
    let mut child = spawn_load(dir);
    let mut stdin = child.stdin.take().unwrap();
    std::thread::scope(|s| {
        s.spawn(move || drop(stdin.write_all(input)));
        child.wait_with_output().unwrap()
    })
}

fn spawn_load(dir: &Path) -> Child {
    minikv(dir).arg("load").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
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
    let wrong: [&[&str]; 26] = [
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
        &["del"],
        &["del", ""],
        &["del", "a", "b"],
        &["get"],
        &["get", &long_key],
        &["scan", "a"],
        &["compact", "a"],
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
    assert!(!dir.exists());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("notes.txt"), "mine").unwrap();
    says(&run(&dir, &["get", "a"]), 1, "");
    says(&run(&dir, &["scan"]), 0, "");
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
    for args in [&["put", "a", "1"][..], &["get", "a"], &["scan"], &["compact"], &["load"]] {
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
        for args in [&["put", "a", "1"][..], &["del", "a"], &["get", "a"], &["scan"], &["compact"]] {
            let out = run(&dir, args);
            says(&out, 3, "");
            assert!(String::from_utf8_lossy(&out.stderr).contains("minikv.data is damaged"));
        }
        says(&load(&dir, b"put a 1\n"), 3, "");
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
    let mut child = spawn_load(&dir);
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
        let mut child = spawn_load(&dir);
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
