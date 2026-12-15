import { createRouter, createWebHistory } from 'vue-router'
import LibraryView from './views/LibraryView.vue'
import GameDetailView from './views/GameDetailView.vue'
import OpsView from './views/OpsView.vue'
export default createRouter({ history: createWebHistory(), routes: [{ path: '/', component: LibraryView }, { path: '/games/:id', component: GameDetailView }, { path: '/ops', component: OpsView }] })