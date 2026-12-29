<p align="center"><img src="crates/rigscope/assets/icon.svg" width="96" alt=""></p>
<h1 align="center">Rigscope</h1>
<p align="center">
  <b>See what is inside a PC, measure it, and load it until you know it is stable.</b><br>
  Hardware information, sensors, benchmarks, GPU and stress tests, drive health and fleet audit for Windows and Linux.
</p>
<p align="center">
  <a href="https://github.com/cdmx-in/rigscope/actions/workflows/ci.yml"><img src="https://github.com/cdmx-in/rigscope/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/cdmx-in/rigscope/releases/latest"><img src="https://img.shields.io/github/v/release/cdmx-in/rigscope?color=38BDD6" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-0078D6" alt="Windows and Linux">
  <img src="https://img.shields.io/badge/Rust-1.100-DEA584?logo=rust&logoColor=white" alt="Rust 1.100">
  <img src="https://img.shields.io/badge/GPU-wgpu-5E5CE6" alt="wgpu">
  <img src="https://img.shields.io/badge/telemetry-none-2EA44F" alt="No telemetry">
</p>
<p align="center">
  <a href="https://github.com/cdmx-in/rigscope/releases/latest/download/rigscope-windows-x86_64.zip"><b>⬇️ Download for Windows</b></a> ·
  <a href="https://github.com/cdmx-in/rigscope/releases/latest/download/rigscope-linux-x86_64.tar.gz"><b>⬇️ Download for Linux</b></a>
</p>
<p align="center">
  <a href="#-screenshots">📸 Screenshots</a> ·
  <a href="#-command-line">💻 Command line</a> ·
  <a href="#-audit-many-computers">🏢 Fleet audit</a> ·
  <a href="#%EF%B8%8F-build">🛠️ Build</a>
</p>

![Overview: processor and graphics load, this computer, drive health and last results](docs/images/overview.png)

One window (`rigscope`) and one command line tool (`rigscope-cli`). No installer, no account, no telemetry. The screenshots show invented sample data (`rigscope --demo`).

> [!IMPORTANT]
> **Early release.** Version 0.1.1 was tried on one physical Windows laptop. Later versions have run only on Linux and on GitHub's Windows virtual machine. Reports from real hardware are welcome in the [issues](https://github.com/cdmx-in/rigscope/issues). Snapshots contain serial numbers and user names, so check a file before attaching it.

## ✨ What it does

| | Area | In short |
|---|---|---|
| 🧩 | **Inventory** | Processor, board, memory, graphics, monitors, drives and SMART, PCI and USB devices, programs, services, users, shares, events |
| 🌡️ | **Sensors** | Temperatures, load, clocks, fans, power; minimum, maximum, average; graphs; CSV log; a small always-on-top window |
| 📊 | **Benchmarks** | 51 tests: CPU, FPU, cache and memory (read, write, copy, latency), disk, GPU compute, four render scenes |
| 🏁 | **Where it fits** | Each result next to your other machines, earlier runs, published specifications and maker ratings (named as such) and your own reference files |
| 🔥 | **Stress tests** | CPU, FPU, cache, memory, disk, GPU and video memory; every result is checked; a temperature limit stops the run |
| 💽 | **Drive scan** | Reads every block and maps slow and unreadable ones. Never writes to the drive. Stops if a drive gets too hot |
| 🖥️ | **Monitor test** | Full screen patterns for dead pixels, geometry, tone and sharpness |
| 🏢 | **Fleet** | Compare two snapshots, audit a folder of snapshots from many computers, alerts |

## 📸 Screenshots

| Benchmarks and ranking | Live sensors |
|---|---|
| ![Benchmarks: cache and memory results and where one fits](docs/images/benchmarks.png) | ![Sensors: temperature and load graphs with minimum, maximum and average](docs/images/sensors.png) |
| **Stability test** | **Drive scan** |
| ![Stability test: passed, with load, temperature and clock over time](docs/images/stability.png) | ![Drive scan: block map with slow and unreadable blocks](docs/images/drive-scan.png) |
| **Fleet audit** | **Light theme** |
| ![Audit: a table of computers with their hardware and problems](docs/images/audit.png) | ![Overview in the light theme](docs/images/overview-light.png) |

## 🎮 GPU render tests

Four original scenes, each with artifact checking. These frames were drawn by the tests themselves.

| Fur torus | Fractal |
|---|---|
| ![Fur torus scene](docs/images/render-fur.png) | ![Ray marched fractal scene](docs/images/render-fractal.png) |
| **Geometry** | **Fill rate** |
| ![Tunnel of knots scene](docs/images/render-geometry.png) | ![Blended layers scene](docs/images/render-fill.png) |

## ⬇️ Download

Download the file for your system, unpack it anywhere and run it. The links always give the newest version; [all releases](https://github.com/cdmx-in/rigscope/releases) have the notes.

| System | Download |
|---|---|
| 🪟 Windows 10 or later, x86-64 | [**rigscope-windows-x86_64.zip**](https://github.com/cdmx-in/rigscope/releases/latest/download/rigscope-windows-x86_64.zip) |
| 🐧 Linux desktop, x86-64, glibc 2.35 or newer (Ubuntu 22.04, Debian 12, RHEL 10 or later) | [**rigscope-linux-x86_64.tar.gz**](https://github.com/cdmx-in/rigscope/releases/latest/download/rigscope-linux-x86_64.tar.gz) |

[`SHA256SUMS`](https://github.com/cdmx-in/rigscope/releases/latest/download/SHA256SUMS) lists the checksums. The Windows executables are not signed yet, so SmartScreen warns on first start ("Windows protected your PC"). Check the checksum, then choose **More info** and **Run anyway**.

## 🚀 First steps

1. Start `rigscope`. **Overview** fills in within a few seconds.
2. **Benchmarks**, then **Run all**. Close other programs first. Disk tests write a temporary file into the folder shown on the page and remove it.
3. To see where your results fit among your own machines, choose a results folder in **Settings** and press **Share result** on each of them.
4. **Stability**: choose what to stress, press **Start test**. Save your work first; this runs the hardware at full load. "Passed" means the time limit was reached, work was verified and nothing was wrong. Anything else is not a pass.

Keys: `Ctrl+1` to `Ctrl+9` change page, `Ctrl+F` filters a table, `F5` reads the computer again, `F11` shows the GPU test full screen, `Esc` leaves.

`rigscope --page benchmarks`, `--theme dark|light` and `--size 1280x800` set up the window from a shortcut.

## 🔑 Administrator rights and PawnIO

Rigscope runs as a normal user. What needs more says so where it matters, and **System, Access** lists it.

| For | Needs |
|---|---|
| SMART details of some drives, raw drive tests, drive scan of a whole drive | Administrator (Linux: root) |
| CPU temperature, voltage and power on Windows | Administrator and the [PawnIO](https://pawnio.eu) driver (`winget install namazso.PawnIO`) |

Windows: **Restart as administrator** appears where it helps. Linux: the page shows the `sudo` command to use instead. Rigscope never installs a driver. Without a CPU temperature sensor the temperature limit of the stress test cannot protect the processor, and the page says so.

The executables contain two signed [PawnIO modules](https://github.com/namazso/PawnIO.Modules) (release 0.2.12, unmodified, LGPL-2.1-or-later, source at that repository).

## 💻 Command line

| Command | Does |
|---|---|
| `rigscope-cli info` | Print the inventory (`--only hardware/`, `--format json`) |
| `rigscope-cli report --out report.html` | Save a report as HTML, CSV, JSON, XML or text; `--bench` adds results |
| `rigscope-cli sensors` | Read all sensors once |
| `rigscope-cli bench` | Run benchmarks (`bench --list`, `bench ram-read cpu-aes`, `--group gpu`) |
| `rigscope-cli rank snapshot.json --share DIR` | Show where saved results fit |
| `rigscope-cli stress --cpu --memory 4096 --minutes 30` | Stress test with verification |
| `rigscope-cli scan PATH` | Read every block of a file or drive; stops if a drive reaches `--max-temp` (80 °C) |
| `rigscope-cli compare old.json new.json` | List what changed |
| `rigscope-cli convert snapshot.json --out report.html` | Change the format |
| `rigscope-cli fleet DIR` | Audit a folder of snapshots |
| `rigscope-cli watch --share DIR` | Log sensors, raise alerts, publish live readings |
| `rigscope-cli rules` | Print the default alert rules |

Exit codes: `0` done; `1` done and something was found (differences, a failed test, bad blocks); `2` could not run.

## 🏢 Audit many computers

1. **Create a share**, for example `\\server\audit$`. Give *Domain Computers* the right to create files and nothing else (no reading, no changing), and administrators the right to read. A computer can then add its own report and cannot see or alter the others.
2. If you also want live readings, create the folder `live` inside it and give *Domain Computers* modify rights **on that folder only**; each computer keeps overwriting its own file there.
3. **Schedule the report** on every computer, as SYSTEM (through Group Policy or once by hand). `{host}` and `{time}` are filled in; naming the file this way means the computer needs no right to read the share:

   ```
   schtasks /create /tn Rigscope /ru SYSTEM /sc daily /st 12:00 /tr "\"C:\Program Files\Rigscope\rigscope-cli.exe\" report --out \\server\audit$\{host}_{time}.json"
   ```

4. **Open the folder** in Rigscope under **Audit**: computers, distribution of systems, processors and memory, software counts, changes since the last report, and files that could not be read.

Snapshots contain serial numbers, user names and the list of installed software. Treat the share accordingly.

## 🔔 Alerts

The window watches the rules on **Alerts** while it is open. For unattended use, save the rules file (or `rigscope-cli rules > rules.json`), set a command in it and run `rigscope-cli watch --rules rules.json`. The command is started without a shell, only ever from your local rules file, with `RIGSCOPE_HOST`, `RIGSCOPE_RULE` and `RIGSCOPE_MESSAGE` set:

```json
"command": ["powershell", "-NoProfile", "-File", "C:\\Tools\\notify.ps1"]
```

```powershell
# notify.ps1: post the alert to a chat webhook
$body = @{ text = "$env:RIGSCOPE_HOST - $env:RIGSCOPE_MESSAGE" } | ConvertTo-Json
Invoke-RestMethod -Method Post -Uri 'https://chat.example/webhook' -ContentType 'application/json' -Body $body
```

`log_file` in the same file appends one line per alert.

## 🔌 Another computer

Rigscope opens no network port. Use what you already manage and log:

```
ssh host rigscope-cli report --out - > host.json
Invoke-Command -ComputerName host { & 'C:\Program Files\Rigscope\rigscope-cli.exe' report --out '\\server\audit$\{host}_{time}.json' }
```

## 🚫 What it does not do, and why

- **No remote control** (screen, files, shutdown). An always-on channel with administrator rights on every PC is one flaw away from giving up the network. Remote Desktop, PowerShell Remoting, SSH and Intune already do this well.
- **No bundled score database and no invented numbers.** Scores are only comparable with other Rigscope results, not with other tools: the kernels differ.
- **No in-game overlay.** Hooking into games triggers anti-cheat software.
- **No colour accuracy measurement**: that needs a colorimeter.
- **No vendor LCD or RGB support**, tray icon, installer or other languages yet.

## 🛠️ Build

Rust 1.100.1, pinned in `rust-toolchain.toml`.

```
cargo build --release
```

Linux needs a Vulkan driver to run the window (`mesa-vulkan-drivers` or the graphics card's own) and `libxkbcommon-x11-0` on X11. Cross-build for Windows from Linux: `cargo build --release --target x86_64-pc-windows-gnu` with `gcc-mingw-w64` installed.

`rigscope --demo --screenshot all DIR` saves every page and state as PNG; `cargo test` includes window tests that need no display.

## 📄 Licence

Rigscope's own code is under the [Apache License 2.0](LICENSE). The bundled parts keep theirs: the IBM Plex fonts are under the [SIL Open Font License](crates/rigscope/assets/fonts/OFL.txt), the two PawnIO modules under [LGPL-2.1-or-later](crates/rig-info/assets/pawnio/COPYING). Each release archive carries the notices of the Rust libraries in `THIRD-PARTY-LICENSES.txt`.

---

<p align="center">Made by <a href="https://cdmx.in">CodeMax IT Solutions</a></p>
