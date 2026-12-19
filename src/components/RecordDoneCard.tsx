import type { RecordingSummary } from '../core/types';

export interface RecordDoneCardProps {
  summary: RecordingSummary;
  fps: 30 | 60;
  audioSummary: string;
  onSaveRaw: () => void;
  onEnterEditor: () => void;
  onBackToRecorder: () => void;
  busy?: boolean;
  savingRaw?: boolean;
  errorText?: string | null;
}

function formatDuration(sec: number): string {
  const safe = Math.max(0, sec);
  const mins = Math.floor(safe / 60);
  const rem = safe - mins * 60;
  return `${String(mins).padStart(2, '0')}:${rem.toFixed(1).padStart(4, '0')}`;
}

export function RecordDoneCard({
  summary,
  fps,
  audioSummary,
  onSaveRaw,
  onEnterEditor,
  onBackToRecorder,
  busy = false,
  savingRaw = false,
  errorText = null,
}: RecordDoneCardProps) {
  const locked = busy || savingRaw;
  return (
    <section className="recorder-done-card" aria-label="录制完成摘要">
      <div className="recorder-row" data-tauri-drag-region>
        <h2 className="recorder-done-title" style={{ flex: 1 }}>
          录制完成
        </h2>
        <button
          type="button"
          className="recorder-btn"
          onClick={onBackToRecorder}
          disabled={locked}
        >
          返回录制
        </button>
      </div>

      {summary.stopReason === 'lowDiskSpace' ? (
        <div className="recorder-hotkey-warn" role="status">
          目标分区剩余磁盘空间低于 200 MB，已自动停止录制并安全封包保存已录制内容，请及时释放磁盘空间。
        </div>
      ) : null}

      {summary.stopReason === 'targetClosed' ? (
        <div className="recorder-hotkey-warn" role="status">
          目标窗口已关闭，已自动停止录制并安全封包保存已录制内容。
        </div>
      ) : null}

      <div className="recorder-done-grid">
        <div className="recorder-done-stat">
          <span className="recorder-done-label">总时长</span>
          <span className="recorder-done-value font-mono">{formatDuration(summary.durationSec)}</span>
        </div>
        <div className="recorder-done-stat">
          <span className="recorder-done-label">帧率</span>
          <span className="recorder-done-value tabular-nums">{fps} FPS</span>
        </div>
        <div className="recorder-done-stat">
          <span className="recorder-done-label">音频源</span>
          <span className="recorder-done-value">{audioSummary}</span>
        </div>
        <div className="recorder-done-stat">
          <span className="recorder-done-label">光标采样</span>
          <span className="recorder-done-value tabular-nums">{summary.pointerSampleCount} 条</span>
        </div>
        <div className="recorder-done-stat">
          <span className="recorder-done-label">点击次数</span>
          <span className="recorder-done-value tabular-nums">{summary.clickCount} 次</span>
        </div>
        <div className="recorder-done-stat">
          <span className="recorder-done-label">手动标记</span>
          <span className="recorder-done-value tabular-nums">{summary.liveMarkerCount} 个</span>
        </div>
      </div>

      {errorText ? <div className="recorder-error">{errorText}</div> : null}

      <div className="recorder-row" style={{ justifyContent: 'flex-end' }}>
        <button
          type="button"
          className="recorder-btn"
          onClick={onSaveRaw}
          disabled={locked}
        >
          {savingRaw ? '正在保存...' : '仅保存原片'}
        </button>
        <button
          type="button"
          className="recorder-btn-primary"
          onClick={onEnterEditor}
          disabled={locked}
        >
          {busy ? '正在打开...' : '进入编辑器自动运镜'}
        </button>
      </div>
    </section>
  );
}
