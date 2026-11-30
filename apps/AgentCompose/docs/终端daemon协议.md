# 终端 daemon —— 协议与实现约定

> 这是 **①阶段**的实现约定。两个端（Rust daemon / Vue 前端）按这份文档并行开发。
> 有歧义的地方以这份为准。

## 0. 组件

```
apps/agentspace-terminald/     ← 独立 Rust 进程
  src/main.rs                  ← 入口
  src/protocol.rs              ← 帧编解码（已写好）
  src/session.rs               ← PTY 管理 + scrollback
  src/server.rs                ← WebSocket 服务
  src/runtime.rs               ← 运行时信息（端口、token）

apps/AgentCompose/src/
  api/terminal.ts              ← 前端封装
  views/TerminalView.vue       ← 终端页
  components/TerminalPane.vue  ← 单个终端
```

## 1. daemon 怎么起、怎么找

### 启动

daemon 是**独立进程**，不随 GUI 启动而启动。

```
agentspace-terminald.exe
```

- 监听 `127.0.0.1`（**只**回环，不对外）
- 端口 **0**（让 OS 分配空闲端口）
- 生成一个随机 token

### 运行时信息落盘

```
~/.agent-compose/terminals/daemon.json
```

```json
{
  "pid": 12345,
  "port": 54321,
  "token": "…",
  "version": "1.0.9",
  "startedAt": 1796000000000
}
```

**权限**：文件权限设为 `0600`（只有本人能读）—— Windows 上靠目录权限近似。

### 客户端怎么连

1. 读 `daemon.json` → 拿 `port` + `token`
2. 连 `ws://127.0.0.1:<port>/?token=<token>`
3. **token 不对 → daemon 立刻断开**

daemon 起不来（端口被占、token 生成失败）→ 返回非 0 退出码，错误写 stderr。

## 2. WebSocket 协议

### 连接后的第一件事

连上之后，daemon **主动**发一个 `hello` —— 不是我们帧协议的一部分，
是纯 JSON 文本消息：

```json
{ "type": "hello", "version": "1.0.9", "protocol": 1 }
```

客户端收到才能开始发别的帧。

### 帧协议

见 `protocol.rs`。要点：

- 16 字节头 + 载荷，全部大端
- `magic = 0x74`、`ver = 1`
- `opcode`：1=Output 2=SnapshotStart 3=SnapshotChunk 4=SnapshotEnd
  5=Input 6=Resize 7=Ack 8=Error
- `streamId`：终端流 id
- `seq`：流内单调递增，**从 1 开始**

### 建立终端

**没有单独的「create」opcode。**

约定：**`streamId` 就是终端 id**，由客户端定。

- 客户端要开新终端 → 用一个**新的、没见过的** `streamId` 发第一帧
- daemon 看到这个 `streamId` 第一次出现 → **创建对应的终端会话**（起 shell）
- daemon 回 `Output` 帧（shell 的欢迎信息等）

这样省掉了 create/attach 的往返。代价：客户端得自己管 id 分配。

> **后续要做「终端列表」时**，再加一个 list opcode。①先不做。

### 输入

```
Input opcode，载荷 = 原始字节
```

前端 `term.onData(data)` 给的是**字符串**（xterm.js 已经把按键编码成 VT 序列了）。
前端要转成字节再发 —— **用 UTF-8 编码**。

### Resize

```
Resize opcode，载荷 = cols(u16) + rows(u16)
```

daemon 收到后调 `master.resize(PtySize { rows, cols, 0, 0 })`。

### 输出

daemon 从 PTY 读到字节 → 攒够一批或超时 → 发 `Output`。

**分批规则**（先这么定，②再调）：

- 攒到 **32 KB** 立刻发
- 或者攒了 **16ms** 就发（低延迟优先，别等满）

### Ack（流控）

- daemon 发 `Output` 时，扣减该流的额度
- 客户端渲染完 → 发 `Ack { seq }`（`seq` = 已消费到的帧序号）
- daemon 收到 → 额度回升

**初始额度**：单流 **512 KB**，总 **2 MB**。

- 额度 ≤ 0 → **暂停读 PTY**（背压，不是丢数据）
- 收到 Ack → 恢复读

> 实现简化：v1 先不做「暂停读」，只是**统计**额度并在超限时**丢最旧的**输出？
> **不行 —— 丢数据对终端不可接受。**
> 所以：v1 必须实现「暂停读 PTY」。用 `tokio::sync::Notify` 或者 channel 的背压即可。

### 快照（重连补历史）

daemon 重启或客户端重连时，客户端可能想补回之前的输出。

**①先不做完整的快照协议**，但 `SnapshotStart/Chunk/End` 三个 opcode **要在协议里留着**，
前端也要能解析（收到就忽略）。

②实现时：daemon 保留每个终端最近 N 字节（默认 256 KB）的环形缓冲，
客户端重连时带 `?resume=<streamId>:<seq>` 就能补。

## 3. 终端会话

### 起什么 shell

按平台：

- **Windows**：`powershell.exe`（不是 cmd —— PowerShell 体验好，且 agent 生态都假设有 PS）
  - 但要注意：`powershell.exe` 在某些机器上叫 `pwsh.exe`（PowerShell 7）
  - **规则**：先找 `pwsh.exe`，没有再找 `powershell.exe`
- **其它**：`$SHELL` 或 `/bin/bash`

### 环境变量

daemon 给 PTY 注入：

```
AGENTSPACE_TERMINAL=1
AGENTSPACE_TERMINAL_ID=<streamId>
AGENTSPACE_SHELL_FEATURES=ready|markers
```

`AGENTSPACE_SHELL_FEATURES` 让 shell 脚本知道自己该发什么标记
（对应技术方案 §7.1）。

### 初始尺寸

**80×24**。前端 mount 后用 `addon-fit` 量到真实尺寸再发 `Resize`。

### 目录

`cwd` = daemon 启动时的当前目录。**客户端不能在①里改它**（②再说）。

## 4. 错误处理

### daemon 侧

- PTY 起不来 → 发 `Error` 帧（该 streamId），然后**关掉那个终端**
- 客户端非法帧 → 发 `Error` 帧，然后**断开连接**（协议都错了，后面没法信）

### 客户端侧

- WebSocket 断了 → **自动重连**（指数退避：1s、2s、4s、8s…封顶 30s）
- 重连后**不重放旧输出**（①不做快照），终端显示「连接已断开，重连中…」

## 5. 安全

- 只监听 `127.0.0.1`
- 连接必须带 token（query 参数 `?token=xxx`）
- token 从 `daemon.json` 读，**0600**
- 校验 WebSocket 的 `Origin` 头 —— 必须是 `null` 或本地
  （浏览器发的 Origin 是 `tauri://localhost` / `http://tauri.localhost`，
  **这两个要放行**）

## 6. 前端接口（`api/terminal.ts`）

```ts
/** daemon 运行时信息 */
export interface TerminalDaemonInfo {
  pid: number
  port: number
  token: string
  version: string
  startedAt: number
}

/** 启 daemon（如果没在跑） */
export const ensureTerminalDaemon(): Promise<TerminalDaemonInfo>

/** 跟 daemon 的连接 */
export interface TerminalConnection {
  /** 发输入 */
  write(data: Uint8Array): void
  /** 改尺寸 */
  resize(cols: number, rows: number): void
  /** 确认消费到某个序号 */
  ack(seq: number): void
  /** 收到输出 */
  onOutput(handler: (streamId: number, bytes: Uint8Array) => void): void
  /** 收到错误 */
  onError(handler: (streamId: number, message: string) => void): void
  /** 连接状态 */
  onState(handler: (state: 'connecting' | 'connected' | 'disconnected') => void): void
  /** 关掉 */
  close(): void
}

export const connectTerminalDaemon = (
  info: TerminalDaemonInfo,
  streamId: number,
): TerminalConnection
```

## 7. 依赖清单

### Rust（`apps/agentspace-terminald/Cargo.toml`）

```toml
portable-pty = "=0.9.0"     # 精确 pin —— 0.8 → 0.9 换过 Windows 后端
tokio = { version = "1", features = ["rt-multi-thread", "macros", "net", "io-util", "sync", "time"] }
tokio-tungstenite = "0.30"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

**不引入**：`tauri-plugin-pty`（0 反向依赖，且阻塞读）。

### 前端（`apps/AgentCompose/package.json`）

```
"@xterm/xterm": "6.0.0"          ← 精确 pin 稳定版
"@xterm/addon-fit": "0.11.0"
"@xterm/addon-unicode11": "0.9.0"
"@xterm/addon-canvas": "0.7.0"
```

**不用 beta**。**先不用 webgl**（起步 canvas）。

## 8. 验收标准

①做完的标志：

1. GUI 里能开一个终端，看到 shell 提示符
2. 能打字，命令执行，输出正常显示
3. **能跑一个 TUI 程序**（比如 `pi --version` 之后进 Pi 的 TUI），
   证明 `isatty` 成立、resize 生效
4. 关掉终端页再打开，能重连（或者明确提示需要重新开）
5. 中文输入法能正常输入（**这条要用户实测**）
6. daemon 崩溃后前端能提示并尝试重连
