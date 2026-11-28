import { describe, expect, it } from 'vitest'
import { pages } from '@/data/help'

/**
 * 帮助中心的「界面说明」。
 *
 * 侧边栏上的每一页都要在这里有对应条目 —— 浏览器页是后来加的，
 * 之前漏了（帮助中心里搜不到浏览器）。
 */
describe('帮助中心的界面说明', () => {
  it('有一页讲浏览器', () => {
    const browser = pages.find((page) => page.title === '浏览器')
    expect(browser).toBeDefined()
  })

  it('浏览器页说清楚浏览器本体是什么', () => {
    const browser = pages.find((page) => page.title === '浏览器')
    expect(browser?.desc).toContain('agent-browser')
    // 说明白 AgentSpace 只做窗口和桥 —— 免得人以为浏览器是我们自己写的
    expect(browser?.desc).toContain('窗口')
  })

  it('浏览器页列出了能做的事', () => {
    const browser = pages.find((page) => page.title === '浏览器')
    const text = browser?.points.join('\n') ?? ''
    expect(text).toContain('snapshot')
    expect(text).toContain('console')
    expect(text).toContain('PDF')
    // 人能点网页、agent 也能通过 MCP 驱动同一个浏览器
    expect(text).toContain('MCP')
  })

  it('每一页都有说明与要点 —— 没有空壳条目', () => {
    for (const page of pages) {
      expect(page.desc.length, page.title).toBeGreaterThan(0)
      expect(page.points.length, page.title).toBeGreaterThan(0)
    }
  })
})
