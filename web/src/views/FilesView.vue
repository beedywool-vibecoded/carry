<script setup lang="ts">
// What the storage holds for one folder (docs/options.md §8): now, or in one of its versions. Files
// are grouped by their folder; Save writes one to this device's Downloads/Carry. Works for a folder
// that isn't set up here too, decrypted on the way when it's encrypted (locked: unlock first).
import { computed, ref, watch } from 'vue';
import { useRoute } from 'vue-router';
import Icon from '@beedywool/kit/components/Icon.vue';
import M3Select, { type Option } from '@beedywool/kit/components/M3Select.vue';
import LoadSwap from '@beedywool/kit/components/LoadSwap.vue';
import SkeletonBlock from '@beedywool/kit/components/SkeletonBlock.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import { ago, formatBytes, fullDate } from '@beedywool/kit/lib/format';
import { toast } from '@beedywool/kit/lib/ui';
import { state } from '@/lib/state';
import { carry } from '@/lib/native';
import { STORAGE_NAMES, folderText, REASONS } from '@/lib/words';
import { bridgeError, type StoredFile, type Version } from '@/lib/bridge';

const route = useRoute();
const id = computed(() => String(route.params.id));
const x = computed(() => state.status?.syncs.find((s) => s.id === id.value) ?? null);
const storage = computed(() => (state.status?.storage ? STORAGE_NAMES[state.status.storage.kind] : 'the storage'));

// '' = now; else a version's id
const version = ref('');
const versions = ref<Version[]>([]);
void carry
    .versions({ id: id.value })
    .then((r) => (versions.value = r.versions))
    .catch(() => {});
const choices = computed<Option<string>[]>(() => [
    { value: '', label: 'Now' },
    ...versions.value.map((v) => ({ value: v.id, label: `${ago(v.at)}, ${v.device}`, hint: REASONS[v.reason] })),
]);

const files = ref<StoredFile[] | null>(null);
const failed = ref('');
async function load() {
    failed.value = '';
    try {
        files.value = (await carry.listFiles({ id: id.value, version: version.value || undefined })).items;
    } catch (e) {
        files.value = [];
        failed.value = bridgeError(e).message;
    }
}
watch(
    [id, version],
    () => {
        files.value = null;
        void load();
    },
    { immediate: true }
);

// Grouped by folder, in path order (the native side sorts by path)
const groups = computed(() => {
    const out: { dir: string; items: (StoredFile & { name: string })[] }[] = [];
    for (const f of files.value ?? []) {
        const cut = f.path.lastIndexOf('/');
        const dir = cut < 0 ? '' : f.path.slice(0, cut);
        const last = out[out.length - 1];
        const item = { ...f, name: f.path.slice(cut + 1) };
        if (last && last.dir === dir) last.items.push(item);
        else out.push({ dir, items: [item] });
    }
    return out;
});

const saving = ref<string | null>(null);
async function save(f: StoredFile) {
    saving.value = f.path;
    try {
        const r = await carry.saveFile({ id: id.value, path: f.path, version: version.value || undefined });
        toast(`Saved to ${folderText(r.saved.slice(0, r.saved.lastIndexOf('/')))}.`);
    } catch (e) {
        toast(bridgeError(e).message, true);
    }
    saving.value = null;
}
</script>

<template>
    <div v-if="x" class="page">
        <div class="page-title">
            <RouterLink v-tip="'Back'" :to="`/sync/${x.id}`" class="icon-btn back" aria-label="Back"
                ><Icon name="back"
            /></RouterLink>
            <h1>Files</h1>
            <span class="muted">{{ x.name }} on {{ storage }}</span>
        </div>

        <div class="narrow">
            <M3Select v-model="version" :options="choices" label="Show" />
            <LoadSwap :ready="files !== null">
                <template #skeleton><SkeletonBlock kind="rows" :count="6" /></template>
                <section v-if="failed" class="card note-card">
                    <Icon :name="x.locked ? 'lock' : 'error'" />
                    <div class="grow">{{ failed }}</div>
                </section>
                <p v-else-if="!files?.length" class="muted none">No files here.</p>
                <div v-else class="groups">
                    <section v-for="g in groups" :key="g.dir" class="card">
                        <div class="sec-label">
                            <Icon name="folder" :size="18" /> {{ g.dir ? g.dir.split('/').join(' › ') : x.name }}
                        </div>
                        <div v-for="f in g.items" :key="f.path" class="setting who">
                            <div class="grow">
                                <div class="name">{{ f.name }}</div>
                                <div v-tip="fullDate(f.modified)" class="muted small">
                                    {{ formatBytes(f.size) }} · {{ ago(f.modified) }}
                                </div>
                            </div>
                            <button
                                type="button"
                                class="btn btn-text st"
                                :disabled="saving !== null"
                                :aria-label="`Save ${f.name}`"
                                @click="save(f)"
                            >
                                <ShapeLoader v-if="saving === f.path" small label="Saving" /><Icon
                                    v-else
                                    name="download"
                                    :size="18"
                                />
                                Save
                            </button>
                        </div>
                    </section>
                </div>
            </LoadSwap>
        </div>
    </div>
</template>

<style scoped>
.narrow {
    display: flex;
    flex-direction: column;
    gap: 16px;
    max-width: 720px;
}
.groups {
    display: flex;
    flex-direction: column;
    gap: 16px;
}
.name {
    overflow-wrap: anywhere;
}
.none {
    margin: 0;
}
</style>

<!-- The kit cards' row layout (design.md §5) -->
<style scoped src="@beedywool/kit/components/settingRows.css"></style>
