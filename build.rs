use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=AppIcon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest_dir.join("AppIcon.ico");

    let mut res = winresource::WindowsResource::new();
    res.set_icon(&icon.to_string_lossy());
    res.set("ProductName", "opencode备份还原助手");
    res.set("FileDescription", "opencode备份还原助手");
    res.set("CompanyName", "bgaidu");
    res.set("LegalCopyright", "Copyright (C) 2026 bgaidu");
    res.set("OriginalFilename", "opencode-migrator.exe");
    res.set("ProductVersion", "0.0.1");
    res.set("FileVersion", "0.0.1");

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
