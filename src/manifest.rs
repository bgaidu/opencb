use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const APP_NAME: &str = "opencode-migrator";
pub const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Manifest {
    pub app: String,
    pub format_version: u32,
    pub app_version: String,
    pub created_at: String,
    pub hostname: String,
    pub opencode_version: Option<String>,
    pub items: Vec<ManifestItem>,
    pub db: Option<DbInfo>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ManifestItem {
    pub id: String,
    pub label: String,
    pub source: String,
    pub dest: String,
    pub kind: String,
    pub file_count: u64,
    pub bytes: u64,
    pub sha256: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DbInfo {
    pub sha256: String,
    pub size: u64,
}

impl Manifest {
    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join("manifest.json");
        let text = serde_json::to_string_pretty(self)?;
        fs::write(crate::util::win_path(&path), text)
            .with_context(|| format!("写入 manifest 失败: {}", path.display()))?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(crate::util::win_path(path))
            .with_context(|| format!("读取 manifest 失败: {}", path.display()))?;
        let m: Manifest = serde_json::from_str(&text).context("manifest.json 格式无效")?;
        if m.app != APP_NAME {
            bail!(
                "该目录不是 {} 的备份 / not a {} backup",
                crate::APP_NAME,
                crate::APP_NAME
            );
        }
        if m.format_version > FORMAT_VERSION {
            bail!("备份格式版本过新 / backup format is newer than this app");
        }
        Ok(m)
    }
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "unknown".to_string())
}
