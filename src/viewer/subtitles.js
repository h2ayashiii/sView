// 字幕の読み込み・表示制御
// WebView は MKV の中の字幕を出さない（macOS の MKV は字幕を詰め直さない）ので、Rust 側（video_subtitles）で
// テキスト字幕（SRT / ASS）を取り出し、自前の TextTrack に VTTCue として入れて表示する。
// addTextTrack で足したトラックは <video> から外せないので、1 本だけ作って使い回し、
// 字幕を切り替えるときは中身（cue）を入れ替える

import { trackLabel } from "./audio-tracks.js";

// 字幕を出す行（下から数える。-1 が最下行なので -2 で 1 行分上に離す）
const SUBTITLE_LINE = -2;

export function createSubtitleController({ video, invoke, isCurrentToken }) {
  let subtitleTextTrack = null;
  // 表示中の動画の字幕トラック（ネイティブ抽出済み cues または FFmpeg オンデマンド抽出対象）
  /** @type {Array<{ name: string, language: string, cues: Array<{ start: number, end: number, text: string }> | null, streamIndex?: number, path?: string }>} */
  let subtitleTracks = [];
  // 表示している字幕の番号（-1 = オフ）
  let subtitleIndex = -1;
  // 字幕を読み込んでいる最中か（右クリックメニューで「読み込み中」と出す）
  let subtitleLoading = false;
  let selectToken = 0;

  function ensureSubtitleTextTrack() {
    if (!subtitleTextTrack) subtitleTextTrack = video.addTextTrack("subtitles", "sView");
    return subtitleTextTrack;
  }

  /** @param {Array<{ start: number, end: number, text: string }>} cues */
  function applyCues(cues) {
    const track = ensureSubtitleTextTrack();
    // disabled のあいだは cues が null なので、いったん hidden にしてから空にする
    track.mode = "hidden";
    for (const cue of Array.from(track.cues ?? [])) track.removeCue(cue);
    for (const { start, end, text } of cues) {
      if (end <= start) continue;
      const cue = new VTTCue(start, end, text);
      // 既定（line: "auto"）では動画の下端に張り付くので、1 行分だけ上に離す
      // （負の値は下から数えた行。-1 が最下行）
      cue.line = SUBTITLE_LINE;
      track.addCue(cue);
    }
    track.mode = "showing";
  }

  // 字幕 n を表示する（-1 で消す）。選んだものは保存しない
  async function selectSubtitle(n) {
    const req = ++selectToken;
    subtitleIndex = n >= 0 && n < subtitleTracks.length ? n : -1;
    if (!subtitleTextTrack && subtitleIndex < 0) return;
    if (subtitleIndex < 0) {
      const track = ensureSubtitleTextTrack();
      track.mode = "hidden";
      for (const cue of Array.from(track.cues ?? [])) track.removeCue(cue);
      track.mode = "disabled";
      return;
    }
    const chosen = subtitleTracks[subtitleIndex];
    if (chosen.cues) {
      applyCues(chosen.cues);
      return;
    }
    if (chosen.streamIndex === undefined || !chosen.path) return;
    subtitleLoading = true;
    try {
      const cues = await invoke("video_subtitle_cues", {
        path: chosen.path,
        streamIndex: chosen.streamIndex,
      });
      if (req !== selectToken) return;
      chosen.cues = cues;
      if (subtitleIndex === n) applyCues(cues);
    } catch (e) {
      console.warn("字幕を抽出できませんでした", e);
      if (req === selectToken && subtitleIndex === n) {
        subtitleIndex = -1;
        if (subtitleTextTrack) {
          subtitleTextTrack.mode = "hidden";
          for (const cue of Array.from(subtitleTextTrack.cues ?? [])) {
            subtitleTextTrack.removeCue(cue);
          }
          subtitleTextTrack.mode = "disabled";
        }
      }
    } finally {
      if (req === selectToken) subtitleLoading = false;
    }
  }

  function clearSubtitles() {
    selectToken++;
    subtitleTracks = [];
    subtitleLoading = false;
    selectSubtitle(-1);
  }

  // 動画の字幕を読み込む。開いたときは常にオフ（動画で既定とされている字幕があっても出さない）
  async function loadSubtitles(path, token) {
    clearSubtitles();
    subtitleLoading = true;
    let tracks = [];
    try {
      tracks = await invoke("video_subtitles", { path });
    } catch (e) {
      // 字幕が読めなくても動画は再生できるので、知らせずに字幕なしで続ける
      console.warn("字幕を読み込めませんでした", e);
    }
    if (!isCurrentToken(token)) return; // 既に別のファイルへ移動している
    subtitleLoading = false;
    const nativeTracks = tracks.filter((t) => t.cues.length > 0);
    if (nativeTracks.length > 0) {
      subtitleTracks = nativeTracks;
    }
  }

  // FFmpeg の軽量プローブで見つかったテキスト字幕一覧を登録する（本文は選んだときだけ抽出）
  function setFfmpegSubtitleTracks(path, tracks, token) {
    if (!isCurrentToken(token)) return;
    if (subtitleTracks.length > 0 || !Array.isArray(tracks) || tracks.length === 0) return;
    subtitleTracks = tracks.map((t) => ({
      name: t.name ?? "",
      language: t.language ?? "",
      cues: null,
      streamIndex: t.index,
      path,
    }));
  }

  // 右クリックメニューの「字幕」。合わせると「オフ」と字幕トラックの一覧を出す
  function subtitleMenuItem() {
    if (subtitleLoading) return { label: "字幕（読み込み中）", disabled: true, submenu: [] };
    const items = subtitleTracks.map((t, i) => ({
      label: trackLabel(t.name, t.language, i, "字幕"),
      radio: true,
      checked: subtitleIndex === i,
      action: () => selectSubtitle(i),
    }));
    return {
      label: "字幕",
      disabled: items.length === 0,
      submenu: [
        {
          label: "オフ",
          radio: true,
          checked: subtitleIndex < 0,
          action: () => selectSubtitle(-1),
        },
        ...items,
      ],
    };
  }

  return {
    selectSubtitle,
    clearSubtitles,
    loadSubtitles,
    setFfmpegSubtitleTracks,
    subtitleMenuItem,
  };
}
