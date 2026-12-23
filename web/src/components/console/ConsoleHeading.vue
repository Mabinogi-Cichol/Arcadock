<script setup lang="ts">
defineProps<{ title: string }>()
</script>

<template>
  <header class="page-heading console-heading">
    <h1>{{ title }}</h1>
    <div class="console-heading-actions"><slot /></div>
  </header>
</template>

<style scoped>
.console-heading-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
@media (max-width: 1023px) {
  .console-heading { align-items: start; }
}
</style>
