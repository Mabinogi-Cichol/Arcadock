<script setup lang="ts">
import AppShell from './components/AppShell.vue'
import ToastHost from './components/ToastHost.vue'
import { refreshCatalog } from './state/catalog'
refreshCatalog().catch(() => {})
</script>
<template><AppShell><RouterView /></AppShell><ToastHost /></template>