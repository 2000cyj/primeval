<script setup lang="ts">
/**
 * 左下角的版本提示 —— 有新版本就变成「发现新版本」+ 新版本号，
 * 并弹一个窗问要不要更新。
 *
 * # 放在哪
 *
 * 挂在侧边栏底部、横线的上面（`AppSidebar` 的 `.rail-update`）——
 * 版本这种「平时不用管、出事了才看一眼」的东西不该占顶栏。
 *
 * # 什么时候查
 *
 * - **自动**：进应用查一次，之后每 6 小时再查一次（静默的，查不到不打扰人）。
 * - **手动**：点左边那个刷新图标。
 *
 * # 弹窗
 *
 * 发现新版本直接开窗 —— 让用户自己发现「角落里有个小字变了」太慢了。
 * 但同一个版本只弹一次（`notifiedVersion`），不然每次自动检查都来一遍。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { NButton, NIcon, NModal, NProgress, NTag, NTooltip, useMessage } from 'naive-ui'
import { Download, Eye, RefreshCw } from 'lucide-vue-next'
import { useAppUpdate } from '@/composables/useAppUpdate'
import { useSidebar } from '@/composables/useSidebar'
import { isDev } from '@/data/devViews'
import { formatDateTime } from '@/utils/datetime'
import MarkdownView from '@/components/MarkdownView.vue'

/** 自动复查的间隔：6 小时。 */
const RECHECK_INTERVAL_MS = 6 * 60 * 60 * 1000

const message = useMessage()
const { collapsed } = useSidebar()

const {
  updateState,
  hasUpdate,
  latestVersion,
  currentVersion,
  updateNotes,
  updatePublishedAt,
  installing,
  downloadPercent,
  downloadedMb,
  totalMb,
  checkLatestVersion,
  startUpdate,
  loadCurrentVersion,
} = useAppUpdate()

/** 弹窗开着没。 */
const modalOpen = ref(false)

/**
 * 开发模式下的「假弹窗」—— 用假数据把弹窗直接点出来看样式。
 *
 * 真的更新要等线上发版才看得到，开发时想看弹窗长什么样就只能干等。
 * 所以开发构建里给一个预览按钮，点一下就用这组假数据把弹窗拉出来。
 *
 * 发布构建里 `isDev` 是字面量 false，这个分支整个被删掉。
 */
const previewMode = ref(false)
const PREVIEW_CURRENT = '1.0.19'
const PREVIEW_LATEST = '1.0.20'
const PREVIEW_PUBLISHED_AT = '2026-01-01T10:00:00Z'
const PREVIEW_NOTES = `### v1.0.20

- 隐身内核（macOS）
- 修复若干问题
- 其它改进
`

/** 已经弹过的版本号 —— 同一个版本不重复弹。 */
let notifiedVersion = ''

/** 复查的定时器。 */
let timer: ReturnType<typeof setInterval> | undefined

/**
 * 左边那一段文字。
 *
 * - 默认 → 「当前版本」（版本号在右边那一栏，不重复写）
 * - 查到了新版本 → 「发现新版本」（右边换成新版本号）
 * - 正在查 → 「检查中…」
 */
const statusText = computed(() => {
  if (updateState.value === 'checking') return '检查中…'
  if (hasUpdate.value) return '发现新版本'
  return '当前版本'
})

/** 右边那个版本号 —— 查到的最新版本；还没查就显示当前版本。 */
const shownVersion = computed(() => latestVersion.value || currentVersion.value)

/** 弹窗里显示的版本号 —— 预览时用假数据。 */
const modalCurrent = computed(() => (previewMode.value ? PREVIEW_CURRENT : currentVersion.value))
const modalLatest = computed(() => (previewMode.value ? PREVIEW_LATEST : latestVersion.value))
const modalNotes = computed(() => (previewMode.value ? PREVIEW_NOTES : updateNotes.value))
const modalPublishedAt = computed(() =>
  previewMode.value ? formatDateTime(PREVIEW_PUBLISHED_AT) : updatePublishedAt.value,
)

/**
 * 开发模式：把更新弹窗直接点出来看样式。
 *
 * 真的更新要等线上发版才看得到，开发时想看弹窗长什么样只能干等。
 * 所以开发构建里给一个预览按钮，点一下就用假数据把弹窗拉出来。
 *
 * 发布构建里 `isDev` 是 false，这个按钮不渲染。
 */
const openPreview = (): void => {
  previewMode.value = true
  modalOpen.value = true
}

/** 手动检查。 */
const checkNow = async (): Promise<void> => {
  previewMode.value = false
  await checkLatestVersion(message)
}

/** 自动检查 —— 静默的，查不到不打扰人。 */
const checkInBackground = async (): Promise<void> => {
  await checkLatestVersion(undefined, { silent: true })
}

onMounted(() => {
  void loadCurrentVersion()
  void checkInBackground()
  timer = setInterval(() => {
    void checkInBackground()
  }, RECHECK_INTERVAL_MS)
})

onBeforeUnmount(() => {
  if (timer) {
    clearInterval(timer)
    timer = undefined
  }
})

// 发现新版本就弹窗 —— 同一个版本只弹一次。
watch(hasUpdate, (found) => {
  if (!found) return
  const version = latestVersion.value
  if (!version || version === notifiedVersion) return
  notifiedVersion = version
  modalOpen.value = true
})

/** 关掉弹窗（顺便退出预览模式）。 */
const closeModal = (): void => {
  modalOpen.value = false
  previewMode.value = false
}

/** 点了「应用内下载安装包」。 */
const install = async (): Promise<void> => {
  if (previewMode.value) {
    // 预览时不真的下载 —— 只是把弹窗拉出来看样式。
    closeModal()
    message.info('这是预览弹窗，没有真的下载')
    return
  }
  await startUpdate(message)
}
</script>

<template>
  <!--
    左下角那一行：左边是状态（可点，手动检查），右边是最新版本号。
    收起侧边栏时只留图标 —— 文字没地方放。
  -->
  <div class="update-row">
    <!-- 左边：状态（可点，手动检查）。不加 tooltip —— 悬停弹提示太吵。 -->
    <button
      type="button"
      class="status-btn"
      :class="{ found: hasUpdate }"
      :aria-label="`检查更新（当前版本 ${currentVersion}）`"
      :disabled="updateState === 'checking'"
      @click="checkNow"
    >
      <NIcon :size="13">
        <RefreshCw />
      </NIcon>
      <span v-if="!collapsed" class="status-text">{{ statusText }}</span>
    </button>

    <!-- 右边：版本号（发现新版本时高亮） -->
    <NTag v-if="!collapsed" size="tiny" :bordered="false" :type="hasUpdate ? 'success' : 'default'">
      v{{ shownVersion }}
    </NTag>

    <!-- 开发模式：把弹窗直接点出来看样式（发布构建里没有这个按钮） -->
    <NTooltip v-if="isDev" trigger="hover" placement="right">
      <template #trigger>
        <button type="button" class="preview-btn" aria-label="预览更新弹窗" @click="openPreview">
          <NIcon :size="13">
            <Eye />
          </NIcon>
        </button>
      </template>
      预览更新弹窗
    </NTooltip>
  </div>

  <!-- 发现新版本：弹窗 -->
  <NModal
    :show="modalOpen"
    preset="card"
    style="width: 420px"
    :bordered="false"
    :title="`发现新版本 v${modalLatest}`"
    @update:show="
      (value: boolean) => {
        modalOpen = value
        if (!value) previewMode = false
      }
    "
  >
    <div class="modal-body">
      <p class="version-line">当前版本: v{{ modalCurrent }} → 最新版本: v{{ modalLatest }}</p>
      <p class="modal-desc">
        将在应用内下载校验安装包并自动打开，覆盖安装即可（本地数据 100% 保留）。
      </p>
      <p v-if="modalPublishedAt" class="modal-desc">发布于 {{ modalPublishedAt }}</p>

      <!-- 下载中：进度条 -->
      <div v-if="installing" class="progress">
        <NProgress
          type="line"
          :percentage="downloadPercent ?? 0"
          :height="4"
          :show-indicator="false"
          processing
        />
        <p class="modal-desc">
          已下载 {{ downloadedMb }}<template v-if="totalMb"> / {{ totalMb }}</template> MB
        </p>
      </div>

      <!-- 发布说明 -->
      <div v-if="modalNotes" class="notes">
        <MarkdownView :source="modalNotes" />
      </div>
    </div>

    <template #footer>
      <div class="modal-actions">
        <NButton size="small" secondary @click="closeModal">取消</NButton>
        <NButton size="small" type="primary" :loading="installing" @click="install">
          <template #icon>
            <NIcon :size="13">
              <Download />
            </NIcon>
          </template>
          应用内下载安装包
        </NButton>
      </div>
    </template>
  </NModal>
</template>

<style scoped>
/* 一行：左边状态（可点），右边最新版本号 */
.update-row {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0 0 8px;
}

/* 开发模式的预览按钮（发布构建里整个元素不存在） */
.preview-btn {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  flex: none;
  padding: 0;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-text-3);
  cursor: pointer;
}

.preview-btn:hover {
  background: var(--c-rail-hover);
  color: var(--c-rail-text-active);
}

.status-btn {
  display: flex;
  align-items: center;
  gap: 7px;
  flex: 1;
  min-width: 0;
  height: 28px;
  padding: 0 8px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--c-rail-text);
  font-size: 12px;
  text-align: left;
  cursor: pointer;
}

.status-btn:hover:not(:disabled) {
  background: var(--c-rail-hover);
  color: var(--c-rail-text-active);
}

.status-btn:disabled {
  cursor: default;
  opacity: 0.6;
}

/* 有新版本：文字变个色，让人一眼看见 */
.status-btn.found {
  color: var(--c-rail-text-active);
  font-weight: 500;
}

.status-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

/* 弹窗 */
.modal-body {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.version-line {
  margin: 0;
  font-size: 13px;
  font-weight: 500;
}

.modal-desc {
  margin: 0;
  font-size: 12px;
  line-height: 1.6;
  color: var(--c-text-2);
}

.progress {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

/* 发布说明：固定高度，超出滚动 */
.notes {
  max-height: 200px;
  overflow-y: auto;
  padding: 8px 10px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius-sm);
  background: var(--c-surface-sunken);
  font-size: 12px;
  line-height: 1.6;
  word-break: break-word;
}

.modal-actions {
  display: flex;
  justify-content: flex-end;
  gap: 8px;
}
</style>
