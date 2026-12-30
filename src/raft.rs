//! How the nodes of a group agree on one log. This is the Raft algorithm, with what it needs
//! beside that: reading without writing, and nodes that come with an empty folder.
//!
//! * One node decides, the leader. It adds each write to its log and sends that to the others. An
//!   entry is confirmed when more than half of the nodes have it safe on their disks. If the leader
//!   isn't heard for a while, another node asks for votes in a new term, and more than half have to
//!   agree. They do only if its log knows as much as theirs, so it has all that was confirmed. Before
//!   that it asks whether they would (`pre`), so that a node which can't reach many disturbs nobody.
//! * A `get` gets its place behind all entries that the leader has at that moment. The answer goes
//!   out when these are confirmed and when more than half of the nodes have said, after the `get`
//!   had come, that this is still the leader.
//! * For a `swap` the leader looks at the value that the key has at the end of its log. If it is the
//!   right one, a `put` goes there. That needs no other check later: in the end the entries in front of
//!   it are the same for all, or it isn't there. If it is another value, the answer has to wait like
//!   that of a `get`, because that value may never get confirmed, or there may be a newer leader.
//! * That a key has ended is a thing of the log and not of the clocks (see `log.rs`), because these are
//!   never the same. The leader gives a key with a time its end. When it finds later, for a `get` or a
//!   `swap`, that its clock has reached that end, it first adds an entry with the time, and the answer
//!   has to wait for that as for any other write. As long as nobody asks, nothing is written.
//! * The clock for that is the computer's, but it never falls behind the time of the log: from there on
//!   it goes on with this node's own clock (`Raft::late`). So a key also ends when the clock of the
//!   leader, or that of the leader before, was wrong.
//! * Any node takes requests and passes them on to the leader. When a node says `retry` for a write,
//!   that write is in the log already or never gets there. So it can't undo a later one.
//! * A node with an empty folder can't know whether it is new or has lost its folder. With the folder
//!   it would have lost what it confirmed and for whom it voted, and more than half would be less
//!   than that. So it asks the others first. Each one remembers who has taken part (`State::known`).
//!   If nobody remembers this node, it is new. Otherwise it needs an answer from all the others:
//!   then it knows a term in which it may have voted, and how far the log goes that it may have
//!   confirmed (`State::floor`), and doesn't vote for anybody who has less.
//!
//! Nothing here uses the network, the clock or a thread, so that the tests can play all of it.
//! `handle` takes in what comes, and `finish` makes it safe and says what has to go out.

use crate::log::{Found, Log, Position, State, What, MAX_NODES, NO_VOTE, VOTE_LOST};
use crate::store::{Result, Trouble};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// Microseconds on this node's own clock.
pub type Time = u64;

const MS: Time = 1000;
/// The leader says at least this often that it is there.
const BEAT: Time = 150 * MS;
/// Who hears nothing for so long, and up to twice as long by chance, looks for a new leader.
const SILENCE: Time = 1000 * MS;
/// A leader gives up when it hasn't heard from more than half for so long.
const ALONE: Time = 1500 * MS;
/// Entries that weren't answered are sent again after this.
const RESEND: Time = 2000 * MS;
/// How long a request waits for a leader.
const HOLD: Time = 1500 * MS;
/// The leader doesn't take a request that was sent longer ago than this.
const TOO_OLD: Time = 2000 * MS;
/// How long the leader has for a request, and then how long the node that passed it on waits.
const PATIENCE: Time = 4000 * MS;
const MORE_PATIENCE: Time = 4500 * MS;
/// If the way to the leader or back was broken, this is long enough for a write. By then the leader
/// has it in its log or won't take it any more.
const SURELY_TOO_OLD: Time = 2200 * MS;
/// How often a node with an empty folder asks, and how long it gives the others to appear.
const ASK_AGAIN: Time = 200 * MS;
const APPEAR: Time = 2000 * MS;
/// After this it is time to write down what was confirmed, even if nothing else is written.
const IDLE: Time = 1000 * MS;
/// If the answers to a round of reading don't come, the next one may start.
const ROUND: Time = 20 * MS;
/// About how many bytes of entries go into a message.
const PART: u64 = 1 << 20;

/// From a client: the number of its connection, and of the line there.
pub type Origin = (u64, u64);

#[derive(Clone, PartialEq, Debug)]
pub enum Request {
    Put(Vec<u8>, Vec<u8>),
    /// The key ends after so many seconds.
    PutFor(Vec<u8>, Vec<u8>, u64),
    /// The key, the value that it has to have, and the new one.
    Swap(Vec<u8>, Vec<u8>, Vec<u8>),
    Del(Vec<u8>),
    Get(Vec<u8>),
}

/// The value isn't in it, but `V` says where it is.
#[derive(Clone, PartialEq, Debug)]
pub enum Answer<V> {
    Ok(u64),
    Value(V),
    Nothing,
    /// To a `swap`: the value is another one.
    No,
    Retry,
}

/// What a node with an empty folder wants to know.
#[derive(Clone, PartialEq, Debug)]
pub struct Info {
    /// Of the node that asked.
    pub folder: u64,
    pub term: u64,
    pub last: Position,
    pub known: [u64; MAX_NODES],
}

#[derive(Clone, PartialEq, Debug)]
pub enum Message {
    /// From a node with an empty folder. If `register`, the others shall remember that it takes part.
    Join {
        folder: u64,
        register: bool,
    },
    Info(Info),
    Vote {
        pre: bool,
        term: u64,
        last: Position,
    },
    Voted {
        pre: bool,
        term: u64,
        yes: bool,
    },
    /// From the leader. `at` is its clock. The entries come right behind `before`.
    Append {
        term: u64,
        at: Time,
        before: Position,
        entries: Arc<Vec<u8>>,
        commit: u64,
        last: u64,
        known: [u64; MAX_NODES],
    },
    /// The log is the same up to `index`, or if not `fits`, it surely is up to there but not up to `before`.
    Appended {
        term: u64,
        at: Time,
        fits: bool,
        index: u64,
    },
    /// Passed on to the leader. `at` is the last that was heard of its clock.
    Pass {
        id: u64,
        term: u64,
        at: Time,
        request: Request,
    },
    /// The value is in the entry with that index.
    Passed {
        id: u64,
        answer: Answer<u64>,
    },
}

#[derive(Debug)]
pub enum Out {
    Send(usize, Message),
    Answer(Origin, Answer<Found>),
    /// Something that the user should know.
    Tell(String),
}

enum Role {
    Follower,
    /// Asks whether it would get votes.
    Asking,
    Candidate,
    Leader(Box<Leader>),
}

/// Who waits for an answer from the leader.
#[derive(Clone, Copy)]
enum Who {
    Here(Origin),
    There(usize, u64),
}

struct Leader {
    peers: [Peer; MAX_NODES],
    /// Entries before this one are from older terms. They are confirmed together with it.
    start: u64,
    since: Time,
    writes: VecDeque<Write>,
    reads: VecDeque<Read>,
    /// So many of the reads have their result.
    read: usize,
    /// All were asked for an answer after this moment of the leader's clock.
    round: Time,
}

struct Write {
    index: u64,
    n: u64,
    since: Time,
    who: Who,
}

struct Read {
    index: u64,
    at: Time,
    /// None for a `swap` that found another value.
    key: Option<Vec<u8>>,
    result: Answer<Found>,
    who: Who,
}

#[derive(Clone, Copy)]
struct Peer {
    /// The next entry it needs.
    next: u64,
    /// Up to here it has the same log.
    same: u64,
    /// Entries up to an index are on their way since then.
    on_way: Option<(Time, u64)>,
    /// The newest moment of our clock that it has answered.
    answered: Time,
    sent: Time,
}

/// A request that was passed on to the leader.
struct PassedOn {
    origin: Origin,
    since: Time,
    term: u64,
    is_read: bool,
}

impl PassedOn {
    /// When not to wait any longer.
    fn gone_at(&self, lost: bool) -> Time {
        match (lost, self.is_read) {
            (true, true) => 0,
            (true, false) => self.since + SURELY_TOO_OLD,
            _ => self.since + MORE_PATIENCE,
        }
    }
}

/// The leader has said where the value is, but that entry isn't confirmed here yet.
struct NotYet {
    index: u64,
    origin: Origin,
    since: Time,
}

pub struct Raft {
    me: usize,
    nodes: usize,
    log: Log,
    role: Role,
    leader: Option<usize>,
    /// When the leader was last heard, on our clock and on its own.
    heard: Time,
    leader_at: Time,
    /// When to ask for votes.
    election: Time,
    votes: [bool; MAX_NODES],
    linked: [bool; MAX_NODES],
    /// What the others told a node with an empty folder.
    infos: [Option<Info>; MAX_NODES],
    asked: Time,
    registering: bool,
    told: bool,
    started: Time,
    /// The last moment that was given out. No two are the same.
    clock: Time,
    waiting: VecDeque<(Time, Origin, Request)>,
    passed_on: BTreeMap<u64, PassedOn>,
    /// Those up to this one, or their answers, may have got lost on the way.
    lost: u64,
    next_id: u64,
    not_yet: Vec<NotYet>,
    /// Entries up to here are confirmed as far as this node has heard.
    commit: u64,
    written: Time,
    /// The computer's clock, in milliseconds since 1970.
    wall: u64,
    /// The last time of the log that was ahead of what this node thought, and when it came.
    ahead: (Time, u64),
    random: u64,
    out: Vec<Out>,
    /// The part of the log that was sent last, because others often need the same.
    part: Option<Part>,
}

struct Part {
    first: u64,
    /// The last entry that is in it, and the last one of the log at that time.
    until: u64,
    last: Position,
    bytes: Arc<Vec<u8>>,
}

impl Raft {
    pub fn new(log: Log, nodes: usize, random: u64, now: Time) -> Raft {
        let late = log.time();
        let mut raft = Raft {
            me: log.state().me as usize,
            nodes,
            commit: log.state().commit,
            log,
            role: Role::Follower,
            leader: None,
            heard: 0,
            leader_at: 0,
            election: 0,
            votes: [false; MAX_NODES],
            linked: [false; MAX_NODES],
            infos: [const { None }; MAX_NODES],
            asked: 0,
            registering: false,
            told: false,
            started: now,
            clock: now,
            waiting: VecDeque::new(),
            passed_on: BTreeMap::new(),
            lost: 0,
            // Answers to an earlier run of this node may still come, so its numbers mustn't come again.
            next_id: random >> 2,
            not_yet: Vec::new(),
            written: now,
            wall: 0,
            ahead: (now, late),
            random: random | 1,
            out: Vec::new(),
            part: None,
        };
        raft.wait_for_leader(now);
        if nodes == 1 {
            raft.election = now;
        }
        raft
    }

    pub fn log(&self) -> &Log {
        &self.log
    }

    fn more_than_half(&self) -> usize {
        self.nodes / 2 + 1
    }

    fn others(&self) -> impl Iterator<Item = usize> + use<> {
        let me = self.me;
        (0..self.nodes).filter(move |i| *i != me)
    }

    /// Something from `from` to twice that.
    fn by_chance(&mut self, from: Time) -> Time {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        from + self.random % from
    }

    fn wait_for_leader(&mut self, now: Time) {
        self.election = now + self.by_chance(SILENCE);
    }

    /// A new moment on the clock that the others hear of.
    fn moment(&mut self, now: Time) -> Time {
        self.clock = now.max(self.clock + 1);
        self.clock
    }

    /// Has to be called before anything else that happens at a new moment.
    pub fn set_wall_clock(&mut self, ms: u64) {
        self.wall = ms;
    }

    /// How late it is for the keys that end, in milliseconds since 1970. Never before the time of the log.
    fn late(&mut self, now: Time) -> u64 {
        let goes_on = |(since, ms): (Time, u64)| ms + now.saturating_sub(since) / MS;
        let log = self.log.time();
        if log > goes_on(self.ahead) {
            self.ahead = (now, log);
        }
        self.wall.max(goes_on(self.ahead))
    }

    fn state(&self) -> &State {
        self.log.state()
    }

    fn send(&mut self, to: usize, message: Message) {
        self.out.push(Out::Send(to, message));
    }

    fn answer(&mut self, who: Who, answer: Answer<Found>) {
        match who {
            Who::Here(origin) => self.out.push(Out::Answer(origin, answer)),
            Who::There(node, id) => {
                let answer = match answer {
                    Answer::Ok(n) => Answer::Ok(n),
                    Answer::Value((index, _)) => Answer::Value(index),
                    Answer::Nothing => Answer::Nothing,
                    Answer::No => Answer::No,
                    Answer::Retry => Answer::Retry,
                };
                self.send(node, Message::Passed { id, answer });
            }
        }
    }

    // What comes in.

    /// The connection on which this node sends to another one is there, or gone.
    pub fn link(&mut self, node: usize, up: bool) {
        self.linked[node] = up;
        self.new_way(node);
    }

    /// There is a new connection to or from that node, so what was on its way on the old one may be lost.
    pub fn new_way(&mut self, node: usize) {
        if let Role::Leader(leader) = &mut self.role {
            leader.peers[node].on_way = None;
            leader.peers[node].sent = 0;
        } else if self.leader == Some(node) {
            self.lost = self.next_id;
        }
    }

    pub fn request(&mut self, now: Time, origin: Origin, request: Request) {
        // Those that came before go first.
        if self.waiting.is_empty() && self.can_place() {
            self.place(now, origin, request);
        } else {
            self.waiting.push_back((now, origin, request));
        }
    }

    fn can_place(&self) -> bool {
        matches!(self.role, Role::Leader(_)) || self.leader.is_some_and(|l| self.linked[l])
    }

    fn place(&mut self, now: Time, origin: Origin, request: Request) {
        if matches!(self.role, Role::Leader(_)) {
            return self.lead(now, Who::Here(origin), request);
        }
        let Some(leader) = self.leader else { return };
        self.next_id += 1;
        let (id, term) = (self.next_id, self.state().term);
        self.passed_on.insert(id, PassedOn { origin, since: now, term, is_read: matches!(request, Request::Get(_)) });
        self.send(leader, Message::Pass { id, term, at: self.leader_at, request });
    }

    /// The leader gives the request its place in the log.
    fn lead(&mut self, now: Time, who: Who, request: Request) {
        let (at, late) = (self.moment(now), self.late(now));
        let term = self.state().term;
        let Role::Leader(leader) = &mut self.role else { return };
        if let Request::Get(key) | Request::Swap(key, ..) = &request {
            if self.log.ends_by(key, late) {
                self.log.add(term, What::Time(late));
            }
        }
        let (key, result) = match request {
            Request::Get(key) => (Some(key), Answer::Nothing),
            Request::Swap(key, old, _) if !self.log.holds(&key, &old) => (None, Answer::No),
            Request::Put(..) | Request::PutFor(..) | Request::Swap(..) | Request::Del(_) => {
                let what = match &request {
                    Request::Put(key, value) | Request::Swap(key, _, value) => What::Put(key, value),
                    Request::PutFor(key, value, seconds) => {
                        What::PutUntil { key, value, time: late, end: late + seconds * 1000 }
                    }
                    Request::Del(key) | Request::Get(key) => What::Del(key),
                };
                let (index, n) = self.log.add(term, what);
                leader.writes.push_back(Write { index, n, since: now, who });
                return;
            }
        };
        leader.reads.push_back(Read { index: self.log.last().1, at, key, result, who });
        self.read();
    }

    /// Looks up what those reads get whose place is right behind the last confirmed entry.
    fn read(&mut self) {
        if let Role::Leader(leader) = &mut self.role {
            while let Some(read) = leader.reads.get_mut(leader.read) {
                if read.index != self.log.state().commit {
                    break;
                }
                if let Some(key) = &read.key {
                    read.result = self.log.get(key).map_or(Answer::Nothing, Answer::Value);
                }
                leader.read += 1;
            }
        }
    }

    /// `group` is that of the sender, as `group()` says it there.
    pub fn message(&mut self, now: Time, from: usize, group: u64, message: Message) -> Result<()> {
        let mine = self.log.group();
        if mine != 0 && group != 0 && mine != group {
            self.out.push(Out::Tell(format!(
                "node {from} belongs to another group that was started anew and holds other data. This node ignores it"
            )));
            return Ok(());
        }
        match message {
            Message::Join { folder, register } => self.join(from, folder, register),
            Message::Info(info) => {
                if !self.state().member && info.folder == self.state().folder {
                    self.infos[from] = Some(info);
                }
            }
            Message::Vote { pre, term, last } => self.vote(now, from, pre, term, last),
            Message::Voted { pre, term, yes } => self.voted(now, from, pre, term, yes),
            Message::Append { term, at, before, entries, commit, last, known } => {
                if self.state().member {
                    self.append(now, from, (term, at), before, &entries, (commit, last), &known)?;
                }
            }
            Message::Appended { term, at, fits, index } => self.appended(from, term, at, fits, index),
            Message::Pass { id, term, at, request } => {
                let leads = matches!(self.role, Role::Leader(_)) && term == self.state().term;
                if leads && now.saturating_sub(at) <= TOO_OLD {
                    self.lead(now, Who::There(from, id), request);
                } else {
                    self.send(from, Message::Passed { id, answer: Answer::Retry });
                }
            }
            Message::Passed { id, answer } => {
                if let Some(PassedOn { origin, since, .. }) = self.passed_on.remove(&id) {
                    let answer = match answer {
                        Answer::Ok(n) => Answer::Ok(n),
                        Answer::Value(index) => {
                            self.not_yet.push(NotYet { index, origin, since });
                            return Ok(());
                        }
                        Answer::Nothing => Answer::Nothing,
                        Answer::No => Answer::No,
                        Answer::Retry => Answer::Retry,
                    };
                    self.out.push(Out::Answer(origin, answer));
                }
            }
        }
        Ok(())
    }

    // Nodes with an empty folder.

    fn join(&mut self, from: usize, folder: u64, register: bool) {
        let state = self.log.state_mut();
        if register && state.known[from] == 0 {
            state.known[from] = folder;
        }
        let info = Info { folder, term: state.term, last: self.log.last(), known: self.state().known };
        self.send(from, Message::Info(info));
    }

    fn learn(&mut self, known: &[u64; MAX_NODES]) {
        let state = self.log.state_mut();
        for (mine, other) in state.known.iter_mut().zip(known) {
            if *mine == 0 {
                *mine = *other;
            }
        }
    }

    /// Finds out whether this node may take part.
    fn try_to_join(&mut self, now: Time) {
        let State { folder, .. } = *self.state();
        let infos: Vec<&Info> = self.infos.iter().flatten().collect();
        let all = infos.len() == self.nodes - 1;
        let lost = infos.iter().any(|i| ![0, folder].contains(&i.known[self.me]));
        let away = |raft: &Raft| raft.others().filter(|i| raft.infos[*i].is_none()).collect::<Vec<_>>();
        let late = now >= self.started + APPEAR;
        // Those that are connected will answer, so it's better to wait for them.
        let enough = all
            || late && infos.len() + 1 >= self.more_than_half() && away(self).iter().all(|node| !self.linked[*node]);

        let mut register = false;
        if lost && all {
            let infos: Vec<Info> = infos.into_iter().cloned().collect();
            let state = self.log.state_mut();
            state.term = infos.iter().map(|i| i.term).max().unwrap_or(0).max(state.term);
            state.vote = VOTE_LOST;
            state.floor = infos.iter().map(|i| i.last).max().unwrap_or((0, 0));
            state.member = true;
            infos.iter().for_each(|i| self.learn(&i.known));
            self.out.push(Out::Tell(
                "the folder is empty, but this node took part before. It gets all data from the others".into(),
            ));
        } else if !lost && enough {
            // More than half of the nodes, with this one, have to know that it takes part.
            let knows = |node: usize| self.infos[node].as_ref().is_some_and(|i| i.known[self.me] == folder);
            let all_know = self.others().all(|node| knows(node) || !self.linked[node]);
            if all_know && self.others().filter(|node| knows(*node)).count() + 1 >= self.more_than_half() {
                let infos: Vec<Info> = infos.into_iter().cloned().collect();
                infos.iter().for_each(|i| self.learn(&i.known));
                let state = self.log.state_mut();
                state.known[self.me] = folder;
                state.member = true;
                if !all && infos.iter().any(|i| i.last.1 > 0) {
                    let away = names(&away(self));
                    self.out.push(Out::Tell(format!(
                        "the folder is empty, and the others say that this node is new, but {away} couldn't be asked. \
                         If the folder held data before, stop this node, empty its folder once more, and start it \
                         when all the others are there"
                    )));
                }
            } else {
                register = true;
            }
        } else if late && !self.told {
            self.told = true;
            let why = if lost { "this node took part before, so it" } else { "this node" };
            let away = names(&away(self));
            self.out.push(Out::Tell(format!(
                "the folder is empty, and {why} has to ask all the others. It waits for {away}"
            )));
        }
        if self.state().member {
            self.wait_for_leader(now);
            if self.nodes == 1 {
                self.election = now;
            }
        } else if now >= self.asked + ASK_AGAIN || register && !self.registering {
            self.asked = now;
            self.registering = register;
            for node in self.others() {
                self.send(node, Message::Join { folder, register });
            }
        }
    }

    // Votes.

    fn follow(&mut self, term: u64) {
        let state = self.log.state_mut();
        if term > state.term {
            state.term = term;
            state.vote = NO_VOTE;
            self.leader = None;
        }
        if let Role::Leader(leader) = std::mem::replace(&mut self.role, Role::Follower) {
            // The entries stay in the log. Whether they get confirmed is up to the next leader.
            self.leader = None;
            let who = leader.writes.iter().map(|w| w.who).chain(leader.reads.iter().map(|r| r.who));
            who.for_each(|who| self.answer(who, Answer::Retry));
        }
    }

    /// What a node needs to have so that this one may vote for it.
    fn enough(&self) -> Position {
        self.log.last().max(self.state().floor)
    }

    fn ask_for_votes(&mut self, now: Time, pre: bool) {
        self.votes = [false; MAX_NODES];
        self.votes[self.me] = true;
        self.leader = None;
        let state = self.log.state_mut();
        let term = state.term + 1;
        self.role = Role::Asking;
        if !pre {
            (state.term, state.vote) = (term, state.me);
            self.role = Role::Candidate;
        }
        self.election = now + self.by_chance(SILENCE * 2 / 3);
        let last = self.log.last();
        for node in self.others() {
            self.send(node, Message::Vote { pre, term, last });
        }
        self.count_votes(now);
    }

    fn vote(&mut self, now: Time, from: usize, pre: bool, term: u64, last: Position) {
        if !self.state().member {
            return;
        }
        if !pre && term > self.state().term {
            self.follow(term);
        }
        let mine = self.state().term;
        let yes = last >= self.enough()
            && if pre {
                let silent = self.leader.is_none() || now >= self.heard + SILENCE;
                term > mine && silent && !matches!(self.role, Role::Leader(_))
            } else {
                term == mine && [NO_VOTE, from as u8].contains(&self.state().vote)
            };
        if yes && !pre {
            self.log.state_mut().vote = from as u8;
            self.wait_for_leader(now);
        }
        self.send(from, Message::Voted { pre, term: if yes { term } else { mine }, yes });
    }

    fn voted(&mut self, now: Time, from: usize, pre: bool, term: u64, yes: bool) {
        let mine = self.state().term;
        let counts = match self.role {
            Role::Asking => pre && term == mine + 1,
            Role::Candidate => !pre && term == mine,
            _ => false,
        };
        if yes && counts {
            self.votes[from] = true;
            self.count_votes(now);
        } else if !yes && term > mine {
            self.follow(term);
        }
    }

    fn count_votes(&mut self, now: Time) {
        if self.votes.iter().filter(|v| **v).count() < self.more_than_half() {
            return;
        }
        match self.role {
            Role::Asking => self.ask_for_votes(now, false),
            Role::Candidate => {
                let at = self.moment(now);
                let last = self.log.last().1;
                let peer = Peer { next: last + 1, same: 0, on_way: None, answered: at, sent: 0 };
                self.leader = Some(self.me);
                self.role = Role::Leader(Box::new(Leader {
                    peers: [peer; MAX_NODES],
                    start: last + 1,
                    since: at,
                    writes: VecDeque::new(),
                    reads: VecDeque::new(),
                    read: 0,
                    round: at,
                }));
                self.by_chance(SILENCE);
                let group = if last == 0 { self.random.to_le_bytes() } else { [0; 8] };
                let term = self.state().term;
                self.log.add(term, What::Start(if last == 0 { &group } else { &[] }));
            }
            _ => {}
        }
    }

    // The log of the leader goes to the others.

    #[allow(clippy::too_many_arguments)]
    fn append(
        &mut self,
        now: Time,
        from: usize,
        (term, at): (u64, Time),
        before: Position,
        entries: &[u8],
        (commit, last): (u64, u64),
        known: &[u64; MAX_NODES],
    ) -> Result<()> {
        let mine = self.state().term;
        if term < mine {
            self.send(from, Message::Appended { term: mine, at, fits: false, index: 0 });
            return Ok(());
        }
        if term == mine && matches!(self.role, Role::Leader(_)) {
            return Err(Trouble(format!("node {from} and this node both decide in term {term}, which mustn't happen")));
        }
        if term == mine && self.leader == Some(from) && at <= self.leader_at {
            return Ok(()); // something newer has come already
        }
        self.follow(term);
        if self.leader != Some(from) {
            self.leader = Some(from);
            self.leader_at = 0;
        }
        self.heard = now;
        self.leader_at = at;
        self.wait_for_leader(now);
        self.learn(known);

        // A leader has everything that was ever confirmed. If not, somebody has lost data.
        let lost = || {
            Trouble(format!(
                "node {from} leads the group, but doesn't have all writes that this node knows as confirmed. \
                 Other nodes must have lost them. This folder still has them"
            ))
        };
        let safe = self.state().commit;
        if last < safe {
            return Err(lost());
        }
        let (before_term, mut index) = before;
        if index > self.log.last().1 || self.log.term_at(index)? != before_term {
            if index <= safe {
                return Err(lost());
            }
            self.send(from, Message::Appended { term, at, fits: false, index: safe });
            return Ok(());
        }
        let mut entries = entries;
        while let Some(entry) = crate::wire::read_entry(&mut entries, index + 1) {
            index = entry.index;
            let is_there = index <= self.log.last().1;
            if is_there && index < safe {
                continue; // it is enough to compare one, the last
            }
            if is_there && self.log.term_at(index)? == entry.term {
                continue;
            }
            if index <= safe {
                return Err(lost());
            }
            self.log.put(entry);
        }
        self.late(now); // its time goes on from now, not only when this node leads
        self.commit = self.commit.max(commit.min(index));
        self.send(from, Message::Appended { term, at, fits: true, index });
        Ok(())
    }

    fn appended(&mut self, from: usize, term: u64, at: Time, fits: bool, index: u64) {
        let mine = self.state().term;
        if term > mine {
            self.follow(term);
        }
        let Role::Leader(leader) = &mut self.role else { return };
        if term != mine {
            return;
        }
        let index = index.min(self.log.last().1);
        let peer = &mut leader.peers[from];
        peer.answered = peer.answered.max(at);
        if fits {
            peer.same = peer.same.max(index);
            peer.next = peer.next.max(index + 1);
            if peer.on_way.is_some_and(|(_, until)| index >= until) {
                peer.on_way = None;
            }
        } else {
            // It may even have lost what it had.
            peer.same = peer.same.min(index);
            peer.next = index + 1;
            peer.on_way = None;
        }
    }

    /// Since when more than half of the nodes have surely not followed anybody else.
    fn agreed(&self, leader: &Leader) -> Time {
        let mut answered: Vec<Time> = self.others().map(|i| leader.peers[i].answered).collect();
        answered.push(Time::MAX);
        answered.sort_unstable_by(|a, b| b.cmp(a));
        answered[self.more_than_half() - 1]
    }

    /// Sends what each of the others needs now.
    fn send_out(&mut self, now: Time) -> Result<()> {
        let Role::Leader(leader) = &self.role else { return Ok(()) };
        // All reads that came meanwhile share one round of questions.
        let agreed = self.agreed(leader);
        let newest = leader.reads.back().map_or(0, |r| r.at);
        let round = newest > leader.round && (agreed >= leader.round || now >= leader.round + ROUND);
        let round = round.then(|| self.moment(now));

        let last = self.log.last();
        for node in self.others() {
            if !self.linked[node] {
                continue;
            }
            let Role::Leader(leader) = &mut self.role else { return Ok(()) };
            let peer = &mut leader.peers[node];
            let is_new = peer.next <= last.1 && peer.on_way.is_none_or(|(since, _)| now >= since + RESEND);
            if !is_new && round.is_none() && now < peer.sent + BEAT {
                continue;
            }
            peer.sent = now;
            let Peer { next, same, .. } = *peer;
            let (index, entries) = if is_new {
                let (until, entries) = self.part(next, last)?;
                let Role::Leader(leader) = &mut self.role else { return Ok(()) };
                leader.peers[node].on_way = Some((now, until));
                (next - 1, entries)
            } else {
                // As long as entries are on their way, `next - 1` may not be there yet.
                (if peer.on_way.is_some() { same } else { next - 1 }, Arc::default())
            };
            let before = (self.log.term_at(index)?, index);
            let at = self.moment(now);
            let State { term, commit, known, .. } = *self.log.state();
            self.send(node, Message::Append { term, at, before, entries, commit, last: last.1, known });
        }
        if let (Some(round), Role::Leader(leader)) = (round, &mut self.role) {
            leader.round = round;
        }
        Ok(())
    }

    /// Entries from `first` on, and the index of the last one of them.
    fn part(&mut self, first: u64, last: Position) -> Result<(u64, Arc<Vec<u8>>)> {
        if let Some(part) = self.part.as_ref().filter(|p| (p.first, p.last) == (first, last)) {
            return Ok((part.until, part.bytes.clone()));
        }
        let (mut until, mut bytes) = (0, Vec::new());
        self.log.read(first, PART, |entry| {
            until = entry.index;
            crate::wire::write_entry(&mut bytes, &entry);
        })?;
        let bytes = Arc::new(bytes);
        self.part = Some(Part { first, until, last, bytes: bytes.clone() });
        Ok((until, bytes))
    }

    // Time goes by, and everything goes out.

    /// When `finish` has to be called again, even if nothing comes in.
    pub fn wake_at(&self) -> Time {
        let mut at = self.written + IDLE;
        if !self.state().member {
            at = at.min(self.asked + ASK_AGAIN);
        } else if !matches!(self.role, Role::Leader(_)) {
            at = at.min(self.election);
        }
        if let Role::Leader(leader) = &self.role {
            let beats = self.others().filter(|i| self.linked[*i]).map(|i| leader.peers[i].sent + BEAT);
            at = beats.fold(at, Time::min);
            if leader.reads.back().is_some_and(|r| r.at > leader.round) {
                at = at.min(leader.round + ROUND);
            }
        }
        let lost = self.passed_on.range(..=self.lost).map(|(_, p)| p.gone_at(true));
        let at = lost.fold(at, Time::min);
        let first = [
            self.waiting.front().map(|w| w.0 + HOLD),
            self.passed_on.values().next().map(|p| p.gone_at(false)),
            self.not_yet.first().map(|n| n.since + MORE_PATIENCE),
        ];
        first.into_iter().flatten().fold(at, Time::min)
    }

    /// Does what the time asks for, makes everything safe on the disk, and only then hands over
    /// what has to go out.
    pub fn finish(&mut self, now: Time) -> Result<Vec<Out>> {
        self.follow_the_clock(now);
        while !self.waiting.is_empty() && self.can_place() {
            let (_, origin, request) = self.waiting.pop_front().expect("it isn't empty");
            self.place(now, origin, request);
        }

        let idle = now >= self.written + IDLE;
        self.log.flush(idle)?;
        if idle {
            self.written = now;
        }

        let (last, half) = (self.log.last().1, self.more_than_half());
        if let Role::Leader(leader) = &self.role {
            let mut same: Vec<u64> = self.others().map(|i| leader.peers[i].same).collect();
            same.push(last);
            same.sort_unstable_by(|a, b| b.cmp(a));
            if same[half - 1] >= leader.start {
                self.commit = self.commit.max(same[half - 1]);
            }
        }
        while self.state().commit < self.commit {
            self.log.confirm();
            self.read();
        }
        self.answer_all(now)?;
        self.send_out(now)?;
        Ok(std::mem::take(&mut self.out))
    }

    fn follow_the_clock(&mut self, now: Time) {
        if !self.state().member {
            self.try_to_join(now);
        }
        if let Role::Leader(leader) = &self.role {
            if now >= self.agreed(leader).saturating_add(ALONE) && now >= leader.since + ALONE {
                self.follow(0);
                self.wait_for_leader(now);
            }
        } else if self.state().member && now >= self.election {
            if self.log.last() >= self.state().floor {
                self.ask_for_votes(now, true);
            } else {
                self.wait_for_leader(now); // it doesn't have enough for that yet
            }
        }

        while self.waiting.front().is_some_and(|w| now >= w.0 + HOLD) {
            let (_, origin, _) = self.waiting.pop_front().expect("it was there");
            self.out.push(Out::Answer(origin, Answer::Retry));
        }
        // When there is a leader in a newer term, one of an older term can't confirm anything new.
        // Without that, the request may still be on its way, but the leader won't take it when it is too old.
        let newer = self.leader.map_or(0, |_| self.state().term);
        let lost = self.passed_on.range(..=self.lost).filter(|(_, p)| now >= p.gone_at(true)).map(|(id, _)| *id);
        let mut gone: Vec<u64> = lost.collect();
        let old = self.passed_on.iter().take_while(|(_, p)| p.term < newer || now >= p.gone_at(false));
        gone.extend(old.map(|(id, _)| *id));
        for id in gone {
            if let Some(p) = self.passed_on.remove(&id) {
                self.out.push(Out::Answer(p.origin, Answer::Retry));
            }
        }
    }

    /// Answers the requests that are confirmed, and those that take too long.
    fn answer_all(&mut self, now: Time) -> Result<()> {
        let commit = self.state().commit;
        for NotYet { index, origin, since } in std::mem::take(&mut self.not_yet) {
            if index <= commit {
                let place = self.log.place(index)?;
                self.out.push(Out::Answer(origin, Answer::Value((index, place))));
            } else if now >= since + MORE_PATIENCE {
                self.out.push(Out::Answer(origin, Answer::Retry));
            } else {
                self.not_yet.push(NotYet { index, origin, since });
            }
        }

        let Role::Leader(leader) = &self.role else { return Ok(()) };
        let agreed = self.agreed(leader);
        let mut answers = Vec::new();
        let Role::Leader(leader) = &mut self.role else { return Ok(()) };
        while let Some(w) = leader.writes.front() {
            let is_done = w.index <= commit;
            if !is_done && now < w.since + PATIENCE {
                break;
            }
            answers.push((w.who, if is_done { Answer::Ok(w.n) } else { Answer::Retry }));
            leader.writes.pop_front();
        }
        while let Some(r) = leader.reads.front() {
            let is_done = leader.read > 0 && agreed > r.at;
            if !is_done && now < r.at + PATIENCE {
                break;
            }
            let r = leader.reads.pop_front().expect("it was there");
            answers.push((r.who, if is_done { r.result } else { Answer::Retry }));
            leader.read = leader.read.saturating_sub(1);
        }
        answers.into_iter().for_each(|(who, answer)| self.answer(who, answer));
        Ok(())
    }
}

/// `node 1 and node 2`
fn names(nodes: &[usize]) -> String {
    nodes.iter().map(|i| format!("node {i}")).collect::<Vec<_>>().join(" and ")
}

#[cfg(test)]
#[path = "raft_tests.rs"]
mod tests;
