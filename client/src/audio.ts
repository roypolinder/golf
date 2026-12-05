// All sounds are synthesized with WebAudio: nothing to download, instant to play.

import { store } from "./api";

let ctx: AudioContext | null = null;
let master: GainNode | null = null;
let noiseBuf: AudioBuffer | null = null;

function ac() {
  if (!ctx) {
    ctx = new AudioContext();
    master = ctx.createGain();
    master.gain.value = 0.55;
    master.connect(ctx.destination);
    noiseBuf = ctx.createBuffer(1, ctx.sampleRate, ctx.sampleRate);
    const d = noiseBuf.getChannelData(0);
    for (let i = 0; i < d.length; i++) d[i] = Math.random() * 2 - 1;
  }
  if (ctx.state === "suspended") ctx.resume();
  return ctx;
}

export function unlockAudio() {
  ac();
}

function out(vol: number, pan = 0) {
  const c = ac();
  const g = c.createGain();
  g.gain.value = vol;
  if (pan !== 0 && c.createStereoPanner) {
    const p = c.createStereoPanner();
    p.pan.value = Math.max(-1, Math.min(1, pan));
    g.connect(p).connect(master!);
  } else g.connect(master!);
  return g;
}

function tone(freq: number, dur: number, type: OscillatorType, vol: number, slideTo?: number, delay = 0, pan = 0) {
  if (store.muted) return;
  const c = ac();
  const t = c.currentTime + delay;
  const o = c.createOscillator();
  o.type = type;
  o.frequency.setValueAtTime(freq, t);
  if (slideTo) o.frequency.exponentialRampToValueAtTime(slideTo, t + dur);
  const g = out(0, pan);
  g.gain.setValueAtTime(0, t);
  g.gain.linearRampToValueAtTime(vol, t + 0.005);
  g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
  o.connect(g);
  o.start(t);
  o.stop(t + dur + 0.02);
}

function noise(dur: number, vol: number, filter: BiquadFilterType, freq: number, freqTo?: number, delay = 0, q = 1, pan = 0) {
  if (store.muted) return;
  const c = ac();
  const t = c.currentTime + delay;
  const s = c.createBufferSource();
  s.buffer = noiseBuf;
  const f = c.createBiquadFilter();
  f.type = filter;
  f.Q.value = q;
  f.frequency.setValueAtTime(freq, t);
  if (freqTo) f.frequency.exponentialRampToValueAtTime(freqTo, t + dur);
  const g = out(0, pan);
  g.gain.setValueAtTime(vol, t);
  g.gain.exponentialRampToValueAtTime(0.0001, t + dur);
  s.connect(f).connect(g);
  s.start(t, Math.random() * 0.5);
  s.stop(t + dur + 0.02);
}

export const sfx = {
  putt(power: number, pan = 0) {
    noise(0.06, 0.5 + power * 0.4, "bandpass", 2200 + power * 1500, undefined, 0, 2, pan);
    tone(900 + power * 400, 0.05, "triangle", 0.25, 400, 0, pan);
  },
  wall(s: number, pan = 0) {
    const v = Math.min(0.5, s / 14);
    tone(240 + Math.random() * 40, 0.09, "triangle", v, 120, 0, pan);
    noise(0.04, v * 0.6, "lowpass", 1200, undefined, 0, 1, pan);
  },
  clack(s: number, pan = 0) {
    const v = Math.min(0.6, s / 8);
    tone(2400, 0.04, "sine", v, 1800, 0, pan);
    noise(0.03, v * 0.6, "highpass", 3000, undefined, 0, 1, pan);
  },
  splash(pan = 0) {
    noise(0.5, 0.45, "lowpass", 3000, 300, 0, 1, pan);
    tone(300, 0.25, "sine", 0.15, 90, 0.02, pan);
  },
  sunk(pan = 0) {
    for (let i = 0; i < 4; i++) tone(1800 - i * 250, 0.05, "square", 0.08, undefined, i * 0.05, pan);
    [523, 659, 784, 1047].forEach((f, i) => tone(f, 0.25, "triangle", 0.18, undefined, 0.22 + i * 0.07));
  },
  holeInOne() {
    [523, 659, 784, 1047, 784, 1047, 1319].forEach((f, i) => tone(f, 0.3, "square", 0.12, undefined, i * 0.09));
    noise(1.2, 0.15, "highpass", 6000, 9000, 0.1);
  },
  bump(pan = 0) {
    tone(520, 0.22, "sine", 0.35, 140, 0, pan);
    tone(900, 0.1, "triangle", 0.15, 300, 0, pan);
  },
  ramp(pan = 0) {
    noise(0.35, 0.25, "bandpass", 500, 2500, 0, 3, pan);
  },
  portal(pan = 0) {
    tone(200, 0.3, "sawtooth", 0.12, 1600, 0, pan);
    tone(1600, 0.3, "sine", 0.12, 200, 0.1, pan);
  },
  pickup() {
    [660, 880, 1100, 1320].forEach((f, i) => tone(f, 0.12, "square", 0.1, undefined, i * 0.045));
  },
  use(troll: boolean) {
    if (troll) {
      tone(400, 0.25, "sawtooth", 0.14, 140);
      tone(300, 0.35, "sawtooth", 0.12, 90, 0.18);
    } else {
      [440, 660, 990].forEach((f, i) => tone(f, 0.16, "triangle", 0.15, undefined, i * 0.05));
    }
  },
  freeze() {
    for (let i = 0; i < 8; i++) tone(2000 + Math.random() * 2500, 0.18, "sine", 0.05, undefined, i * 0.03);
  },
  boom(pan = 0) {
    noise(0.8, 0.7, "lowpass", 900, 60, 0, 1, pan);
    tone(120, 0.5, "sine", 0.4, 40, 0, pan);
  },
  lip() {
    tone(1400, 0.04, "square", 0.06, 900);
  },
  tick() {
    tone(1200, 0.04, "square", 0.08);
  },
  click() {
    tone(700, 0.03, "triangle", 0.1);
  },
  emote() {
    tone(880, 0.07, "sine", 0.12, 1320);
  },
  fanfare() {
    [392, 523, 659, 784, 659, 784, 1047].forEach((f, i) => tone(f, 0.35, "triangle", 0.15, undefined, i * 0.12));
  },
  sad() {
    [392, 370, 349, 330].forEach((f, i) => tone(f, 0.4, "sawtooth", 0.08, undefined, i * 0.25));
  },
};
