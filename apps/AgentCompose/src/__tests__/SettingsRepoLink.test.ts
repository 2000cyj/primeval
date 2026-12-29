import { flushPromises, mount, type DOMWrapper, type VueWrapper } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { describe, expect, it, vi } from 'vitest'
import SettingsView from '../views/SettingsView.vue'

/**
 * 设置页右上角的「GitHub 开源仓库」按钮。
 *
 * 点了要在系统浏览器里打开仓库地址 —— 走 Tauri 命令，不是 `<a target="_blank">`。
 */

const invokeMock = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}))

const openUrlMock = vi.hoisted(() => vi.fn())
vi.mock('@/api/extensions', () => ({
  openExternal: openUrlMock,
}))

const listenMock = vi.hoisted(() => vi.fn().mockResolvedValue(() => {}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: listenMock,
}))

/** 挂设置页 */
const mountView = async () => {
  const wrapper = mount({
    components: { NMessageProvider, SettingsView },
    template: '<NMessageProvider><SettingsView /></NMessageProvider>',
    attachTo: document.body,
  })
  await wrapper.vm.$nextTick()
  await flushPromises()
  return wrapper
}

/** 找按钮（按文字）。 */
const buttonByText = (wrapper: VueWrapper, text: string): DOMWrapper<Element> | undefined =>
  wrapper.findAll('button').find((el) => el.text().includes(text))

describe('设置页的 GitHub 开源仓库按钮', () => {
  it('右上角有按钮，点了打开仓库地址', async () => {
    const wrapper = await mountView()

    const button = buttonByText(wrapper, 'GitHub 开源仓库')
    expect(button).toBeDefined()

    await button!.trigger('click')
    await flushPromises()

    expect(openUrlMock).toHaveBeenCalledWith('https://github.com/2000cyj/primeval')
  })
})
