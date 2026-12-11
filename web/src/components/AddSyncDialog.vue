<script setup lang="ts">
// Add a folder, in two steps. First what: any folder, what was found on this device (presets whose
// folder exists; every Obsidian or Logseq folder found), then the other known ones by section
// (files, notes, game saves, a Steam or PC game on Linux). Then where: the name, the folder (found or
// picked), encryption if wanted, and Add. "Set up here" for a sync made on another device opens
// straight on the second step, with that sync's preset.
import { computed, ref, watch } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import M3FullscreenDialog from '@beedywool/kit/components/M3FullscreenDialog.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import TabPanels from '@beedywool/kit/components/TabPanels.vue';
import Collapse from '@beedywool/kit/components/Collapse.vue';
import SwitchRow from '@beedywool/kit/components/SwitchRow.vue';
import M3Reveal from '@beedywool/kit/components/M3Reveal.vue';
import { PRESETS, groupOf, presetOf, type Group, type Preset } from '@/lib/presets';
import { act, state } from '@/lib/state';
import { carry, shell } from '@/lib/native';
import { bridgeError, type Detected, type PcGame, type SyncInfo } from '@/lib/bridge';
import { detected, loadDetected } from '@/lib/detect';
import { toast } from '@beedywool/kit/lib/ui';
import { folderText } from '@/lib/words';

const open = defineModel<boolean>({ required: true });
const props = defineProps<{ setup: SyncInfo | null }>();

type Step = 'what' | 'pc' | 'where';
const step = ref<Step>('what');
const preset = ref<Preset | null>(null);
const name = ref('');
const folder = ref<string | null>(null);
const blocked = ref(false);
const saving = ref(false);

const linux = computed(() => (state.status?.device.platform ?? shell) === 'linux');
const taken = computed(() => new Set(state.status?.syncs.filter((x) => x.folder).map((x) => x.preset)));
const usable = (d: Detected) => d.folder && !d.blocked;

const takenFolders = computed(() => new Set(state.status?.syncs.map((x) => x.folder).filter(Boolean)));
/** Found here and not added yet: the first list (a marker preset: one row per folder found) */
const found = computed(() =>
    (detected.value ?? [])
        .filter((d) => usable(d) && !taken.value.has(d.preset))
        .flatMap((d) => {
            const p = presetOf(d.preset);
            if (!p) return [];
            const all = [d.folder!, ...(d.others ?? [])].filter((f) => !takenFolders.value.has(f));
            return all.map((f) => ({ p, folder: f, key: `${p.id}:${f}` }));
        })
);
const SECTIONS: { group: Group; label: string; icon: 'folderOpen' | 'notes' | 'game' }[] = [
    { group: 'files', label: 'Files', icon: 'folderOpen' },
    { group: 'notes', label: 'Notes', icon: 'notes' },
    { group: 'games', label: 'Game saves', icon: 'game' },
];
/** Every other known preset, by section (not found here, or blocked) */
const sections = computed(() =>
    SECTIONS.map((s) => ({
        ...s,
        items: PRESETS.filter(
            (p) => p.kind !== 'ludusavi' && groupOf(p) === s.group && !found.value.some((f) => f.p.id === p.id)
        ),
    })).filter((s) => s.items.length || (s.group === 'games' && linux.value))
);

// Encrypted from the start (docs/options.md §7): a passphrase typed twice
const encrypt = ref(false);
const pass = ref('');
const again = ref('');
const passOk = computed(() => !encrypt.value || (pass.value.length >= 8 && pass.value === again.value));

watch(open, async (o) => {
    if (!o) return;
    saving.value = false;
    [encrypt.value, pass.value, again.value] = [false, '', ''];
    query.value = '';
    games.value = null;
    if (props.setup) {
        const p = presetOf(props.setup.preset) ?? null;
        await choose(p, props.setup.name);
    } else {
        step.value = 'what';
    }
});

async function choose(p: Preset | null, label?: string, at?: string) {
    preset.value = p;
    // A marker preset's folder is named after itself ("Work notes"), the others after the preset
    name.value = label ?? (p?.kind === 'marker' && at ? (at.split('/').pop() ?? p.name) : (p?.name ?? ''));
    blocked.value = false;
    folder.value = null;
    if (at) folder.value = at;
    else if (p) {
        const all = detected.value ?? (await loadDetected());
        const d = all.find((x) => x.preset === p.id);
        if (d?.folder && !d.blocked) folder.value = d.folder;
        blocked.value = Boolean(d?.blocked);
    }
    step.value = 'where';
    if (!p && !props.setup) void pick();
}

async function pick() {
    try {
        const r = await carry.pickFolder();
        if (r.folder) {
            folder.value = r.folder;
            blocked.value = false;
            if (!name.value) name.value = r.folder.split('/').filter(Boolean).pop() ?? '';
        }
    } catch (e) {
        toast(bridgeError(e).message, true);
    }
}

// Steam and PC games (Linux): a search in Ludusavi's list, carryd's
const query = ref('');
const games = ref<PcGame[] | null>(null);
const searching = ref(false);
let timer: ReturnType<typeof setTimeout> | undefined;
watch(query, (q) => {
    clearTimeout(timer);
    timer = setTimeout(() => void search(q), 250);
});
async function search(q: string) {
    searching.value = true;
    try {
        games.value = await carry.searchPcGames({ query: q });
    } catch (e) {
        toast(bridgeError(e).message, true);
    } finally {
        searching.value = false;
    }
}
function openPc() {
    step.value = 'pc';
    if (!games.value) void search('');
}
function choosePc(g: PcGame) {
    preset.value = presetOf('steam') ?? null;
    name.value = g.name;
    folder.value = g.folder;
    blocked.value = false;
    step.value = 'where';
}

const canSave = computed(() => Boolean(folder.value && name.value.trim()) && passOk.value && !saving.value);
async function save() {
    if (!canSave.value || !folder.value) return;
    saving.value = true;
    const r = props.setup
        ? await act(() => carry.setFolder({ id: props.setup!.id, folder: folder.value! }), 'Set up. Syncing.')
        : await act(
              () =>
                  carry.addSync({
                      name: name.value.trim(),
                      preset: preset.value?.id ?? '',
                      folder: folder.value!,
                      passphrase: encrypt.value ? pass.value : undefined,
                  }),
              `${name.value.trim()} added.`
          );
    saving.value = false;
    if (r) open.value = false;
}

function back() {
    step.value = step.value === 'where' && preset.value?.kind === 'ludusavi' ? 'pc' : 'what';
}
const title = computed(() => (props.setup ? `Set up ${props.setup.name}` : 'Add a folder'));
const hint = computed(() => {
    if (blocked.value) return preset.value?.moveHint || 'Android keeps this folder from other apps.';
    if (!folder.value) return preset.value?.pickHint || 'Pick the folder to keep in sync.';
    return '';
});
</script>

<template>
    <M3FullscreenDialog v-model="open" :title="title">
        <template #header>
            <Transition name="fade">
                <button
                    v-if="step !== 'what' && !props.setup"
                    v-tip="'Back'"
                    type="button"
                    class="icon-btn"
                    aria-label="Back"
                    @click="back"
                >
                    <Icon name="back" />
                </button>
            </Transition>
        </template>
        <template #action>
            <Transition name="fade">
                <button
                    v-if="step === 'where'"
                    type="button"
                    class="btn btn-filled st"
                    :disabled="!canSave"
                    @click="save"
                >
                    <ShapeLoader v-if="saving" small label="Adding" />{{ props.setup ? 'Set up' : 'Add' }}
                </button>
            </Transition>
        </template>

        <TabPanels :panel="step">
            <div v-if="step === 'what'" key="what" class="steps">
                <div v-if="detected === null" class="wait"><ShapeLoader contained label="Looking around" /></div>
                <template v-else>
                    <section class="group">
                        <div class="linked">
                            <button type="button" class="list-row pick st" @click="choose(null)">
                                <Icon name="folder" :size="20" />
                                <span class="grow">
                                    <span class="name">Any folder</span>
                                    <span class="muted small">Pick it yourself.</span>
                                </span>
                                <Icon name="chevronRight" :size="20" />
                            </button>
                        </div>
                    </section>
                    <section v-if="found.length" class="group">
                        <div class="sec-label"><Icon name="found" :size="18" /> Found here</div>
                        <div class="linked">
                            <button
                                v-for="f in found"
                                :key="f.key"
                                type="button"
                                class="list-row pick st"
                                @click="choose(f.p, undefined, f.folder)"
                            >
                                <Icon :name="f.p.icon" :size="20" />
                                <span class="grow">
                                    <span class="name">{{
                                        f.p.kind === 'marker' ? f.folder.split('/').pop() : f.p.name
                                    }}</span>
                                    <span class="muted small path">{{ folderText(f.folder) }}</span>
                                </span>
                                <Icon name="chevronRight" :size="20" />
                            </button>
                        </div>
                    </section>
                    <section v-for="sec in sections" :key="sec.group" class="group">
                        <div class="sec-label"><Icon :name="sec.icon" :size="18" /> {{ sec.label }}</div>
                        <div class="linked">
                            <button
                                v-for="p in sec.items"
                                :key="p.id"
                                type="button"
                                class="list-row pick st"
                                @click="choose(p)"
                            >
                                <Icon :name="p.icon" :size="20" />
                                <span class="grow">
                                    <span class="name">{{ p.name }}</span>
                                    <span v-if="p.note" class="muted small">{{ p.note }}</span>
                                </span>
                                <Icon name="chevronRight" :size="20" />
                            </button>
                            <button
                                v-if="sec.group === 'games' && linux"
                                type="button"
                                class="list-row pick st"
                                @click="openPc"
                            >
                                <Icon name="pc" :size="20" />
                                <span class="grow">
                                    <span class="name">Steam or PC game</span>
                                    <span class="muted small">Find its saves by name.</span>
                                </span>
                                <Icon name="chevronRight" :size="20" />
                            </button>
                        </div>
                    </section>
                </template>
            </div>

            <div v-else-if="step === 'pc'" key="pc" class="steps">
                <label class="field">
                    <Icon name="search" />
                    <input v-model="query" placeholder="Search games" aria-label="Search games" enterkeyhint="search" />
                    <ShapeLoader v-if="searching" small label="Searching" />
                </label>
                <div v-if="games && games.length" class="linked">
                    <button
                        v-for="g in games"
                        :key="g.name"
                        type="button"
                        class="list-row pick st"
                        @click="choosePc(g)"
                    >
                        <Icon name="pc" :size="20" />
                        <span class="grow">
                            <span class="name">{{ g.name }}</span>
                            <span class="muted small path">{{
                                g.folder ? folderText(g.folder) : 'No saves here yet'
                            }}</span>
                        </span>
                        <Icon name="chevronRight" :size="20" />
                    </button>
                </div>
                <p v-else-if="games" class="muted small none">No game by that name.</p>
            </div>

            <div v-else key="where" class="steps">
                <label v-if="!props.setup" class="tf">
                    <span class="lbl">Name</span>
                    <input v-model="name" maxlength="60" enterkeyhint="done" />
                </label>
                <section class="group">
                    <div class="sec-label"><Icon name="folder" :size="18" /> Folder</div>
                    <div class="linked">
                        <div class="list-row">
                            <Icon :name="folder ? 'folderOpen' : 'folder'" :size="20" />
                            <div class="grow">
                                <div class="path">{{ folder ? folderText(folder) : 'No folder yet' }}</div>
                            </div>
                            <button type="button" class="btn btn-tonal st" @click="pick">
                                {{ folder ? 'Change' : 'Pick' }}
                            </button>
                        </div>
                    </div>
                </section>
                <Collapse>
                    <p v-if="hint" class="note small" :class="{ warn: blocked }">
                        <Icon :name="blocked ? 'info' : 'folder'" :size="18" /> {{ hint }}
                    </p>
                </Collapse>
                <p v-if="preset?.note" class="muted small">{{ preset.note }}</p>
                <div v-if="!props.setup" class="linked">
                    <SwitchRow
                        v-model="encrypt"
                        label="Encrypt"
                        :hint="encrypt ? 'Only this passphrase opens it.' : 'Plain files on your storage.'"
                        icon="lock"
                    />
                </div>
                <M3Reveal :show="encrypt && !props.setup">
                    <div class="crypt">
                        <label class="tf">
                            <span class="lbl">Passphrase</span>
                            <input v-model="pass" type="password" autocomplete="new-password" enterkeyhint="next" />
                            <span v-if="pass && pass.length < 8" class="hint">At least 8 characters.</span>
                        </label>
                        <label class="tf">
                            <span class="lbl">Again</span>
                            <input v-model="again" type="password" autocomplete="new-password" enterkeyhint="done" />
                            <span v-if="again && again !== pass" class="hint">Not the same.</span>
                        </label>
                        <p class="note small warn">
                            <Icon name="alert" :size="18" /> If you forget it, nobody can open these files. Not even
                            Carry.
                        </p>
                    </div>
                </M3Reveal>
                <p v-if="props.setup" class="muted small">
                    Files on both sides are kept: the newest wins, the other becomes a version.
                </p>
            </div>
        </TabPanels>
    </M3FullscreenDialog>
</template>

<style scoped>
.steps {
    display: flex;
    flex-direction: column;
    gap: 16px;
}
.group {
    display: flex;
    flex-direction: column;
    gap: 10px;
}
.wait {
    display: grid;
    place-items: center;
    min-height: 240px;
}
.pick {
    width: 100%;
    border: none;
    font: inherit;
    text-align: left;
    cursor: pointer;
    position: relative;
    overflow: hidden;
}
.pick .grow {
    display: flex;
    flex-direction: column;
    gap: 2px;
}
.name {
    color: var(--on-surface);
}
.path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}
.steps p {
    margin: 0;
}
.note {
    display: flex;
    gap: 10px;
    align-items: center;
    padding: 12px 14px;
    border-radius: 12px;
    background: var(--schh);
}
.note.warn {
    background: var(--tc);
    color: var(--on-tc);
}
.crypt {
    display: flex;
    flex-direction: column;
    gap: 12px;
}
.none {
    text-align: center;
    padding: 24px 0;
}
</style>
