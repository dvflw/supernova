# Supernova brand

Reference materials for Supernova's visual identity (v1.0). The dashboard's
default style is built from these files.

| File | What it is |
| --- | --- |
| [Supernova-Brand-Guidelines.pdf](Supernova-Brand-Guidelines.pdf) | The brand guidelines: logo use, color, type, voice and product examples. |
| [theme-reference.html](theme-reference.html) | The shadcn/ui theme with every color token in light and dark. Open it in a browser. It embeds the fonts and logos, so it works offline. |
| [supernova.css](supernova.css) | The theme stylesheet exactly as the reference page ships it. |
| [supernova-social.png](supernova-social.png) | Repository and link preview artwork, 1280 × 640. |
| [logos/](logos) | Logo outlines as SVG. |

## Logos

| File | Use |
| --- | --- |
| `supernova-horizontal-on-dark.svg` | Primary logo on dark backgrounds, 220 px wide or more. |
| `supernova-compact-on-dark.svg` / `supernova-compact-on-light.svg` | Compact logo, 128 to 219 px wide. |
| `supernova-mark-on-dark.svg` | The symbol alone, 48 px and up. |
| `supernova-app-icon.svg` | App icon and favicon (uses the micro symbol for 16 to 47 px). |

Leave clear space of a quarter of the symbol's width on every side. Keep the
tilt and proportions, and keep glows, outlines and busy artwork away from the
logo. In ordinary text, write Supernova with a single capital S.

## Color and type

- Purple leads the eye: lavender `#B399FF` for the main action on dark
  surfaces, violet `#6736D9` with white text on light surfaces.
- Keep deployment status colors (running, building, failed, queued, info)
  separate from the brand accent, and always pair them with a visible label.
- Space Grotesk Bold for headlines, Inter for the interface (buttons in Inter
  Bold), DM Mono for technical data such as branches, commits and logs.
- 4 px spacing scale. Corners: 8 px for inputs and buttons, 10 px for cards,
  14 px for dialogs. Focus: a solid 2 px ring with a 2 px offset.

## Space imagery in the dashboard

The guidelines save space imagery for artwork. In the dashboard that means the
edges of the page: a faint sky behind the cards, a horizon on pages without the
sidebar, and line drawings on empty pages. Keep it out of status messages,
errors and anything someone reads to make a decision.

- Move only `transform` and `opacity`, and keep feedback under 250 ms.
- Loop an animation only when something is running, or inside a drawing.
- Keep the sky dark behind the logo, and respect `prefers-reduced-motion`.
- Hidden scenes load on demand (`resources/js/lib/scenes.ts`), so they cost
  nothing until someone finds one. Any click or key ends them.

## Where it lives in the app

| Piece | Location |
| --- | --- |
| Theme (shadcn CSS variables, Tailwind tokens) | `resources/css/theme/supernova.css` |
| Sky, horizon and shared animations | `resources/css/space.css` |
| Empty page drawings | `resources/js/components/space-art.tsx` |
| Fonts (subset WOFF2, SIL OFL 1.1) | `resources/css/fonts/` |
| Logo components (`Wordmark`, `LogoMark`) | `resources/js/components/logo.tsx` |
| Status badges | `Badge` variants `running`, `building`, `failed`, `queued`, `info` |
| Favicon, Apple touch icon, social image | `public/`, registered in `with_head` in `src/app.rs` |
| Dark by default | `class="dark"` on `<html>` in `resources/views/app.html` |

When the brand changes, update the files here first, then copy the token values
into `resources/css/theme/supernova.css`.
