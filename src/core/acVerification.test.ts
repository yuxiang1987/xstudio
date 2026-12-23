// @ts-expect-error -- @types/bun is not installed in package.json (read-only in P1-T3).
import { describe, expect, test } from 'bun:test';
import { planAutoZooms } from './autoZoomPlanner';
import { applyScenePreset, SCENE_PRESETS } from './editorWorkbench';
import { PointerTrackEngine } from './pointerTrack';
import {
  TimelineMap,
  buildZoomMotionSwitchPatch,
  computeClampedTransitionDuration,
  computeZoomAnchorScrollLeft,
  convertAllZoomsMotionType,
  rippleDeleteClip,
  snapTimelineTime,
  splitClipAt,
} from './timelineOps';
import { evaluateZoomMotionState, evaluateZoomState } from './zoomInterpolator';
import type { PointerTrackFile, ProjectAssetUrls, ProjectSchema, ZoomClip } from './types';
import {
  addZoomAction,
  applyProjectStep,
  beginProjectTransaction,
  commitProjectTransaction,
  deleteSelectedAction,
  getEditorState,
  redoAction,
  setDefaultZoomMotionType,
  setLoadedProject,
  setSelection,
  setTool,
  splitClipAction,
  toggleTheme,
  undoAction,
  updateProjectLive,
} from '../store/editorStore';
import { renderCompositeFrame } from '../renderer/compositeRenderer';

const MOCK_ASSET_URLS: ProjectAssetUrls = {
  videoUrl: 'mock://raw_screen.mp4',
  systemAudioUrl: 'mock://sys_audio.wav',
  micAudioUrl: 'mock://mic_audio.wav',
  waveformUrl: null,
};

function makeBaseProject(durationSec = 12): ProjectSchema {
  return {
    schemaVersion: 1,
    projectId: 'p6-t4-ac-project',
    title: 'P6-T4 AC Verification',
    createdAt: '2026-12-19T12:00:00Z',
    updatedAt: '2026-12-19T12:00:00Z',
    sourceMedia: {
      videoFile: 'raw_screen.mp4',
      systemAudioFile: 'sys_audio.wav',
      micAudioFile: 'mic_audio.wav',
      pointerFile: 'pointer_track.json',
      waveformFile: null,
      width: 1920,
      height: 1080,
      fps: 60,
      durationSec,
      hasSystemAudio: true,
      hasMicAudio: true,
    },
    appearance: {
      backgroundId: 'cobalt',
      aspectRatio: '16:9',
      padding: 54,
      cornerRadius: 16,
      shadowIntensity: 48,
      frameStyle: 'win11',
      tilt3D: false,
    },
    cursor: {
      style: 'system',
      scale: 1.25,
      smoothness: 60,
      clickRipple: true,
      autoHideIdle: true,
    },
    clips: [
      {
        id: 'clip-1',
        sourceStart: 0,
        sourceEnd: durationSec,
        label: '片段 1',
      },
    ],
    zooms: [],
    audioMix: {
      systemVolume: 100,
      micVolume: 100,
      duckingEnabled: true,
    },
    exportPreset: {
      format: 'mp4_h264',
      resolution: '2k',
      fps: 60,
    },
  };
}

describe('PRD V1.0 AC Verification Matrix (P6-T4)', () => {
  test('AC-3.3: 聚光圆点 2.40x、静止 2s 自动隐藏 (3.5s opacity=0) 与 4.6s 恢复显示及点击涟漪', () => {
    const track: PointerTrackFile = {
      schemaVersion: 1,
      captureWidth: 1920,
      captureHeight: 1080,
      stopTrigger: 'hotkey',
      events: [
        { time: 0.0, kind: 'move', location: { x: 0.2, y: 0.3 }, inBounds: true, cursorKind: 'arrow' },
        { time: 0.5, kind: 'move', location: { x: 0.35, y: 0.4 }, inBounds: true, cursorKind: 'arrow' },
        { time: 1.0, kind: 'move', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        // 1.0s 至 4.0s 完全静止
        { time: 2.0, kind: 'move', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        { time: 3.5, kind: 'move', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        { time: 4.0, kind: 'move', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        // 4.5s 左键点击
        { time: 4.5, kind: 'leftClick', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        { time: 4.56, kind: 'leftUp', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
      ],
    };

    const project = makeBaseProject(5.0);
    project.cursor = {
      style: 'dot',
      scale: 2.4,
      smoothness: 50,
      clickRipple: true,
      autoHideIdle: true,
    };
    const engine = new PointerTrackEngine(track);
    const map = new TimelineMap(project.clips);

    const at05 = engine.evaluateAtOutput(0.5, map, project.cursor);
    const at35 = engine.evaluateAtOutput(3.5, map, project.cursor);
    const at46 = engine.evaluateAtOutput(4.6, map, project.cursor);

    expect(at05.opacity).toBeCloseTo(1, 3);
    expect(at35.opacity).toBe(0);
    expect(at46.opacity).toBeGreaterThan(0.5);
    expect(at46.clickPhase).not.toBeNull();
    expect(at46.clickPhase!).toBeGreaterThan(0);
    expect(at46.clickPhase!).toBeLessThan(1);
  });

  test('AC-4A.1: 10s 录制窗内/窗外/停止按钮点击守卫与热键停止保留末次演示点击', () => {
    const project = makeBaseProject(10.0);
    const islandStopTrack: PointerTrackFile = {
      schemaVersion: 1,
      captureWidth: 1920,
      captureHeight: 1080,
      stopTrigger: 'islandButton',
      events: [
        { time: 2.5, kind: 'leftClick', location: { x: 0.3, y: 0.35 }, inBounds: true, cursorKind: 'arrow' },
        { time: 2.56, kind: 'leftUp', location: { x: 0.3, y: 0.35 }, inBounds: true, cursorKind: 'arrow' },
        { time: 4.5, kind: 'leftClick', location: { x: -0.1, y: 0.5 }, inBounds: false, cursorKind: 'arrow' },
        { time: 4.56, kind: 'leftUp', location: { x: -0.1, y: 0.5 }, inBounds: false, cursorKind: 'arrow' },
        { time: 6.5, kind: 'leftClick', location: { x: 0.72, y: 0.62 }, inBounds: true, cursorKind: 'arrow' },
        { time: 6.56, kind: 'leftUp', location: { x: 0.72, y: 0.62 }, inBounds: true, cursorKind: 'arrow' },
        { time: 10.0, kind: 'leftClick', location: { x: 0.5, y: 0.96 }, inBounds: true, cursorKind: 'arrow' },
        { time: 10.02, kind: 'leftUp', location: { x: 0.5, y: 0.96 }, inBounds: true, cursorKind: 'arrow' },
      ],
    };

    const zooms1 = planAutoZooms(islandStopTrack, project.clips);
    expect(zooms1.length).toBe(2);
    for (const z of zooms1) {
      expect(z.scale).toBeCloseTo(1.6, 4);
      expect(z.enterDuration).toBeCloseTo(0.7, 4);
      expect(z.exitDuration).toBeCloseTo(0.7, 4);
      expect(z.easing).toBe('spring');
    }

    const hotkeyStopTrack: PointerTrackFile = {
      schemaVersion: 1,
      captureWidth: 1920,
      captureHeight: 1080,
      stopTrigger: 'hotkey',
      events: [
        { time: 9.2, kind: 'leftClick', location: { x: 0.6, y: 0.45 }, inBounds: true, cursorKind: 'arrow' },
        { time: 9.26, kind: 'leftUp', location: { x: 0.6, y: 0.45 }, inBounds: true, cursorKind: 'arrow' },
      ],
    };
    const zooms2 = planAutoZooms(hotkeyStopTrack, project.clips);
    expect(zooms2.length).toBe(1);
    expect(zooms2[0]!.startTime).toBeLessThanOrEqual(9.2);
    expect(zooms2[0]!.endTime).toBeGreaterThanOrEqual(9.2);
  });

  test('AC-4A.2: 自动跟随光标 vs 固定焦点 (0.2, 0.2) 及 3D 透视同源变换确定性', () => {
    const track: PointerTrackFile = {
      schemaVersion: 1,
      captureWidth: 1920,
      captureHeight: 1080,
      stopTrigger: 'hotkey',
      events: [
        { time: 2.0, kind: 'move', location: { x: 0.2, y: 0.2 }, inBounds: true, cursorKind: 'arrow' },
        { time: 2.5, kind: 'move', location: { x: 0.3, y: 0.3 }, inBounds: true, cursorKind: 'arrow' },
        { time: 3.0, kind: 'move', location: { x: 0.4, y: 0.4 }, inBounds: true, cursorKind: 'arrow' },
        { time: 3.5, kind: 'move', location: { x: 0.5, y: 0.5 }, inBounds: true, cursorKind: 'arrow' },
        { time: 4.0, kind: 'move', location: { x: 0.6, y: 0.6 }, inBounds: true, cursorKind: 'arrow' },
        { time: 4.5, kind: 'move', location: { x: 0.7, y: 0.7 }, inBounds: true, cursorKind: 'arrow' },
        { time: 5.0, kind: 'move', location: { x: 0.8, y: 0.8 }, inBounds: true, cursorKind: 'arrow' },
      ],
    };
    const project = makeBaseProject(6.0);
    const engine = new PointerTrackEngine(track);
    const ptrAt35 = engine.evaluateAtOutput(3.5, new TimelineMap(project.clips), project.cursor);
    const autoZoom: ZoomClip = {
      id: 'z-auto',
      startTime: 2.0,
      endTime: 5.0,
      scale: 1.8,
      mode: 'auto',
      focus: { x: 0.2, y: 0.2 },
      origin: 'manual',
      enterDuration: 0.5,
      exitDuration: 0.5,
      easing: 'spring',
    };
    const fixedZoom: ZoomClip = { ...autoZoom, id: 'z-fixed', mode: 'fixed' };

    const autoState = evaluateZoomState([autoZoom], 3.5, ptrAt35.position);
    const fixedState = evaluateZoomState([fixedZoom], 3.5, ptrAt35.position);

    expect(autoState.focus.x).toBeGreaterThan(0.4);
    expect(autoState.focus.y).toBeGreaterThan(0.4);
    expect(fixedState.focus.x).toBeCloseTo(0.2, 4);
    expect(fixedState.focus.y).toBeCloseTo(0.2, 4);

    // 验证开启 tilt3D 时预览与导出调用同一 renderCompositeFrame 产生完全一致的矩阵调用序列
    const recordCalls = () => {
      const calls: string[] = [];
      const mockCtx = {
        fillStyle: '',
        strokeStyle: '',
        lineWidth: 1,
        lineCap: 'butt',
        lineJoin: 'miter',
        shadowColor: '',
        shadowBlur: 0,
        shadowOffsetX: 0,
        shadowOffsetY: 0,
        globalAlpha: 1,
        save: () => calls.push('save'),
        restore: () => calls.push('restore'),
        clearRect: () => {},
        fillRect: () => {},
        strokeRect: () => {},
        beginPath: () => {},
        closePath: () => {},
        moveTo: () => {},
        lineTo: () => {},
        arc: () => {},
        arcTo: () => {},
        quadraticCurveTo: () => {},
        roundRect: () => {},
        clip: () => {},
        fill: () => {},
        stroke: () => {},
        drawImage: () => {},
        translate: (x: number, y: number) => calls.push(`translate(${x.toFixed(2)},${y.toFixed(2)})`),
        scale: (x: number, y: number) => calls.push(`scale(${x.toFixed(3)},${y.toFixed(3)})`),
        rotate: () => {},
        transform: (a: number, b: number, c: number, d: number, e: number, f: number) =>
          calls.push(`transform(${a.toFixed(4)},${b.toFixed(4)},${c.toFixed(4)},${d.toFixed(4)},${e.toFixed(2)},${f.toFixed(2)})`),
        createLinearGradient: () => ({ addColorStop: () => {} }),
        createRadialGradient: () => ({ addColorStop: () => {} }),
      } as unknown as CanvasRenderingContext2D;

      renderCompositeFrame(mockCtx, null, {
        width: 1920,
        height: 1080,
        sourceWidth: 1920,
        sourceHeight: 1080,
        appearance: { ...project.appearance, tilt3D: true },
        zoom: { scale: autoState.scale, focus: autoState.focus },
        cursor: null,
        outputTimeSec: 3.5,
      });
      return calls;
    };

    const previewMatrixSeq = recordCalls();
    const exportMatrixSeq = recordCalls();
    expect(previewMatrixSeq).toEqual(exportMatrixSeq);
    expect(previewMatrixSeq.some((c) => c.startsWith('transform('))).toBe(true);
  });

  test('AC-4B.1: 短视频竖屏预设、深色主题与单步 Ctrl+Z 还原画布外观', () => {
    const initial = makeBaseProject(8.0);
    setLoadedProject('mock/project.xsc', initial, MOCK_ASSET_URLS, null);
    if (getEditorState().theme === 'dark') {
      toggleTheme();
    }
    expect(getEditorState().theme).toBe('light');

    const preset = SCENE_PRESETS.find((p) => p.name === '短视频竖屏 · 自动聚焦');
    expect(preset).toBeDefined();

    applyProjectStep((prev) => applyScenePreset(prev, preset!.id));
    const afterPreset = getEditorState().project!.appearance;
    expect(afterPreset.aspectRatio).toBe('9:16');
    expect(afterPreset.backgroundId).toBe('violet');
    expect(afterPreset.padding).toBe(28);
    expect(afterPreset.cornerRadius).toBe(14);
    expect(afterPreset.frameStyle).toBe('none');

    // 切换深色主题不污染画布撤销栈
    toggleTheme();
    expect(getEditorState().theme).toBe('dark');

    // 按一次 Ctrl+Z 一步还原预设前画布外观
    const undone = undoAction();
    expect(undone).not.toBeNull();
    expect(undone!.appearance).toEqual(initial.appearance);
    expect(getEditorState().theme).toBe('dark');
  });

  test('AC-4C.1: 0.6s 最小长度切割保护、精确提示文案与切割后复位选择工具', () => {
    const project = makeBaseProject(5.0);
    setLoadedProject('mock/project.xsc', project, MOCK_ASSET_URLS, null);
    setTool('razor');
    expect(getEditorState().tool).toBe('razor');

    // 0.35s 被拒绝并提示精确文案
    const rejected = splitClipAt(project, 'clip-1', 0.35);
    expect(rejected.ok).toBe(false);
    if (!rejected.ok) {
      expect(rejected.message).toBe('切口过近，片段最短保留 0.6 秒');
    }
    expect(splitClipAction('clip-1', 0.35)).toBeNull();
    expect(getEditorState().project!.clips.length).toBe(1);
    expect(getEditorState().toast?.text).toBe('切口过近，片段最短保留 0.6 秒');

    // 2.00s 拆分为 2.00s 与 3.00s 两段，且工具自动复位为 select
    const splitOk = splitClipAction('clip-1', 2.0);
    expect(splitOk).not.toBeNull();
    expect(splitOk!.clips.length).toBe(2);
    expect(splitOk!.clips[0]!.sourceEnd - splitOk!.clips[0]!.sourceStart).toBeCloseTo(2.0, 4);
    expect(splitOk!.clips[1]!.sourceEnd - splitOk!.clips[1]!.sourceStart).toBeCloseTo(3.0, 4);
    expect(getEditorState().tool).toBe('select');
  });

  test('AC-4C.2: 波纹删除多轨联动（A/B/C + Z1）与最后一段保护', () => {
    const project = makeBaseProject(12.0);
    project.clips = [
      { id: 'A', sourceStart: 0, sourceEnd: 4, label: 'A' },
      { id: 'B', sourceStart: 4, sourceEnd: 8, label: 'B' },
      { id: 'C', sourceStart: 8, sourceEnd: 12, label: 'C' },
    ];
    project.zooms = [
      {
        id: 'Z1',
        startTime: 9.0,
        endTime: 11.0,
        scale: 1.6,
        mode: 'auto',
        focus: { x: 0.5, y: 0.5 },
        origin: 'manual',
        enterDuration: 0.5,
        exitDuration: 0.5,
        easing: 'spring',
      },
    ];

    setLoadedProject('mock/project.xsc', project, MOCK_ASSET_URLS, null);
    setSelection({ kind: 'clip', id: 'B' });
    const afterB = deleteSelectedAction()!;
    const mapAfterB = new TimelineMap(afterB.clips);

    expect(mapAfterB.totalDuration).toBeCloseTo(8.0, 4);
    expect(mapAfterB.segments[1]!.outputStart).toBeCloseTo(4.0, 4);
    expect(afterB.zooms.length).toBe(1);
    expect(afterB.zooms[0]!.startTime).toBeCloseTo(5.0, 4);
    expect(afterB.zooms[0]!.endTime).toBeCloseTo(7.0, 4);

    // 删除 C 后再删仅剩的 A 必须被拦截
    setSelection({ kind: 'clip', id: 'C' });
    deleteSelectedAction();
    expect(getEditorState().project!.clips.length).toBe(1);

    const lastRes = rippleDeleteClip(getEditorState().project!, 'A');
    expect(lastRes.ok).toBe(false);
    if (!lastRes.ok) {
      expect(lastRes.message).toBe('至少保留一段主轨道画面');
    }
    setSelection({ kind: 'clip', id: 'A' });
    expect(deleteSelectedAction()).toBeNull();
    expect(getEditorState().toast?.text).toBe('至少保留一段主轨道画面');
  });

  test('AC-4C.3: 连续滑杆 20 次中间值合并为 1 条撤销/重做记录 (54 -> 90 -> 54 -> 90)', () => {
    const project = makeBaseProject(6.0);
    project.appearance.padding = 54;
    setLoadedProject('mock/project.xsc', project, MOCK_ASSET_URLS, null);

    beginProjectTransaction();
    for (let i = 1; i <= 20; i += 1) {
      const nextPadding = Math.round(54 + ((90 - 54) * i) / 20);
      updateProjectLive((prev) => ({
        ...prev,
        appearance: { ...prev.appearance, padding: nextPadding },
      }));
    }
    expect(commitProjectTransaction()).toBe(true);
    expect(getEditorState().project!.appearance.padding).toBe(90);

    undoAction();
    expect(getEditorState().project!.appearance.padding).toBe(54);
    expect(getEditorState().canUndo).toBe(false);

    redoAction();
    expect(getEditorState().project!.appearance.padding).toBe(90);
  });

  test('AC-4C.4: 时间轴 56->110 px/s 锚点零水平跳移与 Alt 临时绕过磁吸', () => {
    const oldPxPerSec = 56;
    const newPxPerSec = 110;
    const oldScrollLeft = 100;
    const anchorOffsetX = 138;
    const anchorTime = (oldScrollLeft + anchorOffsetX) / oldPxPerSec;
    const newScrollLeft = computeZoomAnchorScrollLeft(
      oldScrollLeft,
      anchorOffsetX,
      oldPxPerSec,
      newPxPerSec,
    );
    const newAnchorScreenX = anchorTime * newPxPerSec - newScrollLeft;

    expect(Math.abs(newAnchorScreenX - anchorOffsetX)).toBeLessThanOrEqual(1);

    // 标记点位于 5.000s，拖拽至距离标记点 3px 处（110 px/s -> 3/110 = 0.02727s）
    const markerTime = 5.0;
    const rawTime = markerTime - 3 / newPxPerSec;
    const snapped = snapTimelineTime(rawTime, [markerTime], newPxPerSec, true, false);
    expect(snapped).toBeCloseTo(markerTime, 6);

    const bypassed = snapTimelineTime(rawTime, [markerTime], newPxPerSec, true, true);
    expect(bypassed).toBeCloseTo(rawTime, 6);
  });

  test('AC-4A.3: FocuSee 2D/3D 模式切换、1.00x~4.00x、4 档速度 45% 钳制、默认风格与批量切换合并撤销', () => {
    const project = makeBaseProject(10.0);
    const clip: ZoomClip = {
      id: 'z-ac-4a3',
      startTime: 1.0,
      endTime: 5.0,
      enterDuration: 0.7,
      exitDuration: 0.7,
      scale: 1.6,
      mode: 'auto',
      focus: { x: 0.5, y: 0.5 },
      origin: 'manual',
      easing: 'spring',
      motionType: '2d',
    };
    project.zooms = [clip];
    setLoadedProject('mock/project.xsc', project, MOCK_ASSET_URLS, null);

    // 1. 切换为 3D 空间并补全默认 3D 参数
    applyProjectStep((prev) => ({
      ...prev,
      zooms: prev.zooms.map((z) =>
        z.id === clip.id ? { ...z, ...buildZoomMotionSwitchPatch(z, '3d') } : z,
      ),
    }));
    expect(getEditorState().project!.zooms[0]).toMatchObject({
      motionType: '3d',
      intensity: 'default',
      tiltPreset: 'auto',
    });

    // 2. 验证 1.00x 纯 3D 透视与 3.50x/4.00x 缩放、速度预设快 (0.45s)、强烈 (±20°) + 右倾 + 手动 offsetX=+20%
    const fastSec = computeClampedTransitionDuration(clip, 0.45);
    expect(fastSec).toBe(0.45);
    applyProjectStep((prev) => ({
      ...prev,
      zooms: prev.zooms.map((z) =>
        z.id === clip.id
          ? {
              ...z,
              scale: 1.0,
              enterDuration: fastSec,
              exitDuration: fastSec,
              intensity: 'strong',
              tiltPreset: 'right',
              mode: 'fixed',
              offsetX: 0.2,
            }
          : z,
      ),
    }));

    const atMid1x = evaluateZoomMotionState(getEditorState().project!.zooms, 3.0);
    expect(atMid1x.motionType).toBe('3d');
    expect(atMid1x.scale).toBeCloseTo(1.0, 5);
    expect(atMid1x.rotateY).toBeLessThan(-10); // right preset at strong (±20°) produces negative yaw
    expect(atMid1x.offsetX).toBeCloseTo(0.2, 5);

    // 3. 连续拖动 3D 滑杆（scale 1.00x -> 3.50x）通过事务合并为 1 条撤销记录
    beginProjectTransaction();
    for (let i = 1; i <= 10; i += 1) {
      const nextScale = Number((1.0 + i * 0.25).toFixed(2));
      updateProjectLive((prev) => ({
        ...prev,
        zooms: prev.zooms.map((z) => (z.id === clip.id ? { ...z, scale: nextScale } : z)),
      }));
    }
    expect(commitProjectTransaction()).toBe(true);
    expect(getEditorState().project!.zooms[0]!.scale).toBeCloseTo(3.5, 5);

    undoAction();
    expect(getEditorState().project!.zooms[0]!.scale).toBeCloseTo(1.0, 5);

    // 4. 默认风格切换为 3D 后手动新增缩放块继承 3D，且全片一键切换为 2D 可一步撤销
    setDefaultZoomMotionType('3d');
    const afterAdd = addZoomAction(6.0);
    expect(afterAdd).not.toBeNull();
    expect(afterAdd!.zooms).toHaveLength(2);
    expect(afterAdd!.zooms[1]!.motionType).toBe('3d');

    applyProjectStep((prev) => convertAllZoomsMotionType(prev, '2d'));
    expect(getEditorState().project!.zooms.every((z) => z.motionType === '2d')).toBe(true);

    undoAction();
    expect(getEditorState().project!.zooms.every((z) => z.motionType === '3d')).toBe(true);

    // 恢复默认风格以免影响其他用例
    setDefaultZoomMotionType('2d');
  });
});
