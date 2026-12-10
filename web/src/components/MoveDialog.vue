<script setup lang="ts">
// Move to another storage: everything (games, versions, the library) is copied to the other one, which
// is then used; the old copy stays where it was. Nextcloud needs its address first. While copying, the
// dialog can't be closed and shows the progress.
import { computed, ref, watch } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import M3Dialog from '@beedywool/kit/components/M3Dialog.vue';
import ProgressBar from '@beedywool/kit/components/ProgressBar.vue';
import M3Reveal from '@beedywool/kit/components/M3Reveal.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { STORAGE_NAMES, serverAddress } from '@/lib/words';
import type { StorageKind } from '@/lib/bridge';

const open = defineModel<boolean>({ required: true });
const from = computed<StorageKind>(() => state.status?.storage?.kind ?? 'drive');
const to = computed<StorageKind>(() => (from.value === 'drive' ? 'nextcloud' : 'drive'));
const server = ref('');
const tried = ref(false);
const moving = ref(false);
watch(open, (o) => {
    if (o) {
        server.value = '';
        tried.value = false;
    }
});
const address = computed(() => serverAddress(server.value));

async function move() {
    tried.value = true;
    if (to.value === 'nextcloud' && !address.value) return;
    moving.value = true;
    const r = await act(
        () => carry.moveStorage({ to: to.value, server: address.value ?? undefined }),
        `Moved to ${STORAGE_NAMES[to.value]}.`
    );
    moving.value = false;
    if (r) open.value = false;
}
</script>

<template>
    <M3Dialog v-model="open" :title="`Move to ${STORAGE_NAMES[to]}`" :no-close="moving">
        <div class="body">
            <p>
                Your folders and their versions are copied to {{ STORAGE_NAMES[to] }}. The copy on
                {{ STORAGE_NAMES[from] }} stays.
            </p>
            <template v-if="to === 'nextcloud'">
                <label class="tf">
                    <span class="lbl">Server address</span>
                    <input
                        v-model="server"
                        type="url"
                        inputmode="url"
                        placeholder="cloud.example.com"
                        :disabled="moving"
                    />
                </label>
                <p v-if="tried && !address" class="err small" role="alert">Enter your Nextcloud's address.</p>
            </template>
            <p class="muted small"><Icon name="devices" :size="16" /> Your other devices ask to connect it.</p>
            <M3Reveal :show="moving">
                <ProgressBar
                    :value="state.progress ? state.progress.done : null"
                    :max="state.progress?.total || 1"
                    :label="state.progress?.label ?? 'Signing in'"
                />
                <p class="muted small status">{{ state.progress?.label ?? 'Finish signing in, in your browser.' }}</p>
            </M3Reveal>
        </div>
        <template #actions>
            <button type="button" class="btn btn-text st" :disabled="moving" @click="open = false">Cancel</button>
            <button type="button" class="btn btn-filled st" :disabled="moving" @click="move">Move</button>
        </template>
    </M3Dialog>
</template>

<style scoped>
.body {
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.body p {
    margin: 0;
}
.err {
    color: var(--error);
}
.status {
    padding-top: 8px;
}
.small :deep(.icon) {
    vertical-align: -3px;
}
</style>
