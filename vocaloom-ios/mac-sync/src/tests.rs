use super::*;
use serde_json::json;
use std::cell::RefCell;

#[test]
fn retry_concurrent_writer_then_reopen_and_apply_staged_rows() {
    struct Remote(RefCell<(Envelope, u8)>);
    impl ObjectStore for &Remote {
        fn get(&self, _: &str) -> Result<(Envelope, Option<String>)> {
            let (env, n) = &*self.0.borrow();
            Ok((env.clone(), Some(format!("\"{n}\""))))
        }
        fn legacy_seed(&self, _: &str) -> Result<Envelope> {
            unreachable!()
        }
        fn put(&self, _: &str, value: &Envelope, etag: Option<&str>) -> Result<bool> {
            let mut remote = self.0.borrow_mut();
            if remote.1 == 0 {
                remote
                    .0
                    .items
                    .push(json!({"id":"other","phrase":"手机词","future":{"extra":true}}));
                remote.1 += 1;
                return Ok(false);
            }
            assert_eq!(etag, Some(format!("\"{}\"", remote.1).as_str()));
            remote.0 = value.clone();
            remote.1 += 1;
            Ok(true)
        }
    }
    let cloud = Remote(RefCell::new((Envelope::default(), 0)));
    let dir = tempfile::tempdir().unwrap();
    let native = dir.path().join("OpenLess");
    let state = dir.path().join("private-state");
    let job = || Job {
        storage: &cloud,
        native: native.clone(),
        state: state.clone(),
        device: "test-mac".into(),
        writer_idle: || Ok(true),
    };
    let path = native.join("dictionary.json");
    write(
        &path,
        &vec![json!({"id":"here","phrase":"Mac 词","note":"自定义"})],
    )
    .unwrap();
    job().one("dictionary.json", "sync").unwrap();
    assert_eq!(cloud.0.borrow().0.items.len(), 2);
    assert!(state.join("pending-dictionary.json").exists());
    assert_eq!(read::<Rows>(&path).unwrap().unwrap().len(), 1);
    job().one("dictionary.json", "apply-pending").unwrap();
    let applied = read::<Rows>(&path).unwrap().unwrap();
    assert_eq!(applied.len(), 2);
    assert_eq!(applied[1]["future"]["extra"], true);
    assert!(!state.join("pending-dictionary.json").exists());
    assert_eq!(
        read::<Envelope>(&state.join("base-dictionary.json"))
            .unwrap()
            .unwrap()
            .items,
        applied
    );
}

#[test]
fn simultaneous_adds_and_edits_survive() {
    let base = Envelope::default();
    let remote = merge::merge(
        &base,
        &vec![json!({"id":"r","phrase":"R"})],
        &base,
        "r",
        true,
    )
    .unwrap();
    let next = merge::merge(
        &base,
        &vec![json!({"id":"l","phrase":"L"})],
        &remote,
        "l",
        true,
    )
    .unwrap();
    assert_eq!(next.items.len(), 2);
    let mut left = next.items.clone();
    left[0]["note"] = json!("left");
    let mut right = next.items.clone();
    right[0]["enabled"] = json!(false);
    let remote = merge::merge(&next, &right, &next, "r", true).unwrap();
    let result = merge::merge(&next, &left, &remote, "l", true).unwrap();
    assert_eq!(result.items[0]["note"], "left");
    assert_eq!(result.items[0]["enabled"], false);
}
#[test]
fn delete_edit_and_long_offline_never_resurrect() {
    let base = merge::merge(
        &Envelope::default(),
        &vec![json!({"id":"a","phrase":"a"})],
        &Envelope::default(),
        "mac",
        true,
    )
    .unwrap();
    let gone = merge::merge(&base, &vec![], &base, "phone", true).unwrap();
    assert!(
        merge::merge(&base, &base.items, &gone, "ipad", true)
            .unwrap()
            .items
            .is_empty()
    );
    let mut edit = base.items.clone();
    edit[0]["note"] = json!("changed");
    let merged = merge::merge(&base, &edit, &gone, "ipad", true).unwrap();
    assert!(merged.items.is_empty());
    assert_eq!(merged.conflicts["a"], edit);
}
#[test]
fn hash_recheck_and_missing_file_protection() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("dictionary.json");
    let base = Envelope {
        items: vec![json!({"id":"old"})],
        ..Envelope::default()
    };
    assert!(Native::load(&path, false, &base).is_err());
    write(&path, &base.items).unwrap();
    let snapshot = Native::load(&path, false, &base).unwrap();
    write(&path, &vec![json!({"id":"new"})]).unwrap();
    assert!(!snapshot.unchanged(&path).unwrap());
}

#[test]
fn missing_remote_never_clears_an_established_baseline() {
    struct Absent;
    impl ObjectStore for Absent {
        fn get(&self, _: &str) -> Result<(Envelope, Option<String>)> {
            Ok((Envelope::default(), None))
        }
        fn legacy_seed(&self, _: &str) -> Result<Envelope> {
            unreachable!()
        }
        fn put(&self, _: &str, _: &Envelope, _: Option<&str>) -> Result<bool> {
            unreachable!()
        }
    }
    let root = tempfile::tempdir().unwrap();
    let job = Job {
        storage: Absent,
        native: root.path().join("native"),
        state: root.path().join("state"),
        device: "test".into(),
        writer_idle: || Ok(true),
    };
    let name = "dictionary.json";
    let base = Envelope {
        items: vec![json!({"id":"keep","phrase":"保留"})],
        ..Envelope::default()
    };
    let path = job.native.join(name);
    let baseline = job.state.join("base-dictionary.json");
    write(&path, &base.items).unwrap();
    job.one(name, "pull").unwrap();
    assert!(!baseline.exists());
    write(&baseline, &base).unwrap();
    assert!(
        job.one(name, "sync")
            .unwrap_err()
            .to_string()
            .contains("远端对象消失")
    );
    assert_eq!(read::<Rows>(&path).unwrap().unwrap(), base.items);
    assert_eq!(read::<Envelope>(&baseline).unwrap().unwrap(), base);
}
