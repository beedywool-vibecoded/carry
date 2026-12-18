<script setup lang="ts">
// Home: your games. Before a storage is connected, the one thing to do (ConnectCard). Then each sync
// as a card (state, last sync, folder) opening its page, the ones made on another device under "On
// your other devices" with Set up here, and Add a game (the FAB). Sync now runs every sync.
import { computed, ref } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import AppMark from '@beedywool/kit/components/AppMark.vue';
import M3Fab from '@beedywool/kit/components/M3Fab.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import Collapse from '@beedywool/kit/components/Collapse.vue';
import { foldHooks as fold } from '@beedywool/kit/lib/collapse';
import { ago } from '@beedywool/kit/lib/format';
import { toast } from '@beedywool/kit/lib/ui';
import ConnectCard from '@/components/ConnectCard.vue';
import AddSyncDialog from '@/components/AddSyncDialog.vue';
import SyncCard from '@/components/SyncCard.vue';
import AccessNote from '@/components/AccessNote.vue';
import MovedNote from '@/components/MovedNote.vue';
import UpdateNote from '@/components/UpdateNote.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import type { SyncInfo } from '@/lib/bridge';
import { loadDetected } from '@/lib/detect';

const s = computed(() => state.status!);
const here = computed(() => s.value.syncs.filter((x) => x.folder));
const elsewhere = computed(() => s.value.syncs.filter((x) => !x.folder));

const last = computed(() => Math.max(0, ...here.value.map((x) => x.lastSync)));
const summary = computed(() => {
    const n = here.value.length;
    if (!n) return '';
    const folders = n === 1 ? '1 folder' : `${n} folders`;
    if (s.value.busy) return `${folders}, syncing`;
    return last.value ? `${folders}, synced ${ago(last.value)}` : folders;
});

const syncing = ref(false);
async function syncAll() {
    syncing.value = true;
    const r = await act(() => carry.syncNow({}));
    syncing.value = false;
    if (r && !r.syncs.some((x) => x.state === 'error')) toast('Synced.');
}

const addOpen = ref(false);
/** Set up here: the add dialog, on that sync */
const setupFor = ref<SyncInfo | null>(null);
// The dialog opens with what this device has (detection is quick: a few folders checked)
async function add() {
    setupFor.value = null;
    await loadDetected();
    addOpen.value = true;
}
async function setUp(x: SyncInfo) {
    setupFor.value = x;
    await loadDetected();
    addOpen.value = true;
}
</script>

<template>
    <div class="page">
        <template v-if="!s.storage">
            <ConnectCard />
        </template>
        <template v-else>
            <div class="page-title">
                <h1>Folders</h1>
                <span class="muted">{{ summary }}</span>
                <div v-if="here.length" class="acts">
                    <button type="button" class="btn btn-tonal st" :disabled="syncing || s.busy" @click="syncAll">
                        <ShapeLoader v-if="syncing || s.busy" small label="Syncing" /><Icon
                            v-else
                            name="sync"
                            :size="18"
                        />
                        Sync now
                    </button>
                </div>
            </div>

            <UpdateNote />
            <Collapse><MovedNote v-if="s.moved" /></Collapse>
            <Collapse><AccessNote v-if="!s.access.files" kind="files" /></Collapse>

            <section v-if="!s.syncs.length" class="card empty">
                <AppMark :size="72" />
                <h2>No folders yet</h2>
                <p class="muted">Add a folder, and its files follow you on every device.</p>
                <button type="button" class="btn btn-filled btn-lg st" @click="add">
                    <Icon name="plus" :size="18" /> Add a folder
                </button>
            </section>

            <TransitionGroup
                v-if="here.length"
                tag="div"
                class="card-grid"
                :css="false"
                @enter="fold.onEnter"
                @leave="fold.onLeave"
            >
                <SyncCard v-for="x in here" :key="x.id" :sync="x" />
            </TransitionGroup>

            <Collapse>
                <section v-if="elsewhere.length" class="others">
                    <div class="sec-label"><Icon name="devices" :size="18" /> On your other devices</div>
                    <TransitionGroup tag="div" class="linked" :css="false" @enter="fold.onEnter" @leave="fold.onLeave">
                        <div v-for="x in elsewhere" :key="x.id" class="list-row">
                            <Icon :name="x.devices.length ? 'devices' : 'folder'" :size="20" />
                            <div class="grow">
                                <div>{{ x.name }}</div>
                                <div class="muted small">
                                    {{ x.devices.length ? `On ${x.devices.join(', ')}` : 'Not set up anywhere' }}
                                </div>
                            </div>
                            <button type="button" class="btn btn-tonal st" @click="setUp(x)">Set up here</button>
                        </div>
                    </TransitionGroup>
                </section>
            </Collapse>
        </template>

        <M3Fab icon="plus" label="Add a folder" :show="Boolean(s.storage) && s.syncs.length > 0" @click="add" />
        <AddSyncDialog v-model="addOpen" :setup="setupFor" />
    </div>
</template>

<style scoped>
.others {
    display: flex;
    flex-direction: column;
    gap: 10px;
}
</style>
