<script setup lang="ts">
// The centred card the public account pages share (log in, reset, register, verify).
defineProps<{ title: string }>()
</script>

<template>
  <div class="auth">
    <div class="card auth__card">
      <h1>{{ title }}</h1>
      <slot />
    </div>
  </div>
</template>

<style scoped>
.auth {
  min-height: 100vh;
  display: grid;
  place-items: center;
  padding: 1rem;
}
.auth__card {
  width: min(400px, 100%);
}
</style>
