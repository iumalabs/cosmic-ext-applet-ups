# cosmic-applet-ups

COSMIC panel applet that shows the mains voltage, the UPS charge and whether the server answers. It reads a [NUT](https://networkupstools.org) server over the network, read-only.

| Panel | Meaning |
| --- | --- |
| Green dot, `198 V` | Server answers, mains is fine |
| Yellow dot, `175 V` | Voltage is close to the level where the UPS switches to battery, or the charge is close to the shutdown level, or the server has no UPS data |
| Red dot, `BAT 48%` | UPS runs on battery |
| Grey dot, `UPS ?` | No connection for 20 seconds. The server is off, or there is no route to it (VPN off, not at home) |

A click opens the details.

## Install

Needs `podman` and `just`. Development packages stay in the container.

```bash
just build
just install
```

Then add "UPS and server" in Settings, Desktop, Panel, Configure panel applets.

`cosmic-applet-ups --print` reads the UPS once and prints the values.

## Settings

One file per value in `~/.config/cosmic/io.github.iumalabs.CosmicExtAppletUps/v1/`. Changes apply at once.

| File | Default | Meaning |
| --- | --- | --- |
| `host` | `"192.0.2.10"` | NUT server, in quotes |
| `port` | `3493` | |
| `ups` | `"ups"` | Name of the UPS, in quotes |
| `voltage_margin` | `10` | Yellow this many volts above the switch to battery |
| `charge_margin` | `10` | Yellow this many percent above the shutdown level |

## Limits

- While the server that runs NUT is off, there is no UPS data.
- "No connection" does not prove that the server is off.
