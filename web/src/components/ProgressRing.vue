<script setup lang="ts">
defineProps<{ percent?: number }>()
</script>

<template>
  <svg class="task-ring" viewBox="0 0 44 44" aria-hidden="true">
    <circle class="task-ring-track" cx="22" cy="22" r="18" />
    <circle
      class="task-ring-arc"
      :class="{ 'is-indeterminate': percent === undefined }"
      cx="22"
      cy="22"
      r="18"
      pathLength="100"
      :stroke-dasharray="percent === undefined ? '27 73' : `${percent} 100`"
      :opacity="percent === 0 ? 0 : undefined"
    />
    <text v-if="percent !== undefined" x="22" y="22">{{ percent }}%</text>
  </svg>
</template>
