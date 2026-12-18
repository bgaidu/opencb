# opencode备份还原助手 v0.0.02

[![Build](https://github.com/bgaidu/opencb/actions/workflows/build.yml/badge.svg)](https://github.com/bgaidu/opencb/actions/workflows/build.yml)

- 作者：bgaidu
- 仓库：https://github.com/bgaidu/opencb
- 版本：`v0.0.02`（由根目录 `VERSION` 驱动，窗口标题、exe 文件属性与“关于”菜单自动同步）
- 许可：GPL-3.0（见 `LICENSE`）

基于 Rust + `eframe/egui` 的 Windows 桌面工具，用于在重装系统或换机时**备份 / 还原 OpenCode 的配置、会话历史与相关数据**。界面支持中文 / English 实时切换。

## 功能

- **界面**：自定义图标（`AppIcon.ico`，同时作为 exe 图标与窗口图标）、“关于”菜单（显示版本、作者、仓库地址）、中英实时切换。
- **备份**（勾选式）：
  - OpenCode 全局配置：`%USERPROFILE%\.config\opencode`（`opencode.jsonc`、`service.json`、`agents/`、`skills/`、`plugins/` 等）
  - 会话与本地数据：`%USERPROFILE%\.local\share\opencode`（`opencode.db` + `-wal` + `-shm`、`tool-output/`、`snapshot/`、`shell/`、`log/`、`repos/`）
  - 系统级配置：`%ProgramData%\opencode`
  - 项目目录：在“备份”页手动添加一个或多个项目文件夹（不再写死当前工程目录，列表保存在设置中），**备份整个项目文件夹**；添加时会参考 HuaShen 检测项目内 `opencode.json(.jsonc)`、`.opencode/opencode.json` 及 agents / commands / skills / plugins，仅作提示，不影响备份任意文件夹
  - 临时分析产物：`D:\Personal\Temp\opencode`（HAR 分析中间文件）
  - 凭据文件：`.ssh`、`.gitconfig`、配置中 `{file:...}` 引用的密钥文件
- **还原**：
  - 选择备份文件夹或 `.zip`，加载 `manifest.json` 预览清单（兼容旧版单个 `project` 项的备份）
  - 按项勾选还原；目标路径可选“当前机器路径”或“原始路径”
  - 项目项选择“当前机器路径”时，需要为每个项目单独选择目标文件夹；选择“原始路径”时还原到 `manifest.json` 记录的原路径
  - 自动停止/重启服务（需 `opencode` 在 PATH 中）
  - 还原前自动把当前数据备份到备份目录旁 `.pre-restore-<时间戳>/`
  - 校验数据库 SHA-256
- **其他**：进度条、取消、日志、设置持久化、以管理员身份重启、打开目录。

## 版本与发布

- 版本号唯一来源是仓库根目录的 `VERSION`（当前 `0.0.02`）。
- `build.rs` 读取 `VERSION`，自动注入程序内 `APP_VERSION`（显示为 `v0.0.02`）以及 exe 的 `FileVersion` / `ProductVersion`（`0.0.2`）。
- 发布时使用脚本自动递增版本、构建并推送（默认补丁号保留两位：`v0.0.02` → `v0.0.03`，满 99 进位到 `v0.1.00`）：

```powershell
# 提交说明可选；访问 GitHub 需要代理时传入 -Proxy（或提前设置 HTTPS_PROXY 环境变量）
powershell -ExecutionPolicy Bypass -File scripts\release.ps1 "feat: ..." -Proxy http://127.0.0.1:7890
```

脚本步骤：检查并递增 `VERSION` → 同步 `Cargo.toml` 的语义化 version（如 `0.0.2`）→ `cargo build --release` 并复制 exe 到 `dist\` → `git add -A` / `commit` → 打标签 `v0.0.0x` → 推送 `main` 与标签。任一步失败会恢复版本文件与 `Cargo.toml`，不会留下半成品提交。

脚本会自动把 `%USERPROFILE%\.opencode-migrator-tools\mingw64\bin` 加入 PATH（若存在），并设置 `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=rust-lld`。

## 构建

要求：Rust（`rust-toolchain.toml` 固定为 `stable-x86_64-pc-windows-gnu`）+ Windows + MinGW-w64（GitHub 慢时可用国内 MSYS2 镜像如清华 TUNA 安装 `mingw-w64-x86_64-gcc` 及 `binutils`）。

```powershell
cargo build --release
```

产物：`D:\opencode-migrator-target\release\opencode-migrator.exe`（单文件，无 WebView / 运行时依赖）。已另复制一份到 `dist\opencode-migrator.exe`，可直接运行。

> 构建环境说明：
> - `AppIcon.ico` 通过 `build.rs` + `winresource` 编译进 exe（图标与版本信息），需 `windres` 可调用 `gcc` 预处理。
> - 本机已把 `dlltool.exe`、`windres.exe`、`ar.exe` 及依赖 DLL 放入 GNU 工具链的 `bin` 目录；`build.rs` 会自动从 `RUSTC` 路径推导并使用该目录下的 `windres`/`ar`。
> - 若 PATH 中存在 MinGW 的 `gcc.exe`，rustc 默认会改用 `gcc` 链接；此时需设置 `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=rust-lld`（或确保 MinGW 含完整 crt/import 库）。
> - 本机 MinGW-w64 GCC 安装在 `%USERPROFILE%\.opencode-migrator-tools\mingw64`（由清华 TUNA 的 MSYS2 `gcc`、`gmp`、`mpfr`、`isl`、`mpc` 包解压组装）；若该目录不存在，需自行安装 MinGW-w64 GCC 并确保 `gcc.exe` 在 PATH 中，或修改 `scripts\release.ps1` 中的路径。
> - `.cargo/config.toml` 将 crates.io 源替换为 `rsproxy.cn` 镜像（国内下载更快），并把 `target-dir` 指到 `D:/opencode-migrator-target`（避免备份项目时包含构建产物）；如不需要可修改/删除。
> - 如果换用 `x86_64-pc-windows-msvc` 工具链，需要安装 Visual Studio 的 “C++ 生成工具” 工作负载和 Windows SDK（提供 `link.exe`、`rc.exe` 与 `kernel32.lib` 等）。

## 持续集成（GitHub Actions）

每次 `git push`（任意分支/标签）或手动触发都会运行 `.github/workflows/build.yml`：

- 运行环境：`windows-latest`，使用 `stable-x86_64-pc-windows-msvc` 工具链（通过 `RUSTUP_TOOLCHAIN` 覆盖仓库里的 GNU 工具链，并设置 `CARGO_TARGET_DIR` 覆盖本地 `D:/opencode-migrator-target`）。
- 步骤：`cargo test --release --locked` → `cargo build --release --locked` → 校验 exe 的 `FileVersion` / `ProductVersion` 与 `VERSION` 一致 → 上传 artifact `opencode-migrator-windows-x64`（保留 30 天）。
- CI 中通过 `--config .github/ci-cargo-config.toml` 改用官方 crates.io，不依赖本地的 rsproxy 镜像。
- 构建结果和可下载的 exe 见仓库的 Actions 页面；README 顶部的 Build 徽章显示最近一次构建状态。

## 使用

1. 关闭 OpenCode（或勾选“自动停止服务”）。
2. 在“备份”页勾选需要的项目，选择目标目录；若勾选“项目目录”，点击“添加项目”选择一个或多个项目文件夹（可浏览或直接填路径），点击“开始备份”。
3. 重装后运行本程序，在“还原”页选择备份文件夹或 zip → “加载备份” → 勾选要还原的项目 → 选择还原模式（项目项在“当前机器路径”模式下需逐个选择目标文件夹）→ “开始还原”。
4. 如还原了 `%ProgramData%\opencode`，需要在管理员权限下运行本程序（或在“设置”页点击“以管理员重启”）。

## 关于 HAR 分析的历史产物保存在哪里

把 `.har` 文件交给 OpenCode 分析时：

- **会话历史与工具调用记录**：保存在 `%USERPROFILE%\.local\share\opencode\opencode.db`（连同 `-wal`、`-shm`）。要保留历史，**备份 `data` 项即可**。
- **工具的大输出/留存**：`%USERPROFILE%\.local\share\opencode\tool-output\`（随 `data` 一起备份）。
- **快照、日志、shell、repos**：同在 `%USERPROFILE%\.local\share\opencode\` 下。
- **原始 `.har` 文件**：留在你当时提供的路径，OpenCode 不会自动把它复制进数据库；请按它所在位置单独保存。
- **分析过程中生成的临时脚本/提取文本**：可能落在 `D:\Personal\Temp\opencode\` 或你指定的工作目录。本工具默认勾选 `temp` 项一并备份。

## 注意

- 备份中的凭据（`.ssh`、`.gitconfig`、密钥文件）是**明文**保存的（zip 未加密），请妥善保管备份介质。
- 本工具仅在检测到 OpenCode 进程或 `opencode service stop` 成功时才进行备份/还原；如果 OpenCode 以其他方式运行导致数据库被占用，请手动关闭后重试。
- 跨版本还原 OpenCode 数据库时，建议新机器安装**不低于**旧版本的 OpenCode。
- `state/`、`cache/` 属于本机运行状态，不备份（重装后自动重建）。
- 还原位置默认按当前机器的用户目录解析；若新机器用户名不同，请使用“当前机器路径”模式。

## 目录结构

```
build.rs        编译 Windows 资源（AppIcon.ico 图标、版本信息）；读取 VERSION 注入版本号
VERSION         唯一版本号来源（如 0.0.02 → 程序显示 v0.0.02）
scripts/
  release.ps1   自动递增版本、构建、提交、打标签并推送的发布脚本
AppIcon.ico     应用图标（exe / 窗口）
src/
  main.rs       入口、窗口标题与图标、版本号/作者/仓库常量
  app.rs        egui 界面、关于窗口、设置、任务调度
  i18n.rs       中英双语文案
  paths.rs      OpenCode 路径解析与项目内 OpenCode 配置检测
  backup.rs     备份引擎
  restore.rs    还原引擎
  archive.rs    zip 打包/解包
  manifest.rs   manifest 结构
  service.rs    进程检测、服务启停、提权
  util.rs       拷贝、哈希、长路径处理
```
