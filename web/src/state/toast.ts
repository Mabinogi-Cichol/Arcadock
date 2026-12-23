import { ref } from 'vue'

export const toasts = ref<{ id: number; text: string }[]>([])
let nextId = 0

export function toast(text: string) {
  const id = ++nextId
  toasts.value.push({ id, text })
  setTimeout(() => {
    toasts.value = toasts.value.filter(item => item.id !== id)
  }, 4000)
}
