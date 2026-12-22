import '../css/app.css';

import { createInertiaApp, router } from '@inertiajs/react';
import type { ComponentType } from 'react';
import { createRoot } from 'react-dom/client';

// Lazy glob: each page is its own chunk, which the root view preloads by name.
const pages = import.meta.glob<{ default: ComponentType }>('./pages/**/*.tsx');

// Links fetch their page on hover, and keep it for a few seconds. Anything
// that changes data throws those copies away, so nobody sees old ones.
router.on('finish', (event) => {
    if (event.detail.visit.method !== 'get') router.flushAll();
});

createInertiaApp({
    defaults: { prefetch: { cacheFor: '10s', hoverDelay: 50 } },
    title: (title) => (title ? `${title} · Supernova` : 'Supernova'),
    resolve: (name) => pages[`./pages/${name}.tsx`]().then((page) => page.default),
    setup({ el, App, props }) {
        if (el) {
            createRoot(el).render(<App {...props} />);
        }
    },
});
