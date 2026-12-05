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

1. Bump `version` in the root `Cargo.toml` (`[workspace.package]`), e.g. `0.2.0`.
2. `cargo check` (updates `Cargo.lock`), commit.
3. `git tag v0.2.0 && git push origin main v0.2.0`

The **Release** workflow tests the core on Windows, builds the installer with
the small FFmpeg (built by the FFmpeg workflow and tested in the same run), and publishes `Tunedrop_<version>_x64-setup.exe` plus
`latest.json`. The tag must match the version, or the workflow stops.

## Notes

- The installer is unsigned (no paid certificate). On first install Windows
  shows "Windows protected your PC": click **More info → Run anyway**. Updates
  started from inside the app have not shown this warning in testing so far;
  check on Dad's PC (see the checklist).
- It installs per user (no administrator prompt) into
  `%LOCALAPPDATA%\Tunedrop`. Settings: `%APPDATA%\io.github.marcmaxh.tunedrop`.
  Logs: `%LOCALAPPDATA%\io.github.marcmaxh.tunedrop\logs`.
