import "./style.css";
import { loadMe, store } from "./api";
import { unlockAudio } from "./audio";
import { Game } from "./game";
import { Net } from "./net";
import { World } from "./render/world";
import type { FinalMsg, HoleEndMsg, RoomState } from "./types";
import { Shell, toast } from "./ui";

const canvas = document.getElementById("view") as HTMLCanvasElement;
const hud = document.getElementById("hud") as HTMLElement;
const uiRoot = document.getElementById("ui") as HTMLElement;

const world = new World(canvas);
const net = new Net(() => ({ t: "hello", token: store.token, name: store.name, color: store.color, skin: store.skin, trail: store.trail }));
const game = new Game(world, net, hud);
const shell = new Shell(uiRoot, net);

net.onStatus = (s) => shell.setStatus(s);
addEventListener("resize", () => world.resize());
addEventListener("pointerdown", () => unlockAudio(), { once: true });
addEventListener("keydown", () => unlockAudio(), { once: true });

const GAME_MSGS = new Set(["hole", "s", "st", "guide", "emote", "toast"]);

net.on((m) => {
  if (GAME_MSGS.has(m.t)) {
    game.handle(m);
    return;
  }
  switch (m.t) {
    case "hello":
      shell.draining = !!m.draining;
      if (m.user && store.user) store.user = { ...store.user, ...m.user };
      break;
    case "joined":
      shell.myId = m.id;
      break;
    case "room": {
      const room = m as RoomState;
      const wasInGame = shell.room != null;
      game.setRoom(room, shell.myId);
      if (room.phase === "lobby") {
        game.stop();
        world.showLobby();
      }
      shell.onRoom(room);
      if (!wasInGame && room.phase !== "lobby" && room.phase !== "final") toast(`Joined room ${room.code}`, "good");
      break;
    }
    case "holeEnd":
      game.handle(m);
      shell.holeEnd(m as HoleEndMsg);
      break;
    case "final":
      game.handle(m);
      shell.lastSaved = null;
      shell.finalScreen(m as FinalMsg);
      break;
    case "saved":
      shell.saved(m);
      break;
    case "err":
      toast(m.m || "Something went wrong.", "error");
      if (m.code === "notfound" && !shell.room) shell.home();
      break;
    case "kicked":
      game.stop();
      shell.room = null;
      shell.home();
      world.showLobby();
      toast("The host removed you from the room.", "error");
      break;
    case "elsewhere":
      toast("Room is finishing on the previous server version, reconnecting…", "info", 2200);
      break;
  }
});

async function boot() {
  await loadMe();
  if (store.user) store.name = store.user.username;
  world.showLobby();
  const path = location.pathname;
  const room = path.match(/^\/r\/([A-Za-z]{4})\/?$/);
  const tour = path.match(/^\/t\/([A-Za-z]{4})\/?$/);
  if (net.seat) {
    // the Net rejoins our seat on connect; the lobby shows when the room arrives
    shell.home();
  } else if (room) {
    shell.home();
    net.wantRoom = { code: room[1].toUpperCase() };
  } else if (tour) {
    shell.tournamentDetail(tour[1].toUpperCase());
  } else {
    shell.home();
  }
  net.connect();
}

boot();
