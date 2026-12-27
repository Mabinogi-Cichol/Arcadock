import { onScopeDispose, shallowRef, watch } from 'vue'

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

  function removeListeners() {
    document.removeEventListener('pointerdown', pointerDown)
    document.removeEventListener('keydown', keyDown)
  }

  watch(() => openMenu.value !== null, visible => {
    if (visible) {
      document.addEventListener('pointerdown', pointerDown)
      document.addEventListener('keydown', keyDown)
    } else {
      removeListeners()
    }
  }, { flush: 'sync' })
  onScopeDispose(removeListeners)
  return { openMenu, close, toggle }
}
