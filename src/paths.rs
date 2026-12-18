use std::env;
use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ResolvedPaths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    #[allow(dead_code)]
    pub state: PathBuf,
    #[allow(dead_code)]
    pub cache: PathBuf,
    pub system: PathBuf,
    pub db: PathBuf,
    pub temp: PathBuf,
    pub opencode_exe: Option<PathBuf>,
}

pub fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Default"))
}

fn find_opencode_exe() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where").arg("opencode").output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let p = PathBuf::from(line.trim());
                if p.exists() {
                    return Some(p);
                }
            }
        }
    }

    let home = home_dir();
    let candidates = [
        home.join(r".opencode\bin\opencode.exe"),
        home.join(r"AppData\Local\Programs\opencode\opencode.exe"),
        PathBuf::from(r"C:\Program Files\opencode\opencode.exe"),
    ];
    candidates.into_iter().find(|p| p.exists())
}

pub fn resolve() -> ResolvedPaths {
    let home = home_dir();
    let config = home.join(r".config\opencode");
    let data = home.join(r".local\share\opencode");
    let state = home.join(r".local\state\opencode");
    let cache = home.join(r".cache\opencode");
    let system = env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
        .join("opencode");

    let db = match env::var_os("OPENCODE_DB") {
        Some(v) => {
            let p = PathBuf::from(v);
            if p.is_absolute() {
                p
            } else {
                data.join(p)
            }
        }
        None => data.join("opencode.db"),
    };

    let temp = PathBuf::from(r"D:\Personal\Temp\opencode");

    ResolvedPaths {
        home,
        config,
        data,
        state,
        cache,
        system,
        db,
        temp,
        opencode_exe: find_opencode_exe(),
    }
}

/// 检测项目内是否存在 OpenCode 项目级配置（参考 HuaShen 的识别范围）。
pub fn has_opencode_project_config(root: &std::path::Path) -> bool {
    const MARKERS: &[&str] = &[
        "opencode.json",
        "opencode.jsonc",
        ".opencode/opencode.json",
        ".opencode/opencode.jsonc",
        ".opencode/agent",
        ".opencode/agents",
        ".opencode/command",
        ".opencode/commands",
        ".opencode/skill",
        ".opencode/skills",
        ".opencode/plugin",
        ".opencode/plugins",
    ];
    root.is_dir() && MARKERS.iter().any(|rel| root.join(rel).exists())
}
