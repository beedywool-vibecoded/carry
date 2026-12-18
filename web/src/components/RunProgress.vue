<script setup lang="ts">
// The run of one sync going on: a bar, "42 of 289 files · 15% · about 3 min left", and Pause. Shown
// on its card and its page while its run sends or brings 10 files or more.
import { computed } from 'vue';
import ProgressBar from '@beedywool/kit/components/ProgressBar.vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { progressText, timeLeft } from '@/lib/words';

const props = defineProps<{ id: string }>();
const p = computed(() => (state.progress?.id === props.id ? state.progress : null));
const text = computed(() => {
    const x = p.value;
    if (!x) return '';
    const since = state.since?.id === props.id ? state.since : null;
    return progressText(x.done, x.total, since ? timeLeft(since, x.done, x.total, Date.now()) : null);
});
const pause = () => void act(() => carry.pauseSync({ id: props.id }), 'Paused after this file.');
</script>

<template>
    <div v-if="p" class="run">
        <ProgressBar :value="p.done" :max="p.total" :label="p.label" />
        <div class="row">
            <span class="muted small grow">{{ text }}</span>
            <button type="button" class="btn btn-text st" @click.prevent.stop="pause">
                <Icon name="pause" :size="18" />
                Pause
            </button>
        </div>
    </div>
</template>

<style scoped>
.run {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 6px 0 2px;
}
.row {
    display: flex;
    align-items: center;
    gap: 8px;
}
.grow {
    flex: 1 1 auto;
    min-width: 0;
}
</style>
