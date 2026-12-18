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
    pub project: PathBuf,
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

    let project = PathBuf::from(r"D:\soft\myapp\myqiandao");
    let temp = PathBuf::from(r"D:\Personal\Temp\opencode");

    ResolvedPaths {
        home,
        config,
        data,
        state,
        cache,
        system,
        db,
        project,
        temp,
        opencode_exe: find_opencode_exe(),
    }
}
