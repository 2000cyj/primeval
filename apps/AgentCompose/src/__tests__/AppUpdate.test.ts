import { mount, type VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick } from 'vue'
import { NMessageProvider, NModal } from 'naive-ui'
import AppUpdate from '@/components/AppUpdate.vue'
import { resetUpdateState } from '@/composables/useAppUpdate'

/**
 * 左下角的版本提示。
 *
 * 关注三件事：
 * - 没新版本时显示当前版本；
 * - 查到了新版本，文字变成「发现新版本」，右边跟着新版本号；
 * - 同一个版本只弹一次窗。
 */

const invokeMock = vi.hoisted(() => vi.fn())
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }))

// 开发模式标记 —— 组件里的「预览更新弹窗」按钮靠它出现。
// 直接 mock 掉整个模块：`data/devViews` 在模块加载时就读 `__DEV__`，
// 测试环境里那个常量不存在，会直接报错。
vi.mock('@/data/devViews', () => ({ isDev: true }))

const listenMock = vi.hoisted(() => vi.fn().mockResolvedValue(() => {}))
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }))

const openUrlMock = vi.hoisted(() => vi.fn())
vi.mock('@/api/extensions', () => ({ openExternal: openUrlMock }))

const latestInfo = {
  currentVersion: '1.0.0',
  latestVersion: '1.2.0',
  hasUpdate: true,
  notes: '修了一些问题',
  publishedAt: '2026-11-13T10:00:00Z',
  releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
  downloadUrl: '',
  portableUrl: '',
}

const sameInfo = { ...latestInfo, latestVersion: '1.0.0', hasUpdate: false }

/** 挂上 provider —— 组件要用 naive-ui 的 message API。 */
const mountAppUpdate = (): VueWrapper => {
  const Shell = defineComponent({
    components: { NMessageProvider, AppUpdate },
    setup() {
      return () => h(NMessageProvider, null, { default: () => h(AppUpdate) })
    },
  })
  return mount(Shell, { attachTo: document.body })
}

/** 等后台那次检查跑完。 */
const settle = async (): Promise<void> => {
  for (let i = 0; i < 5; i += 1) {
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
  }
}

beforeEach(() => {
  resetUpdateState()
  invokeMock.mockReset()
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === 'check_app_update') return Promise.resolve(sameInfo)
    if (cmd === 'app_version') return Promise.resolve('1.0.0')
    return Promise.resolve([])
  })
})

afterEach(() => {
  resetUpdateState()
  document.body.innerHTML = ''
})

describe('左下角的版本提示', () => {
  it('没有新版本时显示当前版本', async () => {
    const wrapper = mountAppUpdate()
    await settle()
    // 左边只写「当前版本」，版本号在右边那一栏
    expect(wrapper.text()).toContain('当前版本')
    expect(wrapper.text()).toContain('v1.0.0')
  })

  it('查到了新版本就变成「发现新版本」并弹窗', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(latestInfo)
      if (cmd === 'app_version') return Promise.resolve('1.0.0')
      return Promise.resolve([])
    })

    const wrapper = mountAppUpdate()
    await settle()

    // 左下角那行
    expect(wrapper.text()).toContain('发现新版本')
    expect(wrapper.text()).toContain('v1.2.0')

    // 弹窗（naive-ui 的 NModal 渲染到 body 上）
    const dialog = document.body.textContent ?? ''
    expect(dialog).toContain('发现新版本 v1.2.0')
    expect(dialog).toContain('当前版本: v1.0.0 → 最新版本: v1.2.0')
  })

  it('开发模式能直接把弹窗点出来（用假数据看样式）', async () => {
    const wrapper = mountAppUpdate()
    await settle()

    const preview = wrapper.find('button.preview-btn')
    expect(preview.exists()).toBe(true)

    await preview.trigger('click')
    await settle()

    // 假数据的版本号出现在弹窗里
    const dialog = document.body.textContent ?? ''
    expect(dialog).toContain('发现新版本 v1.0.20')
    expect(dialog).toContain('当前版本: v1.0.19 → 最新版本: v1.0.20')
  })

  it('同一个版本不重复弹窗', async () => {
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(latestInfo)
      if (cmd === 'app_version') return Promise.resolve('1.0.0')
      return Promise.resolve([])
    })

    const wrapper = mountAppUpdate()
    await settle()
    // 弹窗确实开了
    expect(wrapper.findComponent(NModal).props('show')).toBe(true)

    // 关掉弹窗（跟点「取消」一样 —— 走 update:show）
    wrapper.findComponent(NModal).vm.$emit('update:show', false)
    await nextTick()
    await settle()
    expect(wrapper.findComponent(NModal).props('show')).toBe(false)

    // 再查一次 —— 同一个版本不再弹
    const check = wrapper.find('button.status-btn')
    await check.trigger('click')
    await settle()
    expect(wrapper.findComponent(NModal).props('show')).toBe(false)
  })

  it('点左边的图标能手动检查', async () => {
    const wrapper = mountAppUpdate()
    await settle()
    invokeMock.mockClear()

    await wrapper.find('button.status-btn').trigger('click')
    await settle()

    expect(invokeMock.mock.calls.some(([cmd]) => cmd === 'check_app_update')).toBe(true)
  })
})
