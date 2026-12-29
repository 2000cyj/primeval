/**
 * 「软件源」—— 列出可安装的软件，点安装就装、点卸载就卸。
 *
 * 来源分两种，后端按构建形态决定：
 * - `local` —— 开发版：读本机项目目录下的清单文件（路径相对项目根）；
 * - `github` —— 打包版：读 GitHub 仓库里的同一个清单文件。
 */
import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

/** 软件源设置 */
export interface SoftwareSettings {
  /** `local`（开发：本地项目目录）/ `github`（打包：GitHub 仓库） */
  mode: 'local' | 'github'
  /** GitHub 仓库（`owner/repo`）；本地模式用不到 */
  repo: string | null
  /** 清单文件：本地模式 = 相对项目根；打包模式 = 相对仓库根 */
  path: string
  /** 分支（打包模式） */
  branch: string
  /** 默认安装目录（没配置时用数据目录里的 `software`） */
  installDir: string
}

/** 一件软件（= 清单数组里的一个元素） */
export interface SoftwareEntry {
  /** 标识（按软件名生成） */
  id: string
  /** 展示名 */
  name: string
  /** 版本 */
  version: string | null
  /** 描述 */
  description: string | null
  /** 装它要执行的命令（给界面看的） */
  install: string
  /** 装它的方式：`winget` / `npm` / `custom`（清单里自己写的命令） */
  installType: 'winget' | 'npm' | 'custom' | 'none'
  /** 校验脚本（相对清单目录，可选） */
  verify: string | null
  /** winget 包 ID（可选） */
  packageId: string | null
  /** npm 全局包名（可选） */
  npmPackage: string | null
  /** 可选版本（新 → 旧）—— 界面上让人挑版本 */
  versions: string[]
  /** 安装目录（清单没写 = 公用安装目录） */
  target: string | null
  /** 可执行文件名（去安装目录 / 全局 PATH 找它） */
  exe: string | null
  /** 来源链接（官网 / 下载页）—— 有值才显示「来源」按钮 */
  source: string | null
  /** 本机装没装 */
  installed: boolean
  /** 谁装的：`package`（装在我们指定的目录）/ `manual`（手动装的）/ `none`（没装） */
  installedBy: 'package' | 'manual' | 'none'
  /** 怎么卸：`package`（winget）/ `npm` / `registry`（注册表卸载器）/ `guide`（只能手动）/ `none` */
  uninstallKind: 'package' | 'npm' | 'registry' | 'guide' | 'none'
  /** 本机装着的版本（查不到就是 null） */
  localVersion: string | null
  /** 版本对比：`upgrade`（本机旧，清单里更新）/ `downgrade`（本机新，清单里更旧）/ `same` / `unknown` / `none` */
  versionStatus: 'upgrade' | 'downgrade' | 'same' | 'unknown' | 'none'
}

/** 一个安装任务（后台跑） */
export interface InstallTask {
  /** 对应的软件 id */
  id: string
  /** 跑的命令 */
  command: string
  /** `running`（在装）/ `done`（装完）/ `failed`（失败） */
  status: 'running' | 'done' | 'failed'
  /** 结束后的输出 */
  output: string
  /** `install`（安装）/ `uninstall`（卸载） */
  kind: 'install' | 'uninstall'
}

export const SOFTWARE_COMMANDS = {
  settingsGet: 'software_settings_get',
  settingsSet: 'software_settings_set',
  catalog: 'software_catalog',
  install: 'software_install',
  installVersion: 'software_install_version',
  uninstall: 'software_uninstall',
  installTasks: 'software_install_tasks',
  openInstallDir: 'software_open_install_dir',
}

/** 读软件源设置 */
export async function getSoftwareSettings(): Promise<SoftwareSettings> {
  return invoke<SoftwareSettings>(SOFTWARE_COMMANDS.settingsGet)
}

/** 写软件源设置（只传要改的字段） */
export async function saveSoftwareSettings(settings: {
  repo?: string | null
  path?: string
  branch?: string
  installDir?: string
}): Promise<SoftwareSettings> {
  return invoke<SoftwareSettings>(SOFTWARE_COMMANDS.settingsSet, {
    repo: settings.repo ?? null,
    path: settings.path ?? null,
    branch: settings.branch ?? null,
    installDir: settings.installDir ?? null,
  })
}

/** 列出软件源里的软件 */
export async function fetchSoftwareCatalog(): Promise<SoftwareEntry[]> {
  return invoke<SoftwareEntry[]>(SOFTWARE_COMMANDS.catalog)
}

/**
 * 后台开始安装 —— 立即返回，界面显示“安装中”，装完由事件通知。
 *
 * 只传软件 id：装的方式由后端按清单决定，不让前端传任意命令。
 */
export async function startSoftwareInstall(id: string): Promise<void> {
  await invoke(SOFTWARE_COMMANDS.install, { id })
}

/**
 * 后台开始卸载 —— 只传软件 id，卸载方式由后端定（注册表卸载器 / winget / npm）。
 */
export async function startSoftwareUninstall(id: string): Promise<void> {
  await invoke(SOFTWARE_COMMANDS.uninstall, { id })
}

/**
 * 后台开始装指定版本（升级 / 降级都走它）。
 *
 * 只传软件 id 和版本号，具体命令由后端拼，不让前端传任意命令。
 */
export async function startSoftwareInstallVersion(id: string, version: string): Promise<void> {
  await invoke(SOFTWARE_COMMANDS.installVersion, { id, version })
}

/** 打开某件软件的安装目录 */
export async function openSoftwareInstallDir(id: string): Promise<void> {
  await invoke(SOFTWARE_COMMANDS.openInstallDir, { id })
}

/** 查所有安装任务（打开抽屉时用） */
export async function fetchInstallTasks(): Promise<InstallTask[]> {
  return invoke<InstallTask[]>(SOFTWARE_COMMANDS.installTasks)
}

/** 监听“安装结束”事件 */
export function onInstallFinished(handler: (task: InstallTask) => void): Promise<UnlistenFn> {
  return listen<InstallTask>('software-install-finished', (event) => handler(event.payload))
}
