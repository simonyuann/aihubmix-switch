# Architecture decisions

## 001. Keep the two ownership boundaries

The AIHub backend owns platform identity, billing, group membership and bound keys. Local CC services own the provider database, tool configuration, proxy listeners and device recovery. Merging both into a new shared store would mix credentials with file projections and invalidate existing recovery semantics. Keep each writer behind its current command or service. Treat TypeScript state as a snapshot. Tests must exercise account changes, missing bindings and partial failures before changing these paths.

## 002. Change one connected behavior at a time

A package split would touch the whole native application before its shared types and lifecycle hooks have owners. A file-size target would encourage splitting tests and data without reducing coupling. Instead, follow dependencies from a concrete caller, isolate policy from orchestration, migrate every use and delete the superseded path. If moving a function would only move a cross-module dependency, keep it with the current owner. Preserve separate representations where invalid inputs, ownership, delivery guarantees or wire protocols differ.

## 003. Make boundaries executable

Use the installed TypeScript parser to check local value imports and cross-language registration. Distinguish type-only declarations, dynamic loading and application entrypoints. Check native edges with narrowly scoped contract tests. A static import graph cannot infer macro expansion, emitted Tauri events, dynamic dispatch or all runtime behavior. Pair it with real serializers, fixtures and the existing native suites. Compare runtime dependency cycles at module granularity. Do not grant a permanent blanket exception to historical cycles.

## 004. One discoverable config per renderer tool

The files introduced in `478355f` still referenced `src/renderer` and `src/shared` after the CC-based UI replaced both. No script or project references the former entrypoints. Delete the stale configs instead of pinning the CLI to a second config. Keep Vite's React plugin for the development server and use Vitest's built-in automatic JSX transform. This avoids sharing a Vite 7 plugin instance with Vitest 2's Vite 5 config type. The test and application both use the automatic React runtime. Check both config types in the existing CI typecheck job.
