/**
 * 终端 daemon 的前端封装。
 *
 * daemon 是**独立进程**（`agentspace-terminald`）—— 它不在 GUI 里，
 * 前端通过 WebSocket 连它，用一套二进制帧协议说话。
 *
 * # 帧格式以 Rust 侧为准
 *
 * 权威实现是 `apps/agentspace-terminald/src/protocol.rs`：
 * **16 字节头 + 载荷，全部大端**。本文件的编解码跟它一一对应，
 * 改这边之前先看那边。
 *
 * ```text
 *  0                   1                   2                   3
 *  0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
 * +---------------+---------------+-------------------------------+
 * |     magic      |      ver       |            opcode            |
 * +---------------+---------------+-------------------------------+
 * |                            length                             |
 * +---------------------------------------------------------------+
 * |                           streamId                            |
 * +---------------------------------------------------------------+
 * |                              seq                              |
 * +---------------------------------------------------------------+
 * ```
 *
 * - `magic` —— 固定 `0x74`（ASCII `'t'`）
 * - `ver` —— 协议版本，当前 `1`
 * - `length` —— 载荷字节数（不含头）
 * - `streamId` —— 终端流 id。**客户端自己定**，daemon 第一次见到就建会话
 * - `seq` —— 流内单调递增，从 `1` 开始
 */
import { invoke } from '@tauri-apps/api/core'

// ────────────────────────────── daemon ──────────────────────────────

/** daemon 的运行时信息（对应 `~/.agent-compose/terminals/daemon.json`）。 */
export interface TerminalDaemonInfo {
  /** daemon 进程 pid */
  pid: number
  /** 监听端口 —— daemon 自己挑的空闲端口 */
  port: number
  /** 连接令牌 —— 不带就断 */
  token: string
  /** daemon 版本 */
  version: string
  /** 启动时刻（毫秒时间戳） */
  startedAt: number
}

/** Tauri 命令名。 */
export const TERMINAL_COMMANDS = {
  daemonEnsure: 'terminal_daemon_ensure',
} as const

/**
 * 启 daemon（没在跑就起，在跑就返回现有的）。
 *
 * daemon **不随 GUI 启动** —— 只在这条命令被调用时才拉起来。
 */
export const ensureTerminalDaemon = (): Promise<TerminalDaemonInfo> =>
  invoke<TerminalDaemonInfo>(TERMINAL_COMMANDS.daemonEnsure)

// ────────────────────────────── 帧编解码 ──────────────────────────────

/** 帧头长度。 */
export const FRAME_HEADER_LEN = 16

/** magic 字节 —— ASCII `'t'`。 */
export const FRAME_MAGIC = 0x74

/** 协议版本。 */
export const FRAME_VERSION = 1

/** 单帧载荷上限（16 MB）—— 与 Rust 侧一致。 */
export const FRAME_MAX_PAYLOAD = 16 * 1024 * 1024

/** 帧的操作码。 */
export const FrameOpcode = {
  /** 终端输出（daemon → client）。 */
  Output: 1,
  /** 快照开始（daemon → client）。 */
  SnapshotStart: 2,
  /** 快照内容（daemon → client）。 */
  SnapshotChunk: 3,
  /** 快照结束（daemon → client）。 */
  SnapshotEnd: 4,
  /** 输入注入（client → daemon）。 */
  Input: 5,
  /** 尺寸变化（client → daemon）。 */
  Resize: 6,
  /** 流控回执（client → daemon）。 */
  Ack: 7,
  /** 错误（daemon → client）。 */
  Error: 8,
} as const

/** 操作码的取值联合。 */
export type FrameOpcodeValue = (typeof FrameOpcode)[keyof typeof FrameOpcode]

/** 解出来的一帧。 */
export type Frame =
  | {
      opcode: typeof FrameOpcode.Output
      streamId: number
      seq: number
      /** 输出字节 */
      bytes: Uint8Array
    }
  | {
      opcode: typeof FrameOpcode.SnapshotStart
      streamId: number
      seq: number
      /** 快照总字节数 */
      total: number
    }
  | {
      opcode: typeof FrameOpcode.SnapshotChunk
      streamId: number
      seq: number
      /** 快照内容 */
      bytes: Uint8Array
    }
  | { opcode: typeof FrameOpcode.SnapshotEnd; streamId: number; seq: number }
  | {
      opcode: typeof FrameOpcode.Input
      streamId: number
      seq: number
      /** 输入字节 */
      bytes: Uint8Array
    }
  | {
      opcode: typeof FrameOpcode.Resize
      streamId: number
      seq: number
      /** 列数 */
      cols: number
      /** 行数 */
      rows: number
    }
  | {
      opcode: typeof FrameOpcode.Ack
      streamId: number
      seq: number
      /** 已消费到的帧序号 */
      consumed: number
    }
  | {
      opcode: typeof FrameOpcode.Error
      streamId: number
      seq: number
      /** 错误信息 */
      message: string
    }

/**
 * 编码一帧。
 *
 * 头里四个多字节整数都是**大端**（`DataView` 的 `littleEndian` 传 `false`）。
 */
export const encodeFrame = (
  opcode: FrameOpcodeValue,
  streamId: number,
  seq: number,
  payload: Uint8Array,
): Uint8Array => {
  const out = new Uint8Array(FRAME_HEADER_LEN + payload.length)
  const view = new DataView(out.buffer)
  view.setUint8(0, FRAME_MAGIC)
  view.setUint8(1, FRAME_VERSION)
  view.setUint16(2, opcode, false)
  view.setUint32(4, payload.length, false)
  view.setUint32(8, streamId, false)
  view.setUint32(12, seq, false)
  out.set(payload, FRAME_HEADER_LEN)
  return out
}

/** 输入帧（client → daemon）。 */
export const encodeInputFrame = (streamId: number, seq: number, bytes: Uint8Array): Uint8Array =>
  encodeFrame(FrameOpcode.Input, streamId, seq, bytes)

/** 尺寸帧 —— 载荷是 `cols(u16) + rows(u16)`，大端。 */
export const encodeResizeFrame = (
  streamId: number,
  seq: number,
  cols: number,
  rows: number,
): Uint8Array => {
  const payload = new Uint8Array(4)
  const view = new DataView(payload.buffer)
  view.setUint16(0, cols, false)
  view.setUint16(2, rows, false)
  return encodeFrame(FrameOpcode.Resize, streamId, seq, payload)
}

/** 回执帧 —— 载荷是已消费到的帧序号（u32，大端）。 */
export const encodeAckFrame = (streamId: number, seq: number, consumed: number): Uint8Array => {
  const payload = new Uint8Array(4)
  const view = new DataView(payload.buffer)
  view.setUint32(0, consumed, false)
  return encodeFrame(FrameOpcode.Ack, streamId, seq, payload)
}

/**
 * 解一帧。
 *
 * - 数据不够 → 返回 `null`（等更多字节）
 * - 格式不对 → 抛错（协议错了，后面没法信）
 *
 * 返回值里的 `size` 是这一帧占用的字节数 —— 粘包时按它切。
 */
export const decodeFrame = (bytes: Uint8Array): { frame: Frame; size: number } | null => {
  if (bytes.length < FRAME_HEADER_LEN) return null
  if (bytes[0] !== FRAME_MAGIC) {
    throw new Error(`magic 不对：0x${bytes[0].toString(16)}`)
  }
  if (bytes[1] !== FRAME_VERSION) {
    throw new Error(`协议版本不对：${bytes[1]}`)
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const opcode = view.getUint16(2, false)
  const length = view.getUint32(4, false)
  if (length > FRAME_MAX_PAYLOAD) {
    throw new Error(`载荷太大：${length}`)
  }
  const streamId = view.getUint32(8, false)
  const seq = view.getUint32(12, false)
  if (bytes.length < FRAME_HEADER_LEN + length) return null
  const body = bytes.subarray(FRAME_HEADER_LEN, FRAME_HEADER_LEN + length)

  switch (opcode) {
    case FrameOpcode.Output:
      return {
        frame: { opcode, streamId, seq, bytes: body.slice() },
        size: FRAME_HEADER_LEN + length,
      }
    case FrameOpcode.SnapshotStart: {
      if (body.length !== 8) throw new Error('SnapshotStart 载荷长度不对')
      return {
        frame: { opcode, streamId, seq, total: Number(view.getBigUint64(FRAME_HEADER_LEN, false)) },
        size: FRAME_HEADER_LEN + length,
      }
    }
    case FrameOpcode.SnapshotChunk:
      return {
        frame: { opcode, streamId, seq, bytes: body.slice() },
        size: FRAME_HEADER_LEN + length,
      }
    case FrameOpcode.SnapshotEnd:
      return { frame: { opcode, streamId, seq }, size: FRAME_HEADER_LEN + length }
    case FrameOpcode.Input:
      return {
        frame: { opcode, streamId, seq, bytes: body.slice() },
        size: FRAME_HEADER_LEN + length,
      }
    case FrameOpcode.Resize: {
      if (body.length !== 4) throw new Error('Resize 载荷长度不对')
      return {
        frame: {
          opcode,
          streamId,
          seq,
          cols: view.getUint16(FRAME_HEADER_LEN, false),
          rows: view.getUint16(FRAME_HEADER_LEN + 2, false),
        },
        size: FRAME_HEADER_LEN + length,
      }
    }
    case FrameOpcode.Ack: {
      if (body.length !== 4) throw new Error('Ack 载荷长度不对')
      return {
        frame: { opcode, streamId, seq, consumed: view.getUint32(FRAME_HEADER_LEN, false) },
        size: FRAME_HEADER_LEN + length,
      }
    }
    case FrameOpcode.Error:
      return {
        frame: { opcode, streamId, seq, message: new TextDecoder().decode(body) },
        size: FRAME_HEADER_LEN + length,
      }
    default:
      throw new Error(`未知 opcode：${opcode}`)
  }
}

// ────────────────────────────── 连接 ──────────────────────────────

/** 连接状态。 */
export type TerminalConnectionState = 'connecting' | 'connected' | 'disconnected'

/** 收到输出时的回调。 */
export type TerminalOutputHandler = (streamId: number, bytes: Uint8Array, seq: number) => void

/** 收到错误时的回调。 */
export type TerminalErrorHandler = (streamId: number, message: string) => void

/** 连接状态变化时的回调。 */
export type TerminalStateHandler = (state: TerminalConnectionState) => void

/** 跟 daemon 的连接。 */
export interface TerminalConnection {
  /** 发输入（原始字节） */
  write(data: Uint8Array): void
  /** 改尺寸 */
  resize(cols: number, rows: number): void
  /** 确认消费到某个序号 */
  ack(seq: number): void
  /**
   * 收到输出。
   *
   * 第三个参数 `seq` 是这一帧的流内序号 —— **渲染完要回报 Ack 就得知道它**。
   * （协议文档 §6 的签名只写了两参，这里补上。）
   */
  onOutput(handler: TerminalOutputHandler): void
  /** 收到错误 */
  onError(handler: TerminalErrorHandler): void
  /** 连接状态 */
  onState(handler: TerminalStateHandler): void
  /** 关掉 */
  close(): void
}

/** 重连的起始退避（1 秒）。 */
const RECONNECT_BASE_MS = 1000

/** 重连的退避上限（30 秒）。 */
const RECONNECT_MAX_MS = 30_000

/**
 * 连 daemon，开一个新的终端流。
 *
 * `streamId` **就是终端 id**，由客户端分配 —— daemon 第一次见到这个 id
 * 就建对应的会话（起 shell），没有单独的 create 往返。
 *
 * 断线会自动重连（指数退避 1s → 2s → 4s → 8s … 封顶 30s）。
 * **重连后不重放旧输出** —— ①不做快照，历史输出就丢了。
 */
export const connectTerminalDaemon = (
  info: TerminalDaemonInfo,
  streamId: number,
): TerminalConnection => {
  const outputHandlers: TerminalOutputHandler[] = []
  const errorHandlers: TerminalErrorHandler[] = []
  const stateHandlers: TerminalStateHandler[] = []

  let socket: WebSocket | null = null
  /** 用户主动关掉了 —— 不再重连 */
  let closed = false
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null
  /** 已经重连过几轮（用来算退避） */
  let attempt = 0
  /** 客户端自己发的帧的序号 —— 从 1 开始递增 */
  let outSeq = 0
  let state: TerminalConnectionState = 'connecting'
  /** 粘包缓冲 —— 一条 WS 消息里可能有多帧，也可能半帧 */
  let buffer = new Uint8Array(0)
  /** 最近一次报的尺寸 —— 重连后要再报一遍 */
  let lastSize: { cols: number; rows: number } | null = null

  const setState = (next: TerminalConnectionState): void => {
    if (state === next) return
    state = next
    stateHandlers.forEach((handler) => handler(next))
  }

  /** 发一帧 —— 没连上就丢（重连后不补发）。 */
  const send = (frame: Uint8Array): void => {
    // readyState 1 = OPEN —— 直接比数字：测试里换掉了全局 WebSocket
    if (!socket || socket.readyState !== 1) return
    socket.send(frame)
  }

  /** 客户端帧的下一个序号。 */
  const nextSeq = (): number => {
    outSeq += 1
    return outSeq
  }

  /** 发尺寸帧。 */
  const sendResize = (cols: number, rows: number): void => {
    lastSize = { cols, rows }
    send(encodeResizeFrame(streamId, nextSeq(), cols, rows))
  }

  /** 发回执帧。 */
  const sendAck = (consumed: number): void => {
    send(encodeAckFrame(streamId, nextSeq(), consumed))
  }

  /** 按 opcode 分发。 */
  const dispatch = (frame: Frame): void => {
    switch (frame.opcode) {
      case FrameOpcode.Output:
        outputHandlers.forEach((handler) => handler(frame.streamId, frame.bytes, frame.seq))
        break
      case FrameOpcode.Error:
        errorHandlers.forEach((handler) => handler(frame.streamId, frame.message))
        break
      // 快照三个 opcode：①先不做快照，协议里留着，收到就忽略
      case FrameOpcode.SnapshotStart:
      case FrameOpcode.SnapshotChunk:
      case FrameOpcode.SnapshotEnd:
        break
      // daemon 不该发这三个 —— 忽略
      case FrameOpcode.Input:
      case FrameOpcode.Resize:
      case FrameOpcode.Ack:
        break
    }
  }

  /** 把一段字节塞进缓冲，能解出帧就解。 */
  const feed = (chunk: Uint8Array): void => {
    if (chunk.length === 0) return
    const merged = new Uint8Array(buffer.length + chunk.length)
    merged.set(buffer)
    merged.set(chunk, buffer.length)
    buffer = merged
    for (;;) {
      let decoded: { frame: Frame; size: number } | null
      try {
        decoded = decodeFrame(buffer)
      } catch {
        // 协议错了 —— 断开（daemon 那边也是这么处理的）
        buffer = new Uint8Array(0)
        socket?.close()
        return
      }
      if (!decoded) return
      buffer = buffer.subarray(decoded.size)
      dispatch(decoded.frame)
    }
  }

  /** 排一次重连 —— 指数退避，封顶 30 秒。 */
  function scheduleReconnect(): void {
    if (closed || reconnectTimer !== null) return
    const delay = Math.min(RECONNECT_BASE_MS * 2 ** attempt, RECONNECT_MAX_MS)
    attempt += 1
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null
      open()
    }, delay)
  }

  /** 开一条新连接。 */
  function open(): void {
    if (closed) return
    setState('connecting')
    const url = `ws://127.0.0.1:${info.port}/?token=${encodeURIComponent(info.token)}`
    const ws = new WebSocket(url)
    ws.binaryType = 'arraybuffer'
    socket = ws

    ws.onopen = () => {
      attempt = 0
      buffer = new Uint8Array(0)
      setState('connected')
      // **连上就报一次尺寸** —— daemon 靠客户端的第一帧建会话，
      // 不发这一帧就没有终端（连上了但一片空白）。
      //
      // 尺寸拿不到就用默认的 80×24：容器可能还没布局好（0 宽），
      // 量不出真实尺寸 —— 但会话得先建起来，量出来之后再改。
      const size = lastSize ?? { cols: 80, rows: 24 }
      sendResize(size.cols, size.rows)
    }

    ws.onmessage = (event: MessageEvent<unknown>) => {
      const data = event.data
      // daemon 连上后先发一条 hello（纯 JSON 文本消息）—— 不是帧协议的一部分
      if (typeof data === 'string') return
      if (data instanceof ArrayBuffer) {
        feed(new Uint8Array(data))
        return
      }
      if (ArrayBuffer.isView(data)) {
        feed(new Uint8Array(data.buffer, data.byteOffset, data.byteLength))
      }
    }

    // 错误之后 close 一定会来 —— 重连逻辑统一放在 onclose
    ws.onerror = () => {}

    ws.onclose = () => {
      if (socket === ws) socket = null
      if (closed) {
        setState('disconnected')
        return
      }
      setState('disconnected')
      scheduleReconnect()
    }
  }

  open()

  return {
    write(data: Uint8Array): void {
      send(encodeInputFrame(streamId, nextSeq(), data))
    },
    resize(cols: number, rows: number): void {
      sendResize(cols, rows)
    },
    ack(seq: number): void {
      sendAck(seq)
    },
    onOutput(handler: TerminalOutputHandler): void {
      outputHandlers.push(handler)
    },
    onError(handler: TerminalErrorHandler): void {
      errorHandlers.push(handler)
    },
    onState(handler: TerminalStateHandler): void {
      stateHandlers.push(handler)
      // 立刻报一次当前状态 —— 注册的时候可能已经连上了
      handler(state)
    },
    close(): void {
      closed = true
      if (reconnectTimer !== null) {
        clearTimeout(reconnectTimer)
        reconnectTimer = null
      }
      const ws = socket
      socket = null
      if (ws) {
        // 先摘掉回调 —— close() 不该触发重连
        ws.onopen = null
        ws.onmessage = null
        ws.onerror = null
        ws.onclose = null
        ws.close()
      }
      setState('disconnected')
    },
  }
}
