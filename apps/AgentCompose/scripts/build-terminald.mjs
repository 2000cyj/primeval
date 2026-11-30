#!/usr/bin/env node
/**
 * 构建终端守护进程（`agentspace-terminald`）。
 *
 * 为什么单独一个脚本：
 * - 它是 Rust crate（在 `apps/agentspace-terminald`），跟 sidecar 的
 *   `bun build --compile` 完全两套；
 * - 产物必须落在 `apps/AgentCompose/src-tauri/bin/` —— Tauri 打包时
 *   把它当 resource 带进安装包。
 *
 * 开发期**不需要**这个脚本：桌面端会优先用仓库里的 debug 产物
 * （见 `src-tauri/src/terminal.rs` 里的 `daemon_binary`）。
 * 只有打发布包时才需要 —— 装到用户机器上时没有仓库、也没有 cargo。
 *
 * 用法：node scripts/build-terminald.mjs
 */
import { spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'

const packageRoot = fileURLToPath(new URL('..', import.meta.url))
// packageRoot = apps/AgentCompose/ → 上两级是仓库根
const repoRoot = join(packageRoot, '..', '..')
const daemonDir = join(repoRoot, 'apps', 'agentspace-terminald')
const binDir = join(packageRoot, 'src-tauri', 'bin')
const exeName =
  process.platform === 'win32' ? 'agentspace-terminald.exe' : 'agentspace-terminald'
const outFile = join(binDir, exeName)

if (!existsSync(join(daemonDir, 'Cargo.toml'))) {
  console.error(`[build-terminald] 找不到 crate：${daemonDir}`)
  process.exit(1)
}

mkdirSync(binDir, { recursive: true })

// cargo build --release → target/release/<exe>
const result = spawnSync('cargo', ['build', '--release'], {
  stdio: 'inherit',
  cwd: daemonDir,
  env: process.env,
})
if (result.status !== 0) {
  console.error('[build-terminald] 构建失败')
  process.exit(result.status ?? 1)
}

const built = join(daemonDir, 'target', 'release', exeName)
if (!existsSync(built)) {
  console.error(`[build-terminald] 找不到产物：${built}`)
  process.exit(1)
}

copyFileSync(built, outFile)
const size = (statSync(outFile).size / 1024 / 1024).toFixed(1)
console.log(`[build-terminald] 已生成 ${outFile}（${size} MB）`)
