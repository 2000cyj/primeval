//! WebSocket 服务 —— 只监听回环，校验令牌与 Origin。
//!
//! # 连上来要过两关
//!
//! 1. **令牌** —— `?token=xxx` 必须跟 `daemon.json` 里的一致，不对直接 403 断开。
//!    终端能执行任意命令，令牌就是唯一的门槛。
//! 2. **Origin** —— 只放行本地来源（`null` / `tauri://localhost` /
//!    `http://tauri.localhost` / `http://127.0.0.1:*`）。
//!    浏览器里的网页不该能连上本机终端。
//!
//! # 协议
//!
//! 连上先收到一行 JSON 文本消息（`{"type":"hello",...}`），然后就是二进制帧
//! （见 [`crate::protocol`]）。
//!
//! **没有单独的 create 帧** —— 客户端第一次提到某个 `streamId` 时，
//! daemon 自动把对应的终端会话建起来。

use std::collections::HashSet;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::response::Builder as ResponseBuilder;
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;

use crate::protocol::{Frame, Opcode, Payload};
use crate::session::{Session, SessionManager};

/// 协议版本 —— 跟 hello 里报的一致。
pub const PROTOCOL_VERSION: u32 = 1;

/// 终端服务。
pub struct TerminalServer {
    /// 所有终端会话。
    sessions: Arc<SessionManager>,
    /// 连接令牌。
    token: String,
    /// daemon 版本（hello 里报给客户端）。
    version: String,
}

impl TerminalServer {
    /// 新建一个服务。
    pub fn new(sessions: Arc<SessionManager>, token: String, version: String) -> Self {
        Self {
            sessions,
            token,
            version,
        }
    }

    /// 接受连接，一直服务下去。
    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(error) => {
                    eprintln!("接受连接失败：{error}");
                    continue;
                }
            };
            let server = self.clone();
            tokio::spawn(async move {
                if let Err(error) = server.handle_connection(stream).await {
                    // 连接断开不算错 —— 只有握手失败才值得记一笔。
                    if !error.is_empty() {
                        eprintln!("连接 {peer} 结束：{error}");
                    }
                }
            });
        }
    }

    /// 处理一条连接。
    async fn handle_connection(&self, stream: TcpStream) -> Result<(), String> {
        let token = self.token.clone();
        let callback = move |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            match check_request(request, &token) {
                Ok(()) => Ok(response),
                Err(reason) => Err(forbidden(&reason)),
            }
        };
        let socket = tokio_tungstenite::accept_hdr_async(stream, callback)
            .await
            .map_err(|error| format!("握手失败：{error}"))?;
        let (mut sink, mut source) = socket.split();

        // 会话的输出 → 这里 → 客户端。
        let (tx, mut rx) = mpsc::unbounded_channel::<Frame>();

        // 先报个到 —— 客户端收到 hello 才开始发别的帧。
        let hello = serde_json::json!({
            "type": "hello",
            "version": self.version,
            "protocol": PROTOCOL_VERSION,
        });
        sink.send(Message::Text(hello.to_string().into()))
            .await
            .map_err(|error| format!("发 hello 失败：{error}"))?;

        // 写任务 —— 单独一个任务，免得发输出的时候收不到别的帧。
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let writer = tokio::spawn(async move {
            let mut stop_rx = stop_rx;
            loop {
                tokio::select! {
                    frame = rx.recv() => {
                        let Some(frame) = frame else { break };
                        if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                            break;
                        }
                    }
                    _ = &mut stop_rx => {
                        // 停之前**把队列里剩下的发完**。
                        //
                        // 协议错了的时候，最后一帧是 Error —— 它得先到客户端，
                        // 然后才是关闭。直接 break 的话 Error 就丢了，
                        // 客户端只看到一个 Close，说不清发生了什么。
                        while let Ok(frame) = rx.try_recv() {
                            if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                                break;
                            }
                        }
                        break;
                    }
                }
            }
            let _ = sink.close().await;
        });

        let mut buffer: Vec<u8> = Vec::new();
        // 这条连接自己建的终端 —— 连接断了就收掉。
        let mut owned: HashSet<u32> = HashSet::new();
        let mut broken = false;
        'outer: loop {
            let message = source.next().await;
            match message {
                Some(Ok(Message::Binary(data))) => {
                    buffer.extend_from_slice(&data);
                    loop {
                        match Frame::decode(&buffer) {
                            Ok(Some((frame, used))) => {
                                buffer.drain(..used);
                                if !self.handle_frame(&frame, &tx, &mut owned).await {
                                    // 协议错了 —— 发过 Error 帧了，断开。
                                    broken = true;
                                    break 'outer;
                                }
                            }
                            // 数据还不够 —— 等下一帧。
                            Ok(None) => break,
                            Err(error) => {
                                let _ = tx.send(error_frame(0, &error));
                                broken = true;
                                break 'outer;
                            }
                        }
                    }
                }
                // 文本消息：协议里没有 —— 忽略（客户端可能发心跳之类的东西）。
                Some(Ok(Message::Text(_))) => {}
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Frame(_))) => {}
                Some(Err(_)) => break,
            }
        }

        if broken {
            eprintln!("连接因为协议错误断开");
        }
        // 连接断了 —— 收掉这条连接建的终端（shell 也杀掉）。
        for stream_id in &owned {
            self.sessions.close(*stream_id);
        }
        // 通知写任务收工。
        let _ = stop_tx.send(());
        let _ = writer.await;
        Ok(())
    }

    /// 处理一帧客户端来的数据。返回 false 表示**断开连接**。
    async fn handle_frame(
        &self,
        frame: &Frame,
        tx: &mpsc::UnboundedSender<Frame>,
        owned: &mut HashSet<u32>,
    ) -> bool {
        match frame.opcode {
            Opcode::Input => {
                let Payload::Input(bytes) = &frame.payload else {
                    let _ = tx.send(error_frame(frame.stream_id, "Input 帧的载荷不对"));
                    return false;
                };
                let Some(session) = self.resolve_session(frame.stream_id, tx, owned).await else {
                    return true;
                };
                // 写 PTY 是阻塞操作 —— 挪到阻塞线程池，别占着 runtime 的 worker。
                let data = bytes.clone();
                let result = tokio::task::spawn_blocking(move || session.write_input(&data)).await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        let _ = tx.send(error_frame(frame.stream_id, &error));
                    }
                    Err(error) => {
                        let _ = tx.send(error_frame(frame.stream_id, &format!("写终端的任务炸了：{error}")));
                    }
                }
            }
            Opcode::Resize => {
                let Payload::Resize { cols, rows } = frame.payload else {
                    let _ = tx.send(error_frame(frame.stream_id, "Resize 帧的载荷不对"));
                    return false;
                };
                let Some(session) = self.resolve_session(frame.stream_id, tx, owned).await else {
                    return true;
                };
                let result = tokio::task::spawn_blocking(move || session.resize(cols, rows)).await;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => {
                        let _ = tx.send(error_frame(frame.stream_id, &error));
                    }
                    Err(error) => {
                        let _ = tx.send(error_frame(frame.stream_id, &format!("改尺寸的任务炸了：{error}")));
                    }
                }
            }
            Opcode::Ack => {
                let Payload::Ack { seq } = frame.payload else {
                    let _ = tx.send(error_frame(frame.stream_id, "Ack 帧的载荷不对"));
                    return false;
                };
                if let Some(session) = self.sessions.get(frame.stream_id) {
                    session.ack(seq);
                }
            }
            // 其余 opcode 是**服务端才该发**的 —— 客户端发过来说明协议对不上，
            // 后面的帧也没法信了 —— 报错并断开。
            _ => {
                let _ = tx.send(error_frame(
                    frame.stream_id,
                    "这个 opcode 是服务端才发的，客户端发它不对",
                ));
                return false;
            }
        }
        true
    }

    /// 拿到某个流对应的会话 —— 没有就建一个。
    ///
    /// **自动创建**：客户端第一次提到某个 `streamId`，就给它起一个终端。
    async fn resolve_session(
        &self,
        stream_id: u32,
        tx: &mpsc::UnboundedSender<Frame>,
        owned: &mut HashSet<u32>,
    ) -> Option<Arc<Session>> {
        if let Some(session) = self.sessions.get(stream_id) {
            if owned.contains(&stream_id) {
                // 已经有客户端在 —— DSR 交给 xterm.js 答（位置准）。
                session.set_attached(true);
                return Some(session);
            }
            // 别的连接建的终端 —— ①阶段一个终端只归一个连接。
            let _ = tx.send(error_frame(
                stream_id,
                "这个终端已经被别的连接占用了",
            ));
            return None;
        }
        // 起 shell 是阻塞操作 —— 挪到阻塞线程池。
        let manager = self.sessions.clone();
        let output = tx.clone();
        let result = tokio::task::spawn_blocking(move || manager.ensure(stream_id, output)).await;
        match result {
            Ok(Ok((session, _created))) => {
                owned.insert(stream_id);
                // 有客户端附着在这条流上了 ——
                // DSR（光标位置查询）交给前端的 xterm.js 答，它知道真实位置。
                session.set_attached(true);
                Some(session)
            }
            Ok(Err(error)) => {
                // PTY 起不来 —— 报错，这个终端就没了（连接还在）。
                let _ = tx.send(error_frame(stream_id, &error));
                None
            }
            Err(error) => {
                let _ = tx.send(error_frame(stream_id, &format!("起终端的任务炸了：{error}")));
                None
            }
        }
    }
}

/// 造一个错误帧。
fn error_frame(stream_id: u32, message: &str) -> Frame {
    Frame {
        opcode: Opcode::Error,
        stream_id,
        seq: 0,
        payload: Payload::Error(message.to_string()),
    }
}

/// 握手校验 —— 令牌 + Origin。
fn check_request(request: &Request, token: &str) -> Result<(), String> {
    let query = request.uri().query().unwrap_or("");
    let provided = query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        if key == "token" {
            Some(percent_decode(value))
        } else {
            None
        }
    });
    match provided {
        Some(value) if value == token => {}
        _ => return Err("令牌不对".to_string()),
    }
    // Origin —— 浏览器发来的才校验。
    // **没有 Origin 头的客户端放行** —— 那不是浏览器，没有跨站风险
    // （跟 agent-browser 的流服务器一个路子）。
    if let Some(origin) = request.headers().get("origin").and_then(|value| value.to_str().ok()) {
        if !origin_allowed(origin) {
            return Err(format!("Origin 不放行：{origin}"));
        }
    }
    Ok(())
}

/// Origin 放行规则。
fn origin_allowed(origin: &str) -> bool {
    let origin = origin.trim();
    // 浏览器发的 `file://` 页面 Origin 是字符串 "null"。
    if origin == "null" {
        return true;
    }
    // Tauri 应用的 Origin（mac / Linux 与 Windows）。
    if origin == "tauri://localhost" || origin == "http://tauri.localhost" {
        return true;
    }
    // 本机回环 —— 端口随便。
    //
    // **localhost 和 127.0.0.1 都要放行** —— Tauri 开发模式的 devUrl 是
    // `http://localhost:5176`（见 tauri.conf.json），浏览器发的 Origin 就是
    // `http://localhost:5176`。只放行 127.0.0.1 的话，开发模式下终端连不上。
    for host in ["127.0.0.1", "localhost"] {
        if let Some(rest) = origin.strip_prefix(&format!("http://{host}:")) {
            let port = rest.split('/').next().unwrap_or("");
            return !port.is_empty() && port.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

/// 百分号解码 —— 令牌是十六进制，理论上用不上，但客户端可能顺手编码了。
fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// 造一个 403 响应。
fn forbidden(reason: &str) -> ErrorResponse {
    ResponseBuilder::new()
        .status(StatusCode::FORBIDDEN)
        .body(Some(reason.to_string()))
        .expect("403 响应应该构造得出来")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_只放行本地的() {
        assert!(origin_allowed("null"));
        assert!(origin_allowed("tauri://localhost"));
        assert!(origin_allowed("http://tauri.localhost"));
        assert!(origin_allowed("http://127.0.0.1:5176"));
        assert!(origin_allowed("http://127.0.0.1:12345"));
        // **localhost 也要放行** —— Tauri 开发模式的 devUrl 是
        // `http://localhost:5176`，浏览器发的 Origin 就是它。
        // 少了这条，开发模式下终端连不上（表现是一直「连接中」）。
        assert!(origin_allowed("http://localhost:5176"));
        assert!(origin_allowed("http://localhost:12345"));
        // 别的都不行
        assert!(!origin_allowed("https://evil.example.com"));
        assert!(!origin_allowed("http://192.168.1.10:5176"));
        assert!(!origin_allowed("http://127.0.0.1:not-a-port"));
        assert!(!origin_allowed("http://localhost:not-a-port"));
        // 端口不能省
        assert!(!origin_allowed("http://localhost"));
        assert!(!origin_allowed("http://127.0.0.1"));
    }

    #[test]
    fn 百分号解码() {
        assert_eq!(percent_decode("abc"), "abc");
        assert_eq!(percent_decode("a%20b"), "a b");
        assert_eq!(percent_decode("%E4%B8%96"), "世");
    }
}
