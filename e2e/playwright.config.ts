import { defineConfig, devices } from '@playwright/test'

// The content-slice DoD test (docs/slices/content-slice.md "Done when").
// global-setup.ts builds everything, starts `cms serve` on a fresh database and
// sets CMS_URL; the tests run serially against that one server.
export default defineConfig({
  testDir: 'tests',
  globalSetup: './global-setup.ts',
  timeout: 120_000,
  expect: { timeout: 15_000 },
  workers: 1,
  fullyParallel: false,
  retries: 0,
  reporter: [['list']],
  use: {
    baseURL: process.env.CMS_URL,
    trace: 'retain-on-failure',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'] } }],
})
