<script setup lang="ts">
// Root: the shell with the current page once the native side's status is read, confirmations and the
// snackbar. No sign-in: the storage's own sign-in happens in the browser (ConnectCard).
import { computed, onMounted } from 'vue';
import { useRoute } from 'vue-router';
import { App as CapApp } from '@capacitor/app';
import { pageLeft } from '@beedywool/kit/lib/pageLeave';
import AppShell from '@beedywool/kit/components/AppShell.vue';
import AppSnackbar from '@beedywool/kit/components/AppSnackbar.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import ConfirmDialog from '@beedywool/kit/components/ConfirmDialog.vue';
import { pageKey as keyOf } from '@beedywool/kit/lib/settingsTabs';
import { NAV } from './app';
import { refresh, start, state } from './lib/state';
import { shell } from './lib/native';

const route = useRoute();
const pageKey = computed(() => keyOf(route));

onMounted(() => {
    void start();
    // Back from Android's settings (file access, battery) or the browser's sign-in: read the status again
    if (shell === 'android') void CapApp.addListener('resume', () => void refresh()).catch(() => {});
    else window.addEventListener('focus', () => void refresh());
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
