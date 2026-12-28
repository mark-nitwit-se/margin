# Contributing

Thank you for looking. Margin is made first of all for the people who run it at home, so a small change that fits is easier to take than a large one. For a new feature, or a change to how something works, open an issue before you write the code.

## Where the rules are

- [CLAUDE.md](CLAUDE.md) has the rules for every change, for people and for coding agents. Its table "Before you touch X, read Y" says which file in [docs/dev/](docs/dev/) belongs to which part of the code. Read that file before you change the part.
- [docs/DECISIONS.md](docs/DECISIONS.md) has each decision with its reason and what was rejected.
- [TODO.md](TODO.md) has work that somebody can pick up. [docs/KNOWN-LIMITS.md](docs/KNOWN-LIMITS.md) has what is as it is, and why. [docs/MANUAL-CHECKS.md](docs/MANUAL-CHECKS.md) has what a person can check on a real device: that helps too, without any code.
- [docs/API.md](docs/API.md) is a promise to other programs. What is in it must keep working.

## Build and run

[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) says what you need and how to start the server and the app.

## Test

GitHub runs these on each push to `master` and on each pull request. Run them before you send a change. The Rust tests and the browser tests need the PostgreSQL of `docker-compose.dev.yml`.

```bash
docker compose -f docker-compose.dev.yml up -d --wait
shellcheck scripts/*.sh docker/entrypoint.sh            # if you changed a script

cd app
pnpm install
pnpm exec svelte-check --tsconfig ./tsconfig.json --fail-on-warnings
pnpm test
pnpm build
cd ..

cargo fmt --all -- --check
cargo clippy -p margin-server -p margin-notebook -p margin-cli --all-targets --locked -- -D warnings
cargo test -p margin-server -p margin-notebook -p margin-cli --locked

cd app
pnpm exec playwright install --only-shell chromium      # once
pnpm e2e                                                # the app and a real server in a browser
```

A change to the image, the scripts, the packages or the migrations also starts a test of the Docker image. [docs/dev/testing.md](docs/dev/testing.md) has more on each kind of test.

## Send a change

- One subject in each pull request, with tests for what changed.
- Say what you tested and how, and what you did not test.
- Update the document that describes what you changed. If you leave a gap, add it to `TODO.md` or `docs/KNOWN-LIMITS.md`.
- The texts of the app are short and plain, without exclamation marks.

Do not report a security problem in an issue: see [SECURITY.md](SECURITY.md).

## Licence

Margin has no licence yet. There is no LICENSE file. The Cargo files say `AGPL-3.0-or-later`, but that is not confirmed.

Until there is one, the usual rules of copyright count: the author of each part keeps the rights to it, and nobody gets a general permission to copy, change or pass on the code beyond what the terms of GitHub allow. This is also true for what you contribute. A licence that comes later can need the agreement of everybody who contributed. If that matters to you, ask in an issue before you send a larger change.
