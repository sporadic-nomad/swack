---
type: Decision
title: Local diagnostics
description: Swack writes redacted application diagnostics to a stable app-data log file.
tags: [backend, logging, diagnostics, codex]
timestamp: 2026-07-20T00:00:00Z
---

# Decision

Swack initializes Rust tracing during Tauri setup and writes diagnostics to
`logs/swack.log` under Tauri's application-data directory. On macOS for the
current app identifier, the full path is:

```text
~/Library/Application Support/com.swack.desktop/logs/swack.log
```

If the file cannot be opened, Swack falls back to stderr logging for that
process.

## Diagnostic boundaries

Logs are local debugging aids only. They may include:

- stable channel, session, and job IDs;
- finite application and adapter error categories;
- Codex process lifecycle state, such as spawn failure or exit success; and
- redacted provider-stderr presence summaries.

Logs must not include:

- prompt text;
- transcript message text;
- raw provider stdout or stderr;
- provider command output, arguments, or tool results; or
- user-selected filesystem paths.

The default filter records `swack_lib=debug`, `tauri=warn`, and `sqlx=warn`.
`RUST_LOG` may override that filter for local development.

# Related documents

- [Codex adapter process boundary](./codex-adapter-process-boundary.md) -
  Provider-process diagnostics and output filtering.
- [Typed Tauri commands and live-event delivery](./tauri-command-events.md) -
  Frontend-safe command and event payload boundaries.
