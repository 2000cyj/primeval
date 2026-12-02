/**
 * 上游连接的**自愈**：session 失效后要能自己恢复。
 *
 * # 背景
 *
 * IDEA 的 MCP server 用 Streamable HTTP —— **session 由服务端分配**。
 * IDEA 重启 / 插件重载后服务端 session 表清空，旧 session 就废了，
 * 之后每个请求都回 `Streamable HTTP session not found`。
 *
 * 而 POST 失败**不会触发传输层的 onclose**（HTTP 还是通的），
 * 所以 MCP 客户端不会自动重连 —— 连接永远卡在坏 session 上。
 *
 * 症状：界面里「测试连接」是好的（新握手、新 session），
 * 但 agent 实际调用一直失败。
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { EventBus } from '../src/events.ts'
import { UpstreamPool } from '../src/upstream.ts'
import type { McpServerDef } from '../src/types.ts'
import { startFakeMcpServer, type FakeMcpServer } from './fake-idea-mcp.ts'

describe('上游 session 失效后自愈', () => {
  let fake: FakeMcpServer
  let pool: UpstreamPool

  const def: McpServerDef = {
    id: 'idea',
    name: 'idea',
    transport: 'http',
    url: '',
    enabled: true,
  }

  beforeEach(async () => {
    fake = await startFakeMcpServer()
    pool = new UpstreamPool([{ ...def, url: fake.url }], new EventBus())
  })

  afterEach(async () => {
    await pool.closeAll()
    await fake.close()
  })

  it('服务端重启（session 失效）后，下一次调用能自己恢复', async () => {
    // ① 先连上、调一次 —— 正常
    const first = await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
    expect(JSON.stringify(first)).toContain('OK:get_file_problems')

    // ② 模拟 IDEA 重启 —— 服务端 session 表清空
    fake.restart()

    // ③ 再调 —— **不能报 session not found**，要自己重新握手
    const second = await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
    expect(JSON.stringify(second)).toContain('OK:get_file_problems')

    // 重新握手过一次（首次握手 + 失效后重连）
    expect(fake.initCount()).toBeGreaterThanOrEqual(2)
  })

  it('连续失效也能恢复 —— 不是只修一次', async () => {
    await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })

    for (let round = 0; round < 3; round += 1) {
      fake.restart()
      const result = await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
      expect(JSON.stringify(result)).toContain('OK:get_file_problems')
    }
  })

  it('服务端整个不可用时如实报错，不死循环重试', async () => {
    await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })

    // 关掉服务端 —— 现在真连不上了
    await fake.close()

    await expect(
      pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' }),
    ).rejects.toThrow()
  })

  it('工具自己报错（isError）不触发重连 —— 那是结果不是故障', async () => {
    // 这个 fake 永远成功，这里只验证「成功路径不会多握手」
    const before = fake.initCount()
    await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
    await pool.callTool('idea', 'get_file_problems', { filePath: 'b.java' })
    // 两次调用共用同一条连接 —— 只握手一次
    expect(fake.initCount()).toBe(before + 1)
  })

  it('定时刷清单失败也会自愈 —— 不只能靠调用工具', async () => {
    // 定时刷新（默认 60s）走的是同一条连接。
    // session 失效后它也会失败 —— 如果只记错误不丢连接，
    // 会一直拿坏 session 每分钟报一次错，永远好不了。
    //
    // 刷新间隔设小一点，方便测。
    await pool.closeAll()
    pool = new UpstreamPool([{ ...def, url: fake.url }], new EventBus(), {
      toolRefreshIntervalMs: 60,
    })

    // ① 先连上（拉一次清单会触发握手）
    await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
    const afterConnect = fake.initCount()
    expect(pool.getStatuses()[0]?.state).toBe('ready')

    // ② 服务端重启 —— session 失效
    fake.restart()

    // ③ 等它自己靠定时刷新恢复
    await new Promise((resolve) => setTimeout(resolve, 400))

    // 应该已经重新握过手了（不需要任何人调工具）
    expect(fake.initCount()).toBeGreaterThan(afterConnect)

    // 而且现在能正常调用
    const result = await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })
    expect(JSON.stringify(result)).toContain('OK:get_file_problems')
  })

  it('刷新失败时状态得降下去 —— 不能还报「连接成功」', async () => {
    // 之前：只记 `entry.error`，`state` 还是 `ready`。
    // 界面按 state 显示「连接成功」，错误被藏在下面 ——
    // 用户看到的就是「检测成功，一用就 session not found」。
    await pool.closeAll()
    pool = new UpstreamPool([{ ...def, url: fake.url }], new EventBus(), {
      toolRefreshIntervalMs: 40,
    })
    await pool.callTool('idea', 'get_file_problems', { filePath: 'a.java' })

    // 服务端整个关掉 —— 真连不上了，重连也接不上
    await fake.close()
    await new Promise((resolve) => setTimeout(resolve, 300))

    const status = pool.getStatuses().find((item) => item.serverId === 'idea')
    // **不能是 ready** —— 那是在骗人
    expect(status?.state).not.toBe('ready')
    // 错误也要留着，让人知道为什么
    expect(status?.error).toBeTruthy()
  })
})
