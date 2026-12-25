export const revalidate = 60;

export default function Cached() {
  return <main><h1>Cached</h1><p id="made">{new Date().toISOString()}</p></main>;
}
