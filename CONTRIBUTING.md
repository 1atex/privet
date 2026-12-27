# Contributing to Privet

Use a Windows x64 checkout with the Rust MSVC toolchain, Visual Studio C++ Build Tools and Windows SDK. The desktop and iOS targets can be developed independently.

## Windows

From the repository root in PowerShell, run `.\Build.cmd --test --ci` to avoid updating a locally registered app. For individual checks use the shared target directory to avoid rebuilding the Windows SDK bindings.

```powershell
$env:CARGO_TARGET_DIR = "$PWD\core\target"
foreach ($crate in 'core','native','telephony','notifications','telephony/access') {
    cargo test --release --locked --manifest-path "$crate/Cargo.toml"
    if ($LASTEXITCODE) { throw "$crate tests failed" }
    cargo clippy --release --locked --manifest-path "$crate/Cargo.toml" --all-targets --no-deps -- -D warnings
    if ($LASTEXITCODE) { throw "$crate lint failed" }
}
cargo test --release --locked --manifest-path native/Cargo.toml render_previews -- --ignored
```

The last command renders synthetic Direct2D scenes under `local/previews`. Do not run every ignored test. Some are for a real, explicitly authorized phone. Keep personal pairing state and captures out of fixtures. Review [data handling](SECURITY.md).

## Apple platform

See [ios/README.md](ios/README.md). Changes to the measurement model should include deterministic test cases for invalid data, external power and time boundaries. Signing material must stay outside the repository.

## Review checklist

- Keep protocol parsing and presentation separate. Preserve cancellation and key release on loss of focus or disconnection.
- Document changes to defaults, permissions or user-visible shortcuts in both guides.
- State which scenarios have been run on a device and which were only simulated. Report energy comparisons with elapsed time, charging status, brightness and workload.
- Use small pull requests. Avoid generated archives, Apple images, personal logs and unrelated formatting changes.