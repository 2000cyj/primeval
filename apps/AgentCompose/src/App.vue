<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, defineAsyncComponent } from 'vue'
import {
  NConfigProvider,
  NGlobalStyle,
  NMessageProvider,
  NNotificationProvider,
  type GlobalThemeOverrides,
} from 'naive-ui'
import AppSidebar, { type ViewKey } from '@/components/AppSidebar.vue'
import AppTopbar from '@/components/AppTopbar.vue'
import UpdateNotifier from '@/components/UpdateNotifier.vue'
import SkillsView from '@/views/SkillsView.vue'
import SkillEditorView from '@/views/SkillEditorView.vue'
import McpView from '@/views/McpView.vue'
import AgentsView from '@/views/AgentsView.vue'
import ExtensionsView from '@/views/ExtensionsView.vue'
import AgentRunsView from '@/views/AgentRunsView.vue'
import AgentCreateWizard from '@/views/AgentCreateWizard.vue'
import AgentEditView from '@/views/AgentEditView.vue'
import SettingsView from '@/views/SettingsView.vue'
import WikiView from '@/views/WikiView.vue'
// 开发阶段的页面必须**异步引入** ——
//
// 这样它会被拆成单独的 chunk。发布构建里下面那个 `__DEV__ ? ... : null`
// 换成常量 false 后，整个分支连同 `import()` 一起被删，
// 打包器就不会把那个 chunk 列进依赖表。
//
// 直接 `import BrowserView from ...` 的话，3300 行代码和 CSS 会静态打进主包。
const LazyBrowserView = __DEV__
  ? defineAsyncComponent(() => import('@/views/BrowserView.vue'))
  : null
// 终端页同样是开发阶段的页面 —— 异步引入，发布构建里整个分支连同 chunk 一起被删。
const LazyTerminalView = __DEV__
  ? defineAsyncComponent(() => import('@/views/TerminalView.vue'))
  : null
import { useNotifications } from '@/composables/useNotifications'
import { isViewAvailable } from '@/data/devViews'
import { useCliOps } from '@/composables/useCliOps'
import { useExtensionOps } from '@/composables/useExtensionOps'
import { useCreatedAgents } from '@/data/createdAgents'
import { useWindowChrome } from '@/composables/useWindowChrome'
import { useSidebar } from '@/composables/useSidebar'
import { disableBrowserFeatures } from '@/composables/useBrowserFeatures'

const { init: initNotifications } = useNotifications()
const { bindRetryActions } = useCliOps()
const { bindRetryActions: bindExtensionRetry } = useExtensionOps()
const { load: loadAgents } = useCreatedAgents()
const { init: initWindowChrome } = useWindowChrome()
const { init: initSidebar } = useSidebar()
const { toggle: toggleSidebar } = useSidebar()

/** 新建智能体：向导已经落盘了，这里只负责跳到智能体页 */
const onAgentCreated = (): void => {
  resetWizard()
  navigate('agentRuns')
}

/**
 * 新建智能体向导的「重置代号」。
 *
 * 向导是**常驻挂载**的（切菜单再切回来，填了一半的东西不能丢），
 * 但**用完之后下次进来要干净** —— 完成或取消时 +1，强制重新挂载。
 */
const wizardKey = ref(0)

/** 向导用完了 —— 下次进来给个干净的。 */
const resetWizard = (): void => {
  wizardKey.value += 1
  wizardInProgress.value = false
}

/** 向导被取消 —— 同样清掉，下次进来是干净的。 */
const onWizardCancel = (): void => {
  resetWizard()
  navigateBack()
}

/** 正在编辑的智能体 id */
const editingAgentId = ref('')

/** 正在编辑的 skill 名 */
const editingSkillName = ref('')

/** 进 skill 编辑页（独立视图，不是弹窗） */
const onSkillEdit = (name: string): void => {
  editingSkillName.value = name
  navigate('skillEdit')
}

/** skill 保存好了 —— 回 Skills 列表 */
const onSkillSaved = (): void => {
  navigate('skills')
}

/** 点数据行 → 进编辑页 */
const onAgentEdit = (id: string): void => {
  editingAgentId.value = id
  navigate('agentEdit')
}

/**
 * 主题覆盖：无彩石墨 —— 主色就是黑，颜色只留给状态；
 * 小圆角、无阴影堆砌。与 style.css 的 CSS 变量保持同一套色值。
 */
const themeOverrides: GlobalThemeOverrides = {
  common: {
    primaryColor: '#2f2f2d',
    primaryColorHover: '#3a3a36',
    primaryColorPressed: '#232320',
    primaryColorSuppl: '#2f2f2d',
    successColor: '#2f7d5d',
    warningColor: '#a16207',
    errorColor: '#b42318',
    infoColor: '#5c5c58',
    borderRadius: '6px',
    borderRadiusSmall: '4px',
    fontSize: '13px',
    fontFamily:
      "Inter, system-ui, -apple-system, 'Segoe UI', 'PingFang SC', 'Hiragino Sans GB', 'Microsoft YaHei', sans-serif",
    textColorBase: '#1c1c1a',
    textColor1: '#1c1c1a',
    textColor2: '#5c5c58',
    textColor3: '#93938d',
    placeholderColor: '#93938d',
    bodyColor: '#ffffff',
    cardColor: '#ffffff',
    modalColor: '#ffffff',
    popoverColor: '#ffffff',
    tableHeaderColor: '#fbfbfa',
    borderColor: '#eaeae6',
    dividerColor: '#f0f0ee',
    hoverColor: '#f5f5f3',
    scrollbarColor: '#dcdcd6',
  },
  Button: {
    fontWeight: '500',
    borderRadiusMedium: '6px',
    borderRadiusSmall: '5px',
  },
  Input: {
    borderRadius: '6px',
    borderHover: '1px solid #dcdcd6',
    borderFocus: '1px solid #2f2f2d',
    boxShadowFocus: '0 0 0 2px rgba(47, 47, 45, 0.12)',
  },
  Switch: {
    railColorActive: '#2f2f2d',
    knobColorActive: '#ffffff',
  },
  Tag: {
    borderRadius: '4px',
  },
  Card: {
    borderRadius: '6px',
    paddingMedium: '16px',
  },
}

const views: ViewKey[] = [
  'skills',
  'mcp',
  'agents',
  'extensions',
  'agentRuns',
  'agentCreate',
  'agentEdit',
  'skillEdit',
  'wiki',
  'browser',
  'terminal',
  'settings',
]

const readHash = (): ViewKey => {
  const key = window.location.hash.replace('#', '') as ViewKey
  // 开发阶段的页面在发布版里不存在 —— 地址栏敲 `#browser` 也不能进去
  if (views.includes(key) && isViewAvailable(key)) return key
  return 'skills'
}

const activeView = ref<ViewKey>(readHash())

/**
 * 访问过的页面。
 *
 * 终端和浏览器是**常驻挂载**的（用 `v-show` 切显示，不卸载）——
 * 它们的会话不能因为切一下页面就没了。
 *
 * 但**不能一开始就挂载**：
 *
 * - 终端页挂载会起 `agentspace-terminald` 守护进程；
 * - 浏览器页挂载会连 agent-browser，把浏览器进程拉起来。
 *
 * 启动就跑这些太重 —— 所以**第一次访问才挂载**，之后一直留着。
 */
const visitedViews = ref<Set<ViewKey>>(new Set())

/** 记下这个页面访问过了（常驻挂载的那些要用）。 */
const markVisited = (key: ViewKey): void => {
  if (visitedViews.value.has(key)) return
  visitedViews.value = new Set([...visitedViews.value, key])
}

const navigate = (key: ViewKey) => {
  // 同一个门禁 —— 按钮、地址栏、代码里直接调都得走它
  if (!isViewAvailable(key)) return
  activeView.value = key
  markVisited(key)
  // 进向导 = 开始一次新建（切走菜单不算放弃）
  if (key === 'agentCreate') wizardInProgress.value = true
  window.location.hash = key
}

/**
 * 新建向导是不是还没走完。
 *
 * 向导是「智能体」页的**子视图** —— 侧边栏里没有它的入口。
 * 所以点回「智能体」走的是 `navigate('agentRuns')` → 回到列表，
 * 填了一半的表单就白填了。
 *
 * 切走菜单**不等于放弃** —— 记着这个标记，点「智能体」时回向导而不是回列表。
 * 真正走完（完成 / 取消）才清掉。
 */
const wizardInProgress = ref(false)

/**
 * 侧边栏点了某个菜单。
 *
 * 跟 `navigate` 不一样：向导没走完时，点「智能体」要**回到向导**，
 * 而不是回列表 —— 那是它的入口菜单。
 */
const onSidebarNavigate = (key: ViewKey): void => {
  if (key === 'agentRuns' && wizardInProgress.value) {
    navigate('agentCreate')
    return
  }
  navigate(key)
}

/** 返回上一级：回到进入前的页面；没有可返回的历史记录时用 fallback */
const navigateBack = (fallback: ViewKey = 'skills') => {
  if (window.history.length > 1) {
    window.history.back()
    return
  }

  navigate(fallback)
}

const onHashChange = () => {
  activeView.value = readHash()
  markVisited(activeView.value)
}

// 启动时那个页面也算访问过
markVisited(activeView.value)

/** Ctrl+B：收起 / 展开侧边栏 */
const onKeydown = (event: KeyboardEvent) => {
  if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== 'b') return
  // 输入框里打字时不抢快捷键
  const target = event.target as HTMLElement | null
  if (target && ['INPUT', 'TEXTAREA'].includes(target.tagName)) return
  event.preventDefault()
  toggleSidebar()
}

/** 浏览器特性拦截器的清理函数 —— 组件卸载时要卸。 */
let browserFeaturesCleanup: (() => void) | null = null

onMounted(async () => {
  window.addEventListener('hashchange', onHashChange)
  // 侧边栏收起状态从 localStorage 读回来
  initSidebar()
  // Ctrl+B：收起 / 展开侧边栏
  window.addEventListener('keydown', onKeydown)
  // 关掉 webview 的浏览器特性：右键菜单、Ctrl+P / Ctrl+F / F12 等快捷键。
  // 桌面端不该像个浏览器。
  //
  // **cleanup 要留着** —— 不留的话 App.vue 重新挂载时会多装一套监听器，
  // 而旧的那套还在跑（里面是旧代码），终端里的快捷键就又被打回了。
  browserFeaturesCleanup = disableBrowserFeatures()
  // Windows 上关掉系统标题栏，改用应用内标题栏 —— 先问后端要不要画窗口按钮
  void initWindowChrome()
  // 升级历史从磁盘读回来（重启后还在），再给失败的那些绑上「重试」。
  await initNotifications()
  bindRetryActions()
  bindExtensionRetry()
  // 已创建的智能体也从磁盘读回来（重启后还在）。
  try {
    await loadAgents()
  } catch (error) {
    // 读不到就当没有：不让一个坏 JSON 把整个应用卡在启动阶段。
    console.error('读取智能体列表失败', error)
  }
})

onBeforeUnmount(() => {
  window.removeEventListener('hashchange', onHashChange)
  window.removeEventListener('keydown', onKeydown)
  browserFeaturesCleanup?.()
  browserFeaturesCleanup = null
})
</script>

<template>
  <NConfigProvider :theme-overrides="themeOverrides">
    <NGlobalStyle />
    <NMessageProvider>
      <!--
        通知容器 —— 右下角的弹窗（更新提醒那些）。
        必须在 UpdateNotifier 外面：它靠 inject 拿弹窗 API。

        placement 显式写成 bottom-right —— naive-ui 默认是 top-right。
      -->
      <NNotificationProvider placement="bottom-right" :max="3">
        <div class="shell">
          <!-- 编辑 skill 时侧边栏仍高亮 Skills —— 它是 Skills 页的一部分 -->
          <AppSidebar
            :active="
              activeView === 'skillEdit'
                ? 'skills'
                : activeView === 'agentCreate'
                  ? 'agentRuns'
                  : activeView
            "
            @navigate="onSidebarNavigate"
          />

          <main class="main">
            <AppTopbar />
            <!--
            页面内容自己滚，不滚整个窗口。
            整页滚的话滚动条会贯穿整个窗口高度 —— 顶栏那 48px 里也有一条，
            看着像「滑轮顶到头部」。把滚动容器放到顶栏下面就没这问题。
          -->
            <div class="content">
              <!--
              页面：缓存住 —— 切走再切回来，滚动位置、筛选条件、展开的行都还在，
              也不会重新加载一遍。

              数据变了要重新加载的话，靠 `dataRevision` 的信号（见 `@/data/dataRevision`）：
              别的页面改了数据会 +1，这里激活时比对到变了才重载。
            -->
              <KeepAlive>
                <SkillsView v-if="activeView === 'skills'" @edit="onSkillEdit" />
                <McpView v-else-if="activeView === 'mcp'" />
                <AgentsView v-else-if="activeView === 'agents'" />
                <ExtensionsView v-else-if="activeView === 'extensions'" />
                <AgentRunsView
                  v-else-if="activeView === 'agentRuns'"
                  @create="navigate('agentCreate')"
                  @edit="onAgentEdit"
                />
                <WikiView v-else-if="activeView === 'wiki'" />
                <SettingsView v-else-if="activeView === 'settings'" />
              </KeepAlive>

              <!--
              浏览器：**开发阶段才有**（见 `@/data/devViews`）。

              **常驻挂载** —— 用 `v-show` 切显示，不卸载。
              它连着 agent-browser 的实时流；卸载的话每次切回来都要重连，
              画面会白一下。

              第一次访问才挂载（`visitedViews`）——
              浏览器进程不轻，启动就跑太浪费。
            -->
              <component
                :is="LazyBrowserView"
                v-if="LazyBrowserView && visitedViews.has('browser')"
                v-show="activeView === 'browser'"
              />

              <!--
              终端：**常驻挂载** —— 这是必须的。

              终端跑在独立的守护进程里，界面只是它的窗口。
              切到别的页面再切回来，终端里的东西（跑着的命令、scrollback、
              标签页）都得还在 —— 不然「终端要活得比界面长」就白说了。

              第一次访问才挂载 —— 不然启动就起守护进程了。
            -->
              <component
                :is="LazyTerminalView"
                v-if="LazyTerminalView && visitedViews.has('terminal')"
                v-show="activeView === 'terminal'"
                :visible="activeView === 'terminal'"
              />

              <!--
              新建智能体向导：**常驻挂载**（用 `v-show` 切显示）。

              切到别的菜单再切回来，填了一半的东西不能丢 ——
              向导有四步表单，重新填一遍很烦。

              第一次访问才挂载（`visitedViews`），不拖慢启动。

              但**用完之后下次进来要干净** —— 完成或取消时 `wizardKey` +1，
              强制重新挂载（见 `resetWizard`）。

              编辑器（AgentEditView / SkillEditorView）**不缓存**：
              它们是「改完就走」的临时表单，而且 skill 编辑器有
              「未保存提醒」，缓存的实例带着上一轮没保存的草稿回来会让人迷糊。
            -->
              <AgentCreateWizard
                v-if="visitedViews.has('agentCreate')"
                v-show="activeView === 'agentCreate'"
                :key="wizardKey"
                :visible="activeView === 'agentCreate'"
                @cancel="onWizardCancel"
                @done="onAgentCreated"
              />
              <AgentEditView
                v-if="activeView === 'agentEdit'"
                :agent-id="editingAgentId"
                @cancel="navigateBack('agentRuns')"
                @saved="navigate('agentRuns')"
              />
              <SkillEditorView
                v-if="activeView === 'skillEdit'"
                :skill-name="editingSkillName"
                @cancel="navigateBack('skills')"
                @saved="onSkillSaved"
              />
            </div>
          </main>
        </div>

        <!-- 更新提醒：启动时后台查一次，有新版本就弹一下 -->
        <UpdateNotifier />
      </NNotificationProvider>
    </NMessageProvider>
  </NConfigProvider>
</template>

<style scoped>
/*
 * 窗口高度固定，内容区自己滚。
 *
 * 整页滚（body 滚动）的话，滚动条贯穿整个窗口 —— 顶栏那 48px 里也有一条，
 * 看着像滑轮顶到了头部。所以这里把滚动交给 .content，窗口本身不动。
 */
.shell {
  display: flex;
  height: 100vh;
  overflow: hidden;
  /* 侧边栏那个折叠圆钮靠它当包含块（按钮骑在侧栏右缝上，
     不能再挂在 .rail 上 —— .rail 是滚动容器，会把它裁掉） */
  position: relative;
}

.main {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  height: 100vh;
  overflow: hidden;
  background: var(--c-bg);
}

/* 页面内容的滚动容器 */
.content {
  flex: 1;
  /* flex 子项默认 min-height: auto —— 不置 0 的话内容会把容器撑高，
     容器自己就不滚了 */
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  /* 滚动条留固定位置：出现/消失时内容宽度不跳 */
  scrollbar-gutter: stable vertical;
}
</style>
