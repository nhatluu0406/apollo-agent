# Windows portable data root

Apollo keeps each profile in one protected folder. Without `--data-dir`, both `apollo.exe` and `apollo-runner.exe` use the `data\` folder beside the executable. The current directory, `PATH` lookup and `%LOCALAPPDATA%` do not affect the choice. The [bootstrap contract](../contracts/v1/runtime-bootstrap.md#data-root-selection) defines the rule.

- Extract the portable ZIP to a writable local NTFS folder. The first `apollo-runner serve` or Desktop launch creates `data\`.
- `--data-dir <absolute path>` selects a separate profile. A relative path, a path under a file, or an inaccessible folder fails with a typed error. Apollo never falls back to another root.
- To refresh a bundle, replace the executables and keep the existing `data\` folder.

## Upgrade and roll back

A newer pair migrates the profile schema on its first start. An older runner then refuses the profile with `unsupported_schema_version`, so a rollback needs the data saved before the upgrade:

1. Stop the runner and close Desktop.
2. Save the profile with its permissions: `robocopy "<bundle>\data" "D:\Backups\apollo-data-<date>" /E /COPY:DATS /DCOPY:DAT`. A plain `Copy-Item` or Explorer copy inherits the destination's permissions, and Apollo refuses it with `profile_acl_unsafe`.
3. Replace both executables and start the new pair.
4. To roll back, stop the runner, put the previous executables back, set the upgraded `data\` folder aside and copy the saved profile back with the same `robocopy` options.

The portable rehearsal in `scripts/portable_package.py` runs these steps with an earlier release pair.

## Back up and restore a profile

While the runner is running and no task is active, back up the profile into a folder outside it:

```powershell
.\apollo-runner.exe profile backup plan --destination "D:\Backups"
.\apollo-runner.exe profile backup create --plan <plan_id> --key backup-1
.\apollo-runner.exe profile backup status <operation_id>
```

An external workspace joins the backup only with `--include-workspace` and `--reviewed-bytes` equal to the planned size. Credentials, logs, runtime files, WebView2 data and staging are never copied. Settings › Storage starts the same backup from Desktop.

Restore runs offline into a new, empty folder that no runner owns:

```powershell
.\apollo-runner.exe profile restore --backup "D:\Backups\apollo-profile-<id>-<time>" --data-dir "E:\Apollo\data"
```

Add `--workspace-root <new empty folder>` when the backup includes an external workspace. Restore never writes to the original workspace folder. Every connection needs its credential again, and schedules stay paused. The [profile backup contract](../contracts/v1/profile-backup.md) defines the checks and refusals.

## Profiles from earlier builds

Builds before R1.0p defaulted the raw CLI to `%LOCALAPPDATA%\Apollo\data`. Apollo does not read, move or delete that folder. To keep using it, pass it explicitly:

```powershell
.\apollo-runner.exe serve --data-dir "$env:LOCALAPPDATA\Apollo\data"
```

To move it beside a bundle, copy it while no runner owns it:

1. Stop the runner: `.\apollo-runner.exe shutdown --data-dir "$env:LOCALAPPDATA\Apollo\data"`. Close Desktop.
2. Back up the folder with its permissions, for example `robocopy "$env:LOCALAPPDATA\Apollo\data" "D:\Backups\apollo-data-<date>" /E /COPY:DATS /DCOPY:DAT`.
3. Confirm the bundle has no `data\` folder, then copy the profile to `<bundle>\data` with `robocopy "$env:LOCALAPPDATA\Apollo\data" "<bundle>\data" /E /COPY:DATS /DCOPY:DAT`. Keep the owner-only ACLs.
4. Start `.\apollo-runner.exe serve` from the bundle and confirm `.\apollo-runner.exe status` reports the original `profile_id`.
5. Keep the backup until the moved profile is verified. Delete the old folder only when you no longer need it.

To restore, stop the runner, set the moved `data\` folder aside and copy the backup back to its original location with the same `robocopy` options. A failed ACL or ownership check returns `profile_acl_unsafe` or `profile_owner_mismatch` and is never repaired automatically.
