// In-game controller: snapshot interpolation, slingshot aiming, events -> sounds/fx/feed, and the HUD.

import "./game.css";
import type { World, BallView } from "./render/world";
import type { Net } from "./net";
import { sfx, unlockAudio } from "./audio";
import { store } from "./api";
import {
  EMOTES, MUTATORS, POWERUPS, THEME_NAMES,
  type GameEvent, type HoleMsg, type PStatus, type RoomPlayer, type RoomState, type SnapMsg, type StatusMsg,
} from "./types";

type Snap = { now: number; balls: Map<number, BallView> };
type Aim = { id: number; a: number; p: number };
type Bubble = { id: number; el: HTMLElement; until: number };
type Splat = { el: HTMLElement };

const RENDER_DELAY = 0.07;

function esc(s: string) {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}

function scoreName(strokes: number, par: number) {
  if (strokes === 1) return "Hole in one!";
  const d = strokes - par;
  if (d <= -3) return "Albatross!";
  if (d === -2) return "Eagle!";
  if (d === -1) return "Birdie!";
  if (d === 0) return "Par";
  if (d === 1) return "Bogey";
  if (d === 2) return "Double bogey";
  return `+${d}`;
}

function fmtTime(s: number) {
  s = Math.max(0, Math.ceil(s));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

export class Game {
  myId = 0;
  room: RoomState | null = null;
  active = false;

  private world: World;
  private net: Net;
  private hud: HTMLElement;

  // hole state
  private hole: HoleMsg | null = null;
  private snaps: Snap[] = [];
  private lastNow = 0;
  private lastRecv = 0;
  private holeStartLocal = 0;
  private renderT = 0;
  private balls = new Map<number, BallView>();
  private pendingEvents: { at: number; ev: GameEvent }[] = [];
  private otherAims: Aim[] = [];
  private status: StatusMsg | null = null;
  private statusAt = 0;
  private deadline = 0;
  private ended = false;
  private lipAt = new Map<number, number>();
  private guidePts: [number, number, number][] | null = null;
  private guideShown = false;
  private aimKey = "";

  // input
  private drag: { pid: number; sx: number; sy: number; g0: { x: number; y: number }; a: number; p: number } | null = null;
  private lastAimSent = 0;

  // HUD elements
  private els: Record<string, HTMLElement> = {};
  private bubbles: Bubble[] = [];
  private splats: Splat[] = [];
  private inkWas = 0;
  private lastHudText = "";
  private scoreKey = "";
  private windScreen: { x: number; y: number } | null = null;
  private windCheck = 0;
  private bannerTimer = 0;
  private wentGo = false;
  private drunkOn = false;

  private last = performance.now();
  private cleanup: (() => void)[] = [];

  constructor(world: World, net: Net, hud: HTMLElement) {
    this.world = world;
    this.net = net;
    this.hud = hud;
    this.hud.classList.add("g-hud");
    const on = <K extends keyof WindowEventMap>(t: K, f: (e: WindowEventMap[K]) => void, opts?: AddEventListenerOptions) => {
      window.addEventListener(t, f as any, opts);
      this.cleanup.push(() => window.removeEventListener(t, f as any, opts));
    };
    on("pointerdown", (e) => this.onDown(e), { passive: false });
    on("pointermove", (e) => this.onMove(e), { passive: false });
    on("pointerup", (e) => this.onUp(e));
    on("pointercancel", () => this.cancelDrag());
    on("contextmenu", (e) => {
      if (this.drag) {
        e.preventDefault();
        this.cancelDrag();
      }
    });
    on("keydown", (e) => this.onKey(e));
    on("resize", () => {
      this.world.resize();
      this.windCheck = 0;
    });
    on("touchmove", (e) => {
      if (this.drag) e.preventDefault();
    }, { passive: false });
    requestAnimationFrame(this.loop);
  }

  // ------------------------------------------------------------ public API

  setRoom(r: RoomState, myId: number) {
    this.room = r;
    this.myId = myId;
    if (this.active) {
      this.world.updatePlayers(r.players);
      this.scoreKey = "";
      if (r.phase === "lobby") this.stop();
    }
  }

  handle(msg: any) {
    switch (msg.t) {
      case "hole": return this.onHole(msg as HoleMsg);
      case "s": return this.onSnap(msg as SnapMsg);
      case "st": return this.onStatus(msg as StatusMsg);
      case "guide":
        this.guidePts = msg.pts;
        this.guideShown = false;
        return;
      case "emote": return this.onEmote(msg.id, msg.e);
      case "toast": return this.feed(esc(msg.m));
      case "holeEnd":
        this.ended = true;
        this.cancelDrag();
        this.hud.classList.add("g-ended");
        this.world.setAims([], this.myId);
        this.world.setGuide(null);
        this.otherAims = [];
        this.aimKey = "";
        return;
      case "final":
        this.active = false;
        this.ended = true;
        this.cancelDrag();
        this.clearHud();
        return;
    }
  }

  stop() {
    this.active = false;
    this.hole = null;
    this.ended = true;
    this.cancelDrag();
    this.clearHud();
    this.world.setDrunk(false);
    this.drunkOn = false;
    this.world.showLobby();
  }

  // ------------------------------------------------------------ messages

  private players(): RoomPlayer[] {
    return this.room?.players ?? [];
  }

  private nameOf(id: number) {
    const p = this.players().find((q) => q.id === id);
    return p ? (id === this.myId ? "You" : p.name) : "Someone";
  }

  private colorOf(id: number) {
    return this.players().find((q) => q.id === id)?.color ?? "#fff";
  }

  private onHole(h: HoleMsg) {
    this.hole = h;
    this.active = true;
    this.ended = false;
    this.snaps = [];
    this.balls.clear();
    for (const [id, x, y, r] of h.balls) this.balls.set(id, { id, x, y, z: 0, flags: 0, r });
    this.lastNow = h.now;
    this.lastRecv = performance.now();
    this.holeStartLocal = performance.now() - h.now * 1000;
    this.renderT = h.now;
    this.pendingEvents = [];
    this.otherAims = [];
    this.status = null;
    this.deadline = h.deadline;
    this.guidePts = null;
    this.guideShown = false;
    this.aimKey = "";
    this.lipAt.clear();
    this.wentGo = h.now >= h.intro;
    this.windCheck = 0;
    this.cancelDrag();
    this.world.loadHole(h, this.players(), this.myId);
    this.world.setAims([], this.myId);
    this.world.setGuide(null);
    this.buildHud();
    if (h.now < h.intro) this.showIntro();
  }

  private onSnap(s: SnapMsg) {
    if (!this.hole) return;
    const balls = new Map<number, BallView>();
    for (const [id, x, y, z, flags, r] of s.b) balls.set(id, { id, x, y, z, flags, r });
    this.snaps.push({ now: s.now, balls });
    if (this.snaps.length > 40) this.snaps.splice(0, this.snaps.length - 40);
    this.lastNow = s.now;
    this.lastRecv = performance.now();
    this.otherAims = s.a.filter((a) => a[0] !== this.myId).map(([id, a, p]) => ({ id, a, p }));
    for (const ev of s.ev) this.pendingEvents.push({ at: s.now, ev });
  }

  private onStatus(st: StatusMsg) {
    this.status = st;
    this.statusAt = this.renderT;
    this.deadline = st.deadline;
    this.world.setStatus(st);
    this.scoreKey = "";
  }

  private me(): PStatus | undefined {
    return this.status?.p.find((p) => p.id === this.myId);
  }

  /** remaining seconds of one of my effects */
  private fx(k: keyof PStatus["fx"]) {
    const m = this.me();
    if (!m) return 0;
    return Math.max(0, m.fx[k] - (this.renderT - this.statusAt));
  }

  // ------------------------------------------------------------ frame loop

  private loop = () => {
    const now = performance.now();
    const dt = Math.min(0.1, (now - this.last) / 1000);
    this.last = now;
    try {
      if (this.hole) this.tickHole(now, dt);
      else this.world.frame(0, dt);
    } catch (err) {
      console.error(err);
    }
    requestAnimationFrame(this.loop);
  };

  private tickHole(now: number, dt: number) {
    const est = this.snaps.length ? this.lastNow + (now - this.lastRecv) / 1000 : (now - this.holeStartLocal) / 1000;
    let rt = est - RENDER_DELAY;
    if (rt < this.renderT) rt = this.renderT + dt * 0.5; // never run backwards
    if (rt > est) rt = est;
    this.renderT = rt;
    this.interpolate(rt);
    // events, in sync with the rendered balls
    while (this.pendingEvents.length && this.pendingEvents[0].at <= rt + 0.001) {
      this.event(this.pendingEvents.shift()!.ev);
    }
    this.world.setBalls([...this.balls.values()]);
    this.updateAims(rt);
    this.world.frame(rt, dt);
    this.updateHud(rt);
  }

  private interpolate(t: number) {
    const s = this.snaps;
    if (!s.length) return;
    let a = s[0];
    let b = s[s.length - 1];
    if (t >= b.now) {
      for (const v of b.balls.values()) this.balls.set(v.id, { ...v });
      return;
    }
    for (let i = s.length - 1; i >= 0; i--) {
      if (s[i].now <= t) {
        a = s[i];
        b = s[Math.min(i + 1, s.length - 1)];
        break;
      }
    }
    const span = b.now - a.now;
    const k = span > 1e-6 ? Math.min(1, Math.max(0, (t - a.now) / span)) : 1;
    for (const va of a.balls.values()) {
      const vb = b.balls.get(va.id);
      if (!vb) {
        this.balls.set(va.id, { ...va });
        continue;
      }
      // teleports (water reset, portal, swap) snap instead of sliding
      const jump = Math.hypot(vb.x - va.x, vb.y - va.y) > 1.5;
      const kk = jump ? (k < 0.5 ? 0 : 1) : k;
      this.balls.set(va.id, {
        id: va.id,
        x: va.x + (vb.x - va.x) * kk,
        y: va.y + (vb.y - va.y) * kk,
        z: va.z + (vb.z - va.z) * kk,
        flags: k < 0.5 ? va.flags : vb.flags,
        r: va.r + (vb.r - va.r) * kk,
      });
    }
  }

  private updateAims(t: number) {
    const aims: Aim[] = [...this.otherAims];
    if (this.drag) {
      let a = this.drag.a;
      if (this.fx("drunk") > 0) a += Math.sin(t * 7) * 0.08 + Math.sin(t * 3.3) * 0.05;
      aims.push({ id: this.myId, a, p: this.drag.p });
    }
    const key = aims.map((x) => `${x.id}:${x.a.toFixed(3)}:${x.p.toFixed(3)}`).join("|");
    // the world animates the aim dots, so feed it every frame while anyone aims
    if (key !== this.aimKey || aims.length > 0) {
      this.aimKey = key;
      this.world.setAims(aims, this.myId);
    }
    const showGuide = !!this.drag && this.fx("guide") > 0 && !!this.guidePts;
    if (showGuide && !this.guideShown) {
      this.world.setGuide(this.guidePts);
      this.guideShown = true;
    } else if (!showGuide && this.guideShown) {
      this.world.setGuide(null);
      this.guideShown = false;
    }
  }

  // ------------------------------------------------------------ events

  private pan(id: number) {
    const b = this.balls.get(id);
    if (!b) return 0;
    const s = this.world.toScreen(b.x, b.y, b.z);
    return (s.x / Math.max(1, innerWidth)) * 2 - 1;
  }

  private event(ev: GameEvent) {
    this.world.onEvent(ev);
    const id = ev.id;
    const mine = id === this.myId;
    const pan = this.pan(id);
    const name = esc(this.nameOf(id));
    const b = this.balls.get(id);
    switch (ev.k) {
      case "shot":
        if (!mine) sfx.putt(ev.p ?? 0.5, pan);
        break;
      case "wall":
        sfx.wall(ev.s, pan);
        if (mine && ev.s > 6) this.world.shake(0.15);
        break;
      case "clack":
        sfx.clack(ev.s, pan);
        if ((mine || ev.with === this.myId) && ev.s > 5) this.world.shake(0.12);
        break;
      case "bump":
        sfx.bump(pan);
        break;
      case "water":
        sfx.splash(pan);
        this.world.floatText(ev.x, ev.y, "Splash! +1", "#4cc9f0");
        if (mine) this.feed("💦 Splash! +1 stroke");
        break;
      case "out":
        if (b) this.world.floatText(b.x, b.y, "Out! +1", "#ff6b6b");
        if (mine) this.feed("Out of bounds! +1 stroke");
        break;
      case "sunk": {
        const label = scoreName(ev.strokes, ev.par);
        if (ev.hio) {
          sfx.holeInOne();
          this.world.shake(0.4);
          this.banner(`${mine ? "HOLE IN ONE!!" : `${name}: HOLE IN ONE!`}`, "g-banner-gold", 2600);
          this.feed(`⛳ <b style="color:${this.colorOf(id)}">${name}</b> got a HOLE IN ONE!`);
        } else {
          sfx.sunk(pan);
          if (mine) this.banner(label, ev.strokes < ev.par ? "g-banner-gold" : "", 1800);
          this.feed(`⛳ <b style="color:${this.colorOf(id)}">${name}</b> sank it! ${label}`);
        }
        if (b) this.world.floatText(b.x, b.y, label, "#ffd166");
        break;
      }
      case "portal":
        sfx.portal(pan);
        break;
      case "ramp":
        sfx.ramp(pan);
        break;
      case "lip": {
        const t = performance.now();
        if (t - (this.lipAt.get(id) ?? 0) > 300) {
          this.lipAt.set(id, t);
          sfx.lip();
          if (mine && b) this.world.floatText(b.x, b.y, "Lip out!", "#ff9f1c");
        }
        break;
      }
      case "box": {
        const pu = POWERUPS[ev.pu];
        if (mine) {
          sfx.pickup();
          if (pu) this.feed(`You got ${pu.icon} <b>${pu.name}</b>! Tap the button or press Space`);
        } else if (pu) {
          this.feed(`<b style="color:${this.colorOf(id)}">${name}</b> picked up ${pu.icon} ${pu.name}`, true);
        }
        break;
      }
      case "use": {
        const pu = POWERUPS[ev.pu];
        sfx.use(!!ev.troll);
        if (ev.pu === "freeze") sfx.freeze();
        if (ev.pu === "shockwave") {
          sfx.boom(pan);
          this.world.shake(0.35);
        }
        if (ev.pu === "earthquake") this.world.shake(0.8);
        if (pu) {
          this.feed(`<b style="color:${this.colorOf(id)}">${name}</b> used ${pu.icon} <b>${pu.name}</b>!`, false, !!ev.troll && !mine);
          if (ev.troll && !mine) this.banner(`${pu.icon} ${pu.name.toUpperCase()}!`, "g-banner-troll", 1300);
        }
        break;
      }
      case "swap": {
        const other = esc(this.nameOf(ev.with));
        this.feed(`🔄 <b style="color:${this.colorOf(id)}">${name}</b> swapped places with <b style="color:${this.colorOf(ev.with)}">${other}</b>!`, false, ev.with === this.myId);
        if (ev.with === this.myId) this.banner("🔄 SWAPPED!", "g-banner-troll", 1400);
        break;
      }
      case "mine":
        sfx.boom(pan);
        this.world.shake(0.5);
        this.feed(`💥 <b style="color:${this.colorOf(id)}">${name}</b> hit a mine!`);
        break;
      case "dnf":
        this.feed(`<b style="color:${this.colorOf(id)}">${name}</b> ran out of strokes 😵`);
        break;
    }
  }

  private onEmote(id: number, e: number) {
    const text = EMOTES[e] ?? "👋";
    sfx.emote();
    const layer = this.els.bubbles;
    if (!layer) return;
    for (const b of this.bubbles.filter((b) => b.id === id)) b.until = 0;
    const el = document.createElement("div");
    el.className = "g-bubble" + (text.length <= 2 ? " g-bubble-emoji" : "");
    el.textContent = text;
    el.style.borderColor = this.colorOf(id);
    layer.appendChild(el);
    this.bubbles.push({ id, el, until: performance.now() + 2500 });
  }

  // ------------------------------------------------------------ input

  private canAim() {
    if (!this.active || !this.hole || this.ended) return false;
    if (this.room && this.room.phase !== "playing") return false;
    const b = this.balls.get(this.myId);
    if (!b || b.flags & 7) return false;
    if (this.renderT < this.hole.intro) return false;
    const m = this.me();
    if (m && (m.d || m.f)) return false;
    if (this.fx("frozen") > 0) return false;
    return true;
  }

  private onDown(e: PointerEvent) {
    if (this.drag || !this.active) return;
    if (e.button !== 0 && e.pointerType === "mouse") return;
    const target = e.target as HTMLElement | null;
    if (target && target.closest && target.closest(".g-ctl, button, input, select, textarea, a, .overlay, .modal, .panel, .screen")) return;
    unlockAudio();
    if (!this.canAim()) return;
    const g0 = this.world.groundAt(e.clientX, e.clientY);
    if (!g0) return;
    e.preventDefault();
    this.drag = { pid: e.pointerId, sx: e.clientX, sy: e.clientY, g0, a: 0, p: 0 };
    this.els.closeEmotes?.click();
    this.hud.classList.add("g-dragging");
  }

  private onMove(e: PointerEvent) {
    const d = this.drag;
    if (!d || e.pointerId !== d.pid) return;
    e.preventDefault();
    if (!this.canAim()) return this.cancelDrag();
    const g1 = this.world.groundAt(e.clientX, e.clientY);
    const px = Math.hypot(e.clientX - d.sx, e.clientY - d.sy);
    d.p = Math.max(0, Math.min(1, px / (Math.min(innerWidth, innerHeight) * 0.38)));
    if (g1) {
      const dx = g1.x - d.g0.x;
      const dy = g1.y - d.g0.y;
      if (Math.hypot(dx, dy) > 1e-4) d.a = Math.atan2(-dy, -dx);
    }
    const now = performance.now();
    if (now - this.lastAimSent > 100 && d.p > 0.02) {
      this.lastAimSent = now;
      this.net.send({ t: "aim", a: d.a, p: d.p });
    }
  }

  private onUp(e: PointerEvent) {
    const d = this.drag;
    if (!d || e.pointerId !== d.pid) return;
    this.drag = null;
    this.hud.classList.remove("g-dragging");
    if (d.p > 0.06 && this.canAim()) {
      this.net.send({ t: "shot", a: d.a, p: d.p });
      sfx.putt(d.p, this.pan(this.myId));
    }
  }

  private cancelDrag() {
    if (!this.drag) return;
    this.drag = null;
    this.hud.classList.remove("g-dragging");
  }

  private onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable)) return;
    if (e.key === "Escape") return this.cancelDrag();
    if (e.key === "m" || e.key === "M") {
      store.muted = !store.muted;
      store.save();
      this.feed(store.muted ? "🔇 Sound off" : "🔊 Sound on");
      this.scoreKey = "";
      return;
    }
    if (!this.active || this.ended) return;
    if (e.key === " " || e.key === "f" || e.key === "F") {
      e.preventDefault();
      this.usePowerup();
      return;
    }
    const n = parseInt(e.key, 10);
    if (n >= 1 && n <= 9) this.net.send({ t: "emote", e: n - 1 });
  }

  private usePowerup() {
    const m = this.me();
    if (!m || !m.h || m.d) return;
    unlockAudio();
    this.net.send({ t: "use" });
  }

  // ------------------------------------------------------------ HUD

  private clearHud() {
    this.hud.innerHTML = "";
    this.hud.classList.remove("g-ended", "g-dragging", "g-drunk");
    this.els = {};
    this.bubbles = [];
    this.splats = [];
    this.inkWas = 0;
    this.lastHudText = "";
    this.scoreKey = "";
    clearTimeout(this.bannerTimer);
  }

  private buildHud() {
    this.clearHud();
    const h = this.hole!;
    const muts = h.mutators
      .map((m) => MUTATORS[m])
      .filter(Boolean)
      .map((m) => `<span class="g-chip">${m.icon} ${m.name}</span>`)
      .join("");
    const wind = h.rules.wind[0] !== 0 || h.rules.wind[1] !== 0;
    this.hud.innerHTML = `
      <div class="g-fog"></div>
      <div class="g-frost"></div>
      <div class="g-ink"></div>
      <div class="g-bubbles"></div>
      <div class="g-top">
        <div class="g-bar">
          <div class="g-hole"><span class="g-holeno">Hole ${h.idx + 1}<small>/${h.total}</small></span><span class="g-holename">${esc(h.map.name)}</span></div>
          <div class="g-stat"><small>PAR</small><b>${h.map.par}</b></div>
          <div class="g-stat g-strokes"><small>STROKES</small><b>0</b></div>
          <div class="g-stat g-timer"><small>TIME</small><b>-:--</b></div>
        </div>
        <div class="g-chips">${muts}${wind ? `<span class="g-chip g-wind">🌬️ <i class="g-arrow">➤</i></span>` : ""}<span class="g-chip g-myfx"></span></div>
        <div class="g-feed"></div>
      </div>
      <div class="g-score g-ctl"></div>
      <div class="g-banner"></div>
      <div class="g-pill">Waiting for the others… 👀</div>
      <div class="g-power"><div class="g-power-fill"></div><span>0%</span></div>
      <div class="g-bottom">
        <div class="g-emote-wrap g-ctl">
          <div class="g-emotes">${EMOTES.map((e, i) => `<button data-e="${i}" class="${e.length <= 2 ? "g-em-emoji" : ""}">${esc(e)}</button>`).join("")}</div>
          <button class="g-emote-btn" title="Emotes (1-9)">😄</button>
        </div>
        <div class="g-hint">Drag back anywhere to aim · release to shoot</div>
        <div class="g-pu-wrap g-ctl">
          <div class="g-next"></div>
          <button class="g-pu" disabled title="Use powerup (Space)"><span class="g-pu-icon">?</span><span class="g-pu-name">No powerup</span></button>
        </div>
      </div>`;
    const q = (s: string) => this.hud.querySelector(s) as HTMLElement;
    this.els = {
      fog: q(".g-fog"), frost: q(".g-frost"), ink: q(".g-ink"), bubbles: q(".g-bubbles"),
      strokes: q(".g-strokes b"), strokesBox: q(".g-strokes"), timer: q(".g-timer b"), timerBox: q(".g-timer"),
      feed: q(".g-feed"), score: q(".g-score"), banner: q(".g-banner"), pill: q(".g-pill"),
      power: q(".g-power"), powerFill: q(".g-power-fill"), powerText: q(".g-power span"),
      emotes: q(".g-emotes"), emoteBtn: q(".g-emote-btn"), pu: q(".g-pu"), puIcon: q(".g-pu-icon"), puName: q(".g-pu-name"),
      next: q(".g-next"), myfx: q(".g-myfx"), hint: q(".g-hint"),
    };
    const arrow = this.hud.querySelector(".g-arrow") as HTMLElement | null;
    if (arrow) this.els.arrow = arrow;
    this.els.emoteBtn.addEventListener("click", () => {
      unlockAudio();
      this.els.emotes.classList.toggle("open");
    });
    const close = document.createElement("span");
    close.addEventListener("click", () => this.els.emotes?.classList.remove("open"));
    this.els.closeEmotes = close;
    this.els.emotes.addEventListener("click", (e) => {
      const b = (e.target as HTMLElement).closest("button") as HTMLElement | null;
      if (!b) return;
      this.net.send({ t: "emote", e: Number(b.dataset.e) });
      this.els.emotes.classList.remove("open");
    });
    this.els.pu.addEventListener("click", () => this.usePowerup());
    this.els.fog.style.display = h.mutators.includes("fog") ? "block" : "none";
    this.hud.classList.toggle("g-night", h.mutators.includes("night"));
  }

  private showIntro() {
    const h = this.hole!;
    const muts = h.mutators.map((m) => MUTATORS[m]).filter(Boolean).map((m) => `<span>${m.icon} ${m.name}</span>`).join("");
    this.banner(
      `<div class="g-intro-hole">HOLE ${h.idx + 1}</div><div class="g-intro-name">${esc(h.map.name)}</div>
       <div class="g-intro-par">PAR ${h.map.par} · ${THEME_NAMES[h.map.theme] ?? h.map.theme}</div>
       ${muts ? `<div class="g-intro-muts">${muts}</div>` : ""}`,
      "g-banner-intro",
      Math.max(600, (h.intro - h.now) * 1000 - 100),
    );
  }

  private banner(html: string, cls = "", ms = 1600) {
    const el = this.els.banner;
    if (!el) return;
    clearTimeout(this.bannerTimer);
    el.className = `g-banner show ${cls}`;
    el.innerHTML = html;
    this.bannerTimer = window.setTimeout(() => {
      el.className = "g-banner";
    }, ms);
  }

  private feed(html: string, quiet = false, hot = false) {
    const f = this.els.feed;
    if (!f) return;
    const el = document.createElement("div");
    el.className = "g-feed-item" + (quiet ? " quiet" : "") + (hot ? " hot" : "");
    el.innerHTML = html;
    f.prepend(el);
    while (f.children.length > 4) f.lastElementChild?.remove();
    setTimeout(() => el.classList.add("out"), 3400);
    setTimeout(() => el.remove(), 4000);
  }

  private updateHud(t: number) {
    const h = this.hole;
    if (!h || !this.els.timer) return;
    const m = this.me();
    const myBall = this.balls.get(this.myId);
    const spectator = !h.balls.some((b) => b[0] === this.myId);

    // GO!
    if (!this.wentGo && t >= h.intro) {
      this.wentGo = true;
      sfx.tick();
      if (!spectator) this.banner("GO!", "g-banner-go", 700);
    }

    // top bar
    const strokes = m?.s ?? 0;
    const remaining = this.deadline - t;
    const text = `${strokes}|${fmtTime(remaining)}|${remaining < 10}`;
    if (text !== this.lastHudText) {
      this.lastHudText = text;
      this.els.strokes.textContent = String(strokes);
      this.els.strokesBox.classList.toggle("over", strokes > h.map.par);
      this.els.timer.textContent = fmtTime(remaining);
      this.els.timerBox.classList.toggle("urgent", remaining < 10 && !this.ended);
    }

    // scoreboard
    this.renderScore();

    // my powerup and effects
    const held = m?.h ? POWERUPS[m.h] : null;
    const puKey = `${m?.h ?? ""}|${m?.d}`;
    if (this.els.pu.dataset.k !== puKey) {
      this.els.pu.dataset.k = puKey;
      (this.els.pu as HTMLButtonElement).disabled = !held || !!m?.d;
      this.els.pu.classList.toggle("has", !!held && !m?.d);
      this.els.pu.classList.toggle("troll", !!held?.troll);
      this.els.puIcon.textContent = held ? held.icon : "?";
      this.els.puName.textContent = held ? held.name : "No powerup";
      this.els.pu.title = held ? `${held.name}: ${held.desc} (Space)` : "Roll over a ? box to get a powerup";
    }
    const n = m?.n;
    const next = n ? [n.rocket && "🚀", n.ghost && "👻", n.magnet && "🧲"].filter(Boolean).join(" ") : "";
    const nextHtml = next ? `Next shot: ${next}` : "";
    if (this.els.next.innerHTML !== nextHtml) this.els.next.innerHTML = nextHtml;

    const fxList: [keyof PStatus["fx"], string][] = [
      ["frozen", "🧊"], ["ice", "⛸️"], ["drunk", "🥴"], ["ink", "🐙"], ["tiny", "🤏"], ["bigCup", "🕳️"], ["bigBall", "🏐"], ["guide", "🔮"],
    ];
    const myfx = fxList.map(([k, i]) => [i, this.fx(k)] as const).filter(([, v]) => v > 0).map(([i, v]) => `${i} ${Math.ceil(v)}s`).join("  ");
    if (this.els.myfx.textContent !== myfx) {
      this.els.myfx.textContent = myfx;
      this.els.myfx.style.display = myfx ? "" : "none";
    }

    // frozen
    const frozen = this.fx("frozen");
    this.els.frost.style.opacity = frozen > 0 ? String(Math.min(1, frozen)) : "0";

    // ink splats
    const ink = this.fx("ink");
    if (ink > 0 && this.inkWas <= 0) this.makeInk();
    this.inkWas = ink;
    if (this.splats.length) {
      const o = Math.min(1, ink / 2);
      this.els.ink.style.opacity = String(o);
      if (ink <= 0) {
        this.els.ink.innerHTML = "";
        this.splats = [];
      }
    }

    // drunk
    const drunk = this.fx("drunk") > 0;
    if (drunk !== this.drunkOn) {
      this.drunkOn = drunk;
      this.world.setDrunk(drunk);
      this.hud.classList.toggle("g-drunk", drunk);
    }

    // fog
    if (h.mutators.includes("fog") && myBall && !spectator) {
      const s = this.world.toScreen(myBall.x, myBall.y, 0);
      const s2 = this.world.toScreen(myBall.x + 3.2, myBall.y, 0);
      const r = Math.max(90, Math.hypot(s2.x - s.x, s2.y - s.y));
      // you see around your own ball; the rest of the course stays faintly visible
      this.els.fog.style.background = `radial-gradient(circle at ${s.x}px ${s.y}px, rgba(200,210,225,0) ${r * 0.7}px, rgba(190,200,215,0.6) ${r * 1.3}px, rgba(180,190,205,0.86) ${r * 2.2}px)`;
    }

    // wind arrow
    if (this.els.arrow && performance.now() > this.windCheck) {
      this.windCheck = performance.now() + 1000;
      const cx = h.map.w / 2, cy = h.map.h / 2;
      const a = this.world.toScreen(cx, cy, 0);
      const b = this.world.toScreen(cx + h.rules.wind[0] * 3, cy + h.rules.wind[1] * 3, 0);
      this.windScreen = { x: b.x - a.x, y: b.y - a.y };
      const ang = Math.atan2(this.windScreen.y, this.windScreen.x);
      this.els.arrow.style.transform = `rotate(${ang}rad)`;
    }

    // waiting pill + hint
    const done = !!m && (m.d || m.f);
    this.els.pill.style.display = !this.ended && (done || spectator) && t >= h.intro ? "" : "none";
    this.els.pill.textContent = spectator ? "Spectating 👀" : "Waiting for the others… 👀";
    this.els.hint.style.opacity = !this.ended && !done && !spectator && strokes === 0 && t >= h.intro && !this.drag ? "1" : "0";

    // power meter
    const d = this.drag;
    if (d && myBall) {
      const s = this.world.toScreen(myBall.x, myBall.y, myBall.z);
      const pct = Math.round(d.p * 100);
      this.els.power.style.display = "flex";
      this.els.power.style.transform = `translate(${s.x + 34}px, ${s.y - 50}px)`;
      this.els.powerFill.style.height = `${pct}%`;
      this.els.powerFill.style.background = `hsl(${120 - d.p * 120}, 85%, 55%)`;
      this.els.powerText.textContent = `${pct}%`;
    } else if (this.els.power.style.display !== "none") {
      this.els.power.style.display = "none";
    }

    // emote bubbles follow the balls
    const nowMs = performance.now();
    this.bubbles = this.bubbles.filter((b) => {
      if (nowMs > b.until) {
        b.el.remove();
        return false;
      }
      const ball = this.balls.get(b.id);
      if (!ball) {
        b.el.style.display = "none";
        return true;
      }
      const s = this.world.toScreen(ball.x, ball.y, ball.z + 0.45);
      b.el.style.display = s.on ? "" : "none";
      b.el.style.transform = `translate(${s.x}px, ${s.y}px) translate(-50%, -100%)`;
      b.el.style.opacity = String(Math.min(1, (b.until - nowMs) / 300));
      return true;
    });
  }

  private makeInk() {
    const el = this.els.ink;
    el.innerHTML = "";
    this.splats = [];
    const colors = ["#120a2a", "#1b1035", "#0c0618"];
    for (let i = 0; i < 7; i++) {
      const s = document.createElement("div");
      s.className = "g-splat";
      const size = 140 + Math.random() * 240;
      s.style.width = s.style.height = `${size}px`;
      s.style.left = `${10 + Math.random() * 80}%`;
      s.style.top = `${15 + Math.random() * 70}%`;
      const c = colors[i % colors.length];
      s.style.background = `radial-gradient(circle at ${40 + Math.random() * 20}% ${40 + Math.random() * 20}%, ${c} 0 55%, transparent 56%),
        radial-gradient(circle at 15% 20%, ${c} 0 18%, transparent 19%), radial-gradient(circle at 85% 75%, ${c} 0 14%, transparent 15%),
        radial-gradient(circle at 80% 15%, ${c} 0 10%, transparent 11%)`;
      s.style.transform = `translate(-50%, -50%) rotate(${Math.random() * 360}deg)`;
      el.appendChild(s);
      this.splats.push({ el: s });
    }
  }

  private renderScore() {
    const ps = this.players().filter((p) => !p.spectator);
    const st = this.status;
    const key = JSON.stringify([ps.map((p) => [p.id, p.total, p.online, p.name]), st?.p, store.muted]);
    if (key === this.scoreKey) return;
    this.scoreKey = key;
    const sorted = [...ps].sort((a, b) => b.total - a.total);
    const fxIcons = (s: PStatus | undefined) => {
      if (!s) return "";
      const f = s.fx;
      return [f.frozen > 0 && "🧊", f.ice > 0 && "⛸️", f.drunk > 0 && "🥴", f.ink > 0 && "🐙", f.tiny > 0 && "🤏", f.bigCup > 0 && "🕳️", f.bigBall > 0 && "🏐"]
        .filter(Boolean)
        .join("");
    };
    this.els.score.innerHTML = sorted
      .map((p) => {
        const s = st?.p.find((q) => q.id === p.id);
        const state = s?.f ? `<i class="dnf">✗</i>` : s?.d ? `<i class="done">✓</i>` : "";
        const held = s?.h && POWERUPS[s.h] ? `<span class="g-held" title="${POWERUPS[s.h].name}">${POWERUPS[s.h].icon}</span>` : "";
        return `<div class="g-row${p.id === this.myId ? " me" : ""}${p.online ? "" : " off"}">
          <span class="g-dot" style="background:${p.color}"></span>
          <span class="g-name">${esc(p.name)}${p.bot ? " 🤖" : ""}</span>
          <span class="g-fx">${fxIcons(s)}${held}</span>
          <span class="g-hs">${s ? s.s : "–"}${state}</span>
          <span class="g-tot">${p.total}</span>
        </div>`;
      })
      .join("");
  }
}
