use std::ffi::c_void;
use std::io::Cursor;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;

use image::ImageFormat;
use tao::event_loop::EventLoopProxy;
use vkm_core::logger::{log_info, log_warn};
use vkm_core::state::APP_USER_MODEL_ID;
use vkm_core::turbo_cache::TurboCache;
use vkm_core::vk_api::VkTrack;
use windows::core::{factory, Interface, HSTRING};
use windows::Foundation::{EventRegistrationToken, IAsyncOperation, TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::Foundation::HWND as WinRtHwnd;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::CoInitializeEx;
use windows_sys::Win32::UI::Shell::PropertiesSystem::{SHGetPropertyStoreForWindow, PROPERTYKEY};

use crate::{wide, UserEvent};

const IID_IPROPERTY_STORE: GUID = GUID {
    data1: 0x886D_8EEB,
    data2: 0x8CF2,
    data3: 0x4446,
    data4: [0x8D, 0x02, 0xCD, 0xBA, 0x1D, 0xBD, 0xCF, 0x99],
};

const PKEY_AUMID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID {
        data1: 0x9F4C_2855,
        data2: 0x9F79,
        data3: 0x4B39,
        data4: [0xA8, 0xD0, 0xE1, 0xD4, 0x2D, 0xE1, 0xD5, 0xF3],
    },
    pid: 5,
};

#[repr(C)]
#[derive(Clone, Copy)]
struct RawPropVariantLpwstr {
    vt: u16,
    r1: u16,
    r2: u16,
    r3: u16,
    val: *const u16,
    pad: usize,
}

#[repr(C)]
struct RawPropertyStore {
    vtbl: *const RawPropertyStoreVtbl,
}

#[repr(C)]
struct RawPropertyStoreVtbl {
    query_interface: unsafe extern "system" fn(*mut RawPropertyStore, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut RawPropertyStore) -> u32,
    release: unsafe extern "system" fn(*mut RawPropertyStore) -> u32,
    get_count: unsafe extern "system" fn(*mut RawPropertyStore, *mut u32) -> i32,
    get_at: unsafe extern "system" fn(*mut RawPropertyStore, u32, *mut PROPERTYKEY) -> i32,
    get_value: unsafe extern "system" fn(*mut RawPropertyStore, *const PROPERTYKEY, *mut RawPropVariantLpwstr) -> i32,
    set_value: unsafe extern "system" fn(*mut RawPropertyStore, *const PROPERTYKEY, *const RawPropVariantLpwstr) -> i32,
    commit: unsafe extern "system" fn(*mut RawPropertyStore) -> i32,
}

/// Прописывает `PKEY_AppUserModel_ID` непосредственно в свойства `HWND` главного окна,
/// чтобы системный медиа-оверлей Windows 10/11 определял карточку как **«VK Музыка»**.
pub fn stamp_hwnd_app_user_model_id(raw_hwnd: isize, aumid: &str) -> bool {
    if raw_hwnd == 0 {
        return false;
    }
    unsafe {
        let mut ps_ptr: *mut c_void = null_mut();
        let hr = SHGetPropertyStoreForWindow(
            raw_hwnd as *mut c_void,
            &IID_IPROPERTY_STORE,
            &mut ps_ptr,
        );
        if hr < 0 || ps_ptr.is_null() {
            return false;
        }
        let ps = ps_ptr as *mut RawPropertyStore;
        let aumid_w = wide(aumid);
        let pv = RawPropVariantLpwstr {
            vt: 31, // VT_LPWSTR
            r1: 0,
            r2: 0,
            r3: 0,
            val: aumid_w.as_ptr(),
            pad: 0,
        };
        let set_hr = ((*(*ps).vtbl).set_value)(ps, &PKEY_AUMID, &pv);
        let _ = ((*(*ps).vtbl).commit)(ps);
        let _ = ((*(*ps).vtbl).release)(ps);
        set_hr >= 0
    }
}

pub fn create_stream_ref_from_bytes(bytes: &[u8]) -> Result<RandomAccessStreamReference, String> {
    if bytes.is_empty() {
        return Err("empty image bytes".to_string());
    }
    let normalized = ensure_smtc_compatible_image_bytes(bytes);
    let slice = normalized.as_deref().unwrap_or(bytes);

    let stream = InMemoryRandomAccessStream::new().map_err(|e| format!("InMemoryStream: {e}"))?;
    let writer = DataWriter::CreateDataWriter(&stream).map_err(|e| format!("DataWriter: {e}"))?;
    writer
        .WriteBytes(slice)
        .map_err(|e| format!("WriteBytes: {e}"))?;
    let store_op = writer.StoreAsync().map_err(|e| format!("StoreAsync: {e}"))?;
    let async_op: IAsyncOperation<u32> = store_op.cast().map_err(|e| format!("cast IAsyncOp: {e}"))?;
    let _ = async_op.get().map_err(|e| format!("StoreAsync.get: {e}"))?;
    let _ = writer
        .FlushAsync()
        .and_then(|f| f.get())
        .map_err(|e| format!("FlushAsync: {e}"))?;
    let _ = writer.DetachStream();
    stream.Seek(0).map_err(|e| format!("Seek(0): {e}"))?;
    RandomAccessStreamReference::CreateFromStream(&stream)
        .map_err(|e| format!("CreateFromStream: {e}"))
}

fn ensure_smtc_compatible_image_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let is_webp = bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP";
    if !is_webp {
        return None;
    }
    let img = image::load_from_memory(bytes).ok()?;
    let mut out = Vec::with_capacity(32 * 1024);
    img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .ok()?;
    Some(out)
}

pub struct SmtcManager {
    smtc: SystemMediaTransportControls,
    _button_token: EventRegistrationToken,
    _seek_token: EventRegistrationToken,
    last_audio_key: String,
    last_cover: String,
    last_playing: Option<bool>,
    last_rate_milli: u32,
    cover_seq: Arc<AtomicU64>,
    thumb_tx: mpsc::Sender<(u64, String)>,
}

impl SmtcManager {
    pub fn new(
        raw_hwnd: isize,
        proxy: EventLoopProxy<UserEvent>,
        turbo_cache: TurboCache,
        app_png_bytes: &[u8],
    ) -> Result<Self, String> {
        let stamped = stamp_hwnd_app_user_model_id(raw_hwnd, APP_USER_MODEL_ID);
        log_info(
            "SMTC",
            format!("HWND AUMID stamped={stamped} ({APP_USER_MODEL_ID}) on hwnd=0x{raw_hwnd:X}"),
        );

        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()
                .map_err(|e| format!("SMTC factory interop failed: {e}"))?;

        let smtc: SystemMediaTransportControls = unsafe {
            interop
                .GetForWindow(WinRtHwnd(raw_hwnd as *mut c_void))
                .map_err(|e| format!("GetForWindow failed: {e}"))?
        };

        let _ = smtc.SetIsEnabled(true);
        let _ = smtc.SetIsPlayEnabled(true);
        let _ = smtc.SetIsPauseEnabled(true);
        let _ = smtc.SetIsNextEnabled(true);
        let _ = smtc.SetIsPreviousEnabled(true);
        let _ = smtc.SetIsStopEnabled(true);
        let _ = smtc.SetIsRewindEnabled(true);
        let _ = smtc.SetIsFastForwardEnabled(true);
        let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);

        let proxy_btn = proxy.clone();
        let handler = TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_sender, args| {
            if let Some(args) = args {
                if let Ok(btn) = args.Button() {
                    let cmd = match btn {
                        SystemMediaTransportControlsButton::Play => Some("play"),
                        SystemMediaTransportControlsButton::Pause => Some("pause"),
                        SystemMediaTransportControlsButton::Next => Some("next"),
                        SystemMediaTransportControlsButton::Previous => Some("prev"),
                        SystemMediaTransportControlsButton::Stop => Some("pause"),
                        SystemMediaTransportControlsButton::FastForward => Some("ffwd"),
                        SystemMediaTransportControlsButton::Rewind => Some("rewind"),
                        _ => None,
                    };
                    if let Some(c) = cmd {
                        log_info("SMTC", format!("System media button pressed: {c}"));
                        let _ = proxy_btn.send_event(UserEvent::SmtcControl(c.to_string()));
                    }
                }
            }
            Ok(())
        });

        let token = smtc
            .ButtonPressed(&handler)
            .map_err(|e| format!("ButtonPressed subscribe failed: {e}"))?;

        let proxy_seek = proxy.clone();
        let seek_handler = TypedEventHandler::<
            SystemMediaTransportControls,
            PlaybackPositionChangeRequestedEventArgs,
        >::new(move |_sender, args| {
            if let Some(args) = args {
                if let Ok(ts) = args.RequestedPlaybackPosition() {
                    let secs = (ts.Duration as f64 / 10_000_000.0).max(0.0);
                    log_info("SMTC", format!("System timeline seek requested: {secs:.2}s"));
                    let _ = proxy_seek.send_event(UserEvent::SmtcSeek(secs));
                }
            }
            Ok(())
        });

        let seek_token = smtc
            .PlaybackPositionChangeRequested(&seek_handler)
            .map_err(|e| format!("PlaybackPositionChangeRequested subscribe failed: {e}"))?;

        let cover_seq = Arc::new(AtomicU64::new(0));
        let (thumb_tx, thumb_rx) = mpsc::channel::<(u64, String)>();
        let seq_bg = cover_seq.clone();
        let fallback_bytes = app_png_bytes.to_vec();

        // Единый коалесцирующий MTA-поток обложек SMTC (0 лишних потоков и 0 блокировок STA!)
        thread::Builder::new()
            .name("vkm-smtc-thumb".to_string())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(null(), 0);
                }
                while let Ok((mut seq, mut url)) = thumb_rx.recv() {
                    // Если пришло несколько переключений подряд — берём только самое свежее
                    while let Ok((newer_seq, newer_url)) = thumb_rx.try_recv() {
                        seq = newer_seq;
                        url = newer_url;
                    }
                    if seq != seq_bg.load(Ordering::SeqCst) {
                        continue;
                    }
                    let bytes_opt = if url.is_empty() {
                        Some(fallback_bytes.clone())
                    } else {
                        turbo_cache
                            .fetch_or_cache_image(&url)
                            .map(|(_, b, _)| b)
                            .or_else(|| Some(fallback_bytes.clone()))
                    };
                    if let Some(bytes) = bytes_opt {
                        match create_stream_ref_from_bytes(&bytes) {
                            Ok(stream_ref) => {
                                let _ = proxy.send_event(UserEvent::SmtcThumbnailReady { seq, stream_ref });
                            }
                            Err(err) => {
                                log_warn("SMTC", format!("Cover stream encode failed: {err}"));
                            }
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        log_info("SMTC", "Native WinRT SystemMediaTransportControls initialized cleanly");

        Ok(Self {
            smtc,
            _button_token: token,
            _seek_token: seek_token,
            last_audio_key: String::new(),
            last_cover: String::new(),
            last_playing: None,
            last_rate_milli: 1000,
            cover_seq,
            thumb_tx,
        })
    }

    /// Бесшовно обновляет карточку и таймлайн в медиа-оверлее Windows 10/11 без её пропадания при переключении трека.
    pub fn sync_track(
        &mut self,
        track: Option<&VkTrack>,
        is_playing: bool,
        is_buffering: bool,
        pos_secs: f64,
        dur_secs: f64,
        playback_rate: f64,
    ) {
        let Some(tr) = track else {
            if self.last_playing != Some(false) {
                self.last_playing = Some(false);
                let _ = self.smtc.SetPlaybackStatus(MediaPlaybackStatus::Closed);
            }
            self.sync_timeline(None, 0.0, 0.0);
            return;
        };

        let rate_clamped = playback_rate.clamp(0.25, 4.0);
        let rate_milli = (rate_clamped * 1000.0).round() as u32;
        if rate_milli != self.last_rate_milli {
            self.last_rate_milli = rate_milli;
            let _ = self.smtc.SetPlaybackRate(rate_clamped);
        }

        let effective_playing = is_playing || (is_buffering && self.last_playing == Some(true));
        if self.last_playing != Some(effective_playing) {
            self.last_playing = Some(effective_playing);
            let _ = self.smtc.SetIsEnabled(true);
            let status = if effective_playing {
                MediaPlaybackStatus::Playing
            } else {
                MediaPlaybackStatus::Paused
            };
            let _ = self.smtc.SetPlaybackStatus(status);
        }

        let key = tr.audio_key();
        if key != self.last_audio_key {
            self.last_audio_key = key;
            if let Ok(updater) = self.smtc.DisplayUpdater() {
                let _ = updater.SetType(MediaPlaybackType::Music);
                let _ = updater.SetAppMediaId(&HSTRING::from(APP_USER_MODEL_ID));
                if let Ok(music) = updater.MusicProperties() {
                    let _ = music.SetTitle(&HSTRING::from(tr.title.as_str()));
                    let _ = music.SetArtist(&HSTRING::from(tr.artist.as_str()));
                    let _ = music.SetAlbumTitle(&HSTRING::from("VK Музыка"));
                }
                let _ = updater.Update();
            }
            log_info(
                "SMTC",
                format!(
                    "Updated card seamlessly: '{} — {}' (playing={effective_playing})",
                    tr.artist, tr.title
                ),
            );
        }

        if tr.cover_url != self.last_cover || self.cover_seq.load(Ordering::SeqCst) == 0 {
            self.last_cover = tr.cover_url.clone();
            let seq = self.cover_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.thumb_tx.send((seq, tr.cover_url.clone()));
        }

        self.sync_timeline(Some(tr), pos_secs, dur_secs);
    }

    pub fn sync_timeline(&mut self, track: Option<&VkTrack>, pos_secs: f64, dur_secs: f64) {
        let Ok(props) = SystemMediaTransportControlsTimelineProperties::new() else {
            return;
        };
        let eff_dur = if dur_secs > 0.5 && dur_secs.is_finite() {
            dur_secs
        } else {
            track.map_or(0.0, |t| f64::from(t.duration))
        };
        let is_live = track.map_or(true, |t| t.is_live_radio);
        let (pos_ticks, dur_ticks) = if is_live || eff_dur <= 0.5 || !eff_dur.is_finite() {
            (0i64, 0i64)
        } else {
            let d = (eff_dur * 10_000_000.0).round() as i64;
            let p = ((pos_secs.max(0.0) * 10_000_000.0).round() as i64).clamp(0, d);
            (p, d)
        };
        let _ = props.SetStartTime(TimeSpan { Duration: 0 });
        let _ = props.SetMinSeekTime(TimeSpan { Duration: 0 });
        let _ = props.SetPosition(TimeSpan {
            Duration: pos_ticks,
        });
        let _ = props.SetMaxSeekTime(TimeSpan {
            Duration: dur_ticks,
        });
        let _ = props.SetEndTime(TimeSpan {
            Duration: dur_ticks,
        });
        let _ = self.smtc.UpdateTimelineProperties(&props);
    }

    pub fn apply_thumbnail(&self, seq: u64, stream_ref: RandomAccessStreamReference) {
        if seq != self.cover_seq.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(updater) = self.smtc.DisplayUpdater() {
            let _ = updater.SetThumbnail(&stream_ref);
            let _ = updater.Update();
        }
    }
}
