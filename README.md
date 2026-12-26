# cosmic-ext-applet-ups

Panel applet for the COSMIC™ desktop that shows the mains voltage, the UPS charge and whether the server answers. It reads a [NUT](https://networkupstools.org) server over the network, read-only.

<p>
  <img src="data/screenshots/values.png" width="360" alt="The popup with the state of the server and the values of the UPS">
  <img src="data/screenshots/settings.png" width="360" alt="The settings page with the address of the NUT server, the warnings and server-watch">
</p>

The panel shows two icons. The color of each one is about that device only.

| Icon | Color | Meaning |
| --- | --- | --- |
| Server | Green | The server answers, or it has reported to server-watch since the connection was lost |
| Server | Yellow | The server is on, but its VMs and containers still wait for mains power and charge, or it is shutting down. The first needs server-watch |
| Server | Grey | No answer for 20 seconds and to at least two reads. The server is off, or there is no route to it (VPN off, not at home) |
| UPS, `198 V` | Green | Mains is fine |
| UPS, `175 V` | Yellow | Voltage is close to the level where the UPS switches to battery, or the charge is close to the level where the server shuts down |
| UPS, `48%` | Red | The UPS runs on battery, the number is the charge |
| UPS, `?` | Grey | No UPS data |

The popup never shows an old value as a present one. Where nothing is known now, it says why, and values from a report have their age next to them.

| State | Meaning |
| --- | --- |
| Running | NUT answers, or the server has reported since the connection was lost |
| Shutting down | NUT still answers, but the UPS or the server has announced the shutdown |
| Shut down | The server said so in its last report |
| Probably shut down | Nothing is heard from the server, and the last values were on battery close to the shutdown charge |
| No connection | Nothing is heard from the server. It is off, or there is no route to it |

A click opens the details. Hold the pointer on a line to see what it means.

## Install

From the [Flatpak repository of iumalabs](https://flatpak.iuma.dev):

```bash
flatpak install --user https://flatpak.iuma.dev/io.github.iumalabs.CosmicExtAppletUps.flatpakref
```

New versions come with `flatpak update`. Then add "UPS and server" in Settings, Desktop, Panel, Configure panel applets.

`flatpak run io.github.iumalabs.CosmicExtAppletUps --print` reads the UPS once and prints the values.

### From source

Needs `podman` and `just`. Development packages stay in the container.

```bash
just build
just install
```

## Releases

Commits on `main` follow [Conventional Commits](https://www.conventionalcommits.org): `fix:` raises the patch version, `feat:` the minor version. release-please collects them in a release PR. Merging it creates the tag and the GitHub release, with the version in `Cargo.toml` and in the metainfo file.

## Flatpak

The manifest is in `flatpak/`. [iumalabs/flatpak](https://github.com/iumalabs/flatpak) builds every release with it, signs the package and publishes it within about three hours. The applet gets the network, Wayland and the COSMIC settings, nothing else. Inside Flatpak the token and the timer are stored in `~/.var/app/io.github.iumalabs.CosmicExtAppletUps/`.

To build it here: Flatpak builds without a network, so every crate has to be listed first. `flatpak-cargo-generator.py` is in [flatpak-builder-tools](https://github.com/flatpak/flatpak-builder-tools/tree/master/cargo). Repeat it when `Cargo.lock` changes:

```bash
python3 flatpak-cargo-generator.py Cargo.lock -o flatpak/cargo-sources.json
just flatpak
```

## Settings

The gear in the popup opens the settings, with the version of the applet in the corner. Only the address of the NUT server is required. That server has to accept connections from this computer: see `LISTEN` in `upsd.conf`.

The settings are stored as one file per value in `~/.config/cosmic/io.github.iumalabs.CosmicExtAppletUps/v1/`. Changes to the files apply at once.

| Setting | File | Default | Meaning |
| --- | --- | --- | --- |
| NUT server | `host` | `""` | Name or IP address, in quotes. Empty: not set up |
| Port | `port` | `3493` | |
| UPS name | `ups` | `"ups"` | Name of the UPS in `ups.conf`, in quotes |
| Refresh every | `refresh_seconds` | `5` | Time between two reads. The popup offers 2, 5, 10 and 30 |
| Voltage margin | `voltage_margin` | `10` | Yellow this many volts above the switch to battery |
| Charge margin | `charge_margin` | `10` | Yellow this many percent above the shutdown level |
| Report address | `watch_url` | `""` | Address of server-watch, in quotes, with `/report` at the end. Empty: not used |

## server-watch

Optional. NUT is often behind a VPN that runs on the server itself. After a power cut the server can be on for hours before the VPN is back. With [server-watch](https://github.com/iumalabs/server-watch), where the server reports every minute over the internet, the applet still shows that the server runs, whether its VMs and containers wait, and the UPS values of the last report. It also tells a shutdown from a lost connection when the last report of the server gets through.

Enter its address and its `READ_TOKEN` in the settings. The token is stored apart from the other settings, in `~/.config/cosmic-ext-applet-ups/server-watch-token`, which only you can read.

NUT is always preferred. A report proves that the server runs only if it was sent after NUT stopped to answer, and only until the next one is missing (105 seconds). So after a lost connection the state is "No connection" for up to a minute and a half.

## AI review

An agent reviews a pull request once, when it is opened or leaves the draft state, and posts the problems it
finds as a normal GitHub review. It does not block a merge. To review again, close and reopen the pull request.

It skips drafts, pull requests from forks and bots, the release pull request, and changes that touch only `.md`
and `.lock` files.

Settings of the repository, under Secrets and variables > Actions:

| Name | Kind | Meaning |
| --- | --- | --- |
| `CLAUDE_CODE_OAUTH_TOKEN` | secret | Claude subscription. Made with `claude setup-token`, valid for one year |
| `REVIEW_AGENT` | variable | `claude` (default) or `codex` |
| `REVIEW_MODEL` | variable | Model of the agent. Empty: the default in `.github/review/review.mjs` |

Codex works on a computer where you are signed in to it, but not in CI yet. Its sign-in file changes while it
is used, so the runners need a place that keeps it between jobs. OpenAI does not allow that file for public
repositories: they need an API key.

## Limits

- NUT does not report the uptime of the server. "In this state for" is what the applet has seen itself: "Running" counts from the moment the connection came back. "No direct connection for" counts from the last answer. After the laptop slept, the running time starts again and is shown as a lower limit, for example "over 5 min". The time is kept in `~/.local/state/cosmic-ext-applet-ups/timer`.
- The values are only as new as the NUT driver reads them: `pollinterval` for the status, `pollfreq` for the numbers.
- While the server that runs NUT is off, there is no UPS data. server-watch does not help here, because the same server reports to it.
- "No connection" does not prove that the server is off.
