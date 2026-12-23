<script setup lang="ts">
defineProps<{ name: string }>()
</script>

<template>
  <svg
    class="fluent-icon"
    viewBox="0 0 20 20"
    fill="none"
    stroke="currentColor"
    stroke-width="1.5"
    stroke-linecap="round"
    stroke-linejoin="round"
    aria-hidden="true"
  >
    <template v-if="name === 'brand'">
      <path d="M10 2 17 10 10 18 3 10Z" />
      <path d="m7 10 3-3 3 3-3 3Z" />
    </template>
    <template v-else-if="name === 'all'">
      <rect x="3" y="3" width="6" height="6" rx="1" />
      <rect x="11" y="3" width="6" height="6" rx="1" />
      <rect x="3" y="11" width="6" height="6" rx="1" />
      <rect x="11" y="11" width="6" height="6" rx="1" />
    </template>
    <template v-else-if="name === 'library'">
      <path d="M3 4h14v12H3zM6 4v12M8 7h6" />
    </template>
    <template v-else-if="name === 'settings'">
      <path
        d="m8.3 2-.4 1.8-1.4.6-1.6-1-1.5 1.5 1 1.6-.6 1.4L2 8.3v3.4l1.8.4.6 1.4-1 1.6 1.5 1.5 1.6-1 1.4.6.4 1.8h3.4l.4-1.8 1.4-.6 1.6 1 1.5-1.5-1-1.6.6-1.4 1.8-.4V8.3l-1.8-.4-.6-1.4 1-1.6-1.5-1.5-1.6 1-1.4-.6L11.7 2Z"
      />
      <circle cx="10" cy="10" r="2.5" />
    </template>
    <template v-else-if="name === 'users'">
      <circle cx="7.5" cy="7" r="2.8" />
      <path d="M2.5 16.5a5 5 0 0 1 10 0" />
      <circle cx="13.8" cy="7.5" r="2.2" />
      <path d="M13.5 12.2a4.3 4.3 0 0 1 4 4.3" />
    </template>
    <template v-else-if="name === 'key'">
      <circle cx="7" cy="10" r="3.5" />
      <path d="M10.5 10H17.5M14.5 10v3M17 10v2" />
    </template>
    <template v-else-if="name === 'logout'">
      <path d="M7.5 3H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h3.5" />
      <path d="M13 6.5 16.5 10 13 13.5" />
      <path d="M16.5 10H7.5" />
    </template>
    <path
      v-else-if="name === 'dashboard'"
      d="M3 15a7 7 0 1 1 14 0M5 15h10M10 13l3-4M10 4v1M5 7l1 1m9-1-1 1"
    />
    <path
      v-else-if="name === 'folder'"
      d="M2.5 5a1 1 0 0 1 1-1H8l2 2h6.5a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1Z"
    />
    <path v-else-if="name === 'trash'" d="M4 5h12M8 3h4M6 5l1 12h6l1-12M9 8v6m2-6v6" />
    <path v-else-if="name === 'edit'" d="m4 13-1 4 4-1 9-9-3-3Zm8-8 3 3" />
    <path v-else-if="name === 'lock'" d="M5 9h10v8H5zM7 9V6a3 3 0 0 1 6 0v3" />
    <path v-else-if="name === 'unlock'" d="M5 9h10v8H5zM7 9V6a3 3 0 0 1 6 0" />
    <path v-else-if="name === 'alert'" d="M10 2 18 17H2ZM10 7v4m0 3h.01" />
    <path v-else-if="name === 'server'" d="M3 3h14v6H3zm0 8h14v6H3zm3-5h.01M6 14h.01" />
    <template v-else-if="name === 'check-circle'">
      <circle cx="10" cy="10" r="7" />
      <path d="m6.5 10 2.5 2.5 4.5-5" />
    </template>
    <path v-else-if="name === 'chevron-right'" d="m8 4 6 6-6 6" />
    <path v-else-if="name === 'chevron-up'" d="m5 12.5 5-5 5 5" />
    <path v-else-if="name === 'wand'" d="m3 15 9-9 2 2-9 9Zm7-7 2 2m3-8v4m-2-2h4m0 7v4m-2-2h4" />
    <path v-else-if="name === 'chevron-down'" d="m5 7.5 5 5 5-5" />
    <template v-else-if="name === 'sun'">
      <circle cx="10" cy="10" r="3.5" />
      <path
        d="M10 2v2m0 12v2M2 10h2m12 0h2M4.3 4.3l1.4 1.4m8.6 8.6 1.4 1.4m0-11.4-1.4 1.4m-8.6 8.6-1.4 1.4"
      />
    </template>
    <path v-else-if="name === 'moon'" d="M16.5 12.4A7 7 0 0 1 7.6 3.5a7 7 0 1 0 8.9 8.9Z" />
    <template v-else-if="name === 'monitor'">
      <rect x="2.5" y="3.5" width="15" height="10.5" rx="1.5" />
      <path d="M7 17h6M10 14v3" />
    </template>
    <template v-else-if="name === 'search'">
      <circle cx="8.5" cy="8.5" r="5.5" />
      <path d="m12.5 12.5 4 4" />
    </template>
    <path v-else-if="name === 'close'" d="m5 5 10 10M15 5 5 15" />
    <path v-else-if="name === 'download'" d="M10 3v9m-3-3 3 3 3-3M4 14v3h12v-3" />
    <template v-else-if="name === 'gamepad'">
      <path d="M6 7h8c2 0 3 2 3.5 5s-1 4-2.5 2.5L13 13H7l-2 1.5C3.5 16 2 15 2.5 12S4 7 6 7Z" />
      <path d="M6 9v3M4.5 10.5h3M13.5 10h.01M15 11.5h.01" />
    </template>
    <path v-else-if="name === 'more'" d="M4 10h.01M10 10h.01M16 10h.01" stroke-width="2.5" />
    <path
      v-else-if="name === 'refresh'"
      d="M16 7a6.5 6.5 0 0 0-11-2L3 7m0-4v4h4m-3 6a6.5 6.5 0 0 0 11 2l2-2m0 4v-4h-4"
    />
    <path v-else-if="name === 'check'" d="m4 10 4 4 8-8" />
    <path v-else-if="name === 'back'" d="m9 4-6 6 6 6M3 10h14" />
    <path v-else-if="name === 'plus'" d="M10 4v12M4 10h12" />
    <template v-else-if="name === 'copy'">
      <rect x="6" y="6" width="10" height="11" rx="1" />
      <path d="M13 6V3H4a1 1 0 0 0-1 1v10h3" />
    </template>
    <template v-else-if="name === 'home'">
      <path d="M3 9.5 10 3l7 6.5" />
      <path d="M5 8.5V16a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V8.5" />
      <path d="M8.5 17v-4.5a1.5 1.5 0 0 1 3 0V17" />
    </template>
    <template v-else-if="name === 'image'">
      <rect x="3" y="4" width="14" height="12" rx="1.5" />
      <circle cx="7.5" cy="8.2" r="1.3" />
      <path d="m4 14 3.5-3.5 2.7 2.7 2.3-2.3L16 14.5" />
    </template>
    <template v-else-if="name === 'upload'">
      <path d="M10 13V4m-3 3 3-3 3 3" />
      <path d="M4 13.5v2.5a1 1 0 0 0 1 1h10a1 1 0 0 0 1-1v-2.5" />
    </template>
    <template v-else-if="name === 'poster-view'">
      <rect x="3" y="3" width="5.5" height="14" rx="1" />
      <rect x="11.5" y="3" width="5.5" height="14" rx="1" />
    </template>
    <template v-else-if="name === 'wide-view'">
      <rect x="3" y="4" width="14" height="5" rx="1" />
      <rect x="3" y="11" width="14" height="5" rx="1" />
    </template>
    <template v-else-if="name === 'list-view'">
      <path d="M3 5h1.5M7 5h10M3 10h1.5M7 10h10M3 15h1.5M7 15h10" />
    </template>
    <path v-else-if="name === 'chevron-left'" d="m12 4-6 6 6 6" />
    <template v-else-if="name === 'sort-asc'">
      <path d="M6 16V4m-2.5 2.5L6 4l2.5 2.5" />
      <path d="M12 14h5M12 10h3.5M12 6h2" />
    </template>
    <template v-else-if="name === 'sort-desc'">
      <path d="M6 4v12m-2.5-2.5L6 16l2.5-2.5" />
      <path d="M12 6h5M12 10h3.5M12 14h2" />
    </template>
    <template v-else-if="name === 'external'">
      <path d="M11 3h6v6" />
      <path d="M9.5 10.5 17 3" />
      <path d="M16 11.5V16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h4.5" />
    </template>
    <path
      v-else-if="name === 'puzzle'"
      d="M7 4a2 2 0 1 1 4 0h3a1 1 0 0 1 1 1v3a2 2 0 1 1 0 4v3a1 1 0 0 1-1 1h-3a2 2 0 1 0-4 0H5a1 1 0 0 1-1-1v-3a2 2 0 1 1 0-4V5a1 1 0 0 1 1-1Z"
    />
  </svg>
</template>
