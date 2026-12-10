<script setup lang="ts">
// One game: how it is doing and its folder here (change it, sync now), the devices it is on, and its
// versions on the storage, each one restorable. The ⋮ menu renames it, stops it here, or removes it
// everywhere (its files and versions on the storage; the folders on the devices stay).
import { computed, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';
import Icon from '@beedywool/kit/components/Icon.vue';
import M3Menu, { type MenuItem } from '@beedywool/kit/components/M3Menu.vue';
import M3Dialog from '@beedywool/kit/components/M3Dialog.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import LoadSwap from '@beedywool/kit/components/LoadSwap.vue';
import SkeletonBlock from '@beedywool/kit/components/SkeletonBlock.vue';
import ProgressBar from '@beedywool/kit/components/ProgressBar.vue';
import Collapse from '@beedywool/kit/components/Collapse.vue';
import { ago, formatBytes, fullDate } from '@beedywool/kit/lib/format';
import { confirmAction, confirmDelete } from '@beedywool/kit/lib/confirm';
import { toast } from '@beedywool/kit/lib/ui';
import AddSyncDialog from '@/components/AddSyncDialog.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { iconOf } from '@/lib/presets';
import { REASONS, STORAGE_NAMES, filesText, folderText, stateText } from '@/lib/words';
import { bridgeError, type Version } from '@/lib/bridge';
import { loadDetected } from '@/lib/detect';

const route = useRoute();
const router = useRouter();
const id = computed(() => String(route.params.id));
const x = computed(() => state.status?.syncs.find((s) => s.id === id.value) ?? null);
const storage = computed(() => (state.status?.storage ? STORAGE_NAMES[state.status.storage.kind] : 'the storage'));

// Gone (removed here or on another device): back to the list
watch(x, (v) => {
    if (!v && state.loaded) void router.replace('/');
});

const versions = ref<Version[] | null>(null);
async function loadVersions() {
    try {
        versions.value = (await carry.versions({ id: id.value })).versions;
    } catch (e) {
        versions.value = [];
        toast(bridgeError(e).message, true);
    }
}
watch(
    id,
    () => {
        versions.value = null;
        void loadVersions();
    },
    { immediate: true }
);
// A run that ended may have added a version: read them again, quietly (no skeleton)
watch(
    () => x.value?.lastSync,
    (now, before) => {
        if (before && now !== before) void loadVersions();
    }
);

const syncing = ref(false);
async function syncNow() {
    syncing.value = true;
    const r = await act(() => carry.syncNow({ id: id.value }));
    syncing.value = false;
    if (r?.syncs.find((s) => s.id === id.value)?.state === 'ok') toast('Synced.');
}

const restoring = ref<string | null>(null);
async function restore(v: Version) {
    const ok = await confirmAction(
        'Restore this version?',
        'Your current files become a version too, and every device gets these.',
        'Restore'
    );
    if (!ok) return;
    restoring.value = v.id;
    const r = await act(() => carry.restore({ id: id.value, version: v.id }), 'Restored.');
    restoring.value = null;
    if (r) void loadVersions();
}

const setupOpen = ref(false);
// The dialog opens with what this device has (lib/detect.ts)
async function openSetup() {
    await loadDetected();
    setupOpen.value = true;
}
const renameOpen = ref(false);
const newName = ref('');
function openRename() {
    newName.value = x.value?.name ?? '';
    renameOpen.value = true;
}
async function rename() {
    const name = newName.value.trim();
    if (!name) return;
    renameOpen.value = false;
    await act(() => carry.renameSync({ id: id.value, name }), 'Renamed.');
}

async function stopHere() {
    const ok = await confirmAction(
        'Stop syncing here?',
        'The folder stays as it is. Your other devices keep syncing.',
        'Stop'
    );
    if (ok) await act(() => carry.removeSync({ id: id.value, everywhere: false }), 'Stopped here.');
}
async function removeEverywhere() {
    if (!x.value) return;
    const ok = await confirmDelete(
        `${x.value.name} everywhere`,
        `Its files and versions go from ${storage.value}. The folders on your devices stay.`,
        'Remove'
    );
    if (!ok) return;
    const r = await act(() => carry.removeSync({ id: id.value, everywhere: true }), 'Removed.');
    if (r) void router.replace('/');
}

const menu = computed<MenuItem[]>(() => [
    { label: 'Rename', icon: 'edit', run: openRename },
    { label: 'Stop syncing here', icon: 'close', run: () => void stopHere(), disabled: !x.value?.folder },
    { label: 'Remove everywhere', icon: 'remove', danger: true, run: () => void removeEverywhere() },
]);

const REASON_ICONS = { replaced: 'history', removed: 'remove', conflict: 'conflict', restored: 'restore' } as const;
</script>

<template>
    <div v-if="x" class="page">
        <div class="page-title">
            <RouterLink v-tip="'Back'" to="/" class="icon-btn back" aria-label="Back"><Icon name="back" /></RouterLink>
            <h1>{{ x.name }}</h1>
            <div class="acts">
                <button
                    v-if="x.folder"
                    type="button"
                    class="btn btn-tonal st"
                    :disabled="syncing || x.state === 'syncing'"
                    @click="syncNow"
                >
                    <ShapeLoader v-if="syncing || x.state === 'syncing'" small label="Syncing" /><Icon
                        v-else
                        name="sync"
                        :size="18"
                    />
                    Sync now
                </button>
                <M3Menu :items="menu" label="More" />
            </div>
        </div>

        <div class="page-cols">
            <div class="col">
                <section class="card">
                    <div class="card-head">
                        <Icon :name="iconOf(x.preset)" />
                        <h2>Here</h2>
                    </div>
                    <div class="setting who">
                        <Icon
                            :name="x.state === 'error' ? 'error' : 'sync'"
                            :size="20"
                            :class="x.state === 'error' ? 'bad' : 'muted'"
                        />
                        <div class="grow">
                            <div :class="{ bad: x.state === 'error' }">{{ stateText(x, ago) }}</div>
                            <div class="muted small">{{ filesText(x.files) }}, {{ formatBytes(x.size) }}</div>
                        </div>
                    </div>
                    <div class="setting who">
                        <Icon name="folder" :size="20" class="muted" />
                        <div class="grow">
                            <div>Folder</div>
                            <div class="muted small path">
                                {{ x.folder ? folderText(x.folder) : 'Not set up here' }}
                            </div>
                        </div>
                        <button type="button" class="btn btn-tonal st" @click="openSetup">
                            {{ x.folder ? 'Change' : 'Set up' }}
                        </button>
                    </div>
                    <div class="setting who">
                        <Icon name="devices" :size="20" class="muted" />
                        <div class="grow">
                            <div>Other devices</div>
                            <div class="muted small">{{ x.devices.length ? x.devices.join(', ') : 'None yet' }}</div>
                        </div>
                    </div>
                </section>
            </div>
            <div class="col">
                <section class="card">
                    <div class="card-head">
                        <Icon name="history" />
                        <h2>Versions</h2>
                    </div>
                    <Collapse>
                        <ProgressBar
                            v-if="restoring && state.progress"
                            class="bar"
                            :value="state.progress.done"
                            :max="state.progress.total"
                            :label="state.progress.label"
                        />
                    </Collapse>
                    <LoadSwap :ready="versions !== null">
                        <template #skeleton><SkeletonBlock kind="rows" :count="4" /></template>
                        <p v-if="!versions?.length" class="muted small none">
                            Older copies show up here once something changes.
                        </p>
                        <div v-for="v in versions" :key="v.id" class="setting who">
                            <Icon :name="REASON_ICONS[v.reason]" :size="20" class="muted" />
                            <div class="grow">
                                <div v-tip="fullDate(v.at)">{{ ago(v.at) }}, {{ v.device }}</div>
                                <div class="muted small">
                                    {{ REASONS[v.reason] }} · {{ filesText(v.files) }}, {{ formatBytes(v.size) }}
                                </div>
                            </div>
                            <button
                                type="button"
                                class="btn btn-text st"
                                :disabled="restoring !== null"
                                @click="restore(v)"
                            >
                                <ShapeLoader v-if="restoring === v.id" small label="Restoring" /> Restore
                            </button>
                        </div>
                    </LoadSwap>
                </section>
            </div>
        </div>

        <AddSyncDialog v-model="setupOpen" :setup="x" />
        <M3Dialog v-model="renameOpen" title="Rename">
            <form @submit.prevent="rename">
                <label class="tf">
                    <span class="lbl">Name</span>
                    <input v-model="newName" maxlength="60" enterkeyhint="done" autofocus />
                </label>
            </form>
            <template #actions>
                <button type="button" class="btn btn-text st" @click="renameOpen = false">Cancel</button>
                <button type="button" class="btn btn-filled st" :disabled="!newName.trim()" @click="rename">
                    Save
                </button>
            </template>
        </M3Dialog>
    </div>
</template>

<style scoped>
.bad {
    color: var(--error);
}
.path {
    overflow-wrap: anywhere;
}
.none {
    margin: 0;
    padding: 8px 0;
}
.bar {
    margin-bottom: 12px;
}
</style>

<!-- The kit cards' row layout (design.md §5): Carry's cards use the same .setting rows -->
<style scoped src="@beedywool/kit/components/settingRows.css"></style>
