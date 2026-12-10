<script setup lang="ts">
// Another device moved the library to another storage: syncing stops here until that one is connected.
import { computed, ref } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import ServerDialog from './ServerDialog.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { STORAGE_NAMES } from '@/lib/words';

const to = computed(() => state.status?.moved ?? 'drive');
const busy = ref(false);
const serverOpen = ref(false);

async function connect(server?: string) {
    busy.value = true;
    await act(
        () => (to.value === 'drive' ? carry.connectDrive() : carry.connectNextcloud({ server: server ?? '' })),
        `${STORAGE_NAMES[to.value]} connected.`
    );
    busy.value = false;
}
</script>

<template>
    <section class="card note-card">
        <Icon name="move" />
        <div class="grow">
            <div>Carry moved to {{ STORAGE_NAMES[to] }}.</div>
            <div class="small">Connect it to keep syncing.</div>
        </div>
        <button
            type="button"
            class="btn btn-filled st"
            :disabled="busy"
            @click="to === 'drive' ? connect() : (serverOpen = true)"
        >
            <ShapeLoader v-if="busy" small label="Connecting" /> Connect
        </button>
        <ServerDialog v-model="serverOpen" @submit="connect" />
    </section>
</template>
