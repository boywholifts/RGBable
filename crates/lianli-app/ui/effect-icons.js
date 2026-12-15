// Effect icons: small pixel scenes that act out each effect, still until hovered.

const ICON_PX = 16;

function iconPx(g, x, y, c) {
  if (x < 0 || y < 0 || x >= ICON_PX || y >= ICON_PX || !c) return;
  g.fillStyle = c;
  g.fillRect(x, y, 1, 1);
}

function iconSprite(g, rows, pal, ox = 0, oy = 0) {
  rows.forEach((r, y) => [...r].forEach((ch, x) => iconPx(g, x + ox, y + oy, pal[ch])));
}

const ICON_CLOUD = ["....aaa.........", "..aaaaaaa.aa....", ".aaaaaaaaaaaa...", "abbbbbbbbbbbbb..", "abbbbbbbbbbbbbb.", ".bbbbbbbbbbbbb.."];
const ICON_HEART = [".aa...aa.", "aaaa.aaaa", "aaaaaaaaa", "aaaaaaaaa", ".aaaaaaa.", "..aaaaa..", "...aaa...", "....a...."];
const ICON_HEART_SMALL = ["..a..a...", ".aaaaaa..", ".aaaaaa..", "..aaaa...", "...aa...."];

/// Each scene draws one moment `t` (seconds) of its loop; `still` is the moment shown at rest.
const EFFECT_ICONS = {
  drizzle: {
    still: 0.5,
    draw(g, t) {
      iconSprite(g, ICON_CLOUD, { a: "#ece8ff", b: "#b4aade" }, 1, 2);
      [3, 6, 9, 12].forEach((x, i) => {
        const y = Math.floor(8 + ((t * 8 + i * 2.7) % 7));
        iconPx(g, x, y, "#7fe8ff");
        iconPx(g, x, y - 1, "#2f8fd8");
      });
      const s = Math.floor(t * 4) % 4;
      [[2, 15], [13, 15]].forEach(([x, y], i) => {
        if ((s + i) % 2) {
          iconPx(g, x - 1, y, "#2f8fd8");
          iconPx(g, x + 1, y, "#2f8fd8");
        } else iconPx(g, x, y, "#7fe8ff");
      });
    },
  },
  rainbow: {
    still: 0.4,
    draw(g, t) {
      [0, 28, 52, 120, 205, 265].forEach((h, i) => {
        const r = 7 - i;
        for (let a = 0; a <= 60; a++) {
          const an = Math.PI + (a / 60) * Math.PI;
          const x = Math.round(7.5 + r * Math.cos(an));
          const y = Math.round(12.5 + r * Math.sin(an));
          if (y <= 12) iconPx(g, x, y, `hsl(${(h + t * 40) % 360},95%,${58 - i * 2}%)`);
        }
      });
      iconSprite(g, ["..aaa.", "aaaaaa", "bbbbbb"], { a: "#ece8ff", b: "#b4aade" }, -1, 11);
      iconSprite(g, [".aaa..", "aaaaaa", "bbbbbb"], { a: "#ece8ff", b: "#b4aade" }, 11, 11);
      const [sx, sy] = [[3, 2], [13, 3], [8, 1]][Math.floor(t * 3) % 3];
      iconPx(g, sx, sy, "#fff");
      for (const [dx, dy] of [[1, 0], [-1, 0], [0, 1], [0, -1]]) iconPx(g, sx + dx, sy + dy, "rgba(255,255,255,.45)");
    },
  },
  meteor: {
    still: 0.8,
    draw(g, t) {
      for (const [x, y] of [[2, 2], [12, 1], [14, 7], [1, 10], [10, 14], [5, 13], [7, 4]]) {
        iconPx(g, x, y, Math.floor(t * 2.5 + x * 0.7) % 3 ? "#4a4068" : "#d8d0ff");
      }
      const p = (t * 0.75) % 1.5;
      const hx = Math.round(-3 + p * 16);
      const hy = Math.round(13 - p * 12);
      ["#ffffff", "#fff0b0", "#ffc860", "#ff8c3c", "#e0502a", "#9a2e22", "#5a1d1a"].forEach((c, k) => {
        iconPx(g, hx - k, hy + k, c);
        if (k < 4) iconPx(g, hx - k + 1, hy + k, c);
        if (k < 2) iconPx(g, hx - k, hy + k - 1, c);
      });
    },
  },
  breathing: {
    still: 1.06,
    draw(g, t) {
      const s = 0.5 - 0.5 * Math.cos(t * 2.1);
      if (s > 0.15) {
        for (let y = 3; y < 15; y++) {
          for (let x = 2; x < 14; x++) {
            const d = Math.hypot(x - 7.5, y - 9);
            if (d < 4 + s * 3.2 && d > 3) iconPx(g, x, y, `hsla(272,90%,60%,${(s - 0.15) * 0.35 * (1 - (d - 3) / (1 + s * 3.2))})`);
          }
        }
      }
      iconSprite(g, ["......aa........", ".....a..a.......", "......aa........", "....bbbbbb......"], { a: "#6c6488", b: "#4a4266" }, 2, 0);
      const l = 18 + s * 55;
      iconSprite(g, ["c....c.", "cdddddc", "cdeeedc", "cdeeedc", "cdeeedc", "cdddddc", "bbbbbbb"], {
        b: "#4a4266",
        c: "#4a4266",
        d: `hsl(272,85%,${l * 0.75}%)`,
        e: `hsl(280,90%,${Math.min(92, l + 12)}%)`,
      }, 4, 4);
    },
  },
  fire: {
    still: 0.3,
    draw(g, t) {
      iconSprite(g, ["..aa......aa..", "aaaabbbbbbaaaa", ".bbbbaaaabbbb.", "..aa......aa.."], { a: "#7a4a2a", b: "#5a361f" }, 1, 11);
      const f = Math.floor(t * 8);
      for (let x = 4; x < 12; x++) {
        const h = 3 + Math.round(3.2 * Math.abs(Math.sin(x * 1.7 + f * 0.9)) + (x > 5 && x < 10 ? 2 : 0));
        for (let k = 0; k < h; k++) {
          const c = k >= h - 1 ? "#ffe27a" : k > h * 0.55 ? "#ffa63c" : k > h * 0.25 ? "#f0602a" : "#c23a2a";
          iconPx(g, x, 11 - k, c);
        }
      }
      if (f % 3 === 0) iconPx(g, 5 + (f % 6), 2 + (f % 3), "#ffd27a");
    },
  },
  heartbeat: {
    still: 0.05,
    draw(g, t) {
      const ph = (t * 1.1) % 1;
      const big = ph < 0.12 || (ph > 0.22 && ph < 0.32);
      if (ph < 0.6) {
        const r = 2 + ph * 14;
        for (let a = 0; a < 40; a++) {
          const an = (a / 40) * Math.PI * 2;
          iconPx(g, Math.round(7.5 + r * Math.cos(an)), Math.round(7.5 + r * Math.sin(an)), `rgba(255,90,120,${0.5 - ph * 0.8})`);
        }
      }
      if (big) {
        iconSprite(g, ICON_HEART, { a: "#ff3d6e" }, 3, 4);
        iconPx(g, 4, 5, "#ffc0d0");
        iconPx(g, 5, 5, "#ffc0d0");
      } else iconSprite(g, ICON_HEART_SMALL, { a: "#c22a52" }, 4, 6);
    },
  },
  aurora: {
    still: 0.6,
    draw(g, t) {
      for (const [x, y] of [[2, 1], [13, 2], [8, 1], [15, 5]]) iconPx(g, x, y, "#b8b0e0");
      for (let b = 0; b < 3; b++) {
        for (let x = 0; x < ICON_PX; x++) {
          const top = 2 + b * 2 + Math.round(Math.sin(x * 0.6 + t * 1.6 + b * 1.3) * 1.6);
          const len = 4 + Math.round(Math.sin(x * 0.9 + t * 2 + b) * 1.5);
          const h = [150, 175, 275][b];
          for (let k = 0; k < len; k++) iconPx(g, x, top + k, `hsla(${h},90%,${55 - k * 6}%,${0.85 - k * 0.16})`);
        }
      }
      iconSprite(g, ["......a.........", "....aaaa.....a..", "..aaaaaaaa..aaa.", "aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb"], { a: "#2a2440", b: "#1b1729" }, 0, 11);
    },
  },
  police: {
    still: 0,
    draw(g, t) {
      const on = Math.floor(t * 6) % 2 === 0;
      iconSprite(g, ["..bbbbbbbbbbbb..", ".bbbbbbbbbbbbbb.", "cccccccccccccccc"], { b: "#3a3452", c: "#2a2440" }, 0, 12);
      iconSprite(g, ["..aaaa", ".aaaaa", "aaaaaa", "aaaaaa"], { a: on ? "#ff3b47" : "#5a1a22" }, 2, 8);
      iconSprite(g, ["aaaa..", "aaaaa.", "aaaaaa", "aaaaaa"], { a: on ? "#2a1a5a" : "#3d6bff" }, 8, 8);
      iconPx(g, 4, 9, on ? "#ffb0b6" : "#7a2a32");
      iconPx(g, 11, 9, on ? "#3a3a6a" : "#a8c0ff");
      for (let k = 0; k < 4; k++) {
        if (on) {
          iconPx(g, 1 - k, 7 - k, "rgba(255,59,71,.6)");
          iconPx(g, 2 + k, 6 - k, "rgba(255,59,71,.4)");
        } else {
          iconPx(g, 14 + k, 7 - k, "rgba(61,107,255,.6)");
          iconPx(g, 13 - k, 6 - k, "rgba(61,107,255,.4)");
        }
      }
    },
  },
  static: {
    still: 0,
    draw(g, t) {
      const glow = 0.85 + 0.15 * Math.sin(t * 9);
      for (let y = 0; y < 12; y++) {
        for (let x = 1; x < 15; x++) {
          const d = Math.hypot(x - 7.5, y - 5.5);
          if (d > 4.6 && d < 7) iconPx(g, x, y, `rgba(255,214,120,${(0.32 * (7 - d) / 2.4) * glow})`);
        }
      }
      iconSprite(g, ["....aaaa....", "...abbbba...", "..abbccbba..", "..abccccba..", "..abbccbba..", "...abbbba...", "....abba....", "....dddd....", "....eeee....", "....dddd....", ".....ee....."], {
        a: "#ffe9a8",
        b: `hsl(45,100%,${62 + glow * 8}%)`,
        c: "#fffbe6",
        d: "#8a8299",
        e: "#5e5770",
      }, 2, 1);
    },
  },
  strobe: {
    still: 0.02,
    draw(g, t) {
      const on = (t * 5) % 1 < 0.22;
      iconSprite(g, [".....aaaa.......", "aaaaaaaaaaaaaaa.", "abbbbbbbbbbbbba.", "abbbbccccbbbbba.", "abbbcddddcbbbba.", "abbbcddddcbbbba.", "abbbbccccbbbbba.", "abbbbbbbbbbbbba.", "aaaaaaaaaaaaaaa."], {
        a: "#4a4266",
        b: "#2c2740",
        c: "#6c6488",
        d: "#120f1a",
      }, 0, 6);
      iconSprite(g, ["ee", "ee"], { e: on ? "#ffffff" : "#8a8299" }, 11, 7);
      if (on) {
        for (const [x, y] of [[12, 5], [12, 4], [14, 5], [15, 4], [10, 5], [9, 4], [12, 3], [15, 6], [9, 6]]) iconPx(g, x, y, "#fff8d8");
        iconPx(g, 12, 2, "rgba(255,255,255,.6)");
      }
    },
  },
  scanner: {
    still: 0.4,
    draw(g, t) {
      for (const [x, y] of [[1, 2], [14, 1], [4, 0], [12, 4]]) iconPx(g, x, y, "#4a4068");
      // the beam swings round: long when it points sideways, short as it turns toward you
      const dir = Math.sin(t * 2.4);
      const side = dir < 0 ? -1 : 1;
      const reach = 2 + Math.round(Math.abs(dir) * 6);
      for (let k = 1; k <= reach; k++) {
        const x = 8 + side * (k + 1);
        const spread = Math.floor(k / 3);
        for (let w = -spread; w <= spread; w++) iconPx(g, x, 4 + w, `rgba(255,236,150,${0.85 - (k / (reach + 1)) * 0.6})`);
      }
      iconSprite(g, ["...aa...", "..abba..", "..cccc..", "..dddd..", "..cccc..", ".ddddddd", ".cccccc.", "dddddddd", "eeeeeeee"], {
        a: "#6c6488",
        b: "#fff3b0",
        c: "#f2eef8",
        d: "#e0485a",
        e: "#2a2440",
      }, 4, 3);
      for (let x = 0; x < 16; x++) iconPx(g, x, 15, Math.floor(t * 3 + x) % 5 ? "#1f3a66" : "#2f5a9a");
    },
  },
  ripple: {
    still: 0.78,
    draw(g, t) {
      // seen from above: rings spreading out over the water from where a drop landed
      for (let y = 0; y < 16; y++) for (let x = 0; x < 16; x++) iconPx(g, x, y, (x * 3 + y * 5) % 11 ? "#173a6a" : "#1c4680");
      const p = (t * 0.7) % 1;
      for (let ring = 0; ring < 3; ring++) {
        const r = p * 10 - ring * 2.6;
        if (r < 2 || r > 9) continue;
        const fade = 1 - r / 9;
        for (let y = 0; y < 16; y++) {
          for (let x = 0; x < 16; x++) {
            const d = Math.hypot(x - 7.5, y - 7.5);
            if (Math.abs(d - r) < 0.6) iconPx(g, x, y, `rgba(170,230,255,${0.25 + fade * 0.7})`);
            else if (Math.abs(d - (r - 0.9)) < 0.45) iconPx(g, x, y, `rgba(10,30,60,${fade * 0.55})`);
          }
        }
      }
      if (p < 0.12) for (const [x, y] of [[7, 7], [8, 7], [7, 8], [8, 8]]) iconPx(g, x, y, "#e8fbff");
    },
  },
  twinkle: {
    still: 0.3,
    draw(g, t) {
      iconSprite(g, ["a..a.....a...a..", "aa.aa..a.aa.aa.a", "aaaaaa.aaaaaaaaa", "bbbbbbbbbbbbbbbb"], { a: "#1f3a2a", b: "#142619" }, 0, 12);
      for (let i = 0; i < 7; i++) {
        const ph = (t * 0.9 + i * 0.37) % 1;
        const x = Math.round(1 + ((i * 5.3 + Math.sin(t * 0.7 + i) * 1.2) % 14));
        const y = Math.round(2 + ((i * 3.7) % 9) + Math.sin(t * 1.3 + i * 2) * 0.8);
        if (ph < 0.45) {
          const l = Math.sin((ph / 0.45) * Math.PI);
          iconPx(g, x, y, `hsla(70,100%,${55 + l * 25}%,${0.35 + l * 0.65})`);
          if (l > 0.7) for (const [dx, dy] of [[1, 0], [-1, 0], [0, 1], [0, -1]]) iconPx(g, x + dx, y + dy, "rgba(220,255,120,.3)");
        }
      }
    },
  },
  fill: {
    still: 0.45,
    draw(g, t) {
      const p = (t * 0.45) % 1;
      const level = p < 0.7 ? p / 0.7 : 1 - (p - 0.7) / 0.3;
      const top = Math.round(14 - level * 10);
      for (let y = top; y <= 14; y++) for (let x = 5; x <= 10; x++) iconPx(g, x, y, `hsl(${280 - (14 - y) * 9},85%,${y === top ? 70 : 55}%)`);
      for (let y = 2; y <= 15; y++) {
        iconPx(g, 4, y, "#b4aade");
        iconPx(g, 11, y, "#b4aade");
      }
      for (let x = 4; x <= 11; x++) iconPx(g, x, 15, "#b4aade");
      iconPx(g, 6, 4, "rgba(255,255,255,.5)");
      iconPx(g, 6, 5, "rgba(255,255,255,.35)");
      if (p < 0.7) for (let y = 0; y < top; y++) if ((y + Math.floor(t * 12)) % 3) iconPx(g, 8, y, `hsl(${280 - level * 60},85%,62%)`);
    },
  },
  key_rain: {
    still: 0.5,
    draw(g, t) {
      for (let x = 0; x < 16; x += 2) {
        const speed = 6 + ((x * 7) % 5);
        const head = ((t * speed + x * 3.1) % 24) - 4;
        for (let k = 0; k < 7; k++) {
          const y = Math.floor(head) - k;
          const c = k === 0 ? "#d8ffd8" : `hsl(130,90%,${52 - k * 6}%)`;
          if ((x * 13 + y * 7) % 5 !== 0 || k === 0) iconPx(g, x + ((y + x) % 2), y, c);
        }
      }
    },
  },
  color_cycle: {
    still: 0.3,
    draw(g, t) {
      for (let x = 0; x < 6; x++) iconPx(g, x, 9, "#f2eef8");
      for (let x = 0; x < 6; x++) iconPx(g, x, 10, "rgba(242,238,248,.4)");
      const hue = (t * 90) % 360;
      for (let k = 0; k < 7; k++) {
        const x = 10 + k;
        for (let w = -1 - Math.floor(k / 3); w <= 1 + Math.floor(k / 3); w++) iconPx(g, x, 9 + w - Math.floor(k / 2), `hsl(${(hue + w * 28 + 360) % 360},100%,${60 - Math.abs(w) * 6}%)`);
      }
      iconSprite(g, ["....a....", "...aba...", "...abba..", "..abbba..", "..abbbba.", ".abbbbba.", ".abbbbbba", "aaaaaaaaa"], { a: "#cfc6ff", b: "rgba(160,150,220,.35)" }, 3, 5);
    },
  },
  rainbow_wave: {
    still: 0.2,
    draw(g, t) {
      for (let x = 0; x < 16; x++) {
        const base = 5 + Math.round(Math.sin(x * 0.55 - t * 3.2) * 2.4);
        for (let b = 0; b < 6; b++) iconPx(g, x, base + b, `hsl(${(b * 55 + x * 8 + t * 40) % 360},95%,58%)`);
      }
    },
  },
  wave: {
    still: 0.35,
    draw(g, t) {
      const off = t * 5;
      for (let x = 0; x < 16; x++) {
        const crest = 8 + Math.round(Math.sin((x + off) * 0.5) * 2.2);
        for (let y = crest; y < 16; y++) iconPx(g, x, y, y === crest ? "#cdf3ff" : y < crest + 2 ? "#4fb6e8" : y < crest + 4 ? "#2a7fd0" : "#1b4f9a");
        if (Math.sin((x + off) * 0.5) > 0.85) iconPx(g, x, crest - 1, "#ffffff");
      }
    },
  },
  runway: {
    still: 0.3,
    draw(g, t) {
      for (let y = 6; y < 16; y++) {
        const half = 1 + (y - 6) * 0.75;
        for (let x = Math.round(8 - half); x <= Math.round(7 + half); x++) iconPx(g, x, y, "#2a2440");
        if (y % 2 === 0) iconPx(g, 7, y, "#6c6488");
      }
      const lead = (t * 2.2) % 1;
      for (let k = 0; k < 5; k++) {
        const d = (lead + k / 5) % 1;
        const y = Math.round(6 + d * 9);
        const half = 1 + (y - 6) * 0.75;
        const l = 40 + (1 - Math.abs(d - lead)) * 40;
        iconPx(g, Math.round(7.5 - half) - 1, y, `hsl(40,100%,${l}%)`);
        iconPx(g, Math.round(7.5 + half), y, `hsl(40,100%,${l}%)`);
      }
      for (const [x, y] of [[2, 1], [12, 2], [6, 0]]) iconPx(g, x, y, "#4a4068");
    },
  },
  starry_night: {
    still: 0.6,
    draw(g, t) {
      // after Van Gogh: a swirling blue sky, haloed stars and moon, a cypress and a village
      const blues = ["#1b2f6b", "#24408a", "#2f56a8", "#4a78c8", "#7fa6e0"];
      for (let y = 0; y < 11; y++) {
        for (let x = 0; x < 16; x++) {
          const swirl = Math.sin((x + y * 0.6) * 0.9 - t * 1.6) + Math.sin(Math.hypot(x - 7, y - 5) * 1.3 - t * 2.2);
          iconPx(g, x, y, blues[Math.max(0, Math.min(4, Math.round(swirl + 2)))]);
        }
      }
      const glow = 0.6 + 0.4 * Math.sin(t * 2.5);
      for (const [cx, cy, r] of [[12.5, 3, 2.6], [5, 2, 1.3], [8, 6, 1.1], [3, 7, 1]]) {
        for (let y = 0; y < 11; y++) {
          for (let x = 0; x < 16; x++) {
            const d = Math.hypot(x - cx, y - cy);
            if (d < r * 0.6) iconPx(g, x, y, "#fff1a0");
            else if (d < r + 0.6) iconPx(g, x, y, `rgba(240,210,90,${0.55 * glow})`);
          }
        }
      }
      iconSprite(g, [".aa.", "ab..", "ab..", "ab..", ".aa."], { a: "#ffe27a", b: "#f2c43c" }, 11, 1);
      for (let y = 9; y < 16; y++) for (let x = 0; x < 16; x++) iconPx(g, x, y, y < 11 ? "#22305a" : "#152040");
      iconSprite(g, ["..a.......a.....", ".aab..a..aab..a.", ".bbb.aab.bbb.aab", ".bcb.bbb.bcb.bbb"], { a: "#3a3a52", b: "#2a2a40", c: "#ffd060" }, 0, 12);
      iconSprite(g, ["..a..", "..a..", ".aba.", ".aba.", ".aba.", "aabaa", "aabaa", "abbba", "abbba", "abbba", "aabaa", ".aaa.", ".aaa."], { a: "#14261a", b: "#21402a" }, 0, 3);
    },
  },
};

function iconLine(g, x0, y0, x1, y1, c) {
  const n = Math.max(Math.abs(x1 - x0), Math.abs(y1 - y0), 1);
  for (let i = 0; i <= n; i++) iconPx(g, Math.round(x0 + ((x1 - x0) * i) / n), Math.round(y0 + ((y1 - y0) * i) / n), c);
}

const iconHue = (h, l = 60, a = 1) => `hsla(${((h % 360) + 360) % 360},88%,${l}%,${a})`;

/// A row of keycaps for the keyboard effects: `lit(col, row)` gives each key's color or null.
function iconKeys(g, lit) {
  for (let row = 0; row < 4; row++) {
    for (let col = 0; col < 5; col++) {
      const x = 1 + col * 3, y = 3 + row * 3;
      const c = lit(col, row) || "#2c2840";
      iconPx(g, x, y, c);
      iconPx(g, x + 1, y, c);
      iconPx(g, x, y + 1, "#1a1726");
      iconPx(g, x + 1, y + 1, "#1a1726");
    }
  }
}

// Lian Li's own effects, keyed "lianli:<Mode>"
Object.assign(EFFECT_ICONS, {
  "lianli:RainbowMorph": {
    still: 0.6,
    draw(g, t) {
      // a lava lamp whose blobs drift through the rainbow
      for (let y = 2; y <= 13; y++) {
        const w = y < 4 || y > 11 ? 2 : 3;
        for (let x = 8 - w; x < 8 + w; x++) iconPx(g, x, y, iconHue(t * 60 + y * 12, 22));
      }
      for (let k = 0; k < 3; k++) {
        const by = 11 - ((t * 1.4 + k * 2.6) % 8);
        for (const [dx, dy] of [[0, 0], [1, 0], [0, 1], [1, 1], [-1, 0]]) iconPx(g, 7 + (k % 2) + dx, Math.round(by) + dy, iconHue(t * 60 + k * 90, 60));
      }
      iconSprite(g, ["..aaaa..", ".aaaaaa."], { a: "#4a4068" }, 4, 0);
      iconSprite(g, [".aaaaaa.", "aaaaaaaa"], { a: "#4a4068" }, 4, 14);
    },
  },
  "lianli:Render": {
    still: 0.55,
    draw(g, t) {
      // a paint roller covering a wall stripe by stripe
      const p = (t * 0.5) % 1;
      const x = Math.round(1 + p * 13);
      for (let y = 2; y < 12; y++) for (let c = 1; c < x; c++) iconPx(g, c, y, iconHue(280 - c * 6, 55));
      for (let y = 2; y < 12; y++) iconPx(g, x, y, "#e8e0ff");
      iconPx(g, x + 1, 2, "#b4aade");
      iconPx(g, x + 1, 11, "#b4aade");
      iconLine(g, x + 1, 7, x + 2, 7, "#8a80b0");
      iconLine(g, x + 2, 7, x + 2, 15, "#8a80b0");
    },
  },
  "lianli:Stack": {
    still: 0.55,
    draw(g, t) {
      // bricks dropping onto a growing pile
      const n = Math.floor(t * 1.6) % 6;
      const fall = (t * 1.6) % 1;
      const hues = [280, 200, 330, 160, 40, 250];
      for (let k = 0; k < n; k++) {
        const y = 13 - k * 2;
        for (let x = 4; x < 12; x++) iconPx(g, x, y, iconHue(hues[k], x === 4 || x === 11 ? 45 : 58)), iconPx(g, x, y + 1, iconHue(hues[k], 40));
      }
      const top = 13 - n * 2;
      const y = Math.round(fall * top);
      if (n < 6) for (let x = 4; x < 12; x++) iconPx(g, x, y, iconHue(hues[n], 62)), iconPx(g, x, y + 1, iconHue(hues[n], 42));
      iconLine(g, 2, 15, 13, 15, "#4a4068");
    },
  },
  "lianli:ElectricCurrent": {
    still: 0.3,
    draw(g, t) {
      // an arc jumping between two posts, never the same path twice
      const seed = Math.floor(t * 9);
      let y = 7;
      for (let x = 3; x <= 12; x++) {
        const next = 4 + (((seed * 7 + x * 13) % 7) | 0);
        iconLine(g, x, y, x, next, x % 3 ? "#7fe8ff" : "#ffffff");
        y = next;
      }
      for (let k = 0; k < 4; k++) iconPx(g, 2 + ((seed + k * 5) % 12), 2 + ((seed * 3 + k * 7) % 3), "rgba(127,232,255,.5)");
      for (const x of [1, 13]) {
        for (let yy = 5; yy <= 15; yy++) iconPx(g, x, yy, "#6a6088"), iconPx(g, x + 1, yy, "#4a4068");
        iconPx(g, x, 4, "#ffe27a"), iconPx(g, x + 1, 4, "#ffe27a");
      }
    },
  },
  "lianli:Endless": {
    still: 0.2,
    draw(g, t) {
      // a light running round an infinity loop
      const pts = [];
      for (let k = 0; k < 96; k++) {
        const a = (k / 96) * Math.PI * 2;
        pts.push([Math.round(7.5 + 6.5 * Math.cos(a)), Math.round(8 + 4 * Math.sin(2 * a))]);
      }
      pts.forEach(([x, y]) => iconPx(g, x, y, "#3a3458"));
      const head = Math.floor(t * 60) % 96;
      for (let k = 30; k >= 0; k--) {
        const [x, y] = pts[(head - k + 96) % 96];
        iconPx(g, x, y, k === 0 ? "#ffffff" : iconHue(170 + k * 5, 66 - k, 1 - k / 32));
      }
    },
  },
  "lianli:River": {
    still: 0.4,
    draw(g, t) {
      // colored currents winding down between banks
      for (let y = 0; y < 16; y++) {
        const mid = 7.5 + 3 * Math.sin(y * 0.45);
        for (let x = 0; x < 16; x++) {
          const d = Math.abs(x - mid);
          if (d > 4) iconPx(g, x, y, (x + y) % 5 ? "#1d3a24" : "#2a5232");
          else iconPx(g, x, y, iconHue(190 + 40 * Math.sin((y - t * 7) * 0.5), d > 3 ? 30 : 48));
        }
      }
      for (let k = 0; k < 3; k++) {
        const y = Math.floor((t * 6 + k * 5.3) % 16);
        iconPx(g, Math.round(7.5 + 3 * Math.sin(y * 0.45)), y, "#e0f8ff");
      }
    },
  },
  "lianli:Duel": {
    still: 0.62,
    draw(g, t) {
      // two beams charging in from each side and clashing in a spark
      const p = (t * 0.8) % 1;
      const reach = Math.min(7, Math.round(p * 11));
      for (let k = 0; k <= reach; k++) {
        iconPx(g, k, 8, iconHue(0, 60 - (reach - k) * 3)), iconPx(g, k, 7, iconHue(0, 30));
        iconPx(g, 15 - k, 8, iconHue(210, 60 - (reach - k) * 3)), iconPx(g, 15 - k, 7, iconHue(210, 30));
      }
      if (p > 0.62) {
        const r = Math.round((p - 0.62) * 12);
        for (const [dx, dy] of [[0, -1], [0, 1], [1, -1], [-1, 1], [1, 1], [-1, -1]]) iconPx(g, 7 + dx * r, 8 + dy * r, r % 2 ? "#ffffff" : "#ffe27a");
        iconPx(g, 7, 8, "#ffffff"), iconPx(g, 8, 8, "#ffffff");
      }
    },
  },
  "lianli:Pioneer": {
    still: 0.45,
    draw(g, t) {
      // a rocket climbing ahead, leaving its color behind it
      const p = (t * 0.6) % 1;
      const y = Math.round(14 - p * 16);
      for (let k = 1; k < 10; k++) {
        if ((k + Math.floor(t * 10)) % 3 === 0) continue;
        iconPx(g, 7, y + 3 + k, iconHue(280 + k * 10, 60 - k * 4)), iconPx(g, 8, y + 3 + k, iconHue(280 + k * 10, 55 - k * 4));
      }
      iconSprite(g, [".aa.", "abba", "abba", "acca", "c..c"], { a: "#e8e0ff", b: "#7fe8ff", c: "#b4aade" }, 6, y - 2);
      iconPx(g, 7, y + 3, "#ffc860"), iconPx(g, 8, y + 3, "#ff8c3c");
      for (const [x, yy] of [[2, 3], [13, 6], [3, 12], [12, 13]]) iconPx(g, x, yy, "#4a4068");
    },
  },
  "lianli:Hourglass": {
    still: 0.5,
    draw(g, t) {
      // sand running from the top bulb into the bottom one
      const p = (t * 0.35) % 1;
      iconLine(g, 3, 1, 12, 1, "#c8a060"), iconLine(g, 3, 14, 12, 14, "#c8a060");
      const glass = "#8a80b0";
      iconLine(g, 4, 2, 7, 7, glass), iconLine(g, 11, 2, 8, 7, glass), iconLine(g, 7, 8, 4, 13, glass), iconLine(g, 8, 8, 11, 13, glass);
      const topRows = Math.round((1 - p) * 4);
      for (let k = 0; k < topRows; k++) { const y = 6 - k, w = 6 - y + 1; for (let x = 8 - w; x < 8 + w - 0; x++) if (x > 4 && x < 11) iconPx(g, x, y, "#ffd060"); }
      const botRows = Math.round(p * 4);
      for (let k = 0; k < botRows; k++) { const y = 12 - k, w = y - 8; for (let x = 8 - w; x < 8 + w; x++) iconPx(g, x, y, "#f2b43c"); }
      if (p < 0.97) for (let y = 7; y < 12 - botRows + 1; y++) if ((y + Math.floor(t * 12)) % 2) iconPx(g, 7 + (y % 2), y, "#ffe27a");
    },
  },
  "lianli:ShuttleRun": {
    still: 0.3,
    draw(g, t) {
      // a light sprinting back and forth between two cones
      const p = (t * 0.9) % 2;
      const x = Math.round(3 + (p < 1 ? p : 2 - p) * 9);
      const dir = p < 1 ? -1 : 1;
      for (let k = 1; k < 4; k++) iconPx(g, x + dir * k, 9, iconHue(170, 60 - k * 12)), iconPx(g, x + dir * k, 10, iconHue(170, 50 - k * 12));
      iconPx(g, x, 9, "#e0fff8"), iconPx(g, x, 10, "#7fe8d0"), iconPx(g, x + 1, 9, "#7fe8d0"), iconPx(g, x + 1, 10, "#7fe8d0");
      for (const cx of [1, 14]) iconSprite(g, [".a.", ".b.", "aaa"], { a: "#ff8c3c", b: "#ffffff" }, cx - 1, 9);
      iconLine(g, 0, 12, 15, 12, "#4a4068");
    },
  },
  "lianli:GradientRibbon": {
    still: 0.5,
    draw(g, t) {
      // a ribbon waving through a gradient
      for (let x = 0; x < 16; x++) {
        const y = 8 + 3.5 * Math.sin(x * 0.55 - t * 3);
        const twist = Math.cos(x * 0.55 - t * 3);
        const h = 200 + x * 9;
        iconPx(g, x, Math.round(y) - 1, iconHue(h, twist > 0 ? 66 : 40));
        iconPx(g, x, Math.round(y), iconHue(h, twist > 0 ? 56 : 32));
        iconPx(g, x, Math.round(y) + 1, iconHue(h, twist > 0 ? 44 : 24));
      }
    },
  },
  "lianli:Staggered": {
    still: 0.35,
    draw(g, t) {
      // steps lighting one after another, every other one offset
      const lit = Math.floor(t * 5) % 10;
      for (let k = 0; k < 5; k++) {
        const x = 1 + k * 3, y = 12 - k * 2 - (k % 2);
        const on = (k <= lit && lit < 5) || (lit >= 5 && k > lit - 5);
        for (let dx = 0; dx < 3; dx++) iconPx(g, x + dx, y, on ? iconHue(30 + k * 40, 62) : "#2c2840"), iconPx(g, x + dx, y + 1, on ? iconHue(30 + k * 40, 38) : "#1a1726");
        for (let yy = y + 2; yy < 16; yy++) iconPx(g, x + 1, yy, "#1a1726");
      }
    },
  },
  "lianli:Tide": {
    still: 0.25,
    draw(g, t) {
      // water rising and falling up a pier post
      const level = Math.round(9 + 3.5 * Math.sin(t * 1.6));
      for (let y = 2; y < 16; y++) iconPx(g, 7, y, "#6a5040"), iconPx(g, 8, y, "#806050");
      for (let y = 5; y < 16; y += 4) iconPx(g, 8, y, "#4a3a2c");
      for (let x = 0; x < 16; x++) {
        const top = level + Math.round(Math.sin(x * 0.9 + t * 4) * 0.6);
        for (let y = top; y < 16; y++) iconPx(g, x, y, y === top ? "#a0e8ff" : `rgba(47,120,210,${x === 7 || x === 8 ? 0.6 : 1})`);
      }
    },
  },
  "lianli:Mixing": {
    still: 0.4,
    draw(g, t) {
      // two colors swirled together in a bowl
      for (let y = 7; y < 14; y++) {
        for (let x = 2; x < 14; x++) {
          const dx = x - 7.5, dy = (y - 7) * 1.6;
          if (dx * dx + dy * dy > 36) continue;
          const a = Math.atan2(dy, dx) + Math.hypot(dx, dy) * 0.5 - t * 3;
          iconPx(g, x, y, Math.sin(a * 2) > 0 ? iconHue(320, 58) : iconHue(190, 55));
        }
      }
      iconLine(g, 1, 7, 14, 7, "#b4aade");
      iconLine(g, 3, 14, 12, 14, "#8a80b0");
      const sx = Math.round(7.5 + 3 * Math.cos(t * 3)), sy = Math.round(9 + Math.sin(t * 3));
      iconLine(g, sx, sy, sx + 4, 1, "#e8e0ff");
    },
  },
  "lianli:PingPong": {
    still: 0.25,
    draw(g, t) {
      // a ball rallying between two paddles
      const p = (t * 0.8) % 2;
      const q = p < 1 ? p : 2 - p;
      const x = Math.round(3 + q * 9), y = Math.round(9 - Math.sin(q * Math.PI) * 6);
      iconPx(g, x, y, "#ffffff"), iconPx(g, x + 1, y, "#ffe0b0"), iconPx(g, x, y + 1, "#ffe0b0"), iconPx(g, x + 1, y + 1, "#ffc060");
      iconSprite(g, [".a", "aa", "aa", ".b", ".b"], { a: "#e0302a", b: "#c8a060" }, 0, 7);
      iconSprite(g, ["a.", "aa", "aa", "b.", "b."], { a: "#2a70e0", b: "#c8a060" }, 14, 7);
      iconLine(g, 0, 13, 15, 13, "#3a6a48"), iconPx(g, 7, 12, "#e8e0ff"), iconPx(g, 8, 12, "#e8e0ff");
    },
  },
  "lianli:Collide": {
    still: 0.95,
    draw(g, t) {
      // two comets meeting in the middle and bursting
      const p = (t * 0.7) % 1;
      if (p < 0.6) {
        const x = Math.round((p / 0.6) * 6.5);
        for (let k = 0; k < 5; k++) {
          for (const y of [7, 8]) iconPx(g, x - k, y, iconHue(300, 66 - k * 10)), iconPx(g, 15 - x + k, y, iconHue(180, 66 - k * 10));
        }
      } else {
        const r = (p - 0.6) * 18;
        for (let k = 0; k < 16; k++) {
          const a = (k / 16) * Math.PI * 2;
          for (const rr of [r, r * 0.6]) iconPx(g, Math.round(7.5 + Math.cos(a) * rr), Math.round(7.5 + Math.sin(a) * rr), iconHue(k % 2 ? 300 : 180, 72, 1 - (p - 0.6) * 2));
        }
        if (r < 3) for (const [x, y] of [[7, 7], [8, 7], [7, 8], [8, 8]]) iconPx(g, x, y, "#ffffff");
      }
    },
  },
  "lianli:Reflect": {
    still: 0.6,
    draw(g, t) {
      // a beam bouncing off a mirror
      for (let y = 1; y < 15; y++) iconPx(g, 14, y, "#b4aade"), iconPx(g, 15, y, "#6a6088");
      const p = (t * 0.8) % 1;
      const reach = Math.round(p * 26);
      const path = [];
      for (let k = 0; k <= 13; k++) path.push([k, Math.round(2 + k * 0.45)]);
      for (let k = 1; k <= 13; k++) path.push([13 - k, Math.round(7.85 + k * 0.45)]);
      path.slice(0, reach).forEach(([x, y], i) => iconPx(g, x, y, iconHue(i < 14 ? 50 : 200, 66 - Math.max(0, reach - i) * 3)));
      if (reach >= 13 && reach < 18) iconPx(g, 13, 7, "#ffffff"), iconPx(g, 13, 8, "#ffffff");
    },
  },
  "lianli:Wave": {
    still: 0.2,
    draw(g, t) {
      // a wave of light running across a scope
      for (let x = 0; x < 16; x++) iconPx(g, x, 8, "#24203a");
      for (let x = 0; x < 16; x++) {
        const y = Math.round(8 - 4.5 * Math.sin(x * 0.7 - t * 5));
        iconPx(g, x, y, iconHue(150 + x * 4, 62));
        iconPx(g, x, y + 1, iconHue(150 + x * 4, 30));
      }
    },
  },
  "lianli:Paint": {
    still: 0.6,
    draw(g, t) {
      // a brush laying down stroke after stroke of color
      const p = (t * 0.45) % 1;
      const strokes = 3;
      for (let k = 0; k < strokes; k++) {
        const done = Math.min(1, Math.max(0, p * strokes - k));
        const y = 3 + k * 4;
        const end = Math.round(1 + done * 13);
        for (let x = 1; x < end; x++) iconPx(g, x, y, iconHue(300 - k * 90, 58)), iconPx(g, x, y + 1, iconHue(300 - k * 90, 45));
        if (done > 0 && done < 1) {
          iconSprite(g, ["a", "a", "b", "b", "c", "c"], { a: iconHue(300 - k * 90, 62), b: "#d8d8e8", c: "#a06a40" }, end, y - 1);
        }
      }
    },
  },
  key_wave: {
    still: 0.3,
    draw(g, t) {
      // a band of color sweeping along the keys
      iconKeys(g, (col) => {
        const d = Math.abs(((col - t * 4) % 5 + 5) % 5 - 2);
        return d < 1.5 ? iconHue(200 + col * 30 + t * 40, 64 - d * 14) : null;
      });
    },
  },
  key_ripple: {
    still: 0.5,
    draw(g, t) {
      // a ring spreading out from a pressed key
      const r = (t * 3) % 4;
      iconKeys(g, (col, row) => {
        const d = Math.hypot(col - 2, (row - 1.5) * 1.3);
        if (d < 0.5 && r < 1) return "#ffffff";
        return Math.abs(d - r) < 0.45 ? iconHue(280 + r * 20, 66 - r * 8) : null;
      });
    },
  },
  key_highlight: {
    still: 0.45,
    draw(g, t) {
      // keys lighting as they're typed and fading after
      const typed = [[1, 0], [3, 1], [0, 2], [2, 2], [4, 3], [2, 0], [1, 3], [3, 3]];
      iconKeys(g, (col, row) => {
        const i = typed.findIndex(([c, r]) => c === col && r === row);
        if (i < 0) return null;
        const age = ((t * 4 - i) % 8 + 8) % 8;
        return age < 3 ? iconHue(40, 70 - age * 14) : null;
      });
    },
  },
});

/// The icon an effect shows: Lian Li's own versions share their RGBable twin's, the rest have their own.
function iconIdOf(effect) {
  if (!effect) return null;
  const id = effect.kind === "lianli" ? MERGED_MODES[effect.mode] || `lianli:${effect.mode}` : effect.kind;
  return id === "drizzle_over" ? "drizzle" : id;
}

/// The icons of several devices' effects, each once, for a group running more than one.
function iconIdsOf(effects) {
  return [...new Set(effects.map(iconIdOf).filter(Boolean))];
}

/// Up to four effect icons in a 2 × 2 grid, playing together while hovered.
function iconMosaic(ids, hoverTarget) {
  const shown = ids.slice(0, ids.length > 4 ? 3 : 4);
  const cells = shown.map((id) => effectIcon(id, hoverTarget) || el("span", { class: "fx-icon blank" }));
  if (ids.length > 4) cells.push(el("span", { class: "fx-more" }, `+${ids.length - 3}`));
  while (cells.length < 4) cells.push(el("span", { class: "fx-icon blank" }));
  return el("span", { class: "fx-mosaic", "aria-hidden": "true" }, cells);
}

/// The icon for an effect, or null when it doesn't have one yet. It plays while `hoverTarget`
/// (the tile it sits in) is hovered and goes back to its still moment after.
function effectIcon(id, hoverTarget) {
  const icon = EFFECT_ICONS[id];
  if (!icon) return null;
  const canvas = el("canvas", { class: "fx-icon", width: ICON_PX, height: ICON_PX, "aria-hidden": "true" });
  const g = canvas.getContext("2d");
  const draw = (t) => {
    g.clearRect(0, 0, ICON_PX, ICON_PX);
    icon.draw(g, t);
  };
  draw(icon.still);
  let frame = null;
  hoverTarget.addEventListener("pointerenter", () => {
    const start = performance.now() - icon.still * 1000;
    const loop = (now) => {
      draw((now - start) / 1000);
      frame = requestAnimationFrame(loop);
    };
    frame = requestAnimationFrame(loop);
  });
  hoverTarget.addEventListener("pointerleave", () => {
    cancelAnimationFrame(frame);
    draw(icon.still);
  });
  return canvas;
}
