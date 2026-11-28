#!/usr/bin/env node
// Generate macOS app icon (src-tauri/icons/icon.icns) and Retina menu bar
// template icon (src-tauri/icons/tray-macos-template.png) using built-in
// macOS tools (sips + iconutil). Pure 7-bit ASCII, zero external dependencies.

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, "..");

const ICONS_DIR = path.join(REPO_ROOT, "src-tauri", "icons");
const LOGO_SVG_PATH = path.join(ICONS_DIR, "logo.svg");
const ICNS_OUT_PATH = path.join(ICONS_DIR, "icon.icns");
const TRAY_OUT_PATH = path.join(ICONS_DIR, "tray-macos-template.png");

const ICONSET_ENTRIES = [
  { name: "icon_16x16.png", size: 16 },
  { name: "icon_16x16@2x.png", size: 32 },
  { name: "icon_32x32.png", size: 32 },
  { name: "icon_32x32@2x.png", size: 64 },
  { name: "icon_128x128.png", size: 128 },
  { name: "icon_128x128@2x.png", size: 256 },
  { name: "icon_256x256.png", size: 256 },
  { name: "icon_256x256@2x.png", size: 512 },
  { name: "icon_512x512.png", size: 512 },
  { name: "icon_512x512@2x.png", size: 1024 },
];

// Bare decouple emblem matching src/components/BrandLogo.tsx optical geometry,
// framed inside a 44x44 (22pt @2x Retina) transparent canvas with pure black
// strokes so macOS menu bar template tinting works across Light and Dark modes.
const TRAY_TEMPLATE_SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="44" height="44" viewBox="2 2 20 20" fill="none">
  <g
    transform="rotate(-45 12 12)"
    stroke="#000000"
    stroke-width="2.4"
    stroke-linecap="round"
    stroke-linejoin="round"
  >
    <path d="M 10.6 10.65 H 7.5 A 2.55 2.55 0 0 0 7.5 15.75 H 10.6" />
    <path d="M 13.4 8.25 H 16.5 A 2.55 2.55 0 0 1 16.5 13.35 H 13.4" opacity="0.62" />
  </g>
</svg>
`;

function runTool(binary, args) {
  execFileSync(binary, args, { stdio: ["ignore", "pipe", "pipe"] });
}

function paethPredictor(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

function decodePngRgba(filePath) {
  const buf = fs.readFileSync(filePath);
  const pngSig = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  if (buf.length < 33 || !buf.subarray(0, 8).equals(pngSig)) {
    throw new Error(`Invalid PNG header: ${filePath}`);
  }
  const width = buf.readUInt32BE(16);
  const height = buf.readUInt32BE(20);
  const bitDepth = buf[24];
  const colorType = buf[25];
  if (bitDepth !== 8 || colorType !== 6) {
    throw new Error(
      `Expected 8-bit RGBA PNG at ${filePath}, got bitDepth=${bitDepth} colorType=${colorType}`,
    );
  }

  const idatChunks = [];
  let offset = 8;
  while (offset < buf.length) {
    const length = buf.readUInt32BE(offset);
    const type = buf.toString("ascii", offset + 4, offset + 8);
    if (type === "IDAT") {
      idatChunks.push(buf.subarray(offset + 8, offset + 8 + length));
    }
    offset += 12 + length;
  }

  const inflated = zlib.inflateSync(Buffer.concat(idatChunks));
  const bpp = 4;
  const stride = width * bpp;
  const pixels = Buffer.alloc(height * stride);

  for (let y = 0; y < height; y++) {
    const filter = inflated[y * (stride + 1)];
    const rowIn = y * (stride + 1) + 1;
    const rowOut = y * stride;
    for (let x = 0; x < stride; x++) {
      const raw = inflated[rowIn + x];
      const left = x >= bpp ? pixels[rowOut + x - bpp] : 0;
      const up = y > 0 ? pixels[rowOut - stride + x] : 0;
      const upLeft = y > 0 && x >= bpp ? pixels[rowOut - stride + x - bpp] : 0;
      let val = raw;
      if (filter === 1) val = (raw + left) & 0xff;
      else if (filter === 2) val = (raw + up) & 0xff;
      else if (filter === 3) val = (raw + ((left + up) >> 1)) & 0xff;
      else if (filter === 4) val = (raw + paethPredictor(left, up, upLeft)) & 0xff;
      pixels[rowOut + x] = val;
    }
  }

  return { width, height, pixels };
}

function verifyTransparentCorners(filePath, expectedSize) {
  const { width, height, pixels } = decodePngRgba(filePath);
  if (width !== expectedSize || height !== expectedSize) {
    throw new Error(
      `Unexpected PNG size for ${filePath}: got ${width}x${height}, expected ${expectedSize}x${expectedSize}`,
    );
  }
  const corners = [
    0,
    (width - 1) * 4,
    (height - 1) * width * 4,
    ((height - 1) * width + (width - 1)) * 4,
  ];
  for (const idx of corners) {
    if (pixels[idx + 3] !== 0) {
      throw new Error(
        `Corner pixel is not transparent in ${filePath}: alpha=${pixels[idx + 3]}`,
      );
    }
  }
  return { width, height, pixels };
}

function verifyPureBlackTemplate(filePath, expectedSize) {
  const { pixels } = verifyTransparentCorners(filePath, expectedSize);
  let opaqueCount = 0;
  for (let i = 0; i < pixels.length; i += 4) {
    const r = pixels[i];
    const g = pixels[i + 1];
    const b = pixels[i + 2];
    const a = pixels[i + 3];
    if (a > 0) {
      opaqueCount++;
      if (r !== 0 || g !== 0 || b !== 0) {
        throw new Error(
          `Non-black pixel detected in template icon ${filePath}: rgba(${r},${g},${b},${a})`,
        );
      }
    }
  }
  if (opaqueCount === 0) {
    throw new Error(`Template icon ${filePath} is completely empty`);
  }
}

function main() {
  if (process.platform !== "darwin") {
    console.error("ERROR: scripts/generate-macos-icons.mjs must be run on macOS (requires sips and iconutil).");
    process.exit(1);
  }
  if (!fs.existsSync(LOGO_SVG_PATH)) {
    console.error(`ERROR: Master SVG not found at ${LOGO_SVG_PATH}`);
    process.exit(1);
  }

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "unbind-macos-icons-"));
  try {
    const iconsetDir = path.join(tmpDir, "Unbind.iconset");
    fs.mkdirSync(iconsetDir, { recursive: true });

    // Rasterize each iconset resolution directly from the master SVG so every
    // Retina and standard slot stays razor-sharp with true alpha transparency.
    for (const entry of ICONSET_ENTRIES) {
      const outPng = path.join(iconsetDir, entry.name);
      runTool("/usr/bin/sips", [
        "-s",
        "format",
        "png",
        "-z",
        String(entry.size),
        String(entry.size),
        LOGO_SVG_PATH,
        "--out",
        outPng,
      ]);
      verifyTransparentCorners(outPng, entry.size);
    }

    runTool("/usr/bin/iconutil", ["-c", "icns", iconsetDir, "-o", ICNS_OUT_PATH]);
    const icnsStat = fs.statSync(ICNS_OUT_PATH);
    if (icnsStat.size < 4096) {
      throw new Error(`Generated icon.icns looks unexpectedly small (${icnsStat.size} bytes)`);
    }

    // Generate 44x44 monochrome pure-black+alpha tray template icon for macOS menu bar.
    const traySvgPath = path.join(tmpDir, "tray-macos-template.svg");
    fs.writeFileSync(traySvgPath, TRAY_TEMPLATE_SVG, "utf8");
    runTool("/usr/bin/sips", [
      "-s",
      "format",
      "png",
      "-z",
      "44",
      "44",
      traySvgPath,
      "--out",
      TRAY_OUT_PATH,
    ]);
    verifyPureBlackTemplate(TRAY_OUT_PATH, 44);
    const trayStat = fs.statSync(TRAY_OUT_PATH);

    console.log(
      `OK: generated ${path.relative(REPO_ROOT, ICNS_OUT_PATH)} (${icnsStat.size} bytes) and ${path.relative(REPO_ROOT, TRAY_OUT_PATH)} (44x44, ${trayStat.size} bytes)`,
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main();
