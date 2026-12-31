# Running the multiplayer servers

Multiplayer is two programs (`docs/ARCHITECTURE.md`, contracts in `docs/plans/server/multiplayer-contracts.md`):

- `d2gamma-realm`, the main server: accounts, characters, the lobby and the list of game servers, on one UDP port
  with one QUIC endpoint. It runs on the server host (`203.0.113.10`) as a dedicated non-root user (the server's user,
  set up by the box's admin), in `~/d2gamma-server/` (the server package's name). Only the steps in "Admin steps"
  need root.
- `d2gamma-node`, a game server: runs the games, and links to its main server over QUIC from its own UDP port. It
  keeps no characters and no accounts. `d2gamma-realm --add-node <id>` writes its bundle; its config starts from
  `d2gamma-node.cfg.example`. Official game servers run on Linux (`server-ctl setup --node`) and Windows
  (`node-ctl.ps1`); `tools/server/local-realm.sh` starts both on one PC for a dev run.

| File | What it does |
|---|---|
| `build.sh` | builds the Linux binary for the box on the CI server (glibc 2.36, low CPU priority) |
| `programs.txt` | the server programs the server builds make, and for which platforms (the one list to extend) |
| `server-build.sh linux\|windows` | the release packages: the Debian 13 tarball and .deb, the Windows game server zip |
| `smoke-linux.sh` | the Linux package starts and prints its ready line on a bare Debian 13 |
| `check-exe.py` | the version check of a Windows program built on Linux (PE header, version) |
| `deploy.sh <binary>` | the one deploy command: uploads, installs, switches, restarts, prints version and fingerprint |
| `server-ctl` | runs the main server, or a Linux game server (`setup --node`), on its box: `setup`, `install`, `upgrade`, `fetch`, `start`, `stop`, `restart`, `status`, `rollback`, `backup`, `fingerprint`, `nodes`, `node-name`, `logs`, `units`; `--realm NAME` first runs a second realm, see below |
| `node-ctl.ps1` | runs a Windows game server, hidden (a scheduled task), and swaps it during an upgrade: `setup`, `start`, `stop`, `restart`, `status`, `fetch`, `rollback`, `selftest` |
| `d2gamma-realm.cfg.example` | the main server's config, the one `setup` starts from |
| `d2gamma-node.cfg.example` | a game server's config |
| `game-data.sh` | builds the game data folder the servers need and copies it to the box |
| `local-realm.sh` | a main server and one game server on this PC (loopback), and the `servers.toml` the client plays on |

## The server folder

```
~/d2gamma-server/
  current -> bin/d2gamma-realm-<version>     previous -> the version before
  server-ctl   d2gamma-realm.cfg (0600)
  identity/cert.der  key.der (0600)          made once; its fingerprint is in the launcher manifest
  data/accounts.sqlite  data/characters/  data/deleted/  data/nodes.toml
  data/realms/<mod>/realm.sqlite             one database per mod realm (multiplayer v2, A2b)
  release-signers   release.token (0600)     for `server-ctl upgrade` (see "Upgrade from a release")
  game/                                      the game data, read-only
  logs/d2gamma-realm.log  console.log  status.json  nodes.json  backup.log  upgrade.json  upgrade.log
  backups/<date>/                            14 kept
  downloads/<version>/                       an upgrade's checked package, until it is installed
  run/                                       pid files, stop flag, backup and upgrade requests
  program                                    which program this folder runs (d2gamma-realm or d2gamma-node)
```

A Linux game server's folder (`D2GAMMA_SERVER_HOME=~/d2gamma-node server-ctl setup --node`, then
`~/d2gamma-node/server-ctl install <d2gamma-node>`) has the same `current`, `bin/`, `logs/`, `downloads/`, `run/`
and `release-signers`, plus `d2gamma-node.cfg` and its bundle; no `data/`, no `backups/` (it keeps no
characters), no identity of its own (the bundle is its identity). Its unit is `d2gamma-node.service`. Its
`server-ctl` finds its folder from where it lives (the `program` file), so one box can run both.

## The game servers' names

Players see each game server by a short country or region name, in the create form's server picker and the game
list's SERVER column ("Finland", "JP South"), never by a machine's name. It is the server's `display_name` in
`data/nodes.toml` when set, else the `--location` it was added with. To set or change it without adding the server
again (the main server stopped; `nodes.toml` is rewritten whole and renamed over the old one):

```sh
~/d2gamma-server/server-ctl stop
~/d2gamma-server/server-ctl node-name n1 "Finland"
~/d2gamma-server/server-ctl start
~/d2gamma-server/server-ctl nodes        # each game server and the name players see
```

(`d2gamma-realm --config FILE --node-name ID NAME` and `--list-nodes` underneath.) The name is 1-32 printable bytes.

## A second realm on the same box (a mod's)

A realm serves one mod (`game` in its config; `d2gamma` by default). The My Mod realm runs next to the
D2Gamma one as a second, separate server: its own port, accounts and characters, data, game servers and
upgrades. The two realms don't see each other (joining them is a later step). `--realm NAME` goes first on any
`server-ctl` command; the name is 1-15 of a-z and 0-9 (not `backup`). Without it nothing changes.

| | D2Gamma realm (default) | `--realm mymod` |
|---|---|---|
| folder | `~/d2gamma-server` | `~/d2gamma-server-mymod` |
| config | `d2gamma-realm.cfg`, `listen = 0.0.0.0:6112` | its own, `game = mymod`, `mod_label = My Mod`, `listen = 0.0.0.0:<--port>` |
| data | `data/` (accounts, characters, `nodes.toml`, `realms/d2gamma/`) | `data/` of its own (`nodes.toml`, `realms/mymod/`) |
| systemd units | `d2gamma-realm.service`, `d2gamma-realm-backup.timer` | `d2gamma-realm-mymod.service`, `d2gamma-realm-mymod-backup.timer` |
| cron lines (no lingering) | tagged `# d2gamma-realm` | tagged `# d2gamma-realm <folder>` |
| its game servers | `~/d2gamma-node`, `d2gamma-node.service` | `~/d2gamma-server-mymod-node` (`setup --node`), `d2gamma-node-mymod.service` |

```sh
# once: the folder, the config (game = mymod, the label, the port), the identity, the units
server-ctl --realm mymod setup --port 6212 --label "My Mod"
~/d2gamma-server-mymod/server-ctl install <d2gamma-realm binary>      # later commands need no flag:
~/d2gamma-server-mymod/server-ctl status | nodes | logs | backup | upgrade <version> | rollback
```

`setup --realm` writes the realm's name into the folder's `realm` file, so the units, cron and every command run
from that folder's own `server-ctl` know it. Put the realm's game data in its `game/` folder (`game_data = game`)
and open its UDP port in the firewall, as in admin step 1.

The config keys: `game = ID` (1-15 of a-z, 0-9 and `-`; it names `data/realms/<ID>/`, the ladder's and the
economy's realm) and `mod_label = TEXT` (the chat's Mod tab, "Mod: My Mod"). `d2gamma-realm --add-node
... --realm ID` is refused unless ID is the configured `game`. A game server's bundle carries its realm; its
config may name it too (`game = mymod`) and then refuses a bundle for another realm. The config's `game` must
match the game server binary's `NodeGame` id; it cannot change the binary's game or rules. A mod realm needs its
own game server binary calling the node library with that game's identity and rules. Add its game servers with
that realm's own binary and config:

```sh
~/d2gamma-server-mymod/current --config ~/d2gamma-server-mymod/d2gamma-realm.cfg --add-node mymod-1 \
    --name "My Mod" --location "Finland" --realm mymod --realm-addr 127.0.0.1:6212 --out ~/mymod-bundles
```

Upgrades are per realm: `upgrade` in a realm's folder counts down in that realm's chat and Mod games, and only
the game servers linked to that realm fetch and swap. `D2GAMMA_RELEASE_BASE` points a realm at another release
channel. The folder and `data/nodes.toml` of the other realm are never touched.

## Deploy a version

From a dev machine worktree (with `$REMOTE_SH` pointing at the remote build helper):

```sh
sh "$REMOTE_SH" sh tools/server/build.sh
sh "$REMOTE_SH" --fetch dist/d2gamma-realm.xz
xz -d dist/d2gamma-realm.xz
sh tools/server/deploy.sh --host <user>@<server-ip> dist/d2gamma-realm
```

`deploy.sh` runs `server-ctl setup` (harmless when done before) and `server-ctl install`. The install checks the
new version against the config (`--check`), switches `current`, restarts (the old version stops taking
connections on SIGTERM first; the game servers save their players), waits up to 45 s for `logs/status.json` to
report the new version, and rolls back if it doesn't. The rolled-back version is checked the same way. When neither is healthy (or there was no earlier version), the
install stops the server and removes `current`, so the broken binary cannot be left restarting; the binary stays in
`bin/` for inspection, and the next good install takes over. It prints the fingerprint for the manifest's `servers`
entry; the fingerprint only changes if `identity/` is replaced. `server-ctl rollback` switches back by hand.

The first deploy also needs the game data (see "Game data" below) and the admin steps.

## Server builds and packages

The workflow `.github/workflows/server-build.yml` (on demand, version tags, and pull requests that change
`tools/server/`) builds every program of `programs.txt` on the CI server with `server-build.sh`:

- **Linux, Debian 13:** built in the d2gamma-ci image, which is Debian 13 (glibc 2.41), so no program needs a newer
  glibc than Debian 13 has (the script refuses another OS and checks the newest glibc symbol). Output:
  `d2gamma-server-<version>-linux-x86_64.tar.gz`, `d2gamma-server_<version>_amd64.deb` (the same folder as
  `/opt/d2gamma-server`) and `SHA256SUMS.linux`. The package folder:

  ```
  d2gamma-server-<version>/
    bin/<programs>            server-ctl           <program>.cfg.example
    systemd/                  the user units server-ctl setup installs (%h = the home folder)
    data/realms/<mod>/        the per-mod database layout (realm.sqlite)
    README.txt  VERSION  GLIBC (the newest glibc the programs need)
  ```
- **Smoke:** a second job runs `smoke-linux.sh` in a bare `debian:trixie` container (no Rust, no build libraries):
  every program answers `--version`, the main server starts on the CI server's game files, prints its `ready`
  line and exits 0 on SIGTERM.
- **Windows:** the Windows game server, cross-built with cargo-xwin like
  `windows-build.yml`: `d2gamma-node-<version>-windows-x86_64.zip` (the .exe files, `node-ctl.ps1`, config examples,
  README.txt, version.json) and `SHA256SUMS.windows`. The exe can't run on the CI server; `check-exe.py` checks its PE header
  (x86-64, console) and the version baked into it. `<program>.exe --version` on a Windows PC is the full check.

The packages are the run's artifacts and are left in `/cache/release/server/<version>/` on the CI server. Nothing is
published by the workflow. By hand, from a dev machine worktree:

```sh
sh "$REMOTE_SH" env D2GAMMA_BUILD=<n> sh tools/server/server-build.sh linux
sh "$REMOTE_SH" env D2GAMMA_BUILD=<n> sh tools/server/server-build.sh windows
```

The main server (`d2gamma-realm`) ships for Linux only, the game server (`d2gamma-node`) for Linux and Windows.

## Upgrade from a release (`server-ctl upgrade`)

Build automation never logs in to the server host. A version is published as a forge release (tag `server-<version>`, assets
`d2gamma-server-<version>-linux-x86_64.tar.gz`, `SHA256SUMS.linux` and `SHA256SUMS.linux.sig`, and for Windows game
servers `d2gamma-node-<version>-windows-x86_64.zip`, `SHA256SUMS.windows` and `SHA256SUMS.windows.sig`), and the
owner or an admin runs, on the box, as the server's user, one command that upgrades the main server and every game server:

```sh
~/d2gamma-server/server-ctl upgrade <version>              # a 10-minute countdown
~/d2gamma-server/server-ctl upgrade <version> --in 30      # 30 minutes; --now: at once
~/d2gamma-server/server-ctl upgrade --status               # where it is (logs/upgrade.json) and how it ended
~/d2gamma-server/server-ctl upgrade --cancel               # calls the countdown off, until its zero
```

With the main server running, `upgrade` starts a countdown and follows it (Ctrl+C leaves it running; its log is
`logs/upgrade.log`). There is no drain: play goes on until zero.

1. **The countdown.** "Restarting for an update in 10 minutes" goes to Global and, through every linked game
   server, into every game as a system line; again at 5, 4, 3, 2 and 1 minutes and at 30 seconds (a shorter
   countdown starts at its own length). A game server that links during the countdown hears it too.
2. **The downloads, during the countdown.** The main server's job downloads and checks its package (below);
   every game server with `update_command` fetches and checks its own (`server-ctl fetch <version>` on Linux)
   and reports downloading, ready or failed. A main-server package that fails its
   checks calls the countdown off (players hear "The update was called off"); a game server whose fetch fails
   keeps its version and links again once it has the new one.
3. **Zero.** "Restarting for an update now"; every game saves and closes; each game server with its package
   ready exits 75 and its supervisor swaps it in (`server-ctl pre-start` in its unit, on trial: one that doesn't
   report healthy in 45 s is rolled back at its next start). Once every linked game server said it is restarting
   (a minute at most), the main server's job installs the new version (`--check`, switch, restart, health wait,
   rollback) and the game servers link again.
4. **Another version.** The main server refuses a game server of another version (`NodeBuild`, with both
   versions in the text) and sends it no players. A game server with an updater is told the main server's
   version at the refusal, fetches it, swaps and links: a game server that missed an upgrade catches up by
   itself. Player-hosted game servers get the same answer.

Without a running main server (the first install, or a stopped server) `upgrade` installs at once. Each package
is checked the same way: the signature of its `SHA256SUMS` file against `release-signers` (nothing of the package
is read before that), the package against the signed sums, and on Linux its `GLIBC` against the box's. Only when
the new version is healthy are `server-ctl` and the config example replaced with the package's.
`D2GAMMA_RELEASE_BASE` overrides the download base (default the forge's release download links).

The signature is an SSH signature (`ssh-keygen -Y`, namespace `d2gamma-release`), made on the machine that holds the
release key:

```sh
ssh-keygen -Y sign -f <release key> -n d2gamma-release SHA256SUMS.linux     # writes SHA256SUMS.linux.sig
```

`tools/server/test-server-ctl.sh` checks `upgrade` against fake releases: a missing key, a wrong key, a changed
package, a newer glibc, a missing release, a good one, an unhealthy one (rolled back), the token path, the
countdown (installed only after phase swap, the old version saved), `--cancel`, a bad signature during a
countdown, and a game server's fetch, its swap on exit 75, its trial and rollback. The mp-test scenario
`tools/mp-test/scenarios/v2/upgrade-countdown.mps` runs a short test countdown on the real main server and two
game servers: the lines in Global and in both games at their marks, both games saved, both game servers on the
new version and linked again, a game server of another version refused, and one with its updater catching up.

## Game data (once, and after a game data change)

The servers read a native layer folder, and only the files a game actually opens: **17,356 of 68,541 files,
218 MB of a 1.7 GB install**. `tools/server/game-data.sh` makes that folder on the CI server, which has the game
files at `/work/game`: it converts the install, runs the game server's `--probe` (one game, a new character of
every class joins it over in-memory streams and is saved), keeps only the files the probe read (plus each layer's
`.toml`), probes the kept folder again, and packs it as `<out>.tar.xz`.

```sh
sh "$REMOTE_SH" sh tools/server/game-data.sh /work/game <out dir>/game
```

`<out dir>` is cleaned before it is written on a re-run, so the script only replaces a folder it made itself: it
refuses an empty or relative path, `/`, `$HOME` and an existing folder without its `.d2gamma-game-data` marker.
Keep it outside every worktree.

Carry only the `.tar.xz` (73 MB) from the CI server to the build host (`scp`); the owner or the
box's admin copies it to the box (there is no CI -> server host trust), then, as the server's
user:

```sh
mkdir -p ~/d2gamma-server && chmod 700 ~/d2gamma-server
tar -C ~/d2gamma-server -xJf game.tar.xz        # makes ~/d2gamma-server/game/
rm -f ~/d2gamma-server/game.tar.xz
chmod -R a-w ~/d2gamma-server/game               # the server only reads it
~/d2gamma-server/current --config ~/d2gamma-server/d2gamma-realm.cfg --check
```

On a game server, `d2gamma-node --config <its cfg> --probe` (also available any time) prints `probe: one game, 7
characters joined and were saved (N saves) in … ms` and exits 0, or names the first thing that failed. It runs in
memory, binds no port, changes no account data, and writes its probe characters to a temp folder.

## How it keeps running

- **systemd user units** when lingering is on for the server's user (admin step 2): `d2gamma-realm.service`
  (`Restart=on-failure`, stops with SIGTERM and 60 s to stop, `MemoryHigh=800M`, `MemoryMax=1G`,
  `CPUQuota=300%`) and `d2gamma-realm-backup.timer` (04:30 every night). The caps come from the
  measured use (83 MB idle, 92 MB peak on the one-game probe, under 1 s of one core for its join
  burst) with room for the configured games, and the live server runs at normal priority (`Nice=0`).
  The same units ship in the release package (`systemd/`, written by `server-ctl units`). The service
  listens for QUIC on UDP (6112 for the main server, 6113 for a game server); no TCP port.
- **cron** until then: `server-ctl supervise` restarts the server when it exits (1 s, doubling to 60 s),
  and `server-ctl ensure` runs every minute to start the supervisor after a reboot. The backup runs at 04:30.

`server-ctl setup` (and every install) picks the mode and removes the other one's entries. `server-ctl stop` keeps it
stopped (also across cron and reboots) until `server-ctl start`.

## A Windows game server (`node-ctl.ps1`)

A game server on Windows runs from its own folder (the Windows zip unpacked: `d2gamma-node.exe`, `node-ctl.ps1`,
the config example), with its `d2gamma-node.cfg`, bundle, identity and `release-signers`. `node-ctl.ps1` keeps it
running and upgrades it; Windows PowerShell 5.1 (in every Windows 10 and 11) is all it needs, and Windows' OpenSSH
client for `ssh-keygen` (Settings > System > Optional features; on by default on Windows 11).

```
<folder>\
  node-ctl.ps1   d2gamma-node.cfg   <id>.bundle   identity\   release-signers   release.token (optional)
  bin\d2gamma-node-<version>.exe     every kept version; current.txt names the one that runs, previous.txt the one before
  downloads\<version>\               a fetched, checked package until it is swapped in
  logs\  d2gamma-node.log  status.json  console.log  supervise.log
  run\   supervisor.pid  node.pid  swap  trial  stop  stopped
```

- **Setup, once, from an elevated PowerShell** (Run as administrator), in the folder:
  `powershell -ExecutionPolicy Bypass -File .\node-ctl.ps1 setup <id>`. It makes the folders, copies the folder's
  `d2gamma-node.exe` to `bin\` as the current version (a game server running from it keeps running), adds an
  inbound firewall rule for the `listen` port (UDP; for the port, not the program, as every version runs from
  its own file), and registers the scheduled task `D2Gamma game server <id>`: at boot, as that user, "whether
  logged on or not" (no stored password), no time limit. Such a task runs in no desktop session, so it can never
  show a window; its action is `powershell.exe -WindowStyle Hidden ... node-ctl.ps1 supervise`, which starts
  `d2gamma-node.exe` with no window and restarts it when it exits (1 s, doubling to 60 s).
- **Then** stop a game server started by hand from that folder, and `node-ctl.ps1 start` (the task). `stop` keeps
  it stopped until `start`; `status` shows the task, the versions, what is staged and `status.json`.
- **Upgrades** need `update_command = powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File
  node-ctl.ps1` in `d2gamma-node.cfg`. During the countdown the game server runs `node-ctl.ps1 fetch <version>`:
  the release's `d2gamma-node-<version>-windows-x86_64.zip`, `SHA256SUMS.windows` and its `.sig`; the signature
  is checked with `ssh-keygen -Y verify` against `release-signers` before anything else is read, then the zip
  against the signed sums (`Get-FileHash`) and its `version.json`, unpacked into `downloads\<version>`. At zero
  the game server saves its games, writes `run\swap` and exits 75; the supervisor copies the staged exe to `bin\`,
  switches `current.txt` and starts it on trial. Healthy in 45 s (`status.json` with its version): the package's
  `node-ctl.ps1` and config example are adopted and old versions removed. Not healthy: it is stopped and the next
  start rolls back to the version before. `rollback` switches back by hand.
- **Stopping:** the game server it starts has no console for a Ctrl+Break, so `stop` writes `run\stop`, which
  the game server watches (every second): every game saves and it exits. One that hasn't stopped in 60 s is
  ended.
- `release-signers` holds the release key's public line (as for `server-ctl`). Written with Windows PowerShell's
  `>` it is UTF-16; `fetch` reads it either way.

`powershell -ExecutionPolicy Bypass -File tools\server\node-ctl.ps1 selftest` (Windows PowerShell 5.1; it
compiles a fake game server with `Add-Type`) checks it in a temp folder, hidden, with no network: the folder's exe
adopted, `fetch` refusing a release signed by another key, a zip changed after signing and a missing release,
then staging a good one without switching; the supervisor starting it, a second supervisor leaving at once, a
swap on exit 75 and its trial (the package adopted), a swap with nothing staged, `rollback` and back, an unhealthy
version stopped and rolled back, `status` and `stop`.

## Health and logs

- `logs/status.json`, rewritten every 10 s: version, uptime, sessions, games, players, tick overruns. A file older
  than 30 s means the server is stuck or down. `server-ctl status` shows it.
- `logs/d2gamma-realm.log`: one line per event (start, stop, logins without passwords, games opened and closed,
  game servers linked and lost, saves that failed). No passwords, tokens, tickets or hashes, ever. `server-ctl logs 100`.
  A mod game's realm that runs in this slot logs under its own program name (`logs/<program>.log`); `server-ctl logs`
  finds it from the installed binary's `--version` line.
- `logs/console.log`: what the process printed (panics end up here in cron mode; `journalctl --user -u
  d2gamma-realm` in systemd mode).
- `logs/nodes.json`, rewritten every 2 s: every game server on the list (`data/nodes.toml`) and every linked one,
  one per line. `server-ctl nodes` prints it as a table, each game server by the name players see:

  ```
  ID           NAME                 VERSION      STATE                  GAMES PLAYERS  ADDRESS
  eu-1         Finland              0.1.1.5      downloading 0.1.2.0        2       5  203.0.113.20:6113
  n2           Sweden               0.1.1.4      refused                    0       0  198.51.100.7:6113
  eu-3         Germany                           offline                    0       0
  main server 0.1.1.5; nodes.json written 1 s ago
  ```

  The state is `linked`; during an upgrade `downloading`, `ready`, `failed` or `restarting`, with the version it
  goes to; `refused` for another version (with the version it runs, for 10 minutes or until it links: one with
  an updater catches up by itself); or `offline`. A linked game server runs the main server's version. When the
  file is missing or more than 10 s old (the main server stopped), `nodes` says so and prints the list instead
  (`--list-nodes`).

## Backups

Every night (and on `server-ctl backup`) a dated folder in `backups/` gets a copy of the accounts database
(`VACUUM INTO`), of the mod realm's database (`realms/<mod>/realm.sqlite`: shared stash, market, item registry)
and of `data/characters/` (`docs/server-character-backups.md`). A running server makes it itself between saves (the request goes
through `run/backup.request`); a stopped one is backed up offline (`d2gamma-realm --backup`). The 14 newest are
kept. Restore: stop the server, copy the folder's `accounts.sqlite`, `realms/` and `characters/` into `data/`, start it.

## Admin steps (root; the server admin runs these)

These are the only steps that need root. Nothing else on the box changes. All multiplayer traffic is QUIC
(`d2-quic`) over UDP: UDP 6112 for the main server (`d2gamma-realm`), UDP 6113 for a
game server (`d2gamma-node`, on the CI server first). No TCP port is needed for either.

1. **Open the game port, UDP 6112, to everyone.** As checked on 2026-10-19: ufw is installed but disabled
   (`/etc/ufw/ufw.conf` `ENABLED=no`) and the `nftables` service is inactive, so the box may have no host firewall
   for this port. Check, then use the line that matches:

   ```sh
   sudo nft list ruleset | grep -E 'hook input|policy drop'   # nothing with "policy drop": no host firewall
   sudo nft add rule inet filter input udp dport 6112 accept    # only if an input chain drops by default
   sudo ufw allow 6112/udp comment 'd2gamma-realm'               # only if ufw gets enabled later
   ```

   If the box has a hosting provider firewall (cloud firewall), add an incoming rule
   there: protocol UDP, destination port 6112, source any. No TCP port is needed.

2. **Keep the server user's services running without a login** (so the server runs as a systemd user service):

   ```sh
   sudo loginctl enable-linger <server user>
   ```

   Then, as the server's user: `~/d2gamma-server/server-ctl setup` switches from cron to the units. Without this step the server
   still runs (cron mode); it only restarts a little slower after a crash or reboot.

3. **Optional: a DNS name**, for example `play.wyrd.games`, an A record to `203.0.113.10`. Until then the manifest
   uses the IP. QUIC doesn't go through Caddy; nothing changes there.

4. **For `server-ctl upgrade`, once (as the server's user, no root):** the release key's public half, and a read-only forge
   token if the repository needs a login to download. The release manager makes the key on the build host (`ssh-keygen -t ed25519`; the
   private half never leaves the build host) and gives the owner its public line:

   ```sh
   echo 'd2gamma-release ssh-ed25519 AAAA...' > ~/d2gamma-server/release-signers
   install -m 600 /dev/null ~/d2gamma-server/release.token && $EDITOR ~/d2gamma-server/release.token   # only if needed
   ```

   Every game server's folder gets the same `release-signers` line (`~/d2gamma-node/release-signers` on a Linux
   one; on a Windows one, in its folder: `Set-Content -Encoding ascii release-signers 'd2gamma-release ssh-ed25519
   AAAA...'`).

   `upgrade` sends the token to curl on stdin, never on a command line, and never prints it. The box needs
   `ssh-keygen` (openssh-client) and curl, which a Debian box with SSH has. The package needs glibc 2.41 at most
   (Debian 13's); `upgrade` refuses it on an older box with a message.

5. **An official game server's port (the CI server, multiplayer v2 N15):** UDP 6113 open to everyone, the same way
   as step 1 (`sudo ufw allow 6113/udp comment 'd2gamma-node'`, or an nft rule, plus the provider firewall).

Undo: `sudo ufw delete allow 6112/udp` (and `6113/udp`; or remove the nft/iptables rules), `sudo loginctl
disable-linger <server user>`, `rm ~/d2gamma-server/release-signers ~/d2gamma-server/release.token`.

## Tools on the CI server

`build.sh` needs zig and cargo-zigbuild for the build user (no root):

```sh
mkdir -p ~/.local/opt ~/.local/bin && cd ~/.local/opt
curl -sSfL https://ziglang.org/download/0.13.0/zig-linux-x86_64-0.13.0.tar.xz | tar xJ && mv zig-linux-x86_64-0.13.0 zig
ln -sf ~/.local/opt/zig/zig ~/.local/bin/zig
cargo install --locked cargo-zigbuild
```
