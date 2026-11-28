/**
 * 本机 CLI agent 探测的 Tauri command 封装。
 *
 * 探测逻辑在 Rust 侧（抄 cc-switch 的做法）：
 * 先 PATH 后兜底目录，只跑已定位到的真实可执行文件，
 * 并区分「未安装」与「已安装·无法运行」。
 */
import { invoke } from '@tauri-apps/api/core'
import { computed, ref } from 'vue'
import { hasRunningOp } from '@/composables/useNotifications'

/** 一处安装 */
export interface AgentInstall {
  /** 可执行文件路径 */
  path: string
  /** `--version` 解析出的版本 */
  version: string | null
  /** `--version` 是否跑通 */
  runnable: boolean
  /** 跑不起来时的诊断 */
  error: string | null
  /** 推断的安装来源：npm / pnpm / bun / nvm / volta / homebrew / scoop */
  source: string
  /** 是否是 PATH 解析到的那处（升级会作用的目标） */
  isPathDefault: boolean
}

/**
 * 工具箱条目的类别。
 *
 * - runtime：能被智能体当运行时跑起来（claude / codex / pi …）。
 * - tool：被别的功能调用（浏览器页驱动的 agent-browser），本身不是运行时。
 */
export type AgentKind = 'runtime' | 'tool'

/** 探测到的一个 CLI agent */
export interface AgentInfo {
  /** 稳定标识（命令名） */
  id: string
  /** 展示名 */
  name: string
  /** 命令名（终端里敲的那个） */
  command: string
  /** 类别：runtime（运行时）/ tool（工具，不是运行时） */
  kind: AgentKind
  /** 是否检测到 */
  installed: boolean
  /** 版本号；装了但跑不起来时为空 */
  version: string | null
  /** 可执行文件绝对路径（PATH 默认的那处） */
  path: string | null
  /** 装了但跑不起来的原因 */
  error: string | null
  /** 全部安装位置 */
  installs: AgentInstall[]
  /** npm 包名（可升级的才有） */
  package: string | null
  /** 安装来源 */
  source: string
  /** registry 上的最新版本 */
  latestVersion: string | null
}

/** 包操作方案（安装 / 升级 / 卸载 都是它） */
export interface PackagePlan {
  command: string
  name: string
  package: string
  /** 包管理器：npm / pnpm / bun / volta */
  manager: string
  /** 展示用的命令行 */
  commandLine: string
  /** 升级 / 卸载的目标安装路径；安装时为空 */
  path: string
  /** 实际执行的程序（一般是包管理器的绝对路径） */
  program: string
  /** 实际执行的参数 */
  args: string[]
  /** 装/升的版本（默认 latest） */
  version: string
}

/** 包操作类型 */
export type PackageOp = 'install' | 'upgrade' | 'uninstall'

export const AGENT_COMMANDS = {
  scan: 'agents_scan',
  installations: 'agents_installations',
  checkUpdates: 'agents_check_updates',
  packagePlan: 'agents_package_plan',
  packageVersions: 'agents_package_versions',
  upgrade: 'agents_upgrade',
  install: 'agents_install',
  uninstall: 'agents_uninstall',
} as const

/** 统一的错误包装：保留原始原因，便于界面直接展示 */
function fail(action: string, error: unknown): Error {
  const detail = error instanceof Error ? error.message : String(error)
  return new Error(`${action}失败：${detail}`, { cause: error })
}

/** 某个工具的最新版本 */
export interface LatestVersion {
  command: string
  latestVersion: string | null
}

/**
 * 查本地已装工具的最新版本。
 *
 * 单独调用、不挡扫描：npm registry 在慢网络下要好几秒，
 * 版本列晚点出现「有新版本」没关系。
 *
 * 只查传进来的命令（= 扫描时本地确实装上了的那些），没装的不问。
 */
export async function checkUpdates(commands: string[]): Promise<LatestVersion[]> {
  if (!commands.length) return []
  try {
    return await invoke<LatestVersion[]>(AGENT_COMMANDS.checkUpdates, { commands })
  } catch (error) {
    throw fail('检查更新', error)
  }
}

/**
 * 按需枚举某个工具的全部安装位置（每一处都跑 `--version`）。
 *
 * 主扫描只探 PATH 命中的那一处 —— 其余安装位置的版本留到用户展开时再查，
 * 否则每次扫描都要为每个候选 spawn 一次进程。
 */
export async function listInstallations(command: string): Promise<AgentInstall[]> {
  try {
    return await invoke<AgentInstall[]>(AGENT_COMMANDS.installations, { command })
  } catch (error) {
    throw fail('读取安装位置', error)
  }
}

/** 取包操作方案（前端拿它展示「将要执行什么」） */
export async function getPackagePlan(
  command: string,
  op: PackageOp,
  version?: string,
): Promise<PackagePlan> {
  try {
    const plan = await invoke<PackagePlan>(AGENT_COMMANDS.packagePlan, {
      command,
      op,
      version: version ?? null,
    })
    // 后端没给方案就别往下走（不然界面会拿着空数据渲染）
    if (!plan?.commandLine) throw new Error('后端没有返回操作方案')
    return plan
  } catch (error) {
    throw fail('获取操作方案', error)
  }
}

/** 某个包能装的版本（新 → 旧） */
export async function getPackageVersions(command: string): Promise<string[]> {
  try {
    return await invoke<string[]>(AGENT_COMMANDS.packageVersions, { command })
  } catch (error) {
    throw fail('读取版本列表', error)
  }
}

/** 执行升级 */
export async function upgradeAgent(command: string): Promise<string> {
  try {
    return await invoke<string>(AGENT_COMMANDS.upgrade, { command })
  } catch (error) {
    throw fail('升级', error)
  }
}

/** 安装（还没装的时候用） */
export async function installAgent(command: string, version?: string): Promise<string> {
  try {
    return await invoke<string>(AGENT_COMMANDS.install, {
      command,
      version: version ?? null,
    })
  } catch (error) {
    throw fail('安装', error)
  }
}

/** 卸载 */
export async function uninstallAgent(command: string): Promise<string> {
  try {
    return await invoke<string>(AGENT_COMMANDS.uninstall, { command })
  } catch (error) {
    throw fail('卸载', error)
  }
}

/**
 * 最近一次扫描结果。
 *
 * 放在模块级，页面与侧边栏共用一份 —— 侧边栏的计数不该和页面显示的两套数。
 */
export const agentScan = ref<AgentInfo[]>([])

/**
 * 正在扫描。
 *
 * 也放模块级 —— 顶栏的刷新按钮和工具箱页面都要转圈。
 *
 * 用计数器而不是布尔：可能同时有多个扫描（顶栏刷新的同时页面在加载），
 * 先结束的那个不该把另一个的转圈关掉。
 */
const scanCount = ref(0)
export const agentScanning = computed(() => scanCount.value > 0)

/** 扫描失败的原因（共享 —— 谁扫的谁显示）。 */
export const agentScanError = ref('')

/** 正在查 registry 上的最新版本（共享 —— 版本列的「正在检查更新…」提示）。 */
export const checkingUpdates = ref(false)

/** 比较版本号（只比数字段） */
const isNewer = (latest: string, current: string): boolean => {
  const parse = (value: string) =>
    value
      .trimStart()
      .replace(/^[vV]/, '')
      .split(/[^0-9]+/)
      .filter(Boolean)
      .map((part) => Number(part))
  const left = parse(latest)
  const right = parse(current)
  for (let index = 0; index < Math.max(left.length, right.length); index += 1) {
    const a = left[index] ?? 0
    const b = right[index] ?? 0
    if (a !== b) return a > b
  }
  return false
}

/**
 * 查 registry 上的最新版本 —— 结果写回扫描结果里。
 *
 * **每次扫描后都跑** —— 扫描会把结果换成一批新对象，
 * `latestVersion` 也就没了。不跟着补一次的话，
 * 顶栏的「刷新工具箱」一按，版本列的「有新版本」就消失了。
 *
 * registry 在慢网络下要好几秒，结果晚到就晚到；
 * 没装的工具压根不去问 registry。
 *
 * 升级期间不查：升级完自然会重新扫一遍，那时再查才有意义。
 */
/** 正在查的那一轮 —— 并发调用要**合并**，不是丢弃 */
let inflight: Promise<void> | null = null
/** 查的期间又有人来了 —— 结束后得再查一次 */
let rerunRequested = false

const loadUpdates = async (): Promise<void> => {
  // 已经有一轮在跑：记一笔，等它跑完**再查一轮**。
  //
  // 不能像以前那样直接 return —— 那样这一轮就永远丢了。
  // 实测踩过：冷启动时 AgentsView 和顶栏几乎同时扫一遍，
  // 第二轮的检查被吞掉，结果 pi 本地 1.5.2、registry 上 1.7.0，
  // 列表里却一个字都不提。
  if (inflight) {
    rerunRequested = true
    return inflight
  }

  inflight = (async () => {
    do {
      rerunRequested = false
      await runUpdateCheck()
    } while (rerunRequested)
  })().finally(() => {
    inflight = null
  })
  return inflight
}

/** 真跑一轮检查 */
const runUpdateCheck = async (): Promise<void> => {
  // 有操作在跑就不查：装完 / 升完自然会重新扫一遍，那时再查才有意义。
  if (hasRunningOp()) return
  // 只查本地确实装上、且是 npm 分发的
  const targets = agentScan.value
    .filter((agent) => agent.installed && agent.package)
    .map((agent) => agent.command)
  if (!targets.length) {
    checkingUpdates.value = false
    return
  }
  checkingUpdates.value = true
  try {
    const latest = await checkUpdates(targets)
    for (const item of latest) {
      // 取的是当前扫描结果 —— 扫描期间又刷了一次的话，
      // 结果落到最新那批对象上，而不是被换掉的那批
      const agent = agentScan.value.find((entry) => entry.command === item.command)
      if (!agent) continue
      // 先清掉旧的。
      //
      // 升到最新之后，registry 返回的最新版本 = 本地版本，
      // 下面那个 isNewer 判定不通过。**不清的话旧值就留着** ——
      // 界面会同时显示「已升级」和「升级」按钮，点下去什么都不发生。
      agent.latestVersion = null
      if (!item.latestVersion) continue
      // 本地版本更高就不提示（预发布通道领先的情况）。
      if (!agent.version || isNewer(item.latestVersion, agent.version)) {
        agent.latestVersion = item.latestVersion
      }
    }
  } catch {
    // 查不到就当没有新版本
  } finally {
    checkingUpdates.value = false
  }
}

/**
 * 探测本机已安装的 CLI agents。
 *
 * 返回的是**运行时 + 工具**两类（靠 `kind` 分开）：工具箱页面两类都要显示，
 * 只想拿运行时的调用方自己按 `kind` 过滤。
 *
 * 结果、进行中状态、错误原因都放在模块级 ——
 * 侧边栏的计数、工具箱页面的列表、顶栏的刷新按钮，
 * 三处看的都是同一份，不会各扫各的。
 */
export async function scanAgents(): Promise<AgentInfo[]> {
  scanCount.value += 1
  agentScanError.value = ''
  try {
    const agents = await invoke<AgentInfo[]>(AGENT_COMMANDS.scan)
    agentScan.value = agents
    // 版本查询异步跑，不挡这次扫描。
    //
    // 跟着扫描跑，而不是靠调用方记得调 —— 扫描换掉的是一批新对象，
    // `latestVersion` 也跟着没了。不补一次的话，
    // 顶栏的「刷新工具箱」一按，版本列的「有新版本」就消失了。
    void loadUpdates()
    return agents
  } catch (error) {
    agentScanError.value = error instanceof Error ? error.message : String(error)
    // 探测失败就把旧结果清掉 ——
    // 留着上次的结果会让人以为「现在还是这样」，其实是过期的。
    agentScan.value = []
    throw fail('探测本机 CLI agents', error)
  } finally {
    scanCount.value -= 1
  }
}
