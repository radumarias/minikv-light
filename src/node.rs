//! `minikv <dir> node ID LIST`: connections and threads around `raft.rs`.
//!
//! The main thread alone decides and writes to the disk. Everything reaches it as an `Event`.
//!
//! * Each connection that comes in has a thread that reads. If it is from a client, a second thread
//!   writes the answers, in the order of the lines. So a client that doesn't read stops only itself.
//! * For each other node there is a thread that connects to it and sends. Nothing but signs of life
//!   comes back there, because the other node answers on its own connection.

use crate::log::{Found, Log, Values};
use crate::raft::{Answer, Message, Out, Raft, Request, Time};
use crate::store::{Change, Doing, Result, Trouble, MAX_KEY, MAX_VALUE};
use crate::{clock, net, wire, Line};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io::{self, BufReader, BufWriter, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

/// How a node begins when it talks to another one. No line of a client begins like that.
const HELLO: &[u8; 8] = b"\0minikv1";

/// Clients beyond this many are turned away.
const MAX_CLIENTS: usize = 1000;
/// A client may have so many lines, or bytes of lines, on their way. Then it isn't read any further.
const MAX_LINES: usize = 1000;
const MAX_BYTES: usize = MAX_VALUE;
/// The longest line that can be right, without its line break: a `swap`.
const MAX_LINE: usize = "swap ".len() + MAX_KEY + " ".len() + MAX_VALUE + " ".len() + MAX_VALUE;
/// What may wait to be sent to another node.
const MAX_QUEUE: usize = 64 << 20;
/// The disk is written after about so many bytes of work, or so many events.
const MAX_BATCH: usize = 4 << 20;
const MAX_EVENTS: usize = 10_000;

const SIGN_OF_LIFE: Duration = Duration::from_millis(300);
const LINK_IS_DEAD: Duration = Duration::from_millis(2500);

enum Event {
    /// The other node connected with this connection.
    Hello(usize, u64),
    Message(usize, u64, u64, Message),
    /// The connection to another node is there, or gone.
    Link(usize, bool),
    Open(u64, Sender<Reply>),
    Closed(u64),
    /// The connection, the number of the line, and what it asks for.
    Request(u64, u64, Request),
    Trouble(Trouble),
}

enum Reply {
    Answer(u64, Answer<Found>),
    Wrong(u64, String),
    /// So many lines came, and no more will.
    End(u64),
}

struct Shared {
    me: usize,
    nodes: usize,
    list: String,
    events: Sender<Event>,
    values: Values,
    tell: Teller,
    connections: AtomicUsize,
}

/// Runs until something is wrong with the node itself.
pub fn run(dir: &Path, me: usize, list: &str) -> Result<()> {
    let start = Instant::now();
    let now = || start.elapsed().as_micros() as Time + 1_000_000;
    let random = || RandomState::new().hash_one(0) | 1;
    let nodes: Vec<&str> = list.split(',').collect();

    net::allow_many_files();
    let log = Log::open(dir, me, list, random())?;
    let listener =
        TcpListener::bind(nodes[me]).map_err(|e| Trouble(format!("node {me} can't listen on {}: {e}", nodes[me])))?;
    let (events, incoming) = channel();
    let shared = Arc::new(Shared {
        me,
        nodes: nodes.len(),
        list: list.into(),
        events,
        values: log.values(),
        tell: Teller::start(me),
        connections: AtomicUsize::new(0),
    });
    shared.tell.say(format!("ready on {}", nodes[me]));

    let links: Vec<Arc<Link>> = (0..nodes.len()).map(|to| Link::start(&shared, to, nodes[to])).collect();
    let mut raft = Raft::new(log, nodes.len(), random(), now());
    let accepts = shared.clone();
    spawn("accept", move || accept(&listener, &accepts)).doing("start a thread for", dir)?;

    let mut clients: HashMap<u64, Sender<Reply>> = HashMap::new();
    let mut newest = vec![0; nodes.len()];
    loop {
        let wait = Duration::from_micros(raft.wake_at().saturating_sub(now()));
        let mut event = match incoming.recv_timeout(wait) {
            Err(RecvTimeoutError::Timeout) => None,
            other => Some(other.expect("`shared` holds a sender")),
        };
        raft.set_wall_clock(clock::now());
        let mut count = 0;
        while let Some(e) = event {
            match e {
                Event::Hello(from, connection) => {
                    newest[from] = connection.max(newest[from]);
                    raft.new_way(from);
                }
                Event::Message(from, connection, group, message) => {
                    // What is left in an older connection isn't true any more.
                    if connection == newest[from] {
                        raft.message(now(), from, group, message)?;
                    }
                }
                Event::Link(node, up) => raft.link(node, up),
                Event::Open(connection, replies) => drop(clients.insert(connection, replies)),
                Event::Closed(connection) => drop(clients.remove(&connection)),
                Event::Request(connection, line, request) => raft.request(now(), (connection, line), request),
                Event::Trouble(trouble) => return Err(trouble),
            }
            count += 1;
            if count >= MAX_EVENTS || raft.log().work() >= MAX_BATCH {
                break;
            }
            event = incoming.try_recv().ok();
        }
        for out in raft.finish(now())? {
            match out {
                Out::Send(to, message) => links[to].send(wire::encode(raft.log().group(), &message)),
                Out::Answer((connection, line), answer) => {
                    if let Some(client) = clients.get(&connection) {
                        let _ = client.send(Reply::Answer(line, answer)); // it may be gone already
                    }
                }
                Out::Tell(text) => shared.tell.say(text),
            }
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().name(name.into()).stack_size(256 << 10).spawn(work).map(drop)
}

/// Says things on stderr, but the same not again within a minute, and never waits for whoever reads that.
struct Teller(SyncSender<String>);

impl Teller {
    fn start(me: usize) -> Teller {
        let (send, receive) = sync_channel::<String>(100);
        let say = move || {
            let mut said: HashMap<String, Instant> = HashMap::new();
            for text in receive {
                said.retain(|_, at| at.elapsed() < Duration::from_secs(60));
                said.entry(text).or_insert_with_key(|text| {
                    let _ = writeln!(io::stderr(), "minikv: node {me}: {text}");
                    Instant::now()
                });
            }
        };
        let _ = spawn("tell", say);
        Teller(send)
    }

    fn say(&self, text: String) {
        let _ = self.0.try_send(text);
    }
}

// To the other nodes.

struct Link {
    queue: Sender<Vec<u8>>,
    /// How many bytes wait in it.
    waiting: AtomicUsize,
    up: AtomicBool,
}

impl Link {
    fn start(shared: &Arc<Shared>, to: usize, address: &str) -> Arc<Link> {
        let (queue, messages) = channel();
        let link = Arc::new(Link { queue, waiting: AtomicUsize::new(0), up: AtomicBool::new(false) });
        if to != shared.me {
            let (link, shared, address) = (link.clone(), shared.clone(), address.to_string());
            let work = move || loop {
                if let Some(stream) = connect(&shared, to, &address) {
                    while let Ok(old) = messages.try_recv() {
                        link.waiting.fetch_sub(old.len(), SeqCst);
                    }
                    link.up.store(true, SeqCst);
                    let _ = shared.events.send(Event::Link(to, true));
                    link.serve(&messages, &stream);
                    link.up.store(false, SeqCst);
                    let _ = shared.events.send(Event::Link(to, false));
                }
                sleep(Duration::from_millis(200));
            };
            spawn("link", work).expect("there is room for a few threads");
        }
        link
    }

    /// The message may get lost, and then the nodes ask again or wait in vain.
    fn send(&self, message: Vec<u8>) {
        if self.up.load(SeqCst) && self.waiting.load(SeqCst) + message.len() <= MAX_QUEUE {
            self.waiting.fetch_add(message.len(), SeqCst);
            let _ = self.queue.send(message);
        }
    }

    /// Sends until the connection breaks.
    fn serve(&self, messages: &Receiver<Vec<u8>>, mut stream: &TcpStream) {
        // The other side lets hear from it when something reaches it. If not, the connection is dead,
        // and the system could take very long to notice that.
        let Ok(back) = stream.try_clone() else { return };
        let listen = move || {
            while matches!(read_some(&back, &mut [0; 64]), Ok(1..)) {}
            let _ = back.shutdown(Shutdown::Both);
        };
        if stream.set_read_timeout(Some(LINK_IS_DEAD)).is_err() || spawn("signs", listen).is_err() {
            return;
        }
        loop {
            let sent = match messages.recv_timeout(SIGN_OF_LIFE) {
                Ok(message) => {
                    self.waiting.fetch_sub(message.len(), SeqCst);
                    stream.write_all(&message)
                }
                Err(_) => stream.write_all(&wire::EMPTY),
            };
            if sent.is_err() {
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
        }
    }
}

/// Connects to another node and makes sure that it is the right one.
fn connect(shared: &Shared, to: usize, address: &str) -> Option<TcpStream> {
    let timeout = Duration::from_secs(1);
    let mut stream = address.to_socket_addrs().ok()?.find_map(|a| TcpStream::connect_timeout(&a, timeout).ok())?;
    stream.set_nodelay(true).ok()?;
    stream.set_read_timeout(Some(LINK_IS_DEAD)).ok()?;
    let mut hello = HELLO.to_vec();
    hello.extend([shared.me as u8, to as u8, shared.list.len() as u8, (shared.list.len() >> 8) as u8]);
    hello.extend(shared.list.as_bytes());
    stream.write_all(&hello).ok()?;
    let mut answer = [0];
    stream.read_exact(&mut answer).ok()?;
    if answer != *b"y" {
        shared.tell.say(format!("what answers at {address} isn't node {to} with the same list of addresses"));
        sleep(timeout);
        return None;
    }
    Some(stream)
}

// From the other nodes and from clients.

/// Goes on when the program was stopped for a while and then goes on too.
fn read_some(mut stream: &TcpStream, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match stream.read(buf) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            other => return other,
        }
    }
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>) {
    let mut connection = 0;
    loop {
        connection += 1;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                // There may be too many open files, or the client is gone already.
                Err(_) => sleep(Duration::from_millis(20)),
            }
        };
        let shared = shared.clone();
        // If there are too many already, only another node gets in.
        let full = shared.connections.fetch_add(1, SeqCst) >= MAX_CLIENTS;
        let counter = shared.clone();
        let serve = move || {
            let _ = serve(stream, connection, full, &shared);
            shared.connections.fetch_sub(1, SeqCst);
        };
        if spawn("connection", serve).is_err() {
            counter.connections.fetch_sub(1, SeqCst);
        }
    }
}

fn serve(stream: TcpStream, connection: u64, full: bool, shared: &Arc<Shared>) -> io::Result<()> {
    stream.set_nodelay(true)?;
    net::keep_alive(&stream);
    if full {
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
    }
    let mut start = Vec::new();
    while start.len() < HELLO.len() && HELLO.starts_with(&start) {
        let mut more = [0; HELLO.len()];
        let n = read_some(&stream, &mut more[start.len()..])?;
        if n == 0 {
            break;
        }
        let len = start.len();
        start.extend(&more[len..len + n]);
    }
    if start == HELLO {
        serve_node(&stream, connection, shared)
    } else if full {
        shared.tell.say(format!("there are more than {MAX_CLIENTS} connections, so new clients are turned away"));
        Ok(())
    } else {
        serve_client(stream, start, connection, shared)
    }
}

/// Lets the sender know from time to time that something has come.
struct Signs<'a> {
    stream: &'a TcpStream,
    last: Instant,
}

impl Read for Signs<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stream.read(buf)?;
        if self.last.elapsed() > SIGN_OF_LIFE / 2 {
            self.stream.write_all(b".")?;
            self.last = Instant::now();
        }
        Ok(n)
    }
}

fn serve_node(mut stream: &TcpStream, connection: u64, shared: &Shared) -> io::Result<()> {
    let dead = Some(2 * LINK_IS_DEAD);
    stream.set_read_timeout(dead)?;
    stream.set_write_timeout(dead)?;
    let mut front = [0; 4];
    stream.read_exact(&mut front)?;
    let [from, to, len @ ..] = front;
    let mut list = vec![0; u16::from_le_bytes(len) as usize];
    stream.read_exact(&mut list)?;
    let from = from as usize;
    if (to as usize, &list[..]) != (shared.me, shared.list.as_bytes()) || from == shared.me || from >= shared.nodes {
        shared.tell.say(format!("a node {from} with another list of addresses wants to connect to node {to} here"));
        return stream.write_all(b"n");
    }
    stream.write_all(b"y")?;
    let gone = |_| io::Error::from(ErrorKind::BrokenPipe);
    shared.events.send(Event::Hello(from, connection)).map_err(gone)?;
    let mut input = BufReader::with_capacity(1 << 16, Signs { stream, last: Instant::now() });
    loop {
        let message = wire::read(&mut input)?;
        if message.is_empty() {
            continue;
        }
        let (group, message) = wire::decode(&message).ok_or(ErrorKind::InvalidData)?;
        shared.events.send(Event::Message(from, connection, group, message)).map_err(gone)?;
    }
}

/// Counts the lines of a client that aren't answered yet.
#[derive(Default)]
struct OnTheirWay {
    state: Mutex<(VecDeque<usize>, usize, bool)>,
    less: Condvar,
}

impl OnTheirWay {
    /// Waits until there is room for one more line. False if the client is gone.
    fn add(&self, bytes: usize) -> bool {
        let mut state = self.state.lock().unwrap();
        loop {
            let (lines, sum, gone) = &mut *state;
            if *gone {
                return false;
            }
            if lines.is_empty() || lines.len() < MAX_LINES && *sum + bytes <= MAX_BYTES {
                lines.push_back(bytes);
                *sum += bytes;
                return true;
            }
            state = self.less.wait(state).unwrap();
        }
    }

    fn done(&self) {
        let mut state = self.state.lock().unwrap();
        state.1 -= state.0.pop_front().unwrap_or(0);
        self.less.notify_one();
    }

    fn gone(&self) {
        self.state.lock().unwrap().2 = true;
        self.less.notify_one();
    }
}

fn serve_client(stream: TcpStream, start: Vec<u8>, connection: u64, shared: &Arc<Shared>) -> io::Result<()> {
    let stream = Arc::new(stream);
    let on_their_way = Arc::new(OnTheirWay::default());
    let (replies, from_all) = channel();
    let _ = shared.events.send(Event::Open(connection, replies.clone()));
    let writer = {
        let (stream, shared, on_their_way) = (stream.clone(), shared.clone(), on_their_way.clone());
        thread::Builder::new().name("answers".into()).stack_size(256 << 10).spawn(move || {
            let _ = answer_client(&stream, &from_all, &shared, &on_their_way);
            on_their_way.gone();
            let _ = stream.shutdown(Shutdown::Both);
        })
    };
    if let Ok(writer) = writer {
        let mut lines = 0;
        let each = |line: std::result::Result<&[u8], String>| {
            if !on_their_way.add(line.as_ref().map_or(0, |l| l.len())) {
                return false;
            }
            let _ = match line.and_then(parse) {
                Ok(request) => shared.events.send(Event::Request(connection, lines, request)).is_ok(),
                Err(what) => replies.send(Reply::Wrong(lines, what)).is_ok(),
            };
            lines += 1;
            true
        };
        read_lines(&stream, start, each);
        // The client may have said all that it wants to say, but still wait for the answers.
        let _ = replies.send(Reply::End(lines));
        let _ = writer.join();
    }
    let _ = shared.events.send(Event::Closed(connection));
    Ok(())
}

/// Calls `each` with every line, until it says false or no more come. What isn't followed by a line
/// break at the end may be cut short, so it doesn't count.
fn read_lines(stream: &TcpStream, mut buf: Vec<u8>, mut each: impl FnMut(std::result::Result<&[u8], String>) -> bool) {
    let mut seen = 0; // there is no line break in so many bytes of `buf`
    let mut too_long = false;
    let mut part = vec![0; 1 << 16];
    loop {
        let mut start = 0;
        while let Some(i) = buf[seen..].iter().position(|b| *b == b'\n') {
            let line = &buf[start..seen + i];
            let line = if too_long || line.len() > MAX_LINE { Err("it is too long".into()) } else { Ok(line) };
            too_long = false;
            if !each(line) {
                return;
            }
            seen += i + 1;
            start = seen;
        }
        buf.drain(..start);
        if buf.len() > MAX_LINE {
            too_long = true;
            buf.clear();
        }
        if buf.is_empty() && buf.capacity() > 1 << 17 {
            buf = Vec::new();
        }
        seen = buf.len();
        match read_some(stream, &mut part) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend(&part[..n]),
        }
    }
}

fn parse(line: &[u8]) -> std::result::Result<Request, String> {
    if let Some(key) = line.strip_prefix(b"get ") {
        if key.contains(&b' ') {
            return Err("there is a space in the key".into());
        }
        return crate::check_key(key).map(|()| Request::Get(key.into()));
    }
    if let Some(rest) = line.strip_prefix(b"swap ") {
        let mut parts = rest.splitn(3, |b| *b == b' ');
        let (Some(key), Some(old), Some(new)) = (parts.next(), parts.next(), parts.next()) else {
            return Err("it isn't `swap K OLD NEW`".into());
        };
        return crate::check_swap(key, old, new).map(|()| Request::Swap(key.into(), old.into(), new.into()));
    }
    if !line.starts_with(b"put ") && !line.starts_with(b"del ") {
        return Err("it isn't `put K V`, `put K V ttl SECONDS`, `swap K OLD NEW`, `del K` or `get K`".into());
    }
    match crate::parse(line)? {
        Line::Change(Change::Put(key, value)) => Ok(Request::Put(key.into(), value.into())),
        Line::Change(Change::PutFor(key, value, seconds)) => Ok(Request::PutFor(key.into(), value.into(), seconds)),
        Line::Change(Change::Del(key)) => Ok(Request::Del(key.into())),
        Line::Compact => unreachable!("it begins with put or del"),
    }
}

/// Writes the answers in the order of the lines.
fn answer_client(
    stream: &TcpStream,
    replies: &Receiver<Reply>,
    shared: &Shared,
    on_their_way: &OnTheirWay,
) -> io::Result<()> {
    let mut out = BufWriter::with_capacity(1 << 16, stream);
    let mut early: BTreeMap<u64, Reply> = BTreeMap::new();
    let (mut next, mut end) = (0, None);
    while end != Some(next) {
        let reply = match replies.try_recv() {
            Err(TryRecvError::Empty) => {
                out.flush()?;
                replies.recv().map_err(|_| ErrorKind::BrokenPipe)?
            }
            other => other.map_err(|_| ErrorKind::BrokenPipe)?,
        };
        match reply {
            Reply::End(lines) => end = Some(lines),
            Reply::Answer(line, _) | Reply::Wrong(line, _) => drop(early.insert(line, reply)),
        }
        while let Some(reply) = early.remove(&next) {
            match reply {
                Reply::Answer(_, Answer::Ok(n)) => writeln!(out, "ok {n}")?,
                Reply::Answer(_, Answer::Nothing) => out.write_all(b"none\n")?,
                Reply::Answer(_, Answer::No) => out.write_all(b"no\n")?,
                Reply::Answer(_, Answer::Retry) => out.write_all(b"retry\n")?,
                Reply::Answer(_, Answer::Value(found)) => {
                    let write = |_: &[u8], value: &[u8]| {
                        [b"value ", value, b"\n"].into_iter().try_for_each(|part| out.write_all(part))
                    };
                    match shared.values.at(found, write) {
                        Ok(written) => written?,
                        Err(trouble) => {
                            let _ = shared.events.send(Event::Trouble(trouble));
                            return Ok(());
                        }
                    }
                }
                Reply::Wrong(_, what) => writeln!(out, "error: {what}")?,
                Reply::End(_) => {}
            }
            on_their_way.done();
            next += 1;
        }
    }
    out.flush()
}
