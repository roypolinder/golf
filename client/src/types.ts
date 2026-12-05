// Protocol types and shared game data (mirrors the Rust server).

export type Settings = { holes: number; powerups: "off" | "normal" | "chaos"; mutators: "off" | "some" | "always"; theme: string };

export type RoomPlayer = {
  id: number; name: string; color: string; skin: string; trail: string;
  bot: number | null; level: number; online: boolean; spectator: boolean; total: number; user: boolean;
};

export type Tournament = {
  id: number; code: string; name: string; owner_id: number; owner: string; rounds: number; rounds_played: number;
  elimination: boolean; settings: Settings; status: string; winner_id: number | null; created: number;
  players: { user_id: number; name: string; color: string; points: number; wins: number; strokes: number; eliminated_round: number | null }[];
};

export type RoomState = {
  t: "room"; code: string; host: number; phase: "lobby" | "loading" | "playing" | "results" | "final";
  settings: Settings; holeIdx: number; draining: boolean; tournament: Tournament | null; players: RoomPlayer[];
};

export type Ent =
  | { k: "windmill"; x: number; y: number; len: number; arms: number; w: number; ph: number }
  | { k: "slider"; ax: number; ay: number; bx: number; by: number; len: number; ang: number; period: number; ph: number }
  | { k: "bumper"; x: number; y: number; r: number }
  | { k: "pillar"; x: number; y: number; r: number }
  | { k: "portal"; ax: number; ay: number; bx: number; by: number };

export type MapData = {
  w: number; h: number; cells: number[]; walls: [number, number, number, number][]; ents: Ent[];
  boxes: [number, number][]; tee: [number, number]; cup: [number, number];
  cup_path: { ax: number; ay: number; bx: number; by: number; period: number } | null;
  par: number; name: string; theme: string; seed: number; tee_dir: number;
};

export type HoleMsg = {
  t: "hole"; idx: number; total: number; map: MapData; mutators: string[];
  rules: { gravity: number; wind: [number, number]; cupR: number; iceAll: boolean };
  balls: [number, number, number, number][]; intro: number; deadline: number; now: number; maxStrokes: number;
};

export type Fx = { frozen: number; ice: number; drunk: number; ink: number; tiny: number; bigCup: number; bigBall: number; guide: number };
export type PStatus = { id: number; s: number; d: boolean; f: boolean; h: string | null; n: { rocket: boolean; ghost: boolean; magnet: boolean }; fx: Fx };
export type StatusMsg = { t: "st"; p: PStatus[]; boxes: boolean[]; mines: [number, number, number, number][]; deadline: number };

export type GameEvent = { k: string; id: number; [key: string]: any };
export type SnapMsg = { t: "s"; now: number; b: [number, number, number, number, number, number][]; a: [number, number, number][]; ev: GameEvent[] };

export type HoleEndMsg = {
  t: "holeEnd"; idx: number; par: number; last: boolean; nextIn: number;
  rows: { id: number; strokes: number; points: number; rank: number | null; dnf: boolean; bonus: string[] }[];
  totals: { id: number; total: number }[];
};

export type Standing = {
  id: number; name: string; color: string; skin: string; place: number; total: number; strokes: number; hio: number; xp: number;
  bot: boolean; user: boolean; perHole: { strokes: number; points: number; par: number; dnf: boolean }[];
};
export type FinalMsg = { t: "final"; standings: Standing[]; course: { name: string; par: number; theme: string }[] };

export type User = { id: number; username: string; color: string; skin: string; trail: string; xp: number; level: number; nextLevelXp: number; levelXp: number };

// Cell encoding: kind | shape << 4 | dir << 7
export const VOID = 0, GRASS = 1, SAND = 2, ICE = 3, WATER = 4, BOOST = 5, SLOPE = 6, RAMP = 7, MUD = 8;
export const cellKind = (c: number) => c & 15;
export const cellShape = (c: number) => (c >> 4) & 7;
export const cellDir = (c: number) => (c >> 7) & 3;
export const DIRS: [number, number][] = [[0, -1], [1, 0], [0, 1], [-1, 0]];

export const BALL_R = 0.13;
export const MAX_SHOT = 13;

export const SKINS: { id: string; name: string; level: number }[] = [
  { id: "solid", name: "Classic", level: 1 }, { id: "stripe", name: "Stripe", level: 1 }, { id: "dots", name: "Dots", level: 2 },
  { id: "star", name: "Star", level: 3 }, { id: "eight", name: "Eight", level: 4 }, { id: "swirl", name: "Swirl", level: 5 },
  { id: "galaxy", name: "Galaxy", level: 7 }, { id: "gold", name: "Gold", level: 10 }, { id: "rainbow", name: "Rainbow", level: 12 },
  { id: "diamond", name: "Diamond", level: 15 },
];
export const TRAILS: { id: string; name: string; level: number }[] = [
  { id: "none", name: "None", level: 1 }, { id: "sparkle", name: "Sparkle", level: 1 }, { id: "fire", name: "Fire", level: 3 },
  { id: "bubbles", name: "Bubbles", level: 4 }, { id: "hearts", name: "Hearts", level: 6 }, { id: "rainbow", name: "Rainbow", level: 8 },
  { id: "lightning", name: "Lightning", level: 10 }, { id: "stars", name: "Stars", level: 12 }, { id: "money", name: "Money", level: 15 },
];
export const COLORS = ["#ff4d6d", "#ff9f1c", "#ffd166", "#06d6a0", "#2ec4b6", "#118ab2", "#4361ee", "#8338ec", "#f72585", "#ffffff", "#adb5bd", "#3a3a3a"];

export const POWERUPS: Record<string, { name: string; icon: string; desc: string; troll: boolean }> = {
  rocket: { name: "Rocket", icon: "🚀", desc: "Next shot: 60% more power, sand can't stop you", troll: false },
  ghost: { name: "Ghost", icon: "👻", desc: "Next shot passes through obstacles, balls and water", troll: false },
  magnet: { name: "Magnet", icon: "🧲", desc: "Next shot: the cup pulls your ball in from far away", troll: false },
  mulligan: { name: "Mulligan", icon: "↩️", desc: "Undo your last shot, stroke refunded", troll: false },
  big_cup: { name: "Big Cup", icon: "🕳️", desc: "Your cup is huge for 20s", troll: false },
  crystal_ball: { name: "Crystal Ball", icon: "🔮", desc: "See the exact path of your shot for 25s", troll: false },
  freeze: { name: "Freeze", icon: "🧊", desc: "Everyone else is frozen solid for 5s", troll: true },
  ice_age: { name: "Ice Age", icon: "⛸️", desc: "The course turns to ice for everyone else (10s)", troll: true },
  drunk: { name: "Wobble", icon: "🥴", desc: "Everyone else's aim goes wobbly for 12s", troll: true },
  ink: { name: "Ink", icon: "🐙", desc: "Splat ink on everyone else's screen", troll: true },
  shockwave: { name: "Shockwave", icon: "💥", desc: "Blast every nearby ball away", troll: true },
  swap: { name: "Swap", icon: "🔄", desc: "Trade places with whoever is closest to the cup", troll: true },
  mine: { name: "Mine", icon: "💣", desc: "Drop a mine where your ball is", troll: true },
  tiny_cup: { name: "Tiny Cup", icon: "🤏", desc: "Shrink everyone else's cup for 15s", troll: true },
  big_ball: { name: "Beach Ball", icon: "🏐", desc: "Everyone else's ball gets huge for 12s", troll: true },
  earthquake: { name: "Earthquake", icon: "🌋", desc: "Shake every ball on the course", troll: true },
};

export const MUTATORS: Record<string, { name: string; icon: string }> = {
  low_gravity: { name: "Low Gravity", icon: "🪐" }, ice_rink: { name: "Ice Rink", icon: "⛸️" }, big_balls: { name: "Big Balls", icon: "🏐" },
  moving_cup: { name: "Moving Cup", icon: "🏃" }, frenzy: { name: "Powerup Frenzy", icon: "🎁" }, bumper_cars: { name: "Bumper Cars", icon: "🚗" },
  fog: { name: "Fog", icon: "🌫️" }, wind: { name: "Wind", icon: "🌬️" }, night: { name: "Night Golf", icon: "🌙" }, mega_cup: { name: "Mega Cup", icon: "🕳️" },
};

export const EMOTES = ["😂", "🔥", "😡", "👋", "GG", "Nice shot!", "Unlucky", "Ha!", "😱", "🫡", "💀", "🐐"];

export const THEME_NAMES: Record<string, string> = {
  mix: "Mix", meadow: "Meadow", desert: "Desert", snow: "Snow", volcano: "Volcano", candy: "Candy", space: "Space",
};

export function levelOf(xp: number) {
  return Math.floor(Math.sqrt(Math.max(0, xp) / 50)) + 1;
}
