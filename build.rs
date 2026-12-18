use std::path::{Path, PathBuf};

fn version_parts(raw: &str) -> Vec<u64> {
    raw.split('.')
        .map(|s| s.trim().parse::<u64>().expect("VERSION 中的版本号必须是数字"))
        .collect()
}

fn main() {
    println!("cargo:rerun-if-changed=AppIcon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=VERSION");

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let version_raw = std::fs::read_to_string(manifest_dir.join("VERSION"))
        .expect("读取 VERSION 失败 / failed to read VERSION")
        .trim()
        .trim_start_matches('v')
        .to_string();
    let parts = version_parts(&version_raw);
    if parts.len() < 2 || parts.len() > 4 {
        panic!("VERSION 格式无效 / invalid VERSION format: {version_raw}");
    }
    let semantic = parts
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(".");
    let display_version = format!("v{version_raw}");
    println!("cargo:rustc-env=APP_VERSION={display_version}");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let icon = manifest_dir.join("AppIcon.ico");

    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon.to_string_lossy());
    res.set("ProductName", "opencode备份还原助手");
    res.set("FileDescription", "opencode备份还原助手");
    res.set("CompanyName", "bgaidu");
    res.set("LegalCopyright", "Copyright (C) 2026 bgaidu");
    res.set("OriginalFilename", "opencode-migrator.exe");
    res.set("ProductVersion", &semantic);
    res.set("FileVersion", &semantic);

    // GNU 工具链下 winresource 默认只按裸名字查找 windres/ar；
    // 从 RUSTC 路径推导工具链 bin 目录，显式指定工具，避免 PATH 中找不到。
    if std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default() == "gnu" {
        if let Ok(rustc) = std::env::var("RUSTC") {
            if let Some(bin) = Path::new(&rustc).parent() {
                let windres = bin.join("windres.exe");
                let ar = bin.join("ar.exe");
                if windres.exists() {
                    res.set_windres_path(&windres.to_string_lossy());
                }
                if ar.exists() {
                    res.set_ar_path(&ar.to_string_lossy());
                }
            }
        }
    }

    res.compile().expect("failed to compile Windows resources");
}
