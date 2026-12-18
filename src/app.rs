use eframe::egui;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

use crate::backup::{self, BackupOptions, JobMsg};
use crate::i18n::{t, Lang};
use crate::paths::{self, ResolvedPaths};
use crate::restore::{self, LoadedBackup, RestoreMode, RestoreOptions};
use crate::service;
use crate::util;

const ITEMS: &[(&str, &str, &str)] = &[
    ("config", "OpenCode 配置", "Config"),
    ("data", "会话与数据", "Sessions & data"),
    ("system", "系统级配置", "System config"),
    ("project", "项目目录", "Project folder"),
    ("temp", "临时分析产物", "Temp artifacts"),
    ("creds", "凭据文件", "Credentials"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Backup,
    Restore,
    Settings,
    Log,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Settings {
    lang: String,
    target_dir: String,
    make_zip: bool,
    stop_service: bool,
    verify: bool,
    items: BTreeMap<String, bool>,
    #[serde(default)]
    project_dirs: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let mut items = BTreeMap::new();
        for (id, _, _) in ITEMS {
            items.insert((*id).to_string(), true);
        }
        let target = if PathBuf::from(r"D:\").exists() {
            r"D:\opencode-backup".to_string()
        } else {
            paths::home_dir()
                .join("opencode-backup")
                .display()
                .to_string()
        };
        Self {
            lang: "zh".to_string(),
            target_dir: target,
            make_zip: false,
            stop_service: true,
            verify: true,
            items,
            project_dirs: Vec::new(),
        }
    }
}

fn appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(paths::home_dir)
        .join("opencode-migrator")
}

impl Settings {
    fn path() -> PathBuf {
        appdata_dir().join("settings.json")
    }

    fn load() -> Self {
        let p = Self::path();
        if let Ok(text) = std::fs::read_to_string(util::win_path(&p)) {
            if let Ok(s) = serde_json::from_str::<Settings>(&text) {
                return s;
            }
        }
        Self::default()
    }

    fn save(&self) {
        let dir = appdata_dir();
        let _ = util::ensure_dir(&dir);
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(util::win_path(&Self::path()), text);
        }
    }
}

struct Job {
    rx: Receiver<JobMsg>,
    cancel: Arc<AtomicBool>,
    progress: f32,
}

pub struct App {
    lang: Lang,
    tab: Tab,
    paths: ResolvedPaths,
    settings: Settings,
    running: bool,
    opencode_version: Option<String>,
    log: Vec<String>,
    job: Option<Job>,
    status: String,
    restore_path: String,
    loaded: Option<LoadedBackup>,
    restore_items: BTreeMap<String, bool>,
    restore_mode: RestoreMode,
    restore_project_targets: BTreeMap<String, String>,
    restore_stop: bool,
    restore_restart: bool,
    restore_verify: bool,
    about_open: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let settings = Settings::load();
        let lang = Lang::from_code(&settings.lang);
        let paths = paths::resolve();
        let running = service::is_running();
        let opencode_version = service::version();

        let mut app = Self {
            lang,
            tab: Tab::Backup,
            paths,
            settings,
            running,
            opencode_version,
            log: Vec::new(),
            job: None,
            status: String::new(),
            restore_path: String::new(),
            loaded: None,
            restore_items: BTreeMap::new(),
            restore_mode: RestoreMode::Current,
            restore_project_targets: BTreeMap::new(),
            restore_stop: true,
            restore_restart: true,
            restore_verify: true,
            about_open: false,
        };
        app.push_log("就绪 / Ready".to_string());
        app.push_log(format!("配置目录: {}", app.paths.config.display()));
        app.push_log(format!("数据目录: {}", app.paths.data.display()));
        app
    }

    fn push_log(&mut self, s: String) {
        self.log.push(s);
        if self.log.len() > 2000 {
            let cut = self.log.len() - 2000;
            self.log.drain(0..cut);
        }
    }

    fn poll_job(&mut self, ctx: &egui::Context) {
        let mut logs: Vec<String> = Vec::new();
        let mut status: Option<String> = None;
        let mut done: Option<Result<String, String>> = None;

        if let Some(job) = &mut self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(JobMsg::Log(s)) => logs.push(s),
                    Ok(JobMsg::Progress(p, s)) => {
                        job.progress = p;
                        status = Some(s);
                    }
                    Ok(JobMsg::Done(r)) => {
                        done = Some(r);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = Some(Err("后台任务异常结束 / worker disconnected".to_string()));
                        break;
                    }
                }
            }
            if done.is_none() {
                ctx.request_repaint_after(Duration::from_millis(150));
            }
        }

        for l in logs {
            self.push_log(l);
        }
        if let Some(s) = status {
            self.status = s;
        }
        if let Some(r) = done {
            match r {
                Ok(s) => {
                    self.status = s;
                    self.push_log("完成 / Done".to_string());
                }
                Err(e) => {
                    self.status = format!("失败 / Failed: {e}");
                    self.push_log(format!("错误 / Error: {e}"));
                }
            }
            self.job = None;
            self.running = service::is_running();
        }
    }

    fn start_backup(&mut self) {
        let mut project_dirs: Vec<PathBuf> = Vec::new();
        if *self.settings.items.get("project").unwrap_or(&false) {
            for raw in &self.settings.project_dirs {
                let text = raw.trim();
                if text.is_empty() {
                    continue;
                }
                let p = PathBuf::from(text);
                if !p.exists() || !p.is_dir() {
                    let msg = format!(
                        "项目目录不存在或不是文件夹 / invalid project folder: {}",
                        p.display()
                    );
                    self.status = msg.clone();
                    self.push_log(msg);
                    return;
                }
                project_dirs.push(p);
            }
            if project_dirs.is_empty() {
                let msg =
                    "已勾选项目目录，请先添加至少一个项目 / add at least one project folder"
                        .to_string();
                self.status = msg.clone();
                self.push_log(msg);
                return;
            }
        }
        let opts = BackupOptions {
            items: self.settings.items.clone(),
            target_dir: PathBuf::from(&self.settings.target_dir),
            project_dirs,
            make_zip: self.settings.make_zip,
            stop_service: self.settings.stop_service,
            verify: self.settings.verify,
        };
        if opts.target_dir.as_os_str().is_empty() {
            self.status = t(self.lang, "请选择目标目录", "Choose a target folder").to_string();
            return;
        }

        self.settings.save();
        self.push_log("开始备份 / Starting backup".to_string());
        let paths = self.paths.clone();
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            let res = backup::run_backup(&opts, &paths, &tx, &c);
            let _ = tx.send(JobMsg::Done(res.map_err(|e| format!("{e:#}"))));
        });
        self.job = Some(Job {
            rx,
            cancel,
            progress: 0.0,
        });
        self.status = t(self.lang, "备份中...", "Backing up...").to_string();
    }

    fn start_restore(&mut self) {
        if self.loaded.is_none() {
            self.status = t(self.lang, "请先加载备份", "Load a backup first").to_string();
            return;
        }
        if self.restore_mode == RestoreMode::Current {
            if let Some(loaded) = &self.loaded {
                for item in &loaded.manifest.items {
                    let checked = *self.restore_items.get(&item.id).unwrap_or(&false);
                    if checked && restore::is_project_item(&item.id) {
                        let ok = self
                            .restore_project_targets
                            .get(&item.id)
                            .map(|s| !s.trim().is_empty())
                            .unwrap_or(false);
                        if !ok {
                            let msg = format!(
                                "请为项目选择还原目标文件夹 / choose a restore folder for: {}",
                                item.source
                            );
                            self.status = msg.clone();
                            self.push_log(msg);
                            return;
                        }
                    }
                }
            }
        }
        let Some(loaded) = self.loaded.take() else {
            return;
        };
        let project_targets: BTreeMap<String, PathBuf> = self
            .restore_project_targets
            .iter()
            .filter(|(_, v)| !v.trim().is_empty())
            .map(|(k, v)| (k.clone(), PathBuf::from(v.trim())))
            .collect();
        let opts = RestoreOptions {
            backup_path: PathBuf::from(&self.restore_path),
            items: self.restore_items.clone(),
            mode: self.restore_mode,
            project_targets,
            stop_service: self.restore_stop,
            restart_service: self.restore_restart,
            verify: self.restore_verify,
        };
        let paths = self.paths.clone();
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        std::thread::spawn(move || {
            let res = restore::run_restore(&opts, &loaded, &paths, &tx, &c);
            let _ = tx.send(JobMsg::Done(res.map_err(|e| format!("{e:#}"))));
        });
        self.job = Some(Job {
            rx,
            cancel,
            progress: 0.0,
        });
        self.status = t(self.lang, "还原中...", "Restoring...").to_string();
        self.push_log("开始还原 / Starting restore".to_string());
    }

    fn load_backup(&mut self) {
        let p = PathBuf::from(&self.restore_path);
        match restore::load_backup(&p) {
            Ok(l) => {
                self.restore_items.clear();
                self.restore_project_targets.clear();
                for it in &l.manifest.items {
                    self.restore_items.insert(it.id.clone(), true);
                    if restore::is_project_item(&it.id) {
                        self.restore_project_targets
                            .insert(it.id.clone(), String::new());
                    }
                }
                self.push_log(format!(
                    "已加载备份 / Loaded backup: {} items",
                    l.manifest.items.len()
                ));
                self.loaded = Some(l);
                self.status = t(self.lang, "备份已加载", "Backup loaded").to_string();
            }
            Err(e) => {
                self.status = format!("加载失败 / Load failed: {e:#}");
                self.push_log(format!("加载失败 / Load failed: {e:#}"));
            }
        }
    }

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let lang = self.lang;
                ui.menu_button(t(lang, "关于", "About"), |ui| {
                    if ui
                        .button(t(lang, "关于本程序", "About this app"))
                        .clicked()
                    {
                        self.about_open = true;
                        ui.close_menu();
                    }
                });
                ui.separator();
                ui.heading(format!("{} {}", crate::APP_NAME, crate::APP_VERSION));
                ui.separator();
                let state = if self.running {
                    t(self.lang, "OpenCode 运行中", "OpenCode running")
                } else {
                    t(self.lang, "OpenCode 未运行", "OpenCode not running")
                };
                ui.colored_label(
                    if self.running {
                        egui::Color32::from_rgb(200, 120, 0)
                    } else {
                        egui::Color32::from_rgb(60, 140, 60)
                    },
                    state,
                );
                if ui.button(t(self.lang, "刷新", "Refresh")).clicked() {
                    self.paths = paths::resolve();
                    self.running = service::is_running();
                    self.opencode_version = service::version();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("lang")
                        .selected_text(self.lang.label())
                        .show_ui(ui, |ui| {
                            if ui.selectable_value(&mut self.lang, Lang::Zh, "中文").clicked() {
                                self.settings.lang = "zh".to_string();
                                self.settings.save();
                            }
                            if ui.selectable_value(&mut self.lang, Lang::En, "English").clicked() {
                                self.settings.lang = "en".to_string();
                                self.settings.save();
                            }
                        });
                });
            });
            ui.add_space(4.0);
        });
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let lang = self.lang;
        let mut open = true;
        let mut close_clicked = false;
        egui::Window::new(t(lang, "关于", "About"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading(crate::APP_NAME);
                    ui.add_space(6.0);
                    ui.label(format!(
                        "{}: {}",
                        t(lang, "版本", "Version"),
                        crate::APP_VERSION
                    ));
                    ui.label(format!("{}: {}", t(lang, "作者", "Author"), crate::AUTHOR));
                    ui.label(format!(
                        "{}: {}",
                        t(lang, "仓库", "Repository"),
                        crate::REPO_URL
                    ));
                    ui.hyperlink_to(
                        t(lang, "打开 GitHub 仓库", "Open GitHub repository"),
                        crate::REPO_URL,
                    );
                    ui.add_space(8.0);
                    if ui.button(t(lang, "关闭", "Close")).clicked() {
                        close_clicked = true;
                    }
                });
            });
        self.about_open = open && !close_clicked;
    }

    fn tabs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Backup, t(self.lang, "备份", "Backup"));
            ui.selectable_value(&mut self.tab, Tab::Restore, t(self.lang, "还原", "Restore"));
            ui.selectable_value(&mut self.tab, Tab::Settings, t(self.lang, "设置", "Settings"));
            ui.selectable_value(&mut self.tab, Tab::Log, t(self.lang, "日志", "Log"));
        });
        ui.separator();
    }

    fn backup_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading(t(self.lang, "备份", "Backup"));
        ui.label(t(
            self.lang,
            "选择要备份的内容和目标目录。备份前请关闭 OpenCode，或勾选自动停止服务。",
            "Select items and a target folder. Close OpenCode first, or enable auto-stop.",
        ));
        ui.add_space(6.0);

        egui::Grid::new("backup_items")
            .num_columns(2)
            .spacing([24.0, 6.0])
            .show(ui, |ui| {
                for (id, zh, en) in ITEMS {
                    let mut v = *self.settings.items.get(*id).unwrap_or(&true);
                    if ui.checkbox(&mut v, t(self.lang, zh, en)).changed() {
                        self.settings.items.insert((*id).to_string(), v);
                    }
                    ui.label(egui::RichText::new(item_hint(self.lang, id)).weak());
                    ui.end_row();
                }
            });

        if *self.settings.items.get("project").unwrap_or(&false) {
            ui.add_space(4.0);
            let lang = self.lang;
            ui.group(|ui| {
                ui.label(
                    egui::RichText::new(t(
                        lang,
                        "项目目录（可添加多个，将备份整个项目文件夹）",
                        "Project folders (multiple allowed; entire folder is backed up)",
                    ))
                    .strong(),
                );
                if self.settings.project_dirs.is_empty() {
                    ui.label(
                        egui::RichText::new(t(
                            lang,
                            "尚未选择项目，点击“添加项目”选择文件夹。",
                            "No project selected yet. Click \"Add project\" to choose a folder.",
                        ))
                        .weak(),
                    );
                }
                let mut remove_idx: Option<usize> = None;
                for i in 0..self.settings.project_dirs.len() {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}.", i + 1));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.settings.project_dirs[i])
                                .desired_width(430.0)
                                .hint_text(t(lang, "项目文件夹路径", "Project folder path")),
                        );
                        if ui.button(t(lang, "浏览...", "Browse...")).clicked() {
                            let mut dlg = rfd::FileDialog::new();
                            let cur = self.settings.project_dirs[i].trim();
                            if !cur.is_empty() && PathBuf::from(cur).exists() {
                                dlg = dlg.set_directory(cur);
                            }
                            if let Some(dir) = dlg.pick_folder() {
                                self.settings.project_dirs[i] = dir.display().to_string();
                            }
                        }
                        if ui.button(t(lang, "删除", "Remove")).clicked() {
                            remove_idx = Some(i);
                        }
                    });
                    let path_text = self.settings.project_dirs[i].trim().to_string();
                    if !path_text.is_empty() {
                        let p = PathBuf::from(&path_text);
                        ui.horizontal(|ui| {
                            ui.add_space(24.0);
                            if !p.exists() || !p.is_dir() {
                                ui.colored_label(
                                    egui::Color32::from_rgb(190, 60, 60),
                                    t(lang, "目录不存在", "Folder not found"),
                                );
                            } else if paths::has_opencode_project_config(&p) {
                                ui.colored_label(
                                    egui::Color32::from_rgb(40, 140, 70),
                                    t(
                                        lang,
                                        "检测到 OpenCode 项目配置",
                                        "OpenCode project config detected",
                                    ),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(t(
                                        lang,
                                        "未检测到项目级 OpenCode 配置（仍会备份整个项目）",
                                        "No project-level OpenCode config detected (entire folder will still be backed up)",
                                    ))
                                    .weak(),
                                );
                            }
                        });
                    }
                }
                if let Some(i) = remove_idx {
                    self.settings.project_dirs.remove(i);
                }
                if ui.button(t(lang, "添加项目", "Add project")).clicked() {
                    self.settings.project_dirs.push(String::new());
                }
            });
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(t(self.lang, "目标目录", "Target folder"));
            ui.add(
                egui::TextEdit::singleline(&mut self.settings.target_dir)
                    .desired_width(430.0),
            );
            if ui.button(t(self.lang, "浏览...", "Browse...")).clicked() {
                let mut dlg = rfd::FileDialog::new();
                let p = PathBuf::from(&self.settings.target_dir);
                if p.exists() {
                    dlg = dlg.set_directory(&p);
                }
                if let Some(dir) = dlg.pick_folder() {
                    self.settings.target_dir = dir.display().to_string();
                }
            }
        });

        ui.horizontal(|ui| {
            ui.checkbox(&mut self.settings.make_zip, t(self.lang, "同时生成 zip", "Also create zip"));
            ui.checkbox(
                &mut self.settings.stop_service,
                t(self.lang, "自动停止服务", "Auto-stop service"),
            );
            ui.checkbox(&mut self.settings.verify, t(self.lang, "校验数据库", "Verify database"));
        });

        ui.add_space(8.0);
        let busy = self.job.is_some();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(t(self.lang, "开始备份", "Start backup")),
                )
                .clicked()
            {
                self.start_backup();
            }
            if busy && ui.button(t(self.lang, "取消", "Cancel")).clicked() {
                if let Some(j) = &self.job {
                    j.cancel.store(true, Ordering::Relaxed);
                }
            }
            if ui.button(t(self.lang, "打开目标目录", "Open target")).clicked() {
                util::open_folder(&PathBuf::from(&self.settings.target_dir));
            }
        });

        if let Some(j) = &self.job {
            ui.add(
                egui::ProgressBar::new(j.progress)
                    .show_percentage()
                    .animate(true),
            );
        }
        ui.label(&self.status);
        ui.add_space(4.0);
        log_area(ui, &self.log);
    }

    fn restore_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading(t(self.lang, "还原", "Restore"));
        ui.label(t(
            self.lang,
            "选择备份文件夹或 zip，加载后勾选要还原的项目。还原前会自动预备份当前数据。",
            "Choose a backup folder or zip, load it, then select items. Current data is pre-backed up first.",
        ));
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(t(self.lang, "备份路径", "Backup path"));
            ui.add(egui::TextEdit::singleline(&mut self.restore_path).desired_width(420.0));
            if ui.button(t(self.lang, "文件夹", "Folder")).clicked() {
                let mut dlg = rfd::FileDialog::new();
                let p = PathBuf::from(&self.restore_path);
                if p.exists() {
                    dlg = dlg.set_directory(&p);
                }
                if let Some(dir) = dlg.pick_folder() {
                    self.restore_path = dir.display().to_string();
                }
            }
            if ui.button(t(self.lang, "zip", "zip")).clicked() {
                if let Some(file) = rfd::FileDialog::new()
                    .add_filter("zip", &["zip"])
                    .pick_file()
                {
                    self.restore_path = file.display().to_string();
                }
            }
            if ui.button(t(self.lang, "加载备份", "Load backup")).clicked() {
                self.load_backup();
            }
        });

        let info: Option<(String, Vec<(String, String, u64, u64)>)> =
            self.loaded.as_ref().map(|l| {
                let summary = format!(
                    "{} {} | {} | {} items",
                    t(self.lang, "备份时间", "Created"),
                    l.manifest.created_at,
                    l.manifest.hostname,
                    l.manifest.items.len()
                );
                let items = l
                    .manifest
                    .items
                    .iter()
                    .map(|i| {
                        (
                            i.id.clone(),
                            i.label.clone(),
                            i.file_count,
                            i.bytes,
                        )
                    })
                    .collect();
                (summary, items)
            });

        if let Some((summary, items)) = info {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(summary).strong());
            egui::Grid::new("restore_items")
                .num_columns(2)
                .spacing([24.0, 6.0])
                .show(ui, |ui| {
                    for (id, label, files, bytes) in items {
                        let mut v = *self.restore_items.get(&id).unwrap_or(&true);
                        let text = format!("{}  ({} files, {})", label, files, human_bytes(bytes));
                        if ui.checkbox(&mut v, text).changed() {
                            self.restore_items.insert(id, v);
                        }
                        ui.label("");
                        ui.end_row();
                    }
                });

            ui.horizontal(|ui| {
                ui.label(t(self.lang, "目标路径", "Target paths"));
                egui::ComboBox::from_id_salt("restore_mode")
                    .selected_text(match self.restore_mode {
                        RestoreMode::Current => t(self.lang, "当前机器路径", "Current paths"),
                        RestoreMode::Original => t(self.lang, "原始路径", "Original paths"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.restore_mode,
                            RestoreMode::Current,
                            t(self.lang, "当前机器路径", "Current paths"),
                        );
                        ui.selectable_value(
                            &mut self.restore_mode,
                            RestoreMode::Original,
                            t(self.lang, "原始路径", "Original paths"),
                        );
                    });
            });

            let project_items: Vec<(String, String, String)> = self
                .loaded
                .as_ref()
                .map(|l| {
                    l.manifest
                        .items
                        .iter()
                        .filter(|i| restore::is_project_item(&i.id))
                        .map(|i| (i.id.clone(), i.label.clone(), i.source.clone()))
                        .collect()
                })
                .unwrap_or_default();
            if !project_items.is_empty() {
                ui.add_space(4.0);
                match self.restore_mode {
                    RestoreMode::Original => {
                        for (_, label, source) in &project_items {
                            ui.label(format!("{} → {}", label, source));
                        }
                    }
                    RestoreMode::Current => {
                        let lang = self.lang;
                        ui.label(
                            egui::RichText::new(t(
                                lang,
                                "项目还原目标（每个项目单独选择目标文件夹）",
                                "Project restore targets (choose a folder for each project)",
                            ))
                            .strong(),
                        );
                        for (id, label, source) in &project_items {
                            ui.horizontal(|ui| {
                                ui.label(format!("{} →", label));
                                let target = self.restore_project_targets.entry(id.clone()).or_default();
                                ui.add(
                                    egui::TextEdit::singleline(target)
                                        .desired_width(360.0)
                                        .hint_text(t(
                                            lang,
                                            "还原目标文件夹",
                                            "Restore target folder",
                                        )),
                                );
                                if ui.button(t(lang, "浏览...", "Browse...")).clicked() {
                                    let mut dlg = rfd::FileDialog::new();
                                    let cur = target.trim();
                                    if !cur.is_empty() && PathBuf::from(cur).exists() {
                                        dlg = dlg.set_directory(cur);
                                    }
                                    if let Some(dir) = dlg.pick_folder() {
                                        *target = dir.display().to_string();
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.add_space(24.0);
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}: {}",
                                        t(lang, "原路径", "Original"),
                                        source
                                    ))
                                    .weak(),
                                );
                            });
                        }
                    }
                }
            }

            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.restore_stop,
                    t(self.lang, "自动停止服务", "Auto-stop service"),
                );
                ui.checkbox(
                    &mut self.restore_restart,
                    t(self.lang, "完成后重启服务", "Restart service"),
                );
                ui.checkbox(
                    &mut self.restore_verify,
                    t(self.lang, "校验数据库", "Verify database"),
                );
            });
        }

        ui.add_space(8.0);
        let busy = self.job.is_some();
        let can = self.loaded.is_some() && !busy;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(can, egui::Button::new(t(self.lang, "开始还原", "Start restore")))
                .clicked()
            {
                self.start_restore();
            }
            if busy && ui.button(t(self.lang, "取消", "Cancel")).clicked() {
                if let Some(j) = &self.job {
                    j.cancel.store(true, Ordering::Relaxed);
                }
            }
        });

        if let Some(j) = &self.job {
            ui.add(
                egui::ProgressBar::new(j.progress)
                    .show_percentage()
                    .animate(true),
            );
        }
        ui.label(&self.status);
        ui.add_space(4.0);
        log_area(ui, &self.log);
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading(t(self.lang, "设置", "Settings"));
        ui.label(t(
            self.lang,
            "以下路径根据当前机器自动解析，可在备份/还原时手动选择其他目录。",
            "Paths are resolved automatically. You can choose other folders when backing up or restoring.",
        ));
        ui.add_space(6.0);

        let rows: [(&str, &str, &PathBuf); 5] = [
            ("配置 / Config", "配置 / Config", &self.paths.config),
            ("数据 / Data", "数据 / Data", &self.paths.data),
            ("系统 / System", "系统 / System", &self.paths.system),
            ("临时 / Temp", "临时 / Temp", &self.paths.temp),
            ("数据库 / DB", "数据库 / DB", &self.paths.db),
        ];
        for (_, label, p) in rows {
            ui.horizontal(|ui| {
                ui.label(label);
                ui.monospace(p.display().to_string());
                if ui.small_button(t(self.lang, "打开", "Open")).clicked() {
                    util::open_folder(p);
                }
            });
        }

        if let Some(exe) = &self.paths.opencode_exe {
            ui.label(format!("opencode: {}", exe.display()));
        } else {
            ui.label(t(
                self.lang,
                "未在 PATH 中找到 opencode CLI（自动停服/重启将不可用）",
                "opencode CLI not found in PATH (auto stop/restart unavailable)",
            ));
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button(t(self.lang, "保存设置", "Save settings")).clicked() {
                self.settings.lang = self.lang.code().to_string();
                self.settings.save();
                self.status = t(self.lang, "设置已保存", "Settings saved").to_string();
            }
            if ui
                .button(t(self.lang, "以管理员重启", "Restart as admin"))
                .clicked()
            {
                match service::restart_elevated() {
                    Ok(()) => self.status = t(self.lang, "已请求提权", "Elevation requested").to_string(),
                    Err(e) => self.status = format!("提权失败 / Elevation failed: {e:#}"),
                }
            }
        });

        ui.add_space(8.0);
        ui.label(format!(
            "{}: {}",
            t(self.lang, "应用版本", "App version"),
            crate::APP_VERSION
        ));
        if let Some(v) = &self.opencode_version {
            ui.label(format!("OpenCode: {v}"));
        }
    }

    fn log_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading(t(self.lang, "日志", "Log"));
        ui.horizontal(|ui| {
            if ui.button(t(self.lang, "清空", "Clear")).clicked() {
                self.log.clear();
            }
        });
        log_area(ui, &self.log);
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_job(ctx);
        self.top_bar(ctx);

        egui::CentralPanel::default().show(ctx, |ui| {
            self.tabs(ui);
            match self.tab {
                Tab::Backup => self.backup_ui(ui),
                Tab::Restore => self.restore_ui(ui),
                Tab::Settings => self.settings_ui(ui),
                Tab::Log => self.log_ui(ui),
            }
        });

        self.about_window(ctx);
    }
}

fn log_area(ui: &mut egui::Ui, log: &[String]) {
    egui::ScrollArea::vertical()
        .stick_to_bottom(true)
        .max_height(260.0)
        .show(ui, |ui| {
            for line in log {
                ui.monospace(line);
            }
        });
}

fn item_hint(lang: Lang, id: &str) -> &'static str {
    match id {
        "config" => t(
            lang,
            "~/.config/opencode：opencode.jsonc、agents、skills、plugins",
            "~/.config/opencode: opencode.jsonc, agents, skills, plugins",
        ),
        "data" => t(
            lang,
            "~/.local/share/opencode：opencode.db、tool-output、snapshot、log",
            "~/.local/share/opencode: opencode.db, tool-output, snapshot, log",
        ),
        "system" => t(
            lang,
            "%ProgramData%\\opencode：系统级配置（写入可能需要管理员）",
            "%ProgramData%\\opencode: system-wide config (may need admin)",
        ),
        "project" => t(
            lang,
            "手动选择要备份的一个或多个项目文件夹（整个目录）",
            "Manually choose one or more project folders (entire folder)",
        ),
        "temp" => t(
            lang,
            "D:\\Personal\\Temp\\opencode：HAR 分析中间产物",
            "D:\\Personal\\Temp\\opencode: HAR analysis artifacts",
        ),
        "creds" => t(
            lang,
            ".ssh、.gitconfig、配置中 {file:...} 引用的密钥",
            ".ssh, .gitconfig, and key files referenced by {file:...}",
        ),
        _ => "",
    }
}

fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{:.1} {}", v, UNITS[i])
}

fn setup_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\Deng.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
    ];
    for c in candidates {
        if let Ok(bytes) = std::fs::read(c) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("cjk".to_string(), egui::FontData::from_owned(bytes).into());
            if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                f.insert(0, "cjk".to_string());
            }
            if let Some(f) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                f.push("cjk".to_string());
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}
