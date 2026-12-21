# Windows portable data root

Apollo keeps each profile in one protected folder. Without `--data-dir`, both `apollo.exe` and `apollo-runner.exe` use the `data\` folder beside the executable. The current directory, `PATH` lookup and `%LOCALAPPDATA%` do not affect the choice. The [bootstrap contract](../contracts/v1/runtime-bootstrap.md#data-root-selection) defines the rule.

- Extract the portable ZIP to a writable local NTFS folder. The first `apollo-runner serve` or Desktop launch creates `data\`.
- `--data-dir <absolute path>` selects a separate profile. A relative path, a path under a file, or an inaccessible folder fails with a typed error. Apollo never falls back to another root.
- To refresh a bundle, replace the executables and keep the existing `data\` folder.

## Profiles from earlier builds

Builds before R1.0p defaulted the raw CLI to `%LOCALAPPDATA%\Apollo\data`. Apollo does not read, move or delete that folder. To keep using it, pass it explicitly:

```powershell
.\apollo-runner.exe serve --data-dir "$env:LOCALAPPDATA\Apollo\data"
```

To move it beside a bundle, copy it while no runner owns it:

1. Stop the runner: `.\apollo-runner.exe shutdown --data-dir "$env:LOCALAPPDATA\Apollo\data"`. Close Desktop.
2. Back up the folder, for example `Copy-Item -Recurse "$env:LOCALAPPDATA\Apollo\data" "D:\Backups\apollo-data-<date>"`.
3. Confirm the bundle has no `data\` folder, then copy the profile to `<bundle>\data` with `robocopy "$env:LOCALAPPDATA\Apollo\data" "<bundle>\data" /E /COPY:DATS /DCOPY:DAT`. Keep the owner-only ACLs.
4. Start `.\apollo-runner.exe serve` from the bundle and confirm `.\apollo-runner.exe status` reports the original `profile_id`.
5. Keep the backup until the moved profile is verified. Delete the old folder only when you no longer need it.

To restore, stop the runner, set the moved `data\` folder aside and copy the backup back to its original location. A failed ACL or ownership check returns `profile_acl_unsafe` or `profile_owner_mismatch` and is never repaired automatically.
