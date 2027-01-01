<div align="center">

# D2Gamma

**A clean-room rewrite of Diablo II: Lord of Destruction in Rust — classic 25 Hz gameplay on a modern high-refresh engine.**

[![Latest Release](https://img.shields.io/github/v/release/Nugwa628/d2gamma?label=release&color=c97b36)](https://github.com/Nugwa628/d2gamma/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20servers-4c8bf5.svg)](#system-requirements)
[![Rust](https://img.shields.io/badge/rust-1.95%2B%20%28pinned%201.99.0%29-orange.svg?logo=rust)](rust-toolchain.toml)

[Quick Start](#quick-start) · [Features](#features) · [Controls & Options](#controls-and-options) · [Run a Realm](#running-your-own-realm) · [Mod Studio](#modding-and-mod-studio) · [Build from Source](#building-from-source) · [Changelog](CHANGELOG.md)

</div>

> [!WARNING]
> **Sanity Disclaimer:** This repository is strictly a tech test for running Diablo II 1.14d in **100% safe Rust**. No sane mortal should use this over **[Redivivus](https://github.com/jaenster/redivivus)**—go use Redivivus if you value your sanity, your loot, and your free time.
>
> *(That said, Rust is still objectively superior to C++. Sure, Redivivus actually matches the original binary—whereas we had to argue with the borrow checker just to render a Fallen—but at least our Fallen will never dereference a null pointer, smash the stack, or summon undefined behavior straight from the Burning Hells. `#![forbid(unsafe_code)]` supremacy. 🦀)*

> [!IMPORTANT]
> **You need your own legally owned copy of Diablo II: Lord of Destruction.**
> This repository contains **zero** Blizzard game files, art, audio, or tables. D2Gamma reads the `.mpq` archives (`d2data.mpq`, `d2exp.mpq`, `patch_d2.mpq`, …) from your own install at run time. **1.14d** is recommended (1.13c/1.13d also work). See [docs/REQUIRED_FILES.md](docs/REQUIRED_FILES.md).

> [!NOTE]
> **Status: Beta (`0.1.1.3178`).** All five acts play end to end at 25 Hz with smooth high-refresh visuals and online realms, though you should still expect beta bugs.

---

## Contents

- [Why D2Gamma](#why-d2gamma)
- [Quick Start](#quick-start)
- [System Requirements](#system-requirements)
- [Features](#features)
- [Controls & Options](#controls-and-options)
- [Single Player vs. Online](#single-player-vs-online)
- [Running Your Own Realm](#running-your-own-realm)
- [Modding & Mod Studio](#modding-and-mod-studio)
- [Architecture](#architecture)
- [Building from Source](#building-from-source)
- [Testing & Headless Tools](#testing-and-headless-tools)
- [Troubleshooting & FAQ](#troubleshooting-and-faq)
- [Project Status & Roadmap](#project-status-and-roadmap)
- [Contributing](#contributing)
- [License & Legal](#license-and-legal)

---

<a id="why-d2gamma"></a>
## ✨ Why D2Gamma

Diablo II's rules live in its data tables, frame breakpoints, and deterministic 25-tick simulation—but the original 2000s engine was locked to legacy resolutions, fixed 25 FPS motion, and fragile binary patching.

D2Gamma rebuilds the engine from the ground up in **100% safe Rust** (`#![forbid(unsafe_code)]` across the workspace):

- **Exact 25 Hz rules, smooth high-refresh visuals:** The simulation runs at Diablo II's original **25 ticks per second** so attack-speed breakpoints, cast frames, hit recovery, block frames, poison durations, and missile timings match your game tables without rounding drift—while the GPU renderer smoothly interpolates camera, units, and animation at **60–144+ FPS**.
- **One authoritative server for everything:** Single player runs the exact same deterministic `d2-server` + `d2-sim` host inside the client over an in-memory transport, so offline and online never diverge.
- **Built for modding from day one:** Data-driven mods run as clean patch layers over your base tables, complete with a standalone no-code editor (**Mod Studio**), sandboxed Luau scripting, and signed `.d2pack` bundles.

---

<a id="quick-start"></a>
## 🚀 Quick Start

1. **Download** [`D2Gamma-Game-0.1.1.3178.zip`](https://github.com/Nugwa628/d2gamma/releases/latest) from the latest release and extract it.
2. **Point it at your Diablo II install** (the folder containing `d2data.mpq`, `d2exp.mpq`, and `patch_d2.mpq`) using either method:
   - **Easiest:** Copy `D2Gamma-Game.exe` into your Diablo II folder and double-click it. D2Gamma **never writes** into your Diablo II folder—all saves, settings, caches, and logs go to `Documents\D2Gamma`.
   - **Keep it separate:** Pass `--game-dir` (or set the `D2_GAME_DIR` environment variable):
     ```powershell
     .\D2Gamma-Game.exe play --game-dir "C:\Program Files (x86)\Diablo II"
     ```
3. **Play:** The main menu opens. Pick **Single Player** to create a character, or **Online** once you have a `servers.toml` configured.

<details>
<summary><strong>Command-line shortcuts &amp; flags</strong></summary>

Skip the main menu or customize startup from PowerShell / Command Prompt:

```powershell
# Jump straight into a new character (amazon, sorceress, necromancer, paladin, barbarian, druid, assassin)
D2Gamma-Game.exe play --new sorceress MyName

# Load an existing .d2s character save (copy first — D2Gamma writes back to the loaded file)
D2Gamma-Game.exe play --save "C:\path\to\MyName.d2s"

# Choose difficulty (normal | nightmare | hell) and/or a fixed map seed
D2Gamma-Game.exe play --new paladin Hammer --difficulty nightmare --seed 1234

# Launch with a mod folder or installed mod ID (e.g. templates/showcase -> id = "showcase")
D2Gamma-Game.exe play --mod-dir "C:\path\to\my-mod"
D2Gamma-Game.exe play --mod showcase

# Launch directly into online play (reads servers.toml next to D2Gamma-Game.exe)
D2Gamma-Game.exe play --online --server my-realm

# Turn off built-in beta dev tools (or set D2GAMMA_DEV=0)
D2Gamma-Game.exe play --no-dev

# Print build version and exit
D2Gamma-Game.exe --version
```

Game-folder lookup order: `--game-dir` → `D2_GAME_DIR` → folder of `D2Gamma-Game.exe` → current working directory (when it holds `d2data.mpq`). See [docs/PLAYTEST.md](docs/PLAYTEST.md) for the complete flag list and exit codes.

</details>

---

<a id="system-requirements"></a>
## 💻 System Requirements

| Component | Requirement | Notes |
|---|---|---|
| **Game Client (`D2Gamma-Game.exe`)** | Windows 10 / 11 (x86-64) | Main supported client platform (also builds from source on Linux/macOS with a supported GPU). |
| **Graphics (GPU)** | Vulkan, DirectX 12, or Metal | Powered by [Bevy](https://bevyengine.org) `0.19.1` (`wgpu`). |
| **Diablo II Install** | Diablo II: Lord of Destruction (**1.14d** recommended; 1.13c/d supported) | ~2 GB of original `.mpq` archives on disk. 1.12 and older are not supported. |
| **Realm Server (`d2gamma-realm`)** | Linux x86-64 (`glibc >= 2.38`) | Built and smoke-tested for Debian 13 (`glibc 2.41`) and modern Ubuntu/Debian distros. |
| **Game Server (`d2gamma-node`)** | Linux x86-64 (`glibc >= 2.39`) or Windows x86-64 | Runs games only; links to a realm server over QUIC. |
| **Building from Source** | [Rust](https://rustup.rs) `1.95+` | `rust-toolchain.toml` automatically selects pinned toolchain `1.99.0` with `rustfmt` and `clippy`. |

---

<a id="features"></a>
## ⚔️ Features

| Area | Original Diablo II: LoD | D2Gamma (`0.1.1.3178`) |
|---|---|---|
| **Game Simulation** | 25 Hz fixed tick | Exact **25 Hz** deterministic simulation built directly from your own `.txt`/`.bin` tables |
| **Frame Rate & Motion** | 25 FPS fixed motion | Smooth **60–144+ FPS** camera, unit & animation interpolation (frame limits `30`–`360` or Off, VSync) |
| **Display & Visuals** | 640×480 / 800×600 (4:3) | Native **1280×720 (16:9)** view, sharp scaling up to 4K, Borderless/Fullscreen (`Alt+Enter`), HD Text (`Marcellus SC`), UI Scale (`75%–120%`), post-processing (FXAA, Bloom, Sharpen, Vibrance), toggleable minimap (`V`) & FPS counter |
| **Campaign & Rules** | 5 Acts, 7 Classes | All **5 acts playable end to end** (Rogue Encampment through Baal), all 7 classes, skills, items, runewords, Horadric Cube, Akara & Token of Absolution respecs, hirelings, vendors & gambling |
| **Single Player & Online** | Separate offline & Battle.net paths | **Unified authoritative server** (`d2-server` + `d2-sim`) in-process for SP and over **QUIC / TLS 1.3** for online realms |
| **Online Services** | Closed legacy realms | Self-hostable `d2gamma-realm` + `d2gamma-node` with accounts, lobby, chat, friends, guilds, ladder, **shared stash**, and **in-game market** |
| **Saves & Stash** | `.d2s` in install folder | Single-player `.d2s` saves + SQLite shared stash in `Documents\D2Gamma\saves` (never touches install folder); `.d2s` import supported |
| **Modding** | Binary/MPQ replacement | Data-driven patch layers, signed `.d2pack` mods, sandboxed **Luau** scripting, and standalone **Mod Studio** no-code editor |

---

<a id="controls-and-options"></a>
## 🎮 Controls & Options

Everything D2Gamma writes lives in **`Documents\D2Gamma`** (never in your Diablo II install folder):

- `saves\` — single-player `.d2s` characters and your local shared stash (`--save-dir` to override)
- `settings.toml` — versioned video, audio, UI, post-processing, and minimap settings
- `controls.toml` — key bindings (defaults to classic Diablo II keys; rebind in **Configure Controls** or edit directly)
- `cache\` — baked smooth animation frames generated once from your install
- `logs\` — `game.log`, `game.prev.log`, and `crash.log`

Press **`Alt+Enter`** anywhere (in game or on the main menu) to toggle Windowed Borderless.

<details>
<summary><strong>Default key bindings</strong></summary>

| Action | Default Key(s) | Action | Default Key(s) |
|---|---|---|---|
| Walk / Attack / Interact | Left Click | Character / Inventory | `A` or `C` / `I` or `B` |
| Cast Right Skill | Right Click | Skill Tree / Skill Picker | `T` / `S` |
| Run (hold) / Toggle Run | `Ctrl` / `R` | Quests / Hireling | `Q` / `O` |
| Stand Still | `Shift` | Weapon Swap | `W` |
| Show Ground Items | `Alt` | Automap / Options | `Tab` / `F9`–`F12` |
| Belt Slots 1–4 / Show Belt | `1`–`4` / `` ` ``* | Minimap Toggle | `V` |
| Skill Hotkeys | `F1`–`F8` | Message Log / Help | `M` / `H` |
| Clear Screen / Game Menu | `Space` / `Esc` | Market Window (online) | `Ctrl+I` |
| Toggle Windowed Borderless | `Alt+Enter` | Beta Dev Panel* | `` ` `` (backquote) |

*\*While beta dev tools are enabled, `` ` `` opens the dev panel instead of showing the belt. Pass `--no-dev` or set `D2GAMMA_DEV=0` for normal play.*

</details>

<details>
<summary><strong>Built-in beta dev tools (<code>`</code> key)</strong></summary>

Dev tools are **on by default** during the beta so playtesters can test quests, builds, and edge cases quickly (disable with `--no-dev` or `D2GAMMA_DEV=0`; check runs never enable them).

Press `` ` `` (backquote) to open the panel (buttons for god mode, heal, speed, levels, gold, stat/skill points, waypoints, acts, towns, level warps, monster & item spawners) or type commands into the console at bottom left:

```text
help [command]      god [on|off]        heal                level <1..99 | +n>
gold <n>            statpts <n>         skillpts <n>        town <1..5>
warp <id | name>    waypoints           acts                identify
item <code|name> [quality] [ilvl <n>] [ground]              spawn <monster> [count]
kill [screen|level] speed <percent>     nocd [on|off]       freemana [on|off]
info                aiview              bugreport [note]    save <name> / load [name]
```

</details>

---

<a id="single-player-vs-online"></a>
## 🌐 Single Player vs. Online

Single player and multiplayer run the **exact same `d2-server` + `d2-sim` engine** speaking the same `d2-proto` messages—only the transport and where characters live change:

| Aspect | Single Player | Online Realm |
|---|---|---|
| **Game Server** | In-process `d2-server` thread inside `D2Gamma-Game` | Dedicated `d2gamma-node` process (Linux or Windows) |
| **Transport** | `d2-net` in-memory channel | `d2-quic` (QUIC + TLS 1.3, pinned cert fingerprint, ALPN `d2gamma/5`) |
| **Characters** | `.d2s` files in `Documents\D2Gamma\saves` | Versioned `.d2rc` records stored on `d2gamma-realm` |
| **Shared Stash & Market** | Local SQLite shared stash (`d2-shared-stash`) | Realm SQLite shared stash + in-game Market & Ladder (`d2-economy`) |
| **Server List** | None needed | `servers.toml` placed next to `D2Gamma-Game.exe` (no hard-coded server addresses) |

```mermaid
flowchart LR
    subgraph SP["Single Player (one process)"]
        direction LR
        C1["D2Gamma-Game<br/>d2-client (Bevy)"] <-->|"d2-net (in-memory)"| S1["d2-server + d2-sim<br/>(25 Hz game thread)"]
        S1 --- F1[("Documents/D2Gamma/saves<br/>.d2s + local SQLite stash")]
    end

    subgraph ON["Online Play (QUIC / TLS 1.3)"]
        direction LR
        C2["D2Gamma-Game<br/>(--features online)"] <-->|"control stream<br/>login · lobby · chat · market"| R["d2gamma-realm (Linux)<br/>accounts · .d2rc · stash · ladder"]
        R <-->|"d2-link (pinned certs)<br/>seats · tickets · saves"| N["d2gamma-node (Linux / Windows)<br/>d2-games · d2-server + d2-sim (25 Hz)"]
        C2 <-->|"game stream + join ticket"| N
    end
```

---

<a id="running-your-own-realm"></a>
## 🖥️ Running Your Own Realm

Online play uses two server programs: **`d2gamma-realm`** (the main server: accounts, characters, lobby, chat, ladder, stash, and market — Linux only) and one or more **`d2gamma-node`** game servers (Linux or Windows).

Download the matching archives from the [latest release](https://github.com/Nugwa628/d2gamma/releases/latest):
- `D2Gamma-Realm-0.1.1.3178-linux-x86_64.tar.gz`
- `D2Gamma-Node-0.1.1.3178-linux-x86_64.tar.gz` (Linux) or `D2Gamma-Node-0.1.1.3178-windows-x86_64.zip` (Windows)

> [!TIP]
> **Upgrading from `0.1.1.3177`?** `0.1.1.3178` switches the simulation to 25 Hz and completes the rename to `d2gamma-realm` / `d2gamma-node` (`game = "d2gamma"`, ALPN `d2gamma/5`). Update the client, realm, and all nodes together.

### Step-by-step setup

1. **Install the main server (Linux, as a non-root service user):**
   ```bash
   tar -xzf D2Gamma-Realm-0.1.1.3178-linux-x86_64.tar.gz
   cd d2gamma-realm-0.1.1.3178
   ./server-ctl setup
   ./server-ctl install bin/d2gamma-realm
   ```
   Together, `setup` and `install` create `~/d2gamma-server/`, write `d2gamma-realm.cfg` from `d2gamma-realm.cfg.example`, generate the TLS identity, and configure systemd user units (or a cron fallback when lingering is off).

2. **Supply your Diablo II game data (read-only):**
   Point `game_data` in `~/d2gamma-server/d2gamma-realm.cfg` at a Diablo II install or a minimal converted folder built with `tools/server/game-data.sh`.

3. **Optional — enable the online Market:**
   The market defaults to `off`. To enable it, add this line to `~/d2gamma-server/d2gamma-realm.cfg` and restart (`~/d2gamma-server/server-ctl restart`):
   ```ini
   market = on
   ```

4. **Create and link a game server (`d2gamma-node`):**
   On the realm box, mint a node bundle:
   ```bash
   ~/d2gamma-server/current --config ~/d2gamma-server/d2gamma-realm.cfg \
     --add-node node-1 --name "Node 1" --location "EU" --realm d2gamma --out ~/node-bundles
   ```
   Then unpack the node package on your game-server machine, set up its folder (if sharing a Linux host with the realm, set `D2GAMMA_SERVER_HOME=~/d2gamma-node` so it stays separate from `~/d2gamma-server`), copy the minted bundle/identity and set `game_data` in `d2gamma-node.cfg`, and install:
   - **Linux:** `D2GAMMA_SERVER_HOME=~/d2gamma-node ./server-ctl setup --node` → copy bundle/identity & configure `~/d2gamma-node/d2gamma-node.cfg` → `~/d2gamma-node/server-ctl install bin/d2gamma-node`
   - **Windows (elevated PowerShell):** `powershell -ExecutionPolicy Bypass -File .\node-ctl.ps1 setup node-1`

5. **Connect clients via `servers.toml`:**
   Run `~/d2gamma-server/server-ctl fingerprint` to print the realm's 64-hex-digit certificate SHA-256, and place `servers.toml` next to `D2Gamma-Game.exe`:
   ```toml
   [[server]]
   id = "my-realm"
   name = "My D2Gamma Realm"
   game = "d2gamma"
   address = "realm.example:6112"
   cert_sha256 = "<64 hex digits from server-ctl fingerprint>"
   version = "0.1.1.3178"
   ```

<details>
<summary><strong>Quick local loopback realm (one PC, for dev/testing)</strong></summary>

To spin up a local `d2gamma-realm` + `d2gamma-node` on loopback and auto-generate a matching `servers.toml`:

```bash
D2_GAME_DIR="/path/to/Diablo II" sh tools/server/local-realm.sh
```

Full operations manual (backups, zero-downtime upgrades, multi-realm hosting, Windows node tasks): [tools/server/README.md](tools/server/README.md).

</details>

---

<a id="modding-and-mod-studio"></a>
## 🧩 Modding & Mod Studio

D2Gamma treats mods as first-class patch layers rather than binary hacks:

- **Readable mod folders & signed `.d2pack` archives:** Override rules (`rules.toml`), `.txt` tables, items, drops, Horadric Cube recipes, stats, difficulties, acts, levels, quests, player skills, monster AI behavior graphs, HUD panels, visual effects, and sandboxed server-side **Luau** scripts.
- **Mod Studio (`crates/mod-studio`):** A standalone no-code `egui` authoring app with drop/cube simulators, map & visual-graph editors, an AI test arena, headless `check-mod` validation, and one-click `.d2pack` packaging.
- **Play any mod:** Pick installed mods from the **Mods** screen on the main menu, or pass `--mod <id>` / `--mod-dir <folder>` (or `--no-mod` for plain base play). Each mod keeps its own saves and identity.

Start with the [Mod Kit Guide](docs/modkit/README.md), browse example mods in [templates/](templates), or see [examples/mod-game/](examples/mod-game) for building a standalone mod game binary.

---

<a id="architecture"></a>
## 🏗️ Architecture

```mermaid
flowchart TD
    MPQ["Player's Diablo II Install<br/>(.mpq archives — never in git)"] -->|"d2-convert (once per install)"| NAT["Native Folder (PNG · TOML · TSV)<br/>+ Mod Patch Layers"]
    NAT --> DATA["d2-formats → d2-native → d2-data<br/>(file codecs, layer stack, typed tables)"]
    DATA --> SIM["d2-sim<br/>Deterministic 25 Hz rules<br/>(zero I/O, integer math, seeded RNG)"]
    DATA --> CLI["d2-client (Bevy 0.19.1)<br/>World view · GPU compositor · UI · Audio"]
    SIM <--> SRV["d2-server<br/>Authoritative game host (1 ms base clock)"]
    CLI <-->|"d2-proto messages over d2-net<br/>(in-memory for SP · QUIC for online)"| SRV
```

Every library outside `d2-client` is strictly **Bevy-free** and checked by `tools/depcheck`. `d2-sim` forbids I/O, wall clocks, ambient RNG, and floats in core logic so identical inputs always reproduce identical ticks.

<details>
<summary><strong>Full crate &amp; tool map</strong></summary>

| Crate / Tool | Role |
|---|---|
| `d2-formats` | Clean-room codecs for MPQ, DC6, DCC, DT1, DS1, COF, AnimData, palettes, fonts, `.tbl`, WAV, and `.d2s` saves |
| `d2-native` | Readable native asset layer (PNG, TOML sidecars, TSV tables) and runtime base + mod overlay stack |
| `d2-data` | Typed game tables, formula compiler, string tables, game-data hash, and mod table patcher |
| `d2-sim` | Deterministic headless 25 Hz simulation: units, combat, skills, items, AI, quests, level generation |
| `d2-server` | Authoritative game host, tick scheduler, per-client buffers, and host seams |
| `d2-proto`, `d2-net`, `d2-quic` | Protocol message definitions, transport abstraction, and QUIC/TLS 1.3 pinned-cert transport |
| `d2-client` | Bevy `0.19.1` desktop client (`D2Gamma-Game`), bridge, smooth renderer, GPU compositor, UI, audio, and headless test modes |
| `d2-online` | Online client session (auth, lobby, chat, ladder, shared stash, market, game stream) behind `--features online` |
| `d2gamma-realm` | Main Linux multiplayer server (accounts, `.d2rc` characters, lobby, chat, ladder, stash, market, upgrades) |
| `d2gamma-node` | Multiplayer game server (Linux & Windows); runs game threads and links to its realm |
| `d2-games`, `d2-link`, `d2-tickets`, `d2-service` | Shared server runtime: game threads, realm↔node QUIC link, Ed25519 join tickets, config/identity/lifecycle |
| `d2-accounts`, `d2-economy`, `d2-shared-stash` | SQLite account store, realm economy/market, and unified local/online shared stash |
| `d2-item-registry`, `d2-save-checks`, `d2-journal`, `d2-audit`, `d2-limits` | Anti-dupe item ID registry, server-side save validation, input journals, deterministic replay auditing, rate limits |
| `d2-modkit`, `mod-studio`, `d2-item-text`, `d2-base-data` | Mod manifest/pack format, standalone no-code Mod Studio editor, shared item tooltips, server base-data builder |
| `d2-verify`, `d2-report`, `d2-reach`, `d2-host-control` | Game-install presence check, privacy-redacted bug report bundles, reachability & player-host scaffolding |
| `tools/` | `d2-convert`, `mpq-tool`, `data-tool`, `d2s-tool`, `img-diff`, `depcheck`, `d2gamma-audit`, `report-service`, `soak`, `scenarios`, `mp-test`, `server/` |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for boundaries, invariants, and subsystem diagrams.

</details>

---

<a id="building-from-source"></a>
## 🛠️ Building from Source

Install [Rust](https://rustup.rs); `rust-toolchain.toml` automatically fetches the pinned toolchain (`1.99.0`).

```powershell
git clone https://github.com/Nugwa628/d2gamma.git
cd d2gamma
$env:D2_GAME_DIR = "C:\Program Files (x86)\Diablo II"

# Single-player client (release)
cargo run --release -p d2-client -- play

# Client with Online menu enabled
cargo run --release -p d2-client --features online -- play

# Standalone Mod Studio editor
cargo run --release -p mod-studio
```

On Linux / macOS, export `D2_GAME_DIR="/path/to/Diablo II"` before running the same `cargo run` commands. To package the Linux or Windows server releases from source, use `sh tools/server/server-build.sh linux` or `sh tools/server/server-build.sh windows` (requires `cargo-xwin` for Windows cross-builds).

---

<a id="testing-and-headless-tools"></a>
## 🧪 Testing & Headless Tools

The default workspace test suite (**13,600+ tests**) requires **no Diablo II game files** and runs headless:

```powershell
# Recommended (runs each test in its own process — faster and isolates Bevy client tests)
cargo nextest run --workspace --locked

# Standard cargo test (run d2-client single-threaded if not using nextest)
cargo test --workspace --exclude d2-client
cargo test -p d2-client -- --test-threads=1

# Tests that read your local Diablo II install ($D2_GAME_DIR)
cargo test --release -p d2-sim -- --ignored
```

D2Gamma also includes headless verification and debugging tools built straight into the workspace:
- **Asset & table checks:** `data-tool tables`, `data-tool links`, `mpq-tool check`, `mpq-tool formats`, `d2s-tool`
- **Renderer & simulation checks:** `cargo run --release -p d2-client -- verify` (GPU vs. CPU pixel-exact check; or `D2Gamma-Game verify` / `soak` / `state-dump`), `tools/scenarios/` (bug regression scenarios), and `mp-test` (multiplayer load & scenario bots)

Full local test checklist: [docs/LOCAL-RUN.md](docs/LOCAL-RUN.md) and [docs/tools/](docs/tools).

---

<a id="troubleshooting-and-faq"></a>
## ❓ Troubleshooting & FAQ

<details>
<summary><strong>"Diablo II files were not found" (exit code 3)</strong></summary>

Make sure the folder you point D2Gamma at contains `d2data.mpq`, `d2exp.mpq`, and `patch_d2.mpq`. Either place `D2Gamma-Game.exe` directly inside that folder, pass `--game-dir "C:\path\to\Diablo II"`, or set `D2_GAME_DIR`. Note that D2Gamma checks for the presence of the files and never checks fixed hashes or scans outside the given folder.

</details>

<details>
<summary><strong>Which Diablo II patch version do I need?</strong></summary>

**1.14d** is recommended and is what D2Gamma is tested against. **1.13c / 1.13d** also work. **1.12 and older** are not supported because their `patch_d2.mpq` predates 1.13's skill, recipe, drop, and respec-token tables. See [docs/REQUIRED_FILES.md](docs/REQUIRED_FILES.md).

</details>

<details>
<summary><strong>Where are my saves, and can I import classic <code>.d2s</code> characters?</strong></summary>

Single-player saves live in `Documents\D2Gamma\saves\` (never in your Diablo II install folder). You can load any classic Diablo II `.d2s` save with `D2Gamma-Game.exe play --save "path\to\Hero.d2s"`—**back up a copy first**, because D2Gamma writes progress back to the file it loaded.

</details>

<details>
<summary><strong>Why is the Online server list empty?</strong></summary>

Source and GitHub builds ship with no hard-coded server addresses. Place a `servers.toml` file next to `D2Gamma-Game.exe` (see [Running Your Own Realm](#running-your-own-realm)), or run `tools/server/local-realm.sh` to test locally.

</details>

<details>
<summary><strong>The game crashed or I found a bug — what should I include?</strong></summary>

Check `Documents\D2Gamma\logs\` for `crash.log` and `game.log` (if that folder isn't writable, `D2Gamma-crash.log` is written next to `D2Gamma-Game.exe`). In-game, you can also type `bugreport <short note>` in the dev console (`` ` ``) to write a privacy-redacted report bundle under `Documents\D2Gamma\saves\bug-reports\`. Include the build version (`D2Gamma-Game.exe --version`), logs, and save file. See [docs/PLAYTEST.md](docs/PLAYTEST.md).

</details>

---

<a id="project-status-and-roadmap"></a>
## 🗺️ Project Status & Roadmap

| Milestone | Status | Highlights |
|---|---|---|
| **Core Engine & Online Stack (`0.1.1.2159`)** | ✅ Done | Clean-room Rust rewrite, Bevy GPU renderer, deterministic server, QUIC realm & node servers |
| **Mod Kit & Mod Studio (`0.1.1.3162`)** | ✅ Done | Data-driven patch layers, signed `.d2pack` mods, sandboxed Luau scripting, standalone Mod Studio editor, online mod realms & market |
| **25 Hz Parity, 5-Act Campaign & Perf (`0.1.1.3178`)** | ✅ Done | Switched simulation to exact 25 Hz with smooth 60–144+ FPS rendering, completed continuous 5-act playthrough (Acts 1–5 through Baal), 100+ gameplay/quest/item/UI fixes, 2.6×–4.6× step-frame & GPU speedup with persistent render worker, full `d2gamma` server/protocol rename |
| **Next up** | 🚧 Planned | Continued beta bugfixing from playtests, deeper multiplayer/economy & mod-ecosystem polish, and broader platform support |

See [CHANGELOG.md](CHANGELOG.md) for full release notes.

---

<a id="contributing"></a>
## 🤝 Contributing

Contributions and bug reports are welcome! Before opening a pull request, please read [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

Key rules enforced across the codebase:
- **Clean room:** Never commit Blizzard files, extracted assets, or decompiled code ([docs/CLEAN_ROOM.md](docs/CLEAN_ROOM.md)).
- **Safe & deterministic:** `#![forbid(unsafe_code)]` workspace-wide; `d2-sim` stays deterministic and Bevy-free (`cargo run -p depcheck`).
- **Clean checks:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo nextest run --workspace` must pass.

---

<a id="license-and-legal"></a>
## 📜 License & Legal

The D2Gamma source code is licensed under the [MIT License](LICENSE). Third-party notices (including the bundled `Marcellus SC` font under the SIL Open Font License 1.1) are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

D2Gamma is an independent fan project. It is **not affiliated with, endorsed by, or connected to Blizzard Entertainment**. *Diablo* and *Diablo II: Lord of Destruction* are trademarks of Blizzard Entertainment, Inc. This repository contains no Blizzard game files, art, audio, or copyrighted game content—you must provide your own legally owned copy of Diablo II: Lord of Destruction to play.
