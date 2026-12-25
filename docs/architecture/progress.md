# Verification and migration log

## Baseline

Isolated branch `codex/aihub-architecture` from `f836271`. The previous transport worktree remains untouched. Local commits are reviewable independently. The source inventory at that commit contained 2,248 tracked files including 843 under `src`, 744 under `src-tauri` and 443 under `tests`.

* The TypeScript AST scan resolved 610 application modules. It found 3,016 distinct eager source-target pairs, 525 type declarations and 24 literal lazy imports. The only eager cycle was the quota component pair. Query modules imported seven runtime edges from hooks and one from a session component.
* A diagnostic Rust syntax walk of 528 source paths counted 488 non-test candidate modules and 2,745 distinct cross-file references through explicit crate, self or parent paths. The four multi-node strongly connected components had 207, 5, 2 and 2 members. This is a triage estimate. It combines target platforms, omits macro expansion, uses longest module-prefix matches and counts reexports. It does not establish runtime recursion. Follow the [queue](backlog.md) for concrete edges.
* Initial cross-language inventory found 399 registered Tauri commands, including two Pi command names assembled at runtime. The account dispatcher also has its own command namespace. These are separate compatibility surfaces.

## Reproduction

Use the repository toolchain and locked dependencies. Run `pnpm typecheck`, `pnpm test:unit` and `pnpm build:renderer` for the renderer. Run `node --experimental-vm-modules --test tests/*.test.mjs tests/node/*.test.mjs` for Node contracts. Run Python unittest discovery for `tests` and `deploy/download-station` with the `test_*.py` pattern.

For native work use `cargo fmt --manifest-path src-tauri/Cargo.toml --all --check`, `cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings` and `cargo test --manifest-path src-tauri/Cargo.toml --locked`. Set `CC_SWITCH_TEST_HOME`, `HOME`, `USERPROFILE` and `CODEX_HOME` to disposable paths after pinning the toolchain and dependency paths. Use fixture endpoints only. Run native and web suites sequentially on small machines. A successful macOS run does not verify OS-specific Windows and Linux behavior.

### B1. Renderer tooling

The ordinary typecheck passed but checking `tsconfig.node.json` exposed TS2769 in `vitest.config.ts`. Removed three dead configs, enabled checking the real two, and verified the testing runtime with 62 passing Vitest cases across CI and three quota suites. The unmodified Vite build produced the main and tray HTML files. Kept documented `build:desktop` and `dev:web` aliases.

### U1. Quota views

An eager import check failed on `QuotaLines → QuotaBreakdown → QuotaLines` before the change. Both views and account settings now consume the same quota readout, colors, accessible reset slot and ticking clock. Keeping the display helpers in the parent would have required prop plumbing or repeated timers. Checked all imports, including clock tests. All 46 focused tests passed. The dependency check reuses the TypeScript tree from the existing command reachability suite and runs under the default Vitest glob.

### Q2a. Session selection and deletion

Single and batch deletion now share one cache owner. The identity used for local selection and removal is a collision-free tuple. The persisted formats and existing query key prefixes are unchanged. Eviction covers all full-text pages for successful deletions and keeps failed entries, other providers and reference-counted images intact. A red test showed a late chunk replacing a reopened transcript. Progress updates now verify that the same query still owns the key. All 124 session and related settings tests passed.

### Q2b. Transcript ownership

Review reproduced a second stale write on a refetch that reused the query instance. A failing test captured the old data winning. The final implementation uses TanStack's request cancellation signal for both removal and refetch. The shared session domain now owns grouping, failure classification, step summaries and the legacy turn index. The reader owns formatting, virtual rows, search and visual styles. All readers and tests now pass the grouping policy only. The streaming fallback has no component imports. Eight affected suites passed, 174 cases in total.

### Q1. Cache ownership

OpenCode, OpenClaw, Hermes, ZCode and Qoder now define their refresh policies in `lib/query`. The queries also own the Qoder and CodeBuddy snapshot types that were previously declared by a component. Tool-specific refresh scopes stay separate. The library boundary test uses the actual TypeScript aliases and checks static, type and literal dynamic imports. The original seven hook imports, session view import and two reverse type dependencies are gone. All 76 targeted tests passed, including provider list, Qoder and architecture.

### Q2c. Interrupted reads

A review of cancellation found that the first partial snapshot could be fresh for 30 seconds after the last observer left. Three red cases reproduced an immediate reopen, messages after completion or fallback, and callbacks past the grace timer. Partial reads now refetch on reopen, complete reads retain the original freshness window and the loader ignores callbacks after the terminal state. Both affected suites passed, 58 cases.

### C1 and C2. Two IPC boundaries

Typed all 44 platform operation names and their payloads. Twelve application, hook and query calls now use host, settings, tray or skill APIs. The startup error query and event share one native payload type with database recovery. A red AST test found the direct bootstrap call and both dynamically generated Pi family operations. An exhaustive switch on `AppIdWith<"piFamily">` makes both commands explicit. The scanner indexes actual calls and verifies all 399 registrations in both directions. The app and library boundaries include type imports and both root components. The independent tray retains its adapter. All 16 focused desktop, registry and tray tests passed. Wrapper reachability uses identifier references and is a heuristic, not a proof of runtime use.

### Q2d. Completion and cancellation

Rust sends the exact message count and both reads use the same parser cache. A missing completion marker alone can still time out successfully. If messages are absent when the timer expires, the loader retrieves a full snapshot. A cancelled read no longer starts a fallback. Independent review led to two red tests and 60 passing cases after the change.

### U2 and U3. Forms and desktop chrome

Shared theme observation, dialogs, toggles, form controls and prompt errors no longer require an editor or MCP implementation. Page-specific sheet content uses the shell header. The underlying primitives depend on window geometry, never the page header or account display. Real editor tests exercise Escape, returning to the opener, focus while saving and the Linux custom-controls heading. The isolated suites passed 58 baseline migration cases, 42 form and focus cases, and 81 sheet cases. These counts overlap. Raw OS drag and assistive technology behavior require native verification.

### I1, E1, R1, N1, N2 and L1. Native ownership

The first implementation batches centralized the AIHub card identifiers and service URL scopes, moved shared account state out of auth and card sync, and moved journal completion into snapshot recovery. Proxy status, regenerated JSON metadata and pool tracking now have distinct owners. The native root no longer formats diagnostics. The WebDAV probe and icon fetch use the same URL-free cause chain as other requests. Review caught whitespace around malformed authorities and redirect queries on relative endpoints. New cases exercise both. Native execution is recorded separately from static review.

### D1 and D2. Persistence

Both normal and failover provider lists fetch endpoint data only once and skip undecodable owners. The MCP import adapters merge through one per-app database transaction. Existing card fields, the existing-card enable rule, ZCode's new-entry flag and Pi conflict handling have separate fixtures. The queue tracks contention review and integrated verification.

### Integrated type and call-site review

The unmodified Rust baseline finished with 6,133 unit and 255 integration cases passing and 18 ignored. The initial renderer baseline had six timeouts under concurrent compilation. Both affected files passed all 67 cases on an isolated rerun. The first combined typecheck found missing byte counts in new transcript fixtures. Native compilation exposed three unqualified formatter calls in bootstrap logging macros. Those sites now name the diagnostic owner explicitly. More channel cases caught incomplete reads with premature completion or a mid-send failure. Both now use the same count check and skip fallback for explicit errors or aborts. All 62 focused session tests passed.
