#!/usr/bin/env node
/**
 * XStudio P6-T2 综合音画质检脚本：
 *   1. 默认模式：
 *      node scripts/qa/verify-media-p6-t2.mjs
 *      - 运行 Rust 真实导出链路质检套件（cargo test --lib media_qa -- --nocapture）
 *      - 运行同源预览 Canvas 与真实 export_pipeline.rs 导出帧 PSNR >= 38.0 dB 抽检
 *   2. 真机打板复核模式：
 *      node scripts/qa/verify-media-p6-t2.mjs --clapboard <mp4_path>
 *      - 校验 ISO BMFF 顶层 Box moov < mdat
 *      - 校验 ffprobe 音视频流时长差 <= 50ms
 *      - 提取白帧 pts_time 与 1000Hz 脉冲上升沿 pts_time，断言所有打板点 |delta| < 40ms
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

function runCommand(cmd, args, options = {}) {
  const res = spawnSync(cmd, args, {
    cwd: options.cwd ?? REPO_ROOT,
    env: options.env ?? process.env,
    encoding: options.encoding ?? 'utf8',
    maxBuffer: options.maxBuffer ?? 64 * 1024 * 1024,
    stdio: options.stdio ?? 'pipe',
  });
  if (res.error) {
    throw new Error(`Failed to spawn ${cmd}: ${res.error.message}`);
  }
  return res;
}

/**
 * 正规 ISO BMFF 顶层 Box 二进制解析器（支持 size == 1 的 64 位扩展长度与 size == 0 至文件尾）。
 */
function parseIsoBmffTopLevelBoxes(filePath) {
  const fd = fs.openSync(filePath, 'r');
  try {
    const stat = fs.fstatSync(fd);
    const fileLen = BigInt(stat.size);
    const boxes = [];
    let offset = 0n;
    const headerBuf = Buffer.alloc(8);
    const extBuf = Buffer.alloc(8);

    while (offset < fileLen) {
      if (fileLen - offset < 8n) {
        throw new Error(`Truncated ISO BMFF box header at offset ${offset}`);
      }
      fs.readSync(fd, headerBuf, 0, 8, Number(offset));
      const size32 = headerBuf.readUInt32BE(0);
      const boxType = headerBuf.subarray(4, 8).toString('ascii');

      let boxSize;
      if (size32 === 1) {
        if (fileLen - offset < 16n) {
          throw new Error(`Truncated 64-bit box header at offset ${offset}`);
        }
        fs.readSync(fd, extBuf, 0, 8, Number(offset + 8n));
        boxSize = extBuf.readBigUInt64BE(0);
        if (boxSize < 16n) {
          throw new Error(`Invalid 64-bit box size ${boxSize} at offset ${offset}`);
        }
      } else if (size32 === 0) {
        boxSize = fileLen - offset;
      } else {
        boxSize = BigInt(size32);
        if (boxSize < 8n) {
          throw new Error(`Invalid 32-bit box size ${boxSize} at offset ${offset}`);
        }
      }

      if (offset + boxSize > fileLen) {
        throw new Error(`Box '${boxType}' at ${offset} size ${boxSize} exceeds file length ${fileLen}`);
      }
      boxes.push({ type: boxType, offset: Number(offset), size: Number(boxSize) });
      offset += boxSize;
    }
    return boxes;
  } finally {
    fs.closeSync(fd);
  }
}

function assertMoovBeforeMdat(filePath) {
  const boxes = parseIsoBmffTopLevelBoxes(filePath);
  const moov = boxes.find((b) => b.type === 'moov');
  const mdat = boxes.find((b) => b.type === 'mdat');
  if (!moov || !mdat) {
    throw new Error(`Missing moov or mdat box in ${filePath}: ${JSON.stringify(boxes)}`);
  }
  if (!(moov.offset < mdat.offset)) {
    throw new Error(`moov_offset (${moov.offset}) >= mdat_offset (${mdat.offset}) in ${filePath}`);
  }
  return { moovOffset: moov.offset, mdatOffset: mdat.offset };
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
  throw new Error('未找到本机 Edge 或 Chrome 可执行文件，无法执行真实 Canvas 2D 同源 PSNR 抽检');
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

async function runSameSourcePsnrCheck() {
  console.log('\n[P6-T2][PSNR] 开始执行同源预览 Canvas 与 export_pipeline.rs 导出帧 PSNR 抽检...');
  const browserBin = findHeadlessBrowser();
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'xstudio_p6_t2_psnr_'));

  let server = null;
  let browserProc = null;

  try {
    const compositeRendererPath = path
      .join(REPO_ROOT, 'src', 'renderer', 'compositeRenderer.ts')
      .replace(/\\/g, '/');

    // 1. 生成调用真实 src/renderer/compositeRenderer.ts 的入口脚本并用 bun build 打包到系统临时目录
    const entryTs = path.join(tmpDir, 'psnr-entry.ts');
    const bundleJs = path.join(tmpDir, 'psnr-bundle.js');
    fs.writeFileSync(
      entryTs,
      `import { renderCompositeFrame } from ${JSON.stringify(compositeRendererPath)};

async function run() {
  const width = 1920;
  const height = 1080;

  // 构造贴近真实桌面应用的模拟源画面（深色桌面工作台：侧边栏、内容卡片、文档排版与主操作按钮）
  const srcCanvas = document.createElement('canvas');
  srcCanvas.width = width;
  srcCanvas.height = height;
  const sctx = srcCanvas.getContext('2d');
  if (!sctx) throw new Error('failed to create source 2d context');

  const bg = sctx.createLinearGradient(0, 0, width, height);
  bg.addColorStop(0, '#141821');
  bg.addColorStop(1, '#1d2432');
  sctx.fillStyle = bg;
  sctx.fillRect(0, 0, width, height);

  // 左侧导航栏与分隔线
  sctx.fillStyle = '#11151d';
  sctx.fillRect(0, 0, 320, height);
  sctx.fillStyle = '#2a3342';
  sctx.fillRect(320, 0, 2, height);

  // 顶部工具栏
  sctx.fillStyle = '#181e29';
  sctx.fillRect(322, 0, width - 322, 72);
  sctx.fillStyle = '#2a3342';
  sctx.fillRect(322, 72, width - 322, 1);

  // 侧边栏条目与主区域文档行（真实低饱和度 UI 配色）
  for (let i = 0; i < 12; i += 1) {
    const y = 112 + i * 64;
    sctx.fillStyle = i === 3 ? '#263244' : '#1b2230';
    sctx.fillRect(28, y - 10, 264, 40);
    sctx.fillStyle = '#94a3b8';
    sctx.fillRect(48, y + 4, 140 + ((i * 37) % 80), 12);

    sctx.fillStyle = '#cbd5e1';
    sctx.fillRect(384, y, 260 + ((i * 83) % 420), 14);
    sctx.fillStyle = '#64748b';
    sctx.fillRect(384, y + 24, 180 + ((i * 59) % 340), 10);
  }

  // 中心信息卡片与按钮
  sctx.fillStyle = '#202938';
  sctx.fillRect(920, 340, 480, 260);
  sctx.strokeStyle = '#334155';
  sctx.lineWidth = 2;
  sctx.strokeRect(920, 340, 480, 260);
  sctx.fillStyle = '#e2e8f0';
  sctx.font = '600 36px "Segoe UI", sans-serif';
  sctx.fillText('XStudio Workspace', 960, 420);
  sctx.fillStyle = '#94a3b8';
  sctx.font = '400 22px "Segoe UI", sans-serif';
  sctx.fillText('Same-source Canvas & FFmpeg Export', 960, 466);
  sctx.fillStyle = '#3b6ea5';
  sctx.fillRect(960, 508, 180, 44);
  sctx.fillStyle = '#f8fafc';
  sctx.font = '600 20px "Segoe UI", sans-serif';
  sctx.fillText('Export Video', 988, 537);

  // 调用 XStudio 真实的 renderCompositeFrame（渐变背景 + 圆角阴影 + Win11 标题栏 + 1.60x 缩放 + 矢量箭头光标）
  const outCanvas = document.createElement('canvas');
  outCanvas.width = width;
  outCanvas.height = height;
  const ctx = outCanvas.getContext('2d', { willReadFrequently: true });
  if (!ctx) throw new Error('failed to create output 2d context');

  renderCompositeFrame(ctx, srcCanvas, {
    width,
    height,
    sourceWidth: width,
    sourceHeight: height,
    appearance: {
      backgroundId: 'ocean',
      aspectRatio: '16:9',
      padding: 64,
      cornerRadius: 16,
      shadowIntensity: 75,
      frameStyle: 'win11',
      tilt3D: false,
    },
    zoom: {
      scale: 1.6,
      focus: { x: 0.56, y: 0.44 },
    },
    cursor: {
      position: { x: 0.56, y: 0.44 },
      opacity: 1,
      rotationRadians: 0,
      pressScale: 1,
      clickPhase: 0.25,
      style: 'system',
      scale: 1.25,
      cursorKind: 'arrow',
    },
    outputTimeSec: 1.5,
  });

  const rgba = ctx.getImageData(0, 0, width, height).data;
  const pngBlob = await new Promise<Blob>((resolve, reject) => {
    outCanvas.toBlob((blob) => {
      if (blob) resolve(blob);
      else reject(new Error('toBlob returned null'));
    }, 'image/png');
  });

  const pngRes = await fetch('/upload-png', {
    method: 'POST',
    headers: { 'Content-Type': 'image/png' },
    body: await pngBlob.arrayBuffer(),
  });
  if (!pngRes.ok) throw new Error('upload-png failed');

  const rgbaRes = await fetch('/upload-rgba', {
    method: 'POST',
    headers: { 'Content-Type': 'application/octet-stream' },
    body: rgba.buffer,
  });
  if (!rgbaRes.ok) throw new Error('upload-rgba failed');

  await fetch('/done', { method: 'POST', body: 'ok' });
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
      throw new Error(`bun build failed:\n${buildRes.stderr || buildRes.stdout}`);
    }

    const indexHtml = path.join(tmpDir, 'index.html');
    fs.writeFileSync(
      indexHtml,
      '<!doctype html><html><head><meta charset="utf-8"></head><body><script src="/psnr-bundle.js"></script></body></html>',
      'utf8',
    );

    const previewPng = path.join(tmpDir, 'preview.png');
    const previewRgba = path.join(tmpDir, 'preview.rgba');

    let resolveRender;
    let rejectRender;
    const renderDone = new Promise((resolve, reject) => {
      resolveRender = resolve;
      rejectRender = reject;
    });

    server = http.createServer((req, res) => {
      if (req.method === 'GET' && req.url === '/index.html') {
        res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
        res.end(fs.readFileSync(indexHtml));
        return;
      }
      if (req.method === 'GET' && req.url === '/psnr-bundle.js') {
        res.writeHead(200, { 'Content-Type': 'application/javascript; charset=utf-8' });
        res.end(fs.readFileSync(bundleJs));
        return;
      }
      if (req.method === 'POST' && (req.url === '/upload-png' || req.url === '/upload-rgba')) {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          const buf = Buffer.concat(chunks);
          fs.writeFileSync(req.url === '/upload-png' ? previewPng : previewRgba, buf);
          res.writeHead(200);
          res.end('ok');
        });
        return;
      }
      if (req.method === 'POST' && req.url === '/done') {
        res.writeHead(200);
        res.end('ok');
        resolveRender();
        return;
      }
      if (req.method === 'POST' && req.url === '/error') {
        const chunks = [];
        req.on('data', (c) => chunks.push(c));
        req.on('end', () => {
          res.writeHead(200);
          res.end('ok');
          rejectRender(new Error(`Headless render error: ${Buffer.concat(chunks).toString('utf8')}`));
        });
        return;
      }
      res.writeHead(404);
      res.end('not found');
    });

    await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
    const port = server.address().port;
    const profileDir = path.join(tmpDir, 'browser-profile');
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
      rejectRender(new Error('Headless Canvas 2D render timed out after 30s'));
    }, 30_000);

    try {
      await renderDone;
    } finally {
      clearTimeout(timeout);
      if (browserProc && !browserProc.killed) {
        browserProc.kill();
      }
    }

    if (!fs.existsSync(previewPng) || !fs.existsSync(previewRgba)) {
      throw new Error('Headless browser did not produce preview.png and preview.rgba');
    }

    // 2. 通过 Rust 真实 export_pipeline.rs 编码路径将 preview.rgba 编为 exported.mp4
    const exportedMp4 = path.join(tmpDir, 'exported.mp4');
    const bridgeRes = runCommand(
      'cargo',
      [
        'test',
        '--manifest-path',
        'src-tauri/Cargo.toml',
        '--lib',
        'media::media_qa_tests::qa_psnr_bridge_encode_rgba_via_export_pipeline',
        '--',
        '--exact',
        '--nocapture',
      ],
      {
        env: {
          ...process.env,
          XSTUDIO_QA_PSNR_RGBA_PATH: previewRgba,
          XSTUDIO_QA_PSNR_OUT_MP4: exportedMp4,
          XSTUDIO_QA_PSNR_WIDTH: '1920',
          XSTUDIO_QA_PSNR_HEIGHT: '1080',
          XSTUDIO_QA_PSNR_FPS: '30',
          XSTUDIO_QA_PSNR_FRAMES: '12',
        },
      },
    );
    if (bridgeRes.status !== 0 || !fs.existsSync(exportedMp4)) {
      throw new Error(`Rust PSNR bridge failed (exists=${fs.existsSync(exportedMp4)}):\n${bridgeRes.stdout}\n${bridgeRes.stderr}`);
    }
    for (const line of bridgeRes.stdout.split(/\r?\n/)) {
      if (line.includes('[P6-T2]')) {
        console.log(line);
      }
    }

    // 3. 解码导出 MP4 第 5 帧为 exported.png，并执行 ffmpeg psnr 对比
    const exportedPng = path.join(tmpDir, 'exported.png');
    const decRes = runCommand('ffmpeg', [
      '-hide_banner',
      '-loglevel',
      'error',
      '-y',
      '-i',
      exportedMp4,
      '-vf',
      'select=eq(n\\,5)',
      '-vframes',
      '1',
      exportedPng,
    ]);
    if (decRes.status !== 0 || !fs.existsSync(exportedPng)) {
      throw new Error(`Decode exported frame failed: ${decRes.stderr}`);
    }

    const psnrRes = runCommand('ffmpeg', [
      '-hide_banner',
      '-i',
      previewPng,
      '-i',
      exportedPng,
      '-lavfi',
      'psnr',
      '-f',
      'null',
      '-',
    ]);
    if (psnrRes.status !== 0) {
      throw new Error(`FFmpeg PSNR measurement failed: ${psnrRes.stderr}`);
    }

    const combined = `${psnrRes.stdout}\n${psnrRes.stderr}`;
    const psnrLine = combined.split(/\r?\n/).find((l) => /PSNR\s+/i.test(l)) ?? '';
    if (psnrLine) {
      console.log(`[P6-T2][PSNR] raw: ${psnrLine.trim()}`);
    }
    const match = combined.match(/average:([0-9]+(?:\.[0-9]+)?|inf)/i);
    if (!match) {
      throw new Error(`Could not parse PSNR average from FFmpeg output:\n${combined}`);
    }
    const rawVal = match[1].toLowerCase();
    const psnrDb = rawVal === 'inf' ? Number.POSITIVE_INFINITY : Number.parseFloat(rawVal);
    console.log(
      `[P6-T2][PSNR] preview.png vs exported.png (1920x1080, Win11 + 1.60x zoom + arrow cursor): average=${psnrDb.toFixed(2)} dB (spec: >= 38.00 dB)`,
    );
    if (!(psnrDb >= 38.0)) {
      throw new Error(`Same-source PSNR ${psnrDb.toFixed(2)} dB < 38.00 dB spec`);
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

function runClapboardVerifyMode(mp4Path) {
  const resolved = path.resolve(mp4Path);
  if (!fs.existsSync(resolved)) {
    throw new Error(`Clapboard MP4 not found: ${resolved}`);
  }
  console.log(`[P6-T2][CLAPBOARD-CLI] 正在复核打板视频: ${resolved}`);

  // 1. ISO BMFF moov < mdat
  const { moovOffset, mdatOffset } = assertMoovBeforeMdat(resolved);
  console.log(`[P6-T2][CLAPBOARD-CLI] ISO BMFF: moov=${moovOffset} < mdat=${mdatOffset} (OK)`);

  // 2. ffprobe 时长差 <= 50ms
  const probeRes = runCommand('ffprobe', [
    '-v',
    'error',
    '-show_format',
    '-show_streams',
    '-of',
    'json',
    resolved,
  ]);
  if (probeRes.status !== 0) {
    throw new Error(`ffprobe failed: ${probeRes.stderr}`);
  }
  const probe = JSON.parse(probeRes.stdout);
  const vStream = probe.streams.find((s) => s.codec_type === 'video');
  const aStream = probe.streams.find((s) => s.codec_type === 'audio');
  if (!vStream || !aStream) {
    throw new Error('MP4 must contain both video and audio streams');
  }
  const vDur = Number.parseFloat(vStream.duration);
  const aDur = Number.parseFloat(aStream.duration);
  const durDiffMs = Math.abs(vDur - aDur) * 1000;
  console.log(
    `[P6-T2][CLAPBOARD-CLI] duration: video=${vDur.toFixed(4)}s audio=${aDur.toFixed(4)}s |diff|=${durDiffMs.toFixed(2)}ms (spec: <= 50.00ms)`,
  );
  if (durDiffMs > 50.0) {
    throw new Error(`Duration diff ${durDiffMs.toFixed(2)}ms > 50.00ms`);
  }

  // 3. 提取中心白帧 pts_time
  const flashRes = runCommand('ffmpeg', [
    '-hide_banner',
    '-i',
    resolved,
    '-vf',
    'crop=128:128:(iw-128)/2:(ih-128)/2,signalstats,metadata=mode=print:key=lavfi.signalstats.YAVG',
    '-f',
    'null',
    '-',
  ]);
  if (flashRes.status !== 0) {
    throw new Error(`ffmpeg signalstats failed: ${flashRes.stderr}`);
  }
  let curPts = null;
  const rawFlashes = [];
  for (const line of flashRes.stderr.split(/\r?\n/)) {
    const ptsMatch = line.match(/pts_time:([0-9.]+)/);
    if (ptsMatch) {
      curPts = Number.parseFloat(ptsMatch[1]);
      continue;
    }
    const yMatch = line.match(/lavfi\.signalstats\.YAVG=([0-9.]+)/);
    if (yMatch && curPts !== null && Number.parseFloat(yMatch[1]) > 200.0) {
      rawFlashes.push(curPts);
    }
  }
  const flashes = [];
  for (const pts of rawFlashes) {
    if (flashes.length === 0 || pts - flashes[flashes.length - 1] > 0.25) {
      flashes.push(pts);
    }
  }

  // 4. 提取 1000Hz 脉冲包络上升沿 pts_time
  const beepRes = runCommand(
    'ffmpeg',
    [
      '-hide_banner',
      '-loglevel',
      'error',
      '-i',
      resolved,
      '-vn',
      '-af',
      'bandpass=f=1000:w=120:t=h',
      '-ac',
      '1',
      '-ar',
      '48000',
      '-f',
      'f32le',
      'pipe:1',
    ],
    { encoding: 'buffer', maxBuffer: 256 * 1024 * 1024 },
  );
  if (beepRes.status !== 0) {
    throw new Error(`ffmpeg 1kHz extraction failed: ${beepRes.stderr.toString('utf8')}`);
  }
  const pcmBuf = beepRes.stdout;
  const totalSamples = Math.floor(pcmBuf.length / 4);
  const win = 96; // 2ms @ 48kHz
  const threshold = 0.08;
  const beeps = [];
  let armed = true;
  let lastEdge = -1.0;
  for (let i = 0; i + win <= totalSamples; i += win) {
    let sumSq = 0;
    for (let j = 0; j < win; j += 1) {
      const s = pcmBuf.readFloatLE((i + j) * 4);
      sumSq += s * s;
    }
    const rms = Math.sqrt(sumSq / win);
    const tSec = i / 48000;
    if (armed && rms >= threshold && tSec - lastEdge > 0.25) {
      beeps.push(tSec);
      lastEdge = tSec;
      armed = false;
    } else if (!armed && rms < threshold * 0.25) {
      armed = true;
    }
  }

  if (flashes.length === 0 || beeps.length === 0) {
    throw new Error(`Insufficient clapboard events detected: flashes=${flashes.length}, beeps=${beeps.length}`);
  }

  let maxDeltaMs = 0;
  for (let i = 0; i < flashes.length; i += 1) {
    const vf = flashes[i];
    let nearest = beeps[0];
    let bestDist = Math.abs(vf - nearest);
    for (const b of beeps) {
      const d = Math.abs(vf - b);
      if (d < bestDist) {
        bestDist = d;
        nearest = b;
      }
    }
    const deltaMs = bestDist * 1000;
    if (deltaMs > maxDeltaMs) maxDeltaMs = deltaMs;
    console.log(
      `[P6-T2][CLAPBOARD-CLI] point #${i + 1}: video_flash=${vf.toFixed(4)}s audio_beep=${nearest.toFixed(4)}s |delta|=${deltaMs.toFixed(2)}ms (spec: < 40.00ms)`,
    );
    if (bestDist >= 0.04) {
      throw new Error(`Clapboard point #${i + 1} sync delta ${deltaMs.toFixed(2)}ms >= 40.00ms`);
    }
  }
  console.log(
    `[P6-T2][CLAPBOARD-CLI] PASS: ${flashes.length} points verified, max |delta|=${maxDeltaMs.toFixed(2)}ms (< 40.00ms), |dur_diff|=${durDiffMs.toFixed(2)}ms (<= 50.00ms)`,
  );
}

async function main() {
  const argv = process.argv.slice(2);
  const clapIdx = argv.indexOf('--clapboard');
  if (clapIdx !== -1) {
    const target = argv[clapIdx + 1];
    if (!target) {
      throw new Error('Usage: node scripts/qa/verify-media-p6-t2.mjs --clapboard <mp4_path>');
    }
    runClapboardVerifyMode(target);
    return;
  }

  console.log('[P6-T2] 1/2 运行 Rust 真实导出链路自动化质检套件...');
  const rustRes = runCommand(
    'cargo',
    ['test', '--manifest-path', 'src-tauri/Cargo.toml', '--lib', 'media_qa', '--', '--nocapture'],
    { stdio: 'inherit' },
  );
  if (rustRes.status !== 0) {
    process.exit(rustRes.status ?? 1);
  }

  console.log('\n[P6-T2] 2/2 运行同源预览与导出帧 PSNR >= 38.0 dB 真实抽检...');
  await runSameSourcePsnrCheck();

  console.log('\n[P6-T2] ALL AUTOMATED MEDIA QA CHECKS PASSED.');
}

main().catch((err) => {
  console.error(`\n[P6-T2] FAILED: ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
});
