// @vitest-environment node
/**
 * 前端 ↔ daemon 的端到端验证。
 *
 * 这里**用前端真正的代码**（`@/api/terminal`）去连**真的 daemon 进程** ——
 * 不是各写各的 mock，而是两套实现真的碰面。
 *
 * 验的是最容易错的地方：帧的字节布局、opcode 的编号，
 * 以及「客户端扮演终端模拟器回答 DSR」这条链路。
 *
 * 需要先构建 daemon：
 * ```bash
 * cd apps/agentspace-terminald && cargo build
 * ```
 */
import { spawn, type ChildProcess } from 'node:child_process'
import { existsSync, mkdtempSync, readFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest'

const DAEMON_EXE = join(
  process.cwd(),
  '..',
  'agentspace-terminald',
  'target',
  'debug',
  'agentspace-terminald.exe',
)

/**
 * daemon 的家目录 —— **每个测试用独立的**。
 *
 * 不能共用：daemon 的运行信息写在 `~/.agent-compose/terminals/daemon.json`，
 * 共用的话会连到上一个测试留下的 daemon（它的会话状态是旧的）。
 */
const daemonHome = mkdtempSync(join(tmpdir(), 'agentspace-terminal-e2e-'))

const runtimeFile = (home: string) => join(home, '.agent-compose', 'terminals', 'daemon.json')

const readRuntime = (home: string): { port: number; token: string } | null => {
  try {
    return JSON.parse(readFileSync(runtimeFile(home), 'utf8'))
  } catch {
    return null
  }
}

/** 起了的 daemon —— 测试结束要杀掉，别在机器上留一堆。 */
let daemonProcess: ChildProcess | null = null

// Tauri 的 invoke 在这里替身：真的把 daemon 起起来，返回真的运行信息。
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (command: string) => {
    if (command !== 'terminal_daemon_ensure') {
      return Promise.reject(new Error(`这个测试用不到 ${command}`))
    }
    const child = spawn(DAEMON_EXE, {
      env: { ...process.env, USERPROFILE: daemonHome, HOME: daemonHome },
      cwd: daemonHome,
      stdio: ['ignore', 'pipe', 'pipe'],
      detached: true,
    })
    daemonProcess = child
    child.unref()
    // 等它把运行信息写出来（它写在自己的家目录里）
    const deadline = Date.now() + 10000
    while (Date.now() < deadline) {
      const info = readRuntime(daemonHome)
      if (info) return Promise.resolve(info)
    }
    return Promise.reject(new Error('daemon 没写运行信息'))
  },
}))

const { ensureTerminalDaemon, connectTerminalDaemon, encodeInputFrame } =
  await import('@/api/terminal')

describe('前端 ↔ daemon 端到端', () => {
  let connection: ReturnType<typeof connectTerminalDaemon> | null = null
  let text = ''

  // daemon 没构建（CI 上就是这样）就跳过 —— 别让整个套件红。
  const daemonReady = existsSync(DAEMON_EXE)

  beforeAll(async () => {
    if (!daemonReady) return
    await ensureTerminalDaemon()
  }, 30000)

  afterAll(() => {
    connection?.close()
    if (daemonProcess?.pid) {
      try {
        process.kill(daemonProcess.pid)
      } catch {
        // 已经退了
      }
    }
  })

  it.skipIf(!daemonReady)(
    '连得上，shell 输出能收到',
    async () => {
      const daemon = await ensureTerminalDaemon()

      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('20 秒没收到输出')), 20000)
        connection = connectTerminalDaemon(daemon, 1)
        connection.onOutput((_streamId, bytes) => {
          text += new TextDecoder().decode(bytes)
          // **客户端就是终端模拟器** —— 看到 DSR（光标位置查询）得回一个。
          // 真前端是 xterm.js，它原生会答（InputHandler.deviceStatus）。
          // 不回的话 shell 会一直等，整个终端僵在启动阶段。
          if (text.includes('\u001b[6n')) {
            connection?.write(encodeInputFrame(1, 0, new TextEncoder().encode('\u001b[1;1R')))
          }
          // 看到提示符就算连上了
          if (text.includes('>') || text.includes('$')) {
            clearTimeout(timer)
            resolve()
          }
        })
        connection.onError((_id, message) => {
          clearTimeout(timer)
          reject(new Error(message))
        })
      })

      expect(text.length).toBeGreaterThan(0)
    },
    30000,
  )

  it.skipIf(!daemonReady)(
    '发的输入 shell 能收到（回显）',
    async () => {
      const marker = 'AGENTSPACE_E2E_MARKER'
      let seen = ''

      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(() => reject(new Error('20 秒没等到回显')), 20000)
        const handler = (bytes: Uint8Array) => {
          seen += new TextDecoder().decode(bytes)
          if (seen.includes(marker)) {
            clearTimeout(timer)
            resolve()
          }
        }
        connection!.onOutput((_streamId, bytes) => handler(bytes))
        connection!.write(encodeInputFrame(1, 0, new TextEncoder().encode(`echo ${marker}\r`)))
      })

      expect(seen).toContain(marker)
    },
    30000,
  )
})
