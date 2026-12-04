# cms-schema

Object-type schemas: TOML loader + JSON Schema validation, DDL generator, expand-only classifier and `site-types` codegen.

`codegen` emits a site's `site-types` crate against the real `cms-sdk` (`cms codegen --site <dir> --sdk <path>`); `examples/site-types` is its output, kept identical by `tests/codegen.rs`.

`admin` holds the admin field metadata (`describe`, the `GET /api/v1/types` entry) and the admin TypeScript codegen (`cms codegen-ts --out <file>`); `admin/src/generated/types.ts` is its output for the core schemas, kept identical by `tests/admin_ts.rs`.
