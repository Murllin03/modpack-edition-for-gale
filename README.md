# Gale: Modpack Edition

An **unofficial** edition of [Gale](https://github.com/Kesomannen/gale) by Kesomannen, made for people who play modpacks. It works with every game Gale supports. It is not made or supported by Gale's developer: please report problems with it [here](https://github.com/Murllin03/modpack-edition-for-gale/issues), not to Gale.

**It installs next to official Gale, not over it.** It's a separate app with its own profiles, so your Gale install and its profiles are never changed, and you can keep using both: Gale for everything else, this one for your modpacks. Uninstalling either leaves the other as it is.

## What's different

- **Updating a modpack updates all of its mods.** In official Gale, updating a modpack only updates the pack itself and leaves the mods inside it on their old versions. Here, updating a modpack (or changing its version, or installing it into a profile) brings every mod in the pack to exactly the version the pack lists, so you match what the server expects. Mods a pack lists that can't be found are skipped instead of failing the update. Works for Thunderstore and Hexium modpacks.
- **Asks before removing mods.** When a pack update drops mods, you choose which of them to remove.
- **Resync with modpack.** Right-click a modpack → *Resync with modpack* puts the profile back to that pack's versions: reinstalls mods you removed and undoes mods you upgraded or downgraded. Disabled mods stay disabled.
- **Optional mods.** Pack authors can mark mods optional (see below). They're listed in their own section under the main list, where you add or remove them whenever you like; mods you removed stay removed when the pack updates.
- **Modpacks stay at the top** of the mod list.
- **More than one modpack in a profile** (say a server pack plus an add-on pack): the top one comes first. Where packs include the same mod at different versions, the top pack's version is used, so updating or resyncing the others doesn't undo it. Drag packs to change which comes first. A mod counts as optional only if every pack that includes it marks it optional.
- **Warns before launching** when a modpack is out of date, mods are off the pack's versions, or extra mods would be refused by the pack's server, with Update and Resync buttons right there.
- **Server page (Valheim).** For packs that name their server: live status, players online, the pack's known issues and changelog, and a check of extra client mods against the server's allowed and blocked lists. See [docs/modpack-server.md](docs/modpack-server.md).
- **Ordinary updates bring their dependencies along.** Updating any mod also upgrades dependencies you have at an older version than it needs. It never downgrades them.
- **Copy a mod to another profile.** Right-click an installed mod → **Copy to** and pick a profile. It gets the same version, plus any dependencies that profile is missing, at the versions you use; mods imported from a file are copied too. If the profile has another version, the app asks before replacing it. Configs aren't copied.
- "Update all" is unchanged: it updates every mod to its newest version, which can put you ahead of a modpack. Use the modpack's own update (or Resync) when you play on a modpack server.
- **Keeps the logs of the last 10 sessions.** Games overwrite their log on every start, so before launching, the previous session's log (and on Windows, Unity's `Player.log`) is copied to the profile's `log-history` folder. Open it with *File → Open profile folder*.
- **Installs next to official Gale** as its own app, with its own profiles. Official Gale is left untouched, and you can keep using both.

### For pack authors

Both extras are plain keys in the pack's manifest.json, which other mod managers ignore:

```json
"optional_dependencies": ["Azumatt-Where_You_At", "MSchmoecker-VNEI"],
"server": { "name": "My Server", "address": "SERVER_IP:PORT" }
```

`optional_dependencies` lists mods (as `Owner-Name`, each also kept in `dependencies`) that players may leave out. You don't have to edit it by hand: on the app's **Modpack** page, tick the mods under *Optional mods*, and both *Export* and *Upload* write the list. Hexium keeps the key in the packages it serves (tested); Thunderstore hasn't been tested yet. **[docs/pack-authors.md](docs/pack-authors.md)** is the full guide: every field, a complete example `manifest.json`, and how to add the keys by hand. Exporting a profile that has modpacks installed makes a pack that replaces them: it lists their mods itself, not the packs, so tick any mods that should stay optional.

#### Releasing an update of your pack

Open the export page from **File → Export → ...modpack** and click **Fill in from (your pack)**. It copies everything from the installed pack:

- name, description, readme, changelog and icon, plus the next version number
- the optional mods, and the server name, address and Discord
- the pack's other files (a `required.yml`, say), which you can open, edit or remove right on the page
- the mods marked **Optional** or **Admin**. Admin mods are left out of the pack and listed with their versions as `admin_mods`; admins install them from the pack's right-click menu, **Install admin mods**, and they stay at the pack's versions when it updates
- the pack's **FAQ** entries: Hexium builds a pack page's FAQ tab from a `faq` folder in the zip, and **Add FAQ files** adds new ones

**Generate changelog** lists what changed since the installed release, and **Undo** takes it back.

Uploading to Hexium:

- The app first checks that your API token can publish as the pack's author, so a wrong team fails in seconds instead of after the upload. A token belongs to one team.
- Large packs don't time out. An 84 MB pack took about 6 minutes, with a progress bar the whole way.
- The result stays on the page until you dismiss it.
- Hexium may publish an update **hidden**. Check the pack's page afterwards and unhide the version if you need to.

## Install

1. **[Download the installer](https://github.com/Murllin03/modpack-edition-for-gale/releases/latest/download/Gale-Modpack-Edition-Setup.exe)** (always the newest version; also on the [releases page](https://github.com/Murllin03/modpack-edition-for-gale/releases/latest)).
2. Run it. Windows SmartScreen may warn that the installer is unrecognised (it isn't code-signed, and it's new): click *More info* → *Run anyway*. You only see this once; later updates install from inside the app.
3. Open **Gale - Modpack Edition** from the Start menu. The first time, it offers to copy your profiles, mods and settings from official Gale. A progress window shows while it copies; it takes a few seconds and uses almost no extra disk space (large mod files are shared, settings files are copied), and official Gale's data isn't changed. Or start empty and install your modpack again.

It installs to its own folder with its own data (`%APPDATA%\com.modpackedition.gale`), so it never changes official Gale or its profiles. Both apps answer the *Install with Mod Manager* buttons on Thunderstore and Hexium; whichever you opened last handles them. To remove it, uninstall *Gale: Modpack Edition* in Windows settings. The uninstaller offers to delete the app data too: leave that unticked unless you want your Modpack Edition profiles gone.

It updates itself, from [this repository's releases](https://github.com/Murllin03/modpack-edition-for-gale/releases), within a few hours of each new official Gale release.

**Checking the download (optional).** Every installer is built by GitHub Actions from the public source in this repository, and GitHub publicly records which commit and workflow produced it (a *build provenance attestation*). With the [GitHub CLI](https://cli.github.com) installed, you can check a downloaded installer:

```
gh attestation verify Gale-Modpack-Edition-Setup.exe --repo Murllin03/modpack-edition-for-gale
```

If it was built here, this prints the commit and workflow it came from; a tampered or foreign file fails.

Changes are kept as small commits on top of each Gale release. Licensed under GPL-3.0, like Gale.

---

*Gale's original README follows.*

![Gale](https://raw.githubusercontent.com/Kesomannen/gale/master/images/banner.png)

[![Discord](https://img.shields.io/discord/1288196347597688912?style=flat&label=discord)](https://discord.gg/sfuWXRfeTt)
[![GitHub License](https://img.shields.io/github/license/Kesomannen/gale?style=flat)](https://github.com/Kesomannen/gale?tab=GPL-3.0-1-ov-file#readme)

A powerful mod manager for [Thunderstore](https://thunderstore.io), built with [Svelte](https://kit.svelte.dev/) and [Tauri](https://tauri.app/).

## Features

- Support for 150+ games on Thunderstore and Hexium, including Lethal Company, R.E.P.O and Risk Of Rain 2
- An intuitive and responsive interface
- Tiny download size and resource usage
- Feature-rich mod config editor
- Automatic profile syncing

[...and more](https://github.com/Kesomannen/gale/wiki/Features)

## Installation

> [!WARNING]
> The only official sources for Gale are [Github](https://github.com/Kesomannen/gale), [Thunderstore](https://thunderstore.io/c/lethal-company/p/Kesomannen/GaleModManager/) and [Hexium](https://hexium.gg/mod-manager). Any other website claiming to provide an official download is not legit. Particularly, **galemodmanager.com** is unofficial and provides a severly outdated version of the app!

### Windows

<details>
  <summary>
    <b>Manual (Thunderstore)</b>
  </summary>
  
  - Go to the [Thunderstore page](https://thunderstore.io/c/lethal-company/p/Kesomannen/GaleModManager/) and click _Manual Download_.
  - Extract the downloaded .zip file (for example by right-clicking and choosing _Extract All_).
  - Run the `Gale_X.X.X_x64_en-US.msi` file inside of the extracted folder.
</details>

<details>
  <summary>
    <b>Manual (Github)</b>
  </summary>
  
  - Go to [Releases](https://github.com/Kesomannen/gale/releases).
  - Download the `Gale_X.X.X_x64_en-US.msi` file for your desired version (the latest is recommended).
  - Run the downloaded file.
</details>

<details>
  <summary>
    <b>Scoop</b>
  </summary>
  
  Gale is available as a [Scoop](https://scoop.sh/) app in the official [games bucket](https://github.com/Calinou/scoop-games):

```powershell
scoop bucket add games
scoop install gale
```

</details>

<details>
  <summary>
    <b>WinGet</b>
  </summary>
  
  Gale is available as a [WinGet](https://learn.microsoft.com/en-us/windows/package-manager/winget/) application:

```powershell
winget install Kesomannen.Gale
```

</details>

> [!NOTE]
> You might get a prompt saying "Windows has protected your PC". In this case, click `More Info` and `Run Anyway`.

> [!TIP]
> If you're unsure about the safety of this app, I would suggest running it through a service like [VirusTotal](https://www.virustotal.com).

### Linux

<details>
  <summary>
    <b>Arch</b>
  </summary>
  
  Gale is available as a **community-maintained** AUR package: [gale](https://aur.archlinux.org/packages/gale) (from source) and [gale-bin](https://aur.archlinux.org/packages/gale-bin) (prebuilt).
  
  Example installation command:
  
  ```bash
  yay -S gale-bin
  ```

> [!WARN]
> **Do not** use the in-app updater, instead update the app via the AUR.

</details>

<details>
  <summary>
    <b>Debian</b>
  </summary>

Gale is available as a .deb package in [Releases](https://github.com/Kesomannen/gale/releases). After downloading, install with:

```bash
sudo dpkg -i Gale_X.X.X_x64_en-US.deb
```

Updating Gale can be done from the in-app updater UI.

</details>

<details>
  <summary>
    <b>Fedora</b>
  </summary>

Gale is available as a .rpm package in [Releases](https://github.com/Kesomannen/gale/releases). After downloading, install with:

```bash
sudo rpm -i Gale_X.X.X_x64_en-US.rpm
```

Updating Gale can be done from the in-app updater UI.

</details>

<details>
  <summary>
    <b>Flatpak</b>
  </summary>

Gale is available as an independently hosted Flatpak package:

```bash
flatpak install https://kesomannen.com/com.kesomannen.gale.flatpakref
```

Updating the app can be done with `flatpak update com.kesomannen.gale`.

</details>

<details>
  <summary>
    <b>AppImage</b>
  </summary>

Distribution-agnostic AppImages are available in [Releases](https://github.com/Kesomannen/gale/releases). After downloading, make the file executable and run it:

```bash
chmod +x Gale_X.X.X_x64_en-US.AppImage
./Gale_X.X.X_x64_en-US.AppImage
```

Updating Gale can be done from the in-app updater UI.

</details>

---

Want to build it from source? See the [wiki](https://github.com/Kesomannen/gale/wiki/building-from-source).

## Screenshots

### Modpack Edition

_Two modpacks in one profile: the **Main** pack decides shared mods, and the packs' optional mods have their own section_

![Mod list with Main and Sub modpacks and the Optional mods section](images/screenshots/modpack-edition/mod-list.png)

_Server page: live status, players online and the version check, straight from the pack_

![Server page](images/screenshots/modpack-edition/server-page.png)

_Warning before launch when mods are off the pack's versions or the server may refuse them_

![Launch warning](images/screenshots/modpack-edition/launch-warning.png)

_Export page: mark mods optional and add your server's details, no file editing_

![Export page with Optional mods and server fields](images/screenshots/modpack-edition/export-page.png)

### From official Gale

_Profile_

![screenshot](https://raw.githubusercontent.com/Kesomannen/gale/master/images/screenshots/screenshot1.png)

_Thunderstore browser_

![screenshot](https://raw.githubusercontent.com/Kesomannen/gale/master/images/screenshots/screenshot2.png)

_Mod config editor_

![screenshot](https://raw.githubusercontent.com/Kesomannen/gale/master/images/screenshots/screenshot3.png)

_Modpack export_

![screenshot](https://raw.githubusercontent.com/Kesomannen/gale/master/images/screenshots/screenshot4.png)

## Credits

Material icons licensed under [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0.html).

Thanks to Ebkr for helping to navigate the Thunderstore API and BepInEx, and of course making the original mod manager!

---

Still have questions? See the [FAQ](https://github.com/Kesomannen/gale/wiki/faq) or a [detailed list of features](https://github.com/Kesomannen/gale/wiki/Features).
