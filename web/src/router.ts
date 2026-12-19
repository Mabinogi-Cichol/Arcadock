import { createRouter, createWebHistory } from 'vue-router'
import LibraryView from './views/LibraryView.vue'
import GameDetailView from './views/GameDetailView.vue'
import ConsoleView from './views/ConsoleView.vue'
import NotFoundView from './views/NotFoundView.vue'
export default createRouter({ history: createWebHistory(), routes: [
  { path: '/', component: LibraryView },
  { path: '/games/:id', component: GameDetailView },
  { path: '/console', component: ConsoleView },
  { path: '/ops', redirect: '/console' },
  { path: '/:pathMatch(.*)*', component: NotFoundView }
] })
