import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import TerminalView from '../views/TerminalView.vue'
import {
  connectTerminalDaemon,
  decodeFrame,
  encodeAckFrame,
  encodeFrame,
  encodeResizeFrame,
  FRAME_HEADER_LEN,
  FRAME_MAGIC,
  FRAME_VERSION,
  FrameOpcode,
  type TerminalDaemonInfo,
} from '@/api/terminal'

/**
 * 终端前端。
 *
 * 真跑起来要连一个 Rust 守护进程（`agentspace-terminald`），这里 mock 掉：
 *
 * - `@tauri-apps/api/core` 的 invoke —— 只回 daemon 的运行时信息；
 * - 全局 WebSocket —— 自己控制什么时候 open / 断 / 推帧；
 * - xterm.js 三个包 —— jsdom 里没有 canvas，量尺寸也没意义。
 *
 * 帧编解码是**真逻辑**，测试的就是它 —— 期望值照 Rust 侧
 * `apps/agentspace-terminald/src/protocol.rs` 的用例写。
 */
const invokeMock = vi.hoisted(() => vi.fn())

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}))

// ────────────────────────────── xterm 的假实现 ──────────────────────────────

/** 假 xterm 实例的形状 —— 测试要检查它 */
interface FakeTerminal {
  options: { disableStdin?: boolean }
  cols: number
  rows: number
  writes: Uint8Array[]
  disposed: boolean
  disposeThrows: boolean
  dataHandler: ((data: string) => void) | null
  focused: boolean
  /** 选区相关 —— 终端组件用来判「有选区就复制」 */
  hasSelectionValue: boolean
  selectionText: string
  pasted: string[]
  keyHandler: ((event: KeyboardEvent) => boolean) | null
  /** 鼠标跟踪模式 —— 'none' 时滚轮由终端自己接管 */
  modes: { mouseTrackingMode: 'none' | 'x10' | 'vt200' | 'drag' | 'any' }
  /** 当前缓冲区 —— 'alternate' 是备用屏幕（TUI 程序） */
  buffer: { active: { type: 'normal' | 'alternate' } }
  scrolled: number[]
}

/** 建出来的假 xterm 实例 */
const terminalInstances = vi.hoisted(() => [] as FakeTerminal[])

/** 剪贴板 —— 终端的粘贴 / 复制都走它 */
const readTextMock = vi.hoisted(() => vi.fn<() => Promise<string>>())
const writeTextMock = vi.hoisted(() => vi.fn<(text: string) => Promise<void>>())

vi.mock('@xterm/xterm', () => {
  class Terminal {
    options: { disableStdin?: boolean }
    cols = 80
    rows = 24
    writes: Uint8Array[] = []
    disposed = false
    dataHandler: ((data: string) => void) | null = null
    focused = false
    hasSelectionValue = false
    selectionText = ''
    pasted: string[] = []
    keyHandler: ((event: KeyboardEvent) => boolean) | null = null
    modes = { mouseTrackingMode: 'none' as 'none' | 'x10' | 'vt200' | 'drag' | 'any' }
    buffer = { active: { type: 'normal' as 'normal' | 'alternate' } }
    scrolled: number[] = []
    unicode = { activeVersion: '6', versions: ['6'], register: () => {} }

    constructor(options: { disableStdin?: boolean } = {}) {
      this.options = { ...options }
      terminalInstances.push(this as unknown as FakeTerminal)
    }

    loadAddon(addon: { activate: (terminal: unknown) => void }): void {
      addon.activate(this)
    }

    open(): void {}

    focus(): void {
      this.focused = true
    }

    onData(handler: (data: string) => void): { dispose: () => void } {
      this.dataHandler = handler
      return {
        dispose: () => {
          this.dataHandler = null
        },
      }
    }

    write(data: string | Uint8Array, callback?: () => void): void {
      this.writes.push(typeof data === 'string' ? new TextEncoder().encode(data) : data)
      callback?.()
    }

    // 选区 / 剪贴板 / 自定义按键 —— 终端组件用得到
    hasSelection(): boolean {
      return this.hasSelectionValue
    }

    getSelection(): string {
      return this.selectionText
    }

    paste(data: string): void {
      this.pasted.push(data)
      this.dataHandler?.(data)
    }

    attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean): void {
      this.keyHandler = handler
    }

    attachCustomWheelEventHandler(): void {}

    scrollLines(amount: number): void {
      this.scrolled.push(amount)
    }

    /** 模拟 dispose 抛错（不兼容的 addon 就会这样）。 */
    disposeThrows = false

    dispose(): void {
      if (this.disposeThrows) {
        throw new Error("Cannot read properties of undefined (reading 'onShowLinkUnderline')")
      }
      this.disposed = true
    }
  }
  return { Terminal }
})

vi.mock('@xterm/addon-fit', () => ({
  FitAddon: class {
    activate(): void {}
    fit(): void {}
    dispose(): void {}
  },
}))

vi.mock('@xterm/addon-unicode11', () => ({
  Unicode11Addon: class {
    activate(): void {}
    dispose(): void {}
  },
}))

vi.mock('@xterm/addon-canvas', () => ({
  CanvasAddon: class {
    activate(): void {}
    dispose(): void {}
  },
}))

// ────────────────────────────── WebSocket 的假实现 ──────────────────────────────

/** 假 WebSocket —— 测试自己控制它的生命周期 */
class MockWebSocket {
  /** 建出来的实例（按时间顺序） */
  static instances: MockWebSocket[] = []
  /** 连的地址 */
  url: string
  /** 0 = CONNECTING，1 = OPEN，3 = CLOSED */
  readyState = 0
  binaryType = 'blob'
  /** 发出去的帧 */
  sent: Array<ArrayBufferView | ArrayBuffer | string> = []
  /** 关过了没 */
  closed = false
  onopen: ((event: Event) => void) | null = null
  onmessage: ((event: MessageEvent) => void) | null = null
  onerror: ((event: Event) => void) | null = null
  onclose: ((event: CloseEvent) => void) | null = null

  constructor(url: string) {
    this.url = url
    MockWebSocket.instances.push(this)
  }

  send(data: ArrayBufferView | ArrayBuffer | string): void {
    this.sent.push(data)
  }

  close(): void {
    this.closed = true
    this.readyState = 3
  }

  /** 模拟「连上了」 */
  open(): void {
    this.readyState = 1
    this.onopen?.(new Event('open'))
  }

  /** 模拟服务端推了一帧 */
  deliver(bytes: Uint8Array): void {
    const copy = new Uint8Array(bytes.length)
    copy.set(bytes)
    this.onmessage?.({ data: copy.buffer } as MessageEvent)
  }

  /** 模拟「断了」 */
  drop(): void {
    this.readyState = 3
    this.onclose?.(new CloseEvent('close'))
  }
}

/** daemon 的运行时信息 */
const DAEMON: TerminalDaemonInfo = {
  pid: 4242,
  port: 54321,
  token: 'tok-123',
  version: '1.0.9',
  startedAt: 1796000000000,
}

// ────────────────────────────── 帧编解码 ──────────────────────────────

describe('帧编解码（对着 Rust 侧 protocol.rs 的用例写）', () => {
  /**
   * Rust 侧「帧能编码再解回来」那个用例的载荷：
   * `b"hello \xe4\xb8\x96\xe7\x95\x8c"` —— "hello " 6 字节 + "世界" 6 字节 = **12 字节**。
   */
  const RUST_OUTPUT_PAYLOAD = new Uint8Array([
    0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x20, 0xe4, 0xb8, 0x96, 0xe7, 0x95, 0x8c,
  ])

  it('Output 帧的字节跟 Rust 侧一致', () => {
    const bytes = encodeFrame(FrameOpcode.Output, 7, 42, RUST_OUTPUT_PAYLOAD)
    // 16 字节头 + 12 字节载荷
    expect(bytes.length).toBe(FRAME_HEADER_LEN + 12)
    expect(Array.from(bytes.subarray(0, 16))).toEqual([
      FRAME_MAGIC, // magic = 0x74
      FRAME_VERSION, // ver = 1
      0x00,
      0x01, // opcode = 1（Output），大端
      0x00,
      0x00,
      0x00,
      0x0c, // length = 12，大端
      0x00,
      0x00,
      0x00,
      0x07, // streamId = 7，大端
      0x00,
      0x00,
      0x00,
      0x2a, // seq = 42，大端
    ])
    expect(Array.from(bytes.subarray(FRAME_HEADER_LEN))).toEqual(Array.from(RUST_OUTPUT_PAYLOAD))
  })

  it('Resize 帧的载荷是四字节（cols, rows）', () => {
    const bytes = encodeResizeFrame(1, 1, 120, 40)
    expect(bytes.length).toBe(FRAME_HEADER_LEN + 4)
    expect(Array.from(bytes.subarray(FRAME_HEADER_LEN))).toEqual([0x00, 0x78, 0x00, 0x28])
  })

  it('Ack 帧带已消费的序号', () => {
    const bytes = encodeAckFrame(1, 1, 999)
    expect(bytes.length).toBe(FRAME_HEADER_LEN + 4)
    expect(Array.from(bytes.subarray(FRAME_HEADER_LEN))).toEqual([0x00, 0x00, 0x03, 0xe7])
  })

  it('解回来的帧跟编码前一样', () => {
    const bytes = encodeFrame(FrameOpcode.Output, 7, 42, RUST_OUTPUT_PAYLOAD)
    const decoded = decodeFrame(bytes)
    expect(decoded).not.toBeNull()
    expect(decoded?.size).toBe(bytes.length)
    expect(decoded?.frame).toEqual({
      opcode: FrameOpcode.Output,
      streamId: 7,
      seq: 42,
      bytes: RUST_OUTPUT_PAYLOAD,
    })
  })

  it('Resize 帧解回来还是 120×40', () => {
    const decoded = decodeFrame(encodeResizeFrame(1, 1, 120, 40))
    expect(decoded?.frame).toEqual({
      opcode: FrameOpcode.Resize,
      streamId: 1,
      seq: 1,
      cols: 120,
      rows: 40,
    })
  })

  it('Ack 帧解回来还是 999', () => {
    const decoded = decodeFrame(encodeAckFrame(1, 1, 999))
    expect(decoded?.frame).toEqual({
      opcode: FrameOpcode.Ack,
      streamId: 1,
      seq: 1,
      consumed: 999,
    })
  })

  it('数据不够时返回 null 而不是报错', () => {
    const bytes = encodeFrame(FrameOpcode.Output, 1, 1, new Uint8Array(100))
    // 半个头
    expect(decodeFrame(bytes.subarray(0, 8))).toBeNull()
    // 头完整但载荷不全
    expect(decodeFrame(bytes.subarray(0, FRAME_HEADER_LEN + 50))).toBeNull()
  })

  it('头部不对会报错', () => {
    const bytes = encodeFrame(FrameOpcode.Output, 1, 1, new Uint8Array(0))
    const badMagic = bytes.slice()
    badMagic[0] = 0xff
    expect(() => decodeFrame(badMagic)).toThrow()

    const badVersion = bytes.slice()
    badVersion[1] = 99
    expect(() => decodeFrame(badVersion)).toThrow()
  })

  it('未知 opcode 会报错', () => {
    const bytes = encodeFrame(FrameOpcode.Output, 1, 1, new Uint8Array(0))
    bytes[2] = 0
    bytes[3] = 99
    expect(() => decodeFrame(bytes)).toThrow()
  })
})

// ────────────────────────────── 连接 ──────────────────────────────

describe('跟 daemon 的连接', () => {
  beforeEach(() => {
    MockWebSocket.instances = []
    globalThis.WebSocket = MockWebSocket as unknown as typeof WebSocket
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it('连的是 127.0.0.1 的回环地址，token 放在 query 里', () => {
    connectTerminalDaemon(DAEMON, 1)
    expect(MockWebSocket.instances).toHaveLength(1)
    expect(MockWebSocket.instances[0].url).toBe('ws://127.0.0.1:54321/?token=tok-123')
  })

  it('Output 帧会分发给输出回调', () => {
    const connection = connectTerminalDaemon(DAEMON, 3)
    const socket = MockWebSocket.instances[0]
    socket.open()

    const received: Array<{ streamId: number; text: string; seq: number }> = []
    connection.onOutput((streamId, bytes, seq) => {
      received.push({ streamId, text: new TextDecoder().decode(bytes), seq })
    })

    socket.deliver(encodeFrame(FrameOpcode.Output, 3, 9, new TextEncoder().encode('hi')))

    expect(received).toEqual([{ streamId: 3, text: 'hi', seq: 9 }])
    connection.close()
  })

  it('快照三个 opcode 收到就忽略', () => {
    const connection = connectTerminalDaemon(DAEMON, 3)
    const socket = MockWebSocket.instances[0]
    socket.open()

    const received: unknown[] = []
    const errors: unknown[] = []
    connection.onOutput((streamId, bytes) => received.push([streamId, bytes]))
    connection.onError((streamId, message) => errors.push([streamId, message]))

    socket.deliver(encodeFrame(FrameOpcode.SnapshotStart, 3, 1, new Uint8Array(8)))
    socket.deliver(encodeFrame(FrameOpcode.SnapshotChunk, 3, 2, new TextEncoder().encode('x')))
    socket.deliver(encodeFrame(FrameOpcode.SnapshotEnd, 3, 3, new Uint8Array(0)))

    expect(received).toHaveLength(0)
    expect(errors).toHaveLength(0)
    connection.close()
  })

  it('Error 帧会分发给错误回调', () => {
    const connection = connectTerminalDaemon(DAEMON, 5)
    const socket = MockWebSocket.instances[0]
    socket.open()

    const errors: Array<{ streamId: number; message: string }> = []
    connection.onError((streamId, message) => errors.push({ streamId, message }))

    socket.deliver(encodeFrame(FrameOpcode.Error, 5, 1, new TextEncoder().encode('起不来')))

    expect(errors).toEqual([{ streamId: 5, message: '起不来' }])
    connection.close()
  })

  it('一条消息里有多帧时会拆开分', () => {
    const connection = connectTerminalDaemon(DAEMON, 2)
    const socket = MockWebSocket.instances[0]
    socket.open()

    const received: string[] = []
    connection.onOutput((_streamId, bytes) => received.push(new TextDecoder().decode(bytes)))

    const first = encodeFrame(FrameOpcode.Output, 2, 1, new TextEncoder().encode('a'))
    const second = encodeFrame(FrameOpcode.Output, 2, 2, new TextEncoder().encode('b'))
    const merged = new Uint8Array(first.length + second.length)
    merged.set(first)
    merged.set(second, first.length)
    socket.deliver(merged)

    expect(received).toEqual(['a', 'b'])
    connection.close()
  })

  it('断线后按指数退避重连（1s → 2s → 4s … 封顶 30s）', () => {
    vi.useFakeTimers()
    const connection = connectTerminalDaemon(DAEMON, 1)

    const expectReconnectAfter = (delayMs: number): void => {
      const before = MockWebSocket.instances.length
      MockWebSocket.instances[before - 1].drop()
      vi.advanceTimersByTime(delayMs - 1)
      expect(MockWebSocket.instances).toHaveLength(before)
      vi.advanceTimersByTime(1)
      expect(MockWebSocket.instances).toHaveLength(before + 1)
    }

    expectReconnectAfter(1000)
    expectReconnectAfter(2000)
    expectReconnectAfter(4000)
    expectReconnectAfter(8000)
    expectReconnectAfter(16000)
    // 32 秒封顶到 30 秒
    expectReconnectAfter(30000)

    connection.close()
  })

  it('重连成功后退避重新从 1 秒算', () => {
    vi.useFakeTimers()
    const connection = connectTerminalDaemon(DAEMON, 1)

    MockWebSocket.instances[0].drop()
    vi.advanceTimersByTime(1000)
    expect(MockWebSocket.instances).toHaveLength(2)

    // 这次连上了 —— 退避归零
    MockWebSocket.instances[1].open()
    MockWebSocket.instances[1].drop()
    vi.advanceTimersByTime(999)
    expect(MockWebSocket.instances).toHaveLength(2)
    vi.advanceTimersByTime(1)
    expect(MockWebSocket.instances).toHaveLength(3)

    connection.close()
  })

  it('close() 之后不再重连', () => {
    vi.useFakeTimers()
    const connection = connectTerminalDaemon(DAEMON, 1)
    const socket = MockWebSocket.instances[0]

    connection.close()

    expect(socket.closed).toBe(true)
    vi.advanceTimersByTime(60000)
    expect(MockWebSocket.instances).toHaveLength(1)
  })

  it('状态会从断开转到连接中', () => {
    vi.useFakeTimers()
    const connection = connectTerminalDaemon(DAEMON, 1)
    const states: string[] = []
    connection.onState((state) => states.push(state))

    expect(states).toEqual(['connecting'])
    MockWebSocket.instances[0].open()
    expect(states).toEqual(['connecting', 'connected'])
    MockWebSocket.instances[0].drop()
    expect(states).toEqual(['connecting', 'connected', 'disconnected'])
    vi.advanceTimersByTime(1000)
    expect(states).toEqual(['connecting', 'connected', 'disconnected', 'connecting'])

    connection.close()
  })
})

// ────────────────────────────── 页面 ──────────────────────────────

describe('终端页面', () => {
  const mounted: Array<{ unmount: () => void }> = []

  const mountView = async () => {
    invokeMock.mockResolvedValue(DAEMON)
    const wrapper = mount({
      components: { NMessageProvider, TerminalView },
      template: '<NMessageProvider><TerminalView /></NMessageProvider>',
    })
    mounted.push(wrapper)
    await flushPromises()
    await wrapper.vm.$nextTick()
    return wrapper
  }

  beforeEach(() => {
    MockWebSocket.instances = []
    terminalInstances.length = 0
    globalThis.WebSocket = MockWebSocket as unknown as typeof WebSocket
    invokeMock.mockReset()
    readTextMock.mockReset()
    writeTextMock.mockReset()
    readTextMock.mockResolvedValue('')
    writeTextMock.mockResolvedValue(undefined)
    vi.stubGlobal('navigator', {
      ...globalThis.navigator,
      clipboard: {
        readText: readTextMock,
        writeText: writeTextMock,
      },
    })
  })

  afterEach(() => {
    while (mounted.length) mounted.pop()?.unmount()
    vi.useRealTimers()
    vi.unstubAllGlobals()
  })

  it('空状态会给出引导', async () => {
    const wrapper = await mountView()
    expect(wrapper.text()).toContain('还没有终端')
    expect(wrapper.text()).toContain('新建终端')
  })

  it('新建终端的 streamId 递增且不复用', async () => {
    const wrapper = await mountView()

    const newButton = wrapper.findAll('button').find((button) => button.text().includes('新建终端'))
    expect(newButton).toBeTruthy()
    await newButton?.trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('终端 1')

    await newButton?.trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('终端 2')

    // 关掉 1 号 —— 它的 streamId 不再给别人用
    const firstTab = wrapper.findAll('.tab')[0]
    await firstTab.find('.tab-close').trigger('click')
    await flushPromises()
    expect(wrapper.text()).not.toContain('终端 1')

    await newButton?.trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('终端 3')
  })

  it('终端面板可见时才建连接，卸载时关掉', async () => {
    vi.useFakeTimers()
    const wrapper = await mountView()

    // 还没开终端 —— 没有 xterm 实例，也没有连接
    expect(terminalInstances).toHaveLength(0)
    expect(MockWebSocket.instances).toHaveLength(0)

    const newButton = wrapper.findAll('button').find((button) => button.text().includes('新建终端'))
    await newButton?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    // 建了连接
    expect(terminalInstances).toHaveLength(1)
    expect(MockWebSocket.instances).toHaveLength(1)
    const socket = MockWebSocket.instances[0]

    // 卸载 —— 连接关掉、重连定时器不留下
    const index = mounted.indexOf(wrapper)
    if (index >= 0) mounted.splice(index, 1)
    wrapper.unmount()
    expect(socket.closed).toBe(true)
    expect(vi.getTimerCount()).toBe(0)

    vi.advanceTimersByTime(60000)
    expect(MockWebSocket.instances).toHaveLength(1)
  })

  // ── 选区 / 剪贴板 ────────────────────────────────────────────
  //
  // 「鼠标选中复制」曾经变成「粘贴剪贴板并直接执行」——
  // 用户右键想拿走一段字，结果命令被跑了。

  /** 开一个终端并返回它的假 xterm 实例。 */
  const openTerminal = async (): Promise<{
    wrapper: Awaited<ReturnType<typeof mountView>>
    term: FakeTerminal
  }> => {
    const wrapper = await mountView()
    const newButton = wrapper.findAll('button').find((button) => button.text().includes('新建终端'))
    await newButton?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()
    return { wrapper, term: terminalInstances[terminalInstances.length - 1] }
  }

  /** 在终端上造一次鼠标事件。 */
  const fireOnHost = (wrapper: Awaited<ReturnType<typeof mountView>>, type: string): void => {
    const host = wrapper.find('.terminal-host')
    const event = new MouseEvent(type, { bubbles: true, cancelable: true })
    Object.defineProperty(event, 'target', { value: host.element })
    host.element.dispatchEvent(event)
  }

  /** 在终端上造一次滚轮。 */
  const fireWheel = (wrapper: Awaited<ReturnType<typeof mountView>>, deltaY: number): void => {
    const host = wrapper.find('.terminal-host')
    const event = new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY })
    Object.defineProperty(event, 'target', { value: host.element })
    host.element.dispatchEvent(event)
  }

  it('右键有选区时是复制，不是粘贴', async () => {
    const { wrapper, term } = await openTerminal()
    term.hasSelectionValue = true
    term.selectionText = 'SELECTED-TEXT'

    fireOnHost(wrapper, 'contextmenu')
    await flushPromises()

    // 写进剪贴板的是**选区**
    expect(writeTextMock).toHaveBeenCalledWith('SELECTED-TEXT')
    // 没有把剪贴板内容送进终端
    expect(term.pasted).toHaveLength(0)
  })

  it('右键没选区时是粘贴，而且不自动回车', async () => {
    const { wrapper, term } = await openTerminal()
    term.hasSelectionValue = false
    readTextMock.mockResolvedValue('PASTED-CONTENT')

    fireOnHost(wrapper, 'contextmenu')
    await flushPromises()

    expect(term.pasted).toEqual(['PASTED-CONTENT'])
    // **不能有回车** —— 粘贴不该执行命令
    expect(term.pasted[0]).not.toContain('\r')
  })

  it('Ctrl+C 有选区时复制，没选区时交给程序（中断信号）', async () => {
    const { term } = await openTerminal()

    // 有选区 —— 复制，不发给程序
    term.hasSelectionValue = true
    term.selectionText = 'COPY-ME'
    const withSelection = new KeyboardEvent('keydown', {
      key: 'c',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    expect(term.keyHandler?.(withSelection)).toBe(false)
    await flushPromises()
    expect(writeTextMock).toHaveBeenCalledWith('COPY-ME')
    expect(term.writes).toHaveLength(0)

    // 没选区 —— 放行，让 xterm 把 ^C 发给程序（中断）
    term.hasSelectionValue = false
    const withoutSelection = new KeyboardEvent('keydown', {
      key: 'c',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    expect(term.keyHandler?.(withoutSelection)).toBe(true)
  })

  it('卸载时就算 dispose 抛错也不能中断 —— 否则页面切不动', async () => {
    const wrapper = await mountView()
    const newButton = wrapper.findAll('button').find((button) => button.text().includes('新建终端'))
    await newButton?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    const term = terminalInstances[terminalInstances.length - 1]
    // 模拟不兼容的 addon：dispose 抛错
    term.disposeThrows = true

    // 卸载 —— **不能抛到外面**
    const index = mounted.indexOf(wrapper)
    if (index >= 0) mounted.splice(index, 1)
    expect(() => wrapper.unmount()).not.toThrow()

    // 后续清理还是要做 —— 连接得关掉
    expect(MockWebSocket.instances[MockWebSocket.instances.length - 1].closed).toBe(true)
  })

  it('Ctrl+V 交给 xterm 自己处理 —— 自己再实现一遍会粘三份', async () => {
    const { term } = await openTerminal()

    const event = new KeyboardEvent('keydown', {
      key: 'v',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    // 放行 —— xterm 监听辅助 textarea 的 paste 事件（实测只粘一份）
    expect(term.keyHandler?.(event)).toBe(true)
    expect(term.pasted).toHaveLength(0)
    expect(readTextMock).not.toHaveBeenCalled()
  })

  it('普通屏幕滚轮向上 = 看更早的内容', async () => {
    const { wrapper, term } = await openTerminal()
    term.buffer.active.type = 'normal'

    // deltaY < 0 = 滚轮向上
    fireWheel(wrapper, -120)
    await flushPromises()

    // `scrollLines` 正数 = 向下，负数 = 向上（xterm 自己就这么用：
    // scrollToBottom → 正数，scrollToTop → 负数）
    expect(term.scrolled).toEqual([-3])
  })

  it('普通屏幕滚轮向下 = 看更新的内容', async () => {
    const { wrapper, term } = await openTerminal()
    term.buffer.active.type = 'normal'

    fireWheel(wrapper, 120)
    await flushPromises()

    expect(term.scrolled).toEqual([3])
  })

  it('备用屏幕里滚轮发 PageUp / PageDown 给程序', async () => {
    const { wrapper, term } = await openTerminal()
    term.buffer.active.type = 'alternate'

    // 客户端只在连接 OPEN 时才发帧
    const socket = MockWebSocket.instances[MockWebSocket.instances.length - 1]
    socket.open()
    await flushPromises()

    fireWheel(wrapper, -120)
    await flushPromises()

    // PageUp = ESC[5~；不走 scrollLines
    expect(term.scrolled).toHaveLength(0)

    // 发出去的是 Input 帧（opcode 5）
    const payloads: string[] = []
    for (const raw of socket.sent) {
      const bytes =
        raw instanceof ArrayBuffer
          ? new Uint8Array(raw)
          : ArrayBuffer.isView(raw)
            ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength)
            : new Uint8Array()
      const decoded = decodeFrame(bytes)
      if (decoded && decoded.frame.opcode === FrameOpcode.Input) {
        // 帧体前面还带了一份 streamId + seq，载荷在它们后面
        payloads.push(new TextDecoder().decode(decoded.frame.bytes.subarray(8)))
      }
    }
    expect(payloads.join('')).toContain('\x1b[5~')
  })
})
