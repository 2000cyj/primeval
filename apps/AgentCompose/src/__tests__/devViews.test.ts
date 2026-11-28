import { describe, expect, it, vi } from 'vitest'

/**
 * 开发阶段的页面 —— 发布版不该出现。
 *
 * 这里的重点不是「浏览器页现在是什么状态」，而是**这套机制真的能挡住**：
 * 菜单、路由、渲染三处都读同一份表。
 *
 * 判据是全局常量 `__DEV__`（由 `vite.config.ts` 的 `define` 注入）。
 * 测试里用 `vi.stubGlobal` 把它换成 true / false。
 */
describe('开发阶段的页面', () => {
  /** 用指定的 __DEV__ 值重新加载模块 */
  const loadModule = async (dev: boolean) => {
    vi.resetModules()
    vi.stubGlobal('__DEV__', dev)
    const mod = await import('../data/devViews')
    return mod
  }

  it('开发阶段：所有页面都可用', async () => {
    const { isViewAvailable, DEV_ONLY_VIEWS } = await loadModule(true)

    expect(DEV_ONLY_VIEWS.length).toBeGreaterThan(0)
    for (const key of DEV_ONLY_VIEWS) {
      expect(isViewAvailable(key)).toBe(true)
    }
    expect(isViewAvailable('skills')).toBe(true)
    vi.unstubAllGlobals()
  })

  it('发布版：开发阶段的页面被挡住', async () => {
    const { isViewAvailable, DEV_ONLY_VIEWS } = await loadModule(false)

    for (const key of DEV_ONLY_VIEWS) {
      expect(isViewAvailable(key)).toBe(false)
    }
    vi.unstubAllGlobals()
  })

  it('发布版：正常页面不受影响（这条是回归测试）', async () => {
    // 曾经用 `import.meta.env.DEV`，在当前构建链里没被静态替换 ——
    // 打包时 `isDev` 被折叠成 `false`，整条判断塌缩成
    // 「所有页面都不可用」，连 Skills 都打不开。
    const { isViewAvailable } = await loadModule(false)

    const normal = [
      'skills',
      'mcp',
      'wiki',
      'agents',
      'extensions',
      'agentRuns',
      'settings',
    ] as const
    for (const key of normal) {
      expect(isViewAvailable(key)).toBe(true)
    }
    vi.unstubAllGlobals()
  })

  it('浏览器页现在是开发阶段的', async () => {
    const { DEV_ONLY_VIEWS } = await loadModule(true)
    expect(DEV_ONLY_VIEWS).toContain('browser')
    vi.unstubAllGlobals()
  })
})
