---
type: Decision
title: Frontend iconography
description: Swack uses the Lucide Svelte icon set for consistent, accessible interface icons.
tags: [frontend, svelte, ui, icons]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

Use [`@lucide/svelte`](https://www.npmjs.com/package/%40lucide/svelte) for
interface icons. It is the Svelte 5 package for the Lucide icon set and is
available as a production dependency.

# Usage rules

- Import only the named icon components used by a Svelte component, for
  example `import { UserPlus } from "@lucide/svelte"`.
- Use an icon component in place of hand-written inline SVG paths. Existing
  component CSS controls its displayed size, color, and stroke weight.
- The local-user avatar is a supplied static image rather than an interface
  icon. It is stored unchanged at `static/local-user-avatar.png` and is
  decorative because the adjacent text already identifies the local user.
- Give every icon-only control an accessible name on its parent button, then
  mark the decorative icon with `aria-hidden="true"`.
- Keep text glyphs when they are the content itself, such as `#` channel
  prefixes, `@` mentions, and unavailable rich-text labels.

# Related concepts

- [Frontend UI map](./frontend-ui-map.md) - Component ownership and UI-change
  conventions.

# Citations

- [Lucide Svelte package](https://www.npmjs.com/package/%40lucide/svelte) -
  Svelte 5 package and installation documentation.
