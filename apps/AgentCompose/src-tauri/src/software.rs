//! 「软件源」—— 列出可安装的软件，点安装就装、点卸载就卸。
//!
//! # 两种来源
//!
//! - **本地模式（开发版）**：读**本机项目目录**下的清单文件 —— 路径是**相对项目根**的
//!   （如 `software/software.json`），不写死绝对路径，换台机器 clone 下来照样能用。
//! - **GitHub 模式（打包版）**：读 GitHub 仓库里的同一个清单文件（路径相对仓库根）。
//!
//! # 清单
//!
//! 清单是**一个 json 文件、里面一个数组**，每个元素描述一件软件：
//!
//! ```json
//! [
//!   {
//!     "name": "Cursor",
//!     "version": "0.1.0",
//!     "description": "AI 编辑器",
//!     "packageId": "Anysphere.Cursor",
//!     "verify": "verify/check.ps1",
//!     "exe": "cursor",
//!     "source": "https://cursor.com"
//!   }
//! ]
//! ```
//!
//! - `packageId` —— winget 包 ID；写了它就用 **winget 装**（代码里直接调 winget，不跑脚本）。
//! - `npmPackage` —— npm 全局包名；写了它就用 `npm install -g` 装。
//! - 两者都没写 → 没法自动装（清单要写其中之一）。
//! - `verify` —— 校验脚本（可选，公共的一个就够）：校验这台机器上装没装。
//! - `exe` —— 可执行文件名（`bin` 是旧名，也认）：去安装目录 / 全局 PATH 找它。
//! - `target` —— 安装目录（可选，默认用公用安装目录）。
//!
//! # 装没装怎么判（三段兜底）
//!
//! 1. 有校验脚本 → 跑脚本，输出 `installed` 就算装了；
//! 2. 没有校验脚本 → 去安装目录里找 `exe`；
//! 3. 再兜底 → 全局 PATH 里找 `exe`。
//!
//! # 安装 / 卸载都写在代码里
//!
//! 安装方式、卸载方式都是固定的，所以直接写代码，不再靠脚本：
//!
//! - 安装 → `winget install --id <包ID>`（装到 winget 默认位置）/ `npm install -g <包名>`、
//!   或 `npm install -g <包名>`。
//! - 卸载 → 注册表里的卸载程序 → `winget uninstall` → `npm uninstall -g` → 都不行就提示手动卸。
//!
//! # 为什么打包版走 GitHub raw 而不是 clone
//!
//! 只读一个 json 文件，不需要整份仓库；直接拉 raw 文件就够。
//! 匿名 API 限额 60 次/小时 —— 一个软件源一次请求，绰绰有余。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use agentspace_core::github::parse_repo_url;

use crate::paths;

/// 软件源设置。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftwareSettings {
    /// 来源模式：`local`（开发：本地项目目录）/ `github`（打包：GitHub 仓库）。
    pub mode: String,
    /// GitHub 仓库（打包模式用；本地模式忽略）。
    pub repo: Option<String>,
    /// 清单文件：本地模式 = 相对项目根；打包模式 = 相对仓库根。
    pub path: String,
    /// 分支（打包模式用）。
    pub branch: String,
    /// 公用安装目录（没配置时用数据目录下的 `software`）。
    pub install_dir: String,
}

/// 一件软件（= 清单数组里的一个元素）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SoftwareEntry {
    /// 标识（按软件名生成，重名再加序号）。
    pub id: String,
    /// 展示名。
    pub name: String,
    /// 版本（可选）。
    pub version: Option<String>,
    /// 描述（可选）。
    pub description: Option<String>,
    /// 装它要执行的命令（给界面看的）。
    pub install: String,
    /// 装它的方式：`winget` / `npm`。
    pub install_type: String,
    /// winget 包 ID（可选）—— 装和卸都用它。
    pub package_id: Option<String>,
    /// npm 全局包名（可选）—— 装和卸都用它。
    pub npm_package: Option<String>,
    /// 自己写的安装命令（可选）—— winget / npm 都没有时用它。
    pub install_command: Option<String>,
    /// 可选版本（新 → 旧）—— 界面上让人挑版本。
    pub versions: Vec<String>,
    /// 校验脚本（相对清单目录，可选）。
    pub verify: Option<String>,
    /// 安装目录（清单没写 = 公用安装目录）。
    pub target: Option<String>,
    /// 可执行文件名（用于找安装目录 / 全局 PATH）。
    pub exe: Option<String>,
    /// 来源链接（可选）—— 点它用浏览器打开。
    pub source: Option<String>,
    /// 本机装没装。
    pub installed: bool,
    /// 谁装的：`package`（装在我们指定的目录）/ `manual`（手动装的）/ `none`（没装）。
    pub installed_by: String,
    /// 怎么卸：`package` / `npm` / `registry` / `guide` / `none`。
    pub uninstall_kind: String,
    /// 本机已装的版本（探不到就是 None）。
    pub local_version: Option<String>,
    /// 版本对比：`upgrade`（本机旧，清单里更新）/ `downgrade`（本机新，清单里更旧）/ `same` / `unknown` / `none`。
    pub version_status: String,
}

/// json 清单 —— 字段别名都认，省得用户纠结到底该叫 `install` 还是 `installCommand`。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    name: Option<String>,
    title: Option<String>,
    version: Option<String>,
    description: Option<String>,
    desc: Option<String>,
    /// winget 包 ID（可选）—— 装和卸都用它。
    package_id: Option<String>,
    /// npm 全局包名（可选）—— 装和卸都用它。
    npm_package: Option<String>,
    /// 自己写的安装命令（可选）—— 命令里的 `{version}` 会替换成要装的版本。
    #[serde(alias = "install")]
    install_command: Option<String>,
    /// 可选版本（新 → 旧）。
    versions: Option<Vec<String>>,
    /// 校验脚本（相对清单目录，可选）。
    verify: Option<String>,
    /// 安装目录（可选，默认公用安装目录）。
    target: Option<String>,
    /// 可执行文件名 —— `bin` 是旧名，也认。
    exe: Option<String>,
    bin: Option<String>,
    /// 来源链接（官网 / 下载页）—— `homepage` 是旧名，也认。
    source: Option<String>,
    homepage: Option<String>,
}

/// 怎么卸这件软件。
#[derive(Clone, Debug)]
enum UninstallPlan {
    /// 没装 / 没得卸。
    None,
    /// winget 包 ID。
    Package(String),
    /// npm 全局包名。
    Npm(String),
    /// 注册表里的卸载命令（手动装的软件靠它）。
    Registry(String),
    /// 没得自动卸 —— 只能去系统里手动卸。
    Guide,
}

impl UninstallPlan {
    /// 给前端看的种类。
    fn kind(&self) -> &'static str {
        match self {
            UninstallPlan::None => "none",
            UninstallPlan::Package(_) => "package",
            UninstallPlan::Npm(_) => "npm",
            UninstallPlan::Registry(_) => "registry",
            UninstallPlan::Guide => "guide",
        }
    }
}

/// 一件软件算出来的信息（装没装、怎么装、怎么卸）。
#[derive(Clone, Debug)]
struct Resolved {
    /// 装它的方式：`winget` / `npm`。
    install_type: String,
    /// winget 包 ID。
    package_id: Option<String>,
    /// npm 全局包名。
    npm_package: Option<String>,
    /// 安装目录。
    target: PathBuf,
    /// 装没装。
    installed: bool,
    /// 谁装的：`package` / `manual` / `none`。
    installed_by: String,
    /// 怎么卸。
    uninstall: UninstallPlan,
    /// 真的装在哪（手动装的靠注册表 / exe 路径找）；没装就是查找范围目录。
    install_dir: PathBuf,
    /// 给界面看的安装命令。
    install_command: String,
    /// 自己写的安装命令模板（可选）—— `{version}` 是版本号占位符。
    install_template: Option<String>,
    /// 清单里写的版本（装 / 升 / 降都用它）。
    manifest_version: Option<String>,
    /// 本机已装的版本。
    local_version: Option<String>,
    /// 版本对比结果。
    version_status: String,
}

/// 读软件源设置。
#[tauri::command]
pub fn software_settings_get(app: AppHandle) -> SoftwareSettings {
    read_settings(&paths::of(&app))
}

/// 写软件源设置（只改自己那几个字段）。
#[tauri::command]
pub fn software_settings_set(
    app: AppHandle,
    repo: Option<String>,
    path: Option<String>,
    branch: Option<String>,
    install_dir: Option<String>,
) -> Result<SoftwareSettings, String> {
    let paths = paths::of(&app);
    agentspace_core::settings::update(&paths, |settings| {
        if let Some(repo) = repo {
            settings.software_repo = Some(repo);
        }
        if let Some(path) = path {
            settings.software_path = path;
        }
        if let Some(branch) = branch {
            settings.software_branch = branch;
        }
        if let Some(install_dir) = install_dir {
            settings.software_install_dir = Some(install_dir);
        }
    })?;
    Ok(read_settings(&paths))
}

/// 列出软件源里的软件。
#[tauri::command]
pub async fn software_catalog(app: AppHandle) -> Result<Vec<SoftwareEntry>, String> {
    let settings = read_settings(&paths::of(&app));
    let (entries, resolved) = if is_local_mode() {
        let root = project_root();
        let relative = validate_relative(&settings.path)?;
        let file = manifest_file(&root.join(&relative));
        let base = file
            .parent()
            .map(|parent| parent.to_path_buf())
            .unwrap_or_else(|| root.clone());
        let entries = read_local_file(&file, &relative)?;
        let install_dir = settings.install_dir.clone();
        let for_resolve = entries.clone();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            resolve_all(&for_resolve, &base, &install_dir)
        })
        .await
        .map_err(|error| error.to_string())??;
        (entries, resolved)
    } else {
        let repo = settings
            .repo
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "还没配置软件源仓库（设置里填 owner/repo）".to_string())?;
        let client = build_client(&paths::of(&app))?;
        let (text, base_url) = fetch_catalog(&client, repo, &settings.path, &settings.branch).await?;
        let entries = parse_catalog(&text)?;
        // 打包版的校验脚本在仓库里 —— 先拉到临时目录再跑（安装/卸载是代码，不下载）。
        let temp = script_temp_dir();
        let mut scripts: HashMap<String, PathBuf> = HashMap::new();
        for entry in &entries {
            let Some(script) = entry.verify.as_deref() else {
                continue;
            };
            if script.starts_with("http://") || script.starts_with("https://") {
                continue;
            }
            if let Some(path) = download_script(&client, &base_url, script, &temp).await? {
                scripts.insert(script.to_string(), path);
            }
        }
        let install_dir = settings.install_dir.clone();
        let for_resolve = entries.clone();
        let resolved = tauri::async_runtime::spawn_blocking(move || {
            resolve_all_with(&for_resolve, &scripts, &install_dir)
        })
        .await
        .map_err(|error| error.to_string())??;
        (entries, resolved)
    };

    // 缓存算好的结果：点安装/卸载时只按 id 找，不让前端传路径。
    let mut cache = HashMap::new();
    for (entry, resolved) in entries.iter().zip(resolved.iter()) {
        cache.insert(entry.id.clone(), resolved.clone());
    }
    set_catalog_cache(cache);

    Ok(entries
        .into_iter()
        .zip(resolved)
        .map(|(mut entry, resolved)| {
            entry.installed = resolved.installed;
            entry.installed_by = resolved.installed_by.clone();
            entry.uninstall_kind = resolved.uninstall.kind().to_string();
            entry.target = Some(resolved.target.to_string_lossy().to_string());
            entry.install = resolved.install_command.clone();
            entry.local_version = resolved.local_version.clone();
            entry.version_status = resolved.version_status.clone();
            entry
        })
        .collect())
}

/// 一个安装任务（后台跑，界面靠它显示“安装中”）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallTask {
    /// 对应的软件 id。
    pub id: String,
    /// 跑的东西（命令 / 下载页链接）。
    pub command: String,
    /// `running`（在装）/ `done`（装完）/ `failed`（失败）。
    pub status: String,
    /// 结束后的输出（失败时是错误信息）。
    pub output: String,
    /// `install`（安装）/ `uninstall`（卸载）。
    pub kind: String,
}

/// 所有安装任务（按软件 id 存）。
fn install_tasks() -> &'static Mutex<HashMap<String, InstallTask>> {
    static TASKS: OnceLock<Mutex<HashMap<String, InstallTask>>> = OnceLock::new();
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 算好的软件清单缓存（id → 信息）。
fn catalog_cache() -> &'static Mutex<HashMap<String, Resolved>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Resolved>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn set_catalog_cache(cache: HashMap<String, Resolved>) {
    if let Ok(mut guard) = catalog_cache().lock() {
        *guard = cache;
    }
}

/// 后台安装：起个线程跑安装命令，跑完更新状态并抛事件。
#[tauri::command]
pub fn software_install(app: AppHandle, id: String) -> Result<(), String> {
    let resolved = catalog_cache()
        .lock()
        .map_err(|_| "软件源缓存锁死了".to_string())?
        .get(&id)
        .cloned()
        .ok_or_else(|| "软件源清单已更新，请刷新后再装".to_string())?;

    let command = resolved.install_command.clone();
    if command.trim().is_empty() {
        return Err("这件软件没有可用的安装方式".to_string());
    }

    {
        let mut tasks = install_tasks()
            .lock()
            .map_err(|_| "安装任务表锁死了".to_string())?;
        if let Some(task) = tasks.get(&id) {
            if task.status == "running" {
                return Ok(());
            }
        }
        tasks.insert(
            id.clone(),
            InstallTask {
                id: id.clone(),
                command: command.clone(),
                status: "running".to_string(),
                output: String::new(),
                kind: "install".to_string(),
            },
        );
    }

    let app_for_thread = app.clone();
    let id_for_thread = id.clone();
    std::thread::spawn(move || {
        let (status, output) = match run_install(&resolved) {
            Ok(output) => ("done", output),
            Err(error) => ("failed", error),
        };
        finish_task(&app_for_thread, &id_for_thread, status, &output);
    });
    Ok(())
}

/// 后台卸载：按「注册表卸载器 → winget → npm」的顺序找得到的方式卸。
#[tauri::command]
pub fn software_uninstall(app: AppHandle, id: String) -> Result<(), String> {
    let resolved = catalog_cache()
        .lock()
        .map_err(|_| "软件源缓存锁死了".to_string())?
        .get(&id)
        .cloned()
        .ok_or_else(|| "软件源清单已更新，请刷新后再试".to_string())?;

    if !resolved.installed {
        return Err("这件软件本机没装，不用卸".to_string());
    }

    let plan = resolved.uninstall.clone();
    let command = match &plan {
        UninstallPlan::Package(package) => format!("winget uninstall --id {package}"),
        UninstallPlan::Npm(package) => format!("npm uninstall -g {package}"),
        UninstallPlan::Registry(uninstall) => uninstall.clone(),
        UninstallPlan::None | UninstallPlan::Guide => {
            return Err(
                "这件软件没有可用的卸载程序，请在系统「应用和功能」里手动卸载".to_string(),
            )
        }
    };

    {
        let mut tasks = install_tasks()
            .lock()
            .map_err(|_| "安装任务表锁死了".to_string())?;
        if let Some(task) = tasks.get(&id) {
            if task.status == "running" {
                return Ok(());
            }
        }
        tasks.insert(
            id.clone(),
            InstallTask {
                id: id.clone(),
                command: command.clone(),
                status: "running".to_string(),
                output: String::new(),
                kind: "uninstall".to_string(),
            },
        );
    }

    let app_for_thread = app.clone();
    let id_for_thread = id.clone();
    std::thread::spawn(move || {
        let result = run_uninstall(&plan);
        let (status, output) = match result {
            Ok(output) => ("done", output),
            Err(error) => ("failed", error),
        };
        if status == "done" {
            mark_not_installed(&id_for_thread);
        }
        finish_task(&app_for_thread, &id_for_thread, status, &output);
    });
    Ok(())
}

/// 装到指定版本（升级 / 降级都走它）。
#[tauri::command]
pub fn software_install_version(app: AppHandle, id: String, version: String) -> Result<(), String> {
    let resolved = catalog_cache()
        .lock()
        .map_err(|_| "软件源缓存锁死了".to_string())?
        .get(&id)
        .cloned()
        .ok_or_else(|| "软件源清单已更新，请刷新后再试".to_string())?;

    let version = if version.trim().is_empty() {
        resolved
            .manifest_version
            .clone()
            .ok_or_else(|| "没说要装哪个版本".to_string())?
    } else {
        version.trim().to_string()
    };

    let command = install_version_command(&resolved, &version);
    {
        let mut tasks = install_tasks()
            .lock()
            .map_err(|_| "安装任务表锁死了".to_string())?;
        if let Some(task) = tasks.get(&id) {
            if task.status == "running" {
                return Ok(());
            }
        }
        tasks.insert(
            id.clone(),
            InstallTask {
                id: id.clone(),
                command: command.clone(),
                status: "running".to_string(),
                output: String::new(),
                kind: "install".to_string(),
            },
        );
    }

    let app_for_thread = app.clone();
    let id_for_thread = id.clone();
    std::thread::spawn(move || {
        let (status, output) = match run_install_version(&resolved, &version) {
            Ok(output) => ("done", output),
            Err(error) => ("failed", error),
        };
        finish_task(&app_for_thread, &id_for_thread, status, &output);
    });
    Ok(())
}

/// 装到指定版本要跑的命令（只拼出来给人看的）。
fn install_version_command(resolved: &Resolved, version: &str) -> String {
    match resolved.install_type.as_str() {
        "npm" => match resolved.npm_package.as_deref() {
            Some(package) => format!("npm install -g {package}@{version}"),
            None => format!("npm install -g {version}"),
        },
        "custom" => match resolved.install_template.as_deref() {
            Some(template) => fill_version(template, version),
            None => format!("装不了 {version}"),
        },
        _ => match resolved.package_id.as_deref() {
            Some(package) => format!(
                "winget install --id {} --version {version}",
                fill_version(package, version)
            ),
            None => format!("winget install --version {version}"),
        },
    }
}

/// 把安装命令模板里的占位符换成实际版本。
///
/// - `{version}` 整个版本号（`21.0.13.102`）
/// - `{major}` 第一段（`21`）
/// - `{minor}` 第二段（`0`）
///
/// 一条清单想覆盖好几个 winget 包（比如 Java 的 8 / 17 / 21 各是一个包）时，
/// 把包名写成 `EclipseAdoptium.Temurin.{major}.JDK` 就行。
fn fill_version(template: &str, version: &str) -> String {
    let segments: Vec<&str> = version.split('.').collect();
    let major = segments.first().copied().unwrap_or("");
    let minor = segments.get(1).copied().unwrap_or("");
    template
        .replace("{major}", major)
        .replace("{minor}", minor)
        .replace("{version}", version)
}

/// 装到指定版本（已装着的先卸掉再装 —— 换版本就是重装）。
fn run_install_version(resolved: &Resolved, version: &str) -> Result<String, String> {
    // 换版本 = 删掉现在这版再装新的。
    let mut notes = String::new();
    if resolved.installed {
        match &resolved.uninstall {
            UninstallPlan::None | UninstallPlan::Guide => {}
            _ => match run_uninstall(&resolved.uninstall) {
                Ok(output) => notes.push_str(&format!("先卸掉原来的版本：{output}\n")),
                Err(error) => notes.push_str(&format!("没能卸掉原来的版本（可能还得手动卸）：{error}\n")),
            },
        }
    }
    let result = match resolved.install_type.as_str() {
        "npm" => {
            let package = resolved
                .npm_package
                .as_deref()
                .ok_or_else(|| "清单里没写 npmPackage".to_string())?;
            run_command(
                "npm",
                &[
                    "install".to_string(),
                    "-g".to_string(),
                    format!("{package}@{version}"),
                ],
            )
        }
        "winget" => {
            let package = resolved
                .package_id
                .as_deref()
                .ok_or_else(|| "清单里没写 packageId".to_string())?;
            let package = fill_version(package, version);
            run_command(
                "winget",
                &[
                    "install".to_string(),
                    "--id".to_string(),
                    package,
                    "-e".to_string(),
                    "--version".to_string(),
                    version.to_string(),
                    "--force".to_string(),
                    "--silent".to_string(),
                    "--accept-package-agreements".to_string(),
                    "--accept-source-agreements".to_string(),
                    "--disable-interactivity".to_string(),
                ],
            )
        }
        "custom" => {
            let template = resolved
                .install_template
                .as_deref()
                .ok_or_else(|| "清单里没写 installCommand".to_string())?;
            let command = fill_version(template, version);
            run_command("cmd", &["/C".to_string(), command])
        }
        other => Err(format!("不认识的安装方式：{other}")),
    };
    match result {
        Ok(output) => Ok(format!("{notes}{output}")),
        Err(error) => Err(format!("{notes}{error}")),
    }
}

/// 装这件软件（方式固定，全写在代码里）。
fn run_install(resolved: &Resolved) -> Result<String, String> {
    match resolved.install_type.as_str() {
        "npm" => {
            let package = resolved
                .npm_package
                .as_deref()
                .ok_or_else(|| "清单里没写 npmPackage".to_string())?;
            run_command(
                "npm",
                &[
                    "install".to_string(),
                    "-g".to_string(),
                    package.to_string(),
                ],
            )
        }
        "winget" => {
            let package = resolved
                .package_id
                .as_deref()
                .ok_or_else(|| "清单里没写 packageId".to_string())?;
            // 装到 winget 默认位置（不指定 --location）。
            let package = fill_version(package, resolved.manifest_version.as_deref().unwrap_or(""));
            run_command(
                "winget",
                &[
                    "install".to_string(),
                    "--id".to_string(),
                    package,
                    "-e".to_string(),
                    "--silent".to_string(),
                    "--accept-package-agreements".to_string(),
                    "--accept-source-agreements".to_string(),
                    "--disable-interactivity".to_string(),
                ],
            )
        }
        "custom" => {
            let command = resolved.install_command.clone();
            run_command("cmd", &["/C".to_string(), command])
        }
        other => Err(format!("不认识的安装方式：{other}")),
    }
}

/// 卸这件软件（方式固定，全写在代码里）。
fn run_uninstall(plan: &UninstallPlan) -> Result<String, String> {
    match plan {
        UninstallPlan::Package(package) => run_command(
            "winget",
            &[
                "uninstall".to_string(),
                "--id".to_string(),
                package.clone(),
                "--silent".to_string(),
                "--disable-interactivity".to_string(),
            ],
        ),
        UninstallPlan::Npm(package) => run_command(
            "npm",
            &[
                "uninstall".to_string(),
                "-g".to_string(),
                package.clone(),
            ],
        ),
        UninstallPlan::Registry(uninstall) => {
            run_command("cmd", &["/C".to_string(), uninstall.clone()])
        }
        UninstallPlan::None | UninstallPlan::Guide => Err("没有可用的卸载方式".to_string()),
    }
}

/// 卸完了 —— 缓存里标成没装（不然点安装还会以为装过）。
fn mark_not_installed(id: &str) {
    if let Ok(mut cache) = catalog_cache().lock() {
        if let Some(resolved) = cache.get_mut(id) {
            resolved.installed = false;
            resolved.installed_by = "none".to_string();
        }
    }
}

/// 打开某件软件的安装目录（没有就建一个）。
#[tauri::command]
pub fn software_open_install_dir(id: String) -> Result<(), String> {
    let resolved = catalog_cache()
        .lock()
        .map_err(|_| "软件源缓存锁死了".to_string())?
        .get(&id)
        .cloned()
        .ok_or_else(|| "软件源清单已更新，请刷新后再试".to_string())?;

    // 装了就打开真装的那份；没装就打开查找范围目录。
    let dir = if resolved.installed {
        resolved.install_dir.clone()
    } else {
        resolved.target.clone()
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("建不了安装目录：{e}"))?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let mut cmd = Command::new("explorer.exe");
        cmd.arg(dir.to_string_lossy().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(DETACHED_PROCESS);
        cmd.spawn().map_err(|e| format!("打开目录失败：{e}"))?;
        return Ok(());
    }

    #[cfg(not(windows))]
    {
        let _ = dir;
        Err("当前平台不支持打开目录".to_string())
    }
}

/// 查所有安装任务（打开抽屉时用来显示“安装中”）。
#[tauri::command]
pub fn software_install_tasks() -> Vec<InstallTask> {
    install_tasks()
        .lock()
        .map(|tasks| tasks.values().cloned().collect())
        .unwrap_or_default()
}

/// 更新任务状态并通知前端。
fn finish_task(app: &AppHandle, id: &str, status: &str, output: &str) {
    let task = {
        let Ok(mut tasks) = install_tasks().lock() else {
            return;
        };
        let task = InstallTask {
            id: id.to_string(),
            command: tasks.get(id).map(|t| t.command.clone()).unwrap_or_default(),
            status: status.to_string(),
            output: output.to_string(),
            kind: tasks
                .get(id)
                .map(|t| t.kind.clone())
                .unwrap_or_else(|| "install".to_string()),
        };
        tasks.insert(id.to_string(), task.clone());
        task
    };
    let _ = app.emit("software-install-finished", &task);
}

/// 开发版读本地目录，打包版读 GitHub。
fn is_local_mode() -> bool {
    cfg!(debug_assertions)
}

/// 读设置（默认值兜底）。
fn read_settings(paths: &agentspace_core::Paths) -> SoftwareSettings {
    let settings = agentspace_core::settings::read(paths);
    SoftwareSettings {
        mode: if is_local_mode() { "local" } else { "github" }.to_string(),
        repo: settings.software_repo,
        path: settings.software_path,
        branch: settings.software_branch,
        install_dir: settings
            .software_install_dir
            .unwrap_or_else(|| default_install_dir(paths).to_string_lossy().to_string()),
    }
}

/// 项目根 —— 从当前目录往上找带 `pnpm-workspace.yaml` 的那一层。
///
/// 找不到就用当前目录（别把功能整个堵死）。
fn project_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut current = start.as_path();
        loop {
            if current.join("pnpm-workspace.yaml").is_file() {
                return current.to_path_buf();
            }
            match current.parent() {
                Some(parent) => current = parent,
                None => return start,
            }
        }
    })
    .clone()
}

/// 相对路径校验：只认相对路径，也不许 `..` 往外跑。
fn validate_relative(path: &str) -> Result<String, String> {
    let trimmed = path.trim().replace('\\', "/").trim_matches('/').to_string();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.starts_with('/') || trimmed.contains(':') {
        return Err("只认相对路径（相对项目根 / 仓库根），不要写绝对路径".to_string());
    }
    if trimmed.split('/').any(|part| part == "..") {
        return Err("路径里不能有 `..`".to_string());
    }
    Ok(trimmed)
}

/// 清单文件路径（写成目录也认，自动补 `software.json`）。
fn manifest_file(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("software.json")
    } else {
        path.to_path_buf()
    }
}

/// 公用安装目录（默认在数据目录里：`~/.agent-compose/software`）。
fn default_install_dir(paths: &agentspace_core::Paths) -> PathBuf {
    paths.root().join("software")
}

/// 解析安装目录：清单里写的绝对路径用它；相对路径放在公用安装目录底下。
fn resolve_target(target: Option<&str>, install_dir: &str) -> PathBuf {
    let Some(target) = target.map(str::trim).filter(|value| !value.is_empty()) else {
        return PathBuf::from(install_dir);
    };
    let path = PathBuf::from(target);
    if path.is_absolute() {
        return path;
    }
    PathBuf::from(install_dir).join(path)
}

/// 算每件软件的信息（装没装、怎么装、怎么卸）。
fn resolve_all(
    entries: &[SoftwareEntry],
    base: &Path,
    install_dir: &str,
) -> Result<Vec<Resolved>, String> {
    let mut scripts = HashMap::new();
    for entry in entries {
        let Some(script) = entry.verify.as_deref() else {
            continue;
        };
        if script.starts_with("http://") || script.starts_with("https://") {
            continue;
        }
        let path = base.join(script.replace('\\', "/"));
        scripts.insert(script.to_string(), path);
    }
    resolve_all_with(entries, &scripts, install_dir)
}

/// 同上，但校验脚本路径已经给好了（打包版：脚本先下载到临时目录）。
fn resolve_all_with(
    entries: &[SoftwareEntry],
    scripts: &HashMap<String, PathBuf>,
    install_dir: &str,
) -> Result<Vec<Resolved>, String> {
    let mut resolved = Vec::new();
    for entry in entries {
        let target = resolve_target(entry.target.as_deref(), install_dir);
        let exe = entry.exe.clone();
        let verify = entry
            .verify
            .as_deref()
            .and_then(|script| scripts.get(script).cloned());

        // 装没装：校验脚本 → 安装目录 → 全局 PATH。
        let (verified, verified_version) = match verify.as_ref() {
            Some(verify) => verify_installed(verify, &target, exe.as_deref()),
            None => (false, None),
        };
        let found_in_target = exe
            .as_deref()
            .is_some_and(|exe| find_exe_in_dir(&target, exe));
        let found_on_path = exe.as_deref().is_some_and(is_on_path);
        let installed = verified || found_in_target || found_on_path;
        let installed_by = if !installed {
            "none"
        } else if found_in_target {
            "package"
        } else {
            "manual"
        };

        // 清单里写的版本（装 / 升 / 降都用它）。
        let manifest_version = entry.version.clone();

        // 本机装着的版本：校验脚本报的优先（合一条的 JDK 能报准），否则自己找。
        let local_version = if installed {
            verified_version.or_else(|| detect_local_version(entry, &target))
        } else {
            None
        };

        // 怎么装：winget / npm / 自己写的命令（清单写死了，不靠脚本）。
        let (install_type, install_command) = if let Some(package) = entry.package_id.as_deref() {
            (
                "winget".to_string(),
                format!(
                    "winget install --id {}",
                    fill_version(package, manifest_version.as_deref().unwrap_or(""))
                ),
            )
        } else if let Some(package) = entry.npm_package.as_deref() {
            ("npm".to_string(), format!("npm install -g {package}"))
        } else if let Some(command) = entry.install_command.as_deref() {
            (
                "custom".to_string(),
                fill_version(command, manifest_version.as_deref().unwrap_or("latest")),
            )
        } else {
            ("none".to_string(), String::new())
        };

        // 真的装在哪：注册表登记的目录 → exe 所在目录 → 查找范围目录。
        let install_dir = if installed {
            registry_install_location_for(exe.as_deref(), &entry.name)
                .or_else(|| {
                    find_exe_file(exe.as_deref().unwrap_or_default(), &target)
                        .and_then(|path| path.parent().map(Path::to_path_buf))
                })
                .unwrap_or_else(|| target.clone())
        } else {
            target.clone()
        };

        // 怎么卸：注册表卸载器 → winget → npm → 只能手动。
        let uninstall = if !installed {
            UninstallPlan::None
        } else if let Some(command) = registry_uninstall_for(exe.as_deref(), &entry.name) {
            // 注册表里的卸载程序 —— 手动装的、winget 装的通常都有。
            UninstallPlan::Registry(command)
        } else if let Some(package) = entry.package_id.clone() {
            // 合一条的清单（Java 8/17/21）包名带占位符 —— 按本机这版填。
            let version = local_version
                .as_deref()
                .or(manifest_version.as_deref())
                .unwrap_or("");
            UninstallPlan::Package(fill_version(&package, version))
        } else if let Some(package) = entry.npm_package.clone() {
            UninstallPlan::Npm(package)
        } else {
            UninstallPlan::Guide
        };

        // 版本：清单里写的 vs 本机装着的。
        let status = version_status(installed, manifest_version.as_deref(), local_version.as_deref());

        resolved.push(Resolved {
            install_type,
            package_id: entry.package_id.clone(),
            npm_package: entry.npm_package.clone(),
            target,
            installed,
            installed_by: installed_by.to_string(),
            uninstall,
            install_dir,
            install_command,
            install_template: entry.install_command.clone(),
            manifest_version,
            local_version,
            version_status: status,
        });
    }
    Ok(resolved)
}

/// 跑校验脚本：输出里有 `installed` 就算装了；后面跟着的版本号也带出来。
fn verify_installed(verify: &Path, target: &Path, exe: Option<&str>) -> (bool, Option<String>) {
    let args = vec![
        target.to_string_lossy().to_string(),
        exe.unwrap_or_default().to_string(),
    ];
    match run_script(verify, &args) {
        Ok(output) => {
            let installed = parse_verify_output(&output);
            let version = if installed {
                parse_verify_version(&output)
            } else {
                None
            };
            (installed, version)
        }
        Err(_) => (false, None),
    }
}

/// 校验脚本的输出 → 装没装。
fn parse_verify_output(text: &str) -> bool {
    let lower = text.to_lowercase();
    if lower.contains("not-installed")
        || lower.contains("not installed")
        || lower.contains("missing")
    {
        return false;
    }
    lower.contains("installed")
}

/// 校验脚本的输出 → 版本号（脚本报 `installed 21.0.13` 这种才有）。
fn parse_verify_version(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        let lower = line.to_lowercase();
        if !lower.starts_with("installed") {
            continue;
        }
        let rest = line["installed".len()..].trim();
        if rest.is_empty() {
            continue;
        }
        return Some(rest.to_string());
    }
    None
}

/// 安装目录里有没有这个可执行文件（目录本身 + 一级子目录）。
fn find_exe_in_dir(dir: &Path, exe: &str) -> bool {
    if exe.is_empty() || !dir.is_dir() {
        return false;
    }
    if exe_file_exists(&dir.join(exe)) {
        return true;
    }
    let Ok(reader) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in reader.flatten() {
        let path = entry.path();
        if path.is_dir() && exe_file_exists(&path.join(exe)) {
            return true;
        }
    }
    false
}

/// 文件在不在（Windows 上顺手试一下可执行扩展名）—— 找到就把路径给出来。
fn exe_file_path(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    #[cfg(windows)]
    {
        let stem = path.to_string_lossy();
        for ext in [".exe", ".cmd", ".bat", ".com"] {
            let candidate = PathBuf::from(format!("{stem}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 文件在不在（Windows 上顺手试一下可执行扩展名）。
fn exe_file_exists(path: &Path) -> bool {
    exe_file_path(path).is_some()
}

/// 可执行文件在不在 PATH 上（只找，不执行 —— 清单可能来自远程仓库）。
fn is_on_path(exe: &str) -> bool {
    if exe.is_empty() {
        return false;
    }
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path) {
        if exe_file_exists(&dir.join(exe)) {
            return true;
        }
    }
    false
}

/// 本机装着的版本号（拿不到就 None）。
///
/// 三路：npm 全局包的版本 → 注册表登记的版本 → 问程序自己（`--version`）。
fn detect_local_version(entry: &SoftwareEntry, target: &Path) -> Option<String> {
    if let Some(package) = entry.npm_package.as_deref() {
        if let Some(version) = npm_global_version(package) {
            return Some(version);
        }
    }
    if let Some(version) = registry_version_for(entry.exe.as_deref(), &entry.name) {
        return Some(version);
    }
    exe_version(entry.exe.as_deref(), target)
}

/// npm 全局包的版本（`npm ls -g` 的输出里有 `pkg@1.2.3`）。
fn npm_global_version(package: &str) -> Option<String> {
    let output = run_command(
        "npm",
        &[
            "ls".to_string(),
            "-g".to_string(),
            "--depth=0".to_string(),
            package.to_string(),
        ],
    )
    .ok()?;
    parse_npm_version(&output, package)
}

/// 从 `npm ls -g` 的输出里找 `pkg@1.2.3`。
fn parse_npm_version(output: &str, package: &str) -> Option<String> {
    let prefix = format!("{package}@");
    for line in output.lines() {
        let Some(index) = line.find(&prefix) else {
            continue;
        };
        let rest = &line[index + prefix.len()..];
        let version: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if !version.is_empty() {
            return Some(version);
        }
    }
    None
}

/// 问程序自己要版本（`--version`）。
fn exe_version(exe: Option<&str>, target: &Path) -> Option<String> {
    let exe = exe?;
    // 只跑正常的可执行文件名，别让清单塞奇怪的东西进来。
    if exe.is_empty()
        || exe.len() > 40
        || !exe
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    {
        return None;
    }
    let path = find_exe_file(exe, target)?;
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let output = match extension.as_str() {
        "cmd" | "bat" => run_command(
            "cmd",
            &[
                "/C".to_string(),
                path.to_string_lossy().to_string(),
                "--version".to_string(),
            ],
        ),
        _ => run_command(&path.to_string_lossy(), &["--version".to_string()]),
    }
    .ok()?;
    parse_version_token(&output)
}

/// 找可执行文件的完整路径（安装目录 → 一级子目录 → PATH）。
fn find_exe_file(exe: &str, target: &Path) -> Option<PathBuf> {
    if exe.is_empty() {
        return None;
    }
    if let Some(path) = exe_file_path(&target.join(exe)) {
        return Some(path);
    }
    if let Ok(reader) = std::fs::read_dir(target) {
        for entry in reader.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = exe_file_path(&path.join(exe)) {
                    return Some(found);
                }
            }
        }
    }
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        if let Some(found) = exe_file_path(&dir.join(exe)) {
            return Some(found);
        }
    }
    None
}

/// 输出里第一个像版本号的片段（`v24.21.0` → `24.21.0`）。
fn parse_version_token(output: &str) -> Option<String> {
    for token in output.split_whitespace() {
        let token = token.trim_start_matches('v').trim_start_matches('V');
        if token.is_empty() || !token.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let version: String = token
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let version = version.trim_end_matches('.').to_string();
        if version.contains('.') {
            return Some(version);
        }
    }
    None
}

/// 清单版本和本机版本比一比：本机旧 → upgrade（可升级），本机新 → downgrade。
fn version_status(installed: bool, manifest: Option<&str>, local: Option<&str>) -> String {
    if !installed {
        return "none".to_string();
    }
    let (Some(manifest), Some(local)) = (manifest, local) else {
        return "unknown".to_string();
    };
    match compare_versions(local, manifest) {
        Some(std::cmp::Ordering::Less) => "upgrade".to_string(),
        Some(std::cmp::Ordering::Greater) => "downgrade".to_string(),
        Some(std::cmp::Ordering::Equal) => "same".to_string(),
        None => "unknown".to_string(),
    }
}

/// 比两个版本号（只看数字段，前大算新）。
fn compare_versions(left: &str, right: &str) -> Option<std::cmp::Ordering> {
    let left = version_segments(left);
    let right = version_segments(right);
    if left.is_empty() || right.is_empty() {
        return None;
    }
    for index in 0..left.len().max(right.len()) {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        if a != b {
            return Some(a.cmp(&b));
        }
    }
    Some(std::cmp::Ordering::Equal)
}

/// 版本号里的数字段（`2.54.0.windows.1` → [2, 54, 0]）。
fn version_segments(version: &str) -> Vec<u64> {
    let mut segments = Vec::new();
    for part in version.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            break;
        }
        match digits.parse::<u64>() {
            Ok(value) => segments.push(value),
            Err(_) => break,
        }
    }
    segments
}

/// 跑脚本，把输出（尾部几行）带回来。
///
/// 脚本参数固定两个：安装目录、可执行文件名。
fn run_script(script: &Path, args_in: &[String]) -> Result<String, String> {
    let extension = script
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let (program, prefix): (&str, Vec<String>) = match extension.as_str() {
        "ps1" => (
            "powershell",
            vec![
                "-NoProfile".to_string(),
                "-ExecutionPolicy".to_string(),
                "Bypass".to_string(),
                "-File".to_string(),
                script.to_string_lossy().to_string(),
            ],
        ),
        "sh" => ("sh", vec![script.to_string_lossy().to_string()]),
        _ => (
            "cmd",
            vec![
                "/C".to_string(),
                script.to_string_lossy().to_string(),
            ],
        ),
    };

    let mut args = prefix;
    args.extend_from_slice(args_in);
    run_command(program, &args)
}

/// 跑一条命令，把输出（尾部几行）带回来。
fn run_command(program: &str, args: &[String]) -> Result<String, String> {
    let mut command = agentspace_core::proc::command(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = command
        .output()
        .map_err(|e| format!("执行失败：{e}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if !output.status.success() {
        let detail = if stderr.is_empty() { stdout } else { stderr };
        return Err(format!(
            "执行失败（退出码 {:?}）：{}",
            output.status.code(),
            last_lines(&detail, 6)
        ));
    }
    let detail = if stdout.is_empty() { stderr } else { stdout };
    if detail.is_empty() {
        Ok("命令执行完成（没有输出）".to_string())
    } else {
        Ok(last_lines(&detail, 10))
    }
}

/// 读本地清单文件（一个 json，里面一个数组）。
///
/// 文件还没有 → 当成空清单（界面展示空状态，告诉用户清单该放哪），不算错误。
fn read_local_file(file: &Path, relative: &str) -> Result<Vec<SoftwareEntry>, String> {
    if !file.is_file() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(file).map_err(|e| format!("读清单失败：{e}（{relative}）"))?;
    parse_catalog(&text)
}

/// 读 GitHub 上的清单文件（一个 json，里面一个数组）。
///
/// 返回清单内容 + 清单所在目录的 raw 地址（校验脚本从那儿下载）。
async fn fetch_catalog(
    client: &reqwest::Client,
    repo: &str,
    path: &str,
    branch: &str,
) -> Result<(String, String), String> {
    let repo = parse_repo_url(repo)
        .ok_or_else(|| format!("看不出仓库地址：{repo}（应该像 https://github.com/owner/repo）"))?;
    let file = path.trim().trim_matches('/').to_string();
    let branch = {
        let value = branch.trim();
        if value.is_empty() {
            "main".to_string()
        } else {
            value.to_string()
        }
    };

    // 脚本路径是相对清单所在目录的 → raw 地址要带上清单的目录。
    let dir = match file.rfind('/') {
        Some(index) => file[..index].to_string(),
        None => String::new(),
    };
    let mut base_url = raw_base(&repo.owner, &repo.name, &branch)?;
    if !dir.is_empty() {
        base_url = format!("{base_url}{dir}/");
    }
    let url = format!("{base_url}/{}", file.rsplit('/').next().unwrap_or(&file));
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("连 GitHub 失败：{e}"))?;
    let status = response.status();
    let text = response.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("GitHub 返回 {status}：{}", last_lines(&text, 2)));
    }
    Ok((text, base_url))
}

/// raw.githubusercontent 的目录地址（末尾带斜杠）。
fn raw_base(owner: &str, name: &str, branch: &str) -> Result<String, String> {
    let mut url = url::Url::parse(&format!(
        "https://raw.githubusercontent.com/{}/{}/",
        owner, name
    ))
    .map_err(|e| e.to_string())?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "仓库地址不合法".to_string())?;
        segments.push(branch);
    }
    Ok(url.to_string())
}

/// 注册表里匹配到的一项：卸载命令 + 版本号 + 安装目录。
#[cfg(windows)]
struct RegistryEntry {
    uninstall: String,
    version: String,
    location: String,
}

/// 扫注册表的卸载项，按可执行名 / 软件名匹配（宁严勿宽）。
///
/// Windows 上每个正常安装的软件都会在 `...\CurrentVersion\Uninstall` 下登记
/// 自己的卸载程序和版本号。
#[cfg(windows)]
fn registry_entries(exe: Option<&str>, product: &str) -> Vec<RegistryEntry> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    let needles: Vec<String> = [exe, Some(product)]
        .into_iter()
        .flatten()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty())
        .collect();
    if needles.is_empty() {
        return Vec::new();
    }

    let roots = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];

    let mut entries = Vec::new();
    for (hive, path) in roots {
        let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(path, KEY_READ) else {
            continue;
        };
        for name in root.enum_keys().flatten() {
            let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ) else {
                continue;
            };
            let display: String = sub.get_value("DisplayName").unwrap_or_default();
            if display.trim().is_empty() {
                continue;
            }
            let location: String = sub.get_value("InstallLocation").unwrap_or_default();
            let icon: String = sub.get_value("DisplayIcon").unwrap_or_default();
            // 宁严勿宽：只看图标路径 / 安装目录末尾 / 同名 —— 宽了会卸错软件。
            let matched = needles.iter().any(|needle| {
                icon.to_lowercase().ends_with(&format!("\\{needle}.exe"))
                    || location.trim_end_matches('\\').to_lowercase().ends_with(&format!("\\{needle}"))
                    || display.trim().to_lowercase() == *needle
            });
            if !matched {
                continue;
            }
            let quiet: String = sub.get_value("QuietUninstallString").unwrap_or_default();
            let normal: String = sub.get_value("UninstallString").unwrap_or_default();
            let command = if !quiet.trim().is_empty() { quiet } else { normal };
            let version: String = sub.get_value("DisplayVersion").unwrap_or_default();
            entries.push(RegistryEntry {
                uninstall: command,
                version,
                location,
            });
        }
    }
    entries
}

/// 注册表里的卸载命令 —— 手动装的软件靠它卸。
#[cfg(windows)]
fn registry_uninstall_for(exe: Option<&str>, product: &str) -> Option<String> {
    registry_entries(exe, product)
        .into_iter()
        .map(|entry| entry.uninstall)
        .find(|command| !command.trim().is_empty())
}

/// 注册表里登记的安装目录 —— 手动装的软件靠它知道装在哪。
#[cfg(windows)]
fn registry_install_location_for(exe: Option<&str>, product: &str) -> Option<PathBuf> {
    registry_entries(exe, product)
        .into_iter()
        .map(|entry| entry.location)
        .find(|location| !location.trim().is_empty())
        .map(|location| PathBuf::from(location.trim().trim_matches('"')))
}

/// 非 Windows 没有注册表这回事。
#[cfg(not(windows))]
fn registry_install_location_for(_exe: Option<&str>, _product: &str) -> Option<PathBuf> {
    None
}

/// 注册表里登记的版本号。
#[cfg(windows)]
fn registry_version_for(exe: Option<&str>, product: &str) -> Option<String> {
    registry_entries(exe, product)
        .into_iter()
        .map(|entry| entry.version)
        .find(|version| !version.trim().is_empty())
}

/// 非 Windows 没有注册表这回事 —— 只能 winget 或手动。
#[cfg(not(windows))]
fn registry_uninstall_for(_exe: Option<&str>, _product: &str) -> Option<String> {
    None
}

/// 非 Windows 没有注册表版本号。
#[cfg(not(windows))]
fn registry_version_for(_exe: Option<&str>, _product: &str) -> Option<String> {
    None
}

/// 临时目录（打包版下载校验脚本用）。
fn script_temp_dir() -> PathBuf {
    std::env::temp_dir().join("agentspace-software")
}

/// 从 raw 地址下载校验脚本到临时目录。
async fn download_script(
    client: &reqwest::Client,
    base_url: &str,
    script: &str,
    temp: &Path,
) -> Result<Option<PathBuf>, String> {
    let name = script.replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or("script").to_string();
    let path = temp.join(name);
    if path.is_file() {
        return Ok(Some(path));
    }
    let url = format!("{base_url}/{}", script.replace('\\', "/"));
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("下载脚本失败（{script}）：{e}"))?;
    if !response.status().is_success() {
        return Ok(None);
    }
    let bytes = response.bytes().await.map_err(|e| e.to_string())?;
    std::fs::create_dir_all(temp).map_err(|e| e.to_string())?;
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(Some(path))
}

/// 建 HTTP 客户端（走全局代理设置）。
fn build_client(paths: &agentspace_core::Paths) -> Result<reqwest::Client, String> {
    agentspace_core::proxy::apply_to(
        reqwest::Client::builder().timeout(Duration::from_secs(30)),
        paths,
    )
    .user_agent("AgentSpace")
    .build()
    .map_err(|e| format!("建 HTTP 客户端失败：{e}"))
}

/// 解析清单：一个 json 数组，每个元素一件软件。
///
/// 单个对象也认（就当只有一件软件）。
fn parse_catalog(text: &str) -> Result<Vec<SoftwareEntry>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| format!("不是合法的 json：{error}"))?;
    let items = match value {
        serde_json::Value::Array(items) => items,
        serde_json::Value::Object(_) => vec![value],
        _ => return Err("清单要是一个数组（每个元素是一件软件）".to_string()),
    };

    let mut entries: Vec<SoftwareEntry> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let text = serde_json::to_string(item).map_err(|error| error.to_string())?;
        let mut entry = parse_manifest(&format!("软件 {}", index + 1), &text)?;
        entry.id = unique_id(&entry.name, index, &entries);
        entries.push(entry);
    }
    Ok(entries)
}

/// 标识：软件名小写、空格转横杠；重名的加序号。
fn unique_id(name: &str, index: usize, existing: &[SoftwareEntry]) -> String {
    let base: String = name
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect();
    let base = if base.is_empty() {
        format!("item-{index}")
    } else {
        base
    };
    if existing.iter().any(|entry| entry.id == base) {
        format!("{base}-{index}")
    } else {
        base
    }
}

/// 解析一件软件的 json。
///
/// `fallback_name` 是清单里没写 name 时用的名字。
fn parse_manifest(fallback_name: &str, text: &str) -> Result<SoftwareEntry, String> {
    let manifest: Manifest =
        serde_json::from_str(text).map_err(|error| format!("不是合法的 json：{error}"))?;
    let name = first_of(&[manifest.name, manifest.title]).unwrap_or_else(|| fallback_name.to_string());
    let package_id = first_of(&[manifest.package_id]);
    let npm_package = first_of(&[manifest.npm_package]);
    let install_command = first_of(&[manifest.install_command]);
    if package_id.is_none() && npm_package.is_none() && install_command.is_none() {
        return Err(
            "没写 packageId（winget 包 ID）、npmPackage（npm 包名）或 installCommand（安装命令）"
                .to_string(),
        );
    }
    let (install_type, install) = if let Some(package) = package_id.as_deref() {
        ("winget".to_string(), format!("winget install --id {package}"))
    } else if let Some(package) = npm_package.as_deref() {
        ("npm".to_string(), format!("npm install -g {package}"))
    } else {
        ("custom".to_string(), install_command.clone().unwrap_or_default())
    };
    Ok(SoftwareEntry {
        id: fallback_name.to_string(),
        name,
        version: first_of(&[manifest.version]),
        description: first_of(&[manifest.description, manifest.desc]),
        install,
        install_type,
        package_id,
        npm_package,
        install_command,
        versions: manifest
            .versions
            .unwrap_or_default()
            .into_iter()
            .map(|version| version.trim().to_string())
            .filter(|version| !version.is_empty())
            .collect(),
        verify: first_of(&[manifest.verify]),
        target: first_of(&[manifest.target]),
        exe: first_of(&[manifest.exe, manifest.bin]),
        source: first_of(&[manifest.source, manifest.homepage]),
        installed: false,
        installed_by: "none".to_string(),
        uninstall_kind: "none".to_string(),
        local_version: None,
        version_status: "none".to_string(),
    })
}

/// 取第一个非空的值。
fn first_of(values: &[Option<String>]) -> Option<String> {
    values
        .iter()
        .flatten()
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

/// 取尾部几行（长的输出只留尾巴）。
fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.len() <= count {
        return lines.join("\n");
    }
    lines[lines.len() - count..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_accepts_relative_and_rejects_absolute() {
        assert_eq!(validate_relative("software").unwrap(), "software");
        assert_eq!(validate_relative("software\\tools").unwrap(), "software/tools");
        assert_eq!(validate_relative("").unwrap(), "");
        // 绝对路径 / 带盘符 / 往外跑，都不认
        assert!(validate_relative("/etc").is_err());
        assert!(validate_relative("C:\\tools").is_err());
        assert!(validate_relative("../secret").is_err());
    }

    #[test]
    fn manifest_parses_fields() {
        let entry = parse_manifest(
            "cursor",
            r#"{"name":"Cursor","version":"0.1.0","description":"AI 编辑器","packageId":"Anysphere.Cursor","verify":"verify/check.ps1","exe":"cursor"}"#,
        )
        .unwrap();
        assert_eq!(entry.id, "cursor");
        assert_eq!(entry.name, "Cursor");
        assert_eq!(entry.version.as_deref(), Some("0.1.0"));
        assert_eq!(entry.description.as_deref(), Some("AI 编辑器"));
        assert_eq!(entry.package_id.as_deref(), Some("Anysphere.Cursor"));
        assert_eq!(entry.install_type, "winget");
        assert!(entry.install.contains("winget install --id Anysphere.Cursor"));
        assert_eq!(entry.verify.as_deref(), Some("verify/check.ps1"));
        assert_eq!(entry.exe.as_deref(), Some("cursor"));
        assert!(entry.source.is_none());
    }

    #[test]
    fn manifest_accepts_bin_as_old_name_of_exe() {
        let entry = parse_manifest(
            "vscode",
            r#"{"packageId":"Microsoft.VisualStudioCode","bin":"code"}"#,
        )
        .unwrap();
        assert_eq!(entry.exe.as_deref(), Some("code"));
    }

    #[test]
    fn manifest_without_package_is_an_error() {
        assert!(parse_manifest("x", r#"{"name":"X"}"#).is_err());
    }

    #[test]
    fn manifest_accepts_install_command_and_versions() {
        let entry = parse_manifest(
            "moltskin",
            r#"{"name":"Moltskin","version":"1.0.20","installCommand":"curl https://x/Moltskin-{version}.exe","versions":["1.0.20","1.0.19"],"exe":"Moltskin"}"#,
        )
        .unwrap();
        assert_eq!(entry.install_type, "custom");
        assert_eq!(entry.install_command.as_deref(), Some("curl https://x/Moltskin-{version}.exe"));
        assert_eq!(entry.versions, vec!["1.0.20".to_string(), "1.0.19".to_string()]);
    }

    #[test]
    fn fill_version_replaces_the_placeholder() {
        assert_eq!(
            fill_version("curl https://x/Moltskin-{version}.exe", "1.0.20"),
            "curl https://x/Moltskin-1.0.20.exe"
        );
        assert_eq!(fill_version("plain command", "1.0.0"), "plain command");
    }

    #[test]
    fn fill_version_replaces_major_and_minor() {
        assert_eq!(
            fill_version("EclipseAdoptium.Temurin.{major}.JDK", "21.0.13.102"),
            "EclipseAdoptium.Temurin.21.JDK"
        );
        assert_eq!(
            fill_version("Python.Python.{major}.{minor}", "3.14.11"),
            "Python.Python.3.14"
        );
        assert_eq!(fill_version("pkg.{minor}", "3.10.11"), "pkg.10");
    }

    #[test]
    fn manifest_keeps_package_id_template() {
        let entry = parse_manifest(
            "java",
            r#"{"name":"Java","version":"21.0.13.102","packageId":"EclipseAdoptium.Temurin.{major}.JDK","versions":["21.0.13.102","17.0.21.102"],"exe":"java"}"#,
        )
        .unwrap();
        assert_eq!(entry.install_type, "winget");
        assert_eq!(
            entry.package_id.as_deref(),
            Some("EclipseAdoptium.Temurin.{major}.JDK")
        );
        assert_eq!(entry.versions.len(), 2);
    }

    #[test]
    fn verify_output_reads_the_version() {
        assert_eq!(
            parse_verify_version("installed 21.0.13").as_deref(),
            Some("21.0.13")
        );
        assert_eq!(parse_verify_version("installed").as_deref(), None);
        assert_eq!(parse_verify_version("not-installed").as_deref(), None);
    }

    #[test]
    fn npm_package_is_installed_globally() {
        let entry = parse_manifest("pnpm", r#"{"name":"pnpm","npmPackage":"pnpm"}"#).unwrap();
        assert_eq!(entry.install_type, "npm");
        assert_eq!(entry.install, "npm install -g pnpm");
        assert!(entry.package_id.is_none());
    }

    #[test]
    fn verify_output_reads_installed() {
        assert!(parse_verify_output("installed"));
        assert!(parse_verify_output("OK\ninstalled\n"));
        assert!(!parse_verify_output("not-installed"));
        assert!(!parse_verify_output("not installed"));
        assert!(!parse_verify_output("missing"));
    }

    #[test]
    fn exe_is_found_in_dir_and_sub_dir() {
        let dir = std::env::temp_dir().join(format!(
            "agent-compose-software-exe-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Tool")).unwrap();
        std::fs::write(dir.join("Tool").join("tool.bin"), b"x").unwrap();
        assert!(find_exe_in_dir(&dir, "tool.bin"));
        assert!(!find_exe_in_dir(&dir, "nope.bin"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_reads_an_array_of_manifests() {
        let dir = std::env::temp_dir().join(format!(
            "agent-compose-software-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("software.json"),
            r#"[{"name":"B","packageId":"b.pkg"},{"name":"A","packageId":"a.pkg"}]"#,
        )
        .unwrap();

        let entries = read_local_file(&dir.join("software.json"), "software/software.json").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, "b");
        assert_eq!(entries[1].id, "a");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_reports_broken_json() {
        let dir = std::env::temp_dir().join(format!(
            "agent-compose-software-broken-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("software.json");
        std::fs::write(&file, "{ not json").unwrap();

        let error = read_local_file(&file, "software/software.json").unwrap_err();
        assert!(error.contains("json"), "错误里要说明是 json 的问题：{error}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn catalog_ids_are_unique() {
        let entries = parse_catalog(
            r#"[{"name":"Git","packageId":"Git.Git"},{"name":"git","packageId":"Git.Git2"}]"#,
        )
        .unwrap();
        assert_eq!(entries[0].id, "git");
        assert_ne!(entries[0].id, entries[1].id);
    }

    #[test]
    fn versions_compare_by_numeric_segments() {
        assert_eq!(
            compare_versions("26.01", "24.08"),
            Some(std::cmp::Ordering::Greater)
        );
        assert_eq!(
            compare_versions("2.47.1", "2.54.0"),
            Some(std::cmp::Ordering::Less)
        );
        assert_eq!(
            compare_versions("1.2.3", "1.2.3"),
            Some(std::cmp::Ordering::Equal)
        );
        assert_eq!(compare_versions("abc", "1.0"), None);
    }

    #[test]
    fn version_status_says_upgrade_or_downgrade() {
        assert_eq!(version_status(true, Some("2.0.0"), Some("1.0.0")), "upgrade");
        assert_eq!(version_status(true, Some("1.0.0"), Some("2.0.0")), "downgrade");
        assert_eq!(version_status(true, Some("1.0.0"), Some("1.0.0")), "same");
        assert_eq!(version_status(true, Some("1.0.0"), None), "unknown");
        assert_eq!(version_status(false, Some("1.0.0"), Some("1.0.0")), "none");
    }

    #[test]
    fn npm_output_gives_the_version() {
        let output = "D:\\nodejs -> \u{1e4c}\u{2500}\u{2500} pnpm@11.28.11\n";
        assert_eq!(parse_npm_version(output, "pnpm"), Some("11.28.11".to_string()));
        assert_eq!(parse_npm_version(output, "other"), None);
    }

    #[test]
    fn version_token_is_read_from_program_output() {
        assert_eq!(
            parse_version_token("v24.21.0"),
            Some("24.21.0".to_string())
        );
        assert_eq!(
            parse_version_token("git version 2.54.0.windows.1"),
            Some("2.54.0.windows.1".to_string())
        );
        assert_eq!(parse_version_token("no version here"), None);
    }
}
