use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::audio::silence_filler::SilenceFiller;
use crate::audio::wav_writer::{WavWriter, TARGET_SAMPLE_RATE};
use crate::audio::{
    convert_packet_to_48k_i16, create_device_enumerator, get_default_render_device,
    get_device_by_id, get_device_friendly_name, get_device_id, guard_wave_format,
    is_device_invalidated_error, reconnect_within_budget, AudioAlertStatus, AudioAlertStream,
    ComGuard, MixFormatInfo, SharedLevelEmitter, AUDIO_RECONNECT_BUDGET,
    AUDIO_RECONNECT_RETRY_INTERVAL,
};
use crate::clock::RecordingClock;

const SYS_CHANNELS: u16 = 2;
const BUFFER_DURATION_100NS: i64 = 2_000_000; // 200ms
const POLL_SLEEP: Duration = Duration::from_millis(10);
const INIT_TIMEOUT: Duration = Duration::from_secs(3);

struct ActiveLoopbackEndpoint {
    audio_client: IAudioClient,
    capture_client: IAudioCaptureClient,
    mix_info: MixFormatInfo,
    device_buffer_frames_at_48k: u64,
    device_name: String,
    keepalive_stop: Arc<AtomicBool>,
    keepalive_thread: Option<JoinHandle<()>>,
}

impl ActiveLoopbackEndpoint {
    fn shutdown(&mut self) {
        self.keepalive_stop.store(true, Ordering::Release);
        if let Some(ka) = self.keepalive_thread.take() {
            let _ = ka.join();
        }
        // SAFETY: 停止 Loopback 采集流，随后随结构 Drop 释放 COM 接口。
        let _ = unsafe { self.audio_client.Stop() };
    }
}

impl Drop for ActiveLoopbackEndpoint {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn init_default_loopback_endpoint() -> Result<ActiveLoopbackEndpoint, String> {
    let enumerator = create_device_enumerator()?;
    let device = get_default_render_device(&enumerator)?;
    let device_id = get_device_id(&device)?;
    let device_name = get_device_friendly_name(&device);

    // SAFETY: 在默认播放端点上激活 Loopback 采集用 IAudioClient。
    let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|err| format!("激活 Loopback IAudioClient 失败: {err}"))?;
    // SAFETY: 读取混音格式并用守卫释放。
    let mix_ptr = unsafe { audio_client.GetMixFormat() }
        .map_err(|err| format!("读取 Loopback 混音格式失败: {err}"))?;
    let _mix_guard = guard_wave_format(mix_ptr);
    let mix_info = MixFormatInfo::from_waveformat(mix_ptr)?;

    // SAFETY: 以共享模式 + AUDCLNT_STREAMFLAGS_LOOPBACK 初始化采集流。
    unsafe {
        audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            BUFFER_DURATION_100NS,
            0,
            mix_ptr,
            None,
        )
    }
    .map_err(|err| format!("初始化 Loopback 采集流失败: {err}"))?;

    // SAFETY: 读取硬件缓冲帧数。
    let buf_frames = unsafe { audio_client.GetBufferSize() }
        .map_err(|err| format!("读取 Loopback 缓冲大小失败: {err}"))?;
    let device_buffer_frames_at_48k = mix_info.frames_to_48k(u64::from(buf_frames));

    // SAFETY: 获取采集客户端接口。
    let capture_client: IAudioCaptureClient = unsafe { audio_client.GetService() }
        .map_err(|err| format!("获取 Loopback IAudioCaptureClient 失败: {err}"))?;

    // SAFETY: 启动 Loopback 采集流。
    unsafe { audio_client.Start() }.map_err(|err| format!("启动 Loopback 采集流失败: {err}"))?;

    let keepalive_stop = Arc::new(AtomicBool::new(false));
    let keepalive_thread = spawn_silent_keepalive_thread(device_id, keepalive_stop.clone());

    Ok(ActiveLoopbackEndpoint {
        audio_client,
        capture_client,
        mix_info,
        device_buffer_frames_at_48k,
        device_name,
        keepalive_stop,
        keepalive_thread,
    })
}

fn drain_loopback_packets(capture_client: &IAudioCaptureClient) {
    loop {
        // SAFETY: capture_client 有效。
        let Ok(next_frames) = (unsafe { capture_client.GetNextPacketSize() }) else {
            break;
        };
        if next_frames == 0 {
            break;
        }
        let mut data_ptr = std::ptr::null_mut();
        let mut num_frames = 0u32;
        let mut flags = 0u32;
        // SAFETY: 获取待丢弃的旧缓冲包。
        if unsafe {
            capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
        }
        .is_err()
        {
            break;
        }
        // SAFETY: 释放缓冲包。
        let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };
    }
}

/// 在同一默认播放端点启动共享模式 `IAudioRenderClient` 静音渲染保活流（持续写入全 `0.0`），
/// 促使 Windows 音频混音器在系统无其他媒体发声时仍按固定硬件周期向 Loopback 推送包。
fn spawn_silent_keepalive_thread(device_id: String, stop_flag: Arc<AtomicBool>) -> Option<JoinHandle<()>> {
    thread::Builder::new()
        .name("xstudio-loopback-keepalive".into())
        .spawn(move || {
            let Ok(_com) = ComGuard::init_mta() else {
                return;
            };
            let Ok(enumerator) = create_device_enumerator() else {
                return;
            };
            let Ok(device) = get_device_by_id(&enumerator, &device_id) else {
                return;
            };
            // SAFETY: 激活同一端点的独立 IAudioClient 用于静音渲染保活。
            let Ok(render_audio_client) = (unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None) }) else {
                return;
            };
            // SAFETY: 读取设备混音格式并用守卫托管释放。
            let Ok(mix_ptr) = (unsafe { render_audio_client.GetMixFormat() }) else {
                return;
            };
            let _mix_guard = guard_wave_format(mix_ptr);
            let Ok(mix_info) = MixFormatInfo::from_waveformat(mix_ptr) else {
                return;
            };

            // SAFETY: 共享模式初始化渲染流。
            if unsafe {
                render_audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    0,
                    BUFFER_DURATION_100NS,
                    0,
                    mix_ptr,
                    None,
                )
            }
            .is_err()
            {
                return;
            }
            // SAFETY: 读取缓冲区总帧数。
            let Ok(buffer_frames) = (unsafe { render_audio_client.GetBufferSize() }) else {
                return;
            };
            // SAFETY: 获取 IAudioRenderClient 接口。
            let Ok(render_client) = (unsafe { render_audio_client.GetService::<IAudioRenderClient>() }) else {
                return;
            };

            // 预填初始全零帧（全 0.0 静音）
            // SAFETY: buffer_frames 为刚查询到的缓冲容量。
            if let Ok(ptr) = unsafe { render_client.GetBuffer(buffer_frames) } {
                let bytes = (buffer_frames as usize).saturating_mul(mix_info.block_align);
                // SAFETY: 缓冲由 WASAPI 保证至少 bytes 字节可写。
                unsafe {
                    std::ptr::write_bytes(ptr, 0, bytes);
                    let _ = render_client.ReleaseBuffer(buffer_frames, 0);
                }
            }

            // SAFETY: 启动静音渲染保活流。
            if unsafe { render_audio_client.Start() }.is_err() {
                return;
            }

            while !stop_flag.load(Ordering::Acquire) {
                // SAFETY: 查询当前已填充帧数。
                let Ok(padding) = (unsafe { render_audio_client.GetCurrentPadding() }) else {
                    break;
                };
                let available = buffer_frames.saturating_sub(padding);
                if available > 0 {
                    // SAFETY: 请求写入 available 帧全零数据。
                    if let Ok(ptr) = unsafe { render_client.GetBuffer(available) } {
                        let bytes = (available as usize).saturating_mul(mix_info.block_align);
                        // SAFETY: 指针在 ReleaseBuffer 前有效且长度足够。
                        unsafe {
                            std::ptr::write_bytes(ptr, 0, bytes);
                            let _ = render_client.ReleaseBuffer(available, 0);
                        }
                    } else {
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }

            // SAFETY: 停止静音渲染保活流。
            let _ = unsafe { render_audio_client.Stop() };
        })
        .ok()
}

pub(crate) fn spawn_loopback_capture(
    wav_path: PathBuf,
    clock: Arc<RecordingClock>,
    stop_flag: Arc<AtomicBool>,
    final_duration_ns: Arc<AtomicU64>,
    emitter: Arc<SharedLevelEmitter>,
) -> Result<JoinHandle<bool>, String> {
    let (init_tx, init_rx) = bounded::<Result<(), String>>(1);
    let stop_for_thread = stop_flag.clone();

    let handle = thread::Builder::new()
        .name("xstudio-loopback-capture".into())
        .spawn(move || {
            let _com = match ComGuard::init_mta() {
                Ok(g) => g,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return false;
                }
            };
            let initial_endpoint = match init_default_loopback_endpoint() {
                Ok(ep) => ep,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return false;
                }
            };

            let mut wav_writer = match WavWriter::create(&wav_path, TARGET_SAMPLE_RATE, SYS_CHANNELS) {
                Ok(w) => w,
                Err(err) => {
                    drop(initial_endpoint);
                    let _ = init_tx.send(Err(format!("创建 audio_sys.wav 失败: {err}")));
                    return false;
                }
            };

            let _ = init_tx.send(Ok(()));

            let mut filler = SilenceFiller::new(
                TARGET_SAMPLE_RATE,
                initial_endpoint.device_buffer_frames_at_48k,
            );
            let mut endpoint: Option<ActiveLoopbackEndpoint> = Some(initial_endpoint);
            let mut last_resume_epoch = clock.resume_epoch();
            let mut lost_alerted = false;

            while !stop_for_thread.load(Ordering::Acquire) {
                // 恢复录制瞬间若 epoch 递增，先排空暂停期硬件残留旧包
                let current_epoch = clock.resume_epoch();
                if current_epoch != last_resume_epoch {
                    last_resume_epoch = current_epoch;
                    if let Some(ep) = endpoint.as_ref() {
                        drain_loopback_packets(&ep.capture_client);
                    }
                }

                let now = Instant::now();
                let mut had_samples = false;
                let mut needs_reconnect = false;

                if let Some(ep) = endpoint.as_ref() {
                    loop {
                        // SAFETY: capture_client 有效。
                        let next_frames = match unsafe { ep.capture_client.GetNextPacketSize() } {
                            Ok(n) => n,
                            Err(err) => {
                                eprintln!(
                                    "[audio] loopback GetNextPacketSize failed (invalidated={}): {err}",
                                    is_device_invalidated_error(&err)
                                );
                                needs_reconnect = true;
                                break;
                            }
                        };
                        if next_frames == 0 {
                            break;
                        }

                        let mut data_ptr = std::ptr::null_mut();
                        let mut num_frames = 0u32;
                        let mut flags = 0u32;
                        // SAFETY: 获取 Loopback 采集包。
                        if let Err(err) = unsafe {
                            ep.capture_client.GetBuffer(
                                &mut data_ptr,
                                &mut num_frames,
                                &mut flags,
                                None,
                                None,
                            )
                        } {
                            eprintln!(
                                "[audio] loopback GetBuffer failed (invalidated={}): {err}",
                                is_device_invalidated_error(&err)
                            );
                            needs_reconnect = true;
                            break;
                        }

                        let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                            || data_ptr.is_null();
                        let frames_48k = ep.mix_info.frames_to_48k(u64::from(num_frames)) as usize;

                        let converted = if !is_silent && num_frames > 0 {
                            let byte_len =
                                (num_frames as usize).saturating_mul(ep.mix_info.block_align);
                            // SAFETY: 指针在 ReleaseBuffer 前有效且长度足够。
                            let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                            convert_packet_to_48k_i16(
                                slice,
                                num_frames as usize,
                                &ep.mix_info,
                                usize::from(SYS_CHANNELS),
                            )
                        } else {
                            (Vec::new(), frames_48k)
                        };

                        // SAFETY: 释放采集包。
                        let _ = unsafe { ep.capture_client.ReleaseBuffer(num_frames) };

                        if !is_silent && !converted.0.is_empty() {
                            emitter.push_sys_samples(&converted.0, now);
                            had_samples = true;
                        }

                        if clock.sample_pts_ns(now).is_some() {
                            if is_silent {
                                let _ = wav_writer
                                    .write_zeros(converted.1 * usize::from(SYS_CHANNELS));
                            } else {
                                let _ = wav_writer.write_samples(&converted.0);
                            }
                        }
                    }
                }

                if needs_reconnect {
                    // 立即释放失效 COM 接口与旧静音保活流，在 500ms 内重连新默认播放端点。
                    endpoint = None;
                    let reconnect_res = reconnect_within_budget(
                        AUDIO_RECONNECT_BUDGET,
                        AUDIO_RECONNECT_RETRY_INTERVAL,
                        &stop_for_thread,
                        || {
                            if let Some(pts_ns) = clock.sample_pts_ns(Instant::now()) {
                                let gap_frames =
                                    filler.compute_gap_frames(pts_ns, wav_writer.written_frames());
                                if gap_frames > 0 {
                                    let _ = wav_writer.write_zeros(
                                        (gap_frames as usize) * usize::from(SYS_CHANNELS),
                                    );
                                }
                            }
                        },
                        init_default_loopback_endpoint,
                    );
                    match reconnect_res {
                        Ok(new_ep) => {
                            let new_name = new_ep.device_name.clone();
                            filler = SilenceFiller::new(
                                TARGET_SAMPLE_RATE,
                                new_ep.device_buffer_frames_at_48k,
                            );
                            endpoint = Some(new_ep);
                            lost_alerted = false;
                            emitter.emit_audio_alert(
                                AudioAlertStream::System,
                                AudioAlertStatus::Reconnected,
                                Some(new_name),
                            );
                        }
                        Err(err) => {
                            if let Some(msg) = err {
                                eprintln!(
                                    "[audio] loopback reconnect failed within 500ms, continuing with silence fill: {msg}"
                                );
                            }
                            if !lost_alerted {
                                lost_alerted = true;
                                emitter.emit_audio_alert(
                                    AudioAlertStream::System,
                                    AudioAlertStatus::Lost,
                                    None,
                                );
                            }
                        }
                    }
                }

                if !had_samples {
                    emitter.push_sys_samples(&[], now);
                }

                // 仅当缺口超出 max(device_buf*3, 100ms) 时执行兜底补零
                if let Some(pts_ns) = clock.sample_pts_ns(Instant::now()) {
                    let gap_frames = filler.compute_gap_frames(pts_ns, wav_writer.written_frames());
                    if gap_frames > 0 {
                        let _ = wav_writer
                            .write_zeros((gap_frames as usize) * usize::from(SYS_CHANNELS));
                    }
                }

                thread::sleep(POLL_SLEEP);
            }

            drop(endpoint);

            // 停录收尾时按 clock.final_duration_ns 精确对齐尾帧
            let target_duration_ns = final_duration_ns.load(Ordering::Acquire);
            if target_duration_ns > 0 {
                let _ = wav_writer.align_tail_to_duration_ns(target_duration_ns);
            }
            if let Err(err) = wav_writer.finalize() {
                eprintln!("[audio] failed to finalize audio_sys.wav: {err}");
                return false;
            }
            true
        })
        .map_err(|err| format!("无法启动 Loopback 采集线程: {err}"))?;

    match init_rx.recv_timeout(INIT_TIMEOUT) {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(err) => {
            stop_flag.store(true, Ordering::Release);
            let _ = handle.join();
            Err(format!("Loopback 采集初始化超时: {err}"))
        }
    }
}
