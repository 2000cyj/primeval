import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import BrowserView from '../views/BrowserView.vue'
import type { BrowserInputEvent } from '@/api/browser'

/**
 * 内嵌浏览器页面。
 *
 * 真实的后端是 Rust 侧的 Tauri command —— 这里 mock 掉 invoke / listen，
 * 让页面自己那层桥（`@/api/browser`）跑真逻辑：
 * 命令名、参数数组、事件载荷的处理都按真的来验。
 */
const invokeMock = vi.hoisted(() => vi.fn())
const listenMock = vi.hoisted(() => vi.fn())
const saveMock = vi.hoisted(() => vi.fn())
const createImageBitmapMock = vi.hoisted(() => vi.fn())

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}))

vi.mock('@tauri-apps/api/event', () => ({
  listen: listenMock,
}))

vi.mock('@tauri-apps/plugin-dialog', () => ({
  save: saveMock,
}))

/** 已注册的事件监听 —— 测试用它往页面推事件 */
const handlers = new Map<string, (event: { payload: unknown }) => void>()

/** agent-browser 已装好的状态 */
const installedStatus = {
  installed: true,
  version: 'agent-browser 0.45.0',
  path: 'C:/tools/agent-browser.exe',
  source: 'PATH',
  engineReady: true,
  port: 9222,
  connected: false,
  screencasting: false,
  session: 'default',
}

/** 让 invoke 按命令名返回对应数据 */
const stubInvoke = (overrides: Record<string, unknown> = {}): void => {
  invokeMock.mockImplementation((command: string) => {
    if (command in overrides) return Promise.resolve(overrides[command])
    switch (command) {
      case 'browser_status':
        return Promise.resolve(installedStatus)
      case 'browser_engine_ready':
        return Promise.resolve(true)
      case 'browser_cmd':
        return Promise.resolve({ ok: true, code: 0, stdout: '', stderr: '' })
      case 'browser_stream_connect':
        return Promise.resolve({
          enabled: true,
          port: 9222,
          connected: true,
          screencasting: true,
          viewportWidth: 1280,
          viewportHeight: 720,
        })
      default:
        return Promise.resolve(null)
    }
  })
}

/** 往页面推一个 Tauri 事件 */
const emitEvent = (name: string, payload: unknown): void => {
  handlers.get(name)?.({ payload })
}

/** 推一个「页面已打开」的事件 —— 之后的帧才属于这个标签 */
const emitPageOpened = (url = 'https://example.com/'): void => {
  emitEvent('browser:url', { type: 'url', url, timestamp: 1 })
}

/** 一帧的样子 */
const framePayload = (seq: number, data = 'AAAA') => ({
  type: 'frame',
  seq,
  data,
  metadata: {
    deviceWidth: 1280,
    deviceHeight: 720,
    scrollOffsetX: 0,
    scrollOffsetY: 0,
    timestamp: seq,
  },
})

/** 画布上调用过的绘图调用 */
const drawImageMock = vi.hoisted(() => vi.fn())

/**
 * jsdom 没有实现 canvas —— 补一个假的 2D 上下文。
 *
 * 补的是**浏览器缺失的 API**，不是页面自己的逻辑：
 * 页面怎么算缩放、怎么算坐标、怎么 drawImage，都还是真的在跑。
 */
class FakeImage {
  onload: (() => void) | null = null
  onerror: (() => void) | null = null
  naturalWidth = 1280
  naturalHeight = 720
  #src = ''

  set src(value: string) {
    this.#src = value
    setTimeout(() => this.onload?.(), 0)
  }

  get src(): string {
    return this.#src
  }
}

/** 挂着的 wrapper —— 测完要拆掉 */
const mounted: { unmount: () => void }[] = []

const mountView = async () => {
  const wrapper = mount({
    components: { NMessageProvider, BrowserView },
    template: '<NMessageProvider><BrowserView /></NMessageProvider>',
  })
  mounted.push(wrapper)
  await flushPromises()
  await wrapper.vm.$nextTick()
  return wrapper
}

/** 找某个 invoke 调用 */
const callsOf = (command: string): unknown[][] =>
  invokeMock.mock.calls.filter((call) => call[0] === command)

/** 回传过的输入事件 */
const inputEvents = (): BrowserInputEvent[] =>
  callsOf('browser_input').map((call) => (call[1] as { event: BrowserInputEvent }).event)

/**
 * 等一帧画完。
 *
 * 画面是走 rAF + createImageBitmap 的 —— 得等这个循环转一圈。
 */
const waitForPaint = async (): Promise<void> => {
  await new Promise((resolve) => setTimeout(resolve, 60))
  await flushPromises()
  await new Promise((resolve) => setTimeout(resolve, 0))
  await flushPromises()
}

/** 打开页面菜单里的某一项（先展开分组，再选子项） */
const openMenuPath = async (
  wrapper: { find: (selector: string) => { trigger: (event: string) => Promise<unknown> } },
  group: string,
  child: string,
): Promise<void> => {
  await wrapper.find('button[aria-label="页面菜单"]').trigger('click')
  await flushPromises()
  await nextTick()
  const groupItem = Array.from(document.querySelectorAll('.menu-item')).find(
    (node) => (node.textContent ?? '').trim() === group,
  )
  groupItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  await flushPromises()
  await nextTick()
  const childItem = Array.from(document.querySelectorAll('.menu-item')).find(
    (node) => (node.textContent ?? '').trim() === child,
  )
  childItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  await flushPromises()
  await nextTick()
}

/** 打开页面菜单，点一个没有子菜单的项 */
const clickMenuItem = async (
  wrapper: { find: (selector: string) => { trigger: (event: string) => Promise<unknown> } },
  label: string,
): Promise<void> => {
  await wrapper.find('button[aria-label="页面菜单"]').trigger('click')
  await flushPromises()
  await nextTick()
  const item = Array.from(document.querySelectorAll('.menu-item')).find(
    (node) => (node.textContent ?? '').trim() === label,
  )
  item?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
  await flushPromises()
  await nextTick()
}

/** 确认弹窗里的按钮（按文字找） */
const confirmButton = (label: string): HTMLElement | undefined =>
  Array.from(document.querySelectorAll<HTMLElement>('.n-card__footer .n-button')).find(
    (node) => (node.textContent ?? '').trim() === label,
  )

/** 确认弹窗的正文 */
const confirmModalText = (): string => document.querySelector('.n-modal')?.textContent ?? ''

/** 等 Vue 把 DOM 更新完 */
const nextTick = async (): Promise<void> => {
  await new Promise((resolve) => setTimeout(resolve, 0))
}

beforeEach(() => {
  handlers.clear()
  listenMock.mockImplementation((name: string, handler: (event: { payload: unknown }) => void) => {
    handlers.set(name, handler)
    return Promise.resolve(() => {
      handlers.delete(name)
    })
  })
  stubInvoke()
  vi.stubGlobal('Image', FakeImage)
  // jsdom 没有 createImageBitmap —— 补一个假的解码器
  createImageBitmapMock.mockImplementation(async () => ({ width: 1280, height: 720 }))
  vi.stubGlobal('createImageBitmap', createImageBitmapMock)
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
    drawImage: drawImageMock,
    clearRect: vi.fn(),
    setTransform: vi.fn(),
  } as unknown as CanvasRenderingContext2D)
  // jsdom 的元素没有布局 —— 给 canvas 一个固定尺寸，好验坐标换算
  Object.defineProperty(HTMLCanvasElement.prototype, 'clientWidth', {
    configurable: true,
    get: () => 800,
  })
  Object.defineProperty(HTMLCanvasElement.prototype, 'clientHeight', {
    configurable: true,
    get: () => 600,
  })
})

afterEach(() => {
  for (const wrapper of mounted.splice(0)) wrapper.unmount()
  document.body.innerHTML = ''
  invokeMock.mockReset()
  listenMock.mockReset()
  saveMock.mockReset()
  createImageBitmapMock.mockReset()
  drawImageMock.mockReset()
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('内嵌浏览器页面', () => {
  it('没装 agent-browser 时给出安装提示与命令', async () => {
    stubInvoke({
      browser_status: { ...installedStatus, installed: false, engineReady: false },
    })
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('还没装 agent-browser')
    expect(wrapper.text()).toContain('npm install -g agent-browser')
    // 没装的时候不该画浏览器外壳
    expect(wrapper.find('.viewport-canvas').exists()).toBe(false)
  })

  it('装了但没下内核时提示下载内核', async () => {
    stubInvoke({
      browser_status: { ...installedStatus, engineReady: false },
      browser_engine_ready: false,
    })
    const wrapper = await mountView()

    expect(wrapper.text()).toContain('还需下载浏览器内核')
    expect(wrapper.text()).toContain('agent-browser install')
  })

  it('正常状态：画出地址栏、视口与状态栏', async () => {
    const wrapper = await mountView()

    expect(wrapper.find('.address-input').exists()).toBe(true)
    expect(wrapper.find('.viewport-canvas').exists()).toBe(true)
    expect(wrapper.get('.status-bar').text()).toContain('agent-browser 0.45.0')
    // 还没打开页面 —— 显示起始页
    expect(wrapper.find('.start-page').exists()).toBe(true)
  })

  it('地址栏回车 → 用 browser_cmd 打开补全后的地址', async () => {
    const wrapper = await mountView()

    const input = wrapper.find('.address-input input')
    await input.setValue('example.com')
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()

    const cmdCalls = callsOf('browser_cmd')
    expect(cmdCalls.length).toBeGreaterThan(0)
    // 没有协议头时补 https://
    expect(cmdCalls[0]?.[1]).toEqual({ args: ['open', 'https://example.com'] })
  })

  it('后退 / 前进 / 刷新各发一条命令', async () => {
    const wrapper = await mountView()

    const buttonOf = (label: string) =>
      wrapper.findAll('button').find((button) => button.attributes('aria-label') === label)

    await buttonOf('后退')?.trigger('click')
    await buttonOf('前进')?.trigger('click')
    await buttonOf('刷新')?.trigger('click')
    await flushPromises()

    const args = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(args).toContainEqual(['back'])
    expect(args).toContainEqual(['forward'])
    expect(args).toContainEqual(['reload'])
  })

  it('收到帧 → 解码后画到 canvas 上（按视口像素算缩放）', async () => {
    await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    expect(drawImageMock).toHaveBeenCalledTimes(1)
    // 画布 800×600，视口 1280×720 → 适应窗口的缩放比是 0.625
    const args = drawImageMock.mock.calls[0] as unknown[]
    expect(args.slice(1)).toEqual([0, 75, 800, 450])
  })

  it('连着来三帧 → 合并成一次绘制，只画最新的那帧', async () => {
    await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1, 'AAAA'))
    emitEvent('browser:frame', framePayload(2, 'BBBB'))
    emitEvent('browser:frame', framePayload(3, 'CCCC'))
    await waitForPaint()

    // 帧来得比渲染快 —— 只画一次，不该解三张图
    expect(drawImageMock).toHaveBeenCalledTimes(1)
    expect(createImageBitmapMock).toHaveBeenCalledTimes(1)
  })

  it('视口里的点击换算成浏览器坐标后回传', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    await wrapper.find('.viewport-canvas').trigger('mousedown', {
      clientX: 100,
      clientY: 200,
      button: 0,
    })
    await flushPromises()

    const inputCalls = callsOf('browser_input')
    expect(inputCalls.length).toBeGreaterThan(0)
    // 协议里的类型是 `input_mouse` —— 不是 `mouse`（名字不对 daemon 会直接忽略）
    expect(inputCalls[0]?.[1]).toEqual({
      event: {
        type: 'input_mouse',
        eventType: 'mousePressed',
        x: 160,
        y: 200,
        button: 'left',
        clickCount: 1,
      },
    })
  })

  it('画面变了不显示「agent 正在操作」—— agent 的动作我们看不到', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    // 画面在变（动画、轮播图、用户自己滚动……都会让帧变）
    emitEvent('browser:frame', framePayload(2, 'BBBB'))
    emitEvent('browser:frame', framePayload(3, 'CCCC'))
    await waitForPaint()

    // 曾经这里会显示「agent 正在操作」—— 那是猜的，而且基本猜不准
    expect(wrapper.find('.agent-overlay').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('agent 正在操作')
    expect(wrapper.text()).not.toContain('agent 操作中')
  })

  it('没有按键时也回传 mouseMoved —— 页面里的 hover 靠它', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    await wrapper.find('.viewport-canvas').trigger('mousemove', {
      clientX: 120,
      clientY: 200,
      buttons: 0,
    })
    await flushPromises()

    const moved = inputEvents().filter((event) => event.eventType === 'mouseMoved')
    expect(moved.length).toBe(1)
    expect(moved[0]).toMatchObject({ type: 'input_mouse', x: 192, y: 200 })
  })

  it('画面外松开鼠标 → 坐标夹到画面内，浏览器那边不会卡住按钮', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    const canvas = wrapper.find('.viewport-canvas')
    await canvas.trigger('mousedown', { clientX: 100, clientY: 200, button: 0 })
    // 指针拖到了画面外才松开
    await canvas.trigger('mouseup', { clientX: 2000, clientY: 2000, button: 0 })
    await flushPromises()

    const released = inputEvents().filter((event) => event.eventType === 'mouseReleased')
    expect(released.length).toBe(1)
    // 画面是 1280×720 的视口像素 —— 夹到边界上
    expect(released[0]).toMatchObject({ x: 1280, y: 720 })
  })

  it('输入失败 → 同一个错误 1 秒内只提示一次（不是 toast 风暴）', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'browser_status') return Promise.resolve(installedStatus)
      if (command === 'browser_input') return Promise.reject(new Error('流没连上'))
      return Promise.resolve(null)
    })
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()

    const canvas = wrapper.find('.viewport-canvas')
    for (const x of [100, 120, 140]) {
      await canvas.trigger('mousedown', { clientX: x, clientY: 200, button: 0 })
    }
    await flushPromises()
    await wrapper.vm.$nextTick()

    expect(document.querySelectorAll('.n-message').length).toBe(1)
  })

  it('页面菜单里有五个分组：视图 / 捕获 / 页面 / 会话 / 危险区', async () => {
    const wrapper = await mountView()

    const trigger = wrapper.find('button[aria-label="页面菜单"]')
    expect(trigger.exists()).toBe(true)
    await trigger.trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    const titles = Array.from(document.querySelectorAll('.menu-group-title')).map((node) =>
      (node.textContent ?? '').trim(),
    )
    expect(titles).toEqual(['视图', '捕获', '页面', '会话', '危险区'])
  })

  it('视口尺寸没变 → 不重复发 set viewport', async () => {
    const wrapper = await mountView()

    await openMenuPath(wrapper, '视口尺寸', '跟随窗口')
    await openMenuPath(wrapper, '视口尺寸', '跟随窗口')

    const setCalls = callsOf('browser_cmd')
      .map((call) => (call[1] as { args: string[] }).args)
      .filter((args) => args[0] === 'set')
    expect(setCalls.length).toBe(1)
  })

  it('browser:url 推来的真实 URL 会显示在地址栏上', async () => {
    const wrapper = await mountView()

    emitEvent('browser:url', { type: 'url', url: 'https://example.com/page', timestamp: 1 })
    await wrapper.vm.$nextTick()

    const addressInput = wrapper.find('.address-input input').element as HTMLInputElement
    expect(addressInput.value).toBe('https://example.com/page')
    // https → 锁
    expect(wrapper.find('.address-icon.secure').exists()).toBe(true)
  })

  it('http 页面显示警告图标，不给假安全感', async () => {
    const wrapper = await mountView()

    emitEvent('browser:url', { type: 'url', url: 'http://example.com', timestamp: 1 })
    await wrapper.vm.$nextTick()

    expect(wrapper.find('.address-icon.warn').exists()).toBe(true)
    expect(wrapper.find('.address-icon.secure').exists()).toBe(false)
  })

  it('新建标签 → 落到起始页，不留着上个页面的画面', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    await waitForPaint()
    expect(wrapper.find('.start-page').exists()).toBe(false)

    await wrapper.find('button[aria-label="新建标签页"]').trigger('click')
    await wrapper.vm.$nextTick()

    // 新标签是空的 —— 回起始页
    expect(wrapper.find('.start-page').exists()).toBe(true)
    // 上一个页面的画面不能留在新标签里
    expect(drawImageMock).toHaveBeenCalledTimes(1)
  })

  it('检查器抽屉默认收起，打开后有 Snapshot / Console / 命令记录三个页签', async () => {
    const wrapper = await mountView()

    expect(wrapper.find('.inspector').exists()).toBe(false)

    const trigger = wrapper.find('button[aria-label="页面菜单"]')
    await trigger.trigger('click')
    await flushPromises()

    const inspectorItem = Array.from(document.querySelectorAll('.menu-item')).find(
      (node) => (node.textContent ?? '').trim() === '检查器',
    )
    inspectorItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()

    // 「检查器」是分组 —— 先展开子菜单，再选 Snapshot
    const snapshotItem = Array.from(document.querySelectorAll('.menu-item')).find(
      (node) => (node.textContent ?? '').trim() === 'Snapshot',
    )
    snapshotItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()

    const tabs = wrapper.findAll('.inspector-tab').map((node) => node.text())
    expect(tabs[0]).toContain('Snapshot')
    expect(tabs[1]).toContain('Console')
    expect(tabs[2]).toContain('命令记录')
  })

  it('并行跑命令 → 浮层等最后一条跑完才关', async () => {
    const resolvers: (() => void)[] = []
    invokeMock.mockImplementation((command: string) => {
      if (command === 'browser_status') return Promise.resolve(installedStatus)
      if (command === 'browser_cmd') {
        return new Promise((resolve) => {
          resolvers.push(() => resolve({ ok: true, code: 0, stdout: '', stderr: '' }))
        })
      }
      return Promise.resolve(null)
    })
    const wrapper = await mountView()

    await openMenuPath(wrapper, '检查器', 'Console')
    // console 与 errors 是并行跑的
    expect(resolvers.length).toBe(2)
    expect(wrapper.find('.agent-overlay').exists()).toBe(true)

    // 先返回的那条 —— 另一条还在跑，浮层不能关
    resolvers[0]?.()
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('.agent-overlay').exists()).toBe(true)

    // 最后一条跑完 —— 才关
    resolvers[1]?.()
    await flushPromises()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('.agent-overlay').exists()).toBe(false)
  })

  it('流状态载荷缺 connected 字段 → 保留旧值，不误判成断开', async () => {
    const wrapper = await mountView()

    emitEvent('browser:status', {
      type: 'status',
      connected: true,
      screencasting: true,
      viewportWidth: 1280,
      viewportHeight: 720,
    })
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.status-bar').text()).toContain('流已连接')

    // 这一条载荷里没有 connected —— 不能当成「没连上」
    emitEvent('browser:status', { type: 'status', screencasting: true })
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.status-bar').text()).toContain('流已连接')
  })

  it('组件在监听注册完成前被卸载 → 监听器当场解掉，不留在事件总线上', async () => {
    const unlisten = vi.fn()
    listenMock.mockImplementation(
      () => new Promise((resolve) => setTimeout(() => resolve(unlisten), 0)),
    )

    const wrapper = mount({
      components: { NMessageProvider, BrowserView },
      template: '<NMessageProvider><BrowserView /></NMessageProvider>',
    })
    wrapper.unmount()
    await new Promise((resolve) => setTimeout(resolve, 50))

    // 注册了几个就得解掉几个 —— 不能有监听留在总线里
    expect(listenMock.mock.calls.length).toBeGreaterThan(0)
    expect(unlisten).toHaveBeenCalledTimes(listenMock.mock.calls.length)
  })

  it('Snapshot 按真实的输出格式解析（ref 在方括号里，不是行首 @e1）', async () => {
    // agent-browser 0.45 的真实输出 —— 之前按旧文档写的解析器一个 ref 都提不出来
    const realSnapshot = [
      '- heading "一级标题" [level=1, ref=e5]',
      '- link "一个链接" [ref=e7]',
      '- button "点我" [ref=e8]',
      '- textbox "邮箱" [ref=e10]',
      '- textbox [ref=e11]: 预填的值',
      '- combobox [expanded=false, ref=e12]: 一',
      '  - option "一" [selected, ref=e13]',
    ].join('\n')

    stubInvoke({
      browser_cmd: { ok: true, code: 0, stdout: realSnapshot, stderr: '' },
    })

    const wrapper = await mountView()

    const trigger = wrapper.find('button[aria-label="页面菜单"]')
    await trigger.trigger('click')
    await flushPromises()

    const inspectorItem = Array.from(document.querySelectorAll('.menu-item')).find(
      (node) => (node.textContent ?? '').trim() === '检查器',
    )
    inspectorItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()

    const snapshotItem = Array.from(document.querySelectorAll('.menu-item')).find(
      (node) => (node.textContent ?? '').trim() === 'Snapshot',
    )
    snapshotItem?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    await wrapper.vm.$nextTick()

    const refs = wrapper.findAll('.snapshot-ref').map((node) => node.text())
    // ref 得提出来，而且不带 @
    expect(refs).toContain('e5')
    expect(refs).toContain('e13')
    expect(refs.every((ref) => !ref.startsWith('@'))).toBe(true)
  })

  it('canvas 带 role 和能说明当前页面的 aria-label', async () => {
    const wrapper = await mountView()

    const canvas = wrapper.find('.viewport-canvas')
    expect(canvas.attributes('role')).toBe('application')
    expect(canvas.attributes('aria-label')).toContain('浏览器视口')

    emitEvent('browser:url', { type: 'url', url: 'https://example.com/page', timestamp: 1 })
    await wrapper.vm.$nextTick()
    expect(canvas.attributes('aria-label')).toContain('https://example.com/page')
  })

  it('重新连接流之后 → 序号从头开始的帧照样画得出来（不再永久冻结）', async () => {
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(5))
    await waitForPaint()
    expect(drawImageMock).toHaveBeenCalledTimes(1)

    // 菜单里的「重新连接流」—— 断流 + 重连，daemon 那边序号从头开始
    await clickMenuItem(wrapper, '重新连接流')
    await flushPromises()

    // 新流的帧：序号比之前的小
    emitEvent('browser:frame', framePayload(1, 'BBBB'))
    await waitForPaint()

    expect(drawImageMock).toHaveBeenCalledTimes(2)
  })

  it('切标签时在途解码的旧帧不会贴到新标签上', async () => {
    // 解码卡住 —— 模拟「解码还没回来就切了标签」
    const releases: (() => void)[] = []
    createImageBitmapMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          releases.push(() => resolve({ width: 1280, height: 720 }))
        }),
    )
    const wrapper = await mountView()

    emitPageOpened()
    emitEvent('browser:frame', framePayload(1))
    // 等 rAF 跑起来、进入解码
    await new Promise((resolve) => setTimeout(resolve, 40))
    expect(createImageBitmapMock).toHaveBeenCalledTimes(1)

    // 解码还没回来就切标签
    await wrapper.find('button[aria-label="新建标签页"]').trigger('click')
    await wrapper.vm.$nextTick()

    // 解码回来了 —— 这张帧已经过期，不能画
    for (const release of releases) release()
    await waitForPaint()

    expect(drawImageMock).not.toHaveBeenCalled()
  })

  it('清理类操作要二次确认 —— 不点头就不执行', async () => {
    const wrapper = await mountView()

    await clickMenuItem(wrapper, '清理 Cookie')

    // 还没执行
    const args = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(args.some((item) => item[0] === 'cookies')).toBe(false)
    // 弹窗说清了后果
    expect(confirmModalText()).toContain('清理 Cookie')
    expect(confirmModalText()).toContain('agent')

    // 取消 → 还是不执行
    confirmButton('取消')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    const afterCancel = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(afterCancel.some((item) => item[0] === 'cookies')).toBe(false)

    // 再来一次 → 点头才执行
    await clickMenuItem(wrapper, '清理 Cookie')
    confirmButton('清理 Cookie')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    const afterConfirm = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(afterConfirm).toContainEqual(['cookies', 'clear'])
  })

  it('关闭浏览器会话也要确认 —— agent 会被一起断掉', async () => {
    const wrapper = await mountView()

    await clickMenuItem(wrapper, '关闭浏览器会话（agent 也会断）')

    const args = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(args.some((item) => item[0] === 'close')).toBe(false)
    expect(confirmModalText()).toContain('agent')

    confirmButton('关闭会话')?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()
    const afterConfirm = callsOf('browser_cmd').map((call) => (call[1] as { args: string[] }).args)
    expect(afterConfirm).toContainEqual(['close'])
  })

  it('三个清理项都在危险区分组里', async () => {
    const wrapper = await mountView()

    await wrapper.find('button[aria-label="页面菜单"]').trigger('click')
    await flushPromises()
    await wrapper.vm.$nextTick()

    const groups = Array.from(document.querySelectorAll('.menu-group')).map((group) => ({
      title: (group.querySelector('.menu-group-title')?.textContent ?? '').trim(),
      items: Array.from(group.querySelectorAll('.menu-item')).map((node) =>
        (node.textContent ?? '').trim(),
      ),
    }))
    const danger = groups.find((group) => group.title === '危险区')
    const session = groups.find((group) => group.title === '会话')
    expect(danger?.items).toEqual(
      expect.arrayContaining(['清理 Cookie', '清理本地存储', '清理缓存']),
    )
    expect(session?.items).not.toEqual(
      expect.arrayContaining(['清理 Cookie', '清理本地存储', '清理缓存']),
    )
  })

  it('localhost / 127.0.0.1 默认走 http（本地 dev server 才打得开）', async () => {
    const wrapper = await mountView()

    const open = async (text: string): Promise<string[]> => {
      invokeMock.mockClear()
      const input = wrapper.find('.address-input input')
      await input.setValue(text)
      await input.trigger('keydown', { key: 'Enter' })
      await flushPromises()
      const call = callsOf('browser_cmd')[0]
      return (call?.[1] as { args: string[] }).args
    }

    expect(await open('localhost:3000')).toEqual(['open', 'http://localhost:3000'])
    expect(await open('127.0.0.1:8080')).toEqual(['open', 'http://127.0.0.1:8080'])
    expect(await open('[::1]:8080')).toEqual(['open', 'http://[::1]:8080'])
    expect(await open('mybox.local')).toEqual(['open', 'http://mybox.local'])
    // 其余还是 https
    expect(await open('example.com')).toEqual(['open', 'https://example.com'])
  })

  it('daemon 里已经有页面时 → 挂载后把当前地址同步过来', async () => {
    invokeMock.mockImplementation((command: string, payload?: unknown) => {
      if (command === 'browser_status') {
        return Promise.resolve({ ...installedStatus, connected: true })
      }
      if (command === 'browser_cmd') {
        const args = (payload as { args: string[] } | undefined)?.args ?? []
        if (args[0] === 'get' && args[1] === 'url') {
          return Promise.resolve({
            ok: true,
            code: 0,
            stdout: 'https://example.com/page\n',
            stderr: '',
          })
        }
        return Promise.resolve({ ok: true, code: 0, stdout: '', stderr: '' })
      }
      if (command === 'browser_stream_connect') {
        return Promise.resolve({
          enabled: true,
          port: 9222,
          connected: true,
          screencasting: true,
          viewportWidth: 1280,
          viewportHeight: 720,
        })
      }
      return Promise.resolve(null)
    })

    const wrapper = await mountView()

    // 地址栏不是空的
    const addressInput = wrapper.find('.address-input input').element as HTMLInputElement
    expect(addressInput.value).toBe('https://example.com/page')
    // 标签标题也不再停在「起始页」
    expect(wrapper.find('.tab-title').text()).toBe('example.com')
  })

  it('browser:url 推来的地址 → 标签标题拿域名兜底', async () => {
    const wrapper = await mountView()

    expect(wrapper.find('.tab-title').text()).toBe('起始页')

    emitEvent('browser:url', { type: 'url', url: 'https://example.com/page', timestamp: 1 })
    await wrapper.vm.$nextTick()

    expect(wrapper.find('.tab-title').text()).toBe('example.com')
  })
})
