//! `backup`: the copy is whole or there is none.

use super::*;
use std::os::unix::fs::PermissionsExt;

const NOW: u64 = 1_800_000_000_000;

/// A store with old values, ended keys and its last write not yet in its slot, and what is in it.
fn source() -> (TempDir, State) {
    clock::SET.set(Some(NOW));
    let dir = temp();
    let mut w = Writer::open(&dir.path().join("a")).unwrap();
    w.change([Change::Put(b"a", b"1"), Change::PutFor(b"b", b"2", 5), Change::PutFor(b"c", b"3", 50)]).unwrap();
    w.batch([Change::Put(b"a", b"4"), Change::Del(b"x"), Change::Put(b"d", b"")]).unwrap();
    clock::SET.set(Some(NOW + 5000));
    let state = state(&dir.path().join("a")).unwrap();
    assert_eq!((state.0, state.1.len()), (6, 3));
    (dir, state)
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn the_copy_is_a_store_of_its_own() {
    let (dir, before) = source();
    let [from, to] = ["a", "b"].map(|name| dir.path().join(name));
    let bytes = fs::read(from.join(NAME)).unwrap();
    assert_eq!(backup(&from, &to).unwrap(), 6);
    assert!(fs::read(from.join(NAME)).unwrap() == bytes);
    assert_eq!((names(dir.path()), names(&to)), (vec!["a".into(), "b".into()], vec![NAME.into()]));
    assert_eq!(state(&to).unwrap(), before);
    // Only what is there goes along.
    let copy = fs::read(to.join(NAME)).unwrap();
    assert_eq!(copy.len() as u64, LOG + 17 + 25 + 16);
    // The time goes on for both.
    clock::SET.set(Some(NOW + 49_999));
    assert_eq!(get(&to, b"c").unwrap().unwrap(), b"3");
    clock::SET.set(Some(NOW + 50_000));
    assert_eq!(get(&to, b"c").unwrap(), None);
    // From here on each goes its own way, also with `repair`.
    assert_eq!(Writer::open(&to).unwrap().change([Change::Put(b"e", b"new")]).unwrap(), 7);
    assert_eq!(get(&from, b"e").unwrap(), None);
    let mut bad = fs::read(to.join(NAME)).unwrap();
    bad[copy.len() + 9] ^= 1;
    fs::write(to.join(NAME), &bad).unwrap();
    assert_eq!(repair(&to).unwrap().0, 6);
}

#[test]
fn every_step_of_a_backup_may_fail() {
    let mut failed = 0;
    for fail_at in 0.. {
        let (dir, before) = source();
        let [from, to] = ["a", "b"].map(|name| dir.path().join(name));
        let bytes = fs::read(from.join(NAME)).unwrap();
        trace::start(Some(fail_at));
        let result = backup(&from, &to);
        let steps = trace::steps();
        trace::start(None);
        assert!(fs::read(from.join(NAME)).unwrap() == bytes);
        if to.exists() {
            assert_eq!((names(dir.path()).len(), state(&to).unwrap()), (2, before));
        } else {
            assert!(result.is_err() && names(dir.path()) == ["a"]);
            failed += 1;
        }
        if fail_at >= steps.len() {
            result.unwrap();
            break;
        }
    }
    assert!(failed >= 10, "{failed}");
}

/// Whatever is written when, the folder gets its name only when all else is safe.
#[test]
fn power_goes_while_it_copies() {
    let (dir, before) = source();
    trace::start(None);
    backup(&dir.path().join("a"), &dir.path().join("b")).unwrap();
    let steps = trace::steps();
    let find = |what: &dyn Fn(&Step) -> bool| steps.iter().position(|(_, step)| what(step)).unwrap();
    let folder = steps[find(&|s| matches!(s, Step::Create(name) if name == "b.unfinished"))].0;
    let file = steps[find(&|s| matches!(s, Step::Create(name) if name == NAME))].0;
    let renamed = find(&|s| matches!(s, Step::Rename(_, to) if to == "b"));
    let last = |inode: u64, sync: bool| {
        steps.iter().rposition(|(i, step)| *i == inode && matches!(step, Step::Sync) == sync).unwrap()
    };
    let created = find(&|s| matches!(s, Step::Create(name) if name == NAME));
    assert!(last(file, false) < last(file, true) && last(file, true) < renamed);
    assert!(created < last(folder, true) && last(folder, true) < renamed);
    let above = fs::metadata(dir.path()).unwrap().ino();
    assert!(renamed < last(above, true));

    // Before that, nobody takes what is there for a store, and the next `backup` takes it away.
    let mut rng = StdRng::seed_from_u64(1);
    let (mut unfinished, mut whole, mut torn) = (0, 0, 0);
    for _ in 0..2000 {
        let cut = rng.random_range(created + 1..renamed);
        let files: Vec<_> = steps[..cut].iter().filter(|(inode, _)| *inode == file).cloned().collect();
        let next = temp();
        let [from, to, left] = ["a", "b", "b.unfinished"].map(|name| next.path().join(name));
        fs::create_dir(&from).unwrap();
        fs::copy(dir.path().join("a").join(NAME), from.join(NAME)).unwrap();
        fs::create_dir(&left).unwrap();
        image(&mut rng, &files, None, 0, &left);
        match state(&left) {
            Ok(state) => {
                assert_eq!(state, before);
                assert!(backup(&from, &to).is_err() && left.join(NAME).exists());
                whole += 1;
            }
            // Cut while the mark was written over, as the very last thing.
            Err(_) if repair(&left).is_ok() => {
                assert_eq!(state(&left).unwrap(), before);
                assert!(cut + 1 >= last(file, false));
                torn += 1;
            }
            Err(_) => {
                assert!(Writer::open(&left).is_err());
                assert_eq!(backup(&from, &to).unwrap(), 6);
                assert!(state(&to).unwrap() == before && !left.exists());
                unfinished += 1;
            }
        }
    }
    assert!(unfinished > 500 && whole > 100 && torn < 200, "{unfinished} {whole} {torn}");
}

#[test]
fn what_is_in_the_way_stays() {
    let (dir, _) = source();
    let [from, to, left] = ["a", "b", "b.unfinished"].map(|name| dir.path().join(name));
    let refused = |what: &str| {
        let before = names(dir.path());
        assert!(backup(&from, &to).is_err(), "{what}");
        assert_eq!(names(dir.path()), before, "{what}");
    };
    fs::create_dir(&to).unwrap();
    refused("an empty folder");
    fs::remove_dir(&to).unwrap();
    std::os::unix::fs::symlink("nowhere", &to).unwrap();
    refused("a link that leads nowhere");
    fs::remove_file(&to).unwrap();

    fs::write(&left, "mine").unwrap();
    refused("a file");
    fs::remove_file(&left).unwrap();
    std::os::unix::fs::symlink("a", &left).unwrap();
    refused("a link");
    fs::remove_file(&left).unwrap();
    fs::create_dir(&left).unwrap();
    for (name, bytes) in [("notes", &b"mine"[..]), (NAME, b"mine"), (NAME, &[0; 9000]), (NAME, b"an unfinished text")] {
        fs::write(left.join(name), bytes).unwrap();
        refused("a file in it");
        assert!(fs::read(left.join(name)).unwrap() == bytes);
        fs::remove_file(left.join(name)).unwrap();
    }
    // An unfinished copy, but with something beside it.
    fs::write(left.join(NAME), b"an unfinished copy by minikv and more").unwrap();
    fs::write(left.join("notes"), "mine").unwrap();
    refused("notes beside an unfinished copy");
    assert_eq!(names(&left), [NAME, "notes"]);
    fs::remove_file(left.join("notes")).unwrap();
    // Somebody is still at work there.
    let lock = File::open(&left).unwrap();
    lock.lock().unwrap();
    refused("a backup at work");
    drop(lock);
    assert_eq!(backup(&from, &to).unwrap(), 6);
    assert_eq!(names(dir.path()), ["a", "b"]);
}

#[test]
fn nobody_else_may_read_the_copy() {
    let (dir, _) = source();
    let [from, to] = ["a", "b"].map(|name| dir.path().join(name));
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    for (folder, file) in [(0o755, 0o644), (0o700, 0o600), (0o750, 0o640), (0o555, 0o444), (0o777, 0o666)] {
        fs::set_permissions(&from, fs::Permissions::from_mode(folder)).unwrap();
        fs::set_permissions(from.join(NAME), fs::Permissions::from_mode(file)).unwrap();
        backup(&from, &to).unwrap();
        // The owner can always write to the copy.
        assert_eq!((mode(&to), mode(&to.join(NAME))), (folder | 0o700, file | 0o600));
        fs::remove_dir_all(&to).unwrap();
    }
    let old = File::open(from.join(NAME)).unwrap();
    rights::let_user_2_in(&old);
    backup(&from, &to).unwrap();
    assert_eq!(rights::acl(&File::open(to.join(NAME)).unwrap()), rights::acl(&old));
}
