<script setup lang="ts">
defineProps<{ size: number }>();
</script>

<template>
  <img class="logo" src="/ionhamchat.svg" :width="size" :height="size" alt="" draggable="false" />
</template>

<style scoped>
.logo { display: block; }
</style>
