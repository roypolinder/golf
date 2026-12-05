// Everything outside the hole itself: home, account, customizer, lobby, results, podium,
// profile & history, leaderboard and tournaments.

import { api, loadMe, store } from "./api";
import { sfx } from "./audio";
import type { Net } from "./net";
import { ballCanvas } from "./render/skins";
import {
  COLORS, MUTATORS, SKINS, THEME_NAMES, TRAILS, levelOf,
  type FinalMsg, type HoleEndMsg, type RoomState, type Settings, type Tournament,
} from "./types";

// ---------------------------------------------------------------- helpers

export function esc(s: unknown): string {
  return String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}

const $ = <T extends HTMLElement = HTMLElement>(root: ParentNode, sel: string) => root.querySelector(sel) as T;
const $$ = <T extends HTMLElement = HTMLElement>(root: ParentNode, sel: string) => Array.from(root.querySelectorAll(sel)) as T[];

function el(html: string): HTMLElement {
  const t = document.createElement("template");
  t.innerHTML = html.trim();
  return t.content.firstElementChild as HTMLElement;
}

/** `<span class="ballpic" data-color data-skin data-size>` placeholders become rendered balls. */
function ballPic(color: string, skin: string, size = 36) {
  return `<span class="ballpic" data-color="${esc(color)}" data-skin="${esc(skin)}" data-size="${size}" style="width:${size}px;height:${size}px"></span>`;
}

/** A shaded round ball made from the skin texture's front face. */
function ballPreview(color: string, skin: string, size: number): HTMLCanvasElement {
  const px = Math.round(size * 2);
  const tex = ballCanvas(color, skin, px * 2);
  const c = document.createElement("canvas");
  c.width = c.height = px;
  c.style.width = c.style.height = `${size}px`;
  const g = c.getContext("2d")!;
  g.beginPath();
  g.arc(px / 2, px / 2, px / 2 - 1, 0, Math.PI * 2);
  g.clip();
  // the texture is 2:1; its middle half is the face that looks at the camera
  g.drawImage(tex, tex.width * 0.25, 0, tex.width * 0.5, tex.height, 0, 0, px, px);
  const shade = g.createRadialGradient(px * 0.35, px * 0.3, px * 0.05, px * 0.5, px * 0.5, px * 0.55);
  shade.addColorStop(0, "rgba(255,255,255,0.55)");
  shade.addColorStop(0.35, "rgba(255,255,255,0)");
  shade.addColorStop(1, "rgba(0,0,0,0.45)");
  g.fillStyle = shade;
  g.fillRect(0, 0, px, px);
  return c;
}

function hydrate(root: ParentNode) {
  for (const s of $$(root, ".ballpic")) {
    if (s.firstChild) continue;
    const size = Number(s.dataset.size) || 36;
    try {
      s.appendChild(ballPreview(s.dataset.color || "#fff", s.dataset.skin || "solid", size));
    } catch {
      s.style.background = s.dataset.color || "#fff";
    }
  }
}

const medal = (place: number | null | undefined) => (place === 1 ? "🥇" : place === 2 ? "🥈" : place === 3 ? "🥉" : place ? `#${place}` : "—");
const dot = (color: string) => `<span class="dot" style="background:${esc(color)}"></span>`;
const fmtDate = (unix: number) => {
  const d = new Date(unix * 1000);
  return d.toLocaleDateString(undefined, { day: "numeric", month: "short" }) + " " + d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
};
const relPar = (strokes: number, par: number) => {
  const d = strokes - par;
  return d === 0 ? "E" : d > 0 ? `+${d}` : `−${-d}`;
};

let toastBox: HTMLElement | null = null;
export function toast(msg: string, kind: "info" | "error" | "good" = "info", ms = 3200) {
  if (!toastBox) return;
  const t = el(`<div class="toast ${kind}">${esc(msg)}</div>`);
  toastBox.appendChild(t);
  setTimeout(() => t.classList.add("out"), ms);
  setTimeout(() => t.remove(), ms + 400);
}

let modalBox: HTMLElement | null = null;
export function modal(html: string, cls = "") {
  const wrap = el(`<div class="modal-wrap"><div class="modal card ${cls}"><button class="x" aria-label="Close">✕</button>${html}</div></div>`);
  const close = () => wrap.remove();
  wrap.addEventListener("pointerdown", (e) => {
    if (e.target === wrap) close();
  });
  $(wrap, ".x").onclick = close;
  modalBox!.appendChild(wrap);
  hydrate(wrap);
  return { el: $(wrap, ".modal"), close };
}

const TIPS = [
  "Pull back anywhere on the screen to aim. Further = harder.",
  "Everyone plays at the same time: bump your friends off line!",
  "Players at the back get the nastiest powerups. Never give up.",
  "Swap trades places with whoever is closest to the cup. Use it late.",
  "Ramps launch you over water. Hit them with some speed.",
  "Ghost passes through water, windmills and other balls.",
  "Hole-in-one = +5 bonus points. Birdies give +2.",
  "Every course is generated for your match, and solved by a bot first.",
  "Crystal Ball shows the exact path of your shot. Bank shots made easy.",
  "Mines go off under the first opponent who rolls over them.",
];

// ---------------------------------------------------------------- the shell

type Screen = "home" | "lobby" | "game" | "final" | "profile" | "leaderboard" | "tournaments" | "tournament";

export class Shell {
  root: HTMLElement;
  screenEl: HTMLElement;
  overlayEl: HTMLElement;
  cornerEl: HTMLElement;
  net: Net;
  room: RoomState | null = null;
  myId = 0;
  screen: Screen = "home";
  practicePending = false;
  lastFinal: FinalMsg | null = null;
  lastSaved: { matchId: number; tournament: Tournament | null } | null = null;
  status: "online" | "connecting" | "offline" = "connecting";
  draining = false;
  private resultsTimer = 0;
  private confettiStop: (() => void) | null = null;

  constructor(root: HTMLElement, net: Net) {
    this.root = root;
    this.net = net;
    root.innerHTML = `<div id="screen"></div><div id="overlay"></div><div id="modals"></div><div id="toasts"></div><div id="corner"></div>`;
    this.screenEl = $(root, "#screen");
    this.overlayEl = $(root, "#overlay");
    modalBox = $(root, "#modals");
    toastBox = $(root, "#toasts");
    this.cornerEl = $(root, "#corner");
    this.renderCorner();
  }

  // ------------------------------------------------------------ corner (mute + connection)

  setStatus(s: "online" | "connecting" | "offline") {
    this.status = s;
    this.renderCorner();
  }

  renderCorner() {
    const label = this.status === "online" ? "Online" : this.status === "connecting" ? "Connecting…" : "Reconnecting…";
    this.cornerEl.innerHTML = `
      <span class="conn ${this.status}" title="${label}"><i></i><b>${label}</b></span>
      <button class="icon-btn" id="mute" title="Sound">${store.muted ? "🔇" : "🔊"}</button>`;
    $(this.cornerEl, "#mute").onclick = () => {
      store.muted = !store.muted;
      store.save();
      this.renderCorner();
      sfx.click();
    };
  }

  private show(screen: Screen, html: string, cls = "") {
    this.stopConfetti();
    this.screen = screen;
    this.screenEl.className = "";
    this.screenEl.innerHTML = html ? `<div class="screen ${screen} ${cls}">${html}</div>` : "";
    hydrate(this.screenEl);
    const s = this.screenEl.firstElementChild as HTMLElement | null;
    s?.scrollTo?.(0, 0);
    return s;
  }

  hideScreen() {
    this.stopConfetti();
    this.screen = "game";
    this.screenEl.innerHTML = "";
  }

  clearOverlay() {
    clearInterval(this.resultsTimer);
    this.overlayEl.innerHTML = "";
  }

  setPath(path: string) {
    if (location.pathname !== path) history.replaceState(null, "", path);
  }

  back(fallback: () => void) {
    return () => {
      sfx.click();
      if (this.room) this.onRoom(this.room);
      else fallback();
    };
  }

  // ------------------------------------------------------------ home

  home() {
    this.room = null;
    this.clearOverlay();
    this.setPath("/");
    const u = store.user;
    const level = store.level();
    const xpPct = u ? Math.min(100, ((u.xp - u.levelXp) / Math.max(1, u.nextLevelXp - u.levelXp)) * 100) : 0;
    const s = this.show(
      "home",
      `
      <header class="logo">
        <div class="flag">⛳</div>
        <h1><span>POLINDER</span><span>GOLF</span></h1>
        <p class="tag">Mini golf chaos with friends</p>
      </header>

      <section class="card account">
        ${
          u
            ? `<div class="acct-row">
                 <div class="lvl-badge" title="Level">${level}</div>
                 <div class="acct-main">
                   <div class="acct-name">${esc(u.username)}</div>
                   <div class="xpbar"><i style="width:${xpPct}%"></i></div>
                   <div class="muted small">${u.xp - u.levelXp} / ${u.nextLevelXp - u.levelXp} XP to level ${level + 1}</div>
                 </div>
                 <button class="btn ghost small" id="logout">Log out</button>
               </div>`
            : `<label class="field"><span>Your name</span>
                 <input id="name" maxlength="16" autocomplete="nickname" placeholder="Golfer" value="${esc(store.name)}" /></label>
               <button class="btn ghost small wide" id="auth">Log in / Register <span class="muted">to save wins & unlock skins</span></button>`
        }
      </section>

      <section class="card custom">
        <div class="custom-head">
          <div class="preview">${ballPic(store.color, store.skin, 76)}</div>
          <div>
            <div class="swatches">${COLORS.map((c) => `<button class="sw ${c === store.color ? "on" : ""}" data-c="${c}" style="background:${c}" aria-label="${c}"></button>`).join("")}</div>
          </div>
        </div>
        <div class="pickers">
          <div class="picker-title">Ball</div>
          <div class="grid skins">${SKINS.map((k) => {
            const locked = k.level > level;
            return `<button class="pick ${k.id === store.skin ? "on" : ""} ${locked ? "locked" : ""}" data-skin="${k.id}" ${locked ? "disabled" : ""}>
                ${ballPic(store.color, k.id, 30)}<span>${esc(k.name)}</span>${locked ? `<em>🔒 Lv ${k.level}</em>` : ""}</button>`;
          }).join("")}</div>
          <div class="picker-title">Trail</div>
          <div class="grid trails">${TRAILS.map((k) => {
            const locked = k.level > level;
            return `<button class="pick ${k.id === store.trail ? "on" : ""} ${locked ? "locked" : ""}" data-trail="${k.id}" ${locked ? "disabled" : ""}>
                <span>${esc(k.name)}</span>${locked ? `<em>🔒 Lv ${k.level}</em>` : ""}</button>`;
          }).join("")}</div>
        </div>
      </section>

      <section class="actions">
        <button class="btn primary big" id="create">🏌️ Create room</button>
        <div class="join-row">
          <input id="code" class="code-input" maxlength="4" placeholder="CODE" autocapitalize="characters" autocomplete="off" spellcheck="false" />
          <button class="btn secondary big" id="join">Join</button>
        </div>
        <button class="btn big bots" id="practice">🤖 Practice vs bots</button>
        <div class="row3">
          <button class="btn tile" id="tournaments">🏆<span>Tournaments</span></button>
          <button class="btn tile" id="profile" ${u ? "" : "disabled"}>📊<span>Profile</span></button>
          <button class="btn tile" id="leaderboard">👑<span>Leaderboard</span></button>
        </div>
      </section>
      ${this.draining ? `<p class="notice">A server update is rolling out. New rooms start on the new version.</p>` : ""}
      <footer class="muted small">golf.polinderit.nl · every course is generated just for your match</footer>`,
    )!;

    const nameInput = s.querySelector<HTMLInputElement>("#name");
    if (nameInput) {
      nameInput.oninput = () => {
        store.name = nameInput.value.trim();
        store.save();
      };
      nameInput.onchange = () => this.net.refreshHello();
    }
    const saveLooks = async () => {
      store.save();
      this.net.refreshHello();
      if (store.user) {
        try {
          await api("/api/me/cosmetics", { color: store.color, skin: store.skin, trail: store.trail });
        } catch (e) {
          toast((e as Error).message, "error");
        }
      }
    };
    for (const b of $$(s, ".sw")) {
      b.onclick = () => {
        store.color = b.dataset.c!;
        sfx.click();
        saveLooks();
        this.home();
      };
    }
    for (const b of $$(s, "[data-skin]")) {
      if (!b.classList.contains("pick")) continue;
      b.onclick = () => {
        store.skin = b.dataset.skin!;
        sfx.click();
        saveLooks();
        this.home();
      };
    }
    for (const b of $$(s, "[data-trail]")) {
      b.onclick = () => {
        store.trail = b.dataset.trail!;
        sfx.click();
        saveLooks();
        this.home();
      };
    }
    s.querySelector<HTMLButtonElement>("#auth")?.addEventListener("click", () => this.authModal());
    s.querySelector<HTMLButtonElement>("#logout")?.addEventListener("click", async () => {
      try {
        await api("/api/logout", {});
      } catch {
        /* ignore */
      }
      store.token = "";
      store.user = null;
      store.save();
      this.net.refreshHello();
      this.home();
    });
    const ensureName = () => {
      if (!store.user && !store.name) {
        store.name = `Golfer${Math.floor(Math.random() * 900 + 100)}`;
        store.save();
        this.net.refreshHello();
      }
    };
    $(s, "#create").onclick = () => {
      sfx.click();
      ensureName();
      this.net.create(defaultSettings());
    };
    $(s, "#practice").onclick = () => {
      sfx.click();
      ensureName();
      this.practicePending = true;
      this.net.create({ ...defaultSettings(), holes: 6 });
    };
    const code = $<HTMLInputElement>(s, "#code");
    code.oninput = () => (code.value = code.value.toUpperCase().replace(/[^A-Z]/g, "").slice(0, 4));
    const join = () => {
      if (code.value.length !== 4) {
        toast("Room codes have 4 letters.", "error");
        code.focus();
        return;
      }
      sfx.click();
      ensureName();
      this.net.join(code.value);
    };
    code.onkeydown = (e) => e.key === "Enter" && join();
    $(s, "#join").onclick = join;
    $(s, "#tournaments").onclick = () => this.tournaments();
    $(s, "#profile").onclick = () => store.user && this.profile(store.user.username);
    $(s, "#leaderboard").onclick = () => this.leaderboard();
  }

  // ------------------------------------------------------------ auth

  authModal(after?: () => void) {
    let mode: "login" | "register" = "login";
    const m = modal(
      `<h2>Your account</h2>
       <div class="tabs"><button class="tab on" data-m="login">Log in</button><button class="tab" data-m="register">Register</button></div>
       <form class="auth-form">
         <label class="field"><span>Name</span><input name="username" maxlength="16" autocomplete="username" required /></label>
         <label class="field"><span>Password</span><input name="password" type="password" minlength="6" maxlength="72" autocomplete="current-password" required /></label>
         <p class="form-err"></p>
         <button class="btn primary wide" type="submit">Log in</button>
         <p class="muted small reg-hint" hidden>3-16 letters, digits, _ or -. Your wins, history, XP and unlocks are saved to it.</p>
       </form>`,
      "auth",
    );
    const form = $<HTMLFormElement>(m.el, "form");
    const uname = form.elements.namedItem("username") as HTMLInputElement;
    uname.value = store.name.replace(/[^A-Za-z0-9_-]/g, "").slice(0, 16);
    const setMode = (x: "login" | "register") => {
      mode = x;
      for (const t of $$(m.el, ".tab")) t.classList.toggle("on", t.dataset.m === x);
      $(form, "button[type=submit]").textContent = x === "login" ? "Log in" : "Create account";
      $(form, ".reg-hint").hidden = x === "login";
      (form.elements.namedItem("password") as HTMLInputElement).autocomplete = x === "login" ? "current-password" : "new-password";
    };
    for (const t of $$(m.el, ".tab")) t.onclick = () => setMode(t.dataset.m as "login" | "register");
    form.onsubmit = async (e) => {
      e.preventDefault();
      const fd = new FormData(form);
      const btn = $<HTMLButtonElement>(form, "button[type=submit]");
      btn.disabled = true;
      try {
        const r = await api<{ token: string }>(mode === "login" ? "/api/login" : "/api/register", {
          username: String(fd.get("username") || "").trim(),
          password: String(fd.get("password") || ""),
          color: store.color,
        });
        store.token = r.token;
        store.save();
        await loadMe();
        if (store.user) store.name = store.user.username;
        store.save();
        this.net.refreshHello();
        m.close();
        toast(mode === "login" ? `Welcome back, ${store.user?.username}!` : "Account created. Your games are saved from now on.", "good");
        sfx.pickup();
        if (after) after();
        else if (this.screen === "home") this.home();
      } catch (err) {
        $(form, ".form-err").textContent = (err as Error).message;
      } finally {
        btn.disabled = false;
      }
    };
    setTimeout(() => uname.focus(), 50);
  }

  // ------------------------------------------------------------ room routing

  onRoom(room: RoomState) {
    const prev = this.room;
    this.room = room;
    this.draining = room.draining;
    this.setPath(`/r/${room.code}`);
    if (this.practicePending && room.phase === "lobby" && room.host === this.myId) {
      this.practicePending = false;
      if (room.players.length === 1) {
        this.net.send({ t: "addBot", level: 1 });
        this.net.send({ t: "addBot", level: 2 });
        this.net.send({ t: "addBot", level: 3 });
        this.net.send({ t: "start" });
        return;
      }
    }
    // other screens opened on top of a lobby stay open until closed
    if (["profile", "leaderboard", "tournaments", "tournament"].includes(this.screen) && room.phase === "lobby" && prev?.phase === "lobby") return;
    switch (room.phase) {
      case "lobby":
        this.clearOverlay();
        this.lobby(room);
        break;
      case "loading":
        if (this.screen !== "game") this.hideScreen();
        this.loading(room);
        break;
      case "playing":
        if (this.overlayEl.querySelector(".loading")) this.clearOverlay();
        if (this.screen !== "game") this.hideScreen();
        break;
      case "results":
        if (this.screen !== "game") this.hideScreen();
        break;
      case "final":
        if (this.screen !== "final" && this.lastFinal) this.finalScreen(this.lastFinal);
        else if (this.screen === "final") this.refreshFinalButtons();
        break;
    }
  }

  // ------------------------------------------------------------ lobby

  lobby(room: RoomState) {
    const me = room.players.find((p) => p.id === this.myId);
    const isHost = room.host === this.myId;
    const t = room.tournament;
    const st = room.settings;
    const opt = (name: keyof Settings, values: [string | number, string][]) =>
      `<div class="seg" data-k="${name}">${values
        .map(([v, label]) => `<button class="${String(st[name]) === String(v) ? "on" : ""}" data-v="${v}" ${isHost && !t ? "" : "disabled"}>${label}</button>`)
        .join("")}</div>`;
    const bots = { 1: "easy", 2: "normal", 3: "hard" } as Record<number, string>;
    const s = this.show(
      "lobby",
      `
      <div class="topbar">
        <button class="btn ghost small" id="leave">← Leave</button>
        <div class="muted small">${room.players.filter((p) => !p.spectator).length}/8 players</div>
      </div>
      ${t ? `<div class="card tour-banner"><div class="tour-name">🏆 ${esc(t.name)}</div>
             <div class="muted">Round ${Math.min(t.rounds_played + 1, t.rounds)} of ${t.rounds}${t.elimination ? " · last place is eliminated each round" : ""}</div>
             ${standingsTable(t)}</div>` : ""}
      <section class="card code-card">
        <div class="muted small">Room code</div>
        <div class="big-code">${esc(room.code)}</div>
        <button class="btn secondary" id="invite">🔗 Invite friends</button>
      </section>
      ${room.draining ? `<p class="notice">Server update pending: this room moves to the new version after your next game.</p>` : ""}
      <section class="card players">
        ${room.players
          .map(
            (p) => `<div class="prow ${p.online ? "" : "offline"} ${p.id === this.myId ? "me" : ""}">
              ${ballPic(p.color, p.skin, 34)}
              <div class="pname">${esc(p.name)} ${p.id === room.host ? "👑" : ""}
                ${p.bot ? `<span class="tag bot">🤖 ${bots[p.bot] || "bot"}</span>` : `<span class="lvl">Lv ${p.level}</span>`}
                ${p.spectator ? `<span class="tag">watching</span>` : ""}
                ${!p.online && !p.bot ? `<span class="tag">offline</span>` : ""}
              </div>
              ${isHost && p.id !== this.myId ? `<button class="icon-btn kick" data-id="${p.id}" title="Remove">✕</button>` : ""}
            </div>`,
          )
          .join("")}
        ${isHost && !t ? `<div class="addbots"><span class="muted small">Add bot</span>
            <button class="btn small" data-bot="1">Easy</button><button class="btn small" data-bot="2">Normal</button><button class="btn small" data-bot="3">Hard</button></div>` : ""}
      </section>
      <section class="card settings">
        <h3>Match settings ${isHost && !t ? "" : `<span class="muted small">${t ? "(set by the tournament)" : "(host decides)"}</span>`}</h3>
        <div class="set"><label>Holes</label>${opt("holes", [[3, "3"], [6, "6"], [9, "9"], [12, "12"], [18, "18"]])}</div>
        <div class="set"><label>Powerups</label>${opt("powerups", [["off", "Off"], ["normal", "Normal"], ["chaos", "Chaos"]])}</div>
        <p class="muted small hint">${st.powerups === "chaos" ? "Chaos: everyone starts each hole with a powerup and boxes respawn fast." : st.powerups === "off" ? "Pure golf, no powerups." : "Grab ? boxes on the course for powerups."}</p>
        <div class="set"><label>Mutators</label>${opt("mutators", [["off", "Off"], ["some", "Some"], ["always", "Always"]])}</div>
        <p class="muted small hint">Twists like ${Object.values(MUTATORS).slice(0, 5).map((m) => `${m.icon} ${m.name}`).join(", ")}…</p>
        <div class="set"><label>Course</label>${opt("theme", Object.entries(THEME_NAMES))}</div>
      </section>
      <div class="start-bar">
        ${isHost ? `<button class="btn primary huge" id="start">START ⛳</button>` : `<div class="waiting">Waiting for the host to start…</div>`}
      </div>
      ${me?.spectator ? `<p class="notice">You're watching this one${t ? " (not in this tournament)" : ""}.</p>` : ""}`,
    )!;
    $(s, "#leave").onclick = () => {
      sfx.click();
      this.net.leave();
      this.home();
    };
    $(s, "#invite").onclick = () => this.invite(room.code);
    for (const b of $$(s, ".kick")) b.onclick = () => this.net.send({ t: "kick", id: Number(b.dataset.id) });
    for (const b of $$(s, "[data-bot]")) b.onclick = () => (sfx.click(), this.net.send({ t: "addBot", level: Number(b.dataset.bot) }));
    for (const seg of $$(s, ".seg")) {
      for (const b of $$<HTMLButtonElement>(seg, "button")) {
        b.onclick = () => {
          sfx.click();
          const k = seg.dataset.k as keyof Settings;
          const v = k === "holes" ? Number(b.dataset.v) : b.dataset.v;
          this.net.send({ t: "settings", settings: { ...room.settings, [k]: v } });
        };
      }
    }
    s.querySelector<HTMLButtonElement>("#start")?.addEventListener("click", () => {
      sfx.click();
      this.net.send({ t: "start" });
    });
  }

  async invite(code: string) {
    const url = `${location.origin}/r/${code}`;
    if (navigator.share && matchMedia("(pointer: coarse)").matches) {
      try {
        await navigator.share({ title: "Polinder Golf", text: `Play mini golf with me! Room ${code}`, url });
        return;
      } catch {
        /* fall back to copy */
      }
    }
    try {
      await navigator.clipboard.writeText(url);
      toast("Invite link copied!", "good");
    } catch {
      modal(`<h2>Invite link</h2><input class="copy" readonly value="${esc(url)}" />`).el.querySelector<HTMLInputElement>("input")?.select();
    }
  }

  // ------------------------------------------------------------ loading

  loading(room: RoomState) {
    if (this.overlayEl.querySelector(".loading")) return;
    clearInterval(this.resultsTimer);
    const tip = TIPS[Math.floor(Math.random() * TIPS.length)];
    this.overlayEl.innerHTML = `<div class="loading">
      <div class="spinner"><span>⛳</span></div>
      <div class="loading-title">${room.holeIdx === 0 ? "Building your course…" : `Hole ${room.holeIdx + 1} coming up…`}</div>
      <div class="tip">💡 ${esc(tip)}</div></div>`;
  }

  // ------------------------------------------------------------ hole results

  holeEnd(m: HoleEndMsg) {
    const room = this.room;
    if (!room) return;
    const byId = new Map(room.players.map((p) => [p.id, p]));
    const totals = new Map(m.totals.map((t) => [t.id, t.total]));
    const rows = [...m.rows].sort((a, b) => (a.rank ?? 99) - (b.rank ?? 99) || a.strokes - b.strokes);
    const badge = (b: string) =>
      b === "hole_in_one" ? `<span class="badge hio">HOLE IN ONE</span>` : b === "eagle" ? `<span class="badge eagle">Eagle</span>` : `<span class="badge birdie">Birdie</span>`;
    clearInterval(this.resultsTimer);
    this.overlayEl.innerHTML = `<div class="results card">
      <h2>Hole ${m.idx + 1} <span class="muted">· par ${m.par}</span></h2>
      <table class="tbl">
        <thead><tr><th></th><th>Player</th><th>Strokes</th><th>Pts</th><th>Total</th></tr></thead>
        <tbody>${rows
          .map((r) => {
            const p = byId.get(r.id);
            return `<tr class="${r.id === this.myId ? "me" : ""} ${r.dnf ? "dnf" : ""}">
              <td>${r.dnf ? "❌" : medal(r.rank)}</td>
              <td class="nm">${dot(p?.color || "#fff")}${esc(p?.name || "?")} ${r.bonus.map(badge).join("")}</td>
              <td>${r.dnf ? `DNF` : `${r.strokes} <span class="muted">(${relPar(r.strokes, m.par)})</span>`}</td>
              <td class="pts" data-to="${r.points}">+0</td>
              <td><b>${totals.get(r.id) ?? 0}</b></td></tr>`;
          })
          .join("")}</tbody>
      </table>
      <div class="countdown"></div></div>`;
    // count the points up
    const cells = $$(this.overlayEl, ".pts");
    const start = performance.now();
    const step = () => {
      const k = Math.min(1, (performance.now() - start) / 900);
      for (const c of cells) c.textContent = `+${Math.round(Number(c.dataset.to) * k)}`;
      if (k < 1 && this.overlayEl.contains(cells[0] ?? null)) requestAnimationFrame(step);
    };
    requestAnimationFrame(step);
    const mine = m.rows.find((r) => r.id === this.myId);
    if (mine?.rank === 1) sfx.fanfare();
    const until = performance.now() + m.nextIn * 1000;
    const cd = $(this.overlayEl, ".countdown");
    const tick = () => {
      const left = Math.max(0, Math.ceil((until - performance.now()) / 1000));
      cd.textContent = m.last ? `Final results in ${left}` : `Next hole in ${left}`;
      if (left <= 0) clearInterval(this.resultsTimer);
    };
    tick();
    this.resultsTimer = window.setInterval(tick, 250);
  }

  // ------------------------------------------------------------ final / podium

  finalScreen(f: FinalMsg) {
    this.lastFinal = f;
    this.clearOverlay();
    const room = this.room;
    const isHost = room?.host === this.myId;
    const st = f.standings;
    const top = [st[1], st[0], st[2]];
    const mine = st.find((s) => s.id === this.myId);
    const iAmGuest = !store.user;
    const s = this.show(
      "final",
      `
      <canvas class="confetti"></canvas>
      <h1 class="final-title">${mine?.place === 1 ? "YOU WIN! 🏆" : st[0] ? `${esc(st[0].name)} wins!` : "Game over"}</h1>
      <div class="podium">${top
        .map((p, i) =>
          p
            ? `<div class="pod pod${[2, 1, 3][i]}">
                 ${ballPic(p.color, p.skin, [2, 1, 3][i] === 1 ? 72 : 56)}
                 <div class="pod-name">${esc(p.name)}</div>
                 <div class="pod-pts">${p.total} pts</div>
                 <div class="block">${[2, 1, 3][i]}</div></div>`
            : `<div class="pod empty"></div>`,
        )
        .join("")}</div>
      <section class="card">
        <table class="tbl">
          <thead><tr><th></th><th>Player</th><th>Pts</th><th>Strokes</th><th>HIO</th><th>XP</th></tr></thead>
          <tbody>${st
            .map(
              (p) => `<tr class="${p.id === this.myId ? "me" : ""}"><td>${medal(p.place)}</td>
              <td class="nm">${dot(p.color)}${esc(p.name)}${p.bot ? " 🤖" : ""}</td><td><b>${p.total}</b></td><td>${p.strokes}</td>
              <td>${p.hio || ""}</td><td>${p.user ? `+${p.xp}` : `<span class="muted">—</span>`}</td></tr>`,
            )
            .join("")}</tbody>
        </table>
      </section>
      <section class="card scroll-x">${scorecard(f.course, st.map((p) => ({ name: p.name, color: p.color, per: p.perHole, total: p.total })))}</section>
      <div class="saved-info">${this.savedHtml()}</div>
      ${iAmGuest ? `<p class="notice">Create an account to save your wins & history. <button class="btn small" id="reg">Register</button></p>` : ""}
      <div class="final-buttons"></div>`,
    )!;
    s.querySelector<HTMLButtonElement>("#reg")?.addEventListener("click", () => this.authModal(() => this.finalScreen(f)));
    this.refreshFinalButtons();
    if (mine?.place === 1) sfx.fanfare();
    else sfx.click();
    this.startConfetti($<HTMLCanvasElement>(s, ".confetti"), mine?.place === 1 ? 260 : 120);
    void isHost;
  }

  refreshFinalButtons() {
    const box = this.screenEl.querySelector<HTMLElement>(".final-buttons");
    if (!box) return;
    const isHost = this.room?.host === this.myId;
    const t = this.lastSaved?.tournament ?? this.room?.tournament;
    const tDone = t?.status === "finished";
    box.innerHTML = `${
      isHost && !tDone
        ? `<button class="btn primary big" id="again">${t ? "Next round ▶" : "Play again 🔁"}</button><button class="btn secondary" id="tolobby">Back to lobby</button>`
        : `<div class="waiting">${tDone ? "Tournament finished!" : "Waiting for the host…"}</div>`
    }<button class="btn ghost" id="leave">Leave</button>`;
    box.querySelector<HTMLButtonElement>("#again")?.addEventListener("click", () => (sfx.click(), this.net.send({ t: "start" })));
    box.querySelector<HTMLButtonElement>("#tolobby")?.addEventListener("click", () => (sfx.click(), this.net.send({ t: "lobby" })));
    $(box, "#leave").onclick = () => {
      sfx.click();
      this.net.leave();
      this.home();
    };
  }

  savedHtml() {
    const sv = this.lastSaved;
    if (!sv) return "";
    const t = sv.tournament;
    return `<p class="notice good">✅ Saved to your match history.</p>${
      t
        ? `<div class="card tour-banner">
            ${t.status === "finished" ? `<div class="champion">🏆 ${esc(t.players.find((p) => p.user_id === t.winner_id)?.name || "?")} is the champion!</div>` : ""}
            <div class="tour-name">${esc(t.name)}</div>
            <div class="muted">After round ${t.rounds_played} of ${t.rounds}</div>${standingsTable(t)}</div>`
        : ""
    }`;
  }

  async saved(m: { matchId: number; tournament: Tournament | null }) {
    this.lastSaved = m;
    const box = this.screenEl.querySelector(".saved-info");
    if (box) box.innerHTML = this.savedHtml();
    this.refreshFinalButtons();
    const before = store.user?.level;
    await loadMe();
    const mine = this.lastFinal?.standings.find((s) => s.id === this.myId);
    if (store.user && mine?.user) {
      toast(`+${mine.xp} XP`, "good");
      if (before && store.user.level > before) {
        toast(`Level up! You're level ${store.user.level}. New skins may be unlocked.`, "good", 5000);
        sfx.pickup();
      }
    }
  }

  private startConfetti(c: HTMLCanvasElement, n: number) {
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const ctx = c.getContext("2d");
    if (!ctx) return;
    const dpr = Math.min(2, devicePixelRatio || 1);
    const resize = () => {
      c.width = innerWidth * dpr;
      c.height = innerHeight * dpr;
    };
    resize();
    const colors = ["#ff4d6d", "#ffd166", "#06d6a0", "#4361ee", "#f72585", "#ffffff", "#ff9f1c"];
    const ps = Array.from({ length: n }, () => ({
      x: Math.random() * c.width, y: -Math.random() * c.height * 0.6, vx: (Math.random() - 0.5) * 3 * dpr, vy: (2 + Math.random() * 3) * dpr,
      r: Math.random() * Math.PI, vr: (Math.random() - 0.5) * 0.3, s: (5 + Math.random() * 6) * dpr, col: colors[(Math.random() * colors.length) | 0],
    }));
    let raf = 0;
    const t0 = performance.now();
    const frame = () => {
      ctx.clearRect(0, 0, c.width, c.height);
      const age = (performance.now() - t0) / 1000;
      for (const p of ps) {
        p.x += p.vx;
        p.y += p.vy;
        p.vy += 0.04 * dpr;
        p.r += p.vr;
        if (p.y > c.height + 20 && age < 3.5) {
          p.y = -10;
          p.vy = (2 + Math.random() * 3) * dpr;
        }
        ctx.save();
        ctx.translate(p.x, p.y);
        ctx.rotate(p.r);
        ctx.fillStyle = p.col;
        ctx.fillRect(-p.s / 2, -p.s / 4, p.s, p.s / 2);
        ctx.restore();
      }
      if (age < 8) raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
    addEventListener("resize", resize);
    this.confettiStop = () => {
      cancelAnimationFrame(raf);
      removeEventListener("resize", resize);
    };
  }

  private stopConfetti() {
    this.confettiStop?.();
    this.confettiStop = null;
  }

  // ------------------------------------------------------------ profile & history

  async profile(name: string) {
    const s = this.show("profile", `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div><div class="spin-small">Loading…</div>`)!;
    $(s, "#back").onclick = this.back(() => this.home());
    let p: any;
    try {
      p = store.user && name.toLowerCase() === store.user.username.toLowerCase() ? (await api<any>("/api/me")).profile : await api<any>(`/api/players/${encodeURIComponent(name)}`);
    } catch (e) {
      toast((e as Error).message, "error");
      return this.home();
    }
    if (this.screen !== "profile") return;
    const st = p.stats;
    const level = levelOf(p.xp);
    const lo = (level - 1) ** 2 * 50;
    const hi = level ** 2 * 50;
    const winPct = st.games ? Math.round((st.wins / st.games) * 100) : 0;
    const avg = st.holes ? (st.strokes / st.holes).toFixed(2) : "—";
    const s2 = this.show(
      "profile",
      `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div>
      <section class="card prof-head">
        ${ballPic(p.color, p.skin, 72)}
        <div>
          <h2>${esc(p.username)}</h2>
          <div class="muted small">Playing since ${new Date(p.joined * 1000).toLocaleDateString()}</div>
          <div class="acct-row"><div class="lvl-badge">${level}</div><div class="acct-main"><div class="xpbar"><i style="width:${Math.min(100, ((p.xp - lo) / (hi - lo)) * 100)}%"></i></div>
          <div class="muted small">${p.xp} XP total</div></div></div>
        </div>
      </section>
      <section class="stats">
        ${statCard("Games", st.games)}${statCard("Wins", st.wins)}${statCard("Win rate", `${winPct}%`)}
        ${statCard("Holes in one", st.holes_in_one)}${statCard("Avg strokes/hole", avg)}${statCard("Powerups used", st.powerups)}
        ${statCard("Trophies", `🏆 ${st.trophies}`)}${statCard("Points", st.points)}
      </section>
      <section class="card">
        <h3>Match history</h3>
        ${
          p.history.length
            ? `<div class="history">${p.history
                .map(
                  (h: any) => `<button class="hrow" data-id="${h.id}">
                    <span class="hplace">${medal(h.place)}</span>
                    <span class="hmain"><b>${h.points} pts</b> · ${h.strokes} strokes · ${h.holes} holes · ${h.players} players
                      ${h.tournament_id ? `<span class="tag">🏆 round ${h.tournament_round}</span>` : ""}${h.hio ? `<span class="tag">🎯 ${h.hio} HIO</span>` : ""}
                      <span class="muted small">${h.place === 1 ? "You won" : `Won by ${esc(h.winner || "?")}`} · ${fmtDate(h.ended)}</span></span>
                    <span class="muted">›</span></button>`,
                )
                .join("")}</div>`
            : `<p class="muted">No matches yet. Go play!</p>`
        }
      </section>`,
    )!;
    $(s2, "#back").onclick = this.back(() => this.home());
    for (const b of $$(s2, ".hrow")) b.onclick = () => this.matchDetail(Number(b.dataset.id));
  }

  async matchDetail(id: number) {
    let m: any;
    try {
      m = await api<any>(`/api/matches/${id}`);
    } catch (e) {
      return toast((e as Error).message, "error");
    }
    const course = Array.isArray(m.course) ? m.course : [];
    modal(
      `<h2>Match ${esc(m.code)} <span class="muted small">${fmtDate(m.ended)}</span></h2>
       <p class="muted small">${m.holes} holes · powerups ${esc(m.settings?.powerups)} · mutators ${esc(m.settings?.mutators)}${m.tournament_id ? ` · tournament round ${m.tournament_round}` : ""}</p>
       <table class="tbl"><thead><tr><th></th><th>Player</th><th>Pts</th><th>Strokes</th><th>HIO</th></tr></thead><tbody>
       ${m.players.map((p: any) => `<tr><td>${medal(p.place)}</td><td class="nm">${dot(p.color)}${esc(p.name)}${p.bot ? " 🤖" : ""}</td><td><b>${p.points}</b></td><td>${p.strokes}</td><td>${p.hio || ""}</td></tr>`).join("")}
       </tbody></table>
       <div class="scroll-x">${scorecard(course, m.players.map((p: any) => ({ name: p.name, color: p.color, per: p.per_hole || [], total: p.points })))}</div>`,
      "wide",
    );
  }

  // ------------------------------------------------------------ leaderboard

  async leaderboard() {
    const s = this.show("leaderboard", `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div><div class="spin-small">Loading…</div>`)!;
    $(s, "#back").onclick = this.back(() => this.home());
    let rows: any[] = [];
    try {
      rows = (await api<{ players: any[] }>("/api/leaderboard")).players;
    } catch (e) {
      toast((e as Error).message, "error");
    }
    if (this.screen !== "leaderboard") return;
    const s2 = this.show(
      "leaderboard",
      `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div>
      <h2 class="screen-title">👑 Leaderboard</h2>
      <section class="card">
        ${
          rows.length
            ? `<table class="tbl lb"><thead><tr><th>#</th><th>Player</th><th>Lv</th><th>Wins</th><th>Games</th><th>HIO</th><th>🏆</th></tr></thead><tbody>
          ${rows
            .map(
              (r, i) => `<tr class="${store.user && r.name === store.user.username ? "me" : ""}"><td>${medal(i + 1)}</td>
              <td class="nm"><button class="link" data-name="${esc(r.name)}">${dot(r.color)}${esc(r.name)}</button></td>
              <td>${levelOf(r.xp)}</td><td><b>${r.wins}</b></td><td>${r.games}</td><td>${r.hio}</td><td>${r.trophies || ""}</td></tr>`,
            )
            .join("")}</tbody></table>`
            : `<p class="muted">Nobody on the board yet. Register and win a game!</p>`
        }
      </section>`,
    )!;
    $(s2, "#back").onclick = this.back(() => this.home());
    for (const b of $$(s2, "[data-name]")) b.onclick = () => this.profile(b.dataset.name!);
  }

  // ------------------------------------------------------------ tournaments

  async tournaments() {
    if (!store.user) {
      toast("Log in to play tournaments: results are saved to your account.");
      this.authModal(() => this.tournaments());
      return;
    }
    const s = this.show("tournaments", `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div><div class="spin-small">Loading…</div>`)!;
    $(s, "#back").onclick = this.back(() => this.home());
    let list: Tournament[] = [];
    try {
      list = (await api<{ tournaments: Tournament[] }>("/api/tournaments")).tournaments;
    } catch (e) {
      toast((e as Error).message, "error");
    }
    if (this.screen !== "tournaments") return;
    const uid = store.user.id;
    const s2 = this.show(
      "tournaments",
      `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div>
      <h2 class="screen-title">🏆 Tournaments</h2>
      <section class="card">
        <div class="join-row"><input id="tcode" class="code-input" maxlength="4" placeholder="CODE" autocapitalize="characters" autocomplete="off" />
        <button class="btn secondary" id="tjoin">Join tournament</button></div>
      </section>
      <section class="card">
        <h3>Create a tournament</h3>
        <form class="tform">
          <label class="field"><span>Name</span><input name="name" maxlength="40" required placeholder="Friday Night Putt-Off" /></label>
          <div class="set"><label>Rounds</label><input name="rounds" type="range" min="1" max="10" value="3" /><b class="rv">3</b></div>
          <label class="check"><input name="elimination" type="checkbox" /> Elimination: last place is out after each round</label>
          <div class="set"><label>Holes</label><select name="holes">${[3, 6, 9, 12, 18].map((h) => `<option ${h === 6 ? "selected" : ""}>${h}</option>`).join("")}</select></div>
          <div class="set"><label>Powerups</label><select name="powerups"><option value="normal">Normal</option><option value="chaos">Chaos</option><option value="off">Off</option></select></div>
          <div class="set"><label>Mutators</label><select name="mutators"><option value="some">Some</option><option value="always">Always</option><option value="off">Off</option></select></div>
          <div class="set"><label>Course</label><select name="theme">${Object.entries(THEME_NAMES).map(([k, v]) => `<option value="${k}">${v}</option>`).join("")}</select></div>
          <button class="btn primary wide" type="submit">Create tournament</button>
        </form>
      </section>
      <section>
        <h3 class="screen-sub">Your tournaments</h3>
        ${
          list.length
            ? list
                .map((t) => {
                  const pos = t.players.findIndex((p) => p.user_id === uid) + 1;
                  return `<button class="card tcard" data-code="${esc(t.code)}">
                    <div class="tname">${esc(t.name)} <span class="tag ${t.status}">${t.status}</span></div>
                    <div class="muted small">Code ${esc(t.code)} · round ${Math.min(t.rounds_played + (t.status === "finished" ? 0 : 1), t.rounds)}/${t.rounds} · ${t.players.length} players${pos ? ` · you're ${medal(pos)}` : ""}</div>
                  </button>`;
                })
                .join("")
            : `<p class="muted">No tournaments yet. Create one and share the code!</p>`
        }
      </section>`,
    )!;
    $(s2, "#back").onclick = this.back(() => this.home());
    const code = $<HTMLInputElement>(s2, "#tcode");
    code.oninput = () => (code.value = code.value.toUpperCase().replace(/[^A-Z]/g, "").slice(0, 4));
    const join = async () => {
      if (code.value.length !== 4) return toast("Tournament codes have 4 letters.", "error");
      try {
        const t = await api<Tournament>(`/api/tournaments/${code.value}/join`, {});
        sfx.pickup();
        this.tournamentDetail(t.code, t);
      } catch (e) {
        toast((e as Error).message, "error");
        if ((e as Error).message.includes("watch")) this.tournamentDetail(code.value);
      }
    };
    code.onkeydown = (e) => e.key === "Enter" && join();
    $(s2, "#tjoin").onclick = join;
    const form = $<HTMLFormElement>(s2, ".tform");
    const range = form.elements.namedItem("rounds") as HTMLInputElement;
    range.oninput = () => ($(form, ".rv").textContent = range.value);
    form.onsubmit = async (e) => {
      e.preventDefault();
      const fd = new FormData(form);
      try {
        const t = await api<Tournament>("/api/tournaments", {
          name: String(fd.get("name") || ""),
          rounds: Number(fd.get("rounds")),
          elimination: fd.get("elimination") === "on",
          settings: { holes: Number(fd.get("holes")), powerups: fd.get("powerups"), mutators: fd.get("mutators"), theme: fd.get("theme") },
        });
        sfx.pickup();
        this.tournamentDetail(t.code, t);
      } catch (err) {
        toast((err as Error).message, "error");
      }
    };
    for (const b of $$(s2, ".tcard")) b.onclick = () => this.tournamentDetail(b.dataset.code!);
  }

  async tournamentDetail(code: string, t?: Tournament) {
    this.setPath(`/t/${code}`);
    if (!t) {
      this.show("tournament", `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div><div class="spin-small">Loading…</div>`);
      try {
        t = await api<Tournament>(`/api/tournaments/${code}`);
      } catch (e) {
        toast((e as Error).message, "error");
        return this.home();
      }
    }
    const me = store.user ? t.players.find((p) => p.user_id === store.user!.id) : undefined;
    const winner = t.players.find((p) => p.user_id === t!.winner_id);
    const s = this.show(
      "tournament",
      `<div class="topbar"><button class="btn ghost small" id="back">← Back</button></div>
      <section class="card tour-banner">
        ${t.status === "finished" ? `<div class="champion">🏆 ${esc(winner?.name || "?")} is the champion!</div>` : ""}
        <div class="tour-name">${esc(t.name)}</div>
        <div class="muted">by ${esc(t.owner)} · ${t.rounds} rounds · ${t.settings?.holes ?? "?"} holes each${t.elimination ? " · elimination" : ""}</div>
        <div class="muted">Status: <b>${esc(t.status)}</b> · ${t.rounds_played}/${t.rounds} rounds played</div>
      </section>
      <section class="card code-card">
        <div class="muted small">Tournament code</div>
        <div class="big-code">${esc(t.code)}</div>
        <button class="btn secondary" id="share">🔗 Share</button>
      </section>
      <section class="card"><h3>Standings</h3>${standingsTable(t)}</section>
      ${
        t.status === "finished"
          ? ""
          : `<div class="start-bar">
              ${!store.user ? `<button class="btn primary big" id="login">Log in to join</button>` : !me && t.rounds_played === 0 ? `<button class="btn primary big" id="tjoin">Join tournament</button>` : ""}
              <button class="btn ${me ? "primary huge" : "secondary"}" id="enter">${me ? "Enter tournament room ⛳" : "Watch"}</button></div>`
      }`,
    )!;
    $(s, "#back").onclick = () => this.tournaments();
    $(s, "#share").onclick = async () => {
      const url = `${location.origin}/t/${t!.code}`;
      try {
        if (navigator.share && matchMedia("(pointer: coarse)").matches) await navigator.share({ title: t!.name, url });
        else {
          await navigator.clipboard.writeText(url);
          toast("Link copied!", "good");
        }
      } catch {
        /* cancelled */
      }
    };
    s.querySelector<HTMLButtonElement>("#login")?.addEventListener("click", () => this.authModal(() => this.tournamentDetail(code)));
    s.querySelector<HTMLButtonElement>("#tjoin")?.addEventListener("click", async () => {
      try {
        const t2 = await api<Tournament>(`/api/tournaments/${t!.code}/join`, {});
        sfx.pickup();
        this.tournamentDetail(t2.code, t2);
      } catch (e) {
        toast((e as Error).message, "error");
      }
    });
    s.querySelector<HTMLButtonElement>("#enter")?.addEventListener("click", () => {
      sfx.click();
      this.net.join(t!.code);
    });
  }
}

// ---------------------------------------------------------------- pieces

export function defaultSettings(): Settings {
  return { holes: 6, powerups: "normal", mutators: "some", theme: "mix" };
}

function statCard(label: string, value: unknown) {
  return `<div class="stat card"><div class="stat-v">${esc(value)}</div><div class="stat-l">${esc(label)}</div></div>`;
}

function standingsTable(t: Tournament) {
  if (!t.players.length) return `<p class="muted">No players yet.</p>`;
  return `<table class="tbl"><thead><tr><th>#</th><th>Player</th><th>Pts</th><th>Wins</th><th>Strokes</th></tr></thead><tbody>
    ${t.players
      .map(
        (p, i) => `<tr class="${p.eliminated_round != null ? "out" : ""} ${store.user?.id === p.user_id ? "me" : ""}">
          <td>${p.eliminated_round != null ? "💀" : medal(i + 1)}</td>
          <td class="nm">${dot(p.color)}${esc(p.name)}${p.user_id === t.winner_id ? " 🏆" : ""}${p.eliminated_round != null ? ` <span class="tag">out R${p.eliminated_round}</span>` : ""}</td>
          <td><b>${p.points}</b></td><td>${p.wins}</td><td>${p.strokes}</td></tr>`,
      )
      .join("")}</tbody></table>`;
}

function scorecard(course: { name: string; par: number }[], players: { name: string; color: string; per: { strokes: number; points: number; par: number; dnf: boolean }[]; total: number }[]) {
  const n = Math.max(course.length, ...players.map((p) => p.per.length), 0);
  if (!n) return "";
  const cls = (s: number, par: number, dnf: boolean) => (dnf ? "dnf" : s === 1 ? "hio" : s < par ? "under" : s > par ? "over" : "even");
  return `<table class="tbl scorecard"><thead>
    <tr><th>Hole</th>${Array.from({ length: n }, (_, i) => `<th title="${esc(course[i]?.name || "")}">${i + 1}</th>`).join("")}<th>Pts</th></tr>
    <tr class="par"><th>Par</th>${Array.from({ length: n }, (_, i) => `<th>${course[i]?.par ?? players[0]?.per[i]?.par ?? ""}</th>`).join("")}<th></th></tr>
    </thead><tbody>
    ${players
      .map(
        (p) => `<tr><td class="nm">${dot(p.color)}${esc(p.name)}</td>${Array.from({ length: n }, (_, i) => {
          const h = p.per[i];
          return h ? `<td class="sc ${cls(h.strokes, h.par, h.dnf)}">${h.dnf ? "✕" : h.strokes}</td>` : `<td></td>`;
        }).join("")}<td><b>${p.total}</b></td></tr>`,
      )
      .join("")}</tbody></table>`;
}
