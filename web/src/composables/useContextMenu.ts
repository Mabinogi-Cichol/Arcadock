import { onMounted, onUnmounted, shallowRef } from 'vue'

export function useContextMenu<T>(contains: (target: Element) => boolean) {
  const openMenu = shallowRef<T | null>(null)
  const close = () => { openMenu.value = null }
  const toggle = (id: T) => { openMenu.value = openMenu.value === id ? null : id }

  function pointerDown(event: PointerEvent) {
    if (openMenu.value !== null && event.target instanceof Element && !contains(event.target)) close()
  }

  function keyDown(event: KeyboardEvent) {
    if (event.key === 'Escape') close()
  }

  onMounted(() => {
    document.addEventListener('pointerdown', pointerDown)
    document.addEventListener('keydown', keyDown)
  })
  onUnmounted(() => {
    document.removeEventListener('pointerdown', pointerDown)
    document.removeEventListener('keydown', keyDown)
  })
  return { openMenu, close, toggle }
}
