// The hidden scenes: a canvas over the page for a few seconds, drawn without a
// library. A click or a key ends one early. For people who asked for less
// movement, each is one still picture.
import { calm } from '@/lib/motion';

type Frame = { ctx: CanvasRenderingContext2D; width: number; height: number; t: number; dt: number };

const MIDNIGHT = '#090812';
const COLORS = ['#F7F5FF', '#F7F5FF', '#B399FF', '#91C4FF', '#FFC16D', '#F58CC7'];
const TAU = Math.PI * 2;

const pick = <T>(items: T[]) => items[Math.floor(Math.random() * items.length)];
/** 0 to 1 as `t` goes from `from` to `to`, eased at both ends. */
const ramp = (t: number, from: number, to: number) => {
    const x = Math.min(1, Math.max(0, (t - from) / (to - from)));
    return x * x * (3 - 2 * x);
};

let playing = false;

/** Shows a line at the bottom of the screen for a few seconds. */
export function say(text: string) {
    const line = document.createElement('div');
    line.setAttribute('role', 'status');
    line.className =
        'bg-popover text-popover-foreground border-input pointer-events-none fixed inset-x-4 bottom-[calc(4.5rem+env(safe-area-inset-bottom))] z-[110] mx-auto w-fit rounded-lg border px-4 py-3 text-center text-sm shadow-lg md:bottom-8';
    document.body.append(line);
    // A status region is read out when its text changes, so it goes in after.
    requestAnimationFrame(() => (line.textContent = text));
    line.animate([{ opacity: 0, transform: calm() ? 'none' : 'translateY(8px)' }, {}], { duration: 200, easing: 'ease-out' });
    setTimeout(() => {
        line.animate([{}, { opacity: 0 }], { duration: 200, fill: 'forwards' }).finished.then(() => line.remove());
    }, 4000);
}

/** Runs `draw` with `t` going from 0 to 1 over `seconds`, then says `after`. `still` is the `t` of the still picture. */
function play(seconds: number, still: number, draw: (frame: Frame) => void, after: string, onEnd?: () => void) {
    if (playing) return;
    playing = true;
    const canvas = document.createElement('canvas');
    canvas.setAttribute('aria-hidden', 'true');
    canvas.style.cssText = 'position:fixed;inset:0;width:100%;height:100%;z-index:100';
    document.body.append(canvas);
    const scale = Math.min(window.devicePixelRatio, 2);
    const [width, height] = [window.innerWidth, window.innerHeight];
    canvas.width = width * scale;
    canvas.height = height * scale;
    const ctx = canvas.getContext('2d')!;
    ctx.scale(scale, scale);

    let frame = 0;
    let timer: ReturnType<typeof setTimeout>;
    const end = () => {
        if (!playing) return;
        playing = false;
        cancelAnimationFrame(frame);
        clearTimeout(timer);
        window.removeEventListener('keydown', end);
        canvas.remove();
        onEnd?.();
        say(after);
    };
    canvas.addEventListener('pointerdown', end);
    window.addEventListener('keydown', end);

    if (calm()) {
        draw({ ctx, width, height, t: still, dt: 0 });
        timer = setTimeout(end, 2500);
        return;
    }
    const start = performance.now();
    let last = start;
    // Ends on time even in a tab that stopped drawing.
    timer = setTimeout(end, seconds * 1000 + 100);
    const step = (now: number) => {
        const t = Math.max(0, (now - start) / 1000 / seconds);
        if (t >= 1) return end();
        draw({ ctx, width, height, t, dt: Math.min(0.05, Math.max(0, now - last) / 1000) });
        last = now;
        frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
}

/** The jump to light speed. */
export function warp() {
    const stars = Array.from({ length: 420 }, () => ({
        angle: Math.random() * TAU,
        off: 0.04 + Math.random() * 0.9,
        z: 0.05 + Math.random() * 0.95,
        color: pick(COLORS),
    }));
    play(
        3.6,
        0.5,
        ({ ctx, width, height, t, dt }) => {
            const cover = ramp(t, 0, 0.12) * (1 - ramp(t, 0.86, 1));
            const speed = 0.04 + 1.5 * ramp(t, 0.15, 0.5) * (1 - ramp(t, 0.72, 0.92));
            const reach = Math.hypot(width, height) / 2;
            ctx.clearRect(0, 0, width, height);
            ctx.globalAlpha = cover;
            ctx.fillStyle = MIDNIGHT;
            ctx.fillRect(0, 0, width, height);
            ctx.lineCap = 'round';
            for (const star of stars) {
                star.z -= speed * dt;
                if (star.z < 0.05) star.z += 0.95;
                // Its trail starts where it was a moment ago.
                const near = (star.off * reach * 0.22) / star.z;
                const far = (star.off * reach * 0.22) / (star.z + 0.012 + speed * 0.11);
                const [x, y] = [Math.cos(star.angle), Math.sin(star.angle)];
                ctx.globalAlpha = cover * Math.min(1, (1 - star.z) * 1.6);
                ctx.strokeStyle = star.color;
                ctx.lineWidth = 0.6 + (1 - star.z) * 1.6;
                ctx.beginPath();
                ctx.moveTo(width / 2 + x * far, height / 2 + y * far);
                ctx.lineTo(width / 2 + x * near, height / 2 + y * near);
                ctx.stroke();
            }
        },
        "Back from hyperspace. Your sites didn't notice a thing.",
    );
}

/** The page's own cards fall into a black hole, and come back. */
export function blackHole() {
    if (playing) return;
    const seconds = 5;
    const [cx, cy] = [window.innerWidth / 2, window.innerHeight / 2];
    const falling = calm()
        ? []
        : [...document.querySelectorAll<HTMLElement>('main [data-slot="card"], main dl > div, header h1, header [data-slot="button"]')]
              .map((element) => ({ element, box: element.getBoundingClientRect() }))
              .filter(({ box }) => box.width > 0 && box.bottom > 0 && box.top < window.innerHeight)
              .slice(0, 40)
              .map(({ element, box }, index) => {
                  const [dx, dy] = [cx - (box.left + box.width / 2), cy - (box.top + box.height / 2)];
                  const spin = 140 + (index % 4) * 50;
                  const gone = `translate(${dx}px, ${dy}px) rotate(${spin}deg) scale(0)`;
                  return element.animate(
                      [
                          { transform: 'none', offset: 0, easing: 'ease-in' },
                          { transform: 'none', offset: 0.12 + (index % 6) * 0.025, easing: 'cubic-bezier(0.6, 0, 0.9, 0.4)' },
                          { transform: gone, offset: 0.55, easing: 'linear' },
                          { transform: gone, offset: 0.74, easing: 'cubic-bezier(0.16, 1, 0.3, 1)' },
                          { transform: 'none', offset: 1 },
                      ],
                      { duration: seconds * 1000 },
                  );
              });

    const dust = Array.from({ length: 700 }, () => ({
        angle: Math.random() * TAU,
        off: 1.35 + Math.random() ** 1.6 * 2.2,
        color: pick(['#F7F5FF', '#B399FF', '#B399FF', '#F58CC7', '#FFC16D']),
    }));
    play(
        seconds,
        0.5,
        ({ ctx, width, height, t, dt }) => {
            const size = ramp(t, 0, 0.3) * (1 - ramp(t, 0.72, 0.86));
            const radius = Math.min(width, height) * 0.11 * size;
            ctx.clearRect(0, 0, width, height);
            ctx.globalAlpha = 0.55 * size;
            ctx.fillStyle = MIDNIGHT;
            ctx.fillRect(0, 0, width, height);
            if (radius < 0.5) return;
            ctx.save();
            ctx.translate(cx, cy);
            ctx.rotate(-0.3);
            const disk = (front: boolean) => {
                for (const speck of dust) {
                    const y = Math.sin(speck.angle);
                    if (y > 0 !== front) continue;
                    ctx.globalAlpha = size * 0.9;
                    ctx.fillStyle = speck.color;
                    ctx.beginPath();
                    ctx.arc(Math.cos(speck.angle) * speck.off * radius, y * speck.off * radius * 0.26, 1.3, 0, TAU);
                    ctx.fill();
                }
            };
            for (const speck of dust) speck.angle += (dt * 5) / speck.off ** 1.5;
            disk(false);
            ctx.globalAlpha = 1;
            ctx.fillStyle = '#000';
            ctx.beginPath();
            ctx.arc(0, 0, radius, 0, TAU);
            ctx.fill();
            // Light from behind, bent all the way round.
            for (const [line, alpha] of [
                [14, 0.12],
                [6, 0.3],
                [2, 1],
            ]) {
                ctx.globalAlpha = alpha * size;
                ctx.strokeStyle = '#DFCFFF';
                ctx.lineWidth = line;
                ctx.beginPath();
                ctx.arc(0, 0, radius * 1.08, 0, TAU);
                ctx.stroke();
            }
            disk(true);
            ctx.restore();
        },
        'Nothing was deleted. Information is conserved.',
        () => falling.forEach((animation) => animation.cancel()),
    );
}

/** The one the app is named after. */
export function supernova() {
    const pieces = Array.from({ length: 520 }, () => ({
        angle: Math.random() * TAU,
        // Most of it in a shell, some trailing behind.
        speed: Math.random() < 0.6 ? 0.75 + Math.random() * 0.25 : Math.random() * 0.8,
        size: 0.6 + Math.random() * 1.8,
        color: pick(COLORS),
    }));
    play(
        4.2,
        0.55,
        ({ ctx, width, height, t }) => {
            const cover = ramp(t, 0, 0.1) * (1 - ramp(t, 0.84, 1));
            const reach = Math.hypot(width, height) * 0.55;
            const burst = 0.3;
            ctx.clearRect(0, 0, width, height);
            ctx.globalAlpha = cover;
            ctx.fillStyle = MIDNIGHT;
            ctx.fillRect(0, 0, width, height);
            ctx.save();
            ctx.translate(width / 2, height / 2);
            const glow = (radius: number, color: string, alpha: number) => {
                const light = ctx.createRadialGradient(0, 0, 0, 0, 0, radius);
                light.addColorStop(0, color);
                light.addColorStop(1, 'transparent');
                ctx.globalAlpha = cover * alpha;
                ctx.fillStyle = light;
                ctx.fillRect(-radius, -radius, radius * 2, radius * 2);
            };
            if (t < burst) {
                // The star swells, then falls in on itself.
                const core = 26 * ramp(t, 0.02, 0.18) * (1 - 0.88 * ramp(t, 0.2, burst)) + 1;
                glow(core * 5, '#FFC16D', 0.7);
                ctx.globalAlpha = cover;
                ctx.fillStyle = '#FFF1D1';
                ctx.beginPath();
                ctx.arc(0, 0, core, 0, TAU);
                ctx.fill();
            } else {
                const age = (t - burst) / (1 - burst);
                const spread = 1 - (1 - age) ** 3;
                // Grows and fades smoothly, so nothing flashes.
                glow(reach * 0.55 * spread + 30, '#B399FF', 0.5 * (1 - age));
                glow(70 * (1 - age) + 14, '#F7F5FF', 0.9 * (1 - age * 0.7));
                ctx.globalAlpha = cover * 0.6 * (1 - age);
                ctx.strokeStyle = '#DFCFFF';
                ctx.lineWidth = 2;
                ctx.beginPath();
                ctx.arc(0, 0, reach * spread, 0, TAU);
                ctx.stroke();
                for (const piece of pieces) {
                    const off = reach * 0.92 * piece.speed * spread;
                    ctx.globalAlpha = cover * (1 - age * 0.75);
                    ctx.fillStyle = piece.color;
                    ctx.beginPath();
                    ctx.arc(Math.cos(piece.angle) * off, Math.sin(piece.angle) * off, piece.size, 0, TAU);
                    ctx.fill();
                }
            }
            ctx.restore();
        },
        'The oxygen you’re breathing came from one of those.',
    );
}
