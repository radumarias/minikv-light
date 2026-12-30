use super::*;
use crate::disk::trace::{self, Step};
use proptest::prelude::*;
use rand::{rngs::StdRng, Rng, SeedableRng};
use tempfile::TempDir;

/// The number of the last write, and everything in the store.
type State = (u64, BTreeMap<Vec<u8>, Vec<u8>>);

#[derive(Clone, Debug)]
enum Op {
    Put(Vec<u8>, Vec<u8>),
    PutFor(Vec<u8>, Vec<u8>, u64),
    Del(Vec<u8>),
}

#[derive(Clone, Debug)]
enum Task {
    Write(Vec<Op>),
    Compact,
}

/// In memory where possible: these tests make thousands of stores.
fn temp() -> TempDir {
    tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir()).unwrap()
}

fn state(dir: &Path) -> Result<State> {
    let scan = scan(dir)?;
    let mut all = BTreeMap::new();
    scan.each(Part::ALL, |k, v| {
        all.insert(k.to_vec(), v.to_vec());
        Ok::<_, Trouble>(())
    })?;
    Ok((scan.data.map_or(0, |d| d.head.n), all))
}

fn changes(ops: &[Op]) -> Vec<Change<'_>> {
    ops.iter()
        .map(|op| match op {
            Op::Put(k, v) => Change::Put(k, v),
            Op::PutFor(k, v, seconds) => Change::PutFor(k, v, *seconds),
            Op::Del(k) => Change::Del(k),
        })
        .collect()
}

fn carry_out(w: &mut Writer, step: &Task) -> Result<u64> {
    match step {
        Task::Write(ops) => w.change(changes(ops)),
        Task::Compact => w.compact(),
    }
}

fn expected(before: &State, step: &Task) -> State {
    let (mut n, mut all) = before.clone();
    if let Task::Write(ops) = step {
        for op in ops {
            n += 1;
            match op {
                Op::Put(k, v) | Op::PutFor(k, v, _) => drop(all.insert(k.clone(), v.clone())),
                Op::Del(k) => drop(all.remove(k)),
            }
        }
    }
    (n, all)
}

fn random_task(rng: &mut StdRng) -> Task {
    if rng.random_ratio(1, 5) {
        return Task::Compact;
    }
    let ops = (0..rng.random_range(1..4)).map(|_| {
        let key = vec![rng.random_range(b'a'..b'f')];
        if rng.random_ratio(1, 4) {
            return Op::Del(key);
        }
        let len = if rng.random_ratio(1, 10) { rng.random_range(0..9000) } else { rng.random_range(0..20) };
        let value = (0..len).map(|_| rng.random()).collect();
        if rng.random_ratio(1, 3) {
            return Op::PutFor(key, value, MAX_SECONDS);
        }
        Op::Put(key, value)
    });
    Task::Write(ops.collect())
}

#[test]
fn power_goes_at_any_moment() {
    let (mut cut_slots, mut kept, mut lost, mut tidied) = (0, 0, 0, 0);
    for seed in 0..100 {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut dir = temp();
        for _ in 0..40 {
            // What is in the folder here is safe: nothing yet, or what the last cut left.
            let main = dir.path().join(NAME);
            let main = fs::metadata(&main).ok().map(|m| (m.ino(), fs::read(&main).unwrap()));
            let folder = fs::metadata(dir.path()).unwrap().ino();

            // The state before, and after each task, with the step at which it was confirmed.
            let mut states = vec![(0, state(dir.path()).unwrap())];
            trace::start(None);
            let mut w = Writer::open(dir.path()).unwrap();
            for _ in 0..rng.random_range(1..4) {
                let task = random_task(&mut rng);
                let after = expected(&states.last().unwrap().1, &task);
                let step = trace::steps().len();
                assert_eq!(carry_out(&mut w, &task).unwrap(), after.0);
                let renamed = trace::steps()[step..].iter().any(|(_, s)| matches!(s, Step::Rename(..)));
                tidied += (renamed && matches!(task, Task::Write(_))) as u32;
                states.push((trace::steps().len(), after));
            }
            let steps = trace::steps();
            assert_eq!(state(dir.path()).unwrap(), states.last().unwrap().1);

            let cut = rng.random_range(0..=steps.len());
            let next = temp();
            image(&mut rng, &steps[..cut], main, folder, next.path());
            let found = match state(next.path()) {
                Ok(found) => found,
                Err(e) => panic!("seed {seed}, cut before {cut}, {steps:?}: {e:?}"),
            };
            // The last confirmed state, or the one that was being made.
            let last = states.iter().rposition(|(step, _)| *step <= cut).unwrap();
            let coming = states.get(last + 1);
            let is_coming = coming.is_some_and(|(_, s)| *s == found);
            assert!(states[last].1 == found || is_coming, "seed {seed}, cut before {cut}: {found:?}");
            if coming.is_some() {
                if is_coming {
                    kept += 1
                } else {
                    lost += 1
                }
            }
            cut_slots += Data::open(next.path(), false, |_, _| {}).unwrap().is_some_and(|d| d.cut) as u32;
            dir = next;
        }
    }
    assert!(cut_slots > 100 && kept > 500 && lost > 500, "{cut_slots} {kept} {lost}");
    assert!(tidied > 500, "{tidied}");
}

/// What may be on the disk when the power goes after these steps: of all that wasn't
/// synced any part may be there. Of 512 bytes the front may be new and the rest old.
fn image(rng: &mut StdRng, steps: &[(u64, Step)], main: Option<(u64, Vec<u8>)>, folder: u64, to: &Path) {
    let mut names: BTreeMap<String, u64> = main.iter().map(|m| (NAME.into(), m.0)).collect();
    let mut files = BTreeMap::from_iter(main);
    for (i, (inode, step)) in steps.iter().enumerate() {
        let of = if matches!(step, Step::Rename(..) | Step::Link(_)) { folder } else { *inode };
        let safe = steps[i..].iter().any(|(f, s)| *f == of && matches!(s, Step::Sync));
        let file = files.entry(*inode).or_default();
        match step {
            Step::Create(name) => {
                file.clear(); // the number may have been that of an older file
                names.insert(name.clone(), *inode);
            }
            Step::SetLen(len) if safe || rng.random() => file.resize(*len as usize, 0),
            Step::Write(at, bytes) => {
                for (part, bytes) in bytes.chunks(512).enumerate() {
                    let len =
                        if safe || rng.random_ratio(1, 3) { bytes.len() } else { rng.random_range(0..=bytes.len()) };
                    let at = *at as usize + part * 512;
                    if len > 0 {
                        file.resize(file.len().max(at + len), 0);
                        file[at..at + len].copy_from_slice(&bytes[..len]);
                    }
                }
            }
            Step::Rename(from, to) if safe || rng.random() => {
                names.remove(from);
                names.insert(to.clone(), *inode);
            }
            Step::Link(name) if safe || rng.random() => drop(names.insert(name.clone(), *inode)),
            _ => {}
        }
    }
    for (name, inode) in names {
        fs::write(to.join(name), &files[&inode]).unwrap();
    }
}

#[test]
fn every_step_may_fail() {
    let ops = |v: &[u8]| Task::Write(vec![Op::Put(b"a".into(), v.into()), Op::Del(b"b".into())]);
    for step in [ops(b"2"), Task::Compact] {
        for fail_at in 0.. {
            let dir = temp();
            carry_out(&mut Writer::open(dir.path()).unwrap(), &ops(b"1")).unwrap();
            let before = state(dir.path()).unwrap();
            let after = expected(&before, &step);

            trace::start(Some(fail_at));
            let result = Writer::open(dir.path()).and_then(|mut w| carry_out(&mut w, &step));
            let steps = trace::steps().len();
            trace::start(None);
            let found = state(dir.path()).unwrap();
            if fail_at >= steps {
                assert_eq!((result.unwrap(), &found), (after.0, &after));
                assert!(fail_at >= 4);
                break;
            }
            assert!(found == before || found == after);
            assert!(result.is_err() || found == after);
            assert!(!dir.path().join(UNFINISHED).exists());

            let more = ops(b"3");
            carry_out(&mut Writer::open(dir.path()).unwrap(), &more).unwrap();
            assert_eq!(state(dir.path()).unwrap(), expected(&found, &more));
        }
    }
}

#[test]
fn swap_does_all_or_nothing() {
    // The second store is just too big, so that the write makes it small as well.
    for size in [1, 200] {
        for fail_at in 0.. {
            let dir = temp();
            let mut w = Writer::open(dir.path()).unwrap();
            for i in 0..10 {
                let value = vec![i; size];
                w.change([Change::PutFor(b"a", &value, 1000), Change::Put(b"b", b"1")]).unwrap();
            }
            let before = state(dir.path()).unwrap();

            trace::start(Some(fail_at));
            let result = swap(dir.path(), b"a", &vec![9; size], b"new");
            let steps = trace::steps();
            trace::start(None);
            let found = state(dir.path()).unwrap();
            let after = expected(&before, &Task::Write(vec![Op::Put(b"a".into(), b"new".into())]));
            if fail_at >= steps.len() {
                assert_eq!((result.unwrap(), found), (Some(21), after));
                break;
            }
            assert!(found == after || found == before && result.is_err());
        }
    }
}

#[test]
fn swap_says_no() {
    let dir = temp();
    assert_eq!(swap(dir.path(), b"a", b"", b"1").unwrap(), None);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

    let start = 1_800_000_000_000;
    clock::SET.set(Some(start));
    Writer::open(dir.path()).unwrap().change([Change::PutFor(b"a", b"1", 5), Change::Put(b"b", b"2")]).unwrap();
    let bytes = fs::read(dir.path().join(NAME)).unwrap();
    trace::start(None);
    clock::SET.set(Some(start + 5000));
    for (key, old) in [(b"a", b"1"), (b"b", b"1"), (b"c", b"1")] {
        assert_eq!(swap(dir.path(), key, old, b"3").unwrap(), None);
    }
    // It writes nothing, but what it has seen is safe.
    assert!(trace::steps().iter().all(|(_, step)| matches!(step, Step::Sync)) && trace::steps().len() == 3);
    assert!(fs::read(dir.path().join(NAME)).unwrap() == bytes);
    // A moment before its end the key is still there, and then it stays.
    clock::SET.set(Some(start + 4999));
    assert_eq!(swap(dir.path(), b"a", b"1", b"3").unwrap(), Some(3));
    clock::SET.set(Some(start + 5000));
    assert_eq!(get(dir.path(), b"a").unwrap().unwrap(), b"3");
}

#[test]
fn making_a_store_may_fail_at_every_step() {
    for fail_at in 0.. {
        let top = temp();
        let dir = top.path().join("new/store");
        trace::start(Some(fail_at));
        let result = Writer::open(&dir);
        let steps = trace::steps().len();
        trace::start(None);
        assert_eq!(state(&dir).unwrap(), (0, BTreeMap::new()));
        assert_eq!(Writer::open(&dir).unwrap().change([Change::Del(b"x")]).unwrap(), 1);
        if fail_at >= steps {
            result.unwrap();
            break;
        }
        assert!(result.is_err());
    }
}

/// A store with two confirmed writes, and one with a compact before the last write.
/// Always the same bytes: by chance, a changed byte of the newer slot can be what stood
/// there before. That looks like a slot that was cut, and is read as such, rightly.
fn small_stores() -> [TempDir; 2] {
    clock::SET.set(Some(1_800_000_000_000));
    [false, true].map(|compact| {
        let dir = temp();
        let mut w = Writer::open(dir.path()).unwrap();
        w.change([Change::Put(b"milk", b"2")]).unwrap();
        w.change([Change::PutFor(b"bread", b"1", 9999), Change::Del(b"x"), Change::Put(b"milk", b"3")]).unwrap();
        if compact {
            w.compact().unwrap();
            w.change([Change::Put(b"eggs", b"12")]).unwrap();
        }
        dir
    })
}

fn assert_damaged(dir: &Path, bytes: &[u8], what: &str) {
    fs::write(dir.join(NAME), bytes).unwrap();
    assert!(state(dir).is_err(), "not noticed: {what}");
    assert!(Writer::open(dir).is_err(), "not noticed: {what}");
    assert!(fs::read(dir.join(NAME)).unwrap() == bytes, "changed: {what}");
}

#[test]
fn every_changed_byte_is_noticed() {
    for dir in small_stores() {
        let good = fs::read(dir.path().join(NAME)).unwrap();
        for i in 0..good.len() {
            let in_use = i >= LOG as usize || i % BASE < SLOT + 8;
            let bits = if in_use { &[1, 2, 4, 8, 16, 32, 64, 128, 255][..] } else { &[1] };
            for bit in bits {
                let mut bad = good.clone();
                bad[i] ^= bit;
                assert_damaged(dir.path(), &bad, &format!("byte {i} ^ {bit}"));
            }
        }
    }
}

#[test]
fn every_cut_and_every_hole_is_noticed() {
    for dir in small_stores() {
        let good = fs::read(dir.path().join(NAME)).unwrap();
        for len in 0..good.len() {
            if len < 64 || len % 97 == 0 || len > LOG as usize - 64 {
                assert_damaged(dir.path(), &good[..len], &format!("cut to {len}"));
            }
        }
        for start in (0..good.len()).step_by(16) {
            for len in [16, 40, 512, 4096] {
                let mut bad = good.clone();
                let end = good.len().min(start + len);
                bad[start..end].fill(0);
                if bad != good {
                    assert_damaged(dir.path(), &bad, &format!("zeros from {start} to {end}"));
                }
            }
        }
    }
}

#[test]
fn an_old_part_put_back_is_noticed() {
    let dir = temp();
    let path = dir.path().join(NAME);
    let mut w = Writer::open(dir.path()).unwrap();
    w.change([Change::Put(b"a", b"1")]).unwrap();
    let old = fs::read(&path).unwrap();
    w.compact().unwrap();
    w.change([Change::Put(b"a", b"2")]).unwrap();
    let mut mixed = fs::read(&path).unwrap();
    let log = LOG as usize;
    let len = (old.len() - log).min(mixed.len() - log);
    mixed[log..log + len].copy_from_slice(&old[log..log + len]);
    assert_damaged(dir.path(), &mixed, "an old log under a new start");
}

#[test]
fn a_file_of_the_user_with_our_name_stays() {
    let dir = temp();
    let path = dir.path().join(UNFINISHED);
    fs::write(&path, "my own notes").unwrap();
    assert!(Writer::open(dir.path()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"my own notes");
}

#[test]
fn compact_leaves_only_what_is_there() {
    let dir = temp();
    let mut w = Writer::open(dir.path()).unwrap();
    for i in 0..200u32 {
        w.change([Change::Put(b"a", &[7; 1000]), Change::Put(&i.to_le_bytes(), b""), Change::Del(&i.to_le_bytes())])
            .unwrap();
    }
    assert_eq!(w.compact().unwrap(), 600);
    assert_eq!(fs::metadata(dir.path().join(NAME)).unwrap().len(), LOG + (FRONT + 1 + 1000 + SUM) as u64);
    assert_eq!(state(dir.path()).unwrap(), (600, BTreeMap::from([(b"a".to_vec(), vec![7; 1000])])));
}

fn any_op() -> impl Strategy<Value = Op> {
    let key =
        prop_oneof![4 => prop::collection::vec(0u8..4, 1..3), 1 => prop::collection::vec(any::<u8>(), 1..=MAX_KEY)];
    let value = prop::collection::vec(any::<u8>(), 0..50);
    prop_oneof![
        2 => (key.clone(), value.clone()).prop_map(|(k, v)| Op::Put(k, v)),
        2 => (key.clone(), value, 1..9u64).prop_map(|(k, v, seconds)| Op::PutFor(k, v, seconds)),
        1 => key.prop_map(Op::Del)
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 200, failure_persistence: None, ..Default::default() })]

    /// Two writers take turns while the time runs, and the store always holds what a plain map holds.
    #[test]
    fn like_a_map(steps in prop::collection::vec(
        (any::<bool>(), 0..4000u64, prop_oneof![
            6 => prop::collection::vec(any_op(), 1..6).prop_map(Task::Write),
            1 => Just(Task::Compact),
        ]), 1..15))
    {
        let dir = temp();
        let mut writers = [Writer::open(dir.path()).unwrap(), Writer::open(dir.path()).unwrap()];
        let mut model = State::default();
        let mut ends = BTreeMap::new();
        let mut now = 1_800_000_000_000;
        for (second, wait, step) in steps {
            now += wait;
            clock::SET.set(Some(now));
            for (key, _) in ends.extract_if(.., |_, end| *end <= now) {
                model.1.remove(&key);
            }
            model = expected(&model, &step);
            if let Task::Write(ops) = &step {
                for op in ops {
                    match op {
                        Op::PutFor(k, _, seconds) => drop(ends.insert(k.clone(), now + seconds * 1000)),
                        Op::Put(k, _) | Op::Del(k) => drop(ends.remove(k)),
                    }
                }
            }
            prop_assert_eq!(carry_out(&mut writers[second as usize], &step).unwrap(), model.0);
            prop_assert_eq!(&state(dir.path()).unwrap(), &model);
        }
        for (key, value) in &model.1 {
            let found = get(dir.path(), key).unwrap();
            prop_assert_eq!(found.as_ref(), Some(value));
        }
    }
}

/// Another one may have been killed after its `compact` gave the new file its name,
/// but before that was safe. So a writer makes it safe before it says `ok`.
#[test]
fn a_writer_makes_the_name_safe() {
    let [dir, _] = small_stores();
    trace::start(None);
    Writer::open(dir.path()).unwrap().change([Change::Del(b"a")]).unwrap();
    let folder = fs::metadata(dir.path()).unwrap().ino();
    assert!(trace::steps().iter().any(|(inode, step)| *inode == folder && matches!(step, Step::Sync)));
}

#[test]
fn a_key_ends_on_time() {
    let dir = temp();
    let start = 1_800_000_000_000;
    let at = |ms: u64| clock::SET.set(Some(start + ms));
    let found = |key: &[u8]| {
        let found = get(dir.path(), key).unwrap();
        assert_eq!(state(dir.path()).unwrap().1.get(key), found.as_ref());
        found.map(|v| String::from_utf8(v).unwrap())
    };
    at(0);
    let mut w = Writer::open(dir.path()).unwrap();
    w.change([Change::Put(b"a", b"old"), Change::PutFor(b"a", b"new", 10), Change::PutFor(b"b", b"", MAX_SECONDS)])
        .unwrap();
    at(9_999);
    assert_eq!(found(b"a").unwrap(), "new");
    at(10_000);
    assert_eq!(found(b"a"), None);
    assert_eq!(state(dir.path()).unwrap().0, 3);
    // The clock is set back: the last value may come back, but never an older one.
    at(5_000);
    assert_eq!(found(b"a").unwrap(), "new");
    at(10_000);
    assert_eq!(w.compact().unwrap(), 3);
    at(5_000);
    assert_eq!(found(b"a"), None);
    assert_eq!(fs::metadata(dir.path().join(NAME)).unwrap().len(), LOG + (FRONT + 1 + END + SUM) as u64);

    // `compact` doesn't move the end.
    at(MAX_SECONDS * 1000 - 1);
    assert_eq!(found(b"b").unwrap(), "");
    at(MAX_SECONDS * 1000);
    assert_eq!(found(b"b"), None);

    // The last `put` decides, with or without an end.
    w.change([Change::PutFor(b"c", b"1", 1), Change::Put(b"c", b"2"), Change::PutFor(b"d", b"1", 1)]).unwrap();
    w.change([Change::PutFor(b"d", b"2", 3)]).unwrap();
    at(MAX_SECONDS * 1000 + 2_999);
    assert_eq!((found(b"c").unwrap(), found(b"d").unwrap()), ("2".into(), "2".into()));
    at(MAX_SECONDS * 1000 + 3_000);
    assert_eq!((found(b"c").unwrap(), found(b"d")), ("2".into(), None));
}

#[test]
fn no_change_writes_nothing_but_is_safe() {
    let [dir, _] = small_stores();
    let before = fs::read(dir.path().join(NAME)).unwrap();
    let mut w = Writer::open(dir.path()).unwrap();
    trace::start(None);
    assert_eq!(w.change([]).unwrap(), 4);
    let file = fs::metadata(dir.path().join(NAME)).unwrap().ino();
    assert!(matches!(trace::steps()[..], [(inode, Step::Sync)] if inode == file));
    assert!(fs::read(dir.path().join(NAME)).unwrap() == before);
}

/// The log may be as big as this after a write.
fn limit(dir: &Path) -> u64 {
    let all = state(dir).unwrap().1;
    let live: u64 = all.iter().map(|(k, v)| (FRONT + k.len() + END + v.len() + SUM) as u64).sum();
    let commit = (FRONT + SLOT + SUM) as u64;
    LOG + TIMES * live + SPARE + commit
}

fn len(dir: &Path) -> u64 {
    fs::metadata(dir.join(NAME)).unwrap().len()
}

#[test]
fn the_file_stays_small() {
    for seed in 0..50 {
        let mut rng = StdRng::seed_from_u64(seed);
        let dir = temp();
        let mut now = 1_800_000_000_000;
        clock::SET.set(Some(now));
        let mut writers = [Writer::open(dir.path()).unwrap(), Writer::open(dir.path()).unwrap()];
        let mut n = 0;
        for _ in 0..100 {
            now += rng.random_range(0..2000);
            clock::SET.set(Some(now));
            let ops: Vec<_> = (0..rng.random_range(1..20))
                .map(|_| {
                    n += 1;
                    let value = vec![1; rng.random_range(0..200)];
                    match rng.random_range(0..4) {
                        0 => Op::Put(vec![rng.random_range(0..5)], value),
                        1 => Op::Del(vec![rng.random_range(0..5)]),
                        // Always another key. They all end, so there are never many.
                        _ => Op::PutFor(u64::to_le_bytes(n).into(), value, rng.random_range(1..5)),
                    }
                })
                .collect();
            let w = &mut writers[rng.random_range(0..2)];
            assert_eq!(w.change(changes(&ops)).unwrap(), n);
            assert!(len(dir.path()) <= limit(dir.path()), "seed {seed}: {}, {}", len(dir.path()), limit(dir.path()));
        }
    }
}

/// A store in which the next write will tidy up.
fn big_store() -> (TempDir, State) {
    let dir = temp();
    let mut w = Writer::open(dir.path()).unwrap();
    for i in 0..20 {
        w.change([Change::Put(b"a", &[i; 100]), Change::PutFor(b"b", &[i; 100], 9999)]).unwrap();
        w.try_again_at = u64::MAX;
    }
    w.change([Change::Put(b"c", b"3")]).unwrap();
    assert!(len(dir.path()) > LOG + 4000);
    let state = state(dir.path()).unwrap();
    (dir, state)
}

#[test]
fn a_write_works_also_if_tidying_fails() {
    let ops = [Op::Put(b"a".into(), b"1".into()), Op::Del(b"c".into()), Op::PutFor(b"d".into(), b"4".into(), 9999)];
    let mut fell_back = 0;
    for fail_at in 0.. {
        let (dir, before) = big_store();
        let task = Task::Write(ops.to_vec());
        let after = expected(&before, &task);
        let mut w = Writer::open(dir.path()).unwrap();
        trace::start(Some(fail_at));
        let result = carry_out(&mut w, &task);
        let steps = trace::steps();
        trace::start(None);
        assert_eq!(state(dir.path()).unwrap(), after);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        if fail_at >= steps.len() {
            assert_eq!(result.unwrap(), after.0);
            assert!(len(dir.path()) < LOG + 200);
            break;
        }
        // Only when the new file has its name already, it's too late for another way.
        let renamed = steps[..fail_at].iter().any(|(_, s)| matches!(s, Step::Rename(..)));
        assert_eq!(result.is_err(), renamed);
        if !renamed {
            fell_back += 1;
            assert!(len(dir.path()) > LOG + 4000);
        }
        // The same writer goes on, and another one makes the file small.
        assert_eq!(w.change([Change::Del(b"x")]).unwrap(), after.0 + 1);
        assert_eq!(Writer::open(dir.path()).unwrap().change([Change::Del(b"x")]).unwrap(), after.0 + 2);
        assert_eq!(state(dir.path()).unwrap(), (after.0 + 2, after.1));
        assert!(len(dir.path()) < LOG + 400);
    }
    assert!(fell_back >= 5);
}

#[test]
fn damage_found_while_tidying_is_told() {
    let (dir, _) = big_store();
    let mut w = Writer::open(dir.path()).unwrap();
    let path = dir.path().join(NAME);
    let mut bytes = fs::read(&path).unwrap();
    let c = bytes.windows(2).position(|b| b == b"c3").unwrap();
    bytes[c + 1] ^= 1;
    fs::write(&path, &bytes).unwrap(); // the same file, and its first part is as it was
    assert!(w.change([Change::Put(b"a", b"1")]).is_err());
    assert!(fs::read(&path).unwrap() == bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn rights_for_single_people_stay() {
    for compact in [false, true] {
        let (dir, _) = big_store();
        let open = || File::open(dir.path().join(NAME)).unwrap();
        rights::let_user_2_in(&open());
        let (acl, mode) = (rights::acl(&open()), open().metadata().unwrap().mode());
        assert!(acl.is_some());
        let mut w = Writer::open(dir.path()).unwrap();
        if compact {
            w.compact().unwrap();
        } else {
            w.change([Change::Put(b"a", b"1")]).unwrap();
        }
        assert!(len(dir.path()) < LOG + 400);
        assert_eq!((rights::acl(&open()), open().metadata().unwrap().mode()), (acl, mode));
    }
}

#[path = "repair_tests.rs"]
mod repairing;

#[path = "backup_tests.rs"]
mod copying;
