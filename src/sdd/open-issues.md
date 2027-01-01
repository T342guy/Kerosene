# Open issues

Inconsistencies and gaps found while writing this document (2026-09-30).
They are recorded here, not fixed. Remove an item when it is resolved.

## Documentation

| # | Issue | Where |
|---|---|---|
| O4 | A two-line note about `.keroconfig`, which the engine no longer has, is not linked from `SUMMARY.md`. Delete it, or say what is left to do. | `src/docs/Devnotes/reworkConfig.md` |

## Code and content

| # | Issue | Where |
|---|---|---|
| O7 | `PhysicsProps` and texture/model loading still bypass the Phase 5 design. | see [Status and roadmap](status-and-roadmap.md) |
| O8 | `ui` → `script` is a recorded layering exception waiting for a better home for the shared Rhai code. | `xtask/src/layers.rs` |

## Demo repository

| # | Issue |
|---|---|
| O9 | `kerosene-demo` depends on `kerosene = "1.0.0-a2"` and uses old extensions (`.keromap`, `.keroproj`, `.keroscript`, `.kerosnd`); a4 uses `.kmap`, `.kproj`, `.kscr`, `.ksnd`. |

## Testing

| # | Issue |
|---|---|
| O10 | No test drives the real `launch` boot path. |
