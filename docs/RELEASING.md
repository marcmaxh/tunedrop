# Releasing

Installed copies of Tunedrop check
`https://github.com/marcmaxh/tunedrop/releases/latest/download/latest.json`
a few seconds after starting, download a newer version quietly and show
**Update now**. Updates are signed; the app refuses unsigned ones.

## One-time setup

The update signing key lives in `~/.tauri/tunedrop.key` (password in
`~/.tauri/tunedrop.key.password`). **Back both up somewhere safe** — without
them, installed copies can never be updated again. The public half is in
`app/src-tauri/tauri.conf.json`.

Store them as repository secrets:

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/tunedrop.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD < ~/.tauri/tunedrop.key.password
```

## Each release

1. In a pull request, bump the version in the root `Cargo.toml`
   (`[workspace.package]`), `app/package.json` and `app/package-lock.json`, then
   run `cargo check` (updates `Cargo.lock`).
2. Merge it into `main`. **Merging a new version publishes it.** Merging
   anything else publishes nothing.

GitHub does the rest; no tag needs to be pushed from a computer. Once the CI
tests pass on Linux and Windows, the **Release** workflow checks whether the
version already has a release. If not, it tests the core again, builds the
installer with the small FFmpeg from the same run, and publishes
`Tunedrop_<version>_x64-setup.exe` plus `latest.json`, creating the `v<version>`
tag.

If publishing fails, open the CI run on GitHub and choose **Re-run failed
jobs**. Pushing a tag by hand does not start a release.

## Notes

- The installer is unsigned (no paid certificate). On first install Windows
  shows "Windows protected your PC": click **More info → Run anyway**. Updates
  started from inside the app have not shown this warning in testing so far;
  check on Dad's PC (see the checklist).
- It installs per user (no administrator prompt) into
  `%LOCALAPPDATA%\Tunedrop`. Settings: `%APPDATA%\io.github.marcmaxh.tunedrop`.
  Logs: `%LOCALAPPDATA%\io.github.marcmaxh.tunedrop\logs`.
