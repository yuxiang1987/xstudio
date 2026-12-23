// Singleton offscreen WebGL2 single-pass 3D perspective warper for 60 FPS live preview.
// Aligns with docs/TDD.md section 8.1.4 and src-tauri/src/media/composite.wgsl.

import type { Mat3 } from '../core/zoomInterpolator';

export type WebGLCanvasLike = OffscreenCanvas | HTMLCanvasElement;

export interface PerspectiveCanvasFactory {
  (width: number, height: number): WebGLCanvasLike | null;
}

export const PERSPECTIVE_VERTEX_SHADER = `#version 300 es
layout(location = 0) in vec2 aPosition;

void main() {
  gl_Position = vec4(aPosition, 0.0, 1.0);
}
`;

// Uses the exact same 3x3 inverse homography convention as src-tauri/src/media/composite.wgsl:
// output pixel coordinates (ox, oy, 1.0) have top-left origin, so WebGL's bottom-left
// gl_FragCoord.y is explicitly flipped via (uResolution.y - gl_FragCoord.y).
export const PERSPECTIVE_FRAGMENT_SHADER = `#version 300 es
precision highp float;

uniform sampler2D uCardTex;
uniform vec2 uResolution;
uniform vec3 uInvH0;
uniform vec3 uInvH1;
uniform vec3 uInvH2;

out vec4 fragColor;

void main() {
  float ox = gl_FragCoord.x;
  float oy = uResolution.y - gl_FragCoord.y;
  vec3 posH = vec3(ox, oy, 1.0);
  float hw = dot(uInvH2, posH);

  if (hw <= 1e-4) {
    fragColor = vec4(0.0);
    return;
  }

  vec2 srcPx = vec2(dot(uInvH0, posH), dot(uInvH1, posH)) / hw;
  vec2 uv = srcPx / uResolution;

  if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
    fragColor = vec4(0.0);
    return;
  }

  fragColor = texture(uCardTex, uv);
}
`;

// Fullscreen triangle-strip quad in NDC coordinates.
const FULLSCREEN_QUAD_VERTICES = new Float32Array([
  -1, -1,
   1, -1,
  -1,  1,
   1,  1,
]);

const WEBGL2_CONTEXT_ATTRS: WebGLContextAttributes = {
  alpha: true,
  antialias: false,
  depth: false,
  stencil: false,
  premultipliedAlpha: true,
  preserveDrawingBuffer: false,
  powerPreference: 'high-performance',
};

function defaultCreateCanvas(width: number, height: number): WebGLCanvasLike | null {
  if (typeof OffscreenCanvas !== 'undefined') {
    try {
      return new OffscreenCanvas(width, height);
    } catch {
      // Fall through to HTMLCanvasElement if OffscreenCanvas construction fails.
    }
  }
  if (typeof document !== 'undefined' && typeof document.createElement === 'function') {
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }
  return null;
}

function compileShader(
  gl: WebGL2RenderingContext,
  type: number,
  source: string,
): WebGLShader | null {
  const shader = gl.createShader(type);
  if (!shader) {
    return null;
  }
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    gl.deleteShader(shader);
    return null;
  }
  return shader;
}

export class PerspectiveWarpRenderer {
  private readonly canvasFactory: PerspectiveCanvasFactory;
  private canvas: WebGLCanvasLike | null = null;
  private gl: WebGL2RenderingContext | null = null;
  private program: WebGLProgram | null = null;
  private vao: WebGLVertexArrayObject | null = null;
  private vbo: WebGLBuffer | null = null;
  private texture: WebGLTexture | null = null;

  private uCardTexLoc: WebGLUniformLocation | null = null;
  private uResolutionLoc: WebGLUniformLocation | null = null;
  private uInvH0Loc: WebGLUniformLocation | null = null;
  private uInvH1Loc: WebGLUniformLocation | null = null;
  private uInvH2Loc: WebGLUniformLocation | null = null;

  private width = 0;
  private height = 0;
  private texWidth = 0;
  private texHeight = 0;
  private unavailable = false;
  private contextLost = false;

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.contextLost = true;
    this.clearGpuHandles();
  };

  private readonly handleContextRestored = (): void => {
    this.contextLost = false;
    this.unavailable = false;
    this.texWidth = 0;
    this.texHeight = 0;
  };

  constructor(canvasFactory: PerspectiveCanvasFactory = defaultCreateCanvas) {
    this.canvasFactory = canvasFactory;
  }

  public isAvailable(): boolean {
    return !this.unavailable && !this.contextLost;
  }

  /**
   * Warps a card-space 2D canvas using the exact 3x3 row-major inverse homography `invH`.
   * Returns the reused offscreen WebGL2 canvas on success, or `null` when WebGL2 is unavailable
   * or the context is lost so the caller can safely fall back to 2D affine rendering.
   */
  public warp(
    source: TexImageSource,
    width: number,
    height: number,
    invH: Mat3,
  ): WebGLCanvasLike | null {
    const targetW = Math.max(0, Math.round(width));
    const targetH = Math.max(0, Math.round(height));
    if (targetW <= 0 || targetH <= 0 || this.unavailable || this.contextLost) {
      return null;
    }

    try {
      if (!this.ensureInitialized(targetW, targetH)) {
        return null;
      }
      const gl = this.gl;
      const canvas = this.canvas;
      if (!gl || !canvas || (typeof gl.isContextLost === 'function' && gl.isContextLost())) {
        this.contextLost = true;
        return null;
      }

      if (this.width !== targetW || this.height !== targetH) {
        canvas.width = targetW;
        canvas.height = targetH;
        this.width = targetW;
        this.height = targetH;
        gl.viewport(0, 0, targetW, targetH);
      }

      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.texture);
      gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, 1);

      if (this.texWidth !== targetW || this.texHeight !== targetH) {
        gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, source);
        this.texWidth = targetW;
        this.texHeight = targetH;
      } else {
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, source);
      }

      gl.disable(gl.BLEND);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);

      gl.useProgram(this.program);
      gl.uniform1i(this.uCardTexLoc, 0);
      gl.uniform2f(this.uResolutionLoc, targetW, targetH);
      gl.uniform3f(this.uInvH0Loc, invH[0], invH[1], invH[2]);
      gl.uniform3f(this.uInvH1Loc, invH[3], invH[4], invH[5]);
      gl.uniform3f(this.uInvH2Loc, invH[6], invH[7], invH[8]);

      gl.bindVertexArray(this.vao);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
      gl.bindVertexArray(null);

      return canvas;
    } catch {
      return null;
    }
  }

  public dispose(): void {
    const gl = this.gl;
    if (gl && !(typeof gl.isContextLost === 'function' && gl.isContextLost())) {
      if (this.texture) gl.deleteTexture(this.texture);
      if (this.vbo) gl.deleteBuffer(this.vbo);
      if (this.vao) gl.deleteVertexArray(this.vao);
      if (this.program) gl.deleteProgram(this.program);
    }
    this.detachContextListeners();
    this.clearGpuHandles();
    this.gl = null;
    this.canvas = null;
    this.width = 0;
    this.height = 0;
    this.texWidth = 0;
    this.texHeight = 0;
    this.unavailable = false;
    this.contextLost = false;
  }

  private clearGpuHandles(): void {
    this.program = null;
    this.vao = null;
    this.vbo = null;
    this.texture = null;
    this.uCardTexLoc = null;
    this.uResolutionLoc = null;
    this.uInvH0Loc = null;
    this.uInvH1Loc = null;
    this.uInvH2Loc = null;
    this.texWidth = 0;
    this.texHeight = 0;
  }

  private detachContextListeners(): void {
    const target = this.canvas as unknown as {
      removeEventListener?: (type: string, listener: EventListener) => void;
    } | null;
    if (target && typeof target.removeEventListener === 'function') {
      target.removeEventListener('webglcontextlost', this.handleContextLost);
      target.removeEventListener('webglcontextrestored', this.handleContextRestored);
    }
  }

  private ensureInitialized(width: number, height: number): boolean {
    if (this.gl && this.program && this.vao && this.vbo && this.texture) {
      return true;
    }

    if (!this.canvas) {
      const canvas = this.canvasFactory(width, height);
      if (!canvas) {
        this.unavailable = true;
        return false;
      }
      this.canvas = canvas;
      this.width = width;
      this.height = height;

      const eventTarget = canvas as unknown as {
        addEventListener?: (type: string, listener: EventListener) => void;
      };
      if (typeof eventTarget.addEventListener === 'function') {
        eventTarget.addEventListener('webglcontextlost', this.handleContextLost);
        eventTarget.addEventListener('webglcontextrestored', this.handleContextRestored);
      }
    }

    if (!this.gl) {
      const ctx = this.canvas.getContext('webgl2', WEBGL2_CONTEXT_ATTRS) as
        | WebGL2RenderingContext
        | null;
      if (!ctx) {
        this.unavailable = true;
        return false;
      }
      this.gl = ctx;
    }

    const gl = this.gl;
    if (typeof gl.isContextLost === 'function' && gl.isContextLost()) {
      this.contextLost = true;
      return false;
    }

    const vs = compileShader(gl, gl.VERTEX_SHADER, PERSPECTIVE_VERTEX_SHADER);
    const fs = compileShader(gl, gl.FRAGMENT_SHADER, PERSPECTIVE_FRAGMENT_SHADER);
    if (!vs || !fs) {
      if (vs) gl.deleteShader(vs);
      if (fs) gl.deleteShader(fs);
      this.unavailable = true;
      return false;
    }

    const program = gl.createProgram();
    if (!program) {
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      this.unavailable = true;
      return false;
    }

    gl.attachShader(program, vs);
    gl.attachShader(program, fs);
    gl.linkProgram(program);
    gl.deleteShader(vs);
    gl.deleteShader(fs);

    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      gl.deleteProgram(program);
      this.unavailable = true;
      return false;
    }

    const vao = gl.createVertexArray();
    const vbo = gl.createBuffer();
    const texture = gl.createTexture();
    if (!vao || !vbo || !texture) {
      if (texture) gl.deleteTexture(texture);
      if (vbo) gl.deleteBuffer(vbo);
      if (vao) gl.deleteVertexArray(vao);
      gl.deleteProgram(program);
      this.unavailable = true;
      return false;
    }

    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.bufferData(gl.ARRAY_BUFFER, FULLSCREEN_QUAD_VERTICES, gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.bindTexture(gl.TEXTURE_2D, null);

    this.program = program;
    this.vao = vao;
    this.vbo = vbo;
    this.texture = texture;

    this.uCardTexLoc = gl.getUniformLocation(program, 'uCardTex');
    this.uResolutionLoc = gl.getUniformLocation(program, 'uResolution');
    this.uInvH0Loc = gl.getUniformLocation(program, 'uInvH0');
    this.uInvH1Loc = gl.getUniformLocation(program, 'uInvH1');
    this.uInvH2Loc = gl.getUniformLocation(program, 'uInvH2');

    gl.viewport(0, 0, this.width, this.height);
    return true;
  }
}

let singletonRenderer: PerspectiveWarpRenderer | null = null;

export function getPerspectiveRenderer(): PerspectiveWarpRenderer {
  if (!singletonRenderer) {
    singletonRenderer = new PerspectiveWarpRenderer();
  }
  return singletonRenderer;
}

export function setPerspectiveRendererForTests(renderer: PerspectiveWarpRenderer | null): void {
  singletonRenderer = renderer;
}
