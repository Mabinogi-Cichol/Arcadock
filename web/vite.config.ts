import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
declare const process: { env: Record<string, string | undefined> }
export default defineConfig({ plugins: [vue()], server: { proxy: { '/api': { target: process.env.VITE_API_TARGET || 'http://127.0.0.1:8080', changeOrigin: true } } }, build: { outDir: 'dist', emptyOutDir: true } })