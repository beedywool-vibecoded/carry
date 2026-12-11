<script setup lang="ts">
// Root: the shell with the current page once the native side's status is read, confirmations and the
// snackbar. No sign-in: the storage's own sign-in happens in the browser (ConnectCard).
import { computed, onMounted } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import { App as CapApp } from '@capacitor/app';
import { pageLeft } from '@beedywool/kit/lib/pageLeave';
import AppShell from '@beedywool/kit/components/AppShell.vue';
import AppSnackbar from '@beedywool/kit/components/AppSnackbar.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import ConfirmDialog from '@beedywool/kit/components/ConfirmDialog.vue';
import { pageKey as keyOf } from '@beedywool/kit/lib/settingsTabs';
import { NAV } from './app';
import { refresh, start, state } from './lib/state';
import { carry, shell } from './lib/native';

const opened = () => void carry.opened().catch(() => {});

const route = useRoute();
const router = useRouter();
// A notification, the widget or the tile opened Carry on a page (Android)
carry.onOpen((path) => void router.push(path));
const pageKey = computed(() => keyOf(route));

onMounted(() => {
    void start().then(opened);
    // Back in front (from another app, Android's settings, the browser's sign-in): read the status
    // again, and let the native side catch up with the other devices (sync.md, "When a device syncs")
    const back = () => void refresh().then(opened);
    if (shell === 'android') void CapApp.addListener('resume', back).catch(() => {});
    else window.addEventListener('focus', back);
});
</script>

<template>
    <div v-if="!state.loaded || !state.status" class="boot"><ShapeLoader /></div>
    <AppShell v-else :nav="NAV">
        <RouterView v-slot="{ Component }">
            <Transition name="page" mode="out-in" @after-leave="pageLeft">
                <component :is="Component" :key="pageKey" />
            </Transition>
        </RouterView>
    </AppShell>
    <ConfirmDialog />
    <AppSnackbar />
</template>

<style scoped>
.boot {
    min-height: 100vh;
    display: grid;
    place-items: center;
}
</style>
