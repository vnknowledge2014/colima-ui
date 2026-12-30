# DESIGN.md — ColimaUI Website

## Overview
Native desktop control plane website using Frost and slate minimalism, an opening launch film stage, live product fragments, and NixOS support for ColimaUI v0.4.0.

## Colors
- Light: canvas `#f7f9fa`, surface `#ecf0f2`, sunk `#dfe6e9`, ink `#1f3038`, ink-2 `#384b54`, muted `#4a5a62`, accent `#0b6671`, accent-ink `#ffffff`, link `#0b6671`, ok `#166246`, warn `#8a4b06`.
- Dark: canvas `#0e1519`, surface `#162026`, sunk `#0a1013`, ink `#eef4f6`, ink-2 `#c7d5da`, muted `#9cb0b8`, accent `#4ec6d1`, accent-ink `#081619`, link `#4ec6d1`, ok `#65d4a6`, warn `#f0b365`.

## Typography
- Display: Switzer 600, tracking `-0.04em`, leading `0.95`, sentence case.
- Body: Switzer 400–500, `17px` base, leading `1.5`, max `65ch`.
- Mono: `ui-monospace` strictly inside `<code>`, `<pre>`, `<kbd>`, `<samp>` with `tabular-nums`.

## Layout
- 4px grid. Margins `clamp(16px, 3vw, 32px)`. Desktop max `1376px`.
- Story order: launch film hero stage (`opening-film`), feature demo + interactive cockpit + 5 surfaces, sticky SVG architecture, slider stat field, tabbed OS install (macOS/Linux/NixOS/Agents), sticky FAQ, inline blank CTA.
- Mobile (`<= 640px`): single stack, `>= 44px` tap targets, zero horizontal overflow.

## Elevation & Depth
- Flat tonal surface steps (`canvas -> surface -> sunk`) with zero resting shadows and zero gradients.
- Hairline borders appear strictly inside `[data-ui]` product fragments and real data tables.

## Shapes
- Uniform `4px` radius across buttons, inputs, tiles, media frames, and SVG nodes. No pill soup.

## Components
- Plain top nav (wordmark, 4 links, EN/VI, theme toggle, 1 CTA) with native `popover` mobile menu.
- Interactive `[data-ui]` fragments: cinema player (chapter seek, mute, replay), Container Mode switcher, System-1 router, and OS install tabs.
- Native `<details>` accordion tiles that fill with accent color when open.

## Motion & Game-Feel
- GSAP ScrollTrigger opening-film stage (`stage.js`/`stage.css`, Lenis smoothing on desktop) plus CSS `view()` entry animations.
- `180ms` ease-out control feedback. `prefers-reduced-motion: reduce` rests at finished state instantly.

## Do's and Don'ts
- Do: keep headings <= 2 lines, use real screenshots/video, hold WCAG AA >= 4.5:1, verify provenance.
- Don't: use purple gradients, glassmorphism, resting shadows, emoji chrome, eyebrow chips, or hype copy.