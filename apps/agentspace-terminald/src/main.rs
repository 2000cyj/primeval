//! 终端守护进程 —— 入口。
//!
//! # 干什么
//!
//! 1. 监听 `127.0.0.1:0`（端口让 OS 分配）；
//! 2. 生成随机令牌；
//! 3. 把端口 / 令牌 / pid 写进 `~/.agent-compose/terminals/daemon.json`；
//! 4. 往 stdout 打印一行 JSON（`{"pid":…,"port":…,"token":…}`），方便调用方解析；
//! 5. 服务 WebSocket，直到 Ctrl-C。
//!
//! # 退出时别留烂摊子
//!
//! 正常退出（Ctrl-C）时删掉 `daemon.json`。
//! **被强杀**（`TerminateProcess` / `kill -9`）时进程没机会清理 ——
//! 所以另起一个「看门狗」进程，靠管道哨兵盯着 daemon：
//! daemon 一死，看门狗就把 `daemon.json` 删掉。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::Arc;

use tokio::net::TcpListener;

use agentspace_terminald::runtime::{self, DaemonInfo};
use agentspace_terminald::server::TerminalServer;
use agentspace_terminald::session::SessionManager;

/// 看门狗的内部参数。
const WATCHDOG_FLAG: &str = "--watchdog";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--help") | Some("-h") => {
            print_help();
            return;
        }
        Some("--version") | Some("-V") => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some(WATCHDOG_FLAG) => {
            run_watchdog(&args[1..]);
        }
        None => {}
        Some(other) => {
            eprintln!("不认识的参数：{other}");
            print_help();
            std::process::exit(2);
        }
    }

    if let Err(error) = run() {
        eprintln!("agentspace-terminald 启动失败：{error}");
        std::process::exit(1);
    }
}

/// 跑起来。
fn run() -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| format!("建 tokio runtime 失败：{error}"))?;
    runtime.block_on(serve())
}

/// 真正的服务逻辑。
async fn serve() -> Result<(), String> {
    let home = runtime::home_dir();
    let token = generate_token()?;

    // **只绑回环** —— 终端能执行任意命令，绝不能对外。
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|error| format!("监听端口失败：{error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("查本机端口失败：{error}"))?
        .port();

    let info = DaemonInfo {
        pid: std::process::id(),
        port,
        token: token.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        started_at: runtime::now_millis(),
    };
    let runtime_path = runtime::write_runtime(&home, &info)?;

    // 看门狗 —— daemon 被强杀时它负责删运行信息文件。
    // 返回的写端必须**一直拿着**，掉了管道就关了，看门狗会立刻误删。
    let _watchdog = spawn_watchdog(&runtime_path, info.pid);
    // 正常退出时的清理守卫。
    let _guard = RuntimeGuard {
        home: home.clone(),
        pid: info.pid,
    };

    // 打印一行 JSON —— 调用方好解析。
    let line = serde_json::json!({"pid": info.pid, "port": port, "token": token});
    println!("{line}");
    let _ = std::io::stdout().flush();

    let sessions = Arc::new(SessionManager::new());
    let server = Arc::new(TerminalServer::new(
        sessions.clone(),
        token,
        info.version.clone(),
    ));
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {
            eprintln!("收到 Ctrl-C，退出");
        }
        _ = server.serve(listener) => {}
    }
    sessions.close_all();
    Ok(())
}

/// 退出时删掉运行信息文件 —— 别留个指向死进程的烂摊子。
struct RuntimeGuard {
    /// 主目录。
    home: PathBuf,
    /// 自己的 pid。
    pid: u32,
}

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        runtime::remove_runtime(&self.home, self.pid);
    }
}

/// 起看门狗进程。
///
/// 返回的是管道的**写端** —— 调用方必须一直拿着它。
/// 它一关，看门狗那边就读到 EOF，开始清理。
fn spawn_watchdog(runtime_path: &Path, pid: u32) -> Option<ChildStdin> {
    let exe = std::env::current_exe().ok()?;
    let mut child = Command::new(exe)
        .arg(WATCHDOG_FLAG)
        .arg(runtime_path)
        .arg(pid.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // 写端留在 daemon 手里。
    child.stdin.take()
}

/// 看门狗 —— daemon 死了就把运行信息文件删掉。
///
/// 靠「管道哨兵」：daemon 握着管道的写端，看门狗握着读端。
/// daemon 一死（哪怕被 `TerminateProcess` 强杀），操作系统也会关掉写端，
/// 看门狗那边就读到 EOF —— 于是它去删运行信息文件。
///
/// 没有它的话，强杀 daemon 会留下一个指向死进程的 `daemon.json`，
/// 客户端会以为 daemon 还活着，连过去全是.connection refused。
fn run_watchdog(args: &[String]) -> ! {
    let Some(path) = args.first() else {
        eprintln!("看门狗缺少参数");
        std::process::exit(2);
    };
    let pid: u32 = args.get(1).and_then(|value| value.parse().ok()).unwrap_or(0);

    // 读到 EOF = daemon 死了。
    let mut buffer = [0u8; 64];
    let mut stdin = std::io::stdin();
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => continue,
            Err(_) => break,
        }
    }

    // 只删自己的 —— 文件里的 pid 不是被看的那一个，说明 daemon 已经换人了。
    if let Ok(text) = std::fs::read_to_string(path) {
        if let Ok(info) = serde_json::from_str::<DaemonInfo>(&text) {
            if info.pid == pid {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    std::process::exit(0);
}

/// 生成连接令牌。
///
/// 用系统随机源（`getrandom`）—— **不要自己实现弱随机**：
/// 猜到令牌就能连上别人的终端，进而在用户机器上执行命令。
fn generate_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("生成令牌失败：{error}"))?;
    let mut token = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(token, "{byte:02x}");
    }
    Ok(token)
}

/// 用法说明。
fn print_help() {
    println!(
        "agentspace-terminald —— AgentSpace 的终端守护进程\n\
         \n\
         用法：agentspace-terminald            起服务（端口由系统分配）\n\
         \x20     agentspace-terminald --version 打印版本号\n\
         \x20     agentspace-terminald --help    打印这段说明\n\
         \n\
         运行信息写在 ~/.agent-compose/terminals/daemon.json"
    );
}
