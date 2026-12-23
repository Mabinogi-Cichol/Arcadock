<script setup lang="ts">
import { computed } from 'vue'
import { useRoute } from 'vue-router'
import ConsoleLibraries from '../components/console/ConsoleLibraries.vue'
import ConsoleOverview from '../components/console/ConsoleOverview.vue'
import ConsolePlugins from '../components/console/ConsolePlugins.vue'
import ConsoleSettings from '../components/console/ConsoleSettings.vue'
import ConsoleUsers from '../components/console/ConsoleUsers.vue'

const route = useRoute()
const section = computed(() => {
  switch (route.query.tab) {
    case 'libraries': return ConsoleLibraries
    case 'users': return ConsoleUsers
    case 'plugins': return ConsolePlugins
    case 'settings': return ConsoleSettings
    default: return ConsoleOverview
  }
})
</script>

<template>
  <div class="page console-page">
    <KeepAlive>
      <component :is="section" />
    </KeepAlive>
  </div>
</template>
