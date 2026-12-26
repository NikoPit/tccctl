# macOS VM tests

Run the suite from the repository root on an Apple Silicon Mac with Nix
flakes and macOS 14 or later. The host must support the guest macOS release.

```sh
nix run .#vm-tests
```

With Cargo on your path, `cargo vm-tests` and `cargo run -p vm-tests` run
the same suite. Both use Nix to build the guest tools and provide Tart.

The default suite tests camera, microphone, and accessibility in one VM.
[`sandbox-jail`](https://docs.rs/sandbox-jail/0.4.0/sandbox_jail/vm/struct.Vm.html)
boots a fresh headless Tart clone and waits for the Guest Agent. The runner
then checks for GUI login. If interrupted during startup, the runner waits
for `sandbox-jail` to return before handling the interruption. On exit,
`sandbox-jail` attempts to stop and delete the clone, even on failure.
It does not report cleanup errors. Check `tart list` if a clone is left behind.

Tart uses its default audio, clipboard, and USB settings. The runner shares
no host directories and streams the guest tools over standard input.

The first run downloads about 27 GB. Allow room for a 50 GB virtual disk
plus changes made in the clone. Tart caches the base locally. The flake
pins the macOS Tahoe base image by OCI digest in [default.nix](default.nix)
and allows the Tart package under its own license for these tests.

> [!IMPORTANT]
> The pinned macOS 26.6.2 guest ships with System Integrity Protection
> disabled. Only accessibility changes run with `sudo -n` inside the clone
> because its system TCC database belongs to root. The probe, all reads,
> and both media tests run as the logged-in guest user. The runner never
> changes SIP, file permissions, or the host's TCC settings.

## Options

```sh
cargo vm-tests --filter camera
cargo vm-tests --base my-local-vm --filter microphone
```

- `--filter` selects one of `camera`, `microphone`, or `accessibility`.
- `--base` selects a local Tart VM or OCI image. Use a clean, stopped macOS
  image with automatic GUI login and the Tart Guest Agent running as the
  logged-in user. Testing accessibility requires noninteractive sudo in the
  guest and a writable system TCC database. The runner only boots a fresh clone.

## What the tests check

The runner sends the CLI and a signed Swift app to the guest with `tart exec`.
It runs the CLI inside the VM and launches a fresh copy of the probe through
Launch Services for every observation. The probe checks its own authorization
status without requesting access or recording media.

| Operation | Camera or microphone | Accessibility |
| --- | --- | --- |
| Initial state | `notDetermined` | No saved decision, API not called |
| Allow | `authorized` | `true` |
| Allow again | `authorized` | `true` |
| Deny | `denied` | `false` |
| Allow again | `authorized` | `true` |
| Reset | `notDetermined` | `false` |

The runner checks `tccctl list` for the probe's bundle ID before each API
query. Deny must leave a `deny` row and reset must remove it. On Tahoe,
`AXIsProcessTrusted()` can itself create a denial when no decision exists.
The probe therefore checks only the requested permission and waits until
the first allow before querying accessibility. After reset the runner
checks for an absent row before verifying that the API returns `false`.

If the API reports an unexpected state, the runner logs the mismatch and
rechecks the API for up to 20 seconds. It never repeats a write to force
a result or restarts `tccd`. A persistent mismatch, an unexpected database
row, or a failed guest command fails the test.

`cargo test --workspace` runs the local tests without downloading an image
or starting a VM. To build just the signed probe, use `nix build .#tcc-probe`.
