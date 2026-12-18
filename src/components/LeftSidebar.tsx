import { useState } from 'react';
import { formatTimecode } from '../core/editorWorkbench';
import type { TimelineSegment } from '../core/timelineOps';
import type { Marker } from '../core/types';
import type { SelectionTarget } from '../store/editorStore';

export type SidebarTab = 'clips' | 'markers';

export interface LeftSidebarProps {
  open: boolean;
  overlay: boolean;
  segments: readonly TimelineSegment[];
  markers: readonly Marker[];
  selection: SelectionTarget;
  onSelectClip: (clipId: string, outputStart: number) => void;
  onSelectMarker: (marker: Marker) => void;
  onRenameMarker: (markerId: string, label: string) => void;
  onDeleteMarker: (markerId: string) => void;
  onCloseOverlay: () => void;
}

export function LeftSidebar({
  open,
  overlay,
  segments,
  markers,
  selection,
  onSelectClip,
  onSelectMarker,
  onRenameMarker,
  onDeleteMarker,
  onCloseOverlay,
}: LeftSidebarProps) {
  const [tab, setTab] = useState<SidebarTab>('clips');
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draft, setDraft] = useState('');

  if (!open) {
    return null;
  }

  const startRename = (marker: Marker) => {
    setEditingId(marker.id);
    setDraft(marker.label);
  };

  const commitRename = (markerId: string) => {
    const trimmed = draft.trim();
    if (trimmed) {
      onRenameMarker(markerId, trimmed);
    }
    setEditingId(null);
  };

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
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'clips'}
            className="sidebar-tab"
            data-active={tab === 'clips'}
            onClick={() => setTab('clips')}
          >
            片段
            <span className="sidebar-tab-count font-mono">{segments.length}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'markers'}
            className="sidebar-tab"
            data-active={tab === 'markers'}
            onClick={() => setTab('markers')}
          >
            标记点
            <span className="sidebar-tab-count font-mono">{markers.length}</span>
          </button>
        </div>

        <div className="sidebar-list">
          {tab === 'clips' ? (
            segments.length === 0 ? (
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
            )
          ) : markers.length === 0 ? (
            <p className="sidebar-empty">暂无标记点，按 M 在播放头处添加</p>
          ) : (
            markers.map((marker) => {
              const isEditing = editingId === marker.id;
              return (
                <div
                  key={marker.id}
                  className="sidebar-card sidebar-marker-card"
                  data-selected={selection?.kind === 'marker' && selection.id === marker.id}
                  onClick={() => {
                    if (!isEditing) {
                      onSelectMarker(marker);
                    }
                  }}
                >
                  <div className="sidebar-card-top">
                    {isEditing ? (
                      <input
                        type="text"
                        className="sidebar-rename-input"
                        value={draft}
                        autoFocus
                        onClick={(e) => e.stopPropagation()}
                        onChange={(e) => setDraft(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') {
                            e.preventDefault();
                            commitRename(marker.id);
                          } else if (e.key === 'Escape') {
                            e.preventDefault();
                            setEditingId(null);
                          }
                        }}
                        onBlur={() => commitRename(marker.id)}
                      />
                    ) : (
                      <span className="sidebar-card-title">{marker.label}</span>
                    )}
                    <span className="sidebar-card-meta font-mono">
                      {formatTimecode(marker.time)}
                    </span>
                  </div>
                  <div className="sidebar-marker-actions">
                    <button
                      type="button"
                      className="sidebar-inline-btn"
                      onClick={(e) => {
                        e.stopPropagation();
                        startRename(marker);
                      }}
                    >
                      重命名
                    </button>
                    <button
                      type="button"
                      className="sidebar-inline-btn sidebar-inline-btn-danger"
                      onClick={(e) => {
                        e.stopPropagation();
                        onDeleteMarker(marker.id);
                      }}
                    >
                      删除
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </aside>
    </>
  );
}
