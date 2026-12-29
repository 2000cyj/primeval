import { flushPromises, mount } from '@vue/test-utils'
import { NMessageProvider } from 'naive-ui'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import SoftwareDrawer from '../components/SoftwareDrawer.vue'
import {
  fetchInstallTasks,
  fetchSoftwareCatalog,
  onInstallFinished,
  openSoftwareInstallDir,
  startSoftwareInstall,
  startSoftwareInstallVersion,
  startSoftwareUninstall,
} from '@/api/software'
import { openExternal } from '@/api/extensions'

vi.mock('@/api/software', () => ({
  getSoftwareSettings: vi.fn(async () => ({
    mode: 'local',
    repo: null,
    path: 'software/software.json',
    branch: 'main',
    installDir: 'C:/tools',
  })),
  fetchSoftwareCatalog: vi.fn(async () => [
    {
      id: 'cursor',
      name: 'Cursor',
      version: '0.1.0',
      description: 'AI 编辑器',
      install: 'winget install --id Anysphere.Cursor',
      installType: 'winget',
      verify: 'verify/check.ps1',
      packageId: 'Anysphere.Cursor',
      npmPackage: null,
      versions: [],
      target: 'C:/tools',
      exe: 'cursor',
      source: 'https://cursor.com',
      installed: false,
      installedBy: 'none',
      uninstallKind: 'none',
      localVersion: null,
      versionStatus: 'none',
    },
    {
      id: 'vscode',
      name: 'VS Code',
      version: '1.90.0',
      description: '代码编辑器',
      install: 'winget install --id Microsoft.VisualStudioCode',
      installType: 'winget',
      verify: null,
      packageId: 'Microsoft.VisualStudioCode',
      npmPackage: null,
      versions: ['1.90.0', '1.89.0'],
      target: 'C:/tools',
      exe: 'code',
      source: null,
      installed: true,
      installedBy: 'manual',
      uninstallKind: 'registry',
      localVersion: '1.90.0',
      versionStatus: 'same',
    },
    {
      id: 'pnpm',
      name: 'pnpm',
      version: '2.0.0',
      description: '包管理器',
      install: 'npm install -g pnpm',
      installType: 'npm',
      verify: null,
      packageId: null,
      npmPackage: 'pnpm',
      versions: ['2.0.0', '1.0.0'],
      target: 'C:/tools',
      exe: 'pnpm',
      source: null,
      installed: true,
      installedBy: 'package',
      uninstallKind: 'npm',
      localVersion: '1.0.0',
      versionStatus: 'upgrade',
    },
  ]),
  fetchInstallTasks: vi.fn(async () => []),
  startSoftwareInstall: vi.fn(async () => {}),
  startSoftwareInstallVersion: vi.fn(async () => {}),
  startSoftwareUninstall: vi.fn(async () => {}),
  openSoftwareInstallDir: vi.fn(async () => {}),
  onInstallFinished: vi.fn(async () => () => {}),
}))

vi.mock('@/api/extensions', () => ({
  openExternal: vi.fn(async () => {}),
}))

const mountDrawer = (): void => {
  mount({
    components: { NMessageProvider, SoftwareDrawer },
    template: `
      <NMessageProvider>
        <SoftwareDrawer :show="true" @close="() => {}" />
      </NMessageProvider>
    `,
  })
}

const clickByText = (text: string): void => {
  const button = Array.from(document.querySelectorAll('button')).find(
    (item) => item.textContent?.trim() === text,
  )
  expect(button, `找不到按钮：${text}`).toBeTruthy()
  button?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
}

describe('软件源抽屉', () => {
  beforeEach(() => {
    vi.mocked(startSoftwareInstall).mockClear()
    vi.mocked(startSoftwareInstallVersion).mockClear()
    vi.mocked(startSoftwareUninstall).mockClear()
    vi.mocked(openExternal).mockClear()
    vi.mocked(openSoftwareInstallDir).mockClear()
    vi.mocked(fetchInstallTasks).mockClear()
    vi.mocked(fetchSoftwareCatalog).mockClear()
    document.body.innerHTML = ''
  })

  it('把清单里的软件列出来，并标出装没装', async () => {
    mountDrawer()
    await flushPromises()

    expect(document.body.textContent).toContain('Cursor')
    expect(document.body.textContent).toContain('winget install --id Anysphere.Cursor')
    expect(document.body.textContent).toContain('VS Code')
    expect(document.body.textContent).toContain('已安装')
    expect(document.body.textContent).toContain('未安装')
  })

  it('筛选框按名称过滤', async () => {
    mountDrawer()
    await flushPromises()

    const input = document.querySelector('.n-input__input')
    expect(input).toBeTruthy()
    input?.dispatchEvent(new Event('input', { bubbles: true }))
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
    setter?.call(input, 'cursor')
    input?.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    expect(document.body.textContent).toContain('Cursor')
    expect(document.body.textContent).not.toContain('VS Code')
  })

  it('有来源链接才显示「来源」按钮，点了用浏览器打开', async () => {
    mountDrawer()
    await flushPromises()

    const buttons = Array.from(document.querySelectorAll('button')).filter(
      (item) => item.textContent?.trim() === '来源',
    )
    expect(buttons.length).toBe(1)
    buttons[0]?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()

    expect(openExternal).toHaveBeenCalledWith('https://cursor.com')
  })

  it('点安装先要确认，确认后才真的开始装', async () => {
    mountDrawer()
    await flushPromises()

    clickByText('安装')
    await flushPromises()

    // 只点了「安装」→ 还没开始
    expect(startSoftwareInstall).not.toHaveBeenCalled()
    expect(document.body.textContent).toContain('要执行 winget 安装吗？')

    clickByText('执行')
    await flushPromises()

    expect(startSoftwareInstall).toHaveBeenCalledWith('cursor')
  })

  it('已安装的条目给「卸载」按钮，确认后才真的开始卸', async () => {
    mountDrawer()
    await flushPromises()

    clickByText('卸载')
    await flushPromises()

    expect(startSoftwareUninstall).not.toHaveBeenCalled()
    expect(document.body.textContent).toContain('要卸载吗？')

    clickByText('执行')
    await flushPromises()

    expect(startSoftwareUninstall).toHaveBeenCalledWith('vscode')
    expect(startSoftwareInstall).not.toHaveBeenCalled()
  })

  it('已装的软件点「安装」先问要不要覆盖本机那版，确认后才真的开始装', async () => {
    mountDrawer()
    await flushPromises()

    // 第 3 条是 pnpm（清单 2.0.0，本机 1.0.0）
    const installButtons = Array.from(document.querySelectorAll('button')).filter(
      (item) => item.textContent?.trim() === '安装',
    )
    expect(installButtons.length).toBe(3)
    installButtons[2]?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()

    expect(startSoftwareInstallVersion).not.toHaveBeenCalled()
    expect(document.body.textContent).toContain('本机已经装了 1.0.0，要装成 2.0.0 覆盖吗？')

    clickByText('执行')
    await flushPromises()

    expect(startSoftwareInstallVersion).toHaveBeenCalledWith('pnpm', '2.0.0')
  })

  it('每条都有「安装目录」按钮，点了打开安装目录', async () => {
    mountDrawer()
    await flushPromises()

    const buttons = Array.from(document.querySelectorAll('button')).filter(
      (item) => item.textContent?.trim() === '安装目录',
    )
    expect(buttons.length).toBe(3)
    buttons[0]?.dispatchEvent(new MouseEvent('click', { bubbles: true }))
    await flushPromises()

    expect(openSoftwareInstallDir).toHaveBeenCalledWith('cursor')
  })

  it('清单是空的时说清楚清单长什么样、该放哪', async () => {
    vi.mocked(fetchSoftwareCatalog).mockResolvedValueOnce([])
    mountDrawer()
    await flushPromises()

    expect(document.body.textContent).toContain('还没有软件清单')
    expect(document.body.textContent).toContain('一个 json 文件')
    expect(document.body.textContent).not.toContain('这个目录里还没有 json 清单')
  })

  it('筛选没命中时说「没有匹配的软件」', async () => {
    mountDrawer()
    await flushPromises()

    const input = document.querySelector('.n-input__input')
    expect(input).toBeTruthy()
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set
    setter?.call(input, '不存在的软件')
    input?.dispatchEvent(new Event('input', { bubbles: true }))
    await flushPromises()

    expect(document.body.textContent).toContain('没有匹配的软件')
  })

  it('后台装着的条目显示「安装中」', async () => {
    vi.mocked(fetchInstallTasks).mockResolvedValue([
      {
        id: 'cursor',
        command: 'winget install cursor',
        status: 'running',
        output: '',
        kind: 'install',
      },
    ])
    mountDrawer()
    await flushPromises()

    expect(document.body.textContent).toContain('安装中')
    // 装完的回调要提前挂上
    expect(onInstallFinished).toHaveBeenCalled()
  })
})
