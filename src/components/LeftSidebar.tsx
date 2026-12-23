import { formatTimecode } from '../core/editorWorkbench';
import type { TimelineSegment } from '../core/timelineOps';
import type { SelectionTarget } from '../store/editorStore';

export interface LeftSidebarProps {
  open: boolean;
  overlay: boolean;
  segments: readonly TimelineSegment[];
  selection: SelectionTarget;
  onSelectClip: (clipId: string, outputStart: number) => void;
  onCloseOverlay: () => void;
}

export function LeftSidebar({
  open,
  overlay,
  segments,
  selection,
  onSelectClip,
  onCloseOverlay,
}: LeftSidebarProps) {
  if (!open) {
    return null;
  }

  return (
    <>
      {overlay ? (
        <div
          className="sidebar-overlay-scrim"
          aria-hidden="true"
          onClick={onCloseOverlay}
        />
      ) : null}
      <aside
        className="editor-sidebar"
        data-overlay={overlay}
        aria-label="左侧辅助栏"
      >
        <div className="sidebar-tabs" role="tablist">
          <div className="sidebar-tab" data-active={true}>
            片段
            <span className="sidebar-tab-count font-mono">{segments.length}</span>
          </div>
        </div>

        <div className="sidebar-list">
          {segments.length === 0 ? (
            <p className="sidebar-empty">暂无视频片段</p>
          ) : (
            segments.map((seg, idx) => (
              <button
                key={seg.clipId}
                type="button"
                className="sidebar-card"
                data-selected={selection?.kind === 'clip' && selection.id === seg.clipId}
                onClick={() => onSelectClip(seg.clipId, seg.outputStart)}
              >
                <div className="sidebar-card-top">
                  <span className="sidebar-card-title">{seg.label || `片段 ${idx + 1}`}</span>
                  <span className="sidebar-card-meta font-mono">
                    {seg.duration.toFixed(2)}s
                  </span>
                </div>
                <div className="sidebar-card-sub font-mono">
                  {formatTimecode(seg.outputStart)} — {formatTimecode(seg.outputEnd)}
                </div>
              </button>
            ))
          )}
        </div>
      </aside>
    </>
  );
}
