<script setup lang="ts">
// A newer Carry is on GitHub: checked once each time Carry starts (lib/appUpdate in the kit, the same
// check as Settings → About). Android downloads and installs it; Linux opens the release page.
import { computed, onMounted, ref } from 'vue';
import Icon from '@beedywool/kit/components/Icon.vue';
import ShapeLoader from '@beedywool/kit/components/ShapeLoader.vue';
import { appUpdate, checkAppUpdate, installAppUpdate, openAppUpdatePage } from '@beedywool/kit/lib/appUpdate';
import { toast } from '@beedywool/kit/lib/ui';
import { shell } from '@/lib/native';

const found = computed(() => (appUpdate.found?.state === 'available' ? appUpdate.found : null));
const hidden = ref(false);

onMounted(() => {
    // Quietly: no network now is no news
    if (shell !== 'browser' && !appUpdate.found && !appUpdate.checking) void checkAppUpdate().catch(() => {});
});

async function update() {
    if (shell !== 'android' || !found.value?.asset) return void openAppUpdatePage();
    try {
        await installAppUpdate();
    } catch {
        toast("Carry couldn't download the update. Try again.", true);
    }
}
</script>

<template>
    <section v-if="found && !hidden" class="card note-card">
        <Icon name="update" />
        <div class="grow">
            <div>Carry {{ found.version }} is out.</div>
            <div class="small">Update it on all your devices.</div>
        </div>
        <button type="button" class="btn btn-text st" @click="hidden = true">Later</button>
        <button type="button" class="btn btn-filled st" :disabled="appUpdate.installing" @click="update">
            <ShapeLoader v-if="appUpdate.installing" small label="Downloading" /> Update
        </button>
    </section>
</template>
