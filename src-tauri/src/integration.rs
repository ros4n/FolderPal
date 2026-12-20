use crate::{
    contract, db,
    state::{AppState, Shared},
    task::Task,
    util,
};
use std::{fs, path::Path};
pub fn fixture(dir: &Path) -> Shared {
    let source = dir.join("source");
    let data = dir.join("data");
    fs::create_dir_all(&source).unwrap();
    fs::create_dir_all(&data).unwrap();
    let c = db::memory();
    c.execute(
        "INSERT INTO folders(id,path,created_at) VALUES(1,?,0)",
        [util::norm(&source)],
    )
    .unwrap();
    AppState::new(
        c,
        tokio::sync::mpsc::unbounded_channel().0,
        data.canonicalize().unwrap(),
    )
    .unwrap()
}
pub fn scan(s: &Shared) {
    let cfg = s.config();
    let f = cfg.folder_by_id(1).unwrap();
    contract::scan_tree(s, &cfg, f, &f.path, true).unwrap();
}

#[test]
fn reconcile_and_rules() {
    let dir = tempfile::tempdir().unwrap();
    let state = fixture(dir.path());
    let root = dir.path().join("source");
    let sub = root.join("dir");
    fs::create_dir(&sub).unwrap();
    state
        .db()
        .execute(
            "INSERT INTO rules(name,target,spec,created_at) VALUES('count','folder',?,0)",
            [r#"{"type":"min_files","count":1}"#],
        )
        .unwrap();
    state.reload_config().unwrap();
    let check = |n: i64| {
        let c = state.db();
        assert_eq!(
            c.query_row(
                "SELECT bytes FROM dir_totals WHERE path=?",
                [util::norm(&root)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            n
        );
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM violations WHERE resolved_at IS NULL",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            i64::from(n == 0)
        );
    };
    scan(&state);
    check(0);
    fs::write(sub.join("a.txt"), b"hello").unwrap();
    scan(&state);
    check(5);
    state
        .db()
        .execute_batch("DELETE FROM files; DELETE FROM dir_totals")
        .unwrap();
    scan(&state);
    check(5);
    fs::rename(sub.join("a.txt"), root.join("b.txt")).unwrap();
    scan(&state);
    check(5);
    fs::remove_file(root.join("b.txt")).unwrap();
    scan(&state);
    check(0);
}

#[test]
fn cancellation() {
    let d = tempfile::tempdir().unwrap();
    let state = fixture(d.path());
    let t = Task::new(&state, None).unwrap();
    state
        .cancel
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    assert!(t.check().is_err());
}

#[test]
fn live_moves_update_search_and_totals() {
    use crate::models::ChangeKind::*;
    let temp = tempfile::tempdir().unwrap();
    let state = fixture(temp.path());
    let cfg = state.config();
    let root = temp.path().join("source");
    let sub = root.join("sub");
    fs::create_dir(&sub).unwrap();
    scan(&state);
    let apply = |kind, p: &Path, old: Option<&Path>| {
        let path = util::norm(p);
        let file = p.metadata().ok().map(|meta| contract::IndexEntry {
            path: path.clone(),
            size: meta.len(),
            mtime: util::times(&meta).0,
            created: 0,
            hash: None,
        });
        contract::apply_change(
            &state,
            &cfg,
            contract::Observed {
                kind,
                path: &path,
                old_path: old.map(util::norm).as_deref(),
                is_dir: false,
                file,
            },
        )
        .unwrap();
    };
    let a = root.join("one.txt");
    let b = root.join("two.txt");
    let c = sub.join("three.txt");
    fs::write(&a, b"data").unwrap();
    apply(Created, &a, None);
    fs::rename(&a, &b).unwrap();
    apply(Renamed, &b, Some(&a));
    fs::rename(&b, &c).unwrap();
    apply(Moved, &c, Some(&b));
    for p in [&root, &sub] {
        assert_eq!(
            state
                .db()
                .query_row(
                    "SELECT bytes FROM dir_totals WHERE path=?",
                    [util::norm(p)],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap(),
            4
        );
    }
    assert!(state
        .db()
        .prepare("SELECT 1 FROM files_fts WHERE files_fts MATCH 'name:three'")
        .unwrap()
        .exists([])
        .unwrap());
    fs::remove_file(&c).unwrap();
    apply(Deleted, &c, None);
    assert!(!state
        .db()
        .prepare(
            "SELECT 1 FROM files_fts WHERE files_fts MATCH 'name:three OR name:two OR name:one'"
        )
        .unwrap()
        .exists([])
        .unwrap());
    assert!(!state
        .db()
        .prepare("SELECT 1 FROM dir_totals WHERE bytes>0")
        .unwrap()
        .exists([])
        .unwrap());
}
