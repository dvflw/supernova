import { Head } from '@inertiajs/react';

// Laravel for Rust passes the failure as an `error` prop; shared props may be missing here.
type ErrorProps = {
    error: { status: number; message?: string };
};

export default function Error({ error }: ErrorProps) {
    return (
        <>
            <Head title={`${error.status}`} />
            <main className="flex min-h-screen flex-col items-center justify-center gap-2">
                <h1 className="text-4xl font-semibold">{error.status}</h1>
                {error.message ? <p className="text-muted-foreground">{error.message}</p> : null}
            </main>
        </>
    );
}
