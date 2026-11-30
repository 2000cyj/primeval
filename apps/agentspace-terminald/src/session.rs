//! 终端会话 —— PTY 管理 + 滚动缓冲 + 流控（背压）。
//!
//! # 一个会话是什么
//!
//! 一个 PTY（Windows 上是 ConPTY）+ 一个 shell 进程 + 三个缓冲区：
//!
//! - **滚动缓冲**（256 KB 环形）—— 最近输出，留着以后做快照（②）
//! - **流控额度**（单流 512 KB / 总共 2 MB）—— 客户端没 ack 就不让它读太多
//! - **待确认批次** —— 记着哪些输出还没被客户端确认，ack 到了就把额度还回去
//!
//! # 背压为什么不丢数据
//!
//! 额度用完了就**不读 PTY** —— 数据留在操作系统的管道缓冲区里，
//! shell 那边写不动了就自己等着。**一个字节都不丢**。
//!
//! 读 PTY 是阻塞的，所以读循环放在 `spawn_blocking` 线程里 ——
//! 绝不能拿 async 任务去阻塞读（那会占死 runtime 的 worker）。

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use tokio::sync::mpsc;

use crate::protocol::{Frame, Opcode, Payload};

/// DSR —— 光标位置查询（`ESC[6n`）。
///
/// Windows 的 ConPTY 不回答它，得终端模拟器答。
/// PowerShell / cmd 启动时都会问一次 —— 不答就僵在那儿。
const DSR: &[u8] = b"\x1b[6n";

/// DSR 的回答 —— 光标在第一行第一列。
///
/// 没有屏幕状态可依，只能这么答。位置不对只影响光标相对移动。
const DSR_REPLY: &[u8] = b"\x1b[1;1R";

/// 在字节流里找 DSR 序列。
fn find_dsr(data: &[u8]) -> bool {
    data.windows(DSR.len()).any(|window| window == DSR)
}

/// 初始终端尺寸（80 列 × 24 行）。
///
/// 前端 mount 之后用 `addon-fit` 量到真实尺寸，再发 `Resize` 覆盖它。
pub const DEFAULT_COLS: u16 = 80;
/// 初始终端行数。
pub const DEFAULT_ROWS: u16 = 24;

/// 输出分批大小 —— 攒到这么多立刻发。
pub const FLUSH_SIZE: usize = 32 * 1024;

/// 输出分批超时 —— 攒了这么久就发（低延迟优先，别等攒满）。
pub const FLUSH_INTERVAL: Duration = Duration::from_millis(16);

/// 单流额度（512 KB）。
pub const STREAM_CREDIT: i64 = 512 * 1024;

/// 总额度（2 MB）。
pub const TOTAL_CREDIT: i64 = 2 * 1024 * 1024;

/// 滚动缓冲大小（256 KB）。
pub const SCROLLBACK_SIZE: usize = 256 * 1024;

/// 注入给 shell 的环境变量 —— 让脚本知道自己跑在 AgentSpace 的终端里。
pub const ENV_TERMINAL: &str = "AGENTSPACE_TERMINAL";
/// 注入给 shell 的环境变量 —— 终端流 id。
pub const ENV_TERMINAL_ID: &str = "AGENTSPACE_TERMINAL_ID";
/// 注入给 shell 的环境变量 —— shell 能力声明（`ready` = 会发就绪标记，`markers` = 会发 OSC 133）。
pub const ENV_SHELL_FEATURES: &str = "AGENTSPACE_SHELL_FEATURES";

/// 流控额度 —— 还能发多少字节。
///
/// 额度 ≤ 0 时读线程就**停下来不读 PTY** —— 数据留在管道里，不会丢。
pub struct Credit {
    /// 额度上限。
    limit: i64,
    /// 剩余额度（可能是负数 —— 说明发超了，等 ack 补回来）。
    remaining: Mutex<i64>,
    /// 额度回升时唤醒等着要的读线程。
    signal: Condvar,
}

impl Credit {
    /// 新建一份额度。
    pub fn new(limit: i64) -> Self {
        Self {
            limit,
            remaining: Mutex::new(limit),
            signal: Condvar::new(),
        }
    }

    /// 扣额度（发出去的时候）。
    pub fn consume(&self, bytes: usize) {
        let mut guard = self.remaining.lock().unwrap();
        *guard -= bytes as i64;
    }

    /// 还额度（客户端 ack 的时候）。
    pub fn restore(&self, bytes: usize) {
        {
            let mut guard = self.remaining.lock().unwrap();
            // 最多补到上限 —— 不能因为重复 ack 反而攒出超额额度。
            *guard = (*guard + bytes as i64).min(self.limit);
        }
        self.signal.notify_all();
    }

    /// 等额度 —— 返回时保证额度 > 0。
    ///
    /// 这就是**背压发生的地方**：额度用完了，读线程在这里睡着，
    /// PTY 里的数据没人取，shell 写不动就自己等着。
    pub fn wait_available(&self) {
        let mut guard = self.remaining.lock().unwrap();
        while *guard <= 0 {
            guard = self.signal.wait(guard).unwrap();
        }
    }

    /// 剩余额度。
    pub fn remaining(&self) -> i64 {
        *self.remaining.lock().unwrap()
    }
}

/// 已发出、还没被客户端确认的输出批次。
#[derive(Debug, Clone, Copy)]
struct PendingChunk {
    /// 帧序号。
    seq: u32,
    /// 这一批多少字节。
    bytes: usize,
}

/// 环形缓冲 —— 只留最近 N 字节，满了就丢最老的。
#[derive(Debug)]
pub struct RingBuffer {
    /// 固定容量的存储。
    data: Vec<u8>,
    /// 最老字节的位置。
    start: usize,
    /// 有效字节数。
    len: usize,
}

impl RingBuffer {
    /// 新建一个空缓冲。
    pub fn new(capacity: usize) -> Self {
        Self {
            data: vec![0u8; capacity],
            start: 0,
            len: 0,
        }
    }

    /// 追加 —— 满了就挤掉最老的。
    pub fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let capacity = self.data.len();
        if capacity == 0 {
            return;
        }
        if bytes.len() >= capacity {
            // 一批就装满整个缓冲 —— 只留最后一段。
            self.data.copy_from_slice(&bytes[bytes.len() - capacity..]);
            self.start = 0;
            self.len = capacity;
            return;
        }
        // 放不下就先丢最老的。
        let overflow = (self.len + bytes.len()).saturating_sub(capacity);
        if overflow > 0 {
            self.start = (self.start + overflow) % capacity;
            self.len -= overflow;
        }
        let mut written = 0;
        while written < bytes.len() {
            let position = (self.start + self.len) % capacity;
            let chunk = std::cmp::min(capacity - position, bytes.len() - written);
            self.data[position..position + chunk]
                .copy_from_slice(&bytes[written..written + chunk]);
            self.len += chunk;
            written += chunk;
        }
    }

    /// 取出全部内容（从最老到最新）。
    pub fn snapshot(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.len);
        let capacity = self.data.len();
        let mut taken = 0;
        while taken < self.len {
            let position = (self.start + taken) % capacity;
            let chunk = std::cmp::min(capacity - position, self.len - taken);
            out.extend_from_slice(&self.data[position..position + chunk]);
            taken += chunk;
        }
        out
    }

    /// 有效字节数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 缓冲是不是空的。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// 一个终端会话（一个 PTY + 一个 shell）。
pub struct Session {
    /// 终端流 id —— 客户端定的。
    pub stream_id: u32,
    /// PTY 主端 —— 改尺寸用它。
    master: Mutex<Box<dyn MasterPty + Send>>,
    /// PTY 写端 —— 输入走它。
    writer: Mutex<Box<dyn Write + Send>>,
    /// shell 子进程 —— 关会话时杀掉。
    child: Mutex<Box<dyn Child + Send + Sync>>,
    /// 输出往哪儿送（连接自己的通道）。
    output: mpsc::UnboundedSender<Frame>,
    /// 该流的额度。
    credit: Arc<Credit>,
    /// 所有流共用的额度。
    total: Arc<Credit>,
    /// 已发出、还没被确认的批次。
    pending: Mutex<VecDeque<PendingChunk>>,
    /// 下一个输出帧的序号（从 1 开始）。
    next_seq: AtomicU32,
    /// 滚动缓冲。
    scrollback: Mutex<RingBuffer>,
    /// 有没有客户端附着在这条流上。
    ///
    /// 决定 DSR（光标位置查询）谁来答 —— 见 [`Session::应答_dsr_询问`]。
    attached: AtomicBool,
}

impl Session {
    /// 起一个终端会话（开 PTY + 起 shell）。
    ///
    /// **阻塞** —— 调用方要放进 `spawn_blocking`。
    pub fn spawn(
        stream_id: u32,
        output: mpsc::UnboundedSender<Frame>,
        total: Arc<Credit>,
    ) -> Result<Arc<Self>, String> {
        let (shell, source) = find_shell().ok_or_else(|| {
            "没找到 shell —— Windows 上要装 PowerShell（pwsh.exe 或 powershell.exe）".to_string()
        })?;
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: DEFAULT_ROWS,
                cols: DEFAULT_COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("开 PTY 失败：{error}"))?;

        let mut command = CommandBuilder::new(&shell);
        command.env(ENV_TERMINAL, "1");
        command.env(ENV_TERMINAL_ID, stream_id.to_string());
        command.env(ENV_SHELL_FEATURES, "ready|markers");
        // **清掉 Windows Terminal 的标记** ——
        //
        // 程序看到 WT_SESSION 就以为自己在 Windows Terminal 里，
        // 于是用「Win32 输入模式」（ESC[?9001h）。
        // 那个模式指望**终端本身**把鼠标事件转成 VT 序列 ——
        // 而我们是 ConPTY，它不认识这个模式，鼠标事件直接被丢掉。
        //
        // 同一台机器上换个地方跑就点不动，最难查的就是这种。
        command.env_remove("WT_SESSION");
        command.env_remove("WT_PROFILE_ID");
        // 工作目录 = daemon 启动时的目录（①阶段客户端不能改）。
        if let Ok(cwd) = std::env::current_dir() {
            command.cwd(cwd);
        }

        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|error| format!("起 shell（{source}）失败：{error}"))?;
        // slave 必须放掉 —— 不然 PTY 永远不 EOF，shell 退出我们也发现不了。
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .map_err(|error| format!("拿 PTY 读端失败：{error}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|error| format!("拿 PTY 写端失败：{error}"))?;

        let session = Arc::new(Self {
            stream_id,
            master: Mutex::new(pair.master),
            writer: Mutex::new(writer),
            child: Mutex::new(child),
            output,
            credit: Arc::new(Credit::new(STREAM_CREDIT)),
            total,
            pending: Mutex::new(VecDeque::new()),
            next_seq: AtomicU32::new(1),
            scrollback: Mutex::new(RingBuffer::new(SCROLLBACK_SIZE)),
            // 会话总是因为客户端发帧才建的 —— 建的时候客户端就在。
            // 所以一开始就认为「有客户端附着」，DSR 交给前端的 xterm.js 答。
            attached: AtomicBool::new(true),
        });

        spawn_reader(session.clone(), reader);
        Ok(session)
    }

    /// 客户端有没有附着在这条流上。
    pub fn is_attached(&self) -> bool {
        self.attached.load(Ordering::Relaxed)
    }

    /// 标记客户端附着 / 离开。
    pub fn set_attached(&self, attached: bool) {
        self.attached.store(attached, Ordering::Relaxed);
    }

    /// shell 问「光标在哪」（DSR）时，要不要我们代答。
    ///
    /// # 为什么需要这个
    ///
    /// Windows 的 ConPTY **自己不回答 DSR**（`ESC[6n`）——
    /// 那是终端模拟器的活：收到询问，回一个 `ESC[<行>;<列>R`。
    ///
    /// 正常情况下前端是 xterm.js，它会答 —— 链路是：
    ///
    /// ```text
    /// PTY → daemon → WebSocket → xterm.js → 看到 ESC[6n → 自动回 ESC[1;1R
    ///                                                 → onData → Input 帧 → daemon → PTY
    /// ```
    ///
    /// 但**前端没连上的时候没人答** —— PowerShell / cmd 启动时都会问一次，
    /// 得不到回答就一直等，整个终端僵在启动阶段（实测：连提示符都不出来）。
    ///
    /// 终端要能活得比 GUI 长（见技术方案 §九），所以得有人兜底。
    ///
    /// # 谁来答
    ///
    /// - **有客户端附着** → 让 xterm.js 答（它知道真实光标位置，准）
    /// - **没有客户端附着** → daemon 代答（位置不准，但至少 shell 不僵）
    ///
    /// 代答的位置固定 `1;1` —— 没有屏幕状态可依。只影响光标相对移动，v1 接受。
    ///
    /// # 序列被拆开怎么办
    ///
    /// `ESC[6n` 可能被拆在两次读之间。`tail` 留住上一批的尾巴，拼上这一批再找。
    fn 应答_dsr_询问(&self, tail: &mut Vec<u8>, chunk: &[u8]) -> bool {
        // 有客户端在 —— 交给 xterm.js 答，位置才准。
        if self.is_attached() {
            return false;
        }
        let mut window = Vec::with_capacity(tail.len() + chunk.len());
        window.extend_from_slice(tail);
        window.extend_from_slice(chunk);
        let found = find_dsr(&window);
        // 留住尾巴：序列可能被拆开。
        let keep = window.len().saturating_sub(DSR.len() - 1);
        tail.clear();
        tail.extend_from_slice(&window[keep..]);
        if !found {
            return false;
        }
        // 回一个光标位置 —— 没有屏幕状态，只能说「在左上角」。
        let _ = self.write_input(DSR_REPLY);
        true
    }

    /// 写输入。
    ///
    /// **阻塞**（管道满的时候真的会卡）—— 调用方要放进 `spawn_blocking`。
    pub fn write_input(&self, bytes: &[u8]) -> Result<(), String> {
        let mut writer = self.writer.lock().unwrap();
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|error| format!("写终端失败：{error}"))
    }

    /// 改终端尺寸。
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        let master = self.master.lock().unwrap();
        master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("改终端尺寸失败：{error}"))
    }

    /// 客户端确认消费到某个序号 —— 把额度还回去。
    pub fn ack(&self, seq: u32) {
        let mut restored = 0usize;
        {
            let mut pending = self.pending.lock().unwrap();
            while let Some(front) = pending.front() {
                if front.seq <= seq {
                    restored += front.bytes;
                    pending.pop_front();
                } else {
                    break;
                }
            }
        }
        if restored > 0 {
            self.credit.restore(restored);
            self.total.restore(restored);
        }
    }

    /// 滚动缓冲里的内容（最近输出）。
    pub fn scrollback(&self) -> Vec<u8> {
        self.scrollback.lock().unwrap().snapshot()
    }

    /// 杀掉 shell —— 会话结束。
    pub fn kill(&self) {
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
    }

    /// 发一批输出。
    fn flush(&self, batch: &mut Vec<u8>) {
        if batch.is_empty() {
            return;
        }
        let bytes = std::mem::take(batch);
        // 先扣额度 —— 额度不够就等客户端 ack（背压，不是丢数据）。
        self.credit.consume(bytes.len());
        self.total.consume(bytes.len());
        // 记一笔 —— 等客户端 ack 到这个序号时把额度还回去。
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        self.pending.lock().unwrap().push_back(PendingChunk {
            seq,
            bytes: bytes.len(),
        });
        // 滚动缓冲。
        self.scrollback.lock().unwrap().push(&bytes);
        // 发出去。
        let frame = Frame {
            opcode: Opcode::Output,
            stream_id: self.stream_id,
            seq,
            payload: Payload::Output(bytes),
        };
        // 连接断了就发不出去 —— 那也没关系，会话马上会被收掉。
        let _ = self.output.send(frame);
    }

    /// 发一个错误帧。
    fn send_error(&self, message: String) {
        let frame = Frame {
            opcode: Opcode::Error,
            stream_id: self.stream_id,
            seq: 0,
            payload: Payload::Error(message),
        };
        let _ = self.output.send(frame);
    }
}

/// 读 PTY 的循环。
///
/// # 分两个线程（重要）
///
/// - **读线程** —— 只管阻塞读，读到就丢进通道
/// - **批处理线程** —— 收chunk、攒批、按**定时器** flush
///
/// 为什么要分开：flush 的定时检查不能放在读循环里。
///
/// 以前是 `read()` 阻塞、返回后再看「攒够 16ms 没」。可 `read()` 会**无限期阻塞** ——
/// shell 发了 4 字节 DSR（问光标位置）然后等着回复时，PTY 里就没新数据了，
/// `read()` 永远不返回，那 4 字节也就永远 flush 不出去。
///
/// 客户端看不到 DSR → 没人回答 → shell 一直等 → **整个终端僵在启动阶段**。
/// （实测：PowerShell 和 cmd 启动时都会问一次。）
///
/// 拆开之后，计时器独立走，攒到 16ms 就发出去，跟读线程醒不醒无关。
fn spawn_reader(session: Arc<Session>, mut reader: Box<dyn Read + Send>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

    // 读线程 —— 纯阻塞读，读到就丢进通道。
    // 额度判断要用 session，所以留一份 clone 给它（Arc 克隆很便宜）。
    let reader_session = session.clone();
    std::thread::spawn(move || {
        let mut buffer = [0u8; 16 * 1024];
        loop {
            // 背压：额度用完了就**不读** —— 数据留在 PTY 里，一个字节都不丢。
            // shell 写不动就自己等着，PTY 缓冲区满了它就阻塞。
            reader_session.credit.wait_available();
            reader_session.total.wait_available();
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    if tx.send(buffer[..count].to_vec()).is_err() {
                        break;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    reader_session.send_error(format!("读终端失败：{error}"));
                    break;
                }
            }
        }
        // 通道没了 —— 批处理那边会收尾。
    });

    // 批处理线程 —— 攒批 + 定时 flush。
    //
    // 用 `tokio::spawn`（async 任务）而不是 `spawn_blocking` ——
    // `select!` 只能在 async 块里用。
    // 运行时上下文是有的：`Session::spawn` 本来就是在 `spawn_blocking` 里跑的，
    // tokio 给阻塞线程也设了上下文。
    tokio::spawn(async move {
        let mut batch: Vec<u8> = Vec::with_capacity(FLUSH_SIZE);
        // DSR 可能被拆在两次读之间 —— 留住尾巴。
        let mut dsr_tail: Vec<u8> = Vec::new();
        // 鼠标模式规范化 —— 见 mouse.rs。
        let mut mouse = crate::mouse::MouseNormalizer::new();
        let mut ticker = tokio::time::interval(FLUSH_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                chunk = rx.recv() => {
                    let Some(chunk) = chunk else { break };
                    // 鼠标模式先规范化 —— 后面的字节才是真正的程序输出。
                    let normalized = mouse.process(&chunk);
                    batch.extend_from_slice(&normalized);
                    // shell 问「光标在哪」—— 没人答它就一直等。
                    session.应答_dsr_询问(&mut dsr_tail, &chunk);
                    if batch.len() >= FLUSH_SIZE {
                        session.flush(&mut batch);
                    }
                }
                _ = ticker.tick() => {
                    // 定时 flush —— 不等读线程。
                    if !batch.is_empty() {
                        // 程序开了鼠标却没开 SGR —— 补上。
                        if let Some(extra) = mouse.finish() {
                            batch.extend_from_slice(&extra);
                        }
                        session.flush(&mut batch);
                    }
                }
            }
        }
        // 收尾 —— 把剩下的发出去。
        if let Some(extra) = mouse.finish() {
            batch.extend_from_slice(&extra);
        }
        session.flush(&mut batch);
    });
}

/// 所有终端会话。
pub struct SessionManager {
    /// 流 id → 会话。
    sessions: Mutex<HashMap<u32, Arc<Session>>>,
    /// 所有流共用的额度。
    total: Arc<Credit>,
}

impl SessionManager {
    /// 新建一个会话管理器。
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            total: Arc::new(Credit::new(TOTAL_CREDIT)),
        }
    }

    /// 拿会话；没有就建一个。
    ///
    /// 返回 `(会话, 是不是这次新建的)`。
    /// **阻塞**（起 shell 是阻塞操作）—— 调用方要放进 `spawn_blocking`。
    pub fn ensure(
        &self,
        stream_id: u32,
        output: mpsc::UnboundedSender<Frame>,
    ) -> Result<(Arc<Session>, bool), String> {
        if let Some(session) = self.get(stream_id) {
            return Ok((session, false));
        }
        let session = Session::spawn(stream_id, output, self.total.clone())?;
        let mut sessions = self.sessions.lock().unwrap();
        // 别人抢先建了 —— 用他的。
        if let Some(existing) = sessions.get(&stream_id) {
            return Ok((existing.clone(), false));
        }
        sessions.insert(stream_id, session.clone());
        Ok((session, true))
    }

    /// 拿会话。
    pub fn get(&self, stream_id: u32) -> Option<Arc<Session>> {
        self.sessions.lock().unwrap().get(&stream_id).cloned()
    }

    /// 关掉一个会话（杀 shell + 从表里摘掉）。
    pub fn close(&self, stream_id: u32) {
        let session = self.sessions.lock().unwrap().remove(&stream_id);
        if let Some(session) = session {
            session.kill();
        }
    }

    /// 全关（daemon 退出时）。
    pub fn close_all(&self) {
        let sessions: Vec<Arc<Session>> = self.sessions.lock().unwrap().drain().map(|(_, s)| s).collect();
        for session in sessions {
            session.kill();
        }
    }

    /// 现在有几个会话。
    pub fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }

    /// 一个会话都没有。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 找 shell —— 返回 `(路径, 来源)`。
///
/// Windows：先 `pwsh.exe`（PowerShell 7），没有再 `powershell.exe`（5.1）。
/// 其它：`$SHELL`，再 `/bin/bash`。
pub fn find_shell() -> Option<(PathBuf, &'static str)> {
    #[cfg(windows)]
    {
        for name in ["pwsh.exe", "powershell.exe"] {
            if let Some(path) = find_in_path(name) {
                return Some((path, name));
            }
        }
        // PATH 里没有 —— 找几个常见安装位置。
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            candidates.push(
                PathBuf::from(program_files)
                    .join("PowerShell")
                    .join("7")
                    .join("pwsh.exe"),
            );
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(local_app_data)
                    .join("Microsoft")
                    .join("WindowsApps")
                    .join("pwsh.exe"),
            );
        }
        if let Some(system_root) = std::env::var_os("SystemRoot") {
            candidates.push(
                PathBuf::from(system_root)
                    .join("System32")
                    .join("WindowsPowerShell")
                    .join("v1.0")
                    .join("powershell.exe"),
            );
        }
        return candidates
            .into_iter()
            .find(|path| path.is_file())
            .map(|path| (path, "系统目录"));
    }
    #[cfg(not(windows))]
    {
        if let Some(shell) = std::env::var_os("SHELL") {
            let path = PathBuf::from(shell);
            if path.is_file() {
                return Some((path, "$SHELL"));
            }
        }
        let path = PathBuf::from("/bin/bash");
        if path.is_file() {
            return Some((path, "/bin/bash"));
        }
        None
    }
}

/// 在 PATH 上找一个可执行文件。
fn find_in_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 环形缓冲满了丢最老的() {
        let mut buffer = RingBuffer::new(8);
        buffer.push(b"abcd");
        assert_eq!(buffer.snapshot(), b"abcd");
        buffer.push(b"efgh");
        assert_eq!(buffer.snapshot(), b"abcdefgh");
        // 再来 4 个 —— 最老的 4 个被挤掉
        buffer.push(b"ijkl");
        assert_eq!(buffer.snapshot(), b"efghijkl");
        assert_eq!(buffer.len(), 8);
    }

    #[test]
    fn 环形缓冲一批比容量还大时留最后一段() {
        let mut buffer = RingBuffer::new(4);
        buffer.push(b"abcdefgh");
        assert_eq!(buffer.snapshot(), b"efgh");
    }

    #[test]
    fn 额度扣了还回来() {
        let credit = Credit::new(100);
        credit.consume(40);
        assert_eq!(credit.remaining(), 60);
        credit.restore(40);
        assert_eq!(credit.remaining(), 100);
        // 重复 ack 也不能攒出超额额度
        credit.restore(40);
        assert_eq!(credit.remaining(), 100);
    }

    #[test]
    fn 额度用完会等着() {
        use std::sync::Arc;
        let credit = Arc::new(Credit::new(100));
        credit.consume(100);
        let clone = credit.clone();
        let handle = std::thread::spawn(move || {
            clone.wait_available();
            true
        });
        std::thread::sleep(Duration::from_millis(50));
        // 还没额度 —— 线程应该还堵着
        assert!(!handle.is_finished());
        credit.restore(100);
        assert!(handle.join().unwrap());
    }
}
