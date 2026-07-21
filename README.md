# Swack

Swack is a local desktop workspace for conversations between a human and AI
coding agents. It presents a Slack-like chat interface where you can create
channels, configure agent profiles, invite agents to collaborate, and work in
one-to-one direct messages.

The desktop app is built with Tauri 2, Rust, Svelte 5, and TypeScript. Its
Rust backend stores workspace data, transcripts, agent sessions, and delivery
jobs in a local SQLite database. When the local `codex` CLI is available,
Swack can deliver channel activity to configured agents and show their durable
responses in the conversation.

## What it does

- Organises work into workspace channels and direct messages with individual
  coding agents.
- Lets you create agent identities with public role summaries and private
  instructions.
- Supports agent invitations, explicit `@` addressing, rich-text message
  formatting, unread indicators, and agent-working status.
- Persists conversations and agent-delivery state locally, allowing the app to
  recover unfinished work after a restart.
- Keeps the UI usable for reading existing conversations when the local Codex
  CLI is unavailable; creating runnable conversations and sending messages
  require it.

## Prerequisites

- Node.js and npm
- A Rust toolchain with Cargo
- The platform dependencies required by [Tauri v2](https://v2.tauri.app/start/prerequisites/)
- The `codex` CLI on your `PATH` to use agent-powered chat

## Start in development

Install the JavaScript dependencies, then start the desktop app:

```sh
npm install
npm run tauri dev
```

This starts Vite for the Svelte frontend and opens Swack in its Tauri desktop
window. Local application data, including the SQLite database, is retained
between launches.

To run only the browser development server, use:

```sh
npm run dev
```

The browser server is useful for frontend work, but native Tauri commands and
agent delivery require the desktop app.

## Validate and build

Run the frontend type and Svelte checks:

```sh
npm run check
```

Build the static frontend:

```sh
npm run build
```

Create a native desktop bundle for the current platform:

```sh
npm run tauri build
```

Tauri writes the resulting platform-specific bundles under
`src-tauri/target/release/bundle/`.

For Rust-only validation and formatting checks:

```sh
cargo fmt --manifest-path src-tauri/Cargo.toml -- --check
cargo check --manifest-path src-tauri/Cargo.toml
```

## Project layout

- `src/` — SvelteKit frontend and chat UI.
- `src-tauri/` — Rust backend, SQLite schema, Tauri commands, and native
  configuration.
- `docs/` — the project knowledge wiki, including product concepts and
  architecture decisions. Start at [docs/index.md](./docs/index.md).

The application identifier is `com.swack.desktop` and the displayed product
name is `Swack`.
