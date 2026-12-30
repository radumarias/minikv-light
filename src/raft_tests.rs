//! A whole group in one thread, with a network, clocks and disks that do what they like.

use super::*;
use rand::{rngs::StdRng, seq::IndexedRandom, Rng, SeedableRng};
use std::collections::HashMap;
use tempfile::TempDir;

const SECOND: Time = 1000 * MS;

enum Come {
    Link(usize, bool),
    NewWay(usize),
    Message(usize, u64, Message),
    Request(Origin, Request),
}

struct Node {
    dir: TempDir,
    folder: u64,
    raft: Option<Raft>,
    inbox: Vec<Come>,
    /// It does nothing before that, because its disk is slow or somebody stopped it.
    busy: Time,
    wake: Time,
    /// How far its own clock is ahead.
    ahead: Time,
    /// How far the computer's clock is ahead of the true time, in milliseconds.
    wall: i64,
}

/// An entry of the log, but not the start of a leader.
#[derive(Debug, PartialEq)]
struct Logged {
    n: u64,
    /// None if it only says how late it is. Whatever stores a value is a `Put` here.
    request: Option<Request>,
    /// The time of the log up to here.
    time: u64,
    /// When the value ends, if this is one that does.
    end: u64,
}

/// The connection on which one node sends to another.
#[derive(Clone, Default)]
struct Wire {
    up: bool,
    /// Somebody has cut it.
    cut: bool,
    retry_at: Time,
    on_way: VecDeque<(Time, u64, Message)>,
}

/// What a client asked for and got.
#[derive(Debug, Clone)]
struct Op {
    connection: u64,
    request: Request,
    start: Time,
    end: Option<(Time, Answer<Option<Vec<u8>>>)>,
    node: usize,
}

struct World {
    rng: StdRng,
    now: Time,
    nodes: Vec<Node>,
    wires: Vec<Vec<Wire>>,
    ops: Vec<Op>,
    /// The operations without an answer. The number of a line is that of its operation.
    open: Vec<usize>,
    told: Vec<(usize, String)>,
    /// Now and then something takes long, or goes wrong.
    wild: bool,
    /// The computers' clocks may be wrong by hours, and jump.
    bad_clocks: bool,
}

/// The computers' clocks are never further than this from the true time, if they aren't bad.
const APART: Time = 1500 * MS;

fn list(nodes: usize) -> String {
    (0..nodes).map(|i| format!("n{i}:1")).collect::<Vec<_>>().join(",")
}

impl World {
    fn new(seed: u64, nodes: usize) -> World {
        let mut rng = StdRng::seed_from_u64(seed);
        let node = |rng: &mut StdRng| Node {
            dir: tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap(),
            folder: rng.random(),
            raft: None,
            inbox: Vec::new(),
            busy: 0,
            wake: Time::MAX,
            ahead: rng.random_range(1..100) * SECOND,
            wall: rng.random_range(-1500..=1500),
        };
        World {
            nodes: (0..nodes).map(|_| node(&mut rng)).collect(),
            wires: vec![vec![Wire::default(); nodes]; nodes],
            rng,
            now: 0,
            ops: Vec::new(),
            open: Vec::new(),
            told: Vec::new(),
            wild: false,
            bad_clocks: false,
        }
    }

    fn all(&self) -> std::ops::Range<usize> {
        0..self.nodes.len()
    }

    fn start(&mut self, i: usize) {
        let count = self.nodes.len();
        let node = &mut self.nodes[i];
        assert!(node.raft.is_none());
        let log = Log::open(node.dir.path(), i, &list(count), node.folder).unwrap();
        node.raft = Some(Raft::new(log, count, self.rng.random(), self.now + node.ahead));
        (node.busy, node.wake) = (self.now, self.now);
        node.inbox.clear();
    }

    fn stop(&mut self, i: usize) {
        self.nodes[i].raft = None;
        self.nodes[i].wake = Time::MAX;
        for other in self.all() {
            self.unlink(i, other);
            self.unlink(other, i);
        }
        let open = std::mem::take(&mut self.open);
        self.open = open.into_iter().filter(|op| self.ops[*op].node != i).collect();
    }

    /// Takes everything away that is in the folder of a node.
    fn wipe(&mut self, i: usize) {
        self.stop(i);
        self.nodes[i].dir = tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap();
        self.nodes[i].folder = self.rng.random();
    }

    fn unlink(&mut self, from: usize, to: usize) {
        let wire = &mut self.wires[from][to];
        wire.retry_at = self.now + self.rng.random_range(100..300) * MS;
        if std::mem::take(&mut wire.up) {
            // Some of what was on its way may still arrive.
            let left = self.rng.random_range(0..=wire.on_way.len());
            wire.on_way.truncate(left);
            if self.nodes[from].raft.is_some() {
                self.comes(from, Come::Link(to, false));
            }
        }
    }

    fn comes(&mut self, to: usize, what: Come) {
        let node = &mut self.nodes[to];
        node.inbox.push(what);
        node.wake = node.wake.min(self.now.max(node.busy));
    }

    fn ask(&mut self, node: usize, connection: u64, request: Request) -> usize {
        self.ops.push(Op { connection, request: request.clone(), start: self.now, end: None, node });
        let op = self.ops.len() - 1;
        if self.nodes[node].raft.is_some() {
            self.open.push(op);
            self.comes(node, Come::Request((connection, op as u64), request));
        }
        op
    }

    fn run_until(&mut self, end: Time) {
        loop {
            let mut next = self.nodes.iter().map(|n| n.wake).min().unwrap();
            let mut who = None;
            for from in self.all() {
                for to in self.all() {
                    let (wire, alive) = (&self.wires[from][to], |i: usize| self.nodes[i].raft.is_some());
                    let at = match wire.on_way.front() {
                        Some(m) => m.0,
                        None if !wire.up && !wire.cut && from != to && alive(from) && alive(to) => wire.retry_at,
                        None => continue,
                    };
                    if at < next {
                        (next, who) = (at, Some((from, to)));
                    }
                }
            }
            if next >= end {
                self.now = end;
                return;
            }
            self.now = self.now.max(next);
            if let Some((from, to)) = who {
                let wire = &mut self.wires[from][to];
                if let Some((_, group, message)) = wire.on_way.pop_front() {
                    if self.nodes[to].raft.is_some() {
                        self.comes(to, Come::Message(from, group, message));
                    }
                } else {
                    wire.up = true;
                    self.comes(from, Come::Link(to, true));
                    self.comes(to, Come::NewWay(from));
                }
            } else {
                let i = self.all().min_by_key(|i| self.nodes[*i].wake).unwrap();
                self.step(i);
            }
        }
    }

    /// One turn of the main thread of a node.
    fn step(&mut self, i: usize) {
        let node = &mut self.nodes[i];
        let raft = node.raft.as_mut().unwrap();
        let now = self.now + node.ahead;
        raft.set_wall_clock((1_800_000_000_000 + (self.now / MS) as i64 + node.wall) as u64);
        for what in node.inbox.drain(..) {
            match what {
                Come::Link(to, up) => raft.link(to, up),
                Come::NewWay(from) => raft.new_way(from),
                Come::Message(from, group, message) => raft.message(now, from, group, message).unwrap(),
                Come::Request(origin, request) => raft.request(now, origin, request),
            }
        }
        let out = raft.finish(now).unwrap();
        let group = raft.log().group();
        assert!(raft.wake_at() > now, "it would never rest");
        // Writing takes a moment, and sometimes much longer.
        let long = self.wild && self.rng.random_ratio(1, 3000);
        let slow = if long { self.rng.random_range(100..4000) * MS } else { self.rng.random_range(50..3000) };
        node.busy = self.now + slow;
        node.wake = node.busy.max(raft.wake_at() - node.ahead);
        if self.wild && self.rng.random_ratio(1, 20_000) {
            return self.stop(i); // it was safe on the disk, but nobody hears of it
        }
        for out in out {
            match out {
                Out::Send(to, message) => {
                    let wire = &mut self.wires[i][to];
                    if wire.up {
                        // As in the real program: the others can read it, and nothing is lost but order.
                        let bytes = crate::wire::encode(group, &message);
                        let (group, message) = crate::wire::decode(&bytes[16..]).unwrap();
                        let long = self.wild && self.rng.random_ratio(1, 2000);
                        let way = if long { self.rng.random_range(100..5000) * MS } else { 0 };
                        let at = node.busy + way + self.rng.random_range(50..2000);
                        let at = wire.on_way.back().map_or(at, |last| last.0.max(at));
                        wire.on_way.push_back((at, group, message));
                    }
                }
                Out::Answer((connection, op), answer) => {
                    let op = op as usize;
                    let at = self.open.iter().position(|o| *o == op).expect("each gets one answer");
                    self.open.remove(at);
                    assert_eq!(self.ops[op].connection, connection);
                    let values = node.raft.as_ref().unwrap().log().values();
                    let answer = match answer {
                        Answer::Ok(n) => Answer::Ok(n),
                        Answer::Value(found) => Answer::Value(Some(values.at(found, |_, v| v.to_vec()).unwrap())),
                        Answer::Nothing => Answer::Nothing,
                        Answer::No => Answer::No,
                        Answer::Retry => Answer::Retry,
                    };
                    self.ops[op].end = Some((node.busy, answer));
                }
                Out::Tell(text) => self.told.push((i, text)),
            }
        }
    }

    fn state(&self, i: usize) -> Option<&State> {
        self.nodes[i].raft.as_ref().map(|r| r.log().state())
    }

    fn has_all_it_had(&self, i: usize) -> bool {
        let log = self.nodes[i].raft.as_ref().map(|r| r.log());
        log.is_some_and(|log| log.state().member && log.last() >= log.state().floor)
    }

    fn random_node(&mut self) -> usize {
        self.rng.random_range(0..self.nodes.len())
    }

    fn some_requests(&mut self) {
        let (node, connection) = (self.random_node(), self.rng.random());
        for _ in 0..*[1, 1, 1, 2, 5].choose(&mut self.rng).unwrap() {
            let key = vec![self.rng.random_range(b'a'..b'd')];
            let len = if self.rng.random_ratio(1, 50) { 400_000 } else { 0 };
            let value = [format!("{}.", self.ops.len()).as_bytes(), &vec![b'v'; len]].concat();
            let request = match self.rng.random_range(0..16) {
                0..=5 => Request::Get(key),
                6 => Request::Del(key),
                7..=8 => Request::Put(key, value),
                9..=12 => Request::PutFor(key, value, self.rng.random_range(1..5)),
                _ => {
                    // Often from the value that somebody has just written or wants to write.
                    let puts = self.ops.iter().rev().filter_map(|op| match &op.request {
                        Request::Put(k, v) | Request::PutFor(k, v, _) | Request::Swap(k, _, v) if *k == key => Some(v),
                        _ => None,
                    });
                    let old = puts.take(5).collect::<Vec<_>>().choose(&mut self.rng).map_or(vec![], |v| v.to_vec());
                    Request::Swap(key, old, value)
                }
            };
            self.ask(node, connection, request);
        }
    }

    fn some_trouble(&mut self) {
        let (i, j) = (self.random_node(), self.random_node());
        if self.bad_clocks && self.rng.random_ratio(1, 4) {
            let most = *[1_000, 10_000, 5_000_000].choose(&mut self.rng).unwrap();
            self.nodes[i].wall = self.rng.random_range(-most..=most);
        }
        match self.rng.random_range(0..12) {
            0 | 1 => self.unlink(i, j),
            2 => {
                self.wires[i][j].cut = true;
                self.unlink(i, j);
            }
            3 => {
                for other in self.all() {
                    for (a, b) in [(i, other), (other, i)] {
                        self.wires[a][b].cut = true;
                        self.unlink(a, b);
                    }
                }
            }
            4 | 5 => self.wires.iter_mut().flatten().for_each(|w| w.cut = false),
            6 => self.stop(i),
            7..=10 => {
                let stopped: Vec<_> = self.all().filter(|i| self.nodes[*i].raft.is_none()).collect();
                if let Some(i) = stopped.choose(&mut self.rng) {
                    self.start(*i);
                }
            }
            _ => {
                let others: Vec<_> = self.all().filter(|o| *o != i).collect();
                let all_know = |o: &usize| self.state(*o).is_some_and(|s| s.known[i] != 0) && self.has_all_it_had(*o);
                if !others.is_empty() && others.iter().all(all_know) {
                    self.wipe(i);
                    self.start(i);
                }
            }
        }
    }

    /// Everything works again for these nodes, and the others are gone.
    fn only(&mut self, nodes: &[usize]) {
        for i in self.all() {
            match (nodes.contains(&i), self.nodes[i].raft.is_some()) {
                (true, false) => self.start(i),
                (false, true) => self.stop(i),
                _ => {}
            }
        }
        self.wires.iter_mut().flatten().for_each(|w| w.cut = false);
    }

    /// How long until a client that asks one node after the other gets a real answer.
    fn time_to_answer(&mut self, nodes: &[usize]) -> Time {
        let start = self.now;
        for i in 0.. {
            let node = nodes[i % nodes.len()];
            let write = Request::Put(b"a".into(), format!("{}.", self.ops.len()).into());
            let op = self.ask(node, 1 << 63 | i as u64, if i % 2 == 0 { write } else { Request::Get(b"a".into()) });
            while self.ops[op].end.is_none() {
                self.run_until(self.now + 10 * MS);
                assert!(self.now < start + 10 * SECOND, "no answer");
            }
            if self.ops[op].end.as_ref().unwrap().1 != Answer::Retry {
                break;
            }
            assert!(self.now < start + 10 * SECOND, "only retry");
        }
        self.now - start
    }

    /// Lets the group come to rest, and then checks what the clients got.
    fn check(&mut self) -> usize {
        let all: Vec<_> = self.all().collect();
        self.wild = false;
        self.only(&all);
        self.time_to_answer(&all);
        self.run_until(self.now + 10 * SECOND);
        assert!(self.open.is_empty());
        let logs: Vec<Vec<Logged>> = all.iter().map(|i| self.log_of(*i)).collect();
        assert!(logs.iter().all(|log| *log == logs[0]), "the logs are different");
        check_answers(&self.ops, &logs[0], (!self.bad_clocks).then_some(APART + 100 * MS))
    }

    /// The writes in the log of a node.
    fn log_of(&self, i: usize) -> Vec<Logged> {
        let raft = self.nodes[i].raft.as_ref().unwrap();
        assert_eq!(raft.log().state().commit, raft.log().last().1);
        let (mut log, mut late) = (Vec::new(), 0);
        let read = raft.log().read(1, u64::MAX, |e| {
            let (request, time, end) = match e.what {
                What::Put(k, v) => (Some(Request::Put(k.into(), v.into())), 0, u64::MAX),
                What::PutUntil { key, value, time, end } => (Some(Request::Put(key.into(), value.into())), time, end),
                What::Del(k) => (Some(Request::Del(k.into())), 0, u64::MAX),
                What::Time(time) => (None, time, u64::MAX),
                What::Start(_) => return,
            };
            late = late.max(time);
            log.push(Logged { n: e.n, request, time: late, end });
        });
        read.unwrap();
        log
    }
}

/// Is there one order that explains all answers? The log gives the order of the writes, and says where
/// keys end. Each operation gets the earliest place in it that isn't before one that had ended when it
/// began, or that came earlier on the same connection.
///
/// If the clocks are never further than `apart` from the true time, the keys also have to end on time.
fn check_answers(ops: &[Op], log: &[Logged], apart: Option<Time>) -> usize {
    let mut places = HashMap::new(); // the values are all different
    let mut place_of = HashMap::new();
    let mut writes = 0;
    for (i, Logged { n, request, .. }) in log.iter().enumerate() {
        writes += request.is_some() as u64;
        assert_eq!(*n, writes);
        if request.is_some() {
            place_of.insert(*n, i + 1);
        }
        if let Some(Request::Put(_, value)) = request {
            // Also of a `swap` or a `put` with a time nothing but the new value is in here.
            assert!(places.insert(value, i + 1).is_none(), "written twice");
        }
    }
    // What a key holds after so many entries, and if that is nothing, which value has ended then.
    type Step<'a> = (usize, Option<&'a Vec<u8>>, Option<&'a Vec<u8>>);
    let mut history: HashMap<&[u8], Vec<Step>> = HashMap::new();
    let mut ends: BTreeMap<&[u8], (u64, &Vec<u8>)> = BTreeMap::new();
    let mut late = 0;
    for (i, Logged { request, time, end, .. }) in log.iter().enumerate() {
        assert!(*time >= late, "the time goes back");
        late = *time;
        if let Some(Request::Put(key, _) | Request::Del(key)) = request {
            let value = if let Some(Request::Put(_, value)) = request { Some(value) } else { None };
            history.entry(key).or_insert_with(|| vec![(0, None, None)]).push((i + 1, value, None));
            ends.remove(&key[..]);
            if let Some(value) = value.filter(|_| *end != u64::MAX) {
                ends.insert(key, (*end, value));
            }
        }
        for (key, (_, value)) in ends.extract_if(.., |_, (end, _)| *end <= late) {
            history.get_mut(key).unwrap().push((i + 1, None, Some(value)));
        }
    }
    // The first place after so many entries at which the key holds what is asked for.
    let none = vec![(0, None, None)];
    let first = |key: &[u8], after: usize, fits: &dyn Fn(Option<&Vec<u8>>) -> bool| {
        let steps = history.get(key).unwrap_or(&none);
        let until = steps.iter().skip(1).map(|s| s.0).chain([usize::MAX]);
        let found = steps.iter().zip(until).find(|(s, until)| fits(s.1) && *until > after);
        found.map(|(s, _)| (after.max(s.0), s.2))
    };
    let with_time: HashMap<&Vec<u8>, (&Op, Time)> = ops
        .iter()
        .filter_map(|op| match &op.request {
            Request::PutFor(_, value, seconds) => Some((value, (op, seconds * SECOND))),
            _ => None,
        })
        .collect();

    let mut ended = 0;
    let mut done: Vec<(Time, usize)> = Vec::new(); // when it ended, and its place
    let mut last_of: HashMap<u64, usize> = HashMap::new();
    for op in ops {
        let after = done.iter().filter(|(end, _)| *end < op.start).map(|(_, place)| *place).max().unwrap_or(0);
        let after = after.max(last_of.get(&op.connection).copied().unwrap_or(0));
        let place = match (&op.request, &op.end) {
            (Request::Swap(key, old, _), Some((end, Answer::No))) => {
                let (place, gone) = first(key, after, &|v| v != Some(old))
                    .unwrap_or_else(|| panic!("the old value was there all the time: {op:?}"));
                if let (Some((put, time)), Some(apart)) = (gone.map(|v| with_time[v]), apart) {
                    assert!(*end + 2 * apart >= put.start + time, "gone too early: {put:?} {op:?}");
                }
                ended += gone.is_some() as usize;
                place
            }
            (Request::Put(_, value) | Request::PutFor(_, value, _) | Request::Swap(_, _, value), end) => {
                let place = places.get(value).copied();
                if let Some((_, Answer::Ok(n))) = end {
                    assert_eq!(place, Some(place_of[n]), "a confirmed write is gone: {op:?}");
                }
                let Some(place) = place else { continue };
                if let Request::Swap(key, old, _) = &op.request {
                    let before = first(key, place - 1, &|_| true);
                    let right = first(key, place - 1, &|v| v == Some(old));
                    assert!(right == before, "it had another value: {op:?}");
                }
                place
            }
            (Request::Del(key), Some((_, Answer::Ok(n)))) => {
                assert!(matches!(&log[place_of[n] - 1].request, Some(Request::Del(k)) if k == key));
                place_of[n]
            }
            (Request::Get(key), Some((end, answer @ (Answer::Value(_) | Answer::Nothing)))) => {
                let found = if let Answer::Value(value) = answer { value.as_ref() } else { None };
                let (place, gone) =
                    first(key, after, &|v| v == found).unwrap_or_else(|| panic!("an old value came back: {op:?}"));
                if let Some(apart) = apart {
                    if let Some((put, time)) = gone.map(|v| with_time[v]) {
                        assert!(*end + 2 * apart >= put.start + time, "gone too early: {put:?} {op:?}");
                    }
                    if let Some((put, time)) = found.and_then(|v| with_time.get(v)) {
                        let written = put.end.as_ref().map_or(Time::MAX / 2, |e| e.0);
                        assert!(op.start <= written + time + 2 * apart, "there too long: {put:?} {op:?}");
                    }
                }
                ended += gone.is_some() as usize;
                place
            }
            _ => continue,
        };
        assert!(place >= after, "out of order: {op:?} has the place {place}, but comes after {after}");
        last_of.insert(op.connection, place);
        // Also a write with `retry` has happened before that answer, or never.
        if let Some((end, _)) = op.end {
            done.push((end, place));
        }
    }
    ended
}

fn wild_times(seeds: std::ops::Range<u64>) {
    let (mut real, mut wiped, mut longest, mut won, mut no, mut ended) = (0, 0, 0, 0, 0, 0);
    for seed in seeds {
        let nodes = [3, 5, 3, 2, 3, 4, 7, 1][seed as usize % 8];
        let mut w = World::new(seed, nodes);
        w.wild = true;
        w.bad_clocks = seed / 8 % 2 == 1;
        for i in w.all() {
            if w.rng.random_ratio(2, 3) {
                w.start(i);
            }
        }
        for _ in 0..400 {
            let wait = w.rng.random_range(0..150) * MS;
            w.run_until(w.now + wait);
            if w.rng.random_ratio(1, 6) {
                w.some_trouble();
            }
            w.some_requests();
        }
        // Everybody gets to know everything that went before. Then it is enough if more than half are there.
        w.wild = false;
        let mut some: Vec<_> = w.all().collect();
        w.only(&some);
        w.time_to_answer(&some);
        w.run_until(w.now + 5 * SECOND);
        assert!(some.iter().all(|i| w.has_all_it_had(*i)));
        while some.len() > nodes / 2 + 1 {
            some.remove(w.rng.random_range(0..some.len()));
        }
        w.only(&some);
        longest = longest.max(w.time_to_answer(&some));
        ended += w.check();
        real += w.ops.iter().filter(|op| op.end.as_ref().is_some_and(|e| e.1 != Answer::Retry)).count();
        let swaps = w.ops.iter().filter(|op| matches!(op.request, Request::Swap(..))).filter_map(|op| op.end.as_ref());
        for (_, answer) in swaps {
            won += matches!(answer, Answer::Ok(_)) as u32;
            no += matches!(answer, Answer::No) as u32;
        }
        wiped += w.told.iter().filter(|t| t.1.contains("took part before. It gets")).count();
    }
    assert!(real > 3000 && wiped > 0, "{real} {wiped}");
    assert!(won > 200 && no > 300 && ended > 80, "{won} {no} {ended}");
    assert!(longest < 6 * SECOND, "{longest}");
}

#[test]
fn wild_times_1() {
    wild_times(0..40);
}

#[test]
fn wild_times_2() {
    wild_times(40..80);
}

#[test]
fn wild_times_3() {
    wild_times(80..120);
}

#[test]
fn wild_times_4() {
    wild_times(120..160);
}

/// A group in which all is well, with a key in it.
fn good_group(seed: u64, nodes: usize) -> World {
    let mut w = World::new(seed, nodes);
    let all: Vec<_> = w.all().collect();
    w.only(&all);
    w.time_to_answer(&all);
    w.run_until(w.now + 2 * SECOND);
    w
}

fn leader(w: &World) -> usize {
    let leads = |i: &usize| w.nodes[*i].raft.as_ref().is_some_and(|r| matches!(r.role, Role::Leader(_)));
    w.all().rfind(leads).unwrap()
}

#[test]
fn a_new_group_starts_with_more_than_half() {
    for nodes in 1..=7 {
        let mut w = World::new(nodes as u64, nodes);
        let some: Vec<_> = (0..nodes / 2 + 1).collect();
        w.only(&some);
        assert!(w.time_to_answer(&some) < 7 * SECOND);
        // One of them goes away, and one that was never there comes.
        if nodes > 2 {
            let some: Vec<_> = (1..nodes / 2 + 2).collect();
            w.only(&some);
            assert!(w.time_to_answer(&some) < 8 * SECOND);
        }
        w.check();
        assert_eq!(w.ops.iter().filter(|op| matches!(op.end, Some((_, Answer::Ok(1))))).count(), 1);
    }
}

#[test]
fn nothing_works_with_half_or_less() {
    for nodes in 2..=7 {
        let mut w = good_group(nodes as u64, nodes);
        let some: Vec<_> = (0..nodes / 2).collect();
        w.only(&some);
        w.run_until(w.now + 3 * SECOND);
        for node in some {
            let put = w.ask(node, 1, Request::Put(b"b".into(), format!("no {node}").into()));
            let get = w.ask(node, 2, Request::Get(b"a".into()));
            w.run_until(w.now + 5 * SECOND);
            for op in [put, get] {
                assert!(matches!(w.ops[op].end, Some((_, Answer::Retry))));
            }
        }
        w.check();
    }
}

/// An empty folder where there was a full one: the node may not help to forget what it had confirmed.
#[test]
fn a_node_that_lost_its_folder() {
    for seed in 0..60 {
        let nodes = [3, 2, 5, 4, 3][seed as usize % 5];
        let mut w = good_group(seed, nodes);
        // `behind` misses a write that the others have confirmed, `lost` loses its folder, and
        // whoever else has the write goes away as soon as the new folder is there.
        let others: Vec<_> = w.all().filter(|i| *i != leader(&w)).collect();
        let (lost, behind) = (others[0], if nodes > 2 { others[1] } else { leader(&w) });
        let has: Vec<_> = w.all().filter(|i| nodes == 2 || *i != behind).take(nodes / 2 + 1).collect();
        let has = if has.contains(&lost) { has } else { [&has[1..], &[lost]].concat() };
        let has = if has.contains(&leader(&w)) { has } else { [&has[1..], &[leader(&w)]].concat() };
        w.only(&has);
        w.time_to_answer(&has);
        w.wipe(lost);
        let all: Vec<_> = w.all().collect();
        w.only(&all);
        let wait = w.rng.random_range(0..1500) * MS;
        w.run_until(w.now + wait);
        let rest: Vec<_> = w.all().filter(|i| *i == lost || !has.contains(i)).collect();
        w.only(&rest);
        for _ in 0..20 {
            w.some_requests();
            w.run_until(w.now + 200 * MS);
        }
        w.check();
        assert!(w.told.iter().any(|t| t.0 == lost && t.1.contains("took part before")));
    }
}

#[test]
fn an_empty_node_waits_for_all_that_may_remember_it() {
    let mut w = good_group(1, 3);
    let lost = leader(&w);
    w.wipe(lost);
    let other = (lost + 1) % 3;
    w.only(&[lost, other]);
    w.run_until(w.now + 20 * SECOND);
    assert!(!w.state(lost).unwrap().member);
    let told: Vec<_> = w.told.iter().filter(|t| t.1.contains("waits for")).collect();
    assert_eq!(told.len(), 1);
    assert!(told[0].0 == lost && told[0].1.ends_with(&format!("It waits for node {}", (lost + 2) % 3)));
    w.check();
}

/// Two groups that got mixed up: nobody takes over what doesn't belong to it.
#[test]
fn another_group_is_left_alone() {
    let mut w = good_group(3, 3);
    let kept = leader(&w);
    let others: Vec<_> = w.all().filter(|i| *i != kept).collect();
    w.stop(kept);
    others.iter().for_each(|i| w.wipe(*i));
    w.only(&others);
    w.time_to_answer(&others);
    w.run_until(w.now + SECOND);
    let n = w.log_of(others[0]).len();
    w.only(&[0, 1, 2]);
    w.run_until(w.now + 10 * SECOND);
    assert!(w.told.iter().any(|t| t.1.contains("another group")));
    assert_eq!((w.log_of(others[0]).len(), w.log_of(others[1]).len()), (n, n));
    assert_eq!(w.nodes[kept].raft.as_ref().unwrap().log().keys().len(), 1);
}

/// If others have lost confirmed writes against all rules, whoever still has them says so.
#[test]
fn lost_writes_are_noticed() {
    let mut w = good_group(4, 3);
    let kept = leader(&w);
    let others: Vec<_> = w.all().filter(|i| *i != kept).collect();
    // Both others go back to an older state of their folders.
    w.only(&[]);
    let old: Vec<_> =
        others.iter().map(|i| std::fs::read(w.nodes[*i].dir.path().join(crate::store::NODE_NAME)).unwrap()).collect();
    w.only(&[0, 1, 2]);
    for _ in 0..3 {
        w.time_to_answer(&[0, 1, 2]);
    }
    w.run_until(w.now + 3 * SECOND);
    w.only(&[]);
    for (i, old) in others.iter().zip(old) {
        std::fs::write(w.nodes[*i].dir.path().join(crate::store::NODE_NAME), old).unwrap();
    }
    w.only(&others);
    w.time_to_answer(&others);
    let raft = w.nodes[others[0]].raft.as_ref().unwrap();
    let (state, last) = (raft.log().state().clone(), raft.log().last());
    w.start(kept);
    let mut entries = Vec::new();
    let from = w.nodes[others[0]].raft.as_ref().unwrap();
    from.log().read(1, u64::MAX, |e| crate::wire::write_entry(&mut entries, &e)).unwrap();
    let raft = w.nodes[kept].raft.as_mut().unwrap();
    let message = Message::Append {
        term: state.term + 9,
        at: 1,
        before: (0, 0),
        entries: Arc::new(entries),
        commit: 0,
        last: last.1,
        known: state.known,
    };
    let trouble = raft.message(w.now + 1000 * SECOND, others[0], 0, message).unwrap_err();
    assert!(trouble.0.contains("must have lost"), "{}", trouble.0);
}

/// All that comes together is written and sent together.
#[test]
fn many_requests_share_the_work() {
    let mut w = good_group(5, 3);
    let leader = leader(&w);
    let start = w.now;
    for i in 0..1000u32 {
        let put = Request::Put(vec![b'a' + (i % 7) as u8], format!("x{}.", w.ops.len()).into());
        w.ask(leader, 5, if i % 2 == 0 { put } else { Request::Get(vec![b'a' + (i % 7) as u8]) });
    }
    w.run_until(w.now + SECOND);
    let end = w.ops.iter().map(|op| op.end.as_ref().unwrap().0).max().unwrap();
    assert!(end - start < 50 * MS, "{}", end - start);
    w.check();
}

/// The old leader is cut off and doesn't know it yet, while the others have a new one.
#[test]
fn an_old_leader_tells_nothing_old() {
    let mut late = 0;
    for seed in 0..40 {
        let mut w = good_group(seed, 3);
        let old = leader(&w);
        let first = b"first".to_vec();
        w.ask(old, 1, Request::Put(b"a".into(), first.clone()));
        w.run_until(w.now + SECOND);
        let new: Vec<_> = w.all().filter(|i| *i != old).collect();
        for i in &new {
            for (a, b) in [(old, *i), (*i, old)] {
                w.wires[a][b].cut = true;
                // The connection still seems to be there, but nothing arrives.
                if w.rng.random() {
                    w.wires[a][b].on_way.push_back((
                        w.now + 60 * SECOND,
                        0,
                        Message::Join { folder: 1, register: false },
                    ));
                } else {
                    w.unlink(a, b);
                }
            }
        }
        let start = w.now;
        while w.now < start + 3 * SECOND {
            w.ask(old, 1, Request::Get(b"a".into()));
            // As long as the others haven't written, this would be the right value.
            w.ask(old, 1, Request::Swap(b"a".into(), first.clone(), format!("{}.", w.ops.len()).into()));
            w.ask(old, 1, Request::Swap(b"a".into(), b"never".into(), b"x".into()));
            for i in &new {
                let put = Request::Put(b"a".into(), format!("{}.", w.ops.len()).into());
                w.ask(*i, 2 + *i as u64, put);
            }
            w.run_until(w.now + 10 * MS);
        }
        let first = w.ops.iter().filter(|op| op.node != old && matches!(op.end, Some((_, Answer::Ok(n))) if n > 1));
        let first = first.map(|op| op.end.as_ref().unwrap().0).min().unwrap();
        late += w.ops.iter().filter(|op| op.node == old && op.start > first).count();
        for from in w.all() {
            for to in w.all() {
                w.unlink(from, to);
                w.wires[from][to].on_way.clear();
            }
        }
        w.check();
    }
    assert!(late > 100);
}

/// It may have voted in the term that the others are in, so it doesn't vote there again.
#[test]
fn an_empty_node_votes_only_once() {
    let mut w = good_group(6, 3);
    let leader = leader(&w);
    let (lost, other) = ((leader + 1) % 3, (leader + 2) % 3);
    w.wipe(lost);
    w.only(&[0, 1, 2]);
    while !w.state(lost).is_some_and(|s| s.member) {
        w.run_until(w.now + MS);
    }
    let term = w.state(lost).unwrap().term;
    assert_eq!(term, w.state(leader).unwrap().term);
    let raft = w.nodes[lost].raft.as_mut().unwrap();
    for (term, last, right) in [(term, (term, 99), false), (term + 1, (0, 0), false), (term + 2, (term, 99), true)] {
        raft.message(0, other, 0, Message::Vote { pre: false, term, last }).unwrap();
        assert!(matches!(raft.out.pop(), Some(Out::Send(_, Message::Voted { yes, .. })) if yes == right));
    }
}

/// A single node of three. The test plays the two others.
fn alone(entries: &[(u64, &str)]) -> (TempDir, Raft) {
    let dir = tempfile::tempdir().unwrap();
    let mut log = Log::open(dir.path(), 0, &list(3), 5).unwrap();
    log.state_mut().member = true;
    for (term, value) in entries {
        log.state_mut().term = *term;
        log.add(*term, What::Put(b"a", value.as_bytes()));
    }
    let mut raft = Raft::new(log, 3, 1, 0);
    raft.link(1, true);
    raft.link(2, true);
    (dir, raft)
}

/// More than half may have an entry of an older term, and still another leader may take it back.
#[test]
fn old_entries_count_only_with_a_new_one() {
    let (_dir, mut raft) = alone(&[(1, "x")]);
    raft.finish(2 * SECOND).unwrap();
    for (pre, term) in [(true, 2), (false, 2)] {
        raft.message(2 * SECOND, 1, 0, Message::Voted { pre, term, yes: true }).unwrap();
    }
    raft.finish(2 * SECOND).unwrap();
    assert_eq!(raft.log().last(), (2, 2));
    for (index, commit) in [(1, 0), (2, 2)] {
        raft.message(2 * SECOND, 1, 0, Message::Appended { term: 2, at: 2 * SECOND, fits: true, index }).unwrap();
        raft.finish(2 * SECOND).unwrap();
        assert_eq!(raft.log().state().commit, commit);
    }
}

/// Many want the same at the same moment, everywhere, and the leader goes away in the middle of it.
#[test]
fn only_one_wins() {
    let (mut heard, mut lost) = (0, 0);
    for seed in 0..100 {
        let mut w = good_group(seed, 3);
        w.ask(0, 1, Request::Put(b"seat".into(), b"free".into()));
        w.run_until(w.now + SECOND);
        let old = leader(&w);
        let from = w.ops.len();
        for i in 0..30 {
            w.ask(i % 3, 100 + i as u64, Request::Swap(b"seat".into(), b"free".into(), format!("client {i}").into()));
            let wait = w.rng.random_range(0..300);
            w.run_until(w.now + wait);
        }
        let wait = w.rng.random_range(0..6000);
        w.run_until(w.now + wait);
        w.stop(old);
        let others: Vec<_> = w.all().filter(|i| *i != old).collect();
        // Whoever hears nothing for sure asks again, until it does. The new value is the same each time.
        let mut names: Vec<_> = (0..30).filter(|i| !matches!(w.ops[from + i].end, Some((_, Answer::Ok(_))))).collect();
        let mut winners: Vec<_> = (0..30).filter(|i| !names.contains(i)).collect();
        w.time_to_answer(&others);
        while let Some(i) = names.pop() {
            let name: Vec<u8> = format!("client {i}").into();
            let op = w.ask(others[i % 2], 200 + i as u64, Request::Swap(b"seat".into(), b"free".into(), name));
            w.run_until(w.now + SECOND);
            match w.ops[op].end.as_ref().unwrap().1 {
                Answer::Ok(_) => winners.push(i),
                Answer::No => {}
                _ => panic!("the others are well"),
            }
        }
        let get = w.ask(others[0], 300, Request::Get(b"seat".into()));
        w.run_until(w.now + SECOND);
        let Some((_, Answer::Value(Some(seat)))) = &w.ops[get].end else { panic!("{:?}", w.ops[get]) };
        assert!(winners.len() <= 1 && winners.iter().all(|i| *seat == format!("client {i}").into_bytes()));
        assert!(seat.starts_with(b"client "));
        (heard, lost) = (heard + winners.len(), lost + 1 - winners.len());
    }
    // Now and then the winner didn't hear of it.
    assert!(heard > 50 && lost > 3, "{heard} {lost}");
}

/// The key ends on time, also if nodes go away meanwhile, and only once.
#[test]
fn a_key_ends_for_everybody() {
    for seed in 0..60 {
        let mut w = good_group(seed, 3);
        let off = w.rng.random_range(0..5000) * MS;
        let put = w.ask(0, 1, Request::PutFor(b"lock".into(), b"anna".into(), 30));
        w.run_until(w.now + SECOND);
        let start = w.ops[put].end.as_ref().unwrap().0;
        // Another one decides, or all are off for a while.
        let old = leader(&w);
        w.run_until(start + 5 * SECOND);
        if seed % 2 == 0 {
            w.stop(old);
        } else {
            w.only(&[]);
            w.run_until(w.now + off);
            w.only(&[0, 1, 2]);
        }
        let there: Vec<_> = w.all().filter(|i| w.nodes[*i].raft.is_some()).collect();
        let get = |w: &mut World, i: usize| {
            let op = w.ask(i, 2, Request::Get(b"lock".into()));
            w.run_until(w.now + 100 * MS);
            w.ops[op].end.clone().unwrap().1
        };
        w.run_until(start + 30 * SECOND - 2 * APART - 200 * MS);
        for i in &there {
            assert_eq!(get(&mut w, *i), Answer::Value(Some(b"anna".into())));
        }
        w.run_until(start + 30 * SECOND + 2 * APART);
        let entries = |w: &World| w.nodes[there[0]].raft.as_ref().unwrap().log().last().1;
        let before = entries(&w);
        let swap = Request::Swap(b"lock".into(), b"anna".into(), b"bert".into());
        let op = w.ask(there[0], 1, swap);
        w.run_until(w.now + 100 * MS);
        assert_eq!(w.ops[op].end.as_ref().unwrap().1, Answer::No);
        for i in &there {
            assert_eq!(get(&mut w, *i), Answer::Nothing);
        }
        assert_eq!(entries(&w), before + 1);
        // It is gone from memory too.
        assert!(!w.nodes[there[0]].raft.as_ref().unwrap().log().keys().contains_key(&b"lock"[..]));
        w.check();
    }
}

/// Once it was gone, it stays gone, however wrong the clock of the next leader is. And as soon as
/// all is well again, a new key lasts as long as it should.
#[test]
fn a_wrong_clock_brings_nothing_back() {
    for (seed, wrong) in (0..40).zip([-3_600_000, 3_600_000, -5_000, 5_000].into_iter().cycle()) {
        let mut w = good_group(seed, 3);
        w.bad_clocks = true;
        let first = leader(&w);
        w.nodes[first].wall = wrong;
        w.ask(first, 1, Request::PutFor(b"a".into(), b"x".into(), 3));
        w.run_until(w.now + 4 * SECOND);
        let ask = |w: &mut World, node, request| {
            let op = w.ask(node, 1, request);
            w.run_until(w.now + 50 * MS);
            w.ops[op].end.clone().unwrap().1
        };
        assert_eq!(ask(&mut w, first, Request::Get(b"a".into())), Answer::Nothing);
        w.nodes.iter_mut().for_each(|n| n.wall = 0);
        w.stop(first);
        w.run_until(w.now + 5 * SECOND);
        let second = leader(&w);
        assert_eq!(ask(&mut w, second, Request::Get(b"a".into())), Answer::Nothing);
        assert!(matches!(ask(&mut w, second, Request::PutFor(b"b".into(), b"y".into(), 3)), Answer::Ok(_)));
        w.run_until(w.now + 2800 * MS);
        assert_eq!(ask(&mut w, second, Request::Get(b"b".into())), Answer::Value(Some(b"y".into())));
        w.run_until(w.now + 200 * MS);
        assert_eq!(ask(&mut w, second, Request::Get(b"b".into())), Answer::Nothing);
        w.check();
    }
}

/// A computer without a battery starts in 1970 and gets the right time a moment later.
#[test]
fn a_clock_that_is_put_right() {
    let mut w = good_group(8, 3);
    w.bad_clocks = true;
    let first = leader(&w);
    w.all().filter(|i| *i != first).for_each(|i| w.nodes[i].wall = -1_700_000_000_000);
    w.ask(first, 1, Request::PutFor(b"a".into(), b"x".into(), 60));
    w.run_until(w.now + SECOND);
    w.stop(first);
    w.run_until(w.now + 5 * SECOND);
    let second = leader(&w);
    for (wait, there) in [(0, true), (50 * SECOND, true), (10 * SECOND, false)] {
        w.run_until(w.now + wait);
        let op = w.ask(second, 1, Request::Get(b"a".into()));
        w.run_until(w.now + 100 * MS);
        let right = if there { Answer::Value(Some(b"x".into())) } else { Answer::Nothing };
        assert_eq!(w.ops[op].end.as_ref().unwrap().1, right);
        w.nodes.iter_mut().for_each(|n| n.wall = 0);
    }
    w.check();
}

/// `no` because of a value that isn't confirmed yet has to wait for that.
#[test]
fn no_waits_until_it_is_sure() {
    let now = 2 * SECOND;
    let (_dir, mut raft) = alone(&[(1, "x")]);
    raft.finish(now).unwrap();
    for pre in [true, false] {
        raft.message(now, 1, 0, Message::Voted { pre, term: 2, yes: true }).unwrap();
    }
    raft.finish(now).unwrap();
    let before = raft.clock;
    let swap = |old: &str, new: &str| Request::Swap(b"a".into(), old.into(), new.into());
    for (line, request) in [swap("y", "z"), swap("x", "y"), swap("x", "z"), swap("y", "z")].into_iter().enumerate() {
        raft.request(now, (1, line as u64), request);
    }
    let answers = |raft: &mut Raft, at, index| {
        raft.message(now, 1, 0, Message::Appended { term: 2, at, fits: true, index }).unwrap();
        let mut answers = Vec::new();
        for out in raft.finish(now).unwrap() {
            if let Out::Answer((_, line), answer) = out {
                answers.push((line, answer));
            }
        }
        answers
    };
    // Entry 1 is x, 2 is the start of the new leader, 3 is y and 4 is z.
    let clock = raft.clock;
    assert_eq!(answers(&mut raft, before, 1), []);
    assert_eq!(answers(&mut raft, before, 2), []); // the value is confirmed, but there may be a newer leader
    assert_eq!(answers(&mut raft, clock, 2), [(0, Answer::No)]);
    assert_eq!(answers(&mut raft, clock, 3), [(1, Answer::Ok(2)), (2, Answer::No)]);
    assert_eq!(answers(&mut raft, clock + 1, 4), [(3, Answer::Ok(3))]);
}

/// As long as there may be a leader that can still take a write, nobody hears `retry` for it.
#[test]
fn retry_comes_only_when_it_is_decided() {
    let retries = |raft: &mut Raft, now| {
        let out = raft.finish(now).unwrap();
        out.iter().filter(|o| matches!(o, Out::Answer(_, Answer::Retry))).count()
    };
    let beat = |term| Message::Append {
        term,
        at: 1,
        before: (0, 0),
        entries: Arc::default(),
        commit: 0,
        last: 0,
        known: [0; MAX_NODES],
    };
    let put = Request::Put(b"a".into(), b"1".into());
    let swap = Request::Swap(b"a".into(), b"0".into(), b"1".into());
    for (way, request) in (0..3).flat_map(|way| [(way, put.clone()), (way, swap.clone())]) {
        let (_dir, mut raft) = alone(&[]);
        raft.message(0, 1, 0, beat(1)).unwrap();
        raft.request(0, (1, 1), request);
        assert_eq!(retries(&mut raft, 0), 0);
        // Somebody wants to be the next leader, or the connection breaks.
        match way {
            0 => raft.message(MS, 2, 0, Message::Vote { pre: false, term: 2, last: (0, 0) }).unwrap(),
            1 => raft.link(1, false),
            _ => raft.new_way(1),
        }
        assert_eq!(retries(&mut raft, TOO_OLD), 0);
        if way == 0 {
            raft.message(TOO_OLD, 2, 0, beat(2)).unwrap();
            assert_eq!(retries(&mut raft, TOO_OLD), 1);
        } else {
            assert!(raft.wake_at() <= SURELY_TOO_OLD);
            assert_eq!(retries(&mut raft, SURELY_TOO_OLD), 1);
        }
    }
}

/// A node was stopped and started again, and then an answer comes for a request of its earlier run.
#[test]
fn answers_to_an_earlier_run_dont_count() {
    let mut w = good_group(7, 3);
    let node = (leader(&w) + 1) % 3;
    let ask = |w: &mut World, request| {
        w.ask(node, 1, request);
        w.step(node);
        let mut sent = w.wires[node].iter().filter_map(|wire| wire.on_way.back());
        let pass = sent.find_map(|m| if let Message::Pass { id, .. } = m.2 { Some(id) } else { None });
        pass.unwrap()
    };
    let old = ask(&mut w, Request::Put(b"a".into(), b"1".into()));
    w.stop(node);
    w.start(node);
    w.run_until(w.now + SECOND);
    let new = ask(&mut w, Request::Get(b"a".into()));
    let raft = w.nodes[node].raft.as_mut().unwrap();
    assert!(old != new && raft.passed_on.contains_key(&new));
    let leader = raft.leader.unwrap();
    raft.message(1000 * SECOND, leader, 0, Message::Passed { id: old, answer: Answer::Ok(1) }).unwrap();
    assert!(raft.passed_on.contains_key(&new));
}
