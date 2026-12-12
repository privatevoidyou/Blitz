// 生成 Cleaner 品牌图标源图（512x512 RGBA PNG，4x 超采样精确 SDF 渲染，零外部依赖）
// 视觉语言：克制黑曜磨砂超椭圆 + 精密微光玻璃边 + 铂白圆环清扫轨迹（C / 磁盘意象）+ 澄澈四角星芒
import fs from 'node:fs';
import path from 'node:path';
import zlib from 'node:zlib';

const S = 512;
const SS = 4; // 4x4 超采样抗锯齿
const px = Buffer.alloc(S * S * 4);

const clamp = (v, lo, hi) => (v < lo ? lo : v > hi ? hi : v);
const mix = (a, b, t) => a + (b - a) * t;
const smoothstep = (e0, e1, x) => {
  const t = clamp((x - e0) / (e1 - e0), 0, 1);
  return t * t * (3 - 2 * t);
};

// Apple 风格连续超椭圆 SDF（n = 4.8）
function sdSquircle(x, y, r, n = 4.8) {
  const ax = Math.abs(x) / r;
  const ay = Math.abs(y) / r;
  const p = Math.pow(ax, n) + Math.pow(ay, n);
  return (Math.pow(p, 1 / n) - 1) * r;
}

// 开口圆环 SDF（开口朝右上，圆头终端，微渐细雕塑轮廓）
function sdOrbitalArc(x, y, cx, cy, rad, baseHalfW, gapCenterDeg, gapHalfDeg) {
  const dx = x - cx;
  const dy = y - cy;
  const r = Math.hypot(dx, dy);
  const ang = Math.atan2(dy, dx);
  const gapCenter = (gapCenterDeg * Math.PI) / 180;
  const gapHalf = (gapHalfDeg * Math.PI) / 180;

  let diff = ang - gapCenter;
  while (diff > Math.PI) diff -= Math.PI * 2;
  while (diff < -Math.PI) diff += Math.PI * 2;
  const adiff = Math.abs(diff);

  const arcSpan = Math.PI - gapHalf;
  const along = clamp((adiff - gapHalf) / arcSpan, 0, 1);
  const halfW = baseHalfW * (0.86 + 0.14 * smoothstep(0, 0.5, along));

  if (adiff >= gapHalf) {
    return Math.abs(r - rad) - halfW;
  }
  const a1 = gapCenter + gapHalf;
  const a2 = gapCenter - gapHalf;
  const endW = baseHalfW * 0.86;
  const d1 = Math.hypot(dx - Math.cos(a1) * rad, dy - Math.sin(a1) * rad) - endW;
  const d2 = Math.hypot(dx - Math.cos(a2) * rad, dy - Math.sin(a2) * rad) - endW;
  return Math.min(d1, d2);
}

// 精确无伪影四角星芒 SDF（四角圆心位于 (±R, ±R)、半径 rc = R，在 (±R, 0) 与 (0, ±R) 处精确相切收尖，零截断零伪影）
function sdSparkle(x, y, cx, cy, R) {
  const ax = Math.abs(x - cx);
  const ay = Math.abs(y - cy);
  if (ax > R || ay > R) {
    return Math.min(Math.hypot(ax - R, ay), Math.hypot(ax, ay - R));
  }
  const dCut = R - Math.hypot(ax - R, ay - R);
  // 中心微柔化 0.008*R 防止小尺寸缩放时星尖发虚
  return dCut - R * 0.015;
}

function over(dst, sr, sg, sb, sa) {
  const a = clamp(sa, 0, 1);
  if (a <= 0) return dst;
  const outA = a + dst[3] * (1 - a);
  if (outA <= 1e-6) return [0, 0, 0, 0];
  return [
    (sr * a + dst[0] * dst[3] * (1 - a)) / outA,
    (sg * a + dst[1] * dst[3] * (1 - a)) / outA,
    (sb * a + dst[2] * dst[3] * (1 - a)) / outA,
    outA,
  ];
}

function sampleColor(nx, ny) {
  const sqR = 0.90;
  const dSq = sdSquircle(nx, ny, sqR, 4.8);
  const aa = 0.0048;

  // 极克制底部微阴影，使图标在浅色桌面与任务栏上自然悬浮
  let col = [0, 0, 0, 0];
  const dSh = sdSquircle(nx, ny - 0.022, sqR * 0.99, 4.8);
  if (dSh > -0.01 && dSh < 0.085) {
    const shA = (1 - smoothstep(-0.005, 0.082, dSh)) * 0.18;
    col = over(col, 6, 10, 18, shA);
  }

  const bodyMask = 1 - smoothstep(-aa, aa, dSq);
  if (bodyMask <= 1e-5) return col;

  // 1) Linear / macOS 风格深邃黑曜哑光玻璃底色（平滑对角渐变）
  const diag = clamp((nx * 0.55 + ny * 0.85 + 1.0) * 0.5, 0, 1);
  let br = mix(27, 13, diag);
  let bg = mix(33, 16, diag);
  let bb = mix(46, 23, diag);

  // 2) 右上星芒方向冷冰蓝大气散射 + 左下极淡蓝灰冷平衡
  const g1 = Math.exp(-((nx - 0.36) ** 2 + (ny + 0.36) ** 2) * 3.0);
  const g2 = Math.exp(-((nx + 0.45) ** 2 + (ny - 0.48) ** 2) * 2.4);
  br += g1 * 40 + g2 * 10;
  bg += g1 * 88 + g2 * 18;
  bb += g1 * 130 + g2 * 36;

  // 3) 极柔和顶面磨砂玻璃镜面光
  const topLight = (1 - smoothstep(0.1, 1.25, Math.hypot(nx * 0.85 + 0.15, ny + 0.92))) * 0.09;
  br = mix(br, 236, topLight);
  bg = mix(bg, 246, topLight);
  bb = mix(bb, 255, topLight);

  // 4) 精密 1.5px 细玻璃高光内描边（取消厚重浮雕边，呈现现代极简精工感）
  const thinRim = smoothstep(-0.018, -0.006, dSq) * (1 - smoothstep(-0.003, 0.003, dSq));
  const rimDir = clamp(0.42 - nx * 0.28 - ny * 0.52, 0.15, 1.0);
  br = mix(br, 240, thinRim * rimDir * 0.48);
  bg = mix(bg, 248, thinRim * rimDir * 0.48);
  bb = mix(bb, 255, thinRim * rimDir * 0.50);

  let surface = [br, bg, bb, 1];

  // 5) 内部精密微弧（15% 半透冰白，呼应精密磁盘轨道与分层磨砂玻璃）
  const dTrack = sdOrbitalArc(nx, ny, -0.025, 0.025, 0.255, 0.017, -42, 58);
  const trackA = (1 - smoothstep(-aa, aa, dTrack)) * 0.18;
  if (trackA > 1e-4) {
    surface = over(surface, 186, 224, 255, trackA);
  }

  // 6) 主标志：铂白清扫圆环（C 形开口朝右上 -42°，干净利落、大留白）
  const arcCx = -0.025;
  const arcCy = 0.025;
  const arcR = 0.445;
  const arcW = 0.094;
  const dArc = sdOrbitalArc(nx, ny, arcCx, arcCy, arcR, arcW, -42, 46);

  // 圆环下方柔和投影
  const dArcSh = sdOrbitalArc(nx, ny - 0.032, arcCx, arcCy, arcR, arcW, -42, 46);
  const arcShA = (1 - smoothstep(-0.012, 0.085, dArcSh)) * 0.36;
  if (arcShA > 1e-4) {
    surface = over(surface, 4, 8, 16, arcShA);
  }

  // 圆环本体：左上纯粹瓷白 → 右下柔和冰银渐变
  const arcMask = 1 - smoothstep(-aa, aa, dArc);
  if (arcMask > 1e-4) {
    const tG = clamp((nx * 0.52 + ny * 0.62 + 0.68) / 1.36, 0, 1);
    const ar = mix(253, 198, tG);
    const ag = mix(254, 217, tG);
    const ab = mix(255, 240, tG);
    surface = over(surface, ar, ag, ab, arcMask);
  }

  // 7) 右上开口焦点：澄澈冰蓝四角星芒（精确相切收尖，精准留白，零伪影）
  const sx = 0.345;
  const sy = -0.335;
  const starR = 0.275;

  const distStar = Math.hypot(nx - sx, ny - sy);
  const starGlow = Math.exp(-(distStar * distStar) * 11.5) * 0.44;
  if (starGlow > 1e-4) {
    surface = over(surface, 118, 208, 255, starGlow);
  }

  const dStarSh = sdSparkle(nx, ny - 0.024, sx, sy, starR);
  const starShA = (1 - smoothstep(-0.008, 0.065, dStarSh)) * 0.28;
  if (starShA > 1e-4) {
    surface = over(surface, 4, 10, 22, starShA);
  }

  const dStar = sdSparkle(nx, ny, sx, sy, starR);
  const starMask = 1 - smoothstep(-aa, aa, dStar);
  if (starMask > 1e-4) {
    const radial = clamp(distStar / (starR * 0.95), 0, 1);
    const sr = mix(255, 125, radial * 0.85);
    const sg = mix(255, 215, radial * 0.78);
    const sb = 255;
    surface = over(surface, sr, sg, sb, starMask);
  }

  col = over(col, surface[0], surface[1], surface[2], bodyMask);
  return col;
}

for (let y = 0; y < S; y++) {
  for (let x = 0; x < S; x++) {
    let pr = 0;
    let pg = 0;
    let pb = 0;
    let pa = 0;
    for (let sy = 0; sy < SS; sy++) {
      const ny = ((y + (sy + 0.5) / SS) / S) * 2 - 1;
      for (let sx = 0; sx < SS; sx++) {
        const nx = ((x + (sx + 0.5) / SS) / S) * 2 - 1;
        const [r, g, b, a] = sampleColor(nx, ny);
        pr += r * a;
        pg += g * a;
        pb += b * a;
        pa += a;
      }
    }
    const n = SS * SS;
    const avgA = pa / n;
    const i = (y * S + x) * 4;
    if (avgA > 1e-6) {
      px[i] = Math.round(clamp(pr / pa, 0, 255));
      px[i + 1] = Math.round(clamp(pg / pa, 0, 255));
      px[i + 2] = Math.round(clamp(pb / pa, 0, 255));
      px[i + 3] = Math.round(clamp(avgA * 255, 0, 255));
    }
  }
}

// ---- 零依赖 PNG 编码 ----
const crcTable = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();
function crc32(buf) {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}
function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}

const raw = Buffer.alloc((S * 4 + 1) * S);
for (let y = 0; y < S; y++) {
  raw[y * (S * 4 + 1)] = 0;
  px.copy(raw, y * (S * 4 + 1) + 1, y * S * 4, (y + 1) * S * 4);
}
const ihdr = Buffer.alloc(13);
ihdr.writeUInt32BE(S, 0);
ihdr.writeUInt32BE(S, 4);
ihdr[8] = 8;
ihdr[9] = 6;
const png = Buffer.concat([
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  chunk('IHDR', ihdr),
  chunk('IDAT', zlib.deflateSync(raw, { level: 9 })),
  chunk('IEND', Buffer.alloc(0)),
]);

const out = path.resolve(process.argv[2] || 'icon-src.png');
fs.writeFileSync(out, png);
console.log('written', out, png.length, 'bytes');
