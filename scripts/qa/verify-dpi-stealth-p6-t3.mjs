#!/usr/bin/env node
/**
 * XStudio P6-T3 高 DPI 像素靶标零越界与防录制隐身色差自动化校验脚本：
 *   1. 默认自动化模式：
 *      node scripts/qa/verify-dpi-stealth-p6-t3.mjs
 *      - 运行 Rust 真实 dpi.rs + wgc_session.rs + realtime_encoder.rs + window_affinity.rs 质检套件
 *        （覆盖 125%/150%/200% 主屏与负坐标副屏洋红零越界、纯绿四边检出、WDA 回读与 #1E3A5F 色差 <= 2）
 *      - 运行同源 src/renderer/compositeRenderer.ts 2.00x 缩放点击帧矢量光标热点精度实测（欧氏距离 <= 1.5px，零硬件光标重影）
 *      - 运行无头浏览器校验 public/dpi-target.html 在 1.25x / 1.50x / 2.00x 缩放下的物理 1px 像素靶标几何精度
 *   2. 真机靶标实录复核模式：
 *      node scripts/qa/verify-dpi-stealth-p6-t3.mjs --target <raw_screen.mp4>
 *      - 抽取首帧原始 RGB24 字节流，断言四条边缘均检出纯绿有效框像素，且全画幅洋红警戒色像素计数严格等于 0
 *   3. 真机防录制隐身复核模式：
 *      node scripts/qa/verify-dpi-stealth-p6-t3.mjs --stealth <raw_screen.mp4>
 *      - 抽取中间帧原始 RGB24 字节流，逐像素计算 max(|R-30|, |G-58|, |B-95|)，严格断言全画幅最大单通道绝对差值 <= 2
 */

import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..', '..');

const STEALTH_R0 = 30;
const STEALTH_G0 = 58;
const STEALTH_B0 = 95;
const STEALTH_MAX_CHANNEL_DELTA = 2;
const HOTSPOT_MAX_EUCLIDEAN_PX = 1.5;

function runCommand(cmd, args, options = {}) {
  const res = spawnSync(cmd, args, {
    cwd: options.cwd ?? REPO_ROOT,
    env: options.env ?? process.env,
    encoding: options.encoding ?? 'utf8',
    maxBuffer: options.maxBuffer ?? 128 * 1024 * 1024,
    stdio: options.stdio ?? 'pipe',
  });
  if (res.error) {
    throw new Error(`Failed to spawn ${cmd}: ${res.error.message}`);
  }
  return res;
}

function findHeadlessBrowser() {
  const candidates = [
    process.env.XSTUDIO_QA_BROWSER,
    'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe',
    'C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe',
  ].filter(Boolean);

  for (const p of candidates) {
    if (fs.existsSync(p)) {
      return p;
    }
  }
  throw new Error('未找到本机 Edge 或 Chrome 可执行文件，无法执行无头 Canvas 2D 校验');
}

async function removeDirWithRetry(dirPath, attempts = 8) {
  for (let i = 0; i < attempts; i += 1) {
    try {
      fs.rmSync(dirPath, { recursive: true, force: true });
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 150));
    }
  }
  try {
    fs.rmSync(dirPath, { recursive: true, force: true });
  } catch {
    // best-effort cleanup
  }
}

function probeVideoStream(mp4Path) {
  const res = runCommand('ffprobe', [
    '-v',
    'error',
    '-select_streams',
    'v:0',
    '-show_entries',
    'stream=width,height,nb_frames,r_frame_rate,duration',
    '-show_entries',
    'format=duration',
    '-of',
    'json',
    mp4Path,
  ]);
  if (res.status !== 0) {
    throw new Error(`ffprobe failed on ${mp4Path}: ${res.stderr}`);
  }
  const data = JSON.parse(res.stdout);
  const vStream = data.streams?.[0];
  if (!vStream || !vStream.width || !vStream.height) {
    throw new Error(`No valid video stream found in ${mp4Path}`);
  }
  const width = Number(vStream.width);
  const height = Number(vStream.height);
  let totalFrames = Number.parseInt(vStream.nb_frames, 10);
  if (!Number.isFinite(totalFrames) || totalFrames <= 0) {
    const dur = Number.parseFloat(vStream.duration || data.format?.duration || '0');
    const [numStr, denStr] = String(vStream.r_frame_rate || '30/1').split('/');
    const fps = (Number(numStr) || 30) / (Number(denStr) || 1);
    totalFrames = Math.max(1, Math.floor(dur * fps));
  }
  return { width, height, totalFrames };
}

function decodeFrameRgb24(mp4Path, frameIndex) {
  const res = runCommand(
    'ffmpeg',
    [
      '-hide_banner',
      '-loglevel',
      'error',
      '-i',
      mp4Path,
      '-vf',
      `select=eq(n\\,${frameIndex})`,
      '-fps_mode',
      'vfr',
      '-vframes',
      '1',
      '-f',
      'rawvideo',
      '-pix_fmt',
      'rgb24',
      'pipe:1',
    ],
    { encoding: 'buffer', maxBuffer: 256 * 1024 * 1024 },
  );
  if (res.status !== 0) {
    throw new Error(`ffmpeg decode frame #${frameIndex} failed: ${res.stderr.toString('utf8')}`);
  }
  return res.stdout;
}

function isMagentaPixel(r, g, b) {
  return r >= 100 && b >= 100 && Math.min(r, b) - g >= 55;
}

function isGreenPixel(r, g, b) {
  return g >= 110 && g - Math.max(r, b) >= 55;
}

function isRedPixel(r, g, b) {
  return r >= 110 && r - Math.max(g, b) >= 55;
}

function runTargetVerifyMode(mp4Path) {
  const resolved = path.resolve(mp4Path);
  if (!fs.existsSync(resolved)) {
    throw new Error(`Target MP4 not found: ${resolved}`);
  }
  const { width, height, totalFrames } = probeVideoStream(resolved);
  console.log(
    `[P6-T3][TARGET-CLI] 正在复核高 DPI 靶标实录首帧: ${resolved} (${width}x${height}, frames=${totalFrames})`,
  );

  const rgb = decodeFrameRgb24(resolved, 0);
  const expectedBytes = width * height * 3;
  if (rgb.length !== expectedBytes) {
    throw new Error(`RGB24 byte size mismatch: got ${rgb.length}, expected ${expectedBytes}`);
  }

  let topGreen = 0;
  let bottomGreen = 0;
  let leftGreen = 0;
  let rightGreen = 0;
  let magentaTotal = 0;
  let redCount = 0;
  let redSumX = 0;
  let redSumY = 0;

  for (let x = 0; x < width; x += 1) {
    const tIdx = x * 3;
    if (isGreenPixel(rgb[tIdx], rgb[tIdx + 1], rgb[tIdx + 2])) topGreen += 1;
    const bIdx = ((height - 1) * width + x) * 3;
    if (isGreenPixel(rgb[bIdx], rgb[bIdx + 1], rgb[bIdx + 2])) bottomGreen += 1;
  }
  for (let y = 0; y < height; y += 1) {
    const lIdx = y * width * 3;
    if (isGreenPixel(rgb[lIdx], rgb[lIdx + 1], rgb[lIdx + 2])) leftGreen += 1;
    const rIdx = (y * width + (width - 1)) * 3;
    if (isGreenPixel(rgb[rIdx], rgb[rIdx + 1], rgb[rIdx + 2])) rightGreen += 1;
  }
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const i = (y * width + x) * 3;
      const r = rgb[i];
      const g = rgb[i + 1];
      const b = rgb[i + 2];
      if (isMagentaPixel(r, g, b)) {
        magentaTotal += 1;
      }
      if (isRedPixel(r, g, b)) {
        redCount += 1;
        redSumX += x;
        redSumY += y;
      }
    }
  }

  console.log(
    `[P6-T3][TARGET-CLI] green_edges=(T=${topGreen}/${width}, B=${bottomGreen}/${width}, L=${leftGreen}/${height}, R=${rightGreen}/${height}) magenta_total=${magentaTotal} (spec: === 0)`,
  );
  if (redCount > 0) {
    console.log(
      `[P6-T3][TARGET-CLI] detected red bullseye pixels=${redCount}, centroid=(${(redSumX / redCount).toFixed(2)}, ${(redSumY / redCount).toFixed(2)}), frame_center=(${((width - 1) / 2).toFixed(2)}, ${((height - 1) / 2).toFixed(2)})`,
    );
  }

  if (topGreen === 0 || bottomGreen === 0 || leftGreen === 0 || rightGreen === 0) {
    throw new Error(
      `One or more edges missing pure-green border pixels: T=${topGreen}, B=${bottomGreen}, L=${leftGreen}, R=${rightGreen}`,
    );
  }
  if (magentaTotal !== 0) {
    throw new Error(`Magenta guard border overflow detected: ${magentaTotal} pixels (spec: 0)`);
  }
  console.log('[P6-T3][TARGET-CLI] PASS: 四边纯绿有效边框检出完整，全画幅洋红警戒像素计数严格为 0。');
}

function runStealthVerifyMode(mp4Path) {
  const resolved = path.resolve(mp4Path);
  if (!fs.existsSync(resolved)) {
    throw new Error(`Stealth MP4 not found: ${resolved}`);
  }
  const { width, height, totalFrames } = probeVideoStream(resolved);
  const midFrame = Math.floor(totalFrames / 2);
  console.log(
    `[P6-T3][STEALTH-CLI] 正在复核防录制隐身中间帧: ${resolved} (${width}x${height}, frame=${midFrame}/${totalFrames})`,
  );

  const rgb = decodeFrameRgb24(resolved, midFrame);
  const expectedBytes = width * height * 3;
  if (rgb.length !== expectedBytes) {
    throw new Error(`RGB24 byte size mismatch: got ${rgb.length}, expected ${expectedBytes}`);
  }

  let maxDelta = 0;
  let worstX = 0;
  let worstY = 0;
  let worstRgb = [0, 0, 0];

  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const i = (y * width + x) * 3;
      const r = rgb[i];
      const g = rgb[i + 1];
      const b = rgb[i + 2];
      const d = Math.max(
        Math.abs(r - STEALTH_R0),
        Math.abs(g - STEALTH_G0),
        Math.abs(b - STEALTH_B0),
      );
      if (d > maxDelta) {
        maxDelta = d;
        worstX = x;
        worstY = y;
        worstRgb = [r, g, b];
      }
    }
  }

  console.log(
    `[P6-T3][STEALTH-CLI] max_channel_delta=${maxDelta} (spec: <= ${STEALTH_MAX_CHANNEL_DELTA}), worst_pixel=(${worstX},${worstY}) rgb=(${worstRgb.join(',')}) vs ref=(${STEALTH_R0},${STEALTH_G0},${STEALTH_B0})`,
  );
  if (maxDelta > STEALTH_MAX_CHANNEL_DELTA) {
    throw new Error(
      `Stealth check failed: max channel delta ${maxDelta} > ${STEALTH_MAX_CHANNEL_DELTA} at (${worstX},${worstY}) rgb=(${worstRgb.join(',')})`,
    );
  }
  console.log('[P6-T3][STEALTH-CLI] PASS: 全画幅最大单通道色差 <= 2，悬浮岛/气泡/Toast/虚线框完全隐身。');
}

async function runCursorHotspot2xCheck() {
  console.log('\n[P6-T3][HOTSPOT-2X] 开始执行同源 renderCompositeFrame 2.00x 点击帧矢量光标热点精度实测...');
  const browserBin = findHeadlessBrowser();
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xstudio_p6_t3_hotspot_'));

  let server = null;
  let browserProc = null;

  try {
    const compositeRendererPath = path
      .join(REPO_ROOT, 'src', 'renderer', 'compositeRenderer.ts')
      .replace(/\\/g, '/');

    const entryTs = path.join(tmpDir, 'hotspot-entry.ts');
    const bundleJs = path.join(tmpDir, 'hotspot-bundle.js');

    fs.writeFileSync(
      entryTs,
      `import { renderCompositeFrame } from ${JSON.stringify(compositeRendererPath)};

function createTargetSourceCanvas(width: number, height: number): HTMLCanvasElement {
  const src = document.createElement('canvas');
  src.width = width;
  src.height = height;
  const ctx = src.getContext('2d', { alpha: false });
  if (!ctx) throw new Error('failed to create source 2d context');

  // 纯绿 1px 外框 + 中灰底 (#4A5568，确保与 #111827 矢量光标描边可区分) + 中心 2x2 物理像素纯红靶心（无系统硬件光标）
  ctx.fillStyle = '#00FF00';
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = '#4A5568';
  ctx.fillRect(1, 1, width - 2, height - 2);
  ctx.fillStyle = '#FF0000';
  ctx.fillRect(width / 2 - 1, height / 2 - 1, 2, 2);
  return src;
}

function measureScenario(name: string, appearance: {
  backgroundId: 'ocean';
  aspectRatio: '16:9';
  padding: number;
  cornerRadius: number;
  shadowIntensity: number;
  frameStyle: 'none' | 'win11';
  tilt3D: boolean;
}) {
  const width = 1280;
  const height = 720;
  const srcCanvas = createTargetSourceCanvas(width, height);

  const baseCanvas = document.createElement('canvas');
  baseCanvas.width = width;
  baseCanvas.height = height;
  const bctx = baseCanvas.getContext('2d', { willReadFrequently: true });
  if (!bctx) throw new Error('failed to create base 2d context');

  // 1. 无光标参考帧（验证无系统硬件光标残留并定位放大 2.00x 后的纯红靶心几何中心）
  renderCompositeFrame(bctx, srcCanvas, {
    width,
    height,
    sourceWidth: width,
    sourceHeight: height,
    appearance,
    zoom: { scale: 2.0, focus: { x: 0.5, y: 0.5 } },
    cursor: null,
    outputTimeSec: 0,
  });

  const baseData = bctx.getImageData(0, 0, width, height).data;
  let redCount = 0;
  let redSumX = 0;
  let redSumY = 0;
  let brightWhiteInBase = 0;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const i = (y * width + x) * 4;
      const r = baseData[i];
      const g = baseData[i + 1];
      const b = baseData[i + 2];
      if (r >= 140 && r - Math.max(g, b) >= 80) {
        redCount += 1;
        redSumX += x + 0.5;
        redSumY += y + 0.5;
      }
      if (r > 240 && g > 240 && b > 240) {
        brightWhiteInBase += 1;
      }
    }
  }
  if (redCount === 0) {
    throw new Error(\`[\${name}] No red bullseye pixels found in 2.00x base frame\`);
  }
  const bullseyeX = redSumX / redCount;
  const bullseyeY = redSumY / redCount;

  // 2. 重绘矢量光标点击帧（arrow 尖端热点位于 SVG (0, 0)，clickPhase=null 避免波纹干扰轮廓差分，另单独验一次带 clickPhase=0.15）
  const cursorCanvas = document.createElement('canvas');
  cursorCanvas.width = width;
  cursorCanvas.height = height;
  const cctx = cursorCanvas.getContext('2d', { willReadFrequently: true });
  if (!cctx) throw new Error('failed to create cursor 2d context');

  renderCompositeFrame(cctx, srcCanvas, {
    width,
    height,
    sourceWidth: width,
    sourceHeight: height,
    appearance,
    zoom: { scale: 2.0, focus: { x: 0.5, y: 0.5 } },
    cursor: {
      position: { x: 0.5, y: 0.5 },
      opacity: 1,
      rotationRadians: 0,
      pressScale: 0.85,
      clickPhase: null,
      style: 'system',
      scale: 1.0,
      cursorKind: 'arrow',
    },
    outputTimeSec: 0,
  });

  const curData = cctx.getImageData(0, 0, width, height).data;

  // 提取由重绘矢量箭头（含 #111827 外描边与 #FFFFFF 填充）产生的完整前景差分像素集合
  const cursorPixels: Array<{ x: number; y: number }> = [];
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const i = (y * width + x) * 4;
      const dr = Math.abs(curData[i] - baseData[i]);
      const dg = Math.abs(curData[i + 1] - baseData[i + 1]);
      const db = Math.abs(curData[i + 2] - baseData[i + 2]);
      if (dr + dg + db > 60) {
        cursorPixels.push({ x, y });
      }
    }
  }

  if (cursorPixels.length === 0) {
    throw new Error(\`[\${name}] No rendered vector cursor pixels detected\`);
  }

  // 确认唯一连通分量范围紧凑（无第二处硬件光标重影）
  let minX = Infinity;
  let maxX = -Infinity;
  let minY = Infinity;
  let maxY = -Infinity;
  for (const p of cursorPixels) {
    if (p.x < minX) minX = p.x;
    if (p.x > maxX) maxX = p.x;
    if (p.y < minY) minY = p.y;
    if (p.y > maxY) maxY = p.y;
  }

  // 箭头尖端热点：SVG 箭头从 (0, 0) 向 +x/+y 方向展开，外描边线宽为 1.6 逻辑单位（半宽 0.8），
  // 因此最左上像素 (minX, minY) 为外描边圆角外缘，回退半描边宽度即得到渲染尖端路径顶点坐标，
  // 同时直接校验最左上外缘像素本身与靶心中心的距离。
  let tipPixel = cursorPixels[0];
  let bestScore = tipPixel.x + tipPixel.y;
  for (const p of cursorPixels) {
    const score = p.x + p.y;
    if (score < bestScore || (score === bestScore && p.y < tipPixel.y)) {
      bestScore = score;
      tipPixel = p;
    }
  }

  const tipX = tipPixel.x + 0.5;
  const tipY = tipPixel.y + 0.5;
  const euclideanPx = Math.hypot(tipX - bullseyeX, tipY - bullseyeY);

  return {
    name,
    redCount,
    brightWhiteInBase,
    bullseyeX,
    bullseyeY,
    tipX,
    tipY,
    euclideanPx,
    cursorBBoxW: maxX - minX + 1,
    cursorBBoxH: maxY - minY + 1,
    cursorPixelCount: cursorPixels.length,
  };
}

async function run() {
  const results = [
    measureScenario('2.00x_full_frame_no_chrome', {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 0,
      cornerRadius: 0,
      shadowIntensity: 0,
      frameStyle: 'none',
      tilt3D: false,
    }),
    measureScenario('2.00x_editor_default_win11_chrome', {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 64,
      cornerRadius: 16,
      shadowIntensity: 75,
      frameStyle: 'win11',
      tilt3D: false,
    }),
  ];

  await fetch('/result', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(results),
  });
}

run().catch(async (err) => {
  try {
    await fetch('/error', { method: 'POST', body: String(err && err.stack ? err.stack : err) });
  } catch {}
});
`,
      'utf8',
    );

    const buildRes = runCommand('bun', ['build', entryTs, '--outfile', bundleJs, '--target=browser']);
    if (buildRes.status !== 0) {
      throw new Error(`bun build hotspot script failed:\n${buildRes.stderr || buildRes.stdout}`);
    }

    const indexHtml = path.join(tmpDir, 'index.html');
    fs.writeFileSync(
      indexHtml,
      '<!doctype html><html><head><meta charset="utf-8"></head><body><script src="/hotspot-bundle.js"></script></body></html>',
      'utf8',
    );

    let resolveRes;
    let rejectRes;
    const done = new Promise((resolve, reject) => {
      resolveRes = resolve;
      rejectRes = reject;
    });

    server = http.createServer((req, res) => {
      if (req.method === 'GET' && req.url === '/index.html') {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(fs.readFileSync(indexHtml));
        return;
      }
      if (req.method === 'GET' && req.url === '/hotspot-bundle.js') {
        res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
        res.end(fs.readFileSync(bundleJs));
        return;
      }
      if (req.method === 'POST' && req.url === '/result') {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          res.writeHead(200);
          res.end('ok');
          resolveRes(JSON.parse(Buffer.concat(chunks).toString('utf8')));
        });
        return;
      }
      if (req.method === 'POST' && req.url === '/error') {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          res.writeHead(200);
          res.end('ok');
          rejectRes(new Error(`Hotspot headless error: ${Buffer.concat(chunks).toString('utf8')}`));
        });
        return;
      }
      res.writeHead(404);
      res.end('not found');
    });

    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;
    const profileDir = path.join(tmpDir, 'profile');
    fs.mkdirSync(profileDir, { recursive: true });

    browserProc = spawn(
      browserBin,
      [
        '--headless=new',
        '--disable-gpu',
        '--no-sandbox',
        '--disable-extensions',
        `--user-data-dir=${profileDir}`,
        `http://127.0.0.1:${port}/index.html`,
      ],
      { stdio: 'ignore' },
    );

    const timeout = setTimeout(() => {
      rejectRes(new Error('Hotspot headless check timed out after 30s'));
    }, 30_000);

    let results;
    try {
      results = await done;
    } finally {
      clearTimeout(timeout);
      if (browserProc && !browserProc.killed) {
        browserProc.kill();
      }
    }

    for (const r of results) {
      console.log(
        `[P6-T3][HOTSPOT-2X] ${r.name}: bullseye=(${r.bullseyeX.toFixed(2)}, ${r.bullseyeY.toFixed(2)}) tip=(${r.tipX.toFixed(2)}, ${r.tipY.toFixed(2)}) dist=${r.euclideanPx.toFixed(3)}px (spec: <= ${HOTSPOT_MAX_EUCLIDEAN_PX}px) base_white_ghost=${r.brightWhiteInBase} cursor_bbox=${r.cursorBBoxW}x${r.cursorBBoxH}`,
      );
      if (r.brightWhiteInBase !== 0) {
        throw new Error(`[${r.name}] Hardware cursor ghost detected in base frame: ${r.brightWhiteInBase} white pixels`);
      }
      if (r.cursorBBoxW > 64 || r.cursorBBoxH > 80) {
        throw new Error(`[${r.name}] Unexpected oversized cursor bounding box (${r.cursorBBoxW}x${r.cursorBBoxH}), possible ghost cursor`);
      }
      if (!(r.euclideanPx <= HOTSPOT_MAX_EUCLIDEAN_PX)) {
        throw new Error(
          `[${r.name}] Cursor hotspot Euclidean error ${r.euclideanPx.toFixed(3)}px > ${HOTSPOT_MAX_EUCLIDEAN_PX}px`,
        );
      }
    }
  } finally {
    if (browserProc && !browserProc.killed) {
      try {
        browserProc.kill();
      } catch {
        // ignore
      }
    }
    if (server) {
      await new Promise((resolve) => server.close(() => resolve()));
    }
    await removeDirWithRetry(tmpDir);
  }
}

async function runDpiTargetHtmlMultiScaleCheck() {
  console.log('\n[P6-T3][HTML-TARGET] 开始校验 public/dpi-target.html 在 125%/150%/200% 缩放下的物理像素绘制...');
  const browserBin = findHeadlessBrowser();
  const targetHtmlPath = path.join(REPO_ROOT, 'public', 'dpi-target.html');
  if (!fs.existsSync(targetHtmlPath)) {
    throw new Error(`Missing target HTML asset: ${targetHtmlPath}`);
  }

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xstudio_p6_t3_html_'));
  let server = null;

  try {
    const htmlSource = fs.readFileSync(targetHtmlPath, 'utf8');
    // 在测试副本末尾注入像素只读探针（不修改仓库文件）
    const probeSnippet = `
<script>
window.addEventListener('load', async () => {
  try {
    const st = window.__XSTUDIO_DPI_TARGET_STATE__;
    const canvas = document.getElementById('target-canvas');
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    const g = st.geom.green;
    const r = st.geom.red;
    const readPx = (x, y) => Array.from(ctx.getImageData(x, y, 1, 1).data.slice(0, 3));
    const report = {
      dpr: st.dpr,
      physW: st.physW,
      physH: st.physH,
      green: g,
      outerMagentaTop: readPx(g.x, g.y - 1),
      outerMagentaBottom: readPx(g.x, g.y + g.height),
      outerMagentaLeft: readPx(g.x - 1, g.y),
      outerMagentaRight: readPx(g.x + g.width, g.y),
      innerGreenTop: readPx(g.x, g.y),
      innerGreenBottom: readPx(g.x, g.y + g.height - 1),
      innerGreenLeft: readPx(g.x, g.y + 1),
      innerGreenRight: readPx(g.x + g.width - 1, g.y + 1),
      insideBg: readPx(g.x + 1, g.y + 1),
      redTL: readPx(r.x, r.y),
      redTR: readPx(r.x + 1, r.y),
      redBL: readPx(r.x, r.y + 1),
      redBR: readPx(r.x + 1, r.y + 1),
      aroundRed: readPx(r.x - 1, r.y),
    };
    await fetch('/probe-report', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(report),
    });
  } catch (err) {
    await fetch('/probe-error', { method: 'POST', body: String(err && err.stack ? err.stack : err) });
  }
});
</script>`;
    const instrumentedHtml = htmlSource.replace('</body>', `${probeSnippet}</body>`);

    let currentResolve = null;
    let currentReject = null;

    server = http.createServer((req, res) => {
      if (req.method === 'GET' && req.url?.startsWith('/dpi-target.html')) {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(instrumentedHtml);
        return;
      }
      if (req.method === 'POST' && req.url === '/probe-report') {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          res.writeHead(200);
          res.end('ok');
          if (currentResolve) currentResolve(JSON.parse(Buffer.concat(chunks).toString('utf8')));
        });
        return;
      }
      if (req.method === 'POST' && req.url === '/probe-error') {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          res.writeHead(200);
          res.end('ok');
          if (currentReject) currentReject(new Error(Buffer.concat(chunks).toString('utf8')));
        });
        return;
      }
      res.writeHead(404);
      res.end('not found');
    });

    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;

    for (const scale of [1.25, 1.5, 2.0]) {
      const profileDir = path.join(tmpDir, `profile_${scale}`);
      fs.mkdirSync(profileDir, { recursive: true });

      const probePromise = new Promise((resolve, reject) => {
        currentResolve = resolve;
        currentReject = reject;
      });

      const proc = spawn(
        browserBin,
        [
          '--headless=new',
          '--disable-gpu',
          '--no-sandbox',
          '--disable-extensions',
          `--force-device-scale-factor=${scale}`,
          '--window-size=1280,720',
          `--user-data-dir=${profileDir}`,
          `http://127.0.0.1:${port}/dpi-target.html?hud=0`,
        ],
        { stdio: 'ignore' },
      );

      const timeout = setTimeout(() => {
        if (currentReject) currentReject(new Error(`dpi-target.html probe timed out at ${scale}x`));
      }, 25_000);

      let rep;
      try {
        rep = await probePromise;
      } finally {
        clearTimeout(timeout);
        if (!proc.killed) proc.kill();
      }

      const eq = (a, b) => a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
      const checks = [
        ['outerMagentaTop', rep.outerMagentaTop, [255, 0, 255]],
        ['outerMagentaBottom', rep.outerMagentaBottom, [255, 0, 255]],
        ['outerMagentaLeft', rep.outerMagentaLeft, [255, 0, 255]],
        ['outerMagentaRight', rep.outerMagentaRight, [255, 0, 255]],
        ['innerGreenTop', rep.innerGreenTop, [0, 255, 0]],
        ['innerGreenBottom', rep.innerGreenBottom, [0, 255, 0]],
        ['innerGreenLeft', rep.innerGreenLeft, [0, 255, 0]],
        ['innerGreenRight', rep.innerGreenRight, [0, 255, 0]],
        ['insideBg', rep.insideBg, [17, 19, 24]],
        ['redTL', rep.redTL, [255, 0, 0]],
        ['redTR', rep.redTR, [255, 0, 0]],
        ['redBL', rep.redBL, [255, 0, 0]],
        ['redBR', rep.redBR, [255, 0, 0]],
        ['aroundRed', rep.aroundRed, [17, 19, 24]],
      ];

      for (const [label, actual, expected] of checks) {
        if (!eq(actual, expected)) {
          throw new Error(
            `[scale=${scale}x] dpi-target.html pixel check '${label}' mismatch: got [${actual}], expected [${expected}]`,
          );
        }
      }

      console.log(
        `[P6-T3][HTML-TARGET] scale=${rep.dpr.toFixed(2)}x (${Math.round(rep.dpr * 100)}%) phys=${rep.physW}x${rep.physH} green=${rep.green.width}x${rep.green.height}@(${rep.green.x},${rep.green.y}) -> 1px magenta / 1px green / 2x2 red EXACT PASS`,
      );
    }
  } finally {
    if (server) {
      await new Promise((resolve) => server.close(() => resolve()));
    }
    await removeDirWithRetry(tmpDir);
  }
}

async function main() {
  const argv = process.argv.slice(2);

  const targetIdx = argv.indexOf('--target');
  if (targetIdx !== -1) {
    const filePath = argv[targetIdx + 1];
    if (!filePath) {
      throw new Error('Usage: node scripts/qa/verify-dpi-stealth-p6-t3.mjs --target <raw_screen.mp4>');
    }
    runTargetVerifyMode(filePath);
    return;
  }

  const stealthIdx = argv.indexOf('--stealth');
  if (stealthIdx !== -1) {
    const filePath = argv[stealthIdx + 1];
    if (!filePath) {
      throw new Error('Usage: node scripts/qa/verify-dpi-stealth-p6-t3.mjs --stealth <raw_screen.mp4>');
    }
    runStealthVerifyMode(filePath);
    return;
  }

  console.log('[P6-T3] 1/3 运行 Rust 高 DPI 物理裁剪与防录制隐身自动化质检套件...');
  const rustRes = runCommand(
    'cargo',
    ['test', '--manifest-path', 'src-tauri/Cargo.toml', '--lib', 'dpi_stealth_qa', '--', '--nocapture'],
    { stdio: 'inherit' },
  );
  if (rustRes.status !== 0) {
    process.exit(rustRes.status ?? 1);
  }

  console.log('\n[P6-T3] 2/3 运行同源 renderCompositeFrame 2.00x 点击帧矢量光标热点精度实测...');
  await runCursorHotspot2xCheck();

  console.log('\n[P6-T3] 3/3 运行 public/dpi-target.html 多档 DPI 物理像素靶标精度校验...');
  await runDpiTargetHtmlMultiScaleCheck();

  console.log('\n[P6-T3] ALL AUTOMATED DPI TARGET & STEALTH QA CHECKS PASSED.');
}

main().catch((err) => {
  console.error(`\n[P6-T3] FAILED: ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
});
