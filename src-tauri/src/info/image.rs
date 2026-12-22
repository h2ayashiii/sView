// 画像の情報: 形式・解像度（ヘッダだけを読む）、Exif（撮影機材・撮影条件・撮影日時・位置・コメント）、
// PNG テキストチャンク（tEXt / zTXt / iTXt）、JPEG コメント（COM）、XMP を軽量に読む

use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::Path;

use exif::{In, Tag, Value};
use flate2::read::ZlibDecoder;

use super::InfoSection;
use super::format::{format_size, trim_float};
use crate::media::has_ext;

/// メタ情報の 1 チャンク / セグメントから読む最大バイト数（256 KiB）
const MAX_META_CHUNK_BYTES: usize = 256 * 1024;
/// 圧縮メタ情報（zTXt / 圧縮 iTXt）の展開後最大バイト数（zip bomb 対策）
const MAX_META_DECOMPRESSED_BYTES: usize = 256 * 1024;
/// 1 項目として画面に出す最大文字数（超えた分は省略表記にする）
const MAX_META_VALUE_CHARS: usize = 32_768;
/// PNG チャンク走査の上限（壊れたファイルでの無限ループ防止）
const MAX_PNG_CHUNKS: usize = 2048;
/// JPEG セグメント走査の上限
const MAX_JPEG_SEGMENTS: usize = 512;
/// 「メタ情報」欄に積む最大項目数
const MAX_META_ROWS: usize = 64;
/// JPEG の APP1 に収まる XMP パケットの先頭識別子
const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// 画像の形式名（中身から判定する。分からなければ拡張子）
fn image_format(kind: Option<imagesize::ImageType>, path: &Path) -> Option<String> {
    use imagesize::ImageType;
    let name = match kind {
        Some(ImageType::Jpeg) => "JPEG",
        Some(ImageType::Png) => "PNG",
        Some(ImageType::Gif) => "GIF",
        Some(ImageType::Webp) => "WebP",
        Some(ImageType::Bmp) => "BMP",
        Some(ImageType::Ico) => "ICO",
        Some(ImageType::Tiff) => "TIFF",
        Some(ImageType::Heif(imagesize::Compression::Av1)) => "AVIF",
        Some(ImageType::Heif(_)) => "HEIF",
        _ if has_ext(path, &["svg"]) => "SVG",
        _ => return super::ext_upper(path),
    };
    Some(name.into())
}

/// PNG の IHDR から色の深さと色の種類を読む（「8 bit / RGBA」）
fn png_color(head: &[u8]) -> Option<String> {
    if head.len() < 26 || &head[12..16] != b"IHDR" {
        return None;
    }
    let color = match head[25] {
        0 => "グレースケール",
        2 => "RGB",
        3 => "インデックスカラー",
        4 => "グレースケール + アルファ",
        6 => "RGBA",
        _ => return None,
    };
    Some(format!("{} bit / {color}", head[24]))
}

/// 画像の欄（「画像」、Exif があれば「撮影情報」、テキストメタ情報があれば「メタ情報」）
pub(crate) fn image_sections<R: BufRead + Seek>(r: &mut R, path: &Path) -> Vec<InfoSection> {
    let mut section = InfoSection::new("画像");
    let mut head = [0u8; 64];
    let read = r
        .seek(SeekFrom::Start(0))
        .and_then(|_| r.read(&mut head))
        .unwrap_or(0);
    let kind = imagesize::image_type(&head[..read]).ok();
    section.opt("形式", image_format(kind, path));
    if r.seek(SeekFrom::Start(0)).is_ok()
        && let Ok(size) = imagesize::reader_size(&mut *r)
        && let Some(text) = format_size(size.width as u64, size.height as u64)
    {
        let mp = size.width as f64 * size.height as f64 / 1_000_000.0;
        let text = if mp >= 0.1 {
            format!("{text}（{} MP）", trim_float(mp, 1))
        } else {
            text
        };
        section.push("解像度", text);
    }
    if matches!(kind, Some(imagesize::ImageType::Png)) {
        section.opt("色", png_color(&head[..read]));
    }

    let mut sections = vec![section];
    // SVG / ICO / BMP / GIF には Exif が入らないため読み取りを省く
    let is_svg = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("svg"));
    let skip_exif = is_svg
        || matches!(
            kind,
            Some(imagesize::ImageType::Bmp | imagesize::ImageType::Gif | imagesize::ImageType::Ico)
        );
    let exif = (!skip_exif)
        .then(|| {
            r.seek(SeekFrom::Start(0)).ok().and_then(|_| {
                exif::Reader::new()
                    .continue_on_error(true)
                    .read_from_container(r)
                    .or_else(|e| e.distill_partial_result(|_| {}))
                    .ok()
            })
        })
        .flatten();
    let camera = exif.as_ref().map(exif_section);
    if let Some(ref cam) = camera
        && !cam.rows.is_empty()
    {
        sections.push(cam.clone());
    }

    // PNG テキストチャンク（tEXt / zTXt / iTXt）や JPEG の COM / XMP を軽量に読む
    let meta_pairs = match kind {
        Some(imagesize::ImageType::Png) => read_png_metadata(r),
        Some(imagesize::ImageType::Jpeg) => read_jpeg_metadata(r),
        _ => Vec::new(),
    };
    if !meta_pairs.is_empty() {
        let mut meta = InfoSection::new("メタ情報");
        for (label, value) in meta_pairs {
            if meta.rows.len() >= MAX_META_ROWS {
                break;
            }
            // 撮影情報や既存のメタ情報と完全に同じ内容なら重複して出さない
            let dup_in_camera = camera.as_ref().is_some_and(|cam| {
                cam.rows
                    .iter()
                    .any(|row| row.label == label && row.value == value)
            });
            let dup_in_meta = meta
                .rows
                .iter()
                .any(|row| row.label == label && row.value == value);
            if !dup_in_camera && !dup_in_meta {
                meta.push(&label, value);
            }
        }
        if !meta.rows.is_empty() {
            sections.push(meta);
        }
    }

    sections
}

/// Exif の文字列（前後の空白と NUL を除く）
fn exif_text(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let field = exif.get_field(tag, In::PRIMARY)?;
    let Value::Ascii(parts) = &field.value else {
        return None;
    };
    let text = parts
        .iter()
        .map(|p| {
            String::from_utf8_lossy(p)
                .trim_matches(['\0', ' '])
                .to_string()
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then_some(text)
}

fn exif_uint(exif: &exif::Exif, tag: Tag) -> Option<u32> {
    exif.get_field(tag, In::PRIMARY)?.value.get_uint(0)
}

/// Exif の数値（有理数・整数どちらでも）
fn exif_f64(exif: &exif::Exif, tag: Tag) -> Option<f64> {
    let value = &exif.get_field(tag, In::PRIMARY)?.value;
    let v = match value {
        Value::Rational(v) => v.first().filter(|r| r.denom != 0)?.to_f64(),
        Value::SRational(v) => v.first().filter(|r| r.denom != 0)?.to_f64(),
        _ => value.get_uint(0)? as f64,
    };
    v.is_finite().then_some(v)
}

/// 露出時間（「1/250 秒」「2.5 秒」）
pub(crate) fn format_exposure(seconds: f64) -> Option<String> {
    if seconds <= 0.0 {
        return None;
    }
    Some(if seconds < 1.0 {
        format!("1/{} 秒", trim_float(1.0 / seconds, 1))
    } else {
        format!("{} 秒", trim_float(seconds, 1))
    })
}

/// Exif の日時（「2024:01:02 03:04:05」）を「2024-01-02 03:04:05」にする
pub(crate) fn format_exif_datetime(text: &str, offset: Option<&str>) -> Option<String> {
    let text = text.trim();
    if text.len() < 10 || text.starts_with("0000") {
        return None;
    }
    let (date, time) = text.split_at_checked(10)?;
    if !date.is_ascii() {
        return None;
    }
    let mut out = format!("{}{}", date.replace(':', "-"), time);
    if let Some(offset) = offset.map(str::trim).filter(|o| !o.is_empty()) {
        out.push_str(&format!(" (UTC{offset})"));
    }
    Some(out)
}

/// 画像の向き（Exif Orientation）
fn orientation_name(v: u32) -> Option<&'static str> {
    Some(match v {
        1 => "標準",
        2 => "左右反転",
        3 => "180° 回転",
        4 => "上下反転",
        5 => "左右反転 + 反時計回りに 90° 回転",
        6 => "時計回りに 90° 回転",
        7 => "左右反転 + 時計回りに 90° 回転",
        8 => "反時計回りに 90° 回転",
        _ => return None,
    })
}

fn exposure_program_name(v: u32) -> Option<&'static str> {
    Some(match v {
        1 => "マニュアル",
        2 => "プログラム",
        3 => "絞り優先",
        4 => "シャッター優先",
        5 => "クリエイティブ",
        6 => "アクション",
        7 => "ポートレート",
        8 => "風景",
        _ => return None,
    })
}

/// GPS の緯度・経度（度分秒の 3 つの有理数と、N / S / E / W）を 10 進の度にする
fn gps_degrees(exif: &exif::Exif, tag: Tag, ref_tag: Tag) -> Option<f64> {
    let Value::Rational(parts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    if parts.len() < 3 || parts.iter().take(3).any(|p| p.denom == 0) {
        return None;
    }
    let deg = parts[0].to_f64() + parts[1].to_f64() / 60.0 + parts[2].to_f64() / 3600.0;
    let negative = matches!(exif_text(exif, ref_tag).as_deref(), Some("S" | "W"));
    Some(if negative { -deg } else { deg })
}

/// 「撮影情報」の欄
fn exif_section(exif: &exif::Exif) -> InfoSection {
    let mut s = InfoSection::new("撮影情報");
    s.opt("メーカー", exif_text(exif, Tag::Make));
    s.opt("機種", exif_text(exif, Tag::Model));
    s.opt("レンズ", exif_text(exif, Tag::LensModel));
    let taken = exif_text(exif, Tag::DateTimeOriginal).or_else(|| exif_text(exif, Tag::DateTime));
    let offset = exif_text(exif, Tag::OffsetTimeOriginal);
    s.opt(
        "撮影日時",
        taken.and_then(|t| format_exif_datetime(&t, offset.as_deref())),
    );
    s.opt(
        "露出時間",
        exif_f64(exif, Tag::ExposureTime).and_then(format_exposure),
    );
    s.opt(
        "F 値",
        exif_f64(exif, Tag::FNumber)
            .filter(|f| *f > 0.0)
            .map(|f| format!("f/{}", trim_float(f, 1))),
    );
    s.opt(
        "ISO 感度",
        exif_uint(exif, Tag::PhotographicSensitivity)
            .filter(|v| *v > 0)
            .map(|v| v.to_string()),
    );
    if let Some(focal) = exif_f64(exif, Tag::FocalLength).filter(|f| *f > 0.0) {
        let mut text = format!("{} mm", trim_float(focal, 1));
        if let Some(full) = exif_uint(exif, Tag::FocalLengthIn35mmFilm).filter(|v| *v > 0)
            && (full as f64 - focal).abs() >= 1.0
        {
            text.push_str(&format!("（35mm 換算 {full} mm）"));
        }
        s.push("焦点距離", text);
    }
    s.opt(
        "露出補正",
        exif_f64(exif, Tag::ExposureBiasValue).map(|v| {
            if v.abs() < 0.005 {
                "0 EV".to_string()
            } else {
                format!("{}{} EV", if v > 0.0 { "+" } else { "" }, trim_float(v, 2))
            }
        }),
    );
    s.opt(
        "露出プログラム",
        exif_uint(exif, Tag::ExposureProgram).and_then(exposure_program_name),
    );
    s.opt(
        "フラッシュ",
        exif_uint(exif, Tag::Flash).map(|v| if v & 1 != 0 { "発光" } else { "非発光" }),
    );
    s.opt(
        "ホワイトバランス",
        exif_uint(exif, Tag::WhiteBalance).and_then(|v| match v {
            0 => Some("オート"),
            1 => Some("マニュアル"),
            _ => None,
        }),
    );
    s.opt(
        "向き",
        exif_uint(exif, Tag::Orientation).and_then(orientation_name),
    );
    if let (Some(lat), Some(lon)) = (
        gps_degrees(exif, Tag::GPSLatitude, Tag::GPSLatitudeRef),
        gps_degrees(exif, Tag::GPSLongitude, Tag::GPSLongitudeRef),
    ) {
        s.push("位置", format!("{lat:.6}, {lon:.6}"));
    }
    if let Some(alt) = exif_f64(exif, Tag::GPSAltitude) {
        let below = exif_uint(exif, Tag::GPSAltitudeRef) == Some(1);
        s.push(
            "高度",
            format!("{} m", trim_float(if below { -alt } else { alt }, 1)),
        );
    }
    s.opt("ソフトウェア", exif_text(exif, Tag::Software));
    s.opt("説明", exif_text(exif, Tag::ImageDescription));
    if let Some(comment) = exif_user_comment(exif)
        && s.get("説明") != Some(comment.as_str())
    {
        s.push("コメント", comment);
    }
    s.opt("作者", exif_text(exif, Tag::Artist));
    s.opt("著作権", exif_text(exif, Tag::Copyright));
    s
}

/// メタ情報の文字列を整形する（改行統一・制御文字除去・長すぎる場合は省略）
fn clean_meta_text(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len().min(MAX_META_VALUE_CHARS));
    let mut chars = raw.chars().peekable();
    let mut count = 0usize;
    let mut truncated = false;
    while let Some(c) = chars.next() {
        let ch = match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                '\n'
            }
            '\n' | '\t' => c,
            c if c.is_control() => continue,
            _ => c,
        };
        if count >= MAX_META_VALUE_CHARS {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        return None;
    }
    if truncated {
        Some(format!("{trimmed}\n…（長いため一部を省略）"))
    } else {
        Some(trimmed.to_string())
    }
}

/// UTF-8 として妥当なら UTF-8、そうでなければ ISO-8859-1（Latin-1）として読む
fn decode_utf8_or_latin1(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// UTF-16 バイト列を文字列にする（BOM が無ければ NUL バイトの偏りと既定エンディアンから判定）
fn decode_utf16(bytes: &[u8], default_le: bool) -> String {
    let (little_endian, payload) = if bytes.starts_with(&[0xFF, 0xFE]) {
        (true, &bytes[2..])
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (false, &bytes[2..])
    } else {
        // 先頭付近の ASCII 文字の NUL バイト位置から BE / LE を推定する
        let sample = &bytes[..bytes.len().min(64) & !1];
        let mut even_zeros = 0usize;
        let mut odd_zeros = 0usize;
        for pair in sample.as_chunks::<2>().0 {
            if pair[0] == 0 && pair[1] != 0 {
                even_zeros += 1;
            } else if pair[1] == 0 && pair[0] != 0 {
                odd_zeros += 1;
            }
        }
        let le = if even_zeros != odd_zeros {
            odd_zeros > even_zeros
        } else {
            default_le
        };
        (le, bytes)
    };
    let units: Vec<u16> = payload
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| {
            if little_endian {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            }
        })
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Exif の UserComment タグ（画像生成パラメータやメモがよく入る）を読む
fn exif_user_comment(exif: &exif::Exif) -> Option<String> {
    let field = exif.get_field(Tag::UserComment, In::PRIMARY)?;
    let raw = match &field.value {
        Value::Undefined(bytes, _) => {
            let bytes = &bytes[..bytes.len().min(MAX_META_CHUNK_BYTES)];
            if let Some(rest) = bytes.strip_prefix(b"ASCII\0\0\0") {
                decode_utf8_or_latin1(rest)
            } else if let Some(rest) = bytes.strip_prefix(b"UNICODE\0") {
                decode_utf16(rest, exif.little_endian())
            } else if let Some(rest) = bytes.strip_prefix(b"\0\0\0\0\0\0\0\0") {
                match std::str::from_utf8(rest) {
                    Ok(s) => s.to_string(),
                    Err(_) => decode_utf16(rest, exif.little_endian()),
                }
            } else if bytes.starts_with(b"JIS\0\0\0\0\0") {
                return None;
            } else {
                decode_utf8_or_latin1(bytes)
            }
        }
        Value::Ascii(parts) => parts
            .iter()
            .map(|p| decode_utf8_or_latin1(&p[..p.len().min(MAX_META_CHUNK_BYTES)]))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    clean_meta_text(&raw)
}

/// zlib 圧縮されたメタ情報を上限バイト数まで展開する（zip bomb 対策）
fn decompress_zlib_bounded(data: &[u8]) -> Option<Vec<u8>> {
    let mut decoder = ZlibDecoder::new(data).take((MAX_META_DECOMPRESSED_BYTES + 1) as u64);
    let mut out = Vec::new();
    if decoder.read_to_end(&mut out).is_err() && out.is_empty() {
        return None;
    }
    if out.len() > MAX_META_DECOMPRESSED_BYTES {
        out.truncate(MAX_META_DECOMPRESSED_BYTES);
    }
    Some(out)
}

/// PNG のテキストチャンク（tEXt / zTXt / iTXt）を読む。
/// IDAT などの画像本体や不要チャンクはシークで飛ばし、IEND まで軽量に走査する
fn read_png_metadata<R: BufRead + Seek>(r: &mut R) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut sig = [0u8; 8];
    if r.seek(SeekFrom::Start(0)).is_err() || r.read_exact(&mut sig).is_err() {
        return out;
    }
    if &sig != b"\x89PNG\r\n\x1a\n" {
        return out;
    }

    let mut header = [0u8; 8];
    for _ in 0..MAX_PNG_CHUNKS {
        if out.len() >= MAX_META_ROWS || r.read_exact(&mut header).is_err() {
            break;
        }
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = &header[4..8];
        if kind == b"IEND" {
            break;
        }

        let is_text = matches!(kind, b"tEXt" | b"zTXt" | b"iTXt");
        if is_text && len > 0 && len <= MAX_META_CHUNK_BYTES {
            let mut data = vec![0u8; len];
            if r.read_exact(&mut data).is_err() {
                break;
            }
            // CRC（4 バイト）を飛ばす（seek すると BufReader のバッファが破棄される）
            if r.read_exact(&mut [0u8; 4]).is_err() {
                break;
            }
            if let Some((keyword, text)) = parse_png_text_chunk(kind, &data) {
                push_png_text_entry(&mut out, &keyword, &text);
            }
        } else {
            // 画像本体（IDAT）や巨大なチャンクは中身を読まずに飛ばす
            let skip = i64::from(u32::from_be_bytes([
                header[0], header[1], header[2], header[3],
            ])) + 4;
            if r.seek(SeekFrom::Current(skip)).is_err() {
                break;
            }
        }
    }
    out
}

/// PNG の tEXt / zTXt / iTXt チャンク本体を (キーワード, テキスト) に分解する
fn parse_png_text_chunk(kind: &[u8], data: &[u8]) -> Option<(String, String)> {
    let nul = data.iter().position(|&b| b == 0)?;
    let keyword = decode_utf8_or_latin1(&data[..nul]).trim().to_string();
    if keyword.is_empty() {
        return None;
    }
    let rest = &data[nul + 1..];
    let text = match kind {
        b"tEXt" => decode_utf8_or_latin1(rest),
        b"zTXt" => {
            // 圧縮方式 0（zlib/deflate）のみ対応
            let (&method, compressed) = rest.split_first()?;
            if method != 0 {
                return None;
            }
            let inflated = decompress_zlib_bounded(compressed)?;
            decode_utf8_or_latin1(&inflated)
        }
        b"iTXt" => {
            if rest.len() < 2 {
                return None;
            }
            let comp_flag = rest[0];
            let comp_method = rest[1];
            let after_flags = &rest[2..];
            // 言語タグ\0 翻訳キーワード\0 本文
            let lang_end = after_flags.iter().position(|&b| b == 0)?;
            let after_lang = &after_flags[lang_end + 1..];
            let trans_end = after_lang.iter().position(|&b| b == 0)?;
            let body = &after_lang[trans_end + 1..];
            if comp_flag == 1 {
                if comp_method != 0 {
                    return None;
                }
                let inflated = decompress_zlib_bounded(body)?;
                String::from_utf8_lossy(&inflated).into_owned()
            } else {
                String::from_utf8_lossy(body).into_owned()
            }
        }
        _ => return None,
    };
    Some((keyword, text))
}

fn push_png_text_entry(out: &mut Vec<(String, String)>, keyword: &str, text: &str) {
    // ImageMagick 等が埋め込む生のバイナリダンプはノイズになるため省く
    if keyword
        .to_ascii_lowercase()
        .starts_with("raw profile type ")
    {
        return;
    }
    // PNG に埋め込まれた XMP は生 XML ではなく主要項目だけを抜き出す
    if keyword == "XML:com.adobe.xmp" {
        out.extend(parse_xmp_fields(text));
        return;
    }
    if let Some(clean) = clean_meta_text(text) {
        out.push((keyword.to_string(), clean));
    }
}

/// JPEG の COM セグメント（コメント）と APP1 内の XMP パケットを軽量に読む。
/// SOS（画像本体開始）に着いたら即終了するため画像本体は一切読まない
fn read_jpeg_metadata<R: BufRead + Seek>(r: &mut R) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut soi = [0u8; 2];
    if r.seek(SeekFrom::Start(0)).is_err() || r.read_exact(&mut soi).is_err() {
        return out;
    }
    if soi != [0xFF, 0xD8] {
        return out;
    }

    let mut byte = [0u8; 1];
    for _ in 0..MAX_JPEG_SEGMENTS {
        if out.len() >= MAX_META_ROWS {
            break;
        }
        // セグメント境界は必ず 0xFF（マーカー開始）。そうでなければ壊れたファイルとみなす
        if r.read_exact(&mut byte).is_err() || byte[0] != 0xFF {
            break;
        }
        // 連続する 0xFF パディングを読み飛ばしてマーカー種別を得る（上限付き）
        let mut marker = 0xFF;
        for _ in 0..256 {
            if r.read_exact(&mut byte).is_err() {
                return out;
            }
            if byte[0] != 0xFF {
                marker = byte[0];
                break;
            }
        }
        if marker == 0xFF {
            break;
        }
        // EOI（終了）または SOS（画像データ開始）で打ち切り
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        // 長さフィールドを持たないマーカー
        if matches!(marker, 0x00 | 0x01 | 0xD0..=0xD8) {
            continue;
        }

        let mut len_buf = [0u8; 2];
        if r.read_exact(&mut len_buf).is_err() {
            break;
        }
        let seg_len = u16::from_be_bytes(len_buf) as usize;
        if seg_len < 2 {
            break;
        }
        let payload_len = seg_len - 2;

        if marker == 0xFE && payload_len > 0 && payload_len <= MAX_META_CHUNK_BYTES {
            let mut data = vec![0u8; payload_len];
            if r.read_exact(&mut data).is_err() {
                break;
            }
            let text = decode_utf8_or_latin1(&data);
            if let Some(clean) = clean_meta_text(&text) {
                out.push(("コメント".to_string(), clean));
            }
        } else if marker == 0xE1
            && payload_len > XMP_HEADER.len()
            && payload_len <= MAX_META_CHUNK_BYTES
        {
            let mut prefix = [0u8; 29];
            if r.read_exact(&mut prefix).is_err() {
                break;
            }
            let remaining = payload_len - prefix.len();
            if prefix.as_slice() == XMP_HEADER {
                let mut data = vec![0u8; remaining];
                if r.read_exact(&mut data).is_err() {
                    break;
                }
                let xml = String::from_utf8_lossy(&data);
                out.extend(parse_xmp_fields(&xml));
            } else if r.seek(SeekFrom::Current(remaining as i64)).is_err() {
                break;
            }
        } else if r.seek(SeekFrom::Current(payload_len as i64)).is_err() {
            break;
        }
    }
    out
}

/// XMP（XML）から代表的な項目だけを軽量に抜き出す（外部 XML クレートは使わない）
fn parse_xmp_fields(xml: &str) -> Vec<(String, String)> {
    const FIELDS: &[(&str, &str)] = &[
        ("dc:title", "タイトル"),
        ("dc:description", "説明"),
        ("dc:creator", "作者"),
        ("dc:subject", "キーワード"),
        ("dc:rights", "著作権"),
        ("xmp:CreatorTool", "作成ツール"),
        ("xmp:Rating", "評価"),
        ("xmp:Label", "ラベル"),
    ];
    let mut out = Vec::new();
    for &(tag, label) in FIELDS {
        let Some(raw) = xmp_extract_field(xml, tag) else {
            continue;
        };
        if let Some(clean) = clean_meta_text(&raw) {
            out.push((label.to_string(), clean));
        }
    }
    out
}

/// XMP 内の要素 `<tag>...</tag>` または属性 `tag="..."` から値を取り出す
fn xmp_extract_field(xml: &str, tag: &str) -> Option<String> {
    // 1. 要素形式: <dc:title>...</dc:title>
    let open = format!("<{tag}");
    if let Some(start) = xml.find(&open) {
        let after_name = &xml[start + open.len()..];
        let next = after_name.as_bytes().first().copied();
        if matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n'))
            && let Some(gt) = after_name.find('>')
        {
            let content_start = &after_name[gt + 1..];
            let close = format!("</{tag}>");
            if let Some(end) = content_start.find(&close) {
                let inner = &content_start[..end];
                // <rdf:li ...> 要素が複数ある場合（dc:subject / dc:creator / dc:title 等）
                let items = xmp_extract_rdf_list(inner);
                if !items.is_empty() {
                    return Some(items.join(", "));
                }
                if !inner.contains('<') {
                    return Some(unescape_xml(inner));
                }
            }
        }
    }

    // 2. 属性形式: xmp:CreatorTool="..."
    let attr = format!("{tag}=\"");
    if let Some(start) = xml.find(&attr) {
        let val_start = &xml[start + attr.len()..];
        if let Some(end) = val_start.find('"') {
            return Some(unescape_xml(&val_start[..end]));
        }
    }
    None
}

/// `<rdf:li ...>値</rdf:li>` を順に抜き出す
fn xmp_extract_rdf_list(inner: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut rest = inner;
    while let Some(pos) = rest.find("<rdf:li") {
        let after = &rest[pos + "<rdf:li".len()..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let body = &after[gt + 1..];
        let Some(end) = body.find("</rdf:li>") else {
            break;
        };
        let text = unescape_xml(&body[..end]);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            items.push(trimmed.to_string());
        }
        rest = &body[end + "</rdf:li>".len()..];
    }
    items
}

/// XML の基本エンティティと数値文字参照を戻す
fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';')
            && semi <= 12
        {
            let entity = &after[..semi];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    if let Some(hex) = entity
                        .strip_prefix("#x")
                        .or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
                    } else if let Some(dec) = entity.strip_prefix('#') {
                        dec.parse::<u32>().ok().and_then(char::from_u32)
                    } else {
                        None
                    }
                }
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}
