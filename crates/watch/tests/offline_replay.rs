use std::{fs, path::Path, time::Duration};
use watch::*;

fn fixture(path: &Path) -> (RootRecord, MemoryCatalogSink, MockVolumeProbe) {
    let root = RootRecord {
        id: "samples".into(),
        mount_path: path.into(),
        volume_token: "disk-a".into(),
        online: true,
        epoch: 1,
    };
    let sink = MemoryCatalogSink::new(root.clone());
    let probe = MockVolumeProbe::new(VolumeState::Online {
        volume_token: root.volume_token.clone(),
    });
    (root, sink, probe)
}

fn quiet(r: &ScanReport) {
    assert!(r.converged, "{r:?}");
    assert_eq!((r.created, r.moved, r.overwritten, r.deleted), (0, 0, 0, 0));
}

#[test]
fn offline_replay() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let (root, sink, probe) = fixture(p);
    let scan = |c: &ScanCursor| reconcile(&root, c, &sink, &probe, &ScanPolicy::default()).unwrap();
    let locations = || sink.list_live_locations(&root.id).unwrap();
    fs::write(p.join("source"), b"abc").unwrap();
    let first = scan(&ScanCursor::new(&root));
    assert_eq!(first.created, 1);
    let original = locations().pop().unwrap();
    assert_eq!(
        original.digest.unwrap(),
        blake3::hash(b"abc").to_hex().as_str()
    );
    #[cfg(unix)]
    assert_eq!(original.fs_key.unwrap().len(), 16);
    let mut cursor: ScanCursor =
        serde_json::from_slice(&serde_json::to_vec(&first.next_cursor).unwrap()).unwrap();
    let repeat = scan(&cursor);
    quiet(&repeat);
    assert_eq!(repeat.unchanged, 1);
    fs::rename(p.join("source"), p.join("renamed")).unwrap();
    #[cfg(unix)]
    {
        assert_eq!(scan(&cursor).moved, 1);
        assert_eq!(locations()[0].id, original.id);
    }
    #[cfg(not(unix))]
    scan(&cursor);
    fs::create_dir(p.join("locked")).unwrap();
    let copy = p.join("locked/copy");
    fs::copy(p.join("renamed"), &copy).unwrap();
    cursor.dirty_subtrees.push("elsewhere".into());
    cursor.overflowed = true;
    let replay = scan(&cursor);
    assert_eq!(replay.created, 1);
    assert_eq!(locations().len(), 2);
    assert_ne!(locations()[0].id, locations()[1].id);
    cursor = replay.next_cursor;
    assert!(!cursor.overflowed);
    quiet(&scan(&cursor));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked = p.join("locked");
        let saved = fs::metadata(&locked).unwrap().permissions();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read_dir(&locked).is_err() {
            let denied = scan(&cursor);
            assert!(denied.permission_denied > 0 && !denied.converged);
            assert_eq!(denied.deleted, 0);
        }
        fs::set_permissions(&locked, saved).unwrap();
        std::os::unix::fs::symlink(p.join("locked"), p.join("alias")).unwrap();
        quiet(&scan(&cursor));
    }
    fs::remove_file(&copy).unwrap();
    probe.deny(p.join("locked"));
    let denied = scan(&cursor);
    assert!(!denied.errors.is_empty() && denied.permission_denied > 0);
    assert_eq!(denied.deleted, 0);
    assert_eq!(locations().len(), 2);
    assert!(locations().iter().any(|l| sink.permission_denied(&l.id)));
    probe.allow(&p.join("locked"));
    probe.set_state(VolumeState::Offline);
    let offline = scan(&cursor);
    assert!(offline.root_offline && !offline.volume_mismatch && !offline.converged);
    assert_eq!((offline.scanned_files, offline.deleted), (0, 0));
    assert!(!sink.get_root(&root.id).unwrap().online);
    probe.set_state(VolumeState::Online {
        volume_token: "disk-b".into(),
    });
    let wrong = scan(&offline.next_cursor);
    assert!(wrong.root_offline && wrong.volume_mismatch);
    assert_eq!((wrong.scanned_files, wrong.deleted), (0, 0));
    assert_eq!(locations().len(), 2);
    probe.set_state(VolumeState::Online {
        volume_token: "disk-a".into(),
    });
    let restored = scan(&wrong.next_cursor);
    assert_eq!(restored.deleted, 1);
    assert!(sink.get_root(&root.id).unwrap().online);
    quiet(&scan(&restored.next_cursor));
}

#[test]
fn ignores_links_and_revisions() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let (r, s, v) = fixture(p);
    let scan = || reconcile(&r, &ScanCursor::new(&r), &s, &v, &ScanPolicy::default()).unwrap();
    for name in [
        ".git",
        "node_modules",
        ".motif-cache",
        ".fridae",
        ".agents",
        "target",
    ] {
        fs::create_dir(p.join(name)).unwrap();
        fs::write(p.join(name).join("hidden"), "").unwrap();
    }
    for name in [".DS_Store", "x.tmp", "y.part", "~test", "real"] {
        fs::write(p.join(name), "").unwrap();
    }
    let first = scan();
    assert_eq!((first.created, first.skipped_ignored), (1, 10));
    fs::write(p.join("real"), "update").unwrap();
    assert_eq!(scan().overwritten, 1);
    fs::hard_link(p.join("real"), p.join("second")).unwrap();
    assert_eq!(scan().created, 1);
    quiet(&scan());
}

#[test]
fn buffered_before_scan() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let mut watcher = FolderWatcher::with_debounce(&root, Duration::from_millis(50)).unwrap();
    let path = root.join("beat");
    for _ in 0..3 {
        fs::write(&path, "abc").unwrap();
    }
    let batch = watcher
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(batch.dirty_paths, vec![path]);
    assert!(!batch.overflowed);
}

#[test]
fn unplug_during_walk() {
    struct Unplug(std::cell::Cell<bool>);
    impl VolumeProbe for Unplug {
        fn probe_volume(&self, _: &Path) -> VolumeState {
            if self.0.replace(false) {
                VolumeState::Online {
                    volume_token: "disk-a".into(),
                }
            } else {
                VolumeState::Offline
            }
        }
    }
    let d = tempfile::tempdir().unwrap();
    let (r, s, v) = fixture(d.path());
    let p = d.path().join("sample");
    fs::write(&p, "a").unwrap();
    let policy = ScanPolicy::default();
    let first = reconcile(&r, &ScanCursor::new(&r), &s, &v, &policy).unwrap();
    fs::remove_file(&p).unwrap();
    let result = reconcile(&r, &first.next_cursor, &s, &Unplug(true.into()), &policy).unwrap();
    assert!(result.root_offline);
    assert_eq!(result.deleted, 0);
    assert_eq!(s.list_live_locations(&r.id).unwrap().len(), 1);
}

#[test]
fn scoped_then_overflow() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let (r, s, v) = fixture(p);
    let scan = |c: &ScanCursor| reconcile(&r, c, &s, &v, &ScanPolicy::default()).unwrap();
    fs::create_dir(p.join("drums")).unwrap();
    fs::write(p.join("drums/snare"), "s").unwrap();
    fs::write(p.join("bass"), "b").unwrap();
    let mut cursor = scan(&ScanCursor::new(&r)).next_cursor;
    fs::remove_file(p.join("bass")).unwrap();
    fs::write(p.join("drums/snare"), "updated").unwrap();
    cursor.apply(WatchBatch {
        dirty_paths: vec![p.join("drums")],
        overflowed: false,
    });
    let partial = scan(&cursor);
    assert_eq!(
        (partial.scanned_files, partial.overwritten, partial.deleted),
        (1, 1, 0)
    );
    cursor.overflowed = true;
    let full = scan(&cursor);
    assert_eq!(full.deleted, 1);
    quiet(&scan(&full.next_cursor));
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn raw_paths_and_checkpoint() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let (mut r, s, _) = fixture(p);
    let VolumeState::Online { volume_token } = OsVolumeProbe.probe_volume(p) else {
        panic!()
    };
    r.volume_token = volume_token;
    s.insert_root(r.clone());
    let raw = b"synth-\xff";
    let name = p.join(OsStr::from_bytes(raw));
    fs::write(&name, "song").unwrap();
    let scan =
        |c: &ScanCursor| reconcile(&r, c, &s, &OsVolumeProbe, &ScanPolicy::default()).unwrap();
    let mut cursor = scan(&ScanCursor::new(&r)).next_cursor;
    assert_eq!(s.list_live_locations(&r.id).unwrap()[0].relpath, raw);
    fs::remove_file(&name).unwrap();
    cursor.apply(WatchBatch {
        dirty_paths: vec![name],
        overflowed: false,
    });
    let restored = ScanCursor::from_json(&cursor.to_json().unwrap()).unwrap();
    assert_eq!(scan(&restored).deleted, 1);
}

#[test]
#[cfg(unix)]
fn cached_file_and_directory_access_loss() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let (r, s, v) = fixture(p);
    let scan = || reconcile(&r, &ScanCursor::new(&r), &s, &v, &ScanPolicy::default()).unwrap();
    let folder = p.join("drums");
    fs::create_dir(&folder).unwrap();
    let f = folder.join("kick");
    fs::write(&f, "kick").unwrap();
    assert_eq!(scan().created, 1);
    let id = s.list_live_locations(&r.id).unwrap()[0].id.clone();
    for path in [&f, &folder] {
        let saved = fs::metadata(path).unwrap().permissions();
        fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
        let inaccessible = fs::File::open(path).is_err();
        let report = scan();
        let watcher = FolderWatcher::new(p);
        fs::set_permissions(path, saved).unwrap();
        if inaccessible {
            assert_eq!(report.permission_denied, 1);
            assert_eq!(report.deleted, 0);
            assert!(s.permission_denied(&id));
            assert!(watcher.is_ok(), "{:?}", watcher.err());
        }
        quiet(&scan());
        assert!(!s.permission_denied(&id));
    }
}
