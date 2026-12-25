# Architecture work queue

Use the owner names in the [map](README.md) to choose non-overlapping work. The [log](progress.md) records completed migrations. The following observations come from the `f836271` baseline. IDs are stable even after migration.

## Implementation inventory

| ID | Owner | Evidence and completion test |
| --- | --- | --- |
| B1 | Build | Obsolete `vite.config.mts`, `vitest.config.mts` and `tsconfig.web.json` target deleted renderer paths. Remove after checking real entrypoints and prove both views build |
| U1 | Quota | `QuotaBreakdown` imports time and tone from `QuotaLines`, which renders breakdowns. Remove this cycle and prevent new eager cycles |
| U2 | Design system | Six editor files maintain separate theme observers. Public dialog and field rules are imported from MCP by unrelated features. Migrate callers and test theme, focus and form events |
| U3 | Design system | Dialog and sheet primitives pull in the page header and balance UI. Separate window geometry and presentation without losing drag areas or title semantics |
| Q1 | Query | OpenCode invalidation varies between live projections, providers, deep links and workspace. Move cache keys and invalidation out of app hooks, retain exact prefix and edition semantics |
| Q2 | Sessions | Query imports turn construction from a component. Single and batch deletion separately update caches. Separate construction from rendering and evict only successful identities including transcript chunks |
| C1 | Platform IPC | `dispatch<T>(string, unknown)` lets callers assert any response. Type each command once, update every caller and preserve nulls, omission and errors |
| C2 | Tauri | Registration, invocation and direct imports span two windows. Compare real command names and move ad hoc access into their domain APIs |
| N1 | Transport | `hyper_client` and `upstream_pool` mutually import stream and response types. Return lower-level results and keep response conversion at the client |
| N2 | HTTP | Status mapping and rewritten JSON header construction repeated across protocol handlers. Test invalid status, streaming and raw log semantics |
| I1 | Identity | Service card identifiers parsed in different layers. Share formatting and classification with owner, malformed and legacy fixtures |
| D1 | Database | Provider loading queries endpoints twice. Test normal and failover lookup, ordering and invalid rows |
| D2 | MCP | Whole-row saves from old import snapshots risk overwriting app flags. Use atomic app-scoped writes and verify counts and existing fields |
| L1 | Logging | Application entrypoint owns native URL/error scrubbing. Move implementation and tests behind a pure log boundary, migrate callers and keep different sink policies |
| R1 | Native modules | Snapshot recovery and switching call each other. Official account commands and card refresh use one another's state and runners. Check ownership, lock order, transaction and recovery contracts |
| R2 | Data direction | Database imports service SQL policy, cache and sync hooks. Service code calls command helpers. Remove separable reverse references without changing transactions or lifecycle |
| E1 | Product settings | Repeated platform URL and configuration authority, command-side settings write policies. Distinguish URL validation from canonical defaults, preserve legacy migrations |

## Current verification and follow-ups

| Work | Status | Next evidence |
| --- | --- | --- |
| B1, U1, Q1, Q2, C1, C2 | Migrated and focused tests passed | Full combined typecheck, build and suites |
| U2, U3 | Shared controls and chrome migrated | Recheck disabled or removed focus targets and combined windows |
| N1, R1, I1, E1, D1, L1 | Native owners migrated | Run integrated native suites and guard repaired edges |
| N2 | Status and JSON handling migrated | Verify encoded opaque and streamed body behavior, usage accounting and header integrity |
| D2 | Import transactions migrated | Review native writer lock ordering and partial failures |
| R2 | In progress | Remove data-to-service SQL and service-to-command tool dependencies |
| R3 | Queued | Ensure a failed snapshot journal read cannot be mistaken for a new installation |
| G1 | In progress | Publish reproducible dependency maps and enforce new boundaries in CI |

## Decisions needing explicit evaluation

* A recovery view can run before account initialization. Changing logged-out grants, native menu access or updater authorization could expose privileged commands. Evaluate a minimal recovery-only policy with product approval before widening access.
* Investigate native credential-bearing provider responses and outside callers before deleting or restricting an existing IPC surface. Preserve externally consumed fields until the contract is established.
* Keep the current database, live state, secrets storage and upstream protocol versions. Splitting the Rust crate, changing file formats or removing cross-platform support requires a separate migration decision.
* The initial native syntax scan joins a large set of modules through root paths, callbacks and reexports. Treat this as unresolved work. Inspect directed links individually before changing ownership. No cycle is approved by this inventory.
