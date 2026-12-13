import { defineConfig } from '@playwright/test';
export default defineConfig({
  testDir: 'tests',
  workers: 1,
  retries: 0,
  timeout: 220000,
  expect: { timeout: 30000 },
  use: {
    actionTimeout: 20000,
    baseURL: 'http://127.0.0.1:4271',
    viewport: { width: 1440, height: 960 },
    channel: process.platform === 'win32' ? 'chrome' : undefined,
    screenshot: 'only-on-failure',
  },
  webServer: [
    {
      command:
        process.platform === 'win32'
          ? '..\\backend\\target\\debug\\maggot-judge.exe'
          : '../backend/target/debug/maggot-judge',
      url: 'http://127.0.0.1:8090/api/health',
      timeout: 45000,
      env: {
        JUDGE_DEV: '1',
        JUDGE_DEMO_AI: '1',
        JUDGE_DB: 'e2e-' + Date.now() + '.sqlite',
        JUDGE_ORIGIN: 'http://127.0.0.1:4271',
      },
    },
    { command: 'node tests/serve.mjs', url: 'http://127.0.0.1:4271', timeout: 30000 },
  ],
  reporter: 'list',
});
