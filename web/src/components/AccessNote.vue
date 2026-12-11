<script setup lang="ts">
// A missing permission that stops syncing (Android): one line and the button that opens the right
// system screen. Back in Carry, App.vue reads the status again.
import { computed } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import type { Access } from '@/lib/bridge';
import { carry } from '@/lib/native';

const props = defineProps<{ kind: keyof Access }>();
const TEXT: Record<keyof Access, { icon: 'folderOpen' | 'bell' | 'battery' | 'game'; title: string; hint: string }> = {
    files: {
        icon: 'folderOpen',
        title: 'Carry needs access to your files.',
        hint: 'Turn on Carry in the list that opens.',
    },
    notifications: {
        icon: 'bell',
        title: 'Carry needs notifications.',
        hint: 'To watch your folders in the background.',
    },
    battery: { icon: 'battery', title: 'Battery saving stops Carry.', hint: 'Let it run in the background.' },
    usage: {
        icon: 'game',
        title: 'Carry needs usage access.',
        hint: 'To wait while a game is open.',
    },
};
const t = computed(() => TEXT[props.kind]);
</script>

<template>
    <section class="card note-card">
        <Icon :name="t.icon" />
        <div class="grow">
            <div>{{ t.title }}</div>
            <div class="small">{{ t.hint }}</div>
        </div>
        <button type="button" class="btn btn-filled st" @click="carry.requestAccess({ kind: props.kind })">
            Allow
        </button>
    </section>
</template>
