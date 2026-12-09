# talismanai/docxide-pdf

A fork of [sverrejb/docxide-pdf](https://github.com/sverrejb/docxide-pdf).

## Branches

- `main` mirrors upstream `main` and nothing else. It only ever moves
  forward to upstream (`git push origin upstream/main:main`, or GitHub's
  "Sync fork"). Branches for upstream pull requests start here.
- `getenter` is upstream `main` plus our changes on top, one commit per
  change, ending in one release commit. Our pull requests target it, and
  releases are tagged on it.

## Syncing with upstream

```bash
git fetch upstream origin
git push origin upstream/main:main                  # fast-forward the mirror
git switch getenter && git rebase upstream/main     # replay our changes
# resolve conflicts, cargo check / clippy / tests, then
git push --force-with-lease origin getenter
```

Drop a commit of ours from `getenter` once upstream has merged it (`git
cherry upstream/main getenter` marks those with `-`).

## Releases

Versions are `<upstream version>-talisman.<n>`, restarting at 1 when the
upstream version changes. A release bumps `Cargo.toml` / `Cargo.lock` on
`getenter`, then tags it `v<version>`. Consumers (docxtpl-native, and through
it talisman's docx-pipeline) pin the tag, never a branch: `getenter` is
rewritten by every sync, and tags keep earlier releases reachable.
