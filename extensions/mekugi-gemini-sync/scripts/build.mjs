import { cp, mkdir, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { deflateSync } from "node:zlib";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const dist = join(root, "dist");
const iconsDir = join(root, "icons");

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    c ^= buf[i];
    for (let k = 0; k < 8; k++) c = (c >>> 1) ^ (0xedb88320 & -(c & 1));
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, "ascii");
  const body = Buffer.concat([typeBuf, data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

// Render a clean dark-blue rounded icon with a 4-point Gemini sparkle.
function renderIconPng(size) {
  const raw = Buffer.alloc((size * 4 + 1) * size);
  const half = (size - 1) / 2;
  const rCorner = size * 0.22;
  const rSpark = size * 0.36;

  for (let y = 0; y < size; y++) {
    const rowOff = y * (size * 4 + 1);
    raw[rowOff] = 0;
    for (let x = 0; x < size; x++) {
      const px = rowOff + 1 + x * 4;
      // Rounded square mask
      const dx = Math.max(0, Math.abs(x - half) - (half - rCorner));
      const dy = Math.max(0, Math.abs(y - half) - (half - rCorner));
      const distCorner = Math.hypot(dx, dy);
      const maskAlpha = Math.max(0, Math.min(1, rCorner + 0.5 - distCorner));
      if (maskAlpha <= 0) {
        raw[px] = 0;
        raw[px + 1] = 0;
        raw[px + 2] = 0;
        raw[px + 3] = 0;
        continue;
      }

      // Subtle diagonal blue-indigo gradient background
      const t = (x + y) / (2 * size);
      let r = Math.round(28 + 38 * t);
      let g = Math.round(64 + 62 * t);
      let b = Math.round(176 + 68 * t);

      // Astroid (4-point star) sparkle: |u|^0.6 + |v|^0.6 <= rSpark^0.6
      const u = Math.abs(x - half);
      const v = Math.abs(y - half);
      const starMetric = Math.pow(u, 0.62) + Math.pow(v, 0.62);
      const starThresh = Math.pow(rSpark, 0.62);
      const starAlpha = Math.max(0, Math.min(1, (starThresh - starMetric) / (starThresh * 0.14) + 0.5));
      if (starAlpha > 0) {
        r = Math.round(r * (1 - starAlpha) + 255 * starAlpha);
        g = Math.round(g * (1 - starAlpha) + 255 * starAlpha);
        b = Math.round(b * (1 - starAlpha) + 255 * starAlpha);
      }

      raw[px] = r;
      raw[px + 1] = g;
      raw[px + 2] = b;
      raw[px + 3] = Math.round(maskAlpha * 255);
    }
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  return Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", deflateSync(raw)),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

await mkdir(iconsDir, { recursive: true });
for (const size of [16, 48, 128]) {
  await writeFile(join(iconsDir, `icon${size}.png`), renderIconPng(size));
}

await rm(dist, { recursive: true, force: true });
await mkdir(dist, { recursive: true });
for (const file of ["manifest.json", "shared.js", "background.js", "popup.html", "popup.css", "popup.js"]) {
  await cp(join(root, file), join(dist, file));
}
await cp(iconsDir, join(dist, "icons"), { recursive: true });

console.log(`Built Mekugi Gemini Sync extension at ${dist}`);
