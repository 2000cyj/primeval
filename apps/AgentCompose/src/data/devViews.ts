/**
 * 开发阶段的页面 —— 只在开发时出现，发布版不带。
 *
 * # 为什么要有这张表
 *
 * 有些功能还在做、或者说只对开发者有用 —— 发布版里不该让用户看到。
 * 把它们集中列在这里，三处都读同一份：
 *
 * 1. 侧边栏的导航项（`AppSidebar.vue`）
 * 2. 路由能认的页面（`App.vue` 的 `readHash` / `navigate`）
 * 3. 真的渲染哪个视图（`App.vue` 的模板）
 *
 * 三处各写一遍的话，迟早会漏 —— 比如菜单藏了，但地址栏敲 `#browser` 还能进。
 *
 * # 判据：`__DEV__`
 *
 * 用 `__DEV__` 这个全局常量，**不用** `import.meta.env.DEV`。
 *
 * `import.meta.env.DEV` 在当前构建链里没有被静态替换 ——
 * 实测打出来的包会变成 `isDev = false && ...`（常量折叠把 `isDev` 折成 `!1`），
 * 于是整条判断塌缩成「所有页面都不可用」，连 Skills 都打不开。
 * 那是很隐蔽的故障，改完得看构建产物才发现的。
 *
 * `__DEV__` 由 `vite.config.ts` 的 `define` 显式注入，
 * 发布构建里是 `false` —— 打包器按常量折叠，整段分支连同
 * `import()` 一起被删掉，**产物里不会留下那个 chunk 的引用**。
 *
 * # 要加一个开发阶段的页面
 *
 * 在 `DEV_ONLY_VIEWS` 里加一行 —— 菜单、路由、渲染都会跟着走。
 * 记得它必须是**异步引入**（`defineAsyncComponent(() => import(...))`），
 * 否则那部分代码仍会被静态打进主包。
 */
import type { ViewKey } from '@/components/AppSidebar.vue'

/**
 * 只给开发者看的页面。
 *
 * - `browser` —— 内嵌浏览器。浏览器本体是 agent-browser，
 *   跟 agent 的联动还没打磨好（权限闸门、agent 侧入口都没做），先不对外。
 * - `terminal` —— 内嵌终端。agent 通信协议（幂等投递、状态探测）还没做完，
 *   先不对外。
 */
export const DEV_ONLY_VIEWS: readonly ViewKey[] = ['browser', 'terminal'] as const

/** 当前是不是开发阶段（构建时就被替换成字面量） */
export const isDev: boolean = __DEV__

/**
 * 这个页面在当前构建里能不能出现。
 *
 * 开发阶段：全部可以；发布版：`DEV_ONLY_VIEWS` 里的都不行。
 */
export const isViewAvailable = (key: ViewKey): boolean => {
  // 写成一个整体、能被常量折叠的表达式 ——
  // 打成 `__DEV__ || !列表.includes(key)` 的话，发布构建里 __DEV__ 被换成 false，
  // 剩下 `!列表.includes(key)` 还会被保留下来（没被消掉）。
  //
  // 这样写，发布构建里 `__DEV__ === true` 这个分支直接被删，
  // 只剩一个常量 true（或对开发页面的 false）。
  if (__DEV__ === true) return true
  return !DEV_ONLY_VIEWS.includes(key)
}
