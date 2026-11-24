import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { afterEach, describe, expect, it, vi } from 'vitest'
import SkillRepoModal from '../components/SkillRepoModal.vue'

/**
 * 「从仓库添加」弹窗。
 *
 * 列表上写的是**仓库里一共有多少个 skill** —— 点进去看到的也是这个数。
 * 已导入的数量另外标出来，不能拿它冒充总数。
 */

const listGitReposMock = vi.hoisted(() => vi.fn())
const discoverRepoSkillsMock = vi.hoisted(() => vi.fn())
const importRepoSkillsMock = vi.hoisted(() => vi.fn())

vi.mock('@/api/skills', () => ({
  listGitRepos: listGitReposMock,
  discoverRepoSkills: discoverRepoSkillsMock,
  importRepoSkills: importRepoSkillsMock,
}))

/** 一个仓库：总共 12 个，已导入 6 个 */
const repo = {
  sourceUrl: 'github.com/DietrichGebert/ponytail',
  sourceRef: 'v5.3.2',
  skills: [
    'ponytail',
    'ponytail-audit',
    'ponytail-debt',
    'ponytail-gain',
    'ponytail-help',
    'ponytail-review',
  ],
  total: 12,
}

const mountModal = async () => {
  const wrapper = mount({
    components: { NMessageProvider, SkillRepoModal },
    template: `
      <NMessageProvider>
        <SkillRepoModal :show="true" @close="onClose" />
      </NMessageProvider>
    `,
    methods: { onClose() {} },
  })
  await flushPromises()
  await wrapper.vm.$nextTick()
  return wrapper
}

afterEach(() => {
  listGitReposMock.mockReset()
  discoverRepoSkillsMock.mockReset()
  importRepoSkillsMock.mockReset()
  document.body.innerHTML = ''
})

describe('从仓库添加弹窗', () => {
  // NModal 是 teleport 到 body 的 —— 内容不在 wrapper 里
  const bodyText = (): string => document.body.textContent ?? ''

  it('列表上显示仓库的总数，不是已导入的数量', async () => {
    listGitReposMock.mockResolvedValue([repo])
    await mountModal()

    const text = bodyText()
    // 总数在前 —— 点进去看到的就是这个数
    expect(text).toContain('12 个 skill')
    // 已导入的数量另外标
    expect(text).toContain('已导入 6')
    // 不能拿已导入的数量冒充总数
    expect(text).not.toContain('已导入 12 个')
  })

  it('本地没拉过（拿不到总数）时拿已导入的数量兜底', async () => {
    listGitReposMock.mockResolvedValue([{ ...repo, total: 0 }])
    await mountModal()

    expect(bodyText()).toContain('6 个 skill')
  })

  it('点进仓库后，标题上的数量跟列表里的一致', async () => {
    listGitReposMock.mockResolvedValue([repo])
    discoverRepoSkillsMock.mockResolvedValue(
      Array.from({ length: 12 }, (_, index) => ({
        name: `skill-${index}`,
        description: 'x',
        path: `skills/skill-${index}/SKILL.md`,
      })),
    )
    await mountModal()

    // 点那个仓库
    const item = document.querySelector('.repo-item') as HTMLElement
    item.click()
    await flushPromises()
    await new Promise((resolve) => setTimeout(resolve, 0))

    expect(discoverRepoSkillsMock).toHaveBeenCalled()
    // 里面显示 12 个 —— 跟列表上的总数一样
    expect(document.querySelector('.list-title')?.textContent).toContain('12 个 skill')
  })
})
