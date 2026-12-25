import { Head } from '@inertiajs/react';
import type { ReactNode } from 'react';

import { Wordmark } from '@/components/logo';
import { Toast } from '@/components/toast';
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from '@/components/ui/card';

export default function AuthLayout({ title, description, children }: { title: string; description?: ReactNode; children: ReactNode }) {
    return (
        <>
            <Head title={title} />
            <div className="horizon" aria-hidden />
            <main className="flex min-h-screen items-center justify-center p-4">
                <div className="w-full max-w-sm">
                    <Wordmark className="mx-auto mb-8 h-6" />
                    <Card>
                        <CardHeader>
                            <CardTitle>{title}</CardTitle>
                            {description ? <CardDescription>{description}</CardDescription> : null}
                        </CardHeader>
                        <CardContent>{children}</CardContent>
                    </Card>
                </div>
            </main>
            <Toast />
        </>
    );
}
