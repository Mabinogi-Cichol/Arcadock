<script setup lang="ts">
import { catalog } from '../state/catalog'
</script>

<template>
  <div class="toasts" aria-live="polite">
    <div v-for="item in catalog.toasts" :key="item.id" class="toast">
      {{ item.text }}
    </div>
  </div>
</template>
