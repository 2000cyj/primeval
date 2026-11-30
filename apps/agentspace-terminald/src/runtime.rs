//! 运行信息落盘 —— 端口 / 令牌 / pid 写进 `~/.agent-compose/terminals/daemon.json`。
//!
//! 客户端（桌面端、未来的 CLI）靠这个文件找到 daemon：读端口 + 令牌 → 连 WebSocket。
//!
//! # 权限
//!
//! 文件权限设成 `0600`（只有本人能读）—— **Windows 上没有 POSIX 权限位**，
//! 靠的是 `~/.agent-compose` 目录本身的 ACL（只有当前用户能进）。
//! Unix 上是真的 `chmod 600`。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// 运行信息文件名。
pub const RUNTIME_FILE: &str = "daemon.json";

/// 终端相关的数据目录名（`~/.agent-compose/terminals`）。
pub const TERMINALS_DIR: &str = "terminals";

/// daemon 的运行信息 —— 客户端靠它找到端口和令牌。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonInfo {
    /// daemon 进程 id。
    pub pid: u32,
    /// 监听端口（只绑回环）。
    pub port: u16,
    /// 连接令牌 —— 不带它连不上。
    pub token: String,
    /// daemon 版本。
    pub version: String,
    /// 启动时间（Unix 毫秒）。
    pub started_at: u64,
}

/// 用户主目录。
///
/// Windows 走 `USERPROFILE`，其它走 `HOME` —— 跟 `agentspace-core` 的
/// `Paths::from_env` 一个规矩：桌面端和命令行读到的是同一份数据。
pub fn home_dir() -> PathBuf {
    for key in ["USERPROFILE", "HOME"] {
        if let Some(value) = std::env::var_os(key) {
            if !value.is_empty() {
                return PathBuf::from(value);
            }
        }
    }
    PathBuf::from(".")
}

/// 终端数据目录（`~/.agent-compose/terminals`）。
pub fn terminals_dir(home: &Path) -> PathBuf {
    home.join(".agent-compose").join(TERMINALS_DIR)
}

/// 运行信息文件路径（`~/.agent-compose/terminals/daemon.json`）。
pub fn runtime_path(home: &Path) -> PathBuf {
    terminals_dir(home).join(RUNTIME_FILE)
}

/// 当前时间（Unix 毫秒）。
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// 写运行信息。返回写到的路径。
pub fn write_runtime(home: &Path, info: &DaemonInfo) -> Result<PathBuf, String> {
    let path = runtime_path(home);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建目录失败（{}）：{error}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(info)
        .map_err(|error| format!("序列化运行信息失败：{error}"))?;
    std::fs::write(&path, text).map_err(|error| format!("写运行信息失败：{error}"))?;
    restrict_permissions(&path);
    Ok(path)
}

/// 读运行信息。文件不在 / 坏了都返回 `None`。
pub fn read_runtime(home: &Path) -> Option<DaemonInfo> {
    let text = std::fs::read_to_string(runtime_path(home)).ok()?;
    serde_json::from_str(&text).ok()
}

/// 删运行信息 —— **只删自己的**。
///
/// 文件里的 pid 不是 `pid` 的，说明那是另一个 daemon 的（我们已经被人替换掉了），
/// 这时候不能删 —— 否则会把活着的 daemon 的运行信息抹了。
///
/// 返回 true 表示确实删掉了。
pub fn remove_runtime(home: &Path, pid: u32) -> bool {
    let path = runtime_path(home);
    if !path.exists() {
        return false;
    }
    // 读不出来（文件坏了）→ 当成残留，删掉。
    // 读得出来但 pid 不是自己的 → 别人的，不动。
    if let Ok(text) = std::fs::read_to_string(&path) {
        match serde_json::from_str::<DaemonInfo>(&text) {
            Ok(info) if info.pid != pid => return false,
            _ => {}
        }
    }
    std::fs::remove_file(&path).is_ok()
}

/// 把文件权限收到只有本人能读。
///
/// Unix 上是 `chmod 600`。**Windows 上做不到** —— NTFS 没有 POSIX 权限位，
/// 靠 `~/.agent-compose` 目录的 ACL（只有当前用户能进）来近似。
#[cfg(unix)]
fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path) {
    // Windows：没有 POSIX 权限位，靠目录 ACL。
}

#[cfg(test)]
mod tests {
    use super::*;

    fn 临时目录(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "agentspace-terminald-runtime-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn 样例信息(pid: u32) -> DaemonInfo {
        DaemonInfo {
            pid,
            port: 54321,
            token: "token".to_string(),
            version: "1.0.9".to_string(),
            started_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn 运行信息写在_terminals_目录下() {
        let home = 临时目录("布局");
        let path = write_runtime(&home, &样例信息(42)).unwrap();
        assert!(path.ends_with("terminals/daemon.json") || path.ends_with("terminals\\daemon.json"));
        let info = read_runtime(&home).unwrap();
        assert_eq!(info.pid, 42);
        assert_eq!(info.port, 54321);
        assert_eq!(info.token, "token");
    }

    #[test]
    fn 序列化用_camel_case() {
        let text = serde_json::to_string(&样例信息(1)).unwrap();
        assert!(text.contains("\"startedAt\""), "实际：{text}");
        assert!(!text.contains("started_at"));
    }

    #[test]
    fn 只删自己的运行信息() {
        let home = 临时目录("删除");
        write_runtime(&home, &样例信息(42)).unwrap();
        // 别人的 —— 不动
        assert!(!remove_runtime(&home, 7));
        assert!(read_runtime(&home).is_some());
        // 自己的 —— 删
        assert!(remove_runtime(&home, 42));
        assert!(read_runtime(&home).is_none());
    }
}
