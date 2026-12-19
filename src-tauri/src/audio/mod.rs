pub mod level_meter;
pub mod loopback_capture;
pub mod mic_capture;
pub mod silence_filler;
pub mod wav_writer;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Instant;

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows::core::{GUID, HSTRING, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};

use crate::audio::level_meter::{LevelMeter, LEVEL_EMIT_INTERVAL};
use crate::audio::wav_writer::TARGET_SAMPLE_RATE;
use crate::clock::RecordingClock;
use crate::commands::audio_cmd::{AudioDeviceInfo, AudioDevicesResponse};
use crate::commands::error::AppError;
use crate::project::storage::{MIC_AUDIO_NAME, SYS_AUDIO_NAME};

pub const EVENT_AUDIO_LEVEL: &str = "recorder://audio-level";
pub const EVENT_AUDIO_ALERT: &str = "recorder://audio-alert";
/// WASAPI `AUDCLNT_E_DEVICE_INVALIDATED` (`0x88890004`)。
pub const AUDCLNT_E_DEVICE_INVALIDATED_HRESULT: i32 = 0x8889_0004u32 as i32;
pub const AUDIO_RECONNECT_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);
pub const AUDIO_RECONNECT_RETRY_INTERVAL: std::time::Duration =
    std::time::Duration::from_millis(40);
const WAVE_FORMAT_PCM_TAG: u16 = 0x0001;
const WAVE_FORMAT_IEEE_FLOAT_TAG: u16 = 0x0003;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID: GUID =
    GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioAlertStream {
    Mic,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioAlertStatus {
    Reconnected,
    Lost,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioAlertPayload {
    pub stream: AudioAlertStream,
    pub status: AudioAlertStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}

pub fn is_device_invalidated_hresult(code: i32) -> bool {
    code == AUDCLNT_E_DEVICE_INVALIDATED_HRESULT
}

pub fn is_device_invalidated_error(err: &windows::core::Error) -> bool {
    is_device_invalidated_hresult(err.code().0)
}

/// 在指定时间预算（规范为 `500ms`）内反复尝试重连音频端点；
/// 重试空窗期持续执行 `on_gap_tick`（用于按 `RecordingClock` 差值写入静音零帧），
/// 收到 `stop_flag` 时立即中止重试。
pub(crate) fn reconnect_within_budget<T, E, F, G>(
    budget: std::time::Duration,
    retry_interval: std::time::Duration,
    stop_flag: &AtomicBool,
    mut on_gap_tick: G,
    mut attempt: F,
) -> Result<T, Option<E>>
where
    F: FnMut() -> Result<T, E>,
    G: FnMut(),
{
    let deadline = Instant::now() + budget;
    let mut last_err = None;
    loop {
        if stop_flag.load(Ordering::Acquire) {
            return Err(last_err);
        }
        match attempt() {
            Ok(endpoint) => {
                on_gap_tick();
                return Ok(endpoint);
            }
            Err(err) => {
                last_err = Some(err);
                on_gap_tick();
                let now = Instant::now();
                if now >= deadline {
                    return Err(last_err);
                }
                let sleep_dur = retry_interval.min(deadline.saturating_duration_since(now));
                if !sleep_dur.is_zero() {
                    std::thread::sleep(sleep_dur);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct AudioLevelPayload {
    mic_level: f32,
    sys_level: f32,
}

/// 线程级 COM MTA 守卫，成对调用 `CoInitializeEx` / `CoUninitialize`。
pub(crate) struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub(crate) fn init_mta() -> Result<Self, String> {
        // SAFETY: 在专用音频线程初始化 COM MTA，Drop 时在同一线程释放。
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(format!("CoInitializeEx 失败: {hr:?}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: 仅在对应 CoInitializeEx 成功时调用一次。
            unsafe {
                CoUninitialize();
            }
        }
    }
}

pub(crate) struct CoTaskMemGuard(*mut std::ffi::c_void);

impl Drop for CoTaskMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: 指针由 WASAPI COM API 经 CoTaskMemAlloc 分配。
            unsafe {
                CoTaskMemFree(Some(self.0));
            }
        }
    }
}

pub(crate) fn guard_wave_format(ptr: *mut WAVEFORMATEX) -> CoTaskMemGuard {
    CoTaskMemGuard(ptr.cast())
}

pub(crate) fn pwstr_to_string_and_free(pwstr: PWSTR) -> String {
    if pwstr.0.is_null() {
        return String::new();
    }
    // SAFETY: pwstr 来自 IMMDevice::GetId，有效且以 NUL 结尾。
    let text = unsafe { pwstr.to_string().unwrap_or_default() };
    // SAFETY: 释放 IMMDevice::GetId 分配的 COM 任务内存。
    unsafe {
        CoTaskMemFree(Some(pwstr.0.cast()));
    }
    text
}

pub(crate) fn create_device_enumerator() -> Result<IMMDeviceEnumerator, String> {
    // SAFETY: 当前线程已初始化 COM，请求标准系统 MMDeviceEnumerator 实例。
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
        .map_err(|err| format!("创建 IMMDeviceEnumerator 失败: {err}"))
}

pub(crate) fn get_device_id(device: &IMMDevice) -> Result<String, String> {
    // SAFETY: device 为有效的 IMMDevice COM 接口指针。
    let raw = unsafe { device.GetId() }.map_err(|err| format!("GetId 失败: {err}"))?;
    Ok(pwstr_to_string_and_free(raw))
}

pub(crate) fn get_device_friendly_name(device: &IMMDevice) -> String {
    // SAFETY: 只读打开设备属性存储并读取友好名称。
    let Ok(store) = (unsafe { device.OpenPropertyStore(STGM_READ) }) else {
        return "未知音频设备".to_string();
    };
    // SAFETY: PKEY_Device_FriendlyName 为标准属性键。
    let Ok(prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
        return "未知音频设备".to_string();
    };
    let name = prop.to_string();
    if name.trim().is_empty() {
        "未知音频设备".to_string()
    } else {
        name
    }
}

pub(crate) fn get_capture_device(
    enumerator: &IMMDeviceEnumerator,
    device_id: Option<&str>,
) -> Result<IMMDevice, String> {
    match device_id.map(str::trim).filter(|id| !id.is_empty() && *id != "default") {
        Some(id) => {
            let wide = HSTRING::from(id);
            // SAFETY: enumerator 有效，wide 为以 NUL 结尾的 UTF-16 设备 ID。
            unsafe { enumerator.GetDevice(&wide) }
                .map_err(|err| format!("打开指定麦克风设备失败 ({id}): {err}"))
        }
        None => {
            // SAFETY: enumerator 有效，请求默认采集端点。
            unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
                .map_err(|err| format!("未找到默认麦克风设备: {err}"))
        }
    }
}

pub(crate) fn get_default_render_device(
    enumerator: &IMMDeviceEnumerator,
) -> Result<IMMDevice, String> {
    // SAFETY: enumerator 有效，请求默认渲染端点（eRender, eConsole）。
    unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
        .map_err(|err| format!("未找到默认播放设备: {err}"))
}

pub(crate) fn get_device_by_id(
    enumerator: &IMMDeviceEnumerator,
    device_id: &str,
) -> Result<IMMDevice, String> {
    let wide = HSTRING::from(device_id);
    // SAFETY: enumerator 有效，wide 为设备 ID 字符串。
    unsafe { enumerator.GetDevice(&wide) }
        .map_err(|err| format!("按 ID 获取音频设备失败 ({device_id}): {err}"))
}

/// 枚举本机活动麦克风设备与默认系统输出端点可用性；无设备时静默降级不返回错误。
pub fn list_audio_devices() -> Result<AudioDevicesResponse, AppError> {
    let Ok(_com) = ComGuard::init_mta() else {
        return Ok(AudioDevicesResponse {
            mics: Vec::new(),
            has_default_loopback: false,
        });
    };
    let Ok(enumerator) = create_device_enumerator() else {
        return Ok(AudioDevicesResponse {
            mics: Vec::new(),
            has_default_loopback: false,
        });
    };

    let default_mic_id = get_capture_device(&enumerator, None)
        .ok()
        .and_then(|dev| get_device_id(&dev).ok());

    let mut mics = Vec::new();
    // SAFETY: enumerator 有效，枚举活动状态采集端点。
    if let Ok(collection) = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) } {
        // SAFETY: collection 有效。
        if let Ok(count) = unsafe { collection.GetCount() } {
            for idx in 0..count {
                // SAFETY: idx 在 [0, count) 范围内。
                if let Ok(device) = unsafe { collection.Item(idx) } {
                    if let Ok(device_id) = get_device_id(&device) {
                        let name = get_device_friendly_name(&device);
                        let is_default = default_mic_id.as_deref() == Some(device_id.as_str());
                        mics.push(AudioDeviceInfo {
                            device_id,
                            name,
                            is_default,
                        });
                    }
                }
            }
        }
    }

    let has_default_loopback = get_default_render_device(&enumerator).is_ok();
    Ok(AudioDevicesResponse {
        mics,
        has_default_loopback,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SampleFormat {
    Float32,
    Pcm16,
    Pcm32,
    Pcm24Packed,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct MixFormatInfo {
    pub(crate) sample_rate: u32,
    pub(crate) channels: usize,
    pub(crate) block_align: usize,
    pub(crate) sample_format: SampleFormat,
}

impl MixFormatInfo {
    pub(crate) fn from_waveformat(ptr: *const WAVEFORMATEX) -> Result<Self, String> {
        if ptr.is_null() {
            return Err("WAVEFORMATEX 指针为空".into());
        }
        // SAFETY: ptr 由 WASAPI GetMixFormat 返回且至少包含 WAVEFORMATEX 字节。
        let fmt = unsafe { std::ptr::read_unaligned(ptr) };
        let channels = usize::from(fmt.nChannels.max(1));
        let sample_rate = fmt.nSamplesPerSec.max(1);
        let block_align = usize::from(fmt.nBlockAlign.max(1));
        let bits = fmt.wBitsPerSample;

        let format_tag = fmt.wFormatTag;
        let is_float = if format_tag == WAVE_FORMAT_IEEE_FLOAT_TAG {
            true
        } else if format_tag == WAVE_FORMAT_PCM_TAG {
            false
        } else if format_tag == WAVE_FORMAT_EXTENSIBLE as u16 && fmt.cbSize >= 22 {
            // SAFETY: cbSize >= 22 表明指向完整 WAVEFORMATEXTENSIBLE 结构。
            let ext = unsafe { std::ptr::read_unaligned(ptr.cast::<WAVEFORMATEXTENSIBLE>()) };
            let sub: GUID = ext.SubFormat;
            if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT_GUID {
                true
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                false
            } else {
                return Err(format!("不支持的 WAVEFORMATEXTENSIBLE 子格式: {sub:?}"));
            }
        } else {
            return Err(format!("不支持的音频格式标签: {format_tag}"));
        };

        let sample_format = match (is_float, bits) {
            (true, 32) => SampleFormat::Float32,
            (false, 16) => SampleFormat::Pcm16,
            (false, 24) => SampleFormat::Pcm24Packed,
            (false, 32) => SampleFormat::Pcm32,
            _ => return Err(format!("不支持的采样位深: float={is_float}, bits={bits}")),
        };

        Ok(Self {
            sample_rate,
            channels,
            block_align,
            sample_format,
        })
    }

    pub(crate) fn frames_to_48k(&self, frames: u64) -> u64 {
        ((u128::from(frames) * u128::from(TARGET_SAMPLE_RATE)) / u128::from(self.sample_rate))
            as u64
    }
}

fn read_sample_f32(raw: &[u8], offset: usize, fmt: SampleFormat) -> f32 {
    match fmt {
        SampleFormat::Float32 => f32::from_le_bytes([
            raw[offset],
            raw[offset + 1],
            raw[offset + 2],
            raw[offset + 3],
        ]),
        SampleFormat::Pcm16 => {
            f32::from(i16::from_le_bytes([raw[offset], raw[offset + 1]])) / 32768.0
        }
        SampleFormat::Pcm24Packed => {
            let b0 = raw[offset] as i32;
            let b1 = (raw[offset + 1] as i32) << 8;
            let b2 = ((raw[offset + 2] as i8) as i32) << 16;
            (b0 | b1 | b2) as f32 / 8_388_608.0
        }
        SampleFormat::Pcm32 => {
            i32::from_le_bytes([raw[offset], raw[offset + 1], raw[offset + 2], raw[offset + 3]])
                as f32
                / 2_147_483_648.0
        }
    }
}

fn f32_to_i16(sample: f32) -> i16 {
    if !sample.is_finite() {
        return 0;
    }
    (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// 将 WASAPI 原始缓冲块转换为 48kHz、目标声道数（1 或 2）的 16-bit PCM 样本。
/// 返回转换后的样本列表以及对应 48kHz 帧数。
pub(crate) fn convert_packet_to_48k_i16(
    raw: &[u8],
    num_frames: usize,
    fmt: &MixFormatInfo,
    target_channels: usize,
) -> (Vec<i16>, usize) {
    if num_frames == 0 || fmt.channels == 0 || target_channels == 0 {
        return (Vec::new(), 0);
    }
    let bytes_per_sample = match fmt.sample_format {
        SampleFormat::Pcm16 => 2,
        SampleFormat::Pcm24Packed => 3,
        SampleFormat::Float32 | SampleFormat::Pcm32 => 4,
    };
    let min_block_align = fmt.channels.saturating_mul(bytes_per_sample);
    if fmt.block_align < min_block_align {
        return (Vec::new(), 0);
    }
    let available_frames = num_frames.min(raw.len() / fmt.block_align);
    if available_frames == 0 {
        return (Vec::new(), 0);
    }

    // 先混音到 target_channels（1 = 单声道均值，2 = 立体声）
    let mut mixed = Vec::with_capacity(available_frames * target_channels);
    for f in 0..available_frames {
        let base = f * fmt.block_align;
        if target_channels == 1 {
            let mut sum = 0.0f32;
            for ch in 0..fmt.channels {
                sum += read_sample_f32(raw, base + ch * bytes_per_sample, fmt.sample_format);
            }
            mixed.push(sum / fmt.channels as f32);
        } else {
            let left = read_sample_f32(raw, base, fmt.sample_format);
            let right = if fmt.channels >= 2 {
                read_sample_f32(raw, base + bytes_per_sample, fmt.sample_format)
            } else {
                left
            };
            mixed.push(left);
            mixed.push(right);
        }
    }

    if fmt.sample_rate == TARGET_SAMPLE_RATE {
        let out: Vec<i16> = mixed.into_iter().map(f32_to_i16).collect();
        return (out, available_frames);
    }

    let out_frames = ((available_frames as u128 * u128::from(TARGET_SAMPLE_RATE))
        / u128::from(fmt.sample_rate))
    .max(1) as usize;
    let ratio = fmt.sample_rate as f64 / f64::from(TARGET_SAMPLE_RATE);
    let mut out = Vec::with_capacity(out_frames * target_channels);

    for i in 0..out_frames {
        let src_pos = i as f64 * ratio;
        let idx0 = (src_pos.floor() as usize).min(available_frames - 1);
        let idx1 = (idx0 + 1).min(available_frames - 1);
        let frac = (src_pos - idx0 as f64) as f32;
        for ch in 0..target_channels {
            let s0 = mixed[idx0 * target_channels + ch];
            let s1 = mixed[idx1 * target_channels + ch];
            out.push(f32_to_i16(s0 + (s1 - s0) * frac));
        }
    }

    (out, out_frames)
}

/// 跨麦克风与回环线程共享的 25Hz `recorder://audio-level` 推送器。
pub(crate) struct SharedLevelEmitter {
    app: AppHandle,
    mic_bits: AtomicU32,
    sys_bits: AtomicU32,
    mic_meter: Mutex<LevelMeter>,
    sys_meter: Mutex<LevelMeter>,
    last_emit: Mutex<Option<Instant>>,
}

impl SharedLevelEmitter {
    pub(crate) fn new(app: AppHandle) -> Self {
        Self {
            app,
            mic_bits: AtomicU32::new(0.0f32.to_bits()),
            sys_bits: AtomicU32::new(0.0f32.to_bits()),
            mic_meter: Mutex::new(LevelMeter::new(LEVEL_EMIT_INTERVAL)),
            sys_meter: Mutex::new(LevelMeter::new(LEVEL_EMIT_INTERVAL)),
            last_emit: Mutex::new(None),
        }
    }

    pub(crate) fn push_mic_samples(&self, samples: &[i16], now: Instant) {
        let mut meter = self.mic_meter.lock();
        meter.push_i16(samples);
        if let Some(level) = meter.poll_emit(now) {
            self.mic_bits.store(level.to_bits(), Ordering::Release);
            drop(meter);
            self.maybe_emit(now);
        }
    }

    pub(crate) fn push_sys_samples(&self, samples: &[i16], now: Instant) {
        let mut meter = self.sys_meter.lock();
        meter.push_i16(samples);
        if let Some(level) = meter.poll_emit(now) {
            self.sys_bits.store(level.to_bits(), Ordering::Release);
            drop(meter);
            self.maybe_emit(now);
        }
    }

    pub(crate) fn emit_zero(&self) {
        self.mic_bits.store(0.0f32.to_bits(), Ordering::Release);
        self.sys_bits.store(0.0f32.to_bits(), Ordering::Release);
        let _ = self.app.emit(
            EVENT_AUDIO_LEVEL,
            AudioLevelPayload {
                mic_level: 0.0,
                sys_level: 0.0,
            },
        );
    }

    pub(crate) fn emit_audio_alert(
        &self,
        stream: AudioAlertStream,
        status: AudioAlertStatus,
        device_name: Option<String>,
    ) {
        let _ = self.app.emit(
            EVENT_AUDIO_ALERT,
            AudioAlertPayload {
                stream,
                status,
                device_name,
            },
        );
    }

    fn maybe_emit(&self, now: Instant) {
        let mut last = self.last_emit.lock();
        let should = match *last {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= LEVEL_EMIT_INTERVAL,
        };
        if !should {
            return;
        }
        *last = Some(now);
        drop(last);
        let payload = AudioLevelPayload {
            mic_level: f32::from_bits(self.mic_bits.load(Ordering::Acquire)),
            sys_level: f32::from_bits(self.sys_bits.load(Ordering::Acquire)),
        };
        let _ = self.app.emit(EVENT_AUDIO_LEVEL, payload);
    }
}

pub struct AudioCaptureConfig {
    pub project_dir: PathBuf,
    pub capture_system_audio: bool,
    pub mic_device_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioCaptureResult {
    pub has_system_audio: bool,
    pub has_mic_audio: bool,
}

pub struct AudioCaptureHandle {
    loopback_stop: Arc<AtomicBool>,
    mic_stop: Arc<AtomicBool>,
    final_duration_ns: Arc<AtomicU64>,
    emitter: Arc<SharedLevelEmitter>,
    loopback_thread: Option<JoinHandle<bool>>,
    mic_thread: Option<JoinHandle<bool>>,
}

impl AudioCaptureHandle {
    pub fn start(
        app: AppHandle,
        config: AudioCaptureConfig,
        clock: Arc<RecordingClock>,
    ) -> Self {
        let loopback_stop = Arc::new(AtomicBool::new(false));
        let mic_stop = Arc::new(AtomicBool::new(false));
        let final_duration_ns = Arc::new(AtomicU64::new(0));
        let emitter = Arc::new(SharedLevelEmitter::new(app));

        let loopback_thread = if config.capture_system_audio {
            let wav_path = config.project_dir.join(SYS_AUDIO_NAME);
            match loopback_capture::spawn_loopback_capture(
                wav_path,
                clock.clone(),
                loopback_stop.clone(),
                final_duration_ns.clone(),
                emitter.clone(),
            ) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("[audio] loopback unavailable, degrading without system audio: {err}");
                    None
                }
            }
        } else {
            None
        };

        let mic_thread = if let Some(device_id) = config.mic_device_id {
            let wav_path = config.project_dir.join(MIC_AUDIO_NAME);
            match mic_capture::spawn_mic_capture(
                wav_path,
                Some(device_id),
                clock,
                mic_stop.clone(),
                final_duration_ns.clone(),
                emitter.clone(),
            ) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("[audio] microphone unavailable, degrading without mic audio: {err}");
                    None
                }
            }
        } else {
            None
        };

        Self {
            loopback_stop,
            mic_stop,
            final_duration_ns,
            emitter,
            loopback_thread,
            mic_thread,
        }
    }

    pub fn stop(&mut self, final_duration_ns: u64) -> AudioCaptureResult {
        self.final_duration_ns
            .store(final_duration_ns, Ordering::Release);
        self.loopback_stop.store(true, Ordering::Release);
        self.mic_stop.store(true, Ordering::Release);

        let has_system_audio = self
            .loopback_thread
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or(false);
        let has_mic_audio = self
            .mic_thread
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or(false);

        self.emitter.emit_zero();
        AudioCaptureResult {
            has_system_audio,
            has_mic_audio,
        }
    }
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        if self.loopback_thread.is_some() || self.mic_thread.is_some() {
            let _ = self.stop(self.final_duration_ns.load(Ordering::Acquire));
        }
    }
}

struct ActiveMicPreview {
    stop_flag: Arc<AtomicBool>,
    emitter: Arc<SharedLevelEmitter>,
    thread: Option<JoinHandle<()>>,
}

impl ActiveMicPreview {
    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        self.emitter.emit_zero();
    }
}

/// 待机态麦克风 25Hz 电平监听管理器，由 Tauri `app.manage` 托管。
#[derive(Default)]
pub struct MicPreviewManager {
    active: Mutex<Option<ActiveMicPreview>>,
}

impl MicPreviewManager {
    pub fn set_enabled(
        &self,
        app: AppHandle,
        enabled: bool,
        device_id: Option<String>,
    ) -> Result<(), AppError> {
        self.stop();
        if !enabled {
            return Ok(());
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let emitter = Arc::new(SharedLevelEmitter::new(app));
        match mic_capture::spawn_mic_preview(device_id, stop_flag.clone(), emitter.clone()) {
            Ok(thread) => {
                *self.active.lock() = Some(ActiveMicPreview {
                    stop_flag,
                    emitter,
                    thread: Some(thread),
                });
                Ok(())
            }
            Err(err) => {
                // 按 docs/PRD.md:154，无麦克风设备时静默降级不阻塞待机界面
                eprintln!("[audio] mic preview unavailable, degrading silently: {err}");
                emitter.emit_zero();
                Ok(())
            }
        }
    }

    pub fn stop(&self) {
        if let Some(mut preview) = self.active.lock().take() {
            preview.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convert_packet_downmixes_stereo_f32_to_mono_48k() {
        let fmt = MixFormatInfo {
            sample_rate: 48_000,
            channels: 2,
            block_align: 8,
            sample_format: SampleFormat::Float32,
        };
        let mut raw = Vec::new();
        raw.extend_from_slice(&0.5f32.to_le_bytes());
        raw.extend_from_slice(&0.5f32.to_le_bytes());
        raw.extend_from_slice(&(-1.0f32).to_le_bytes());
        raw.extend_from_slice(&0.0f32.to_le_bytes());

        let (samples, frames) = convert_packet_to_48k_i16(&raw, 2, &fmt, 1);
        assert_eq!(frames, 2);
        assert_eq!(samples.len(), 2);
        assert!((samples[0] - 16384).abs() <= 1);
        assert!((samples[1] + 16384).abs() <= 1);
    }

    #[test]
    fn convert_packet_resamples_24k_to_48k() {
        let fmt = MixFormatInfo {
            sample_rate: 24_000,
            channels: 1,
            block_align: 2,
            sample_format: SampleFormat::Pcm16,
        };
        let mut raw = Vec::new();
        raw.extend_from_slice(&0i16.to_le_bytes());
        raw.extend_from_slice(&16384i16.to_le_bytes());

        let (samples, frames) = convert_packet_to_48k_i16(&raw, 2, &fmt, 1);
        assert_eq!(frames, 4);
        assert_eq!(samples.len(), 4);
    }

    #[test]
    fn device_invalidated_hresult_matches_0x88890004() {
        assert_eq!(AUDCLNT_E_DEVICE_INVALIDATED_HRESULT as u32, 0x8889_0004);
        assert!(is_device_invalidated_hresult(0x8889_0004u32 as i32));
        assert!(!is_device_invalidated_hresult(0));
    }

    #[test]
    fn reconnect_within_500ms_budget_succeeds_and_fills_silence_gap() {
        use crate::audio::silence_filler::SilenceFiller;

        let stop = AtomicBool::new(false);
        let filler = SilenceFiller::new(48_000, 480);
        let mut written_frames = 0u64;
        let mut simulated_pts_ms = 0u64;
        let mut attempts = 0u32;

        let started = Instant::now();
        let res = reconnect_within_budget(
            AUDIO_RECONNECT_BUDGET,
            std::time::Duration::from_millis(20),
            &stop,
            || {
                simulated_pts_ms += 60;
                let gap = filler.compute_gap_frames(simulated_pts_ms * 1_000_000, written_frames);
                written_frames += gap;
            },
            || {
                attempts += 1;
                if attempts < 3 {
                    Err("device switching")
                } else {
                    Ok("USB Headset (New Default)")
                }
            },
        );

        assert_eq!(res, Ok("USB Headset (New Default)"));
        assert_eq!(attempts, 3);
        assert!(started.elapsed() < AUDIO_RECONNECT_BUDGET);
        // tick1(60ms) 未超 100ms 阈值不补零；tick2(120ms) 触发补零 5760 帧；
        // tick3(180ms) 剩余差值 2880 帧 <= 100ms 阈值不误插零。
        assert_eq!(written_frames, 5_760);
    }

    #[test]
    fn reconnect_exhaustion_falls_back_to_continuous_silence_alignment() {
        use crate::audio::silence_filler::{expected_frames_at_ns, SilenceFiller};

        let stop = AtomicBool::new(false);
        let filler = SilenceFiller::new(48_000, 480);
        let mut written_frames = 0u64;
        let mut gap_ticks = 0u64;

        let res: Result<(), Option<&str>> = reconnect_within_budget(
            std::time::Duration::from_millis(60),
            std::time::Duration::from_millis(15),
            &stop,
            || {
                gap_ticks += 1;
                let pts_ns = gap_ticks * 120_000_000;
                let gap = filler.compute_gap_frames(pts_ns, written_frames);
                written_frames += gap;
            },
            || Err("no capture device available"),
        );

        assert_eq!(res, Err(Some("no capture device available")));
        assert!(gap_ticks >= 2);
        // 断麦后继续按主时钟推进至 2.5s，静音补零总帧数与主时钟精确对齐（误差 <= 48 帧）
        let target_pts_ns = 2_500_000_000u64;
        written_frames += filler.compute_gap_frames(target_pts_ns, written_frames);
        let expected = expected_frames_at_ns(target_pts_ns, 48_000);
        assert!(written_frames.abs_diff(expected) <= 48);
    }
}
