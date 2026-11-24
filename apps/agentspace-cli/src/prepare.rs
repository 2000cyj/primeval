//! 把智能体的能力落到启动目录里。
//!
//! 这一层是**运行时无关**的：具体落在哪儿、条目长什么样，由
//! [`Runtime`](crate::runtime::Runtime) 决定。这里只管流程：
//!
//! 1. 看落地记录，版本对不上就问用户要不要覆盖
//! 2. skill → 运行时的 skill 目录
//! 3. 指令 → 运行时的指令文件（托管块）
//! 4. 扩展 → 运行时的扩展文件（没有扩展机制就跳过）
//! 5. MCP   → 运行时的 MCP 配置（每个上游一条）
//! 6. 写落地记录

use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use agentspace_core::agent::CreatedAgent;
use agentspace_core::Paths;
use crate::mcp;
use crate::runtime::Runtime;

/// 托管块的起止标记（用块圈住自己写的内容，块外的内容永远不动）。
const BLOCK_BEGIN: &str = "<!-- BEGIN AGENTSPACE-RUNTIME (auto-managed; do not edit) -->";
const BLOCK_END: &str = "<!-- END AGENTSPACE-RUNTIME -->";
/// 托管块与用户内容之间的分隔。
const BLOCK_SEPARATOR: &str = "\n\n";

/// 落地记录（默认在运行时的配置目录下）。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LandedState {
    /// 落地时对应的智能体 id
    pub agent_id: String,
    /// 落地时对应的智能体名
    pub agent_name: String,
    /// 落地时的智能体版本
    pub version: u64,
    /// 落地时用的运行时（Pi）
    pub runtime: String,
    /// 写了哪些文件（相对启动目录）
    pub files: Vec<String>,
    /// 写进 MCP 配置的条目名。
    ///
    /// 下次启动时靠它认出自家的条目：不再绑定的删掉，别人手写的留着。
    pub mcp_entries: Vec<String>,
}

impl Default for LandedState {
    fn default() -> Self {
        Self {
            agent_id: String::new(),
            agent_name: String::new(),
            version: 0,
            runtime: String::new(),
            files: Vec::new(),
            mcp_entries: Vec::new(),
        }
    }
}

/// 要不要覆盖项目里已有的配置。
///
/// 三种情形：
/// - 没落过地 / 版本一样 → 直接覆盖
/// - 版本不一样 → 问用户（终端里人说了算）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overwrite {
    /// 直接用新版本覆盖
    Yes,
    /// 问用户（用户答「否」就保留项目里现有的）
    Ask,
}

/// 根据「落地时的版本」和「当前版本」决定要不要问。
///
/// 版本一样 → 直接覆盖（不用打扰用户）。
/// 版本不一样 → 问一次（用户可能故意留在旧版上）。
pub fn decide_overwrite(landed: Option<u64>, current: u64) -> Overwrite {
    match landed {
        Some(version) if version != current => Overwrite::Ask,
        _ => Overwrite::Yes,
    }
}

/// 落地时的覆盖策略。
///
/// 策略只管一件事：**项目里已经有东西了，要不要先问一句**。
///
/// | 命令 | 策略 | 询问在哪 |
/// | --- | --- | --- |
/// | `run` | 版本变了才问 | `land_with` 内部 |
/// | `install` | 目录里有就问 | 调用前（`confirm_install`） |
/// | `update` | 直接覆盖，不问 | 调用前（`confirm_install`） |
///
/// 「要不要问」由调用方在调用前决定 —— 有些问题（当前目录装的是另一个
/// 智能体）只有调用方知道该怎么问。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandPolicy {
    /// 版本对不上才问（`run` 的行为）
    AskOnVersionChange,
    /// 直接覆盖，不问（`install` / `update` —— 询问已在调用前完成）
    Always,
}

/// 读落地记录（没有就是没落过地）。
pub fn read_state(path: &Path) -> Option<LandedState> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// 写落地记录。
pub fn write_state(path: &Path, state: &LandedState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_string_pretty(state).unwrap_or_default();
    fs::write(path, format!("{raw}\n"))
}

/// 复制一个目录的内容（覆盖已有的同名文件）。
fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// 复制 skill 仓库里的一个 skill 到运行时的 skill 目录。
///
/// 名字用 skill 目录名 —— 跟运行时自己的发现规则一致。
/// 同名怎么办由运行时决定（它先到先得），这里不额外做避让。
///
/// **先清空再拷** —— 直接盖的话，上游删掉的文件会留在项目里。
/// skill 更新后少了个文件，项目里那份还带着，agent 读到的就是旧的。
pub fn land_skill(skills_dir: &Path, skill_dir: &Path) -> std::io::Result<PathBuf> {
    let name = skill_dir
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        return Err(std::io::Error::other("skill 目录名无效"));
    }
    let target = skills_dir.join(&name);
    // 先清掉旧的 —— 盖上去的话上游删的文件会留着
    let _ = fs::remove_dir_all(&target);
    copy_dir(skill_dir, &target)?;
    Ok(target)
}

/// 一条 wiki 作用域条目。
///
/// 写进两处：
/// - 指令托管块（给 agent 看标题 + slug）
/// - 作用域文件（给扩展算搜索和关系用）
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiScopeEntry {
    /// 页面 slug（目录名）。
    pub slug: String,
    /// 页面标题。
    pub title: String,
    /// 标签。
    pub tags: Vec<String>,
    /// 父页面 slug。
    pub parent: Option<String>,
    /// 本页引用的其它页面（`[[链接]]`）。
    pub links: Vec<String>,
}

/// 作用域文件的内容。
///
/// 扩展拿到它就知道「这个智能体能看到哪些页面」——
/// 不用自己扫 wiki 目录，也不用自己判断权限。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WikiScopeFile {
    /// wiki 根目录（绝对路径）。
    pub wiki_root: String,
    /// 可见页面（已展开子树）。
    pub pages: Vec<WikiScopeEntry>,
}

/// 算出智能体可见的 wiki 页面（展开子树后的完整列表）。
///
/// 绑定的是**入口页面**，它的整棵子树自动跟着可见 ——
/// 用户在 wiki 里新建子页面后，不用回头改智能体配置。
pub fn wiki_scope_entries(paths: &Paths, roots: &[String]) -> Vec<WikiScopeEntry> {
    let slugs = agentspace_core::wiki::expand_scope(paths, roots);
    let mut out = Vec::new();
    for slug in slugs {
        let Ok(page) = agentspace_core::wiki::read_page(paths, &slug) else {
            continue;
        };
        out.push(WikiScopeEntry {
            slug: page.slug,
            title: page.title,
            tags: page.tags,
            parent: page.parent,
            links: page.links,
        });
    }
    out
}

/// 生成托管块内容：身份 + 指令 + 已装 skill 清单 + 知识库索引。
///
/// 知识库那块**只注入标题 / slug / 标签**，不注入正文 ——
/// 正文由 agent 自己调 `wiki_read` 拉。
///
/// 这跟 skill 的处理是同一个哲学：只告诉 agent「有什么」，
/// 「内容是什么」让它自己去拿。全部正文一次性灌进 prompt
/// 会把上下文吃光，而且 agent 根本不知道该看哪一篇。
pub fn build_block(
    agent: &CreatedAgent,
    skill_names: &[String],
    wiki_pages: &[WikiScopeEntry],
) -> String {
    let mut out = String::new();
    out.push_str("## Agent Identity\n\n");
    out.push_str(&format!("**You are: {}**\n\n", agent.name.trim()));
    let instruction = agent.instruction.trim();
    if !instruction.is_empty() {
        out.push_str(instruction);
        out.push_str("\n\n");
    }
    if !skill_names.is_empty() {
        out.push_str("## Skills\n\n");
        out.push_str("You have the following skills installed (discovered automatically):\n\n");
        for name in skill_names {
            out.push_str(&format!("- **{name}**\n"));
        }
        out.push_str("\n");
    }
    if !wiki_pages.is_empty() {
        out.push_str("## Knowledge Base\n\n");
        out.push_str(
            "你有一个内部知识库（AgentSpace Wiki），已绑定以下页面：\n\n",
        );
        for page in wiki_pages {
            out.push_str(&format!("- **{}**（slug: {}）", page.title, page.slug));
            if !page.tags.is_empty() {
                out.push_str(&format!(" —— tags: {}", page.tags.join(", ")));
            }
            out.push('\n');
        }
        out.push_str("\n");
        out.push_str(
            "回答内部流程、约定、历史决策类问题前，先用 wiki_search 检索，\n\
             再用 wiki_read 读全文；wiki_neighbors 可以查关联页面。\n\
             引用知识库内容时注明页面标题。\n\n",
        );
    }
    out
}

/// 写 wiki 作用域文件。
///
/// 写的是**展开后的可见页面列表** —— 扩展不用自己算作用域，
/// 也不用扫 wiki 目录判断权限。
pub fn write_wiki_scope(
    path: &Path,
    wiki_root: &Path,
    pages: &[WikiScopeEntry],
) -> std::io::Result<()> {
    let file = WikiScopeFile {
        wiki_root: wiki_root.to_string_lossy().to_string(),
        pages: pages.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file)
        .map_err(|e| std::io::Error::other(format!("序列化 wiki 作用域失败：{e}")))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, format!("{text}\n"))
}

/// 把内容写进（或替换掉）指令文件的托管块。
///
/// - 文件不存在 → 只写这个块
/// - 文件存在、没有块 → 追加分隔符 + 块（用户原内容保留）
/// - 文件已有块 → 原地替换块内容（反复跑不会越写越长）
pub fn write_managed_block(path: &Path, body: &str) -> std::io::Result<()> {
    let block = format!("{BLOCK_BEGIN}\n{}\n{BLOCK_END}\n", body.trim_end());
    let existing = fs::read_to_string(path).ok();
    let content = match existing {
        None => block,
        Some(text) => match (text.find(BLOCK_BEGIN), text.find(BLOCK_END)) {
            (Some(start), Some(end)) if end > start => {
                let head = &text[..start];
                let tail = &text[end + BLOCK_END.len()..];
                format!("{head}{block}{tail}")
            }
            _ => {
                let mut out = text;
                if !out.is_empty() {
                    out.push_str(BLOCK_SEPARATOR);
                }
                out.push_str(&block);
                out
            }
        },
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, content)
}

/// 把托管块从文件里去掉（用户自己写的内容留着）。
///
/// 用于迁移：以前指令写在项目根目录，现在改写到运行时自己的位置，
/// 旧位置那份不能留 —— 否则指令会同时被读到两次
/// （原生发现 + 扩展注入）。
///
/// 文件不存在、或者里面没有托管块 → 什么都不做。
pub fn remove_managed_block(path: &Path) -> std::io::Result<bool> {
    let Some(text) = fs::read_to_string(path).ok() else {
        return Ok(false);
    };
    let (Some(start), Some(end)) = (text.find(BLOCK_BEGIN), text.find(BLOCK_END)) else {
        return Ok(false);
    };
    if end < start {
        return Ok(false);
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end + BLOCK_END.len()..]);
    let out = out.trim_end().to_string();
    let out = if out.is_empty() {
        String::new()
    } else {
        format!("{out}\n")
    };
    fs::write(path, out)?;
    Ok(true)
}

/// 写运行时扩展到项目里。
pub fn write_extension(path: &Path, source: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, source)
}

/// 合并 MCP 配置：**每个绑定的上游写一条**，别的一个都不动。
///
/// 写进来的条目标记在 `mcpServers.<名字>.x-agentspace` 下（值为 `true`），
/// 方便下次清理：不再绑定的条目能被认出来并删掉，别人的条目不动。
pub fn merge_mcp_config(
    path: &Path,
    entries: &[(String, serde_json::Value)],
    remove: &[String],
) -> std::io::Result<()> {
    let mut doc: serde_json::Value = fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !doc.is_object() {
        doc = serde_json::json!({});
    }
    let root = doc.as_object_mut().expect("刚保证是对象");
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    if !servers.is_object() {
        *servers = serde_json::json!({});
    }
    let map = servers.as_object_mut().expect("刚保证是对象");

    // 清理旧格式：之前把多个上游合成一条 `agentspace`（URL 里用 `+` 连）。
    // 认准两个特征：名字是 agentspace，且指向我们的代理（带 Bearer 令牌）。
    // 只删这样的，别处自己写的同名条目不动。
    let legacy = map.get("agentspace").is_some_and(|entry| {
        entry
            .get("headers")
            .and_then(|headers| headers.get("Authorization"))
            .and_then(|value| value.as_str())
            .map(|value| value.starts_with("Bearer "))
            .unwrap_or(false)
    });
    if legacy {
        map.remove("agentspace");
    }

    // 清理：上次写进来的、这次不再绑的
    //
    // 名单来自落地记录（`mcp_entries`）—— 那就是「上次确实是我们写的」。
    // 不在 mcp.json 里加自定义标记字段：运行时的 MCP 适配器不认得未知字段，
    // 会报 "Ignored settings" 警告。
    for name in remove {
        map.remove(name);
    }

    // 写入：每个上游一条
    for (name, entry) in entries {
        map.insert(name.clone(), entry.clone());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_string_pretty(&doc).unwrap_or_default();
    fs::write(path, format!("{raw}\n"))
}

/// 把智能体的能力落到启动目录。
///
/// 落在哪儿由 `runtime` 决定 —— 这个函数只管流程。
/// 返回落地记录（写哪些文件、写了哪些 MCP 条目）。
pub fn land(
    runtime: &dyn Runtime,
    agent: &CreatedAgent,
    cwd: &Path,
    paths: &Paths,
) -> LandedState {
    land_with(runtime, agent, cwd, paths, LandPolicy::AskOnVersionChange)
}

/// 按指定策略落地。
///
/// 策略只管一件事：**项目里已经有东西了，要不要先问一句**。
/// 问的时机、文案由 [`land_with`] 决定，具体问什么由调用方在调用前处理
/// （比如「落地的是另一个智能体」这种，得调用方自己判断）。
pub fn land_with(
    runtime: &dyn Runtime,
    agent: &CreatedAgent,
    cwd: &Path,
    paths: &Paths,
    policy: LandPolicy,
) -> LandedState {
    let state_path = runtime.state_file(cwd);
    let previous = read_state(&state_path);
    let landed_version = previous.as_ref().map(|item| item.version);

    // 要不要覆盖
    let overwrite = match policy {
        // 直接覆盖，不问
        LandPolicy::Always => true,
        // 版本变了才问（run 的行为）
        LandPolicy::AskOnVersionChange => match decide_overwrite(landed_version, agent.version) {
            Overwrite::Yes => true,
            Overwrite::Ask => {
                println!(
                    "项目里的配置是 v{}，智能体「{}」现在是 v{}。",
                    landed_version.unwrap_or(0),
                    agent.name.trim(),
                    agent.version
                );
                ask_yes_no("是否用新版本覆盖项目里的配置？")
            }
        },
    };

    if !overwrite {
        // 版本一致 —— 但落地物可能被人手动删了（.pi/extensions/、.pi/skills/…）。
        // 这种得补上，不然用户看到的“配置已就绪”，实际扩展没了。
        let intact = previous
            .as_ref()
            .map(|item| item.files.iter().all(|file| cwd.join(file).exists()))
            .unwrap_or(false);
        if intact {
            println!("保持项目里现有的配置，继续启动。");
            return previous.unwrap_or_default();
        }
        println!("项目里缺了些配置，补齐一下。");
    }

    let mut skill_names: Vec<String> = Vec::new();
    let mut files: Vec<String> = Vec::new();

    // ── skill ──────────────────────────────────────────────
    //
    // 先删上次落地、这次不再绑的，再把当前绑的拷进去。
    //
    // 不删的话：解绑了 skill，项目里那份还在，pi 照样会加载它 ——
    // 看着像解绑了，其实没解绑。
    //
    // 删的是「上次确实是我们写的」（落地记录里的）——
    // 用户自己放在 skills 目录里的不在这名单上，不动。
    let skills_dir = runtime.skills_dir(cwd);

    // 绑着但停用的 skill —— 当作没绑。
    //
    // 用户在 skills 页把它关了，就是不想让 agent 用它。
    // 装了它，agent 会看到一份本该不存在的能力。
    let bound_skills: Vec<PathBuf> = agentspace_core::agent::skill_dirs(paths, agent)
        .into_iter()
        .filter(|dir| agentspace_core::skills::skill_enabled(dir))
        .collect();

    let skill_prefix = format!("{}/", relative_to(cwd, &skills_dir));
    let stale_skills: Vec<String> = previous
        .as_ref()
        .map(|item| item.files.clone())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| {
            let rest = file.strip_prefix(&skill_prefix)?.to_string();
            // 只认一级 —— skills/<名字>
            if rest.is_empty() || rest.contains('/') {
                return None;
            }
            Some(rest)
        })
        .filter(|name| {
            // 这次还绑着（且没停用）的，留着
            !bound_skills.iter().any(|dir| {
                dir.file_name().map(|n| n.to_string_lossy().to_string()).as_deref() == Some(name)
            })
        })
        .filter(|name| {
            // 只删目录 —— 落地记录里也有文件（运行时的 agentspace.ts），
            // 那些不是「解绑的 skill」
            skills_dir.join(name).is_dir()
        })
        .collect();
    for name in &stale_skills {
        let _ = fs::remove_dir_all(skills_dir.join(name));
    }

    for dir in &bound_skills {
        let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if !dir.join("SKILL.md").is_file() {
            eprintln!("跳过：找不到 skill 的 SKILL.md（{}）", dir.display());
            continue;
        }
        match land_skill(&skills_dir, dir) {
            Ok(target) => {
                skill_names.push(name);
                files.push(relative_to(cwd, &target));
            }
            Err(error) => eprintln!("复制 skill 失败（{}）：{error}", dir.display()),
        }
    }

    // ── 指令 ──────────────────────────────────────────────
    //
    // 知识库作用域先算出来：既进指令（给 agent 看索引），
    // 也进作用域文件（给扩展做权限裁剪）。
    let wiki_pages = wiki_scope_entries(paths, &agent.wiki_pages);
    let block = build_block(agent, &skill_names, &wiki_pages);
    let instructions = runtime.instructions_file(cwd);
    match write_managed_block(&instructions, &block) {
        Ok(()) => files.push(relative_to(cwd, &instructions)),
        Err(error) => eprintln!("写指令文件失败（{}）：{error}", instructions.display()),
    }

    // ── wiki 作用域 ──────────────────────────────────────
    //
    // 扩展靠它知道「这个智能体能看到哪些页面」——
    // 作用域跟着工作目录走，天然按项目隔离。
    if let Some(scope_path) = runtime.wiki_scope_file(cwd) {
        if wiki_pages.is_empty() {
            // 没绑 wiki —— 把旧的作用域文件删掉，
            // 否则上次绑过、这次解绑了，页面还能读到。
            let _ = fs::remove_file(&scope_path);
        } else {
            let wiki_root = agentspace_core::wiki::wiki_root(paths);
            match write_wiki_scope(&scope_path, &wiki_root, &wiki_pages) {
                Ok(()) => files.push(relative_to(cwd, &scope_path)),
                Err(error) => eprintln!("写 wiki 作用域失败（{}）：{error}", scope_path.display()),
            }
        }
    }

    // ── 扩展 ──────────────────────────────────────────────
    //
    // 内置扩展用**用户改过的母本**（工具箱 extensions/builtin/）——
    // 没改过就用出厂那份。用户改了什么，这里落地什么。
    //
    // 母本缺了就先用出厂内容补一份（补的是出厂版，不会覆盖用户的修改）。
    if let Err(error) = agentspace_core::extensions::ensure_builtin_sources(paths) {
        eprintln!("准备内置扩展母本失败：{error}");
    }
    if let Some(asset) = runtime.extension() {
        let path = extension_path(runtime, cwd, asset.relative_path);
        let source = agentspace_core::extensions::builtin_master(paths, "agentspace")
            .unwrap_or_else(|| asset.source.to_string());
        match write_extension(&path, &source) {
            Ok(()) => files.push(relative_to(cwd, &path)),
            Err(error) => eprintln!("写扩展失败（{}）：{error}", path.display()),
        }
    }

    // ── 绑定的 Pi 扩展 ────────────────────────────────────
    //
    // 复制到项目的 `.pi/extensions/` —— pi 会自动发现这个目录。
    //
    // 整个扩展目录一起复制（包括它自己的 node_modules）：
    // - 扩展之间的相对 import 才不断
    // - 依赖跟着走 —— 扩展里 `import yaml from 'yaml'` 靠 node 的模块解析
    //   （从扩展文件往上找 node_modules）。不带上就会报
    //   "Cannot find module 'yaml'"。
    let ext_dirs = agentspace_core::agent::extension_dirs(paths, agent);
    let target_root = cwd.join(".pi").join("extensions");
    // 上次落地、这次不再绑的 → 删掉（同 skill：只删我们写的）
    //
    // 名单从落地记录里的 files 推 —— 跟 skill 同一个路子。
    let ext_prefix = format!("{}/", relative_to(cwd, &target_root));
    let bound_exts: Vec<String> = ext_dirs
        .iter()
        .filter_map(|dir| dir.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();
    let stale_extensions: Vec<String> = previous
        .as_ref()
        .map(|item| item.files.clone())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| {
            let rest = file.strip_prefix(&ext_prefix)?.to_string();
            // 只认一级 —— extensions/<名字>
            if rest.is_empty() || rest.contains('/') {
                return None;
            }
            Some(rest)
        })
        .filter(|name| !bound_exts.contains(name))
        .filter(|name| {
            // 只删目录 —— 运行时的 agentspace.ts 是个文件，不该动
            target_root.join(name).is_dir()
        })
        .collect();
    for name in &stale_extensions {
        let _ = std::fs::remove_dir_all(target_root.join(name));
    }
    if !ext_dirs.is_empty() {
        for dir in &ext_dirs {
            let Some(name) = dir.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            let target = target_root.join(&name);
            // 先清掉旧的
            let _ = std::fs::remove_dir_all(&target);
            match agentspace_core::extensions::copy_dir(dir, &target) {
                Ok(()) => files.push(relative_to(cwd, &target)),
                Err(error) => eprintln!("复制扩展失败（{name}）：{error}"),
            }
        }
    }

    // ── MCP ───────────────────────────────────────────────
    let mut mcp_entries: Vec<String> = Vec::new();
    let server_ids = agentspace_core::agent::mcp_server_ids(agent);
    if !server_ids.is_empty() {
        if let Some(config) = runtime.mcp_config_file(cwd) {
            match mcp::ensure_running() {
                Ok(endpoint) => {
                    // 停用的上游先挑出来 —— 相当于是删除：不管它，
                    // 也不写进项目的 mcp.json。
                    //
                    // 启用状态直接从 server 定义读（定义里就有 enabled），
                    // 不靠探测猜 —— 探测是「连一下看通不通」，
                    // 跟启用状态是两回事，而且停用的不该被探测。
                    let disabled = mcp::disabled_server_ids(&endpoint, &server_ids);
                    for id in &disabled {
                        eprintln!("提示：MCP {id} 已停用 —— 不带进项目。");
                    }
                    // 只探测启用着的
                    let active_ids: Vec<String> = server_ids
                        .iter()
                        .filter(|id| !disabled.contains(id))
                        .cloned()
                        .collect();
                    // 上游是惰性连接的：不主动连，agent 拿到的工具清单是空的
                    let probe = mcp::probe_servers(&endpoint, &active_ids);
                    if probe.connected > 0 {
                        println!("MCP 已连接 {} 个上游。", probe.connected);
                    }
                    for failure in probe.failures {
                        eprintln!("提示：MCP {failure} —— 这个上游这次可能用不了。");
                    }
                    // 每个上游一条配置，不合成一条 ——
                    // 这样在运行时的 MCP 列表里能一眼看到绑了哪几个。
                    let entries: Vec<(String, serde_json::Value)> = active_ids
                        .iter()
                        .map(|id| {
                            (
                                runtime.mcp_entry_name(id),
                                runtime.mcp_entry(id, &endpoint.base(), &endpoint.token),
                            )
                        })
                        .collect();
                    // 上次写的、这次不绑的 → 删掉（只删带我们标记的）
                    let stale = previous
                        .as_ref()
                        .map(|item| item.mcp_entries.clone())
                        .unwrap_or_default();
                    let remove: Vec<String> = stale
                        .into_iter()
                        .filter(|name| {
                            !active_ids
                                .iter()
                                .any(|id| runtime.mcp_entry_name(id) == *name)
                        })
                        .collect();
                    match merge_mcp_config(&config, &entries, &remove) {
                        Ok(()) => {
                            files.push(relative_to(cwd, &config));
                            mcp_entries = entries.iter().map(|(name, _)| name.clone()).collect();
                        }
                        Err(error) => {
                            eprintln!("写 MCP 配置失败（{}）：{error}", config.display())
                        }
                    }
                    // 曝光提醒：绑了但没暴露 → agent 那边一个工具都看不到
                    let exposed = mcp::exposed_server_ids();
                    let missing: Vec<&String> = active_ids
                        .iter()
                        .filter(|id| !exposed.contains(id))
                        .collect();
                    if !missing.is_empty() && !exposed.is_empty() {
                        eprintln!(
                            "提示：绑定的 MCP {} 没在 MCP 页的「配置暴露」里勾上，agent 看不到它们的工具。",
                            missing
                                .iter()
                                .map(|id| id.as_str())
                                .collect::<Vec<_>>()
                                .join("、")
                        );
                    }
                }
                Err(error) => {
                    eprintln!("MCP 代理没起来（{error}）—— 这次不带 MCP 能力启动。");
                }
            }
        }
    }

    // 清理旧布局（由运行时自己决定要不要清、清理什么）
    runtime.migrate_legacy(cwd);

    let state = LandedState {
        agent_id: agent.id.clone(),
        agent_name: agent.name.trim().to_string(),
        version: agent.version,
        runtime: runtime.id().to_string(),
        files,
        mcp_entries,
    };
    if let Err(error) = write_state(&state_path, &state) {
        eprintln!("写落地记录失败：{error}");
    }

    println!(
        "已按智能体「{}」v{} 准备：{}",
        agent.name.trim(),
        agent.version,
        if state.files.is_empty() {
            "（没有可落地的内容）".to_string()
        } else {
            state.files.join("、")
        }
    );
    state
}

/// 扩展文件在项目里的完整路径。
fn extension_path(runtime: &dyn Runtime, cwd: &Path, relative: &str) -> PathBuf {
    runtime.config_dir(cwd).join(relative)
}

/// 路径相对启动目录（用于展示）。
fn relative_to(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd)
        .map(|rest| rest.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string_lossy().to_string())
}

/// 问一句是/否。
///
/// 不是交互终端（管道、CI）时直接当「否」—— 不擅自改用户目录。
pub fn ask_yes_no(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err() {
        return false;
    }
    let answer = answer.trim().to_lowercase();
    answer == "y" || answer == "yes"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::PiRuntime;

    /// 落地策略：版本变了才问（run）vs 直接覆盖（install/update）
    #[test]
    fn land_policy_covers_version_question() {
        // 没落过地 → 两种策略都直接覆盖
        assert_eq!(decide_overwrite(None, 3), Overwrite::Yes);
        // 版本一样 → 直接覆盖
        assert_eq!(decide_overwrite(Some(3), 3), Overwrite::Yes);
        // 版本变了 → run 要问
        assert_eq!(decide_overwrite(Some(2), 3), Overwrite::Ask);
    }

    /// Always 策略不问版本 —— 用户明说了要更新。
    #[test]
    fn always_policy_skips_version_question() {
        assert_ne!(LandPolicy::Always, LandPolicy::AskOnVersionChange);
    }

    // ── 知识库注入 ──────────────────────────────────────

    /// 造一个带 wiki 绑定的智能体。
    fn wiki_agent() -> CreatedAgent {
        CreatedAgent {
            id: "a1".into(),
            name: "知识助手".into(),
            instruction: "只根据知识库回答".into(),
            wiki_pages: vec!["wiki/运维".into()],
            ..Default::default()
        }
    }

    #[test]
    fn block_lists_wiki_pages_but_not_their_bodies() {
        let pages = vec![WikiScopeEntry {
            slug: "部署手册".into(),
            title: "部署手册".into(),
            tags: vec!["发布".into(), "运维".into()],
            parent: None,
            links: vec![],
        }];
        let block = build_block(&wiki_agent(), &[], &pages);

        assert!(block.contains("## Knowledge Base"), "要有知识库这一节");
        assert!(block.contains("部署手册"), "要列出页面标题");
        assert!(block.contains("slug: 部署手册"), "要给出 slug");
        assert!(block.contains("发布, 运维"), "要带标签");
        assert!(block.contains("wiki_search"), "要告诉 agent 怎么用");
        // 正文不注入 —— 只注入元信息
        assert!(!block.contains("第一步"), "正文不能进指令");
    }

    #[test]
    fn block_omits_knowledge_base_when_nothing_bound() {
        let block = build_block(&wiki_agent(), &[], &[]);
        assert!(!block.contains("## Knowledge Base"), "没绑 wiki 就不该有这节");
    }

    #[test]
    fn wiki_scope_file_writes_readable_json() {
        let dir = std::env::temp_dir().join("agentspace-cli-wiki-scope");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wiki-scope.json");

        let pages = vec![WikiScopeEntry {
            slug: "部署手册".into(),
            title: "部署手册".into(),
            tags: vec!["运维".into()],
            parent: None,
            links: vec!["回滚流程".into()],
        }];
        write_wiki_scope(&path, Path::new("/tmp/wiki"), &pages).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(doc["wikiRoot"], "/tmp/wiki");
        assert_eq!(doc["pages"][0]["slug"], "部署手册");
        assert_eq!(doc["pages"][0]["tags"][0], "运维");
        assert_eq!(doc["pages"][0]["links"][0], "回滚流程");
    }

    #[test]
    fn wiki_scope_entries_expand_descendants() {
        let home = std::env::temp_dir().join("agentspace-cli-wiki-entries");
        let _ = fs::remove_dir_all(&home);
        let paths = Paths::new(home.clone());
        let root = agentspace_core::wiki::create_page(&paths, "运维", None).unwrap();
        let child = agentspace_core::wiki::create_page(&paths, "部署", Some(root.slug.clone())).unwrap();
        let other = agentspace_core::wiki::create_page(&paths, "财务", None).unwrap();

        let entries = wiki_scope_entries(&paths, &[format!("wiki/{}", root.slug)]);
        let slugs: Vec<String> = entries.iter().map(|entry| entry.slug.clone()).collect();
        assert!(slugs.contains(&root.slug));
        assert!(slugs.contains(&child.slug), "子页面自动进作用域");
        assert!(!slugs.contains(&other.slug), "范围外的进不来");
        let _ = fs::remove_dir_all(&home);
    }

    // ── 端到端：绑定 → 落地 ──────────────────────────────

    /// 临时 home + 项目目录。
    fn temp_dirs(tag: &str) -> (Paths, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "agentspace-e2e-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(base.join(".agent-compose")).unwrap();
        fs::create_dir_all(base.join("project")).unwrap();
        (Paths::new(base.clone()), base.join("project"))
    }

    /// 整套链路：wiki 页面 → 图谱边 → 智能体绑定 → 落地 → 作用域文件。
    #[test]
    fn wiki_binding_flows_from_pages_to_landed_scope() {
        let (paths, cwd) = temp_dirs("wiki");

        // 造 wiki 页面
        let ops = agentspace_core::wiki::create_page(&paths, "运维", None).unwrap();
        let deploy =
            agentspace_core::wiki::create_page(&paths, "部署", Some(ops.slug.clone())).unwrap();
        let rollback =
            agentspace_core::wiki::create_page(&paths, "回滚", Some(deploy.slug.clone())).unwrap();
        let finance = agentspace_core::wiki::create_page(&paths, "财务", None).unwrap();

        // 部署页引用回滚 —— 建立图的边
        agentspace_core::wiki::save_page(
            &paths,
            &deploy.slug,
            "部署",
            "部署步骤见 [[回滚流程]]",
            &["发布".into()],
            Some(ops.slug.clone()),
        )
        .unwrap();

        // 智能体绑定**入口页面** —— 整棵子树自动可见
        let agent = CreatedAgent {
            id: "kb".into(),
            name: "知识助手".into(),
            instruction: "只根据知识库回答".into(),
            wiki_pages: vec![format!("wiki/{}", ops.slug)],
            version: 1,
            ..Default::default()
        };

        let runtime = PiRuntime::new();
        let state = land_with(&runtime, &agent, &cwd, &paths, LandPolicy::Always);

        // 指令里有知识库索引
        let instructions = fs::read_to_string(cwd.join(".pi").join("AGENTS.md")).unwrap();
        assert!(
            instructions.contains("## Knowledge Base"),
            "指令里要有知识库那一节：\n{instructions}"
        );
        assert!(
            instructions.contains("slug: 部署"),
            "索引里要列出子页面：\n{instructions}"
        );
        assert!(
            !instructions.contains("财务"),
            "范围外的页面不该出现在索引里：\n{instructions}"
        );

        // 作用域文件写出来了
        let scope_path = cwd.join(".pi").join("wiki-scope.json");
        assert!(scope_path.is_file(), "作用域文件要落地");
        let scope: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&scope_path).unwrap()).unwrap();
        let slugs: Vec<String> = scope["pages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|page| page["slug"].as_str().unwrap_or("").to_string())
            .collect();
        assert!(slugs.contains(&ops.slug), "入口页面在作用域里");
        assert!(slugs.contains(&deploy.slug), "子页面自动在作用域里");
        assert!(slugs.contains(&rollback.slug), "孙页面也自动在作用域里");
        assert!(!slugs.contains(&finance.slug), "范围外的进不来");
        assert!(
            scope["wikiRoot"].as_str().is_some(),
            "作用域文件要带上 wiki 根目录"
        );

        // 落地记录里包含作用域文件
        assert!(
            state.files.iter().any(|file| file.contains("wiki-scope.json")),
            "落地记录要记作用域文件：{:?}",
            state.files
        );

        let _ = fs::remove_dir_all(paths.home());
    }

    /// 解绑 wiki → 作用域文件要删掉，
    /// 否则上次绑过、这次解绑了，页面还能读到。
    #[test]
    fn unbinding_wiki_removes_the_scope_file() {
        let (paths, cwd) = temp_dirs("unbind");
        let ops = agentspace_core::wiki::create_page(&paths, "运维", None).unwrap();

        let mut agent = CreatedAgent {
            id: "kb".into(),
            name: "知识助手".into(),
            wiki_pages: vec![format!("wiki/{}", ops.slug)],
            version: 1,
            ..Default::default()
        };
        let runtime = PiRuntime::new();
        land_with(&runtime, &agent, &cwd, &paths, LandPolicy::Always);
        assert!(cwd.join(".pi").join("wiki-scope.json").is_file());

        agent.wiki_pages = Vec::new();
        agent.version = 2;
        land_with(&runtime, &agent, &cwd, &paths, LandPolicy::Always);
        assert!(
            !cwd.join(".pi").join("wiki-scope.json").is_file(),
            "解绑后作用域文件要删掉"
        );

        let _ = fs::remove_dir_all(paths.home());
    }

    #[test]
    fn managed_block_new_file_writes_only_block() {
        let dir = std::env::temp_dir().join("agentspace-cli-block-new");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");

        write_managed_block(&path, "hello").unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("hello"));
        assert!(text.starts_with(BLOCK_BEGIN));
        assert!(text.trim_end().ends_with(BLOCK_END));
    }

    #[test]
    fn managed_block_keeps_user_content_and_replaces_in_place() {
        let dir = std::env::temp_dir().join("agentspace-cli-block-existing");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");
        fs::write(&path, "# 我的项目说明\n\n不要动我。\n").unwrap();

        write_managed_block(&path, "第一版").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("不要动我。"));
        assert!(text.contains("第一版"));

        // 再写一次：用户内容还在，块被替换，不增长
        write_managed_block(&path, "第二版").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("不要动我。"));
        assert!(text.contains("第二版"));
        assert!(!text.contains("第一版"));
        assert_eq!(text.matches(BLOCK_BEGIN).count(), 1);
    }

    #[test]
    fn remove_managed_block_keeps_user_content() {
        let dir = std::env::temp_dir().join("agentspace-cli-remove-block");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");

        fs::write(&path, "# 我的项目说明\n\n不要动我。\n").unwrap();
        write_managed_block(&path, "第一版").unwrap();

        assert!(remove_managed_block(&path).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("不要动我。"));
        assert!(!text.contains("第一版"));
        assert!(!text.contains(BLOCK_BEGIN));
    }

    #[test]
    fn remove_managed_block_is_noop_without_block() {
        let dir = std::env::temp_dir().join("agentspace-cli-remove-block-noop");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("AGENTS.md");
        fs::write(&path, "# 只有我自己的内容\n").unwrap();

        assert!(!remove_managed_block(&path).unwrap());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# 只有我自己的内容\n"
        );

        // 文件不存在也不报错
        let missing = dir.join("AGENTS-missing.md");
        assert!(!remove_managed_block(&missing).unwrap());
    }

    #[test]
    fn write_extension_creates_file_with_source() {
        let dir = std::env::temp_dir().join("agentspace-cli-extension");
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("extensions").join("agentspace.ts");

        write_extension(&path, "export default function () {}").unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, "export default function () {}");
    }

    #[test]
    fn extension_path_sits_next_to_instructions() {
        let runtime = PiRuntime::new();
        let cwd = Path::new("/tmp/project");
        let path = extension_path(&runtime, cwd, "extensions/agentspace.ts");
        assert_eq!(path, Path::new("/tmp/project/.pi/extensions/agentspace.ts"));
    }

    #[test]
    fn mcp_config_writes_one_entry_per_server() {
        let dir = std::env::temp_dir().join("agentspace-cli-mcp");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mcp.json");
        fs::write(
            &path,
            r#"{"mcpServers":{"别人的":{"type":"http","url":"http://x"}}}"#,
        )
        .unwrap();

        let runtime = PiRuntime::new();
        let entries = vec![(
            "filesystem".to_string(),
            runtime.mcp_entry("filesystem", "http://127.0.0.1:7801", "AgentSpace"),
        )];

        merge_mcp_config(&path, &entries, &[]).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let servers = doc["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 2);
        assert!(servers.contains_key("filesystem"));
        assert!(servers.contains_key("别人的"));
        // 不写运行时不认得的字段 —— 否则会报 "Ignored settings" 警告
        let known = ["type", "url", "headers", "command", "args", "env", "cwd", "oauth", "exposure", "enabled", "timeout", "description"];
        for (name, entry) in servers {
            for key in entry.as_object().unwrap().keys() {
                assert!(known.contains(&key.as_str()), "{name} 里有运行时不认得的字段：{key}");
            }
        }
    }

    #[test]
    fn mcp_config_removes_only_our_stale_entries() {
        let dir = std::env::temp_dir().join("agentspace-cli-mcp-stale");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mcp.json");

        merge_mcp_config(
            &path,
            &[("a".to_string(), serde_json::json!({"type": "http"}))],
            &[],
        )
        .unwrap();
        merge_mcp_config(
            &path,
            &[("b".to_string(), serde_json::json!({"type": "http"}))],
            &["a".to_string()],
        )
        .unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let servers = doc["mcpServers"].as_object().unwrap();
        assert!(!servers.contains_key("a"));
        assert!(servers.contains_key("b"));
    }

    #[test]
    fn mcp_config_replaces_legacy_aggregated_entry() {
        let dir = std::env::temp_dir().join("agentspace-cli-mcp-legacy");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mcp.json");
        fs::write(
            &path,
            r#"{"mcpServers":{"agentspace":{"type":"http","url":"http://x/mcp/s/a+b","headers":{"Authorization":"Bearer t"}}}}"#,
        )
        .unwrap();

        merge_mcp_config(
            &path,
            &[("a".to_string(), serde_json::json!({"type": "http"}))],
            &[],
        )
        .unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let servers = doc["mcpServers"].as_object().unwrap();
        assert!(!servers.contains_key("agentspace"));
        assert!(servers.contains_key("a"));
    }

    #[test]
    fn mcp_config_keeps_foreign_agentspace_entry() {
        let dir = std::env::temp_dir().join("agentspace-cli-mcp-foreign");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mcp.json");
        // 名字一样，但没有 Bearer 头 —— 是别人自己写的，不能删
        fs::write(
            &path,
            r#"{"mcpServers":{"agentspace":{"type":"http","url":"http://x"}}}"#,
        )
        .unwrap();

        merge_mcp_config(
            &path,
            &[("a".to_string(), serde_json::json!({"type": "http"}))],
            &[],
        )
        .unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(doc["mcpServers"].as_object().unwrap().contains_key("agentspace"));
    }

    #[test]
    fn land_skill_copies_into_given_dir() {
        let dir = std::env::temp_dir().join("agentspace-cli-skill");
        let _ = fs::remove_dir_all(&dir);
        let src = dir.join("src").join("kb");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), "# kb").unwrap();
        let target_root = dir.join("out").join("skills");

        let target = land_skill(&target_root, &src).unwrap();

        assert_eq!(target, target_root.join("kb"));
        assert!(target.join("SKILL.md").is_file());
    }

    #[test]
    fn land_skill_replaces_target_so_stale_files_dont_linger() {
        let dir = std::env::temp_dir().join("agentspace-cli-skill-stale");
        let _ = fs::remove_dir_all(&dir);
        let src = dir.join("src").join("kb");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("SKILL.md"), "# kb").unwrap();
        fs::write(src.join("old.md"), "上游已删").unwrap();
        let target_root = dir.join("out").join("skills");

        // 先落一次
        land_skill(&target_root, &src).unwrap();
        assert!(target_root.join("kb").join("old.md").is_file());

        // 上游把这个文件删了，再落一次
        fs::remove_file(src.join("old.md")).unwrap();
        land_skill(&target_root, &src).unwrap();

        assert!(
            !target_root.join("kb").join("old.md").exists(),
            "上游删掉的文件不该留在项目里"
        );
        assert!(target_root.join("kb").join("SKILL.md").is_file());
    }

    // ── 落地时的清理 ──────────────────────────────────────

    /// 造一个可落地的智能体。
    fn agent_with_skills(skills: &[&str]) -> CreatedAgent {
        CreatedAgent {
            id: "a1".into(),
            name: "知识助手".into(),
            skills: skills.iter().map(|item| format!("skills/{item}")).collect(),
            ..Default::default()
        }
    }

    /// 造一个带 skill 的临时家目录 + 项目目录。
    fn skill_sandbox(tag: &str, names: &[&str]) -> (Paths, PathBuf) {
        let dir = std::env::temp_dir().join(format!("agentspace-cli-land-{tag}"));
        let _ = fs::remove_dir_all(&dir);
        let paths = Paths::new(dir.join("home"));
        for name in names {
            let skill = paths.skills_root().join(name);
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), format!("# {name}")).unwrap();
        }
        let project = dir.join("project");
        fs::create_dir_all(&project).unwrap();
        (paths, project)
    }

    /// 把某个 skill 停用（写 .agent-compose.json 的 enabled=false）。
    fn disable_skill(paths: &Paths, name: &str) {
        let dir = paths.skills_root().join(name);
        fs::write(
            dir.join(agentspace_core::skills::SOURCE_FILE),
            r#"{"enabled":false}"#,
        )
        .unwrap();
    }

    #[test]
    fn land_skips_disabled_skill() {
        let (paths, project) = skill_sandbox("disabled", &["alpha", "beta"]);
        // beta 停用 —— 用户在 skills 页关了它
        disable_skill(&paths, "beta");
        let runtime = PiRuntime::new();

        // 两个都绑着，但 beta 停了
        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            project.join(".pi").join("skills").join("alpha").is_dir(),
            "启用的 skill 该落地"
        );
        assert!(
            !project.join(".pi").join("skills").join("beta").exists(),
            "停用的 skill 不该装进项目 —— 装了 agent 就会用上它"
        );
    }

    #[test]
    fn land_drops_skill_disabled_after_it_was_landed() {
        let (paths, project) = skill_sandbox("disabled-after", &["alpha", "beta"]);
        let runtime = PiRuntime::new();

        // 先落两个
        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );
        assert!(project.join(".pi").join("skills").join("beta").is_dir());

        // 停用 beta（还绑着），再落一次
        disable_skill(&paths, "beta");
        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            !project.join(".pi").join("skills").join("beta").exists(),
            "停用后应该把项目里那份也清掉"
        );
        assert!(project.join(".pi").join("skills").join("alpha").is_dir());
    }

    #[test]
    fn land_drops_skill_unbound_since_last_land() {
        let (paths, project) = skill_sandbox("unbind", &["alpha", "beta"]);
        let runtime = PiRuntime::new();

        // 先落两个
        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );
        assert!(project.join(".pi").join("skills").join("beta").is_dir());

        // 解绑 beta，再落一次
        land_with(
            &runtime,
            &agent_with_skills(&["alpha"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            !project.join(".pi").join("skills").join("beta").exists(),
            "解绑的 skill 该从项目里清掉 —— 不清的话 pi 照样会加载它"
        );
        assert!(project.join(".pi").join("skills").join("alpha").is_dir());
    }

    #[test]
    fn land_keeps_skill_user_put_themselves() {
        let (paths, project) = skill_sandbox("foreign", &["alpha", "beta"]);
        let runtime = PiRuntime::new();

        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        // 用户自己在项目里放了一个 skill —— 不是我们落的，不该动
        let own = project.join(".pi").join("skills").join("my-own");
        fs::create_dir_all(&own).unwrap();
        fs::write(own.join("SKILL.md"), "# 我自己写的").unwrap();

        // 解绑 beta，再落一次
        land_with(
            &runtime,
            &agent_with_skills(&["alpha"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            own.join("SKILL.md").is_file(),
            "用户自己放的 skill 不该被删"
        );
        assert!(!project.join(".pi").join("skills").join("beta").exists());
    }

    #[test]
    fn land_records_what_it_landed() {
        let (paths, project) = skill_sandbox("record", &["alpha"]);
        let runtime = PiRuntime::new();

        let state = land_with(
            &runtime,
            &agent_with_skills(&["alpha"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            state.files.iter().any(|file| file == ".pi/skills/alpha"),
            "落地记录里要有 skill 目录 —— 下次靠它认出自家的目录"
        );
    }

    #[test]
    fn land_cleans_up_after_old_state_without_new_fields() {
        // 老版本的落地记录 —— 只有 files，没有新字段。
        // 解绑的 skill 该从项目里清掉（不能因为字段缺失就永远留着）。
        let (paths, project) = skill_sandbox("old-state", &["alpha", "beta"]);
        let runtime = PiRuntime::new();

        land_with(
            &runtime,
            &agent_with_skills(&["alpha", "beta"]),
            &project,
            &paths,
            LandPolicy::Always,
        );
        assert!(project.join(".pi").join("skills").join("beta").is_dir());

        // 解绑 beta，再落一次
        land_with(
            &runtime,
            &agent_with_skills(&["alpha"]),
            &project,
            &paths,
            LandPolicy::Always,
        );

        assert!(
            !project.join(".pi").join("skills").join("beta").exists(),
            "解绑的 skill 该从项目里清掉"
        );
    }

    #[test]
    fn pi_runtime_has_extension_to_land() {
        let runtime = PiRuntime::new();
        let asset = runtime.extension().expect("Pi 有扩展机制");
        assert_eq!(asset.relative_path, "extensions/agentspace.ts");
    }
}
