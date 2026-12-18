# Server details in a modpack

For a step-by-step guide to both extra manifest keys, with a full example, see
[pack-authors.md](pack-authors.md).

The **Server** page and the pre-launch check need no extra hosting: they read
everything from the modpack players already install.

| What players see | Where it comes from |
| --- | --- |
| Version check, **Update to** button, pre-launch warning | The pack's newest release on Thunderstore/Hexium |
| **What's new** | The newest version's CHANGELOG |
| **Known issues** | The section of the newest version's README under a heading called `Known issues` (any heading level), up to the next heading of the same level |
| Live status, players online, address, Discord | The `server` object in manifest.json (below) |
| Check of extra client mods | `allowed_client_mods` / `blocked_client_mods` in the same object |

## The `server` object

Fill in the server fields on the app's export page, which writes it to the
pack's manifest.json, next to `dependencies`, or add it there by hand. Every
field is optional. Other mod managers ignore the extra key.

```json
"server": {
  "name": "Example Server",
  "address": "SERVER_IP:PORT",
  "discord": "https://discord.gg/your-invite",
  "allowed_client_mods": ["Azumatt-Where_You_At", "MSchmoecker-VNEI"],
  "blocked_client_mods": ["JereKuusela-Server_devcommands"]
}
```

- `address`: the address players join with (`host:port`). The app asks the
  server for its status on the next port up, Valheim's query port.
- `allowed_client_mods`: `Owner-Name` of extra client mods the server accepts.
  Their dependencies count as allowed too.
- `blocked_client_mods`: `Owner-Name` of mods the server refuses.

The app reads the object when a pack version is downloaded, so changes reach
players with the next pack update. Known issues and the changelog are read
fresh each time the page opens.

The extra-mods check matches Thunderstore package names. Servers that validate
plugins (ServerManager, for example) decide by plugin, so keep the lists in
step with the server's own.

Hexium keeps extra manifest keys (tested with `optional_dependencies`);
Thunderstore is untested.
