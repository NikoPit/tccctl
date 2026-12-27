# tccctl

A command-line tool to grant, deny, and reset macOS TCC permissions for individual apps.

> [!WARNING]
> `tccctl` edits the TCC databases directly. Back them up before making changes.
> macOS may block writes or ignore a saved decision. Your terminal may need
> Full Disk Access.

## Usage

```text
tccctl allow <PERM> <APP> [--app-path <PATH>] [--dry-run]
tccctl deny  <PERM> <APP> [--app-path <PATH>] [--dry-run]
```

Grant or deny one [permission](#permission-names) for an installed app.
Use the app's bundle ID for `APP`, such as `com.apple.TextEdit`. Both commands
require macOS 12 or later and verify the app's signature before writing.

By default, both commands look up installed copies through Launch Services
and require them to have the same signing requirement. Use `--app-path` to
verify only the specified `.app` bundle, for example when a Nix store app
is not yet indexed or installed copies have different signatures.
Here, `$out` is the Nix store output path.

```sh
tccctl allow camera org.example.App --app-path "$out/Applications/Example.app" --dry-run
```

The bundle's `CFBundleIdentifier` must match `APP` and its signature must
be valid. If verification fails, the command stops without looking up other
copies. The saved decision still uses the bundle ID and signing requirement.

Add `--dry-run` to preview a change without opening the database. For example,
`tccctl allow camera com.apple.TextEdit --dry-run` shows where the camera
decision would be saved.

```text
tccctl reset <PERM> <APP> [--dry-run]
```

Remove the saved decision so the app can ask again. This also works for
uninstalled apps. If no decision exists, the command succeeds without changes.

```text
tccctl list [APP] [--user | --system]
```

List saved decisions for all apps, or pass a bundle ID to show only that app.
By default, `list` reads both databases. Use `--user` or `--system` to limit
the results to one. Each row shows the database, bundle ID, service, and
decision, separated by tabs.

## Permission names

`PERM` accepts either the short name or the full TCC service identifier listed
below.

| Permission | TCC service |
| --- | --- |
| `accessibility` | `kTCCServiceAccessibility` |
| `calendar` | `kTCCServiceCalendar` |
| `camera` | `kTCCServiceCamera` |
| `contacts` | `kTCCServiceAddressBook` |
| `desktop-folder` | `kTCCServiceSystemPolicyDesktopFolder` |
| `documents-folder` | `kTCCServiceSystemPolicyDocumentsFolder` |
| `downloads-folder` | `kTCCServiceSystemPolicyDownloadsFolder` |
| `full-disk-access` | `kTCCServiceSystemPolicyAllFiles` |
| `input-monitoring` | `kTCCServiceListenEvent` |
| `microphone` | `kTCCServiceMicrophone` |
| `network-volumes` | `kTCCServiceSystemPolicyNetworkVolumes` |
| `photos` | `kTCCServicePhotos` |
| `photos-add` | `kTCCServicePhotosAdd` |
| `reminders` | `kTCCServiceReminders` |
| `removable-volumes` | `kTCCServiceSystemPolicyRemovableVolumes` |
| `screen-capture` | `kTCCServiceScreenCapture` |
