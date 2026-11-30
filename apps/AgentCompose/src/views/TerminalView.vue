<script setup lang="ts">
/**
 * 终端页面。
 *
 * 终端本体不在这个页面里 —— 终端跑在独立的 `agentspace-terminald` 守护进程里，
 * 这个页面只是「窗口」：标签栏 + 若干个 {@link TerminalPane}。
 *
 * # 为什么守护进程要独立
 *
 * 终端要**活得比界面长** —— agent 正在里面跑命令，用户不该因为关窗口
 * 就把它杀了。守护进程独立，界面只是它的客户端。
 *
 * # streamId 是客户端分配的
 *
 * 协议里没有「建终端」这个 opcode —— **客户端拿一个新的、没见过的
 * `streamId` 发第一帧，守护进程看到这个 id 第一次出现就建会话**（起 shell）。
 *
 * 所以这里的 id **只增不复用**：关掉的终端占掉的 id 也不再给别人用，
 * 否则守护进程会以为那是「重连同一个终端」。
 */
import { computed, onMounted, ref, watch } from 'vue'
import { NButton, NEmpty, NIcon, NSpace, NTag, useMessage } from 'naive-ui'
import { Plus, X } from 'lucide-vue-next'
import TerminalPane from '@/components/TerminalPane.vue'
import { ensureTerminalDaemon, type TerminalDaemonInfo } from '@/api/terminal'

const message = useMessage()

/** 一个终端标签。 */
interface TerminalTab {
  /** 界面上的 key */
  key: number
  /** 发给守护进程的流 id —— 客户端分配，从 1 开始，只增不复用 */
  streamId: number
}

/** 守护进程的运行时信息 —— 还没拿到就是 null */
const daemon = ref<TerminalDaemonInfo | null>(null)
/** 守护进程起不来的原因 */
const daemonError = ref('')
/** 终端标签列表 */
const tabs = ref<TerminalTab[]>([])
/** 当前显示的标签 */
const activeKey = ref<number | null>(null)
/** 下一个标签 key */
let nextTabKey = 1
/** 下一个 streamId —— 只增不复用 */
let nextStreamId = 1

/**
 * 页面当前可见吗。
 *
 * 终端页是**常驻挂载**的（用 `v-show` 切显示，不卸载）——
 * 终端还在跑，内容不能丢。但键盘不能抢 ——
 * 用户在别的页面打字就打到终端里去了。
 */
const props = defineProps<{
  /** 当前是不是终端页（不是「标签有没有选中」） */
  visible?: boolean
}>()

const pageVisible = ref(props.visible !== false)

watch(
  () => props.visible,
  (visible) => {
    pageVisible.value = visible !== false
  },
  { immediate: true },
)

/** 守护进程的状态文字 */
const daemonLabel = computed(() => {
  if (daemonError.value) return '启动失败'
  if (!daemon.value) return '未启动'
  return `已启动 · pid ${daemon.value.pid}`
})

/** 守护进程状态标签的配色 —— 颜色只留给状态 */
const daemonTagType = computed<'success' | 'warning' | 'error'>(() => {
  if (daemonError.value) return 'error'
  if (!daemon.value) return 'warning'
  return 'success'
})

/** 开一个新终端。 */
const openTerminal = (): void => {
  const key = nextTabKey
  nextTabKey += 1
  const streamId = nextStreamId
  nextStreamId += 1
  tabs.value = [...tabs.value, { key, streamId }]
  activeKey.value = key
}

/** 关掉一个终端。 */
const closeTerminal = (key: number): void => {
  const index = tabs.value.findIndex((tab) => tab.key === key)
  if (index < 0) return
  tabs.value = tabs.value.filter((tab) => tab.key !== key)
  if (activeKey.value !== key) return
  // 关掉的正好是当前这个 —— 顺位选一个还剩着的
  const next = tabs.value[index] ?? tabs.value[tabs.value.length - 1]
  activeKey.value = next ? next.key : null
}

/** 终端里出的错 —— 提示一下 */
const onPaneError = (text: string): void => {
  message.error(text || '终端出错')
}

/** 拉守护进程起来（没在跑就起）。 */
const startDaemon = async (): Promise<void> => {
  daemonError.value = ''
  try {
    daemon.value = await ensureTerminalDaemon()
  } catch (error) {
    daemon.value = null
    daemonError.value = error instanceof Error ? error.message : String(error)
  }
}

onMounted(() => {
  void startDaemon()
})
</script>

<template>
  <section class="page">
    <header class="page-head">
      <div>
        <h1 class="page-title">终端</h1>
        <p class="page-sub">终端跑在独立守护进程里 —— 关掉这个界面，它也还活着</p>
      </div>
      <NSpace :size="8" align="center">
        <NTag size="small" :bordered="false" :type="daemonTagType">{{ daemonLabel }}</NTag>
        <NButton size="small" type="primary" @click="openTerminal">
          <template #icon>
            <NIcon :size="14">
              <Plus />
            </NIcon>
          </template>
          新建终端
        </NButton>
      </NSpace>
    </header>

    <div v-if="daemonError" class="daemon-error">
      <span class="daemon-error-text">守护进程起不来：{{ daemonError }}</span>
      <NButton size="tiny" secondary @click="startDaemon()">重试</NButton>
    </div>

    <div v-if="tabs.length" class="tabs">
      <button
        v-for="tab in tabs"
        :key="tab.key"
        type="button"
        class="tab"
        :class="{ 'tab-active': tab.key === activeKey }"
        @click="activeKey = tab.key"
      >
        <span class="tab-name">终端 {{ tab.streamId }}</span>
        <span
          class="tab-close"
          role="button"
          aria-label="关掉终端"
          @click.stop="closeTerminal(tab.key)"
        >
          <NIcon :size="12">
            <X />
          </NIcon>
        </span>
      </button>
    </div>

    <div v-if="tabs.length" class="terminals">
      <TerminalPane
        v-for="tab in tabs"
        v-show="tab.key === activeKey"
        :key="tab.key"
        :stream-id="tab.streamId"
        :daemon="daemon"
        :active="tab.key === activeKey"
        :visible="pageVisible"
        @error="onPaneError"
      />
    </div>

    <NEmpty v-else class="empty" description="还没有终端">
      <template #extra>
        <div class="empty-text">
          <p>点右上角「新建终端」开一个 —— 它会起一个 shell。</p>
          <p>
            终端跑在独立的 <code class="mono">agentspace-terminald</code>
            守护进程里，所以关掉这个界面它也还活着；agent 可以通过同一个守护进程
            接着用这个终端跑命令。
          </p>
        </div>
      </template>
    </NEmpty>
  </section>
</template>

<style scoped>
.page {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 20px 24px 24px;
  height: 100%;
  min-height: 0;
}

.page-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}

.page-title {
  margin: 0;
  font-size: 18px;
  font-weight: 600;
  letter-spacing: -0.01em;
}

.page-sub {
  margin: 4px 0 0;
  font-size: 12px;
  color: var(--c-text-3);
}

/* 守护进程起不来的提示条 */
.daemon-error {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface);
}

.daemon-error-text {
  flex: 1;
  font-size: 12px;
  color: var(--c-danger);
}

/* 标签栏 */
.tabs {
  display: flex;
  align-items: center;
  gap: 4px;
  flex-wrap: wrap;
}

.tab {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px;
  font-size: 12px;
  color: var(--c-text-2);
  background: var(--c-surface);
  border: 1px solid var(--c-border);
  border-radius: var(--radius-sm);
}

.tab-active {
  color: var(--c-text);
  border-color: var(--c-border-strong);
  background: var(--c-surface-sunken);
}

.tab-name {
  font-variant-numeric: tabular-nums;
}

.tab-close {
  display: inline-flex;
  align-items: center;
  color: var(--c-text-3);
  cursor: pointer;
}

.tab-close:hover {
  color: var(--c-text);
}

/* 终端区 —— 每个标签一个面板，切换用 v-show（实例不能销毁） */
.terminals {
  flex: 1;
  min-height: 0;
}

.empty {
  padding: 48px 0;
}

.empty-text {
  max-width: 520px;
  margin: 0 auto;
  font-size: 12px;
  line-height: 1.7;
  color: var(--c-text-2);
  text-align: left;
}

.empty-text p {
  margin: 0 0 6px;
}
</style>
