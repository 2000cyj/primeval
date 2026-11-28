import { flushPromises, mount, type DOMWrapper, type VueWrapper } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import SettingsView from '../views/SettingsView.vue'
import { resetUpdateState, useAppUpdate } from '@/composables/useAppUpdate'

/**
 * 设置页的版本检测。
 *
 * 三态：未检查 / 有新版本 / 已是最新。
 */

/** 后端命令的返回值，按用例改。 */
const updateResult = vi.hoisted(() => ({
  current: {
    currentVersion: '1.0.0',
    latestVersion: '1.2.0',
    hasUpdate: true,
    notes: '修了一些问题',
    publishedAt: '2026-11-13T10:00:00Z',
    releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
    downloadUrl: 'https://github.com/2000cyj/primeval/releases/download/v1.2.0/setup.exe',
    portableUrl: '',
  } as Record<string, unknown> | null,
  fail: false,
}))

const invokeMock = vi.hoisted(() => vi.fn())

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}))

const openUrlMock = vi.hoisted(() => vi.fn())
vi.mock('@/api/extensions', () => ({
  openExternal: openUrlMock,
}))

/**
 * 进度事件的 listen —— 真实环境由 Tauri 提供，测试里返回个取消函数就行。
 */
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
  return wrapper
}

/** 找按钮（按文字）。SettingsView 不 teleport，内容在 wrapper 里。 */
const buttonByText = (wrapper: VueWrapper, text: string): DOMWrapper<Element> | undefined =>
  wrapper.findAll('button').find((el) => el.text().includes(text))

beforeEach(() => {
  // 更新状态是全应用共享的（见 `@/composables/useAppUpdate`）——
  // 不重置的话，上一个用例留下的状态会串到下一个。
  resetUpdateState()
})

afterEach(() => {
  invokeMock.mockReset()
  openUrlMock.mockReset()
  listenMock.mockClear()
  document.body.innerHTML = ''
})

describe('设置页版本检测', () => {
  it('初始是「检查最新版本」', async () => {
    updateResult.current = null
    updateResult.fail = false
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') {
        return Promise.reject(new Error('不该被调用'))
      }
      return Promise.resolve([])
    })

    const wrapper = await mountView()
    expect(buttonByText(wrapper, '检查最新版本')).toBeTruthy()
  })

  it('检测到新版本时按钮变成「更新到 X.Y.Z」，并显示发布说明', async () => {
    updateResult.current = {
      currentVersion: '1.0.0',
      latestVersion: '1.2.0',
      hasUpdate: true,
      notes: '修了一些问题',
      publishedAt: '2026-11-13T10:00:00Z',
      releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
      downloadUrl: 'https://github.com/2000cyj/primeval/releases/download/v1.2.0/setup.exe',
      portableUrl: '',
    }
    updateResult.fail = false
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(updateResult.current)
      return Promise.resolve([])
    })

    const wrapper = await mountView()
    const button = buttonByText(wrapper, '检查最新版本')
    await button?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    const text = wrapper.text()
    expect(text).toContain('更新到 1.2.0')
    expect(text).toContain('修了一些问题')
    expect(text).toContain('检测到新版本')
  })

  it('已是最新时按钮禁用并显示「已是最新版本」', async () => {
    updateResult.current = {
      currentVersion: '1.0.0',
      latestVersion: '1.0.0',
      hasUpdate: false,
      notes: '',
      publishedAt: '',
      releaseUrl: '',
      downloadUrl: '',
      portableUrl: '',
    }
    updateResult.fail = false
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(updateResult.current)
      return Promise.resolve([])
    })

    const wrapper = await mountView()
    const button = buttonByText(wrapper, '检查最新版本')
    await button?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    const latest = buttonByText(wrapper, '已是最新版本')
    expect(latest).toBeTruthy()
    expect(latest?.attributes('disabled')).toBeDefined()
  })

  it('检测失败时回到未检查状态并报错', async () => {
    updateResult.fail = true
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.reject(new Error('连不上 GitHub'))
      return Promise.resolve([])
    })

    const wrapper = await mountView()
    const button = buttonByText(wrapper, '检查最新版本')
    await button?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    expect(buttonByText(wrapper, '检查最新版本')).toBeTruthy()
    expect(document.body.textContent ?? '').toContain('连不上 GitHub')
  })

  it('点「更新到」在应用内下载并安装，不打开浏览器', async () => {
    updateResult.current = {
      currentVersion: '1.0.0',
      latestVersion: '1.2.0',
      hasUpdate: true,
      notes: '',
      publishedAt: '',
      releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
      downloadUrl: 'https://github.com/2000cyj/primeval/releases/download/v1.2.0/setup.exe',
      portableUrl: '',
    }
    updateResult.fail = false
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(updateResult.current)
      // 应用内更新：后端下载 + 验签 + 安装
      if (cmd === 'install_update_and_restart') return Promise.resolve(true)
      return Promise.resolve([])
    })

    const wrapper = await mountView()
    await buttonByText(wrapper, '检查最新版本')?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    await buttonByText(wrapper, '更新到 1.2.0')?.trigger('click')
    await flushPromises()

    // 走的是后端的应用内更新命令
    expect(invokeMock).toHaveBeenCalledWith('install_update_and_restart')
    // 不是把用户丢到浏览器
    expect(openUrlMock).not.toHaveBeenCalled()
  })

  it('下载中把帮助中心关掉，进度照样在走（这条是「一直 0%」的回归）', async () => {
    // 真实故障：
    //   从帮助中心点「更新」→ 下载中把弹窗关掉 → 监听被取消
    //   → 后端还在下，进度事件没人收 → 界面永远 0% → 过一会儿安装器突然弹出来
    //
    // 监听的生命周期应该跟着「下载」走，不是跟着某个组件走。
    //
    // 这里必须挂**真的 HelpModal**（不是卸载设置页）——
    // 因为老 bug 恰恰是 HelpModal 自己在关闭时调的 `cleanupProgress()`。
    updateResult.current = {
      currentVersion: '1.0.0',
      latestVersion: '1.2.0',
      hasUpdate: true,
      notes: '',
      publishedAt: '',
      releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
      downloadUrl: 'https://github.com/2000cyj/primeval/releases/download/v1.2.0/setup.exe',
      portableUrl: '',
    }
    updateResult.fail = false

    let resolveInstall: (value: boolean) => void = () => {}
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(updateResult.current)
      if (cmd === 'install_update_and_restart') {
        return new Promise<boolean>((resolve) => {
          resolveInstall = resolve
        })
      }
      return Promise.resolve([])
    })

    // 记下监听器有没有被取消
    const unlistenCalls: number[] = []
    const progressHandlers: ((event: { payload: unknown }) => void)[] = []
    listenMock.mockImplementation(
      (_event: string, handler: (event: { payload: unknown }) => void) => {
        const index = progressHandlers.push(handler) - 1
        return Promise.resolve(() => {
          unlistenCalls.push(index)
        })
      },
    )

    // 先让下载跑起来（借用设置页那个已经验证过的入口）
    const wrapper = await mountView()
    await buttonByText(wrapper, '检查最新版本')?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()
    await buttonByText(wrapper, '更新到 1.2.0')?.trigger('click')
    await flushPromises()
    wrapper.unmount()

    expect(progressHandlers.length).toBeGreaterThan(0)
    const handler = progressHandlers.at(-1)

    // 下载进行中，打开帮助中心再关掉 —— 老代码在这里把监听掐了
    const HelpModal = (await import('../components/HelpModal.vue')).default
    const modal = mount(HelpModal, {
      props: { show: true },
      attachTo: document.body,
    })
    await flushPromises()
    await modal.setProps({ show: false })
    await flushPromises()
    modal.unmount()
    await flushPromises()

    // 监听不该被取消
    expect(unlistenCalls).toEqual([])

    // 后端继续推进度 —— 共享状态得跟着走
    handler?.({ payload: { downloaded: 25 * 1024 * 1024, total: 50 * 1024 * 1024 } })
    await flushPromises()

    const { downloadProgress } = useAppUpdate()
    expect(downloadProgress.value?.downloaded).toBe(25 * 1024 * 1024)

    resolveInstall(true)
    await flushPromises()
  })

  it('下载进度事件能真的把百分比推到界面上', async () => {
    // 这条防的是「进度一直是 0%」：
    // 后端发事件 → 前端收到 → 界面上得真的变。
    // 中间任何一环断了（监听的 event 名写错、ref 不是响应式的、
    // 百分比算错）这里都会挂。
    updateResult.current = {
      currentVersion: '1.0.0',
      latestVersion: '1.2.0',
      hasUpdate: true,
      notes: '',
      publishedAt: '',
      releaseUrl: 'https://github.com/2000cyj/primeval/releases/tag/v1.2.0',
      downloadUrl: 'https://github.com/2000cyj/primeval/releases/download/v1.2.0/setup.exe',
      portableUrl: '',
    }
    updateResult.fail = false

    // install 永远不返回 —— 模拟「正在下载」
    let resolveInstall: (value: boolean) => void = () => {}
    invokeMock.mockImplementation((cmd: string) => {
      if (cmd === 'check_app_update') return Promise.resolve(updateResult.current)
      if (cmd === 'install_update_and_restart') {
        return new Promise<boolean>((resolve) => {
          resolveInstall = resolve
        })
      }
      return Promise.resolve([])
    })

    // 把 listen 注册的回调抓出来，好往它手里塞进度
    const progressHandlers: ((event: { payload: unknown }) => void)[] = []
    listenMock.mockImplementation(
      (_event: string, handler: (event: { payload: unknown }) => void) => {
        progressHandlers.push(handler)
        return Promise.resolve(() => {})
      },
    )

    const wrapper = await mountView()
    await buttonByText(wrapper, '检查最新版本')?.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    await buttonByText(wrapper, '更新到 1.2.0')?.trigger('click')
    await flushPromises()

    // 后端发来的事件（50MB 的安装包，下了 20MB）
    progressHandlers.at(-1)?.({
      payload: { downloaded: 20 * 1024 * 1024, total: 50 * 1024 * 1024 },
    })
    await flushPromises()
    await wrapper.vm.$nextTick()

    // 40% —— 不是 0%
    expect(wrapper.text()).toContain('40%')
    expect(wrapper.text()).toContain('20.0')

    // 再推一次 —— 得跟着变
    progressHandlers.at(-1)?.({
      payload: { downloaded: 45 * 1024 * 1024, total: 50 * 1024 * 1024 },
    })
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(wrapper.text()).toContain('90%')

    resolveInstall(true)
    await flushPromises()
  })
})
