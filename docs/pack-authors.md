# Making a modpack for Gale: Modpack Edition

Gale: Modpack Edition reads three extra keys from a modpack's `manifest.json`:

- `optional_dependencies`: mods players may leave out
- `admin_mods`: mods only the server's admins need, kept out of the pack
- `server`: the game server the pack is for, which the **Server** page and
  the pre-launch check use

Other mod managers (official Gale, r2modman, Thunderstore Mod Manager)
ignore these keys, so a pack that uses them still installs normally
everywhere else.

## The easy way: the export page

You don't need to edit anything by hand. In Gale: Modpack Edition, open the
profile and go to the export page: **Export → ...modpack** in the menu bar, or
the box icon (**Export modpack**) in the left sidebar. There:

- tick mods under **Optional and admin mods**: **Optional** for mods players
  may leave out, **Admin** for mods only admins need
- fill in **Server name**, **Server address**, **Server Discord**, and
  optionally **Allowed client mods** and **Blocked client mods**

Then click **Export** (makes a zip) or **Upload**. The app writes both keys
for you, leaving out any field you left empty.

### Updating a pack you already publish

Keep a profile with the pack's last release installed. Update the mods you
want to update, and install the extra mods players may add but **disable**
them, so they stay out of the pack. Then open the export page and click
**Fill in from (your pack)** at the top. It takes everything from the
installed pack:

- name, description, website, readme, changelog and icon
- the next version number (1.0.13 becomes 1.0.14)
- the optional mods and server details from its manifest
- any other files the pack has at the top of its zip (a `required.yml`, say),
  listed under **Other files in the pack**
- the FAQ entries its Hexium page shows, listed as `faq/…`. Hexium builds a
  pack page's **FAQ** tab from a `faq` folder in the zip; installing a pack
  drops that folder, so the app asks the pack's page which files were in it.
  To add new ones, click **Add FAQ files**
- the profile's disabled mods, added to **Allowed client mods**

Click **Generate changelog for (version)** to add what changed since the
installed release, check the page, and export.

The Server page and optional mods use what's in a pack's zip when the app
downloads it. So after you export, they won't show your changes in that same
profile until the new version is published and installed.

### Large packs

Uploading a big pack (tens of MB) straight to Hexium or Thunderstore can take
a few minutes on a slow connection; the app waits up to 15 minutes. If an
upload fails anyway, use **Export** and upload the zip on the website.

## By hand

To add the keys to a pack made some other way:

1. Unzip the pack. At the top level of the zip you'll find `manifest.json`,
   `icon.png` and `README.md`.
2. Open `manifest.json` in a text editor (Notepad works; VS Code shows
   mistakes) and add the keys, as in the example below.
3. Zip the files again so `manifest.json`, `icon.png` and `README.md` are at
   the **top level** of the zip, not inside a folder. On Windows, select the
   files themselves (not the folder they're in) → right-click → *Send to →
   Compressed (zipped) folder*.
4. Upload it as a new version. Raise `version_number` first, or the site
   refuses it.

### Full example

```json
{
  "name": "MyServerPack",
  "version_number": "1.2.0",
  "website_url": "",
  "description": "The mods for My Valheim Server",
  "dependencies": [
    "denikson-BepInExPack_Valheim-5.4.2360",
    "ValheimModding-Jotunn-2.30.0",
    "RandyKnapp-EpicLoot-0.16.1",
    "MSchmoecker-VNEI-0.17.6",
    "Azumatt-Where_You_At-1.1.0"
  ],
  "optional_dependencies": [
    "MSchmoecker-VNEI",
    "Azumatt-Where_You_At"
  ],
  "server": {
    "name": "My Valheim Server",
    "address": "SERVER_IP:PORT",
    "discord": "https://discord.gg/your-invite",
    "allowed_client_mods": ["Azumatt-Minimal_UI"],
    "blocked_client_mods": ["JereKuusela-Server_devcommands"]
  }
}
```

### `optional_dependencies`

Mods players may leave out. The app installs them with the pack like any
other mod, but lists them in their own **Optional mods** section, where
players can remove them. A mod a player removed stays out when the pack
updates or is resynced.

- Write each mod as `Owner-Name`, **without** the version number:
  `MSchmoecker-VNEI`, not `MSchmoecker-VNEI-0.17.6`. Capitals don't matter.
- Each mod must **also** be in `dependencies` (with its version, as usual).
  A name that isn't in `dependencies` is ignored.
- When a profile has more than one pack, a mod counts as optional only if
  every pack that includes it marks it optional.

### `admin_mods`

Mods only the server's admins need: server commands, world editing, admin
building tools. They're **not** in `dependencies`, so players never download
them and the pack stays smaller.

```json
"admin_mods": ["JereKuusela-Server_devcommands-1.94.0", "Azumatt-InfinityHammer-1.4.0"]
```

- Write each mod **with** its version, `Owner-Name-1.2.3`, so every admin
  gets the same one. `Owner-Name` alone means the newest version.
- Don't also list them in `dependencies`.
- The export page writes this for you: tick **Admin**, and it lists the
  version installed in the profile you export from.

Admins right-click the pack in the mod list and choose **Install admin mods**.
It lists each one with what the profile has, and installs the missing ones (or
the ones at another version) at the listed versions, with their dependencies.
When the pack updates, admin mods the profile has are moved to the versions
the new release lists, and a mod the pack moved from `dependencies` to
`admin_mods` isn't removed.

The list is in the manifest, so anyone can read it and install them; the menu
item is there for everyone with the pack. What an admin mod lets someone do is
still up to the server (ServerManager, admin lists), not the app.

An admin mod players may also use, like Infinity Hammer, can be in both
`admin_mods` and the server's `allowed_client_mods`.

### `server`

Every field is optional; leave out the ones you don't need.

| Field | What it does |
| --- | --- |
| `name` | Shown as the heading on the Server page. |
| `address` | The address players join with, as `host:port` (the game port, often 2456). The app asks the server for its status on the **next port up** (2457 here), Valheim's query port, and shows whether it's online, players online, ping and the game version. That port must be reachable; most server hosts open it by default. |
| `discord` | An invite link, shown as a Discord button. |
| `allowed_client_mods` | Mods **not in the pack** that players may add themselves, because the server accepts them. Their own dependencies count as allowed too. A player with an extra mod that's not on this list is warned before launch. The mod list offers them under **Approved by the server**, in the Optional mods panel, with **Add** and **Add all** buttons (newest version). |
| `blocked_client_mods` | Mods the server refuses. A player who has one is warned before launch. |

Both lists use `Owner-Name` without a version, like `optional_dependencies`.
A mod that's **in** the pack but that players may remove belongs in
`optional_dependencies`, not `allowed_client_mods`.

The check matches Thunderstore/Hexium package names. Servers that check
plugins (ServerManager, for example) decide by plugin, so keep these lists in
step with the server's own settings.

### Other things the Server page shows

These come from files every pack already has, so there's nothing to add:

- **What's new**: the newest version's `CHANGELOG.md`.
- **Known issues**: the part of the newest version's `README.md` under a
  heading called `Known issues` (any heading level), up to the next heading of
  the same level.
- **Version check**: whether the player has the newest version of the pack.

## Common mistakes

- **Invalid JSON.** Every item in a list, and every key, is separated by a
  comma, but there's **no** comma after the last one. Keys and text go in
  straight double quotes (`"`), not curly ones. If the site rejects the
  upload or the keys seem to be ignored, paste `manifest.json` into a JSON
  checker such as jsonlint.com.
- **A version number in `optional_dependencies`** or the client mod lists.
  Use `Owner-Name` only.
- **An optional mod missing from `dependencies`.** It has to be in both.
- **Files inside a folder in the zip.** `manifest.json` must be at the top
  level.

## When players get the changes

The app reads `optional_dependencies` and `server` when a pack version is
downloaded (`admin_mods` from the saved copy of the pack), so changes reach players when they update to the new pack
version. The changelog and known issues are read fresh each time the Server
page opens.

## Where it works

Hexium keeps `optional_dependencies` and `server` in the packages it serves
(tested); `admin_mods` hasn't been tested on Hexium yet. Thunderstore
hasn't been tested yet.
