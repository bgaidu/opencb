use anyhow::{bail, Result};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::backup::{CredMapEntry, JobMsg};
use crate::manifest::{Manifest, ManifestItem};
use crate::paths::ResolvedPaths;
use crate::service;
use crate::util::{self, CopyStats};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RestoreMode {
    Current,
    Original,
}

#[derive(Clone, Debug)]
pub struct RestoreOptions {
    pub backup_path: PathBuf,
    pub items: BTreeMap<String, bool>,
    pub mode: RestoreMode,
    pub project_targets: BTreeMap<String, PathBuf>,
    pub stop_service: bool,
    pub restart_service: bool,
    pub verify: bool,
}

pub fn is_project_item(id: &str) -> bool {
    id == "project" || id.starts_with("project-")
}

impl RestoreOptions {
    pub fn item(&self, id: &str) -> bool {
        *self.items.get(id).unwrap_or(&false)
    }
}

pub struct LoadedBackup {
    pub manifest: Manifest,
    pub root: PathBuf,
    pub temp: Option<PathBuf>,
}

impl Drop for LoadedBackup {
    fn drop(&mut self) {
        if let Some(t) = &self.temp {
            let _ = util::remove_path(t);
        }
    }
}

pub fn load_backup(path: &Path) -> Result<LoadedBackup> {
    if !path.exists() {
        bail!("备份路径不存在 / backup path not found: {}", path.display());
    }

    if path.is_file() {
        let temp = std::env::temp_dir().join(format!(
            "opencode-migrator-restore-{}",
            util::timestamp()
        ));
        util::ensure_dir(&temp)?;
        if let Err(e) = crate::archive::extract_zip(path, &temp) {
            let _ = util::remove_path(&temp);
            return Err(e);
        }
        let manifest = match Manifest::load(&temp.join("manifest.json")) {
            Ok(m) => m,
            Err(e) => {
                let _ = util::remove_path(&temp);
                return Err(e);
            }
        };
        return Ok(LoadedBackup {
            manifest,
            root: temp.clone(),
            temp: Some(temp),
        });
    }

    let manifest = Manifest::load(&path.join("manifest.json"))?;
    Ok(LoadedBackup {
        manifest,
        root: path.to_path_buf(),
        temp: None,
    })
}

fn target_for(id: &str, paths: &ResolvedPaths) -> Option<PathBuf> {
    match id {
        "config" => Some(paths.config.clone()),
        "data" => Some(paths.data.clone()),
        "system" => Some(paths.system.clone()),
        "temp" => Some(paths.temp.clone()),
        "creds" => Some(paths.home.clone()),
        _ => None,
    }
}

fn merge_stats(dst: &mut CopyStats, src: CopyStats) {
    dst.files += src.files;
    dst.bytes += src.bytes;
    dst.errors.extend(src.errors);
}

fn old_home(manifest: &Manifest) -> PathBuf {
    manifest
        .items
        .iter()
        .find(|i| i.id == "creds")
        .map(|i| PathBuf::from(&i.source))
        .unwrap_or_else(crate::paths::home_dir)
}

fn restore_creds(
    root: &Path,
    paths: &ResolvedPaths,
    old_home: &Path,
    mode: RestoreMode,
    cancel: &AtomicBool,
    log: &impl Fn(String),
) -> Result<CopyStats> {
    let creds = root.join("creds");
    let mut stats = CopyStats::default();
    if !creds.exists() {
        return Ok(stats);
    }

    let ssh = creds.join("ssh");
    if ssh.exists() {
        let dest = paths.home.join(".ssh");
        if dest.exists() {
            util::remove_path(&dest)?;
        }
        let s = util::copy_dir(&ssh, &dest, cancel, |_, _, _| {})?;
        merge_stats(&mut stats, s);
        log(format!("已还原: {}", dest.display()));
    }

    let gc = creds.join("gitconfig");
    if gc.exists() {
        let dest = paths.home.join(".gitconfig");
        let n = util::copy_file(&gc, &dest)?;
        stats.files += 1;
        stats.bytes += n;
        log(format!("已还原: {}", dest.display()));
    }

    let map_path = creds.join("map.json");
    if map_path.exists() {
        let text = fs::read_to_string(util::win_path(&map_path))?;
        let map: Vec<CredMapEntry> = serde_json::from_str(&text).unwrap_or_default();
        for e in map {
            let mut target = PathBuf::from(&e.original);
            if mode == RestoreMode::Current {
                if let Ok(rel) = target.strip_prefix(old_home) {
                    target = paths.home.join(rel);
                }
            }
            let src = creds.join(&e.backup);
            if src.exists() {
                let n = util::copy_file(&src, &target)?;
                stats.files += 1;
                stats.bytes += n;
                log(format!("已还原凭据文件: {}", target.display()));
            }
        }
    }

    Ok(stats)
}

fn pre_backup(
    item: &ManifestItem,
    dest: &Path,
    pre_dir: &Path,
    paths: &ResolvedPaths,
    root: &Path,
    old_home: &Path,
    mode: RestoreMode,
    cancel: &AtomicBool,
    log: &impl Fn(String),
) -> Result<()> {
    if item.id == "creds" {
        let ssh = paths.home.join(".ssh");
        if ssh.exists() {
            util::copy_dir(&ssh, &pre_dir.join("creds/ssh"), cancel, |_, _, _| {})?;
        }
        let gc = paths.home.join(".gitconfig");
        if gc.exists() {
            util::copy_file(&gc, &pre_dir.join("creds/gitconfig"))?;
        }
        let map_path = root.join("creds/map.json");
        if map_path.exists() {
            let text = fs::read_to_string(util::win_path(&map_path)).unwrap_or_default();
            let map: Vec<CredMapEntry> = serde_json::from_str(&text).unwrap_or_default();
            for (i, e) in map.iter().enumerate() {
                let mut target = PathBuf::from(&e.original);
                if mode == RestoreMode::Current {
                    if let Ok(rel) = target.strip_prefix(old_home) {
                        target = paths.home.join(rel);
                    }
                }
                if target.exists() {
                    util::copy_file(&target, &pre_dir.join(format!("creds/files/{i}")))?;
                }
            }
        }
        log("已预备份凭据文件".to_string());
        return Ok(());
    }

    if dest.exists() {
        if dest.is_dir() {
            util::copy_dir(dest, &pre_dir.join(&item.id), cancel, |_, _, _| {})?;
        } else {
            util::copy_file(dest, &pre_dir.join(&item.id))?;
        }
        log(format!("已预备份: {}", dest.display()));
    }
    Ok(())
}

pub fn run_restore(
    opts: &RestoreOptions,
    loaded: &LoadedBackup,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
) -> Result<String> {
    run_restore_inner(opts, loaded, paths, tx, cancel, true)
}

#[cfg(test)]
pub(crate) fn run_restore_for_test(
    opts: &RestoreOptions,
    loaded: &LoadedBackup,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
) -> Result<String> {
    run_restore_inner(opts, loaded, paths, tx, cancel, false)
}

fn run_restore_inner(
    opts: &RestoreOptions,
    loaded: &LoadedBackup,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
    enforce_running: bool,
) -> Result<String> {
    let log = |s: String| {
        let _ = tx.send(JobMsg::Log(s));
    };

    let selected: Vec<ManifestItem> = loaded
        .manifest
        .items
        .iter()
        .filter(|i| opts.item(&i.id))
        .cloned()
        .collect();
    if selected.is_empty() {
        bail!("没有选择要还原的项目 / nothing selected");
    }

    if opts.mode == RestoreMode::Current {
        for item in &selected {
            if is_project_item(&item.id) {
                let ok = opts
                    .project_targets
                    .get(&item.id)
                    .map(|p| !p.as_os_str().is_empty())
                    .unwrap_or(false);
                if !ok {
                    bail!(
                        "请为项目选择还原目标文件夹 / choose a restore target folder for project: {}",
                        item.source
                    );
                }
            }
        }
    }

    if enforce_running && service::is_running() {
        if opts.stop_service {
            log("检测到 OpenCode 正在运行，尝试停止服务...".to_string());
            service::stop_service()?;
            std::thread::sleep(Duration::from_millis(800));
            if service::is_running() {
                bail!("OpenCode 仍在运行，请手动关闭后重试 / OpenCode is still running");
            }
        } else {
            bail!("OpenCode 正在运行，请关闭它或勾选“自动停止服务” / OpenCode is running");
        }
    }

    if cancel.load(Ordering::Relaxed) {
        bail!("操作已取消 / cancelled");
    }

    let base = if opts.backup_path.is_dir() {
        opts.backup_path.clone()
    } else {
        opts.backup_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };
    let pre_dir = base.join(format!(".pre-restore-{}", util::timestamp()));

    let total_files: u64 = selected.iter().map(|i| i.file_count).sum();
    let mut base_files = 0u64;
    let mut last_pct = -1i32;
    let oh = old_home(&loaded.manifest);

    for item in &selected {
        if cancel.load(Ordering::Relaxed) {
            bail!("操作已取消 / cancelled");
        }

        let dest = if is_project_item(&item.id) {
            if opts.mode == RestoreMode::Original {
                PathBuf::from(&item.source)
            } else {
                opts.project_targets
                    .get(&item.id)
                    .cloned()
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "请为项目选择还原目标文件夹 / choose a restore target folder for project: {}",
                            item.source
                        )
                    })?
            }
        } else if opts.mode == RestoreMode::Current {
            match target_for(&item.id, paths) {
                Some(p) => p,
                None => {
                    log(format!("跳过未知项: {}", item.id));
                    continue;
                }
            }
        } else {
            PathBuf::from(&item.source)
        };

        if dest.as_os_str().is_empty() {
            bail!(
                "还原目标路径为空 / restore target is empty: {}",
                item.label
            );
        }
        if util::is_subpath(&loaded.root, &dest) || util::is_subpath(&dest, &loaded.root) {
            bail!(
                "还原目标不能与备份目录重叠 / restore target must not overlap the backup folder: {}",
                dest.display()
            );
        }

        pre_backup(
            item, &dest, &pre_dir, paths, &loaded.root, &oh, opts.mode, cancel, &log,
        )?;

        if item.id == "creds" {
            let stats = restore_creds(&loaded.root, paths, &oh, opts.mode, cancel, &log)?;
            base_files += stats.files;
            for e in stats.errors.iter().take(20) {
                log(format!("警告: {e}"));
            }
            continue;
        }

        let src = loaded.root.join(&item.dest);
        if !src.exists() {
            log(format!("跳过（备份中不存在）: {}", src.display()));
            continue;
        }

        if dest.exists() {
            util::remove_path(&dest)?;
        }

        let stats = if src.is_dir() {
            let mut cb = |files: u64, bytes: u64, path: &Path| {
                let f = base_files + files;
                let pct = if total_files > 0 {
                    (f as f32 / total_files as f32 * 100.0) as i32
                } else {
                    0
                };
                if pct != last_pct {
                    last_pct = pct;
                    let _ = tx.send(JobMsg::Progress(
                        pct as f32 / 100.0,
                        format!("{} ({}/{})", path.display(), f, total_files),
                    ));
                }
                let _ = bytes;
            };
            util::copy_dir(&src, &dest, cancel, &mut cb)?
        } else {
            let n = util::copy_file(&src, &dest)?;
            CopyStats {
                files: 1,
                bytes: n,
                errors: Vec::new(),
            }
        };

        base_files += stats.files;
        for e in stats.errors.iter().take(20) {
            log(format!("警告: {e}"));
        }
        log(format!("已还原: {} -> {}", item.dest, dest.display()));
    }

    if opts.item("data") && !paths.db.starts_with(&paths.data) {
        let staged = loaded.root.join("data").join("opencode.db");
        if staged.exists() {
            util::copy_file(&staged, &paths.db)?;
            log(format!("数据库已还原到: {}", paths.db.display()));
        }
    }

    if opts.verify {
        if let Some(db) = &loaded.manifest.db {
            if paths.db.exists() {
                let h = util::sha256_file(&paths.db)?;
                if h != db.sha256 {
                    bail!("校验失败：数据库哈希不一致 / database hash mismatch");
                }
                log("校验通过：数据库哈希一致".to_string());
            }
        }
    }

    if opts.restart_service {
        match service::start_service() {
            Ok(()) => log("已尝试重启 OpenCode 服务".to_string()),
            Err(e) => log(format!("重启服务失败（可手动启动）: {e:#}")),
        }
    }

    let msg = format!("还原完成 / Restore complete: {}", base.display());
    log(msg.clone());
    Ok(msg)
}
