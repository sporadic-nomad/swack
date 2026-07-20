---
type: Configuration
title: Desktop window configuration
description: Native launch-window defaults for the Swack desktop application.
tags: [desktop, tauri, configuration]
timestamp: 2026-07-20T00:00:00Z
---

# Launch window

Swack creates its main Tauri window from the `app.windows` entry in
[`src-tauri/tauri.conf.json`](../src-tauri/tauri.conf.json). The window uses an
800 by 600 logical-pixel fallback size and starts maximized.

The explicit fallback size remains available if a platform declines
maximization or the application later opens a normal window.

# Related documents

- [Frontend UI map](./frontend-ui-map.md) - Ownership map for the application
  UI rendered inside the desktop window.
