use anyhow::{Context, Result};
use std::fs;
use std::io;
use std::path::Path;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;

use crate::util;

pub fn zip_dir(src: &Path, zip_path: &Path, mut on_file: impl FnMut(u64, &Path)) -> Result<u64> {
    if let Some(parent) = zip_path.parent() {
        util::ensure_dir(parent)?;
    }
    let file = fs::File::create(util::win_path(zip_path))
        .with_context(|| format!("创建 zip 失败: {}", zip_path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o644);

    let mut count = 0u64;
    for entry in WalkDir::new(src).follow_links(false).into_iter().flatten() {
        let path = entry.path();
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = path.strip_prefix(src)?;
        let name = rel.to_string_lossy().replace('\\', "/");
        zip.start_file(name, options.clone())?;
        let mut f = fs::File::open(util::win_path(path))?;
        io::copy(&mut f, &mut zip)?;
        count += 1;
        on_file(count, path);
    }
    zip.finish()?;
    Ok(count)
}

pub fn extract_zip(zip_path: &Path, dst: &Path) -> Result<u64> {
    let file = fs::File::open(util::win_path(zip_path))
        .with_context(|| format!("打开 zip 失败: {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("读取 zip 失败: {}", zip_path.display()))?;
    util::ensure_dir(dst)?;

    let mut count = 0u64;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let out = match entry.enclosed_name() {
            Some(p) => dst.join(p),
            None => continue,
        };
        if entry.is_dir() {
            fs::create_dir_all(util::win_path(&out))?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(util::win_path(parent))?;
            }
            let mut f = fs::File::create(util::win_path(&out))?;
            io::copy(&mut entry, &mut f)?;
            count += 1;
        }
    }
    Ok(count)
}
