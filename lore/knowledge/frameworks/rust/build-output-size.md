---
title: Rust build output stays small — line-table debug info, no incremental cache, cleaned with the worktree
description: How Reeve keeps cargo's target directory small (the dev and test profiles in Cargo.toml), what one build and one hash-changing iteration cost on disk, and when build output is deleted. Read before changing a Cargo profile, adding integration test binaries, or creating a worktree.
tags: [frameworks, rust, cargo, build, disk, worktrees]
---

# Rust build output stays small

On 2026-11-14 Rust build output reached about 360 GB on one machine and filled the disk during a test run (GRA-788). The cause was not one big build: `reeve-server` has about forty integration test files, each its own test binary, each linked with full debug information, and every change to a crate's cargo hash (a version bump, a dependency or feature change, a toolchain update, a new branch with different dependencies) leaves the previous artifacts behind. Cargo never removes them.

## The rule

1. **The profile lives in `Cargo.toml`**, not in a machine's environment, so every checkout, agent session and CI run builds the same way:

   ```toml
   [profile.dev]
   debug = "line-tables-only"
   incremental = false

   [profile.dev.package."*"]
   debug = false
   ```

   `cargo test` and nextest use the `test` profile, which inherits `dev`, so one block covers lint, build and tests.
2. **Line tables, not full debug info.** Panics and backtraces keep `file:line` for Reeve's own code and function names everywhere. What is lost is local-variable inspection in a debugger and `file:line` inside dependency frames. To get them back for one session:
   - **A debugger on Reeve's own code:** `CARGO_PROFILE_DEV_DEBUG=true cargo test -p reeve-server --features static-oidc --test health` (the server's integration tests need `static-oidc`). Dependencies stay without debug info, because the `"*"` override outranks it.
   - **`file:line` inside a dependency:** `cargo test -p reeve-server --features static-oidc --test health --config 'profile.dev.package."<name>".debug=true'`. Quote a name only when it contains a `.`. Cargo has no environment variable for a per-package profile setting, so `CARGO_PROFILE_DEV_PACKAGE_…` is silently ignored.

   Either changes the profile and so rebuilds under new hashes. Run `mise run clean-build` afterwards.
3. **No incremental cache by default.** The incremental directory costs about 4.6 GB per hash-changing iteration and only speeds up edits to a crate you are rebuilding repeatedly. Edit-to-test time was not measured with it off: a one-line edit in `reeve-server` recompiles that crate whole.

   For an edit loop, turn it back on with `CARGO_INCREMENTAL=1`, which overrides the profile:
   - in the shell;
   - in an editor, e.g. rust-analyzer's `"rust-analyzer.cargo.extraEnv": { "CARGO_INCREMENTAL": "1" }` in VS Code settings.

   When the loop ends, delete `debug/incremental` under cargo's build directory, which keeps the rest of the warm build. Ask cargo where that is, since `CARGO_TARGET_DIR`, a config `target-dir` or a separate `build.build-dir` can each move it: `cargo metadata --format-version 1 --no-deps` names it as `build_directory`.
4. **Each checkout or worktree has its own target directory, and it goes when the worktree goes.** Under `/tmp` (a RAM-backed tmpfs) or anywhere shared, point `CARGO_TARGET_DIR` at disk, one directory per worktree (for example under `~/.cache`). Do not rename a target to give it to the next branch: a warm target kept across branches only grows.
5. **Prune what the profile cannot prevent.** Hash changes still leave stale artifacts. `mise run clean-build` (`cargo clean`) empties the current target. Run it when a build directory is past about 25 GB, after a long-lived branch is rebased onto a different dependency set, and before a worktree is parked. There is no selective cleanup: `cargo-sweep` expects the old `deps` layout, which cargo 1.100's build directory no longer has.

## What it costs (measured 2026-12-26)

Fresh target, one `mise run lint` plus one `mise run test`, then two more iterations. A source edit does not change a crate's hash, so those iterations bumped the workspace `version` in `Cargo.toml`, which gives every workspace crate and test binary new hashes: the worst case measured here. A toolchain change or a large dependency update can regenerate more than this. Sizes are the whole target directory.

| Setting | After the first build | Growth per iteration | Ten iterations (extrapolated) |
|---|---|---|---|
| Before: default profile | 33.8 GB | 30.6 GB | about 309 GB |
| `debug = "line-tables-only"`, incremental off (the old agent environment overrides) | 10.8 GB | 8.3 GB | about 85 GB |
| Profile above, incremental on | 12.4 GB | 10.6 GB | about 108 GB |
| **Profile above (the standard)** | **7.8 GB** | **6.0 GB** | **about 62 GB** |

**The stated bound:**
- about 8 GB for any number of source-edit iterations;
- about 62 GB, estimated, for ten workspace-version iterations without cleanup (a toolchain or dependency change can cost more);
- with rule 5, about 25 GB, plus at most one iteration before the cleanup.

The ten-iteration figures are extrapolated linearly from three measured ones. The source-edit case was measured only on the default profile; it is expected to hold for this profile too, because it rests on cargo overwriting artifacts whose hash did not change. That expectation was not measured. With only source edits (no hash change) the default profile did not grow at all: three iterations moved from 33.76 GB to 33.69 GB, because rebuilt artifacts overwrite the old ones. The growth above is what branch switches, version bumps and dependency changes cost, and it is what the cleanup in rule 5 bounds.

## Where the rest of the size is

In the default-profile baseline, the `reeve-server` artifacts were 16.5 GB of the 26.2 GB in `target/debug/build` (63%; cargo 1.100's build-dir layout keeps test binaries under `build/<package>/`, with no `deps`; the incremental cache made up most of the rest of the 33.8 GB target): its forty-odd test binaries each statically link the whole server and its dependencies. Merging them into one test binary with modules would cut that share to roughly one binary's worth; the saving under the new profile was not measured. It was left out of GRA-788 because it moves every test file while many PRs are open.

## See also

- [[general/testing]] for how the suite runs.
