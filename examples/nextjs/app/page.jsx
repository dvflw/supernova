// Preview data test.
import { status } from "../lib/status";

export const dynamic = "force-dynamic";

export default async function Home() {
  const now = await status();
  return (
    <main>
      <h1>Next.js on Supernova</h1>
      <p>Rendered at {now.now} on Node.js {now.node}.</p>
      <pre>{JSON.stringify(now, null, 2)}</pre>
    </main>
  );
}
