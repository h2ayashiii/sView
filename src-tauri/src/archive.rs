use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::State;
use tauri::ipc::Response;
use zip::ZipArchive;

use crate::media::{ImageList, MAX_DEPTH, MAX_ENTRY_BYTES, MediaKind, is_image, natural_cmp};

use std::collections::VecDeque;
use std::sync::Arc;

/// 同時に開いておく書庫キャッシュの上限
const MAX_CACHED_ARCHIVES: usize = 4;

/// 直近に開いた書庫のハンドルを最大 MAX_CACHED_ARCHIVES 件保持する。
/// 各書庫は個別の Mutex で守るため、展開中に別ウィンドウの書庫アクセスを止めない
pub(crate) struct OpenArchive {
    path: PathBuf,
    /// (更新日時, サイズ) — 書庫が差し替えられていたら開き直すための目印
    stamp: (Option<std::time::SystemTime>, u64),
    zip: ZipArchive<BufReader<File>>,
}

type ArchiveEntry = Arc<Mutex<OpenArchive>>;

pub(crate) struct ArchiveCache(pub(crate) Mutex<VecDeque<ArchiveEntry>>);

impl ArchiveCache {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }
}

/// 書庫を開いてキャッシュしたうえで `f` を適用する。
/// 同じ書庫を続けて読む場合はファイルを開き直さない。
pub(crate) fn with_archive<T>(
    path: &Path,
    cache: &ArchiveCache,
    f: impl FnOnce(&mut ZipArchive<BufReader<File>>) -> Result<T, String>,
) -> Result<T, String> {
    let meta = fs::metadata(path).map_err(|e| format!("書庫を開けません: {e}"))?;
    let stamp = (meta.modified().ok(), meta.len());

    let existing = {
        let mut entries = cache
            .0
            .lock()
            .map_err(|_| "書庫キャッシュを取得できません".to_string())?;
        if let Some(pos) = entries.iter().position(|entry| {
            entry
                .try_lock()
                .is_ok_and(|a| a.path == path && a.stamp == stamp)
        }) {
            let entry = entries.remove(pos).expect("position in range");
            entries.push_back(entry.clone());
            Some(entry)
        } else {
            None
        }
    };

    if let Some(entry) = existing {
        let mut guard = entry
            .lock()
            .map_err(|_| "書庫キャッシュを取得できません".to_string())?;
        if guard.path == path && guard.stamp == stamp {
            return f(&mut guard.zip);
        }
    }

    // 開く処理とセントラルディレクトリの読み取りは全体ロックの外で行う
    let file = File::open(path).map_err(|e| format!("書庫を開けません: {e}"))?;
    let zip =
        ZipArchive::new(BufReader::new(file)).map_err(|e| format!("書庫を読めません: {e}"))?;
    let entry = Arc::new(Mutex::new(OpenArchive {
        path: path.to_path_buf(),
        stamp,
        zip,
    }));
    {
        let mut entries = cache
            .0
            .lock()
            .map_err(|_| "書庫キャッシュを取得できません".to_string())?;
        entries.retain(|e| e.try_lock().is_ok_and(|a| a.path != path));
        entries.push_back(entry.clone());
        while entries.len() > MAX_CACHED_ARCHIVES {
            entries.pop_front();
        }
    }
    let mut guard = entry
        .lock()
        .map_err(|_| "書庫キャッシュを取得できません".to_string())?;
    f(&mut guard.zip)
}

/// 展開時の初期確保サイズの上限（ヘッダの申告サイズをそのまま確保して巨大メモリを掴まない）
const INITIAL_CAPACITY_CAP: usize = 16 * 1024 * 1024;

/// 書庫エントリを実バイト数の上限 `max_bytes` まで安全に読み込む。
/// ZIP ヘッダの展開サイズは偽装できるため、`take(max_bytes + 1)` で実際の展開量も制限する
pub(crate) fn read_zip_bounded(
    reader: impl Read,
    declared_size: u64,
    entry: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    if declared_size > max_bytes {
        return Err(format!("ファイルが大きすぎます ({entry})"));
    }
    let cap = usize::try_from(declared_size)
        .unwrap_or(INITIAL_CAPACITY_CAP)
        .min(INITIAL_CAPACITY_CAP);
    let mut buf = Vec::with_capacity(cap);
    reader
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("書庫内のファイルを読めません ({entry}): {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("ファイルが大きすぎます ({entry})"));
    }
    Ok(buf)
}

/// 全エントリが共有する先頭フォルダを返す（末尾に "/" を含む）。
/// 圧縮ソフトが余計に一層挟んだ場合、その一層をここで吸収して
/// 表示名を「書庫直下に画像が並んでいる」ように見せる
pub(crate) fn common_dir_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else {
        return String::new();
    };
    let mut prefix = match first.rfind('/') {
        Some(i) => &first[..=i],
        None => return String::new(),
    };
    for name in &names[1..] {
        // 候補が合わなければ 1 階層ずつ短くする
        while !prefix.is_empty() && !name.starts_with(prefix) {
            let without_slash = &prefix[..prefix.len() - 1];
            prefix = match without_slash.rfind('/') {
                Some(i) => &prefix[..=i],
                None => "",
            };
        }
        if prefix.is_empty() {
            break;
        }
    }
    prefix.to_owned()
}

/// 書庫内のエントリが何層目にあるか（書庫の直下が 1）
pub(crate) fn entry_depth(name: &str) -> usize {
    name.split('/').filter(|c| !c.is_empty()).count()
}

/// 書庫内の画像エントリ名を自然順で返す（MAX_DEPTH 層目まで）。
/// 書庫の中は画像しか読まないので、種類は常に画像になる
pub(crate) fn list_archive_images(path: &Path, cache: &ArchiveCache) -> Result<ImageList, String> {
    let mut names = with_archive(path, cache, |zip| {
        Ok(zip
            .file_names()
            .filter(|n| !n.ends_with('/') && entry_depth(n) <= MAX_DEPTH && is_image(Path::new(n)))
            .map(str::to_owned)
            .collect::<Vec<String>>())
    })?;
    if names.is_empty() {
        return Err(format!(
            "書庫に画像が見つかりません: {}",
            path.to_string_lossy()
        ));
    }
    names.sort_by(|x, y| natural_cmp(x, y));
    let prefix = common_dir_prefix(&names);
    Ok(ImageList {
        images: names,
        index: 0,
        archive: Some(path.to_string_lossy().into_owned()),
        dir: None,
        prefix,
        kind: Some(MediaKind::Image),
        depth: MAX_DEPTH,
    })
}

/// 書庫内の 1 エントリだけを展開して返す
pub(crate) fn read_archive_entry(
    path: &Path,
    entry: &str,
    cache: &ArchiveCache,
) -> Result<Vec<u8>, String> {
    if !is_image(Path::new(entry)) {
        return Err(format!("対応していないファイル形式です: {entry}"));
    }
    with_archive(path, cache, |zip| {
        let file = zip
            .by_name(entry)
            .map_err(|e| format!("書庫内のファイルを開けません ({entry}): {e}"))?;
        let size = file.size();
        read_zip_bounded(file, size, entry, MAX_ENTRY_BYTES)
    })
}

/// 書庫内の画像 1 枚をバイト列のまま返す（IPC の raw payload で転送）
/// 重い処理（フォルダ・書庫・タグの読み込み）なので async にして、メインスレッド
/// （ウィンドウの描画・移動・入力）を止めないようにする
#[tauri::command(async)]
pub(crate) fn read_archive_image(
    archive: String,
    entry: String,
    cache: State<ArchiveCache>,
) -> Result<Response, String> {
    read_archive_entry(Path::new(&archive), &entry, &cache).map(Response::new)
}
