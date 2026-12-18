use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use crate::manifest::{self, DbInfo, Manifest, ManifestItem};
use crate::paths::ResolvedPaths;
use crate::service;
use crate::util::{self, CopyStats};

#[derive(Clone, Debug)]
pub struct BackupOptions {
    pub items: BTreeMap<String, bool>,
    pub target_dir: PathBuf,
    pub project_dirs: Vec<PathBuf>,
    pub make_zip: bool,
    pub stop_service: bool,
    pub verify: bool,
}

impl BackupOptions {
    pub fn item(&self, id: &str) -> bool {
        *self.items.get(id).unwrap_or(&false)
    }
}

#[derive(Debug)]
pub enum JobMsg {
    Log(String),
    Progress(f32, String),
    Done(Result<String, String>),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct CredMapEntry {
    pub backup: String,
    pub original: String,
}

struct PlanItem {
    id: String,
    label: String,
    src: PathBuf,
    dest: String,
    kind: &'static str,
}

fn validate_projects(opts: &BackupOptions) -> Result<Vec<PathBuf>> {
    if !opts.item("project") {
        return Ok(Vec::new());
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in &opts.project_dirs {
        let text = raw.to_string_lossy().trim().to_string();
        if text.is_empty() {
            continue;
        }
        let p = PathBuf::from(text);
        if !p.exists() {
            bail!("项目目录不存在 / project folder not found: {}", p.display());
        }
        if !p.is_dir() {
            bail!("项目路径不是文件夹 / project path is not a folder: {}", p.display());
        }
        let key = util::win_path(&p)
            .to_string_lossy()
            .trim_end_matches('\\')
            .to_lowercase();
        if seen.iter().any(|s| s == &key) {
            continue;
        }
        seen.push(key);
        out.push(p);
    }
    if out.is_empty() {
        bail!("已勾选项目目录，请先添加至少一个项目 / project selected but no project folder chosen");
    }
    Ok(out)
}

fn build_plan(opts: &BackupOptions, paths: &ResolvedPaths, projects: &[PathBuf]) -> Vec<PlanItem> {
    let mut v = Vec::new();
    if opts.item("config") {
        v.push(PlanItem {
            id: "config".to_string(),
            label: "配置 / Config".to_string(),
            src: paths.config.clone(),
            dest: "config".to_string(),
            kind: "dir",
        });
    }
    if opts.item("data") {
        v.push(PlanItem {
            id: "data".to_string(),
            label: "会话与数据 / Data".to_string(),
            src: paths.data.clone(),
            dest: "data".to_string(),
            kind: "dir",
        });
    }
    if opts.item("system") {
        v.push(PlanItem {
            id: "system".to_string(),
            label: "系统级配置 / System config".to_string(),
            src: paths.system.clone(),
            dest: "system".to_string(),
            kind: "dir",
        });
    }
    if opts.item("project") {
        for (idx, project) in projects.iter().enumerate() {
            let name = project
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("project");
            v.push(PlanItem {
                id: format!("project-{}", idx + 1),
                label: format!("项目 / Project: {name}"),
                src: project.clone(),
                dest: format!("projects/{}", idx + 1),
                kind: "dir",
            });
        }
    }
    if opts.item("temp") {
        v.push(PlanItem {
            id: "temp".to_string(),
            label: "临时分析产物 / Temp artifacts".to_string(),
            src: paths.temp.clone(),
            dest: "temp".to_string(),
            kind: "dir",
        });
    }
    if opts.item("creds") {
        v.push(PlanItem {
            id: "creds".to_string(),
            label: "凭据文件 / Credentials".to_string(),
            src: paths.home.clone(),
            dest: "creds".to_string(),
            kind: "creds",
        });
    }
    v
}

fn merge_stats(dst: &mut CopyStats, src: CopyStats) {
    dst.files += src.files;
    dst.bytes += src.bytes;
    dst.errors.extend(src.errors);
}

fn backup_creds(
    paths: &ResolvedPaths,
    staging: &Path,
    cancel: &AtomicBool,
) -> Result<CopyStats> {
    let dst = staging.join("creds");
    util::ensure_dir(&dst)?;
    let mut stats = CopyStats::default();

    let ssh = paths.home.join(".ssh");
    if ssh.exists() {
        let s = util::copy_dir(&ssh, &dst.join("ssh"), cancel, |_, _, _| {})?;
        merge_stats(&mut stats, s);
    }

    let gitconfig = paths.home.join(".gitconfig");
    if gitconfig.exists() {
        let n = util::copy_file(&gitconfig, &dst.join("gitconfig"))?;
        stats.files += 1;
        stats.bytes += n;
    }

    let mut map: Vec<CredMapEntry> = Vec::new();
    for name in ["opencode.jsonc", "opencode.json"] {
        let cfg = paths.config.join(name);
        if !cfg.exists() {
            continue;
        }
        let text = fs::read_to_string(util::win_path(&cfg)).unwrap_or_default();
        for r in util::extract_file_refs(&text) {
            let mut p = util::expand_user(&r);
            if !p.is_absolute() {
                p = paths.config.join(p);
            }
            if !p.exists() || p.is_dir() {
                continue;
            }
            let idx = map.len();
            let fname = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("file");
            let rel = format!("files/{}_{}", idx, util::sanitize_file_name(fname));
            util::copy_file(&p, &dst.join(&rel))?;
            stats.files += 1;
            stats.bytes += fs::metadata(util::win_path(&p)).map(|m| m.len()).unwrap_or(0);
            map.push(CredMapEntry {
                backup: rel,
                original: p.display().to_string(),
            });
        }
    }

    let map_path = dst.join("map.json");
    fs::write(
        util::win_path(&map_path),
        serde_json::to_string_pretty(&map)?,
    )
    .with_context(|| format!("写入凭据映射失败: {}", map_path.display()))?;

    Ok(stats)
}

pub fn run_backup(
    opts: &BackupOptions,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
) -> Result<String> {
    run_backup_inner(opts, paths, tx, cancel, true)
}

#[cfg(test)]
pub(crate) fn run_backup_for_test(
    opts: &BackupOptions,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
) -> Result<String> {
    run_backup_inner(opts, paths, tx, cancel, false)
}

fn run_backup_inner(
    opts: &BackupOptions,
    paths: &ResolvedPaths,
    tx: &Sender<JobMsg>,
    cancel: &AtomicBool,
    enforce_running: bool,
) -> Result<String> {
    let log = |s: String| {
        let _ = tx.send(JobMsg::Log(s));
    };

    let projects = validate_projects(opts)?;
    if opts.target_dir.as_os_str().is_empty() {
        bail!("请选择备份目标目录 / choose a backup target folder");
    }
    util::ensure_dir(&opts.target_dir)?;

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

    let plan = build_plan(opts, paths, &projects);
    if plan.is_empty() {
        bail!("没有选择任何备份项 / nothing selected");
    }

    let staging = opts
        .target_dir
        .join(format!("opencode-backup-{}", util::timestamp()));
    if staging.exists() {
        bail!("目标已存在: {}", staging.display());
    }
    for item in &plan {
        if item.kind == "dir" && util::is_subpath(&staging, &item.src) {
            bail!(
                "备份目录不能位于源目录内部: {}",
                item.src.display()
            );
        }
    }

    let mut total_files = 0u64;
    for item in &plan {
        if item.kind == "creds" {
            let (f, _) = util::dir_stats(&paths.home.join(".ssh"));
            total_files += f;
            total_files += 1;
        } else {
            let (f, _) = util::dir_stats(&item.src);
            total_files += f;
        }
    }

    util::ensure_dir(&staging)?;
    log(format!("开始备份到: {}", staging.display()));

    let mut manifest = Manifest {
        app: manifest::APP_NAME.to_string(),
        format_version: manifest::FORMAT_VERSION,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        created_at: util::now_iso(),
        hostname: manifest::hostname(),
        opencode_version: service::version(),
        items: Vec::new(),
        db: None,
    };

    let mut base_files = 0u64;
    let mut last_pct = -1i32;
    let mut total_errors = 0usize;

    for item in &plan {
        if cancel.load(Ordering::Relaxed) {
            bail!("操作已取消 / cancelled");
        }

        let dest_dir = staging.join(&item.dest);
        let stats = if item.kind == "creds" {
            backup_creds(paths, &staging, cancel)?
        } else if !item.src.exists() {
            log(format!("跳过（不存在）: {}", item.src.display()));
            continue;
        } else if item.src.is_file() {
            util::ensure_dir(&dest_dir)?;
            let n = util::copy_file(&item.src, &dest_dir.join(
                item.src.file_name().unwrap_or_default(),
            ))?;
            CopyStats {
                files: 1,
                bytes: n,
                errors: Vec::new(),
            }
        } else {
            let mut cb = |files: u64, _bytes: u64, path: &Path| {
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
            };
            util::copy_dir(&item.src, &dest_dir, cancel, &mut cb)?
        };

        base_files += stats.files;
        total_errors += stats.errors.len();

        for e in stats.errors.iter().take(20) {
            log(format!("警告: {e}"));
        }

        manifest.items.push(ManifestItem {
            id: item.id.clone(),
            label: item.label.clone(),
            source: item.src.display().to_string(),
            dest: item.dest.clone(),
            kind: item.kind.to_string(),
            file_count: stats.files,
            bytes: stats.bytes,
            sha256: None,
        });

        let _ = tx.send(JobMsg::Progress(
            if total_files > 0 {
                (base_files as f32 / total_files as f32).min(1.0)
            } else {
                1.0
            },
            format!("{}: {} files", item.label, stats.files),
        ));
    }

    if opts.item("data") && paths.db.exists() {
        let src_hash = util::sha256_file(&paths.db)?;
        let size = fs::metadata(util::win_path(&paths.db)).map(|m| m.len()).unwrap_or(0);

        let db_in_data = paths.db.starts_with(&paths.data);
        if !db_in_data {
            util::copy_file(&paths.db, &staging.join("data").join("opencode.db"))?;
            log("数据库位于 data 目录之外，已复制到 data/opencode.db".to_string());
        }

        if let Some(it) = manifest.items.iter_mut().find(|i| i.id == "data") {
            it.sha256 = Some(src_hash.clone());
        }
        manifest.db = Some(DbInfo {
            sha256: src_hash,
            size,
        });
    }

    manifest.save(&staging)?;
    log("已写入 manifest.json".to_string());

    if opts.make_zip {
        let zip_path = staging.with_extension("zip");
        log(format!("正在压缩: {}", zip_path.display()));
        let n = crate::archive::zip_dir(&staging, &zip_path, |count, _| {
            let _ = tx.send(JobMsg::Progress(
                1.0,
                format!("zip: {count} files"),
            ));
        })?;
        log(format!("压缩完成: {} 个文件", n));
    }

    if opts.verify {
        if let Some(db) = &manifest.db {
            let copied = staging.join("data").join("opencode.db");
            if copied.exists() {
                let h = util::sha256_file(&copied)?;
                if &h != &db.sha256 {
                    bail!("校验失败：数据库哈希不一致 / database hash mismatch");
                }
                log("校验通过：数据库哈希一致".to_string());
            }
        }
    }

    let copied_bytes: u64 = manifest.items.iter().map(|i| i.bytes).sum();
    let warn = if total_errors > 0 {
        format!("\n警告 / Warnings: {total_errors} 个文件未能复制（可能缺少管理员权限）")
    } else {
        String::new()
    };
    let msg = format!(
        "备份完成 / Backup complete: {}\n文件: {}，字节: {}{}",
        staging.display(),
        base_files,
        copied_bytes,
        warn
    );
    log(msg.clone());
    Ok(msg)
}
