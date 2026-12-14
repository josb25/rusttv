# HY320F Fork Workflow & Regression Prevention

This repository (`josb25/rusttv`) tracks the `hy320f` trunk branch for the Magcubic HY320F projector alongside the paired hardware repository (`josb25/hy320f-linux`, `main` branch).

## Mandatory Rules

1. **Single trunk branch — never deploy from feature or PR branches.**
   - All HY320F work lives on `hy320f` (`josb25/rusttv`) and `main` (`josb25/hy320f-linux`).
   - Do not create or leave long-lived feature branches around.
   - To upstream a coherent milestone to `damienmiheev/rusttv`, cherry-pick or squash those commits onto a short-lived temporary branch off upstream `main`, open the PR, and delete the temporary branch once merged.

2. **Always edit → test → deploy from clean git → verify → commit & push.**
   - Never hot-patch binaries or config files directly on the projector and promise to "commit later".
   - Always deploy from clean git checkouts using `hy320f-linux/tools/deploy-to-device.sh`, which stamps `/etc/hy320f-version` and runs `hy320f-smoke-test`.
   - Every deployed `rusttv-launcher-linux` binary embeds its git branch and SHA (`--version` and startup log).

3. **Keep `hy320f-linux/rusttv.rev` pinned.**
   - Whenever `hy320f` advances and is verified, update `rusttv.rev` in `hy320f-linux` so builds and deployments never drift silently.

4. **One concern per commit.**
   - Never bundle UI reorganizations, theme changes, and bug fixes into a single commit.

5. **Run all local checks before every push.**
   ```bash
   cargo fmt --all --check
   cargo clippy -p rusttv-launcher --all-targets -- -D warnings
   cargo test -p rusttv-launcher
   ```
   (Plus `--workspace` / `cargo deny check` whenever touching shared crates or dependencies.)

6. **Guard every regression with a test or smoke check.**
   - Every fixed regression gets a unit test (e.g., `device.d` schema parsing, settings overflow bounds, OSK state machine) or an automated check in `hy320f-linux/tools/smoke-test.sh` and `hy320f-linux/docs/REGRESSION_CHECKLIST.md`.
