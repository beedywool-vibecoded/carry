<script setup lang="ts">
// Settings: the kit's page without sign-in, in tabs (/settings/<tab>). General: the kit's Appearance
// and About, with Carry's Sync card (when, how often, Wi-Fi only, versions kept) and this device's
// name. Storage: the account, Move to another storage, Disconnect. Access (Android only): files,
// notifications and battery, the permissions the background sync needs.
import { computed, ref } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import SettingsPage from '@beedywool/kit/components/SettingsPage.vue';
import type { SettingsTab } from '@beedywool/kit';
import M3Select, { type Option } from '@beedywool/kit/components/M3Select.vue';
import M3Reveal from '@beedywool/kit/components/M3Reveal.vue';
import M3Dialog from '@beedywool/kit/components/M3Dialog.vue';
import SwitchRow from '@beedywool/kit/components/SwitchRow.vue';
import { confirmAction } from '@beedywool/kit/lib/confirm';
import ConnectCard from '@/components/ConnectCard.vue';
import MoveDialog from '@/components/MoveDialog.vue';
import { act, state } from '@/lib/state';
import { carry } from '@/lib/native';
import { STORAGE_NAMES } from '@/lib/words';
import type { Access, Settings, When } from '@/lib/bridge';

const s = computed(() => state.status!);
const android = computed(() => s.value.device.platform === 'android');
const TABS = computed<SettingsTab[]>(() => [
    { id: 'storage', label: 'Storage', icon: 'cloud' },
    ...(android.value ? [{ id: 'access', label: 'Phone access', short: 'Access', icon: 'phone' } as SettingsTab] : []),
]);

const set = (o: Partial<Settings>) => act(() => carry.setSettings(o));

const WHEN: Option<When>[] = [
    { value: 'change', label: 'When a file changes', hint: 'Right away, and when you pick up your device.' },
    { value: 'schedule', label: 'On a schedule', hint: 'Every so often.' },
    { value: 'manual', label: 'Only when I tap Sync now', hint: 'Nothing in the background.' },
];
// M3Select takes strings: the numbers go through String() and Number()
const EVERY: Option<string>[] = [
    { value: '15', label: 'Every 15 minutes' },
    { value: '30', label: 'Every 30 minutes' },
    { value: '60', label: 'Every hour' },
    { value: '360', label: 'Every 6 hours' },
    { value: '1440', label: 'Once a day' },
];
const KEEP: Option<string>[] = [
    { value: '5', label: '5 versions' },
    { value: '10', label: '10 versions' },
    { value: '30', label: '30 versions' },
    { value: '0', label: 'All of them', hint: 'Storage fills up over time.' },
];

const when = computed({ get: () => s.value.settings.when, set: (v: When) => void set({ when: v }) });
const every = computed({
    get: () => String(s.value.settings.every),
    set: (v: string) => void set({ every: Number(v) }),
});
const keep = computed({
    get: () => String(s.value.settings.keepVersions),
    set: (v: string) => void set({ keepVersions: Number(v) }),
});
const wifiOnly = computed({ get: () => s.value.settings.wifiOnly, set: (v: boolean) => void set({ wifiOnly: v }) });
const chargingOnly = computed({
    get: () => s.value.settings.chargingOnly,
    set: (v: boolean) => void set({ chargingOnly: v }),
});
const notifyNew = computed({ get: () => s.value.settings.notifyNew, set: (v: boolean) => void set({ notifyNew: v }) });
// Waiting while a game is open needs Usage access on Android: turning it on asks for it
const pause = computed({
    get: () => s.value.settings.pauseWhilePlaying,
    set: (v: boolean) => {
        void set({ pauseWhilePlaying: v });
        if (v && !s.value.access.usage) void carry.requestAccess({ kind: 'usage' }).catch(() => {});
    },
});
const pauseHint = computed(() => {
    if (!pause.value) return "Syncs a game's saves only once it's closed.";
    return s.value.access.usage ? 'On for the games Carry knows.' : 'Allow usage access in Access.';
});
const SPEED: Option<string>[] = [
    { value: '0', label: 'No limit' },
    { value: '1024', label: '1 MB/s' },
    { value: '5120', label: '5 MB/s' },
    { value: '10240', label: '10 MB/s' },
];
const speed = computed({
    get: () => String(s.value.settings.speedLimit),
    set: (v: string) => void set({ speedLimit: Number(v) }),
});

// This device's name, as the other devices see it
const nameOpen = ref(false);
const name = ref('');
function openName() {
    name.value = s.value.device.name;
    nameOpen.value = true;
}
async function saveName() {
    const n = name.value.trim();
    if (!n) return;
    nameOpen.value = false;
    await act(() => carry.renameDevice({ name: n }), 'Renamed.');
}

const moveOpen = ref(false);
async function disconnect() {
    const kind = s.value.storage?.kind;
    if (!kind) return;
    const ok = await confirmAction(
        `Disconnect ${STORAGE_NAMES[kind]}?`,
        'Syncing stops here. Nothing is deleted.',
        'Disconnect'
    );
    if (ok) await act(() => carry.disconnect(), 'Disconnected.');
}

const ACCESS: {
    kind: keyof Access;
    icon: 'folderOpen' | 'bell' | 'battery' | 'game';
    label: string;
    on: string;
    off: string;
}[] = [
    { kind: 'files', icon: 'folderOpen', label: 'Files', on: 'On.', off: 'Needed to read and write your folders.' },
    {
        kind: 'notifications',
        icon: 'bell',
        label: 'Notifications',
        on: 'On.',
        off: 'Needed to watch your folders in the background.',
    },
    { kind: 'battery', icon: 'battery', label: 'Background', on: 'On.', off: 'Battery saving may stop syncs.' },
    { kind: 'usage', icon: 'game', label: 'Usage access', on: 'On.', off: 'Only for Wait while playing.' },
];
</script>

<template>
    <SettingsPage :auth="false" :tabs="TABS">
        <template #general>
            <section class="card stack">
                <div class="card-head">
                    <Icon name="sync" />
                    <h2>Sync</h2>
                </div>
                <M3Select v-model="when" :options="WHEN" label="Sync" />
                <M3Reveal :show="when === 'schedule'">
                    <M3Select v-model="every" :options="EVERY" label="How often" />
                </M3Reveal>
                <div class="linked">
                    <SwitchRow
                        v-if="android"
                        v-model="wifiOnly"
                        label="Wi-Fi only"
                        :hint="wifiOnly ? 'Sync now still works on mobile data.' : 'Also on mobile data.'"
                        icon="wifi"
                    />
                    <SwitchRow
                        v-model="chargingOnly"
                        label="Only while charging"
                        :hint="chargingOnly ? 'Sync now still works anytime.' : 'Also on battery.'"
                        icon="battery"
                    />
                    <SwitchRow v-model="pause" label="Wait while playing" :hint="pauseHint" icon="game" />
                    <SwitchRow
                        v-model="notifyNew"
                        label="Tell me about new files"
                        hint="When files come from another device."
                        icon="bell"
                    />
                </div>
                <M3Select v-model="speed" :options="SPEED" label="Speed limit" />
                <M3Select v-model="keep" :options="KEEP" label="Versions to keep" />
                <p class="muted small foot">Versions to keep is the same on all your devices.</p>
            </section>
            <section class="card">
                <div class="card-head">
                    <Icon :name="android ? 'phone' : 'pc'" />
                    <h2>This device</h2>
                </div>
                <div class="setting who">
                    <div class="grow">
                        <div>{{ s.device.name }}</div>
                        <div class="muted small">How your other devices see it.</div>
                    </div>
                    <button type="button" class="btn btn-tonal st" @click="openName">Rename</button>
                </div>
            </section>
            <M3Dialog v-model="nameOpen" title="Device name">
                <form @submit.prevent="saveName">
                    <label class="tf">
                        <span class="lbl">Name</span>
                        <input v-model="name" maxlength="40" enterkeyhint="done" autofocus />
                    </label>
                </form>
                <template #actions>
                    <button type="button" class="btn btn-text st" @click="nameOpen = false">Cancel</button>
                    <button type="button" class="btn btn-filled st" :disabled="!name.trim()" @click="saveName">
                        Save
                    </button>
                </template>
            </M3Dialog>
        </template>

        <template #tab-storage>
            <div class="cols">
                <div class="col">
                    <section v-if="s.storage" class="card">
                        <div class="card-head">
                            <Icon :name="s.storage.kind" />
                            <h2>{{ STORAGE_NAMES[s.storage.kind] }}</h2>
                        </div>
                        <div class="setting who">
                            <div class="grow">
                                <div>{{ s.storage.account }}</div>
                                <div class="muted small">Carry only sees its own folder.</div>
                            </div>
                            <button type="button" class="btn btn-text st" @click="disconnect">Disconnect</button>
                        </div>
                        <div class="setting who">
                            <Icon name="move" :size="20" class="muted" />
                            <div class="grow">
                                <div>
                                    Move to {{ STORAGE_NAMES[s.storage.kind === 'drive' ? 'nextcloud' : 'drive'] }}
                                </div>
                                <div class="muted small">Copies everything, then uses it.</div>
                            </div>
                            <button type="button" class="btn btn-tonal st" @click="moveOpen = true">Move</button>
                        </div>
                    </section>
                    <ConnectCard v-else />
                    <MoveDialog v-model="moveOpen" />
                </div>
                <div class="col" />
            </div>
        </template>

        <template #tab-access>
            <div class="cols">
                <div class="col">
                    <section class="card">
                        <div class="card-head">
                            <Icon name="phone" />
                            <h2>Phone access</h2>
                        </div>
                        <div v-for="a in ACCESS" :key="a.kind" class="setting who">
                            <Icon :name="a.icon" :size="20" class="muted" />
                            <div class="grow">
                                <div>{{ a.label }}</div>
                                <div class="muted small">{{ s.access[a.kind] ? a.on : a.off }}</div>
                            </div>
                            <button
                                type="button"
                                class="btn st"
                                :class="s.access[a.kind] ? 'btn-tonal' : 'btn-filled'"
                                @click="carry.requestAccess({ kind: a.kind })"
                            >
                                {{ s.access[a.kind] ? 'Settings' : 'Allow' }}
                            </button>
                        </div>
                    </section>
                </div>
                <div class="col" />
            </div>
        </template>
    </SettingsPage>
</template>

<style scoped>
/* A tab's cards: two columns on a wide screen (one card: half the width, never stretched), one on a phone */
.cols {
    display: flex;
    gap: 16px;
    align-items: flex-start;
}
.col {
    flex: 1 1 0;
    min-width: 0;
}
@media (max-width: 900px) {
    .cols {
        flex-direction: column;
        align-items: stretch;
    }
    .col:empty {
        display: none;
    }
}
.foot {
    margin: 0;
}
</style>

<!-- The kit cards' row layout (design.md §5): Carry's cards use the same .setting rows -->
<style scoped src="@beedywool/kit/components/settingRows.css"></style>
