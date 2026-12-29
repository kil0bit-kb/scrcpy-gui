# Syncing with upstream

This repository is a fork. This is how to bring in changes from the original project.

| Remote | Repository | Use |
| --- | --- | --- |
| `origin` | `https://github.com/vishwas0developers/scrcpy-gui.git` | The fork. The only place to push. |
| `upstream` | `git@github.com:kil0bit-kb/scrcpy-gui.git` | The original project. Fetch only. |

As of 2026-12-24, `main` contains everything on `upstream/main` (0 commits behind), and upstream's latest release tag is `v4.1.0`. Upstream's open pull request #140 (branch `scrcpy-v5-update`) contains no file changes.

## Once per clone

```bash
git remote add upstream git@github.com:kil0bit-kb/scrcpy-gui.git
git remote set-url --push upstream DISABLED
```

The second line is a local safety setting: a push to `upstream` then fails. It is not stored in the repository, so set it in every clone.

## See what is new

```bash
git fetch upstream --tags
git rev-list --left-right --count main...upstream/main   # ahead, behind
git log --oneline main..upstream/main                    # what is new
git branch -r --list 'upstream/*'                        # their branches
gh pr list -R kil0bit-kb/scrcpy-gui                      # their open pull requests
```

If the second number of `rev-list` is 0, there is nothing to merge.

## Integrate

Merge, do not rebase: `main` is already published on the fork. Do it on a temporary branch.

```bash
git switch main
git switch -c sync/upstream-YYYY-MM-DD
git merge upstream/main
# resolve conflicts, commit, run the checks below

git switch main
git merge --ff-only sync/upstream-YYYY-MM-DD
git push origin main
git branch -d sync/upstream-YYYY-MM-DD
```

## Likely conflicts

To see what the fork changed:

```bash
git log --oneline upstream/main..main
git diff --stat upstream/main main
```

The fork adds the emulator manager and `scrcpy-emu` CLI, the MCP server, a themed System Console, scrcpy update fixes, the release script and security checks. New folders such as `src-tauri/src/emulator` and `src-tauri/src/mcp` rarely conflict. These files do:

| Files | Rule |
| --- | --- |
| `src/i18n/locales/*.ts` | Keep the keys of both sides. The files are typed, so `npm run lint` catches a key missing from a language. |
| `src-tauri/src/lib.rs` | Keep the commands of both sides in `invoke_handler`, and the fork's `mcp::init` call and tray handling. |
| `src-tauri/src/commands.rs` | Keep the fork's scrcpy update and device handling, then add upstream's change to it. The MCP tools and emulator code call these functions, so run the Rust tests. |
| `src/App.tsx`, `src/hooks/useScrcpy.ts` | Keep the fork's `useMcpBridge` call, `McpPanel` and emulator panel. A new setting from upstream makes `npm run lint` fail until it is listed in `SETTABLE` in `src/hooks/useMcpBridge.ts`; also add it to `SETTINGS` in `src-tauri/src/mcp/protocol.rs` if agents should see it. |
| `src/index.css`, `src/components/LogPanel.tsx`, `Footer.tsx`, `ShortcutsPanel.tsx` | Keep the fork's theme variables and layout; apply upstream's new styles with those variables. |
| `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` | Keep the fork's higher version. Keep the dependencies and scripts of both sides, including `posttauri`. |
| `package-lock.json`, `src-tauri/Cargo.lock` | Do not merge by hand. Take one side, then run `npm install` and `cargo check` to complete it. |
| `public/splashscreen.html` and other files the fork deleted | If upstream changed one, keep it deleted unless upstream's code now uses it. |

## Checks before pushing

All must pass, from the repository root:

```bash
npm install
npm run lint
npm test
(cd src-tauri && cargo test && cargo clippy --all-targets)
npm run tauri build
```

On Windows, run `npm test` from a path with an upper-case drive letter (`E:/...`, not `e:/...`); otherwise vitest fails to find its runner.

Then install the build and check the parts upstream does not have:

1. The Emulators panel and its **Manage** dialog.
2. The **MCP Server** card, and one MCP call (see [MCP server](mcp-server.md#example)).
3. The System Console in a light and a dark theme.

## Version

After a sync, raise the version above the previous one in all five files:

- `package.json` and `package-lock.json` (`npm version X.Y.Z --no-git-tag-version` does both)
- `src-tauri/tauri.conf.json`
- `src-tauri/Cargo.toml` and `src-tauri/Cargo.lock` (`cargo check` updates the lock file)

`npm run tauri build` then runs `scripts/collect-release.mjs`. It copies the newest NSIS installer to `release/` and removes the older ScrcpyGUI installers and this package's stale build outputs, keeping the dependency cache.

## Offering a change upstream

Use a pull request from a branch on the fork. Never push to `upstream`. Start the branch from `upstream/main`, so it carries only that change:

```bash
git fetch upstream
git switch -c feature/name upstream/main
git cherry-pick <commit>
git push -u origin feature/name
gh pr create -R kil0bit-kb/scrcpy-gui --head vishwas0developers:feature/name
```
