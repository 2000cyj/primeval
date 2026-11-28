//! 内嵌浏览器 —— 接 [agent-browser](https://agent-browser.dev)（vercel-labs，Apache-2.0）。
//!
//! 浏览器本体不是我们写的：**agent-browser 才是执行者**，AgentSpace 只做三件事：
//!
//! 1. **找它** —— 定位 `agent-browser` 可执行文件；
//! 2. **跑它** —— 把 `open` / `snapshot` / `tab` / `click` … 转发给它的 CLI；
//! 3. **看它** —— 连它的 WebSocket 流，拿视口帧；再把人的点击 / 键盘回传进去。
//!
//! ## 为什么帧要走 Rust 侧
//!
//! agent-browser 的流服务器校验 WebSocket 握手的 `Origin`：
//! 必须跟 `Host` 同源，且 host 只能是 `localhost` / `127.0.0.1` / `[::1]`。
//!
//! 而 Tauri 应用的 origin 是 `tauri://localhost`（mac / Linux）或
//! `http://tauri.localhost`（Windows）—— **前端直接连会被 403 挡掉**。
//!
//! 官方文档留了口子：「Clients that send no `Origin` header, such as a
//! server-side WebSocket client, are not restricted」。Rust 侧的客户端正好
//! 不发 Origin，所以连接放在这里，前端只收事件、发命令。

use serde::Serialize;
use serde_json::Value;
use futures_util::{SinkExt, StreamExt};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// 跑 agent-browser 命令的超时（秒）。
///
/// 浏览器操作可能慢（等页面加载），但也不能无限等 —— 卡住就当失败，
/// 让用户重试。
const CMD_TIMEOUT_SECS: u64 = 60;

/// 流连接的默认帧率上限。
///
/// 每帧是 base64 的 JPEG（1280×720 约 50KB → base64 约 67KB），
/// 10fps 的话 IPC 上每秒约 670KB。太高会让界面发涩，太低则看不出动作。
const DEFAULT_MAX_FPS: u32 = 10;

/// 应用状态：浏览器流连接。
#[derive(Default)]
pub struct BrowserState {
    /// 往浏览器发输入用的通道。None = 没连。
    sink: Mutex<Option<mpsc::UnboundedSender<String>>>,
    /// 当前连着的流端口。
    port: Mutex<Option<u16>>,
    /// 当前连接的代号 —— 用来分辨「这条连接」和「后来那条连接」。
    conn_id: Mutex<u64>,
}

/// 连接代号自增器。
fn next_conn_id() -> u64 {
    static NEXT: Mutex<u64> = Mutex::new(1);
    let mut guard = NEXT.lock().unwrap();
    let id = *guard;
    *guard += 1;
    id
}

/// agent-browser 的基本信息。
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserStatus {
    /// 装没装（找到可执行文件了没）。
    pub installed: bool,
    /// 版本号。
    pub version: Option<String>,
    /// 可执行文件路径。
    pub path: Option<String>,
    /// 找到的路径是怎么找到的 —— 出问题时用户看得懂。
    pub source: Option<String>,
    /// 浏览器内核（Chrome）装没装 —— agent-browser 单独下 Chrome for Testing。
    pub engine_ready: bool,
    /// 流服务器端口。
    pub port: Option<u16>,
    /// 流连上了没。
    pub connected: bool,
    /// 正在出帧没。
    pub screencasting: bool,
    /// 当前的 session 名。
    pub session: Option<String>,
}

/// 跑一条命令的结果。
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserCmdResult {
    /// 退出码是 0 吗。
    pub ok: bool,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// 流的状态。
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamStatus {
    pub enabled: bool,
    pub port: Option<u16>,
    pub connected: bool,
    pub screencasting: bool,
    pub viewport_width: Option<u32>,
    pub viewport_height: Option<u32>,
}

// ────────────────────────────── 找可执行文件 ──────────────────────────────

/// 定位 agent-browser 可执行文件。
///
/// 按顺序试：
/// 1. PATH 上的 `agent-browser.exe`（独立安装 / 手动放的）
/// 2. PATH 上每个目录里的 `node_modules/agent-browser/bin/agent-browser-<平台>-<架构>.exe`
///    （npm 全局装的 —— npm 的 bin 目录跟 node_modules 是平级的）
/// 3. `npm root -g` 指的那个全局包里（pnpm / yarn / bun 的全局目录布局各不相同，
///    只有问 npm 才知道）
/// 4. `~/.agent-compose/bin/agent-browser.exe`（AgentSpace 自己装的固定位置）
///
/// 找不到就返回 None —— **不要退化成 `cmd /C agent-browser`**：
/// URL 里带 `&` / `|` 会被 cmd 当成管道，命令注入。
/// （Rust 1.77 起也直接拒绝跑带未转义参数的 .cmd）
fn find_agent_browser() -> Option<(PathBuf, &'static str)> {
    // **找到过的 —— 永久缓存**。路径不会自己变，缓存起来省得每条命令都扫一遍盘。
    static FOUND: std::sync::OnceLock<(PathBuf, &'static str)> = std::sync::OnceLock::new();
    if let Some(found) = FOUND.get() {
        return Some(found.clone());
    }

    // **没找到的 —— 短缓存（10 秒）**。
    //
    // 找不到的时候第 ③ 步要跑 `npm root -g`（几百毫秒），不缓存的话
    // 每条浏览器命令都得多等半秒。
    //
    // 但不能永久缓存「没找到」—— 用户在工具箱里装完之后，
    // 浏览器页得很快能认出来，不能让人重启应用。
    static MISSING: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let guard = MISSING.lock().unwrap();
        if let Some(at) = *guard {
            if at.elapsed() < Duration::from_secs(10) {
                return None;
            }
        }
    }

    match find_agent_browser_uncached() {
        Some(found) => {
            let _ = FOUND.set(found.clone());
            Some(found)
        }
        None => {
            *MISSING.lock().unwrap() = Some(Instant::now());
            None
        }
    }
}

/// 真正去找（不缓存）—— 只给 `find_agent_browser` 的缓存用。
fn find_agent_browser_uncached() -> Option<(PathBuf, &'static str)> {
    // ① PATH 上的 exe
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join("agent-browser.exe");
            if candidate.is_file() {
                return Some((candidate, "PATH"));
            }
        }
    }

    // ② npm 全局装的（bin 目录跟 node_modules 平级）
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir
                .join("node_modules")
                .join("agent-browser")
                .join("bin")
                .join(format!("agent-browser-{}.exe", platform_arch()));
            if candidate.is_file() {
                return Some((candidate, "npm"));
            }
            // 平台包里的原生二进制
            let packaged = dir
                .join("node_modules")
                .join("agent-browser")
                .join("node_modules")
                .join("@agent-browser")
                .join("cli-win32-x64-msvc")
                .join("bin")
                .join("agent-browser.exe");
            if packaged.is_file() {
                return Some((packaged, "npm"));
            }
        }
    }

    // ③ 问 npm 全局根在哪（pnpm / yarn / bun 的布局只有 npm 知道）
    if let Some(root) = npm_global_root() {
        let candidate = root
            .join("agent-browser")
            .join("bin")
            .join(format!("agent-browser-{}.exe", platform_arch()));
        if candidate.is_file() {
            return Some((candidate, "npm"));
        }
    }

    // ④ AgentSpace 自己装的位置
    if let Some(home) = home_dir() {
        let candidate = home
            .join(".agent-compose")
            .join("bin")
            .join("agent-browser.exe");
        if candidate.is_file() {
            return Some((candidate, "内置"));
        }
    }

    None
}

/// `npm root -g` —— 全局包的根目录。
///
/// Windows 上 `npm` 是个 `npm.cmd` —— `Command::new("npm")` 找不到它
/// （CreateProcess 只补 `.exe`，不走 PATHEXT）。所以得自己在 PATH 里找。
fn npm_global_root() -> Option<PathBuf> {
    let npm = find_npm()?;
    let output = agentspace_core::proc::command(&npm)
        .args(["root", "-g"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(PathBuf::from(text))
    }
}

/// 在 PATH 里找 npm。
///
/// Windows 上是 `npm.cmd`（不是 `npm.exe`），别的平台是 `npm`。
fn find_npm() -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        for name in ["npm.cmd", "npm.exe", "npm"] {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// 当前平台的 agent-browser 二进制名后缀。
fn platform_arch() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32-x64"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "darwin-arm64"
        } else {
            "darwin-x64"
        }
    } else if cfg!(target_arch = "aarch64") {
        "linux-arm64-gnu"
    } else {
        "linux-x64-gnu"
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// 跑一条 agent-browser 命令（带超时）。
///
/// 走子进程而不是常驻管道 —— 命令都是短命的（`open` / `snapshot` / `click`），
/// 一次一次跑最简单，也不用管进程回收。
///
/// 超时是真的会生效的：`wait <selector>` 遇到永不出现的选择器、
/// `open` 遇到卡住的站点，都会超时返回，而不是把调用方永远挂住。
fn run_agent_browser(args: &[String], timeout_secs: u64) -> Result<BrowserCmdResult, String> {
    let (bin, _) = find_agent_browser().ok_or_else(|| {
        "没找到 agent-browser —— 到「工具箱」里装一个，或者先 npm install -g agent-browser".to_string()
    })?;
    run_with_timeout(&bin, &build_args(args), Duration::from_secs(timeout_secs))
}

/// 跑一条 agent-browser 命令，**不补** `--executable-path`。
///
/// 给「检查内核」这类命令用 —— `doctor` 自己就是在检查浏览器，
/// 给它补一个 `--executable-path` 就自相矛盾了。
///
/// 也正因如此，这个函数不能再回调 `bundled_chrome_ready()`：
/// 那会形成 `bundled_chrome_ready → build_args → bundled_chrome_ready` 的回环，
/// 拿着同一把锁 —— **开浏览器页必卡死**。
fn run_agent_browser_raw(
    args: &[String],
    timeout_secs: u64,
) -> Result<BrowserCmdResult, String> {
    let (bin, _) = find_agent_browser().ok_or_else(|| {
        "没找到 agent-browser —— 到「工具箱」里装一个，或者先 npm install -g agent-browser".to_string()
    })?;
    run_with_timeout(&bin, args, Duration::from_secs(timeout_secs))
}

/// 起子进程跑，超时就杀掉。
///
/// 读 stdout / stderr 用两个线程 —— 不读的话管道满了子进程会卡住，
/// 那样 `try_wait` 永远等不到「退出了」。
fn run_with_timeout(
    bin: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<BrowserCmdResult, String> {
    let mut child = agentspace_core::proc::command(bin)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("跑 agent-browser 失败：{error}"))?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stderr_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                // 读者线程也得收掉 —— 不然它们拿着管道自己飘着
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(format!("等 agent-browser 失败：{error}"));
            }
        }
    };

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();

    let Some(status) = status else {
        return Err(format!(
            "agent-browser 超时（{} 秒）：{}",
            timeout.as_secs(),
            args.join(" ")
        ));
    };

    let mut result = BrowserCmdResult {
        ok: status.success(),
        code: status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
    };
    // 有些子命令把结果写在 stderr（进度信息）—— 都留着，前端自己判断。
    if result.stdout.trim().is_empty() && !result.stderr.trim().is_empty() {
        result.stdout = result.stderr.clone();
    }
    Ok(result)
}

// ────────────────────────────── 浏览器内核 ──────────────────────────────

/// 自带的 Chrome（Chrome for Testing）装没装。
///
/// 缓存 60 秒 —— `doctor` 要跑外部进程（还带一堆检查），
/// 每个命令都跑一遍太慢了。
///
/// **探测时不持锁** —— 拿着锁跑外部进程会把所有走这条路的线程一起堵住。
fn bundled_chrome_ready() -> bool {
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

    // ① 先看缓存
    {
        let guard = CACHE.lock().unwrap();
        if let Some((at, ready)) = *guard {
            if at.elapsed() < Duration::from_secs(60) {
                return ready;
            }
        }
    }

    // ② 探测（**不持锁**）—— 用 raw 版本，不再回头调 build_args
    let ready = match run_agent_browser_raw(&["doctor".to_string()], CMD_TIMEOUT_SECS) {
        Ok(result) => doctor_says_chrome_ready(&format!("{}{}", result.stdout, result.stderr)),
        Err(_) => false,
    };

    // ③ 再写缓存
    {
        let mut guard = CACHE.lock().unwrap();
        *guard = Some((Instant::now(), ready));
    }
    ready
}

/// 从 `agent-browser doctor` 的输出里判断 Chrome 内核在不在。
///
/// 输出长这样：
///
/// ```text
/// Chrome
///   pass  158.0.8127.38 at C:\Program Files\Google\Chrome\Application\chrome.exe
///   info  1 Chrome profile(s) at ...
/// ```
///
/// 没装时那一行是 `fail  Chrome missing`。
///
/// **必须按段找** —— 不能用「输出里没有 missing 就算装了」这种反向判断：
/// doctor 自己报错、输出为空、措辞变一点点，都会误判成「装了」，
/// 然后就去下那 200MB 了。
fn doctor_says_chrome_ready(text: &str) -> bool {
    let mut in_chrome = false;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let is_entry = line.starts_with("pass")
            || line.starts_with("fail")
            || line.starts_with("info")
            || line.starts_with("warn");
        if !is_entry {
            // 段标题（顶格）
            in_chrome = line.eq_ignore_ascii_case("chrome");
            continue;
        }
        if in_chrome {
            if line.starts_with("pass") {
                return true;
            }
            if line.starts_with("fail") {
                return false;
            }
        }
    }
    false
}

/// 系统里已有的 Chrome / Edge。
///
/// 为什么要找它：agent-browser 自带的 Chrome for Testing 要下 200MB 出头，
/// 而且经常下到一半失败。用户机器上多半已经装了 Chrome / Edge —— 那个直接用。
fn find_system_chrome() -> Option<PathBuf> {
    let program_files = std::env::var_os("ProgramFiles").map(PathBuf::from);
    let program_files_x86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from);
    let local_app_data = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = &program_files {
        candidates.push(dir.join("Google/Chrome/Application/chrome.exe"));
        candidates.push(dir.join("Microsoft/Edge/Application/msedge.exe"));
    }
    if let Some(dir) = &program_files_x86 {
        candidates.push(dir.join("Google/Chrome/Application/chrome.exe"));
        candidates.push(dir.join("Microsoft/Edge/Application/msedge.exe"));
    }
    if let Some(dir) = &local_app_data {
        candidates.push(dir.join("Google/Chrome/Application/chrome.exe"));
    }

    candidates.into_iter().find(|path| path.is_file())
}

/// 浏览器内核能不能用。
///
/// 三种情况都能用：自带的装好了、用户自己设了环境变量、系统里已有 Chrome。
pub fn engine_available() -> bool {
    if std::env::var_os("AGENT_BROWSER_EXECUTABLE_PATH").is_some() {
        return true;
    }
    if bundled_chrome_ready() {
        return true;
    }
    find_system_chrome().is_some()
}

/// 拼上最终要传给 agent-browser 的参数。
///
/// 自带的 Chrome 没装、但系统里有 Chrome 时，补一个 `--executable-path` ——
/// 省得让用户去下那 200MB（而且经常下到一半失败）。
///
/// 用户自己设了 `AGENT_BROWSER_EXECUTABLE_PATH` 的不插手 —— 那个优先。
fn build_args(args: &[String]) -> Vec<String> {
    if std::env::var_os("AGENT_BROWSER_EXECUTABLE_PATH").is_some() {
        return args.to_vec();
    }
    if bundled_chrome_ready() {
        return args.to_vec();
    }
    let Some(chrome) = find_system_chrome() else {
        return args.to_vec();
    };
    let mut full = vec![
        "--executable-path".to_string(),
        chrome.to_string_lossy().to_string(),
    ];
    full.extend(args.iter().cloned());
    full
}

// ────────────────────────────── 命令层 ──────────────────────────────

/// 浏览器总状态。
///
/// **async** —— 里面要跑 4 个子进程（版本 / 内核 / 流状态 / session）。
/// 同步的 Tauri 命令跑在主线程上，会把界面冻住几百毫秒到几秒。
#[tauri::command]
pub async fn browser_status() -> Result<BrowserStatus, String> {
    tauri::async_runtime::spawn_blocking(browser_status_blocking)
        .await
        .map_err(|error| format!("查浏览器状态的任务炸了：{error}"))
}

/// 浏览器总状态 —— 阻塞版（在后台线程里跑）。
fn browser_status_blocking() -> BrowserStatus {
    let mut status = BrowserStatus::default();

    if let Some((bin, source)) = find_agent_browser() {
        status.installed = true;
        status.path = Some(bin.to_string_lossy().to_string());
        status.source = Some(source.to_string());

        // 版本
        if let Ok(result) = run_agent_browser(&["--version".to_string()], CMD_TIMEOUT_SECS) {
            let text = result.stdout.trim();
            if !text.is_empty() {
                status.version = Some(text.to_string());
            }
        }

        // 内核（Chrome for Testing）装没装
        status.engine_ready = engine_available();

        // 流状态
        if let Ok(stream) = stream_status() {
            status.port = stream.port;
            status.connected = stream.connected;
            status.screencasting = stream.screencasting;
        }

        // session 名 —— 用 --json 拿，别去猜纯文本的格式
        // （原来靠「输出里不含 session 字样」来判断，输出格式一变就失效）
        if let Ok(result) = run_agent_browser(
            &["session".to_string(), "--json".to_string()],
            CMD_TIMEOUT_SECS,
        ) {
            if let Ok(value) = serde_json::from_str::<Value>(result.stdout.trim()) {
                let inner = value.get("data").unwrap_or(&value);
                if let Some(name) = inner.get("session").and_then(Value::as_str) {
                    status.session = Some(name.to_string());
                }
            }
        }
    }

    status
}

/// 跑一条浏览器命令。
///
/// `args` 是 agent-browser 的参数数组，比如 `["open", "https://example.com"]`。
/// 数组是刻意设计的 —— 不拼字符串，避免 URL 里的空格 / 引号出问题。
#[tauri::command]
pub async fn browser_cmd(args: Vec<String>) -> Result<BrowserCmdResult, String> {
    // 别让前端把任意命令传进来 —— 只放行已知的顶层命令。
    const ALLOWED: &[&str] = &[
        "open", "goto", "back", "forward", "reload", "read", "snapshot", "get", "is", "click",
        "dblclick", "fill", "type", "press", "keyboard", "hover", "focus", "select", "check",
        "uncheck", "scroll", "drag", "upload", "find", "wait", "screenshot", "pdf", "record",
        "download", "diff", "cookies", "storage", "network", "set", "clipboard", "eval",
        "pushstate", "tab", "frame", "dialog", "console", "errors", "highlight", "inspect",
        "trace", "profiler", "vitals", "react", "a11y", "session", "state", "auth", "profiles",
        "confirm", "deny", "stream", "close", "skills",
    ];
    let head = args.first().map(String::as_str).unwrap_or("");
    if !ALLOWED.contains(&head) {
        return Err(format!("不允许的浏览器命令：{head}"));
    }

    tauri::async_runtime::spawn_blocking(move || run_agent_browser(&args, CMD_TIMEOUT_SECS))
        .await
        .map_err(|error| format!("跑命令的任务炸了：{error}"))?
}

/// 流状态 —— 阻塞版。
fn stream_status() -> Result<StreamStatus, String> {
    let result = run_agent_browser(
        &["stream".to_string(), "status".to_string(), "--json".to_string()],
        CMD_TIMEOUT_SECS,
    )?;
    parse_stream_status(&result.stdout)
}

/// 流状态 —— async 版（子进程挪到阻塞线程池，不能占着 tokio 的 worker）。
async fn stream_status_async() -> Result<StreamStatus, String> {
    tauri::async_runtime::spawn_blocking(stream_status)
        .await
        .map_err(|error| format!("查流状态的任务炸了：{error}"))?
}

/// 解析 `agent-browser stream status --json` 的输出。
///
/// 注意：**输出是包了一层的** —— `{"success":true,"data":{...},"error":null}`。
/// 真正的字段在 `data` 里面，直接读顶层会全是默认值。
fn parse_stream_status(text: &str) -> Result<StreamStatus, String> {
    let value: Value = serde_json::from_str(text.trim())
        .map_err(|error| format!("解析 stream status 失败：{error}"))?;
    // 剥掉 { success, data, error } 这层壳
    let inner = value.get("data").unwrap_or(&value);
    Ok(StreamStatus {
        enabled: inner.get("enabled").and_then(Value::as_bool).unwrap_or(false),
        port: inner.get("port").and_then(Value::as_u64).map(|p| p as u16),
        connected: inner.get("connected").and_then(Value::as_bool).unwrap_or(false),
        screencasting: inner
            .get("screencasting")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        viewport_width: inner.get("viewportWidth").and_then(Value::as_u64).map(|w| w as u32),
        viewport_height: inner.get("viewportHeight").and_then(Value::as_u64).map(|h| h as u32),
    })
}

/// 连上流，开始收帧。
///
/// 已经连着就直接返回 —— 免得页面刷新一下就重连。
#[tauri::command]
pub async fn browser_stream_connect(
    app: AppHandle,
    state: State<'_, BrowserState>,
) -> Result<StreamStatus, String> {
    // 连着就返回现状
    //
    // **锁不能持着跑子进程** —— `stream_status` 会跑 `agent-browser stream status`，
    // 最多 60 秒。而 `browser_input` 是**同步** Tauri 命令，在主线程上跑，
    // 它要拿 `state.sink` 这把锁 —— 拿着锁跑子进程，主线程就被冻住了，
    // 每次鼠标按下、每个节流后的 mousemove、每个按键全排在锁后面。
    let already_connected = state.sink.lock().unwrap().is_some();
    if already_connected {
        return stream_status_async().await;
    }

    // 先确保流服务器起来了 —— 没有浏览器会话就没有流
    //
    // 第一次跑的时候 daemon 是冷的，流服务器可能还没起来 —— 重试几次。
    let mut status = stream_status_async().await?;
    let mut attempts = 0;
    while status.port.is_none() && attempts < 10 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        status = stream_status_async().await?;
        attempts += 1;
    }
    let Some(port) = status.port else {
        return Err("流服务器没起来 —— 先打开一个页面".to_string());
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    let url = format!("ws://127.0.0.1:{port}");
    let (mut socket, _) = match tokio_tungstenite::connect_async(&url).await {
        Ok(pair) => pair,
        Err(error) => {
            // **连不上就不能留下「已连接」的痕迹** ——
            // 否则前端点「重新连接流」会被当成「已经连着」直接返回，
            // 结果一帧都不来，页面永远黑屏。
            return Err(format!("连流失败：{error}"));
        }
    };

    // 连上了才记状态
    let conn_id = next_conn_id();
    *state.sink.lock().unwrap() = Some(tx);
    *state.port.lock().unwrap() = Some(port);
    *state.conn_id.lock().unwrap() = conn_id;

    // 限一下帧率 —— 默认 10fps，够看清动作，又不至于把 IPC 打满
    let config = serde_json::json!({ "type": "config", "maxFps": DEFAULT_MAX_FPS });
    let _ = socket
        .send(Message::Text(config.to_string().into()))
        .await;

    // 一个任务同时干两件事：
    //   · 收浏览器的帧 → 发给前端
    //   · 收人的输入 → 发给浏览器
    // 用 select! 分开 —— 不能等一个的时候另一个就卡住。
    tauri::async_runtime::spawn(async move {
        // 状态要在任务**里面**取 —— 外面取的话那个借用跟 `app` 的所有权冲突。
        let app_state = app.state::<BrowserState>();
        loop {
            tokio::select! {
                // 人的点击 / 键盘 → 浏览器
                incoming = rx.recv() => {
                    let Some(text) = incoming else { break };
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                // 浏览器 → 前端
                message = socket.next() => {
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                                let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
                                match kind {
                                    "frame" => { let _ = app.emit("browser:frame", &value); }
                                    "url" => { let _ = app.emit("browser:url", &value); }
                                    "status" => { let _ = app.emit("browser:status", &value); }
                                    _ => {}
                                }
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Ok(_)) => {}
                        Some(Err(_)) => break,
                    }
                }
            }
        }
        // 流断了 —— 把状态清掉，前端下次能重连。
        //
        // **只清自己的** —— 用连接代号比对，否则旧连接退出时会把新连接的
        // 状态也清了（用户点「重新连接流」就正好会撞上）。
        //
        // 同理，**只有当前连接断了才通知前端** ——
        // 旧连接晚退出时发通知，会让前端以为刚建好的新连接也断了。
        let was_current = {
            let current = app_state.conn_id.lock().unwrap();
            if *current == conn_id {
                *app_state.sink.lock().unwrap() = None;
                *app_state.port.lock().unwrap() = None;
                *app_state.conn_id.lock().unwrap() = 0;
                true
            } else {
                false
            }
        };
        if was_current {
            let _ = app.emit("browser:disconnected", conn_id);
        }
    });

    Ok(status)
}

/// 断开流。
#[tauri::command]
pub fn browser_stream_disconnect(state: State<'_, BrowserState>) {
    *state.sink.lock().unwrap() = None;
    *state.port.lock().unwrap() = None;
    *state.conn_id.lock().unwrap() = 0;
}

/// 把人的操作回传给浏览器。
///
/// `event` 是 agent-browser 流协议里的输入事件（mouse / key / touch）。
#[tauri::command]
pub fn browser_input(state: State<'_, BrowserState>, event: Value) -> Result<(), String> {
    let guard = state.sink.lock().unwrap();
    let Some(tx) = guard.as_ref() else {
        return Err("还没连上流".to_string());
    };
    tx.send(event.to_string())
        .map_err(|error| format!("发输入失败：{error}"))
}

/// 浏览器内引擎（Chrome）装没装 —— 给前端显示「还没装内核」的提示。
#[tauri::command]
pub async fn browser_engine_ready() -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(|| find_agent_browser().is_some() && engine_available())
        .await
        .map_err(|error| format!("查内核状态的任务炸了：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_按段判断内核在不在() {
        // 装好了
        let ok = concat!(
            "Environment\n",
            "  pass  CLI version 0.45.0 (windows x86_64)\n",
            "Chrome\n",
            "  pass  158.0.8127.38 at C:\\Chrome\\chrome.exe\n",
            "  info  1 Chrome profile(s) at C:\\Users\n",
            "Recording\n",
            "  pass  ffmpeg version 8.1.2\n",
        );
        assert!(doctor_says_chrome_ready(ok));

        // 没装
        let missing = concat!(
            "Environment\n",
            "  pass  CLI version 0.45.0\n",
            "Chrome\n",
            "  fail  Chrome missing\n",
        );
        assert!(!doctor_says_chrome_ready(missing));

        // 措辞变了一点点 —— 也不能误判成「装了」
        let other = "Chrome\n  fail  Chrome: missing\n";
        assert!(!doctor_says_chrome_ready(other));

        // doctor 自己报错 / 输出为空 —— 不能当成装了
        assert!(!doctor_says_chrome_ready(""));
        assert!(!doctor_says_chrome_ready("error: something went wrong"));
    }

    #[test]
    fn stream_status_要剥掉_success_data_error_这层壳() {
        // 真实输出长这样 —— 字段在 data 里，不在顶层
        let text = concat!(
            r#"{"success":true,"data":{"connected":true,"enabled":true,"#,
            r#""port":58613,"screencasting":false},"error":null}"#,
        );
        let status = parse_stream_status(text).unwrap();
        assert_eq!(status.port, Some(58613));
        assert!(status.enabled);
        assert!(status.connected);
        assert!(!status.screencasting);
    }

    #[test]
    fn build_args_不会自己调自己() {
        // 这条是回归测试：以前 bundled_chrome_ready 拿着锁去调 run_agent_browser，
        // 后者又回调 build_args → bundled_chrome_ready → 同一把锁 → **死锁**。
        // 开浏览器页必挂。
        //
        // 跑它一遍就知道有没有死锁（会卡住的话这个测试就超时）。
        let _ = build_args(&["open".to_string(), "https://example.com".to_string()]);
    }
}
