# Simulated WIT major `cms@2` (E09-13)

A copy of `wit/` with every package renumbered `@2.0.0`. It stands in for the
next major so the host's multi-version support (the current and the previous
major, ADR-012) is exercised before a real `cms@2` exists.

Only builds with the `wit-v2-preview` feature use it (`cms-host`, `cms-sdk`,
`cms-core`); production binaries support `cms@1` only. When a real v2 lands it
replaces this directory, and `wit/` becomes the previous major.
