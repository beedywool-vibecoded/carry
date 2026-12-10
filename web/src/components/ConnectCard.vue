<script setup lang="ts">
// The first thing Carry asks: where your files meet. Google Drive or Nextcloud, the same on every
// device. While the browser's sign-in is open, the pressed button waits with a loader.
import { ref } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import AppMark from '@beedywool/kit/components/AppMark.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import ServerDialog from './ServerDialog.vue';
import { act } from '@/lib/state';
import { carry } from '@/lib/native';
import type { StorageKind } from '@/lib/bridge';

const busy = ref<StorageKind | null>(null);
const serverOpen = ref(false);

async function drive() {
    busy.value = 'drive';
    await act(() => carry.connectDrive(), 'Google Drive connected.');
    busy.value = null;
}
async function nextcloud(server: string) {
    busy.value = 'nextcloud';
    await act(() => carry.connectNextcloud({ server }), 'Nextcloud connected.');
    busy.value = null;
}
</script>

<template>
    <section class="card empty connect">
        <AppMark :size="72" />
        <h2>Your files, on every device</h2>
        <p class="muted">Pick where they meet. Use the same one on all your devices.</p>
        <div class="choices">
            <button type="button" class="btn btn-filled btn-lg st" :disabled="busy !== null" @click="drive">
                <ShapeLoader v-if="busy === 'drive'" small label="Connecting" /><Icon v-else name="drive" :size="18" />
                Google Drive
            </button>
            <button type="button" class="btn btn-tonal btn-lg st" :disabled="busy !== null" @click="serverOpen = true">
                <ShapeLoader v-if="busy === 'nextcloud'" small label="Connecting" /><Icon
                    v-else
                    name="nextcloud"
                    :size="18"
                />
                Nextcloud
            </button>
        </div>
        <p class="muted small hint" :class="{ on: busy }" aria-live="polite">
            {{ busy ? 'Finish signing in, in your browser.' : 'Carry only sees its own folder.' }}
        </p>
        <ServerDialog v-model="serverOpen" @submit="nextcloud" />
    </section>
</template>

<style scoped>
.choices {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 8px;
}
.hint {
    transition: color 200ms var(--ease);
}
.hint.on {
    color: var(--primary);
}
</style>
