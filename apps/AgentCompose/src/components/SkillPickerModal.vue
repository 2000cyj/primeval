<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { NButton, NIcon, NInput, NModal, useMessage } from 'naive-ui'
import { Blocks, Check, Search, X } from 'lucide-vue-next'
import { listSkills, type SkillInfo } from '@/api/skills'
import EllipsisText from '@/components/EllipsisText.vue'

/**
 * 新建智能体时的 skill 选择弹窗。
 *
 * 与工作台的「绑定能力」弹窗效果一致，但两者是各自独立的组件，
 * 不共用同一份实现——这里的交互（默认全选、勾选即生效）服务于新建流程。
 *
 * 数据来自 skills 页的真实数据（Skill 仓库里已添加的 skills），不是演示数据。
 */
const props = defineProps<{
  show: boolean
  /** 已选中的 skill（相对路径引用，如 `skills/knowledge-base`） */
  selected: string[]
  /** 当前选定的运行时 agent（command）；传了则只列绑定到它的 skill */
  agent?: string | null
}>()

const emit = defineEmits<{
  close: []
  'update:selected': [refs: string[]]
}>()

const message = useMessage()
const keyword = ref('')
/** 真实的 skill 列表（skills 页添加过的） */
const skills = ref<SkillInfo[]>([])
const loading = ref(false)

const load = async () => {
  loading.value = true
  try {
    skills.value = await listSkills()
  } catch (error) {
    message.error(error instanceof Error ? error.message : String(error))
    skills.value = []
  } finally {
    loading.value = false
  }
}

const visibleSkills = computed(() => {
  const agent = props.agent
  const scoped = agent
    ? skills.value.filter((skill) => (skill.agents ?? []).includes(agent))
    : skills.value
  const word = keyword.value.trim().toLowerCase()
  if (!word) return scoped
  return scoped.filter((skill) => `${skill.name}${skill.description}`.toLowerCase().includes(word))
})

/** skill 的来源（手动 / URL / 本地 / 运行时） */
const SOURCE_LABEL: Record<SkillInfo['source'], string> = {
  manual: '手动创建',
  url: 'URL 导入',
  local: '本地导入',
  runtime: '运行时复制',
  duplicate: '副本',
  git: 'GitHub 仓库',
}

const isSelected = (ref: string) => props.selected.includes(ref)

/** 这个 skill 是不是停用了 */
const isDisabled = (ref: string): boolean =>
  skills.value.find((skill) => skill.relativePath === ref)?.enabled === false

const toggle = (ref: string) => {
  // 停用的**一律不能操作** —— 用户在 skills 页把它关了，
  // 就是不想让 agent 用它。置灰了还让勾，就是白置灰。
  //
  // 连已选中的也不能取消 —— 要改绑定先把 skill 启用了再说。
  if (isDisabled(ref)) return
  const next = isSelected(ref)
    ? props.selected.filter((item) => item !== ref)
    : [...props.selected, ref]
  emit('update:selected', next)
}

const selectAll = () => {
  // 全选也不带停用的
  emit(
    'update:selected',
    visibleSkills.value.filter((skill) => skill.enabled).map((skill) => skill.relativePath),
  )
}

const clearAll = () => {
  emit('update:selected', [])
}

// 每次打开时清空搜索并重新拉一次
//
// `immediate: true` —— 弹窗一挂载就拉，
// 免得「以打开状态挂载」时列表是空的（其它选择弹窗也都是这么做的）。
watch(
  () => props.show,
  (show) => {
    if (show) {
      keyword.value = ''
      void load()
    }
  },
  { immediate: true },
)
</script>

<template>
  <NModal
    :show="props.show"
    preset="card"
    class="skill-picker-modal"
    style="width: 540px"
    :bordered="false"
    :closable="false"
    :mask-closable="true"
    @update:show="(show: boolean) => !show && emit('close')"
  >
    <header class="modal-head">
      <div class="modal-head-text">
        <h2 class="modal-title">选择 skills</h2>
        <p class="modal-sub">
          为这个智能体勾选它可以调用的能力。已停用的置灰不能选 —— 先去 skills 页启用。
        </p>
      </div>
      <NButton quaternary circle size="tiny" aria-label="关闭" @click="emit('close')">
        <template #icon>
          <NIcon :size="16">
            <X />
          </NIcon>
        </template>
      </NButton>
    </header>

    <div class="search-row">
      <NInput v-model:value="keyword" size="small" placeholder="搜索 skills 名称">
        <template #prefix>
          <NIcon :size="15">
            <Search />
          </NIcon>
        </template>
      </NInput>
      <span class="selected-count">已选择 {{ props.selected.length }}</span>
    </div>

    <ul class="skill-list">
      <li v-for="skill in visibleSkills" :key="skill.relativePath">
        <button
          type="button"
          class="skill-option"
          :class="{
            checked: isSelected(skill.relativePath),
            disabled: !skill.enabled,
          }"
          :aria-pressed="isSelected(skill.relativePath)"
          :aria-disabled="!skill.enabled"
          @click="toggle(skill.relativePath)"
        >
          <span class="skill-icon">
            <Blocks :size="17" />
          </span>
          <span class="skill-text">
            <span class="skill-name-row">
              <EllipsisText class="skill-name" :text="skill.name" />
              <span v-if="!skill.enabled" class="skill-off">已停用</span>
            </span>
            <EllipsisText
              class="skill-desc"
              :text="skill.description || SOURCE_LABEL[skill.source]"
            />
          </span>
          <span class="skill-check" :class="{ on: isSelected(skill.relativePath) }">
            <Check v-if="isSelected(skill.relativePath)" :size="13" />
          </span>
        </button>
      </li>
      <li v-if="loading" class="skill-empty">正在读取 skills…</li>
      <li v-else-if="!visibleSkills.length" class="skill-empty">
        {{
          skills.length
            ? props.agent && !keyword.trim()
              ? '这个 agent 还没有绑定任何 skill —— 先去 Skills 页添加或调整类型'
              : '没有匹配的结果'
            : '还没有 skill —— 先去 Skills 页添加'
        }}
      </li>
    </ul>

    <footer class="modal-foot">
      <div class="foot-links">
        <button type="button" class="link" @click="selectAll">全选</button>
        <button type="button" class="link" @click="clearAll">清空</button>
      </div>
      <div class="foot-actions">
        <NButton size="small" @click="emit('close')">取消</NButton>
        <NButton size="small" type="primary" @click="emit('close')">确定</NButton>
      </div>
    </footer>
  </NModal>
</template>

<style scoped>
.modal-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  padding-bottom: 14px;
  border-bottom: 1px solid var(--c-border);
}

.modal-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  color: var(--c-text-strong);
}

.modal-sub {
  margin: 4px 0 0;
  font-size: 11px;
  color: var(--c-text-3);
}

.search-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 14px 0 12px;
}

.selected-count {
  flex: none;
  font-size: 11px;
  color: var(--c-text-3);
  white-space: nowrap;
}

.skill-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  max-height: 400px;
  margin: 0;
  padding: 0 2px 0 0;
  overflow-y: auto;
  list-style: none;
  /* 滚动条留固定位置：出现/消失时内容宽度不跳 */
  scrollbar-gutter: stable vertical;
}

.skill-option {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  padding: 12px;
  border: 1px solid var(--c-border);
  border-radius: var(--radius);
  background: var(--c-surface);
  text-align: left;
}

.skill-option:hover {
  border-color: var(--c-border-strong);
}

.skill-option.checked {
  background: #f5f5f3;
  border-color: #dcdcd6;
}

/* 停用的 skill：置灰，不让新选 */
.skill-option.disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.skill-option.disabled:hover {
  border-color: var(--c-border);
}

.skill-option.disabled.checked {
  /* 已经选中的停用 skill —— 保留勾选状态，只置灰 */
  opacity: 0.6;
}

.skill-name-row {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.skill-off {
  flex: none;
  padding: 0 5px;
  border-radius: 3px;
  background: var(--c-surface-sunken);
  font-size: 10px;
  line-height: 15px;
  color: var(--c-text-4);
}

.skill-icon {
  display: grid;
  place-items: center;
  flex: none;
  width: 34px;
  height: 34px;
  border-radius: var(--radius);
  background: var(--c-surface-sunken);
  color: var(--c-text-3);
}

.skill-text {
  display: flex;
  flex: 1;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.skill-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--c-text);
}

.skill-desc {
  overflow: hidden;
  font-size: 10px;
  line-height: 1.5;
  color: var(--c-text-3);
  text-overflow: ellipsis;
  white-space: nowrap;
}

.skill-check {
  display: grid;
  place-items: center;
  flex: none;
  width: 19px;
  height: 19px;
  border: 1px solid var(--c-text-disabled);
  border-radius: 5px;
  color: #fff;
}

.skill-check.on {
  background: var(--c-accent);
  border-color: var(--c-accent);
}

.skill-empty {
  padding: 32px 0;
  text-align: center;
  font-size: 12px;
  color: var(--c-text-3);
}

.modal-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 14px;
  padding-top: 14px;
  border-top: 1px solid var(--c-border);
}

.foot-links {
  display: flex;
  gap: 12px;
}

.link {
  padding: 0;
  border: 0;
  background: none;
  font-size: 11px;
  color: var(--c-text-3);
}

.link:hover {
  color: var(--c-accent);
}

.foot-actions {
  display: flex;
  gap: 8px;
}
</style>
