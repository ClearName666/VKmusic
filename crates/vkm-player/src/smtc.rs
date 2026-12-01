use std::ffi::c_void;
use std::io::Cursor;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;

use image::ImageFormat;
use tao::event_loop::EventLoopProxy;
use vkm_core::logger::{log_info, log_warn};
use vkm_core::state::APP_USER_MODEL_ID;
use vkm_core::turbo_cache::TurboCache;
use windows::core::{factory, Interface, HSTRING};
use windows::Foundation::{EventRegistrationToken, IAsyncOperation, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
    SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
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
/// чтобы системный медиа-оверлей Windows 10/11 определял карточку как **«VK Музыка»** (а не «Неизвестное приложение»).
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
            vt: 31, // VT_LPWSTR (синхронно копируется внутри SetValue без вызова CoTaskMemFree)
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
    // Конвертируем WebP в PNG в памяти, так как старые сборки Windows 10 SMTC не всегда декодируют WebP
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

fn decode_base64_data_uri(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("data:")?;
    let (_, b64_part) = rest.split_once(";base64,")?;
    let mut out = Vec::with_capacity((b64_part.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in b64_part.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub struct SmtcManager {
    smtc: SystemMediaTransportControls,
    _button_token: EventRegistrationToken,
    last_title: String,
    last_artist: String,
    last_cover: String,
    last_playing: Option<bool>,
    cover_seq: Arc<AtomicU64>,
    fallback_thumb: Option<RandomAccessStreamReference>,
}

impl SmtcManager {
    pub fn new(
        raw_hwnd: isize,
        proxy: EventLoopProxy<UserEvent>,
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

        let fallback_thumb = create_stream_ref_from_bytes(app_png_bytes).ok();

        if let Ok(updater) = smtc.DisplayUpdater() {
            let _ = updater.SetType(MediaPlaybackType::Music);
            let _ = updater.SetAppMediaId(&HSTRING::from(APP_USER_MODEL_ID));
            if let Ok(music) = updater.MusicProperties() {
                let _ = music.SetTitle(&HSTRING::from("VK Музыка"));
                let _ = music.SetArtist(&HSTRING::from("Готов к воспроизведению"));
                let _ = music.SetAlbumTitle(&HSTRING::from("VK Музыка"));
            }
            if let Some(ref fb) = fallback_thumb {
                let _ = updater.SetThumbnail(fb);
            }
            let _ = updater.Update();
        }
        let _ = smtc.SetPlaybackStatus(MediaPlaybackStatus::Paused);

        log_info("SMTC", "Native WinRT SystemMediaTransportControls initialized cleanly");

        Ok(Self {
            smtc,
            _button_token: token,
            last_title: String::new(),
            last_artist: String::new(),
            last_cover: String::new(),
            last_playing: None,
            cover_seq: Arc::new(AtomicU64::new(0)),
            fallback_thumb,
        })
    }

    /// Атомарно и бесшовно обновляет метаданные трека в системном плеере Windows (БЕЗ пересоздания и пропадания карточки!).
    pub fn sync_from_media_payload(
        &mut self,
        payload: &serde_json::Map<String, serde_json::Value>,
        turbo_cache: &TurboCache,
        proxy: &EventLoopProxy<UserEvent>,
    ) {
        let title_raw = payload
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let artist_raw = payload
            .get("artist")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let cover_raw = payload
            .get("cover")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let is_playing = payload
            .get("isPlaying")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let is_buffering = payload
            .get("isBuffering")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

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

        let is_placeholder_title =
            title_raw.is_empty() || title_raw == "VK Музыка" || title_raw == "VK Музыка готова";
        if is_placeholder_title {
            return;
        }

        let clean_artist = if artist_raw.is_empty()
            || artist_raw == "Включите любой трек или нажмите ▶"
            || artist_raw == "Готов к воспроизведению"
        {
            "VK Музыка"
        } else {
            artist_raw
        };

        let meta_changed = title_raw != self.last_title || clean_artist != self.last_artist;
        let cover_changed = !cover_raw.is_empty() && cover_raw != self.last_cover;

        if meta_changed {
            self.last_title = title_raw.to_string();
            self.last_artist = clean_artist.to_string();
            if let Ok(updater) = self.smtc.DisplayUpdater() {
                let _ = updater.SetType(MediaPlaybackType::Music);
                let _ = updater.SetAppMediaId(&HSTRING::from(APP_USER_MODEL_ID));
                if let Ok(music) = updater.MusicProperties() {
                    let _ = music.SetTitle(&HSTRING::from(title_raw));
                    let _ = music.SetArtist(&HSTRING::from(clean_artist));
                    let _ = music.SetAlbumTitle(&HSTRING::from("VK Музыка"));
                }
                if cover_raw.is_empty() {
                    if let Some(ref fb) = self.fallback_thumb {
                        let _ = updater.SetThumbnail(fb);
                    }
                    self.last_cover.clear();
                }
                let _ = updater.Update();
            }
            log_info(
                "SMTC",
                format!("Updated card seamlessly: '{clean_artist} — {title_raw}' (playing={effective_playing})"),
            );
        }

        if cover_changed {
            self.last_cover = cover_raw.to_string();
            let seq = self.cover_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let url_owned = cover_raw.to_string();
            let tc = turbo_cache.clone();
            let p = proxy.clone();

            thread::spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(null(), 0);
                }
                let raw_bytes = if url_owned.starts_with("data:") {
                    decode_base64_data_uri(&url_owned)
                } else {
                    tc.fetch_or_cache_image(&url_owned).map(|(_, bytes, _)| bytes)
                };

                if let Some(bytes) = raw_bytes {
                    match create_stream_ref_from_bytes(&bytes) {
                        Ok(stream_ref) => {
                            let _ = p.send_event(UserEvent::SmtcThumbnailReady { seq, stream_ref });
                        }
                        Err(err) => {
                            log_warn("SMTC", format!("Cover stream encode failed: {err}"));
                        }
                    }
                }
            });
        }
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
