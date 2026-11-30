import { mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import {
  defineComponent,
  defineAsyncComponent,
  h,
  nextTick,
  onActivated,
  onUnmounted,
  ref,
} from 'vue'
import { KeepAlive } from 'vue'

/**
 * 页面缓存。
 *
 * 页面被 `<KeepAlive>` 缓存着 —— 切走再切回来不会重新挂载，
 * 滚动位置、筛选条件都还在，也不会重新加载一遍数据。
 *
 * 数据变了要重载的话，靠 `dataRevision` 的信号（见 `@/data/dataRevision`）。
 */

describe('页面缓存', () => {
  it('切走再切回来，组件不会重新挂载', async () => {
    let mounted = 0
    let activated = 0
    const CachePage = defineComponent({
      name: 'CachePage',
      setup() {
        mounted += 1
        // KeepAlive 激活缓存实例时会调这个钩子
        onActivated(() => {
          activated += 1
        })
        return () => h('div', '页面内容')
      },
    })

    const which = ref('a')
    const Other = defineComponent({ name: 'OtherPage', setup: () => () => h('div', '别的页面') })
    const Shell = defineComponent({
      name: 'TestShell',
      setup() {
        return () =>
          h(KeepAlive, null, {
            default: () => (which.value === 'a' ? h(CachePage) : h(Other)),
          })
      },
    })

    const wrapper = mount(Shell, { attachTo: document.body })
    await nextTick()
    expect(mounted).toBe(1)

    // 切走
    which.value = 'b'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(wrapper.text()).toContain('别的页面')

    // 切回来 —— 实例复用，不会重新挂载
    which.value = 'a'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()

    expect(wrapper.text()).toContain('页面内容')
    expect(mounted).toBe(1) // 只挂载过一次 —— 缓存生效了
    expect(activated).toBe(2) // 首次 + 切回来
  })

  it('异步组件也能缓存 —— 终端和浏览器靠这个', async () => {
    // KeepAlive 缓存动态组件时，key 取的是**解析后的真实组件名**。
    // 之前终端和浏览器没进 KeepAlive，切一下就没了。
    let mounted = 0
    let unmounted = 0
    const AsyncPage = defineAsyncComponent({
      loader: async () => {
        await new Promise((resolve) => setTimeout(resolve, 0))
        // eslint-disable-next-line vue/one-component-per-file
        return defineComponent({
          name: 'TerminalView',
          setup() {
            mounted += 1
            onUnmounted(() => {
              unmounted += 1
            })
            return () => h('div', '终端内容')
          },
        })
      },
    })

    const which = ref<'terminal' | 'other'>('terminal')
    const wrapper = mount({
      components: { AsyncPage },
      setup() {
        return () =>
          h(KeepAlive, null, {
            default: () => [
              which.value === 'terminal' ? h(AsyncPage, { key: 'async' }) : h('div', '别的页面'),
            ],
          })
      },
    })
    await new Promise((resolve) => setTimeout(resolve, 10))
    await nextTick()

    expect(wrapper.text()).toContain('终端内容')
    expect(mounted).toBe(1)

    // 切走 —— **不能销毁**
    which.value = 'other'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(unmounted).toBe(0)

    // 切回来 —— 还是同一个实例
    which.value = 'terminal'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(wrapper.text()).toContain('终端内容')
    expect(mounted).toBe(1) // 没重新挂载
    expect(unmounted).toBe(0) // 也没销毁
  })

  it('模板里写的 v-if 链 + 异步组件 —— 也要缓存得住', async () => {
    // 上一条用手写的 render function —— **和模板编译出来的不一样**。
    // 模板里的 v-if/v-else-if 链会被编译成块，KeepAlive 拿到的 vnode
    // 结构不一样 —— 之前终端页就是这么丢的。
    let mounted = 0
    let unmounted = 0
    const AsyncPage = defineAsyncComponent({
      loader: async () => {
        await new Promise((resolve) => setTimeout(resolve, 0))
        // eslint-disable-next-line vue/one-component-per-file
        return defineComponent({
          name: 'TemplateTerminalView',
          setup() {
            mounted += 1
            onUnmounted(() => {
              unmounted += 1
            })
            return () => h('div', '模板终端')
          },
        })
      },
    })

    const wrapper = mount({
      components: { AsyncPage },
      data: () => ({ which: 'terminal' as 'terminal' | 'other' }),
      template: `
        <KeepAlive>
          <AsyncPage v-if="which === 'terminal'" key="terminal" />
          <div v-else>别的页面</div>
        </KeepAlive>
      `,
    })
    await new Promise((resolve) => setTimeout(resolve, 20))
    await nextTick()
    expect(wrapper.text()).toContain('模板终端')
    expect(mounted).toBe(1)

    // 切走
    ;(wrapper.vm as unknown as { which: string }).which = 'other'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(unmounted).toBe(0)

    // 切回来 —— 还是同一个实例
    ;(wrapper.vm as unknown as { which: string }).which = 'terminal'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(wrapper.text()).toContain('模板终端')
    expect(mounted).toBe(1)
    expect(unmounted).toBe(0)
  })

  it('常驻挂载（v-show）—— 终端和浏览器靠这个保住状态', async () => {
    // KeepAlive 对**异步组件**有坑：第一次挂载时组件还没解析完，
    // 缓存进去的是个占位注释，下次命中缓存就渲染出一个空壳。
    //
    // 所以终端和浏览器不用 KeepAlive —— **常驻挂载**（v-show 切显示）。
    // 组件从头到尾不卸载，状态天然保持。
    let mounted = 0
    let unmounted = 0
    // eslint-disable-next-line vue/one-component-per-file
    const Terminal = defineComponent({
      name: 'TerminalStub',
      setup() {
        mounted += 1
        onUnmounted(() => {
          unmounted += 1
        })
        return () => h('div', '终端内容')
      },
    })

    const wrapper = mount({
      components: { Terminal },
      data: () => ({ which: 'terminal' as 'terminal' | 'other' }),
      template: `
        <div>
          <Terminal v-if="visited" v-show="which === 'terminal'" />
          <div v-if="which === 'other'">别的页面</div>
        </div>
      `,
      computed: {
        visited: () => true,
      },
    })
    await nextTick()
    expect(wrapper.text()).toContain('终端内容')
    expect(mounted).toBe(1)

    // 切走 —— **只是隐藏，不卸载**
    ;(wrapper.vm as unknown as { which: string }).which = 'other'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(unmounted).toBe(0)

    // 切回来 —— 还是同一个实例，状态还在
    ;(wrapper.vm as unknown as { which: string }).which = 'terminal'
    await nextTick()
    await new Promise((resolve) => setTimeout(resolve, 0))
    await nextTick()
    expect(wrapper.text()).toContain('终端内容')
    expect(mounted).toBe(1)
    expect(unmounted).toBe(0)
  })
})

describe('数据版本信号', () => {
  beforeEach(() => {
    vi.resetModules()
  })

  afterEach(() => {
    vi.resetModules()
  })

  it('改了数据就 +1，没改就不动', async () => {
    const { bumpSkills, skillsRevision } = await import('@/data/dataRevision')
    const before = skillsRevision.value
    expect(skillsRevision.value).toBe(before)
    bumpSkills()
    expect(skillsRevision.value).toBe(before + 1)
  })

  it('各类数据各管各的版本号', async () => {
    const { bumpSkills, skillsRevision, mcpRevision, wikiRevision } =
      await import('@/data/dataRevision')
    const before = {
      skills: skillsRevision.value,
      mcp: mcpRevision.value,
      wiki: wikiRevision.value,
    }

    bumpSkills()
    expect(skillsRevision.value).toBe(before.skills + 1)
    expect(mcpRevision.value).toBe(before.mcp)
    expect(wikiRevision.value).toBe(before.wiki)
  })
})
