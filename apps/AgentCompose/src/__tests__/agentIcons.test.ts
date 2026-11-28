import { describe, expect, it } from 'vitest'
import agentBrowserIcon from '@/assets/agent-icons/agent-browser.svg'
import openaiIcon from '@/assets/agent-icons/openai.svg'
import { agentIconBgOf, agentIconOf } from '@/data/agentIcons'

/**
 * 工具箱里的图标。
 *
 * agent-browser 没有自己的品牌图标 —— 之前它落到了「未知命令」的兜底，
 * 显示成 OpenAI 的 logo，纯属误导。
 */
describe('agent 图标', () => {
  it('agent-browser 有自己的图标', () => {
    expect(agentIconOf('agent-browser')).toBe(agentBrowserIcon)
  })

  it('agent-browser 不是 OpenAI 的 logo', () => {
    // 兜底是 OpenAI —— 不能拿它当 agent-browser 的图标
    expect(agentIconOf('codex')).toBe(openaiIcon)
    expect(agentIconOf('agent-browser')).not.toBe(openaiIcon)
  })

  it('agent-browser 的图标底色是中性色', () => {
    // 中性底色 —— 跟「工具」这一类的调子一致，不带厂商色
    expect(agentIconBgOf('agent-browser')).toBe('#F0F1F3')
  })

  it('未知命令仍然落到兜底', () => {
    expect(agentIconOf('不存在的命令')).toBe(openaiIcon)
  })
})
