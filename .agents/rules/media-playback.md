---
trigger: glob
globs: "src/main.js, src/mkv-player.js, src/viewer/*.js, src/index.html, src/style.css, src-tauri/src/audio.rs, src-tauri/src/media.rs, src-tauri/src/mkv/*.rs, src-tauri/src/lib.rs"
---

# Video, audio and book mode

- Videos play in a `<video>` element with whatever decoder the OS WebView has (WebView2 / WKWebView). **No codec is bundled** — that keeps codec patent licensing out of the
  app — so `VIDEO_EXTS` is limited to containers the WebViews handle (`mp4` / `m4v` / `webm` /
  `mov` / `mkv` — WebView2 plays MKV natively, WKWebView doesn't, see the MKV remux note below);
  anything the WebView can't decode just shows an error. Videos are listed only from
  folders / single files (`is_media`), never from archives (`read_archive_entry` loads a whole entry into memory).
  They load through the asset protocol, so the CSP needs `media-src` alongside `img-src`.
  `unloadVideo()` (pause + drop `src` + `load()`) runs before every `show()` and before
  `delete_image` so the WebView lets go of the file. Videos are always shown fitted (no zoom);
  `mediaSize()` / `mediaEl()` stand in for `img.naturalWidth` etc. in the window-fit and freeze
  logic. While a video is shown, `handleVideoKey` takes Space / K (play-pause), M (mute),
  ← / → and J / L (±5 s) and ↑ / ↓ (volume ±5 %, saved after a 500 ms pause), and swallows the
  image paging keys (PageUp / PageDown / Backspace / Home / End): media never changes file by key —
  only the `#vb-prev` / `#vb-next` buttons in `#videobar` and the mouse side buttons (`step(±1)` for every
  kind) do. The wheel seeks ±3 s (`WHEEL_SEEK_S`) and right button + wheel or Ctrl + wheel changes the
  volume (`wheelVolume`). Horizontal wheel input (Shift + wheel, tilt wheel, a trackpad's
  left / right) is treated like vertical (right = down = next): `wheelDelta` picks the larger axis on the
  first event of a gesture (`WHEEL_AXIS_GAP_MS`) and keeps it until the gesture ends, so a diagonal swipe
  cannot fire next and previous in one go. No other trackpad-specific handling. For images ← / → and the wheel page (`wheelStep`:
  wheel down = next; the first event after `WHEEL_GESTURE_GAP_MS` steps at once, then every
  threshold), the wheel zooms only while the right button is held (`rightPress`) or with Ctrl
  (both OSes; a Windows touchpad pinch also arrives as Ctrl + wheel), and ↑ / ↓ are deliberately unbound (reserved for a future feature)
  except in book mode. `contextmenu` arrives after mouseup on Windows but on mousedown on macOS, so a
  right press that used the wheel or lasted `MENU_LONG_PRESS_MS` opens no menu: on macOS the
  menu position is held in `rightPress.menuAt` and opened on mouseup, on Windows `suppressMenu`
  drops the following `contextmenu`. Images get their own card, `#imagebar` (`‹` / `›` + a slider
  over the list, `ib-*`), at the same spot as `#videobar` (both `.ctlbar`); it shows when the app
  is neither `.video` / `.audio` nor `.no-image`. Hovering `#ib-seek` shows a thumbnail preview alongside the page number and filename inside `#ib-tip` (`src/viewer/seek-preview.js`, debounced by `PREVIEW_DEBOUNCE_MS` for uncached entries, immediate when cached or currently shown, showing both pages ordered by `bookBinding` in book mode; while dragging `input` passes `cacheOnly: true` so preview generation never competes with live `show()` decoding; archive entries are downscaled via canvas into a separate LRU blob cache `THUMB_CACHE_MAX` without evicting `archive-cache.js` and reuse `peekBlobPromise` when available, falling back to `read_archive_image` if a borrowed URL is evicted mid-decode). Slider moves go through `seekImageTo`, which
  updates the chrome at once but throttles `show()` (`IMAGE_SEEK_INTERVAL_MS`) so an archive is not
  read per pixel; in book mode `imageSeekTarget` keeps the spread's parity. `setFitMode` leaves `#stage` without
  `data-tauri-drag-region` while a video is shown — with it, the OS move loop starts on mousedown and
  the release never reaches the WebView, so a click could not be told apart. Instead a press that moves
  `VIDEO_DRAG_THRESHOLD_PX` calls `appWindow.startDragging()`, and one released within
  `VIDEO_CLICK_MS` without moving toggles play-pause. The playback controls are the `#videobar` card (seek bar on top; time /
  ±5 s + play / mute + volume below) inside `#chrome`, so they show and hide with the rest of the chrome.
  Audio tracks are switched only from the context menu (「音声」, read live from `video.audioTracks` when the
  menu opens; `selectAudioTrack` enables just the chosen one) — there is deliberately no control on the card.
  WebView2 exposes `audioTracks` only behind the experimental Blink feature `AudioVideoTracks`, switched on
  through `WEBVIEW2_BROWSER_ARGS` (see `platform.md`); where it is absent the item is greyed out.
  MKV / AV1 on macOS (`usesMkvPlayer` for `.mkv`, `video_needs_stream` for `.mp4`/`.m4v`/`.mov`/`.webm` when HW AV1 decode is absent): WKWebView can't demux MKV and M1/M2 Macs lack HW AV1 decode, so `MkvPlayer` (`src/mkv-player.js`) plays them through MSE. Rust (`MkvStream`, commands `video_needs_stream` / `mkv_open` / `mkv_init` / `mkv_seek` / `mkv_read` / `mkv_cancel_read` / `mkv_close`, one stream per window in `MkvStreams`, dropped in `forget_window`) handles:
  - Remuxing MKV (H.264 / HEVC / VP9, and AV1 on M3+ where `VTIsHardwareDecodeSupported('av01')` is true) to fragmented MP4 without re-encoding (`avcC` / `hvcC` / FullBox `vpcC` v1 / `av1C`; HEVC as `hvc1`, `hev1` fails in WebKit; VP9 probes the first keyframe uncompressed header to fill `vpcC` when Matroska `CodecPrivate` or `Colour` is omitted), audio AAC / Opus (one track per stream; switching audio re-opens at the current time via `switchMkvAudio`). Because macOS WKWebView rejects Opus in MP4/fMP4 (`video/mp4; codecs="...,opus"`), Opus tracks set `separateAudio: true`, mux audio into minimal WebM (`src-tauri/src/mkv/webm.rs`, `audio/webm; codecs="opus"` on a second `SourceBuffer`), and pack init/fragments as `[video_len: u32 BE][video_fmp4][audio_webm]`.
  - Transcoding AV1 (MP4 / M4V / MOV via `src-tauri/src/mkv/mp4.rs`, WebM / MKV via Matroska) on macOS machines without HW AV1 decode (or when `MkvPlayer` falls back via `canTranscode` + `transcode: true`): `rav1d` software decode (`n_threads` `(cores * 3 / 4).clamp(2, 8)`, `max_frame_delay = 0`, `apply_grain = 0`, arm64 NEON/dotprod/i8mm asm without SVE2; macOS-only in shipped builds so Windows stays lean) directly into NV12 `CVPixelBuffer` (`src-tauri/src/mkv/vt.rs`, even-rounded and capped to 4096 on the long edge), burst-encoded by VideoToolbox H.264 (`RealTime = false`, `PrioritizeEncodingSpeedOverQuality = true`, `AllowFrameReordering = false` so no B-frames → PTS == DTS, `AllowOpenGOP = false`, `ForceKeyFrame = true` at every fragment start). The first fragment after open/seek is short (`TRANSCODE_INITIAL_FRAGMENT_SECONDS = 0.25`) for quick resume and subsequent fragments are ~1 s, sealed at the exact PTS of the next fragment's first frame (0-tick gap even on VFR/WebM). Seek starts encoding 1 frame before `target` so the first buffered range covers `video.currentTime` without a second seek. MP4 `elst` priming delay / empty edit offsets are applied to keep A/V sync, and `Mp4Source` uses separate video/audio `BufReader`s so interleaved reads never invalidate each other's buffer. When `transcoded: true`, `MkvPlayer` uses a shorter buffer window (`TRANSCODE_AHEAD_S = 6`, `TRANSCODE_BEHIND_S = 6`) to save CPU and battery.
  Bytes go back as `tauri::ipc::Response` (raw, never JSON arrays).
  `matroska-demuxer` only reads track info (supports both `matroska` and `webm`); Cluster blocks are walked by our own `MkvWalker` (lacing,
  BlockGroup keyframes via ReferenceBlock) and Cues by `read_mkv_layout` (the crate keeps Cues private and its
  `seek` stops at any frame, not a keyframe); without Cues, `scan_cluster_index` builds a cluster index on
  the first seek. For remuxed MKV, fragments are cut only at video keyframes (≥ `REMUX_FRAGMENT_SECONDS`), because DTS is
  derived per fragment: MKV has PTS only, so `video_decode_times` assigns the fragment's sorted PTS to the
  frames in decode order minus the reorder depth (`reorder`, probed from the first GOPs at open) so DTS ≤
  PTS; at the file start the negative DTS are squeezed into [0, first positive DTS). `trun` is version 1
  (signed cts) in case a later GOP reorders deeper than probed. Audio timestamps subtract sample-accurate CodecDelay (or MP4 `elst` media_time; for WebM Opus, `CodecDelay` from `OpusHead` `pre_skip` is carried on the WebM `TrackEntry` so packet 0 stays at `0` with no priming gap), frames
  before 0 are dropped, and `audio_next` keeps fragment boundaries gapless (an overlap makes WebKit drop a
  frame). The JS side runs one loop (`run`) so `mkv_read` / `mkv_seek` never overlap: it keeps
  `aheadSeconds()` buffered ahead, `remove()`s everything older than `behindSeconds()`, and on `seeking` outside
  `canContinueFromBuffer` cancels any in-flight `mkv_read` (`mkv_cancel_read`), clears the buffer, and calls `mkv_seek`. `nudgeGap` (and `canContinueFromBuffer`) uses the intersection of `sourceBuffer` and `audioBuffer` (`playableRanges`) so playback never stalls when audio starts a few ms after a video keyframe, and records `nudgeTarget` so the resulting `seeking` event never discards an in-flight `mkv_read`.
  `MediaSource.isTypeSupported` decides the audio (and triggers `transcode: true` fallback for AV1 if needed): unsupported tracks are `disabled` in the 「音声」 menu, and
  an unplayable default track falls back to another one or to no audio with a notice. CSP `media-src` needs
  `blob:` for the MediaSource URL.
  - External FFmpeg fallback & media extensions (`src-tauri/src/ffmpeg_stream.rs`, `src-tauri/src/ffmpeg_media.rs`, commands `ffmpeg_open` / `video_metadata` / `video_subtitle_cues` / `video_thumbnail`, state `FfmpegEncoderCache`, integrated into `MkvStreams` via `VideoStream::Ffmpeg` + `StreamControl`): all gated on `settings.ffmpegPath` (zero overhead when unconfigured).
    - Fallback transcode (`ffmpeg_open`, `video_copy: false`) runs only when native `<video>` fires error code 3/4 or `MkvPlayer` fails to open/decode (guarded by `ffmpegFallbackPath`). Audio rescue / reliable track switching passes `videoCopy: true` (`-c:v copy` + AAC audio, falling back to HW/CPU H.264 if copy fails; `parse_moov_info` detects `avc1`/`avc3`/`hvc1`/`hev1`/`vp09`/`av01`). Caches working H.264 encoder per `(path, mtime, len)` (HW priority: macOS `h264_videotoolbox`, Windows `h264_nvenc`/`h264_qsv`/`h264_amf`/`h264_mf`, then `libx264`/`libopenh264`), streams fMP4 over stdout, shifts `moof`/`tfdt` after `-ss`, and uses `StreamControl::cancel()` for lock-free child kill.
    - Metadata probe (`video_metadata`, 1-shot `ffmpeg -i` per video when FFmpeg is configured): returns chapters (`VideoChapter`), audio tracks (`RemuxAudioTrack`), and text subtitle metadata (`VideoSubtitleMeta`, excluding bitmap codecs like PGS/VobSub/DVB). Used for `#vb-chapters` markers + `#vb-tip` chapter titles + 「チャプター」 submenu (`src/viewer/chapters.js`), `info/mod.rs` 「チャプター」 section, fallback audio track listing/switching, and on-demand text subtitles (`video_subtitle_cues` extracts WebVTT only when selected from 「字幕」 and caches per track in `src/viewer/subtitles.js`).
    - Seek-bar thumbnail preview (`src/viewer/video-preview.js`, `video_thumbnail`, gated on `settings.videoSeekPreview` in the Video tab): debounced 200 ms (without resetting timer on jitter within the same quantized bucket), time quantized to 1–5 s buckets, LRU cache max 40, `cacheOnly` while dragging, skipped when `window.innerHeight <= TIP_THUMB_MIN_WINDOW_HEIGHT`.
  MKV text subtitles: Chromium never exposes in-band MKV subtitles (and the macOS remux drops them), so
  `video_subtitles` (Rust, async, MKV only) returns SRT / ASS tracks with their cues. Track info and
  ContentEncoding (zlib / header stripping; encrypted tracks are skipped) come from `matroska-demuxer`, but the
  blocks are walked by our own `scan_subtitle_blocks` from the first Cluster: the crate's `next_frame` reads every
  video / audio frame, i.e. the whole file, while the scan `seek_relative`s past other tracks' blocks. ASS is
  reduced to plain text (`clean_ass_text`: override tags dropped, `\p` drawings skipped, then HTML-escaped);
  SRT keeps `<i>`/`<b>`/`<u>`. `main.js` keeps **one** `addTextTrack` track (`subtitleTextTrack`) for good —
  tracks added that way can't be removed — and swaps its cues in `selectSubtitle` (set `hidden` first: `cues`
  is null while `disabled`); each cue gets `line = SUBTITLE_LINE` (-2) so it sits one line above the video's
  bottom edge instead of on it. Subtitles start **off** on every video (the track's default flag is ignored).
  Subtitles load per `show()` (`loadSubtitles`, dropped on a stale `showToken`) and are
  cleared in `unloadVideo`. The context menu shows 「再生速度」 while `showingMedia` (both video and audio) and appends 「音声」/「字幕」/「チャプター」 (in that order) only for videos (`mediaMenuItems()`), as items with a `submenu`
  (`.ctx-submenu`, opened on hover by `openSubmenu`, placed inside `#ctxmenu` so the outside-click check still
  works); 「音声」/「字幕」/「チャプター」 are disabled when there is nothing to pick (no subtitles/chapters, < 2 audio tracks).
  Media playback rate (`src/viewer/playback.js`, `PLAYBACK_RATES` 0.25x–2.0x, `<` / `>` keys in `MEDIA_KEY_MAP` and 「再生速度」 submenu, gated on `showingMedia`) resets to `1.0x` on `loadVideo` / `unloadVideo` (preserved across `switchMkvAudio` via `defaultPlaybackRate` + `MkvPlayer` `options.playbackRate`) and is shown in `#videobar` (`#vb-rate`, clickable to reset to `1.0x`) only when non-default (`!isDefaultPlaybackRate`). Paused videos (`showingVideo`) also support `,` / `.` frame stepping (`VIDEO_KEY_MAP`, `FRAME_STEP_S = 1 / 30`, without calling `showChrome()` so the bar does not obscure the frame). Frame stepping, relative seeks (`seekBy`, including wheel / keys / MediaSession), and `#vb-seek` dragging all go through `createVideoSeeker` (`src/viewer/playback.js`), which guards `video.seeking` unconditionally (dropping `repeat` while seeking and coalescing rapid taps / drag inputs into a single follow-up seek on `seeked`) so in-flight GPU decodes are never aborted mid-GOP. `#videobar` time/seek updates run in `syncVideoProgress()` (skipping `#videobar` DOM mutations while `#chrome` is hidden, syncing on `showChrome()` / `focusin`, and diffing unchanged values) rather than mutating full bar state on every `timeupdate`.
- Audio (`AUDIO_EXTS` in `lib.rs` / `AUDIO_EXT_FILTER` in `main.js`, kept in sync by the same test;
  never listed from archives) plays through the **same `<video>` element**,
  which stays hidden while `#audio` shows the artwork and the title panel. `showingMedia`
  (video or audio) gates everything playback-related — keys, the press-to-play logic, `#videobar`,
  no zoom — while `showingVideo` / `showingAudio` pick what is displayed. Tags and artwork come from
  `audio_info` / `audio_artwork` (`lofty`, tags only, no audio properties); artwork falls back to a
  `cover` / `folder` / … image in the same folder (`COVER_STEMS`), then to `DEFAULT_ARTWORK`
  (`src/audio-artwork.svg`). In "image" mode `mediaSize()` returns the artwork size plus
  `extraWidth` / `extraHeight` — the fixed-px `#audio-art` padding and `#audio-panel`
  (`--audio-panel-h`) — which `set_aspect_lock` / `fit_window_to_image` store as
  `AspectState.extra`; `sized_to_aspect` / `dragged_area` keep the ratio on the window **minus**
  that margin (images / videos pass 0). Don't fold the margin into the ratio at the current
  window width: the ratio then depends on the previous window shape and the size drifts. `audioEnd` / `videoEnd` (`mediaEnd()`:
  `"next"` / `"repeat"` / `"stop"`; `videoEnd` replaced the old `videoLoop` toggle, migrated in
  `normalizeSettings`) — `"next"` advances on `ended` to the next entry of the same kind
  (`nextMediaIndex`; never wraps — paging stops at both ends, there is no wrap-around setting) and forces playback via `continuePlayback`. Audio is played at `AUDIO_VOLUME_GAIN` (0.5) of the
  slider value (`getVolume` / `setVolume` wrap `video.volume`; never read or write it directly for
  the user-facing volume). The volume and mute state are stored per kind (`videoVolume` / `audioVolume`,
  `videoMuted` / `audioMuted`, picked by `volumeKey()` / `muteKey()`); all are `HIDDEN_DEFAULTS` in
  `settings-defs.js` — stored in `settings.json` but not shown in the settings window, and kept by
  "Reset to defaults". `playVideo()` never mutes or lowers volume on its own. `#audio-art` has fixed-px padding (left / right / top) that `mediaSize()`
  reads via `getComputedStyle`. `layoutArtwork()` sizes `#artwork` to the drawn picture (instead
  of `object-fit` on a full box) so its `border-radius` (`--window-radius`, same as `#app`)
  rounds the picture itself.
- OS media keys & Now Playing (`src/viewer/media-session.js`, `navigator.mediaSession`): active while `showingMedia` is true (both audio and video) and cleared on images/book/`clearView()`, with no-op guards when already inactive so image browsing and secondary macOS viewer windows never touch `navigator.mediaSession`. Metadata starts with `baseName(path)` (skipped on audio→audio transitions so `loadAudioInfo` updates tags + artwork in one step without flashing blank artwork; `detectImageMime` sniffs raster MIME types and `clearArtwork()` strips broken artwork on `#artwork` `error`). Action handlers (`play`, `pause`, `stop`, `previoustrack`, `nexttrack`, `seekbackward`, `seekforward`, `seekto`) are diff-synced in `updateChrome()` so `previoustrack`/`nexttrack` are `null` at the ends; stepping via OS controls checks `confirmEl.hidden` and sets `continuePlayback = !video.paused && !video.ended`. Playback/position state updates on `play` / `playing` / `pause` / `ended` / `loadedmetadata` / `durationchange` / `seeked` / `ratechange` / `emptied` (not `timeupdate`).
- Book mode (`bookMode`, `B` / context menu; `docs/specs/book.md`) shows images two at a time in
  `#book` (`#book-left` / `#book-right`) instead of `#image`. `showingBook` = `bookMode && !showingMedia`;
  the spread is `images[index]` + `images[index + 1]` (`shownEntries()`), and `settings.bookBinding`
  (`HIDDEN_DEFAULTS`, `"left"` / `"right"`) only decides which `<img>` gets the earlier page — ← is always
  previous and → next. `step()` moves by 2 (`stepBook(±2)`), ↑ / ↓ by 1 (stops at `lastSpreadIndex()`).
  `layoutBook()` sizes `#book` in px (pages share the taller page's height, `bookSize()`); zoom / pan /
  freeze treat the whole spread as one picture via `zoomEl()` / `zoomNaturalSize()` / `mediaEl()`.
  For the window it is its own kind: `shownKind()` returns `"book"` and Rust stores it under
  `WindowKindKey::Book` (`kinds.book` in `window.json`), separate from `MediaKind`, which stays the
  list kind. `bookMode` is not saved and is cleared when a non-image list opens; deleting is disabled
  in book mode.
