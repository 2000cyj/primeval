import { afterEach, describe, expect, it, vi } from 'vitest'
import { disableBrowserFeatures, isBrowserShortcut } from '@/composables/useBrowserFeatures'

/**
 * 浏览器特性拦截。
 *
 * 桌面端不该像个浏览器 —— 右键菜单、Ctrl+P / Ctrl+F / F12 这些都得拦掉。
 */

/** 造一个键盘事件。 */
const keyEvent = (
  key: string,
  modifiers: Partial<Pick<KeyboardEvent, 'ctrlKey' | 'altKey' | 'shiftKey' | 'metaKey'>> = {},
): KeyboardEvent =>
  ({
    key,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    metaKey: false,
    ...modifiers,
  }) as KeyboardEvent

describe('浏览器快捷键识别', () => {
  it('拦打印 / 查找 / 保存 / 刷新', () => {
    expect(isBrowserShortcut(keyEvent('p', { ctrlKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('f', { ctrlKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('s', { ctrlKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('r', { ctrlKey: true }))).toBe(true)
  })

  it('拦开发者工具（F12 / Ctrl+Shift+I）—— 发布版', () => {
    expect(isBrowserShortcut(keyEvent('F12'), false)).toBe(true)
    expect(isBrowserShortcut(keyEvent('i', { ctrlKey: true, shiftKey: true }), false)).toBe(true)
  })

  it('开发者工具在开发版保留 —— 调试要看', () => {
    expect(isBrowserShortcut(keyEvent('F12'), true)).toBe(false)
    expect(isBrowserShortcut(keyEvent('i', { ctrlKey: true, shiftKey: true }), true)).toBe(false)
    expect(isBrowserShortcut(keyEvent('i', { ctrlKey: true }), true)).toBe(false)
  })

  it('拦新标签页 / 新窗口 / 关闭窗口', () => {
    expect(isBrowserShortcut(keyEvent('t', { ctrlKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('n', { ctrlKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('w', { ctrlKey: true }))).toBe(true)
  })

  it('拦后退 / 前进（Alt+左右）', () => {
    expect(isBrowserShortcut(keyEvent('ArrowLeft', { altKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('ArrowRight', { altKey: true }))).toBe(true)
  })

  it('不拦复制粘贴 —— 应用里要用', () => {
    expect(isBrowserShortcut(keyEvent('c', { ctrlKey: true }))).toBe(false)
    expect(isBrowserShortcut(keyEvent('v', { ctrlKey: true }))).toBe(false)
    expect(isBrowserShortcut(keyEvent('a', { ctrlKey: true }))).toBe(false)
  })

  it('不拦 Ctrl+B —— 应用自己的快捷键（收起侧边栏）', () => {
    expect(isBrowserShortcut(keyEvent('b', { ctrlKey: true }))).toBe(false)
  })

  it('不拦普通按键', () => {
    expect(isBrowserShortcut(keyEvent('a'))).toBe(false)
    expect(isBrowserShortcut(keyEvent('Enter'))).toBe(false)
    expect(isBrowserShortcut(keyEvent('Escape'))).toBe(false)
  })

  it('修饰键要对得上 —— Ctrl+Shift+R 拦，单独 R 不拦', () => {
    expect(isBrowserShortcut(keyEvent('r', { ctrlKey: true, shiftKey: true }))).toBe(true)
    expect(isBrowserShortcut(keyEvent('r'))).toBe(false)
  })
})

describe('拦截器', () => {
  it('右键菜单被取消', () => {
    const cleanup = disableBrowserFeatures()
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    document.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(true)
    cleanup()
  })

  it('浏览器快捷键被取消', () => {
    const cleanup = disableBrowserFeatures()
    const event = new KeyboardEvent('keydown', {
      key: 'p',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    document.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(true)
    cleanup()
  })

  it('清理之后不再拦截', () => {
    const cleanup = disableBrowserFeatures()
    cleanup()
    const event = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
    document.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(false)
  })

  it('重复调用不会装两套 —— 后一次顶掉前一次', () => {
    // App.vue 重新挂载时会再调一次。
    // 不顶掉的话 document 上就挂着两套，而**旧的那套还在跑** ——
    // 它闭包里的 isBrowserShortcut 是旧代码，终端里的快捷键就又被打回了。
    //
    // 怎么证明「只有一套」？数监听器：**装了的减掉卸掉的 == 1**。
    const addSpy = vi.spyOn(document, 'addEventListener')
    const removeSpy = vi.spyOn(document, 'removeEventListener')
    try {
      disableBrowserFeatures()
      disableBrowserFeatures()

      const count = (spy: typeof addSpy): number =>
        spy.mock.calls.filter((call) => call[0] === 'keydown').length
      expect(count(addSpy) - count(removeSpy)).toBe(1)
    } finally {
      addSpy.mockRestore()
      removeSpy.mockRestore()
    }
  })

  it('重复调用后，终端里的快捷键还是放行', () => {
    disableBrowserFeatures()
    const cleanup = disableBrowserFeatures()

    const host = document.createElement('div')
    host.className = 'xterm'
    const textarea = document.createElement('textarea')
    textarea.className = 'xterm-helper-textarea'
    host.appendChild(textarea)
    document.body.appendChild(host)

    const event = new KeyboardEvent('keydown', {
      key: 'e',
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    })
    textarea.dispatchEvent(event)
    expect(event.defaultPrevented).toBe(false)

    host.remove()
    cleanup()
  })

  // ── 终端里要放行 ──────────────────────────────────────────────
  //
  // 浏览器快捷键在终端里另有用途：Ctrl+E 移到行尾、Ctrl+U 清行、
  // Ctrl+K 删到行尾、Ctrl+L 清屏、Ctrl+W 删词、Alt+左右按词移动……
  // 拦了终端基本没法用。

  describe('终端里', () => {
    /** 造一个终端里的按键事件 */
    const keyInTerminal = (init: KeyboardEventInit): KeyboardEvent => {
      const host = document.createElement('div')
      host.className = 'xterm'
      const textarea = document.createElement('textarea')
      textarea.className = 'xterm-helper-textarea'
      host.appendChild(textarea)
      document.body.appendChild(host)
      const event = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })
      textarea.dispatchEvent(event)
      return event
    }

    afterEach(() => {
      document.querySelectorAll('.xterm').forEach((node) => node.remove())
    })

    it('终端里的 Ctrl+E 不拦（那是「移到行尾」）', () => {
      const cleanup = disableBrowserFeatures()
      const event = keyInTerminal({ key: 'e', ctrlKey: true })
      expect(event.defaultPrevented).toBe(false)
      cleanup()
    })

    it('终端里的 Ctrl+U / Ctrl+K / Ctrl+L 不拦', () => {
      const cleanup = disableBrowserFeatures()
      for (const key of ['u', 'k', 'l', 'w', 'p', 'r']) {
        const event = keyInTerminal({ key, ctrlKey: true })
        expect(event.defaultPrevented).toBe(false)
      }
      cleanup()
    })

    it('终端里的 Alt+左右不拦（按词移动）', () => {
      const cleanup = disableBrowserFeatures()
      const event = keyInTerminal({ key: 'ArrowLeft', altKey: true })
      expect(event.defaultPrevented).toBe(false)
      cleanup()
    })

    it('终端里的 F11 还是拦（应用级全屏）', () => {
      const cleanup = disableBrowserFeatures()
      const event = keyInTerminal({ key: 'F11' })
      expect(event.defaultPrevented).toBe(true)
      cleanup()
    })

    it('终端里的 F12：开发版保留，发布版拦', () => {
      const cleanup = disableBrowserFeatures()
      // 开发版（测试环境就是开发版）—— F12 保留，调试要看
      const inDev = keyInTerminal({ key: 'F12' })
      expect(inDev.defaultPrevented).toBe(false)
      cleanup()

      // 发布版 —— 拦
      const event = new KeyboardEvent('keydown', { key: 'F12', bubbles: true, cancelable: true })
      const target = document.createElement('div')
      target.className = 'xterm'
      document.body.appendChild(target)
      const inRelease = isBrowserShortcut(event, false, true)
      expect(inRelease).toBe(true)
      target.remove()
    })

    it('终端外还是照拦', () => {
      const cleanup = disableBrowserFeatures()
      const event = new KeyboardEvent('keydown', {
        key: 'e',
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      })
      document.dispatchEvent(event)
      expect(event.defaultPrevented).toBe(true)
      cleanup()
    })

    it('终端里的中键不拦（中键粘贴是终端的常用操作）', () => {
      const cleanup = disableBrowserFeatures()
      const host = document.createElement('div')
      host.className = 'xterm'
      document.body.appendChild(host)
      const event = new MouseEvent('auxclick', { button: 1, bubbles: true, cancelable: true })
      host.dispatchEvent(event)
      expect(event.defaultPrevented).toBe(false)
      cleanup()
    })
  })
})
