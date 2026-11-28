/**
 * 内嵌浏览器（agent-browser）的桥接封装。
 *
 * 浏览器本体不是我们写的 —— **agent-browser 才是执行者**（vercel-labs，Apache-2.0）。
 * AgentSpace 只做三件事：
 *
 * 1. **转发命令** —— `browser_cmd` 把 `open` / `snapshot` / `click` … 交给它的 CLI；
 * 2. **看它** —— Rust 侧连 agent-browser 的 WebSocket 流，把视口帧推给前端；
 * 3. **回传人的输入** —— `browser_input` 把人的点击 / 键盘送回浏览器。
 *
 * 流协议本身在 Rust 侧（`src-tauri/src/browser.rs`）——
 * 前端直接连 WebSocket 会被 Origin 校验挡掉，所以前端只收事件、发命令。
 */
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

/** 浏览器总状态（对应 Rust 的 `BrowserStatus`）。 */
export interface BrowserStatus {
  /** 找到 agent-browser 了没 */
  installed: boolean
  /** 版本号，如 "agent-browser 0.45.0" */
  version: string | null
  /** 可执行文件绝对路径 */
  path: string | null
  /** 怎么找到的："PATH" | "npm" | "内置" */
  source: string | null
  /** Chrome for Testing 内核装没装 */
  engineReady: boolean
  /** 流服务器端口 */
  port: number | null
  /** 流连上了没 */
  connected: boolean
  /** 正在出帧没 */
  screencasting: boolean
  /** 当前 session 名 */
  session: string | null
}

/** 跑一条 agent-browser 命令的结果（对应 Rust 的 `BrowserCmdResult`）。 */
export interface BrowserCmdResult {
  /** 退出码是 0 吗 */
  ok: boolean
  /** 进程退出码 */
  code: number
  /** 标准输出 */
  stdout: string
  /** 标准错误 */
  stderr: string
}

/** 流的状态（对应 Rust 的 `StreamStatus`）。 */
export interface StreamStatus {
  /** 流服务器开着没 */
  enabled: boolean
  /** 流服务器端口 */
  port: number | null
  /** 连上了没 */
  connected: boolean
  /** 正在出帧没 */
  screencasting: boolean
  /** 浏览器视口宽（像素） */
  viewportWidth: number | null
  /** 浏览器视口高（像素） */
  viewportHeight: number | null
}

/** 帧的元信息 —— 视口的像素尺寸与滚动位置。 */
export interface BrowserFrameMetadata {
  /** 浏览器视口宽（像素） */
  deviceWidth: number
  /** 浏览器视口高（像素） */
  deviceHeight: number
  /** 横向滚动位置 */
  scrollOffsetX: number
  /** 纵向滚动位置 */
  scrollOffsetY: number
  /** 帧的时间戳 */
  timestamp: number
}

/** `browser:frame` 事件载荷 —— 一张 base64 JPEG。 */
export interface BrowserFrameEvent {
  type: 'frame'
  /** 帧序号 */
  seq: number
  /** base64 编码的 JPEG */
  data: string
  /** 视口元信息 */
  metadata: BrowserFrameMetadata
}

/** `browser:url` 事件载荷 —— 真实 URL。 */
export interface BrowserUrlEvent {
  type: 'url'
  /** 当前页面的真实地址 */
  url: string
  timestamp: number
}

/**
 * `browser:status` 事件载荷 —— 连接与出帧状态。
 *
 * 字段都是**可选**的 —— 载荷里没带的字段要保留旧值，
 * 不能拿 `!undefined` 当成「没连上」。
 */
export interface BrowserStatusEvent {
  type: 'status'
  /** 流连上了没 */
  connected?: boolean
  /** 正在出帧没 */
  screencasting?: boolean
  /** 浏览器视口宽（像素） */
  viewportWidth?: number | null
  /** 浏览器视口高（像素） */
  viewportHeight?: number | null
  /** 引擎名 */
  engine?: string
  /** 在录屏没 */
  recording?: boolean
}

/** 鼠标按钮 */
export type BrowserMouseButton = 'left' | 'middle' | 'right'

/** 鼠标事件类型 —— agent-browser 流协议的输入事件名。 */
export type BrowserMouseEventType = 'mousePressed' | 'mouseReleased' | 'mouseMoved' | 'mouseWheel'

/** 回传给浏览器的一次鼠标操作。 */
export interface BrowserMouseInput {
  /**
   * 事件类型 —— agent-browser 流协议里是 `input_mouse`。
   *
   * **不是 `mouse`** —— 名字对不上，daemon 会直接忽略这条输入。
   */
  type: 'input_mouse'
  /** 事件类型 */
  eventType: BrowserMouseEventType
  /** 页面坐标（CSS 像素） */
  x: number
  /** 页面坐标（CSS 像素） */
  y: number
  /** 按键 */
  button: BrowserMouseButton
  /** 连击次数 */
  clickCount: number
  /** 横向滚动量（滚轮才有） */
  deltaX?: number
  /** 纵向滚动量（滚轮才有） */
  deltaY?: number
}

/** 回传给浏览器的一次按键。 */
export interface BrowserKeyInput {
  /**
   * 事件类型 —— agent-browser 流协议里是 `input_keyboard`。
   *
   * 分三步：keyDown → char（逐字符）→ keyUp。
   */
  type: 'input_keyboard'
  /** 事件类型 */
  eventType: 'keyDown' | 'keyUp' | 'char'
  /** 按键名，如 "Enter" / "a" */
  key: string
  /** 物理键位码，如 "Enter" / "KeyA" */
  code?: string
  /** 输入的字符（char 事件才有；控制键用 "\r" 这类转义） */
  text?: string
  /** 修饰键位掩码：1=Alt 2=Ctrl 4=Meta 8=Shift */
  modifiers?: number
}

/** 回传给浏览器的输入事件。 */
export type BrowserInputEvent = BrowserMouseInput | BrowserKeyInput

/** Tauri 命令名 */
export const BROWSER_COMMANDS = {
  status: 'browser_status',
  cmd: 'browser_cmd',
  streamConnect: 'browser_stream_connect',
  streamDisconnect: 'browser_stream_disconnect',
  input: 'browser_input',
  engineReady: 'browser_engine_ready',
} as const

/** Tauri 事件名 */
export const BROWSER_EVENTS = {
  frame: 'browser:frame',
  url: 'browser:url',
  status: 'browser:status',
  disconnected: 'browser:disconnected',
} as const

/** 浏览器总状态 */
export const getBrowserStatus = (): Promise<BrowserStatus> =>
  invoke<BrowserStatus>(BROWSER_COMMANDS.status)

/**
 * 跑一条 agent-browser 命令。
 *
 * `args` 是参数数组（如 `['open', 'https://example.com']`）——
 * 刻意用数组而不是拼字符串，避免 URL 里的空格 / 引号出问题。
 */
export const runBrowserCmd = (args: string[]): Promise<BrowserCmdResult> =>
  invoke<BrowserCmdResult>(BROWSER_COMMANDS.cmd, { args })

/** 连上流，开始收帧 */
export const connectBrowserStream = (): Promise<StreamStatus> =>
  invoke<StreamStatus>(BROWSER_COMMANDS.streamConnect)

/** 断开流 */
export const disconnectBrowserStream = (): Promise<void> =>
  invoke<void>(BROWSER_COMMANDS.streamDisconnect)

/** 把人的点击 / 键盘回传给浏览器 */
export const sendBrowserInput = (event: BrowserInputEvent): Promise<void> =>
  invoke<void>(BROWSER_COMMANDS.input, { event })

/** Chrome for Testing 内核装没装 */
export const isBrowserEngineReady = (): Promise<boolean> =>
  invoke<boolean>(BROWSER_COMMANDS.engineReady)

/** 收到视口帧 */
export const onBrowserFrame = (
  handler: (payload: BrowserFrameEvent) => void,
): Promise<UnlistenFn> =>
  listen<BrowserFrameEvent>(BROWSER_EVENTS.frame, (event) => {
    handler(event.payload)
  })

/** 收到真实 URL */
export const onBrowserUrl = (handler: (payload: BrowserUrlEvent) => void): Promise<UnlistenFn> =>
  listen<BrowserUrlEvent>(BROWSER_EVENTS.url, (event) => {
    handler(event.payload)
  })

/** 收到流状态变化 */
export const onBrowserStatus = (
  handler: (payload: BrowserStatusEvent) => void,
): Promise<UnlistenFn> =>
  listen<BrowserStatusEvent>(BROWSER_EVENTS.status, (event) => {
    handler(event.payload)
  })

/** 流断了 */
export const onBrowserDisconnected = (handler: () => void): Promise<UnlistenFn> =>
  listen(BROWSER_EVENTS.disconnected, () => {
    handler()
  })
