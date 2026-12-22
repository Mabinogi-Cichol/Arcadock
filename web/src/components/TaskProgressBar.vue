<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{
  value?: number
  max?: number
  label?: string
}>()

const indeterminate = computed(() => props.value === undefined || !props.max || props.max <= 0)

const ratio = computed(() => {
  if (indeterminate.value) return 0
  return Math.max(0, Math.min(1, props.value! / props.max!))
})
</script>

<template>
  <div
    class="task-bar"
    role="progressbar"
    :aria-label="label"
    :aria-valuemin="indeterminate ? undefined : 0"
    :aria-valuemax="indeterminate ? undefined : max"
    :aria-valuenow="indeterminate ? undefined : Math.min(value!, max!)"
  >
    <div
      class="task-bar-fill"
      :class="{ 'is-indeterminate': indeterminate }"
      :style="indeterminate ? undefined : { transform: `scaleX(${ratio})` }"
    />
  </div>
</template>
