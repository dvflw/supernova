import { Head } from '@inertiajs/react';

export default function Error({ status, message }: { status: number; message?: string }) {
    return (
        <>
            <Head title={`${status}`} />
            <main className="flex min-h-screen flex-col items-center justify-center gap-2">
                <h1 className="text-4xl font-semibold">{status}</h1>
                {message ? <p className="text-muted-foreground">{message}</p> : null}
            </main>
        </>
    );
}
