use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use walkdir::WalkDir;

pub fn win_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy().replace('/', "\\");
    if s.starts_with(r"\\?\") {
        return PathBuf::from(s);
    }
    if s.starts_with(r"\\") {
        return PathBuf::from(format!(r"\\?\UNC\{}", &s[2..]));
    }
    if p.is_absolute() {
        return PathBuf::from(format!(r"\\?\{}", s));
    }
    PathBuf::from(s)
}

pub fn ensure_dir(p: &Path) -> Result<()> {
    fs::create_dir_all(win_path(p)).with_context(|| format!("创建目录失败: {}", p.display()))
}

pub fn timestamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

pub fn now_iso() -> String {
    chrono::Local::now().to_rfc3339()
}

pub fn dir_stats(path: &Path) -> (u64, u64) {
    if !path.exists() {
        return (0, 0);
    }
    if path.is_file() {
        let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        return (1, len);
    }
    let mut files = 0u64;
    let mut bytes = 0u64;
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if entry.file_type().is_file() {
            files += 1;
            bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    (files, bytes)
}

#[derive(Default, Debug, Clone)]
pub struct CopyStats {
    pub files: u64,
    pub bytes: u64,
    pub errors: Vec<String>,
}

pub fn copy_dir(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    mut on_file: impl FnMut(u64, u64, &Path),
) -> Result<CopyStats> {
    let mut stats = CopyStats::default();
    if !src.exists() {
        return Ok(stats);
    }
    ensure_dir(dst)?;

    for entry in WalkDir::new(src).follow_links(false).into_iter() {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                stats.errors.push(e.to_string());
                continue;
            }
        };
        if cancel.load(Ordering::Relaxed) {
            bail!("操作已取消 / cancelled");
        }
        let path = entry.path();
        let rel = match path.strip_prefix(src) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let target = dst.join(rel);

        if entry.file_type().is_dir() {
            if let Err(e) = fs::create_dir_all(win_path(&target)) {
                stats.errors.push(format!("{}: {}", target.display(), e));
            }
        } else if entry.file_type().is_file() {
            match fs::copy(win_path(path), win_path(&target)) {
                Ok(n) => {
                    stats.files += 1;
                    stats.bytes += n;
                    on_file(stats.files, stats.bytes, path);
                }
                Err(e) => stats.errors.push(format!("{}: {}", path.display(), e)),
            }
        }
    }
    Ok(stats)
}

pub fn copy_file(src: &Path, dst: &Path) -> Result<u64> {
    if let Some(parent) = dst.parent() {
        ensure_dir(parent)?;
    }
    fs::copy(win_path(src), win_path(dst))
        .with_context(|| format!("复制失败: {} -> {}", src.display(), dst.display()))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut f = fs::File::open(win_path(path))
        .with_context(|| format!("打开文件失败: {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn remove_path(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(win_path(path))
            .with_context(|| format!("删除目录失败: {}", path.display()))?;
    } else {
        fs::remove_file(win_path(path))
            .with_context(|| format!("删除文件失败: {}", path.display()))?;
    }
    Ok(())
}

pub fn extract_file_refs(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{file:") {
        let after = &rest[i + 6..];
        if let Some(j) = after.find('}') {
            let p = after[..j].trim();
            if !p.is_empty() {
                out.push(p.to_string());
            }
            rest = &after[j + 1..];
        } else {
            break;
        }
    }
    out
}

pub fn expand_user(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        crate::paths::home_dir().join(rest)
    } else if p == "~" {
        crate::paths::home_dir()
    } else {
        PathBuf::from(p)
    }
}

pub fn open_folder(path: &Path) {
    let _ = Command::new("explorer").arg(path).spawn();
}

fn normalize_lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn is_subpath(child: &Path, parent: &Path) -> bool {
    let c = normalize_lexical(child).to_string_lossy().to_lowercase();
    let p = normalize_lexical(parent).to_string_lossy().to_lowercase();
    c == p || c.starts_with(&(p.clone() + "\\"))
}

pub fn sanitize_file_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    if s.len() > 120 {
        s.truncate(120);
    }
    s
}
