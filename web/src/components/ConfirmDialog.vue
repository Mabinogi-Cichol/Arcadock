<script setup lang="ts">
import BaseModal from './BaseModal.vue'

withDefaults(defineProps<{
  label: string
  title: string
  busy: boolean
  error: string
  confirmText?: string
  danger?: boolean
}>(), { confirmText: '确认删除', danger: true })
const emit = defineEmits<{ close: []; confirm: [] }>()
</script>

<template>
  <BaseModal :aria-label="label" @close="!busy && emit('close')">
    <h2>{{ title }}</h2>
    <p><slot /></p>
    <p v-if="error" class="error" role="alert">{{ error }}</p>
    <div class="actions end">
      <button type="button" :disabled="busy" @click="emit('close')">取消</button>
      <button type="button" :class="danger ? 'danger-button' : 'primary'" :disabled="busy" @click="emit('confirm')">
        {{ confirmText }}
      </button>
    </div>
  </BaseModal>
</template>
