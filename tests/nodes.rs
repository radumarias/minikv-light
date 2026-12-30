//! Runs real groups of nodes, each on an address of its own in this computer.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::SeqCst};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn program() -> Command {
    Command::new(env!("CARGO_BIN_EXE_minikv"))
}

struct Group {
    top: TempDir,
    addresses: Vec<String>,
    nodes: Vec<Option<Child>>,
}

impl Group {
    fn new(nodes: usize) -> Group {
        static COUNT: AtomicU8 = AtomicU8::new(1);
        let (a, b) = (std::process::id() % 250 + 1, COUNT.fetch_add(1, SeqCst));
        Group {
            top: tempfile::tempdir().unwrap(),
            addresses: (1..=nodes).map(|i| format!("127.{a}.{b}.{i}:7411")).collect(),
            nodes: (0..nodes).map(|_| None).collect(),
        }
    }

    /// All of them run, and there is a leader.
    fn started(nodes: usize) -> Group {
        let mut g = Group::new(nodes);
        (0..nodes).for_each(|i| g.start(i));
        g.ask_all(&(0..nodes).collect::<Vec<_>>(), "get nothing");
        g
    }

    fn dir(&self, i: usize) -> PathBuf {
        self.top.path().join(format!("node{i}"))
    }

    fn command(&self, i: usize) -> Command {
        let mut c = program();
        c.arg(self.dir(i)).args(["node", &i.to_string(), &self.addresses.join(",")]);
        c
    }

    fn start(&mut self, i: usize) {
        let err = fs::OpenOptions::new().create(true).append(true).open(self.top.path().join(format!("err{i}")));
        self.nodes[i] = Some(self.command(i).stdout(Stdio::null()).stderr(err.unwrap()).spawn().unwrap());
    }

    fn kill(&mut self, i: usize) {
        let mut child = self.nodes[i].take().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }

    fn signal(&self, i: usize, signal: &str) {
        let id = self.nodes[i].as_ref().unwrap().id().to_string();
        assert!(Command::new("kill").args([signal, &id]).status().unwrap().success());
    }

    fn connect(&self, i: usize) -> Client {
        let start = Instant::now();
        loop {
            match Client::connect(&self.addresses[i]) {
                Ok(client) => return client,
                Err(e) => assert!(start.elapsed() < Duration::from_secs(10), "{e}"),
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Asks one after the other until the answer isn't `retry`.
    fn ask_all(&self, nodes: &[usize], line: &str) -> String {
        let start = Instant::now();
        for i in nodes.iter().cycle() {
            let answer = Client::connect(&self.addresses[*i]).and_then(|mut c| c.ask(line));
            if let Some(answer) = answer.ok().filter(|a| a != "retry") {
                return answer;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "nothing but retry");
            std::thread::sleep(Duration::from_millis(10));
        }
        unreachable!()
    }

    fn says(&self, i: usize) -> String {
        fs::read_to_string(self.top.path().join(format!("err{i}"))).unwrap()
    }

    fn local(&self, i: usize, args: &[&str]) -> Output {
        program().arg(self.dir(i)).args(args).stdin(Stdio::null()).output().unwrap()
    }

    /// Stops all, and checks that they hold the same.
    fn all_hold_the_same(&mut self) -> String {
        // What is confirmed gets written down within a second or so.
        std::thread::sleep(Duration::from_millis(2500));
        let scans: Vec<_> = (0..self.nodes.len())
            .map(|i| {
                self.kill(i);
                let out = self.local(i, &["scan"]);
                assert!(out.status.success(), "{out:?}");
                String::from_utf8(out.stdout).unwrap()
            })
            .collect();
        for (i, scan) in scans.iter().enumerate() {
            let (a, b): (Vec<_>, Vec<_>) = (scan.lines().collect(), scans[0].lines().collect());
            let first = a.iter().zip(&b).find(|(a, b)| a != b);
            assert!(*scan == scans[0], "node {i}: {} and {} lines, {first:?}", a.len(), b.len());
        }
        scans[0].clone()
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        for child in self.nodes.iter_mut().flatten() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

struct Client(BufReader<TcpStream>);

impl Client {
    fn connect(address: &str) -> io::Result<Client> {
        let stream = TcpStream::connect_timeout(&address.parse().unwrap(), Duration::from_secs(1))?;
        stream.set_read_timeout(Some(Duration::from_secs(6)))?;
        stream.set_nodelay(true)?;
        Ok(Client(BufReader::new(stream)))
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.get_mut().write_all(bytes)
    }

    fn line(&mut self) -> io::Result<String> {
        let mut line = Vec::new();
        self.0.read_until(b'\n', &mut line)?;
        if line.pop() != Some(b'\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(String::from_utf8(line).unwrap())
    }

    fn ask(&mut self, line: &str) -> io::Result<String> {
        self.send(format!("{line}\n").as_bytes())?;
        self.line()
    }

    /// Sends everything at once, says that no more comes, and reads all that there is.
    fn all(mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut stream = self.0.get_ref().try_clone().unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                stream.write_all(bytes).unwrap();
                stream.shutdown(Shutdown::Write).unwrap();
            });
            self.0.read_to_end(&mut out).unwrap();
        });
        out
    }
}

#[test]
fn the_example() {
    let mut g = Group::started(3);
    assert_eq!(g.connect(0).ask("put milk 2").unwrap(), "ok 1");
    g.kill(0);
    assert_eq!(g.ask_all(&[1], "get milk"), "value 2");
    assert_eq!(g.ask_all(&[2], "get milk"), "value 2");
    assert_eq!(g.ask_all(&[1], "del milk"), "ok 2");
    g.start(0);
    assert_eq!(g.ask_all(&[0], "get milk"), "none");
    assert_eq!(g.ask_all(&[0], "put bread 1 2 "), "ok 3");
    assert_eq!(g.all_hold_the_same(), "bread\t1 2 \n");
}

#[test]
fn lines_and_answers() {
    let g = Group::started(3);
    let long_key = "k".repeat(1024);
    let long = "v".repeat(1_000_000);
    let lines = [
        ("put a 1", "ok 1"),
        ("get a", "value 1"),
        ("put a  x ", "ok 2"),
        ("get a", "value  x "),
        ("put a ", "ok 3"),
        ("get a", "value "),
        ("del a", "ok 4"),
        ("get a", "none"),
        ("del a", "ok 5"),
        ("", "error"),
        ("put a", "error"),
        ("put  a", "error"),
        ("put a b ttl 0", "error"),
        ("put a b ttl 1000000001", "error"),
        ("put  b ttl 5", "error"),
        ("ttl 5", "error"),
        ("get", "error"),
        ("get ", "error"),
        ("get a b", "error"),
        ("del a b", "error"),
        ("scan", "error"),
        ("compact", "error"),
        ("GET / HTTP/1.1", "error"),
        ("\0", "error"),
        ("\0minikv", "error"),
        ("put a ttl 5", "ok 6"),
        ("get a", "value ttl 5"),
        ("swap a ttl 5", "no"), // from `ttl` to `5`
        ("swap a", "error"),
        ("swap a x", "error"),
        ("swap  x y", "error"),
        ("swap a\tx y", "error"),
        (&format!("swap {long_key}k x y"), "error"),
        (&format!("swap a {long}v y"), "error"),
        (&format!("swap a x {long}v"), "error"),
        (&format!("put {long_key} {long}"), "ok 7"),
        (&format!("put {long_key}k 1"), "error"),
        (&format!("get {long_key}k"), "error"),
        (&format!("put a {long}v"), "error"),
        (&format!("put a {}", long.repeat(5)), "error"),
        ("get a", "value ttl 5"),
        (&format!("get {long_key}"), &format!("value {long}")),
    ];
    // One by one at one node, then all together at each: no line overtakes another one.
    let mut c = g.connect(1);
    for (line, answer) in lines {
        let found = c.ask(line).unwrap();
        assert!(found == answer || answer == "error" && found.starts_with("error"), "{line}: {found}");
    }
    let all: String = lines.iter().map(|(line, _)| format!("{line}\n")).collect();
    for i in 0..3 {
        // The end of the last line is missing, so it isn't one.
        let out = String::from_utf8(g.connect(i).all((all.clone() + "put a cut").as_bytes())).unwrap();
        assert_eq!(out.lines().count(), lines.len());
        for (found, (line, answer)) in out.lines().zip(lines) {
            let fits = found == answer
                || answer == "error" && found.starts_with("error")
                || answer.starts_with("ok") && found.starts_with("ok");
            assert!(fits, "{:.99}: {found:.99}", line);
        }
    }
    assert_eq!(g.ask_all(&[0], "get a"), "value ttl 5");
    // Any bytes but a line break.
    let bytes: Vec<u8> = (0..=255).filter(|b| *b != b'\n').collect();
    let key: Vec<u8> = bytes.iter().copied().filter(|b| *b != b' ').collect();
    let out = g.connect(2).all(&[b"put ", &key[..], b" ", &bytes, b"\nget ", &key, b"\n"].concat());
    assert!(out.ends_with(&[b"\nvalue ", &bytes[..], b"\n"].concat()));
}

#[test]
fn lines_with_swap() {
    let g = Group::started(3);
    let key = "k".repeat(1024);
    let (long, other) = ("v".repeat(1_000_000), "w".repeat(1_000_000));
    let lines = [
        ("swap seat free anna", "no"),
        ("swap seat  anna", "no"),
        ("put seat free", "ok"),
        ("swap seat free anna", "ok"),
        ("swap seat free ben", "no"),
        ("get seat", "value anna"),
        ("swap seat anna anna", "ok"),
        ("swap seat anna  two words ttl 5", "ok"),
        ("get seat", "value  two words ttl 5"),
        ("swap seat  two words ttl 5 x", "no"), // from nothing to `two words ttl 5 x`
        ("put seat a", "ok"),
        ("swap seat a ", "ok"),
        ("get seat", "value "),
        ("swap seat  b", "ok"),
        ("get seat", "value b"),
        ("del seat", "ok"),
        ("swap seat b c", "no"),
        ("get seat", "none"),
        (&format!("put {key} {long}"), "ok"),
        (&format!("swap {key} {long} {other}"), "ok"),
        (&format!("swap {key} {long} {other}"), "no"),
        (&format!("swap {key} {other} x"), "ok"),
        (&format!("get {key}"), "value x"),
        (&format!("del {key}"), "ok"),
    ];
    let mut n = 0;
    for i in 0..3 {
        let mut c = g.connect(i);
        for (line, answer) in lines {
            n += (answer == "ok") as u32; // `no` has no number
            let answer = if answer == "ok" { format!("ok {n}") } else { answer.into() };
            assert_eq!(c.ask(line).unwrap(), answer, "{line:.99}");
        }
    }
    let all: String = lines.iter().map(|(line, _)| format!("{line}\n")).collect();
    for i in 0..3 {
        let out = String::from_utf8(g.connect(i).all(all.as_bytes())).unwrap();
        let found: Vec<_> = out.lines().map(|l| if l.starts_with("ok ") { "ok" } else { l }).collect();
        assert_eq!(found, lines.map(|l| l.1));
    }
}

/// The user's examples: whichever node one asks, and whether it was restarted or not.
#[test]
fn keys_end_by_themselves() {
    let mut g = Group::started(3);
    let start = Instant::now();
    let until = |ms| std::thread::sleep(Duration::from_millis(ms).saturating_sub(start.elapsed()));
    let mut c = g.connect(1);
    let lines = [
        ("put session anna ttl 5", "ok 1"),
        ("get session", "value anna"),
        ("put lock anna ttl 5", "ok 2"),
        ("put early anna ttl 5", "ok 3"),
        ("swap early anna bert", "ok 4"), // and now it stays
        ("put again 1 ttl 5", "ok 5"),
        ("put again 2", "ok 6"),
        ("put short 1", "ok 7"),
        ("put short 2 ttl 1", "ok 8"),
        ("put gone 1 ttl 5", "ok 9"),
        ("del gone", "ok 10"),
        ("put long 1  ttl 1000000000", "ok 11"),
        ("put text ttl 1", "ok 12"),
        ("put empty  ttl 007", "ok 13"),
        ("get empty", "value "),
    ];
    for (line, answer) in lines {
        assert_eq!(c.ask(line).unwrap(), answer, "{line}");
    }
    until(1500);
    assert_eq!(g.ask_all(&[2], "get short"), "none");
    assert_eq!(g.ask_all(&[0], "swap short 2 3"), "no");
    // Now another one does the work.
    g.kill(0);
    until(4000);
    for i in [1, 2] {
        assert_eq!(g.ask_all(&[i], "get session"), "value anna");
        assert_eq!(g.ask_all(&[i], "get short"), "none");
    }
    g.start(0);
    until(5600);
    assert_eq!(g.ask_all(&[1], "swap lock anna bert"), "no");
    for i in 0..3 {
        let mut c = g.connect(i);
        let mut ask = |line: &str| match c.ask(line).unwrap() {
            answer if answer == "retry" => g.ask_all(&[i], line),
            answer => answer,
        };
        for key in ["session", "lock", "short", "gone"] {
            assert_eq!(ask(&format!("get {key}")), "none", "{key}");
        }
        for (key, value) in [("early", "bert"), ("again", "2"), ("long", "1 "), ("text", "ttl 1")] {
            assert_eq!(ask(&format!("get {key}")), format!("value {value}"));
        }
    }
    // That a key ends is no write.
    assert_eq!(g.ask_all(&[1], "put x 1 ttl 1"), "ok 14");
    // All are off when `empty` and `x` end.
    std::thread::sleep(Duration::from_millis(1200)); // what is confirmed gets written down
    (0..3).for_each(|i| g.kill(i));
    until(8000);
    let all = "again\t2\nearly\tbert\nlong\t1 \ntext\tttl 1\n";
    for i in 0..3 {
        assert_eq!(String::from_utf8(g.local(i, &["scan"]).stdout).unwrap(), all);
        assert_eq!(g.local(i, &["get", "x"]).status.code(), Some(1));
    }
    (0..3).for_each(|i| g.start(i));
    assert_eq!(g.ask_all(&[2], "swap empty  1"), "no");
    assert_eq!(g.ask_all(&[0], "get x"), "none");
    assert_eq!(g.all_hold_the_same(), all);
}

/// The user's example, again and again, while the nodes die one after the other.
#[test]
fn only_one_swap_wins() {
    let mut g = Group::started(3);
    let mut heard = 0;
    for round in 0..12 {
        assert!(g.ask_all(&[0, 1, 2], "put seat free").starts_with("ok "));
        let ready = std::sync::Barrier::new(11);
        let addresses = g.addresses.clone();
        let answers: Vec<String> = std::thread::scope(|s| {
            let clients: Vec<_> = (0..10usize)
                .map(|i| {
                    let (ready, address) = (&ready, &addresses[i % 3]);
                    s.spawn(move || {
                        let client = Client::connect(address);
                        ready.wait();
                        client.and_then(|mut c| c.ask(&format!("swap seat free client{i}"))).unwrap_or_default()
                    })
                })
                .collect();
            ready.wait();
            if round % 2 == 1 {
                std::thread::sleep(Duration::from_micros(round * 200));
                g.kill(round as usize / 2 % 3);
            }
            clients.into_iter().map(|c| c.join().unwrap()).collect()
        });
        // Those who don't know ask again.
        let there: Vec<_> = (0..3).filter(|i| g.nodes[*i].is_some()).collect();
        let mut winners = Vec::new();
        for (i, first) in answers.iter().enumerate() {
            let mut answer = first.clone();
            if answer == "retry" || answer.is_empty() {
                answer = g.ask_all(&there, &format!("swap seat free client{i}"));
            }
            match answer.split_once(' ') {
                Some(("ok", _)) => winners.push(format!("value client{i}")),
                _ => assert_eq!(answer, "no"),
            }
        }
        let seat = g.ask_all(&there, "get seat");
        assert!(seat.starts_with("value client"), "{seat}");
        assert!(winners.is_empty() || winners == [seat.clone()], "{winners:?}");
        heard += winners.len();
        (0..3).filter(|i| !there.contains(i)).for_each(|i| g.start(i));
        (0..3).for_each(|i| assert_eq!(g.ask_all(&[i], "get seat"), seat));
    }
    assert!(heard > 6);
}

/// Clients count with `get` and `swap`, and no step gets lost, whatever happens to the nodes.
#[test]
fn counting_with_swap() {
    let mut g = Group::started(3);
    g.ask_all(&[0], "put count 0:nobody");
    let stop = AtomicBool::new(false);
    let addresses = g.addresses.clone();
    let (steps, unknown): (u64, u64) = std::thread::scope(|s| {
        let clients: Vec<_> = (0..8usize)
            .map(|c| {
                let (stop, addresses) = (&stop, &addresses);
                s.spawn(move || {
                    let (mut steps, mut unknown) = (0, 0);
                    let mut asked = 0;
                    let mut ask = |line: &str| loop {
                        asked += 1;
                        let answer = Client::connect(&addresses[(c + asked) % 3]).and_then(|mut c| {
                            c.0.get_ref().set_read_timeout(Some(Duration::from_secs(2)))?;
                            c.ask(line)
                        });
                        match answer {
                            Ok(answer) if answer != "retry" => return Some(answer),
                            _ if line.starts_with("swap") => return None,
                            _ => std::thread::sleep(Duration::from_millis(5)),
                        }
                    };
                    for i in 0.. {
                        if stop.load(SeqCst) {
                            break;
                        }
                        let now = ask("get count").unwrap();
                        let now = now.strip_prefix("value ").unwrap();
                        let count: u64 = now.split(':').next().unwrap().parse().unwrap();
                        let next = format!("{}:{c}-{i}", count + 1);
                        match ask(&format!("swap count {now} {next}")) {
                            Some(answer) if answer.starts_with("ok ") => steps += 1,
                            Some(answer) => assert_eq!(answer, "no"),
                            None => unknown += 1, // it may be there or not
                        }
                    }
                    (steps, unknown)
                })
            })
            .collect();
        for round in 0..4 {
            std::thread::sleep(Duration::from_millis(300));
            g.kill(round % 3);
            std::thread::sleep(Duration::from_millis(1500));
            g.start(round % 3);
            g.ask_all(&[round % 3], "get count");
        }
        stop.store(true, SeqCst);
        clients.into_iter().map(|c| c.join().unwrap()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    });
    let count = g.ask_all(&[0], "get count");
    let count: u64 = count.strip_prefix("value ").and_then(|c| c.split(':').next()).unwrap().parse().unwrap();
    assert!(steps > 100 && (steps..=steps + unknown).contains(&count), "{steps} {unknown} {count}");
}

#[test]
fn many_lines_at_once() {
    let g = Group::started(3);
    let lines: String = (0..20_000).map(|i| format!("put k{} {i}\nget k{}\n", i % 100, i % 100)).collect();
    for i in 0..3 {
        let out = String::from_utf8(g.connect(i).all(lines.as_bytes())).unwrap();
        let answers: Vec<_> = out.lines().collect();
        assert_eq!(answers.len(), 40_000);
        for (n, answer) in answers.chunks(2).enumerate() {
            assert!(answer[0].starts_with("ok "), "{answer:?}");
            assert_eq!(answer[1], format!("value {n}"));
        }
    }
}

/// Whatever some clients do, the others get their answers.
#[test]
fn bad_clients() {
    let mut g = Group::started(3);
    let value = "v".repeat(1_000_000);
    assert_eq!(g.ask_all(&[0], &format!("put big {value}")), "ok 1");
    let mut bad = Vec::new();
    for i in 0..60 {
        let mut c = g.connect(i % 3);
        c.0.get_ref().set_write_timeout(Some(Duration::from_millis(50))).unwrap();
        let _ = match i / 3 % 5 {
            0 => c.send("get big\n".repeat(5000).as_bytes()), // and never reads the answers
            1 => c.send(value.repeat(3).as_bytes()),
            2 => c.send(b"\0minikv1\x01\x00\xff\xffnonsense"),
            3 => c.send(b"put a"),
            _ => c.send(&[0, 255, b'\n'].repeat(1000)),
        };
        bad.push(c);
    }
    let start = Instant::now();
    for i in 0..100 {
        let mut c = g.connect(i % 3);
        assert!(c.ask(&format!("put k {i}")).unwrap().starts_with("ok "));
        assert_eq!(c.ask("get k").unwrap(), format!("value {i}"));
    }
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    assert!(g.nodes.iter_mut().flatten().all(|n| n.try_wait().unwrap().is_none()));
}

#[test]
fn a_node_gets_everything_again() {
    let mut g = Group::started(3);
    let lines: String = (0..30_000).map(|i| format!("put k{i:05} {}\n", "v".repeat(i % 200))).collect();
    let out = g.connect(0).all(lines.as_bytes());
    assert!(String::from_utf8(out).unwrap().lines().all(|l| l.starts_with("ok ")));
    // The folder is lost, and at once another write comes.
    for i in 0..3 {
        g.kill(i);
        fs::remove_dir_all(g.dir(i)).unwrap();
        g.start(i);
        assert!(g.ask_all(&[(i + 1) % 3], &format!("put again {i}")).starts_with("ok "));
        assert_eq!(g.ask_all(&[i], "get again"), format!("value {i}"));
        assert_eq!(g.ask_all(&[i], "get k00001"), "value v");
        assert_eq!(g.says(i).matches("took part before").count(), 1);
    }
    // One was stopped for a while and missed something.
    g.signal(1, "-STOP");
    assert!(g.ask_all(&[0, 2], "del again").starts_with("ok "));
    g.signal(1, "-CONT");
    assert_eq!(g.ask_all(&[1], "get again"), "none");
    assert_eq!(g.all_hold_the_same().lines().count(), 30_000);
}

/// The folder belongs to the node, and other commands leave it alone.
#[test]
fn the_folder_of_a_node() {
    let mut g = Group::started(1);
    let code = |out: Output| {
        assert_eq!(out.status.code() == Some(3), !out.stderr.is_empty());
        out.status.code().unwrap()
    };
    let writes = [
        &["put", "a", "1"][..],
        &["del", "a"],
        &["load"],
        &["batch"],
        &["compact"],
        &["repair"],
        &["swap", "a", "1", "2"],
    ];
    assert_eq!(g.ask_all(&[0], "put a 1"), "ok 1");
    assert_eq!(g.ask_all(&[0], "put apple 1"), "ok 2");
    for args in writes.into_iter().chain([&["get", "a"][..], &["scan"]]) {
        assert_eq!(code(g.local(0, args)), 3);
    }
    // The same node a second time.
    assert_eq!(code(g.command(0).output().unwrap()), 3);
    std::thread::sleep(Duration::from_millis(2500));
    g.kill(0);
    writes.into_iter().for_each(|args| assert_eq!(code(g.local(0, args)), 3));
    assert_eq!(g.local(0, &["get", "a"]).stdout, b"1\n");
    assert_eq!(g.local(0, &["scan"]).stdout, b"a\t1\napple\t1\n");
    assert_eq!(g.local(0, &["scan", "limit", "1"]).stdout, b"a\t1\n");
    assert_eq!(g.local(0, &["scan", "after", "a", "limit", "1"]).stdout, b"apple\t1\n");
    assert_eq!(g.local(0, &["count"]).stdout, b"2\n");
    assert_eq!(g.local(0, &["count", "ap"]).stdout, b"1\n");
    assert_eq!(code(g.local(0, &["get", "b"])), 1);
    // Another list, and another place.
    for (id, list) in
        [("0", "127.0.0.1:7411"), ("0", "127.0.0.1:7411,127.0.0.1:7412"), ("1", "127.0.0.1:7411,127.0.0.1:7412")]
    {
        assert_eq!(code(program().arg(g.dir(0)).args(["node", id, list]).output().unwrap()), 3);
    }
    // An address that isn't here.
    let elsewhere = program().arg(g.top.path().join("x")).args(["node", "0", "192.0.2.1:7411"]).output().unwrap();
    assert_eq!(code(elsewhere), 3);

    // A damaged file.
    let file = g.dir(0).join("minikv.node");
    let good = fs::read(&file).unwrap();
    let mut bad = good.clone();
    *bad.last_mut().unwrap() ^= 1;
    fs::write(&file, &bad).unwrap();
    assert!(String::from_utf8(g.command(0).output().unwrap().stderr).unwrap().contains("is damaged"));
    assert_eq!(code(g.local(0, &["get", "a"])), 3);
    // Damaged while the node runs.
    fs::write(&file, &good).unwrap();
    g.start(0);
    assert_eq!(g.ask_all(&[0], "get a"), "value 1");
    let mut bad = fs::read(&file).unwrap();
    let at = bad.windows(5).position(|w| w == b"apple").unwrap();
    bad[at] = b'b';
    fs::OpenOptions::new().write(true).open(&file).unwrap().write_all(&bad).unwrap();
    assert!(g.connect(0).ask("get apple").is_err());
    assert_eq!(g.nodes[0].take().unwrap().wait().unwrap().code(), Some(3));

    // An ordinary store.
    let g = Group::new(1);
    assert!(g.local(0, &["put", "a", "1"]).status.success());
    let out = g.command(0).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("ordinary store"));
    assert_eq!((code(out), &g.local(0, &["get", "a"]).stdout[..]), (3, &b"1\n"[..]));
}

#[test]
fn typed_wrong() {
    let top = tempfile::tempdir().unwrap();
    let eight = (1..=8).map(|i| format!("a:{i}")).collect::<Vec<_>>().join(",");
    let wrong: [&[&str]; 14] = [
        &["node"],
        &["node", "0"],
        &["node", "0", ""],
        &["node", "0", "a"],
        &["node", "0", "a:"],
        &["node", "0", ":1"],
        &["node", "0", "a:0"],
        &["node", "0", "a:65536"],
        &["node", "0", "a:1,"],
        &["node", "0", "a:1,a:1"],
        &["node", "1", "a:1"],
        &["node", "x", "a:1"],
        &["node", "0", &eight],
        &["node", "0", "a:1", "b:1"],
    ];
    for args in wrong {
        let out = program().arg(top.path().join("n")).args(args).output().unwrap();
        assert_eq!((out.status.code(), out.stdout.len()), (Some(2), 0), "{args:?}");
        assert!(!out.stderr.is_empty() && !top.path().join("n").exists());
    }
}

#[test]
fn nodes_with_different_lists_say_so() {
    let mut g = Group::new(3);
    let mut other = Group::new(3);
    other.addresses = vec![g.addresses[0].clone(), g.addresses[2].clone(), g.addresses[1].clone()];
    g.start(0);
    g.start(1);
    assert_eq!(g.ask_all(&[0, 1], "put a 1"), "ok 1");
    other.start(1);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(g.says(0).contains("another list of addresses"));
    assert!(other.says(1).contains("isn't node 0 with the same list"));
    assert!(g.says(0).lines().count() < 6);
    assert_eq!(g.ask_all(&[0, 1], "get a"), "value 1");
}

/// One operation of a client: the key, the value or None for `none`, and when it began and ended.
#[derive(Clone, Debug)]
struct Op {
    key: usize,
    value: Option<u64>,
    is_write: bool,
    start: Instant,
    /// None if a write may have happened or not.
    end: Option<Instant>,
}

/// The first end and the last start of all that wrote or read a value, and whether somebody wrote it.
type Zone = (Option<Instant>, Option<Instant>, bool);

/// Is there an order that explains it all? All values are different and nothing is deleted. So a value
/// is there from the first moment when somebody surely was done with it until the last one when
/// somebody began to use it, and these times may not overlap. (Gibbons and Korach, 1997)
fn check(ops: &[Op], start: Instant) {
    let mut zones: HashMap<(usize, Option<u64>), Zone> = HashMap::new();
    for op in ops {
        let zone = zones.entry((op.key, op.value)).or_insert((None, None, false));
        if op.is_write || op.value.is_none() {
            zone.2 = true;
        }
        if let Some(end) = op.end {
            zone.0 = Some(zone.0.map_or(end, |z| z.min(end)));
        }
        zone.1 = Some(zone.1.map_or(op.start, |z| z.max(op.start)));
    }
    let written: HashMap<_, _> = ops.iter().filter(|op| op.is_write).map(|op| (op.value, op.start)).collect();
    for read in ops.iter().filter(|op| !op.is_write && op.value.is_some()) {
        assert!(read.end.unwrap() > written[&read.value], "read before it was written: {read:?}");
    }
    let mut zones: Vec<_> = zones
        .into_iter()
        .filter_map(|((key, value), (end, begin, written))| {
            assert!(written, "nobody wrote this: {key} {value:?}");
            // Before the first write there is nothing, from the very beginning on.
            let end = if value.is_none() { Some(start) } else { end };
            Some((key, end?, begin?, value))
        })
        .collect();
    zones.sort_by_key(|z| (z.0, z.1.min(z.2)));
    for (i, a) in zones.iter().enumerate() {
        for b in zones[i + 1..].iter().filter(|b| b.0 == a.0) {
            let forward = |z: &(usize, Instant, Instant, Option<u64>)| z.1 < z.2;
            let (from, to) = (b.1.min(b.2), b.1.max(b.2));
            let (from_a, to_a) = (a.1.min(a.2), a.1.max(a.2));
            let overlap = forward(a) && forward(b) && from < to_a;
            let inside = forward(a) && !forward(b) && from > from_a && to < to_a;
            let inside = inside || forward(b) && !forward(a) && from_a > from && to_a < to;
            assert!(!overlap && !inside, "they don't fit: {a:?} {b:?}");
        }
    }
}

/// Nodes are killed, stopped for a while and emptied, and the clients never hear different things.
#[test]
fn nobody_hears_different_things() {
    let mut g = Group::started(3);
    let (stop, values, ops) = (AtomicBool::new(false), AtomicU64::new(1), Mutex::new(Vec::new()));
    let start = Instant::now();
    let addresses = g.addresses.clone();
    let longest = std::thread::scope(|s| {
        let clients: Vec<_> = (0..8usize)
            .map(|c| {
                let (stop, values, ops, addresses) = (&stop, &values, &ops, &addresses);
                s.spawn(move || {
                    let (mut client, mut longest, mut since) = (None, Duration::ZERO, Instant::now());
                    for i in 0usize.. {
                        if stop.load(SeqCst) {
                            break;
                        }
                        if client.is_none() {
                            client = Client::connect(&addresses[(c + i) % 3]).ok();
                        }
                        let Some(connection) = &mut client else {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        };
                        let (key, is_write) = (i / 5 % 4, (i + c) % 3 == 0);
                        let value = values.fetch_add(1, SeqCst);
                        let line = if is_write { format!("put k{key} {value}") } else { format!("get k{key}") };
                        // Shorter than a node may take, because one that is stopped says nothing.
                        connection.0.get_ref().set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                        let start = Instant::now();
                        let answer = connection.ask(&line);
                        let end = Some(Instant::now());
                        let op = Op { key, value: Some(value), is_write, start, end };
                        let answer = answer.unwrap_or_default();
                        match answer.split_once(' ') {
                            Some(("ok", _)) if is_write => ops.lock().unwrap().push(op),
                            Some(("value", v)) if !is_write => {
                                ops.lock().unwrap().push(Op { value: Some(v.parse().unwrap()), ..op })
                            }
                            None if answer == "none" && !is_write => ops.lock().unwrap().push(Op { value: None, ..op }),
                            None if answer == "retry" || answer.is_empty() => {
                                if is_write {
                                    ops.lock().unwrap().push(Op { end: None, ..op });
                                }
                                client = None;
                                std::thread::sleep(Duration::from_millis(5));
                                continue;
                            }
                            _ => panic!("{line}: {answer}"),
                        }
                        longest = longest.max(since.elapsed());
                        since = Instant::now();
                    }
                    longest
                })
            })
            .collect();
        let pause = |ms| std::thread::sleep(Duration::from_millis(ms));
        for round in 0..5 {
            let i = round % 3;
            pause(200);
            if round % 2 == 0 {
                g.signal(i, "-STOP");
                pause(2500);
                g.signal(i, "-CONT");
            } else {
                g.kill(i);
                pause(1500);
                if round == 3 {
                    fs::remove_dir_all(g.dir(i)).unwrap();
                }
                g.start(i);
            }
            // It is there again before the next one goes.
            g.ask_all(&[i], "get k0");
        }
        pause(300);
        stop.store(true, SeqCst);
        clients.into_iter().map(|c| c.join().unwrap()).max().unwrap()
    });
    let ops = ops.into_inner().unwrap();
    assert!(ops.iter().filter(|op| op.end.is_some()).count() > 1000, "{}", ops.len());
    assert!(longest < Duration::from_secs(10), "{longest:?}");
    check(&ops, start);
    assert_eq!(g.all_hold_the_same().lines().count(), 4);
}

/// Each node that is stopped gives an ordinary store with what it knows.
#[test]
fn a_backup_from_a_node() {
    let mut g = Group::started(3);
    let path = g.top.path().join("copy");
    let backup = ["backup", path.to_str().unwrap()];
    assert_eq!(g.local(0, &backup).status.code(), Some(3)); // it runs
    assert!(!path.exists());
    for line in ["put b 1", "put a 1", "del b", "put a 2", "put c x y ttl 1000", "put d 1 ttl 1"] {
        assert!(g.ask_all(&[0, 1, 2], line).starts_with("ok "));
    }
    let n: u64 = g.ask_all(&[0, 1, 2], "put e ")[3..].parse().unwrap();
    assert_eq!(g.all_hold_the_same(), "a\t2\nc\tx y\ne\t\n");
    for i in 0..3 {
        let out = g.local(i, &backup);
        assert_eq!((out.status.code(), out.stdout), (Some(0), format!("ok {n}\n").into_bytes()));
        let there =
            |args: &[&str]| String::from_utf8(program().arg(&path).args(args).output().unwrap().stdout).unwrap();
        assert_eq!(there(&["scan"]), "a\t2\nc\tx y\ne\t\n");
        assert_eq!(there(&["put", "f", "1"]), format!("ok {}\n", n + 1));
        assert_eq!(there(&["repair"]), format!("ok {}\n", n + 1));
        assert!(!path.join("minikv.node").exists());
        fs::remove_dir_all(&path).unwrap();
    }
}
