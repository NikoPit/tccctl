# tccctl

A command-line tool to grant, deny, and reset macOS TCC permissions for individual apps.

> [!WARNING]
> `tccctl` edits the TCC databases directly. Back them up before making changes.
> macOS may block writes or ignore a saved decision. Your terminal may need
> Full Disk Access.

## Usage

```text
tccctl allow <PERM> <BUNDLE_ID|APP_PATH> [--dry-run]
tccctl deny  <PERM> <BUNDLE_ID|APP_PATH> [--dry-run]
```

Grant or deny one [permission](#permission-names) for an installed app.
Both commands require macOS 12 or later and verify the app's signature.

- A bundle ID such as `com.apple.TextEdit` uses Launch Services. All installed
  copies must have the same signing requirement.
- A path containing `/` selects one `.app` bundle and skips Launch Services.
  This works even if a Nix store app has not been indexed. Use `./Example.app`
  for a local bundle. A bare `Example.app` is treated as a bundle ID.

Path mode reads `CFBundleIdentifier` from the selected bundle. The decision
uses that ID and the signing requirement, so it can also apply to other
copies with the same identity. Use `--dry-run` to check the resolved ID
and database location without opening the database. In the last example,
`$out` is the Nix store output path.

```sh
tccctl allow camera com.apple.TextEdit --dry-run
tccctl deny microphone ./Example.app --dry-run
tccctl allow camera "$out/Applications/Example.app" --dry-run
```

```text
tccctl reset <PERM> <APP> [--dry-run]
```

Pass a bundle ID to remove the saved decision so the app can ask again.
This also works for uninstalled apps. If no decision exists, the command
succeeds without changes.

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
