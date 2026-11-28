<script setup lang="ts">
/**
 * 内嵌浏览器页面。
 *
 * 浏览器本体不是我们写的 —— 用的是 [agent-browser](https://agent-browser.dev)
 * （vercel-labs，Apache-2.0）。这个页面只做「窗口 + 桥」：
 *
 * 1. **窗口** —— 标签栏 / 地址栏 / 视口 / 检查器 / 状态栏；
 * 2. **桥** —— 把 `open` / `snapshot` / `click` … 转发给 agent-browser 的 CLI，
 *    把它的视口帧画到 canvas 上，再把人的点击 / 键盘回传进去。
 *
 * # 人机争抢：这里**什么都不做**
 *
 * agent 通过 MCP 驱动的是**同一个 agent-browser daemon**，AgentSpace 在中间
 * 看不到 agent 发出的每一个动作 —— 没有事件、没有日志。
 *
 * 所以这个页面**不去猜 agent 在干什么**。
 *
 * 曾经试过：画面 900ms 内变过就显示「agent 正在操作」。那是错的 ——
 * 会触发的有 CSS 动画、loading 转圈、轮播图、视频、页面自己的倒计时，
 * 以及用户自己划过鼠标、自己滚动页面。那个提示不是观察到的，是猜的。
 * **宁可什么都不显示，也不要显示一个错的断言。**
 *
 * 唯一会显示的是我们自己发的命令（`正在操作 · 打开页面 (2s)`）—— 那个是真的。
 *
 * ## 但「拦不住」不等于「管不了」—— 别被这句话误导
 *
 * agent-browser 自己有 **daemon 级的动作策略**（`--action-policy`）：
 * 策略由 daemon 执行，**CLI 和 MCP 两个客户端都在它下游**，所以同一份策略
 * 能同时管住 agent 和这个页面 —— 不需要我们自己实现 MCP server。
 *
 * 也就是说：**要做权限闸门，正确的位置是策略层，不是这个页面的按钮。**
 * v1 没做策略层，是因为：
 * - 策略按 **session** 生效，而这个 session 是跟 agent 共享的 ——
 *   一条 `deny: ["evaluate"]` 会**连这个页面自己的 eval 一起打死**
 *   （读标题、读页面源码都靠 eval）；
 * - 策略文件损坏时 daemon 会拒绝启动，浏览器直接变砖 —— 得先有自愈路径。
 *
 * 这些是下一版的事。**别因为「拦不住」就认定只能观察** —— 那是错的。
 *
 * 另外：agent-browser 的动作名是 **`evaluate`**，不是 `eval` ——
 * 照文档写 `eval` 会静默失效（闸门看着上了，其实没上）。
 *
 * @see src/api/browser.ts —— 命令与事件的封装
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, type Component } from 'vue'
import { NButton, NIcon, NInput, NModal, NPopover, NTooltip, useMessage } from 'naive-ui'
import { save } from '@tauri-apps/plugin-dialog'
import { homeDir } from '@tauri-apps/api/path'
import {
  ArrowLeft,
  ArrowRight,
  Camera,
  Check,
  ClipboardCopy,
  ExternalLink,
  Eye,
  FileCode,
  FileDown,
  Globe,
  History,
  Lock,
  Monitor,
  MoreHorizontal,
  PanelRight,
  Plus,
  Printer,
  RefreshCw,
  RotateCcw,
  ShieldAlert,
  Trash2,
  TriangleAlert,
  Unplug,
  X,
  ZoomIn,
} from 'lucide-vue-next'
import EllipsisText from '@/components/EllipsisText.vue'
import { openExternal } from '@/api/extensions'
import {
  connectBrowserStream,
  disconnectBrowserStream,
  getBrowserStatus,
  isBrowserEngineReady,
  onBrowserDisconnected,
  onBrowserFrame,
  onBrowserStatus,
  onBrowserUrl,
  runBrowserCmd,
  sendBrowserInput,
  type BrowserCmdResult,
  type BrowserFrameEvent,
  type BrowserFrameMetadata,
  type BrowserInputEvent,
  type BrowserMouseButton,
  type BrowserStatus,
  type BrowserStatusEvent,
  type BrowserUrlEvent,
  type StreamStatus,
} from '@/api/browser'

const message = useMessage()

// ────────────────────────────── 类型 ──────────────────────────────

/** 标签页 —— v1 里是我们自己开的页面列表。 */
interface BrowserTab {
  id: string
  /** 标题（默认用域名，导航后用 document.title 修正） */
  title: string
  /** 真实 URL；空 = 起始页 */
  url: string
  /** favicon 地址；取不到就退回地球图标 */
  favicon: string | null
  /** 这个标签有没有画面（新建的空标签没有） */
  content: boolean
}

/** 菜单项 */
interface MenuItem {
  key: string
  label: string
  icon?: Component
  /** 危险区（红色） */
  danger?: boolean
  /** 右侧补充文字 */
  suffix?: string
  /** 有子项时点它展开子菜单 */
  children?: MenuChild[]
}

/** 菜单子项 */
interface MenuChild {
  key: string
  label: string
  /** 当前是否选中 */
  checked?: boolean
}

/** 菜单分组 —— 页面菜单固定五组 */
interface MenuGroup {
  title: string
  items: MenuItem[]
}

/** 检查器 —— a11y 树的一行 */
interface SnapshotRow {
  /** 元素 ref（如 `e5`）；不是元素行时为空 */
  ref: string
  /** 剩余描述 */
  text: string
  /** 角色（link / button / textbox …） */
  role: string
  /** 层级（缩进两格一级） */
  depth: number
}

/** 检查器 —— 一条 console 输出 */
interface ConsoleEntry {
  id: number
  /** log / warn / error */
  level: 'log' | 'warn' | 'error'
  text: string
}

/** 检查器 —— 一条命令记录 */
interface ActivityEntry {
  id: number
  /** 时刻 */
  at: number
  /** 命令名 */
  command: string
  /** 参数 */
  args: string
  /** 成功没 */
  ok: boolean
  /** 退出码 */
  code: number
  /** 耗时（毫秒） */
  durationMs: number
  /** 结果摘要 / 失败原因 */
  summary: string
}

/** 缩放档位 */
type ZoomMode = 'fit' | 'z100' | 'z75' | 'z50'

/** 视口尺寸预设 */
type ViewportPreset = 'follow' | 'p1280' | 'p1920' | 'pmobile'

/** 检查器页签 */
type InspectorTab = 'snapshot' | 'console' | 'activity'

// ────────────────────────────── 常量 ──────────────────────────────

/** 缩放档位对应的倍率（fit = 适应窗口，运行时算） */
const ZOOM_SCALE: Record<ZoomMode, number | null> = {
  fit: null,
  z100: 1,
  z75: 0.75,
  z50: 0.5,
}

/** 视口尺寸预设 */
const VIEWPORT_PRESETS: Record<
  Exclude<ViewportPreset, 'follow'>,
  { width: number; height: number; label: string }
> = {
  p1280: { width: 1280, height: 720, label: '1280×720' },
  p1920: { width: 1920, height: 1080, label: '1920×1080' },
  pmobile: { width: 390, height: 844, label: '移动 390×844' },
}

/**
 * 命令 → 人话（给视口浮层与活动流用）。
 *
 * agent-browser 的命令名是英文的，界面上要让人一眼看懂在干什么。
 */
const ACTIVITY_LABEL: Record<string, string> = {
  open: '打开页面',
  goto: '打开页面',
  back: '后退',
  forward: '前进',
  reload: '刷新',
  fill: '填表',
  type: '输入',
  click: '点击',
  dblclick: '双击',
  press: '按键',
  keyboard: '按键',
  hover: '悬停',
  focus: '聚焦',
  select: '选择',
  check: '勾选',
  uncheck: '取消勾选',
  scroll: '滚动',
  drag: '拖拽',
  upload: '上传',
  wait: '等待',
  snapshot: '读取页面结构',
  read: '读取页面',
  get: '读取页面信息',
  screenshot: '截图',
  pdf: '导出 PDF',
  tab: '切换标签',
  eval: '执行脚本',
  cookies: '读 Cookie',
  storage: '读本地存储',
  network: '读网络请求',
  state: '保存登录态',
  profiles: '切换 profile',
  console: '读控制台',
  errors: '读错误',
  close: '关闭会话',
}

// ────────────────────────────── 状态 ──────────────────────────────

/** agent-browser 的总状态 */
const status = ref<BrowserStatus | null>(null)
/** 取状态失败的原因 */
const statusError = ref('')
/** 流的状态 */
const stream = ref<StreamStatus | null>(null)
/** 流断过（状态栏用） */
const streamBroken = ref(false)

/** 标签页列表 */
const tabs = ref<BrowserTab[]>([
  { id: 'tab-1', title: '起始页', url: '', favicon: null, content: false },
])
/** 当前标签 */
const activeTabId = ref('tab-1')

/** 真实 URL —— 来自 browser:url 事件 */
const currentUrl = ref('')
/** 地址框里正在编辑的文字 */
const addressDraft = ref('')
/** 地址框有没有焦点 */
const addressFocused = ref(false)

/** 最近一帧的视口元信息 —— 状态栏要看视口尺寸 */
const frameMeta = ref<BrowserFrameMetadata | null>(null)
/** 帧在 canvas 上的位置（CSS 像素） */
const drawRect = ref({ x: 0, y: 0, width: 0, height: 0, scale: 1 })

/** 正在跑的命令（浮层显示它） */
const runningCommand = ref<{ label: string; startedAt: number } | null>(null)
/**
 * 正在跑的命令数。
 *
 * `refreshConsole` 之类会**并行**跑好几条命令 —— 用计数而不是「谁先跑完谁清场」，
 * 否则先返回的那条会把「正在操作」浮层关掉，另一条还在跑。
 */
let runningCount = 0
/** 命令活动流 */
const activityLog = ref<ActivityEntry[]>([])
/** 活动流自增 id */
let activitySeq = 0

/** 缩放档位 */
const zoom = ref<ZoomMode>('fit')
/** 视口尺寸预设 */
const viewportPreset = ref<ViewportPreset>('follow')

/** 检查器抽屉开没开 */
const inspectorOpen = ref(false)
/** 检查器当前页签 */
const inspectorTab = ref<InspectorTab>('snapshot')
/** a11y 树 */
const snapshotRows = ref<SnapshotRow[]>([])
/** 最近一次增量 snapshot */
const snapshotDelta = ref<SnapshotRow[]>([])
/** console 输出 */
const consoleEntries = ref<ConsoleEntry[]>([])
/** 错误条数 */
const errorCount = ref(0)

/** 页面菜单开没开 */
const pageMenuOpen = ref(false)
/** 展开中的子菜单 */
const openSubmenu = ref<string | null>(null)
/** 视口右键菜单 */
const contextMenuOpen = ref(false)
/** 右键菜单位置 */
const contextMenuPos = ref({ x: 0, y: 0 })
/** 页面源码弹窗 */
const sourceOpen = ref(false)
const sourceText = ref('')

/** canvas 元素 */
const canvasRef = ref<HTMLCanvasElement | null>(null)
/** 视口容器 —— 右键菜单要相对它定位 */
const viewportRef = ref<HTMLElement | null>(null)

/**
 * 组件卸载了没。
 *
 * 事件监听是异步注册的（`listen()` 返回 Promise）——
 * 组件可能在这期间就被卸载了，这时监听器会永久留在事件总线上。
 */
let disposed = false

/** 计时器（浮层上的秒数） */
const now = ref(Date.now())
let ticker: number | null = null

// ────────────────────────────── 派生状态 ──────────────────────────────

/** 当前标签 */
const activeTab = computed<BrowserTab | null>(
  () => tabs.value.find((tab) => tab.id === activeTabId.value) ?? null,
)

/**
 * 装好了没。
 *
 * 三种「没法用」分开报 —— 提示不一样，用户要做的下一步也不一样：
 * 没装 → 去装；装了没内核 → 去下内核。
 */
const setupState = computed<'not-installed' | 'no-engine' | 'error' | null>(() => {
  if (statusError.value) return 'error'
  if (!status.value) return null
  if (!status.value.installed) return 'not-installed'
  if (!status.value.engineReady) return 'no-engine'
  return null
})

const setupTitle = computed(() => {
  if (setupState.value === 'error') return '连不上浏览器后端'
  if (setupState.value === 'not-installed') return '还没装 agent-browser'
  return '还需下载浏览器内核'
})

const setupSub = computed(() => {
  if (setupState.value === 'error') return statusError.value
  if (setupState.value === 'not-installed') {
    return '这个页面需要 agent-browser 才能跑。到「工具箱」安装，或在终端执行：'
  }
  return 'agent-browser 单独下载 Chrome for Testing 内核。在终端执行：'
})

const setupCommand = computed(() => {
  if (setupState.value === 'error') return ''
  if (setupState.value === 'not-installed') return 'npm install -g agent-browser'
  return 'agent-browser install'
})

/** 有没有打开过页面 */
const hasPage = computed(() => {
  const tab = activeTab.value
  if (!tab) return false
  return tab.url !== '' || tab.content
})

/** 是不是 https */
const isSecure = computed(() => currentUrl.value.startsWith('https://'))
/** 是不是明文 http（要给警告，不能给假安全感） */
const isPlainHttp = computed(() => currentUrl.value.startsWith('http://'))

/** 当前缩放的实际倍率 */
const effectiveScale = computed(() => drawRect.value.scale)

/** 连接状态 */
const connectionLabel = computed(() => {
  if (streamBroken.value) return '浏览器断开'
  if (stream.value?.connected || status.value?.connected) return '流已连接'
  return '未启动'
})

/** 模式指示 —— 只显示我们自己发的命令，不去猜 agent */
const modeLabel = computed(() => (runningCommand.value ? '操作中' : '空闲'))

/** 视口浮层上的文字 */
const overlayLabel = computed(() => runningCommand.value?.label ?? '')

/**
 * 浮层要不要露出来。
 *
 * **只在我们自己发命令时露** —— 不再拿「画面变了」去猜 agent 在操作。
 *
 * 曾经有个 `agentBusy`：画面 900ms 内变过就显示「agent 正在操作」。
 * 那是错的 —— 会触发的有 CSS 动画、loading 转圈、轮播图、视频、
 * 页面自己的倒计时，以及**用户自己划过鼠标、自己滚动页面**。
 * agent 走 MCP 直连 daemon，前端根本收不到它的动作，
 * 所以那个提示不是观察到的，是猜的，而且基本猜不准。
 *
 * 宁可什么都不显示，也不要显示一个错的断言。
 */
const overlayVisible = computed(() => runningCommand.value !== null)

/** 浮层上的整句话 */
const overlayText = computed(() => `正在操作 · ${overlayLabel.value} (${overlaySeconds.value}s)`)

/** 视口浮层上的计时（秒） */
const overlaySeconds = computed(() => {
  const start = runningCommand.value?.startedAt
  if (!start) return 0
  return Math.max(0, Math.round((now.value - start) / 1000))
})

/** 视口尺寸（浏览器视口像素） */
const viewportSize = computed(() => {
  const meta = frameMeta.value
  const width = meta?.deviceWidth ?? stream.value?.viewportWidth ?? null
  const height = meta?.deviceHeight ?? stream.value?.viewportHeight ?? null
  if (!width || !height) return '—'
  return `${width}×${height}`
})

/** 缩放显示 */
const zoomLabel = computed(() => `${Math.round(effectiveScale.value * 100)}%`)

/**
 * canvas 的无障碍标签。
 *
 * 读屏软件只会念 aria-label —— 得说清楚现在看的是哪个页面。
 */
const viewportLabel = computed(() =>
  currentUrl.value ? `浏览器视口：${currentUrl.value}` : '浏览器视口（还没有打开页面）',
)

// ────────────────────────────── 菜单 ──────────────────────────────

/** 页面菜单 —— 五组：视图 / 捕获 / 页面 / 会话 / 危险区 */
const pageMenuGroups = computed<MenuGroup[]>(() => [
  {
    title: '视图',
    items: [
      {
        key: 'view.viewport',
        label: '视口尺寸',
        icon: Monitor,
        children: [
          { key: 'viewport.follow', label: '跟随窗口', checked: viewportPreset.value === 'follow' },
          { key: 'viewport.p1280', label: '1280×720', checked: viewportPreset.value === 'p1280' },
          { key: 'viewport.p1920', label: '1920×1080', checked: viewportPreset.value === 'p1920' },
          {
            key: 'viewport.pmobile',
            label: '移动 390×844',
            checked: viewportPreset.value === 'pmobile',
          },
        ],
      },
      {
        key: 'view.zoom',
        label: '缩放',
        icon: ZoomIn,
        children: [
          { key: 'zoom.fit', label: '适应窗口', checked: zoom.value === 'fit' },
          { key: 'zoom.z100', label: '100%', checked: zoom.value === 'z100' },
          { key: 'zoom.z75', label: '75%', checked: zoom.value === 'z75' },
          { key: 'zoom.z50', label: '50%', checked: zoom.value === 'z50' },
        ],
      },
      {
        key: 'view.inspector',
        label: '检查器',
        icon: PanelRight,
        children: [
          {
            key: 'inspector.snapshot',
            label: 'Snapshot',
            checked: inspectorTab.value === 'snapshot',
          },
          { key: 'inspector.console', label: 'Console', checked: inspectorTab.value === 'console' },
          {
            key: 'inspector.activity',
            label: '命令记录',
            checked: inspectorTab.value === 'activity',
          },
        ],
      },
    ],
  },
  {
    title: '捕获',
    items: [
      { key: 'capture.copyShot', label: '复制视口截图', icon: Camera },
      { key: 'capture.saveShot', label: '视口截图存到本地', icon: Camera },
      { key: 'capture.fullShot', label: '整页截图', icon: Camera },
      { key: 'capture.pdf', label: '导出 PDF', icon: FileDown },
      { key: 'capture.copySource', label: '复制页面源码', icon: ClipboardCopy },
    ],
  },
  {
    title: '页面',
    items: [
      { key: 'page.copyLink', label: '复制链接地址', icon: ClipboardCopy },
      { key: 'page.openExternal', label: '在系统浏览器打开', icon: ExternalLink },
      { key: 'page.print', label: '打印（在系统浏览器里）', icon: Printer },
    ],
  },
  {
    title: '会话',
    items: [
      { key: 'session.saveState', label: '保存当前登录态', icon: ShieldAlert },
      { key: 'session.profiles', label: '切换 profile', icon: History },
      { key: 'session.reconnect', label: '重新连接流', icon: RotateCcw },
    ],
  },
  {
    // 危险区 —— 这几项清的是**共享 daemon 会话**的登录态，
    // 用户可能把自己和 agent 一起登出，所以放这儿并且要二次确认。
    title: '危险区',
    items: [
      { key: 'danger.clearCookies', label: '清理 Cookie', icon: Trash2, danger: true },
      { key: 'danger.clearStorage', label: '清理本地存储', icon: Trash2, danger: true },
      { key: 'danger.clearCache', label: '清理缓存', icon: Trash2, danger: true },
      {
        key: 'danger.close',
        label: '关闭浏览器会话（agent 也会断）',
        icon: Unplug,
        danger: true,
      },
    ],
  },
])

/** 视口右键菜单 */
const contextMenuItems = computed<MenuItem[]>(() => [
  { key: 'ctx.copyLink', label: '复制链接地址', icon: ClipboardCopy },
  { key: 'ctx.newTab', label: '在新标签打开', icon: Plus },
  { key: 'ctx.openExternal', label: '在系统浏览器打开', icon: ExternalLink },
  { key: 'ctx.inspect', label: '审查', icon: Eye },
  { key: 'ctx.viewSource', label: '查看源代码', icon: FileCode },
])

// ────────────────────────────── 命令 ──────────────────────────────

/**
 * 跑一条 agent-browser 命令。
 *
 * 顺带记进「Agent 活动」流 —— 命令、参数、结果、耗时。
 */
const runCmd = async (
  args: string[],
  options: { quiet?: boolean } = {},
): Promise<BrowserCmdResult | null> => {
  const label = ACTIVITY_LABEL[args[0] ?? ''] ?? args[0] ?? '命令'
  const startedAt = Date.now()
  runningCount += 1
  runningCommand.value = { label, startedAt }
  try {
    const result = await runBrowserCmd(args)
    const durationMs = Date.now() - startedAt
    activityLog.value = [
      {
        id: (activitySeq += 1),
        at: Date.now(),
        command: args[0] ?? '',
        args: args.slice(1).join(' '),
        ok: result.ok,
        code: result.code,
        durationMs,
        summary: result.ok ? '成功' : (result.stderr || result.stdout || '').trim(),
      },
      ...activityLog.value,
    ].slice(0, 200)
    if (!result.ok && !options.quiet) {
      const detail = (result.stderr || result.stdout || '').trim()
      message.error(`${label}失败：${detail || `退出码 ${result.code}`}`)
    }
    return result
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    activityLog.value = [
      {
        id: (activitySeq += 1),
        at: Date.now(),
        command: args[0] ?? '',
        args: args.slice(1).join(' '),
        ok: false,
        code: -1,
        durationMs: Date.now() - startedAt,
        summary: detail,
      },
      ...activityLog.value,
    ].slice(0, 200)
    if (!options.quiet) message.error(`${label}失败：${detail}`)
    return null
  } finally {
    // 并行的命令要**都**跑完才关浮层
    runningCount -= 1
    if (runningCount <= 0) {
      runningCount = 0
      runningCommand.value = null
    }
  }
}

// ────────────────────────────── 流 ──────────────────────────────

/** 连上流 */
const connectStream = async (options: { quiet?: boolean } = {}): Promise<void> => {
  try {
    stream.value = await connectBrowserStream()
    streamBroken.value = false
    // 帧序号是 daemon 给的 —— **重连之后可能从头开始**。
    // 不归零的话，之后每一帧都会被当成旧帧丢掉，画面永久冻结。
    drawnSeq = -1
  } catch (error) {
    stream.value = null
    const detail = error instanceof Error ? error.message : String(error)
    if (!options.quiet) message.error(`连接流失败：${detail}`)
  }
}

/** 断开流 */
const disconnectStream = async (): Promise<void> => {
  try {
    await disconnectBrowserStream()
  } catch {
    // 断不开就算了 —— 状态栏会显示断开
  }
  stream.value = null
  // 老流的帧全部作废 —— 序号归零、在途的解码丢掉。
  // 不这么做的话，老流最后一帧的序号会把新流的帧压成「旧帧」。
  resetFrameStream()
}

// ────────────────────────────── 画布 ──────────────────────────────

/** canvas 的 CSS 尺寸 */
const canvasSize = (): { width: number; height: number } => {
  const canvas = canvasRef.value
  return { width: canvas?.clientWidth ?? 0, height: canvas?.clientHeight ?? 0 }
}

/**
 * 算缩放比。
 *
 * 默认「适应窗口」—— 视口像素按比例缩到 canvas 里，不裁切。
 */
const computeScale = (
  deviceWidth: number,
  deviceHeight: number,
  area: { width: number; height: number },
): number => {
  const fixed = ZOOM_SCALE[zoom.value]
  if (fixed !== null) return fixed
  if (!area.width || !area.height || !deviceWidth || !deviceHeight) return 1
  return Math.min(area.width / deviceWidth, area.height / deviceHeight)
}

/** 已经画上去的帧序号 —— 防止旧帧盖掉新帧 */
let drawnSeq = -1
/**
 * 画布的世代号。
 *
 * 解码是异步的 —— 解码期间切了标签 / 新建标签 / 流重连，
 * 解完的那张老帧就不能再贴到新画面上。
 * 世代号一变，就说明画布已经不是解这张帧时的那个了。
 */
let frameEpoch = 0
/**
 * 待画的最新一帧（非响应式）。
 *
 * 帧来得比渲染快 —— 只留**最新**的一帧，旧的直接丢掉。
 * 这变量故意不进 Vue 的响应式系统：每帧触发一次渲染太浪费。
 */
let pendingFrame: BrowserFrameEvent | null = null
/** 帧循环的 rAF 句柄 —— 整个组件只有一个 */
let frameRaf: number | null = null
/** 已经解码好、当前贴在 canvas 上的位图 */
let currentBitmap: ImageBitmap | HTMLImageElement | null = null
/** currentBitmap 对应的视口元信息 —— 重画时要用 */
let drawnMeta: BrowserFrameMetadata | null = null

/** base64 JPEG → Blob */
const frameBlob = (base64: string): Blob => {
  const binary = atob(base64)
  const bytes = new Uint8Array(binary.length)
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i)
  return new Blob([bytes], { type: 'image/jpeg' })
}

/**
 * 解码一帧。
 *
 * 用 `createImageBitmap` —— 解码在后台线程，旧的解码任务随时可以丢。
 * 没有这个 API 的老 WebView 退回 `<img>`。
 */
const decodeFrame = async (base64: string): Promise<ImageBitmap | HTMLImageElement | null> => {
  if (typeof createImageBitmap === 'function') {
    try {
      return await createImageBitmap(frameBlob(base64))
    } catch {
      return null
    }
  }
  return new Promise((resolve) => {
    const image = new Image()
    image.onload = () => resolve(image)
    image.onerror = () => resolve(null)
    image.src = `data:image/jpeg;base64,${base64}`
  })
}

/** 释放解码出来的位图 */
const releaseBitmap = (bitmap: ImageBitmap | HTMLImageElement): void => {
  if ('close' in bitmap) bitmap.close()
}

/**
 * 把帧的接收状态归零。
 *
 * 两件事一起做：
 * - `drawnSeq` 归零 —— 帧序号是 daemon 给的，**重连之后可能从头开始**，
 *   不归零的话之后每一帧都被当成旧帧丢掉，画面永久冻结；
 * - `frameEpoch` +1 —— 在途的解码（await 还没回来）作废，
 *   不然老流 / 老标签的帧会贴到新的画面上。
 */
const resetFrameStream = (): void => {
  drawnSeq = -1
  pendingFrame = null
  frameEpoch += 1
}

/**
 * 把一张位图按视口像素画到 canvas 上。
 *
 * 显示尺寸按 metadata 里的视口像素算（metadata.deviceWidth/Height 是
 * 视口内容区的真实尺寸，不是 status 里的 viewportWidth/Height）。
 */
const paintBitmap = (bitmap: ImageBitmap | HTMLImageElement, meta: BrowserFrameMetadata): void => {
  const canvas = canvasRef.value
  if (!canvas) return
  const ctx = canvas.getContext('2d')
  if (!ctx) return

  const area = canvasSize()
  const dpr = window.devicePixelRatio || 1
  if (
    canvas.width !== Math.round(area.width * dpr) ||
    canvas.height !== Math.round(area.height * dpr)
  ) {
    canvas.width = Math.round(area.width * dpr)
    canvas.height = Math.round(area.height * dpr)
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0)

  const scale = computeScale(meta.deviceWidth, meta.deviceHeight, area)
  const width = meta.deviceWidth * scale
  const height = meta.deviceHeight * scale
  const x = (area.width - width) / 2
  const y = (area.height - height) / 2
  drawRect.value = { x, y, width, height, scale }
  ctx.clearRect(0, 0, area.width, area.height)
  ctx.drawImage(bitmap, x, y, width, height)
}

/** 解码并画一帧 */
const drawFrame = async (frame: BrowserFrameEvent): Promise<void> => {
  if (disposed) return
  // 解码是异步的 —— 先记住这张帧属于哪一代画布
  const epoch = frameEpoch
  const bitmap = await decodeFrame(frame.data)
  if (!bitmap) return
  if (disposed) {
    releaseBitmap(bitmap)
    return
  }
  // 解码期间画布被清过（切标签 / 新建标签 / 流重连）——
  // 这张帧已经过期了，贴上去就是上一个页面的画面
  if (epoch !== frameEpoch) {
    releaseBitmap(bitmap)
    return
  }
  // 解码期间又来了更新的帧 —— 手上这张过期了，白解了
  if (frame.seq <= drawnSeq) {
    releaseBitmap(bitmap)
    return
  }
  drawnSeq = frame.seq
  const previous = currentBitmap
  currentBitmap = bitmap
  drawnMeta = frame.metadata
  paintBitmap(bitmap, frame.metadata)
  // 上一张位图用完了 —— 释放掉，别一直占着显存
  if (previous && previous !== bitmap) releaseBitmap(previous)
}

/**
 * 排一帧。
 *
 * **只有一个** rAF 循环：帧来得再密，也只画最新的一帧。
 */
const scheduleFrameDraw = (): void => {
  if (frameRaf !== null) return
  frameRaf = window.requestAnimationFrame(() => {
    frameRaf = null
    const frame = pendingFrame
    pendingFrame = null
    if (frame) void drawFrame(frame)
  })
}

/** 重画最后一帧（缩放 / 窗口大小变了） */
const redraw = (): void => {
  if (currentBitmap && drawnMeta) paintBitmap(currentBitmap, drawnMeta)
}

/** 清掉画布 —— 换标签时用（上一个标签的画面不能留在新标签里） */
const clearCanvas = (): void => {
  const canvas = canvasRef.value
  if (currentBitmap) releaseBitmap(currentBitmap)
  currentBitmap = null
  drawnMeta = null
  frameMeta.value = null
  // 画布换了一代 —— 序号归零、在途的解码作废
  resetFrameStream()
  if (!canvas) return
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  const area = canvasSize()
  ctx.clearRect(0, 0, area.width, area.height)
  drawRect.value = { x: 0, y: 0, width: 0, height: 0, scale: 1 }
}

/**
 * canvas 上的鼠标位置 → 浏览器视口坐标。
 *
 * 换算：`(canvas 上的位置 - 画面左上角) / 缩放比`。
 */
const toBrowserPoint = (event: MouseEvent): { x: number; y: number } | null => {
  const canvas = canvasRef.value
  if (!canvas) return null
  const rect = canvas.getBoundingClientRect()
  const rect0 = drawRect.value
  const scale = rect0.scale || 1
  const x = (event.clientX - rect.left - rect0.x) / scale
  const y = (event.clientY - rect.top - rect0.y) / scale
  // 点到画面外面就不回传 —— 那是应用自己的区域
  if (x < 0 || y < 0 || x > rect0.width / scale || y > rect0.height / scale) return null
  return { x: Math.round(x), y: Math.round(y) }
}

/**
 * 把坐标夹到画面范围内。
 *
 * 松开鼠标时指针可能已经拖到画面外 —— 这时候**不能不回传**，
 * 否则浏览器那边按钮永远「按着」。
 */
const clampToBrowserPoint = (event: MouseEvent): { x: number; y: number } | null => {
  const canvas = canvasRef.value
  if (!canvas) return null
  const rect = canvas.getBoundingClientRect()
  const rect0 = drawRect.value
  const scale = rect0.scale || 1
  const maxX = rect0.width / scale
  const maxY = rect0.height / scale
  if (!maxX || !maxY) return null
  const x = (event.clientX - rect.left - rect0.x) / scale
  const y = (event.clientY - rect.top - rect0.y) / scale
  return {
    x: Math.round(Math.min(Math.max(x, 0), maxX)),
    y: Math.round(Math.min(Math.max(y, 0), maxY)),
  }
}

/** 同一个输入错误的提示间隔 —— 断流时鼠标一动就是一条 */
const INPUT_ERROR_THROTTLE_MS = 1000
/** 上一次输入失败提示的时刻与内容 */
let lastInputErrorAt = 0
let lastInputErrorText = ''

/**
 * 回传一次输入事件。
 *
 * 流断着的时候每次回传都失败 —— 不去重就是 toast 风暴。
 */
const sendInput = async (event: BrowserInputEvent): Promise<void> => {
  // 流已经断了 —— 发了也是白发（而且每次都会失败）
  if (streamBroken.value) return
  try {
    await sendBrowserInput(event)
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    const stamp = Date.now()
    // 同一个错误 1 秒内只提示一次
    if (detail !== lastInputErrorText || stamp - lastInputErrorAt >= INPUT_ERROR_THROTTLE_MS) {
      lastInputErrorAt = stamp
      lastInputErrorText = detail
      message.error(`回传输入失败：${detail}`)
    }
  }
}

/** 上一次按下的位置与时间 —— 用来算连击 */
let lastClick = { x: 0, y: 0, at: 0 }

/** 鼠标键 → 协议里的按钮名 */
const mouseButtonOf = (button: number): BrowserMouseButton =>
  button === 2 ? 'right' : button === 1 ? 'middle' : 'left'

/** canvas 按下 */
const onCanvasMouseDown = (event: MouseEvent): void => {
  const point = toBrowserPoint(event)
  if (!point) return
  canvasRef.value?.focus()
  const nowMs = Date.now()
  const clickCount =
    nowMs - lastClick.at < 400 && lastClick.x === point.x && lastClick.y === point.y ? 2 : 1
  lastClick = { x: point.x, y: point.y, at: nowMs }
  void sendInput({
    type: 'input_mouse',
    eventType: 'mousePressed',
    x: point.x,
    y: point.y,
    button: mouseButtonOf(event.button),
    clickCount,
  })
}

/**
 * canvas 松开。
 *
 * 画面外也要回传（坐标夹到范围内）—— 不然浏览器那边按钮卡在「按着」。
 */
const onCanvasMouseUp = (event: MouseEvent): void => {
  const point = toBrowserPoint(event) ?? clampToBrowserPoint(event)
  if (!point) return
  void sendInput({
    type: 'input_mouse',
    eventType: 'mouseReleased',
    x: point.x,
    y: point.y,
    button: mouseButtonOf(event.button),
    clickCount: 1,
  })
}

/** mousemove 的节流间隔 —— 一帧一次就够 */
const MOVE_THROTTLE_MS = 16
/** 上一次发出 mouseMoved 的时刻 */
let lastMoveAt = 0
/** 节流窗口里攒下的最新位置 */
let pendingMove: { x: number; y: number } | null = null
/** 节流窗口的定时器 */
let moveTimer: number | null = null

/**
 * canvas 移动。
 *
 * **没有按键也发** —— 页面里的 hover、下拉菜单都靠 mouseMoved 触发。
 * 但每次 mousemove 都发一次 IPC 太密，节流到一帧一次。
 */
const onCanvasMouseMove = (event: MouseEvent): void => {
  const point = toBrowserPoint(event)
  if (!point) return
  const stamp = Date.now()
  const elapsed = stamp - lastMoveAt
  if (elapsed >= MOVE_THROTTLE_MS) {
    lastMoveAt = stamp
    pendingMove = null
    void sendInput({
      type: 'input_mouse',
      eventType: 'mouseMoved',
      x: point.x,
      y: point.y,
      button: 'left',
      clickCount: 0,
    })
    return
  }
  // 节流窗口里 —— 记住最新位置，窗口结束时补一次
  pendingMove = point
  if (moveTimer !== null) return
  moveTimer = window.setTimeout(() => {
    moveTimer = null
    const latest = pendingMove
    pendingMove = null
    if (!latest) return
    lastMoveAt = Date.now()
    void sendInput({
      type: 'input_mouse',
      eventType: 'mouseMoved',
      x: latest.x,
      y: latest.y,
      button: 'left',
      clickCount: 0,
    })
  }, MOVE_THROTTLE_MS - elapsed)
}

/** canvas 滚轮 */
const onCanvasWheel = (event: WheelEvent): void => {
  const point = toBrowserPoint(event)
  if (!point) return
  event.preventDefault()
  void sendInput({
    type: 'input_mouse',
    eventType: 'mouseWheel',
    x: point.x,
    y: point.y,
    button: 'left',
    clickCount: 0,
    deltaX: event.deltaX,
    deltaY: event.deltaY,
  })
}

/** 按键 → 流协议里的 text */
const keyText = (key: string): string => {
  if (key === 'Enter') return '\r'
  if (key === 'Tab') return '\t'
  if (key === 'Backspace') return '\b'
  if (key.length === 1) return key
  return ''
}

/** 修饰键位掩码：1=Alt 2=Ctrl 4=Meta 8=Shift */
const modifierBits = (event: KeyboardEvent): number =>
  (event.altKey ? 1 : 0) |
  (event.ctrlKey ? 2 : 0) |
  (event.metaKey ? 4 : 0) |
  (event.shiftKey ? 8 : 0)

/**
 * canvas 上的按键。
 *
 * 协议是三段式：`keyDown` → `char`（逐字符）→ `keyUp`。
 *
 * **控制键不补 char** —— Enter / Tab 这些发了 char 会在页面里多出一个字符。
 */
const onCanvasKeydown = (event: KeyboardEvent): void => {
  const text = keyText(event.key)
  void sendInput({
    type: 'input_keyboard',
    eventType: 'keyDown',
    key: event.key,
    code: event.code,
    modifiers: modifierBits(event),
  })
  if (text && event.key.length === 1) {
    void sendInput({ type: 'input_keyboard', eventType: 'char', key: event.key, text })
  }
}

const onCanvasKeyup = (event: KeyboardEvent): void => {
  void sendInput({
    type: 'input_keyboard',
    eventType: 'keyUp',
    key: event.key,
    code: event.code,
    modifiers: modifierBits(event),
  })
}

// ────────────────────────────── 标签页 ──────────────────────────────

/** 域名 —— 没有域名就用整串 */
const hostnameOf = (url: string): string => {
  try {
    return new URL(url).hostname || url
  } catch {
    return url
  }
}

/** favicon 地址 */
const faviconOf = (url: string): string | null => {
  if (!url.startsWith('http://') && !url.startsWith('https://')) return null
  try {
    return `${new URL(url).origin}/favicon.ico`
  } catch {
    return null
  }
}

/** favicon 取不到（404 / 没有） */
const onFaviconError = (tab: BrowserTab): void => {
  tab.favicon = null
}

/** 新建标签 → 落到起始页 */
const newTab = (): void => {
  const id = `tab-${Date.now()}-${tabs.value.length}`
  tabs.value = [...tabs.value, { id, title: '起始页', url: '', favicon: null, content: false }]
  activeTabId.value = id
  currentUrl.value = ''
  addressDraft.value = ''
  clearCanvas()
}

/** 切换标签 —— 回到那个页面（v1 里靠重新导航实现） */
const selectTab = async (id: string): Promise<void> => {
  activeTabId.value = id
  const tab = tabs.value.find((item) => item.id === id)
  if (!tab) return
  clearCanvas()
  if (!tab.url) {
    currentUrl.value = ''
    addressDraft.value = ''
    return
  }
  currentUrl.value = tab.url
  addressDraft.value = tab.url
  await runCmd(['open', tab.url], { quiet: true })
  await connectStream({ quiet: true })
}

/** 关闭标签 */
const closeTab = (id: string): void => {
  if (tabs.value.length <= 1) return
  const index = tabs.value.findIndex((tab) => tab.id === id)
  if (index < 0) return
  tabs.value = tabs.value.filter((tab) => tab.id !== id)
  if (activeTabId.value === id) {
    const next = tabs.value[Math.min(index, tabs.value.length - 1)]
    activeTabId.value = next ? next.id : ''
    clearCanvas()
    if (next?.url) {
      currentUrl.value = next.url
      addressDraft.value = next.url
      void runCmd(['open', next.url], { quiet: true })
      void connectStream({ quiet: true })
    } else {
      currentUrl.value = ''
      addressDraft.value = ''
    }
  }
}

// ────────────────────────────── 导航 ──────────────────────────────

/**
 * 从「没带协议头的地址」里取出 host。
 *
 * `localhost:3000` → `localhost`；`[::1]:8080` → `::1`；`example.com` → `example.com`。
 */
const hostOf = (text: string): string => {
  // IPv6 带方括号 —— `[::1]:8080`
  const bracketed = /^\[([^\]]+)\]/.exec(text)
  if (bracketed) return bracketed[1] ?? ''
  const colon = text.indexOf(':')
  return colon >= 0 ? text.slice(0, colon) : text
}

/**
 * 是不是本机地址。
 *
 * 本地 dev server 基本都是 http —— 给它补 `https://` 就连不上了。
 */
const isLocalHost = (host: string): boolean => {
  const bare = host.replace(/^\[|\]$/g, '').toLowerCase()
  if (!bare) return false
  if (bare === 'localhost' || bare === '127.0.0.1' || bare === '::1') return true
  // mDNS 名字（`mybox.local`）—— 本机
  return bare.endsWith('.local')
}

/** 补全协议头 —— 用户只敲 example.com 时默认走 https，本机地址走 http */
const normalizeUrl = (raw: string): string => {
  const text = raw.trim()
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) return text
  if (text.startsWith('about:') || text.startsWith('data:')) return text
  const scheme = isLocalHost(hostOf(text)) ? 'http' : 'https'
  return `${scheme}://${text}`
}

/** 导航到某个地址 */
const navigateTo = async (raw: string): Promise<void> => {
  const text = raw.trim()
  if (!text) return
  const url = normalizeUrl(text)
  const result = await runCmd(['open', url])
  if (!result?.ok) return
  const tab = activeTab.value
  if (tab) {
    tab.url = url
    tab.title = hostnameOf(url)
    tab.favicon = faviconOf(url)
    tab.content = true
  }
  currentUrl.value = url
  await connectStream({ quiet: true })
  void refreshTitle()
}

/** 读页面标题 —— 修正标签上的域名占位 */
const refreshTitle = async (): Promise<void> => {
  const result = await runCmd(['eval', 'document.title'], { quiet: true })
  if (!result?.ok) return
  const title = stripJsonString(result.stdout)
  if (!title || title.length > 120) return
  const tab = activeTab.value
  if (tab) tab.title = title
}

/**
 * 把 daemon 当前页面的地址同步到这个标签。
 *
 * 切到别的视图再回来时，组件里的标签状态是空的 ——
 * 但 daemon 还开着那个页面。不同步的话会留一个「起始页」的空标签，
 * daemon 的画面被画到它上面，地址栏和标题却对不上。
 */
const syncCurrentPage = async (): Promise<void> => {
  const result = await runCmd(['get', 'url'], { quiet: true })
  if (!result?.ok) return
  // 输出就是一行 URL —— 取最后一行非空的
  const lines = result.stdout
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
  const url = lines[lines.length - 1] ?? ''
  if (!url || !/^https?:\/\//i.test(url)) return
  const tab = activeTab.value
  if (tab) {
    tab.url = url
    tab.title = hostnameOf(url)
    tab.favicon = faviconOf(url)
    tab.content = true
  }
  currentUrl.value = url
  addressDraft.value = url
}

/** 去掉 JSON 字符串的引号 */
const stripJsonString = (text: string): string => {
  const trimmed = text.trim()
  if (trimmed.length > 1 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    try {
      return JSON.parse(trimmed) as string
    } catch {
      return trimmed
    }
  }
  return trimmed
}

/** 地址框回车 */
const openAddress = async (): Promise<void> => {
  await navigateTo(addressDraft.value)
}

/** 地址框失焦 → 恢复成真实 URL */
const onAddressBlur = (): void => {
  addressFocused.value = false
  addressDraft.value = currentUrl.value
}

/** 地址框获得焦点 */
const onAddressFocus = (): void => {
  addressFocused.value = true
}

/** 后退 */
const goBack = async (): Promise<void> => {
  await runCmd(['back'])
}

/** 前进 */
const goForward = async (): Promise<void> => {
  await runCmd(['forward'])
}

/** 刷新 */
const goReload = async (): Promise<void> => {
  await runCmd(['reload'])
}

// ────────────────────────────── 复制 / 存文件 ──────────────────────────────

/** 复制文字 */
const copyText = async (text: string, label: string): Promise<void> => {
  if (!text) {
    message.warning('没有可复制的内容')
    return
  }
  if (!navigator.clipboard) {
    message.warning('当前环境不支持剪贴板，请手动复制')
    return
  }
  try {
    await navigator.clipboard.writeText(text)
    message.success(`${label}已复制`)
  } catch {
    message.error('复制失败，请手动选择文本')
  }
}

/** 时间戳文件名 */
const fileStamp = (): string => {
  const date = new Date()
  const pad = (value: number): string => String(value).padStart(2, '0')
  return `${date.getFullYear()}${pad(date.getMonth() + 1)}${pad(date.getDate())}-${pad(date.getHours())}${pad(date.getMinutes())}${pad(date.getSeconds())}`
}

/** 选一个保存路径 */
const pickSavePath = async (defaultName: string, extension: string): Promise<string | null> => {
  try {
    return await save({
      defaultPath: defaultName,
      filters: [{ name: extension.toUpperCase(), extensions: [extension] }],
    })
  } catch {
    message.error('打开保存对话框失败')
    return null
  }
}

/** 复制视口截图 —— 直接用画布上那张图 */
const copyViewportShot = async (): Promise<void> => {
  const canvas = canvasRef.value
  if (!canvas || !currentBitmap) {
    message.warning('还没有画面可复制')
    return
  }
  const blob = await new Promise<Blob | null>((resolve) => {
    canvas.toBlob((value) => resolve(value), 'image/png')
  })
  if (!blob) {
    message.error('截图失败')
    return
  }
  try {
    await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })])
    message.success('视口截图已复制到剪贴板')
  } catch {
    message.error('复制截图失败：当前环境不允许写入图片剪贴板')
  }
}

/**
 * 登录态存哪。
 *
 * 跟 AgentSpace 其它数据放一处：`~/.agent-compose/browser/state.json`。
 *
 * `state save` 必须给一个路径 —— 不给会报错。
 */
const browserStatePath = async (): Promise<string> => {
  try {
    const home = await homeDir()
    return `${home}\\.agent-compose\\browser\\state.json`
  } catch {
    return 'agent-browser-state.json'
  }
}

/** 视口截图存到本地 */
const saveViewportShot = async (): Promise<void> => {
  const path = await pickSavePath(`截图-${fileStamp()}.png`, 'png')
  if (!path) return
  await runCmd(['screenshot', path])
}

/** 整页截图 */
const saveFullShot = async (): Promise<void> => {
  const path = await pickSavePath(`整页截图-${fileStamp()}.png`, 'png')
  if (!path) return
  // 整页的开关是 `--full` —— 不是 `--full-page`（那个 flag 不存在，会被直接拒掉）
  await runCmd(['screenshot', path, '--full'])
}

/** 导出 PDF */
const exportPdf = async (): Promise<void> => {
  const path = await pickSavePath(`页面-${fileStamp()}.pdf`, 'pdf')
  if (!path) return
  await runCmd(['pdf', path])
}

/** 页面源码 */
const readSource = async (): Promise<string> => {
  const result = await runCmd(['eval', 'document.documentElement.outerHTML'], { quiet: true })
  if (!result?.ok) return ''
  return stripJsonString(result.stdout)
}

/** 复制页面源码 */
const copySource = async (): Promise<void> => {
  const source = await readSource()
  await copyText(source, '页面源码')
}

/** 查看源代码 */
const viewSource = async (): Promise<void> => {
  const source = await readSource()
  if (!source) {
    message.error('读取页面源码失败')
    return
  }
  sourceText.value = source
  sourceOpen.value = true
}

// ────────────────────────────── 检查器 ──────────────────────────────

/**
 * 解析 snapshot 输出。
 *
 * **真实格式**（agent-browser 0.45 实测）：
 *
 * ```text
 * - heading "一级标题" [level=1, ref=e5]
 * - link "一个链接" [ref=e7]
 * - textbox "邮箱" [ref=e10]
 * - textbox [ref=e11]: 预填的值
 * - combobox [expanded=false, ref=e12]: 一
 *   - option "一" [selected, ref=e13]
 * ```
 *
 * 也就是：`- <角色> "<名字>" [<属性, ref=eN>][: <值>]`，
 * **ref 在方括号里**，不是行首的 `@e1`（那是旧文档里的写法）。
 */
const parseSnapshot = (text: string): SnapshotRow[] => {
  const rows: SnapshotRow[] = []
  for (const line of text.split('\n')) {
    const trimmed = line.trim()
    if (!trimmed) continue
    const indent = line.length - line.trimStart().length
    // - 角色 "名字" [属性, ref=eN]: 值
    const match = /^-\s+([A-Za-z0-9_-]+)(?:\s+"([^"]*)")?(?:\s+\[([^\]]*)\])?(?::\s*(.*))?$/.exec(
      trimmed,
    )
    if (!match) {
      rows.push({ ref: '', text: trimmed, role: '', depth: Math.floor(indent / 2) })
      continue
    }
    const attrs = match[3] ?? ''
    const refMatch = /(?:^|[\s,])ref=([A-Za-z0-9_-]+)/.exec(attrs)
    const name = match[2] ?? ''
    const value = match[4] ?? ''
    const rest = [name, attrs.replace(/ref=[A-Za-z0-9_-]+\s*,?/, '').replace(/,\s*$/, ''), value]
      .filter(Boolean)
      .join(' ')
    rows.push({
      ref: refMatch?.[1] ?? '',
      text: rest,
      role: match[1] ?? '',
      depth: Math.floor(indent / 2),
    })
  }
  return rows
}

/** 读 a11y 树 */
const refreshSnapshot = async (delta = false): Promise<void> => {
  const result = delta
    ? await runCmd(['snapshot', '--delta'], { quiet: true })
    : await runCmd(['snapshot', '-i'], { quiet: true })
  if (!result?.ok) {
    message.error('读取页面结构失败')
    return
  }
  const rows = parseSnapshot(result.stdout)
  if (delta) snapshotDelta.value = rows
  else snapshotRows.value = rows
}

/** 解析 console 输出 —— 兼容整段 JSON 与逐行 JSON */
const parseConsole = (text: string): ConsoleEntry[] => {
  const trimmed = text.trim()
  if (!trimmed) return []
  const entries: ConsoleEntry[] = []
  let index = 0
  const push = (item: unknown): void => {
    if (typeof item === 'string') {
      entries.push({ id: (index += 1), level: 'log', text: item })
      return
    }
    if (item && typeof item === 'object') {
      const record = item as Record<string, unknown>
      const level = String(record.level ?? record.type ?? record.severity ?? 'log').toLowerCase()
      const body = String(record.text ?? record.message ?? record.args ?? JSON.stringify(record))
      const kind = level.includes('error') ? 'error' : level.includes('warn') ? 'warn' : 'log'
      entries.push({ id: (index += 1), level: kind, text: body })
      return
    }
    entries.push({ id: (index += 1), level: 'log', text: String(item) })
  }
  try {
    const parsed = JSON.parse(trimmed) as unknown
    if (Array.isArray(parsed)) {
      parsed.forEach(push)
      return entries
    }
    push(parsed)
    return entries
  } catch {
    // 不是 JSON —— 按纯文本逐行处理
    trimmed.split('\n').forEach((line) => push(line.trim()))
    return entries
  }
}

/** 读 console 与错误 */
const refreshConsole = async (): Promise<void> => {
  const [consoleResult, errorsResult] = await Promise.all([
    runCmd(['console'], { quiet: true }),
    runCmd(['errors'], { quiet: true }),
  ])
  consoleEntries.value = parseConsole(consoleResult?.stdout ?? '')
  errorCount.value = (errorsResult?.stdout ?? '').split('\n').filter((line) => line.trim()).length
}

/** 复制一个元素 ref —— agent 直接可用 */
const copyRef = async (ref: string): Promise<void> => {
  // 复制成 `@e5` —— 两种写法 agent-browser 都认，带 @ 更不容易误当成普通文本。
  await copyText(ref.startsWith('@') ? ref : `@${ref}`, ref)
}

/** 打开检查器并切到某个页签 */
const openInspector = async (tab: InspectorTab): Promise<void> => {
  inspectorOpen.value = true
  inspectorTab.value = tab
  if (tab === 'snapshot') await refreshSnapshot()
  if (tab === 'console') await refreshConsole()
}

// ────────────────────────────── 菜单动作 ──────────────────────────────

/**
 * 待确认的破坏性操作。
 *
 * 这几项清的是**共享 daemon 会话**的登录态 —— 用户可能把自己和 agent 一起登出，
 * 所以不能一点就执行。
 */
interface PendingConfirm {
  /** 弹窗标题 */
  title: string
  /** 后果说明 */
  detail: string
  /** 确认按钮上的字 */
  confirmLabel: string
  /** 真正要做的事 */
  run: () => Promise<void>
}

/** 待确认的破坏性操作 —— 弹窗里等用户点头 */
const pendingConfirm = ref<PendingConfirm | null>(null)

/** 破坏性操作 —— 先问一句 */
const requestConfirm = (pending: PendingConfirm): void => {
  pendingConfirm.value = pending
}

/** 用户点头了 —— 真的做 */
const confirmPending = async (): Promise<void> => {
  const pending = pendingConfirm.value
  if (!pending) return
  pendingConfirm.value = null
  await pending.run()
}

/** 执行一个菜单动作 */
const runMenuAction = async (key: string): Promise<void> => {
  switch (key) {
    case 'capture.copyShot':
      await copyViewportShot()
      break
    case 'capture.saveShot':
      await saveViewportShot()
      break
    case 'capture.fullShot':
      await saveFullShot()
      break
    case 'capture.pdf':
      await exportPdf()
      break
    case 'capture.copySource':
      await copySource()
      break
    case 'page.copyLink':
      await copyText(currentUrl.value, '链接地址')
      break
    case 'page.openExternal':
      await openInSystemBrowser(currentUrl.value)
      break
    case 'page.print':
      // 打印走系统 —— 应用自己没法调浏览器的打印对话框
      await openInSystemBrowser(currentUrl.value)
      break
    case 'session.saveState':
      // `state save` 必须给一个路径 —— 不给会报错
      await runCmd(['state', 'save', await browserStatePath()])
      break
    case 'session.profiles':
      await showProfiles()
      break
    case 'danger.clearCookies':
      requestConfirm({
        title: '清理 Cookie？',
        detail: '会清掉这个浏览器会话的 Cookie —— 共享同一个 daemon 的 agent 也会被登出。',
        confirmLabel: '清理 Cookie',
        run: async () => {
          await runCmd(['cookies', 'clear'])
        },
      })
      break
    case 'danger.clearStorage':
      requestConfirm({
        title: '清理本地存储？',
        detail: '会清掉 localStorage 与 sessionStorage —— 共享同一个 daemon 的 agent 也会受影响。',
        confirmLabel: '清理本地存储',
        run: async () => {
          // `storage` 后面要先说清是哪一种存储 —— 不给类型会报错
          await runCmd(['storage', 'local', 'clear'])
          await runCmd(['storage', 'session', 'clear'])
        },
      })
      break
    case 'danger.clearCache':
      requestConfirm({
        title: '清理缓存？',
        detail: '会删掉这个会话的 CacheStorage —— 共享同一个 daemon 的 agent 也会受影响。',
        confirmLabel: '清理缓存',
        run: async () => {
          await runCmd([
            'eval',
            'caches.keys().then(keys => Promise.all(keys.map(key => caches.delete(key))))',
          ])
        },
      })
      break
    case 'session.reconnect':
      await disconnectStream()
      await connectStream()
      break
    case 'danger.close':
      requestConfirm({
        title: '关闭浏览器会话？',
        detail: '会关掉整个 agent-browser 会话 —— 正在用这个浏览器的 agent 会一起断掉。',
        confirmLabel: '关闭会话',
        run: async () => {
          await runCmd(['close'])
        },
      })
      break
    default:
      break
  }
}

/** 在系统浏览器里打开 —— 外链一律交系统浏览器 */
const openInSystemBrowser = async (url: string): Promise<void> => {
  if (!url) {
    message.warning('当前没有页面地址')
    return
  }
  try {
    await openExternal(url)
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    message.error(`在系统浏览器中打开失败：${detail}`)
  }
}

/** 列出 profile —— 输出直接给人看 */
const showProfiles = async (): Promise<void> => {
  const result = await runCmd(['profiles'], { quiet: true })
  if (!result?.ok) {
    message.error('读取 profile 列表失败')
    return
  }
  const text = result.stdout.trim()
  message.info(text || '没有可用的 profile')
}

/**
 * 上次发给浏览器的视口尺寸。
 *
 * 尺寸没变就别重复发 —— 每发一次就是一个进程，而且改视口又会触发新帧。
 */
let appliedViewportSize: { width: number; height: number } | null = null

/** 视口尺寸预设 */
const applyViewportPreset = async (preset: ViewportPreset): Promise<void> => {
  viewportPreset.value = preset
  let width = 0
  let height = 0
  if (preset === 'follow') {
    const area = canvasSize()
    width = Math.round(area.width)
    height = Math.round(area.height)
  } else {
    width = VIEWPORT_PRESETS[preset].width
    height = VIEWPORT_PRESETS[preset].height
  }
  if (!width || !height) return
  if (appliedViewportSize?.width === width && appliedViewportSize?.height === height) return
  appliedViewportSize = { width, height }
  await runCmd(['set', 'viewport', String(width), String(height)])
}

/** 缩放档位 */
const applyZoom = (mode: ZoomMode): void => {
  zoom.value = mode
}

/** 点了页面菜单里的一个项 */
const onMenuItem = async (item: MenuItem): Promise<void> => {
  if (item.children) {
    openSubmenu.value = openSubmenu.value === item.key ? null : item.key
    return
  }
  pageMenuOpen.value = false
  openSubmenu.value = null
  await runMenuAction(item.key)
}

/** 点了页面菜单里的一个子项 */
const onMenuChild = async (item: MenuItem, child: MenuChild): Promise<void> => {
  pageMenuOpen.value = false
  openSubmenu.value = null
  if (item.key === 'view.viewport') {
    await applyViewportPreset(child.key.replace('viewport.', '') as ViewportPreset)
    return
  }
  if (item.key === 'view.zoom') {
    applyZoom(child.key.replace('zoom.', '') as ZoomMode)
    return
  }
  if (item.key === 'view.inspector') {
    await openInspector(child.key.replace('inspector.', '') as InspectorTab)
  }
}

/** 点了视口右键菜单 */
const onContextItem = async (item: MenuItem): Promise<void> => {
  closeContextMenu()
  switch (item.key) {
    case 'ctx.copyLink':
      await copyText(currentUrl.value, '链接地址')
      break
    case 'ctx.newTab': {
      const url = currentUrl.value
      const id = `tab-${Date.now()}-${tabs.value.length}`
      tabs.value = [
        ...tabs.value,
        {
          id,
          title: hostnameOf(url) || '新标签',
          url,
          favicon: faviconOf(url),
          content: true,
        },
      ]
      activeTabId.value = id
      await runCmd(['tab', 'new', url], { quiet: true })
      break
    }
    case 'ctx.openExternal':
      await openInSystemBrowser(currentUrl.value)
      break
    case 'ctx.inspect':
      await openInspector('snapshot')
      break
    case 'ctx.viewSource':
      await viewSource()
      break
    default:
      break
  }
}

/** 右键菜单的估算尺寸 —— 用来把菜单留在视口里 */
const CONTEXT_MENU_WIDTH = 220
const CONTEXT_MENU_HEIGHT = 160

/**
 * 视口右键。
 *
 * 菜单是**绝对定位在 .viewport 里**的（naive-ui 的 x/y 是相对触发元素的，
 * 而这个菜单没有触发元素，定位会错），所以坐标要相对 .viewport 算。
 */
const onViewportContextMenu = (event: MouseEvent): void => {
  event.preventDefault()
  const host = viewportRef.value
  if (!host) return
  const rect = host.getBoundingClientRect()
  const maxX = Math.max(0, host.clientWidth - CONTEXT_MENU_WIDTH)
  const maxY = Math.max(0, host.clientHeight - CONTEXT_MENU_HEIGHT)
  contextMenuPos.value = {
    x: Math.min(Math.max(0, event.clientX - rect.left), maxX),
    y: Math.min(Math.max(0, event.clientY - rect.top), maxY),
  }
  contextMenuOpen.value = true
  focusFirstMenuItem('.menu-context .menu-item')
}

// ────────────────────────────── 菜单键盘 ──────────────────────────────

/** 关掉页面菜单 */
const closePageMenu = (): void => {
  pageMenuOpen.value = false
  openSubmenu.value = null
}

/** 关掉视口右键菜单 */
const closeContextMenu = (): void => {
  contextMenuOpen.value = false
}

/**
 * 菜单的方向键导航。
 *
 * 自定义菜单没有 naive-ui 那套键盘支持 —— 自己补上：
 * ↑↓ 在菜单项之间移动，Home/End 跳首尾，Esc 关闭。
 */
const onMenuKeydown = (event: KeyboardEvent, close: () => void): void => {
  const menu = event.currentTarget as HTMLElement | null
  if (!menu) return
  const items = Array.from(menu.querySelectorAll<HTMLElement>('.menu-item'))
  if (!items.length) return
  const index = items.indexOf(document.activeElement as HTMLElement)
  const focusAt = (position: number): void => {
    event.preventDefault()
    items[position]?.focus()
  }
  switch (event.key) {
    case 'ArrowDown':
      focusAt(index + 1 >= items.length ? 0 : index + 1)
      break
    case 'ArrowUp':
      focusAt(index - 1 < 0 ? items.length - 1 : index - 1)
      break
    case 'Home':
      focusAt(0)
      break
    case 'End':
      focusAt(items.length - 1)
      break
    case 'Escape':
      event.preventDefault()
      close()
      break
    default:
      break
  }
}

/** 菜单打开后把焦点放到第一项 —— 键盘用户得能直接操作 */
const focusFirstMenuItem = (selector: string): void => {
  void nextTick(() => {
    document.querySelector<HTMLElement>(selector)?.focus()
  })
}

/** 右键菜单开着的时候，点外面关掉 */
const onDocumentPointerDown = (event: MouseEvent): void => {
  if (!contextMenuOpen.value) return
  const target = event.target as HTMLElement | null
  if (target?.closest?.('.menu-context')) return
  closeContextMenu()
}

// ────────────────────────────── 事件 ──────────────────────────────

/** 收到帧 */
const handleFrame = (payload: BrowserFrameEvent): void => {
  const tab = activeTab.value
  // 新建的空标签不显示上一个页面的画面 ——
  // agent-browser 的 daemon 还是那个 daemon，帧是上一个页面的。
  if (tab && !tab.url && !tab.content) return
  if (tab) tab.content = true
  frameMeta.value = payload.metadata
  // 只留最新一帧 —— 绘制交给单一的 rAF 循环
  pendingFrame = payload
  scheduleFrameDraw()
}

/** 收到真实 URL */
const handleUrl = (payload: BrowserUrlEvent): void => {
  currentUrl.value = payload.url
  const tab = activeTab.value
  if (tab && payload.url) {
    tab.url = payload.url
    tab.content = true
    // 标题还停在占位符上时 —— 先拿域名顶上（真实标题由 refreshTitle 补）
    if (!tab.title || tab.title === '起始页') tab.title = hostnameOf(payload.url)
    if (!tab.favicon) tab.favicon = faviconOf(payload.url)
  }
}

/**
 * 收到流状态。
 *
 * 载荷里**缺的字段保留旧值** —— `!undefined` 会把一个没有 connected 字段的
 * 状态消息误判成「浏览器断开」。
 */
const handleStatus = (payload: BrowserStatusEvent): void => {
  const previous = stream.value
  const connected = payload.connected ?? previous?.connected ?? false
  const screencasting = payload.screencasting ?? previous?.screencasting ?? false
  const viewportWidth = payload.viewportWidth ?? previous?.viewportWidth ?? null
  const viewportHeight = payload.viewportHeight ?? previous?.viewportHeight ?? null
  stream.value = {
    enabled: true,
    port: previous?.port ?? null,
    connected,
    screencasting,
    viewportWidth,
    viewportHeight,
  }
  // 只有载荷里真的带了 connected 才更新断流状态
  if (typeof payload.connected === 'boolean') streamBroken.value = !payload.connected
}

/** 空流状态 */
const emptyStream = (): StreamStatus => ({
  enabled: false,
  port: null,
  connected: false,
  screencasting: false,
  viewportWidth: null,
  viewportHeight: null,
})

/** 流断了 */
const handleDisconnected = (): void => {
  streamBroken.value = true
  stream.value = { ...(stream.value ?? emptyStream()), connected: false, screencasting: false }
}

// ────────────────────────────── 生命周期 ──────────────────────────────

/** 卸载时要解绑的监听 */
const unlisteners: (() => void)[] = []

/** 窗口尺寸变了 —— 延迟处理 */
let resizeTimer: number | null = null

/**
 * 窗口尺寸变了：重画画面（缩放比是按窗口算的），
 * 「跟随窗口」时把浏览器的视口也调成窗口大小。
 *
 * 防抖放到 450ms —— resize 会连着来，每次都 spawn 一个进程扛不住。
 * **不重跑 status** —— 安装状态跟窗口大小没关系。
 */
const onWindowResize = (): void => {
  if (resizeTimer !== null) window.clearTimeout(resizeTimer)
  resizeTimer = window.setTimeout(() => {
    resizeTimer = null
    redraw()
    if (viewportPreset.value === 'follow') void applyViewportPreset('follow')
  }, 450)
}

/** 重新检测安装状态 */
const reloadStatus = async (): Promise<void> => {
  try {
    status.value = await getBrowserStatus()
    statusError.value = ''
  } catch (error) {
    statusError.value = error instanceof Error ? error.message : String(error)
  }
  // 状态说内核没装时，再单独问一次 ——
  // 用户可能刚在终端里跑完 `agent-browser install`，状态是上一次的。
  if (status.value?.installed && !status.value.engineReady) {
    try {
      const ready = await isBrowserEngineReady()
      if (ready) status.value = { ...status.value, engineReady: true }
    } catch {
      // 探测失败就按原来的状态显示
    }
  }
}

/**
 * 挂事件监听。
 *
 * `listen()` 返回的是 Promise —— 组件可能在这期间就被卸载了。
 * 那时 unlisten 还没到手，监听器就会**永久**留在事件总线上
 * （这个页面不进 KeepAlive，每进出一次就泄 4 个，还带着已销毁组件的闭包）。
 */
const bindListeners = async (): Promise<void> => {
  const binders: (() => Promise<() => void>)[] = [
    () => onBrowserFrame(handleFrame),
    () => onBrowserUrl(handleUrl),
    () => onBrowserStatus(handleStatus),
    () => onBrowserDisconnected(handleDisconnected),
  ]
  for (const bind of binders) {
    // 已经卸载了就别再注册
    if (disposed) return
    const unlisten = await bind()
    if (disposed) {
      // 等待期间被卸载了 —— 当场解掉，别留在事件总线上
      unlisten()
      return
    }
    unlisteners.push(unlisten)
  }
}

onMounted(async () => {
  ticker = window.setInterval(() => {
    now.value = Date.now()
  }, 1000)
  window.addEventListener('resize', onWindowResize)
  document.addEventListener('mousedown', onDocumentPointerDown)

  // 先挂监听再取状态 —— 反过来的话中间来的帧会丢
  await bindListeners()
  if (disposed) return

  await reloadStatus()
  if (disposed) return

  // 已经开着会话时，把流接上
  if (status.value?.installed && status.value.engineReady && status.value.connected) {
    // 流在出帧 —— 浏览器那边已经有页面了
    const tab = activeTab.value
    if (tab) tab.content = true
    await connectStream({ quiet: true })
    // 把 daemon 那边当前页面的地址同步过来 ——
    // 不然会留一个「起始页」的空标签，daemon 的画面贴到它上面。
    await syncCurrentPage()
  }
})

onBeforeUnmount(() => {
  disposed = true
  if (ticker !== null) {
    window.clearInterval(ticker)
    ticker = null
  }
  if (resizeTimer !== null) {
    window.clearTimeout(resizeTimer)
    resizeTimer = null
  }
  if (moveTimer !== null) {
    window.clearTimeout(moveTimer)
    moveTimer = null
  }
  if (frameRaf !== null) {
    window.cancelAnimationFrame(frameRaf)
    frameRaf = null
  }
  if (currentBitmap) {
    releaseBitmap(currentBitmap)
    currentBitmap = null
  }
  window.removeEventListener('resize', onWindowResize)
  document.removeEventListener('mousedown', onDocumentPointerDown)
  for (const unlisten of unlisteners.splice(0)) unlisten()
  void disconnectStream()
})

/** 地址框里的文字跟着真实 URL 走（用户正在编辑时不动） */
watch(currentUrl, (url) => {
  if (!addressFocused.value) addressDraft.value = url
})

/** 缩放变了要重画 */
watch(zoom, () => {
  redraw()
})

/** 页面菜单打开后，焦点落到第一项 —— 键盘用户得能直接操作 */
watch(pageMenuOpen, (open) => {
  if (open) focusFirstMenuItem('.menu-main .menu-item')
})
</script>

<template>
  <section class="browser-view">
    <!-- 没装 agent-browser / 没下内核：先解决这个，别的都做不了 -->
    <div v-if="setupState" class="setup">
      <div class="setup-card">
        <NIcon :size="22" class="setup-icon">
          <TriangleAlert />
        </NIcon>
        <h1 class="setup-title">{{ setupTitle }}</h1>
        <p class="setup-sub">{{ setupSub }}</p>
        <code v-if="setupCommand" class="setup-command">{{ setupCommand }}</code>
        <NButton size="small" @click="reloadStatus">重新检测</NButton>
      </div>
    </div>

    <template v-else>
      <!-- 标签栏 -->
      <div class="tab-bar">
        <div class="tab-strip" role="tablist" aria-label="浏览器标签页">
          <div
            v-for="tab in tabs"
            :key="tab.id"
            class="tab"
            :class="{ active: tab.id === activeTabId }"
          >
            <button
              type="button"
              class="tab-main"
              role="tab"
              :aria-selected="tab.id === activeTabId"
              aria-controls="browser-viewport-panel"
              @click="selectTab(tab.id)"
            >
              <img
                v-if="tab.favicon"
                class="tab-favicon"
                :src="tab.favicon"
                alt=""
                @error="onFaviconError(tab)"
              />
              <NIcon v-else :size="12" class="tab-favicon-icon">
                <Globe />
              </NIcon>
              <EllipsisText class="tab-title" :text="tab.title" />
            </button>
            <button
              type="button"
              class="tab-close"
              :aria-label="`关闭标签 ${tab.title}`"
              @click="closeTab(tab.id)"
            >
              <NIcon :size="12">
                <X />
              </NIcon>
            </button>
          </div>
        </div>
        <NTooltip :delay="300">
          <template #trigger>
            <button type="button" class="icon-button" aria-label="新建标签页" @click="newTab">
              <NIcon :size="15">
                <Plus />
              </NIcon>
            </button>
          </template>
          新建标签页
        </NTooltip>
      </div>

      <!-- 地址栏 -->
      <div class="address-bar">
        <NTooltip :delay="300">
          <template #trigger>
            <button type="button" class="icon-button" aria-label="后退" @click="goBack">
              <NIcon :size="15">
                <ArrowLeft />
              </NIcon>
            </button>
          </template>
          后退
        </NTooltip>
        <NTooltip :delay="300">
          <template #trigger>
            <button type="button" class="icon-button" aria-label="前进" @click="goForward">
              <NIcon :size="15">
                <ArrowRight />
              </NIcon>
            </button>
          </template>
          前进
        </NTooltip>
        <NTooltip :delay="300">
          <template #trigger>
            <button type="button" class="icon-button" aria-label="刷新" @click="goReload">
              <NIcon :size="15">
                <RefreshCw />
              </NIcon>
            </button>
          </template>
          刷新
        </NTooltip>

        <div class="address-field">
          <NIcon v-if="isSecure" :size="13" class="address-icon secure">
            <Lock />
          </NIcon>
          <NIcon v-else-if="isPlainHttp" :size="13" class="address-icon warn">
            <TriangleAlert />
          </NIcon>
          <NInput
            v-model:value="addressDraft"
            size="small"
            class="address-input"
            placeholder="输入网址后回车打开"
            aria-label="地址栏"
            @keydown.enter="openAddress"
            @focus="onAddressFocus"
            @blur="onAddressBlur"
          />
        </div>

        <!-- 页面菜单：视图 / 捕获 / 页面 / 会话 / 危险区 -->
        <NPopover
          v-model:show="pageMenuOpen"
          trigger="click"
          placement="bottom-end"
          :show-arrow="false"
          raw
        >
          <template #trigger>
            <button type="button" class="icon-button" aria-label="页面菜单">
              <NIcon :size="15">
                <MoreHorizontal />
              </NIcon>
            </button>
          </template>
          <div
            class="menu menu-main"
            role="menu"
            aria-label="页面菜单"
            @keydown="(event: KeyboardEvent) => onMenuKeydown(event, closePageMenu)"
          >
            <div v-for="group in pageMenuGroups" :key="group.title" class="menu-group">
              <div class="menu-group-title">{{ group.title }}</div>
              <template v-for="item in group.items" :key="item.key">
                <button
                  type="button"
                  class="menu-item"
                  role="menuitem"
                  :class="{ danger: item.danger }"
                  @click="onMenuItem(item)"
                >
                  <NIcon :size="13" class="menu-item-icon">
                    <component :is="item.icon" />
                  </NIcon>
                  <span class="menu-item-label">{{ item.label }}</span>
                  <NIcon v-if="item.children" :size="12" class="menu-item-arrow">
                    <ArrowRight />
                  </NIcon>
                </button>
                <div v-if="item.children && openSubmenu === item.key" class="menu-submenu">
                  <button
                    v-for="child in item.children"
                    :key="child.key"
                    type="button"
                    class="menu-item"
                    role="menuitem"
                    @click="onMenuChild(item, child)"
                  >
                    <span class="menu-item-check" aria-hidden="true">
                      <NIcon v-if="child.checked" :size="12">
                        <Check />
                      </NIcon>
                    </span>
                    <span class="menu-item-label">{{ child.label }}</span>
                  </button>
                </div>
              </template>
            </div>
          </div>
        </NPopover>
      </div>

      <!-- 视口 -->
      <div
        id="browser-viewport-panel"
        ref="viewportRef"
        class="viewport"
        role="tabpanel"
        aria-label="浏览器页面"
      >
        <canvas
          ref="canvasRef"
          class="viewport-canvas"
          tabindex="0"
          role="application"
          :aria-label="viewportLabel"
          @mousedown="onCanvasMouseDown"
          @mouseup="onCanvasMouseUp"
          @mousemove="onCanvasMouseMove"
          @wheel="onCanvasWheel"
          @keydown="onCanvasKeydown"
          @keyup="onCanvasKeyup"
          @contextmenu="onViewportContextMenu"
        ></canvas>

        <!-- 没打开任何页面：起始页 -->
        <div v-if="!hasPage" class="start-page">
          <p class="start-title">打开一个页面开始</p>
          <p class="start-sub">输入网址后回车 —— 页面由 agent-browser 打开，画面会显示在这里。</p>
          <div class="start-field">
            <NInput
              v-model:value="addressDraft"
              size="small"
              placeholder="https://example.com"
              aria-label="起始页地址输入"
              @keydown.enter="openAddress"
            />
            <NButton size="small" type="primary" @click="openAddress">打开</NButton>
          </div>
        </div>

        <!-- 流没连上 -->
        <div v-else-if="connectionLabel !== '流已连接'" class="viewport-note">
          <NIcon :size="15">
            <Unplug />
          </NIcon>
          <span>{{ connectionLabel }}</span>
          <NButton size="tiny" secondary @click="connectStream()">重新连接流</NButton>
        </div>

        <!-- 正在操作（只显示我们自己发的命令） -->
        <div v-if="overlayVisible" class="agent-overlay">
          <span class="agent-overlay-dot" aria-hidden="true"></span>
          <span>{{ overlayText }}</span>
        </div>

        <!-- 检查器抽屉：从右侧浮出，盖在视口上 -->
        <aside v-if="inspectorOpen" class="inspector" aria-label="检查器">
          <header class="inspector-head">
            <div class="inspector-tabs" role="tablist" aria-label="检查器页签">
              <button
                id="inspector-tab-snapshot"
                type="button"
                class="inspector-tab"
                role="tab"
                aria-controls="inspector-panel-snapshot"
                :aria-selected="inspectorTab === 'snapshot'"
                :tabindex="inspectorTab === 'snapshot' ? 0 : -1"
                :class="{ active: inspectorTab === 'snapshot' }"
                @click="inspectorTab = 'snapshot'"
              >
                Snapshot
              </button>
              <button
                id="inspector-tab-console"
                type="button"
                class="inspector-tab"
                role="tab"
                aria-controls="inspector-panel-console"
                :aria-selected="inspectorTab === 'console'"
                :tabindex="inspectorTab === 'console' ? 0 : -1"
                :class="{ active: inspectorTab === 'console' }"
                @click="inspectorTab = 'console'"
              >
                Console
                <span v-if="errorCount" class="inspector-badge" aria-label="错误数">{{
                  errorCount
                }}</span>
              </button>
              <button
                id="inspector-tab-activity"
                type="button"
                class="inspector-tab"
                role="tab"
                aria-controls="inspector-panel-activity"
                :aria-selected="inspectorTab === 'activity'"
                :tabindex="inspectorTab === 'activity' ? 0 : -1"
                :class="{ active: inspectorTab === 'activity' }"
                @click="inspectorTab = 'activity'"
              >
                命令记录
              </button>
            </div>
            <button
              type="button"
              class="icon-button"
              aria-label="关闭检查器"
              @click="inspectorOpen = false"
            >
              <NIcon :size="14">
                <X />
              </NIcon>
            </button>
          </header>

          <!-- Snapshot -->
          <div
            v-if="inspectorTab === 'snapshot'"
            id="inspector-panel-snapshot"
            class="inspector-body"
            role="tabpanel"
            aria-labelledby="inspector-tab-snapshot"
          >
            <div class="inspector-toolbar">
              <NButton size="tiny" secondary @click="refreshSnapshot()">刷新</NButton>
              <NButton size="tiny" secondary @click="refreshSnapshot(true)">增量</NButton>
            </div>
            <div v-if="snapshotDelta.length" class="snapshot-delta">
              <div class="snapshot-delta-title">增量（上次之后的变化）</div>
              <div
                v-for="row in snapshotDelta"
                :key="`d-${row.ref}-${row.text}`"
                class="snapshot-row"
              >
                <code class="snapshot-ref">{{ row.ref }}</code>
                <EllipsisText class="snapshot-text" :text="row.text" />
              </div>
            </div>
            <div v-if="!snapshotRows.length" class="inspector-empty">
              还没有页面结构 —— 点「刷新」读取。
            </div>
            <div
              v-for="row in snapshotRows"
              :key="`${row.ref}-${row.text}`"
              class="snapshot-row"
              :style="{ paddingLeft: `${row.depth * 12}px` }"
            >
              <code v-if="row.ref" class="snapshot-ref">{{ row.ref }}</code>
              <span v-else class="snapshot-ref empty">—</span>
              <span v-if="row.role" class="snapshot-role">{{ row.role }}</span>
              <EllipsisText class="snapshot-text" :text="row.text" />
              <button
                v-if="row.ref"
                type="button"
                class="snapshot-copy"
                :aria-label="`复制 ${row.ref}`"
                @click="copyRef(row.ref)"
              >
                复制
              </button>
            </div>
          </div>

          <!-- Console -->
          <div
            v-else-if="inspectorTab === 'console'"
            id="inspector-panel-console"
            class="inspector-body"
            role="tabpanel"
            aria-labelledby="inspector-tab-console"
          >
            <div class="inspector-toolbar">
              <NButton size="tiny" secondary @click="refreshConsole()">刷新</NButton>
              <span v-if="errorCount" class="inspector-error-count">{{ errorCount }} 个错误</span>
            </div>
            <div v-if="!consoleEntries.length" class="inspector-empty">控制台是空的。</div>
            <div
              v-for="entry in consoleEntries"
              :key="entry.id"
              class="console-row"
              :class="entry.level"
            >
              <span class="console-level">{{ entry.level }}</span>
              <span class="console-text">{{ entry.text }}</span>
            </div>
          </div>

          <!-- 命令记录 —— **只能**记我们自己发的，agent 的看不到 -->
          <div
            v-else
            id="inspector-panel-activity"
            class="inspector-body"
            role="tabpanel"
            aria-labelledby="inspector-tab-activity"
          >
            <div class="inspector-hint">
              这里只记**经这个页面下发**的命令。agent 通过 MCP 直连同一个 daemon，
              它发的命令不经过这里 —— 所以看不到。
            </div>
            <div v-if="!activityLog.length" class="inspector-empty">还没有命令。</div>
            <div v-for="entry in activityLog" :key="entry.id" class="activity-row">
              <span class="activity-command">{{ entry.command }}</span>
              <EllipsisText class="activity-args" :text="entry.args" />
              <span class="activity-result" :class="entry.ok ? 'ok' : 'bad'">
                {{ entry.ok ? '成功' : '失败' }}
              </span>
              <span class="activity-duration tnum">{{ entry.durationMs }}ms</span>
            </div>
          </div>
        </aside>

        <!-- 视口右键菜单：绝对定位在 .viewport 里（naive-ui 的 x/y 是相对触发元素的，这里没有触发元素） -->
        <div
          v-if="contextMenuOpen"
          class="menu menu-context"
          :style="{ left: `${contextMenuPos.x}px`, top: `${contextMenuPos.y}px` }"
          role="menu"
          aria-label="页面操作"
          @keydown="(event: KeyboardEvent) => onMenuKeydown(event, closeContextMenu)"
        >
          <button
            v-for="item in contextMenuItems"
            :key="item.key"
            type="button"
            class="menu-item"
            role="menuitem"
            @click="onContextItem(item)"
          >
            <NIcon :size="13" class="menu-item-icon">
              <component :is="item.icon" />
            </NIcon>
            <span class="menu-item-label">{{ item.label }}</span>
          </button>
        </div>
      </div>

      <!-- 状态栏 -->
      <div class="status-bar">
        <div class="status-left">
          <span class="status-item">{{ status?.version ?? 'agent-browser 未安装' }}</span>
          <span class="status-item"> 内核：{{ status?.engineReady ? '已就绪' : '未安装' }} </span>
          <span class="status-item">session：{{ status?.session ?? '—' }}</span>
        </div>
        <div class="status-center">
          <span class="status-item" :class="{ bad: connectionLabel === '浏览器断开' }">
            {{ connectionLabel }}
          </span>
        </div>
        <div class="status-right">
          <span class="status-item tnum">视口 {{ viewportSize }}</span>
          <span class="status-item tnum">缩放 {{ zoomLabel }}</span>
          <span class="status-item mode">{{ modeLabel }}</span>
        </div>
      </div>

      <!-- 破坏性操作的二次确认 -->
      <NModal
        :show="pendingConfirm !== null"
        preset="card"
        class="confirm-modal"
        style="width: 420px"
        :bordered="false"
        :title="pendingConfirm?.title ?? ''"
        @update:show="
          (value: boolean) => {
            if (!value) pendingConfirm = null
          }
        "
      >
        <p class="confirm-detail">{{ pendingConfirm?.detail }}</p>
        <template #footer>
          <div class="confirm-actions">
            <NButton size="small" @click="pendingConfirm = null">取消</NButton>
            <NButton size="small" type="warning" @click="confirmPending">
              {{ pendingConfirm?.confirmLabel ?? '确认' }}
            </NButton>
          </div>
        </template>
      </NModal>

      <!-- 页面源码 -->
      <NModal
        :show="sourceOpen"
        preset="card"
        class="source-modal"
        style="width: 720px"
        :bordered="false"
        title="页面源码"
        @update:show="(value: boolean) => (sourceOpen = value)"
      >
        <pre class="source-view">{{ sourceText }}</pre>
      </NModal>
    </template>
  </section>
</template>

<style scoped>
/* 页面根 —— 撑满内容区，内部三段固定高度，剩下的是视口 */
.browser-view {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  background: var(--c-bg);
}

/* ── 标签栏 ── */

.tab-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  height: 36px;
  flex: none;
  padding: 0 8px;
  border-bottom: 1px solid var(--c-border);
  background: var(--c-surface);
}

/* 标签多的时候横向滚动 */
.tab-strip {
  display: flex;
  align-items: center;
  gap: 4px;
  flex: 1;
  min-width: 0;
  height: 100%;
  overflow-x: auto;
  overflow-y: hidden;
}

.tab {
  display: flex;
  align-items: center;
  flex: none;
  max-width: 220px;
  height: 26px;
  padding-right: 2px;
  border: 1px solid transparent;
  border-radius: var(--radius-sm);
  color: var(--c-text-2);
}

.tab:hover {
  background: var(--c-surface-sunken);
}

.tab.active {
  border-color: var(--c-border-strong);
  background: var(--c-surface);
  color: var(--c-text);
}

.tab-main {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 0;
  height: 100%;
  padding: 0 4px 0 8px;
  border: 0;
  background: transparent;
  color: inherit;
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}

.tab-favicon,
.tab-favicon-icon {
  width: 12px;
  height: 12px;
  flex: none;
  color: var(--c-text-4);
}

.tab-favicon {
  object-fit: contain;
}

.tab-title {
  font-size: 12px;
}

.tab-close {
  display: grid;
  place-items: center;
  width: 18px;
  height: 18px;
  flex: none;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-text-4);
  cursor: pointer;
}

.tab-close:hover {
  background: var(--c-surface-sunken);
  color: var(--c-text);
}

/* ── 地址栏 ── */

.address-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  height: 40px;
  flex: none;
  padding: 0 8px;
  border-bottom: 1px solid var(--c-border);
  background: var(--c-surface);
}

.icon-button {
  display: grid;
  place-items: center;
  width: 28px;
  height: 28px;
  flex: none;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-text-2);
  cursor: pointer;
}

.icon-button:hover {
  background: var(--c-surface-sunken);
  color: var(--c-text);
}

.address-field {
  display: flex;
  align-items: center;
  gap: 6px;
  flex: 1;
  min-width: 0;
  height: 28px;
  margin: 0 4px;
  padding: 0 8px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface-sunken);
}

.address-field:focus-within {
  border-color: var(--c-border-strong);
  background: var(--c-surface);
}

.address-icon {
  flex: none;
}

.address-icon.secure {
  color: var(--c-success);
}

.address-icon.warn {
  color: var(--c-warning);
}

.address-input {
  flex: 1;
  min-width: 0;
}

/* ── 视口 ── */

.viewport {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  background: var(--c-surface-sunken);
}

.viewport-canvas {
  display: block;
  width: 100%;
  height: 100%;
  outline: none;
}

.viewport-canvas:focus-visible {
  outline: 1px solid var(--c-border-strong);
  outline-offset: -1px;
}

/* 起始页 */
.start-page {
  position: absolute;
  inset: 0;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 24px;
  background: var(--c-surface-sunken);
}

.start-title {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
  color: var(--c-text);
}

.start-sub {
  margin: 0;
  max-width: 420px;
  font-size: 12px;
  color: var(--c-text-3);
  text-align: center;
}

.start-field {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 420px;
  max-width: 100%;
  margin-top: 4px;
}

/* 流没连上 */
.viewport-note {
  position: absolute;
  top: 12px;
  left: 50%;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface);
  color: var(--c-text-2);
  font-size: 12px;
  transform: translateX(-50%);
}

/* 正在操作 —— 只在我们自己发命令时露，不去猜 agent */
.agent-overlay {
  position: absolute;
  top: 12px;
  right: 12px;
  display: flex;
  align-items: center;
  gap: 6px;
  max-width: 280px;
  padding: 6px 10px;
  border: 1px solid var(--c-border-strong);
  border-radius: var(--radius);
  background: var(--c-surface);
  color: var(--c-text-2);
  font-size: 12px;
}

.agent-overlay-dot {
  width: 6px;
  height: 6px;
  flex: none;
  border-radius: 50%;
  background: var(--c-accent);
}

/* ── 检查器抽屉 ── */

.inspector {
  position: absolute;
  top: 0;
  right: 0;
  bottom: 0;
  z-index: 2;
  display: flex;
  flex-direction: column;
  width: 360px;
  max-width: 60%;
  border-left: 1px solid var(--c-border);
  background: var(--c-surface);
}

.inspector-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  height: 36px;
  flex: none;
  padding: 0 6px 0 10px;
  border-bottom: 1px solid var(--c-border);
}

.inspector-tabs {
  display: flex;
  align-items: center;
  gap: 2px;
}

.inspector-tab {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-text-3);
  font-size: 12px;
  cursor: pointer;
}

.inspector-tab:hover {
  background: var(--c-surface-sunken);
  color: var(--c-text-2);
}

.inspector-tab.active {
  background: var(--c-surface-sunken);
  color: var(--c-text);
  font-weight: 500;
}

.inspector-badge {
  min-width: 14px;
  padding: 0 4px;
  border-radius: 999px;
  background: var(--c-danger);
  color: #ffffff;
  font-size: 10px;
  line-height: 14px;
  text-align: center;
}

.inspector-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 8px 10px 16px;
}

.inspector-toolbar {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 8px;
}

.inspector-error-count {
  font-size: 11px;
  color: var(--c-danger);
}

.inspector-empty {
  padding: 12px 0;
  color: var(--c-text-3);
  font-size: 12px;
}

.inspector-hint {
  margin-bottom: 8px;
  padding: 6px 8px;
  border-radius: var(--radius-sm);
  background: var(--c-surface-sunken);
  color: var(--c-text-3);
  font-size: 11px;
  line-height: 1.6;
}

.snapshot-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 24px;
  padding: 2px 0;
  border-bottom: 1px solid var(--c-border);
  font-size: 12px;
}

.snapshot-ref {
  flex: none;
  min-width: 34px;
  color: var(--c-accent);
  font-size: 11px;
}

.snapshot-ref.empty {
  color: var(--c-text-4);
}

/* 角色标签 —— 跟 ref 一样是次要信息，不抢正文的戏 */
.snapshot-role {
  flex: none;
  color: var(--c-text-3);
  font-size: 11px;
}

.snapshot-text {
  flex: 1;
  min-width: 0;
  color: var(--c-text-2);
}

.snapshot-copy {
  flex: none;
  height: 20px;
  padding: 0 6px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius-sm);
  background: var(--c-surface);
  color: var(--c-text-3);
  font-size: 11px;
  cursor: pointer;
}

.snapshot-copy:hover {
  border-color: var(--c-border-strong);
  color: var(--c-text);
}

.snapshot-delta {
  margin-bottom: 10px;
  padding-bottom: 6px;
  border-bottom: 1px solid var(--c-border-strong);
}

.snapshot-delta-title {
  margin-bottom: 4px;
  color: var(--c-text-3);
  font-size: 11px;
}

.console-row {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 3px 0;
  border-bottom: 1px solid var(--c-border);
  font-size: 12px;
}

.console-level {
  flex: none;
  min-width: 42px;
  color: var(--c-text-4);
  font-size: 11px;
  text-transform: uppercase;
}

.console-row.error .console-level,
.console-row.error .console-text {
  color: var(--c-danger);
}

.console-row.warn .console-level {
  color: var(--c-warning);
}

.console-text {
  flex: 1;
  min-width: 0;
  color: var(--c-text-2);
  word-break: break-word;
}

.activity-row {
  display: flex;
  align-items: center;
  gap: 8px;
  min-height: 24px;
  padding: 2px 0;
  border-bottom: 1px solid var(--c-border);
  font-size: 12px;
}

.activity-command {
  flex: none;
  min-width: 68px;
  color: var(--c-text);
}

.activity-args {
  flex: 1;
  min-width: 0;
  color: var(--c-text-3);
}

.activity-result {
  flex: none;
  font-size: 11px;
}

.activity-result.ok {
  color: var(--c-success);
}

.activity-result.bad {
  color: var(--c-danger);
}

.activity-duration {
  flex: none;
  min-width: 46px;
  color: var(--c-text-4);
  font-size: 11px;
  text-align: right;
}

/* ── 菜单 ── */

.menu {
  min-width: 208px;
  max-height: 70vh;
  overflow-y: auto;
  padding: 4px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface);
}

.menu-group {
  padding-bottom: 4px;
}

.menu-group + .menu-group {
  border-top: 1px solid var(--c-border);
  padding-top: 4px;
}

.menu-group-title {
  padding: 4px 8px 2px;
  color: var(--c-text-4);
  font-size: 11px;
}

.menu-item {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  height: 26px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-text-2);
  font-size: 13px;
  text-align: left;
  cursor: pointer;
}

.menu-item:hover {
  background: var(--c-surface-sunken);
  color: var(--c-text);
}

.menu-item.danger {
  color: var(--c-danger);
}

.menu-item.danger:hover {
  background: var(--c-surface-sunken);
  color: var(--c-danger);
}

.menu-item-icon {
  flex: none;
  color: var(--c-text-4);
}

.menu-item-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.menu-item-arrow {
  flex: none;
  color: var(--c-text-4);
}

.menu-item-check {
  display: grid;
  place-items: center;
  width: 14px;
  flex: none;
  color: var(--c-accent);
}

/* 子菜单 */
.menu-submenu {
  padding-left: 12px;
}

/* 右键菜单 —— 绝对定位在 .viewport 里 */
.context-menu {
  position: absolute;
  z-index: 3;
}

/* ── 状态栏 ── */

.status-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  height: 24px;
  flex: none;
  padding: 0 10px;
  border-top: 1px solid var(--c-border);
  background: var(--c-surface);
  color: var(--c-text-3);
  font-size: 11px;
}

.status-left,
.status-right {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}

.status-center {
  flex: none;
}

.status-item {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.status-item.bad {
  color: var(--c-danger);
}

.status-item.mode {
  color: var(--c-text-2);
}

/* ── 页面源码弹窗 ── */

.source-view {
  max-height: 60vh;
  margin: 0;
  overflow: auto;
  padding: 10px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius-sm);
  background: var(--c-surface-sunken);
  color: var(--c-text-2);
  font-family: SFMono-Regular, 'Cascadia Mono', Consolas, 'Liberation Mono', monospace;
  font-size: 12px;
  line-height: 1.6;
  white-space: pre-wrap;
  word-break: break-word;
}

/* ── 破坏性操作的二次确认 ── */

.confirm-detail {
  margin: 0;
  color: var(--c-text-2);
  font-size: 13px;
  line-height: 1.6;
}

.confirm-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}

/* ── 安装 / 内核缺失 ── */

.setup {
  display: grid;
  place-items: center;
  flex: 1;
  min-height: 0;
  padding: 24px;
}

.setup-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 8px;
  max-width: 460px;
  padding: 24px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface);
  text-align: center;
}

.setup-icon {
  color: var(--c-warning);
}

.setup-title {
  margin: 0;
  font-size: 15px;
  font-weight: 600;
}

.setup-sub {
  margin: 0;
  color: var(--c-text-2);
  font-size: 12px;
  line-height: 1.6;
}

.setup-command {
  padding: 6px 10px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius-sm);
  background: var(--c-surface-sunken);
  color: var(--c-text);
  font-family: SFMono-Regular, 'Cascadia Mono', Consolas, 'Liberation Mono', monospace;
  font-size: 12px;
}
</style>
