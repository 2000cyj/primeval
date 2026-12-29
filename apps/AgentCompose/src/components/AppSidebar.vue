<script setup lang="ts">
import { computed, type Component } from 'vue'
import { NTooltip } from 'naive-ui'
import {
  Blocks,
  BookOpen,
  ChevronLeft,
  ChevronRight,
  Cpu,
  Globe,
  Network,
  Server,
  Settings,
  Terminal,
} from 'lucide-vue-next'
import { agentScan } from '@/api/agents'
import { useSidebar } from '@/composables/useSidebar'
import AppUpdate from '@/components/AppUpdate.vue'
import PiGlyph from '@/components/PiGlyph.vue'
import agentspaceLogo from '@/assets/agentspace-logo.png'

export type ViewKey =
  | 'skills'
  | 'mcp'
  | 'agents'
  | 'extensions'
  | 'agentRuns'
  | 'agentCreate'
  | 'agentEdit'
  | 'skillEdit'
  | 'wiki'
  | 'browser'
  | 'terminal'
  | 'settings'

defineProps<{ active: ViewKey }>()
const emit = defineEmits<{ navigate: [key: ViewKey] }>()

/** 侧边栏收起 / 展开 */
const { collapsed, toggle } = useSidebar()

/** 折叠按钮的左边距 —— 跟侧栏宽度对齐（展开 208 / 收起 56）。 */
const toggleStyle = computed(() => ({
  '--toggle-left': `${collapsed.value ? 56 : 208}px`,
}))

/** 导航项 */
type NavItem = { key: ViewKey; label: string; icon: Component }

/** 常驻的导航项 */
const baseNavItems: NavItem[] = [
  { key: 'skills', label: 'Skills', icon: Blocks },
  { key: 'mcp', label: 'MCP', icon: Server },
  { key: 'wiki', label: 'Wiki', icon: BookOpen },
  { key: 'agents', label: 'Agents', icon: Network },
  { key: 'extensions', label: 'Pi 扩展', icon: PiGlyph },
  { key: 'agentRuns', label: '智能体', icon: Cpu },
]

/** 导航列表 */
const navItems: NavItem[] = __DEV__
  ? // 开发阶段：把只在开发时出现的页面接在后面（见 `@/data/devViews`）
    //
    // 写成三元式而不是 `.filter()` —— 发布构建里 `__DEV__` 是字面量 false，
    // 打包器会把整个分支（连同那个数组字面量）一起删掉；
    // `.filter()` 的写法实测没被消掉，发布包里还留着这个菜单项。
    [
      ...baseNavItems,
      { key: 'browser', label: '浏览器', icon: Globe },
      { key: 'terminal', label: '终端', icon: Terminal },
    ]
  : baseNavItems

/**
 * Agents 的计数：本机真实装好的 CLI **运行时**数量（探测结果在模块级共享）。
 *
 * 只数运行时 —— 工具（比如 agent-browser）不是智能体运行时，
 * 混进来这个徽标就不代表「能跑智能体的 CLI 有几个」了。
 */
const detectedCount = computed(
  () => agentScan.value.filter((agent) => agent.installed && agent.kind !== 'tool').length,
)
</script>

<template>
  <aside class="rail" :class="{ collapsed }">
    <!--
      品牌行同时是窗口标题栏的一部分（Windows 上没有系统标题栏）：
      高度跟右侧顶栏一致，分隔线连成一条，拖这里可以拖动窗口。
    -->
    <div class="brand" data-tauri-drag-region="deep">
      <span class="brand-mark" aria-hidden="true">
        <img class="brand-logo" :src="agentspaceLogo" width="28" height="28" alt="" />
      </span>
      <span v-if="!collapsed" class="brand-name">AgentSpace</span>
    </div>

    <nav class="nav" aria-label="主导航">
      <NTooltip
        v-for="item in navItems"
        :key="item.key"
        trigger="hover"
        placement="right"
        :disabled="!collapsed"
      >
        <template #trigger>
          <button
            type="button"
            class="nav-item"
            :class="{ active: active === item.key }"
            :aria-current="active === item.key ? 'page' : undefined"
            @click="emit('navigate', item.key)"
          >
            <component :is="item.icon" :size="15" aria-hidden="true" />
            <span v-if="!collapsed" class="nav-label">{{ item.label }}</span>
            <span
              v-if="!collapsed && item.key === 'agents' && detectedCount"
              class="nav-count tnum"
            >
              {{ detectedCount }}
            </span>
          </button>
        </template>
        {{ item.label }}
      </NTooltip>
    </nav>

    <!--
      版本提示：左下角一行 —— 有新版本时变成「发现新版本」+ 新版本号，
      并弹窗问要不要更新（见 `AppUpdate`）。
      放在横线**上面** —— 横线是「系统设置」那一段的开始，版本提示不算设置。
    -->
    <div class="rail-update">
      <AppUpdate />
    </div>

    <div class="rail-foot">
      <NTooltip trigger="hover" placement="right" :disabled="!collapsed">
        <template #trigger>
          <button
            type="button"
            class="nav-item"
            :class="{ active: active === 'settings' }"
            :aria-current="active === 'settings' ? 'page' : undefined"
            @click="emit('navigate', 'settings')"
          >
            <Settings :size="15" aria-hidden="true" />
            <span v-if="!collapsed" class="nav-label">系统设置</span>
          </button>
        </template>
        系统设置
      </NTooltip>
    </div>
  </aside>

  <!--
    收起 / 展开：圆形按钮，骑在侧边栏右边缝的中间（一半在侧栏内、一半在主区）。
    放在品牌行里会被 logo 挤到边上，放在中间更好按。

    放在 .rail **外面**：.rail 是滚动容器（overflow: auto），
    而 overflow 会裁剪溢出的内容 —— 按钮骑在缝上（right: -11px），
    放在里面会被切掉一半。

    定位靠 .shell（position: relative），左边距用 --toggle-left ——
    值跟侧栏宽度一致（展开 208 / 收起 56）。
  -->
  <NTooltip trigger="hover" placement="right" :disabled="!collapsed">
    <template #trigger>
      <button
        type="button"
        class="rail-toggle"
        :style="toggleStyle"
        :aria-label="collapsed ? '展开侧边栏' : '收起侧边栏'"
        :aria-expanded="!collapsed"
        @click="toggle"
      >
        <ChevronRight v-if="collapsed" :size="13" />
        <ChevronLeft v-else :size="13" />
      </button>
    </template>
    {{ collapsed ? '展开侧边栏' : '收起侧边栏' }}
  </NTooltip>
</template>

<style scoped>
.rail {
  /* relative 不是为了定位自身，而是给里面的「收起/展开」圆钮当包含块 ——
     那个按钮是 position: absolute + right: -11px（骑在侧栏右缝上）。
     没有 positioned 祖先的话，包含块会退到视口，按钮直接飞到窗口最右边。 */
  position: relative;
  display: flex;
  flex-direction: column;
  flex: none;
  width: 208px;
  height: 100vh;
  /* 窗口不再整体滚了 —— 侧边栏自己滚，
     不然项目一多就会被 .shell 的 overflow: hidden 裁掉。
     overflow-x 必须显式写 hidden：规范里 overflow-y: auto 会把
     overflow-x: visible 变成 auto，横向溢出会多出一条横滑轮。 */
  overflow-y: auto;
  overflow-x: hidden;
  /* 只给垂直轴留位置：写 stable 的话水平方向也空出 8px，
     看着就是一条多余的横滑轮 */
  scrollbar-gutter: stable vertical;
  padding: 0 8px 12px;
  background: var(--c-rail);
}

/*
 * 品牌行 = 窗口标题栏的左半边。
 * 高度、上下分隔线跟右侧顶栏（--h-header）对齐，
 * 这样窗口顶部是一条完整的横线，而不是两截。
 */
.brand {
  display: flex;
  align-items: center;
  gap: 8px;
  height: var(--h-header);
  margin: 0 -8px;
  padding: 0 16px;
  border-bottom: 1px solid var(--c-border);
}

.brand-mark {
  display: grid;
  place-items: center;
  flex: none;
  width: 28px;
  height: 28px;
  overflow: hidden;
  border-radius: 6px;
}

/* 应用图标：跟 exe 图标同一张，铺满 */
.brand-logo {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.brand-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--c-rail-text-active);
}

.nav {
  display: flex;
  flex-direction: column;
  gap: 1px;
  margin-top: 12px;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  height: 30px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-rail-text);
  font-size: 13px;
  text-align: left;
}

.nav-item:hover {
  background: var(--c-rail-hover);
  color: var(--c-rail-text-active);
}

.nav-item.active {
  background: var(--c-rail-active);
  color: var(--c-rail-text-active);
  font-weight: 500;
}

.nav-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.nav-count {
  font-size: 11px;
  color: #93938d;
}

.nav-item.active .nav-count {
  color: #5c5c58;
}

.rail-foot {
  margin-top: 0;
  padding-top: 8px;
  border-top: 1px solid rgba(28, 28, 26, 0.1);
}

/*
 * 版本提示那行 —— 贴着横线（也就是横线的上面）。
 *
 * `margin-top: auto` 把整块推到下面；横线自己不再往上撑空，
 * 否则空隙会跑到版本提示和横线中间去。
 */
.rail-update {
  margin-top: auto;
  padding-top: 8px;
}

/*
 * 收起 / 展开按钮：圆形，骑在侧边栏右边缝的中间。
 * 一半在侧栏内、一半在主区（在主区那半是悬在内容上方的，所以要 z-index）。
 *
 * 包含块是 .shell（position: relative）—— 不能挂在 .rail 上：
 * .rail 是滚动容器，overflow 会把骑在缝上的这半圆裁掉。
 */
.rail-toggle {
  position: absolute;
  left: calc(var(--toggle-left) - 11px);
  top: 50%;
  transform: translateY(-50%);
  z-index: 6;
  display: grid;
  place-items: center;
  width: 22px;
  height: 22px;
  padding: 0;
  color: var(--c-rail-text);
  background: var(--c-surface);
  border: 1px solid var(--c-border);
  border-radius: 50%;
  box-shadow: 0 1px 2px rgba(28, 28, 26, 0.1);
}

.rail-toggle:hover {
  color: var(--c-text-strong);
  border-color: var(--c-border-strong);
  box-shadow: 0 1px 4px rgba(28, 28, 26, 0.16);
}

/* 收起：只剩图标列 */
.rail.collapsed {
  width: 56px;
}

.rail.collapsed .brand {
  justify-content: center;
  padding: 0;
}

.rail.collapsed .nav-item {
  justify-content: center;
  padding: 0;
}

@media (max-width: 760px) {
  .rail {
    width: 56px;
  }

  .brand-name,
  .nav-label,
  .nav-count {
    display: none;
  }

  .brand {
    justify-content: center;
    padding: 0;
  }

  /* 窄屏没有展开的空间，按钮直接不显示 */
  .rail-toggle {
    display: none;
  }

  .nav-item {
    justify-content: center;
    padding: 0;
  }
}
</style>
