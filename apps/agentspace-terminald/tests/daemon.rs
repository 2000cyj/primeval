//! 端到端测试 —— 起真的 daemon，用真的 WebSocket 连上去。
//!
//! 覆盖手测要验的那几件事：
//!
//! 1. daemon 能起来，端口和令牌写进 `daemon.json`
//! 2. WebSocket 能连上，先收到 `hello`
//! 3. 发的 `Input` 能让 shell 收到，`Output` 能回来
//! 4. `Resize` 不报错
//! 5. 令牌不对连不上；`Origin` 不对连不上
//! 6. 非法 opcode → `Error` 帧 + 断开连接
//! 7. 杀掉 daemon → `daemon.json` 被清理

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use agentspace_terminald::protocol::{Frame, Opcode, Payload};
use agentspace_terminald::runtime::{self, DaemonInfo};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{HeaderValue, ORIGIN};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::MaybeTlsStream;

/// 临时主目录 —— daemon 会把运行信息写在它下面。
fn 临时主目录(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "agentspace-terminald-e2e-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("应该能建临时目录");
    dir
}

/// 起一个 daemon（主目录指到临时目录）。
fn 起daemon(home: &PathBuf) -> Child {
    Command::new(env!("CARGO_BIN_EXE_agentspace-terminald"))
        .env("USERPROFILE", home)
        .env("HOME", home)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("应该能起 daemon")
}

/// 等 daemon 把运行信息写出来。
async fn 等运行信息(home: &PathBuf) -> DaemonInfo {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline {
        if let Some(info) = runtime::read_runtime(home) {
            return info;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("daemon 没写运行信息");
}

/// 连上 daemon。
async fn 连上(info: &DaemonInfo) -> tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>> {
    let url = format!("ws://127.0.0.1:{}/?token={}", info.port, info.token);
    let (socket, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("应该能连上 daemon");
    socket
}

/// 收一个文本消息。
async fn 收文本(
    socket: &mut tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
) -> String {
    let message = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .expect("收消息不该超时")
        .expect("连接不该断")
        .expect("消息不该是错的");
    match message {
        Message::Text(text) => text.to_string(),
        other => panic!("要的是文本消息，实际是：{other:?}"),
    }
}

/// 收一个二进制帧。
async fn 收帧(
    socket: &mut tokio_tungstenite::WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
) -> Frame {
    let message = tokio::time::timeout(Duration::from_secs(20), socket.next())
        .await
        .expect("收帧不该超时")
        .expect("连接不该断")
        .expect("帧不该是错的");
    let Message::Binary(data) = message else {
        panic!("要的是二进制帧，实际是：{message:?}");
    };
    let Some((frame, _)) = Frame::decode(&data).expect("帧应该能解开") else {
        panic!("帧不完整");
    };
    frame
}

/// 主流程 —— 起 daemon、连上、发输入、收输出、改尺寸。
#[tokio::test]
async fn daemon_能起能连能收发() {
    let home = 临时主目录("主流程");
    let mut child = 起daemon(&home);

    // ① 运行信息落盘
    let info = 等运行信息(&home).await;
    assert_eq!(info.pid, child.id(), "daemon.json 里的 pid 应该是 daemon 自己的");
    assert!(info.port > 0, "端口应该是 OS 分配的");
    assert_eq!(info.token.len(), 64, "令牌应该是 32 字节的十六进制");
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));

    // ② 连上 → 先收 hello
    let mut socket = 连上(&info).await;
    let hello = 收文本(&mut socket).await;
    let value: serde_json::Value = serde_json::from_str(&hello).expect("hello 应该是 JSON");
    assert_eq!(value["type"], "hello");
    assert_eq!(value["protocol"], 1);
    assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));

    // ③ 发输入 —— shell 应该收到并回显
    let marker = "agentspace-terminald-e2e";
    let input = Frame {
        opcode: Opcode::Input,
        stream_id: 1,
        seq: 0,
        payload: Payload::Input(format!("echo {marker}\r").into_bytes()),
    };
    socket
        .send(Message::Binary(input.encode().into()))
        .await
        .expect("应该能发出去");

    let mut text = String::new();
    let mut last_seq = 0u32;
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while std::time::Instant::now() < deadline && !text.contains(marker) {
        let frame = 收帧(&mut socket).await;
        match frame.opcode {
            Opcode::Output => {
                last_seq = last_seq.max(frame.seq);
                if let Payload::Output(bytes) = frame.payload {
                    let chunk = String::from_utf8_lossy(&bytes).to_string();
                    // 客户端就是终端模拟器 —— 看到 DSR（光标位置查询）得回一个，
                    // 不回的话 shell 会一直等，终端就僵在启动阶段。
                    //
                    // （真前端是 xterm.js，它原生会答；这里手动模拟一份。）
                    if chunk.contains("\u{1b}[6n") {
                        let reply = Frame {
                            opcode: Opcode::Input,
                            stream_id: 1,
                            seq: 0,
                            payload: Payload::Input(b"\x1b[1;1R".to_vec()),
                        };
                        socket
                            .send(Message::Binary(reply.encode().into()))
                            .await
                            .expect("应该能回 DSR");
                    }
                    text.push_str(&chunk);
                }
            }
            Opcode::Error => panic!("不该有错误帧：{:?}", frame.payload),
            _ => {}
        }
    }
    assert!(
        text.contains(marker),
        "输出里没有看到 {marker}，实际输出：{text:?}"
    );

    // ④ ack —— 把额度还回去（顺带验证帧格式没错）
    let ack = Frame {
        opcode: Opcode::Ack,
        stream_id: 1,
        seq: 0,
        payload: Payload::Ack { seq: last_seq },
    };
    socket
        .send(Message::Binary(ack.encode().into()))
        .await
        .expect("应该能发 ack");

    // ⑤ resize —— 不该报错
    let resize = Frame {
        opcode: Opcode::Resize,
        stream_id: 1,
        seq: 0,
        payload: Payload::Resize { cols: 120, rows: 40 },
    };
    socket
        .send(Message::Binary(resize.encode().into()))
        .await
        .expect("应该能发 resize");
    // 收一小会儿 —— 只该看到输出，不该看到错误
    let mut 检查到错误 = false;
    for _ in 0..3 {
        match tokio::time::timeout(Duration::from_secs(3), socket.next()).await {
            Ok(Some(Ok(Message::Binary(data)))) => {
                if let Ok(Some((frame, _))) = Frame::decode(&data) {
                    if frame.opcode == Opcode::Error {
                        检查到错误 = true;
                    }
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(!检查到错误, "resize 之后不该有错误帧");

    // ⑥ 杀掉 daemon —— 运行信息文件应该被清掉
    child.kill().expect("应该能杀掉 daemon");
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        if runtime::read_runtime(&home).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        runtime::read_runtime(&home).is_none(),
        "daemon 死了以后 daemon.json 应该被清掉"
    );

    let _ = std::fs::remove_dir_all(&home);
}

/// 令牌不对 → 连不上。
#[tokio::test]
async fn 令牌不对连不上() {
    let home = 临时主目录("令牌");
    let mut child = 起daemon(&home);
    let info = 等运行信息(&home).await;

    let url = format!("ws://127.0.0.1:{}/?token=不对的令牌", info.port);
    let result = tokio_tungstenite::connect_async(&url).await;
    match result {
        Err(_) => {}
        Ok((mut socket, _)) => {
            // 万一握手过了 —— 也得立刻被断开，收不到 hello。
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
            assert!(
                matches!(message, Ok(None) | Ok(Some(Err(_))) | Err(_)),
                "令牌不对却连上了：{message:?}"
            );
        }
    }

    child.kill().ok();
    let _ = std::fs::remove_dir_all(&home);
}

/// Origin 不放行 → 连不上；本地 Origin → 连得上。
#[tokio::test]
async fn origin_只放行本地的() {
    let home = 临时主目录("origin");
    let mut child = 起daemon(&home);
    let info = 等运行信息(&home).await;

    // ① 坏 Origin —— 连不上
    let url = format!("ws://127.0.0.1:{}/?token={}", info.port, info.token);
    let mut request = url.as_str().into_client_request().expect("应该能造请求");
    request.headers_mut().insert(
        ORIGIN,
        HeaderValue::from_static("https://evil.example.com"),
    );
    let result = tokio_tungstenite::connect_async(request).await;
    match result {
        Err(_) => {}
        Ok((mut socket, _)) => {
            let message = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
            assert!(
                matches!(message, Ok(None) | Ok(Some(Err(_))) | Err(_)),
                "坏 Origin 却连上了：{message:?}"
            );
        }
    }

    // ② 本地 Origin —— 连得上
    let mut request = url.as_str().into_client_request().expect("应该能造请求");
    request.headers_mut().insert(
        ORIGIN,
        HeaderValue::from_static("http://127.0.0.1:5176"),
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .expect("本地 Origin 应该能连上");
    let hello = 收文本(&mut socket).await;
    assert!(hello.contains("hello"), "hello 应该是：{hello}");

    child.kill().ok();
    let _ = std::fs::remove_dir_all(&home);
}

/// 非法 opcode → 收 Error 帧，然后连接被断开。
#[tokio::test]
async fn 非法_opcode_报错并断开() {
    let home = 临时主目录("opcode");
    let mut child = 起daemon(&home);
    let info = 等运行信息(&home).await;

    let mut socket = 连上(&info).await;
    let _hello = 收文本(&mut socket).await;

    // 手工造一个 opcode = 99 的帧（合法 magic / 版本，只有 opcode 不认）
    let mut bytes = vec![0x74, 0x01, 0x00, 0x63, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1];
    bytes.extend_from_slice(b"boom");
    socket
        .send(Message::Binary(bytes.into()))
        .await
        .expect("应该能发出去");

    // 先收 Error 帧
    let frame = 收帧(&mut socket).await;
    assert_eq!(frame.opcode, Opcode::Error);
    let Payload::Error(message) = frame.payload else {
        panic!("错误帧的载荷不对：{:?}", frame.payload);
    };
    assert!(message.contains("opcode"), "错误信息应该说 opcode 不对：{message}");

    // 然后连接被断开
    //
    // 干净的 Close 也算断开 —— 服务端发完 Error 帧就正常关闭连接，
    // 客户端看到的是 Close 帧，不是异常。
    let next = tokio::time::timeout(Duration::from_secs(5), socket.next()).await;
    assert!(
        matches!(
            next,
            Ok(None)
                | Ok(Some(Err(_)))
                | Ok(Some(Ok(Message::Close(_))))
                | Err(_)
        ),
        "协议错了却还连着：{next:?}"
    );

    child.kill().ok();
    let _ = std::fs::remove_dir_all(&home);
}
