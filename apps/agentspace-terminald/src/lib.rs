//! AgentSpace 的终端守护进程。
//!
//! # 这是什么
//!
//! 一个**独立进程**（`agentspace-terminald.exe`），干三件事：
//!
//! 1. 起 PTY（Windows 上是 ConPTY），跑用户的 shell；
//! 2. 把终端输出按帧协议编码，通过 WebSocket 发给客户端（桌面端 / 未来的 CLI）；
//! 3. 把端口、令牌、pid 落盘到 `~/.agent-compose/terminals/daemon.json`，让客户端找得到它。
//!
//! # 为什么是独立进程
//!
//! 终端要**活得比 GUI 长** —— agent 正在跑，用户不该因为关窗口就把它杀了。
//! 独立进程 + 落盘的运行信息 = GUI 关了重开，还是那几个终端。
//!
//! # 模块
//!
//! - [`protocol`] —— 帧编解码（线上格式，跟前端一一对应）
//! - [`runtime`] —— 运行信息落盘（端口 / 令牌 / pid）
//! - [`session`] —— 终端会话（PTY、滚动缓冲、流控）
//! - [`server`] —— WebSocket 服务

pub mod mouse;
pub mod protocol;
pub mod runtime;
pub mod server;
pub mod session;
