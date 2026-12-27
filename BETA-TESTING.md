# Test GarageKit on Windows

**Made with AI** · GarageKit 0.1.6-beta.1

Use a disposable server copy. Keep a second, untouched backup on a different path. This beta
writes metadata and game files when you approve repairs or choose **Into resource**.

## Start here

1. Verify the ZIP's checksum against the value provided by the person who shared the build.
   In PowerShell, run `Get-FileHash -LiteralPath '.\GarageKit-v0.1.6-beta.1-windows.zip' -Algorithm SHA256`.
   If it differs, stop. Both executables are unsigned.
2. Extract the entire ZIP to a new folder. Run `GarageKit.exe`. Check that the title shows
   `0.1.6-beta.1`. The [MCP companion](MCP.md) is optional and starts only from a connected client.
3. Click **Open folder…** and select your **copy**. GarageKit can reopen a previously used
   folder at startup. Check the folder before any write. Close other tools that modify this copy.
4. Choose a separate output directory with enough room for a full export. For example, keep
   `D:\GarageKitTest\resources`, `D:\GarageKitTest\packs` and `D:\GarageKitTest\liveries` separate.

For an optional clean profile, open PowerShell in the extracted folder and run the following.
Use an absolute path to a dedicated, writable folder outside the resources. This keeps the beta's
recent folders, settings and scan cache separate. Close this PowerShell window after the test.

```powershell
$env:GARAGEKIT_DATA_DIR = 'D:\GarageKitTest\beta-profile'
New-Item -ItemType Directory -Path $env:GARAGEKIT_DATA_DIR -Force
.\GarageKit.exe
```

## Try these workflows

| Test | What to check |
|---|---|
| Scan | Compare the car and resource counts with the folders you chose. Check **Errors**, **Warnings** and **Locked**. Look at one car with a sound warning and confirm it appears in the warning filter. |
| Conflicts | Check the two source paths and the suggested changes. Cancel once and verify the files are unchanged. Hiding a copy is optional and affects desktop scans only. You can count it again on **Conflicts**. |
| Packs | Leave **Ignore escrowed resources** on. Verify the skipped count and keep those original resources enabled separately. With the box off, selecting a locked resource should prevent building. |
| Pack output | Build into an empty location. Read the warnings and check the manifest, client scripts, streams and spawn names. Open the new folder in GarageKit and rescan it. Try the same destination again and confirm the first pack stays intact. |
| Out-of-range IDs | If a kit, light or siren has an unsupported ID, check the suggested correction in **Packs**. Apply it to the packed copy and rescan. The original ID should stay unchanged in the source. |
| Repairs | On a copy, approve one unambiguous change. Compare the changed lines to the preview. Check the backups, reload and confirm the original finding is gone. |
| Liveries | Export one new livery and one replacement to a new folder. Inspect `WHAT_CHANGED.txt` and `HOW_TO_INSTALL.txt`. Open the export and check the kit, names and new models. Test **Into resource** only with a fresh disposable copy and follow the undo steps below. |
| MCP | Connect with the default read-only configuration and ask for a scan and pack preview. Enable only the permissions you want. Decline a proposed repair once to check that nothing changes. |

GarageKit carries over registered client scripts containing label definitions in full. Review their
other code, dependencies and paths before starting the pack. Server scripts, shared scripts,
external scripts and inactive files may need separate handling. Check loose downloads without a
manifest carefully. GarageKit infers a layout from their files.

## If a write stops or you want to undo it

Keep the app open until it gives a result. If the computer or app stops unexpectedly, keep
the test resources offline while you check what was written.

- **Pack** · Staging completes before the first folder is published. A later error can leave some
  completed folders. Check the paths in the error. Set the incomplete set aside and rebuild in
  a fresh location. Inspect any unrelated files before removing any folder.
- **New-folder livery** · The source stays unchanged. Inspect the export before copying anything.
  Keep the generated installation and change notes outside the deployed stream folder.
- **Repairs and optimization** · Look in `.garagekit-recovery\<run>\RESTORE.txt` under the
  folder you opened. Metadata backups sit beside the originals. Streamed asset backups stay
  outside `stream`.
- **Into resource liveries** · Look in `.garagekit-livery\<run>\RESTORE.txt` under the vehicle
  resource. One run can include changes to other resources, including a separate mod kit and
  models folder.

For a repair or in-place livery, stop the affected resources. Read the recovery log for that run.
Use `Get-FileHash -LiteralPath 'full path'` to check each current file against **Installed SHA-256**
and each backup against **Original SHA-256**. For a matching `RESTORE` entry, copy the file
listed after `FROM` back to its original path. For a matching `REMOVE new file` entry, remove
only that newly created file. Keep any file with a different checksum and review it manually.
A successful rollback can already have restored the original. If you cannot verify all the files,
start over from your independent backup. Rescan before restarting.

An interrupted write can leave a `.gk-stage-` file next to a destination. Once GarageKit is closed,
compare its exact path and hash with the temporary copy and installed hash in the log. Move only
confirmed leftovers out of the test resources. GarageKit excludes these files from future exports.

## Check in FiveM

Use an isolated test server. Enable each new pack once, with the audio resource first. Disable the
originals that the new packs replace. Keep skipped escrowed resources and required dependencies
enabled. Spawn representative vehicles and test handling, lights, sirens, tuning parts, livery
names and artwork. Listen for the correct engine sound on each car, especially after merging
sound packs. Check the server and client logs after a restart.

## Report a problem

Include the GarageKit version, Windows version, FiveM build if relevant, the steps to reproduce,
what you expected and what happened. For layout problems include the display scale and window
size. Copy the exact message after removing private names and paths. Share a minimal example you
have permission to distribute. Keep paid assets, keys, server configuration and full recovery
logs private.
