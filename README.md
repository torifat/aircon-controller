# aircon-controller

Throttles a ducted Daikin behind an AirTouch 5 so rooms hold temperature without the spill
zone freezing. Rooms run in percentage control and this controller drives both the dampers
and the AC from the zone sensors; everyone uses the Climate UI rather than the AirTouch app:

- **Fan** steps Low / Medium / High with the gap between the worst active room and its
  target (1° and 2° by default, with a 0.2° margin before stepping down). Each room can cap
  how far its own gap pushes the fan (**fan limit per room**): Study 2° off with a Medium cap
  gets Medium, but a bigger room that needs High still gets it. The cap also scales how far
  that room pulls the AC setpoint: two thirds of its gap on Medium, a third on Low.
- **AC setpoint** is pulled below (cooling) or above (heating) the AC's own reading by that
  gap, so the inverter works hard when rooms are far off. Within 1° of target (**ease off
  within**) it sits at the AC's reading instead, so the compressor idles and a Low fan doesn't
  blow a trickle of very cold air.
- **Off at target**: when every active room reaches target the AC is turned off, and back on
  once one drifts 2° past it. Min 5 min on / 5 min off protects the compressor.
- **Hands off**: an AC switched off by someone else is never turned back on; a fan, setpoint
  or mode change made in the AirTouch app pauses the controller for 30 min, and its dampers
  too. Turning rooms on and off doesn't pause: that's how you steer it.
- **Dampers**: each room closes gradually as it nears target, from 100% at 1° off down to 10%
  at target. The room furthest from target opens as far as its own gap asks, and at least
  enough that the rooms on add up to 100%, so nothing spills: with Mouni at 20%, Study near
  target runs at 80%. Moves under 10 points wait, so small wobbles don't move them every
  minute.
- **Percentage control, always**: with any room in temperature control the AirTouch resets the
  AC setpoint to the room targets (and spills what it throttles), so the controller switches
  rooms to percentage control, taking over their AirTouch setpoint as the target. Targets are
  kept here and set from the UI. Off or paused, or with the AC off, the controller leaves dampers
  where they are; the check that turns the AC back on sets them.

Starts in **dry run**: decisions are logged ("Would: …") but nothing is sent.

## Layout

A Cargo workspace plus a pnpm workspace driven by Vite+ (`vp`), like pass-extension.

```
crates/server/   the service: AirTouch protocol + connection, control logic, SQLite, HTTP API
packages/api/    API types for TypeScript, generated from crates/server by ts-rs
apps/web/        the UI (Svelte 5, Tailwind v4), built into the image and served at /
```

| File in `crates/server/src` |                                                                           |
| --------------------------- | ------------------------------------------------------------------------- |
| `protocol.rs`               | AirTouch 5 wire format; tests use bytes captured from the console         |
| `airtouch.rs`               | TCP session, reconnects, keepalive; `Device` trait (faked in tests)       |
| `logic.rs`                  | `decide()`: pure function from snapshot + settings + memory to a decision |
| `controller.rs`             | the loop: tick, send, log activity, record readings                       |
| `store.rs`                  | SQLite: readings, activity, settings, runtime                             |
| `api.rs`                    | axum routes and the API types                                             |

## Commands

Toolchain: mise (`mise.toml`: Node 24, pnpm, and Rust from `rust-toolchain.toml`). Outside an
activated mise shell, prefix with `mise exec --`.

```sh
pnpm install
vp run ready                                   # format/lint, clippy, tsc, tests, build
cargo test                                     # just the Rust tests
vp run @aircon/api#generate                    # regenerate TS types after changing API structs

# UI dev server, proxying /api to a local `cargo run` (or set AIRCON_API to another controller)
cd apps/web && vp dev

AIRCON_AIRTOUCH_HOST=<console ip> cargo run   # http://localhost:8080
curl -s localhost:8080/api/state | jq .controller
curl -s -X PATCH localhost:8080/api/settings -H 'content-type: application/json' \
  -d '{"dry_run": false}'                      # go live
```

| Env                    | Default                                           |                                                     |
| ---------------------- | ------------------------------------------------- | --------------------------------------------------- |
| `AIRCON_AIRTOUCH_HOST` | —                                                 | AirTouch 5 console IP, until one is set in Settings |
| `AIRCON_DB_PATH`       | `data/aircon.db` (`/data/aircon.db` in the image) | SQLite: history, activity, settings                 |
| `AIRCON_UI_DIR`        | —                                                 | built UI served at `/`                              |
| `AIRCON_LISTEN`        | `0.0.0.0:8080`                                    |                                                     |
| `RUST_LOG`             | `info`                                            |                                                     |

Everything else (dry run, deadband, fan thresholds, timings, which rooms count, the AirTouch
address and port) is a setting, changed through the API and kept in the database. An address
saved in Settings wins over `AIRCON_AIRTOUCH_HOST`; the port defaults to 9005. **Find** there
broadcasts the AirTouch discovery request (UDP 49005), which only reaches the controller's own
network, and asks every address in the /24 of the IP in the form for its console version on
9005, which works across routers.

## API

|                                          |                                                                     |
| ---------------------------------------- | ------------------------------------------------------------------- |
| `GET /api/state`                         | AC, zones (with target, gap, driving), controller status and reason |
| `POST /api/tick`                         | run a check now; returns state                                      |
| `GET /api/summary`                       | AC and each room as short text, for a dashboard widget              |
| `GET /api/history?hours=24`              | per-zone temperature/target/on and AC on/fan/setpoint, bucketed     |
| `GET /api/activity?kind=&before=&limit=` | decisions, info, external changes, errors                           |
| `GET` / `PATCH /api/settings`            | tunables                                                            |
| `PATCH /api/zones/{n}`                   | `{"on": true, "target": 23.5}`                                      |
| `PUT /api/ac`                            | `{"on": false}`                                                     |
| `POST /api/pause` / `POST /api/resume`   | `{"minutes": 30}`                                                   |
| `POST /api/airtouch/discover`            | `{"near": "192.168.1.20"}`: consoles here and on that /24           |
| `GET /healthz`, `GET /readyz`            | liveness; readiness = connected to AirTouch                         |

## Release

GitHub Actions runs fmt, clippy, tests and a generated-types drift check on every push, and on
`main` and `v*` tags publishes `ghcr.io/torifat/aircon-controller` (`edge`, `sha-…`, and
`X.Y.Z` for tags):

```sh
git tag v0.1.0 && git push origin v0.1.0
```
