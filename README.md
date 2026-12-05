# Polinder Golf ⛳

Real-time multiplayer mini golf in the browser, for desktop and phone. Everyone plays the same hole at
the same time and balls knock each other around. You troll your friends with powerups, and every hole
is generated fresh, so no two games are the same. Play at **https://golf.polinderit.nl**, share the
room code, and go.

- **Server:** Rust on [Laravel for Rust](https://laravel.com/rust) (`laravel-rust`). Laravel serves the
  site, the API, migrations and `/up`. A raw WebSocket route next to it runs the 120 Hz authoritative
  game simulation.
- **Client:** TypeScript and Three.js (Vite). Every sound and texture is generated in code, so there
  are no asset downloads.
- **Database:** PostgreSQL (the server's existing install) stores accounts, XP and unlocks, match
  history, stats, the leaderboard, tournaments and live-room leases.

## Play

| | |
|---|---|
| **Create room** | You get a 4-letter code. Share `golf.polinderit.nl/r/CODE` |
| **Practice** | A room with 3 bots (easy, normal, hard) |
| **Tournaments** | Several rounds with friends, points add up, optional elimination of the last player each round |
| **Aim** | Drag anywhere and pull back like a slingshot, then release to shoot. The line shows the first wall bounces |
| **Keys** | `Space`/`F` use powerup, `1-9` emotes, `M` mute |

**Scoring:** each hole ranks finishers by strokes, then by who sank first. Points go 10 / 8 / 6 / 5 / 4 / 3 / 2 / 1.
A hole-in-one earns +5 and under par earns +2. The hole timer drops to 22 s once the first player sinks.
After 10 strokes your hole is over.

### The playground engine (course generator)
Each hole comes from a seed:
1. Pick a layout: snake, rooms, U-turn, split path, plinko arena or island green.
2. Carve the corridors and smooth the corners into 45° walls.
3. Add themed features: ramps over water, ponds, sand, mud, ice, slopes, boost pads, windmills,
   sliding gates, bumpers, posts, inner blocks and teleporters.
4. A bot **plays the hole before you do**, using the real physics. If it can't finish within 5
   strokes, the next seed is tried. Par comes from its result, and too-easy holes are rejected.

There are 6 themes: meadow, desert, snow, volcano, candy and space. **Mutators** add a twist to a
hole: low gravity, ice rink, big balls, moving cup, powerup frenzy, bumper cars, fog, wind, night golf
and mega cup.

### Powerups (from `?` boxes)
Players further behind roll nastier troll powerups.

- **For yourself:** 🚀 Rocket, 👻 Ghost, 🧲 Magnet, ↩️ Mulligan, 🕳️ Big Cup, 🔮 Crystal Ball (shows the exact path)
- **Against everyone else:** 🧊 Freeze, ⛸️ Ice Age, 🥴 Wobble, 🐙 Ink, 💥 Shockwave, 🔄 Swap (trade places with whoever is closest to the cup), 💣 Mine, 🤏 Tiny Cup, 🏐 Beach Ball, 🌋 Earthquake

### Progress
Create an account to keep XP, levels, unlockable ball skins and trails, wins, hole-in-ones, full match
history with per-hole scorecards, tournament trophies and the leaderboard. Guests can play without
signing up.

## Deploy (VPS with Caddy, PostgreSQL and systemd: the same server as play/learning-platform)

```bash
git clone <this repo> golf && cd golf
./deploy.sh            # first time and after every `git pull`
./deploy.sh status     # which slot is live, what is draining
```

Add a DNS **A record** `golf.polinderit.nl → server IP`. The script:
- reuses Rust from `/usr/local/cargo` and updates it if it's older than 1.99, which Laravel for Rust requires
- creates the `golf` Postgres role and database (its password is kept only in `/etc/golf/golf.env`)
- builds the client and server, runs the generator tests, then runs migrations as the `golf` user
- writes `/etc/caddy/golf.caddy` and sets up a nightly `pg_dump` to `/var/backups/golf`, kept 14 days

**Zero-downtime updates:** there are two slots, `golf@3200` and `golf@3201` (ports 3000 and 8080
stay free for your other apps).
1. The new version starts on the free slot and has to pass its health check. If it fails, nothing changes.
2. Caddy switches new players over. `stream_close_delay` keeps running games connected through the reload.
3. The old version gets `SIGUSR1`: it takes no new rooms, moves lobby rooms over right away, and exits
   once its matches are done (`DRAIN_MAX_MINUTES`, default 45).

**Crash or restart:** on `SIGTERM` every room is saved to Postgres, and players reconnect
automatically into the same room. A match continues from the start of the current hole (same seed,
so the same hole). Even after a hard crash, a room's lease runs out after 20 s and the room is restored
from its last snapshot.

Settings are in `/etc/golf/golf.env`: `DATABASE_URL`, `ALLOWED_ORIGINS`, `DRAIN_MAX_MINUTES`,
`APP_KEY`, `APP_ENV`. Logs: `sudo journalctl -u golf@3200 -f` (or `@3201`).

## Develop

```bash
# Postgres somewhere, then in server/.env:
#   DB_CONNECTION=pgsql
#   DATABASE_URL=postgres://golf:golf@127.0.0.1:5432/golf
cd server && cargo run -- migrate --force && cargo run      # http://127.0.0.1:3200
cd client && npm install && npm run dev                       # http://localhost:5173 (proxies /api and /ws)
cd server && cargo test --release course -- --nocapture       # generator tests (print_holes shows ASCII maps)
```

```
server/src/main.rs           Laravel app + raw /ws route + drain/handover signals
server/src/http.rs           API: register/login, profile+history, matches, leaderboard, tournaments
server/src/store.rs          all SQL (laravel::db::query!)
server/src/ws.rs             socket gateway (validation, flood limit, rejoin)
server/src/game/room.rs      lobby, match flow, scoring, powerups, bots, snapshots
server/src/game/physics.rs   deterministic ball physics (shared by game, bots, generator)
server/src/game/course.rs    procedural hole generator + validation
server/src/game/bot.rs       shot search (bots and the solver)
server/database/migrations   schema
client/src/render/           Three.js world (course, balls, trails, fx)
client/src/game.ts           interpolation, aiming, HUD, sounds
client/src/ui.ts             screens: home, lobby, results, podium, profile, leaderboard, tournaments
deploy.sh                    one-command deploy (blue/green)
```
