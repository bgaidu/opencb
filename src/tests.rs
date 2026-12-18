use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::channel;

use crate::backup::{run_backup_for_test, BackupOptions};
use crate::manifest::{Manifest, ManifestItem};
use crate::paths::{self, ResolvedPaths};
use crate::restore::{self, RestoreMode, RestoreOptions};
use crate::util;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "opencode-migrator-test-{tag}-{}-{nanos}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = util::remove_path(&self.0);
    }
}

fn test_paths(root: &Path) -> ResolvedPaths {
    ResolvedPaths {
        home: root.join("home"),
        config: root.join("home/.config/opencode"),
        data: root.join("home/.local/share/opencode"),
        state: root.join("home/.local/state/opencode"),
        cache: root.join("home/.cache/opencode"),
        system: root.join("programdata/opencode"),
        db: root.join("home/.local/share/opencode/opencode.db"),
        temp: root.join("temp"),
        opencode_exe: None,
    }
}

fn project_items(items: &[String]) -> BTreeMap<String, bool> {
    items.iter().map(|id| (id.clone(), true)).collect()
}

fn only_backup_dir(target: &Path) -> PathBuf {
    let mut dirs: Vec<PathBuf> = fs::read_dir(target)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with("opencode-backup-"))
                    .unwrap_or(false)
        })
        .collect();
    assert_eq!(dirs.len(), 1, "expected one backup folder, got {dirs:?}");
    dirs.remove(0)
}

#[test]
fn detects_project_config_markers() {
    let tmp = TempDir::new("markers");
    let root = tmp.path().join("proj");
    fs::create_dir_all(&root).unwrap();
    assert!(!paths::has_opencode_project_config(&root));

    fs::write(root.join("opencode.json"), "{}").unwrap();
    assert!(paths::has_opencode_project_config(&root));

    let other = tmp.path().join("proj2");
    fs::create_dir_all(other.join(".opencode/agents")).unwrap();
    assert!(paths::has_opencode_project_config(&other));
}

#[test]
fn backs_up_and_restores_multiple_projects() {
    let tmp = TempDir::new("multi");
    let root = tmp.path();
    let paths = test_paths(root);

    let project_a = root.join("project-a");
    let project_b = root.join("project-b");
    fs::create_dir_all(&project_a).unwrap();
    fs::create_dir_all(project_b.join(".opencode/agents")).unwrap();
    fs::write(project_a.join("opencode.json"), "{\"a\":1}").unwrap();
    fs::write(project_a.join("src.txt"), "hello-a").unwrap();
    fs::write(project_b.join(".opencode/agents/demo.md"), "agent-b").unwrap();
    fs::write(project_b.join("readme.txt"), "hello-b").unwrap();

    let target_dir = root.join("backups");
    let opts = BackupOptions {
        items: project_items(&["project".to_string()]),
        target_dir: target_dir.clone(),
        project_dirs: vec![project_a.clone(), project_b.clone()],
        make_zip: false,
        stop_service: false,
        verify: false,
    };
    let (tx, _rx) = channel();
    run_backup_for_test(&opts, &paths, &tx, &AtomicBool::new(false)).expect("backup should succeed");

    let backup_dir = only_backup_dir(&target_dir);
    let loaded = restore::load_backup(&backup_dir).expect("load backup");
    let ids: Vec<&str> = loaded.manifest.items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, vec!["project-1", "project-2"]);
    assert_eq!(
        loaded.manifest.items[0].source,
        project_a.display().to_string()
    );
    assert_eq!(
        loaded.manifest.items[1].source,
        project_b.display().to_string()
    );
    assert_eq!(
        fs::read_to_string(backup_dir.join("projects/1/src.txt")).unwrap(),
        "hello-a"
    );
    assert_eq!(
        fs::read_to_string(backup_dir.join("projects/2/.opencode/agents/demo.md")).unwrap(),
        "agent-b"
    );

    let restore_a = root.join("restore-a");
    let restore_b = root.join("restore-b");
    fs::create_dir_all(&restore_a).unwrap();
    fs::write(restore_a.join("old.txt"), "old").unwrap();
    fs::create_dir_all(&restore_b).unwrap();

    let mut project_targets = BTreeMap::new();
    project_targets.insert("project-1".to_string(), restore_a.clone());
    project_targets.insert("project-2".to_string(), restore_b.clone());
    let restore_opts = RestoreOptions {
        backup_path: backup_dir.clone(),
        items: project_items(&["project-1".to_string(), "project-2".to_string()]),
        mode: RestoreMode::Current,
        project_targets,
        stop_service: false,
        restart_service: false,
        verify: false,
    };
    let (tx, _rx) = channel();
    restore::run_restore_for_test(
        &restore_opts,
        &loaded,
        &paths,
        &tx,
        &AtomicBool::new(false),
    )
    .expect("restore should succeed");

    assert_eq!(
        fs::read_to_string(restore_a.join("src.txt")).unwrap(),
        "hello-a"
    );
    assert!(!restore_a.join("old.txt").exists());
    assert_eq!(
        fs::read_to_string(restore_b.join(".opencode/agents/demo.md")).unwrap(),
        "agent-b"
    );
    assert_eq!(
        fs::read_to_string(restore_b.join("readme.txt")).unwrap(),
        "hello-b"
    );

    let pre_dirs: Vec<PathBuf> = fs::read_dir(&backup_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".pre-restore-"))
                .unwrap_or(false)
        })
        .collect();
    assert_eq!(pre_dirs.len(), 1, "expected a pre-restore backup");
    assert_eq!(
        fs::read_to_string(pre_dirs[0].join("project-1/old.txt")).unwrap(),
        "old"
    );
}

#[test]
fn restores_legacy_single_project_item() {
    let tmp = TempDir::new("legacy");
    let root = tmp.path();
    let paths = test_paths(root);

    let source = root.join("legacy-project");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("keep.txt"), "current-content").unwrap();

    let backup_dir = root.join("legacy-backup");
    fs::create_dir_all(backup_dir.join("project")).unwrap();
    fs::write(backup_dir.join("project/keep.txt"), "backup-content").unwrap();
    let manifest = Manifest {
        app: "opencode-migrator".to_string(),
        format_version: 1,
        app_version: "0.0.1".to_string(),
        created_at: util::now_iso(),
        hostname: "test".to_string(),
        opencode_version: None,
        items: vec![ManifestItem {
            id: "project".to_string(),
            label: "项目目录 / Project".to_string(),
            source: source.display().to_string(),
            dest: "project".to_string(),
            kind: "dir".to_string(),
            file_count: 1,
            bytes: 14,
            sha256: None,
        }],
        db: None,
    };
    manifest.save(&backup_dir).unwrap();

    let loaded = restore::load_backup(&backup_dir).expect("load legacy backup");
    let opts = RestoreOptions {
        backup_path: backup_dir.clone(),
        items: project_items(&["project".to_string()]),
        mode: RestoreMode::Original,
        project_targets: BTreeMap::new(),
        stop_service: false,
        restart_service: false,
        verify: false,
    };
    let (tx, _rx) = channel();
    restore::run_restore_for_test(&opts, &loaded, &paths, &tx, &AtomicBool::new(false))
        .expect("legacy restore should succeed");

    assert_eq!(
        fs::read_to_string(source.join("keep.txt")).unwrap(),
        "backup-content"
    );
}

#[test]
fn rejects_missing_or_empty_project_selection() {
    let tmp = TempDir::new("validate");
    let root = tmp.path();
    let paths = test_paths(root);

    let (tx, _rx) = channel();
    let empty = BackupOptions {
        items: project_items(&["project".to_string()]),
        target_dir: root.join("backups"),
        project_dirs: Vec::new(),
        make_zip: false,
        stop_service: false,
        verify: false,
    };
    assert!(run_backup_for_test(&empty, &paths, &tx, &AtomicBool::new(false)).is_err());

    let missing = BackupOptions {
        items: project_items(&["project".to_string()]),
        target_dir: root.join("backups"),
        project_dirs: vec![root.join("does-not-exist")],
        make_zip: false,
        stop_service: false,
        verify: false,
    };
    assert!(run_backup_for_test(&missing, &paths, &tx, &AtomicBool::new(false)).is_err());
}
