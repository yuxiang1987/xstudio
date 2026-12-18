import { SHORTCUT_GROUPS } from '../core/editorWorkbench';

export interface ShortcutsModalProps {
  open: boolean;
  onClose: () => void;
}

export function ShortcutsModal({ open, onClose }: ShortcutsModalProps) {
  if (!open) {
    return null;
  }

  return (
    <div
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="shortcuts-modal-title"
      onClick={onClose}
    >
      <div className="modal-card shortcuts-modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="shortcuts-modal-header">
          <h2 id="shortcuts-modal-title" className="modal-title">
            Windows 快捷键速查
          </h2>
          <button
            type="button"
            className="editor-icon-btn"
            onClick={onClose}
            aria-label="关闭快捷键速查"
            title="关闭 (Esc)"
          >
            ✕
          </button>
        </div>

        <div className="shortcuts-groups">
          {SHORTCUT_GROUPS.map((group) => (
            <section key={group.title} className="shortcuts-group">
              <h3 className="shortcuts-group-title">{group.title}</h3>
              <div className="shortcuts-list">
                {group.items.map((item) => (
                  <div key={item.keys.join('+')} className="shortcuts-row">
                    <div className="shortcuts-row-text">
                      <span className="shortcuts-label">{item.label}</span>
                      <span className="shortcuts-scope">{item.scope}</span>
                    </div>
                    <div className="shortcuts-keys">
                      {item.keys.map((key, idx) => (
                        <span key={`${key}-${idx}`} className="shortcuts-key-part">
                          {idx > 0 ? <span className="shortcuts-plus">+</span> : null}
                          <kbd className="kbd-sheet">{key}</kbd>
                        </span>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            </section>
          ))}
        </div>

        <div className="modal-actions">
          <button type="button" className="recorder-btn" onClick={onClose}>
            关闭
          </button>
        </div>
      </div>
    </div>
  );
}
