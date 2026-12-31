# tools/autoplay: real-input smoke routes

`d2-client autoplay-host` runs the `play` client headless and takes mouse
and key events on stdin (line protocol `autoplay-1`), put where the
window's input goes. A route in `routes/` is a fixed list of those events
with state checks (`check level N`, `check sent 2F >= N`). The route
keeps its seed and milestones; UI and unit targets are resolved against
the current client model.

A route starts with `autoplay-route 1 tick_rate=25`. A missing or other
rate is refused with a re-recording message. Re-record the inputs and
checks; changing an old header alone does not migrate
the route. The historical routes below remain refused until replaced.

The routes start on the main menu (`host --front`): they click through
the front end by UI element id (`click ui:menu.single_player`,
`click ui:char_select.char(AutoTown2)`, `text AutoProbe` for a name), so a
layout or resolution change does not break them. The `ui` command lists
the ids on screen with their rectangles; an unknown id fails with that
list. The id table is in `crates/d2-client/src/ui/front_end/screens/element_ids.rs`.
In game the open panels list theirs the same way (`click ui:npc.menu(0)`,
`npc.topic(N)`, `dialog.skip`, `waypoint.tab(N)`, `waypoint.row(N)`,
`waypoint.close`, the Esc menu's `options.<page>.<row>`); a panel lists
them in its `Panel::ui_elements`, in the 800-wide UI box, and the host
moves them to the frame, so in-game ids need no x shift either.
NPCs and objects can be clicked with T2's `clickunit T C[,C..]|* [DX DY]`
(or `rclickunit` for the right button). The host uses T2's parser and
unit selector, moves the pointer to the unit's current screen position,
lets hover settle for one pass, then queues the press and release. Missing
or off-screen units fail explicitly. These steps are not shifted by
`--res`; their target is resolved in the active frame. `check client`
accepts dotted fields, for example `check client npc_menu.class == 154`,
so a talk milestone can verify which NPC is active.

`interactunit T C[,C..]|*` approaches the nearest matching unit and
requests the normal client interaction. It reads the host's unit snapshot
and collision map to choose short walking waypoints, including targets
outside the client's streamed rooms. Movement uses ordinary pointer
input; the command never mutates server state. It stops after at most
64 approach clicks and fails explicitly if no target or path exists.
NPC approaches leave space for the NPC's footprint and use the normal
client interact sender, with the server enforcing talk range. Object
approaches queue the client's pending interaction.
Follow it with `step N` and a state check: an interaction request does
not promise the server will accept it. An already open menu for that
NPC is kept. A repeated interaction advances an active NPC greeting with
Space (at most 64 lines), preserving the menu after its last line.

The act probes use this step for NPC approach and waypoint objects, and
UI ids for Talk, topic, dialog skip and waypoint rows. Waypoints follow
the pending approach with `useunit T C[,C..]|*`, which requests the normal
client interact sender immediately. The server checks range. This handles
objects whose pending reach check still reads an older model position. Units without a
Talk entry in `tables/ui/npc-menus.tsv` are visits, not dialog claims.
The existing navigation walks stream town rooms and spawn their NPCs.
Map-guided unit targeting repairs the approach independently of those
walks' endpoints, including paths around obstacles. `walklevel N` uses
the same read-only map and ordinary walking input to enter a connected
level (at most 64 short walks); Act I uses it to leave town for Blood Moor. A second interaction handles a first-visit greeting.
After a verified talk, Clear Screen closes the talk panels before walking.
Each talk verifies `npc_menu.class` and `npc_menu.talking`; the waypoint
milestone verifies UI state 20 is open. Cumulative message minima count
these verified talks, rather than incidental clicks during navigation.

With `--front` the route's `save` character is written into the host's
`--save-dir` folder (the character select lists it) instead of being
passed as `--save`.

```sh
cargo build --release -p d2-client -p d2s-tool
export D2_GAME_DIR=/path/to/game-files     # the game data repo's install
python3 tools/autoplay/replay.py --all      # ~1-3 min per route
python3 tools/autoplay/replay.py tools/autoplay/routes/act2-probe.route
python3 tools/autoplay/replay.py --selftest # no game files
```

| Route | Character | Coverage |
|---|---|---|
| `act1-probe` | fresh Amazon, seed 1234 | 5 town NPC talks, town waypoint menu, walk into Blood Moor |
| `act2-probe` | level-30 sorceress in Lut Gholein | 11 NPC talks, 5 unit visits, waypoint menu, waypoint out and back |
| `act3-probe` | same, Kurast Docks | 6 NPC talks, 2 unit visits, waypoint menu, waypoint out and back |
| `act4-probe` | same, Pandemonium Fortress | 2 NPC talks, waypoint menu, waypoint out and back |
| `act5-probe` | same, Harrogath | 5 NPC talks, 3 unit visits, waypoint menu, waypoint out and back |

A failing check prints the line, the milestone and why; the host's stderr
is in the work dir. When the host still answers, `<route>.failure.json`
captures the failed step, state, visible UI ids and collision map.
Logs default to `<work>/<route-name>/logs/`: `game.log`, `game.prev.log`
and, on a panic, `crash.log`. Set `D2GAMMA_LOG_DIR` to choose another log
directory. Replay also defaults `D2GAMMA_HOME` to `<work>/user/` to keep
startup migration, settings and saves away from the player's Documents
folder; an explicit override wins.
See [route log options](../../docs/tools/scenarios.md#route-runs-and-logs).


When a route goes stale, inspect `state` and `ui` around the failing
milestone. Use `click ui:ID` for menu rows and `clickunit` for NPCs and
objects, preserving the intended action and milestone. Keep logs and
settings local by setting `D2GAMMA_HOME` and `D2GAMMA_LOG_DIR` to the run
directory before starting the host.

## Player commands

`autoplay-host` and `play --control` both take these: one line is one thing
a player does, run to its end, answered once. They only move the pointer,
click and press keys, and read what the client shows and the map; they never
change the server. The code is in `crates/d2-client/src/app/control/player/`.

```sh
tools/dev/build build --release -p d2-client
tools/dev/one-game -- target/release/D2Gamma-Game autoplay-host \
    --new barbarian Tester --seed 1234 --game-dir "$D2_GAME_DIR"
```

| Command | Does | Default limit |
|---|---|---|
| `goto level NAME\|ID` | walks and takes exits to a level of this act | 600 s |
| `goto TARGET`, `goto X Y` | walks next to a unit (looks through the level for it) or to a cell; a level name works too | 300 s |
| `talk NPC` | walks there, opens the menu, reads any greeting | 180 s |
| `choose TEXT` | picks the menu or topic row with that text, hears the speech out | 60 s |
| `leave` | closes menus, talk and panels | 30 s |
| `attack TARGET [with SKILL]` | walks up and attacks until it is dead | 180 s |
| `clear [RADIUS] [with SKILL]` | kills every enemy within RADIUS cells (20) of where it starts; `blocked` when one stays alive, `not_found` when one left the client's sight without dying; `detail` names them | 180 s |
| `cast SKILL [at TARGET]` | one cast: the client sent the skill and the character started it | 60 s |
| `pickup ITEM\|*` | takes items off the ground; an error names each one that did not arrive | 60 s |
| `equip ITEM [on SLOT]` | wears it, puts the old item in the inventory | 30 s |
| `use ITEM` | a belt item, else one in the inventory (`drink` is the same) | 30 s |
| `buy ITEM [N]`, `sell ITEM` | at the open shop | 30 s |
| `waypoint LEVEL` | walks to this level's waypoint and travels | 300 s |
| `operate OBJECT` | uses a chest, shrine, waypoint, stash...; the reply's `opened` names the windows that came up, `moved` where a teleport pad led; `refused` when the client sent no use, even if something changed | 300 s |
| `put ITEM` | puts it into the open item window (orifice, imbue, sockets), cube or stash | 60 s |
| `put ITEM into inventory` | takes it off the cursor or out of the open cube or stash | 60 s |
| `put ITEM into ITEM` | a gem, rune or jewel into an item with sockets | 60 s |
| `press BUTTON` | a button of the open windows by its `ui` id or the id's last word: `transmute`, `close`; in the item window also `insert`, `imbue`, `add sockets`, `personalize` or `confirm`, and `cancel` | 30 s |
| `corpse` | walks to where the character died last, if it died on this level during a command of this game, else looks through the level, also through rooms seen before, and takes the body's items back; `back` lists them. After a death, `key 27` brings the character back to town | 180 s |
| `unequip ITEM\|SLOT` | takes off a worn item and puts it in the inventory | 30 s |
| `drop ITEM` | puts an item from the cursor, inventory, belt or body on the ground | 30 s |
| `assign SKILL to left\|right` | puts the skill on that mouse button; `already` when it was there | 30 s |
| `learn SKILL [N]`, `spend STAT [N]` | skill and stat points | 30 s |
| `wait SECONDS`, `wait until CHECK` | a check is one of `repro`'s, such as `hud.gold > 100` | 60 s |
| `look` | the character, the open windows, the cursor, what is near, menus and items in a few sentences; `open` and `cursor` also as fields | |
| `dev LINE` | strength only: `level`, `statpts`, `skillpts`, `gold`, `item`, `identify`, `heal` | |
| `restart [SEED]` | the same character in a new game, without loading the data again | |
| `load FILE [DIFFICULTY]` | a new game with that save, without loading the data again | |
| `save FILE` | writes the character as it is now; takes no game time and changes nothing in the game | |

`max SECONDS` at the end of a line replaces its limit. Limits are game time;
the tick rate comes from the game. `restart`, `load` and `save` need
`autoplay-host`.
`play --control` stays paused after a player command, as after `step-ticks`.

TARGET is a name as the game shows it, without its colour (`Akara`, `Blood Raven`), `KIND:NAME`,
`KIND:CLASS` or `#GUID`; KIND is `npc`, `monster`, `object`, `item` or
`exit`. The nearest one is taken. An ITEM is its name, its code (`hp1`) or
`#GUID`. SLOT is `head neck torso right_arm left_arm right_ring left_ring
waist feet hands`. Case, spaces and hyphens do not matter.

A reply has `k` (`ok` or `error`), `cmd`, `ticks`, `seconds` and `changed`:
the player facts the command changed (`level`, `pos`, and the differences in
`life`, `mana`, `gold`, `exp`, items in and out). An error adds `why` and
`detail`:

| `why` | Means | Look at |
|---|---|---|
| `died` | the character died | `detail` names what was near |
| `no_path` | the map known so far has no way there | the target, then the map |
| `blocked` | there is a way, the character or its hits do not get through | the game: collision, hit range, a covered unit |
| `not_offered` | the game does not show it: no menu row, unknown waypoint, no such stock | the script's order, then the game |
| `not_found` | no such unit, item, skill or level | the name; `detail` lists what is there |
| `refused` | it was tried and nothing came of it | `detail`: whether the click landed, the client sent it and the server answered |
| `lost` | an item or gold left its place and did not arrive | the game: `pickup`, `buy`, `sell`, `equip`, `put ITEM into ITEM`, `drop`, `corpse` |
| `no_panel` | the game's fault: the client sent the use, the character stood at the object, and the window it opens did not come up; `detail` says whether the server asked for it | the game |
| `limit` | its time ran out | `max`, then the game |
| `tool` | the tool could not read the game | the tool |

A walk takes the teleport pads on its way and clicks beside things that lie on
the ground. Where something large covers all of the way, like the portal behind
Mephisto's bridge, it clicks free ground past it; `operate` and `talk` click
the unit itself from there. If that fails too, `detail` names what covers the
ground. It opens the closed doors on its way, after it has killed who guards them. A door that stays closed after
three clicks counts as a wall for the rest of the command. A walk that gets
nowhere new for 15 s of game time ends with `blocked`; `detail` names the
closed door or the monsters in the way. There is no window for a trade
between players, so `put` has none to fill.

`--script FILE` runs a file of commands (any `autoplay-1` command works in
it), stops at the first failure with a non-zero exit code, and ends with one
`script` line: commands, ticks, game and wall time, and a digest of every
reply and the final server state. `--repeat N` runs it N times from the same
seed in one process and fails when two runs end differently. Act 1 to
Andariel's death:

```sh
tools/dev/one-game -- target/release/D2Gamma-Game autoplay-host \
    --new barbarian Tester --seed 1234 --game-dir "$D2_GAME_DIR" \
    --script crates/d2-client/scripts/act1.play --repeat 2
```

`wait until CHECK max 1` works as an assertion in a script.
`scripts/sell_back.play` uses it to fail while arrows sell for more than they
cost.

The commands keep to the game's own limits: they wait between quick buys and
between skill points, because the game drops a repeat that comes too soon.
They never click the ground through a HUD button, and they walk through a
neighbouring level where the way along a border needs it.
