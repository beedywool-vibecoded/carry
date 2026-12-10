<script setup lang="ts">
// The Nextcloud server's address, before its own sign-in page opens in the browser (Login Flow v2).
import { computed, ref, watch } from 'vue';
import M3Dialog from '@beedywool/kit/components/M3Dialog.vue';
import { serverAddress } from '@/lib/words';

const open = defineModel<boolean>({ required: true });
const props = defineProps<{ action?: string }>();
const emit = defineEmits<{ submit: [server: string] }>();

const value = ref('');
const tried = ref(false);
const server = computed(() => serverAddress(value.value));
watch(open, (o) => {
    if (o) {
        value.value = '';
        tried.value = false;
    }
});

function submit() {
    tried.value = true;
    if (!server.value) return;
    open.value = false;
    emit('submit', server.value);
}
</script>

<template>
    <M3Dialog v-model="open" title="Connect Nextcloud">
        <form class="form" @submit.prevent="submit">
            <label class="tf">
                <span class="lbl">Server address</span>
                <input
                    v-model="value"
                    type="url"
                    inputmode="url"
                    autocomplete="url"
                    placeholder="cloud.example.com"
                    enterkeyhint="go"
                    autofocus
                />
            </label>
            <p v-if="tried && !server" class="err small" role="alert">Enter your Nextcloud's address.</p>
            <p v-else class="muted small">Its sign-in page opens next.</p>
        </form>
        <template #actions>
            <button type="button" class="btn btn-text st" @click="open = false">Cancel</button>
            <button type="button" class="btn btn-filled st" @click="submit">{{ props.action ?? 'Connect' }}</button>
        </template>
    </M3Dialog>
</template>

<style scoped>
.form {
    display: flex;
    flex-direction: column;
    gap: 8px;
}
.form p {
    margin: 0;
}
.err {
    color: var(--error);
}
</style>
