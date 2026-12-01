use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use tao::event_loop::EventLoopProxy;
use vkm_core::logger::{log_error, log_info, log_warn};
use vkm_core::turbo_cache::{CacheStats, TurboCache};
use vkm_core::ui_to_gain;
use vkm_core::vk_api::{VkApiClient, VkTrack, CHROME_UA};
use windows::core::HSTRING;
use windows::Foundation::{TimeSpan, TypedEventHandler, Uri};
use windows::Media::Core::MediaSource;
use windows::Media::Playback::{
    MediaPlaybackState, MediaPlayer, MediaPlayerFailedEventArgs,
};
use windows::Media::Streaming::Adaptive::AdaptiveMediaSource;
use windows::Storage::FileAccessMode;
use windows::Storage::Streams::{
    DataWriter, FileRandomAccessStream, IRandomAccessStream, InMemoryRandomAccessStream,
};
use windows::Web::Http::HttpClient;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

use crate::UserEvent;

const MAX_AUDIO_SSD_CACHE_BYTES: u64 = 380 * 1024 * 1024; // 380 МБ на SSD

/// Атомарная телеметрия аудиодвижка без блокировок (читается Direct2D-рендерером за ~1 нс без COM-вызовов!).
pub struct AudioTelemetry {
    pub play_seq: AtomicU64,
    pub cancel_dl_epoch: AtomicU64,
    pub is_playing: AtomicBool,
    pub is_buffering: AtomicBool,
    pub pos_ms: AtomicU64,
    pub dur_ms: AtomicU64,
}

impl Default for AudioTelemetry {
    fn default() -> Self {
        Self {
            play_seq: AtomicU64::new(0),
            cancel_dl_epoch: AtomicU64::new(0),
            is_playing: AtomicBool::new(false),
            is_buffering: AtomicBool::new(false),
            pos_ms: AtomicU64::new(0),
            dur_ms: AtomicU64::new(0),
        }
    }
}

enum WorkerCmd {
    PlayTrack {
        seq: u64,
        track: VkTrack,
        prefetch_next: Option<VkTrack>,
    },
    PlayLocalFile {
        seq: u64,
        path: PathBuf,
        mime: String,
    },
    OpenDownloadedFile {
        seq: u64,
        path: PathBuf,
        audio_key: String,
    },
    OpenRemoteHls {
        seq: u64,
        url: String,
    },
    DownloadFailed {
        seq: u64,
        reason: String,
    },
    SetPlaying(bool),
    TogglePlay,
    SeekSeconds(f64),
    SeekRelative(f64),
    SetVolume {
        ui_volume: f64,
        muted: bool,
    },
    SetPlaybackRate(f64),
    Stop,
    ClearCachesSafely {
        reply: mpsc::Sender<CacheStats>,
    },
    InternalMediaOpened,
    InternalMediaEnded,
    InternalStateChanged,
    InternalMediaFailed(String),
    Shutdown,
}

pub struct AudioEngine {
    cmd_tx: mpsc::Sender<WorkerCmd>,
    telemetry: Arc<AudioTelemetry>,
}

impl AudioEngine {
    pub fn new(
        proxy: EventLoopProxy<UserEvent>,
        turbo_cache: TurboCache,
        vk_api: VkApiClient,
        initial_volume: f64,
        initial_muted: bool,
        initial_rate: f64,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let telemetry = Arc::new(AudioTelemetry::default());
        let tel_bg = telemetry.clone();
        let tx_for_worker = cmd_tx.clone();

        thread::Builder::new()
            .name("vkm-audio-mta".to_string())
            .spawn(move || {
                run_mta_audio_worker(
                    cmd_rx,
                    tx_for_worker,
                    tel_bg,
                    proxy,
                    turbo_cache,
                    vk_api,
                    initial_volume,
                    initial_muted,
                    initial_rate,
                );
            })
            .expect("spawn MTA audio worker");

        Self { cmd_tx, telemetry }
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.telemetry.is_playing.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn is_buffering(&self) -> bool {
        self.telemetry.is_buffering.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn current_pos_secs(&self) -> f64 {
        (self.telemetry.pos_ms.load(Ordering::Relaxed) as f64) / 1000.0
    }

    #[inline]
    pub fn duration_secs(&self) -> f64 {
        (self.telemetry.dur_ms.load(Ordering::Relaxed) as f64) / 1000.0
    }

    #[inline]
    pub fn current_seq(&self) -> u64 {
        self.telemetry.play_seq.load(Ordering::SeqCst)
    }

    pub fn play_track(&self, track: VkTrack, prefetch_next: Option<VkTrack>) -> u64 {
        let seq = self.telemetry.play_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.telemetry.is_buffering.store(true, Ordering::SeqCst);
        self.telemetry.pos_ms.store(0, Ordering::SeqCst);
        self.telemetry
            .dur_ms
            .store(u64::from(track.duration) * 1000, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::PlayTrack {
            seq,
            track,
            prefetch_next,
        });
        seq
    }

    pub fn play_local_file(&self, path: PathBuf, mime: &str) -> u64 {
        let seq = self.telemetry.play_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.telemetry.is_buffering.store(true, Ordering::SeqCst);
        self.telemetry.pos_ms.store(0, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::PlayLocalFile {
            seq,
            path,
            mime: mime.to_string(),
        });
        seq
    }

    pub fn toggle_play(&self) {
        let _ = self.cmd_tx.send(WorkerCmd::TogglePlay);
    }

    pub fn set_playing(&self, play: bool) {
        let _ = self.cmd_tx.send(WorkerCmd::SetPlaying(play));
    }

    pub fn seek_seconds(&self, secs: f64) {
        let clamped = secs.max(0.0);
        self.telemetry
            .pos_ms
            .store((clamped * 1000.0) as u64, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::SeekSeconds(clamped));
    }

    pub fn seek_relative(&self, delta_secs: f64) {
        let _ = self.cmd_tx.send(WorkerCmd::SeekRelative(delta_secs));
    }

    pub fn set_volume(&self, ui_volume: f64, muted: bool) {
        let _ = self.cmd_tx.send(WorkerCmd::SetVolume { ui_volume, muted });
    }

    pub fn set_playback_rate(&self, rate: f64) {
        let _ = self.cmd_tx.send(WorkerCmd::SetPlaybackRate(rate));
    }

    pub fn stop(&self) {
        let _ = self.telemetry.play_seq.fetch_add(1, Ordering::SeqCst);
        self.telemetry.is_playing.store(false, Ordering::SeqCst);
        self.telemetry.is_buffering.store(false, Ordering::SeqCst);
        self.telemetry.pos_ms.store(0, Ordering::SeqCst);
        let _ = self.cmd_tx.send(WorkerCmd::Stop);
    }

    /// Безопасно закрывает открытый дескриптор файла в `MediaPlayer` (переводя активный трек в память без обрыва звука!),
    /// очищает весь `TurboCache` на диске и возвращает свежую статистику.
    pub fn clear_caches_safely(&self, fallback_tc: &TurboCache) -> CacheStats {
        self.telemetry.cancel_dl_epoch.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        if self.cmd_tx.send(WorkerCmd::ClearCachesSafely { reply: tx }).is_ok() {
            if let Ok(stats) = rx.recv_timeout(Duration::from_secs(4)) {
                return stats;
            }
        }
        fallback_tc.clear_all_caches()
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(WorkerCmd::Shutdown);
    }
}

struct ActiveMediaResources {
    source: Option<MediaSource>,
    file_stream: Option<IRandomAccessStream>,
    mem_stream: Option<InMemoryRandomAccessStream>,
    adaptive_source: Option<AdaptiveMediaSource>,
    file_path: Option<PathBuf>,
    audio_key: String,
}

impl ActiveMediaResources {
    fn empty() -> Self {
        Self {
            source: None,
            file_stream: None,
            mem_stream: None,
            adaptive_source: None,
            file_path: None,
            audio_key: String::new(),
        }
    }

    fn close_all(&mut self, player: &MediaPlayer) {
        let _ = player.SetSource(None);
        if let Some(src) = self.source.take() {
            let _ = src.Close();
        }
        if let Some(fs) = self.file_stream.take() {
            let _ = fs.Close();
        }
        if let Some(ms) = self.mem_stream.take() {
            let _ = ms.Close();
        }
        self.adaptive_source = None;
        self.file_path = None;
        self.audio_key.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mta_audio_worker(
    cmd_rx: mpsc::Receiver<WorkerCmd>,
    cmd_tx: mpsc::Sender<WorkerCmd>,
    telemetry: Arc<AudioTelemetry>,
    proxy: EventLoopProxy<UserEvent>,
    turbo_cache: TurboCache,
    vk_api: VkApiClient,
    initial_volume: f64,
    initial_muted: bool,
    initial_rate: f64,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let Ok(player) = MediaPlayer::new() else {
        log_error("AUDIO", "Failed to instantiate WinRT MediaPlayer on MTA thread");
        return;
    };

    // КРИТИЧНО: Отключаем встроенный SMTC у MediaPlayer до любого SetSource,
    // чтобы в шторке Windows 10/11 была ТОЛЬКО наша карточка «VK Музыка» с обложкой и без дублей!
    if let Ok(cm) = player.CommandManager() {
        let _ = cm.SetIsEnabled(false);
    }
    if let Ok(internal_smtc) = player.SystemMediaTransportControls() {
        let _ = internal_smtc.SetIsEnabled(false);
    }
    let _ = player.SetAutoPlay(true);

    let gain = if initial_muted { 0.0 } else { ui_to_gain(initial_volume) };
    let _ = player.SetVolume(gain);
    if let Ok(sess) = player.PlaybackSession() {
        let _ = sess.SetPlaybackRate(initial_rate.clamp(0.5, 2.5));
    }

    let tx_open = cmd_tx.clone();
    let _opened_tok = player.MediaOpened(&TypedEventHandler::new(move |_, _| {
        let _ = tx_open.send(WorkerCmd::InternalMediaOpened);
        Ok(())
    }));

    let tx_end = cmd_tx.clone();
    let _ended_tok = player.MediaEnded(&TypedEventHandler::new(move |_, _| {
        let _ = tx_end.send(WorkerCmd::InternalMediaEnded);
        Ok(())
    }));

    let tx_fail = cmd_tx.clone();
    let _failed_tok = player.MediaFailed(&TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(
        move |_, args| {
            let msg = args
                .as_ref()
                .and_then(|a| a.ErrorMessage().ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "MediaFailed".to_string());
            let _ = tx_fail.send(WorkerCmd::InternalMediaFailed(msg));
            Ok(())
        },
    ));

    let tx_state = cmd_tx.clone();
    let _state_tok = if let Ok(sess) = player.PlaybackSession() {
        sess.PlaybackStateChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx_state.send(WorkerCmd::InternalStateChanged);
            Ok(())
        }))
        .ok()
    } else {
        None
    };

    let mut active_res = ActiveMediaResources::empty();
    let mut active_seq: u64 = 0;
    let mut current_rate = initial_rate.clamp(0.5, 2.5);
    let mut last_prefetch_key = String::new();
    let mut want_playing = false;
    let mut play_requested_at: Option<Instant> = None;

    log_info("AUDIO", "Native MTA WinRT AudioEngine started cleanly");

    loop {
        let wait_dur = if telemetry.is_playing.load(Ordering::Relaxed)
            || telemetry.is_buffering.load(Ordering::Relaxed)
        {
            Duration::from_millis(75)
        } else {
            Duration::from_secs(30)
        };

        match cmd_rx.recv_timeout(wait_dur) {
            Ok(cmd) => match cmd {
                WorkerCmd::Shutdown => {
                    active_res.close_all(&player);
                    let _ = player.Close();
                    break;
                }

                WorkerCmd::PlayTrack {
                    seq,
                    track,
                    prefetch_next,
                } => {
                    if seq != telemetry.play_seq.load(Ordering::SeqCst) {
                        continue;
                    }
                    active_seq = seq;
                    want_playing = true;
                    play_requested_at = Some(Instant::now());
                    active_res.close_all(&player);
                    telemetry.is_buffering.store(true, Ordering::SeqCst);
                    let _ = proxy.send_event(UserEvent::WakeUi);

                    if track.is_hls || track.is_live_radio {
                        let _ = cmd_tx.send(WorkerCmd::OpenRemoteHls {
                            seq,
                            url: track.stream_url.clone(),
                        });
                        continue;
                    }

                    let audio_key = track.audio_key();
                    let cached_path = turbo_cache.cached_audio_path(&audio_key);
                    let cached_valid = cached_path
                        .metadata()
                        .map(|m| m.is_file() && m.len() > 4096)
                        .unwrap_or(false);

                    if cached_valid {
                        if open_local_stream_into_player(
                            &player,
                            &mut active_res,
                            &cached_path,
                            "audio/mpeg",
                            &audio_key,
                            current_rate,
                        ) {
                            telemetry.is_buffering.store(false, Ordering::SeqCst);
                            telemetry.is_playing.store(true, Ordering::SeqCst);
                            let _ = proxy.send_event(UserEvent::AudioStateChanged);
                            if let Some(next_tr) = prefetch_next {
                                maybe_spawn_prefetch(
                                    &next_tr,
                                    &mut last_prefetch_key,
                                    &turbo_cache,
                                    &telemetry,
                                );
                            }
                            continue;
                        } else {
                            // Поврежденный файл в кэше — удаляем и перекачиваем
                            let _ = fs::remove_file(&cached_path);
                        }
                    }

                    // Стримим в SSD-кэш на фоновом потоке со стековым буфером 32 КБ (0 МБ роста кучи!)
                    let tc_dl = turbo_cache.clone();
                    let api_dl = vk_api.clone();
                    let tel_dl = telemetry.clone();
                    let tx_dl = cmd_tx.clone();
                    let dl_epoch = telemetry.cancel_dl_epoch.load(Ordering::SeqCst);

                    thread::spawn(move || {
                        match download_track_to_ssd_cache(&track, seq, dl_epoch, &tc_dl, &api_dl, &tel_dl) {
                            Ok(DownloadOutcome::SavedMp3(path)) => {
                                let mut prot = vec![track.audio_key()];
                                if let Some(ref nx) = prefetch_next {
                                    prot.push(nx.audio_key());
                                }
                                tc_dl.enforce_audio_lru_budget(MAX_AUDIO_SSD_CACHE_BYTES, &prot);
                                let _ = tx_dl.send(WorkerCmd::OpenDownloadedFile {
                                    seq,
                                    path,
                                    audio_key: track.audio_key(),
                                });
                                if let Some(nx) = prefetch_next {
                                    if !nx.is_hls && !nx.is_live_radio {
                                        let nx_path = tc_dl.cached_audio_path(&nx.audio_key());
                                        if !nx_path.exists() {
                                            let _ = download_track_to_ssd_cache(
                                                &nx,
                                                seq,
                                                dl_epoch,
                                                &tc_dl,
                                                &api_dl,
                                                &tel_dl,
                                            );
                                        }
                                    }
                                }
                            }
                            Ok(DownloadOutcome::FallbackHls(hls_url)) => {
                                let _ = tx_dl.send(WorkerCmd::OpenRemoteHls { seq, url: hls_url });
                            }
                            Ok(DownloadOutcome::Cancelled) => {}
                            Err(reason) => {
                                let _ = tx_dl.send(WorkerCmd::DownloadFailed { seq, reason });
                            }
                        }
                    });
                }

                WorkerCmd::PlayLocalFile { seq, path, mime } => {
                    if seq != telemetry.play_seq.load(Ordering::SeqCst) {
                        continue;
                    }
                    active_seq = seq;
                    want_playing = true;
                    play_requested_at = Some(Instant::now());
                    active_res.close_all(&player);
                    if open_local_stream_into_player(
                        &player,
                        &mut active_res,
                        &path,
                        &mime,
                        "local_selftest",
                        current_rate,
                    ) {
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        telemetry.is_playing.store(true, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioStateChanged);
                    } else {
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioTrackFailed {
                            seq,
                            reason: "Не удалось открыть локальный аудиофайл".into(),
                        });
                    }
                }

                WorkerCmd::OpenDownloadedFile {
                    seq,
                    path,
                    audio_key,
                } => {
                    if seq != telemetry.play_seq.load(Ordering::SeqCst) {
                        continue;
                    }
                    want_playing = true;
                    play_requested_at = Some(Instant::now());
                    active_res.close_all(&player);
                    if open_local_stream_into_player(
                        &player,
                        &mut active_res,
                        &path,
                        "audio/mpeg",
                        &audio_key,
                        current_rate,
                    ) {
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        telemetry.is_playing.store(true, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioStateChanged);
                    } else {
                        let _ = fs::remove_file(&path);
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioTrackFailed {
                            seq,
                            reason: "Ошибка декодирования MP3 в MediaPlayer".into(),
                        });
                    }
                }

                WorkerCmd::OpenRemoteHls { seq, url } => {
                    if seq != telemetry.play_seq.load(Ordering::SeqCst) {
                        continue;
                    }
                    active_res.close_all(&player);
                    if open_hls_into_player(&player, &mut active_res, &url, current_rate) {
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        telemetry.is_playing.store(true, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioStateChanged);
                    } else {
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::AudioTrackFailed {
                            seq,
                            reason: "Не удалось подключиться к HLS-потоку".into(),
                        });
                    }
                }

                WorkerCmd::DownloadFailed { seq, reason } => {
                    if seq != telemetry.play_seq.load(Ordering::SeqCst) {
                        continue;
                    }
                    telemetry.is_buffering.store(false, Ordering::SeqCst);
                    telemetry.is_playing.store(false, Ordering::SeqCst);
                    log_warn("AUDIO", format!("Track stream failed (seq={seq}): {reason}"));
                    let _ = proxy.send_event(UserEvent::AudioTrackFailed { seq, reason });
                }

                WorkerCmd::TogglePlay => {
                    if active_res.source.is_some() {
                        let currently_playing = telemetry.is_playing.load(Ordering::SeqCst);
                        if currently_playing {
                            want_playing = false;
                            play_requested_at = None;
                            let _ = player.Pause();
                            telemetry.is_playing.store(false, Ordering::SeqCst);
                        } else {
                            want_playing = true;
                            play_requested_at = Some(Instant::now());
                            let _ = player.Play();
                            telemetry.is_playing.store(true, Ordering::SeqCst);
                        }
                        let _ = proxy.send_event(UserEvent::AudioStateChanged);
                    }
                }

                WorkerCmd::SetPlaying(play) => {
                    if active_res.source.is_some() {
                        if play {
                            want_playing = true;
                            play_requested_at = Some(Instant::now());
                            let _ = player.Play();
                            telemetry.is_playing.store(true, Ordering::SeqCst);
                        } else {
                            want_playing = false;
                            play_requested_at = None;
                            let _ = player.Pause();
                            telemetry.is_playing.store(false, Ordering::SeqCst);
                        }
                        let _ = proxy.send_event(UserEvent::AudioStateChanged);
                    }
                }

                WorkerCmd::SeekSeconds(secs) => {
                    if let Ok(sess) = player.PlaybackSession() {
                        let dur_s = sess
                            .NaturalDuration()
                            .ok()
                            .map(|d| (d.Duration as f64) / 10_000_000.0)
                            .unwrap_or(0.0);
                        let target = if dur_s > 0.5 {
                            secs.clamp(0.0, (dur_s - 0.15).max(0.0))
                        } else {
                            secs.max(0.0)
                        };
                        let ticks = (target * 10_000_000.0) as i64;
                        let _ = sess.SetPosition(TimeSpan { Duration: ticks });
                        telemetry
                            .pos_ms
                            .store((target * 1000.0) as u64, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::WakeUi);
                    }
                }

                WorkerCmd::SeekRelative(delta) => {
                    if let Ok(sess) = player.PlaybackSession() {
                        let cur_s = sess
                            .Position()
                            .ok()
                            .map(|p| (p.Duration as f64) / 10_000_000.0)
                            .unwrap_or(0.0);
                        let dur_s = sess
                            .NaturalDuration()
                            .ok()
                            .map(|d| (d.Duration as f64) / 10_000_000.0)
                            .unwrap_or(0.0);
                        let next_s = if dur_s > 0.5 {
                            (cur_s + delta).clamp(0.0, (dur_s - 0.15).max(0.0))
                        } else {
                            (cur_s + delta).max(0.0)
                        };
                        let _ = sess.SetPosition(TimeSpan {
                            Duration: (next_s * 10_000_000.0) as i64,
                        });
                        telemetry
                            .pos_ms
                            .store((next_s * 1000.0) as u64, Ordering::SeqCst);
                        let _ = proxy.send_event(UserEvent::WakeUi);
                    }
                }

                WorkerCmd::SetVolume { ui_volume, muted } => {
                    let g = if muted { 0.0 } else { ui_to_gain(ui_volume) };
                    let _ = player.SetVolume(g);
                }

                WorkerCmd::SetPlaybackRate(rate) => {
                    current_rate = rate.clamp(0.5, 2.5);
                    if let Ok(sess) = player.PlaybackSession() {
                        let _ = sess.SetPlaybackRate(current_rate);
                    }
                }

                WorkerCmd::Stop => {
                    want_playing = false;
                    play_requested_at = None;
                    active_res.close_all(&player);
                    telemetry.is_playing.store(false, Ordering::SeqCst);
                    telemetry.is_buffering.store(false, Ordering::SeqCst);
                    telemetry.pos_ms.store(0, Ordering::SeqCst);
                    let _ = proxy.send_event(UserEvent::AudioStateChanged);
                }

                WorkerCmd::ClearCachesSafely { reply } => {
                    // Если сейчас открыт локальный .mp3 из turbo-cache/audio, переносим его в InMemoryRandomAccessStream,
                    // закрываем файловый дескриптор ОС, очищаем весь SSD-кэш в 0.0 МБ и бесшовно продолжаем играть!
                    let mut resume_snapshot: Option<(Vec<u8>, &'static str, i64, bool)> = None;
                    if let Some(ref fpath) = active_res.file_path {
                        if fpath.starts_with(turbo_cache.turbo_dir()) {
                            let pos_ticks = player
                                .PlaybackSession()
                                .ok()
                                .and_then(|s| s.Position().ok())
                                .map(|t| t.Duration)
                                .unwrap_or(0);
                            let was_playing = telemetry.is_playing.load(Ordering::SeqCst);
                            let mime = if fpath
                                .extension()
                                .and_then(|e| e.to_str())
                                .map_or(false, |e| e.eq_ignore_ascii_case("wav"))
                            {
                                "audio/wav"
                            } else {
                                "audio/mpeg"
                            };
                            if let Ok(bytes) = fs::read(fpath) {
                                resume_snapshot = Some((bytes, mime, pos_ticks, was_playing));
                            }
                            active_res.close_all(&player);
                        }
                    }

                    let stats = turbo_cache.clear_all_caches();

                    if let Some((bytes, mime, pos_ticks, was_playing)) = resume_snapshot {
                        if let Ok(ms) = InMemoryRandomAccessStream::new() {
                            if let Ok(writer) = DataWriter::CreateDataWriter(&ms) {
                                if writer.WriteBytes(&bytes).is_ok() {
                                    if let Ok(op) = writer.StoreAsync() {
                                        let _ = op.get();
                                    }
                                    if let Ok(fl) = writer.FlushAsync() {
                                        let _ = fl.get();
                                    }
                                    let _ = writer.DetachStream();
                                    let _ = ms.Seek(0);
                                    if let Ok(src) = MediaSource::CreateFromStream(&ms, &HSTRING::from(mime)) {
                                        if player.SetSource(&src).is_ok() {
                                            active_res.source = Some(src);
                                            active_res.mem_stream = Some(ms);
                                            if let Ok(sess) = player.PlaybackSession() {
                                                let _ = sess.SetPlaybackRate(current_rate);
                                                let _ = sess.SetPosition(TimeSpan { Duration: pos_ticks });
                                            }
                                            if was_playing {
                                                let _ = player.Play();
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let _ = reply.send(stats);
                }

                WorkerCmd::InternalMediaOpened => {
                    if want_playing && active_res.source.is_some() {
                        let _ = player.Play();
                        telemetry.is_playing.store(true, Ordering::SeqCst);
                        telemetry.is_buffering.store(false, Ordering::SeqCst);
                    }
                    sync_session_metrics(&player, &telemetry, want_playing, play_requested_at);
                    let _ = proxy.send_event(UserEvent::AudioStateChanged);
                }

                WorkerCmd::InternalMediaEnded => {
                    want_playing = false;
                    play_requested_at = None;
                    telemetry.is_playing.store(false, Ordering::SeqCst);
                    telemetry.is_buffering.store(false, Ordering::SeqCst);
                    log_info("AUDIO", format!("Track ended naturally (seq={active_seq})"));
                    let _ = proxy.send_event(UserEvent::AudioTrackEnded { seq: active_seq });
                }

                WorkerCmd::InternalMediaFailed(msg) => {
                    want_playing = false;
                    play_requested_at = None;
                    telemetry.is_playing.store(false, Ordering::SeqCst);
                    telemetry.is_buffering.store(false, Ordering::SeqCst);
                    log_warn("AUDIO", format!("WinRT MediaFailed (seq={active_seq}): {msg}"));
                    let _ = proxy.send_event(UserEvent::AudioTrackFailed {
                        seq: active_seq,
                        reason: msg,
                    });
                }

                WorkerCmd::InternalStateChanged => {
                    sync_session_metrics(&player, &telemetry, want_playing, play_requested_at);
                    let _ = proxy.send_event(UserEvent::AudioStateChanged);
                }
            },

            Err(mpsc::RecvTimeoutError::Timeout) => {
                sync_session_metrics(&player, &telemetry, want_playing, play_requested_at);
            }

            Err(mpsc::RecvTimeoutError::Disconnected) => {
                active_res.close_all(&player);
                let _ = player.Close();
                break;
            }
        }
    }
}

fn sync_session_metrics(
    player: &MediaPlayer,
    telemetry: &AudioTelemetry,
    want_playing: bool,
    play_requested_at: Option<Instant>,
) {
    let Ok(sess) = player.PlaybackSession() else {
        return;
    };
    if let Ok(st) = sess.PlaybackState() {
        match st {
            MediaPlaybackState::Playing => {
                telemetry.is_playing.store(true, Ordering::Relaxed);
                telemetry.is_buffering.store(false, Ordering::Relaxed);
            }
            MediaPlaybackState::Buffering | MediaPlaybackState::Opening => {
                telemetry.is_buffering.store(true, Ordering::Relaxed);
            }
            MediaPlaybackState::Paused => {
                if want_playing
                    && play_requested_at.map_or(false, |t| t.elapsed() < Duration::from_millis(850))
                {
                    let _ = player.Play();
                    telemetry.is_playing.store(true, Ordering::Relaxed);
                    telemetry.is_buffering.store(false, Ordering::Relaxed);
                } else {
                    telemetry.is_playing.store(false, Ordering::Relaxed);
                    telemetry.is_buffering.store(false, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }
    if let Ok(pos) = sess.Position() {
        if pos.Duration >= 0 {
            telemetry
                .pos_ms
                .store((pos.Duration as u64) / 10_000, Ordering::Relaxed);
        }
    }
    if let Ok(dur) = sess.NaturalDuration() {
        if dur.Duration > 0 {
            telemetry
                .dur_ms
                .store((dur.Duration as u64) / 10_000, Ordering::Relaxed);
        }
    }
}

fn open_local_stream_into_player(
    player: &MediaPlayer,
    active_res: &mut ActiveMediaResources,
    path: &Path,
    mime: &str,
    audio_key: &str,
    playback_rate: f64,
) -> bool {
    let fstream = match FileRandomAccessStream::OpenAsync(
        &HSTRING::from(path.to_string_lossy().as_ref()),
        FileAccessMode::Read,
    )
    .and_then(|op| op.get())
    {
        Ok(s) => s,
        Err(e) => {
            log_warn("AUDIO", format!("FileRandomAccessStream::OpenAsync failed for {}: {e}", path.display()));
            return false;
        }
    };
    let src = match MediaSource::CreateFromStream(&fstream, &HSTRING::from(mime)) {
        Ok(s) => s,
        Err(e) => {
            log_warn("AUDIO", format!("MediaSource::CreateFromStream({mime}) failed: {e}"));
            let _ = fstream.Close();
            return false;
        }
    };
    if let Err(e) = player.SetSource(&src) {
        log_warn("AUDIO", format!("MediaPlayer::SetSource failed: {e}"));
        let _ = src.Close();
        let _ = fstream.Close();
        return false;
    }
    if let Ok(sess) = player.PlaybackSession() {
        let _ = sess.SetPlaybackRate(playback_rate);
    }
    let _ = player.Play();
    active_res.source = Some(src);
    active_res.file_stream = Some(fstream);
    active_res.file_path = Some(path.to_path_buf());
    active_res.audio_key = audio_key.to_string();
    true
}

fn open_hls_into_player(
    player: &MediaPlayer,
    active_res: &mut ActiveMediaResources,
    url: &str,
    playback_rate: f64,
) -> bool {
    let Ok(uri) = Uri::CreateUri(&HSTRING::from(url)) else {
        return false;
    };

    // Создаём HttpClient с заголовками Chrome + Referer vk.ru для подписанных HLS-потоков ВК и радиостанций
    let ams_opt = (|| -> Option<AdaptiveMediaSource> {
        if let Ok(client) = HttpClient::new() {
            if let Ok(headers) = client.DefaultRequestHeaders() {
                let _ = headers.TryAppendWithoutValidation(&HSTRING::from("User-Agent"), &HSTRING::from(CHROME_UA));
                let _ = headers.TryAppendWithoutValidation(&HSTRING::from("Referer"), &HSTRING::from("https://vk.ru/"));
                let _ = headers.TryAppendWithoutValidation(&HSTRING::from("Origin"), &HSTRING::from("https://vk.ru"));
            }
            if let Ok(op) = AdaptiveMediaSource::CreateFromUriWithDownloaderAsync(&uri, &client) {
                if let Ok(res) = op.get() {
                    if let Ok(ms) = res.MediaSource() {
                        return Some(ms);
                    }
                }
            }
        }
        let op = AdaptiveMediaSource::CreateFromUriAsync(&uri).ok()?;
        let res = op.get().ok()?;
        res.MediaSource().ok()
    })();

    if let Some(ams) = ams_opt {
        if let Ok(src) = MediaSource::CreateFromAdaptiveMediaSource(&ams) {
            if player.SetSource(&src).is_ok() {
                if let Ok(sess) = player.PlaybackSession() {
                    let _ = sess.SetPlaybackRate(playback_rate);
                }
                let _ = player.Play();
                active_res.source = Some(src);
                active_res.adaptive_source = Some(ams);
                return true;
            }
            let _ = src.Close();
        }
    }

    // Запасной прямой CreateFromUri
    if let Ok(src) = MediaSource::CreateFromUri(&uri) {
        if player.SetSource(&src).is_ok() {
            let _ = player.Play();
            active_res.source = Some(src);
            return true;
        }
        let _ = src.Close();
    }
    false
}

enum DownloadOutcome {
    SavedMp3(PathBuf),
    FallbackHls(String),
    Cancelled,
}

fn download_track_to_ssd_cache(
    track: &VkTrack,
    expected_seq: u64,
    expected_epoch: u64,
    turbo_cache: &TurboCache,
    vk_api: &VkApiClient,
    telemetry: &AudioTelemetry,
) -> Result<DownloadOutcome, String> {
    let target_path = turbo_cache.cached_audio_path(&track.audio_key());
    if target_path
        .metadata()
        .map(|m| m.is_file() && m.len() > 4096)
        .unwrap_or(false)
    {
        return Ok(DownloadOutcome::SavedMp3(target_path));
    }

    let agent = vkm_core::https_agent()?;
    let mut current_url = track.stream_url.clone();

    for attempt in 0..2 {
        if telemetry.cancel_dl_epoch.load(Ordering::SeqCst) != expected_epoch {
            return Ok(DownloadOutcome::Cancelled);
        }

        let resp_res = agent
            .get(&current_url)
            .set("User-Agent", CHROME_UA)
            .set("Origin", "https://vk.ru")
            .set("Referer", "https://vk.ru/")
            .timeout(Duration::from_secs(15))
            .call();

        let resp = match resp_res {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) if (code == 403 || code == 404 || code == 410) && attempt == 0 => {
                // Ссылка из кэшированного снимка устарела — прозрачно запрашиваем свежую через audio.getById!
                if let Ok(Some((fresh_url, is_hls))) =
                    vk_api.refresh_track_url(track.owner_id, track.id, &track.access_key)
                {
                    if is_hls {
                        return Ok(DownloadOutcome::FallbackHls(fresh_url));
                    }
                    current_url = fresh_url;
                    continue;
                }
                return Err(format!("Аудиопоток недоступен (HTTP {code})"));
            }
            Err(e) => return Err(format!("Ошибка загрузки аудиопотока: {e}")),
        };

        let ct = resp
            .header("Content-Type")
            .unwrap_or("")
            .to_ascii_lowercase();
        if ct.contains("mpegurl") || current_url.contains(".m3u8") {
            return Ok(DownloadOutcome::FallbackHls(current_url));
        }

        let _ = fs::create_dir_all(turbo_cache.audio_dir());
        let part_path = turbo_cache
            .audio_dir()
            .join(format!("{}.{}.{}.part", track.audio_key(), expected_seq, std::process::id()));

        let mut file = File::create(&part_path).map_err(|e| e.to_string())?;
        let mut reader = resp.into_reader();
        let mut stack_buf = [0u8; 32 * 1024]; // Строго на стеке — 0 КБ аллокаций в куче!
        let mut total_written = 0usize;
        let t0 = Instant::now();

        loop {
            if telemetry.cancel_dl_epoch.load(Ordering::SeqCst) != expected_epoch {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Ok(DownloadOutcome::Cancelled);
            }
            // Если это основной трек (не фоновый prefetch) и пользователь уже переключил песню — прерываем сразу!
            if expected_seq > 0
                && telemetry.play_seq.load(Ordering::SeqCst) != expected_seq
                && total_written < 512 * 1024
            {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Ok(DownloadOutcome::Cancelled);
            }

            let n = match reader.read(&mut stack_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    return Err(format!("Обрыв чтения потока: {e}"));
                }
            };
            if let Err(e) = file.write_all(&stack_buf[..n]) {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(format!("Ошибка записи в кэш: {e}"));
            }
            total_written += n;
            // Защита от бесконечных радиопотоков без Content-Length (> 96 МБ)
            if total_written > 96 * 1024 * 1024 {
                break;
            }
        }

        let _ = file.flush();
        drop(file);

        if total_written < 2048 {
            let _ = fs::remove_file(&part_path);
            if attempt == 0 {
                if let Ok(Some((fresh_url, is_hls))) =
                    vk_api.refresh_track_url(track.owner_id, track.id, &track.access_key)
                {
                    if is_hls {
                        return Ok(DownloadOutcome::FallbackHls(fresh_url));
                    }
                    current_url = fresh_url;
                    continue;
                }
            }
            return Err("Получен пустой или обрезанный аудиофайл".to_string());
        }

        let _ = fs::remove_file(&target_path);
        if fs::rename(&part_path, &target_path).is_err() {
            let _ = fs::copy(&part_path, &target_path);
            let _ = fs::remove_file(&part_path);
        }

        log_info(
            "AUDIO",
            format!(
                "Cached '{}' ({:.2} MB in {}ms)",
                track.audio_key(),
                (total_written as f64) / (1024.0 * 1024.0),
                t0.elapsed().as_millis()
            ),
        );
        return Ok(DownloadOutcome::SavedMp3(target_path));
    }

    Err("Не удалось загрузить аудиопоток после обновления ссылки".to_string())
}

fn maybe_spawn_prefetch(
    next_track: &VkTrack,
    last_prefetch_key: &mut String,
    turbo_cache: &TurboCache,
    telemetry: &Arc<AudioTelemetry>,
) {
    if next_track.is_hls || next_track.is_live_radio {
        return;
    }
    let key = next_track.audio_key();
    if *last_prefetch_key == key {
        return;
    }
    let path = turbo_cache.cached_audio_path(&key);
    if path.exists() {
        *last_prefetch_key = key;
        return;
    }
    *last_prefetch_key = key;

    let tr = next_track.clone();
    let tc = turbo_cache.clone();
    let epoch = telemetry.cancel_dl_epoch.load(Ordering::SeqCst);
    let tel = telemetry.clone();
    thread::spawn(move || {
        if tel.cancel_dl_epoch.load(Ordering::SeqCst) != epoch {
            return;
        }
        let Ok(agent) = vkm_core::https_agent() else {
            return;
        };
        let Ok(resp) = agent
            .get(&tr.stream_url)
            .set("User-Agent", CHROME_UA)
            .set("Origin", "https://vk.ru")
            .set("Referer", "https://vk.ru/")
            .timeout(Duration::from_secs(15))
            .call()
        else {
            return;
        };
        let part = tc
            .audio_dir()
            .join(format!("{}.prefetch.{}.part", tr.audio_key(), std::process::id()));
        let Ok(mut f) = File::create(&part) else {
            return;
        };
        let mut reader = resp.into_reader();
        let mut buf = [0u8; 32 * 1024];
        let mut written = 0usize;
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tel.cancel_dl_epoch.load(Ordering::SeqCst) != epoch {
                break;
            }
            if f.write_all(&buf[..n]).is_err() {
                break;
            }
            written += n;
            if written > 48 * 1024 * 1024 {
                break;
            }
        }
        drop(f);
        if written > 4096 && tel.cancel_dl_epoch.load(Ordering::SeqCst) == epoch {
            let dst = tc.cached_audio_path(&tr.audio_key());
            let _ = fs::rename(&part, &dst);
        } else {
            let _ = fs::remove_file(&part);
        }
    });
}
