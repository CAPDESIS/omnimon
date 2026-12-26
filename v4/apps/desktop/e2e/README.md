# E2E tests (Playwright + Vite)

This suite runs the desktop frontend in standalone mode through Vite and mocks the Tauri APIs that are normally provided by the host shell.

## Run

```bash
bun run test:e2e
bun run test:e2e:csp
```

`test:e2e:csp` builds the frontend and serves it with the CSP of
`src-tauri/tauri.conf.json`. The Vite dev server applies no CSP, so a style the
desktop app would reject only shows up there. Markup must not carry `style="..."`
attributes: use a class, or an interpolated value (Svelte writes those through
the CSSOM). `src/__tests__/cspInlineStyles.test.ts` checks every component.

If you want the HTML report after execution:

```bash
bunx playwright show-report
```

## Notes

- Base URL: `http://localhost:1420` by default; set `OMNIMON_E2E_PORT` to use another port
- A server already listening on that port is never reused (it could be another checkout or a running `tauri dev`, and the suite would pass on a build that is not under test): the run fails instead. Set `OMNIMON_E2E_REUSE=1` to opt in on purpose
- Browser target: Chromium only
- The mocked fixture covers metrics, browser tabs, network data, store persistence, and AI missing-key failures
- In CI, Playwright Chromium is installed automatically (`bunx playwright install --with-deps chromium`) and the suite runs via `bun run test:e2e` (job `e2e` in `.github/workflows/omnimon-ci.yml`)
