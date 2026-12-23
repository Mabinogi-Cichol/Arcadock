<script setup lang="ts">
import { onActivated, onBeforeUnmount, onDeactivated, onMounted, ref } from 'vue'

const emit = defineEmits<{ close: [] }>()
const dialog = ref<HTMLDialogElement | null>(null)
let backdropPress = false

function show() {
  if (dialog.value && !dialog.value.open) dialog.value.showModal()
}

function rememberBackdrop(event: PointerEvent) {
  backdropPress = event.target === dialog.value && isBackdrop(event)
}

function isBackdrop(event: MouseEvent) {
  const rect = dialog.value!.getBoundingClientRect()
  return event.clientX < rect.left || event.clientX > rect.right
    || event.clientY < rect.top || event.clientY > rect.bottom
}

onMounted(show)
onActivated(show)
function close() { dialog.value?.close() }

onBeforeUnmount(close)
onDeactivated(close)
</script>

<template>
  <dialog
    ref="dialog"
    class="modal-surface base-modal"
    @cancel.stop.prevent="emit('close')"
    @pointerdown="rememberBackdrop"
    @click.self="backdropPress && isBackdrop($event) && emit('close')"
  >
    <slot />
  </dialog>
</template>

<style scoped>
.base-modal {
  position: fixed;
  inset: 0;
  margin: auto;
  max-width: calc(100vw - 40px);
  color: var(--text-primary);
}
.base-modal::backdrop { background: var(--overlay-bg); }
</style>
