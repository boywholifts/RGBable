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
