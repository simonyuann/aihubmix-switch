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
| B2 | TypeScript | Explicit types, symbol-aware IPC and library, configuration and utility boundaries |
| U4 | Desktop runtime | Align first-paint scheme, focus and fallback paths. Isolate tool probe ownership and installations from the Apps page |
| S1 | Synchronization | Give the archive, transfer timeout, object budgets and safe-error policy explicit owners without changing wire format |
| G1 | Graph and rules | Provide reproducible module and state maps and enforce repaired directions, including child modules |

## Current verification and follow-ups

| Work | Status | Next evidence |
| --- | --- | --- |
| B1, B2, U1, U2, U3, Q1, Q2 | Migrated and focused tests passed | Combined renderer typecheck, build and suites |
| C1, C2 | 399 named commands and typed platform operation map | Dispatch payload and operation fixtures landed in `20ed625`. Run with every contract change |
| U4 | Shared theme and install state migrated | Verify CSP and both production entry points |
| N1, R1, I1, E1, D1, L1 | Native owners migrated | Rerun integrated native tests after the new guard and policy changes |
| N2 | Decoded, opaque and rewritten paths migrated | WebSocket repeated 80 times at `6660539`. Keep compressed and opaque responses covered |
| D2 | Import, merge, projection and database replacement gates migrated | Verify contention and lock order under combined suites |
| R2 | Tooling, serial jobs, terminal, image hook, pricing and classification migrated | Inspect residual DB bootstrap, storage and command references separately |
| R3 | Journal and account reconciliation cases implemented | Verify inaccessible, missing, incompatible and partially committed cases |
| S1 | Both storage providers migrated | Check archive bounds, transport errors and backward compatibility |
| G1 | Renderer and native guards run in the existing test targets | [Generate the inventory](README.md#inspect-dependencies-before-editing) and inspect the remaining native group |

## Open accounting findings

* `66897e1` isolates malformed decimal rows during pre-prune backfill and preserves database errors. Check tier synthesis errors separately before extending the skip policy.
* A session and its matching proxy log may fall on different sides of a rollup cutoff. Validate overlap at midnight and after a rebuild. Avoid retroactive changes to totals that lack request-level evidence.

## Decisions needing explicit evaluation

* A recovery view can run before account initialization. Changing logged-out grants, native menu access or updater authorization could expose privileged commands. Evaluate a minimal recovery-only policy with product approval before widening access.
* Investigate native credential-bearing provider responses and outside callers before deleting or restricting an existing IPC surface. Preserve externally consumed fields until the contract is established.
* Keep the current database, live state, secrets storage and upstream protocol versions. Splitting the Rust crate, changing file formats or removing cross-platform support requires a separate migration decision.
* Review the remaining native group of 222 files. Prioritize the three database notifications to auto-sync services and the pricing bootstrap. Moving those effects requires checking initialization order, notification lifetime and on-disk migration behavior. The inventory grants no cycle exceptions.

## Review after the 1.3.1 candidate

* Remote restore currently means fetching the latest valid snapshot. The queue rejects local profile changes while waiting, but a different device could change a snapshot after preview. Decide whether confirming a preview must pin that exact manifest. Cover preview drift, legacy callers, both backends and overwrite behavior together. Atomic cross-device writes would also need conditional remote storage operations.
* Review how persistent database diagnostics are presented in sync settings. Keep local recovery locations useful while preventing sensitive diagnostic text from leaking into screenshots or logs.
* The Apps page reuses completed versions during a manual refresh. Test a partially finished refresh that crosses the ten-minute cache lifetime and check installation metadata after an external upgrade.
