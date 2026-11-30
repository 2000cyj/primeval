//! 内嵌终端 —— 桌面端这一侧。
//!
//! # 终端本体不在这里
//!
//! PTY 在一个**独立进程**里（`agentspace-terminald.exe`）—— 见
//! `apps/agentspace-terminald/`。桌面端只做两件事：
//!
//! 1. **保证那个进程在跑** —— 读运行信息，没在跑就起一个；
//! 2. **把运行信息交给前端** —— 前端拿端口和令牌去连 WebSocket。
//!
//! # 为什么终端要独立进程
//!
//! 终端要活得比 GUI 长 —— agent 正在跑，用户不该因为关窗口就把它杀了。
//! 独立进程 + 落盘的运行信息 = GUI 关了重开，还是那几个终端。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

use crate::paths;

/// 运行信息的文件名（放在 `~/.agent-compose/terminals/` 下）。
const RUNTIME_FILE: &str = "daemon.json";

/// daemon 的运行信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalDaemonInfo {
    /// daemon 进程 id。
    pub pid: u32,
    /// WebSocket 端口（daemon 自己让 OS 分配的）。
    pub port: u16,
    /// 连接令牌。
    pub token: String,
    /// daemon 的版本。
    pub version: String,
    /// 启动时刻（epoch 毫秒）。
    pub started_at: u64,
}

/// 运行信息放在哪。
fn runtime_path(app: &AppHandle) -> PathBuf {
    paths::of(app)
        .root()
        .join("terminals")
        .join(RUNTIME_FILE)
}

/// 读运行信息。
fn read_runtime(app: &AppHandle) -> Option<TerminalDaemonInfo> {
    let text = std::fs::read_to_string(runtime_path(app)).ok()?;
    serde_json::from_str(&text).ok()
}

/// daemon 是不是还活着。
///
/// 光看文件不够 —— 进程可能是被强杀的，文件还留着。
/// 要**真的连得上**才算活着。
async fn is_alive(app: &AppHandle) -> bool {
    let Some(info) = read_runtime(app) else {
        return false;
    };
    tokio::time::timeout(
        std::time::Duration::from_millis(800),
        tokio::net::TcpStream::connect(("127.0.0.1", info.port)),
    )
    .await
    .map(|result| result.is_ok())
    .unwrap_or(false)
}

/// 找 daemon 的可执行文件。
fn daemon_binary(app: &AppHandle) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "agentspace-terminald.exe"
    } else {
        "agentspace-terminald"
    };
    // 打包后的资源目录
    if let Ok(dir) = app.path().resource_dir() {
        let candidate = dir.join("bin").join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // 开发形态：仓库里的构建产物
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("agentspace-terminald")
        .join("target")
        .join("debug")
        .join(exe_name);
    if dev.is_file() {
        return Some(dev);
    }
    // 已经装到用户目录里的
    let installed = paths::of(app).root().join("bin").join(exe_name);
    if installed.is_file() {
        return Some(installed);
    }
    None
}

/// 起一个 daemon。
///
/// 起了之后**等它把运行信息写出来**再返回 —— 前端拿到信息才能连。
async fn spawn_daemon(app: &AppHandle) -> Result<TerminalDaemonInfo, String> {
    let binary = daemon_binary(app).ok_or_else(|| {
        "找不到终端守护进程（agentspace-terminald）—— 它还没构建出来".to_string()
    })?;
    // Windows 上要隐藏控制台窗口 —— 不然每开一个终端弹一个黑框。
    // 用 core 里的 command()：它在 Windows 上带 CREATE_NO_WINDOW。
    let child = agentspace_core::proc::command(&binary)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("起终端守护进程失败：{error}"))?;

    // daemon 是独立进程 —— 桌面端退了它也该活着（终端要活得比 GUI 长）。
    // 所以这里不管子进程（不能 wait，否则会挂住）。
    drop(child);

    // 等运行信息落盘
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if let Some(info) = read_runtime(app) {
            return Ok(info);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    Err("终端守护进程起来了，但没写运行信息".to_string())
}

/// 确保终端守护进程在跑，返回它的运行信息。
#[tauri::command]
pub async fn terminal_daemon_ensure(app: AppHandle) -> Result<TerminalDaemonInfo, String> {
    if is_alive(&app).await {
        if let Some(info) = read_runtime(&app) {
            return Ok(info);
        }
    }
    spawn_daemon(&app).await
}

/// 终端守护进程的状态 —— 没在跑就是 `None`。
#[tauri::command]
pub async fn terminal_daemon_status(app: AppHandle) -> Result<Option<TerminalDaemonInfo>, String> {
    if is_alive(&app).await {
        Ok(read_runtime(&app))
    } else {
        Ok(None)
    }
}
