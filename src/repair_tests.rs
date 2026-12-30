//! `repair`: what it keeps, and that it destroys nothing.

use super::*;

/// A store and what is known about it.
struct Sample {
    dir: TempDir,
    good: Vec<u8>,
    /// The state after each write, and where that ends in the file. The first one is the base, and after
    /// a `load` of several lines there is one more with the end of them all.
    states: Vec<(usize, State)>,
}

impl Sample {
    /// The state that has to come back if the first damage is at this byte. None if none can.
    fn before(&self, byte: usize) -> Option<&State> {
        if byte < LOG as usize {
            return self.states.last().map(|(_, state)| state);
        }
        self.states.iter().rfind(|(len, _)| *len <= byte).map(|(_, state)| state)
    }
}

fn sample(compact: bool) -> Sample {
    clock::SET.set(Some(1_800_000_000_000));
    let dir = temp();
    let mut w = Writer::open(dir.path()).unwrap();
    if compact {
        w.change([Change::Put(b"old", b"1"), Change::Put(b"b", b"0"), Change::Put(b"old", b"2")]).unwrap();
        w.compact().unwrap();
    }
    let now = || (len(dir.path()) as usize, state(dir.path()).unwrap());
    let mut states = vec![now()];
    for i in 0..6u8 {
        let value = [b'0' + i; 5];
        w.try_again_at = u64::MAX; // it stays as it is, with each write in it
        match i {
            1 => w.batch([Change::Put(b"b", &value), Change::Del(b"a"), Change::PutFor(b"c", &value, 99)]),
            2 => w.change([Change::PutFor(b"a", &value, 9)]),
            3 => {
                let lines =
                    [Op::Put(b"l".into(), value.into()), Op::Del(b"b".into()), Op::Put(b"l".into(), b"".into())];
                let (len, before) = now();
                let mut end = len as u64 + Record::EACH.size();
                for (i, line) in changes(&lines).into_iter().enumerate() {
                    end += line.record(0).size();
                    states.push((end as usize, expected(&before, &Task::Write(lines[..=i].to_vec()))));
                }
                w.change(changes(&lines))
            }
            _ => w.change([Change::Put(b"a", &value)]),
        }
        .unwrap();
        states.push(now());
    }
    let good = fs::read(dir.path().join(NAME)).unwrap();
    assert!(states.is_sorted_by_key(|(len, _)| *len) && states.last().unwrap().0 == good.len());
    Sample { dir, good, states }
}

fn head_at(bytes: &[u8], at: usize) -> Head {
    Head::parse(bytes[at..][..SLOT].try_into().unwrap()).unwrap()
}

/// As the program made them before there was a `repair`.
fn without_base(bytes: &mut [u8]) {
    for slot in 0..2 {
        bytes[slot * BLOCK + BASE..][..SLOT].fill(0);
    }
}

/// The same if this may be too much for a file from before there was a `repair`. Says whether it was.
fn check_old(s: &Sample, bad: &[u8], start: usize, what: &str) -> bool {
    let (path, expected) = (s.dir.path().join(NAME), s.before(start));
    // It says only in its first two writes where they begin.
    let expected = expected.filter(|_| {
        fs::write(&path, bad).unwrap();
        start < LOG as usize || start >= s.states[1].0 || repair::left_of(&File::open(&path).unwrap(), &path).is_ok()
    });
    check(s, bad, expected, what);
    expected.is_none() && s.before(start).is_some()
}

/// Repairs a store with these bytes, and checks all but the message, which it returns.
fn check(s: &Sample, bad: &[u8], expected: Option<&State>, what: &str) -> Option<String> {
    let dir = s.dir.path();
    let (path, put_away) = (dir.join(NAME), dir.join("minikv.data.damaged-1"));
    fs::write(&path, bad).unwrap();
    let result = repair(dir);
    let Some(expected) = expected else {
        assert!(result.is_err(), "{what}");
        assert!(fs::read(&path).unwrap() == bad && fs::read_dir(dir).unwrap().count() == 1, "{what}");
        return None;
    };
    let (n, message) = result.unwrap_or_else(|e| panic!("{what}: {e:?}"));
    assert_eq!((n, &state(dir).unwrap()), (expected.0, expected), "{what}");
    assert!(fs::read(&put_away).unwrap() == bad && fs::read_dir(dir).unwrap().count() == 2, "{what}");
    // It is fine now, and goes on from there.
    let repaired = fs::read(&path).unwrap();
    assert!(repair(dir).unwrap() == (n, None) && fs::read(&path).unwrap() == repaired, "{what}");
    assert_eq!(Writer::open(dir).unwrap().change([Change::Put(b"z", b"")]).unwrap(), n + 1, "{what}");
    assert!(fs::read(&put_away).unwrap() == bad, "{what}");
    fs::remove_file(put_away).unwrap();
    Some(message.unwrap())
}

#[test]
fn all_before_the_damage_comes_back() {
    std::thread::scope(|s| {
        for (compact, old) in [(false, false), (true, false), (false, true), (true, true)] {
            s.spawn(move || all_places(compact, old));
        }
    });
}

fn all_places(compact: bool, old: bool) {
    let mut s = sample(compact);
    if old {
        without_base(&mut s.good);
    }
    let (log, first) = (LOG as usize, s.states[1].0 - s.states[0].0);
    let mut hopeless = [0; 3];
    let mut check = |i: usize, bad: &[u8], start: usize, what: &str| {
        let what = format!("{compact} {old} {what}");
        if old {
            hopeless[i] += check_old(&s, bad, start, &what) as usize;
        } else {
            super::repairing::check(&s, bad, s.before(start), &what);
        }
    };
    for i in 0..s.good.len() {
        let in_use = i >= log || i % (BLOCK / 2) < SLOT + 2;
        for bit in if in_use { &[1, 128, 255][..] } else { &[] } {
            let mut bad = s.good.clone();
            bad[i] ^= bit;
            check(0, &bad, i, &format!("byte {i} ^ {bit}"));
        }
    }
    for len in log..s.good.len() {
        check(1, &s.good[..len], len, &format!("cut to {len}"));
    }
    for start in 0..s.good.len() {
        for len in [16, 40, 200, 4096] {
            let mut bad = s.good.clone();
            let end = s.good.len().min(start + len);
            bad[start..end].fill(0);
            if bad != s.good && (start >= log || end <= log) {
                check(2, &bad, start, &format!("zeros from {start} to {end}"));
            }
        }
    }
    // Of an old file: when the lengths of a record or of its `COMMIT`, or the sums behind them are damaged,
    // when it is cut there, or when the hole is too big.
    if old {
        assert!(hopeless[0] <= 3 * 2 * (6 + SUM) && hopeless[1] <= first && hopeless[2] <= 4 * first, "{hopeless:?}");
        assert!(hopeless[0] > 0 && hopeless[1] > 0 && hopeless[2] > 0, "{hopeless:?}");
    } else {
        assert_eq!(hopeless, [0; 3]);
    }
}

#[test]
fn it_says_what_is_lost() {
    let s = sample(false);
    let message = |bytes: &[u8], n: u64| {
        let expected = s.states.iter().find(|(_, state)| state.0 == n).map(|(_, state)| state);
        check(&s, bytes, expected, "").unwrap()
    };
    let mut bad = s.good.clone();
    bad[s.states[2].0 + 9] ^= 1;
    assert!(message(&bad, 4).starts_with("the writes after 4 are lost. The last one was 10. The damaged file is "));
    bad = s.good.clone();
    bad[9] ^= 1;
    assert!(message(&bad, 10).starts_with("no write is lost as far as the file shows. The last one is 10."));
    // The newer slot is broken, so nobody knows for sure which write was the last one.
    let newer = if head_at(&s.good, 0).n == 10 { 0 } else { BLOCK };
    bad = s.good.clone();
    bad[newer + 9] ^= 1;
    bad[s.states[2].0 + 9] ^= 1;
    assert!(message(&bad, 4).starts_with("the writes after 4 are lost. The last one was at least 9. "));
    bad = s.good.clone();
    bad[9] ^= 1;
    bad[LOG as usize + 9] ^= 1;
    bad[BLOCK + 9] ^= 1;
    assert!(message(&bad, 0).starts_with("what was written after 0 is lost, and it can't be read how much"));
    // Only the start of the file is left, but that says that the store began empty.
    message(&s.good[..BLOCK], 0);
    check(&s, &s.good[..BLOCK / 2], None, "");
    check(&s, b"", None, "");
    assert!(repair(s.dir.path()).unwrap_err().0.contains("no moment can be brought back"));
    fs::write(s.dir.path().join(NAME), b"an unfinished copy by minikv and more").unwrap();
    assert!(repair(s.dir.path()).unwrap_err().0.contains("an unfinished copy by `backup`"));
}

#[test]
fn a_store_that_is_fine_stays_as_it_is() {
    let s = sample(true);
    let path = s.dir.path().join(NAME);
    fs::write(s.dir.path().join(UNFINISHED), b"minikv").unwrap();
    // A write that was cut while it was confirmed is no damage, and neither is one that never was.
    let mut cut = s.good.clone();
    let slot = if head_at(&cut, 0).n == s.states.last().unwrap().1 .0 { 0 } else { BLOCK };
    let old_slot = cut.len() - SUM - SLOT;
    cut.copy_within(old_slot + 20..old_slot + SLOT, slot + 20);
    let more = [&s.good[..], b"never confirmed"].concat();
    for bytes in [&s.good, &cut, &more] {
        fs::write(&path, bytes).unwrap();
        trace::start(None);
        assert_eq!(repair(s.dir.path()).unwrap(), (s.states.last().unwrap().1 .0, None));
        assert!(matches!(trace::steps()[..], [(_, Step::Sync)]));
        assert!(fs::read(&path).unwrap() == *bytes);
        assert_eq!(fs::read_dir(s.dir.path()).unwrap().count(), 2);
    }
}

/// All files in the folder but those that may stand there half done.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = fs::read_dir(dir).unwrap().map(|f| f.unwrap());
    let all = all.map(|f| (f.file_name().into_string().unwrap(), fs::read(f.path()).unwrap()));
    all.filter(|(name, _)| name != REPAIRING && !name.ends_with("-1.unfinished")).collect()
}

/// Damaged in its fourth write, and a stopped `compact` has left something.
fn damaged_store() -> (Sample, BTreeMap<String, Vec<u8>>) {
    let s = sample(true);
    let mut bad = s.good.clone();
    bad[s.states[3].0 + 9] ^= 1;
    fs::write(s.dir.path().join(NAME), bad).unwrap();
    fs::write(s.dir.path().join(UNFINISHED), &s.good[..5000]).unwrap();
    let before = files(s.dir.path());
    (s, before)
}

#[test]
fn every_step_of_a_repair_may_fail() {
    let (mut failed, mut copied) = (0, 0);
    for fail_at in 0.. {
        let (s, before) = damaged_store();
        let dir = s.dir.path();
        trace::start(Some(fail_at));
        let result = repair(dir);
        let steps = trace::steps();
        trace::start(None);
        let renamed = |s: &Step| matches!(s, Step::Rename(_, to) if to == NAME);
        let repaired = steps.iter().enumerate().any(|(i, (_, step))| renamed(step) && i != fail_at);
        if repaired {
            let after = files(dir);
            assert!(
                after["minikv.data.damaged-1"] == before[NAME] && after["minikv.data.damaged-2"] == before[UNFINISHED]
            );
            assert_eq!((state(dir).unwrap(), after.len()), (s.states[3].1.clone(), 3));
            copied += (steps.get(fail_at).is_some_and(|(_, step)| matches!(step, Step::Link(_)))) as u32;
        } else {
            assert!(result.is_err() && files(dir) == before, "{fail_at}: {steps:?}");
            assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
            failed += 1;
        }
        if fail_at >= steps.len() {
            assert_eq!(result.unwrap().0, s.states[3].1 .0);
            break;
        }
        assert_eq!(repair(dir).unwrap().0, s.states[3].1 .0);
    }
    assert!(failed >= 8 && copied == 1, "{failed} {copied}");
}

/// Also where files can't have two names.
#[test]
fn power_goes_while_it_repairs() {
    let mut rng = StdRng::seed_from_u64(1);
    let (mut there, mut not_there) = (0, 0);
    for round in 0..2000 {
        let (s, _) = damaged_store();
        let dir = s.dir.path();
        fs::remove_file(dir.join(UNFINISHED)).unwrap();
        let before = files(dir);
        let main = (fs::metadata(dir.join(NAME)).unwrap().ino(), before[NAME].clone());
        let folder = fs::metadata(dir).unwrap().ino();
        let find_link = |steps: &[(u64, Step)]| steps.iter().position(|(_, step)| matches!(step, Step::Link(_)));
        trace::start(None);
        if round % 2 == 1 {
            // The steps up to the link are always the same.
            static LINK: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
            let link = *LINK.get_or_init(|| {
                let (other, _) = damaged_store();
                fs::remove_file(other.dir.path().join(UNFINISHED)).unwrap();
                trace::start(None);
                repair(other.dir.path()).unwrap();
                find_link(&trace::steps()).unwrap()
            });
            trace::start(Some(link));
        }
        assert_eq!(repair(dir).unwrap().0, s.states[3].1 .0);
        let mut steps = trace::steps();
        if round % 2 == 1 {
            steps.remove(find_link(&steps).unwrap()); // it failed
        }
        trace::start(None);

        let cut = rng.random_range(0..=steps.len());
        let next = temp();
        image(&mut rng, &steps[..cut], Some(main), folder, next.path());
        let found = files(next.path());
        if found[NAME] == before[NAME] {
            not_there += 1;
        } else {
            there += 1;
            assert!(found["minikv.data.damaged-1"] == before[NAME]);
        }
        // Once more, or for the first time.
        assert_eq!(repair(next.path()).unwrap().0, s.states[3].1 .0);
        assert_eq!(state(next.path()).unwrap(), s.states[3].1);
        assert!(files(next.path())["minikv.data.damaged-1"] == before[NAME]);
    }
    assert!(there > 50 && not_there > 500, "{there} {not_there}");
}

/// A part that can't be read is a thing of the disk, and no damage to be repaired.
#[test]
fn a_failing_disk_is_told() {
    let (s, before) = damaged_store();
    for bad in [0, LOG, s.states[3].0 as u64 + 1, s.good.len() as u64 - 1] {
        trace::UNREADABLE.set(Some(bad));
        let result = repair(s.dir.path());
        trace::UNREADABLE.set(None);
        assert!(result.unwrap_err().0.contains("can't read"));
        assert!(files(s.dir.path()) == before);
    }
}

/// Somebody keeps copies of the store in the store itself. Their parts look like those of the file.
#[test]
fn a_copy_of_the_store_in_a_value() {
    for old in [false, true] {
        let dir = temp();
        let path = dir.path().join(NAME);
        let mut w = Writer::open(dir.path()).unwrap();
        w.change([Change::Put(b"a", b"1")]).unwrap();
        w.compact().unwrap();
        w.change([Change::Put(b"b", b"2")]).unwrap();
        let copy = fs::read(&path).unwrap();
        w.change([Change::Del(b"b")]).unwrap();
        assert_eq!(w.compact().unwrap(), 3); // the same base, but with another number
        let expected = state(dir.path()).unwrap();
        for _ in 0..3 {
            w.change([Change::Put(b"copy", &copy)]).unwrap();
        }
        let mut bad = fs::read(&path).unwrap();
        if old {
            without_base(&mut bad);
        }
        let i = bad.windows(4).position(|b| b == b"copy").unwrap();
        bad[i] ^= 1;
        fs::write(&path, &bad).unwrap();
        assert_eq!(repair(dir.path()).unwrap().0, 3);
        assert_eq!(state(dir.path()).unwrap(), expected);
    }
}

/// The copy is of another store. Neither its number nor its base may count here.
#[test]
fn a_copy_of_another_store_in_a_value() {
    let other = temp();
    let mut w = Writer::open(other.path()).unwrap();
    w.change([Change::Del(b"a")]).unwrap();
    w.compact().unwrap();
    let copy = fs::read(other.path().join(NAME)).unwrap();
    for (old, compact) in [(false, false), (false, true), (true, false), (true, true)] {
        let dir = temp();
        let path = dir.path().join(NAME);
        let mut w = Writer::open(dir.path()).unwrap();
        w.change([Change::Put(b"k1", b"value1"), Change::Put(b"k2", b"value2")]).unwrap();
        if compact {
            w.compact().unwrap();
        }
        w.change([Change::Put(b"backup", &copy)]).unwrap();
        w.change([Change::Put(b"backup", &copy)]).unwrap();
        w.change([Change::Put(b"backup", &copy)]).unwrap();
        let mut bad = fs::read(&path).unwrap();
        if old {
            without_base(&mut bad);
        }
        let i = bad.windows(6).position(|b| b == b"value1").unwrap();
        bad[i] ^= 1;
        fs::write(&path, &bad).unwrap();
        if compact {
            assert!(repair(dir.path()).is_err() && fs::read(&path).unwrap() == bad);
        } else {
            assert_eq!(repair(dir.path()).unwrap().0, 0);
        }
    }
}

/// The good lines of a `load` before a bad one stay, and the log is as usual again behind them.
#[test]
fn a_repaired_load_goes_on() {
    let dir = temp();
    let path = dir.path().join(NAME);
    let change = |damage: &[u8], together: bool| {
        let mut w = Writer::open(dir.path()).unwrap();
        let changes = [Change::Put(b"a", b"one"), Change::Put(b"b", b"two"), Change::Put(b"c", b"three")];
        if together { w.batch(changes) } else { w.change(changes) }.unwrap();
        let mut bytes = fs::read(&path).unwrap();
        let i = bytes.windows(damage.len()).rposition(|b| b == damage).unwrap();
        bytes[i] ^= 1;
        fs::write(&path, bytes).unwrap();
        repair(dir.path()).unwrap().0
    };
    assert_eq!(change(b"three", false), 2);
    assert_eq!(change(b"two", false), 3);
    assert_eq!(change(b"three", true), 3);
    assert_eq!(change(b"one", false), 3);
    assert_eq!(change(b"three", false), 5);
    assert_eq!(state(dir.path()).unwrap().1.len(), 2);
}
