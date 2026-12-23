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

<style scoped>
@media (prefers-reduced-motion: reduce) {
  .task-bar-fill { animation: none; transition: none; }
}

.task-bar {
  position: relative;
  display: block;
  width: 100%;
  height: 5px;
  border-radius: 999px;
  overflow: hidden;
  background: var(--control-highlight);
}

.task-bar-fill {
  position: absolute;
  inset: 0;
  border-radius: inherit;
  background: var(--accent);
  transform-origin: left center;
  transition: transform 260ms cubic-bezier(0.22, 1, 0.36, 1);
  will-change: transform;
}

.task-bar-fill.is-indeterminate {
  width: 100%;
  transform: translateX(-35%) scaleX(0.32);
  animation: task-bar-slide 1.4s cubic-bezier(0.4, 0, 0.2, 1) infinite;
}

@keyframes task-bar-slide {
  0% { transform: translateX(-35%) scaleX(0.28); }
  50% { transform: translateX(30%) scaleX(0.45); }
  100% { transform: translateX(100%) scaleX(0.28); }
}
</style>
