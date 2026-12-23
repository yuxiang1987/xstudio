// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { computeCardHomographyInverse } from '../core/zoomInterpolator';
import {
  PERSPECTIVE_FRAGMENT_SHADER,
  PERSPECTIVE_VERTEX_SHADER,
  PerspectiveWarpRenderer,
  type WebGLCanvasLike,
} from './perspectiveRenderer';

interface MockWebGL2Record {
  createProgramCount: number;
  createShaderCount: number;
  createVaoCount: number;
  createBufferCount: number;
  createTextureCount: number;
  texImage2DCount: number;
  texSubImage2DCount: number;
  drawArraysCount: number;
  viewports: Array<[number, number, number, number]>;
  pixelStores: Array<[number, number]>;
  uniform2fCalls: Array<{ name: string; x: number; y: number }>;
  uniform3fCalls: Array<{ name: string; x: number; y: number; z: number }>;
  contextLost: boolean;
}

function createMockWebGL2Environment() {
  const record: MockWebGL2Record = {
    createProgramCount: 0,
    createShaderCount: 0,
    createVaoCount: 0,
    createBufferCount: 0,
    createTextureCount: 0,
    texImage2DCount: 0,
    texSubImage2DCount: 0,
    drawArraysCount: 0,
    viewports: [],
    pixelStores: [],
    uniform2fCalls: [],
    uniform3fCalls: [],
    contextLost: false,
  };

  const listeners = new Map<string, Set<(event: Event) => void>>();

  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    COMPILE_STATUS: 0x8b81,
    LINK_STATUS: 0x8b82,
    ARRAY_BUFFER: 0x8892,
    STATIC_DRAW: 0x88e4,
    FLOAT: 0x1406,
    TEXTURE_2D: 0x0de1,
    TEXTURE0: 0x84c0,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    TEXTURE_WRAP_S: 0x2802,
    TEXTURE_WRAP_T: 0x2803,
    LINEAR: 0x2601,
    CLAMP_TO_EDGE: 0x812f,
    RGBA: 0x1908,
    UNSIGNED_BYTE: 0x1401,
    UNPACK_FLIP_Y_WEBGL: 0x9240,
    UNPACK_PREMULTIPLY_ALPHA_WEBGL: 0x9241,
    BLEND: 0x0be2,
    COLOR_BUFFER_BIT: 0x4000,
    TRIANGLE_STRIP: 0x0005,

    isContextLost: () => record.contextLost,
    createShader: () => {
      record.createShaderCount += 1;
      return {};
    },
    shaderSource: () => {},
    compileShader: () => {},
    getShaderParameter: () => true,
    deleteShader: () => {},
    createProgram: () => {
      record.createProgramCount += 1;
      return {};
    },
    attachShader: () => {},
    linkProgram: () => {},
    getProgramParameter: () => true,
    deleteProgram: () => {},
    createVertexArray: () => {
      record.createVaoCount += 1;
      return {};
    },
    deleteVertexArray: () => {},
    bindVertexArray: () => {},
    createBuffer: () => {
      record.createBufferCount += 1;
      return {};
    },
    deleteBuffer: () => {},
    bindBuffer: () => {},
    bufferData: () => {},
    enableVertexAttribArray: () => {},
    vertexAttribPointer: () => {},
    createTexture: () => {
      record.createTextureCount += 1;
      return {};
    },
    deleteTexture: () => {},
    activeTexture: () => {},
    bindTexture: () => {},
    texParameteri: () => {},
    pixelStorei: (pname: number, param: number) => {
      record.pixelStores.push([pname, param]);
    },
    texImage2D: () => {
      record.texImage2DCount += 1;
    },
    texSubImage2D: () => {
      record.texSubImage2DCount += 1;
    },
    viewport: (x: number, y: number, w: number, h: number) => {
      record.viewports.push([x, y, w, h]);
    },
    disable: () => {},
    clearColor: () => {},
    clear: () => {},
    useProgram: () => {},
    getUniformLocation: (_program: unknown, name: string) => ({ name }),
    uniform1i: () => {},
    uniform2f: (loc: { name: string } | null, x: number, y: number) => {
      if (loc) record.uniform2fCalls.push({ name: loc.name, x, y });
    },
    uniform3f: (loc: { name: string } | null, x: number, y: number, z: number) => {
      if (loc) record.uniform3fCalls.push({ name: loc.name, x, y, z });
    },
    drawArrays: () => {
      record.drawArraysCount += 1;
    },
  } as unknown as WebGL2RenderingContext;

  let canvasCreateCount = 0;
  let createdCanvas: WebGLCanvasLike | null = null;

  const canvasFactory = (width: number, height: number): WebGLCanvasLike => {
    canvasCreateCount += 1;
    const canvas = {
      width,
      height,
      getContext: (type: string) => (type === 'webgl2' ? gl : null),
      addEventListener: (type: string, cb: (event: Event) => void) => {
        const set = listeners.get(type) ?? new Set();
        set.add(cb);
        listeners.set(type, set);
      },
      removeEventListener: (type: string, cb: (event: Event) => void) => {
        listeners.get(type)?.delete(cb);
      },
    } as unknown as WebGLCanvasLike;
    createdCanvas = canvas;
    return canvas;
  };

  const dispatchCanvasEvent = (type: string): boolean => {
    let prevented = false;
    const fakeEvent = {
      preventDefault: () => {
        prevented = true;
      },
    } as unknown as Event;
    for (const cb of listeners.get(type) ?? []) {
      cb(fakeEvent);
    }
    return prevented;
  };

  return {
    record,
    canvasFactory,
    dispatchCanvasEvent,
    getCanvasCreateCount: () => canvasCreateCount,
    getCanvas: () => createdCanvas,
  };
}

describe('PerspectiveWarpRenderer', () => {
  test('fragment shader flips gl_FragCoord.y to top-left pixel space and guards hw <= 1e-4 & out-of-bounds UV', () => {
    expect(PERSPECTIVE_VERTEX_SHADER).toContain('#version 300 es');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('#version 300 es');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('float oy = uResolution.y - gl_FragCoord.y;');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('float hw = dot(uInvH2, posH);');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('if (hw <= 1e-4)');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0)');
    expect(PERSPECTIVE_FRAGMENT_SHADER).toContain('fragColor = vec4(0.0);');
  });

  test('uploads row-major invH rows, reuses GPU resources across frames, and resizes only on dimension change', () => {
    const env = createMockWebGL2Environment();
    const renderer = new PerspectiveWarpRenderer(env.canvasFactory);
    const invH = computeCardHomographyInverse({
      width: 1280,
      height: 720,
      scale: 1.8,
      anchorX: 480,
      anchorY: 320,
      rotateX: 12,
      rotateY: -15,
      rotateZ: 2.5,
      offsetX: 0.05,
      offsetY: -0.03,
    });
    const fakeSource = {} as unknown as TexImageSource;

    const first = renderer.warp(fakeSource, 1280, 720, invH);
    expect(first).not.toBeNull();
    expect(first).toBe(env.getCanvas());
    expect(env.getCanvasCreateCount()).toBe(1);
    expect(env.record.createProgramCount).toBe(1);
    expect(env.record.createVaoCount).toBe(1);
    expect(env.record.createBufferCount).toBe(1);
    expect(env.record.createTextureCount).toBe(1);
    expect(env.record.texImage2DCount).toBe(1);
    expect(env.record.texSubImage2DCount).toBe(0);
    expect(env.record.drawArraysCount).toBe(1);

    // Verify exact row-major 3x3 inverse homography rows passed as uInvH0 / uInvH1 / uInvH2.
    expect(env.record.uniform3fCalls).toEqual([
      { name: 'uInvH0', x: invH[0], y: invH[1], z: invH[2] },
      { name: 'uInvH1', x: invH[3], y: invH[4], z: invH[5] },
      { name: 'uInvH2', x: invH[6], y: invH[7], z: invH[8] },
    ]);
    expect(env.record.uniform2fCalls).toEqual([{ name: 'uResolution', x: 1280, y: 720 }]);
    // Verify UNPACK_FLIP_Y_WEBGL = 0 and UNPACK_PREMULTIPLY_ALPHA_WEBGL = 1.
    expect(env.record.pixelStores).toContainEqual([0x9240, 0]);
    expect(env.record.pixelStores).toContainEqual([0x9241, 1]);

    // Second frame with identical dimensions reuses Program/VAO/VBO/Texture and updates via texSubImage2D.
    const second = renderer.warp(fakeSource, 1280, 720, invH);
    expect(second).toBe(first);
    expect(env.getCanvasCreateCount()).toBe(1);
    expect(env.record.createProgramCount).toBe(1);
    expect(env.record.texImage2DCount).toBe(1);
    expect(env.record.texSubImage2DCount).toBe(1);
    expect(env.record.drawArraysCount).toBe(2);
    expect(env.record.viewports).toEqual([[0, 0, 1280, 720]]);

    // Dimension change resizes existing canvas, updates viewport, and reallocates texture.
    const third = renderer.warp(fakeSource, 1920, 1080, invH);
    expect(third).toBe(first);
    expect(env.getCanvasCreateCount()).toBe(1);
    expect(env.getCanvas()?.width).toBe(1920);
    expect(env.getCanvas()?.height).toBe(1080);
    expect(env.record.texImage2DCount).toBe(2);
    expect(env.record.viewports).toEqual([
      [0, 0, 1280, 720],
      [0, 0, 1920, 1080],
    ]);

    renderer.dispose();
  });

  test('safely returns null without throwing when WebGL2 is unavailable or context is lost', () => {
    const invH = computeCardHomographyInverse({
      width: 640,
      height: 360,
      scale: 1.4,
      anchorX: 320,
      anchorY: 180,
      rotateX: 10,
      rotateY: 10,
      rotateZ: 0,
    });
    const fakeSource = {} as unknown as TexImageSource;

    // 1. Default headless Bun environment (no WebGL2).
    const headlessRenderer = new PerspectiveWarpRenderer();
    expect(headlessRenderer.warp(fakeSource, 640, 360, invH)).toBeNull();
    expect(headlessRenderer.isAvailable()).toBe(false);

    // 2. Context loss and restoration lifecycle.
    const env = createMockWebGL2Environment();
    const renderer = new PerspectiveWarpRenderer(env.canvasFactory);
    expect(renderer.warp(fakeSource, 640, 360, invH)).not.toBeNull();

    const prevented = env.dispatchCanvasEvent('webglcontextlost');
    expect(prevented).toBe(true);
    expect(renderer.isAvailable()).toBe(false);
    expect(renderer.warp(fakeSource, 640, 360, invH)).toBeNull();

    env.dispatchCanvasEvent('webglcontextrestored');
    expect(renderer.isAvailable()).toBe(true);
    expect(renderer.warp(fakeSource, 640, 360, invH)).not.toBeNull();
    expect(env.record.createProgramCount).toBe(2);

    renderer.dispose();
  });
});
