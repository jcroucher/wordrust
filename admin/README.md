# admin

The wordrust admin: Vue 3 + Vite + TypeScript + Tiptap 3. Built to `dist/` and served by `cms` at `/admin`.

```sh
npm install
npm run dev        # http://localhost:5173/admin/, proxies /api and /media to CMS_URL (default http://127.0.0.1:8080)
npm test           # Vitest (jsdom)
npm run typecheck  # vue-tsc, plus tsc for the Playwright specs
npm run build      # typecheck + production build to dist/
```

### Smoke test against a real server

`e2e/admin-smoke.spec.ts` drives the built admin in Chromium against a running `cms serve`: log in, create a page, edit it in Tiptap, publish, check the public URL, upload media, set a featured image, the unsaved-changes prompt, and trash. It's safe to re-run against the same database.

```sh
npm run build && npx playwright install chromium   # once
CMS_URL=http://127.0.0.1:8080 CMS_ADMIN_EMAIL=admin@example.com CMS_ADMIN_PASSWORD=… npm run e2e
```

The API contract is [`docs/slices/content-slice.md`](../docs/slices/content-slice.md#rest-api-apiv1-json); `src/api.ts` is the only place that talks to it.

`src/generated/types.ts` is generated from the core schemas (E03-06); don't edit it. After a schema change, run `cargo run -p cms -- codegen-ts --out admin/src/generated/types.ts` from the repo root (a Rust test fails while it's stale).

Dependency versions are pinned exactly and are at least 7 days old (the machine's npm `min-release-age=7`). jsdom stays on 26.x because jsdom 30 needs Node ≥ 22; Node 20.19 is the minimum here (Vite 8). `@types/node` is 22.x because Vitest 5's peer range requires it; the runtime is still Node 20.
