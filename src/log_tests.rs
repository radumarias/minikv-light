use super::*;
use rand::{rngs::StdRng, Rng, SeedableRng};

const LIST: &str = "a:1,b:1,c:1";

fn temp() -> tempfile::TempDir {
    tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap()
}

/// What an entry holds: term, N, key and value. Without a value it takes the key away.
type Full = (u64, u64, Vec<u8>, Option<Vec<u8>>);

fn entries(log: &Log, from: u64, most: u64) -> Vec<Full> {
    let mut all = Vec::new();
    if from <= log.last().1 {
        log.read(from, most, |e| {
            assert_eq!(e.index, from + all.len() as u64);
            let (key, value) = match e.what {
                What::Put(k, v) => (k, Some(v.to_vec())),
                What::Del(k) | What::Start(k) => (k, None),
            };
            all.push((e.term, e.n, key.to_vec(), value));
        })
        .unwrap();
    }
    all
}

/// Adds, replaces, confirms, and stops at any time. The log always holds what a plain list holds.
#[test]
fn like_a_list() {
    for seed in 0..60 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = temp();
        let mut log = Log::open(dir.path(), 1, LIST, 77).unwrap();
        let (mut now, mut safe): (Vec<Full>, Vec<Full>) = (vec![], vec![]);
        let (mut commit, mut safe_commit, mut term) = (0, 0, 1);
        for _ in 0..150 {
            match rng.random_range(0..10) {
                0..=4 => {
                    if rng.random_ratio(1, 4) && now.len() as u64 > commit {
                        now.truncate(rng.random_range(commit..now.len() as u64) as usize);
                        term += 1;
                    }
                    for _ in 0..rng.random_range(1..60) {
                        let key = vec![rng.random_range(b'a'..b'f')];
                        let value = rng.random_ratio(3, 4).then(|| vec![rng.random(); rng.random_range(0..300)]);
                        let n = now.last().map_or(0, |e| e.1) + 1;
                        let what = value.as_ref().map_or(What::Del(&key), |v| What::Put(&key, v));
                        let index = now.len() as u64 + 1;
                        if index == log.last().1 + 1 {
                            assert_eq!(log.add(term, what), (index, n));
                        } else {
                            log.put(Entry { index, term, n, what });
                        }
                        now.push((term, n, key, value));
                    }
                }
                5 | 6 => {
                    let state = log.state_mut();
                    (state.term, state.floor) = (term, (term, 3));
                    log.flush(rng.random()).unwrap();
                    safe = now.clone();
                    safe_commit = safe_commit.max(log.saved.commit);
                    let more = rng.random_range(0..=now.len() as u64 - commit);
                    (0..more).for_each(|_| log.confirm());
                    commit += more;
                }
                7 => {
                    drop(log); // what wasn't flushed is gone
                    log = Log::open(dir.path(), 1, LIST, 78).unwrap();
                    assert_eq!((log.state().folder, log.state().commit), (77, safe_commit));
                    (now, commit) = (safe.clone(), safe_commit);
                }
                _ => {
                    log.flush(true).unwrap();
                    (safe, safe_commit) = (now.clone(), commit);
                    let from = rng.random_range(1..=now.len() as u64 + 1);
                    let some = entries(&log, from, rng.random_range(0..20_000));
                    assert!(some.len() >= 1.min(now.len() + 1 - from as usize));
                    assert!(some[..] == now[from as usize - 1..][..some.len()]);
                    assert!(entries(&log, from, u64::MAX) == now[from as usize - 1..]);
                    let term = if from > 1 { now[from as usize - 2].0 } else { 0 };
                    assert_eq!(log.term_at(from - 1).unwrap(), term);
                }
            }
            // What a key holds after the last entry, wherever that is: in the file or not, confirmed or not.
            for key in b'a'..b'f' {
                let value = now.iter().rfind(|e| e.2 == [key]).and_then(|e| e.3.as_ref());
                assert_eq!(log.known.newest(&[key]).map(|n| n.1), value.map(|v| v.len()));
                if let Some(value) = value {
                    let other: Vec<u8> = value.iter().map(|b| b ^ 1).collect();
                    assert!(log.holds(&[key], value).unwrap());
                    assert!(value.is_empty() || !log.holds(&[key], &other).unwrap());
                    assert!(!log.holds(&[key], &[&value[..], b"x"].concat()).unwrap());
                } else {
                    assert!(!log.holds(&[key], b"").unwrap());
                }
            }
            assert!(log.known.changing.len() == log.known.coming.len());
            assert_eq!(log.last(), (now.last().map_or(0, |e| e.0), now.len() as u64));
        }
        log.flush(true).unwrap();
        let mut keys = BTreeMap::new();
        for (_, _, key, value) in &now[..commit as usize] {
            match value {
                Some(value) => drop(keys.insert(key.clone(), value.clone())),
                None => drop(keys.remove(key)),
            }
        }
        assert!(Stopped::open(dir.path()).is_err()); // it still runs
        drop(log);
        let stopped = Stopped::open(dir.path()).unwrap();
        let mut found = BTreeMap::new();
        let each = |k: &[u8], v: &[u8]| {
            found.insert(k.to_vec(), v.to_vec());
            Ok::<_, Trouble>(())
        };
        stopped.each(each).unwrap();
        assert!(found == keys);
        for key in b'a'..b'f' {
            assert_eq!(stopped.get(&[key]).unwrap().as_ref(), keys.get(&vec![key]));
        }
    }
}

/// A small log in which an entry was replaced, and some are confirmed.
fn small() -> tempfile::TempDir {
    let dir = temp();
    let mut log = Log::open(dir.path(), 0, LIST, 5).unwrap();
    log.add(1, What::Start(b"12345678"));
    log.add(1, What::Put(b"milk", b"2"));
    log.flush(true).unwrap();
    log.confirm();
    log.add(1, What::Put(b"bread", b"1"));
    log.flush(true).unwrap();
    log.put(Entry { index: 2, term: 2, n: 1, what: What::Put(b"milk", b"3") });
    log.confirm();
    log.flush(true).unwrap();
    dir
}

#[test]
fn damage_is_noticed() {
    let dir = small();
    let path = dir.path().join(NODE_NAME);
    let good = fs::read(&path).unwrap();
    let stopped = Stopped::open(dir.path()).unwrap();
    assert_eq!((stopped.get(b"milk").unwrap(), stopped.get(b"bread").unwrap()), (Some(b"3".to_vec()), None));
    let is_noticed = |bytes: &[u8], what: &str| {
        fs::write(&path, bytes).unwrap();
        assert!(Stopped::open(dir.path()).is_err() && Log::open(dir.path(), 0, LIST, 5).is_err(), "{what}");
        assert!(fs::read(&path).unwrap() == bytes, "changed: {what}");
    };
    for i in (0..60).chain(4090..4150).chain(8192..good.len()) {
        // One changed bit of the newer slot could be a slot that was cut, but not this one.
        let mut bad = good.clone();
        bad[i] ^= 85;
        is_noticed(&bad, &format!("byte {i}"));
    }
    for len in (0..good.len()).step_by(97).chain(good.len() - 50..good.len()) {
        is_noticed(&good[..len], &format!("cut to {len}"));
    }
}

/// A value that has changed while the node runs is found when somebody asks for it.
#[test]
fn damage_is_noticed_while_it_runs() {
    let dir = small();
    let path = dir.path().join(NODE_NAME);
    let mut log = Log::open(dir.path(), 0, LIST, 5).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    let at = bytes.windows(4).rposition(|b| b == b"milk").unwrap();
    bytes[at + 4 + NODE_FRONT] ^= 1;
    fs::write(&path, &bytes).unwrap();
    assert!(log.values().at(log.get(b"milk").unwrap(), |_, _| ()).is_err());
    assert!(log.holds(b"milk", b"3").is_err() && log.holds(b"milk", b"2").is_err());
    assert!(log.read(1, u64::MAX, |_| ()).is_err());
    // And it isn't written to a file that nobody will find again.
    fs::rename(&path, dir.path().join("other")).unwrap();
    log.add(3, What::Del(b"milk"));
    assert!(log.flush(false).is_err());
}

#[test]
fn a_folder_has_one_owner() {
    let dir = small();
    let open = |me, list| Log::open(dir.path(), me, list, 5).err().map(|e| e.0);
    assert!(open(1, LIST).unwrap().contains("belongs to node 0 of a:1,b:1,c:1, not to node 1"));
    assert!(open(0, "a:1,c:1,b:1").is_some() && open(0, "a:1,b:1").is_some());
    let log = Log::open(dir.path(), 0, LIST, 5).unwrap();
    assert!(open(0, LIST).unwrap().contains("is running"));
    drop(log);
    assert!(open(0, LIST).is_none());
    // No other command writes there, and no node into an ordinary store.
    let refused = store::Writer::open(dir.path()).err().unwrap();
    assert!(refused.0.contains("belongs to a node"));
    let dir = temp();
    store::Writer::open(dir.path()).unwrap();
    assert!(Log::open(dir.path(), 0, LIST, 5).err().unwrap().0.contains("ordinary store"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// The disk may fail at each step, or the program be stopped there.
#[test]
fn every_step_may_fail() {
    use crate::disk::trace;
    for fail_at in 0.. {
        let dir = temp();
        trace::start(Some(fail_at));
        let result = Log::open(dir.path(), 0, LIST, 5).and_then(|mut log| {
            log.add(1, What::Put(b"a", b"1"));
            log.flush(true)?;
            log.confirm();
            log.add(1, What::Put(b"b", b"1"));
            log.flush(true)
        });
        let steps = trace::steps().len();
        trace::start(None);
        assert_eq!(result.is_err(), fail_at < steps);
        let log = Log::open(dir.path(), 0, LIST, 5).unwrap();
        assert!(log.last().1 <= 2 && log.state().commit <= 1);
        if result.is_ok() {
            assert_eq!(log.last(), (1, 2));
            assert!(steps > 10);
            break;
        }
    }
}
