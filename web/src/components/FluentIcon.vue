<script setup lang="ts">
defineProps<{ name: string }>()
</script>

<template>
  <svg class="fluent-icon" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
    <template v-if="name === 'brand'"><path d="M10 2 17 10 10 18 3 10Z"/><path d="m7 10 3-3 3 3-3 3Z"/></template>
    <template v-else-if="name === 'all'"><rect x="3" y="3" width="6" height="6" rx="1"/><rect x="11" y="3" width="6" height="6" rx="1"/><rect x="3" y="11" width="6" height="6" rx="1"/><rect x="11" y="11" width="6" height="6" rx="1"/></template>
    <template v-else-if="name === 'library'"><path d="M3 4h14v12H3zM6 4v12M8 7h6"/></template>
    <template v-else-if="name === 'settings'"><circle cx="10" cy="10" r="3"/><path d="M10 2v2M10 16v2M2 10h2M16 10h2M4.3 4.3l1.4 1.4m8.6 8.6 1.4 1.4m0-11.4-1.4 1.4m-8.6 8.6-1.4 1.4"/></template>
    <template v-else-if="name === 'sun'"><circle cx="10" cy="10" r="3.5"/><path d="M10 2v2m0 12v2M2 10h2m12 0h2M4.3 4.3l1.4 1.4m8.6 8.6 1.4 1.4m0-11.4-1.4 1.4m-8.6 8.6-1.4 1.4"/></template>
    <path v-else-if="name === 'moon'" d="M16.5 12.4A7 7 0 0 1 7.6 3.5a7 7 0 1 0 8.9 8.9Z"/>
    <template v-else-if="name === 'search'"><circle cx="8.5" cy="8.5" r="5.5"/><path d="m12.5 12.5 4 4"/></template>
    <path v-else-if="name === 'close'" d="m5 5 10 10M15 5 5 15"/>
    <path v-else-if="name === 'download'" d="M10 3v9m-3-3 3 3 3-3M4 14v3h12v-3"/>
    <template v-else-if="name === 'gamepad'"><path d="M6 7h8c2 0 3 2 3.5 5s-1 4-2.5 2.5L13 13H7l-2 1.5C3.5 16 2 15 2.5 12S4 7 6 7Z"/><path d="M6 9v3M4.5 10.5h3M13.5 10h.01M15 11.5h.01"/></template>
    <path v-else-if="name === 'more'" d="M4 10h.01M10 10h.01M16 10h.01" stroke-width="2.5"/>
    <path v-else-if="name === 'refresh'" d="M16 7a6.5 6.5 0 0 0-11-2L3 7m0-4v4h4m-3 6a6.5 6.5 0 0 0 11 2l2-2m0 4v-4h-4"/>
    <path v-else-if="name === 'check'" d="m4 10 4 4 8-8"/>
    <path v-else-if="name === 'back'" d="m9 4-6 6 6 6M3 10h14"/>
    <path v-else-if="name === 'plus'" d="M10 4v12M4 10h12"/>
    <template v-else-if="name === 'copy'"><rect x="6" y="6" width="10" height="11" rx="1"/><path d="M13 6V3H4a1 1 0 0 0-1 1v10h3"/></template>
  </svg>
</template>
