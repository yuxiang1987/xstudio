use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
};
use windows::Win32::System::Com::CLSCTX_ALL;

use crate::audio::silence_filler::{compute_leading_silence_frames, SilenceFiller};
use crate::audio::wav_writer::{WavWriter, TARGET_SAMPLE_RATE};
use crate::audio::{
    convert_packet_to_48k_i16, create_device_enumerator, get_capture_device,
    get_device_friendly_name, guard_wave_format, is_device_invalidated_error,
    reconnect_within_budget, AudioAlertStatus, AudioAlertStream, ComGuard, MixFormatInfo,
    SharedLevelEmitter, AUDIO_RECONNECT_BUDGET, AUDIO_RECONNECT_RETRY_INTERVAL,
};
use crate::clock::RecordingClock;

const MIC_CHANNELS: u16 = 1;
const BUFFER_DURATION_100NS: i64 = 2_000_000; // 200ms
const POLL_SLEEP: Duration = Duration::from_millis(10);
const INIT_TIMEOUT: Duration = Duration::from_secs(3);

fn drain_capture_packets(capture_client: &IAudioCaptureClient) {
    loop {
        // SAFETY: capture_client 为有效 COM 接口。
        let Ok(next_frames) = (unsafe { capture_client.GetNextPacketSize() }) else {
            break;
        };
        if next_frames == 0 {
            break;
        }
        let mut data_ptr = std::ptr::null_mut();
        let mut num_frames = 0u32;
        let mut flags = 0u32;
        // SAFETY: 按 WASAPI 规范成对调用 GetBuffer / ReleaseBuffer。
        if unsafe {
            capture_client.GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
        }
        .is_err()
        {
            break;
        }
        // SAFETY: 释放上方刚获取的缓冲包。
        let _ = unsafe { capture_client.ReleaseBuffer(num_frames) };
    }
}

struct ActiveMicEndpoint {
    audio_client: IAudioClient,
    capture_client: IAudioCaptureClient,
    mix_info: MixFormatInfo,
    buf_frames_at_48k: u64,
    device_name: String,
}

impl Drop for ActiveMicEndpoint {
    fn drop(&mut self) {
        // SAFETY: 停止采集流后释放 COM 接口。
        let _ = unsafe { self.audio_client.Stop() };
    }
}

fn init_mic_endpoint(device_id: Option<&str>) -> Result<ActiveMicEndpoint, String> {
    let enumerator = create_device_enumerator()?;
    let device = get_capture_device(&enumerator, device_id)?;
    let device_name = get_device_friendly_name(&device);
    // SAFETY: 激活共享模式 IAudioClient。
    let audio_client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
        .map_err(|err| format!("激活麦克风 IAudioClient 失败: {err}"))?;
    // SAFETY: 读取设备默认混音格式并用 CoTaskMemGuard 托管释放。
    let mix_ptr = unsafe { audio_client.GetMixFormat() }
        .map_err(|err| format!("读取麦克风混音格式失败: {err}"))?;
    let _mix_guard = guard_wave_format(mix_ptr);
    let mix_info = MixFormatInfo::from_waveformat(mix_ptr)?;

    // SAFETY: 使用设备共享模式混音格式初始化。
    unsafe {
        audio_client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            BUFFER_DURATION_100NS,
            0,
            mix_ptr,
            None,
        )
    }
    .map_err(|err| format!("初始化麦克风 IAudioClient 失败: {err}"))?;

    // SAFETY: 读取实际分配的硬件缓冲帧数。
    let buf_frames = unsafe { audio_client.GetBufferSize() }
        .map_err(|err| format!("读取麦克风缓冲大小失败: {err}"))?;
    let buf_frames_at_48k = mix_info.frames_to_48k(u64::from(buf_frames));

    // SAFETY: 获取采集客户端接口。
    let capture_client: IAudioCaptureClient = unsafe { audio_client.GetService() }
        .map_err(|err| format!("获取麦克风 IAudioCaptureClient 失败: {err}"))?;

    // SAFETY: 启动采集流。
    unsafe { audio_client.Start() }.map_err(|err| format!("启动麦克风采集流失败: {err}"))?;

    Ok(ActiveMicEndpoint {
        audio_client,
        capture_client,
        mix_info,
        buf_frames_at_48k,
        device_name,
    })
}

pub(crate) fn spawn_mic_capture(
    wav_path: PathBuf,
    device_id: Option<String>,
    clock: Arc<RecordingClock>,
    stop_flag: Arc<AtomicBool>,
    final_duration_ns: Arc<AtomicU64>,
    emitter: Arc<SharedLevelEmitter>,
) -> Result<JoinHandle<bool>, String> {
    let (init_tx, init_rx) = bounded::<Result<(), String>>(1);
    let stop_for_thread = stop_flag.clone();

    let handle = thread::Builder::new()
        .name("xstudio-mic-capture".into())
        .spawn(move || {
            let _com = match ComGuard::init_mta() {
                Ok(g) => g,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return false;
                }
            };
            let initial_endpoint = match init_mic_endpoint(device_id.as_deref()) {
                Ok(ep) => ep,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return false;
                }
            };
            let mut wav_writer = match WavWriter::create(&wav_path, TARGET_SAMPLE_RATE, MIC_CHANNELS) {
                Ok(w) => w,
                Err(err) => {
                    drop(initial_endpoint);
                    let _ = init_tx.send(Err(format!("创建 audio_mic.wav 失败: {err}")));
                    return false;
                }
            };

            let _ = init_tx.send(Ok(()));

            let mut filler =
                SilenceFiller::new(TARGET_SAMPLE_RATE, initial_endpoint.buf_frames_at_48k);
            let mut endpoint: Option<ActiveMicEndpoint> = Some(initial_endpoint);
            let mut last_resume_epoch = clock.resume_epoch();
            let mut wrote_first_packet = false;
            let mut lost_alerted = false;

            while !stop_for_thread.load(Ordering::Acquire) {
                let current_epoch = clock.resume_epoch();
                if current_epoch != last_resume_epoch {
                    last_resume_epoch = current_epoch;
                    if let Some(ep) = endpoint.as_ref() {
                        drain_capture_packets(&ep.capture_client);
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
                                    "[audio] mic GetNextPacketSize failed (invalidated={}): {err}",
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
                        // SAFETY: 按 WASAPI 规范获取采集包。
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
                                "[audio] mic GetBuffer failed (invalidated={}): {err}",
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
                            // SAFETY: WASAPI 保证 data_ptr 在 ReleaseBuffer 前指向至少 byte_len 字节。
                            let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                            convert_packet_to_48k_i16(
                                slice,
                                num_frames as usize,
                                &ep.mix_info,
                                usize::from(MIC_CHANNELS),
                            )
                        } else {
                            (Vec::new(), frames_48k)
                        };

                        // SAFETY: 释放当前采集包。
                        let _ = unsafe { ep.capture_client.ReleaseBuffer(num_frames) };

                        if !is_silent && !converted.0.is_empty() {
                            emitter.push_mic_samples(&converted.0, now);
                            had_samples = true;
                        }

                        if let Some(pts_ns) = clock.sample_pts_ns(now) {
                            if !wrote_first_packet {
                                let leading =
                                    compute_leading_silence_frames(pts_ns, TARGET_SAMPLE_RATE);
                                if leading > 0 {
                                    let _ = wav_writer.write_zeros(leading as usize);
                                }
                                wrote_first_packet = true;
                            }
                            if is_silent {
                                let _ = wav_writer.write_zeros(converted.1);
                            } else {
                                let _ = wav_writer.write_samples(&converted.0);
                            }
                        }
                    }
                }

                if needs_reconnect {
                    // 立即释放失效 COM 接口，在 500ms 内尝试重连默认麦克风端点；
                    // 若无可用输入设备，则切入持续静音 PCM 补零对齐主时钟并发射 recorder://audio-alert。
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
                                    let _ = wav_writer.write_zeros(gap_frames as usize);
                                }
                            }
                        },
                        || init_mic_endpoint(None),
                    );
                    match reconnect_res {
                        Ok(new_ep) => {
                            let new_name = new_ep.device_name.clone();
                            filler =
                                SilenceFiller::new(TARGET_SAMPLE_RATE, new_ep.buf_frames_at_48k);
                            endpoint = Some(new_ep);
                            lost_alerted = false;
                            emitter.emit_audio_alert(
                                AudioAlertStream::Mic,
                                AudioAlertStatus::Reconnected,
                                Some(new_name),
                            );
                        }
                        Err(err) => {
                            if let Some(msg) = err {
                                eprintln!(
                                    "[audio] mic reconnect failed within 500ms, switching to silence fill: {msg}"
                                );
                            }
                            if !lost_alerted {
                                lost_alerted = true;
                                emitter.emit_audio_alert(
                                    AudioAlertStream::Mic,
                                    AudioAlertStatus::Lost,
                                    None,
                                );
                            }
                        }
                    }
                }

                if !had_samples {
                    emitter.push_mic_samples(&[], now);
                }

                if let Some(pts_ns) = clock.sample_pts_ns(Instant::now()) {
                    let gap_frames = filler.compute_gap_frames(pts_ns, wav_writer.written_frames());
                    if gap_frames > 0 {
                        let _ = wav_writer.write_zeros(gap_frames as usize);
                    }
                }

                thread::sleep(POLL_SLEEP);
            }

            drop(endpoint);
            let target_duration_ns = final_duration_ns.load(Ordering::Acquire);
            if target_duration_ns > 0 {
                let _ = wav_writer.align_tail_to_duration_ns(target_duration_ns);
            }
            if let Err(err) = wav_writer.finalize() {
                eprintln!("[audio] failed to finalize audio_mic.wav: {err}");
                return false;
            }
            true
        })
        .map_err(|err| format!("无法启动麦克风采集线程: {err}"))?;

    match init_rx.recv_timeout(INIT_TIMEOUT) {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(err) => {
            stop_flag.store(true, Ordering::Release);
            let _ = handle.join();
            Err(format!("麦克风采集初始化超时: {err}"))
        }
    }
}

pub(crate) fn spawn_mic_preview(
    device_id: Option<String>,
    stop_flag: Arc<AtomicBool>,
    emitter: Arc<SharedLevelEmitter>,
) -> Result<JoinHandle<()>, String> {
    let (init_tx, init_rx) = bounded::<Result<(), String>>(1);
    let stop_for_thread = stop_flag.clone();

    let handle = thread::Builder::new()
        .name("xstudio-mic-preview".into())
        .spawn(move || {
            let _com = match ComGuard::init_mta() {
                Ok(g) => g,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };
            let endpoint = match init_mic_endpoint(device_id.as_deref()) {
                Ok(ep) => ep,
                Err(err) => {
                    let _ = init_tx.send(Err(err));
                    return;
                }
            };
            let _ = init_tx.send(Ok(()));

            while !stop_for_thread.load(Ordering::Acquire) {
                let now = Instant::now();
                let mut had_samples = false;
                loop {
                    // SAFETY: capture_client 有效。
                    let Ok(next_frames) = (unsafe { endpoint.capture_client.GetNextPacketSize() })
                    else {
                        break;
                    };
                    if next_frames == 0 {
                        break;
                    }
                    let mut data_ptr = std::ptr::null_mut();
                    let mut num_frames = 0u32;
                    let mut flags = 0u32;
                    // SAFETY: 获取采集包。
                    if unsafe {
                        endpoint.capture_client.GetBuffer(
                            &mut data_ptr,
                            &mut num_frames,
                            &mut flags,
                            None,
                            None,
                        )
                    }
                    .is_err()
                    {
                        break;
                    }
                    let is_silent = (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0
                        || data_ptr.is_null();
                    if !is_silent && num_frames > 0 {
                        let byte_len =
                            (num_frames as usize).saturating_mul(endpoint.mix_info.block_align);
                        // SAFETY: 指针在 ReleaseBuffer 前有效。
                        let slice = unsafe { std::slice::from_raw_parts(data_ptr, byte_len) };
                        let (samples, _) = convert_packet_to_48k_i16(
                            slice,
                            num_frames as usize,
                            &endpoint.mix_info,
                            usize::from(MIC_CHANNELS),
                        );
                        emitter.push_mic_samples(&samples, now);
                        had_samples = true;
                    }
                    // SAFETY: 释放采集包。
                    let _ = unsafe { endpoint.capture_client.ReleaseBuffer(num_frames) };
                }
                if !had_samples {
                    emitter.push_mic_samples(&[], now);
                }
                thread::sleep(Duration::from_millis(20));
            }

            drop(endpoint);
        })
        .map_err(|err| format!("无法启动麦克风预览线程: {err}"))?;

    match init_rx.recv_timeout(INIT_TIMEOUT) {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(err) => {
            stop_flag.store(true, Ordering::Release);
            let _ = handle.join();
            Err(format!("麦克风预览初始化超时: {err}"))
        }
    }
}
