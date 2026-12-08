// Draws the FolderPal source icon (a folder with a check mark) as a 1024x1024 PNG.
// Usage: node scripts/make-icon.mjs && npx tauri icon app-icon.png
import { writeFileSync } from "node:fs";
import { crc32, deflateSync } from "node:zlib";

const SIZE = 1024;
const pixels = Buffer.alloc(SIZE * SIZE * 4);

// Signed distance to a rounded rectangle; negative inside.
function roundedRect(x, y, left, top, right, bottom, radius) {
  const cx = (left + right) / 2;
  const cy = (top + bottom) / 2;
  const dx = Math.abs(x - cx) - ((right - left) / 2 - radius);
  const dy = Math.abs(y - cy) - ((bottom - top) / 2 - radius);
  return Math.hypot(Math.max(dx, 0), Math.max(dy, 0)) + Math.min(Math.max(dx, dy), 0) - radius;
}

function segment(x, y, ax, ay, bx, by) {
  const t = Math.max(0, Math.min(1, ((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax) ** 2 + (by - ay) ** 2)));
  return Math.hypot(x - (ax + t * (bx - ax)), y - (ay + t * (by - ay)));
}

const coverage = (distance) => Math.max(0, Math.min(1, 0.5 - distance));
const mix = (from, to, amount) => from.map((channel, i) => channel + (to[i] - channel) * amount);

for (let y = 0; y < SIZE; y++) {
  for (let x = 0; x < SIZE; x++) {
    const background = mix([79, 70, 229], [14, 165, 233], (x + y) / (2 * SIZE));
    const folder = Math.min(
      roundedRect(x, y, 212, 300, 500, 460, 48),
      roundedRect(x, y, 212, 372, 812, 744, 56),
    );
    const check = Math.min(segment(x, y, 420, 560, 492, 632), segment(x, y, 492, 632, 618, 490)) - 30;
    let color = mix(background, [255, 255, 255], coverage(folder));
    color = mix(color, [67, 56, 202], coverage(check));
    const alpha = coverage(roundedRect(x, y, 48, 48, 976, 976, 208));
    const offset = (y * SIZE + x) * 4;
    pixels[offset] = Math.round(color[0]);
    pixels[offset + 1] = Math.round(color[1]);
    pixels[offset + 2] = Math.round(color[2]);
    pixels[offset + 3] = Math.round(alpha * 255);
  }
}

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), body.length + 4);
  return out;
}

const header = Buffer.alloc(13);
header.writeUInt32BE(SIZE, 0);
header.writeUInt32BE(SIZE, 4);
header.set([8, 6, 0, 0, 0], 8);

const scanlines = Buffer.alloc((SIZE * 4 + 1) * SIZE);
for (let y = 0; y < SIZE; y++) {
  pixels.copy(scanlines, y * (SIZE * 4 + 1) + 1, y * SIZE * 4, (y + 1) * SIZE * 4);
}

writeFileSync(
  "app-icon.png",
  Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    chunk("IHDR", header),
    chunk("IDAT", deflateSync(scanlines, { level: 9 })),
    chunk("IEND", Buffer.alloc(0)),
  ]),
);
console.log("wrote app-icon.png");
