# Connect an AI client to GarageKit

**Made with AI** · This guide covers the optional Windows companion in the GarageKit ZIP.

Start with a copy of your resources. Keep a separate backup. You can leave both optional permissions
off and still ask for a health check, a conflict review or a dry run of a pack.

## Connect in five steps

1. Extract the ZIP to a permanent folder. Keep `GarageKit.exe` and `garagekit-mcp.exe` together.
2. Run `GarageKit.exe` and open the copy of your resources folder. A single car or pack works too.
3. Click **MCP…** in the bottom bar. Check the folder and choose the access you want.
4. Click **Copy MCP config**. In a client that accepts `mcpServers` JSON, add the `garagekit` entry
   to its existing list. Preserve any other servers. If the client uses a form, select local
   **stdio**, enter `command` as the executable and add each item in `args` as a separate argument.
5. Reconnect or restart the client. Ask it to run `scan` and report the folder totals and enabled
   permissions. You should see seven tools with both boxes off.

Your client starts the companion when it connects. GarageKit can be closed after setup. There is
no URL, background service, API key or network listener to configure. Opening **MCP…** and copying
the settings do not change an existing connection. To revoke access, remove the entry in the client
and disconnect it. To narrow access, replace the entry and reconnect.

## Choose what the client can do

| Permission | Tools and behavior |
|---|---|
| Default, read-only | `scan` refreshes the inventory. `list_resources`, `list_cars`, `inspect_car` and `list_conflicts` query it. `preview_fix` and `preview_pack` explain proposed changes without writing them. |
| **Build packs in a separate folder** | Adds `build_pack`. Choose an existing, separate output directory. The client can create new pack folders there after a successful preview, without another Windows prompt. It cannot replace an existing pack or change `server.cfg`. |
| **Allow conflict repairs with my confirmation** | Adds `apply_fix`. For one previewed ID or name change, a Windows dialog shows the target and edits. Approving can update several metadata files in that resource, with a backup beside each one. Declining leaves the files alone. |

These choices are independent. The server only accepts identifiers from its configured scan for
resource selection. There are no tools for arbitrary file access, running commands, installing
packs, deleting resources or bypassing escrow. The server uses the [Rust MCP SDK](https://github.com/modelcontextprotocol/rust-sdk)
over [standard input and output](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports).

**Privacy.** The server scans the configured tree, including copies hidden in the desktop app.
Resource and car names, local paths, issue details and excerpts of metadata may reach your AI
client and its model provider. Only connect folders and clients you trust. If a client has its own
filesystem or shell tools, those permissions are managed separately by that client.

## Example configuration

This read-only example uses Windows paths. Replace them with your own. Use the absolute path to
`garagekit-mcp.exe` as the command, with no extra quotes inside the string.

```json
{
  "mcpServers": {
    "garagekit": {
      "command": "C:\\Tools\\GarageKit\\garagekit-mcp.exe",
      "args": ["--root", "D:\\GarageKitTest\\resources"]
    }
  }
}
```

To enable both extra permissions, replace the `args` array with the following.

```json
["--root", "D:\\GarageKitTest\\resources", "--output", "D:\\GarageKitTest\\packs", "--allow-fixes"]
```

Use existing absolute folders. Neither folder can contain the other. Omit `--allow-fixes` for
pack creation only. Omit `--output` and its path for confirmed repairs only.

## Try it

- “Scan my resources. Show the cars with duplicate spawn names and explain where each is defined.”
- “Inspect my coupe and show its handling, engine sound, missing files and tuning kit issues.”
- “Preview a pack called weekend_cars from these three resources. List any escrowed resources you skipped. Stop before building.”
- “Show the exact changes for the first repairable mod kit conflict, then wait for me.”

Ask the client to use `scan` after editing files. List tools support `query`, zero-based `offset`
and `limit` from 1 to 100. Use the exact resource ID, including category folders. Use `.` if the
scan root itself is the resource. For ambiguous spawn names include the resource ID in `inspect_car`.

A pack preview accepts `resources`, `name`, optional `split` from 1 to 12 and optional
`ignore_escrowed`. The last option defaults to true independently of the desktop checkbox.
An escrowed resource is skipped as a whole, including its sound files. Keep it running separately.
If you set this option to false, selecting an escrowed resource blocks the build. An empty pack
cannot be built. Review warnings, generated scripts, audio and metadata before using the output.
An out-of-range kit, siren or light ID can also block a pack. To fix only the packed copy,
review the suggested change in the desktop **Packs** page. The MCP tool `apply_fix` changes the
configured resources after confirmation, so use it only when that is the intended result.

A writable preview returns a one-use `preview_id`. Only the most recent preview on that connection
is valid. A rescan replaces the conflict IDs and clears the preview. For a repair, use the one-based
`change` number shown by `preview_fix`. Confirm only if the Windows dialog matches what you requested.
Keep other editors closed during writes. Reload the desktop app after an approved repair.

Successful repairs return `backups` and `restore_instructions` as paths relative to the configured
resources folder. Keep the matching `.garagekit-recovery\<run>\RESTORE.txt` with the backups.
Use the [beta recovery guide](BETA-TESTING.md) to compare file checksums before restoring. If a
split build stops while publishing folders, keep the completed parts off the server and build a
fresh set in an empty location. Keep the original escrowed resources enabled separately.

## Troubleshooting

- **No server found** — Extract both programs from the same ZIP. Recopy the configuration if you
  moved either folder. In PowerShell, `.\garagekit-mcp.exe --version` checks the executable.
- **No write tools** — The default is read-only. Reopen **MCP…**, set the permissions, update the
  client entry and reconnect. Opening the setup screen again always starts with both boxes off.
- **No preview ID** — Check the selected permission, `ready`, `issues`, `blocked` and `review_required`.
  Some shared kit names, inactive label scripts or unregistered metadata need manual review.
- **Incomplete resources** — If `scan` reports `incomplete_resources`, check `inventory_error` in
  `list_resources` for the affected cars or audio packs. Close other programs using the files and
  run `scan` again. GarageKit needs to be able to check the resource before writing it.
- **Changed files or expired preview** — Run `scan`, look up the identifiers again and preview the
  operation again. Existing output folders need a different pack name.
- **Repair waiting** — Look for a GarageKit confirmation dialog on the Windows desktop. Use
  read-only access if no one is present to review changes.
