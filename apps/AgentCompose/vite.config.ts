import { fileURLToPath, URL } from 'node:url'
import vue from '@vitejs/plugin-vue'
import { defineConfig } from 'vite'
import { appVersionPlugin } from './build/appVersionPlugin'

export default defineConfig(({ mode }) => ({
  plugins: [vue(), appVersionPlugin],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  // 开发阶段的标记。
  //
  // 为什么不用 `import.meta.env.DEV`：当前构建链里它没被静态替换，
  // 打出来的包会常量折叠成不对的结果（详见 `src/data/devViews.ts` 的注释）。
  //
  // 这里显式注入：开发 / 调试构建为 true，正式构建为 false ——
  // 打包器按常量折叠，`if (__DEV__)` 里的整段分支（含 `import()`）会被删掉。
  define: { __DEV__: JSON.stringify(mode !== 'production') },
  server: { port: 5176, strictPort: true },
  clearScreen: false,
}))
