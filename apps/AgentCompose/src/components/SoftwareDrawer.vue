<script setup lang="ts">
/**
 * 「软件源」抽屉 —— 读清单目录里的 json，列出可安装的软件。
 *
 * 来源两种（后端按构建形态决定）：
 * - 开发版：读本机项目目录下的 json，目录是**相对项目根**的；
 * - 打包版：读 GitHub 仓库某个目录下的 json。
 *
 * 抽屉里只放四样：筛选框、安装状态筛选、刷新按钮、软件列表。
 *
 * 安装是**后台**跑的：点确认就返回，条目显示「安装中」；
 * 装完由后端抛事件 → 右上角通知 + 列表刷新（重新判断装没装）。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import {
  NButton,
  NDrawer,
  NDrawerContent,
  NIcon,
  NInput,
  NModal,
  NSelect,
  NTag,
  createDiscreteApi,
  useMessage,
} from 'naive-ui'
import { Download, ExternalLink, FolderOpen, Package, RefreshCw, Trash2 } from 'lucide-vue-next'
import {
  fetchInstallTasks,
  fetchSoftwareCatalog,
  getSoftwareSettings,
  onInstallFinished,
  openSoftwareInstallDir,
  startSoftwareInstall,
  startSoftwareInstallVersion,
  startSoftwareUninstall,
  type InstallTask,
  type SoftwareEntry,
} from '@/api/software'
import { openExternal } from '@/api/extensions'

const props = defineProps<{ show: boolean }>()
const emit = defineEmits<{ close: [] }>()

const message = useMessage()
// 单独一个通知容器，固定在右上角（应用自带的通知在右下角，那是给更新提醒用的）
const { notification } = createDiscreteApi(['notification'], {
  notificationProviderProps: { placement: 'top-right' },
})

const entries = ref<SoftwareEntry[]>([])
const loading = ref(false)
const error = ref('')
/** 筛选关键词 */
const keyword = ref('')
/** 安装状态筛选：'' = 全部 */
const installedFilter = ref<string>('')
/** 正在等确认的条目 id */
const confirming = ref<string | null>(null)
/** 确认框里要做的事 */
const pendingAction = ref<'install' | 'uninstall'>('install')
/** 安装任务（后端跑的状态，按软件 id 存） */
const tasks = ref<Record<string, InstallTask>>({})
/** id → 名字，装完通知里要用 */
const names = ref<Record<string, string>>({})
/** 清单文件路径（空列表时告诉用户清单该放哪） */
const manifestPath = ref('')
/** 来源模式：local（开发：本地项目目录）/ github（打包：GitHub 仓库） */
const sourceMode = ref<'local' | 'github'>('local')

/** 条目当前状态：running（装/卸中）/ installed（已安装）/ none（未安装） */
const statusOf = (entry: SoftwareEntry): 'running' | 'installed' | 'none' => {
  if (tasks.value[entry.id]?.status === 'running') return 'running'
  return entry.installed ? 'installed' : 'none'
}

/** 正在跑的是装还是卸 */
const busyLabel = (entry: SoftwareEntry): string =>
  tasks.value[entry.id]?.kind === 'uninstall' ? '卸载中' : '安装中'

/** id → 用户挑的版本（没挑 = 用清单默认版本） */
const pickedVersions = ref<Record<string, string>>({})

/** 这件软件能选的版本（清单里写的 + 本机已装的那个） */
const versionOptions = (entry: SoftwareEntry): { label: string; value: string }[] => {
  const list = [...entry.versions]
  if (entry.installed && entry.localVersion && !list.includes(entry.localVersion)) {
    list.unshift(entry.localVersion)
  }
  return list.map((version) => ({
    label: entry.installed && version === entry.localVersion ? `${version}（已装）` : version,
    value: version,
  }))
}

/** 选中的版本：用户挑的优先，否则清单里的默认版本（没写就用本机那版） */
const selectedVersion = (entry: SoftwareEntry): string => {
  const picked = pickedVersions.value[entry.id]
  if (picked) return picked
  return entry.version ?? entry.localVersion ?? entry.versions[0] ?? ''
}

/** 确认框里的话：装 = 说清装哪版、会不会覆盖；卸 = 说清用什么方式卸 */
const confirmText = (entry: SoftwareEntry): string => {
  if (pendingAction.value === 'uninstall') {
    switch (entry.uninstallKind) {
      case 'package':
        return '要卸载吗？（用 winget 卸载）'
      case 'npm':
        return '要卸载吗？（用 npm 全局卸载）'
      case 'registry':
        return '要卸载吗？（用系统登记的卸载程序）'
      default:
        return '这台机器没有可用的卸载程序，只能手动卸载 —— 继续吗？'
    }
  }
  // 已经装着别的版本 → 先说清会被覆盖。
  if (entry.installed && entry.localVersion) {
    return `本机已经装了 ${entry.localVersion}，要装成 ${selectedVersion(entry)} 覆盖吗？（会先删掉现在的版本）`
  }
  // 有可选版本就说清装哪版；不然说清跑什么命令。
  if (versionOptions(entry).length) return `要装成 ${selectedVersion(entry)} 吗？`
  return entry.installType === 'npm'
    ? '要执行 npm 全局安装吗？'
    : entry.installType === 'custom'
      ? '要执行清单里写的安装命令吗？'
      : '要执行 winget 安装吗？'
}

/** 打开确认框（记住要做什么） */
const askAction = (entry: SoftwareEntry, action: 'install' | 'uninstall'): void => {
  pendingAction.value = action
  confirming.value = entry.id
}

/** 正在确认的那条（弹窗里要用它的名字和版本） */
const confirmingEntry = computed<SoftwareEntry | null>(
  () => entries.value.find((entry) => entry.id === confirming.value) ?? null,
)

/** 筛选：按名称 / 描述 / 安装命令模糊匹配，再按安装状态过滤 */
const filtered = computed(() => {
  const key = keyword.value.trim().toLowerCase()
  return entries.value.filter((entry) => {
    const status = statusOf(entry)
    if (installedFilter.value === 'running' && status !== 'running') return false
    if (installedFilter.value === 'installed' && status !== 'installed') return false
    if (installedFilter.value === 'none' && status !== 'none') return false
    if (!key) return true
    return [entry.name, entry.description ?? '', entry.install].some((field) =>
      field.toLowerCase().includes(key),
    )
  })
})

/** 安装状态筛选选项 */
const installedOptions = [
  { label: '全部', value: '' },
  { label: '已安装', value: 'installed' },
  { label: '未安装', value: 'none' },
  { label: '进行中', value: 'running' },
]

/** 重新读清单 */
const loadCatalog = async (): Promise<void> => {
  loading.value = true
  error.value = ''
  try {
    const list = await fetchSoftwareCatalog()
    entries.value = list
    // 用户挑过的版本重置（没挑就用清单默认版本）
    pickedVersions.value = {}
    for (const entry of list) names.value[entry.id] = entry.name
  } catch (reason) {
    entries.value = []
    error.value = String(reason)
  } finally {
    loading.value = false
  }
}

/** 拉后台的安装任务（打开抽屉时用 —— 关掉再打开也得看到“安装中”） */
const loadTasks = async (): Promise<void> => {
  try {
    const list = await fetchInstallTasks()
    const map: Record<string, InstallTask> = {}
    for (const task of list) map[task.id] = task
    tasks.value = map
  } catch {
    // 拉不到就当没有任务，不挡界面
  }
}

/** 拉软件源设置（空列表时告诉用户清单该放哪） */
const loadSettings = async (): Promise<void> => {
  try {
    const settings = await getSoftwareSettings()
    manifestPath.value = settings.path
    sourceMode.value = settings.mode
  } catch {
    // 拉不到就留空，不挡界面
  }
}

/** 打开来源链接（走系统浏览器，webview 自己跳不过去） */
const openSource = async (url: string): Promise<void> => {
  try {
    await openExternal(url)
  } catch (reason) {
    message.error(String(reason))
  }
}

/** 打开这件软件的安装目录 */
const openInstallDir = async (entry: SoftwareEntry): Promise<void> => {
  try {
    await openSoftwareInstallDir(entry.id)
  } catch (reason) {
    message.error(String(reason))
  }
}

/** 后台开跑（装 / 卸） */
const doAction = async (): Promise<void> => {
  const entry = confirmingEntry.value
  if (!entry) return
  const action = pendingAction.value
  confirming.value = null
  const uninstall = action === 'uninstall'
  try {
    if (uninstall) {
      await startSoftwareUninstall(entry.id)
    } else if (versionOptions(entry).length) {
      // 选了版本 → 装这一版（已装着的会先删掉再装）
      await startSoftwareInstallVersion(entry.id, selectedVersion(entry))
    } else {
      await startSoftwareInstall(entry.id)
    }
    // 先本地标成“进行中”，后端状态回来后会覆盖
    tasks.value = {
      ...tasks.value,
      [entry.id]: {
        id: entry.id,
        command: entry.install,
        status: 'running',
        output: '',
        kind: uninstall ? 'uninstall' : 'install',
      },
    }
  } catch (reason) {
    notification.error({
      title: uninstall ? `${entry.name} 卸载失败` : `${entry.name} 安装失败`,
      content: String(reason),
      duration: 8000,
      keepAliveOnHover: true,
    })
  }
}

/** 装完 / 卸完：右上角通知 + 重新读清单（好重新判断装没装） */
const onFinished = async (task: InstallTask): Promise<void> => {
  tasks.value = { ...tasks.value, [task.id]: task }
  const name = names.value[task.id] ?? task.id
  const ok = task.status === 'done'
  const isUninstall = task.kind === 'uninstall'
  const action = isUninstall ? '卸载' : '安装'
  const payload = ok
    ? {
        title: `${name} ${action}完成`,
        content: `${action}成功`,
        duration: 5000,
        keepAliveOnHover: true,
      }
    : {
        title: `${name} ${action}失败`,
        content: task.output || '没有更多信息',
        duration: 8000,
        keepAliveOnHover: true,
      }
  if (ok) {
    notification.success(payload)
  } else {
    notification.error(payload)
  }
  if (props.show) await loadCatalog()
}

let unlisten: (() => void) | null = null

onMounted(async () => {
  unlisten = await onInstallFinished((task) => {
    void onFinished(task)
  })
})

onBeforeUnmount(() => {
  unlisten?.()
  unlisten = null
})

watch(
  () => props.show,
  (show) => {
    if (!show) return
    void loadTasks()
    void loadSettings()
    void loadCatalog()
  },
)
</script>

<template>
  <NDrawer
    :show="show"
    :width="520"
    placement="right"
    :trap-focus="false"
    @update:show="(value: boolean) => !value && emit('close')"
  >
    <NDrawerContent
      closable
      :native-scrollbar="false"
      body-content-style="padding: 0; height: 100%; display: flex; flex-direction: column; overflow: hidden;"
    >
      <template #header>
        <span class="drawer-title">软件源</span>
      </template>

      <div class="body">
        <div class="toolbar">
          <NInput
            v-model:value="keyword"
            size="small"
            placeholder="筛选：名称 / 描述 / 安装命令"
            clearable
          />
          <NSelect
            v-model:value="installedFilter"
            size="small"
            :options="installedOptions"
            class="installed-filter"
          />
          <NButton size="small" secondary :loading="loading" @click="loadCatalog">
            <template #icon>
              <NIcon :size="13">
                <RefreshCw />
              </NIcon>
            </template>
            刷新
          </NButton>
        </div>

        <p v-if="error" class="error" role="alert">{{ error }}</p>

        <div v-else-if="entries.length === 0" class="empty">
          <NIcon :size="26" class="empty-icon">
            <Package />
          </NIcon>
          <p class="empty-title">还没有软件清单</p>
          <p class="empty-desc">
            清单是<strong>一个 json 文件</strong>，里面是一个数组，每个元素描述一件软件：
          </p>
          <pre class="empty-code">
[
  {
    "name": "Cursor",
    "description": "AI 编辑器",
    "version": "1.2.3",
    "versions": ["1.2.3", "1.2.2"],
    "packageId": "Anysphere.Cursor",
    "exe": "cursor",
    "source": "https://cursor.com"
  }
]</pre>
          <p class="empty-desc">
            <template v-if="sourceMode === 'local'">
              放到项目目录下的 <code>{{ manifestPath || 'software/software.json' }}</code
              >（相对路径）。
            </template>
            <template v-else>
              放到 GitHub 仓库的 <code>{{ manifestPath || 'software/software.json' }}</code
              >。
            </template>
          </p>
        </div>

        <div v-else-if="filtered.length === 0" class="empty">
          <p class="empty-title">没有匹配的软件</p>
          <p class="empty-desc">换个关键词，或把状态筛选改回「全部」。</p>
        </div>

        <div v-if="filtered.length" class="list-wrap">
          <ul class="list">
            <li v-for="entry in filtered" :key="entry.id" class="item">
              <div class="item-head">
                <span class="item-name">{{ entry.name }}</span>
                <NTag v-if="entry.version" size="tiny" :bordered="false">{{ entry.version }}</NTag>
                <NTag
                  size="tiny"
                  :bordered="false"
                  :type="
                    statusOf(entry) === 'running'
                      ? 'info'
                      : statusOf(entry) === 'installed'
                        ? 'success'
                        : 'default'
                  "
                >
                  {{
                    statusOf(entry) === 'running'
                      ? busyLabel(entry)
                      : statusOf(entry) === 'installed'
                        ? '已安装'
                        : '未安装'
                  }}
                </NTag>
                <NButton v-if="entry.target" size="tiny" quaternary @click="openInstallDir(entry)">
                  <template #icon>
                    <NIcon :size="12">
                      <FolderOpen />
                    </NIcon>
                  </template>
                  安装目录
                </NButton>
                <NButton
                  v-if="entry.source"
                  size="tiny"
                  quaternary
                  @click="openSource(entry.source)"
                >
                  <template #icon>
                    <NIcon :size="12">
                      <ExternalLink />
                    </NIcon>
                  </template>
                  来源
                </NButton>
              </div>
              <p v-if="entry.description" class="item-desc">{{ entry.description }}</p>
              <div class="item-cmd-row">
                <code class="item-cmd">{{ entry.install }}</code>
                <NSelect
                  v-if="versionOptions(entry).length"
                  :value="selectedVersion(entry)"
                  size="tiny"
                  :options="versionOptions(entry)"
                  class="version-select"
                  @update:value="(value: string) => (pickedVersions[entry.id] = value)"
                />
                <NButton
                  size="tiny"
                  :type="entry.installed ? 'warning' : 'primary'"
                  :loading="statusOf(entry) === 'running'"
                  :disabled="statusOf(entry) === 'running'"
                  @click="askAction(entry, 'install')"
                >
                  <template #icon>
                    <NIcon :size="12">
                      <Download />
                    </NIcon>
                  </template>
                  安装
                </NButton>
                <NButton
                  v-if="entry.installed"
                  size="tiny"
                  type="error"
                  :loading="statusOf(entry) === 'running'"
                  :disabled="statusOf(entry) === 'running'"
                  @click="askAction(entry, 'uninstall')"
                >
                  <template #icon>
                    <NIcon :size="12">
                      <Trash2 />
                    </NIcon>
                  </template>
                  卸载
                </NButton>
              </div>
            </li>
          </ul>
        </div>
      </div>
    </NDrawerContent>
  </NDrawer>

  <!-- 二次确认：弹窗 -->
  <NModal
    :show="confirmingEntry !== null"
    preset="card"
    style="width: 420px"
    :bordered="false"
    :title="pendingAction === 'uninstall' ? '确认卸载' : '确认安装'"
    @update:show="(value: boolean) => !value && (confirming = null)"
  >
    <p v-if="confirmingEntry" class="confirm-text">{{ confirmText(confirmingEntry) }}</p>
    <template #footer>
      <div class="confirm-actions">
        <NButton size="small" @click="confirming = null">取消</NButton>
        <NButton
          size="small"
          :type="pendingAction === 'uninstall' ? 'error' : 'primary'"
          @click="doAction()"
        >
          执行
        </NButton>
      </div>
    </template>
  </NModal>
</template>

<style scoped>
.drawer-title {
  font-size: 12px;
  color: var(--c-text-3);
}

.body {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
  gap: 12px;
  padding: 16px 20px;
}

.toolbar {
  display: flex;
  gap: 6px;
  flex: none;
}

/* 列表自己滚：筛选栏固定在抽屉头部，滚动条也只在列表里 */
.list-wrap {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  margin: 0 -20px;
  padding: 0 20px;
}

.installed-filter {
  width: 96px;
  flex-shrink: 0;
}

.hint {
  font-size: 11px;
  color: var(--c-text-3);
}

/* 空列表：说清楚清单长什么样、该放哪 */
.empty {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 24px 8px;
  text-align: center;
}

.empty-icon {
  color: var(--c-text-3);
  opacity: 0.6;
}

.empty-title {
  margin: 0;
  font-size: 13px;
  color: var(--c-text-2);
}

.empty-desc {
  margin: 0;
  font-size: 11px;
  line-height: 1.7;
  color: var(--c-text-3);
}

.empty-desc code {
  padding: 1px 4px;
  border-radius: 4px;
  background: var(--c-surface);
  font-size: 11px;
}

.empty-code {
  margin: 0;
  padding: 10px 12px;
  border-radius: 6px;
  border: 1px solid var(--c-border);
  background: var(--c-surface);
  color: var(--c-text-3);
  font-size: 11px;
  line-height: 1.6;
  text-align: left;
  white-space: pre;
  overflow-x: auto;
  max-width: 100%;
}

.error {
  margin: 0;
  padding: 8px 10px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--c-danger) 10%, transparent);
  color: var(--c-danger);
  font-size: 12px;
  white-space: pre-wrap;
}

.list {
  display: flex;
  flex-direction: column;
  gap: 10px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.item {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 10px 12px;
  border: 1px solid var(--c-border);
  border-radius: 8px;
  background: var(--c-surface);
}

.item-head {
  display: flex;
  align-items: center;
  gap: 8px;
}

.item-cmd-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.item-cmd-row .item-cmd {
  flex: 1 1 100%;
  min-width: 0;
}

.version-select {
  width: 120px;
  flex-shrink: 0;
}

.item-name {
  font-size: 13px;
  font-weight: 600;
  color: var(--c-text);
}

.item-desc {
  margin: 0;
  font-size: 12px;
  color: var(--c-text-2);
}

.item-cmd {
  font-family: var(--c-mono, monospace);
  font-size: 11px;
  color: var(--c-text-3);
  word-break: break-all;
}

.confirm-text {
  font-size: 12px;
  color: var(--c-warning);
  margin: 0;
}

.confirm-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
