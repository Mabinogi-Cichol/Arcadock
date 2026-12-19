<script setup lang="ts">
import AppShell from './components/AppShell.vue'
import ToastHost from './components/ToastHost.vue'
import { refreshCatalog } from './state/catalog'
refreshCatalog().catch(() => {})
</script>
<template><AppShell><RouterView v-slot="{ Component }"><Transition name="page-fade" mode="out-in"><component :is="Component" /></Transition></RouterView></AppShell><ToastHost /></template>