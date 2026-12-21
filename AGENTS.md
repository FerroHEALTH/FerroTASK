<!-- SPDX-FileCopyrightText: Cadasto B.V. -->
<!-- SPDX-License-Identifier: BUSL-1.1 -->

# AGENTS.md

The instructions for every coding agent in FerroTASK are `CLAUDE.md` and
the rules under `.claude/rules/`. This file adds the console's setup,
from FerroUI's agent kit.

## The console (`app/ferrotask-console`)

The console is a Laravel for Rust application (`laravel-rust`, pinned
`=0.4.0` in its `Cargo.toml`) with Inertia v3, React 19, `@ferrohealth/ui`
and shadcn on Base UI, Tailwind 4 and Vite Plus. It reaches the product
only over FerroTASK's operator API and REST API. The playbook is
`.claude/rules/console-laravel.md`.

- **Framework docs first.** The crate bundles the docs of the installed
  version. From `app/ferrotask-console`, run
  `node ../../.agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs`
  and read `<docs>/documentation.md` and the guide for the feature before
  writing code. Never guess an API from Laravel PHP or another Rust
  framework.
- **Skills.** The eight Laravel for Rust skills live in `.agents/skills/`,
  verbatim at the pinned version and symlinked into `.claude/skills/`; a
  console uses `writing-laravel-rust-apps`, `validation-and-input`,
  `auth-and-authorization` (pages and request guards),
  `testing-laravel-rust-apps`, `inertia-frontend` and
  `upgrading-laravel-rust`. The family skills beside them are
  `console-components`, `console-i18n`, `console-props-privacy`,
  `console-sign-in` and `console-screens-in-ci`.
- **Agents.** `ui-implementer` builds a page; `ui-reviewer` reviews one.
- **Verify** from `app/ferrotask-console`: `cargo test`,
  `cargo clippy --all-targets -- -D warnings`, `npm run check`,
  `npm run types:check`, `npm test` and `npm run build`. Playwright, axe
  and the screenshots run in CI only, never on a developer machine.
- **Run** the binary from `app/ferrotask-console` (or with `APP_BASE_PATH`
  set), because it reads `public/`, `resources/views/`, `storage/` and
  `bootstrap/ssr/` from the folder it starts in.
