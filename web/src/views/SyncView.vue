<script setup lang="ts">
// One folder: how it is doing and where it is here (change it, sync now, send only), the devices it
// is on, its options shared by every device (skip patterns, encryption), what happened lately, and
// its versions on the storage, each one restorable. Files browses what the storage holds. The ⋮ menu
// renames it, changes its encryption, stops it here, or removes it everywhere.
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
import SwitchRow from '@beedywool/kit/components/SwitchRow.vue';
import M3Reveal from '@beedywool/kit/components/M3Reveal.vue';
import AddSyncDialog from '@/components/AddSyncDialog.vue';
import PassphraseDialog from '@/components/PassphraseDialog.vue';
import RunProgress from '@/components/RunProgress.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { iconOf } from '@/lib/presets';
import { REASONS, STORAGE_NAMES, filesText, folderText, stateText } from '@/lib/words';
import { bridgeError, type ActivityItem, type Version } from '@/lib/bridge';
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

// What happened lately (state.json's activity), read with the versions
const activity = ref<ActivityItem[] | null>(null);
async function loadActivity() {
    try {
        activity.value = (await carry.activity({ id: id.value })).items;
    } catch {
        activity.value = [];
    }
}
watch(
    id,
    () => {
        activity.value = null;
        void loadActivity();
    },
    { immediate: true }
);
watch(
    () => x.value?.lastSync,
    (now, before) => {
        if (before && now !== before) void loadActivity();
    }
);
function activityText(a: ActivityItem): string {
    const parts: string[] = [];
    if (a.up) parts.push(`${filesText(a.up)} sent`);
    if (a.down) parts.push(`${filesText(a.down)} received`);
    if (a.removed) parts.push(`${a.removed} removed`);
    if (a.conflicts) parts.push(a.conflicts === 1 ? '1 conflict' : `${a.conflicts} conflicts`);
    return parts.join(', ') || 'Nothing changed';
}

// This device only: both ways or send only, and what a deletion here does then
const sendOnly = computed({
    get: () => x.value?.mode === 'send',
    set: (v: boolean) => void act(() => carry.setSyncOptions({ id: id.value, mode: v ? 'send' : 'both' })),
});
const keepDeleted = computed({
    get: () => x.value?.keepDeleted ?? true,
    set: (v: boolean) => void act(() => carry.setSyncOptions({ id: id.value, keepDeleted: v })),
});

// Skip patterns: shared by every device
const pattern = ref('');
async function addSkip() {
    const p = pattern.value.trim();
    if (!p || !x.value || x.value.skip.includes(p)) return;
    const r = await act(() => carry.setSyncOptions({ id: id.value, skip: [...x.value!.skip, p] }));
    if (r) pattern.value = '';
}
function dropSkip(p: string) {
    if (!x.value) return;
    void act(() => carry.setSyncOptions({ id: id.value, skip: x.value!.skip.filter((q) => q !== p) }));
}

// Encryption: one dialog, three uses
const passMode = ref<'set' | 'change' | 'unlock'>('set');
const passOpen = ref(false);
function openPass(mode: 'set' | 'change' | 'unlock') {
    passMode.value = mode;
    passOpen.value = true;
}
async function runPass(o: { old: string; passphrase: string }): Promise<boolean> {
    if (passMode.value === 'unlock')
        return Boolean(await act(() => carry.unlock({ id: id.value, passphrase: o.passphrase }), 'Unlocked.'));
    if (passMode.value === 'change')
        return Boolean(
            await act(
                () => carry.changePassphrase({ id: id.value, old: o.old, passphrase: o.passphrase }),
                'Passphrase changed.'
            )
        );
    const ok = await confirmAction(
        'Encrypt this folder?',
        'Its old versions are removed. Every device needs Carry 0.2 or newer, and this passphrase.',
        'Encrypt'
    );
    if (!ok) return false;
    passOpen.value = false;
    return Boolean(await act(() => carry.setEncryption({ id: id.value, passphrase: o.passphrase }), 'Encrypted.'));
}
async function decrypt() {
    const ok = await confirmAction(
        'Stop encrypting?',
        `Its files are stored plainly on ${storage.value} again. Its old versions are removed.`,
        'Stop encrypting'
    );
    if (ok) await act(() => carry.setEncryption({ id: id.value, passphrase: null }), 'No longer encrypted.');
}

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

const cryptoMenu = computed<MenuItem[]>(() =>
    x.value?.encrypted
        ? [
              { label: 'Change passphrase', icon: 'key', run: () => openPass('change'), disabled: x.value.locked },
              { label: 'Stop encrypting', icon: 'lockOpen', run: () => void decrypt(), disabled: x.value.locked },
          ]
        : [{ label: 'Encrypt', icon: 'lock', run: () => openPass('set'), disabled: !x.value?.folder }]
);
const menu = computed<MenuItem[]>(() => [
    { label: 'Rename', icon: 'edit', run: openRename },
    ...cryptoMenu.value,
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
        <RunProgress v-if="x.state === 'syncing'" :id="x.id" class="page-run" />

        <section v-if="x.locked" class="card note-card">
            <Icon name="lock" />
            <div class="grow">
                <div>This folder is encrypted.</div>
                <div class="small">Type its passphrase to sync it here.</div>
            </div>
            <button type="button" class="btn btn-filled st" @click="openPass('unlock')">Unlock</button>
        </section>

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
                    <div v-if="x.folder" class="linked">
                        <SwitchRow
                            v-model="sendOnly"
                            label="Send only"
                            :hint="sendOnly ? 'Nothing here changes from other devices.' : 'Changes go both ways.'"
                            icon="upload"
                        />
                        <M3Reveal :show="sendOnly">
                            <SwitchRow
                                v-model="keepDeleted"
                                label="Keep what I delete here"
                                :hint="keepDeleted ? `It stays on ${storage}.` : `It's removed from ${storage} too.`"
                                icon="history"
                            />
                        </M3Reveal>
                    </div>
                    <div class="setting who">
                        <Icon name="devices" :size="20" class="muted" />
                        <div class="grow">
                            <div>Other devices</div>
                            <div class="muted small">{{ x.devices.length ? x.devices.join(', ') : 'None yet' }}</div>
                        </div>
                    </div>
                </section>
                <section class="card">
                    <div class="card-head">
                        <Icon name="tune" />
                        <h2>On every device</h2>
                    </div>
                    <div class="setting who">
                        <Icon :name="x.encrypted ? 'lock' : 'lockOpen'" :size="20" class="muted" />
                        <div class="grow">
                            <div>{{ x.encrypted ? 'Encrypted' : 'Not encrypted' }}</div>
                            <div class="muted small">
                                {{ x.encrypted ? 'Only your passphrase opens it.' : `Plain files on ${storage}.` }}
                            </div>
                        </div>
                        <button
                            v-if="!x.encrypted"
                            type="button"
                            class="btn btn-tonal st"
                            :disabled="!x.folder"
                            @click="openPass('set')"
                        >
                            Encrypt
                        </button>
                    </div>
                    <div class="setting who">
                        <Icon name="folderOpen" :size="20" class="muted" />
                        <div class="grow">
                            <div>Files on {{ storage }}</div>
                            <div class="muted small">Save any file to this device.</div>
                        </div>
                        <RouterLink :to="`/sync/${x.id}/files`" class="btn btn-tonal st">Browse</RouterLink>
                    </div>
                    <div class="skip">
                        <div class="muted small">Skip</div>
                        <div class="chips">
                            <span v-for="p in x.skip" :key="p" class="chip chip-outline">
                                {{ p }}
                                <button
                                    v-tip="'Remove'"
                                    type="button"
                                    class="x"
                                    :aria-label="`Remove ${p}`"
                                    @click="dropSkip(p)"
                                >
                                    <Icon name="close" :size="14" />
                                </button>
                            </span>
                            <span v-if="!x.skip.length" class="muted small">Nothing yet.</span>
                        </div>
                        <form class="add" @submit.prevent="addSkip">
                            <label class="tf grow">
                                <span class="lbl">Add a pattern</span>
                                <input
                                    v-model="pattern"
                                    placeholder="*.tmp or cache/"
                                    enterkeyhint="done"
                                    autocapitalize="off"
                                    autocorrect="off"
                                    autocomplete="off"
                                    spellcheck="false"
                                />
                            </label>
                            <button type="submit" class="btn btn-tonal st" :disabled="!pattern.trim()">Add</button>
                        </form>
                    </div>
                </section>
                <section class="card">
                    <div class="card-head">
                        <Icon name="list" />
                        <h2>What happened</h2>
                    </div>
                    <LoadSwap :ready="activity !== null">
                        <template #skeleton><SkeletonBlock kind="rows" :count="3" /></template>
                        <p v-if="!activity?.length" class="muted small none">Nothing yet.</p>
                        <div v-for="a in activity?.slice(0, 5)" :key="a.at" class="setting who">
                            <Icon :name="a.conflicts ? 'conflict' : 'sync'" :size="20" class="muted" />
                            <div class="grow">
                                <div v-tip="fullDate(a.at)">{{ ago(a.at) }}, {{ a.device }}</div>
                                <div class="muted small">{{ activityText(a) }}</div>
                                <div v-if="a.paths.length" class="muted small path">
                                    {{ a.paths.slice(0, 3).join(', ') }}{{ a.paths.length > 3 ? '…' : '' }}
                                </div>
                            </div>
                        </div>
                    </LoadSwap>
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
        <PassphraseDialog v-model="passOpen" :mode="passMode" :name="x.name" :run="runPass" />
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
.col {
    display: flex;
    flex-direction: column;
    gap: 16px;
}
.note-card {
    margin-bottom: 16px;
}
.skip {
    display: flex;
    flex-direction: column;
    gap: 8px;
    padding-top: 8px;
}
.chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
}
.chip .x {
    display: inline-flex;
    padding: 0;
    border: none;
    background: none;
    color: inherit;
    cursor: pointer;
}
.add {
    display: flex;
    gap: 8px;
    align-items: center;
}
</style>

<!-- The kit cards' row layout (design.md §5): Carry's cards use the same .setting rows -->
<style scoped src="@beedywool/kit/components/settingRows.css">
.page-run {
    margin: 0 0 16px;
}
</style>
