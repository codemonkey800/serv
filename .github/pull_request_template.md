## What and why

<!-- What does this change, and why? Link the issue it fixes, e.g. "Fixes #123". -->

## How to test

<!-- The serv command you ran and the steps to see the change. Add screenshots or a recording for UI changes. -->

## Type of change

- [ ] Bug fix
- [ ] New feature or viewer
- [ ] Refactor or internal change
- [ ] Docs
- [ ] Build, CI or packaging

## Checklist

- [ ] The PR title follows [Conventional Commits](https://www.conventionalcommits.org/), e.g. `feat(viewer): add EPUB support`
- [ ] Tests are added or updated (`tests/` for the server, Vitest next to the source for the UI)
- [ ] These checks pass locally:
  ```sh
  cargo fmt --check
  cargo clippy --all-targets
  cargo test
  pnpm --dir web test
  pnpm --dir web typecheck
  ```
- [ ] Docs are updated when behavior changes: the README and the guides in `docs/`, the [flag table](https://github.com/codemonkey800/serv/blob/main/docs/configuration.md#flags) for new flags, and [`docs/api.md`](https://github.com/codemonkey800/serv/blob/main/docs/api.md) for API changes

### If it applies

- [ ] New code that turns user input into a filesystem path goes through `safe_path`
- [ ] Write mode keeps its header, origin, host and auth checks
- [ ] UI changes follow the [design system](https://github.com/codemonkey800/serv/blob/main/docs/design/README.md)
- [ ] Media handling falls back clearly for formats the browser can't play, with no server-side transcoding
