import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { emit, listen } from '@tauri-apps/api/event';
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
import { open, save } from '@tauri-apps/plugin-dialog';
import { RecordDoneCard } from '../components/RecordDoneCard';
import type {
  AppEventMap,
  AudioDeviceInfo,
  CaptureSource,
  DisplayInfo,
  HotkeyStatus,
  RecorderPhase,
  RecordingSummary,
  WindowInfo,
} from '../core/types';
import { ipcClient } from '../store/ipcClient';

interface RegionSelection {
  monitorId: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

function formatElapsed(sec: number): string {
  const total = Math.max(0, Math.floor(sec));
  const mins = Math.floor(total / 60);
  const rem = total % 60;
  return `${String(mins).padStart(2, '0')}:${String(rem).padStart(2, '0')}`;
}

function getErrorMessage(err: unknown): string {
  if (err && typeof err === 'object' && 'message' in err) {
    return String((err as { message: unknown }).message);
  }
  return String(err);
}

export function RecorderIslandWindow() {
  const [phase, setPhase] = useState<RecorderPhase>('idle');
  const [countdown, setCountdown] = useState<number>(3);
  const [elapsedSec, setElapsedSec] = useState<number>(0);
  const [markerCount, setMarkerCount] = useState<number>(0);
  const [micLevel, setMicLevel] = useState<number>(0);

  const [displays, setDisplays] = useState<DisplayInfo[]>([]);
  const [windows, setWindows] = useState<WindowInfo[]>([]);
  const [sourceKind, setSourceKind] = useState<'display' | 'window' | 'region'>('display');
  const [selectedDisplayId, setSelectedDisplayId] = useState<string>('');
  const [selectedWindowHwnd, setSelectedWindowHwnd] = useState<string>('');
  const [regionRect, setRegionRect] = useState<RegionSelection | null>(null);
  const [hotkeyStatus, setHotkeyStatus] = useState<HotkeyStatus | null>(null);

  const [mics, setMics] = useState<AudioDeviceInfo[]>([]);
  const [hasLoopback, setHasLoopback] = useState<boolean>(true);
  const [selectedMicId, setSelectedMicId] = useState<string>('');
  const [captureSystemAudio, setCaptureSystemAudio] = useState<boolean>(true);
  const [fps, setFps] = useState<30 | 60>(60);

  const [summary, setSummary] = useState<RecordingSummary | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [savingRaw, setSavingRaw] = useState<boolean>(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [noticeText, setNoticeText] = useState<string | null>(null);
  const noticeTimerRef = useRef<number | null>(null);

  const lastTickAtRef = useRef<number | null>(null);
  const sourceKindRef = useRef<'display' | 'window' | 'region'>('display');
  const selectedDisplayIdRef = useRef<string>('');
  const regionRectRef = useRef<RegionSelection | null>(null);
  const lastSelectorKeyRef = useRef<string>('');
  const handleStartRef = useRef<() => Promise<void>>(async () => {});

  useEffect(() => {
    sourceKindRef.current = sourceKind;
  }, [sourceKind]);

  useEffect(() => {
    selectedDisplayIdRef.current = selectedDisplayId;
  }, [selectedDisplayId]);

  useEffect(() => {
    regionRectRef.current = regionRect;
  }, [regionRect]);

  const syncRegionSelectorDedup = useCallback(
    (visible: boolean, monitorId: string | undefined, passthrough: boolean) => {
      const key = `${visible}|${monitorId ?? ''}|${passthrough}`;
      if (lastSelectorKeyRef.current === key) return;
      lastSelectorKeyRef.current = key;
      void ipcClient
        .setRegionSelectorState({ visible, monitorId, passthrough })
        .catch(() => {
          lastSelectorKeyRef.current = '';
        });
    },
    [],
  );

  const refreshDevices = useCallback(async () => {
    try {
      const [sourcesRes, audioRes] = await Promise.all([
        ipcClient.listCaptureSources(),
        ipcClient.listAudioDevices(),
      ]);
      setDisplays(sourcesRes.displays);
      setWindows(sourcesRes.windows);
      const primary = sourcesRes.displays.find((d) => d.isPrimary) ?? sourcesRes.displays[0];
      setSelectedDisplayId((prev) => prev || primary?.monitorId || '');
      setSelectedWindowHwnd((prev) => prev || (sourcesRes.windows[0] ? String(sourcesRes.windows[0].hwnd) : ''));

      setMics(audioRes.mics);
      setHasLoopback(audioRes.hasDefaultLoopback);
      if (!audioRes.hasDefaultLoopback) {
        setCaptureSystemAudio(false);
      }
      const defaultMic = audioRes.mics.find((m) => m.isDefault);
      setSelectedMicId((prev) => (prev === '' && defaultMic ? defaultMic.deviceId : prev));
    } catch (err) {
      setErrorText(getErrorMessage(err));
    }
  }, []);

  useEffect(() => {
    void refreshDevices();
    void ipcClient
      .getHotkeyStatus()
      .then(setHotkeyStatus)
      .catch(() => {});
  }, [refreshDevices]);

  // Enable mic level preview only while idle and a mic is selected.
  useEffect(() => {
    const enabled = phase === 'idle' && selectedMicId !== '';
    void ipcClient
      .setMicPreview({ enabled, deviceId: enabled ? selectedMicId : null })
      .catch((err) => {
        console.warn('[recorder] setMicPreview failed:', err);
      });
    if (!enabled) {
      setMicLevel(0);
    }
  }, [phase, selectedMicId]);

  // Subscribe to backend events (matching constants in src-tauri/src/).
  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    const setup = async () => {
      const u1 = await listen<AppEventMap['recorder://state-changed']>(
        'recorder://state-changed',
        (event) => {
          if (!active) return;
          const payload = event.payload;
          const activeMonitorId =
            regionRectRef.current?.monitorId || selectedDisplayIdRef.current || undefined;
          if (payload.summary) {
            lastTickAtRef.current = null;
            setSummary(payload.summary);
            setPhase('stopped');
            if (sourceKindRef.current === 'region') {
              syncRegionSelectorDedup(false, undefined, false);
            }
            return;
          }
          setPhase(payload.phase);
          if (payload.countdownRemaining !== undefined) {
            setCountdown(payload.countdownRemaining);
          }
          if (payload.phase === 'idle') {
            setElapsedSec(0);
            setMarkerCount(0);
            lastTickAtRef.current = null;
            if (sourceKindRef.current === 'region') {
              syncRegionSelectorDedup(true, activeMonitorId, false);
            }
          } else if (payload.phase === 'countdown') {
            if (sourceKindRef.current === 'region') {
              syncRegionSelectorDedup(true, activeMonitorId, true);
            }
          } else if (payload.phase === 'recording') {
            lastTickAtRef.current = performance.now();
            if (sourceKindRef.current === 'region') {
              syncRegionSelectorDedup(true, activeMonitorId, true);
            }
          } else if (payload.phase === 'paused') {
            lastTickAtRef.current = null;
            if (sourceKindRef.current === 'region') {
              syncRegionSelectorDedup(true, activeMonitorId, true);
            }
          }
        },
      );
      if (!active) {
        u1();
        return;
      }
      unlisteners.push(u1);

      const u2 = await listen<AppEventMap['recorder://audio-level']>(
        'recorder://audio-level',
        (event) => {
          if (!active) return;
          setMicLevel(Math.min(1, Math.max(0, event.payload.micLevel)));
        },
      );
      if (!active) {
        u2();
        return;
      }
      unlisteners.push(u2);

      const u3 = await listen<AppEventMap['recorder://live-marker-added']>(
        'recorder://live-marker-added',
        (event) => {
          if (!active) return;
          setMarkerCount(event.payload.totalCount);
        },
      );
      if (!active) {
        u3();
        return;
      }
      unlisteners.push(u3);

      const u4 = await listen<AppEventMap['recorder://target-window-alert']>(
        'recorder://target-window-alert',
        (event) => {
          if (!active) return;
          if (event.payload.kind === 'closed') {
            setErrorText(`目标窗口「${event.payload.windowTitle}」已关闭`);
            if (event.payload.autoSavedSummary) {
              setSummary(event.payload.autoSavedSummary);
              setPhase('stopped');
            }
          }
        },
      );
      if (!active) {
        u4();
        return;
      }
      unlisteners.push(u4);

      const u5 = await listen<RegionSelection>('region-selector://selection-changed', (event) => {
        if (!active) return;
        setRegionRect(event.payload);
      });
      if (!active) {
        u5();
        return;
      }
      unlisteners.push(u5);

      const u6 = await listen('region-selector://cancelled', () => {
        if (!active) return;
        lastSelectorKeyRef.current = '';
        setSourceKind('display');
        setRegionRect(null);
      });
      if (!active) {
        u6();
        return;
      }
      unlisteners.push(u6);

      const u7 = await listen('recorder://hotkey-start', () => {
        if (!active) return;
        void handleStartRef.current();
      });
      if (!active) {
        u7();
        return;
      }
      unlisteners.push(u7);
    };

    void setup().catch((err) => {
      if (active) {
        setErrorText(`事件监听注册失败: ${getErrorMessage(err)}`);
      }
    });
    return () => {
      active = false;
      if (noticeTimerRef.current !== null) {
        window.clearTimeout(noticeTimerRef.current);
      }
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);

  // Client-side elapsed timer while recording (backend does not emit recorder://tick in P1).
  useEffect(() => {
    if (phase !== 'recording') {
      return;
    }
    lastTickAtRef.current = performance.now();
    const timer = window.setInterval(() => {
      const now = performance.now();
      const prev = lastTickAtRef.current ?? now;
      lastTickAtRef.current = now;
      setElapsedSec((cur) => cur + (now - prev) / 1000);
    }, 250);
    return () => window.clearInterval(timer);
  }, [phase]);

  // Sync RecordDoneCard visibility to backend hotkey scope guard.
  useEffect(() => {
    const visible = phase === 'stopped' && summary !== null;
    void emit('recorder://done-card-changed', { visible }).catch(() => {});
  }, [phase, summary]);

  // Allow Esc while recorder-island holds focus in idle region mode.
  useEffect(() => {
    if (phase !== 'idle' || sourceKind !== 'region') return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        lastSelectorKeyRef.current = '';
        setSourceKind('display');
        setRegionRect(null);
        void ipcClient.setRegionSelectorState({ visible: false, passthrough: false }).catch(() => {});
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [phase, sourceKind]);

  const selectSourceKind = async (next: 'display' | 'window' | 'region') => {
    setSourceKind(next);
    setErrorText(null);
    if (next === 'region') {
      const targetMonitor = selectedDisplayId || undefined;
      try {
        await ipcClient.setRegionSelectorState({
          visible: true,
          monitorId: targetMonitor,
          passthrough: false,
        });
        lastSelectorKeyRef.current = `true|${targetMonitor ?? ''}|false`;
      } catch (err) {
        lastSelectorKeyRef.current = '';
        setErrorText(getErrorMessage(err));
        setSourceKind('display');
      }
    } else {
      lastSelectorKeyRef.current = '';
      await ipcClient.setRegionSelectorState({ visible: false, passthrough: false }).catch(() => {});
    }
  };

  const handleDisplayChange = (monitorId: string) => {
    setSelectedDisplayId(monitorId);
    if (sourceKind === 'region' && phase === 'idle') {
      lastSelectorKeyRef.current = `true|${monitorId}|false`;
      void ipcClient
        .setRegionSelectorState({ visible: true, monitorId, passthrough: false })
        .catch((err) => {
          lastSelectorKeyRef.current = '';
          setErrorText(getErrorMessage(err));
        });
    }
  };

  const currentSource = useMemo<CaptureSource | null>(() => {
    if (sourceKind === 'display') {
      return selectedDisplayId ? { kind: 'display', monitorId: selectedDisplayId } : null;
    }
    if (sourceKind === 'region') {
      return regionRect ? { kind: 'region', ...regionRect } : null;
    }
    const hwnd = Number(selectedWindowHwnd);
    return Number.isFinite(hwnd) && hwnd > 0 ? { kind: 'window', hwnd } : null;
  }, [sourceKind, selectedDisplayId, selectedWindowHwnd, regionRect]);

  const audioSummary = useMemo(() => {
    const parts: string[] = [];
    if (captureSystemAudio && hasLoopback) parts.push('系统音');
    if (selectedMicId) parts.push('麦克风');
    return parts.length > 0 ? parts.join(' + ') : '静音';
  }, [captureSystemAudio, hasLoopback, selectedMicId]);

  const handleStart = async () => {
    if (!currentSource || busy) return;
    setErrorText(null);
    setBusy(true);
    setElapsedSec(0);
    setMarkerCount(0);
    setCountdown(3);
    try {
      await ipcClient.setMicPreview({ enabled: false, deviceId: null }).catch(() => {});
      await ipcClient.startRecording({
        source: currentSource,
        fps,
        countdownSec: 3,
        captureSystemAudio: captureSystemAudio && hasLoopback,
        micDeviceId: selectedMicId || null,
      });
      setPhase((cur) => (cur === 'idle' ? 'countdown' : cur));
    } catch (err) {
      setErrorText(getErrorMessage(err));
      setPhase('idle');
    } finally {
      setBusy(false);
    }
  };

  handleStartRef.current = handleStart;

  const handleCancelCountdown = async () => {
    setErrorText(null);
    try {
      await ipcClient.cancelCountdown();
      setPhase('idle');
    } catch (err) {
      setErrorText(getErrorMessage(err));
    }
  };

  const handlePauseResume = async () => {
    setErrorText(null);
    try {
      if (phase === 'recording') {
        await ipcClient.pauseRecording();
      } else if (phase === 'paused') {
        await ipcClient.resumeRecording();
      }
    } catch (err) {
      setErrorText(getErrorMessage(err));
    }
  };

  const handleAddMarker = async () => {
    setErrorText(null);
    try {
      await ipcClient.addLiveMarker();
    } catch (err) {
      setErrorText(getErrorMessage(err));
    }
  };

  const handleStop = async () => {
    if (busy) return;
    setErrorText(null);
    setBusy(true);
    try {
      const result = await ipcClient.stopRecording();
      setSummary(result);
      setPhase('stopped');
    } catch (err) {
      setErrorText(getErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSaveRaw = async () => {
    if (!summary || busy || savingRaw) return;
    setErrorText(null);
    const dirName = summary.projectDir.split(/[\\/]/).filter(Boolean).pop() ?? 'recording';
    const defaultStem = dirName.replace(/\.xstudio$/i, '') || 'recording';
    const targetMp4Path = await save({
      defaultPath: `${defaultStem}.mp4`,
      filters: [{ name: 'MP4 视频', extensions: ['mp4'] }],
    });
    if (!targetMp4Path) {
      return;
    }
    setSavingRaw(true);
    try {
      const saved = await ipcClient.saveRawRecording({
        projectFilePath: summary.projectFilePath,
        targetMp4Path,
      });
      setSummary(null);
      setPhase('idle');
      setNoticeText(`原片已保存：${saved.outputPath}`);
      if (noticeTimerRef.current !== null) {
        window.clearTimeout(noticeTimerRef.current);
      }
      noticeTimerRef.current = window.setTimeout(() => {
        noticeTimerRef.current = null;
        setNoticeText(null);
      }, 5000);
      if (sourceKind === 'region') {
        lastSelectorKeyRef.current = '';
        syncRegionSelectorDedup(true, selectedDisplayId || undefined, false);
      }
      void refreshDevices();
    } catch (err) {
      setErrorText(getErrorMessage(err));
    } finally {
      setSavingRaw(false);
    }
  };

  const handleEnterEditor = async () => {
    if (!summary || busy) return;
    setBusy(true);
    setErrorText(null);
    try {
      await ipcClient.switchAppWindow({
        target: 'editor',
        projectFilePath: summary.projectFilePath,
        autoPlanZoom: true,
      });
      setSummary(null);
      setPhase('idle');
    } catch (err) {
      setErrorText(getErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const handleOpenProject = async () => {
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: 'XStudio 工程', extensions: ['xsc'] }],
      });
      if (typeof selected === 'string') {
        await ipcClient.switchAppWindow({
          target: 'editor',
          projectFilePath: selected,
          autoPlanZoom: false,
        });
      }
    } catch (err) {
      setErrorText(getErrorMessage(err));
    }
  };

  const handleCloseApp = async () => {
    await ipcClient.setRegionSelectorState({ visible: false, passthrough: false }).catch(() => {});
    await ipcClient.setMicPreview({ enabled: false, deviceId: null }).catch(() => {});
    await getCurrentWebviewWindow()
      .close()
      .catch((err) => {
        setErrorText(getErrorMessage(err));
      });
  };

  return (
    <main className="recorder-root" data-window="recorder-island">
      {phase === 'stopped' && summary ? (
        <RecordDoneCard
          summary={summary}
          fps={fps}
          audioSummary={audioSummary}
          onSaveRaw={() => void handleSaveRaw()}
          onEnterEditor={handleEnterEditor}
          onBackToRecorder={() => {
            setSummary(null);
            setErrorText(null);
            setPhase('idle');
            if (sourceKind === 'region') {
              lastSelectorKeyRef.current = '';
              syncRegionSelectorDedup(true, selectedDisplayId || undefined, false);
            }
            void refreshDevices();
          }}
          busy={busy}
          savingRaw={savingRaw}
          errorText={errorText}
        />
      ) : phase === 'countdown' ? (
        <div className="recorder-bar-active" data-tauri-drag-region>
          <span className="recorder-countdown-num font-mono">{countdown}</span>
          <span style={{ flex: 1, fontSize: 12, color: 'var(--text-secondary)' }}>
            即将开始录制...
          </span>
          <button type="button" className="recorder-btn" onClick={handleCancelCountdown}>
            取消
          </button>
        </div>
      ) : phase === 'recording' || phase === 'paused' ? (
        <div className="recorder-bar-active" data-tauri-drag-region>
          <span className="recorder-dot" data-paused={phase === 'paused'} />
          <span className="font-mono" style={{ fontSize: 13, fontWeight: 600, minWidth: 46 }}>
            {formatElapsed(elapsedSec)}
          </span>
          <button type="button" className="recorder-btn" onClick={handlePauseResume}>
            {phase === 'paused' ? '继续' : '暂停'}
          </button>
          <button type="button" className="recorder-btn" onClick={handleAddMarker}>
            打点 {markerCount > 0 ? `(${markerCount})` : ''}
          </button>
          <span style={{ flex: 1 }} data-tauri-drag-region />
          <button
            type="button"
            className="recorder-btn-record"
            onClick={handleStop}
            disabled={busy}
          >
            停止
          </button>
        </div>
      ) : (
        <section className="recorder-island" aria-label="悬浮录制岛">
          <div className="recorder-row">
            <span className="recorder-drag-handle" data-tauri-drag-region>
              XStudio 录制
            </span>
            <button type="button" className="recorder-btn" onClick={handleOpenProject}>
              打开工程
            </button>
            <button type="button" className="recorder-btn" onClick={() => void refreshDevices()}>
              刷新
            </button>
            <button
              type="button"
              className="recorder-btn"
              onClick={() => void handleCloseApp()}
              aria-label="关闭应用"
              title="关闭"
              style={{ padding: '0 8px' }}
            >
              ×
            </button>
          </div>

          <div className="recorder-row">
            <button
              type="button"
              className="recorder-btn"
              data-active={sourceKind === 'display'}
              onClick={() => void selectSourceKind('display')}
            >
              全屏
            </button>
            <button
              type="button"
              className="recorder-btn"
              data-active={sourceKind === 'window'}
              onClick={() => void selectSourceKind('window')}
            >
              窗口
            </button>
            <button
              type="button"
              className="recorder-btn"
              data-active={sourceKind === 'region'}
              onClick={() => void selectSourceKind('region')}
            >
              区域
            </button>
            {sourceKind === 'display' || sourceKind === 'region' ? (
              <select
                className="recorder-select"
                aria-label="选择显示器"
                value={selectedDisplayId}
                onChange={(e) => handleDisplayChange(e.target.value)}
              >
                {displays.map((d) => (
                  <option key={d.monitorId} value={d.monitorId}>
                    {d.name} {d.isPrimary ? '(主)' : ''}
                  </option>
                ))}
              </select>
            ) : (
              <select
                className="recorder-select"
                aria-label="选择窗口"
                value={selectedWindowHwnd}
                onChange={(e) => setSelectedWindowHwnd(e.target.value)}
              >
                {windows.map((w) => (
                  <option key={w.hwnd} value={String(w.hwnd)}>
                    {w.title}
                  </option>
                ))}
              </select>
            )}
          </div>

          <div className="recorder-row">
            <select
              className="recorder-select"
              aria-label="选择麦克风"
              value={selectedMicId}
              onChange={(e) => setSelectedMicId(e.target.value)}
            >
              <option value="">关闭麦克风</option>
              {mics.map((m) => (
                <option key={m.deviceId} value={m.deviceId}>
                  {m.name}
                </option>
              ))}
            </select>
            <div className="recorder-meter" title="麦克风电平">
              <div
                className="recorder-meter-fill"
                style={{ transform: `scaleX(${micLevel.toFixed(3)})` }}
              />
            </div>
            <button
              type="button"
              className="recorder-btn"
              data-active={captureSystemAudio && hasLoopback}
              disabled={!hasLoopback}
              onClick={() => setCaptureSystemAudio((v) => !v)}
            >
              系统音
            </button>
          </div>

          <div className="recorder-row">
            <select
              className="recorder-select"
              aria-label="帧率"
              style={{ flex: '0 0 96px' }}
              value={fps}
              onChange={(e) => setFps(Number(e.target.value) === 30 ? 30 : 60)}
            >
              <option value={60}>60 FPS</option>
              <option value={30}>30 FPS</option>
            </select>
            <span style={{ flex: 1 }} />
            <button
              type="button"
              className="recorder-btn-record"
              disabled={!currentSource || busy}
              onClick={handleStart}
            >
              开始录制
            </button>
          </div>

          {hotkeyStatus && hotkeyStatus.conflicts.length > 0 ? (
            <div className="recorder-hotkey-warn">
              快捷键被占用：{hotkeyStatus.conflicts.join('、')}，请使用界面按钮操作
            </div>
          ) : null}

          {noticeText ? <div className="recorder-notice">{noticeText}</div> : null}

          {errorText ? <div className="recorder-error">{errorText}</div> : null}
        </section>
      )}
    </main>
  );
}
