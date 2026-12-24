import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { describe, expect, it, vi } from 'vitest'
import McpServerModal from '../components/McpServerModal.vue'
import type { McpServerDef } from '@remote/agent-compose-mcp/types'

vi.mock('@/api/mcp', () => ({
  probeServerDef: vi.fn(async () => ({ ok: true, tools: 3 })),
  openUrl: vi.fn(async () => {}),
}))

const SERVER_A: McpServerDef = {
  id: 'a',
  name: 'a',
  transport: 'stdio',
  command: 'foo',
  enabled: true,
}

const SERVER_B: McpServerDef = {
  id: 'b',
  name: 'b',
  transport: 'stdio',
  command: 'bar',
  enabled: true,
}

/**
 * 编辑弹窗的「测试连接」结果不能跨数据残留 ——
 * 编辑别的 server 时看到的应该是它自己的（还没测过的）状态。
 */
describe('MCP server 弹窗的测试结果', () => {
  it('换一条数据编辑时，上一次的测试结果被清掉', async () => {
    const wrapper = mount({
      components: { NMessageProvider, McpServerModal },
      data: () => ({ server: SERVER_A as McpServerDef | null }),
      template: `
        <NMessageProvider>
          <McpServerModal :show="true" :server="server" @close="() => {}" />
        </NMessageProvider>
      `,
    })
    await flushPromises()

    const testButton = Array.from(document.querySelectorAll('button')).find(
      (button) => button.textContent?.trim() === '测试连接',
    )
    expect(testButton).toBeTruthy()
    testButton?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()

    expect(document.querySelector('.test-result')).toBeTruthy()

    // 换成另一条数据再打开编辑
    ;(wrapper.vm as unknown as { server: McpServerDef | null }).server = SERVER_B
    await flushPromises()

    expect(document.querySelector('.test-result')).toBeFalsy()

    document.body.innerHTML = ''
  })
})
