# Architecture decisions

## 001. Keep the two ownership boundaries

The AIHub backend owns platform identity, billing, group membership and bound keys. Local CC services own the provider database, tool configuration, proxy listeners and device recovery. Merging both into a new shared store would mix credentials with file projections and invalidate existing recovery semantics. Keep each writer behind its current command or service. Treat TypeScript state as a snapshot. Tests must exercise account changes, missing bindings and partial failures before changing these paths.

## 002. Change one connected behavior at a time

A package split would touch the whole native application before its shared types and lifecycle hooks have owners. A file-size target would encourage splitting tests and data without reducing coupling. Instead, follow dependencies from a concrete caller, isolate policy from orchestration, migrate every use and delete the superseded path. If moving a function would only move a cross-module dependency, keep it with the current owner. Preserve separate representations where invalid inputs, ownership, delivery guarantees or wire protocols differ.

## 003. Make boundaries executable

Use the installed TypeScript parser to check local value imports and cross-language registration. Distinguish type-only declarations, dynamic loading and application entrypoints. Check native edges with narrowly scoped contract tests. A static import graph cannot infer macro expansion, emitted Tauri events, dynamic dispatch or all runtime behavior. Pair it with real serializers, fixtures and the existing native suites. Compare runtime dependency cycles at module granularity. Do not grant a permanent blanket exception to historical cycles.

## 004. One discoverable config per renderer tool

The files introduced in `478355f` still referenced `src/renderer` and `src/shared` after the CC-based UI replaced both. No script or project references the former entrypoints. Delete the stale configs instead of pinning the CLI to a second config. Keep Vite's React plugin for the development server and use Vitest's built-in automatic JSX transform. This avoids sharing a Vite 7 plugin instance with Vitest 2's Vite 5 config type. The test and application both use the automatic React runtime. Check both config types in the existing CI typecheck job.

## 005. Choose owners by lifetime

The native account states hold the same manager instances across commands. `commands/account_state` owns that wiring. Response mapping, including provider-specific failure rules, lives in `commands/managed_account`. Neither module should invoke a command to get its own state. Tool login, platform identity and device projections remain separate. URL classification in `aihubmix/origin` distinguishes original spelling, parsed host and path, and exact legacy migration. A valid custom endpoint has no authority to widen authenticated request destinations.

The renderer owns cached projections. Feature components can subscribe but cannot be the source of API types or query rules. A transcript load owns the channel and its deadline. The query owns freshness and cancellation. The image LRU has independent ownership because mounted images can still hold blob references. A mass cache flush on a failed delete would discard unrelated work.

## 006. Separate response ownership and diagnostic policy

The upstream pool tracks socket lifetime, idle limits and delivery. The client chooses how to turn a protocol response into the gateway representation. The pool does not need that representation. An error status in diagnostics can be outside HTTP's valid range. Only the HTTP boundary decides how to render that status. Forwarded headers for unmodified bytes and metadata for regenerated JSON have different invariants.

A native log formatter owns path-aware, origin-only and strict credential treatment. The network error module classifies connection failures and strips the request URL before traversing causes. This removes the dependency on gateway response construction from callers like icon fetch, sync and pricing. The frontend logger operates on a different payload and retains its own structured masking limits.

## 007. Verify both sides of IPC

The platform dispatcher stays one registered Tauri endpoint, with operation names, inputs and results declared as a TypeScript command map. Other desktop adapters call registered commands by literal name so static checks distinguish real calls from translations or dead strings. The registry is the native authority. Do not generate the permission policy from UI usage. A command can be registered, permitted only for a signed-in owner and absent from a given screen.

## 008. Share implementation at the level of the caller

The command layer adapts Tauri state, emits user-facing events and returns stable DTOs. Native services call the same implementation as the command handlers. This keeps discovery, installation, proxy environment setup, the image hook and terminal launch independent of registered command names. The isolated terminal harness compiles the same shell policy as the application. Its path lookups are supplied at the boundary so it does not touch a user profile.

Renderer labels, app capabilities, CLI names, desktop-only apps and the two Qoder editions are related but have distinct semantics. Keep CLI overrides explicit. The installed-tool probe cache and operation queue must outlive the Apps page. Mounting a sidebar or dialog must not launch a second probe or reset the active operation.

## 009. Keep financial records and transport syntax separate

`usage.rs` owns token counts, decimal calculations and the five persisted cost columns. Parsing vendor frames belongs to `proxy/usage`. The database owns pricing lookup, SQL expressions, duplicate elimination, log filtering and invalidation. Changing token semantics in a vendor adapter must not change billing for other sources. The Codex category test and its authentication policy differ when a card carries a custom endpoint. Keep both rules named on the provider.

## 010. Cancellation is not completion

An asynchronous caller can disappear while a blocking write continues. Acquire the applicable gate before dispatch. The worker holds it until its read, mutation and resulting file projection finish. Keep independent operations concurrent. Profile and universal-provider writes use different gates. The MCP path additionally protects the snapshot from database replacement. The local lock does not coordinate another process writing directly to disk.

## 011. Keep recoverable inputs until a transition is known to be complete

Only a missing journal can unconditionally represent a fresh installation. Do not infer a logged-out account from an unreadable profile, a failed provider query or an inaccessible account directory. Defer reconciliation and preserve the evidence if the old or current identity cannot be established. Accept historical optional fields. Avoid logging profile fields or paths.

S3 and WebDAV share the snapshot format, archive policy and bounded transfer. Their authentication and service-specific errors remain separate. Producing a snapshot must respect the same limits as reading it. Publishing an archive known to be unrestorable would displace a good snapshot.

## 012. Treat representation changes as a boundary

Inspect complete decoded data only. An opaque response can be forwarded without mutation if its coding survives removal of hop-by-hop headers. It cannot drive a semantic retry, SSE parsing or a cost calculation. A protocol conversion needs readable data. Limits apply to the full decoded document including all gzip members. Explicitly reject over-budget output. Do not use a second decoding strategy to bypass a size error.

## 013. Keep first load separate from refresh

A tool version scan with no completed result can keep the Apps page loading. Once a snapshot exists, remounts can render it while a background probe finishes. The shared cache owns freshness and request generations. Page lifetimes only govern subscriptions. Retaining a loading flag across every remount allowed an old manual refresh to block a new page indefinitely.

## 014. Bind transfer confirmation to the destination

A queued upload or restore can outlive changes to its remote profile. Compare the requested settings to the admitted configuration under the shared transfer lock. Ignore the previous operation's status fields so successful transfers can be followed by a queued transfer. Cancel on target or credential drift. Both storage backends use the same admission policy.

An interrupted caller can miss the result of a restore worker. Persist a distinct `manual_restore` error source when application fails. Display it on the next settings render without suggesting a scheduled retry. Keep the original automatic and transfer error behavior. Log a retained local recovery directory if rollback fails.
