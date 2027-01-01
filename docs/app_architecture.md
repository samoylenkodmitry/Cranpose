# Cranpose App Architecture and Repository Baseline

Every new Cranpose application follows Cranpose's [AGENTS.md](../AGENTS.md), the [cranpose-showcase](https://github.com/samoylenkodmitry/cranpose-showcase) architecture, Cranpose's lint suite, multi-target GitHub CI, tag-driven releases and [cranpose-build](https://github.com/samoylenkodmitry/cranpose-build).

## Layered Architecture (ViewModels and Flows)

Applications separate data, presentation and UI on top of `coroflow`, `cranpose-coroflow` and `cranpose-navigation`. See [apps/coroflow-demo](../apps/coroflow-demo) and `cranpose-showcase` for complete reference implementations.

| Layer | Location | Responsibility | Cranpose imports |
| --- | --- | --- | --- |
| Data | `src/data/` or a domain/client crate | Network, persistence, repositories and background drivers exposing `StateFlow` / `SharedFlow` | None (`cranpose-services` / `cranpose-audio` allowed for platform capabilities) |
| Presentation | `src/presentation/` | View models owning a `MainScope`, deriving UI state via `state_in`, emitting one-shot events via `SharedFlow` and accepting `on_*` intents | None (enforced by `presentation-imports-cranpose`) |
| UI | `src/screens/`, `src/ui/`, `src/app.rs` | Composables collecting state flows, binding `snapshotFlow`, rendering UI and forwarding user actions to view models | Yes |

### Ownership and Scoping Rules

- **Root object graph:** Build shared repositories and services once at the root with `rememberHandle(...)`. Hand that `Handle` to view model factories.
- **Screen-scoped stores:** Use `NavHost` (or `NavHostWith`) with `rememberNavController` so each back-stack destination owns a `ViewModelStore`. View models survive while their entry stays on the back stack.
- **Scoped overlays and split panes:** Wrap dialogs, bottom sheets and side panes outside `NavHost` in `ViewModelStoreOwner(|| ...)`. Removing the block cancels each view model's `MainScope`.
- **Keyed part view models:** A self-contained list row, card or chat pane resolves its own model via `viewModel(item_id, |scope| ...)`. The parent passes the key and service handle instead of hoisting every sub-state or threading callbacks down the tree.
- **Sibling communication:** Sibling parts of a screen communicate through a store-scoped bus view model (such as `ScreenMessages` holding a `MutableSharedFlow`), not through callbacks threaded across the screen.
- **Flow collection:** Collect persistent screen state with `collectAsStateWithLifecycle()` or `collectAsState()`. Observe `TextFieldState` or other snapshot reads with `snapshotFlow` and `CollectFlow` for debounced search, drafts or validation.
- **No root polling loops:** Do not keep a raw `Rc<RefCell<Client>>` polled by a `LaunchedEffect` inside the root composable. Drive cooperative or async work inside a `MainScope` or worker owned by the data or presentation layer. Publish updates over `StateFlow` or `SharedFlow`.
- **Platform abstraction:** Do not add `#[cfg(target_os = ...)]` or `#[cfg(target_arch = ...)]` branches in shared app or UI crates. Missing OS capabilities belong in `cranpose-services` or `cranpose-audio`.
- **Testing seam:** Test view models directly on virtual time with `coroflow::TestScheduler`. Test UI subtrees inside `ProvideViewModelStore` with a store seeded with fake view models.

## Required Lints

New application repositories copy and enforce the lint baseline from Cranpose and the showcase architecture:

1. **Cargo workspace lints:** Copy `[workspace.lints.rust]` and `[workspace.lints.clippy]` from Cranpose's `Cargo.toml`, `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml` and `rust-toolchain-nightly.toml`. Keep `#![deny(unsafe_code)]` and `#![deny(missing_docs)]` on library crates.
2. **Structural `ast-grep` rules:** Include `sgconfig.yml` and copy applicable rules from Cranpose's `rules/ast-grep/`:
   - `bool-parameter.yml`
   - `drain-collect.yml`
   - `get-prefix.yml`
   - `manager-helper-util.yml`
   - `presentation-imports-cranpose.yml`
   - `rc-refcell-in-public-signature.yml`
   - `sleep-in-blocking-pool.yml`
   - `state-holder-rebuilt.yml`
   - `unsafe-outside-boundary-modules.yml` and `unsafe-without-safety-comment.yml`
3. **Type-aware `dylint`:** Where the repository runs custom `dylint` checks, carry `lints/guard_across_callback` and enforce zero unbudgeted sites.
4. **Local gate:** Provide a `justfile` with `fmt-check`, `ast-grep`, `clippy` and `precommit` recipes.

## GitHub CI, Releases and `cranpose-build`

### Continuous Integration

Every pull request and push to `main` runs GitHub Actions checks covering:

- Formatting (`cargo +<nightly> fmt --all -- --check`).
- Structural rules (`ast-grep scan`).
- Strict Clippy (`cargo clippy --workspace --all-targets -- -D warnings`).
- Build and test checks for every target the app ships: desktop (Linux, macOS, Windows), Android, iOS, Web, watchOS and CranOS as applicable. Follow `cranpose-showcase`'s `.github/workflows/check.yml`.

### Release Workflow

Apps release by pushing a `vX.Y.Z` tag on green `main`:

- `.github/workflows/release.yml` triggers on `push.tags: ["v*"]`.
- `scripts/verify-release-version.sh` verifies that `Cargo.toml` and every platform manifest (`Info.plist`, Android `build.gradle.kts`) match the tag version before creating the GitHub Release.
- Per-platform jobs build and attach release archives (desktop `.tar.gz`/`.zip`, Android `.apk`, unsigned iOS `.ipa`/simulator `.app.zip`, web `.zip`, watchOS bundles as shipped).

### Cross-Platform Packaging with `cranpose-build`

Every app repository configures [cranpose-build](https://github.com/samoylenkodmitry/cranpose-build) for local builds, packaging, device launch and GitHub-hosted Apple builds from Linux or Windows:

- Commit `CranposeBuild.toml` at the repository root declaring `[app]` (`name`, `identifier`, `assets`), `[targets.ios]` (`bin`, `features`, `no_default_features`), `[ios]` (`plist`, `resources`) and `[android]` (`directory`, `module`, `properties`) as shipped.
- Run `cranpose-build init-ci` and commit `.github/workflows/cranpose-build.yml` referencing `samoylenkodmitry/cranpose-build/.github/workflows/apple.yml` at the current release tag.
