/**
 * 虚拟模块 `virtual:app-version` 的类型声明。
 *
 * 模块内容由构建脚本生成（见 `build/appVersionPlugin.ts`）——
 * 导出当前应用版本号，值来自 `src-tauri/tauri.conf.json`。
 */
declare module 'virtual:app-version' {
  /** 当前应用版本号。 */
  export const APP_VERSION: string
}

/**
 * 开发阶段的标记 —— 由 `vite.config.ts` 的 `define` 注入。
 *
 * 开发 / 调试构建为 `true`，正式构建为 `false`（构建时静态替换）。
 * 用途见 `data/devViews.ts`。
 */
declare const __DEV__: boolean
