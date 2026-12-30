/**
 * 全局刷新：把所有页面的数据都重新拉一遍。
 *
 * 数据散在好几个地方：CLI 探测结果、Skills、MCP、Wiki、智能体列表、扩展。
 * 顶栏的「刷新工具箱」和导入完成后的自动刷新走的是同一条路 ——
 * 少刷一个就会出现「这边是新的、那边还是旧的」。
 */
import { scanAgents } from '@/api/agents'
import { requestMcpReload } from '@/api/mcp'
import { requestSkillReload } from '@/api/skills'
import { notifyExtensionsChanged } from '@/composables/useExtensionOps'
import { useCreatedAgents } from '@/data/createdAgents'
import { bumpMcp, bumpSkills, bumpWiki } from '@/data/dataRevision'

/**
 * 刷新所有页面的数据。
 *
 * 两套机制都发：
 * - `bumpXxx()` 是版本号 —— 页面**激活时**比对，变了才重载；
 * - `requestXxxReload()` 是重载信号 —— 页面正开着就立刻重载。
 *
 * 只发其中一个都会漏：页面没开着时只有版本号管用，
 * 页面开着时版本号要等切走再切回来才生效。
 */
export const refreshAllData = async (): Promise<void> => {
  bumpSkills()
  requestSkillReload()
  bumpMcp()
  requestMcpReload()
  bumpWiki()
  notifyExtensionsChanged()
  // 智能体列表是模块级共享的 —— 导入进来的智能体得重新读一次才看得见
  await useCreatedAgents().load()
  // 探本机 CLI 放最后：它失败要往上抛（顶栏据此提示「刷新失败」），
  // 但不能因为它把前面已经刷好的数据带崩
  await scanAgents()
}
