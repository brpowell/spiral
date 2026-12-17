import { images } from "./vibrant-stub.mjs";
import { extractPaletteFromImageUrl, getDefaultPalette } from "@/lib/ui/palette";

let seed = 1;
const rand = () => ((seed = (seed * 1103515245 + 12345) % 2147483648) / 2147483648);
function image(name, w, h, px) {
  const pixels = [];
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) pixels.push(...px(x, y));
  return { name, width: w, height: h, pixels };
}
const cases = [
  image("gradient", 64, 64, (x, y) => [x * 4, y * 4, 128, 255]),
  image("noise", 48, 48, () => [rand() * 256 | 0, rand() * 256 | 0, rand() * 256 | 0, 255]),
  image("warm-noise", 40, 40, () => [180 + (rand() * 75 | 0), 60 + (rand() * 120 | 0), rand() * 60 | 0, 255]),
  image("blocks", 60, 30, (x, y) => (x < 20 ? [200, 30, 40, 255] : x < 40 ? [20, 90, 200, 255] : y < 15 ? [240, 220, 60, 255] : [30, 30, 30, 255])),
  image("dark-cover", 32, 32, (x, y) => [10 + x, 12 + y, 40 + ((x * y) % 30), 255]),
  image("pastel", 32, 32, (x, y) => [200 + (x % 40), 190 + (y % 50), 220, 255]),
  image("grey", 32, 32, (x, y) => { const v = (x + y) * 4; return [v, v, v, 255]; }),
  image("one-colour", 16, 16, () => [30, 160, 90, 255]),
  image("all-white", 16, 16, () => [255, 255, 255, 255]),
  image("transparent", 16, 16, (x) => [200, 50, 50, x < 8 ? 0 : 100]),
  // The default filter's edges: alpha 124 and 125, white 250 and 251.
  image("alpha-edge", 20, 20, (x, y) => (x < 10 ? [220, 40, 60, 124] : y < 10 ? [40, 90, 210, 125] : [60, 200, 90, 255])),
  image("white-edge", 20, 20, (x, y) => (x < 10 ? [250, 250, 250, 255] : y < 10 ? [251, 251, 251, 255] : [200, 120, 30, 255])),
  image("half-transparent", 32, 32, (x, y) => (x < 16 ? [0, 0, 0, 0] : [x * 7, 100 + y * 3, 200 - x * 2, 255])),
  image("photo-ish", 96, 80, (x, y) => {
    const sky = y < 30;
    const n = rand() * 30 - 15;
    return sky ? [90 + n, 150 + n, 220 + n / 2, 255] : [60 + x / 3 + n, 120 - y / 2 + n, 40 + n, 255];
  }),
].map((c) => ({ ...c, pixels: c.pixels.map((v) => Math.max(0, Math.min(255, Math.round(v)))) }));

const out = [];
for (const c of cases) {
  images.set(c.name, c);
  for (const accent of [undefined, "#e0457b"]) {
    out.push({ name: c.name, width: c.width, height: c.height, accent: accent ?? null, rgba: Buffer.from(c.pixels).toString("base64"), colors: await extractPaletteFromImageUrl(c.name, accent) });
  }
}
const defaults = [null, "#e0457b", "#3a7bd5", "#000000", "#ffffff", "not-a-colour", "#abc"].map((accent) => ({ accent, colors: getDefaultPalette(accent ?? undefined) }));
console.log(JSON.stringify({ art: out, defaults }, null, 1));
