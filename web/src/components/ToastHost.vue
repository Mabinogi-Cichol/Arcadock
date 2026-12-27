<script setup lang="ts">
import { toasts } from '../state/toast'
</script>

<template>
  <TransitionGroup name="toast" tag="div" class="toasts" aria-live="polite">
    <div v-for="item in toasts" :key="item.id" class="toast">
      {{ item.text }}
    </div>
  </TransitionGroup>
</template>

<style scoped>
.toasts {
  position: fixed;
  right: 24px;
  bottom: 24px;
  z-index: 30;
  display: grid;
  gap: 8px;
  max-width: min(360px, calc(100vw - 48px));
  pointer-events: none;
}
.toast {
  border-radius: 8px;
  padding: 14px 18px;
  font-size: 13px;
  overflow-wrap: anywhere;
}
.toast { background: var(--acrylic-bg); }
@media (prefers-reduced-transparency: reduce) { .toast { background: var(--acrylic-fallback); } }
@supports not (backdrop-filter: blur(1px)) { .toast { background: var(--acrylic-fallback); } }

body:has(.task-float) .toasts { bottom: 80px; }
body:has(.task-float-panel) .toasts { right: 400px; }

@media (max-width: 600px) {
  body:has(.task-float-panel) .toasts {
    right: 170px;
    bottom: 24px;
    left: 24px;
  }
}
</style>
