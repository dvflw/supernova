export const metadata = { title: "Supernova Next.js test", robots: { index: false } };

export default function Layout({ children }) {
  return (
    <html lang="en">
      <body style={{ fontFamily: "system-ui", maxWidth: 640, margin: "3rem auto", padding: "0 1rem" }}>{children}</body>
    </html>
  );
}
