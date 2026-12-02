/**
 * 一个假的 Streamable HTTP MCP server —— 用来复现 IDEA MCP 那类问题。
 *
 * # 为什么需要
 *
 * IDEA 的 MCP server 用 **Streamable HTTP**：session 由**服务端**分配
 * （`mcp-session-id` 响应头）。IDEA 重启 / 插件重载后，服务端的
 * session 表清空，旧 session id 就成了废的 —— 之后任何请求都回
 * `Streamable HTTP session not found`。
 *
 * 关键在于：**POST 失败不会触发传输层断开**（HTTP 还是通的，
 * 只是服务端说「这个 session 我不认识」）。所以 MCP 客户端的
 * `onclose` 不触发 → 不会自动重连 → 连接永远卡在坏 session 上。
 *
 * 这个 fake 支持 `restart()`：清空 session 表 —— 模拟 IDEA 重启。
 */
import { createServer, type Server } from 'node:http'
import { randomUUID } from 'node:crypto'

/** 一个会话。 */
type Session = {
  id: string
  initialized: boolean
}

export type FakeMcpServer = {
  /** 端口 */
  port: number
  /** URL（客户端要连的那个） */
  url: string
  /** 模拟服务端重启 —— session 表清空 */
  restart: () => void
  /** 收到过几次 tools/call */
  callCount: () => number
  /** 收到过几次 initialize（= 重新握手的次数） */
  initCount: () => number
  /** 关掉 */
  close: () => Promise<void>
}

/** 起一个假的 Streamable HTTP MCP server。 */
export async function startFakeMcpServer(): Promise<FakeMcpServer> {
  const sessions = new Map<string, Session>()
  let calls = 0
  let inits = 0

  const server: Server = createServer((req, res) => {
    if (req.method !== 'POST') {
      res.writeHead(405).end()
      return
    }
    let body = ''
    req.on('data', (chunk: Buffer) => {
      body += chunk.toString('utf8')
    })
    req.on('end', () => {
      let message: { id?: number; method?: string; params?: { name?: string } }
      try {
        message = JSON.parse(body)
      } catch {
        res.writeHead(400).end()
        return
      }

      // ── initialize：发一个新 session ──
      if (message.method === 'initialize') {
        inits += 1
        const id = randomUUID()
        sessions.set(id, { id, initialized: false })
        res.writeHead(200, {
          'content-type': 'application/json',
          'mcp-session-id': id,
        })
        res.end(
          JSON.stringify({
            jsonrpc: '2.0',
            id: message.id,
            result: {
              protocolVersion: '2024-11-05',
              capabilities: { tools: { listChanged: true } },
              serverInfo: { name: 'fake-idea-mcp', version: '1.0.0' },
            },
          }),
        )
        return
      }

      // ── 其余请求都要带 session ──
      const sessionId = req.headers['mcp-session-id']
      const key = Array.isArray(sessionId) ? sessionId[0] : sessionId
      if (!key || !sessions.has(key)) {
        // **IDEA 的原话** —— agent 侧看到的错误就是这个
        res
          .writeHead(404, { 'content-type': 'text/plain' })
          .end('Streamable HTTP session not found')
        return
      }

      if (message.method === 'notifications/initialized') {
        res.writeHead(202).end()
        return
      }

      if (message.method === 'tools/list') {
        res.writeHead(200, {
          'content-type': 'application/json',
          'mcp-session-id': key,
        })
        res.end(
          JSON.stringify({
            jsonrpc: '2.0',
            id: message.id,
            result: {
              tools: [
                {
                  name: 'get_file_problems',
                  description: '查文件的问题',
                  inputSchema: {
                    type: 'object',
                    properties: { filePath: { type: 'string' } },
                  },
                },
              ],
            },
          }),
        )
        return
      }

      if (message.method === 'tools/call') {
        calls += 1
        res.writeHead(200, {
          'content-type': 'application/json',
          'mcp-session-id': key,
        })
        res.end(
          JSON.stringify({
            jsonrpc: '2.0',
            id: message.id,
            result: {
              content: [
                {
                  type: 'text',
                  text: `OK:${message.params?.name ?? '?'}:${calls}`,
                },
              ],
            },
          }),
        )
        return
      }

      res.writeHead(200, {
        'content-type': 'application/json',
        'mcp-session-id': key,
      })
      res.end(JSON.stringify({ jsonrpc: '2.0', id: message.id, result: {} }))
    })
  })

  await new Promise<void>((resolve) => {
    server.listen(0, '127.0.0.1', resolve)
  })
  const address = server.address()
  const port = typeof address === 'object' && address ? address.port : 0

  return {
    port,
    url: `http://127.0.0.1:${port}/stream`,
    restart: () => {
      sessions.clear()
    },
    callCount: () => calls,
    initCount: () => inits,
    close: () =>
      new Promise<void>((resolve) => {
        server.close(() => resolve())
      }),
  }
}
