# Next.js example

A small site for trying Next.js on Supernova. Point a Next.js site at this repository (or your copy of it) with `examples/nextjs` as its root directory.

- `/` is rendered for each request, and shows the database and file storage if the site has them.
- `/cached` is kept for 60 seconds.
- `/api/status` says the same as `/`, as JSON.
- `POST /api/visit` adds one to a counter in the database and writes it to one file in storage.
