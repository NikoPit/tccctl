# tccctl

A command-line tool to grant, deny, and reset macOS TCC permissions for individual apps.

> [!WARNING]
> `tccctl` edits the TCC databases directly. Back them up before making changes.
> macOS may block writes or ignore a saved decision. Your terminal may need
> Full Disk Access.

## Usage

```text
tccctl allow <PERM> <BUNDLE_ID | APP_PATH> [--csreq HEX] [--dry-run]
tccctl deny  <PERM> <BUNDLE_ID | APP_PATH> [--csreq HEX] [--dry-run]
```

Grant or deny one [permission](#permission-names) for an installed app.
The target can be a bundle ID such as `com.apple.TextEdit` or a path to an
`.app` bundle such as `/System/Applications/TextEdit.app`. Path targets are
resolved to the bundle ID stored in TCC. Use `./App.app` to disambiguate a bare
relative path from a bundle ID. Without `--csreq`, both commands require macOS
12 or later and verify the app's signature before writing.

Pass `--csreq <HEX>` to skip app lookup and signature verification and write a
serialized code signing requirement directly. The target must then be a bundle
ID. The hex bytes are stored in the `csreq` column verbatim, without
validation, so copy them from a trusted source such as an existing decision:
`sqlite3 TCC.db "SELECT hex(csreq) FROM access WHERE client = 'org.example.App'"`.

Add `--dry-run` to preview a change without opening the database. For example,
`tccctl allow camera com.apple.TextEdit --dry-run` shows where the camera
decision would be saved.

```text
tccctl reset <PERM> <BUNDLE_ID | APP_PATH> [--dry-run]
```

Remove the saved decision so the app can ask again. Bundle ID targets also
work for uninstalled apps; path targets must be readable app bundles. If no
decision exists, the command succeeds without changes.

```text
tccctl list [BUNDLE_ID | APP_PATH] [--user | --system]
```

List saved decisions for all apps, or pass a bundle ID or app path to show only
that app. By default, `list` reads both databases. Use `--user` or `--system`
to limit the results to one. Each row shows the database, bundle ID, service,
and decision, separated by tabs.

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
