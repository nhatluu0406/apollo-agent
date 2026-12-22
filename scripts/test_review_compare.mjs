// Tests for scripts/review_compare.mjs. Run: node --test scripts/test_review_compare.mjs
import test from "node:test";
import assert from "node:assert/strict";
import { deflateSync } from "node:zlib";
import { decodePng, diffRegion, routeSlug, pairs } from "./review_compare.mjs";

function crc32(buf) { let c, crc = ~0; for (const byte of buf) { c = (crc ^ byte) & 255; for (let k = 0; k < 8; k++) c = c & 1 ? (c >>> 1) ^ 0xedb88320 : c >>> 1; crc = (crc >>> 8) ^ c; } return ~crc >>> 0; }
function chunk(type, data) { const len = Buffer.alloc(4); len.writeUInt32BE(data.length); const body = Buffer.concat([Buffer.from(type), data]); const crc = Buffer.alloc(4); crc.writeUInt32BE(crc32(body)); return Buffer.concat([len, body, crc]); }
/** Encode RGB pixels with a chosen filter per row (0 none, 2 up) so the decoder's unfiltering is exercised. */
function png(width, height, rgb, filters = []) {
  const stride = width * 3, rows = [];
  for (let y = 0; y < height; y++) {
    const f = filters[y] ?? 0, row = Buffer.alloc(stride + 1); row[0] = f;
    for (let x = 0; x < stride; x++) { const cur = rgb[y * stride + x], up = y > 0 ? rgb[(y - 1) * stride + x] : 0; row[x + 1] = f === 2 ? (cur - up) & 255 : cur; }
    rows.push(row);
  }
  const ihdr = Buffer.alloc(13); ihdr.writeUInt32BE(width, 0); ihdr.writeUInt32BE(height, 4); ihdr[8] = 8; ihdr[9] = 2;
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(Buffer.concat(rows))), chunk("IEND", Buffer.alloc(0))]);
}
const gradient = (w, h) => Buffer.from(Array.from({ length: w * h * 3 }, (_, i) => (i * 7) & 255));

test("decodes unfiltered and Up-filtered rows to the same pixels", () => {
  const rgb = gradient(5, 4);
  assert.deepEqual([...decodePng(png(5, 4, rgb)).data], [...rgb]);
  assert.deepEqual([...decodePng(png(5, 4, rgb, [0, 2, 2, 2])).data], [...rgb]);
});

test("identical regions differ by nothing and a changed pixel is counted", () => {
  const a = decodePng(png(4, 4, gradient(4, 4))), rgb = Buffer.from(gradient(4, 4)); rgb[0] = (rgb[0] + 100) & 255;
  const whole = { x: 0, y: 0, w: 4, h: 4 };
  assert.equal(diffRegion(a, a, whole, whole).mean_abs, 0);
  const d = diffRegion(a, decodePng(png(4, 4, rgb)), whole, whole);
  assert.ok(d.mean_abs > 0 && d.over16 === 1 / 16);
});

test("regions of different size are compared on their overlap and flagged", () => {
  const a = decodePng(png(4, 4, gradient(4, 4)));
  const d = diffRegion(a, a, { x: 0, y: 0, w: 4, h: 4 }, { x: 0, y: 0, w: 2, h: 4 });
  assert.equal(d.pixels, 8); assert.equal(d.size_match, false);
});

test("route slugs match the review host's", () => {
  const id = "d0000000-0000-4000-8000-000000000001";
  assert.equal(routeSlug("#/files/graph"), "files_graph");
  assert.equal(routeSlug(`#/files/doc/${id}`), "files_doc_id");
  assert.equal(routeSlug(`#/files/c/${id}?q=file-&scope=all`), "files_c_id_q_file-_scope_all");
});

test("a screen without a reference scene yields no pairs and a route pairs by its slug", () => {
  const ledger = { screens: [
    { id: "a", reference: null, actions: [{ visual: "capture:x" }], routes: [{ hash: "#/usage" }] },
    { id: "b", reference: "home", actions: [{ visual: "capture:home-recent" }, { visual: "not_run" }], routes: [{ hash: "#/home" }, { hash: "#/chat/:a", dynamic: true }] },
  ] };
  assert.deepEqual(pairs(ledger).map((p) => p.desktop), ["home-recent", "home"]);
});
