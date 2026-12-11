import { createRouter, createWebHistory } from 'vue-router';
import HomeView from './views/HomeView.vue';
import { afterPageLeave } from '@beedywool/kit/lib/pageLeave';
import { pageKey } from '@beedywool/kit/lib/settingsTabs';

// meta.title: the page's title; meta.tabs: one page whatever its tab (/settings/general)
export const router = createRouter({
    history: createWebHistory(),
    routes: [
        { path: '/', name: 'home', component: HomeView },
        {
            path: '/sync/:id',
            name: 'sync',
            component: () => import('./views/SyncView.vue'),
            meta: { title: 'Folder' },
        },
        {
            path: '/sync/:id/files',
            name: 'files',
            component: () => import('./views/FilesView.vue'),
            meta: { title: 'Files' },
        },
        {
            path: '/settings/:tab?',
            name: 'settings',
            component: () => import('./views/SettingsView.vue'),
            meta: { title: 'Settings', tabs: true },
        },
        { path: '/:rest(.*)*', redirect: '/' },
    ],
    scrollBehavior: (to, from, saved) =>
        pageKey(to) === pageKey(from) ? undefined : afterPageLeave().then(() => saved ?? { top: 0 }),
});
