<script setup lang="ts">
/**
 * 单个终端。
 *
 * 一个 xterm.js 实例 + 一条到 daemon 的 WebSocket 连接。
 *
 * # 懒创建
 *
 * **组件挂载时不建连接、不建 xterm 实例** —— 等这个标签第一次真正可见
 * （或者用户点了它）才建。
 *
 * 原因：xterm.js#6208 —— 隐藏的终端每次滚动都要重渲染整行，
 * 一堆还没打开过的终端会把 CPU 和内存吃光。
 *
 * # 不可见时
 *
 * **不销毁实例**，只是：
 *
 * - `term.options.disableStdin = true`（别再收键盘）
 * - 收到的输出**攒着**（`pending`），等可见了再写进 xterm
 *
 * 攒着的时候**不回 Ack** —— daemon 的额度用完就会暂停读 PTY。
 * 这是协议设计的背压：**不丢数据**，代价是不可见时终端会「堵住」。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { NIcon } from 'naive-ui'
import { TriangleAlert } from 'lucide-vue-next'
import { Terminal, type IDisposable } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import { Unicode11Addon } from '@xterm/addon-unicode11'
import '@xterm/xterm/css/xterm.css'
import {
  connectTerminalDaemon,
  type TerminalConnection,
  type TerminalConnectionState,
  type TerminalDaemonInfo,
} from '@/api/terminal'

const props = defineProps<{
  /** 这个终端的流 id —— daemon 第一次见到就建会话 */
  streamId: number
  /** daemon 的运行时信息 —— 还没拿到之前不建连接 */
  daemon: TerminalDaemonInfo | null
  /** 这个标签是不是当前显示的那个 */
  active: boolean
  /**
   * 页面是不是可见（当前是不是终端页）。
   *
   * 跟 `active` 是两回事：
   *
   * - `active` —— **标签**是不是选中的。决定输出往哪儿写。
   * - `visible` —— **页面**是不是当前页。决定要不要抢键盘。
   *
   * 切到别的页面时：输出照收（终端还在跑，内容不能丢），
   * 但**不能抢键盘** —— 不然用户在别处打字就打到终端里去了。
   */
  visible?: boolean
}>()

const emit = defineEmits<{
  /** 出错了 —— 交给上层提示 */
  (event: 'error', message: string): void
}>()

// ────────────────────────────── 状态 ──────────────────────────────

/** 终端容器元素 */
const hostRef = ref<HTMLDivElement | null>(null)
/** 连接状态 */
const connectionState = ref<TerminalConnectionState>('connecting')
/** 已经激活过了（xterm 实例建起来了） */
const activated = ref(false)

/** xterm 实例 —— 不是响应式数据 */
let term: Terminal | null = null
/** 量尺寸的 addon */
let fitAddon: FitAddon | null = null
/** 到 daemon 的连接 */
let connection: TerminalConnection | null = null
/** 键盘输入的监听句柄 */
let dataDisposable: IDisposable | null = null
/** 容器尺寸监听 */
let resizeObserver: ResizeObserver | null = null
/** 滚轮监听器 —— 我们接管滚轮，不让它变成按键 */
let wheelListener: MouseEventListener<WheelEvent> | null = null
/** 右键粘贴 / 复制的监听器。 */
let contextListener: MouseEventListener | null = null
/** 中键粘贴的监听器。 */
let auxListener: MouseEventListener | null = null
/** 看不见时攒下的输出 —— 等可见了再写进 xterm */
let pending: Array<{ bytes: Uint8Array; seq: number }> = []
/** 组件卸载了没 */
let disposed = false

/**
 * 鼠标事件监听器 —— 拆出来是为了能干净地卸掉。
 *
 * 用**捕获阶段**（`capture: true`）：xterm 自己的处理也在冒泡阶段，
 * 捕获阶段先拿到，才能在它之前 `preventDefault`。
 */
class MouseEventListener<E extends MouseEvent = MouseEvent> {
  private readonly type: string
  private readonly handler: (event: E) => void
  private target: HTMLElement | null = null

  constructor(type: string, handler: (event: E) => void) {
    this.type = type
    this.handler = handler
  }

  attach(target: HTMLElement): void {
    this.detach()
    this.target = target
    target.addEventListener(this.type, this.handler as EventListener, {
      capture: true,
      // 滚轮要 preventDefault —— 不能是 passive
      passive: false,
    })
  }

  detach(): void {
    this.target?.removeEventListener(this.type, this.handler as EventListener, true)
    this.target = null
  }
}

/** PageUp —— 终端标准序列（CSI 5 ~）。 */
const PAGE_UP = '\x1b[5~'

/** PageDown —— 终端标准序列（CSI 6 ~）。 */
const PAGE_DOWN = '\x1b[6~'

/** 把文本送进终端（当作用户输入）。 */
const writeToTerminal = (text: string): void => {
  if (!text) return
  connection?.write(new TextEncoder().encode(text))
}

/**
 * 读剪贴板并粘贴。
 *
 * **不自动回车** —— 粘贴就是粘贴。
 * 之前这里给单行文本追加了 `\r`，结果用户右键想「复制选中的字」，
 * 变成「粘贴剪贴板内容并直接执行」—— 那是能误操作命令的。
 *
 * 用 xterm 的 `paste()` 而不是直接写字节 —— 它会处理 bracketed paste
 * 协议（程序开了 bracketed paste 时要包 OSC 52 序列）。
 */
const pasteFromClipboard = async (): Promise<void> => {
  const instance = term
  if (!instance) return
  try {
    const text = await navigator.clipboard.readText()
    if (!text) return
    instance.paste(text)
  } catch {
    // 剪贴板读不了（没焦点 / 没权限）—— 不打扰用户
  }
}

/**
 * 把当前选区复制到剪贴板。
 *
 * @returns 复制成功返回 true。
 */
const copySelection = async (): Promise<boolean> => {
  const instance = term
  if (!instance || !instance.hasSelection()) return false
  const text = instance.getSelection()
  if (!text) return false
  try {
    await navigator.clipboard.writeText(text)
    return true
  } catch {
    return false
  }
}

/** 顶上的横幅 —— 断开时显示 */
const bannerText = computed(() => {
  if (connectionState.value === 'connected') return ''
  if (connectionState.value === 'connecting') return '连接中…'
  return '连接已断开，重连中…'
})

// ────────────────────────────── xterm ──────────────────────────────

/**
 * 终端配色。
 *
 * 跟应用整体一致 —— **无彩石墨**：底色是 `--c-surface`，
 * 文字是 `--c-text`，ANSI 十六色里只有红 / 绿 / 黄这三个语义色，
 * 其余全用中性灰。
 *
 * xterm 的主题要的是**颜色值**（canvas 的 fillStyle），不能用 CSS 变量，
 * 所以这里写的是 style.css 里那几个变量的字面值。
 */
const THEME = {
  background: '#ffffff',
  foreground: '#1c1c1a',
  cursor: '#1c1c1a',
  cursorAccent: '#ffffff',
  selectionBackground: 'rgba(47, 47, 45, 0.18)',
  black: '#1c1c1a',
  red: '#b42318',
  green: '#2f7d5d',
  yellow: '#a16207',
  blue: '#2f2f2d',
  magenta: '#5c5c58',
  cyan: '#5c5c58',
  white: '#93938d',
  brightBlack: '#5c5c58',
  brightRed: '#b42318',
  brightGreen: '#2f7d5d',
  brightYellow: '#a16207',
  brightBlue: '#2f2f2d',
  brightMagenta: '#5c5c58',
  brightCyan: '#5c5c58',
  brightWhite: '#1c1c1a',
}

/** 报错信息 */
const describe = (error: unknown): string =>
  error instanceof Error ? error.message : String(error)

/** 建 xterm 实例（只建一次）。 */
const createTerminal = (host: HTMLElement): void => {
  const instance = new Terminal({
    fontFamily: "'Cascadia Mono', Consolas, 'SFMono-Regular', 'Liberation Mono', monospace",
    fontSize: 13,
    lineHeight: 1.2,
    cursorBlink: true,
    scrollback: 5000,
    allowProposedApi: true,
    theme: THEME,
  })

  const fit = new FitAddon()
  const unicode11 = new Unicode11Addon()
  instance.loadAddon(fit)
  instance.loadAddon(unicode11)
  // 字宽表 —— 中文 / emoji 的列宽才算得对
  instance.unicode.activeVersion = '11'
  //
  // **不用 canvas 渲染器。**
  //
  // `@xterm/addon-canvas@0.7.0` 的 peerDependency 是 `@xterm/xterm@^5.0.0`，
  // 我们用的是 xterm 6 —— 它内部还按 xterm 5 的字段名取东西
  // （`i.linkifier`，xterm 6 改名成 `_linkifier2`），而且会
  // `setRenderer()` 把 xterm 自己的 DOM renderer 顶掉。
  //
  // 后果：xterm 内部状态坏了 —— **卸载时报错**
  // （`Cannot read properties of undefined (reading 'onShowLinkUnderline')`），
  // 卸载流程中断 → **页面切不动**（终端 ↔ 浏览器菜单点了没反应）。
  //
  // xterm 6 自带的 DOM renderer 够用 —— 能用比好看重要。
  instance.open(host)

  term = instance
  fitAddon = fit

  // 键盘输入 → UTF-8 字节 → Input 帧
  dataDisposable = instance.onData((data) => {
    connection?.write(new TextEncoder().encode(data))
  })

  // 容器尺寸变了 → 量尺寸 → Resize 帧
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(() => {
      applyFit()
    })
    resizeObserver.observe(host)
  }

  // ── 滚轮自己接管 ──
  //
  // # 为什么不能交给 xterm 默认行为
  //
  // xterm 有个「alternate scroll」：程序在**备用屏幕**里、且没开鼠标跟踪时，
  // 它把滚轮转成**上下箭头**发给程序（实测：`ESC[A` / `ESC[B`）。
  //
  // Pi 就是这种：它进备用屏幕（`ESC[?1049h`），但**不开**鼠标跟踪
  // （`options.mouse ?? false`，没有对外的开关）。
  //
  // 结果：滚轮 → 上箭头 → Pi 的输入框翻历史 —— **翻的是输入历史，不是内容**。
  // 用户想往上翻对话，看到的却是输入框的「记忆」。
  //
  // # 我们要的行为
  //
  // - 程序开了鼠标跟踪 → 交给 xterm（它会转成 SGR 鼠标事件发给程序）
  // - 程序没开 + 在**备用屏幕** → 发 PageUp / PageDown 给程序。
  //   Pi 的键位是这么定的：
  //   `"tui.altScreen.pageUp": { defaultKeys: "pageUp", description: "Scroll viewport up one page" }`
  //   而上下箭头它绑给了**输入框历史** —— 所以不能用箭头。
  //   PageUp / PageDown 也是 TUI 的通用约定（iTerm2 的
  //   「Send Page Up/Down for alternate scroll」就是这个）。
  // - 程序没开 + 在**普通屏幕** → 滚终端自己的历史（shell 的输出就该在终端里滚）
  wheelListener = new MouseEventListener('wheel', (event: WheelEvent) => {
    const instance = term
    if (!instance || disposed) return
    // 程序开了鼠标跟踪 —— 交给 xterm（它会转成 SGR 鼠标事件发给程序）。
    //
    // **注意** `modes.mouseTrackingMode` 是**字符串**不是布尔：
    // 'none' | 'x10' | 'vt200' | 'drag' | 'any'。
    // 写成 `if (modes.mouseTrackingMode)` 的话 'none' 也是真值 ——
    // 判断永远成立，处理器每次都提前返回，滚轮还是变成箭头。
    if (instance.modes.mouseTrackingMode !== 'none') return
    event.preventDefault()
    event.stopPropagation()
    // deltaY 是像素，一格约 40px（跟 xterm 的行高接近）
    const lines = Math.max(1, Math.round(Math.abs(event.deltaY) / 40))
    // deltaY > 0 = 滚轮**向下**（看更新的内容）
    const down = event.deltaY > 0
    if (instance.buffer.active.type === 'alternate') {
      // 备用屏幕 —— 程序自己管滚动，发 PageUp / PageDown
      const sequence = down ? PAGE_DOWN : PAGE_UP
      writeToTerminal(sequence.repeat(lines))
      return
    }
    // 普通屏幕 —— 滚终端自己的历史。
    //
    // **`scrollLines` 的方向**：正数 = 向下（朝最新），负数 = 向上（朝历史）。
    // 证据：xterm 自己就是这么用的 ——
    //   `scrollToBottom()` → `scrollLines(buffer.ybase - buffer.ydisp)`（正数）
    //   `scrollToTop()`    → `scrollLines(-buffer.ydisp)`（负数）
    //
    // 滚轮向下 → 看更新的 → 往下 → 正数。
    instance.scrollLines(down ? lines : -lines)
  })
  wheelListener.attach(host)

  // ── 右键 / 中键 ──
  //
  // 应用的右键菜单被拦了（见 useBrowserFeatures），终端自己接管：
  //
  // - **有选区** → 复制选区（用户是想把这段字拿走）
  // - **无选区** → 粘贴剪贴板（Windows Terminal / iTerm2 的习惯）
  // - **中键** → 一直是粘贴的老传统
  //
  // **粘贴就是粘贴** —— 不自动回车。
  // 之前给单行文本追加了 `\r`，结果右键复制选区变成了「粘贴并执行」，
  // 那是要误操作命令的。
  const handlePasteGesture = (event: MouseEvent): void => {
    const instance = term
    if (!instance || disposed) return
    // 程序开了鼠标跟踪 —— 那时鼠标是给程序用的，别抢。
    if (instance.modes.mouseTrackingMode !== 'none') return
    event.preventDefault()
    event.stopPropagation()
    if (instance.hasSelection()) {
      void copySelection()
      return
    }
    void pasteFromClipboard()
  }

  contextListener = new MouseEventListener('contextmenu', handlePasteGesture)
  contextListener.attach(host)

  auxListener = new MouseEventListener('auxclick', (event: MouseEvent) => {
    // 只有中键才是粘贴；左右键别管。
    if (event.button !== 1) return
    handlePasteGesture(event)
  })
  auxListener.attach(host)

  // ── 键盘：复制 ──
  //
  // **Ctrl+V 不接管** —— xterm 自带：它监听辅助 textarea 的 paste 事件，
  // 浏览器把剪贴板内容交给它（实测在 WebView2 里正常，而且**只粘一份**）。
  //
  // 自己再实现一遍会**粘三份**：我的实现 + xterm 的 paste 事件 +
  // 程序（PowerShell 的 PSReadLine）收到的 ^V。
  //
  // **Ctrl+C 要管** —— xterm 只认「程序请求复制」，
  // 用户自己用鼠标选中的字，程序是拿不到的。
  //
  // 有选区 → 复制；没选区 → **交给程序**（Ctrl+C 在终端里是中断信号，
  // 抢了就没法中断正在跑的命令了）。
  instance.attachCustomKeyEventHandler((event: KeyboardEvent): boolean => {
    const key = event.key.toLowerCase()
    if (event.ctrlKey && !event.altKey && !event.metaKey) {
      if (key === 'c' && instance.hasSelection()) {
        event.preventDefault()
        void copySelection()
        // 不发给程序 —— 否则会中断正在跑的命令
        return false
      }
    }
    return true
  })
}

/**
 * 量尺寸并报给 daemon。
 *
 * 量不出来（容器还是 0 宽）就跳过 —— 下次 resize 再说。
 */
const applyFit = (): void => {
  const instance = term
  const fit = fitAddon
  if (!instance || !fit || disposed) return
  try {
    fit.fit()
  } catch {
    // 容器还没布局好 —— 下次再试
    return
  }
  const cols = instance.cols
  const rows = instance.rows
  if (!cols || !rows) return
  connection?.resize(cols, rows)
}

/** 把攒着的输出写进 xterm。 */
const flushPending = (): void => {
  const instance = term
  if (!instance || pending.length === 0) return
  const items = pending
  pending = []
  for (const item of items) {
    instance.write(item.bytes, () => {
      // 写进去了才回执 —— daemon 的额度这时才该涨回来
      connection?.ack(item.seq)
    })
  }
}

// ────────────────────────────── 连接 ──────────────────────────────

/** 收到输出。 */
const handleOutput = (streamId: number, bytes: Uint8Array, seq: number): void => {
  if (streamId !== props.streamId) return
  const instance = term
  if (!instance) return
  if (!props.active) {
    // 看不见 —— 攒着。**先不回执**：daemon 的额度用完会暂停读 PTY，
    // 这样数据不会丢（代价是不可见时终端会堵住）。
    pending.push({ bytes, seq })
    return
  }
  instance.write(bytes, () => {
    // 渲染完了才回执
    connection?.ack(seq)
  })
}

/** 建连接。 */
const connect = (): void => {
  const info = props.daemon
  if (!info || connection || disposed) return
  const conn = connectTerminalDaemon(info, props.streamId)
  connection = conn
  conn.onState((state) => {
    connectionState.value = state
    // 连上了 —— 把尺寸报一遍（daemon 那边默认 80×24）
    if (state === 'connected') applyFit()
  })
  conn.onOutput(handleOutput)
  conn.onError((streamId, text) => {
    if (streamId !== props.streamId) return
    emit('error', text)
  })
}

/** 激活 —— 建实例 + 建连接。 */
const activate = (): void => {
  if (activated.value || disposed) return
  const host = hostRef.value
  if (!host) return
  activated.value = true
  createTerminal(host)
  connect()
  applyFit()
  term?.focus()
}

// ────────────────────────────── 生命周期 ──────────────────────────────

watch(
  () => props.active,
  (active) => {
    if (active) {
      activate()
      // 之前攒着的输出现在写进去
      flushPending()
      applyFit()
      if (term) term.options.disableStdin = false
      term?.focus()
      return
    }
    // 不可见了 —— 停掉输入，输出攒着。**实例不销毁**
    if (term) term.options.disableStdin = true
  },
  { immediate: true },
)

// 页面可见性 —— 切到别的页面时不能抢键盘。
//
// 跟 `active` 分开：`active` 管「标签选没选中」（输出往哪写），
// 这里管「当前是不是终端页」（键盘要不要给终端）。
//
// 切走时**输出照收** —— 终端还在跑，内容不能丢；
// 只是不收键盘 —— 不然用户在别处打字就打到终端里去了。
watch(
  () => props.visible,
  (visible) => {
    const instance = term
    if (!instance) return
    if (visible === false) {
      instance.options.disableStdin = true
      // **把焦点也放掉** ——
      // 不然焦点还停在终端的 textarea 上，切到别的页面直接打字就打到终端里。
      instance.blur()
      return
    }
    instance.options.disableStdin = false
    // 隐藏的时候容器宽度是 0 —— 切回来得重新量一次尺寸，
    // 不然字体会歪、行数也不对。
    applyFit()
    instance.refresh(0, instance.rows - 1)
    instance.focus()
  },
  { immediate: true },
)

// daemon 信息是异步拿到的 —— 拿到之后补一次连接
watch(
  () => props.daemon,
  () => {
    if (activated.value) connect()
  },
)

// 挂载的时候容器元素才拿到 —— 这时候才能建 xterm 实例
onMounted(() => {
  if (props.active) activate()
})

onBeforeUnmount(() => {
  disposed = true
  // **每一步都自己包起来。**
  //
  // 卸载钩子抛错 → Vue 的卸载流程中断 → 组件没真卸掉 →
  // **页面切不动**（菜单点了没反应）。
  //
  // 之前就是这样的：某个 addon 的 dispose 抛了
  // `Cannot read properties of undefined (reading 'onShowLinkUnderline')`，
  // 后面几步（包括 xterm 实例本身的销毁）全没执行。
  //
  // 清理顺序也不能断 —— 后面的步骤得继续跑。
  const safe = (label: string, action: () => void): void => {
    try {
      action()
    } catch (error) {
      emit('error', `终端清理失败（${label}）：${describe(error)}`)
    }
  }

  safe('尺寸监听', () => resizeObserver?.disconnect())
  resizeObserver = null
  safe('滚轮监听', () => wheelListener?.detach())
  wheelListener = null
  safe('右键监听', () => contextListener?.detach())
  contextListener = null
  safe('中键监听', () => auxListener?.detach())
  auxListener = null
  safe('键盘输入', () => dataDisposable?.dispose())
  dataDisposable = null
  safe('连接', () => connection?.close())
  connection = null
  safe('量尺寸 addon', () => fitAddon?.dispose())
  fitAddon = null
  // xterm 实例最后销毁 —— 它会连带清理里面的 addon。
  safe('终端实例', () => term?.dispose())
  term = null
  pending = []
})
</script>

<template>
  <div class="terminal-pane">
    <div v-if="bannerText" class="terminal-banner" role="status">
      <NIcon :size="14">
        <TriangleAlert />
      </NIcon>
      <span>{{ bannerText }}</span>
    </div>
    <div ref="hostRef" class="terminal-host" @focusin="activate" />
  </div>
</template>

<style scoped>
.terminal-pane {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  background: var(--c-surface);
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  overflow: hidden;
}

/* 断线提示条 */
.terminal-banner {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 10px;
  font-size: 12px;
  color: var(--c-warning);
  background: var(--c-surface-sunken);
  border-bottom: 1px solid var(--c-border);
}

/* 终端容器 */
.terminal-host {
  flex: 1;
  min-height: 0;
  padding: 6px 8px;
  overflow: hidden;
}

/* xterm 自己算高度 —— 不给的话 fit 量出来的行数是 0 */
.terminal-host :deep(.xterm) {
  height: 100%;
}
</style>
