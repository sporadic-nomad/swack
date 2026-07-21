# Swack

## Application

Swack is a desktop team-chat application prototype for durable, multi-agent
coding conversations. The current app is a local, Slack-like chat UI with
channels, direct-message entries, member presence, a member panel, and an
in-memory message composer. 

Messages currently live only in the Svelte page
state; persistence, real-time synchronization, and agent integration are not
implemented yet.

Only other members of chats except user are ai agents.

## Technology stack

- **Desktop shell:** Tauri 2.
- **Native/backend layer:** Rust 2021, managed from `src-tauri/`.
- **Frontend:** Svelte 5 with SvelteKit 2, TypeScript, and Vite 6.
- **Rendering mode:** static SvelteKit adapter with `index.html` fallback;
  SSR is disabled because the app runs inside Tauri.
- **Tauri integrations:** `@tauri-apps/api` and the opener plugin on the
  frontend; `tauri-plugin-opener`, Serde, and `serde_json` in Rust.
- **Planned persistence:** local SQLite, as described in the backend
  architecture plan.
- **Package/build tooling:** npm with the committed `package-lock.json`,
  Cargo with the committed `src-tauri/Cargo.lock`.

## Repository layout

- `src/` — SvelteKit frontend routes and application UI.
- `src/routes/+page.svelte` — current chat interface and its temporary local
  state.
- `src/routes/+layout.ts` — SPA/SSR configuration.
- `static/` — static frontend assets.
- `src-tauri/src/` — Rust entry point and Tauri commands/services.
- `src-tauri/tauri.conf.json` — desktop application, window, bundle, and build
  configuration.
- `docs/` — the app's OKF knowledge wiki.

## Documentation wiki

The `docs/` directory is the knowledge wiki for Swack. It is maintained as an
Open Knowledge Format (OKF) v0.1 bundle, so documentation should be easy for
people and agents to browse, update, diff, and cross-reference. Start with
[`docs/index.md`](docs/index.md) when looking for app knowledge.

Follow these rules when working with the wiki:

- Read the relevant existing concept documents before changing code or adding
  documentation, and update the wiki when an implementation changes durable
  app knowledge.
- Keep one durable concept, decision, workflow, or domain term per Markdown
  file. Use descriptive filenames in lowercase kebab-case.
- Every non-reserved `.md` file under `docs/` must begin with parseable YAML
  frontmatter containing a non-empty `type`. Include `title` and a one-sentence
  `description` as well; add `tags` and an ISO 8601 `timestamp` when useful.
- `index.md` and `log.md` are reserved OKF files. `index.md` is a directory
  listing and must not be treated as a concept document. The bundle-root
  `docs/index.md` may contain only the optional `okf_version: "0.1"`
  frontmatter declaration; keep the rest of the file as Markdown links grouped
  under headings.
- Keep `docs/index.md` current when adding, renaming, or removing concepts.
  Index entries should link to the document and include its short description.
- Link related concepts with standard Markdown links. Prefer links rooted at
  the `docs/` bundle, such as `/definitions.md`, when the link should remain
  stable after a document moves; use relative links such as `./definitions.md`
  when that is clearer for nearby documents.
- Prefer structured Markdown—headings, lists, tables, and fenced code blocks—
  over dense prose. Add a `# Citations` section when a concept makes claims
  based on external material.
- Broken links are acceptable for concepts that are intentionally planned but
  not written yet; do not invent facts to make a link resolve.
- Do not put frontmatter in an index unless it is the bundle-root OKF version
  declaration. Keep implementation plans and architecture documents outside
  `docs/` unless they are deliberately being maintained as wiki concepts.

## Coding conventions

### General

- Use English for code, comments, documentation, and user-facing UI copy.
- Rustdocs is a must. They are used by AI agents, so need to be short but precise;
- Write comments (in both backend and UI code) to explain complicated code or annotate main sections or components. They are used by AI agents and should help agents to understand and explore code, so need to be short but precise;
- Keep changes focused and preserve existing user work in unrelated files.
- Prefer small, readable functions and explicit types over clever abstractions.
- Use two spaces for JavaScript, TypeScript, Svelte, JSON, and CSS; use
  standard `rustfmt` formatting for Rust.
- Keep names descriptive and use `camelCase` for TypeScript variables and
  functions, `PascalCase` for TypeScript/Svelte types and components, and
  `snake_case` for Rust functions and variables.

### Svelte and TypeScript

- Use `<script lang="ts">` in Svelte components.
- Follow Svelte 5 runes conventions for reactive component state, such as
  `$state`, when adding or changing stateful UI.
- Define types for structured data and keep component state narrowly scoped.
- Use Svelte event attributes such as `onclick` and `onkeydown`, matching the
  existing Svelte 5 style.
- Keep UI behavior close to the markup it controls; extract shared logic only
  when it is genuinely reused.
- Keep component-specific styles in the component unless styles are shared by
  multiple routes/components.
- Keep accessibility attributes on interactive controls: use labels for
  icon-only buttons, semantic elements, and keyboard-friendly interactions.
- Run strict Svelte/TypeScript checking after frontend changes.

### Rust and Tauri

- Keep native capabilities behind typed Tauri commands; the UI must not spawn
  shells or manage subprocesses directly.
- Use Serde types for data crossing the frontend/backend boundary.
- Prefer explicit error propagation and actionable error messages over
  panicking in application logic. `expect` is reserved for unrecoverable
  application startup failures.
- Format Rust with `cargo fmt` and keep Tauri configuration changes in
  `src-tauri/tauri.conf.json` or the appropriate capability file.
- For the planned backend, treat the database as the source of truth and keep
  room events immutable and restart-safe; follow the decisions in
  `BACKEND_ARCHITECTURE.md`.

## Pitfalls

### WebKit context-menu activation

- In the macOS Tauri WebView, activating a custom context-menu item can emit
  `pointerdown`, then move focus outside the menu and emit `focusout`, before
  the item receives `click`.
- Do not synchronously unmount a custom context menu from `focusout` while one
  of its items is being activated by a pointer. Keep the menu mounted through
  the pointer gesture and clear the activation guard on `pointerup` or
  `pointercancel`; otherwise the item disappears and its action never runs.
- A test that calls only `fireEvent.click()` does not reproduce this WebKit
  behavior. Context-menu action tests must cover the sequence `pointerdown`, a
  later `focusout`, `pointerup`, and `click`, and verify the route-level result
  such as the confirmation dialog opening.

## Local development and validation

Install dependencies and run the desktop app:

```sh
npm install
npm run tauri dev
```

Useful checks and builds:

```sh
npm run check
npm run build
npm run tauri build
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo check --manifest-path src-tauri/Cargo.toml
```

### Controllable desktop launches

For an agent-controlled desktop test, demo, or recording, launch only a
freshly built bundle from this checkout's `main` commit. macOS can register
multiple apps named "Swack" (including old debug and release bundles), so an
unqualified app-name or bundle-identifier lookup can open a stale artifact.

Before a controlled launch:

1. Confirm that this worktree is on `main` and that every bundle input is
   unmodified from `HEAD` (at minimum `src/`, `static/`, `src-tauri/`,
   `package.json`, `package-lock.json`, `svelte.config.js`, and
   `vite.config.ts`). Documentation-only changes such as this launch guide do
   not affect the bundle. If an app input is modified, stop and ask the user
   instead of switching or discarding work automatically.
2. Make a clean bundle rebuild:

   ```sh
   cargo clean --manifest-path src-tauri/Cargo.toml
   npm run tauri build
   ```

3. Control the app at this exact, absolute bundle path:

   ```text
   /Users/stefanleoniec/projects/swack/src-tauri/target/release/bundle/macos/Swack.app
   ```

   With Computer Use, pass that full path as the `app` value. Never use
   `"Swack"` or `com.swack.desktop` to find or launch a controlled test app.
   Do not use `npm run tauri dev` for this workflow: it is suitable for local
   development but does not give Computer Use an unambiguous app bundle.

The release bundle uses the normal durable application data directory. Its
existing conversations are expected state, not evidence that the UI bundle is
stale. Never clear that data while preparing a demo unless the user explicitly
asks for a reset.

The Tauri development frontend uses port `1420`. The current project has no
dedicated automated test suite; use `npm run check` and the relevant Rust
checks for every change, and manually verify UI behavior in the desktop app.
