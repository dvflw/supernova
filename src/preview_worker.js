// Supernova's Worker for pull request previews. It runs before the site's
// static assets: when the version has a PREVIEW_PASSWORD, visitors give it
// through the browser's sign-in prompt (the dashboard says to use the username "preview";
// any is accepted). Every answer carries
// noindex, so previews stay out of search results.

const encoder = new TextEncoder();

async function digest(text) {
    return crypto.subtle.digest('SHA-256', encoder.encode(text));
}

// Compares hashes of both, so the time taken says nothing about the password.
async function matches(given, expected) {
    const [a, b] = await Promise.all([digest(given), digest(expected)]);
    return crypto.subtle.timingSafeEqual(a, b);
}

function givenPassword(request) {
    const header = request.headers.get('Authorization') || '';
    const [scheme, encoded] = header.split(' ');
    if (!encoded || scheme.toLowerCase() !== 'basic') {
        return null;
    }
    try {
        const decoded = new TextDecoder().decode(Uint8Array.from(atob(encoded), (c) => c.charCodeAt(0)));
        const colon = decoded.indexOf(':');
        return colon === -1 ? null : decoded.slice(colon + 1);
    } catch {
        return null;
    }
}

export default {
    async fetch(request, env) {
        if (env.PREVIEW_PASSWORD) {
            const given = givenPassword(request);
            if (given === null || !(await matches(given, env.PREVIEW_PASSWORD))) {
                return new Response('This preview needs a password.', {
                    status: 401,
                    headers: {
                        'WWW-Authenticate': 'Basic realm="Preview", charset="UTF-8"',
                        'Content-Type': 'text/plain; charset=utf-8',
                        'Cache-Control': 'no-store',
                        'X-Robots-Tag': 'noindex',
                    },
                });
            }
        }

        const response = await env.ASSETS.fetch(request);
        const headers = new Headers(response.headers);
        headers.set('X-Robots-Tag', 'noindex');
        if (env.PREVIEW_PASSWORD) {
            // Shared caches mustn't hand a protected page to someone else.
            headers.set('Cache-Control', 'private, no-store');
        }
        return new Response(response.body, {
            status: response.status,
            statusText: response.statusText,
            headers,
        });
    },
};
