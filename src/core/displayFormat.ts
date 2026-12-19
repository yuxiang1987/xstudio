import type { DisplayInfo } from './types';

/**
 * 依据非主屏物理矩形相对主屏的位置推导清晰方位标签（主屏、左侧、右侧、上方、下方）。
 */
export function getDisplayPositionLabel(
  display: DisplayInfo,
  allDisplays: readonly DisplayInfo[],
): string {
  if (display.isPrimary) {
    return '主屏';
  }
  const primary = allDisplays.find((d) => d.isPrimary);
  const pLeft = primary ? primary.rcMonitor.left : 0;
  const pTop = primary ? primary.rcMonitor.top : 0;
  const pRight = primary ? primary.rcMonitor.right : 0;
  const pBottom = primary ? primary.rcMonitor.bottom : 0;

  const r = display.rcMonitor;
  const pcx = (pLeft + pRight) / 2;
  const pcy = (pTop + pBottom) / 2;
  const cx = (r.left + r.right) / 2;
  const cy = (r.top + r.bottom) / 2;
  const dx = cx - pcx;
  const dy = cy - pcy;

  if (r.right <= pLeft && Math.abs(dx) >= Math.abs(dy)) {
    return '左侧';
  }
  if (r.left >= pRight && Math.abs(dx) >= Math.abs(dy)) {
    return '右侧';
  }
  if (r.bottom <= pTop && Math.abs(dy) > Math.abs(dx)) {
    return '上方';
  }
  if (r.top >= pBottom && Math.abs(dy) > Math.abs(dx)) {
    return '下方';
  }

  if (Math.abs(dx) >= Math.abs(dy)) {
    return dx < 0 ? '左侧' : '右侧';
  }
  return dy < 0 ? '上方' : '下方';
}

/**
 * 格式化录制岛显示器下拉选项文案，如：
 * `显示器 1 · 2560×1440（主屏）`、`显示器 2 · 1920×1080（左侧）`。
 */
export function formatDisplayLabel(
  display: DisplayInfo,
  index: number,
  allDisplays: readonly DisplayInfo[],
): string {
  const width = Math.max(0, display.rcMonitor.right - display.rcMonitor.left);
  const height = Math.max(0, display.rcMonitor.bottom - display.rcMonitor.top);
  const baseName = display.name.trim() || `显示器 ${index + 1}`;
  const position = getDisplayPositionLabel(display, allDisplays);
  return `${baseName} · ${width}×${height}（${position}）`;
}
