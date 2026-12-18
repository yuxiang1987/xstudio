// @ts-expect-error -- @types/bun is not installed in package.json.
import { describe, expect, test } from 'bun:test';
import { PlaybackController, type SeekableVideo } from './playbackController';

function createMockVideo(): SeekableVideo & {
  assignedTimes: number[];
  playCount: number;
  pauseCount: number;
  finishSeek: () => void;
} {
  let _currentTime = 0;
  const video = {
    seeking: false,
    assignedTimes: [] as number[],
    playCount: 0,
    pauseCount: 0,
    get currentTime() {
      return _currentTime;
    },
    set currentTime(val: number) {
      _currentTime = val;
      video.assignedTimes.push(val);
      video.seeking = true;
    },
    play() {
      video.playCount += 1;
      return Promise.resolve();
    },
    pause() {
      video.pauseCount += 1;
    },
    finishSeek() {
      video.seeking = false;
    },
  };
  return video;
}

describe('PlaybackController', () => {
  test('coalesces rapid seeks while video.seeking is true and consumes latest on handleSeeked', () => {
    const video = createMockVideo();
    let renderCount = 0;

    const controller = new PlaybackController({
      getVideo: () => video,
      getTotalDuration: () => 20,
      mapOutputToSource: (t) => ({ clipId: 'c1', sourceTime: t }),
      onSyncPlayhead: () => {},
      onRender: () => {
        renderCount += 1;
      },
      onPlaybackEnded: () => {},
    });

    // First seek applies immediately because video is idle.
    controller.requestSeek(1.0);
    expect(video.assignedTimes).toEqual([1.0]);
    expect(video.seeking).toBe(true);
    expect(controller.getPendingSeekTime()).toBeNull();

    // Rapid scrub while seeking: only latest pending target is stored.
    controller.requestSeek(2.5);
    controller.requestSeek(4.0);
    controller.requestSeek(7.25);
    expect(video.assignedTimes).toEqual([1.0]);
    expect(controller.getPendingSeekTime()).toBe(7.25);

    // Seek completes: renders current frame and immediately issues latest pending seek.
    video.finishSeek();
    controller.handleSeeked();
    expect(renderCount).toBe(1);
    expect(video.assignedTimes).toEqual([1.0, 7.25]);
    expect(controller.getPendingSeekTime()).toBeNull();

    // Second seek completes with no further pending target.
    video.finishSeek();
    controller.handleSeeked();
    expect(renderCount).toBe(2);
    expect(video.assignedTimes).toEqual([1.0, 7.25]);
  });

  test('skips redundant seek when pending target matches currentTime within epsilon', () => {
    const video = createMockVideo();
    const controller = new PlaybackController({
      getVideo: () => video,
      getTotalDuration: () => 10,
      mapOutputToSource: (t) => ({ clipId: 'c1', sourceTime: t }),
      onSyncPlayhead: () => {},
      onRender: () => {},
      onPlaybackEnded: () => {},
    });

    controller.requestSeek(3.0);
    controller.requestSeek(3.01); // within 0.02s epsilon
    video.finishSeek();
    controller.handleSeeked();

    expect(video.assignedTimes).toEqual([3.0]);
    expect(controller.getPendingSeekTime()).toBeNull();
  });

  test('drives playback frames, detects clip cut for audio/video, and stops at totalDuration', () => {
    const video = createMockVideo();
    const scheduled = new Map<number, (ts: number) => void>();
    let nextId = 1;
    let clockMs = 1000;
    const cancelled: number[] = [];
    const syncCalls: Array<{ time: number; force: boolean }> = [];
    const audioTicks: Array<{ source: number | null; isCut: boolean }> = [];
    let endedCount = 0;
    let audioPausedCount = 0;

    // Two disjoint clips: [0, 0.05] -> source [0, 0.05], [0.05, 0.12] -> source [10.0, 10.07]
    const controller = new PlaybackController({
      getVideo: () => video,
      getTotalDuration: () => 0.12,
      mapOutputToSource: (t) =>
        t < 0.05
          ? { clipId: 'c1', sourceTime: t }
          : { clipId: 'c2', sourceTime: 10.0 + (t - 0.05) },
      onSyncPlayhead: (time, force) => syncCalls.push({ time, force }),
      onRender: () => {},
      onAudioTick: (source, _dt, isCut) => audioTicks.push({ source, isCut }),
      onAudioPause: () => {
        audioPausedCount += 1;
      },
      onPlaybackEnded: () => {
        endedCount += 1;
      },
      now: () => clockMs,
      scheduleFrame: (cb) => {
        const id = nextId;
        nextId += 1;
        scheduled.set(id, cb);
        return id;
      },
      cancelFrame: (id) => {
        cancelled.push(id);
        scheduled.delete(id);
      },
    });

    controller.start();
    expect(controller.isRunning()).toBe(true);
    expect(video.playCount).toBe(1);

    const runNextFrame = (ts: number) => {
      const entry = scheduled.entries().next().value as [number, (t: number) => void] | undefined;
      expect(entry).toBeDefined();
      scheduled.delete(entry![0]);
      entry![1](ts);
    };

    // Frame 1: t = 0.04s (still in c1)
    runNextFrame(1040);
    expect(controller.getCurrentTime()).toBeCloseTo(0.04, 6);
    expect(audioTicks[0]?.isCut).toBe(false);
    expect(syncCalls[0]?.force).toBe(false);

    // Frame 2: t = 0.08s (crosses into c2 -> source 10.03s)
    video.finishSeek();
    runNextFrame(1080);
    expect(controller.getCurrentTime()).toBeCloseTo(0.08, 6);
    expect(audioTicks[1]?.isCut).toBe(true);
    expect(video.assignedTimes[video.assignedTimes.length - 1]).toBeCloseTo(10.03, 6);

    // Frame 3: t = 0.14s -> clamps to 0.12s and stops playback
    runNextFrame(1140);
    expect(controller.getCurrentTime()).toBeCloseTo(0.12, 6);
    expect(controller.isRunning()).toBe(false);
    expect(endedCount).toBe(1);
    expect(audioPausedCount).toBe(1);
    expect(syncCalls[syncCalls.length - 1]).toEqual({ time: 0.12, force: true });
    expect(scheduled.size).toBe(0);
    expect(cancelled).toEqual([]);
  });

  test('dispose cancels active rAF and clears pendingSeekTime', () => {
    const video = createMockVideo();
    const cancelled: number[] = [];
    const controller = new PlaybackController({
      getVideo: () => video,
      getTotalDuration: () => 10,
      mapOutputToSource: (t) => ({ clipId: 'c1', sourceTime: t }),
      onSyncPlayhead: () => {},
      onRender: () => {},
      onPlaybackEnded: () => {},
      scheduleFrame: () => 42,
      cancelFrame: (id) => cancelled.push(id),
    });

    controller.start();
    controller.requestSeek(2.0);
    controller.requestSeek(5.0);
    expect(controller.getPendingSeekTime()).toBe(5.0);

    controller.dispose();
    expect(controller.isRunning()).toBe(false);
    expect(cancelled).toEqual([42]);
    expect(controller.getPendingSeekTime()).toBeNull();
  });
});
