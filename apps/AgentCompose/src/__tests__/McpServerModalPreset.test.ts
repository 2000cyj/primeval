import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { describe, expect, it } from 'vitest'
import McpServerModal from '../components/McpServerModal.vue'

/**
 * MCP server 新增弹窗。
 *
 * 这里只验「预置一键填表」这一件事 ——
 * agent-browser 是内嵌浏览器页的本体，装成 MCP server 之后
 * 智能体就能驱动同一个浏览器（人看的和 agent 动的是同一个页面）。
 */
describe('MCP server 弹窗的常用预置', () => {
  it('新增时点 agent-browser 预置，表单被填好', async () => {
    mount({
      components: { NMessageProvider, McpServerModal },
      template: `
        <NMessageProvider>
          <McpServerModal :show="true" @close="() => {}" />
        </NMessageProvider>
      `,
    })
    await flushPromises()

    // NModal 是 teleport 出去的 —— 得从 document 上找
    const buttons = Array.from(document.querySelectorAll('button'))
    const preset = buttons.find((button) => button.textContent?.trim() === 'agent-browser')
    expect(preset).toBeTruthy()

    preset?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()

    const values = Array.from(document.querySelectorAll('input')).map(
      (input) => (input as HTMLInputElement).value,
    )
    // 名称 / id / command / args
    expect(values).toContain('agent-browser')
    expect(values).toContain('mcp')

    document.body.innerHTML = ''
  })

  it('编辑时不显示预置行', async () => {
    const wrapper = mount({
      components: { NMessageProvider, McpServerModal },
      template: `
        <NMessageProvider>
          <McpServerModal
            :show="true"
            :server="{
              id: 'x',
              name: 'x',
              transport: 'stdio',
              command: 'foo',
            }"
            @close="() => {}"
          />
        </NMessageProvider>
      `,
    })
    await flushPromises()

    expect(wrapper.find('.preset-row').exists()).toBe(false)
    document.body.innerHTML = ''
  })
})
