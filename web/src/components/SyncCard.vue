<script setup lang="ts">
// One folder on Home: its icon and name, how it is doing (synced when, syncing, an error written for
// people), its folder here and the other devices it is on. The whole card opens its page.
import { computed } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import { ago, formatBytes } from '@beedywool/kit/lib/format';
import RunProgress from '@/components/RunProgress.vue';
import { iconOf } from '@/lib/presets';
import { folderText, stateText } from '@/lib/words';
import type { SyncInfo } from '@/lib/bridge';

const props = defineProps<{ sync: SyncInfo }>();
const x = computed(() => props.sync);
const line = computed(() => stateText(x.value, ago));
const size = computed(() => `${x.value.files} ${x.value.files === 1 ? 'file' : 'files'}, ${formatBytes(x.value.size)}`);
</script>

<template>
    <RouterLink :to="`/sync/${x.id}`" class="card sync-card st">
        <div class="card-head">
            <Icon :name="iconOf(x.preset)" />
            <h2>{{ x.name }}</h2>
            <ShapeLoader v-if="x.state === 'syncing'" small label="Syncing" class="end" />
            <Icon v-else-if="x.state === 'error'" name="error" class="end bad" />
            <Icon v-else-if="x.locked" v-tip="'Locked'" name="lock" class="end muted" />
            <Icon v-else-if="x.encrypted" v-tip="'Encrypted'" name="lock" :size="18" class="end muted" />
            <Icon v-else-if="x.mode === 'send'" v-tip="'Send only'" name="upload" :size="18" class="end muted" />
        </div>
        <div :class="x.state === 'error' ? 'bad' : ''">{{ line }}</div>
        <RunProgress v-if="x.state === 'syncing'" :id="x.id" />
        <div class="muted small path">{{ folderText(x.folder) }}</div>
        <div class="muted small">
            {{ size }}<template v-if="x.devices.length"> · also on {{ x.devices.join(', ') }}</template>
        </div>
    </RouterLink>
</template>

<style scoped>
.sync-card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    color: inherit;
    text-decoration: none;
    position: relative;
    overflow: hidden;
}
.sync-card > .card-head {
    margin-bottom: 8px;
}
.card-head h2 {
    flex: 1 1 auto;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.end {
    flex: none;
}
.bad {
    color: var(--error);
}
.path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
</style>
