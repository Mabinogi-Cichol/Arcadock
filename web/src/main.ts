import { createApp } from 'vue'
import App from './App.vue'
import router from './router'
import './styles/tokens.css'
import './styles/materials.css'
import './styles/motion.css'
import './styles/fluent.css'
createApp(App).use(router).mount('#app')