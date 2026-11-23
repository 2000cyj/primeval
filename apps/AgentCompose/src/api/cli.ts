import { invoke } from '@tauri-apps/api/core'

/** `agentspace` 命令行的安装状态 */
export interface CliStatus {
  /** 命令垫片在不在 */
  installed: boolean
  /** 垫片的绝对路径 */
  path: string | null
  /** 命令名 */
  command: string
  /** 装的那个在不在 PATH 上 —— 不在的话终端里敲不到 */
  onPath: boolean
}

/**
 * 查命令行工具的安装状态。
 *
 * 桌面端启动时会把垫片写进 PATH 目录；用户敲不到命令时要能在这里查。
 */
export async function getCliStatus(): Promise<CliStatus> {
  return await invoke<CliStatus>('cli_status')
}

/**
 * 装命令行工具。
 *
 * 跟启动时自动装的是同一套逻辑 —— 装一个已经在 PATH 上的目录，
 * 用户当前开着的终端立刻就能敲。
 */
export async function installCli(): Promise<CliStatus> {
  return await invoke<CliStatus>('cli_install')
}
