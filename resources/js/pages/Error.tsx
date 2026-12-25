import { Head } from '@inertiajs/react';
import { useRef, useState } from 'react';

import { Wordmark } from '@/components/logo';
import { Astronaut } from '@/components/space-art';
import { Button } from '@/components/ui/button';
import { calm } from '@/lib/motion';

// Laravel for Rust passes the failure as an `error` prop; shared props may be missing here.
type ErrorProps = {
    error: { status: number; message?: string };
};

const radio = [
    'Houston, we have a 404.',
    'Has anyone seen my shuttle?',
    'The view is great. The signal is not.',
    'I was told there would be a page here.',
    'Okay, I am a little dizzy now.',
];

export default function Error({ error }: ErrorProps) {
    const lost = error.status === 404;
    return (
        <>
            <Head title={`${error.status}`} />
            <div className="horizon" aria-hidden />
            <main className="flex min-h-screen flex-col items-center justify-center gap-2 p-4 text-center">
                <Wordmark className="mb-6 h-6" />
                {lost ? <Lost /> : null}
                <h1 className="text-4xl font-bold">{error.status}</h1>
                {lost ? (
                    <p className="text-muted-foreground">There's nothing at this address. The page may have moved or been deleted.</p>
                ) : error.message ? (
                    <p className="text-muted-foreground">{error.message}</p>
                ) : null}
                {/* A full load, because what failed may be the app itself. */}
                <Button asChild variant="outline" className="mt-4">
                    <a href="/">Back to the dashboard</a>
                </Button>
            </main>
        </>
    );
}

/** An astronaut adrift. A push sends them spinning, and they have opinions. */
function Lost() {
    const [pushes, setPushes] = useState(0);
    const body = useRef<HTMLSpanElement>(null);
    const push = () => {
        setPushes(pushes + 1);
        if (calm()) return;
        body.current?.animate([{ transform: 'none' }, { transform: `rotate(${pushes % 2 ? -360 : 360}deg)` }], {
            duration: 1400,
            easing: 'cubic-bezier(0.16, 1, 0.3, 1)',
        });
    };
    return (
        <>
            <button type="button" onClick={push} aria-label="Push the lost astronaut" className="cursor-grab rounded-xl p-2 active:cursor-grabbing">
                <span className="drift block">
                    <span ref={body} className="block">
                        <Astronaut />
                    </span>
                </span>
            </button>
            <p role="status" className="text-muted-foreground min-h-5 font-mono text-xs">
                {pushes > 0 ? radio[(pushes - 1) % radio.length] : ''}
            </p>
        </>
    );
}
