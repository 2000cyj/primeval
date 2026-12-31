//! Pi 扩展的管理。
//!
//! # Pi 的扩展从哪来
//!
//! 四个来源（见 pi 的 `docs/extensions.md`）：
//!
//! | 来源 | 位置 | 作用域 |
//! |---|---|---|
//! | 自动发现 | `~/.pi/agent/extensions/*.ts` | 全局 |
//! | 自动发现 | `<项目>/.pi/extensions/*.ts` | 项目 |
//! | 配置声明 | `settings.json` 的 `extensions: []` | 全局 / 项目 |
//! | package | 包里的 `extensions/` 目录 | 跟着包 |
//!
//! 扩展是 TypeScript 文件，导出默认工厂函数 `function (pi: ExtensionAPI)`。
//! Pi 用 jiti 加载 —— 不需要编译。
//!
//! # 为什么自己扫，不问 pi
//!
//! pi 的 `listConfiguredPackages()` 只给「配置了哪些包」，
//! 不给「包里有哪些扩展」。要看到扩展本身就得自己扫目录。

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::paths::Paths;

/// 扩展的来源种类。
///
/// 四个来源，按「谁放那儿、能不能绑」分：
///
/// | 来源 | 位置 | 运行时自动加载 | 能绑 | 能改 |
/// |---|---|---|---|---|
/// | 用户级 | `~/.pi/agent/extensions/` | ✅ 全局 | ❌ | ❌ |
/// | 项目级 | `<项目>/.pi/extensions/` | ✅ 只本项目 | ❌ | ❌ |
/// | npm | 工具箱 `extensions/npm/` | ❌ | ✅ | ✅ |
/// | 自定义 | 工具箱 `extensions/custom/` | ❌ | ✅ | ✅ |
/// | 内置 | 工具箱 `extensions/builtin/` | ❌ | ❌ | ✅ |
///
/// 前两个 Pi 自己会加载 —— 不用（也不能）由我们绑。
/// npm / 自定义要绑给智能体才会用上。
/// 内置的母本改了就生效（下次落地到项目时用改后的），
/// 但它不用绑 —— 运行时扩展自己会附带。
///
/// 「是不是 AgentSpace 自带的」另有一个标记（见 `builtin` 字段）：
/// `agentspace-mcp-bridge` 就是 AgentSpace 附带的，即使被放在自定义目录下。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionSourceKind {
    /// 用户级的（`~/.pi/agent/extensions/`）—— pi 自动发现，全局生效
    User,
    /// 项目级的（`<项目>/.pi/extensions/`）—— pi 自动发现，只对本项目生效
    Project,
    /// 我们从 npm 装到工具箱里的
    Npm,
    /// 用户自己写放到工具箱里的
    Custom,
    /// AgentSpace 自带的（工具箱 `extensions/builtin/`）—— 母本，可改
    Builtin,
}

impl ExtensionSourceKind {
    /// 显示名。
    pub fn label(self) -> &'static str {
        match self {
            ExtensionSourceKind::User => "用户级",
            ExtensionSourceKind::Project => "项目级",
            ExtensionSourceKind::Npm => "npm",
            ExtensionSourceKind::Custom => "自定义",
            ExtensionSourceKind::Builtin => "内置",
        }
    }

    /// 属于「工具箱」吗（工具箱里的扩展我们自己管，代码能改）。
    pub fn in_toolbox(self) -> bool {
        matches!(
            self,
            ExtensionSourceKind::Npm | ExtensionSourceKind::Custom | ExtensionSourceKind::Builtin
        )
    }

    /// 能不能绑定到智能体。
    ///
    /// pi 自动发现的扩展运行时自己会加载 —— 不用（也不能）由我们绑。
    /// 内置的 `agentspace.ts` 每次落地都会带过去 —— 也不用绑。
    pub fn bindable(self) -> bool {
        matches!(self, ExtensionSourceKind::Npm | ExtensionSourceKind::Custom)
    }
}

/// AgentSpace 自带的扩展。
///
/// 这些是**产品的一部分** —— 不是用户装的，也不是 npm 上的：
/// - `agentspace` —— CLI 落到项目 `.pi/extensions/agentspace.ts` 的运行时扩展
/// - `agentspace-mcp-bridge` —— MCP 桥接扩展（装在工具箱 `custom/` 下）
///
/// 认名字就够了：这两个名字都是我们自己写死的，用户改不了。
/// 位置（source）另说 —— 内置扩展照样分项目级、工具箱两处，
/// 「能不能绑」看的还是它落在哪儿。
pub const BUILTIN_EXTENSIONS: &[&str] = &["agentspace", "agentspace-mcp-bridge"];

/// 内置扩展的「母本」目录。
///
/// AgentSpace 自带扩展的**可编辑副本**放这儿 —— 改的是母本，
/// 下次落地到项目时用改后的那份。
///
/// ```text
/// ~/.agent-compose/extensions/builtin/
///   agentspace/
///     index.ts        ← 运行时扩展的母本（改这儿）
/// ```
pub fn builtin_dir(paths: &Paths) -> PathBuf {
    library_dir(paths).join("builtin")
}

/// 运行时扩展的出厂内容。
///
/// 母本不存在时用它兜底 —— 装上就有得用。
pub const BUILTIN_AGENTSPACE_SOURCE: &str = include_str!("../assets/agentspace-extension.ts");

/// 确保内置扩展的母本在库里（缺了就用出厂内容写一份）。
///
/// **只补缺的，不改已存在的** —— 用户改过的母本不能被覆盖。
pub fn ensure_builtin_sources(paths: &Paths) -> Result<(), String> {
    let dir = builtin_dir(paths).join("agentspace");
    let master = dir.join("index.ts");
    if master.is_file() {
        return Ok(());
    }
    fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败：{e}"))?;
    fs::write(&master, BUILTIN_AGENTSPACE_SOURCE).map_err(|e| format!("写入失败：{e}"))
}

/// 读内置扩展的母本（用户改过的那份）。
///
/// 没有母本就返回 `None` —— 调用方自己决定用不用出厂内容。
pub fn builtin_master(paths: &Paths, name: &str) -> Option<String> {
    let master = builtin_master_path(paths, name);
    fs::read_to_string(master).ok()
}

/// 内置扩展母本的路径（用于写回、删除、显示）。
pub fn builtin_master_path(paths: &Paths, name: &str) -> PathBuf {
    builtin_dir(paths).join(name).join("index.ts")
}

/// 写一个扩展的源码 —— 按它现在所在的位置写回去。
///
/// 目录 → 写 `index.ts`；文件 → 就写那个文件。
pub fn write_source(path: &Path, code: &str) -> Result<(), String> {
    let target = if path.is_dir() {
        path.join("index.ts")
    } else {
        path.to_path_buf()
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
    }
    fs::write(&target, code).map_err(|e| format!("写入 {} 失败：{e}", target.display()))
}

/// 写一个扩展的源码 —— 但只允许写扩展该在的地方。
///
/// 界面上「编辑」会把路径传回来，不能由着它写任意文件。
/// 只放行这三个地方：
/// - 工具箱 `~/.agent-compose/extensions/`
/// - Pi 全局目录 `~/.pi/agent/extensions/`
/// - 项目的 `.pi/extensions/`
pub fn write_source_in_place(paths: &Paths, path: &Path, code: &str) -> Result<(), String> {
    let target = if path.is_dir() {
        path.join("index.ts")
    } else {
        path.to_path_buf()
    };
    let text = target.to_string_lossy().replace('\\', "/");
    let library = library_dir(paths).to_string_lossy().replace('\\', "/");
    let agent = agent_dir(paths).to_string_lossy().replace('\\', "/");
    let allowed = text.starts_with(&library)
        || text.starts_with(&agent)
        || text.contains("/.pi/extensions/");
    if !allowed {
        return Err("只能改扩展所在目录里的文件".to_string());
    }
    // 只改脚本 —— 别把配置文件也改了
    let is_script = target
        .extension()
        .map(|ext| ext.eq_ignore_ascii_case("ts") || ext.eq_ignore_ascii_case("js"))
        .unwrap_or(false);
    if !is_script {
        return Err("只能改扩展脚本（.ts / .js）".to_string());
    }
    write_source(&target, code)
}

/// 是不是 AgentSpace 自带的扩展。
pub fn is_builtin_extension(name: &str) -> bool {
    BUILTIN_EXTENSIONS.contains(&name)
}


/// 一个已安装的扩展。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionInfo {
    /// 扩展名（文件名去掉扩展名）。
    pub name: String,
    /// 扩展文件或目录的绝对路径。
    pub path: PathBuf,
    /// 来源种类。
    pub source: ExtensionSourceKind,
    /// 是不是 AgentSpace 自带的（内置）。
    pub builtin: bool,
    /// 来自哪个包（来源是 package 时有值）。
    pub package: Option<String>,
    /// 是否启用（Pi 没有「禁用」机制 —— 停用靠移走文件）。
    pub enabled: bool,
    /// 文件大小（字节）。
    pub size: u64,
    /// 最后修改时间（epoch 毫秒）。
    pub updated_at_ms: u64,
}

/// Pi 的 agent 目录（`~/.pi/agent`）。
pub fn agent_dir(paths: &Paths) -> PathBuf {
    paths.home().join(".pi").join("agent")
}

/// 项目里 pi 的配置目录（`<项目>/.pi`）。
pub fn project_pi_dir(project: &Path) -> PathBuf {
    project.join(".pi")
}

/// 扫一个目录里的扩展。
///
/// 扩展是 `*.ts` / `*.js` 文件，或含 `index.ts` 的子目录。
fn scan_extensions(dir: &Path, kind: ExtensionSourceKind, package: Option<String>) -> Vec<ExtensionInfo> {
    let mut out: Vec<ExtensionInfo> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().map(|n| n.to_string_lossy().to_string());
        let Some(name) = name else { continue };

        // 停用的扩展被移到一边 —— 不算已装
        if name.starts_with('.') || name.ends_with(".disabled") {
            continue;
        }

        let is_file = path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("ts") || ext.eq_ignore_ascii_case("js"))
            .unwrap_or(false);
        let is_dir = path.is_dir() && path.join("index.ts").is_file();
        if !is_file && !is_dir {
            continue;
        }

        let stem = if is_dir {
            name.clone()
        } else {
            path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or(name.clone())
        };
        out.push(ExtensionInfo {
            name: stem.clone(),
            size: dir_size(&path),
            updated_at_ms: file_modified_ms(&path),
            enabled: true,
            path,
            source: kind,
            builtin: is_builtin_extension(&stem),
            package: package.clone(),
        });
    }
    out
}

/// 目录的总大小（字节）。
fn dir_size(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    for entry in entries.flatten() {
        total += dir_size(&entry.path());
    }
    total
}

/// 最后修改时间（epoch 毫秒）。
fn file_modified_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 扩展库的位置（工具箱指定位置）。
///
/// npm 下载的和自定义的扩展都放这儿 —— 不进 pi 的全局目录
/// （`~/.pi/agent/extensions/`），那是 pi 自带扩展的地方。
///
/// ```text
/// ~/.agent-compose/extensions/
///   npm/<name>/        npm 包（整包复制，含 package.json）
///   custom/<name>/     用户自己写的
/// ```
pub fn library_dir(paths: &Paths) -> PathBuf {
    paths.root().join("extensions")
}

/// 列出已安装的扩展。
///
/// 四个来源：
/// - **用户级**：`~/.pi/agent/extensions/` 里的 —— pi 自动发现，全局生效
/// - **项目级**：`<项目>/.pi/extensions/` 里的 —— pi 自动发现，只对本项目生效
/// - **npm**：我们装到工具箱里的
/// - **自定义**：用户自己写放到工具箱里的
///
/// 只有后两种能绑到智能体上。
pub fn list_installed(paths: &Paths, project: Option<&Path>) -> Vec<ExtensionInfo> {
    let mut out: Vec<ExtensionInfo> = Vec::new();

    // 1) 用户级的 —— `~/.pi/agent/extensions/`
    out.extend(scan_extensions(
        &agent_dir(paths).join("extensions"),
        ExtensionSourceKind::User,
        None,
    ));
    // 2) 项目级的 —— `<项目>/.pi/extensions/`
    //
    // 内置扩展的**落地副本**跳过 —— 它是内置母本部署过去的，
    // 重复列出来只会让人以为装了两份。
    if let Some(project) = project {
        let found = scan_extensions(
            &project_pi_dir(project).join("extensions"),
            ExtensionSourceKind::Project,
            None,
        );
        out.extend(
            found
                .into_iter()
                .filter(|item| !is_builtin_extension(&item.name)),
        );
    }

    // 2) 工具箱里的 npm 包
    //
    // 每个扩展一个自己的目录：`<lib>/npm/<flat>/`，
    // 依赖在它自己的 `node_modules/` 里。
    let npm_root = library_dir(paths).join("npm");
    if let Ok(entries) = std::fs::read_dir(&npm_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let name = read_package_name(&path).unwrap_or_else(|| {
                path.file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            });
            out.extend(scan_package(&path, ExtensionSourceKind::Npm, Some(name)));
        }
    }

    // 3) 工具箱里的自定义扩展
    let custom_root = library_dir(paths).join("custom");
    if let Ok(entries) = std::fs::read_dir(&custom_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            out.extend(scan_package(&path, ExtensionSourceKind::Custom, Some(name)));
        }
    }

    // 4) 内置扩展的母本 —— `extensions/builtin/<name>/`
    //
    // 这些是 AgentSpace 自带的：用户改了母本，下次落地就用改后的。
    let builtin_root = builtin_dir(paths);
    if let Ok(entries) = std::fs::read_dir(&builtin_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            out.extend(scan_package(&path, ExtensionSourceKind::Builtin, Some(name)));
        }
    }

    out.sort_by(|a, b| {
        a.source
            .label()
            .cmp(b.source.label())
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// 扫一个扩展目录。
///
/// 目录里可能是：
/// - `index.ts` / `index.js` —— 直接就是扩展
/// - `package.json` 的 `pi.extensions` 声明 —— 包带来的
fn scan_package(
    dir: &Path,
    kind: ExtensionSourceKind,
    name: Option<String>,
) -> Vec<ExtensionInfo> {
    let mut out: Vec<ExtensionInfo> = Vec::new();

    // package.json 的 pi.extensions 声明
    let declared = read_declared_extensions(dir);
    for path in declared {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let item_name = name.clone().unwrap_or(stem);
        out.push(ExtensionInfo {
            builtin: is_builtin_extension(&item_name),
            name: item_name,
            size: dir_size(&path),
            updated_at_ms: file_modified_ms(&path),
            enabled: true,
            path,
            source: kind,
            package: None,
        });
    }

    // index.ts / index.js
    for file_name in ["index.ts", "index.js"] {
        let path = dir.join(file_name);
        if !path.is_file() {
            continue;
        }
        // 已经被 package.json 声明过了就不重复
        if out.iter().any(|item| item.path == path) {
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let item_name = name.clone().unwrap_or(stem);
        out.push(ExtensionInfo {
            builtin: is_builtin_extension(&item_name),
            name: item_name,
            size: dir_size(&path),
            updated_at_ms: file_modified_ms(&path),
            enabled: true,
            path,
            source: kind,
            package: None,
        });
    }
    out
}

/// 读 package.json 里 `pi.extensions` 声明的扩展文件。
fn read_declared_extensions(dir: &Path) -> Vec<PathBuf> {
    let Ok(raw) = std::fs::read_to_string(dir.join("package.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let Some(items) = value
        .get("pi")
        .and_then(|pi| pi.get("extensions"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| item.as_str())
        .map(|rel| dir.join(rel.trim_start_matches("./")))
        .filter(|path| path.is_file())
        .collect()
}

/// 从 npm 装一个扩展到工具箱。
///
/// 不走 `pi install` —— 那会把声明写进 pi 的全局 settings.json，
/// 扩展也落在 pi 的全局目录。我们要自己管：装到 `~/.agent-compose/extensions/npm/`。
///
/// 步骤：`npm pack` 拿 tarball → 解压（tarball 里是 `package/` 前缀）。
pub fn install_from_npm(
    paths: &Paths,
    name: &str,
) -> Result<ExtensionInfo, String> {
    let trimmed = name.trim();
    validate_package_name(trimmed)?;

    let npm = match find_npm() {
        Some(path) => path,
        None => return Err("找不到 npm —— 装扩展需要 node 环境".to_string()),
    };

    // 先装到临时目录 —— npm 会把依赖一起装上（pack 不行，pack 只下 tarball）。
    //
    // 为什么用临时目录而不是直接装到工具箱：
    // `npm install X` 会重算整棵依赖树，把 node_modules 里**不相关的包删掉**。
    // 扩展库是多个扩展并存的 —— 装一个不能把别的冲掉。
    // 临时目录名要带随机后缀 —— 同进程里可能同时装多个（pid 是一样的）
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = std::env::temp_dir().join(format!("agentspace-npm-{}-{nonce}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("创建临时目录失败：{e}"))?;

    let output = crate::proc::command(&npm)
        .args([
            "install",
            trimmed,
            "--prefix",
            &staging.to_string_lossy(),
            "--no-save",
            "--silent",
            "--no-audit",
            "--no-fund",
        ])
        .output()
        .map_err(|e| format!("执行 npm 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "npm install {trimmed} 失败：{}",
            if stderr.is_empty() { "未知原因" } else { &stderr }
        ));
    }

    let staged_modules = staging.join("node_modules");
    let Some(package_dir) = resolve_in_node_modules(&staged_modules, trimmed) else {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("npm 装完了但找不到 {trimmed}"));
    };

    // 目标：每个扩展一个自己的目录，依赖跟着自己走。
    //
    //   <lib>/npm/<flat>/
    //     <包本体>
    //     node_modules/<依赖>/…
    //
    // 扩展里 `import yaml from 'yaml'` 靠的是 node 的模块解析（从扩展文件往上
    // 找 node_modules）—— 依赖不带在身边就会报 "Cannot find module 'yaml'"。
    let flat = flat_dir_name(trimmed);
    let target = library_dir(paths).join("npm").join(&flat);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::create_dir_all(&target).map_err(|e| format!("创建目录失败：{e}"))?;

    if let Err(error) = copy_dir(&package_dir, &target) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("复制扩展失败：{error}"));
    }

    // 依赖：只带这个包真正要的（直接 + 传递）
    let deps = collect_dependencies(&staged_modules, &package_dir);
    for (dep_name, dep_dir) in deps {
        let dest = target.join("node_modules").join(&dep_name);
        if let Some(parent) = dest.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(error) = copy_dir(&dep_dir, &dest) {
            eprintln!("复制依赖失败（{dep_name}）：{error}");
        }
    }
    let _ = std::fs::remove_dir_all(&staging);

    let found = scan_package(&target, ExtensionSourceKind::Npm, Some(trimmed.to_string()));
    found
        .into_iter()
        .next()
        .ok_or_else(|| format!("{trimmed} 里没找到扩展（包要先在 pi 的市场里发布）"))
}

/// 包名 → 目录名（scoped 的斜杠换成连字符，pi 只扫下一层）。
pub fn flat_dir_name(package: &str) -> String {
    package.replace('/', "-")
}

/// 递归复制目录。
pub fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("创建目录失败：{e}"))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("读目录失败：{e}"))?;
    for entry in entries.flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
            copy_dir(&source, &target)?;
        } else {
            std::fs::copy(&source, &target).map_err(|e| format!("复制文件失败：{e}"))?;
        }
    }
    Ok(())
}

/// 读一个自定义扩展的源码。
pub fn read_custom(paths: &Paths, name: &str) -> Result<String, String> {
    let target = library_dir(paths).join("custom").join(name.trim()).join("index.ts");
    std::fs::read_to_string(&target).map_err(|e| format!("读取失败：{e}"))
}

/// 校验自定义扩展名（不能为空、不能带路径分隔符或 `..`）。
fn validate_custom_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("扩展名不能为空".to_string());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed == "."
    {
        return Err("扩展名不合法".to_string());
    }
    Ok(trimmed.to_string())
}

/// 写一个自定义扩展的源码。
///
/// 自定义扩展就一个 `index.ts` —— pi 直接加载它。返回写到哪了。
pub fn write_custom(paths: &Paths, name: &str, code: &str) -> Result<PathBuf, String> {
    let trimmed = validate_custom_name(name)?;
    let dir = library_dir(paths).join("custom").join(&trimmed);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败：{e}"))?;
    let target = dir.join("index.ts");
    std::fs::write(&target, code).map_err(|e| format!("写入失败：{e}"))?;
    Ok(target)
}

/// 把一个本地已有扩展（目录或 `.ts` / `.js` 文件）导入工具箱自定义扩展。
///
/// - 单文件：改名为 `index.ts` / `index.js` 放进 `custom/<name>/`
/// - 目录：整目录原样复制（子目录、`node_modules` 一起带上），要求目录里
///   有 `index.ts` / `index.js` 或 `package.json` 的 `pi.extensions` 声明
///
/// `name` 不传时取目录名 / 文件名；同名扩展存在时只有 `force` 才覆盖。
/// 复制到临时目录成功后再替换目标目录，避免复制中途失败留下半个扩展。
pub fn import_custom(
    paths: &Paths,
    source: &Path,
    name: Option<&str>,
    force: bool,
) -> Result<ExtensionInfo, String> {
    if !source.exists() {
        return Err(format!("没找到扩展：{}", source.display()));
    }
    let default_name = if source.is_dir() {
        source
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    } else {
        source
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    let trimmed = validate_custom_name(name.unwrap_or(&default_name))?;
    let custom_root = library_dir(paths).join("custom");
    let target = custom_root.join(&trimmed);
    if target.exists() && !force {
        return Err(format!("已存在同名扩展：{trimmed}（要覆盖加 --force）"));
    }
    if !source.is_dir() && !source.is_file() {
        return Err(format!("不是文件也不是目录：{}", source.display()));
    }

    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = library_dir(paths).join(format!(".import-{}-{nonce}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);

    let copied = (|| -> Result<(), String> {
        fs::create_dir_all(&staging).map_err(|e| format!("创建临时目录失败：{e}"))?;
        if source.is_dir() {
            let has_extension = source.join("index.ts").is_file()
                || source.join("index.js").is_file()
                || !read_declared_extensions(source).is_empty();
            if !has_extension {
                return Err(
                    "目录里没找到扩展（需要 index.ts / index.js 或 package.json 的 pi.extensions）"
                        .to_string(),
                );
            }
            copy_dir(source, &staging)?;
        } else {
            let ext = source
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let target_file = match ext.as_str() {
                "ts" => "index.ts",
                "js" => "index.js",
                _ => return Err("只支持导入 .ts / .js 扩展文件或扩展目录".to_string()),
            };
            fs::copy(source, staging.join(target_file))
                .map_err(|e| format!("复制文件失败：{e}"))?;
        }
        Ok(())
    })();

    if let Err(error) = copied {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    fs::create_dir_all(&custom_root).map_err(|e| format!("创建目录失败：{e}"))?;
    if target.exists() {
        if let Err(error) = fs::remove_dir_all(&target) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!("删除旧扩展失败：{error}"));
        }
    }
    if let Err(error) = fs::rename(&staging, &target) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("导入失败：{error}"));
    }

    scan_package(&target, ExtensionSourceKind::Custom, Some(trimmed))
        .into_iter()
        .next()
        .ok_or_else(|| {
            "导入后没找到扩展（需要 index.ts / index.js 或 package.json 的 pi.extensions）".to_string()
        })
}

/// 删掉工具箱里的一个扩展（npm 或自定义）。
///
/// npm 的目录连同它自带的 node_modules 一起删 —— 依赖不会留成孤儿。
pub fn remove_from_library(
    paths: &Paths,
    source: ExtensionSourceKind,
    name: &str,
) -> Result<(), String> {
    match source {
        ExtensionSourceKind::Npm => {
            // 每个扩展一个自己的目录 —— 直接删掉就行
            // （依赖在它自己的 node_modules 里，一并清掉）
            //
            // 名字可以给扁平目录名（`@scope-pkg`）也可以给包名（`@scope/pkg`）——
            // 用户两个都习惯用。
            let npm_root = library_dir(paths).join("npm");
            let flat = flat_dir_name(name.trim());
            let dir = if npm_root.join(&flat).is_dir() {
                npm_root.join(&flat)
            } else {
                find_npm_package_dir(&npm_root, name.trim()).unwrap_or(npm_root.join(&flat))
            };
            if !dir.exists() {
                return Err(format!("没找到扩展：{name}"));
            }
            std::fs::remove_dir_all(&dir).map_err(|e| format!("删除失败：{e}"))
        }
        ExtensionSourceKind::Custom => {
            let dir = library_dir(paths).join("custom").join(name.trim());
            if !dir.exists() {
                return Ok(());
            }
            std::fs::remove_dir_all(&dir).map_err(|e| format!("删除失败：{e}"))
        }
        // 内置扩展的母本不能删 —— 删了下次启动又会补回来。
        // 要改就改（编辑是开放的）。
        ExtensionSourceKind::Builtin => {
            Err("内置扩展不能删除，可以直接改它的代码".to_string())
        }
        // pi 自动发现的不能删 —— 那是 pi 的东西
        ExtensionSourceKind::User | ExtensionSourceKind::Project => {
            Err("Pi 自动发现的扩展不能在这里删除".to_string())
        }
    }
}

/// 在工具箱的 npm 目录里按包名找一个扩展目录。
///
/// 目录名是扁平化的（`@dietrichgebert-ponytail`），但引用里存的可能是包名
/// （`@dietrichgebert/ponytail`）—— 所以得读 package.json 对上。
pub fn find_npm_package_dir(npm_root: &Path, package: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(npm_root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if read_package_name(&path).as_deref() == Some(package) {
            return Some(path);
        }
    }
    None
}

/// 给自定义扩展装 npm 依赖。
///
/// 自定义扩展就一个 `index.ts` —— 但它可以 import 第三方模块
/// （`@modelcontextprotocol/sdk` 之类）。node 靠「从扩展文件往上找
/// node_modules」解析，所以依赖得装在扩展自己的目录里：
///
/// ```text
/// <lib>/custom/<name>/
///   index.ts
///   node_modules/<依赖>/…
/// ```
///
/// 落地到项目时整个目录一起复制，依赖也就跟着走了。
pub fn install_custom_dependencies(
    paths: &Paths,
    name: &str,
    packages: &[String],
) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("扩展名不能为空".to_string());
    }
    if packages.is_empty() {
        return Err("没给要装的包".to_string());
    }
    let npm = match find_npm() {
        Some(path) => path,
        None => return Err("找不到 npm —— 装依赖需要 node 环境".to_string()),
    };

    let dir = library_dir(paths).join("custom").join(trimmed);
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建目录失败：{e}"))?;

    // 记一下装了什么 —— 界面上能看出这个扩展依赖啥
    let manifest_path = dir.join("package.json");
    let mut deps: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    if let Ok(raw) = std::fs::read_to_string(&manifest_path) {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(existing) = value.get("dependencies").and_then(|v| v.as_object()) {
                deps = existing.clone();
            }
        }
    }

    let mut args: Vec<String> = vec![
        "install".to_string(),
        "--prefix".to_string(),
        dir.to_string_lossy().to_string(),
        "--no-save".to_string(),
        "--silent".to_string(),
        "--no-audit".to_string(),
        "--no-fund".to_string(),
    ];
    for package in packages {
        validate_package_name(package.trim())?;
        args.push(package.trim().to_string());
    }

    let output = crate::proc::command(&npm)
        .args(&args)
        .output()
        .map_err(|e| format!("执行 npm 失败：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!(
            "npm install 失败：{}",
            if stderr.is_empty() { "未知原因" } else { &stderr }
        ));
    }

    // --no-save 不写 package.json —— 自己记一份，界面/CLI 才看得到依赖
    for package in packages {
        let version = installed_version(&dir.join("node_modules"), package.trim());
        deps.insert(
            package.trim().to_string(),
            serde_json::Value::String(version.unwrap_or_else(|| "*".to_string())),
        );
    }
    let manifest = serde_json::json!({
        "name": trimmed,
        "private": true,
        "dependencies": deps,
    });
    let manifest_text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    std::fs::write(&manifest_path, manifest_text).map_err(|e| format!("写 package.json 失败：{e}"))?;

    Ok(())
}

/// 读一个已装包的版本号。
fn installed_version(node_modules: &Path, package: &str) -> Option<String> {
    let dir = resolve_in_node_modules(node_modules, package)?;
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    value
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

/// 读 package.json 里的包名。
///
/// 目录名是扁平化的（`@dietrichgebert-ponytail`），显示时用回原名
/// （`@dietrichgebert/ponytail`）—— 包自己最清楚自己叫什么。
pub fn read_package_name(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let name = value.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

/// 读 package.json 里的 dependencies。
fn read_dependencies(dir: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(dir.join("package.json")) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Vec::new();
    };
    let Some(deps) = value.get("dependencies").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    deps.keys().map(|key| key.clone()).collect()
}

/// 在 node_modules 里找一个包（scoped 的多一层）。
pub fn resolve_in_node_modules(node_modules: &Path, name: &str) -> Option<PathBuf> {
    let mut dir = node_modules.to_path_buf();
    for part in name.split('/') {
        if part.is_empty() {
            return None;
        }
        dir = dir.join(part);
    }
    if dir.is_dir() { Some(dir) } else { None }
}

/// 算一个包的依赖闭包（直接 + 传递）。
///
/// npm 3+ 把依赖扁平化到 node_modules 顶层，所以闭包里的包都在那一层。
/// 扩展被复制到别的目录后，这些依赖得跟着走 —— 否则
/// `import yaml from 'yaml'` 会报 "Cannot find module 'yaml'"。
pub fn collect_dependencies(node_modules: &Path, pkg_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut queue: Vec<PathBuf> = vec![pkg_dir.to_path_buf()];

    while let Some(dir) = queue.pop() {
        for dep in read_dependencies(&dir) {
            let Some(dep_dir) = resolve_in_node_modules(node_modules, &dep) else {
                continue;
            };
            if seen.iter().any(|item| item == &dep) {
                continue;
            }
            seen.push(dep.clone());
            out.push((dep.clone(), dep_dir.clone()));
            queue.push(dep_dir);
        }
    }
    out
}

/// 校验 npm 包名。
///
/// 认两种：
/// - 普通包：`pi-web-access`
/// - scoped 包：`@dietrichgebert/ponytail`（斜杠只能有一个，且必须在 @ 后面）
fn validate_package_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("包名不能为空".to_string());
    }
    // scoped 包的 @ 后面是 `scope/name`，否则就是纯名字
    let (scope, body) = match name.strip_prefix('@') {
        Some(rest) => match rest.split_once('/') {
            Some((scope, body)) => (Some(scope), body),
            None => (None, rest),
        },
        None => (None, name),
    };

    if let Some(scope) = scope {
        if scope.is_empty() || scope.contains('/') {
            return Err(format!("包名不合法：{name}"));
        }
    }
    if body.is_empty() || body.contains('/') {
        return Err(format!("包名不合法：{name}"));
    }
    if body == "." || body == ".." || scope == Some(".") || scope == Some("..") {
        return Err(format!("包名不合法：{name}"));
    }
    // windows 文件名不能用的字符
    if body.chars().any(|ch| "<>:\"|?*".contains(ch)) {
        return Err(format!("包名不合法：{name}"));
    }
    Ok(())
}



/// 找 npm。
fn find_npm() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["npm.cmd", "npm.exe", "npm.bat", "npm"]
    } else {
        &["npm"]
    };
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}


/// 启用 / 停用一个扩展。
///
/// Pi 没有「禁用某个扩展」的机制 —— 它按目录里的文件加载。
/// 所以停用 = 把文件改名加 `.disabled` 后缀，启用 = 改回来。
pub fn set_enabled(path: &Path, enabled: bool) -> Result<(), String> {
    if enabled {
        // 停用时文件名变成了 `xxx.ts.disabled` —— 启用就是去掉这个后缀。
        // 两种传法都要认：
        // - 传停用后的路径（`xxx.ts.disabled`）→ 直接去掉后缀
        // - 传原始路径（`xxx.ts`）→ 找带后缀的那个
        if path.extension().map(|e| e == "disabled").unwrap_or(false) {
            let target = path.with_extension("");
            std::fs::rename(path, &target).map_err(|e| format!("启用失败：{e}"))?;
            return Ok(());
        }
        let candidate = PathBuf::from(format!("{}.disabled", path.display()));
        if candidate.exists() {
            std::fs::rename(&candidate, path).map_err(|e| format!("启用失败：{e}"))?;
        }
        return Ok(());
    }
    // 停用：改名加后缀
    let target = path.with_extension(format!(
        "{}.disabled",
        path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default()
    ));
    std::fs::rename(path, target).map_err(|e| format!("停用失败：{e}"))
}

/// 删掉一个扩展（文件或整个目录）。
pub fn remove(path: &Path) -> Result<(), String> {
    let result = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    result.map_err(|e| format!("删除失败：{e}"))
}

/// 读一个扩展的源码。
pub fn read_source(path: &Path) -> Result<String, String> {
    if path.is_dir() {
        let file = path.join("index.ts");
        return std::fs::read_to_string(&file).map_err(|e| format!("读取失败：{e}"));
    }
    std::fs::read_to_string(path).map_err(|e| format!("读取失败：{e}"))
}

/// 新扩展的模板。
pub const TEMPLATE: &str = r#"import type { ExtensionAPI } from "@earendil-works/pi-coding-agent"

export default function (pi: ExtensionAPI) {
  pi.on("session_start", async (_event, ctx) => {
    ctx.ui.notify("扩展已加载", "info")
  })
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_is_valid_ts_shape() {
        assert!(TEMPLATE.contains("export default function"));
        assert!(TEMPLATE.contains("ExtensionAPI"));
    }




    #[test]
    fn imports_local_extension_dir_and_file() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "agentspace-core-import-{}-{nonce}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let paths = Paths::new(&base);

        let source_dir = base.join("my-hook");
        std::fs::create_dir_all(&source_dir).unwrap();
        std::fs::write(source_dir.join("index.js"), "export default function () {}").unwrap();
        std::fs::write(source_dir.join("helper.js"), "export const x = 1").unwrap();
        let info = import_custom(&paths, &source_dir, None, false).unwrap();
        assert_eq!(info.name, "my-hook");
        let imported = library_dir(&paths).join("custom").join("my-hook");
        assert!(imported.join("index.js").is_file());
        assert!(imported.join("helper.js").is_file());
        assert!(import_custom(&paths, &source_dir, None, false).is_err());
        assert!(import_custom(&paths, &source_dir, None, true).is_ok());

        let single = base.join("single.ts");
        std::fs::write(&single, "export default function () {}").unwrap();
        let info = import_custom(&paths, &single, Some("renamed"), false).unwrap();
        assert_eq!(info.name, "renamed");
        assert!(library_dir(&paths).join("custom").join("renamed").join("index.ts").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn scans_ts_files_and_dirs() {
        let dir = std::env::temp_dir().join(format!("agentspace-core-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.ts"), "export default function () {}").unwrap();
        std::fs::write(dir.join("notes.md"), "x").unwrap();
        std::fs::create_dir_all(dir.join("pkg")).unwrap();
        std::fs::write(dir.join("pkg/index.ts"), "export default function () {}").unwrap();

        let found = scan_extensions(&dir, ExtensionSourceKind::User, None);
        let names: Vec<String> = found.iter().map(|item| item.name.clone()).collect();
        assert!(names.contains(&"a".to_string()), "{names:?}");
        assert!(names.contains(&"pkg".to_string()), "{names:?}");
        assert!(!names.contains(&"notes".to_string()), "{names:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabled_extension_is_not_listed() {
        let dir = std::env::temp_dir().join(format!("agentspace-core-ext2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.ts.disabled"), "x").unwrap();
        let found = scan_extensions(&dir, ExtensionSourceKind::User, None);
        assert!(found.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agentspace_extensions_are_marked_builtin() {
        // 项目目录里的运行时扩展
        let dir = std::env::temp_dir().join(format!("agentspace-core-ext3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agentspace.ts"), "export default function () {}").unwrap();
        std::fs::write(dir.join("other.ts"), "export default function () {}").unwrap();
        let found = scan_extensions(&dir, ExtensionSourceKind::Project, None);
        let by_name: std::collections::HashMap<String, bool> =
            found.iter().map(|item| (item.name.clone(), item.builtin)).collect();
        assert_eq!(by_name.get("agentspace"), Some(&true));
        assert_eq!(by_name.get("other"), Some(&false));

        // 工具箱里的桥接扩展
        let pkg = dir.join("agentspace-mcp-bridge");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("index.ts"), "export default function () {}").unwrap();
        let found = scan_package(&pkg, ExtensionSourceKind::Custom, Some("agentspace-mcp-bridge".into()));
        assert!(found.iter().any(|item| item.builtin));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn builtin_master_is_created_once_and_never_overwritten() {
        let home = std::env::temp_dir().join(format!("agentspace-core-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let paths = Paths::new(&home);

        // 第一次：用出厂内容补一份母本
        ensure_builtin_sources(&paths).unwrap();
        let master = builtin_master_path(&paths, "agentspace");
        assert!(master.is_file());
        assert_eq!(
            std::fs::read_to_string(&master).unwrap(),
            BUILTIN_AGENTSPACE_SOURCE
        );

        // 用户改了 —— 再跑不能覆盖
        std::fs::write(&master, "// 我改的").unwrap();
        ensure_builtin_sources(&paths).unwrap();
        assert_eq!(std::fs::read_to_string(&master).unwrap(), "// 我改的");

        // 读出来的就是改过的那份
        assert_eq!(
            builtin_master(&paths, "agentspace").unwrap(),
            "// 我改的"
        );

        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn write_source_in_place_only_touches_extension_scripts() {
        let home = std::env::temp_dir().join(format!("agentspace-core-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let paths = Paths::new(&home);

        // 工具箱里的扩展 —— 可以改
        let dir = library_dir(&paths).join("custom").join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.ts"), "old").unwrap();
        write_source_in_place(&paths, &dir.join("index.ts"), "new").unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("index.ts")).unwrap(), "new");

        // 扩展目录下的非脚本文件 —— 不能动
        let pkg = library_dir(&paths).join("npm").join("demo");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(pkg.join("package.json"), "{}").unwrap();
        assert!(write_source_in_place(&paths, &pkg.join("package.json"), "{}").is_err());

        // 工具箱之外的文件 —— 不能动
        let outside = home.join("elsewhere.ts");
        std::fs::write(&outside, "x").unwrap();
        assert!(write_source_in_place(&paths, &outside, "y").is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "x");

        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    /// 实测：从 npm 装一个扩展到工具箱
    #[test]
    #[ignore = "需要网络"]
    fn live_install_from_npm() {
        let paths = Paths::from_env();
        let info = install_from_npm(&paths, "pi-subagents").unwrap();
        println!("装好了：{} -> {:?}", info.name, info.path);
        assert!(info.path.exists());
        // 装到工具箱，不在 pi 的全局目录
        assert!(info.path.to_string_lossy().contains("agent-compose"));

        // 每个扩展一个自己的目录，依赖跟着自己走
        let dir = library_dir(&paths).join("npm").join("pi-subagents");
        assert!(dir.join("package.json").is_file());
        assert!(dir.join("node_modules").is_dir(), "依赖没跟着装");
    }

    /// 装第二个扩展不能把第一个冲掉。
    ///
    /// `npm install X` 会重算整棵依赖树，把 node_modules 里不相关的包删掉 ——
    /// 所以每个扩展得装到自己的目录。
    #[test]
    #[ignore = "需要网络"]
    fn live_install_keeps_other_extensions() {
        let paths = Paths::from_env();
        install_from_npm(&paths, "pi-subagents").unwrap();
        install_from_npm(&paths, "@dietrichgebert/ponytail").unwrap();
        install_from_npm(&paths, "billion-context").unwrap();
        install_from_npm(&paths, "context-mode").unwrap();

        let npm_root = library_dir(&paths).join("npm");
        assert!(npm_root.join("pi-subagents").join("package.json").is_file());
        assert!(npm_root
            .join("@dietrichgebert-ponytail")
            .join("package.json")
            .is_file());
        assert!(npm_root.join("billion-context").join("package.json").is_file());
        assert!(npm_root.join("context-mode").join("package.json").is_file());
    }
}

#[cfg(test)]
mod scoped_tests {
    use super::*;

    #[test]
    fn accepts_scoped_package_names() {
        assert!(validate_package_name("@dietrichgebert/ponytail").is_ok());
        assert!(validate_package_name("pi-web-access").is_ok());
        assert!(validate_package_name("@scope/pkg").is_ok());
    }

    #[test]
    fn rejects_broken_package_names() {
        assert!(validate_package_name("").is_err());
        assert!(validate_package_name("a/b/c").is_err());
        assert!(validate_package_name("@/pkg").is_err());
        assert!(validate_package_name("@scope/").is_err());
        assert!(validate_package_name("../escape").is_err());
        assert!(validate_package_name("bad:name").is_err());
    }

    #[test]
    fn scoped_name_resolves_in_node_modules() {
        let root = Path::new("/lib/node_modules");
        assert_eq!(
            resolve_in_node_modules(root, "@dietrichgebert/ponytail"),
            None
        );
    }

    /// 停用再启用要能改回原文件名。
    ///
    /// 停用把 `xxx.ts` 改名成 `xxx.ts.disabled` —— 启用时得找得回来。
    #[test]
    fn enable_restores_disabled_file() {
        let dir = std::env::temp_dir().join("agentspace-core-toggle");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my-ext.ts");
        std::fs::write(&file, "export default () => {}").unwrap();

        set_enabled(&file, false).unwrap();
        assert!(!file.exists());
        let disabled = dir.join("my-ext.ts.disabled");
        assert!(disabled.exists(), "停用后应该是 my-ext.ts.disabled");

        // 传原始路径
        set_enabled(&file, true).unwrap();
        assert!(file.exists(), "启用后应该改回 my-ext.ts");

        // 传停用后的路径
        set_enabled(&file, false).unwrap();
        set_enabled(&disabled, true).unwrap();
        assert!(file.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod live_tests2 {
    use super::*;

    /// 实测：装完的 scoped 包能被列出来、也能被删掉
    #[test]
    #[ignore = "需要网络"]
    fn live_scoped_roundtrip() {
        let paths = Paths::from_env();
        let pkg = "@dietrichgebert/ponytail";
        let info = install_from_npm(&paths, pkg).unwrap();
        println!("装好了：{} -> {:?}", info.name, info.path);
        assert_eq!(info.name, pkg);

        // 列出来时能认出它
        let listed = list_installed(&paths, None);
        let found = listed.iter().find(|item| item.source == ExtensionSourceKind::Npm);
        println!("列出来：{:?}", found.map(|i| i.name.clone()));
        assert!(found.is_some());

        // 删得掉（目录名是扁平化的）
        remove_from_library(&paths, ExtensionSourceKind::Npm, pkg).unwrap();
        let after = list_installed(&paths, None);
        assert!(!after
            .iter()
            .any(|item| item.source == ExtensionSourceKind::Npm && item.name == pkg));
        println!("删掉了");
    }
}
