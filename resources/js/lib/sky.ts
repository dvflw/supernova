const IDLE_AFTER = 45_000;
const KONAMI = ['ArrowUp', 'ArrowUp', 'ArrowDown', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'ArrowLeft', 'ArrowRight', 'b', 'a'];

/** The hidden scenes. They download the first time someone finds one. */
export const scene = (name: 'warp' | 'blackHole' | 'supernova') => void import('@/lib/scenes').then((scenes) => scenes[name]());

export const say = (text: string) => void import('@/lib/scenes').then((scenes) => scenes.say(text));

/** Marks the page idle after a while, when shooting stars cross it (space.css), and listens for the Konami code. */
export function watchSky() {
    const page = document.documentElement;
    let last = Date.now();
    const wake = () => {
        last = Date.now();
        if ('idle' in page.dataset) delete page.dataset.idle;
    };
    for (const event of ['pointermove', 'pointerdown', 'keydown', 'wheel', 'touchmove']) {
        window.addEventListener(event, wake, { passive: true });
    }
    setInterval(() => {
        if (Date.now() - last > IDLE_AFTER) page.dataset.idle = '';
    }, 5000);

    let at = 0;
    window.addEventListener('keydown', (event) => {
        if (event.target instanceof Element && event.target.closest('input, textarea, select')) return;
        // After a miss, the keys so far may still start a new try, and a third Up still leaves two.
        at = event.key === KONAMI[at] ? at + 1 : event.key === KONAMI[0] ? (at === 2 ? 2 : 1) : 0;
        if (at === KONAMI.length) {
            at = 0;
            scene('warp');
        }
    });

    console.log(
        '%c✦ Supernova%c\nLooking under the hood? The source is at https://github.com/dvflw/supernova\nThe "Go to" menu also knows a few places that aren\'t on any map. Try "warp".',
        'font: bold 20px "Space Grotesk", sans-serif; color: #B399FF',
        '',
    );
}
