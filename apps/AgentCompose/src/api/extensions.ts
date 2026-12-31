/**
 * Pi 扩展管理的 Tauri command 封装。
 *
 * 三块：
 * - 已安装：扫各个来源目录（全局 / 项目 / settings 声明 / package 带的）
 * - 市场：搜 npm registry 的 `keywords:pi-package`（pi 官方市场的数据源）
 * - 自定义：自己写扩展脚本
 *
 * 装扩展走 pi 自己的命令（`pi install <source>`）—— 不自己实现一套，
 * 保证和 pi 的行为一致（settings.json 写法、缓存目录、ref 对齐）。
 */
import { invoke } from '@tauri-apps/api/core'

/**
 * 扩展的来源种类。
 *
 * - `user` —— 用户级的（`~/.pi/agent/extensions/`），pi 自动发现，全局生效
 * - `project` —— 项目级的（`<项目>/.pi/extensions/`），pi 自动发现，只本项目
 * - `npm` —— 我们从 npm 装到工具箱里的
 * - `custom` —— 用户自己写放到工具箱里的
 * - `builtin` —— AgentSpace 自带的（工具箱 `extensions/builtin/`），可改
 *
 * 前两个 pi 运行时自己会加载 —— 不用（也不能）绑到智能体上。
 */
export type ExtensionSourceKind = 'user' | 'project' | 'npm' | 'custom' | 'builtin'

/** 在工具箱里吗（工具箱里的扩展我们自己管，代码可以改）。 */
export const isToolboxSource = (source: ExtensionSourceKind): boolean =>
  source === 'npm' || source === 'custom' || source === 'builtin'

/**
 * 能绑给智能体吗。
 *
 * 内置扩展不用绑 —— 它们要么自动落地到每个项目（运行时扩展），
 * 要么本来就是绑着用的（桥接扩展）。
 */
export const isBindableSource = (source: ExtensionSourceKind): boolean =>
  source === 'npm' || source === 'custom'

/** pi 自动发现的（不用绑，运行时自己加载）。 */
export const isAutoDiscoveredSource = (source: ExtensionSourceKind): boolean =>
  !isToolboxSource(source)

/** 一个已安装的扩展 */
export interface ExtensionInfo {
  /** 扩展名 */
  name: string
  /** 扩展文件或目录的绝对路径 */
  path: string
  /** 来源种类 */
  source: ExtensionSourceKind
  /** 是不是 AgentSpace 自带的（内置） */
  builtin: boolean
  /** 来自哪个包（来源是 package 时有值） */
  package: string | null
  /** 是否启用 */
  enabled: boolean
  /** 文件大小（字节） */
  size: number
  /** 最后修改时间（epoch 毫秒） */
  updatedAtMs: number
}

/** 市场里的一个包 */
export interface MarketplacePackage {
  /** npm 包名（装的时候用 `npm:<name>`） */
  name: string
  /** 描述 */
  description: string
  /** 最新版本 */
  version: string
  /** 作者 */
  author: string | null
  /** 仓库地址 */
  repository: string | null
  /** 主页 */
  homepage: string | null
  /** 周下载量 */
  weeklyDownloads: number
  /** 发布时间 */
  publishedAt: string | null
  /** 关键字 */
  keywords: string[]
}

/** 市场搜索结果 */
export interface MarketplaceSearchResult {
  /** 命中的总数（整个市场，不是这一页） */
  total: number
  /** 这一页的结果 */
  packages: MarketplacePackage[]
  /** 这一页从第几条开始（0 = 第一页） */
  offset: number
  /** 这一页取了多少条 */
  limit: number
}

/** 一个动作的执行结果 */
export interface CommandOutput {
  ok: boolean
  message: string
}

export const EXTENSION_COMMANDS = {
  list: 'extensions_list',
  read: 'extensions_read',
  remove: 'extensions_remove',
  save: 'extensions_save',
  saveSource: 'extensions_save_source',
  template: 'extensions_template',
  marketSearch: 'extensions_market_search',
  installNpm: 'extensions_install_npm',
  importLocal: 'extensions_import_local',
  removeLibrary: 'extensions_remove_library',
} as const

/**
 * 用系统默认浏览器打开一个网址。
 *
 * 不能直接用 `<a target="_blank">` —— 桌面端的 webview 会把导航拦下来，
 * 点击什么反应都没有。得走 Tauri 命令让系统浏览器打开。
 *
 * 命令实现只允许 http/https（见 src-tauri/src/lib.rs 的 mcp_open_url）。
 */
export async function openExternal(url: string): Promise<void> {
  try {
    await invoke('mcp_open_url', { url })
  } catch (error) {
    throw fail('打开浏览器', error)
  }
}

/** 统一的错误包装：保留原始原因，便于界面直接展示 */
function fail(action: string, error: unknown): Error {
  const detail = error instanceof Error ? error.message : String(error)
  return new Error(`${action}失败：${detail}`, { cause: error })
}

/** 列出已安装的扩展 */
export async function listExtensions(): Promise<ExtensionInfo[]> {
  try {
    return await invoke<ExtensionInfo[]>(EXTENSION_COMMANDS.list)
  } catch (error) {
    throw fail('读取扩展列表', error)
  }
}

/** 读一个扩展的源码 */
export async function readExtension(path: string): Promise<string> {
  try {
    return await invoke<string>(EXTENSION_COMMANDS.read, { path })
  } catch (error) {
    throw fail('读取扩展源码', error)
  }
}

/** 删掉一个扩展 */
export async function removeExtension(path: string): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.remove, { path })
  } catch (error) {
    throw fail('删除扩展', error)
  }
}

/** 写一个自定义扩展 */
export async function saveExtension(name: string, code: string): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.save, { name, code })
  } catch (error) {
    throw fail('保存扩展', error)
  }
}

/**
 * 改一个已装扩展的源码 —— 写回它原来所在的地方。
 *
 * 内置扩展改的是工具箱里的母本，下次落地到项目就生效。
 */
export async function saveExtensionSource(path: string, code: string): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.saveSource, { path, code })
  } catch (error) {
    throw fail('保存扩展', error)
  }
}

/** 新扩展的模板代码 */
export async function extensionTemplate(): Promise<string> {
  try {
    return await invoke<string>(EXTENSION_COMMANDS.template)
  } catch (error) {
    throw fail('读取模板', error)
  }
}

/** 搜扩展市场 */
export async function searchMarketplace(
  query: string,
  limit?: number,
  offset?: number,
): Promise<MarketplaceSearchResult> {
  try {
    return await invoke<MarketplaceSearchResult>(EXTENSION_COMMANDS.marketSearch, {
      query,
      limit: limit ?? null,
      offset: offset ?? null,
    })
  } catch (error) {
    throw fail('搜索扩展市场', error)
  }
}

/**
 * 从 npm 装一个扩展到工具箱。
 *
 * 不走 `pi install` —— 那会把声明写进 pi 的全局 settings.json，
 * 扩展也落在 pi 的全局目录。我们要自己管。
 */
export async function installExtensionFromNpm(name: string): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.installNpm, { name })
  } catch (error) {
    throw fail('安装扩展', error)
  }
}

/** 导入本地已有扩展（目录或 .ts / .js 文件）到工具箱 */
export async function importLocalExtension(
  path: string,
  name?: string,
  force = false,
): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.importLocal, {
      path,
      name: name ?? null,
      force,
    })
  } catch (error) {
    throw fail('导入扩展', error)
  }
}

/** 删掉工具箱里的一个扩展（npm 或自定义） */
export async function removeExtensionFromLibrary(
  source: 'npm' | 'custom',
  name: string,
): Promise<CommandOutput> {
  try {
    return await invoke<CommandOutput>(EXTENSION_COMMANDS.removeLibrary, { source, name })
  } catch (error) {
    throw fail('删除扩展', error)
  }
}

/**
 * npm 的 repository 字段长得五花八门：
 * `git+https://github.com/o/r.git`、`git://github.com/o/r.git`、
 * `git@github.com:o/r.git`、`https://github.com/o/r` 都有。
 *
 * 直接拿来当链接会变成「下载 .git 文件」而不是打开仓库页 ——
 * 所以把协议前缀和 .git 后缀都归一化掉。
 */
export function repoLink(repository: string): string {
  return repository
    .trim()
    .replace(/^git\+/, '')
    .replace(/^git:\/\//, 'https://')
    .replace(/^git@([^:]+):/, 'https://$1/')
    .replace(/\.git$/, '')
}
