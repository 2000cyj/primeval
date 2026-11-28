//! 工具箱清单里的「运行时 / 工具」分类。
//!
//! 回答两个问题：
//! 1. **agent-browser 在清单里吗？** 在，但它是**工具**（被内嵌浏览器页调用），
//!    不是运行时 —— 智能体不能拿它当引擎。
//! 2. **本机装了时探测能找到吗？** PATH 上是 npm 的 `.cmd` 包装
//!    （真身在 `node_modules/agent-browser/bin/` 里），探测要认这个包装。

use agentspace_core::paths::Paths;
use agentspace_core::toolbox::{self, ToolKind};

/// PATH 上有没有这个命令的入口（`.cmd` / `.exe` / `.bat` / 无扩展名）。
fn on_path(command: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        ["cmd", "exe", "bat", ""].iter().any(|ext| {
            let name = if ext.is_empty() {
                command.to_string()
            } else {
                format!("{command}.{ext}")
            };
            dir.join(name).is_file()
        })
    })
}

/// agent-browser 是工具（kind = tool），并且接上了 npm 的装 / 升逻辑；
/// 清单里其余条目全是运行时 —— 智能体只能选运行时。
#[tokio::test]
async fn agent_browser_是工具_其余是运行时() {
    let paths = Paths::from_env();
    let agents = toolbox::toolbox_scan(&paths).await.expect("扫描工具箱");

    let browser = agents
        .iter()
        .find(|item| item.command == "agent-browser")
        .expect("清单里必须有 agent-browser");
    assert_eq!(browser.kind, ToolKind::Tool);
    assert_eq!(browser.name, "Agent Browser");
    // 走 npm 分发 —— 装 / 升逻辑靠它
    assert_eq!(browser.package.as_deref(), Some("agent-browser"));

    for item in &agents {
        if item.command == "agent-browser" {
            continue;
        }
        assert_eq!(
            item.kind,
            ToolKind::Runtime,
            "{} 的类别不该是 tool",
            item.command
        );
    }
}

/// 本机装了 agent-browser 时，探测必须找到它并拿到版本号。
///
/// 没装（本机没这个命令）就跳过 —— 断言的是探测逻辑，不是本机环境。
#[tokio::test]
async fn 装了的时候探测得到() {
    if !on_path("agent-browser") {
        eprintln!("本机 PATH 上没有 agent-browser —— 跳过探测断言");
        return;
    }

    let paths = Paths::from_env();
    let agents = toolbox::toolbox_scan(&paths).await.expect("扫描工具箱");
    let browser = agents
        .iter()
        .find(|item| item.command == "agent-browser")
        .expect("清单里必须有 agent-browser");

    assert!(browser.installed, "PATH 上有 agent-browser，探测却说没装");
    assert!(
        browser.version.is_some(),
        "没探到版本号：{:?}",
        browser.error
    );
    assert!(
        browser
            .path
            .as_deref()
            .is_some_and(|path| path.contains("agent-browser")),
        "路径不对：{:?}",
        browser.path
    );
}
