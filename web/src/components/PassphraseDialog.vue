<script setup lang="ts">
// A folder's passphrase (docs/options.md §7), in one of three ways: `set` (encrypting: typed twice,
// with the one warning that matters), `change` (the old one, then the new one twice) or `unlock`
// (another device: typed once). `run` does the call; the dialog closes when it says it worked.
import { computed, ref, watch } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import M3Dialog from '@beedywool/kit/components/M3Dialog.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';

const open = defineModel<boolean>({ required: true });
const props = defineProps<{
    mode: 'set' | 'change' | 'unlock';
    name: string;
    run: (o: { old: string; passphrase: string }) => Promise<boolean>;
}>();

const MIN = 8;
const old = ref('');
const pass = ref('');
const again = ref('');
const busy = ref(false);
watch(open, (v) => {
    if (v) [old.value, pass.value, again.value, busy.value] = ['', '', '', false];
});

const title = computed(
    () => ({ set: `Encrypt ${props.name}`, change: 'Change passphrase', unlock: `Unlock ${props.name}` })[props.mode]
);
const twice = computed(() => props.mode !== 'unlock');
const short = computed(() => twice.value && pass.value.length > 0 && pass.value.length < MIN);
const differs = computed(() => twice.value && again.value.length > 0 && again.value !== pass.value);
const ready = computed(() => {
    if (props.mode === 'unlock') return pass.value.length > 0;
    if (props.mode === 'change' && !old.value) return false;
    return pass.value.length >= MIN && again.value === pass.value;
});

async function submit() {
    if (!ready.value || busy.value) return;
    busy.value = true;
    const ok = await props.run({ old: old.value, passphrase: pass.value });
    busy.value = false;
    if (ok) open.value = false;
}
const action = computed(() => ({ set: 'Encrypt', change: 'Change', unlock: 'Unlock' })[props.mode]);
</script>

<template>
    <M3Dialog v-model="open" :title="title">
        <form class="form" @submit.prevent="submit">
            <p v-if="mode === 'unlock'" class="muted">Type the passphrase it was encrypted with.</p>
            <label v-if="mode === 'change'" class="tf">
                <span class="lbl">Current passphrase</span>
                <input v-model="old" type="password" autocomplete="current-password" autofocus />
            </label>
            <label class="tf" :class="{ invalid: short }">
                <span class="lbl">{{ mode === 'change' ? 'New passphrase' : 'Passphrase' }}</span>
                <input
                    v-model="pass"
                    type="password"
                    :autocomplete="mode === 'unlock' ? 'current-password' : 'new-password'"
                    :autofocus="mode !== 'change'"
                    :enterkeyhint="twice ? 'next' : 'done'"
                />
                <span v-if="short" class="hint">At least {{ MIN }} characters.</span>
            </label>
            <label v-if="twice" class="tf" :class="{ invalid: differs }">
                <span class="lbl">Again</span>
                <input v-model="again" type="password" autocomplete="new-password" enterkeyhint="done" />
                <span v-if="differs" class="hint">Not the same.</span>
            </label>
            <p v-if="twice" class="warn small">
                <Icon name="alert" :size="18" />
                <span>If you forget it, nobody can open these files. Not even Carry.</span>
            </p>
            <!-- Enter submits -->
            <button type="submit" hidden />
        </form>
        <template #actions>
            <button type="button" class="btn btn-text st" @click="open = false">Cancel</button>
            <button type="button" class="btn btn-filled st" :disabled="!ready || busy" @click="submit">
                <ShapeLoader v-if="busy" small :label="action" />{{ action }}
            </button>
        </template>
    </M3Dialog>
</template>

<style scoped>
.form {
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.form p {
    margin: 0;
}
.tf.invalid {
    border-bottom-color: var(--error);
}
.tf.invalid .hint {
    color: var(--error);
}
.warn {
    display: flex;
    gap: 8px;
    align-items: flex-start;
    color: var(--on-sv);
}
</style>
