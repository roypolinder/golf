// The 3D view: course, obstacles, balls, particles, camera. Map coordinates (x right, y down)
// become world X = x - w/2, Z = y - h/2, with Y up. One cell = one unit.

import * as THREE from "three";
import type { Ent, GameEvent, HoleMsg, MapData, RoomPlayer, StatusMsg } from "../types";
import { BOOST, DIRS, ICE, MUD, RAMP, SAND, SLOPE, VOID, WATER, cellDir, cellKind, cellShape } from "../types";
import { ballCanvas } from "./skins";

export type BallView = { id: number; x: number; y: number; z: number; flags: number; r: number };

// ---------------------------------------------------------------- palettes

type Palette = {
  grassA: number; grassB: number; sand: number; ice: number; mud: number; water: [number, number]; waterGlow: number;
  wall: number; wallTop: number; ground: number; skyTop: number; skyBottom: number; deco: string; flag: number; ramp: number;
};

const PALETTES: Record<string, Palette> = {
  meadow: { grassA: 0x5cc85a, grassB: 0x4fb84f, sand: 0xf2d38b, ice: 0xbfeaff, mud: 0x7a5232, water: [0x2a9df4, 0x7fd3ff], waterGlow: 0,
    wall: 0xb5683a, wallTop: 0xe9a66b, ground: 0x3f8f3f, skyTop: 0x5fb6ff, skyBottom: 0xd8f1ff, deco: "trees", flag: 0xff3b3b, ramp: 0xd99a5b },
  desert: { grassA: 0x9fc95a, grassB: 0x8fbb4d, sand: 0xf3c77a, ice: 0xbfeaff, mud: 0x8a5a33, water: [0x1fb6c9, 0x8ff0f5], waterGlow: 0,
    wall: 0xc9824a, wallTop: 0xf0b57a, ground: 0xe0b06a, skyTop: 0xffb36b, skyBottom: 0xfff0cf, deco: "cactus", flag: 0x2b7bff, ramp: 0xc98b4f },
  snow: { grassA: 0x8fd6a0, grassB: 0x7cc993, sand: 0xe8dcc0, ice: 0xc9f1ff, mud: 0x6d5a4a, water: [0x3b8fd9, 0xa9e0ff], waterGlow: 0,
    wall: 0x6d87a8, wallTop: 0xf4fbff, ground: 0xeaf4fb, skyTop: 0x9cc8ef, skyBottom: 0xf3f9ff, deco: "pines", flag: 0xff4d6d, ramp: 0xa8b8cc },
  volcano: { grassA: 0x6a8a4a, grassB: 0x5b7b40, sand: 0x7b6b63, ice: 0xbfeaff, mud: 0x4a3328, water: [0xff4a00, 0xffc400], waterGlow: 1,
    wall: 0x3a3030, wallTop: 0x6b5a55, ground: 0x2a2020, skyTop: 0x3a1a20, skyBottom: 0xff7b3a, deco: "rocks", flag: 0xffd000, ramp: 0x6b5a55 },
  candy: { grassA: 0xff9ecf, grassB: 0xff8ac4, sand: 0xfff0a8, ice: 0xc9f3ff, mud: 0xb06a3a, water: [0x7a3b1d, 0xb5683a], waterGlow: 0,
    wall: 0xffffff, wallTop: 0xff5fa2, ground: 0xb8f0d8, skyTop: 0xc9a6ff, skyBottom: 0xffe3f3, deco: "lollipops", flag: 0x00c2ff, ramp: 0xffd166 },
  space: { grassA: 0x4b5bd6, grassB: 0x4150c4, sand: 0xa58bd6, ice: 0x9ff3ff, mud: 0x3a2a5a, water: [0x1a0033, 0x9b30ff], waterGlow: 1,
    wall: 0x22224a, wallTop: 0x00e5ff, ground: 0x0b0820, skyTop: 0x05010f, skyBottom: 0x2a0f5c, deco: "crystals", flag: 0x00ffa3, ramp: 0x5a6ad6 },
};

const palette = (theme: string) => PALETTES[theme] ?? PALETTES.meadow;

// ---------------------------------------------------------------- helpers

function mulberry(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

function surfaceAt(map: MapData, x: number, y: number): number {
  const cx = Math.floor(x), cy = Math.floor(y);
  if (cx < 0 || cy < 0 || cx >= map.w || cy >= map.h) return VOID;
  const c = map.cells[cy * map.w + cx];
  const k = cellKind(c), s = cellShape(c);
  if (k === VOID || s === 0) return k;
  const fx = x - cx, fy = y - cy;
  const inside = s === 1 ? fx + fy >= 1 : s === 2 ? fy >= fx : s === 3 ? fx + fy <= 1 : fy <= fx;
  return inside ? k : VOID;
}

function canvasTex(w: number, h: number, draw: (c: CanvasRenderingContext2D) => void, repeat = false) {
  const cv = document.createElement("canvas");
  cv.width = w;
  cv.height = h;
  draw(cv.getContext("2d")!);
  const t = new THREE.CanvasTexture(cv);
  t.colorSpace = THREE.SRGBColorSpace;
  if (repeat) t.wrapS = t.wrapT = THREE.RepeatWrapping;
  t.anisotropy = 4;
  return t;
}

const isMobile = /Android|iPhone|iPad|Mobile/i.test(navigator.userAgent);

// ---------------------------------------------------------------- particles

const ATLAS = ["●", "✦", "❤", "◯", "⚡", "💵", "❄", "⭐", "🍃", "★"];
const T_DOT = 0, T_SPARK = 1, T_HEART = 2, T_BUBBLE = 3, T_BOLT = 4, T_MONEY = 5, T_SNOW = 6, T_STAR = 7, T_LEAF = 8;

class Particles {
  max = 2500;
  pos = new Float32Array(this.max * 3);
  vel = new Float32Array(this.max * 3);
  col = new Float32Array(this.max * 3);
  alpha = new Float32Array(this.max);
  size = new Float32Array(this.max);
  tile = new Float32Array(this.max);
  life = new Float32Array(this.max);
  maxLife = new Float32Array(this.max);
  grav = new Float32Array(this.max);
  drag = new Float32Array(this.max);
  grow = new Float32Array(this.max);
  next = 0;
  geo = new THREE.BufferGeometry();
  points: THREE.Points;
  mat: THREE.ShaderMaterial;

  constructor() {
    const atlas = canvasTex(256, 256, (c) => {
      c.textAlign = "center";
      c.textBaseline = "middle";
      ATLAS.forEach((ch, i) => {
        const x = (i % 4) * 64 + 32, y = Math.floor(i / 4) * 64 + 32;
        if (i === 0) {
          const g = c.createRadialGradient(x, y, 0, x, y, 30);
          g.addColorStop(0, "rgba(255,255,255,1)");
          g.addColorStop(0.5, "rgba(255,255,255,0.7)");
          g.addColorStop(1, "rgba(255,255,255,0)");
          c.fillStyle = g;
          c.fillRect(x - 32, y - 32, 64, 64);
        } else if (i === 3) {
          c.strokeStyle = "#fff";
          c.lineWidth = 5;
          c.beginPath();
          c.arc(x, y, 22, 0, Math.PI * 2);
          c.stroke();
          c.fillStyle = "rgba(255,255,255,0.25)";
          c.fill();
        } else {
          c.font = `${i === 5 || i === 7 || i === 8 ? 46 : 52}px system-ui, "Apple Color Emoji", "Segoe UI Emoji", sans-serif`;
          c.fillStyle = "#fff";
          c.fillText(ch, x, y + 3);
        }
      });
    });
    atlas.colorSpace = THREE.NoColorSpace;
    this.geo.setAttribute("position", new THREE.BufferAttribute(this.pos, 3).setUsage(THREE.DynamicDrawUsage));
    this.geo.setAttribute("color", new THREE.BufferAttribute(this.col, 3).setUsage(THREE.DynamicDrawUsage));
    this.geo.setAttribute("alpha", new THREE.BufferAttribute(this.alpha, 1).setUsage(THREE.DynamicDrawUsage));
    this.geo.setAttribute("psize", new THREE.BufferAttribute(this.size, 1).setUsage(THREE.DynamicDrawUsage));
    this.geo.setAttribute("tile", new THREE.BufferAttribute(this.tile, 1).setUsage(THREE.DynamicDrawUsage));
    this.mat = new THREE.ShaderMaterial({
      uniforms: { map: { value: atlas }, scale: { value: 500 } },
      vertexShader: `
        attribute vec3 color; attribute float alpha; attribute float psize; attribute float tile;
        varying vec3 vColor; varying float vAlpha; varying vec2 vTile;
        uniform float scale;
        void main() {
          vColor = color; vAlpha = alpha;
          vTile = vec2(mod(tile, 4.0), floor(tile / 4.0));
          vec4 mv = modelViewMatrix * vec4(position, 1.0);
          gl_PointSize = alpha > 0.0 ? psize * scale / -mv.z : 0.0;
          gl_Position = projectionMatrix * mv;
        }`,
      fragmentShader: `
        uniform sampler2D map; varying vec3 vColor; varying float vAlpha; varying vec2 vTile;
        void main() {
          vec2 uv = (vec2(gl_PointCoord.x, gl_PointCoord.y) + vTile) / 4.0;
          vec4 t = texture2D(map, vec2(uv.x, 1.0 - uv.y));
          // emoji keep their own colours (the money/star/leaf tiles), the rest are tinted
          vec3 c = (vTile.x == 1.0 && vTile.y == 1.0) || (vTile.x == 3.0 && vTile.y == 1.0) || (vTile.x == 0.0 && vTile.y == 2.0) ? t.rgb : vColor * t.rgb;
          gl_FragColor = vec4(c, t.a * vAlpha);
          if (gl_FragColor.a < 0.01) discard;
        }`,
      transparent: true,
      depthWrite: false,
    });
    this.points = new THREE.Points(this.geo, this.mat);
    this.points.frustumCulled = false;
    this.points.renderOrder = 10;
  }

  emit(x: number, y: number, z: number, vx: number, vy: number, vz: number, life: number, size: number, color: THREE.Color | number,
    tile = T_DOT, grav = 0, drag = 1, grow = 0) {
    const i = this.next;
    this.next = (this.next + 1) % this.max;
    const c = typeof color === "number" ? tmpColor.setHex(color) : color;
    this.pos.set([x, y, z], i * 3);
    this.vel.set([vx, vy, vz], i * 3);
    this.col.set([c.r, c.g, c.b], i * 3);
    this.life[i] = life;
    this.maxLife[i] = life;
    this.size[i] = size;
    this.tile[i] = tile;
    this.grav[i] = grav;
    this.drag[i] = drag;
    this.grow[i] = grow;
    this.alpha[i] = 1;
  }

  burst(x: number, y: number, z: number, n: number, speed: number, life: number, size: number, color: number | (() => THREE.Color),
    tile = T_DOT, grav = -6, up = 1) {
    for (let k = 0; k < n; k++) {
      const a = Math.random() * Math.PI * 2;
      const s = speed * (0.4 + Math.random() * 0.6);
      const col = typeof color === "number" ? color : color();
      this.emit(x, y, z, Math.cos(a) * s, up * (Math.random() * speed * 0.9 + speed * 0.3), Math.sin(a) * s,
        life * (0.6 + Math.random() * 0.6), size * (0.6 + Math.random() * 0.7), col, tile, grav, 0.97);
    }
  }

  update(dt: number) {
    for (let i = 0; i < this.max; i++) {
      if (this.life[i] <= 0) {
        if (this.alpha[i] !== 0) this.alpha[i] = 0;
        continue;
      }
      this.life[i] -= dt;
      const d = Math.pow(this.drag[i], dt * 60);
      this.vel[i * 3] *= d;
      this.vel[i * 3 + 1] = this.vel[i * 3 + 1] * d + this.grav[i] * dt;
      this.vel[i * 3 + 2] *= d;
      this.pos[i * 3] += this.vel[i * 3] * dt;
      this.pos[i * 3 + 1] += this.vel[i * 3 + 1] * dt;
      this.pos[i * 3 + 2] += this.vel[i * 3 + 2] * dt;
      this.size[i] += this.grow[i] * dt;
      const f = this.life[i] / this.maxLife[i];
      this.alpha[i] = Math.max(0, Math.min(1, f * 2.2));
    }
    for (const k of ["position", "color", "alpha", "psize", "tile"]) (this.geo.getAttribute(k) as THREE.BufferAttribute).needsUpdate = true;
  }

  clear() {
    this.life.fill(0);
    this.alpha.fill(0);
  }
}

const tmpColor = new THREE.Color();
const tmpV = new THREE.Vector3();
const tmpM = new THREE.Matrix4();
const tmpQ = new THREE.Quaternion();
const tmpS = new THREE.Vector3();
const UP = new THREE.Vector3(0, 1, 0);

// ---------------------------------------------------------------- objects

type BallObj = {
  id: number;
  mesh: THREE.Mesh;
  mat: THREE.MeshStandardMaterial;
  ice: THREE.Mesh;
  ring: THREE.Mesh | null;
  tag: HTMLDivElement;
  color: THREE.Color;
  colorHex: string;
  skin: string;
  trail: string;
  name: string;
  level: number;
  last: BallView | null;
  shown: number; // 0..1 (sink animation)
  emit: number;
  hue: number;
};

type Ring = { mesh: THREE.Mesh; t: number; dur: number; from: number; to: number };
type FloatText = { el: HTMLDivElement; x: number; y: number; z: number; t: number; dur: number };

const MINE_GEO = new THREE.SphereGeometry(0.12, 12, 10);

export class World {
  canvas: HTMLCanvasElement;
  renderer: THREE.WebGLRenderer;
  scene = new THREE.Scene();
  camera = new THREE.PerspectiveCamera(40, 1, 0.1, 300);
  overlay: HTMLDivElement;
  particles = new Particles();
  hemi = new THREE.HemisphereLight(0xffffff, 0x445544, 1.1);
  sun = new THREE.DirectionalLight(0xffffff, 2.0);
  myLight = new THREE.PointLight(0xffffff, 0, 4, 1.5);
  sky: THREE.Mesh;
  skyMat: THREE.ShaderMaterial;
  stars: THREE.Points | null = null;

  hole: HoleMsg | null = null;
  map: MapData | null = null;
  pal: Palette = PALETTES.meadow;
  group = new THREE.Group();
  lobbyGroup: THREE.Group | null = null;
  disposables: { dispose(): void }[] = [];

  balls = new Map<number, BallObj>();
  ballTex = new Map<string, THREE.Texture>();
  ballGeo = new THREE.SphereGeometry(1, 28, 20);
  myId = 0;
  ballViews: BallView[] = [];

  windmills: { ent: Extract<Ent, { k: "windmill" }>; obj: THREE.Object3D }[] = [];
  sliders: { ent: Extract<Ent, { k: "slider" }>; obj: THREE.Object3D }[] = [];
  bumpers: { obj: THREE.Object3D; pop: number; ent: number; ring: THREE.MeshStandardMaterial }[] = [];
  portals: THREE.Object3D[] = [];
  boxes: THREE.Object3D[] = [];
  mines = new Map<number, THREE.Object3D>();
  mineMat = new THREE.MeshStandardMaterial({ color: 0x222222, roughness: 0.4, metalness: 0.5 });
  mineLightMat = new THREE.MeshBasicMaterial({ color: 0xff2020 });
  cup: THREE.Group | null = null;
  cupDisk: THREE.Object3D | null = null;
  flag: THREE.Mesh | null = null;
  flagBase: Float32Array | null = null;
  waterMat: THREE.ShaderMaterial | null = null;
  boostTex: THREE.Texture | null = null;
  cupScale = 1;
  cupScaleTarget = 1;
  cupFlash = 0;

  aimGroup = new THREE.Group();
  aimLines = new Map<number, THREE.Line>();
  aimDots: THREE.InstancedMesh;
  guideLine: THREE.Line | null = null;

  rings: Ring[] = [];
  floats: FloatText[] = [];
  windDir: [number, number] | null = null;
  windAcc = 0;
  night = false;

  camPos = new THREE.Vector3(0, 20, 20);
  camTarget = new THREE.Vector3();
  wantPos = new THREE.Vector3(0, 20, 20);
  wantTarget = new THREE.Vector3();
  yaw = 0;
  shakeAmt = 0;
  drunk = false;
  time = 0;
  lobbyMode = false;
  width = 1;
  height = 1;
  raycaster = new THREE.Raycaster();
  groundPlane = new THREE.Plane(new THREE.Vector3(0, 1, 0), 0);

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    this.renderer = new THREE.WebGLRenderer({ canvas, antialias: true, powerPreference: "high-performance" });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, isMobile ? 1.5 : 2));
    this.renderer.shadowMap.enabled = true;
    this.renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    this.renderer.outputColorSpace = THREE.SRGBColorSpace;
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.toneMappingExposure = 1.05;

    const parent = canvas.parentElement ?? document.body;
    this.overlay = document.createElement("div");
    this.overlay.className = "world-overlay";
    Object.assign(this.overlay.style, { position: "fixed", inset: "0", pointerEvents: "none", overflow: "hidden", zIndex: "2" });
    parent.appendChild(this.overlay);

    this.skyMat = new THREE.ShaderMaterial({
      uniforms: { top: { value: new THREE.Color(this.pal.skyTop) }, bottom: { value: new THREE.Color(this.pal.skyBottom) } },
      vertexShader: `varying vec3 vP; void main(){ vP = normalize(position); gl_Position = projectionMatrix * modelViewMatrix * vec4(position,1.0); }`,
      fragmentShader: `uniform vec3 top; uniform vec3 bottom; varying vec3 vP;
        void main(){ float h = clamp(vP.y * 0.9 + 0.35, 0.0, 1.0); gl_FragColor = vec4(mix(bottom, top, h), 1.0); }`,
      side: THREE.BackSide,
      depthWrite: false,
    });
    this.sky = new THREE.Mesh(new THREE.SphereGeometry(150, 24, 16), this.skyMat);
    this.scene.add(this.sky);

    this.scene.add(this.hemi);
    this.sun.position.set(-8, 18, 10);
    this.sun.castShadow = true;
    this.sun.shadow.mapSize.set(isMobile ? 1024 : 2048, isMobile ? 1024 : 2048);
    this.sun.shadow.bias = -0.0008;
    this.sun.shadow.normalBias = 0.02;
    this.sun.shadow.radius = 3;
    this.scene.add(this.sun, this.sun.target);
    this.scene.add(this.myLight);
    this.scene.add(this.group);
    this.scene.add(this.particles.points);
    this.scene.add(this.aimGroup);

    this.aimDots = new THREE.InstancedMesh(new THREE.SphereGeometry(0.045, 8, 6), new THREE.MeshBasicMaterial({ color: 0xffffff }), 64);
    this.aimDots.count = 0;
    this.aimDots.frustumCulled = false;
    this.aimGroup.add(this.aimDots);

    this.resize();
    window.addEventListener("resize", () => this.resize());
  }

  // ------------------------------------------------------------ coordinates

  private wx(x: number) {
    return x - (this.map?.w ?? 0) / 2;
  }
  private wz(y: number) {
    return y - (this.map?.h ?? 0) / 2;
  }

  toScreen(x: number, y: number, z = 0): { x: number; y: number; on: boolean } {
    tmpV.set(this.wx(x), z, this.wz(y)).project(this.camera);
    return { x: (tmpV.x * 0.5 + 0.5) * this.width, y: (-tmpV.y * 0.5 + 0.5) * this.height, on: tmpV.z < 1 && Math.abs(tmpV.x) < 1.1 && Math.abs(tmpV.y) < 1.1 };
  }

  groundAt(clientX: number, clientY: number): { x: number; y: number } | null {
    const r = this.canvas.getBoundingClientRect();
    const nx = ((clientX - r.left) / r.width) * 2 - 1;
    const ny = -((clientY - r.top) / r.height) * 2 + 1;
    this.raycaster.setFromCamera(new THREE.Vector2(nx, ny), this.camera);
    const p = new THREE.Vector3();
    if (!this.raycaster.ray.intersectPlane(this.groundPlane, p)) return null;
    return { x: p.x + (this.map?.w ?? 0) / 2, y: p.z + (this.map?.h ?? 0) / 2 };
  }

  resize() {
    const parent = this.canvas.parentElement;
    this.width = parent?.clientWidth || window.innerWidth;
    this.height = parent?.clientHeight || window.innerHeight;
    this.renderer.setSize(this.width, this.height, false);
    this.canvas.style.width = this.width + "px";
    this.canvas.style.height = this.height + "px";
    this.camera.aspect = this.width / this.height;
    this.camera.updateProjectionMatrix();
    this.particles.mat.uniforms.scale.value = this.height / (2 * Math.tan((this.camera.fov * Math.PI) / 360)) * 0.06;
    if (this.map) this.fitCamera(true);
  }

  private fitCamera(snap: boolean) {
    const map = this.map;
    if (!map) return;
    const landscape = this.width / this.height > 1.15;
    this.yaw = landscape && map.h > map.w * 1.1 ? Math.PI / 2 : !landscape && map.w > map.h * 1.1 ? Math.PI / 2 : 0;
    const pitch = (58 * Math.PI) / 180;
    const corners: THREE.Vector3[] = [];
    for (const x of [-map.w / 2, map.w / 2]) for (const z of [-map.h / 2, map.h / 2]) for (const y of [-0.6, 0.4]) corners.push(new THREE.Vector3(x, y, z));
    const cam = this.camera.clone();
    const dir = new THREE.Vector3(Math.sin(this.yaw) * Math.cos(pitch), Math.sin(pitch), Math.cos(this.yaw) * Math.cos(pitch));
    const target = new THREE.Vector3(0, 0, 0);
    // UI bars take some room at the top and bottom
    const fits = (d: number) => {
      cam.position.copy(target).addScaledVector(dir, d);
      cam.lookAt(target);
      cam.updateMatrixWorld();
      cam.updateProjectionMatrix();
      let minX = 9, maxX = -9, minY = 9, maxY = -9;
      for (const c of corners) {
        const p = c.clone().project(cam);
        minX = Math.min(minX, p.x); maxX = Math.max(maxX, p.x); minY = Math.min(minY, p.y); maxY = Math.max(maxY, p.y);
      }
      return { ok: minX > -0.94 && maxX < 0.94 && minY > -0.86 && maxY < 0.8, cy: (minY + maxY) / 2 };
    };
    let lo = 3, hi = 120;
    for (let i = 0; i < 24; i++) {
      const mid = (lo + hi) / 2;
      if (fits(mid).ok) hi = mid;
      else lo = mid;
    }
    // center vertically: shift the target along the screen-up direction on the ground
    const fwd = new THREE.Vector3(-Math.sin(this.yaw), 0, -Math.cos(this.yaw));
    const off = fits(hi).cy;
    target.addScaledVector(fwd, off * hi * 0.35 * Math.tan((this.camera.fov * Math.PI) / 360) * 2 * 0.5);
    this.wantTarget.copy(target);
    this.wantPos.copy(target).addScaledVector(dir, hi);
    if (snap) {
      this.camTarget.copy(this.wantTarget);
      this.camPos.copy(this.wantPos);
    }
    const s = Math.max(map.w, map.h) * 0.75 + 4;
    const sc = this.sun.shadow.camera;
    sc.left = -s; sc.right = s; sc.top = s; sc.bottom = -s; sc.near = 1; sc.far = 80;
    sc.updateProjectionMatrix();
  }

  shake(strength: number) {
    this.shakeAmt = Math.min(1.2, this.shakeAmt + strength);
  }

  setDrunk(on: boolean) {
    this.drunk = on;
  }

  // ------------------------------------------------------------ hole lifecycle

  private clearHole() {
    this.scene.remove(this.group);
    for (const d of this.disposables) d.dispose();
    this.disposables = [];
    this.group = new THREE.Group();
    this.scene.add(this.group);
    for (const b of this.balls.values()) b.tag.remove();
    this.balls.clear();
    this.windmills = [];
    this.sliders = [];
    this.bumpers = [];
    this.portals = [];
    this.boxes = [];
    this.mines.clear();
    this.cup = null;
    this.cupDisk = null;
    this.flag = null;
    this.waterMat = null;
    this.boostTex = null;
    this.particles.clear();
    for (const r of this.rings) r.mesh.removeFromParent();
    this.rings = [];
    for (const f of this.floats) f.el.remove();
    this.floats = [];
    this.setAims([], this.myId);
    this.setGuide(null);
    if (this.stars) {
      this.scene.remove(this.stars);
      this.stars = null;
    }
    if (this.lobbyGroup) {
      this.scene.remove(this.lobbyGroup);
      this.lobbyGroup = null;
    }
    this.scene.fog = null;
  }

  private track<T extends { dispose(): void }>(x: T): T {
    this.disposables.push(x);
    return x;
  }

  private applyTheme(theme: string, mutators: string[]) {
    this.pal = palette(theme);
    this.night = mutators.includes("night");
    const p = this.pal;
    this.skyMat.uniforms.top.value.setHex(this.night ? 0x050818 : p.skyTop);
    this.skyMat.uniforms.bottom.value.setHex(this.night ? 0x1a2040 : p.skyBottom);
    this.hemi.color.setHex(this.night ? 0x5566aa : 0xffffff);
    this.hemi.groundColor.setHex(this.night ? 0x111122 : theme === "volcano" ? 0x552211 : 0x445544);
    this.hemi.intensity = this.night ? 0.35 : theme === "space" ? 0.8 : 1.1;
    this.sun.intensity = this.night ? 0.25 : theme === "volcano" ? 1.5 : 2.0;
    this.sun.color.setHex(theme === "volcano" ? 0xffb080 : theme === "desert" ? 0xfff0d0 : 0xffffff);
    this.myLight.intensity = this.night ? 6 : 0;
    // the fog mutator is drawn by the HUD (a clear circle around your own ball)
    if (theme === "space" || this.night) this.addStars();
  }

  private addStars() {
    const n = 900;
    const pos = new Float32Array(n * 3);
    const r = mulberry(7);
    for (let i = 0; i < n; i++) {
      const u = r() * 2 - 1, a = r() * Math.PI * 2, s = Math.sqrt(1 - u * u);
      pos.set([Math.cos(a) * s * 120, Math.abs(u) * 120 - 10, Math.sin(a) * s * 120], i * 3);
    }
    const g = new THREE.BufferGeometry();
    g.setAttribute("position", new THREE.BufferAttribute(pos, 3));
    this.stars = new THREE.Points(g, new THREE.PointsMaterial({ color: 0xffffff, size: 0.6, sizeAttenuation: true }));
    this.scene.add(this.stars);
  }

  showLobby() {
    this.clearHole();
    this.hole = null;
    this.map = null;
    this.lobbyMode = true;
    this.applyTheme("meadow", []);
    const g = new THREE.Group();
    const p = this.pal;
    const island = new THREE.Mesh(new THREE.CylinderGeometry(5, 4.2, 1.2, 40), new THREE.MeshStandardMaterial({ color: p.grassA, roughness: 0.9 }));
    island.position.y = -0.6;
    island.receiveShadow = true;
    const dirt = new THREE.Mesh(new THREE.CylinderGeometry(4.2, 2.5, 2.4, 40), new THREE.MeshStandardMaterial({ color: 0x8a5a33, roughness: 1 }));
    dirt.position.y = -2.4;
    g.add(island, dirt);
    const cup = new THREE.Mesh(new THREE.CircleGeometry(0.3, 24), new THREE.MeshBasicMaterial({ color: 0x111111 }));
    cup.rotation.x = -Math.PI / 2;
    cup.position.set(1.2, 0.01, -0.8);
    const pole = new THREE.Mesh(new THREE.CylinderGeometry(0.035, 0.035, 2.2, 8), new THREE.MeshStandardMaterial({ color: 0xffffff }));
    pole.position.set(1.2, 1.1, -0.8);
    pole.castShadow = true;
    const fl = new THREE.Mesh(new THREE.PlaneGeometry(0.8, 0.5), new THREE.MeshStandardMaterial({ color: p.flag, side: THREE.DoubleSide }));
    fl.position.set(1.6, 1.95, -0.8);
    g.add(cup, pole, fl);
    const rnd = mulberry(3);
    for (let i = 0; i < 9; i++) {
      const a = (i / 9) * Math.PI * 2 + rnd();
      const t = this.makeDecoTree(p.deco, rnd);
      t.position.set(Math.cos(a) * 3.8, 0, Math.sin(a) * 3.8);
      t.scale.setScalar(1.3 + rnd());
      g.add(t);
    }
    for (let i = 0; i < 5; i++) {
      const b = new THREE.Mesh(this.ballGeo, new THREE.MeshStandardMaterial({ map: this.texFor(["#ff4d6d", "#ffd166", "#06d6a0", "#118ab2", "#8338ec"][i], ["solid", "stripe", "star", "eight", "galaxy"][i]), roughness: 0.35 }));
      b.scale.setScalar(0.28);
      b.position.set(-1.8 + i * 0.75, 0.28, 1.2 + Math.sin(i) * 0.6);
      b.castShadow = true;
      g.add(b);
    }
    g.traverse((o) => {
      if ((o as THREE.Mesh).isMesh) o.castShadow = true;
    });
    this.lobbyGroup = g;
    this.scene.add(g);
    this.camTarget.set(0, 0, 0);
    this.wantTarget.set(0, 0, 0);
    const s = this.sun.shadow.camera;
    s.left = -8; s.right = 8; s.top = 8; s.bottom = -8;
    s.updateProjectionMatrix();
  }

  private makeDecoTree(kind: string, rnd: () => number): THREE.Group {
    const g = new THREE.Group();
    const m = (geo: THREE.BufferGeometry, color: number, emissive = 0) =>
      new THREE.Mesh(geo, new THREE.MeshStandardMaterial({ color, roughness: 0.8, emissive: emissive ? color : 0, emissiveIntensity: emissive }));
    if (kind === "cactus") {
      const c = m(new THREE.CylinderGeometry(0.16, 0.18, 1.1, 8), 0x3f9b4f);
      c.position.y = 0.55;
      const arm = m(new THREE.CylinderGeometry(0.09, 0.09, 0.45, 8), 0x3f9b4f);
      arm.position.set(0.22, 0.65, 0);
      g.add(c, arm);
    } else if (kind === "pines") {
      const t = m(new THREE.CylinderGeometry(0.06, 0.08, 0.4, 6), 0x6b4a2a);
      t.position.y = 0.2;
      const c = m(new THREE.ConeGeometry(0.42, 1.0, 8), 0x2f6b4a);
      c.position.y = 0.85;
      const s = m(new THREE.ConeGeometry(0.25, 0.35, 8), 0xffffff);
      s.position.y = 1.25;
      g.add(t, c, s);
    } else if (kind === "rocks") {
      const r = m(new THREE.DodecahedronGeometry(0.35 + rnd() * 0.25, 0), 0x3b3230);
      r.position.y = 0.2;
      r.rotation.set(rnd() * 3, rnd() * 3, 0);
      g.add(r);
      if (rnd() < 0.4) {
        const glow = m(new THREE.OctahedronGeometry(0.12, 0), 0xff5a00, 1.5);
        glow.position.set(0.2, 0.45, 0);
        g.add(glow);
      }
    } else if (kind === "lollipops") {
      const s = m(new THREE.CylinderGeometry(0.03, 0.03, 0.9, 6), 0xffffff);
      s.position.y = 0.45;
      const hue = rnd();
      const c = m(new THREE.CylinderGeometry(0.32, 0.32, 0.08, 20), new THREE.Color().setHSL(hue, 0.8, 0.65).getHex());
      c.rotation.x = Math.PI / 2;
      c.position.y = 1.0;
      g.add(s, c);
    } else if (kind === "crystals") {
      const c = m(new THREE.OctahedronGeometry(0.3, 0), rnd() < 0.5 ? 0x00e5ff : 0xb14bff, 0.9);
      c.scale.set(0.7, 1.6, 0.7);
      c.position.y = 0.45;
      g.add(c);
    } else {
      const t = m(new THREE.CylinderGeometry(0.07, 0.1, 0.5, 6), 0x7a4f2a);
      t.position.y = 0.25;
      const c = m(new THREE.IcosahedronGeometry(0.45, 0), rnd() < 0.5 ? 0x3d9b45 : 0x4cb050);
      c.position.y = 0.8;
      g.add(t, c);
    }
    return g;
  }

  loadHole(hole: HoleMsg, players: RoomPlayer[], myId: number) {
    this.clearHole();
    this.lobbyMode = false;
    this.hole = hole;
    this.map = hole.map;
    this.myId = myId;
    this.applyTheme(hole.map.theme, hole.mutators);
    const w = hole.rules.wind;
    this.windDir = hole.mutators.includes("wind") ? w : null;
    this.buildFloor();
    this.buildWalls();
    this.buildGround();
    this.buildCup();
    this.buildEnts();
    this.buildBoxes();
    this.updatePlayers(players);
    for (const [id, x, y, r] of hole.balls) {
      const b = this.balls.get(id);
      if (b) b.last = { id, x, y, z: 0, flags: 0, r };
    }
    this.ballViews = hole.balls.map(([id, x, y, r]) => ({ id, x, y, z: 0, flags: 0, r }));
    this.setBalls(this.ballViews);
    this.fitCamera(true);
    this.cupScale = this.cupScaleTarget = 1;
  }

  // ------------------------------------------------------------ course building

  private buildFloor() {
    const map = this.map!;
    const p = this.pal;
    type Buf = { pos: number[]; col: number[]; uv: number[] };
    const bufs: Record<string, Buf> = {};
    const buf = (k: string) => (bufs[k] ??= { pos: [], col: [], uv: [] });
    const rnd = mulberry(map.seed % 2147483647);
    const cA = new THREE.Color(p.grassA), cB = new THREE.Color(p.grassB);
    const c = new THREE.Color();
    const dirt = new THREE.Color(p.wall).multiplyScalar(0.6);

    for (let y = 0; y < map.h; y++)
      for (let x = 0; x < map.w; x++) {
        const cell = map.cells[y * map.w + x];
        const kind = cellKind(cell);
        if (kind === VOID) continue;
        const shape = cellShape(cell), dir = cellDir(cell);
        const TL = [x, y], TR = [x + 1, y], BR = [x + 1, y + 1], BL = [x, y + 1];
        let tris: number[][][];
        switch (shape) {
          case 1: tris = [[TR, BR, BL]]; break;
          case 2: tris = [[TL, BR, BL]]; break;
          case 3: tris = [[TL, TR, BL]]; break;
          case 4: tris = [[TL, TR, BR]]; break;
          default: tris = [[TL, BL, BR], [TL, BR, TR]];
        }
        let key = "grass";
        let h = 0;
        const stripe = (x + y) % 2 === 0;
        switch (kind) {
          case SAND: key = "sand"; c.setHex(p.sand); break;
          case MUD: key = "grass"; c.setHex(p.mud); break;
          case ICE: key = "ice"; c.setHex(p.ice); break;
          case WATER: key = "water"; h = -0.07; c.setHex(0xffffff); break;
          case BOOST: key = "boost"; c.setHex(0xffffff); break;
          case SLOPE: key = "slope"; c.copy(stripe ? cA : cB).multiplyScalar(0.92); break;
          case RAMP: key = "ramp"; c.setHex(p.ramp); break;
          default: key = "grass"; c.copy(stripe ? cA : cB);
        }
        const b = buf(key);
        for (const tri of tris) {
          // counter-clockwise when seen from above
          const [a, bb, cc] = tri;
          const cross = (bb[0] - a[0]) * (cc[1] - a[1]) - (bb[1] - a[1]) * (cc[0] - a[0]);
          const order = cross < 0 ? [a, bb, cc] : [a, cc, bb];
          for (const v of order) {
            const fx = v[0] - x, fy = v[1] - y;
            let hh = h;
            if (kind === RAMP) {
              const [dx, dy] = DIRS[dir];
              const prog = dx !== 0 ? (dx > 0 ? fx : 1 - fx) : (dy > 0 ? fy : 1 - fy);
              hh = prog * 0.22;
            }
            b.pos.push(this.wx(v[0]), hh, this.wz(v[1]));
            let cc2 = c;
            if (kind === SAND || kind === MUD) {
              const n = 0.9 + rnd() * 0.18;
              cc2 = tmpColor.copy(c).multiplyScalar(n);
            }
            b.col.push(cc2.r, cc2.g, cc2.b);
            // UVs rotated so +v points along the cell's direction
            let u = fx, vv = 1 - fy;
            if (dir === 1) { u = fy; vv = fx; }
            else if (dir === 2) { u = 1 - fx; vv = fy; }
            else if (dir === 3) { u = 1 - fy; vv = 1 - fx; }
            b.uv.push(u, vv);
          }
        }
        // ramp front faces and water edges get a little skirt
        if (kind === RAMP) {
          const [dx, dy] = DIRS[dir];
          const fx0 = dx > 0 ? x + 1 : dx < 0 ? x : x, fy0 = dy > 0 ? y + 1 : dy < 0 ? y : y;
          const along = dx !== 0 ? [[fx0, y], [fx0, y + 1]] : [[x, fy0], [x + 1, fy0]];
          this.skirt(buf("grass"), along[0], along[1], 0, 0.22, dirt);
        }
        if (kind === WATER) {
          for (const [dx, dy] of DIRS) {
            const nk = cellKind(map.cells[(y + dy) * map.w + (x + dx)] ?? 0);
            if (y + dy < 0 || y + dy >= map.h || x + dx < 0 || x + dx >= map.w || nk === WATER || nk === VOID) continue;
            const a = dx === 1 ? [x + 1, y] : dx === -1 ? [x, y] : dy === 1 ? [x, y + 1] : [x, y];
            const e = dx !== 0 ? [a[0], a[1] + 1] : [a[0] + 1, a[1]];
            this.skirt(buf("grass"), a, e, -0.07, 0, dirt);
          }
        }
      }

    const mk = (key: string, mat: THREE.Material, receive = true) => {
      const b = bufs[key];
      if (!b || !b.pos.length) return;
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.Float32BufferAttribute(b.pos, 3));
      g.setAttribute("color", new THREE.Float32BufferAttribute(b.col, 3));
      g.setAttribute("uv", new THREE.Float32BufferAttribute(b.uv, 2));
      g.computeVertexNormals();
      const m = new THREE.Mesh(this.track(g), this.track(mat));
      m.receiveShadow = receive;
      this.group.add(m);
    };
    mk("grass", new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.92, side: THREE.DoubleSide }));
    mk("sand", new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 1 }));
    mk("ice", new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.08, metalness: 0.1, emissive: 0x335566, emissiveIntensity: 0.15 }));
    mk("ramp", new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.7, map: this.track(this.stripeTex()) }));
    // boost pads: scrolling chevrons
    this.boostTex = this.track(canvasTex(64, 64, (g) => {
      g.fillStyle = "#ff7a00";
      g.fillRect(0, 0, 64, 64);
      g.strokeStyle = "#fff3b0";
      g.lineWidth = 9;
      g.lineCap = "round";
      for (const yy of [18, 50]) {
        g.beginPath();
        g.moveTo(12, yy + 10);
        g.lineTo(32, yy - 8);
        g.lineTo(52, yy + 10);
        g.stroke();
      }
    }, true));
    mk("boost", new THREE.MeshStandardMaterial({ vertexColors: true, map: this.boostTex, emissive: 0xff6a00, emissiveIntensity: 0.35, roughness: 0.6 }));
    mk("slope", new THREE.MeshStandardMaterial({ vertexColors: true, roughness: 0.9, map: this.track(this.arrowTex()) }));
    // water / lava
    const glow = p.waterGlow;
    this.waterMat = this.track(new THREE.ShaderMaterial({
      uniforms: { t: { value: 0 }, a: { value: new THREE.Color(p.water[0]) }, b: { value: new THREE.Color(p.water[1]) }, glow: { value: glow } },
      vertexShader: `varying vec3 vW; void main(){ vec4 w = modelMatrix * vec4(position,1.0); vW = w.xyz; gl_Position = projectionMatrix * viewMatrix * w; }`,
      fragmentShader: `uniform float t; uniform vec3 a; uniform vec3 b; uniform float glow; varying vec3 vW;
        void main(){
          float w = sin(vW.x*3.1 + t*1.7) * 0.5 + sin(vW.z*2.7 - t*1.3 + vW.x) * 0.5;
          float s = smoothstep(0.55, 0.95, sin(vW.x*6.0 + vW.z*5.0 + t*2.2 + w*2.0));
          vec3 c = mix(a, b, w*0.25 + 0.35) + s * (glow > 0.5 ? vec3(0.5,0.3,0.0) : vec3(0.35));
          gl_FragColor = vec4(c, 1.0);
        }`,
    }));
    mk("water", this.waterMat, false);
  }

  private skirt(b: { pos: number[]; col: number[]; uv: number[] }, a: number[], e: number[], y0: number, y1: number, col: THREE.Color) {
    const quad = [[a, y0], [e, y0], [e, y1], [a, y0], [e, y1], [a, y1]] as [number[], number][];
    for (const [v, hh] of quad) {
      b.pos.push(this.wx(v[0]), hh, this.wz(v[1]));
      b.col.push(col.r, col.g, col.b);
      b.uv.push(0, 0);
    }
  }

  private stripeTex() {
    return canvasTex(64, 64, (g) => {
      g.fillStyle = "#fff";
      g.fillRect(0, 0, 64, 64);
      g.fillStyle = "rgba(0,0,0,0.18)";
      for (let i = 0; i < 4; i++) g.fillRect(0, i * 16, 64, 6);
      g.fillStyle = "rgba(255,255,255,0.9)";
      g.beginPath();
      g.moveTo(16, 40); g.lineTo(32, 22); g.lineTo(48, 40);
      g.lineWidth = 6;
      g.strokeStyle = "#fff";
      g.stroke();
    });
  }

  private arrowTex() {
    return canvasTex(64, 64, (g) => {
      g.fillStyle = "#fff";
      g.fillRect(0, 0, 64, 64);
      g.strokeStyle = "rgba(0,0,0,0.22)";
      g.lineWidth = 5;
      g.lineCap = "round";
      g.beginPath();
      g.moveTo(32, 50); g.lineTo(32, 16);
      g.moveTo(20, 28); g.lineTo(32, 14); g.lineTo(44, 28);
      g.stroke();
    });
  }

  private buildWalls() {
    const map = this.map!;
    const p = this.pal;
    const T = 0.14, TOP = 0.24, BOT = -0.75;
    const n = map.walls.length;
    const box = this.track(new THREE.BoxGeometry(1, 1, 1));
    const wallMat = this.track(new THREE.MeshStandardMaterial({ color: p.wall, roughness: 0.75 }));
    const topMat = this.track(new THREE.MeshStandardMaterial({ color: p.wallTop, roughness: 0.5, emissive: this.pal === PALETTES.space ? p.wallTop : 0, emissiveIntensity: 0.6 }));
    const walls = new THREE.InstancedMesh(box, wallMat, n);
    const tops = new THREE.InstancedMesh(box, topMat, n);
    const postGeo = this.track(new THREE.CylinderGeometry(T * 0.62, T * 0.62, 1, 10));
    const posts = new THREE.InstancedMesh(postGeo, topMat, n * 2);
    let pi = 0;
    for (let i = 0; i < n; i++) {
      const [x1, y1, x2, y2] = map.walls[i];
      const dx = x2 - x1, dy = y2 - y1;
      const len = Math.hypot(dx, dy);
      const nx = -dy / len, ny = dx / len;
      const mx = (x1 + x2) / 2, my = (y1 + y2) / 2;
      const out = surfaceAt(map, mx + nx * 0.06, my + ny * 0.06) === VOID ? 1 : -1;
      const ox = nx * out * (T / 2), oy = ny * out * (T / 2);
      const ang = Math.atan2(-dy, dx);
      tmpQ.setFromAxisAngle(UP, ang);
      tmpM.compose(tmpV.set(this.wx(mx + ox), (TOP + BOT) / 2, this.wz(my + oy)), tmpQ, tmpS.set(len + 0.02, TOP - BOT, T));
      walls.setMatrixAt(i, tmpM);
      tmpM.compose(tmpV.set(this.wx(mx + ox), TOP + 0.02, this.wz(my + oy)), tmpQ, tmpS.set(len + 0.04, 0.05, T * 1.15));
      tops.setMatrixAt(i, tmpM);
      for (const [px, py] of [[x1, y1], [x2, y2]]) {
        tmpM.compose(tmpV.set(this.wx(px + ox), (TOP + 0.05 + BOT) / 2, this.wz(py + oy)), tmpQ.identity(), tmpS.set(1, TOP + 0.05 - BOT, 1));
        posts.setMatrixAt(pi++, tmpM);
      }
    }
    posts.count = pi;
    for (const m of [walls, tops, posts]) {
      m.castShadow = true;
      m.receiveShadow = true;
      this.group.add(m);
    }
    // tee mat
    const tee = new THREE.Mesh(this.track(new THREE.BoxGeometry(0.9, 0.02, 0.9)), this.track(new THREE.MeshStandardMaterial({ color: new THREE.Color(p.grassB).multiplyScalar(0.75), roughness: 1 })));
    tee.position.set(this.wx(map.tee[0]), 0.005, this.wz(map.tee[1]));
    tee.receiveShadow = true;
    this.group.add(tee);
  }

  private buildGround() {
    const map = this.map!;
    const p = this.pal;
    const ground = new THREE.Mesh(this.track(new THREE.PlaneGeometry(220, 220)), this.track(new THREE.MeshStandardMaterial({ color: p.ground, roughness: 1 })));
    ground.rotation.x = -Math.PI / 2;
    ground.position.y = -0.76;
    ground.receiveShadow = true;
    this.group.add(ground);
    // deco on empty cells and around the course
    const rnd = mulberry((map.seed ^ 0x5bd1e995) >>> 0);
    const spots: [number, number, number][] = [];
    const near = (x: number, y: number, r: number) => {
      for (let yy = Math.floor(y - r); yy <= Math.ceil(y + r); yy++)
        for (let xx = Math.floor(x - r); xx <= Math.ceil(x + r); xx++) {
          if (xx < 0 || yy < 0 || xx >= map.w || yy >= map.h) continue;
          if (cellKind(map.cells[yy * map.w + xx]) !== VOID) return true;
        }
      return false;
    };
    for (let y = -5; y < map.h + 5; y++)
      for (let x = -5; x < map.w + 5; x++) {
        if (rnd() > 0.22) continue;
        const px = x + 0.2 + rnd() * 0.6, py = y + 0.2 + rnd() * 0.6;
        if (near(px, py, 0.9)) continue;
        spots.push([px, py, 0.7 + rnd() * 0.8]);
      }
    // instanced deco: build one template, instance each of its meshes
    const template = this.makeDecoTree(p.deco, rnd);
    template.updateMatrixWorld(true);
    template.traverse((o) => {
      const m = o as THREE.Mesh;
      if (!m.isMesh) return;
      this.track(m.geometry);
      this.track(m.material as THREE.Material);
      const inst = new THREE.InstancedMesh(m.geometry, m.material as THREE.Material, spots.length);
      spots.forEach(([x, y, s], i) => {
        const rot = new THREE.Matrix4().makeRotationY((x * 13.7 + y * 7.3) % 6.28);
        const base = new THREE.Matrix4().compose(new THREE.Vector3(this.wx(x), -0.76, this.wz(y)), new THREE.Quaternion(), new THREE.Vector3(s, s, s));
        inst.setMatrixAt(i, base.multiply(rot).multiply(m.matrixWorld));
      });
      inst.castShadow = true;
      this.group.add(inst);
    });
  }

  private buildCup() {
    const map = this.map!;
    const r = this.hole!.rules.cupR;
    const g = new THREE.Group();
    const disk = new THREE.Group();
    const hole = new THREE.Mesh(this.track(new THREE.CircleGeometry(r, 32)), this.track(new THREE.MeshBasicMaterial({ color: 0x0a0a0a })));
    hole.rotation.x = -Math.PI / 2;
    hole.position.y = 0.004;
    const rim = new THREE.Mesh(this.track(new THREE.RingGeometry(r, r + 0.035, 32)), this.track(new THREE.MeshBasicMaterial({ color: 0xffffff })));
    rim.rotation.x = -Math.PI / 2;
    rim.position.y = 0.006;
    disk.add(hole, rim);
    g.add(disk);
    const pole = new THREE.Mesh(this.track(new THREE.CylinderGeometry(0.018, 0.018, 1.15, 8)), this.track(new THREE.MeshStandardMaterial({ color: 0xffffff, roughness: 0.3 })));
    pole.position.y = 0.575;
    pole.castShadow = true;
    g.add(pole);
    const fg = this.track(new THREE.PlaneGeometry(0.42, 0.26, 8, 3));
    fg.translate(0.21, 0, 0);
    this.flagBase = Float32Array.from(fg.getAttribute("position").array as Float32Array);
    const flag = new THREE.Mesh(fg, this.track(new THREE.MeshStandardMaterial({ color: this.pal.flag, side: THREE.DoubleSide, roughness: 0.6, emissive: this.night ? this.pal.flag : 0, emissiveIntensity: 0.6 })));
    flag.position.set(0.018, 1.0, 0);
    flag.castShadow = true;
    g.add(flag);
    g.position.set(this.wx(map.cup[0]), 0, this.wz(map.cup[1]));
    this.cup = g;
    this.cupDisk = disk;
    this.flag = flag;
    this.group.add(g);
  }

  private buildEnts() {
    const map = this.map!;
    const p = this.pal;
    const portalColors = [[0x00e5ff, 0xff3df2], [0x7bff00, 0xffb300], [0xff4d6d, 0x4d7bff]];
    let portalIdx = 0;
    map.ents.forEach((e, ei) => {
      const std = (color: number, extra: THREE.MeshStandardMaterialParameters = {}) => this.track(new THREE.MeshStandardMaterial({ color, roughness: 0.5, ...extra }));
      switch (e.k) {
        case "windmill": {
          const root = new THREE.Group();
          root.position.set(this.wx(e.x), 0, this.wz(e.y));
          const hub = new THREE.Mesh(this.track(new THREE.CylinderGeometry(0.16, 0.2, 0.5, 16)), std(p.wallTop));
          hub.position.y = 0.25;
          const cap = new THREE.Mesh(this.track(new THREE.SphereGeometry(0.17, 16, 8, 0, Math.PI * 2, 0, Math.PI / 2)), std(0xff3b3b));
          cap.position.y = 0.5;
          root.add(hub, cap);
          const arms = new THREE.Group();
          const armGeo = this.track(new THREE.BoxGeometry(e.len, 0.16, 0.18));
          armGeo.translate(e.len / 2, 0.12, 0);
          for (let i = 0; i < e.arms; i++) {
            const a = new THREE.Mesh(armGeo, std(i % 2 ? 0xffffff : 0xff5a5a));
            a.rotation.y = -(i * Math.PI * 2) / e.arms;
            a.castShadow = true;
            arms.add(a);
          }
          root.add(arms);
          hub.castShadow = true;
          this.group.add(root);
          this.windmills.push({ ent: e, obj: arms });
          break;
        }
        case "slider": {
          const bar = new THREE.Mesh(this.track(new THREE.BoxGeometry(e.len, 0.24, 0.28)), std(0x5b6cff, { emissive: 0x2233aa, emissiveIntensity: 0.25 }));
          bar.rotation.y = -e.ang;
          bar.castShadow = true;
          const rail = new THREE.Mesh(this.track(new THREE.BoxGeometry(Math.hypot(e.bx - e.ax, e.by - e.ay), 0.01, 0.05)), std(0x222222));
          rail.position.set(this.wx((e.ax + e.bx) / 2), 0.006, this.wz((e.ay + e.by) / 2));
          rail.rotation.y = -Math.atan2(e.by - e.ay, e.bx - e.ax);
          const o = new THREE.Group();
          o.add(bar);
          bar.position.y = 0.12;
          this.group.add(o, rail);
          this.sliders.push({ ent: e, obj: o });
          break;
        }
        case "bumper": {
          const o = new THREE.Group();
          o.position.set(this.wx(e.x), 0, this.wz(e.y));
          const body = new THREE.Mesh(this.track(new THREE.CylinderGeometry(e.r, e.r * 1.05, 0.26, 24)), std(0xffffff));
          body.position.y = 0.13;
          body.castShadow = true;
          const ringMat = std(0xff2d95, { emissive: 0xff2d95, emissiveIntensity: 0.6 });
          const ring = new THREE.Mesh(this.track(new THREE.TorusGeometry(e.r * 0.95, 0.045, 8, 24)), ringMat);
          ring.rotation.x = Math.PI / 2;
          ring.position.y = 0.27;
          const top = new THREE.Mesh(this.track(new THREE.CylinderGeometry(e.r * 0.6, e.r * 0.6, 0.06, 20)), ringMat);
          top.position.y = 0.28;
          o.add(body, ring, top);
          this.group.add(o);
          this.bumpers.push({ obj: o, pop: 0, ent: ei, ring: ringMat });
          break;
        }
        case "pillar": {
          const m = new THREE.Mesh(this.track(new THREE.CylinderGeometry(e.r, e.r, 0.42, 16)), std(p.wall));
          m.position.set(this.wx(e.x), 0.21, this.wz(e.y));
          m.castShadow = true;
          const cap = new THREE.Mesh(this.track(new THREE.CylinderGeometry(e.r * 1.1, e.r * 1.1, 0.05, 16)), std(p.wallTop));
          cap.position.set(this.wx(e.x), 0.44, this.wz(e.y));
          this.group.add(m, cap);
          break;
        }
        case "portal": {
          const [ca, cb] = portalColors[portalIdx++ % portalColors.length];
          for (const [x, y, col] of [[e.ax, e.ay, ca], [e.bx, e.by, cb]] as [number, number, number][]) {
            const o = new THREE.Group();
            o.position.set(this.wx(x), 0, this.wz(y));
            const disk = new THREE.Mesh(this.track(new THREE.CircleGeometry(0.3, 28)), this.track(new THREE.MeshBasicMaterial({ color: col, transparent: true, opacity: 0.45 })));
            disk.rotation.x = -Math.PI / 2;
            disk.position.y = 0.008;
            const ring = new THREE.Mesh(this.track(new THREE.TorusGeometry(0.32, 0.04, 8, 28)), std(col, { emissive: col, emissiveIntensity: 1.2 }));
            ring.rotation.x = Math.PI / 2;
            ring.position.y = 0.05;
            const ring2 = new THREE.Mesh(this.track(new THREE.TorusGeometry(0.22, 0.025, 8, 24)), std(col, { emissive: col, emissiveIntensity: 1.2 }));
            ring2.position.y = 0.3;
            o.add(disk, ring, ring2);
            this.group.add(o);
            this.portals.push(o);
          }
          break;
        }
      }
    });
  }

  private buildBoxes() {
    const map = this.map!;
    const tex = this.track(canvasTex(128, 128, (g) => {
      const gr = g.createLinearGradient(0, 0, 128, 128);
      gr.addColorStop(0, "#ffde3b");
      gr.addColorStop(1, "#ff8a00");
      g.fillStyle = gr;
      g.fillRect(0, 0, 128, 128);
      g.strokeStyle = "#fff";
      g.lineWidth = 8;
      g.strokeRect(6, 6, 116, 116);
      g.fillStyle = "#fff";
      g.font = "bold 92px system-ui, sans-serif";
      g.textAlign = "center";
      g.textBaseline = "middle";
      g.fillText("?", 64, 70);
    }));
    const geo = this.track(new THREE.BoxGeometry(0.34, 0.34, 0.34));
    const mat = this.track(new THREE.MeshStandardMaterial({ map: tex, emissive: 0xffaa00, emissiveIntensity: 0.25, roughness: 0.4 }));
    for (const [x, y] of map.boxes) {
      const m = new THREE.Mesh(geo, mat);
      m.position.set(this.wx(x), 0.38, this.wz(y));
      m.castShadow = true;
      this.group.add(m);
      this.boxes.push(m);
    }
  }

  // ------------------------------------------------------------ balls

  private texFor(color: string, skin: string) {
    const k = color + "|" + skin;
    let t = this.ballTex.get(k);
    if (!t) {
      t = new THREE.CanvasTexture(ballCanvas(color, skin, 256));
      t.colorSpace = THREE.SRGBColorSpace;
      t.anisotropy = 4;
      this.ballTex.set(k, t);
    }
    return t;
  }

  updatePlayers(players: RoomPlayer[]) {
    if (!this.map) return;
    for (const p of players) {
      if (p.spectator) continue;
      let b = this.balls.get(p.id);
      if (!b) {
        const mat = new THREE.MeshStandardMaterial({ roughness: 0.32, metalness: 0.05 });
        const mesh = new THREE.Mesh(this.ballGeo, mat);
        mesh.castShadow = true;
        mesh.visible = false;
        const ice = new THREE.Mesh(
          new THREE.BoxGeometry(2.6, 2.6, 2.6),
          new THREE.MeshStandardMaterial({ color: 0xbff0ff, transparent: true, opacity: 0.55, roughness: 0.05, emissive: 0x66ccff, emissiveIntensity: 0.3 }),
        );
        ice.visible = false;
        mesh.add(ice);
        this.group.add(mesh);
        const tag = document.createElement("div");
        tag.className = "ball-tag";
        Object.assign(tag.style, {
          position: "absolute", left: "0", top: "0", transform: "translate(-50%,-100%)", whiteSpace: "nowrap",
          font: "700 12px/1.1 ui-rounded, system-ui, sans-serif", color: "#fff", padding: "2px 7px", borderRadius: "10px",
          background: "rgba(0,0,0,0.45)", textShadow: "0 1px 2px rgba(0,0,0,.6)", display: "none", willChange: "transform",
        });
        this.overlay.appendChild(tag);
        let ring: THREE.Mesh | null = null;
        if (p.id === this.myId) {
          ring = new THREE.Mesh(new THREE.RingGeometry(0.2, 0.25, 32), new THREE.MeshBasicMaterial({ color: 0xffffff, transparent: true, opacity: 0.8, depthWrite: false }));
          ring.rotation.x = -Math.PI / 2;
          this.group.add(ring);
        }
        b = { id: p.id, mesh, mat, ice, ring, tag, color: new THREE.Color(), colorHex: "", skin: "", trail: "", name: "", level: 0, last: null, shown: 1, emit: 0, hue: Math.random() };
        this.balls.set(p.id, b);
      }
      if (b.colorHex !== p.color || b.skin !== p.skin) {
        b.colorHex = p.color;
        b.skin = p.skin;
        b.color.set(p.color);
        b.mat.map = this.texFor(p.color, p.skin);
        b.mat.needsUpdate = true;
      }
      b.mat.emissive.copy(b.color);
      b.mat.emissiveIntensity = this.night ? 0.55 : 0.06;
      b.trail = p.trail;
      if (b.name !== p.name || b.level !== p.level) {
        b.name = p.name;
        b.level = p.level;
        const me = p.id === this.myId;
        b.tag.innerHTML = `<span style="color:${p.color};margin-right:4px">●</span>${escapeHtml(p.name)}${p.bot ? " 🤖" : ""}<span style="opacity:.75;font-size:10px;margin-left:5px;background:rgba(255,255,255,.18);padding:0 4px;border-radius:6px">${p.level}</span>`;
        b.tag.style.background = me ? "rgba(255,255,255,0.88)" : "rgba(0,0,0,0.45)";
        b.tag.style.color = me ? "#222" : "#fff";
        b.tag.style.textShadow = me ? "none" : "0 1px 2px rgba(0,0,0,.6)";
      }
    }
  }

  setBalls(balls: BallView[]) {
    this.ballViews = balls;
  }

  private ballPos(id: number): BallView | null {
    return this.ballViews.find((b) => b.id === id) ?? this.balls.get(id)?.last ?? null;
  }

  private updateBalls(dt: number) {
    const seen = new Set<number>();
    for (const v of this.ballViews) {
      const b = this.balls.get(v.id);
      if (!b) continue;
      seen.add(v.id);
      const sunk = (v.flags & 2) !== 0;
      const moving = (v.flags & 1) !== 0;
      b.shown += ((sunk ? 0 : 1) - b.shown) * Math.min(1, dt * (sunk ? 8 : 12));
      const r = v.r * Math.max(0.001, b.shown);
      b.mesh.visible = b.shown > 0.02;
      // roll
      if (b.last) {
        const dx = v.x - b.last.x, dy = v.y - b.last.y;
        const d = Math.hypot(dx, dy);
        if (d > 1e-4 && d < 2) {
          tmpV.set(dy, 0, -dx).normalize();
          tmpQ.setFromAxisAngle(tmpV, d / v.r);
          b.mesh.quaternion.premultiply(tmpQ);
        }
        // trail
        if (moving && !sunk && d > 0.002) this.emitTrail(b, v, d);
      }
      b.mesh.position.set(this.wx(v.x), v.r + v.z - (1 - b.shown) * 0.25, this.wz(v.y));
      b.mesh.scale.setScalar(r);
      b.ice.visible = (v.flags & 4) !== 0;
      const ghost = (v.flags & 8) !== 0;
      if (ghost !== b.mat.transparent) {
        b.mat.transparent = ghost;
        b.mat.opacity = ghost ? 0.4 : 1;
        b.mat.needsUpdate = true;
      }
      if (b.ring) {
        const show = !moving && !sunk && this.hole !== null;
        b.ring.visible = show;
        if (show) {
          const s = 1 + Math.sin(this.time * 5) * 0.12;
          b.ring.position.set(this.wx(v.x), 0.012, this.wz(v.y));
          b.ring.scale.setScalar(s * (v.r / 0.13));
          (b.ring.material as THREE.MeshBasicMaterial).opacity = 0.55 + Math.sin(this.time * 5) * 0.25;
        }
      }
      if (v.id === this.myId) this.myLight.position.set(this.wx(v.x), 0.8, this.wz(v.y));
      b.last = { ...v };
      // name tag
      const sp = this.toScreen(v.x, v.y, v.r * 2 + v.z + 0.12);
      if (sp.on && b.shown > 0.3) {
        b.tag.style.display = "block";
        b.tag.style.transform = `translate(${sp.x.toFixed(1)}px,${(sp.y - 6).toFixed(1)}px) translate(-50%,-100%)`;
      } else b.tag.style.display = "none";
    }
    for (const b of this.balls.values()) {
      if (!seen.has(b.id)) {
        b.mesh.visible = false;
        b.tag.style.display = "none";
        if (b.ring) b.ring.visible = false;
      }
    }
  }

  private emitTrail(b: BallObj, v: BallView, d: number) {
    b.emit += d * 6;
    const X = this.wx(v.x), Y = v.r + v.z, Z = this.wz(v.y);
    const P = this.particles;
    while (b.emit >= 1) {
      b.emit -= 1;
      const j = () => (Math.random() - 0.5) * 0.12;
      switch (b.trail) {
        case "sparkle":
          P.emit(X + j(), Y + j(), Z + j(), j(), 0.3, j(), 0.5, 0.9, Math.random() < 0.5 ? 0xffffff : 0xfff27a, T_SPARK, 0, 0.95);
          break;
        case "fire":
          P.emit(X + j(), Y, Z + j(), j(), 0.8 + Math.random() * 0.5, j(), 0.45, 1.3, tmpColor.setHSL(0.02 + Math.random() * 0.1, 1, 0.55), T_DOT, 0.5, 0.95, -1.2);
          break;
        case "bubbles":
          P.emit(X + j(), Y, Z + j(), j(), 0.5, j(), 0.9, 0.7 + Math.random() * 0.5, 0x9be7ff, T_BUBBLE, 0.4, 0.97);
          break;
        case "hearts":
          P.emit(X + j(), Y + 0.05, Z + j(), j(), 0.6, j(), 0.8, 0.9, 0xff4d8d, T_HEART, 0, 0.96);
          break;
        case "rainbow":
          b.hue = (b.hue + 0.03) % 1;
          P.emit(X, Y, Z, 0, 0.05, 0, 0.9, 1.3, tmpColor.setHSL(b.hue, 0.9, 0.6), T_DOT, 0, 0.9, -0.6);
          break;
        case "lightning":
          if (Math.random() < 0.5) P.emit(X + j() * 2, Y + j(), Z + j() * 2, j() * 4, 0.2, j() * 4, 0.25, 1.1, 0xfff24d, T_BOLT, 0, 0.9);
          else P.emit(X, Y, Z, 0, 0, 0, 0.3, 0.8, 0x9fd8ff, T_DOT);
          break;
        case "stars":
          P.emit(X + j(), Y + 0.05, Z + j(), j() * 2, 0.8, j() * 2, 0.7, 1.0, 0xffffff, T_STAR, -1.5, 0.96);
          break;
        case "money":
          P.emit(X + j(), Y + 0.05, Z + j(), j() * 2, 1.1, j() * 2, 0.9, 1.2, 0xffffff, T_MONEY, -2.5, 0.96);
          break;
        default:
          if (Math.random() < 0.35) P.emit(X, 0.03, Z, j(), 0.05, j(), 0.4, 0.5, 0xffffff, T_DOT, 0, 0.9, 0.6);
      }
    }
  }

  // ------------------------------------------------------------ aims and guides

  private raycastWalls(x: number, y: number, dx: number, dy: number, maxLen: number): { t: number; nx: number; ny: number } | null {
    const map = this.map;
    if (!map) return null;
    let best: { t: number; nx: number; ny: number } | null = null;
    const R = 0.13;
    for (const [x1, y1, x2, y2] of map.walls) {
      const ex = x2 - x1, ey = y2 - y1;
      const len = Math.hypot(ex, ey);
      let nx = -ey / len, ny = ex / len;
      // face the normal towards the ball
      if ((x - x1) * nx + (y - y1) * ny < 0) { nx = -nx; ny = -ny; }
      // offset the wall by the ball radius
      const ox = x1 + nx * R, oy = y1 + ny * R;
      const den = dx * ey - dy * ex;
      if (Math.abs(den) < 1e-9) continue;
      const t = ((ox - x) * ey - (oy - y) * ex) / den;
      const s = ((ox - x) * dy - (oy - y) * dx) / den;
      if (t > 1e-3 && t < maxLen && s >= -0.02 && s <= 1.02 && (dx * nx + dy * ny) < 0) {
        if (!best || t < best.t) best = { t, nx, ny };
      }
    }
    return best;
  }

  setAims(aims: { id: number; a: number; p: number }[], myId: number) {
    this.myId = myId;
    const keep = new Set<number>();
    let dots = 0;
    for (const aim of aims) {
      const v = this.ballPos(aim.id);
      if (!v || (v.flags & 3) !== 0) continue;
      keep.add(aim.id);
      const mine = aim.id === myId;
      const pts: THREE.Vector3[] = [];
      let x = v.x, y = v.y, dx = Math.cos(aim.a), dy = Math.sin(aim.a);
      let remain = mine ? 1.2 + aim.p * 7.5 : 0.8 + aim.p * 2.5;
      pts.push(new THREE.Vector3(this.wx(x), 0.04, this.wz(y)));
      for (let bounce = 0; bounce < (mine ? 3 : 1) && remain > 0; bounce++) {
        const hit = this.raycastWalls(x, y, dx, dy, remain);
        const t = hit ? hit.t : remain;
        x += dx * t;
        y += dy * t;
        remain -= t;
        pts.push(new THREE.Vector3(this.wx(x), 0.04, this.wz(y)));
        if (!hit) break;
        const dot = dx * hit.nx + dy * hit.ny;
        dx -= 2 * dot * hit.nx;
        dy -= 2 * dot * hit.ny;
        remain *= 0.7;
      }
      let line = this.aimLines.get(aim.id);
      const color = mine ? new THREE.Color().setHSL(0.33 - aim.p * 0.33, 1, 0.55) : this.balls.get(aim.id)?.color ?? new THREE.Color(0xffffff);
      if (!line) {
        line = new THREE.Line(new THREE.BufferGeometry(), new THREE.LineBasicMaterial({ transparent: true, depthWrite: false }));
        line.frustumCulled = false;
        this.aimLines.set(aim.id, line);
        this.aimGroup.add(line);
      }
      // the number of points changes with bounces: use a fresh geometry
      line.geometry.dispose();
      line.geometry = new THREE.BufferGeometry().setFromPoints(pts);
      const lm = line.material as THREE.LineBasicMaterial;
      lm.color.copy(color);
      lm.opacity = mine ? 0.9 : 0.35;
      line.visible = true;
      if (mine) {
        // dots along the path
        let total = 0;
        for (let i = 1; i < pts.length; i++) total += pts[i].distanceTo(pts[i - 1]);
        const step = 0.28;
        let acc = (this.time * 0.8) % step;
        let seg = 1, segStart = 0;
        while (acc < total && dots < 64 && seg < pts.length) {
          const a = pts[seg - 1], b = pts[seg];
          const sl = a.distanceTo(b);
          if (acc - segStart > sl) {
            segStart += sl;
            seg++;
            continue;
          }
          const f = (acc - segStart) / Math.max(sl, 1e-6);
          tmpV.copy(a).lerp(b, f);
          const sc = 1 - (acc / total) * 0.5;
          tmpM.compose(tmpV, tmpQ.identity(), tmpS.setScalar(sc));
          this.aimDots.setMatrixAt(dots, tmpM);
          this.aimDots.setColorAt(dots, color);
          dots++;
          acc += step;
        }
      }
    }
    this.aimDots.count = dots;
    this.aimDots.instanceMatrix.needsUpdate = true;
    if (this.aimDots.instanceColor) this.aimDots.instanceColor.needsUpdate = true;
    for (const [id, line] of this.aimLines) if (!keep.has(id)) line.visible = false;
  }

  setGuide(pts: [number, number, number][] | null) {
    if (this.guideLine) {
      this.aimGroup.remove(this.guideLine);
      this.guideLine.geometry.dispose();
      (this.guideLine.material as THREE.Material).dispose();
      this.guideLine = null;
    }
    if (!pts || pts.length < 2 || !this.map) return;
    const g = new THREE.BufferGeometry().setFromPoints(pts.map(([x, y, z]) => new THREE.Vector3(this.wx(x), z + 0.06, this.wz(y))));
    this.guideLine = new THREE.Line(g, new THREE.LineDashedMaterial({ color: 0xc77dff, dashSize: 0.15, gapSize: 0.08, transparent: true, opacity: 0.95 }));
    this.guideLine.computeLineDistances();
    this.guideLine.frustumCulled = false;
    this.aimGroup.add(this.guideLine);
  }

  // ------------------------------------------------------------ status and events

  setStatus(st: StatusMsg) {
    st.boxes.forEach((on, i) => {
      const b = this.boxes[i];
      if (b) b.visible = on;
    });
    const live = new Set<number>();
    for (const [id, x, y] of st.mines) {
      live.add(id);
      if (!this.mines.has(id) && this.map) {
        const o = new THREE.Group();
        const body = new THREE.Mesh(MINE_GEO, this.mineMat);
        body.position.y = 0.1;
        body.castShadow = true;
        const light = new THREE.Mesh(new THREE.SphereGeometry(0.04, 8, 6), this.mineLightMat);
        light.position.y = 0.23;
        o.add(body, light);
        o.position.set(this.wx(x), 0, this.wz(y));
        this.group.add(o);
        this.mines.set(id, o);
      }
    }
    for (const [id, o] of this.mines) {
      if (!live.has(id)) {
        o.removeFromParent();
        this.mines.delete(id);
      }
    }
    const me = st.p.find((p) => p.id === this.myId);
    this.cupScaleTarget = me ? (me.fx.bigCup > 0 ? 1.9 : me.fx.tiny > 0 ? 0.62 : 1) : 1;
  }

  private ringFx(x: number, y: number, color: number, from: number, to: number, dur: number) {
    const m = new THREE.Mesh(new THREE.RingGeometry(0.85, 1, 48), new THREE.MeshBasicMaterial({ color, transparent: true, opacity: 0.9, depthWrite: false, side: THREE.DoubleSide }));
    m.rotation.x = -Math.PI / 2;
    m.position.set(this.wx(x), 0.05, this.wz(y));
    m.scale.setScalar(from);
    this.scene.add(m);
    this.rings.push({ mesh: m, t: 0, dur, from, to });
  }

  onEvent(ev: GameEvent) {
    if (!this.map) return;
    const P = this.particles;
    const v = this.ballPos(ev.id);
    const ball = this.balls.get(ev.id);
    const col = ball?.color ?? new THREE.Color(0xffffff);
    const at = (b: BallView | null) => (b ? [this.wx(b.x), b.r + b.z, this.wz(b.y)] : null);
    switch (ev.k) {
      case "sunk": {
        const cp = this.cupPos(this.time);
        const X = this.wx(cp[0]), Z = this.wz(cp[1]);
        P.burst(X, 0.1, Z, ev.hio ? 120 : 45, ev.hio ? 4 : 2.6, 1.2, 1.1, () => (Math.random() < 0.5 ? col : tmpColor.setHSL(Math.random(), 1, 0.65)), T_SPARK, -5);
        if (ev.hio) P.burst(X, 0.2, Z, 40, 3, 1.6, 1.4, 0xffffff, T_STAR, -3);
        this.cupFlash = 1;
        this.ringFx(cp[0], cp[1], 0xffffff, 0.2, 1.4, 0.6);
        break;
      }
      case "water": {
        const X = this.wx(ev.x), Z = this.wz(ev.y);
        const lava = this.pal.waterGlow > 0;
        P.burst(X, 0, Z, 35, 2.4, 0.8, 0.9, lava ? 0xff7a00 : 0xbfe9ff, T_DOT, -9);
        this.ringFx(ev.x, ev.y, lava ? 0xffb000 : 0xffffff, 0.1, 0.8, 0.5);
        break;
      }
      case "out": {
        const p = at(v);
        if (p) P.burst(p[0], p[1], p[2], 18, 1.2, 0.6, 1.0, 0xdddddd, T_DOT, -2);
        break;
      }
      case "bump": {
        const b = this.bumpers.find((x) => x.ent === ev.e);
        if (b) b.pop = 1;
        const p = at(v);
        if (p) P.burst(p[0], p[1], p[2], 10, 1.6, 0.4, 0.8, 0xff2d95, T_SPARK, 0);
        break;
      }
      case "mine": {
        const p = at(v);
        if (p) {
          P.burst(p[0], 0.1, p[2], 50, 4, 0.9, 1.6, () => tmpColor.setHSL(0.03 + Math.random() * 0.1, 1, 0.5 + Math.random() * 0.2), T_DOT, -4);
          P.burst(p[0], 0.1, p[2], 25, 2.5, 1.4, 2.2, 0x333333, T_DOT, 1);
          if (v) this.ringFx(v.x, v.y, 0xff7a00, 0.2, 2.2, 0.5);
        }
        this.shake(0.6);
        break;
      }
      case "box": {
        const bx = this.map.boxes[ev.i];
        if (bx) P.burst(this.wx(bx[0]), 0.38, this.wz(bx[1]), 26, 2.5, 0.7, 1.0, () => tmpColor.setHSL(Math.random(), 1, 0.6), T_STAR, -3);
        break;
      }
      case "use": {
        if (!v) break;
        const troll = !!ev.troll;
        this.ringFx(v.x, v.y, troll ? 0xff3b6b : 0x5ee0ff, 0.2, 1.2, 0.5);
        if (ev.pu === "shockwave") {
          this.ringFx(v.x, v.y, 0xffffff, 0.3, 3.4, 0.55);
          this.ringFx(v.x, v.y, 0xff9f1c, 0.2, 3.0, 0.7);
          this.shake(0.35);
        } else if (ev.pu === "earthquake") {
          this.shake(1);
        } else if (ev.pu === "freeze" || ev.pu === "ice_age") {
          for (const o of this.ballViews) {
            if (o.id === ev.id || o.flags & 2) continue;
            P.burst(this.wx(o.x), 0.3, this.wz(o.y), 16, 1.2, 1.2, 1.1, 0xcff4ff, T_SNOW, -1);
          }
        } else if (ev.pu === "mine") {
          P.burst(this.wx(v.x), 0.1, this.wz(v.y), 10, 1, 0.5, 0.7, 0xff3030, T_SPARK, 0);
        }
        break;
      }
      case "swap": {
        for (const id of [ev.id, ev.with]) {
          const o = this.ballPos(id);
          if (!o) continue;
          this.ringFx(o.x, o.y, 0xc77dff, 0.1, 1.2, 0.5);
          P.burst(this.wx(o.x), 0.2, this.wz(o.y), 22, 1.8, 0.7, 1.0, 0xc77dff, T_SPARK, 0);
        }
        break;
      }
      case "portal": {
        const p = at(v);
        if (p) for (let i = 0; i < 20; i++) {
          const a = (i / 20) * Math.PI * 2;
          P.emit(p[0] + Math.cos(a) * 0.3, 0.1, p[2] + Math.sin(a) * 0.3, -Math.sin(a) * 1.5, 1, Math.cos(a) * 1.5, 0.6, 0.8, 0xd06bff, T_SPARK, 0, 0.94);
        }
        break;
      }
      case "ramp": {
        const p = at(v);
        if (p) P.burst(p[0], 0.05, p[2], 10, 1, 0.5, 1.0, 0xffffff, T_DOT, -1);
        break;
      }
      case "clack": {
        const p = at(v);
        if (p) P.burst(p[0], p[1], p[2], 8, 1.5, 0.3, 0.6, 0xffffff, T_SPARK, 0);
        break;
      }
      case "wall": {
        const p = at(v);
        if (p && ev.s > 6) P.burst(p[0], 0.08, p[2], 5, 0.8, 0.35, 0.8, 0xe8e0d0, T_DOT, -1);
        break;
      }
    }
  }

  floatText(x: number, y: number, text: string, color = "#ffffff") {
    const el = document.createElement("div");
    el.className = "float-text";
    el.textContent = text;
    Object.assign(el.style, {
      position: "absolute", left: "0", top: "0", font: "900 22px/1 ui-rounded, system-ui, sans-serif", color,
      textShadow: "0 2px 0 rgba(0,0,0,.35), 0 0 12px rgba(0,0,0,.25)", whiteSpace: "nowrap", pointerEvents: "none", willChange: "transform,opacity",
    });
    this.overlay.appendChild(el);
    this.floats.push({ el, x, y, z: 0.4, t: 0, dur: 1.5 });
  }

  // ------------------------------------------------------------ per frame

  private cupPos(t: number): [number, number] {
    const map = this.map!;
    const p = map.cup_path;
    if (!p) return map.cup;
    const s = 0.5 - 0.5 * Math.cos((Math.PI * 2 * t) / p.period);
    return [p.ax + (p.bx - p.ax) * s, p.ay + (p.by - p.ay) * s];
  }

  frame(holeT: number, dt: number) {
    dt = Math.min(dt, 0.1);
    this.time += dt;
    const t = this.time;

    if (this.map) {
      for (const { ent, obj } of this.windmills) obj.rotation.y = -(ent.ph + ent.w * holeT);
      for (const { ent, obj } of this.sliders) {
        const k = (Math.PI * 2) / ent.period;
        const s = 0.5 - 0.5 * Math.cos(k * holeT + ent.ph);
        obj.position.set(this.wx(ent.ax + (ent.bx - ent.ax) * s), 0, this.wz(ent.ay + (ent.by - ent.ay) * s));
      }
      for (const b of this.bumpers) {
        b.pop = Math.max(0, b.pop - dt * 4);
        const s = 1 + Math.sin(b.pop * Math.PI) * 0.25;
        b.obj.scale.set(s, 1, s);
        b.ring.emissiveIntensity = 0.6 + b.pop * 2;
      }
      for (const o of this.portals) {
        o.children[1].rotation.z = t * 2;
        o.children[2].rotation.y = t * 3;
        o.children[2].position.y = 0.3 + Math.sin(t * 2.5) * 0.06;
      }
      this.boxes.forEach((b, i) => {
        b.rotation.y = t * 1.6 + i;
        b.rotation.x = Math.sin(t + i) * 0.25;
        b.position.y = 0.38 + Math.sin(t * 2.2 + i) * 0.06;
      });
      for (const o of this.mines.values()) {
        const light = o.children[1];
        light.visible = Math.sin(t * 10) > 0;
      }
      if (this.cup) {
        const [cx, cy] = this.cupPos(holeT);
        this.cup.position.set(this.wx(cx), 0, this.wz(cy));
        this.cupScale += (this.cupScaleTarget - this.cupScale) * Math.min(1, dt * 6);
        this.cupDisk?.scale.set(this.cupScale, 1, this.cupScale);
        this.cupFlash = Math.max(0, this.cupFlash - dt * 1.5);
      }
      if (this.flag && this.flagBase) {
        const pos = this.flag.geometry.getAttribute("position") as THREE.BufferAttribute;
        const base = this.flagBase;
        for (let i = 0; i < pos.count; i++) {
          const x = base[i * 3];
          pos.setZ(i, Math.sin(x * 12 - t * 6) * 0.05 * (x / 0.42));
        }
        pos.needsUpdate = true;
      }
      if (this.waterMat) this.waterMat.uniforms.t.value = t;
      if (this.boostTex) this.boostTex.offset.y = -(t * 1.6) % 1;
      if (this.windDir) {
        this.windAcc += dt * 18;
        const [wx, wy] = this.windDir;
        while (this.windAcc >= 1) {
          this.windAcc -= 1;
          const map = this.map;
          const x = Math.random() * (map.w + 6) - 3, y = Math.random() * (map.h + 6) - 3;
          this.particles.emit(this.wx(x), 0.3 + Math.random() * 1.2, this.wz(y), wx * 3, 0, wy * 3, 1.6, 0.7, 0xffffff, T_LEAF, 0, 1);
        }
      }
      this.updateBalls(dt);
    } else if (this.lobbyGroup) {
      this.lobbyGroup.rotation.y = t * 0.12;
    }

    // rings
    for (let i = this.rings.length - 1; i >= 0; i--) {
      const r = this.rings[i];
      r.t += dt;
      const f = Math.min(1, r.t / r.dur);
      r.mesh.scale.setScalar(r.from + (r.to - r.from) * (1 - (1 - f) * (1 - f)));
      (r.mesh.material as THREE.MeshBasicMaterial).opacity = 0.9 * (1 - f);
      if (f >= 1) {
        r.mesh.removeFromParent();
        r.mesh.geometry.dispose();
        (r.mesh.material as THREE.Material).dispose();
        this.rings.splice(i, 1);
      }
    }
    // floating texts
    for (let i = this.floats.length - 1; i >= 0; i--) {
      const f = this.floats[i];
      f.t += dt;
      const k = f.t / f.dur;
      const sp = this.toScreen(f.x, f.y, f.z + k * 1.2);
      const scale = k < 0.15 ? 0.6 + (k / 0.15) * 0.5 : 1.1 - Math.min(0.1, (k - 0.15));
      f.el.style.transform = `translate(${sp.x.toFixed(1)}px,${sp.y.toFixed(1)}px) translate(-50%,-50%) scale(${scale.toFixed(3)})`;
      f.el.style.opacity = String(k > 0.7 ? Math.max(0, 1 - (k - 0.7) / 0.3) : 1);
      if (k >= 1) {
        f.el.remove();
        this.floats.splice(i, 1);
      }
    }

    this.particles.update(dt);

    // camera
    if (this.lobbyMode) {
      this.wantPos.set(Math.sin(t * 0.05) * 2, 7.5, 11);
      this.wantTarget.set(0, 0.3, 0);
    }
    const k = Math.min(1, dt * 4);
    this.camPos.lerp(this.wantPos, k);
    this.camTarget.lerp(this.wantTarget, k);
    this.camera.position.copy(this.camPos);
    if (this.shakeAmt > 0.001) {
      const s = this.shakeAmt * 0.25;
      this.camera.position.x += (Math.random() - 0.5) * s;
      this.camera.position.y += (Math.random() - 0.5) * s;
      this.camera.position.z += (Math.random() - 0.5) * s;
      this.shakeAmt *= Math.pow(0.02, dt);
    }
    this.camera.up.set(0, 1, 0);
    if (this.drunk) {
      this.camera.position.x += Math.sin(t * 1.3) * 0.5;
      this.camera.position.z += Math.cos(t * 1.1) * 0.4;
    }
    this.camera.lookAt(this.camTarget);
    if (this.drunk) this.camera.rotateZ(Math.sin(t * 0.9) * 0.06);
    // keep the sun's shadow centred on the course
    this.sun.position.copy(this.camTarget).add(tmpV.set(-8, 18, 10));
    this.sun.target.position.copy(this.camTarget);
    this.renderer.render(this.scene, this.camera);
  }
}

function escapeHtml(s: string) {
  return s.replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]!);
}
