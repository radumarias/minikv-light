//! How messages between nodes look as bytes: the length and the sum of what follows, the group
//! of the sender, a letter for the kind of message, and its parts. All numbers have 8 bytes.

use crate::crc;
use crate::log::{Entry, What, MAX_NODES};
use crate::raft::{Answer, Info, Message, Request};
use crate::store::{MAX_KEY, MAX_VALUE};
use std::io::{self, ErrorKind, Read};
use std::sync::Arc;

/// Longer than any message can be.
const MAX: usize = 4 << 20;

fn number(out: &mut Vec<u8>, n: u64) {
    out.extend(n.to_le_bytes());
}

fn bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    number(out, bytes.len() as u64);
    out.extend(bytes);
}

/// Takes the parts of a message off its front. None if it is cut short or makes no sense.
struct Parts<'a>(&'a [u8]);

impl<'a> Parts<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (first, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(first)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn yes(&mut self) -> Option<bool> {
        self.byte().map(|b| b == 1)
    }

    fn number(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap()))
    }

    fn bytes(&mut self, most: usize) -> Option<&'a [u8]> {
        let len = self.number().filter(|len| *len <= most as u64)?;
        self.take(len as usize)
    }

    fn key(&mut self) -> Option<&'a [u8]> {
        self.bytes(MAX_KEY).filter(|key| !key.is_empty())
    }

    fn known(&mut self) -> Option<[u64; MAX_NODES]> {
        let mut known = [0; MAX_NODES];
        for k in &mut known {
            *k = self.number()?;
        }
        Some(known)
    }
}

pub fn write_entry(out: &mut Vec<u8>, e: &Entry) {
    number(out, e.term);
    number(out, e.n);
    match e.what {
        What::Put(key, value) => {
            out.push(b'p');
            bytes(out, key);
            bytes(out, value);
        }
        What::PutUntil { key, value, time, end } => {
            out.push(b'u');
            bytes(out, key);
            bytes(out, value);
            number(out, time);
            number(out, end);
        }
        What::Time(time) => {
            out.push(b't');
            number(out, time);
        }
        What::Del(key) => {
            out.push(b'd');
            bytes(out, key);
        }
        What::Start(group) => {
            out.push(b's');
            bytes(out, group);
        }
    }
}

/// Takes an entry off the front. None if there is no more.
pub fn read_entry<'a>(from: &mut &'a [u8], index: u64) -> Option<Entry<'a>> {
    let mut parts = Parts(from);
    let (term, n) = (parts.number()?, parts.number()?);
    let what = match parts.byte()? {
        b'p' => What::Put(parts.key()?, parts.bytes(MAX_VALUE)?),
        b'u' => What::PutUntil {
            key: parts.key()?,
            value: parts.bytes(MAX_VALUE)?,
            time: parts.number()?,
            end: parts.number()?,
        },
        b't' => What::Time(parts.number()?),
        b'd' => What::Del(parts.key()?),
        b's' => What::Start(parts.bytes(8)?),
        _ => return None,
    };
    *from = parts.0;
    Some(Entry { index, term, n, what })
}

/// The message as it goes over the network.
pub fn encode(group: u64, message: &Message) -> Vec<u8> {
    let mut out = vec![0; 16];
    let o = &mut out;
    number(o, group);
    match message {
        Message::Join { folder, register } => {
            o.extend([b'J', *register as u8]);
            number(o, *folder);
        }
        Message::Info(Info { folder, term, last, known }) => {
            o.push(b'I');
            [folder, term, &last.0, &last.1].into_iter().chain(known).for_each(|n| number(o, *n));
        }
        Message::Vote { pre, term, last } => {
            o.extend([b'V', *pre as u8]);
            [*term, last.0, last.1].into_iter().for_each(|n| number(o, n));
        }
        Message::Voted { pre, term, yes } => {
            o.extend([b'v', *pre as u8, *yes as u8]);
            number(o, *term);
        }
        Message::Append { term, at, before, entries, commit, last, known } => {
            o.push(b'A');
            [term, at, &before.0, &before.1, commit, last].into_iter().chain(known).for_each(|n| number(o, *n));
            o.extend(&entries[..]);
        }
        Message::Appended { term, at, fits, index } => {
            o.extend([b'a', *fits as u8]);
            [*term, *at, *index].into_iter().for_each(|n| number(o, n));
        }
        Message::Pass { id, term, at, request } => {
            o.push(b'P');
            [*id, *term, *at].into_iter().for_each(|n| number(o, n));
            match request {
                Request::Put(key, value) => {
                    o.push(b'p');
                    bytes(o, key);
                    bytes(o, value);
                }
                Request::PutFor(key, value, seconds) => {
                    o.push(b'u');
                    bytes(o, key);
                    bytes(o, value);
                    number(o, *seconds);
                }
                Request::Swap(key, old, new) => {
                    o.push(b's');
                    [key, old, new].into_iter().for_each(|b| bytes(o, b));
                }
                Request::Del(key) => {
                    o.push(b'd');
                    bytes(o, key);
                }
                Request::Get(key) => {
                    o.push(b'g');
                    bytes(o, key);
                }
            }
        }
        Message::Passed { id, answer } => {
            o.push(b'p');
            number(o, *id);
            let (letter, n) = match answer {
                Answer::Ok(n) => (b'o', *n),
                Answer::Value(index) => (b'v', *index),
                Answer::Nothing => (b'n', 0),
                Answer::No => (b'x', 0),
                Answer::Retry => (b'r', 0),
            };
            o.push(letter);
            number(o, n);
        }
    }
    let (len, sum) = (out.len() as u64 - 16, crc::update(crc::START, &out[16..]));
    out[..8].copy_from_slice(&len.to_le_bytes());
    out[8..16].copy_from_slice(&sum.to_le_bytes());
    out
}

/// Only says that the sender is still there.
pub const EMPTY: [u8; 16] = [0; 16];

/// What `encode` made, without its first 16 bytes.
pub fn decode(message: &[u8]) -> Option<(u64, Message)> {
    let mut p = Parts(message);
    let group = p.number()?;
    let message = match p.byte()? {
        b'J' => Message::Join { register: p.yes()?, folder: p.number()? },
        b'I' => Message::Info(Info {
            folder: p.number()?,
            term: p.number()?,
            last: (p.number()?, p.number()?),
            known: p.known()?,
        }),
        b'V' => Message::Vote { pre: p.yes()?, term: p.number()?, last: (p.number()?, p.number()?) },
        b'v' => Message::Voted { pre: p.yes()?, yes: p.yes()?, term: p.number()? },
        b'A' => {
            let (term, at, before) = (p.number()?, p.number()?, (p.number()?, p.number()?));
            let (commit, last, known) = (p.number()?, p.number()?, p.known()?);
            let entries = Arc::new(std::mem::take(&mut p.0).to_vec());
            let mut rest = &entries[..];
            while read_entry(&mut rest, 0).is_some() {}
            if !rest.is_empty() {
                return None;
            }
            Message::Append { term, at, before, entries, commit, last, known }
        }
        b'a' => Message::Appended { fits: p.yes()?, term: p.number()?, at: p.number()?, index: p.number()? },
        b'P' => {
            let (id, term, at) = (p.number()?, p.number()?, p.number()?);
            let request = match p.byte()? {
                b'p' => Request::Put(p.key()?.into(), p.bytes(MAX_VALUE)?.into()),
                b'u' => Request::PutFor(p.key()?.into(), p.bytes(MAX_VALUE)?.into(), p.number()?),
                b's' => {
                    let (key, old) = (p.key()?.into(), p.bytes(MAX_VALUE)?.into());
                    Request::Swap(key, old, p.bytes(MAX_VALUE)?.into())
                }
                b'd' => Request::Del(p.key()?.into()),
                b'g' => Request::Get(p.key()?.into()),
                _ => return None,
            };
            Message::Pass { id, term, at, request }
        }
        b'p' => {
            let (id, letter, n) = (p.number()?, p.byte()?, p.number()?);
            let answer = match letter {
                b'o' => Answer::Ok(n),
                b'v' => Answer::Value(n),
                b'n' => Answer::Nothing,
                b'x' => Answer::No,
                b'r' => Answer::Retry,
                _ => return None,
            };
            Message::Passed { id, answer }
        }
        _ => return None,
    };
    p.0.is_empty().then_some((group, message))
}

/// Reads one message without its first 16 bytes. An empty one only says that the sender is there.
pub fn read(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut front = [0; 16];
    from.read_exact(&mut front)?;
    let (len, sum) = front.split_at(8);
    let len = u64::from_le_bytes(len.try_into().unwrap());
    if len > MAX as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut message = Vec::new();
    from.take(len).read_to_end(&mut message)?;
    if message.len() as u64 != len || len > 0 && crc::update(crc::START, &message).to_le_bytes() != sum {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comes_out_as_it_went_in() {
        let mut entries = Vec::new();
        let long = vec![7; MAX_VALUE];
        for (i, what) in [
            What::Put(b"k", b""),
            What::Start(b"12345678"),
            What::Del(&[1; MAX_KEY]),
            What::Put(b"a b", &long),
            What::PutUntil { key: b"k", value: &long, time: 1, end: 2 },
            What::Time(3),
        ]
        .into_iter()
        .enumerate()
        {
            write_entry(&mut entries, &Entry { index: 0, term: 5, n: i as u64, what });
        }
        let known = std::array::from_fn(|i| i as u64);
        let messages = [
            Message::Join { folder: 1, register: true },
            Message::Info(Info { folder: 1, term: 2, last: (3, 4), known }),
            Message::Vote { pre: true, term: 1, last: (2, 3) },
            Message::Voted { pre: false, term: 1, yes: true },
            Message::Append { term: 1, at: 2, before: (3, 4), entries: Arc::new(entries), commit: 5, last: 6, known },
            Message::Appended { term: 1, at: 2, fits: false, index: 3 },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::Put(b"k".into(), long.clone()) },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::Swap(vec![1; MAX_KEY], long.clone(), long) },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::Swap(b"k".into(), vec![], b" x".into()) },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::PutFor(b"k".into(), b"v".into(), 9) },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::Del(b"k".into()) },
            Message::Pass { id: 1, term: 2, at: 3, request: Request::Get(b"k".into()) },
            Message::Passed { id: 1, answer: Answer::Ok(2) },
            Message::Passed { id: 1, answer: Answer::Value(2) },
            Message::Passed { id: 1, answer: Answer::Nothing },
            Message::Passed { id: 1, answer: Answer::No },
            Message::Passed { id: 1, answer: Answer::Retry },
        ];
        for message in messages {
            let bytes = encode(9, &message);
            let body = read(&mut &bytes[..]).unwrap();
            assert!(decode(&body) == Some((9, message)));
            // Whatever is cut off or changed, it is no message, and nothing panics.
            for cut in (0..body.len()).rev().take(20).chain(0..body.len().min(150)) {
                assert!(decode(&body[..cut]).is_none_or(|(_, m)| matches!(m, Message::Append { .. })));
                assert!(read(&mut &bytes[..cut]).is_err());
                let mut bad = bytes.clone();
                bad[cut + 16] ^= 1;
                assert!(read(&mut &bad[..]).is_err());
                let _ = decode(&bad[16..]);
            }
        }
        assert!(read(&mut &EMPTY[..]).unwrap().is_empty());
        assert!(read(&mut &[255; 100][..]).is_err());
    }
}
