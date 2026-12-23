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

<style scoped>
.task-ring {
  display: block;
  width: 100%;
  height: 100%;
  fill: none;
}

.task-ring-track, .task-ring-arc {
  stroke-width: 3;
}

.task-ring-track { stroke: var(--control-highlight); }

.task-ring-arc {
  stroke: var(--accent);
  stroke-linecap: round;
  transform: rotate(-90deg);
  transform-origin: center;
  transition: stroke-dasharray var(--dur-normal) var(--ease-out-fast);
}

.task-ring-arc.is-indeterminate {
  animation: task-ring-spin 1s linear infinite;
  will-change: transform;
}

.task-ring text {
  fill: currentColor;
  font-size: 11px;
  font-weight: 600;
  text-anchor: middle;
  dominant-baseline: central;
}

@keyframes task-ring-spin {
  to { transform: rotate(270deg); }
}

@media (prefers-reduced-motion: reduce) {
  .task-ring-arc { animation: none; transition: none; }
}
</style>
