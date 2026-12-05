// Ball skins drawn on a canvas. The canvas is 2:1 (equirectangular) so it wraps a sphere; the
// middle of the canvas is the "face" of the ball, so it also works as a flat 2D preview
// (show it in a circle with background-size: cover).

function shade(hex: string, f: number): string {
  const n = parseInt(hex.slice(1), 16);
  let r = (n >> 16) & 255, g = (n >> 8) & 255, b = n & 255;
  if (f >= 0) {
    r += (255 - r) * f; g += (255 - g) * f; b += (255 - b) * f;
  } else {
    r *= 1 + f; g *= 1 + f; b *= 1 + f;
  }
  return `rgb(${r | 0},${g | 0},${b | 0})`;
}

function star(c: CanvasRenderingContext2D, x: number, y: number, r: number, points = 5, inner = 0.45) {
  c.beginPath();
  for (let i = 0; i < points * 2; i++) {
    const a = -Math.PI / 2 + (i * Math.PI) / points;
    const rr = i % 2 === 0 ? r : r * inner;
    c.lineTo(x + Math.cos(a) * rr, y + Math.sin(a) * rr);
  }
  c.closePath();
  c.fill();
}

function seeded(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function ballCanvas(color: string, skin: string, size = 256): HTMLCanvasElement {
  const W = size, H = size / 2;
  const cv = document.createElement("canvas");
  cv.width = W;
  cv.height = H;
  const c = cv.getContext("2d")!;
  const cx = W / 2, cy = H / 2;
  const rnd = seeded(W + skin.length * 97 + parseInt(color.slice(1) || "0", 16));
  c.fillStyle = color;
  c.fillRect(0, 0, W, H);
  switch (skin) {
    case "stripe": {
      c.fillStyle = "#ffffff";
      c.fillRect(0, 0, W, H);
      c.fillStyle = color;
      c.fillRect(0, H * 0.28, W, H * 0.44);
      c.fillStyle = "#ffffff";
      c.beginPath();
      c.arc(cx, cy, H * 0.16, 0, Math.PI * 2);
      c.fill();
      break;
    }
    case "dots": {
      c.fillStyle = "rgba(255,255,255,0.92)";
      for (let y = 0; y < 5; y++)
        for (let x = 0; x < 10; x++) {
          const px = (x + (y % 2) * 0.5) * (W / 10);
          const py = (y + 0.5) * (H / 5);
          c.beginPath();
          c.arc(px, py, H * 0.055, 0, Math.PI * 2);
          c.fill();
        }
      break;
    }
    case "star": {
      c.fillStyle = "#ffffff";
      star(c, cx, cy, H * 0.3);
      c.fillStyle = shade(color, 0.5);
      star(c, cx - W / 2 + 2, cy, H * 0.22);
      star(c, cx + W / 2 - 2, cy, H * 0.22);
      break;
    }
    case "eight": {
      c.fillStyle = "#ffffff";
      c.beginPath();
      c.arc(cx, cy, H * 0.26, 0, Math.PI * 2);
      c.fill();
      c.fillStyle = "#111";
      c.font = `bold ${H * 0.34}px system-ui, sans-serif`;
      c.textAlign = "center";
      c.textBaseline = "middle";
      c.fillText("8", cx, cy + H * 0.02);
      break;
    }
    case "swirl": {
      c.strokeStyle = shade(color, 0.6);
      c.lineWidth = H * 0.08;
      for (let k = 0; k < 6; k++) {
        c.beginPath();
        for (let x = 0; x <= W; x += 4) c.lineTo(x, ((k * H) / 3 + x * 0.5 + Math.sin(x / 18) * 10) % (H * 2) - H * 0.5);
        c.stroke();
      }
      break;
    }
    case "galaxy": {
      const g = c.createLinearGradient(0, 0, W, H);
      g.addColorStop(0, "#14002e");
      g.addColorStop(0.5, shade(color, -0.55));
      g.addColorStop(1, "#05001a");
      c.fillStyle = g;
      c.fillRect(0, 0, W, H);
      for (let i = 0; i < 26; i++) {
        const gx = rnd() * W, gy = rnd() * H, r = 6 + rnd() * 18;
        const rg = c.createRadialGradient(gx, gy, 0, gx, gy, r);
        rg.addColorStop(0, shade(color, 0.2).replace("rgb", "rgba").replace(")", ",0.45)"));
        rg.addColorStop(1, "rgba(0,0,0,0)");
        c.fillStyle = rg;
        c.fillRect(gx - r, gy - r, r * 2, r * 2);
      }
      c.fillStyle = "#fff";
      for (let i = 0; i < 90; i++) c.fillRect(rnd() * W, rnd() * H, rnd() < 0.15 ? 2 : 1, rnd() < 0.15 ? 2 : 1);
      break;
    }
    case "gold": {
      const g = c.createLinearGradient(0, 0, 0, H);
      g.addColorStop(0, "#fff4b0");
      g.addColorStop(0.35, "#ffd54a");
      g.addColorStop(0.6, "#c98a00");
      g.addColorStop(1, "#ffe680");
      c.fillStyle = g;
      c.fillRect(0, 0, W, H);
      c.fillStyle = "rgba(255,255,255,0.35)";
      for (let i = 0; i < 40; i++) {
        c.beginPath();
        c.arc(rnd() * W, rnd() * H, 2 + rnd() * 3, 0, Math.PI * 2);
        c.fill();
      }
      break;
    }
    case "rainbow": {
      for (let i = 0; i < 12; i++) {
        c.fillStyle = `hsl(${i * 30},90%,60%)`;
        c.fillRect(0, (i * H) / 12, W, H / 12 + 1);
      }
      break;
    }
    case "diamond": {
      const s = H / 4;
      for (let y = 0; y < 5; y++)
        for (let x = 0; x < 9; x++) {
          const px = x * (W / 8), py = y * s;
          c.fillStyle = (x + y) % 2 ? "#bff6ff" : "#7fe3f5";
          c.beginPath();
          c.moveTo(px, py - s / 2);
          c.lineTo(px + W / 16, py);
          c.lineTo(px, py + s / 2);
          c.lineTo(px - W / 16, py);
          c.closePath();
          c.fill();
        }
      c.fillStyle = "rgba(255,255,255,0.8)";
      for (let i = 0; i < 20; i++) star(c, rnd() * W, rnd() * H, 2 + rnd() * 3, 4, 0.3);
      break;
    }
    default: {
      // solid: subtle dimples
      c.fillStyle = shade(color, -0.08);
      for (let y = 0; y < 8; y++)
        for (let x = 0; x < 16; x++) {
          c.beginPath();
          c.arc((x + (y % 2) * 0.5) * (W / 16), (y + 0.5) * (H / 8), H * 0.025, 0, Math.PI * 2);
          c.fill();
        }
    }
  }
  // soft highlight band for a glossy look in flat previews
  const hl = c.createRadialGradient(cx - H * 0.15, cy - H * 0.2, 0, cx - H * 0.15, cy - H * 0.2, H * 0.5);
  hl.addColorStop(0, "rgba(255,255,255,0.28)");
  hl.addColorStop(1, "rgba(255,255,255,0)");
  c.fillStyle = hl;
  c.fillRect(0, 0, W, H);
  return cv;
}
