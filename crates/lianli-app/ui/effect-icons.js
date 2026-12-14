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

/// The icon an effect shows: Lian Li's own versions share their RGBable twin's.
function iconIdOf(effect) {
  if (!effect) return null;
  const id = effect.kind === "lianli" ? MERGED_MODES[effect.mode] : effect.kind;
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
