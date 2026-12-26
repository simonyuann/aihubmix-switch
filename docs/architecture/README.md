# AIHub Switch architecture

[Decisions](decisions.md) · [Work queue](backlog.md) · [Verification log](progress.md)

Start from the state you need to change. Identify its writer below and the readers that must observe the new state. An IPC message, query cache, or projected client file is rarely the writer. Use a worktree per parallel change and keep a change to a shared contract together with its consumers and fixtures.

## Product and constraints

The desktop client signs a user into AIHub, binds model groups and keys to tools, and can manage other providers when enabled. It manages external clients, their native configuration, model catalogs, sessions, usage, prompts, skills, plugins, MCP servers, updates and client localization. Its two WebViews and native menu share a Rust process. A web-only page cannot exercise native activation.

The old renderer was replaced in `64d2fb4`. The desktop client subsequently integrated CC Switch through `0d9f932` while retaining the AIHub account and product boundary. The transport work through `f836271` separates Codex's use of a local listener from the route AIHub takes to reach its own service. Older validation notes in `docs/` record decisions at specific releases. Current entrypoints, fixtures and wire contracts take precedence.

## Dependency map

The arrows show who calls whom on the primary paths. Event delivery is shown separately. The native module graph also has reverse references, tracked in the work queue.

```mermaid
flowchart TD
  M["main.tsx / App / CcWorkspace"] --> A["AccountContext and feature hooks"]
  M --> U["components / shared UI"]
  A --> Q["lib/query and queryClient"]
  Q --> B["lib/api"]
  A --> B
  T["tray-panel"] --> TA["tray-panel/api"]
  TA --> G["lib.rs invoke gate and product_policy"]
  B --> G
  G --> C["commands"]
  G --> H["aihubmix dispatch"]
  H --> HS["Backend / Store / payments"]
  H --> P["services/provider"]
  C --> P
  C --> SC["session_manager / MCP / plugin services"]
  P --> D["database and DAO"]
  P --> V["mode/controller and operation"]
  V --> F["live projections and native client files"]
  V --> L["ProxyService and listener"]
  L --> R["handlers / provider_router / forwarder"]
  R --> N["protocol adapters, HTTP clients and upstream pool"]
  R --> W["response processing and usage logging"]
  W --> D
  HS --> N
  C --> E["Tauri events"]
  E -.-> A
  E -.-> T
```

Paths below start at `src/` for TypeScript and `src-tauri/src/` for Rust. The renderer is React with TypeScript and Vite. TanStack Query manages remote snapshots, React contexts coordinate UI sessions, i18next owns translations, and Tailwind + Radix primitives provide UI behavior. Rust uses Tauri 2, Tokio, SQLite, serde, and native file formats. Keep the following boundaries when adding features.

| Change | Authoritative owner and contract | Scope that travels with the change |
| --- | --- | --- |
| Login, account, group keys and wallet | `aihubmix/{service,store,types,payments}`. Platform state under `platform/state-v2.json`, credentials handled by the native store | `lib/api/aihubmix.ts` and `contexts/AccountContext.tsx` consume snapshots. Keep wallet balance separate from key quota. Do not replay payment mutations |
| Entitlements and owner checks | `product_policy.rs`, Tauri invoke gate in `lib.rs`, resource owner checks in platform commands | Advanced providers still require login. OAuth identities for client tools and the platform session have different lifetimes. Recovery authorization is synchronous and scoped |
| Provider cards and group application | `aihubmix/tools.rs` and `draft.rs` produce service-owned projections, `services/provider` validates, persists and coordinates activation | App IDs, group identity, binding checks and legacy projections must round trip. Preserve the simple and advanced paths |
| Definitions and usage history | `database/schema.rs` and `database/dao` own `cc-switch.db`, transactions and read-cache invalidation | `store::AppState` wires the database and long-lived services. Preserve malformed-row isolation, schema upgrade recovery, backup/import compatibility and usage semantics |
| Device state and file ownership | `mode/state.rs` owns `live-state.json`. `mode/current` resolves actual and fallback modes. `mode/contract` describes projections. `mode/operation` records pending writes and recovery | `live` and per-tool configuration adapters serialize updates. Respect user edits, lock order and crash recovery. Keep provider selection distinct from local file state |
| Settings, home and environment | `settings.rs` owns local preferences, `config.rs` resolves paths and atomic writes. `app_config` owns application identifiers and capabilities | UI drafts, saved settings, process environment and synchronized configuration have different writers. Support custom directories and legacy names |
| Local routing and network | `services/proxy.rs` controls listeners. `proxy/http_client` selects egress. `proxy/forwarder` and provider adapters own dispatch and failover | Preserve explicit proxy selection, loopback bypass, direct Codex, tray persistence, request compression, chunk upload, cancellation, streaming and ambiguous delivery handling |
| Response and observability | `proxy/error` and protocol mappers own HTTP status and wire bodies. `proxy/usage` parses frames. `usage.rs` owns decimal cost and token semantics. `database/usage` owns persistence and read projections. Native log sanitization and `lib/frontendLogger.ts` protect different sinks | Preserve raw upstream diagnostics separately from public errors. Keep authorization headers, URLs with secrets and request bodies out of fixtures and logs |
| Session data, add-ons and sync | `session_manager` owns transcript readers, `services/session_usage*` owns incremental usage. `services/{mcp,skill,plugin_manager}` coordinate client adapters. `sync_protocol` specifies snapshots shared by WebDAV and S3 | Keep source and account scoping. Distinguish cached text, referenced image lifetimes and usage aggregates. Preserve endpoint-specific and OS-specific formats |
| Renderer state and visual language | `lib/query` and `lib/api` supply data. `components/ui` supplies primitives, `components/shell` desktop chrome, feature folders own presentation. `index.css` and Tailwind define tokens | Query prefixes, partial updates, `useTauriEvent` cleanup, accessibility, theme and eight locales are part of the change surface. Keep the standalone tray entry small |
| Build, launch and distribution | `src-tauri/build.rs` builds Swift/C and Windows C# launch helpers. `src-tauri/resources` embeds localization and image tooling. `product.rs` owns supported install targets | `scripts/*.mjs`, `deploy/download-station` and `.github/workflows` independently consume release artifacts. Preserve bundle IDs, portable compatibility, signing, target names and update manifests |

### State and lifetime

| State | Authoritative writer | Lifetime and readers |
| --- | --- | --- |
| App order, names and command line identity | `config/appSpecs`, `appConfig` and `cliTools` | Static app capabilities, display names and tool mapping serve distinct decisions. Persist only user order and preferences |
| Tool installations | `tooling` resolves native tools. `hooks/useToolInstallState` owns pending work and probes | The sidebar, Apps page and confirmation dialogs observe the same results. The IPC adapter alone publishes native progress |
| Renderer appearance | `lib/theme` resolves saved and system choices. The main provider changes preference | A tray window rereads preference before layout. Toasts and editors reflect the applied scheme. The browser can deny local storage access |
| Transcript | `lib/query/sessionCache` and the query cancellation signal | One active read owns a partial snapshot. The cached projection survives a view. Persisted messages stay in the native client files |
| Global proxy | `services/global_proxy` orders saves with reloads. `proxy/http_client` publishes a client generation | A manual selection takes precedence. The per-destination route evaluates platform preferences. No settings writes on normal request fallback |
| Provider profiles | `services/profile` gates coordinated operations. `store::AppState` dispatches the worker | A cancelled waiter does not free a running writer. The tray and settings share a gate. A universal-provider edit uses a separate gate |
| MCP | `services/mcp` owns merge semantics. The database coordinates whole-store replacement and MCP mutations | One critical section spans reading, changing native files and committing data. Do not acquire the application switch lock from inside it |
| Claude official sign-in | `services/claude_account/snapshot` and the selected provider pointer | The journal survives interruption until a consistent owner and completed publication can be verified. Read errors preserve the evidence |
| Sync snapshots | `services/sync_protocol` | One archive format and set of size limits. Transport-specific code authenticates and sends objects. Restore rehydrates local projections |

## Work in parallel

1. Select a row in the [queue](backlog.md). Search production callers, string-based commands, event listeners, serialized names, mocks and downstream package scripts. Keep shared files like `lib.rs` and `CcWorkspace.tsx` under one integrator during a batch.
2. Capture a focused baseline. Use an isolated home for native tests. Reproduce failure and success paths with synthetic fixtures. Never point tests at a live provider or a real configuration directory.
3. Change the owner and all consumers, remove obsolete helpers, and keep compatibility at the serialization or IPC boundary. Split work when two changes can be safely reverted independently. Avoid speculative abstraction around protocol differences.
4. Have a separate reader check the diff and caller search. Run affected tests, then the integration gates in [the verification log](progress.md). Record retained exceptions and decisions. Review combined diffs before merging lanes that touched shared modules.

## Inspect dependencies before editing

Run these commands at the repository root with the isolated test environment described in [the verification log](progress.md). Set the report path in each terminal if the suites run separately.

```sh
export AIHUB_ARCH_REPORT_DIR="$(mktemp -d)"
pnpm exec vitest run tests/lib/frontendArchitecture.test.ts
cargo test --manifest-path src-tauri/Cargo.toml --locked --test integration architecture::native_ownership
node scripts/architecture-map.mjs "$AIHUB_ARCH_REPORT_DIR"
node scripts/architecture-map.mjs "$AIHUB_ARCH_REPORT_DIR" services::sync_protocol
```

The first two tests enforce ownership and export their exact inputs. The first Node invocation creates `architecture.json` with each side's modules, edges and cyclic groups. The last invocation prints a single module's path, dependencies, dependants and group. Use the module ID from the inventory. The reports are generated outside Git to avoid committing a second version of source structure.

Renderer cycles include eager imports. Type references and lazy dependencies remain visible. The Rust pass maps explicit paths to their longest file prefix, combining platform configurations. Macro expansion, trait dispatch and the target of a reexport can change actual reachability. Review each cross-owner edge at its call site before splitting work.
