use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

use tauri::{LogicalSize, PhysicalPosition, PhysicalSize};

use crate::archive::*;
use crate::assoc::*;
use crate::audio::*;
use crate::listing::*;
use crate::logging::*;
use crate::media::*;
use crate::mkv::*;
use crate::settings::*;
use crate::state::*;
use crate::watcher::*;
use crate::window::*;

#[test]
fn association_exts_are_validated_and_normalized() {
    assert_eq!(
        normalize_association_exts(&[".JPG".into(), "png".into(), "jpg".into()]).unwrap(),
        vec!["jpg", "png"]
    );
    // 動画・音楽も関連付けられる
    assert_eq!(
        normalize_association_exts(&["MP4".into(), "flac".into()]).unwrap(),
        vec!["mp4", "flac"]
    );
    // 書庫は関連付けの対象にしない
    assert!(normalize_association_exts(&["zip".into()]).is_err());
    assert!(normalize_association_exts(&["cbz".into()]).is_err());
    assert!(normalize_association_exts(&["exe".into()]).is_err());
    // HEIC / HEIF は macOS のみ対象
    if cfg!(target_os = "macos") {
        assert_eq!(
            normalize_association_exts(&[".HEIC".into(), "heif".into()]).unwrap(),
            vec!["heic", "heif"]
        );
    } else {
        assert!(normalize_association_exts(&["heic".into()]).is_err());
        assert!(normalize_association_exts(&["heif".into()]).is_err());
    }
}

#[test]
fn clamp_to_area_keeps_window_inside_the_area() {
    let area = Area {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1040.0,
    };
    // 収まっていればそのまま
    assert_eq!(
        clamp_to_area(100.0, 100.0, 800.0, 600.0, &area),
        (100.0, 100.0)
    );
    // 右下にはみ出す → 右端・下端に寄せる
    assert_eq!(
        clamp_to_area(1500.0, 800.0, 800.0, 600.0, &area),
        (1120.0, 440.0)
    );
    // 左上にはみ出す
    assert_eq!(clamp_to_area(-50.0, -20.0, 800.0, 600.0, &area), (0.0, 0.0));
    // 領域より大きいときは左上を優先する
    assert_eq!(
        clamp_to_area(100.0, 100.0, 2500.0, 600.0, &area),
        (0.0, 100.0)
    );
}

#[test]
fn window_state_reads_old_files_and_keeps_kinds() {
    // 種類ごとの分が無い古い window.json もそのまま読める
    let old: WindowState =
        serde_json::from_str(r#"{"width":800,"height":600,"x":10,"y":20}"#).unwrap();
    assert_eq!(old.width, Some(800.0));
    assert!(old.kinds.is_empty());
    // 種類ごとの分が無ければ書き出しにも出さない
    assert!(!serde_json::to_string(&old).unwrap().contains("kinds"));

    let mut state = old.clone();
    let mut video = WindowState::default();
    copy_geometry(
        &mut video,
        &WindowState {
            width: Some(1280.0),
            height: Some(720.0),
            ..WindowState::default()
        },
    );
    state
        .kinds
        .insert(kind_key(WindowKindKey::Video).to_string(), video);
    let text = serde_json::to_string(&state).unwrap();
    let read: WindowState = serde_json::from_str(&text).unwrap();
    assert_eq!(read.kinds["video"].width, Some(1280.0));
    assert_eq!(read.kinds["video"].x, None);
    assert_eq!(read.x, Some(10.0));
}

#[test]
fn saved_position_follows_each_os_coordinates() {
    // 倍率 1.5 のディスプレイで論理 (1000, 200) に置いていたウィンドウ
    let state = WindowState {
        x: Some(1000.0),
        y: Some(200.0),
        scale: Some(1.5),
        ..WindowState::default()
    };
    // Windows（物理ピクセルが通しの座標）は記録したときの倍率で物理ピクセルへ戻す。
    // 今のウィンドウの倍率（1.0）で直すと別のディスプレイの位置になってしまう
    assert_eq!(saved_position(&state, 1.0, true), Some((1500.0, 300.0)));
    // macOS（ポイントが通しの座標）は論理ピクセルのまま
    assert_eq!(saved_position(&state, 1.0, false), Some((1000.0, 200.0)));
    // 倍率の無い古いファイルは今の倍率で読む（これまでと同じ）
    let old = WindowState {
        scale: None,
        ..state.clone()
    };
    assert_eq!(saved_position(&old, 2.0, true), Some((2000.0, 400.0)));
    // 位置が無ければ戻さない
    assert_eq!(saved_position(&WindowState::default(), 1.0, true), None);

    // 画面上の位置の座標から、ウィンドウの物理ピクセルへ
    assert_eq!(
        desktop_to_physical((1500.0, 300.0), 1.5, true),
        PhysicalPosition::new(1500, 300)
    );
    assert_eq!(
        desktop_to_physical((1000.0, 200.0), 2.0, false),
        PhysicalPosition::new(2000, 400)
    );
}

#[test]
fn copy_geometry_keeps_position_and_scale_together() {
    let mut state = WindowState {
        x: Some(10.0),
        y: Some(20.0),
        scale: Some(2.0),
        ..WindowState::default()
    };
    // 位置の取れなかった分は、前の位置と倍率を組のまま残す
    copy_geometry(
        &mut state,
        &WindowState {
            width: Some(800.0),
            height: Some(600.0),
            scale: Some(1.0),
            ..WindowState::default()
        },
    );
    assert_eq!(
        (state.x, state.y, state.scale),
        (Some(10.0), Some(20.0), Some(2.0))
    );
    assert_eq!(state.width, Some(800.0));
    copy_geometry(
        &mut state,
        &WindowState {
            x: Some(30.0),
            y: Some(40.0),
            scale: Some(1.25),
            ..WindowState::default()
        },
    );
    assert_eq!(
        (state.x, state.y, state.scale),
        (Some(30.0), Some(40.0), Some(1.25))
    );
}

#[test]
fn window_kind_key_includes_book_mode() {
    // フロントエンドは種類を小文字の文字列で渡す。本モードは画像とは別の枠で覚える
    for (text, key) in [
        ("image", WindowKindKey::Image),
        ("video", WindowKindKey::Video),
        ("audio", WindowKindKey::Audio),
        ("book", WindowKindKey::Book),
    ] {
        let parsed: WindowKindKey = serde_json::from_str(&format!("\"{text}\"")).unwrap();
        assert_eq!(parsed, key);
        assert_eq!(kind_key(key), text);
    }
}

fn sized(width: f64, height: f64, x: f64, y: f64) -> WindowState {
    WindowState {
        width: Some(width),
        height: Some(height),
        x: Some(x),
        y: Some(y),
        scale: Some(1.0),
        ..WindowState::default()
    }
}

#[test]
fn kind_target_uses_only_that_kinds_record() {
    // 最後に閉じたのは動画（横長）。画像の分は別に覚えている
    let mut saved = sized(1280.0, 720.0, 100.0, 100.0);
    saved
        .kinds
        .insert("video".into(), sized(1280.0, 720.0, 100.0, 100.0));
    saved
        .kinds
        .insert("image".into(), sized(600.0, 800.0, 300.0, 50.0));
    for first in [true, false] {
        assert_eq!(
            kind_target(&saved, WindowKindKey::Image, first),
            KindTarget::Record(sized(600.0, 800.0, 300.0, 50.0))
        );
    }
    // 覚えていない種類は、ほかの種類（動画）の大きさ・形を引き継がず既定の大きさにする
    for kind in [WindowKindKey::Audio, WindowKindKey::Book] {
        assert_eq!(kind_target(&saved, kind, true), KindTarget::Default);
        assert_eq!(kind_target(&saved, kind, false), KindTarget::Default);
    }
}

#[test]
fn kind_target_adopts_old_files_only_for_the_first_kind() {
    // 種類ごとの分が無い古い window.json。最初の種類だけは前回の姿を引き継ぐ
    let old = sized(1280.0, 720.0, 100.0, 100.0);
    assert_eq!(
        kind_target(&old, WindowKindKey::Image, true),
        KindTarget::Adopt
    );
    // 2 つ目の種類からは引き継がない（最初の種類の姿をそのまま使い回さない）
    assert_eq!(
        kind_target(&old, WindowKindKey::Video, false),
        KindTarget::Default
    );
    // 大きさの無い分は使えないので、既定の大きさにする
    let mut broken = old.clone();
    broken.kinds.insert(
        "image".into(),
        WindowState {
            x: Some(10.0),
            y: Some(10.0),
            ..WindowState::default()
        },
    );
    assert_eq!(
        kind_target(&broken, WindowKindKey::Image, true),
        KindTarget::Default
    );
}

#[test]
fn kind_target_record_does_not_carry_nested_state() {
    let mut record = sized(800.0, 600.0, 0.0, 0.0);
    record
        .kinds
        .insert("video".into(), sized(1.0, 1.0, 0.0, 0.0));
    let mut saved = WindowState::default();
    saved.kinds.insert("image".into(), record);
    let KindTarget::Record(target) = kind_target(&saved, WindowKindKey::Image, false) else {
        panic!("画像の分を使うはず");
    };
    assert!(target.kinds.is_empty());
    assert_eq!((target.width, target.height), (Some(800.0), Some(600.0)));
}

#[test]
fn window_state_keeps_the_fit_area_of_each_kind() {
    // 縦長の画像で画面に収めたため、ウィンドウは広さより小さい
    let mut record = sized(540.0, 960.0, 10.0, 20.0);
    record.area = Some(1280.0 * 720.0);
    let mut state = WindowState::default();
    state.store(WindowSlot::Kind(WindowKindKey::Image), &record);
    let text = serde_json::to_string(&state).unwrap();
    let read: WindowState = serde_json::from_str(&text).unwrap();
    let KindTarget::Record(target) = kind_target(&read, WindowKindKey::Image, false) else {
        panic!("画像の分を使うはず");
    };
    // 広さは大きさから求め直さず、覚えていた値で戻す
    assert_eq!(target.fit_area(), 1280.0 * 720.0);
    // 広さの無い古い記録は大きさから求める
    assert_eq!(sized(800.0, 600.0, 0.0, 0.0).fit_area(), 800.0 * 600.0);
    // 「自由に変更」の枠（最上位）には広さを書かない
    state.store(WindowSlot::Free, &record);
    assert_eq!(state.area, None);
    assert!(
        !serde_json::to_string(&WindowState::default())
            .unwrap()
            .contains("area")
    );
    // 以前の「最後に使った種類」（kind）が残っていても読める
    let old: WindowState =
        serde_json::from_str(r#"{"width":800,"height":600,"kind":"video"}"#).unwrap();
    assert_eq!(old.width, Some(800.0));
}

#[test]
fn kind_state_targets_one_slot_when_free() {
    let mut state = KindState::default();
    // 何も表示していない（ファイルを指定せずに起動しただけの）ウィンドウはどの枠でもない
    assert_eq!(state.target(), None);
    assert!(!state.pending());
    state.applied = Some(WindowSlot::Free);
    // 「自由に変更」は種類によらず 1 つの枠。種類が変わっても置き直さない
    for kind in [
        WindowKindKey::Image,
        WindowKindKey::Video,
        WindowKindKey::Audio,
        WindowKindKey::Book,
    ] {
        state.shown = Some(kind);
        assert_eq!(state.target(), Some(WindowSlot::Free));
        assert!(!state.pending());
    }
}

#[test]
fn kind_state_targets_the_shown_kind_when_fitting() {
    let mut state = KindState {
        fit: true,
        ..KindState::default()
    };
    // 何も表示していなければ使う枠は決まらない
    assert_eq!(state.target(), None);
    assert!(!state.pending());
    state.applied = Some(WindowSlot::Kind(WindowKindKey::Video));
    state.shown = Some(WindowKindKey::Video);
    assert!(!state.pending());
    // 最大化中に画像を表示した → 普段の姿はまだ動画の枠のもの
    state.shown = Some(WindowKindKey::Image);
    assert_eq!(state.target(), Some(WindowSlot::Kind(WindowKindKey::Image)));
    assert!(state.pending());
    state.applied = Some(WindowSlot::Kind(WindowKindKey::Image));
    assert!(!state.pending());
    // 「自由に変更」へ切り替えたら、1 つの枠へ置き直すまで待ち
    state.fit = false;
    assert!(state.pending());
}

#[test]
fn window_state_store_keeps_free_and_kinds_apart() {
    let mut state = sized(800.0, 600.0, 10.0, 20.0);
    // 「メディアに合わせる」の種類の枠に書いても、「自由に変更」の枠（最上位）は変わらない
    state.store(
        WindowSlot::Kind(WindowKindKey::Video),
        &sized(1280.0, 720.0, 50.0, 60.0),
    );
    assert_eq!((state.width, state.height), (Some(800.0), Some(600.0)));
    assert_eq!((state.x, state.y), (Some(10.0), Some(20.0)));
    assert_eq!(state.kinds["video"], sized(1280.0, 720.0, 50.0, 60.0));
    // 「自由に変更」の枠に書いても、種類ごとの枠は変わらない
    state.store(WindowSlot::Free, &sized(640.0, 480.0, 0.0, 0.0));
    assert_eq!((state.width, state.height), (Some(640.0), Some(480.0)));
    assert_eq!(state.kinds["video"], sized(1280.0, 720.0, 50.0, 60.0));
    // 種類ごとの枠には入れ子を持たせない
    let mut nested = sized(300.0, 300.0, 0.0, 0.0);
    nested
        .kinds
        .insert("audio".into(), sized(1.0, 1.0, 0.0, 0.0));
    state.store(WindowSlot::Kind(WindowKindKey::Image), &nested);
    assert_eq!(state.kinds["image"], sized(300.0, 300.0, 0.0, 0.0));
}

#[test]
fn startup_listing_is_used_once_for_the_same_open() {
    let dir = std::env::temp_dir().join(format!("sview-startup-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("b.png"), b"").unwrap();
    fs::write(dir.join("a.mp4"), b"").unwrap();
    fs::write(dir.join("sub").join("c.mp3"), b"").unwrap();
    let path = dir.to_string_lossy().into_owned();
    let cache = ArchiveCache::new();
    // フォルダは並べたとき先頭に来るファイルの種類
    let listing = list_path(&path, None, None, &cache).unwrap();
    assert_eq!(listing.kind, Some(MediaKind::Video));
    let images = listing.images.clone();

    // 同じパスを最初の条件で開くときだけ、預けた一覧をそのまま渡す
    let mut slot = Some((path.clone(), Ok(listing)));
    let taken = take_startup_listing(&mut slot, &path, None, None).unwrap();
    assert_eq!(taken.unwrap().images, images);
    // 一度渡したら空（読み直しなどは毎回読む）
    assert!(slot.is_none());
    assert!(take_startup_listing(&mut slot, &path, None, None).is_none());

    // 別のパス・読み直し（種類や深さの指定あり）には使わず、捨てる
    for (other, kind, depth) in [
        ("other", None, None),
        (path.as_str(), Some(MediaKind::Video), None),
        (path.as_str(), None, Some(MAX_DEPTH)),
    ] {
        let mut slot = Some((path.clone(), list_path(&path, None, None, &cache)));
        assert!(take_startup_listing(&mut slot, other, kind, depth).is_none());
        assert!(slot.is_none());
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn clamp_to_area_uses_the_area_origin() {
    // 右側に並べた 2 台目のディスプレイ
    let area = Area {
        x: 1920.0,
        y: 0.0,
        width: 1280.0,
        height: 720.0,
    };
    assert_eq!(
        clamp_to_area(3000.0, 500.0, 800.0, 600.0, &area),
        (2400.0, 120.0)
    );
    assert_eq!(
        clamp_to_area(1800.0, 10.0, 800.0, 600.0, &area),
        (1920.0, 10.0)
    );
}

#[test]
fn fitted_position_keeps_the_center() {
    let pos = fitted_position(
        PhysicalPosition::new(300, 200),
        PhysicalSize::new(1000, 700),
        PhysicalSize::new(1000, 700),
        PhysicalSize::new(600, 300),
        None,
        None,
    );
    assert_eq!(pos, PhysicalPosition::new(500, 400));
}

#[test]
fn fitted_position_does_not_drift_with_hidden_frame() {
    // Windows の枠なしウィンドウは影のぶん外枠が中身より大きい（ここでは 16 x 8）。
    // 大きさの違う 2 枚を何度行き来しても左上が元に戻ること（右下へずれていかない）
    let frame = (16, 8);
    let a = PhysicalSize::new(1000, 700);
    let b = PhysicalSize::new(801, 903);
    let mut pos = PhysicalPosition::new(300, 200);
    let mut inner = a;
    for _ in 0..10 {
        for next in [b, a] {
            let outer = PhysicalSize::new(inner.width + frame.0, inner.height + frame.1);
            pos = fitted_position(pos, outer, inner, next, None, None);
            inner = next;
        }
    }
    assert_eq!(pos, PhysicalPosition::new(300, 200));
}

#[test]
fn fitted_position_stays_inside_the_work_area() {
    // 小さなウィンドウの中心を保ったまま大きな画像に合わせるとはみ出すので、
    // 作業領域の中へ寄せる
    let area = Area {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1040.0,
    };
    let pos = fitted_position(
        PhysicalPosition::new(1200, 700),
        PhysicalSize::new(400, 300),
        PhysicalSize::new(400, 300),
        PhysicalSize::new(1600, 900),
        None,
        Some(&area),
    );
    assert_eq!(pos, PhysicalPosition::new(320, 140));
}

#[test]
fn fitted_position_uses_the_anchor_for_the_first_image() {
    let area = Area {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1040.0,
    };
    let default_size = PhysicalSize::new(960, 640);
    // 前回の左上にそのまま置く
    let pos = fitted_position(
        PhysicalPosition::new(0, 0),
        default_size,
        default_size,
        PhysicalSize::new(800, 600),
        Some(PhysicalPosition::new(500, 300)),
        Some(&area),
    );
    assert_eq!(pos, PhysicalPosition::new(500, 300));
    // 前回の左上だとはみ出す大きさなら寄せる
    let pos = fitted_position(
        PhysicalPosition::new(0, 0),
        default_size,
        default_size,
        PhysicalSize::new(1600, 900),
        Some(PhysicalPosition::new(500, 300)),
        Some(&area),
    );
    assert_eq!(pos, PhysicalPosition::new(320, 140));
}

#[test]
fn sized_to_aspect_keeps_the_area_and_takes_the_ratio_from_the_image() {
    let limit = (1728.0, 972.0);
    // 500x500 相当の広さで 16:9 の画像に合わせる → 広さはそのまま、形だけ画像に合う
    let (w, h) = sized_to_aspect(16.0 / 9.0, (0.0, 0.0), 500.0 * 500.0, limit);
    assert!((w / h - 16.0 / 9.0).abs() < 1e-9);
    assert!((w * h - 250_000.0).abs() < 1e-6);
    // 縦長の画像でも広さは変わらない（切り替えても大きさの印象が揃う）
    let (w, h) = sized_to_aspect(9.0 / 16.0, (0.0, 0.0), 500.0 * 500.0, limit);
    assert!((w / h - 9.0 / 16.0).abs() < 1e-9);
    assert!((w * h - 250_000.0).abs() < 1e-6);
}

#[test]
fn dragged_area_keeps_the_edge_that_was_pulled() {
    let limit = (1728.0, 972.0);
    let ratio = 16.0 / 9.0;
    let before = LogicalSize::new(800.0, 450.0);
    // 右端を引っ張った（横だけ変わった）→ 横はそのまま、縦が縦横比で決まる
    let now = LogicalSize::new(1000.0, 450.0);
    let (w, h) = sized_to_aspect(
        ratio,
        (0.0, 0.0),
        dragged_area(now, before, ratio, (0.0, 0.0)),
        limit,
    );
    assert!((w - 1000.0).abs() < 1e-9);
    assert!((h - 1000.0 / ratio).abs() < 1e-9);
    // 下端を引っ張った（縦だけ変わった）→ 縦はそのまま、横が縦横比で決まる
    let now = LogicalSize::new(800.0, 600.0);
    let (w, h) = sized_to_aspect(
        ratio,
        (0.0, 0.0),
        dragged_area(now, before, ratio, (0.0, 0.0)),
        limit,
    );
    assert!((h - 600.0).abs() < 1e-9);
    assert!((w - 600.0 * ratio).abs() < 1e-9);
}

#[test]
fn sizing_area_follows_the_pulled_edge_and_is_continuous_at_corners() {
    let limit = (1728.0, 972.0);
    let ratio = 16.0 / 9.0;
    let size = |h, v, w, ht| {
        sized_to_aspect(
            ratio,
            (0.0, 0.0),
            sizing_area(h, v, LogicalSize::new(w, ht), ratio, (0.0, 0.0)),
            limit,
        )
    };
    // 左右の辺: 横はそのまま、縦が縦横比で決まる
    let (w, h) = size(true, false, 1000.0, 450.0);
    assert!((w - 1000.0).abs() < 1e-9 && (h - 1000.0 / ratio).abs() < 1e-9);
    // 上下の辺: 縦はそのまま、横が縦横比で決まる
    let (w, h) = size(false, true, 800.0, 600.0);
    assert!((h - 600.0).abs() < 1e-9 && (w - 600.0 * ratio).abs() < 1e-9);
    // 角: 大きい方に合わせる（縦横比から外れた位置でも、縦横比のまま覆う大きさ）
    let (w, h) = size(true, true, 1000.0, 600.0);
    assert!((w - 600.0 * ratio).abs() < 1e-9 && (h - 600.0).abs() < 1e-9);
    // 角: マウスが少し動いただけなら大きさも少ししか変わらない（どちらの辺が
    // 大きく動いたかで行き来しない）
    let (w1, _) = size(true, true, 1000.0, 562.0);
    let (w2, _) = size(true, true, 1001.0, 562.5);
    assert!((w2 - w1).abs() < 2.0);
}

#[test]
fn sized_to_aspect_keeps_the_ratio_outside_the_fixed_margin() {
    let limit = (1728.0, 972.0);
    // 音楽: アートワークの周りの余白（横 56、縦 186）はウィンドウの大きさによらず一定。
    // 縦横比は余白を除いた部分で保ち、広さはウィンドウ全体で保つ
    let extra = (56.0, 186.0);
    for aspect in [1.0, 2.0 / 3.0, 16.0 / 9.0] {
        let (w, h) = sized_to_aspect(aspect, extra, 500.0 * 700.0, limit);
        assert!(((w - extra.0) / (h - extra.1) - aspect).abs() < 1e-9);
        assert!((w * h - 350_000.0).abs() < 1e-6);
    }
    // 横を引っ張ったら横はそのまま、縦は余白を除いた部分の縦横比で決まる
    let before = LogicalSize::new(500.0, 700.0);
    let now = LogicalSize::new(600.0, 700.0);
    let (w, h) = sized_to_aspect(1.0, extra, dragged_area(now, before, 1.0, extra), limit);
    assert!((w - 600.0).abs() < 1e-6);
    assert!((h - (600.0 - 56.0 + 186.0)).abs() < 1e-6);
    // 画面に収めるときも、余白を除いた部分の縦横比は崩さない
    let (w, h) = sized_to_aspect(1.0, extra, 4000.0 * 4000.0, limit);
    assert!(w <= limit.0 + 1e-9 && h <= limit.1 + 1e-9);
    assert!(((w - extra.0) / (h - extra.1) - 1.0).abs() < 1e-9);
}

#[test]
fn within_limit_shrinks_keeping_the_ratio() {
    let limit = (1824.0, 988.0);
    // 収まっていればそのまま
    assert_eq!(within_limit((960.0, 640.0), limit), (960.0, 640.0));
    // はみ出す分は縦横比を保って縮める（縦が決め手）
    let (w, h) = within_limit((1200.0, 2000.0), limit);
    assert!((h - 988.0).abs() < 1e-9);
    assert!((w / h - 0.6).abs() < 1e-9);
    // 制限が無ければそのまま
    assert_eq!(within_limit((5000.0, 4000.0), NO_LIMIT), (5000.0, 4000.0));
}

#[test]
fn centered_in_area_uses_the_work_area() {
    let area = Area {
        x: 1920.0,
        y: 40.0,
        width: 1920.0,
        height: 1040.0,
    };
    assert_eq!(centered_in_area(960.0, 640.0, &area), (2400.0, 240.0));
    // 作業領域より大きければ左上に合わせる
    assert_eq!(centered_in_area(2000.0, 1200.0, &area), (1920.0, 40.0));
}

#[test]
fn sized_to_aspect_shrinks_to_fit_the_screen() {
    let limit = (1728.0, 972.0);
    // 画面に収まらない広さを求められたら、縦横比を保ったまま縮める
    let (w, h) = sized_to_aspect(1.0, (0.0, 0.0), 4000.0 * 4000.0, limit);
    assert!((w - 972.0).abs() < 1e-9);
    assert!((h - 972.0).abs() < 1e-9);
}

#[test]
fn sized_to_aspect_grows_to_the_minimum_size() {
    let limit = (1728.0, 972.0);
    // 小さすぎる指定でも最小サイズは下回らない
    let (w, h) = sized_to_aspect(1.0, (0.0, 0.0), 1.0, limit);
    assert!(w >= MIN_WINDOW_SIZE.0 - 1e-9);
    assert!(h >= MIN_WINDOW_SIZE.1 - 1e-9);
    assert!((w / h - 1.0).abs() < 1e-9);
}

#[test]
fn round_logical_size_returns_integer_points_and_is_stable_at_minimum() {
    for (w, h) in [
        (1920.0, 1080.0),
        (2560.0, 1080.0),
        (1080.0, 1920.0),
        (3.0, 4.0),
    ] {
        let ratio = w / h;
        let min_size = round_logical_size(sized_to_aspect(ratio, (0.0, 0.0), 1.0, NO_LIMIT));
        assert!(min_size.0.fract().abs() < 1e-9);
        assert!(min_size.1.fract().abs() < 1e-9);
        assert!(min_size.0 >= MIN_WINDOW_SIZE.0);
        assert!(min_size.1 >= MIN_WINDOW_SIZE.1);

        // 最小サイズ付近で右下角をさらに縮め続けても、返る整数サイズが変わらない（不動点）
        let area = sizing_area(
            true,
            true,
            LogicalSize::new(min_size.0, min_size.1),
            ratio,
            (0.0, 0.0),
        );
        let next = round_logical_size(sized_to_aspect(ratio, (0.0, 0.0), area, NO_LIMIT));
        assert!((next.0 - min_size.0).abs() < 1e-9);
        assert!((next.1 - min_size.1).abs() < 1e-9);
    }
}

#[test]
fn auxiliary_windows_are_not_resizable() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(manifest_dir.join("tauri.conf.json")).unwrap();
    let conf: serde_json::Value = serde_json::from_str(&text).unwrap();
    let windows = conf["app"]["windows"].as_array().unwrap();
    for win in windows {
        let label = win["label"].as_str().unwrap();
        let resizable = win["resizable"].as_bool().unwrap();
        if label == crate::MAIN_LABEL {
            assert!(
                resizable,
                "main ウィンドウはリサイズ可能である必要があります"
            );
        } else {
            assert!(
                !resizable,
                "補助ウィンドウ「{label}」はサイズ固定（resizable: false）にします"
            );
        }
    }
}

#[test]
fn merge_settings_overwrites_only_the_given_keys() {
    use serde_json::json;
    // ほかのプロセスで変えた項目（backgroundOpacity）は残し、渡した項目だけを書き換える
    let current = json!({ "audioVolume": 40, "backgroundOpacity": 70, "old": true });
    let merged = merge_settings(Some(current), json!({ "audioVolume": 55 }));
    assert_eq!(
        merged,
        json!({ "audioVolume": 55, "backgroundOpacity": 70, "old": true })
    );
    // 保存済みが無い・壊れているときは渡した項目だけ
    assert_eq!(merge_settings(None, json!({ "a": 1 })), json!({ "a": 1 }));
    assert_eq!(
        merge_settings(Some(json!([1, 2])), json!({ "a": 1 })),
        json!({ "a": 1 })
    );
}

#[test]
fn migrate_config_dir_moves_files_and_cleans_empty_old_dir() {
    let base = std::env::temp_dir().join(format!("sview-migrate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let old_dir = base.join("roaming").join("sview");
    let new_dir = base.join("local").join("sview");
    fs::create_dir_all(old_dir.join("logs")).unwrap();
    fs::write(old_dir.join("settings.json"), r#"{"audioVolume": 50}"#).unwrap();
    fs::write(old_dir.join("window.json"), r#"{"width": 800}"#).unwrap();
    fs::write(old_dir.join("logs").join("sview.log"), "old log").unwrap();

    migrate_config_dir(&old_dir, &new_dir);

    assert_eq!(
        fs::read_to_string(new_dir.join("settings.json")).unwrap(),
        r#"{"audioVolume": 50}"#
    );
    assert_eq!(
        fs::read_to_string(new_dir.join("window.json")).unwrap(),
        r#"{"width": 800}"#
    );
    assert_eq!(
        fs::read_to_string(new_dir.join("logs").join("sview.log")).unwrap(),
        "old log"
    );
    assert!(!old_dir.exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn migrate_config_dir_does_not_overwrite_existing_destination() {
    let base = std::env::temp_dir().join(format!("sview-migrate-keep-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let old_dir = base.join("roaming").join("sview");
    let new_dir = base.join("local").join("sview");
    fs::create_dir_all(old_dir.join("logs")).unwrap();
    fs::create_dir_all(new_dir.join("logs")).unwrap();
    fs::write(old_dir.join("settings.json"), r#"{"audioVolume": 10}"#).unwrap();
    fs::write(new_dir.join("settings.json"), r#"{"audioVolume": 90}"#).unwrap();
    fs::write(old_dir.join("window.json"), r#"{"width": 640}"#).unwrap();
    fs::write(old_dir.join("logs").join("sview.log"), "old log").unwrap();
    fs::write(new_dir.join("logs").join("sview.log"), "new log").unwrap();

    migrate_config_dir(&old_dir, &new_dir);

    assert_eq!(
        fs::read_to_string(new_dir.join("settings.json")).unwrap(),
        r#"{"audioVolume": 90}"#
    );
    assert_eq!(
        fs::read_to_string(new_dir.join("window.json")).unwrap(),
        r#"{"width": 640}"#
    );
    assert_eq!(
        fs::read_to_string(new_dir.join("logs").join("sview.log")).unwrap(),
        "new log"
    );
    // 移行先に既にあったファイルは旧フォルダに残るため、フォルダごと消さない
    assert!(old_dir.join("settings.json").exists());
    assert!(old_dir.join("logs").join("sview.log").exists());
    assert!(!old_dir.join("window.json").exists());

    // 同一ディレクトリを指定した場合は何もしない
    migrate_config_dir(&new_dir, &new_dir);
    assert!(new_dir.join("settings.json").exists());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn natural_sort_orders_numbers_numerically() {
    let mut v = vec!["img10.png", "img2.png", "img1.png", "IMG3.png"];
    v.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(v, vec!["img1.png", "img2.png", "IMG3.png", "img10.png"]);
}

#[test]
fn natural_sort_handles_leading_zeros_and_plain_names() {
    let mut v = vec!["b.png", "a002.png", "a1.png", "a.png"];
    v.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(v, vec!["a.png", "a1.png", "a002.png", "b.png"]);
}

#[test]
fn image_extension_detection() {
    assert!(is_image(Path::new("/x/photo.JPG")));
    assert!(is_image(Path::new("/x/photo.webp")));
    assert_eq!(
        is_image(Path::new("/x/photo.HEIC")),
        cfg!(target_os = "macos")
    );
    assert_eq!(
        is_image(Path::new("/x/photo.heif")),
        cfg!(target_os = "macos")
    );
    assert!(!is_image(Path::new("/x/notes.txt")));
    assert!(!is_image(Path::new("/x/noext")));
}

#[test]
fn video_extension_detection() {
    assert!(is_video(Path::new("/x/clip.MP4")));
    assert!(is_video(Path::new("/x/clip.webm")));
    assert!(!is_video(Path::new("/x/clip.avi")));
    assert!(is_video(Path::new("/x/clip.MKV")));
    assert!(!is_video(Path::new("/x/photo.png")));
    assert!(is_media(Path::new("/x/clip.mov")));
    assert!(is_media(Path::new("/x/photo.png")));
    assert!(!is_media(Path::new("/x/notes.txt")));
}

#[test]
fn audio_extension_detection() {
    assert!(is_audio(Path::new("/x/song.MP3")));
    assert!(is_audio(Path::new("/x/song.flac")));
    assert!(is_audio(Path::new("/x/song.m4a")));
    assert!(!is_audio(Path::new("/x/song.wma")));
    assert!(!is_audio(Path::new("/x/clip.mp4")));
    assert!(is_media(Path::new("/x/song.ogg")));
}

/// 埋め込みのアートワークが無いときは、同じフォルダのジャケット画像を
/// COVER_STEMS の順（cover → folder → …）で選ぶ。大文字小文字は問わない
#[test]
fn folder_artwork_prefers_cover_names_in_order() {
    let dir = std::env::temp_dir().join(format!("sview-cover-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let song = dir.join("01 song.mp3");
    fs::write(&song, b"x").unwrap();
    assert_eq!(folder_artwork(&song), None);
    fs::write(dir.join("booklet.jpg"), b"booklet").unwrap();
    assert_eq!(folder_artwork(&song), None);
    fs::write(dir.join("Folder.JPG"), b"folder").unwrap();
    assert_eq!(folder_artwork(&song).as_deref(), Some(&b"folder"[..]));
    fs::write(dir.join("cover.png"), b"cover").unwrap();
    assert_eq!(folder_artwork(&song).as_deref(), Some(&b"cover"[..]));
    fs::remove_dir_all(&dir).ok();
}

/// タグに埋め込まれたアートワークと曲名を読める。表紙（CoverFront）を優先する
#[test]
fn reads_embedded_tags_and_artwork() {
    use lofty::config::WriteOptions;
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::prelude::*;
    use lofty::tag::{Tag, TagType};

    let dir = std::env::temp_dir().join(format!("sview-embed-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let song = dir.join("song.mp3");
    // MPEG-1 Layer III / 128 kbps / 44.1 kHz のフレーム（中身は無音でよい）を並べる
    let mut frame = vec![0xFF, 0xFB, 0x90, 0x00];
    frame.resize(417, 0);
    fs::write(&song, frame.repeat(4)).unwrap();
    // 同じフォルダのジャケット画像より、埋め込みの方を先に使う
    fs::write(dir.join("cover.jpg"), b"folder cover").unwrap();

    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title("曲名".to_string());
    tag.set_artist("アーティスト".to_string());
    let picture = |kind, data: &[u8]| {
        Picture::unchecked(data.to_vec())
            .pic_type(kind)
            .mime_type(MimeType::Png)
            .build()
    };
    tag.push_picture(picture(PictureType::Other, b"other"));
    tag.push_picture(picture(PictureType::CoverFront, b"front"));
    tag.save_to_path(&song, WriteOptions::default()).unwrap();

    let path = song.to_string_lossy().into_owned();
    let info = audio_info(path).unwrap();
    assert_eq!(info.title.as_deref(), Some("曲名"));
    assert_eq!(info.artist.as_deref(), Some("アーティスト"));
    assert_eq!(info.album, None);
    assert_eq!(embedded_artwork(&song).as_deref(), Some(&b"front"[..]));
    fs::remove_dir_all(&dir).ok();
}

/// タグの無い（壊れた）音楽ファイルでもエラーにせず、空の情報を返す
#[test]
fn audio_info_tolerates_missing_tags() {
    let dir = std::env::temp_dir().join(format!("sview-tag-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let song = dir.join("broken.mp3");
    fs::write(&song, b"not really an mp3").unwrap();
    let info = audio_info(song.to_string_lossy().into_owned()).unwrap();
    assert_eq!((info.title, info.artist, info.album), (None, None, None));
    assert!(audio_info(dir.join("x.png").to_string_lossy().into_owned()).is_err());
    fs::remove_dir_all(&dir).ok();
}

/// 一覧のファイル名だけを取り出す
fn file_names(list: &ImageList) -> Vec<String> {
    list.images
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sview-{name}-{}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// 単体のファイルから開くと、同じフォルダの直下にある同じ種類のファイルだけを並べる
#[test]
fn single_file_lists_only_its_own_kind() {
    let dir = test_dir("single");
    for name in [
        "a10.png",
        "a2.mp4",
        "a1.jpg",
        "a3.webm",
        "notes.txt",
        "a4.avi",
        "a5.mp3",
        "a6.wma",
    ] {
        fs::write(dir.join(name), b"x").unwrap();
    }
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("sub/a0.png"), b"x").unwrap();

    let list = list_dir_images(&dir, 1, Some(MediaKind::Video), Some("a3.webm".as_ref())).unwrap();
    assert_eq!(file_names(&list), vec!["a2.mp4", "a3.webm"]);
    assert_eq!(list.index, 1);
    assert_eq!(list.kind, Some(MediaKind::Video));
    assert_eq!(list.prefix, "");

    // サブフォルダの画像は拾わない
    let list = list_dir_images(&dir, 1, Some(MediaKind::Image), Some("a10.png".as_ref())).unwrap();
    assert_eq!(file_names(&list), vec!["a1.jpg", "a10.png"]);
    assert_eq!(list.index, 1);

    let list = list_dir_images(&dir, 1, Some(MediaKind::Audio), Some("a5.mp3".as_ref())).unwrap();
    assert_eq!(file_names(&list), vec!["a5.mp3"]);
    fs::remove_dir_all(&dir).ok();
}

/// フォルダを開くと 3 層目まで読み、並べたとき先頭に来るファイルの種類だけを残す
#[test]
fn folder_listing_keeps_the_first_kind_down_to_three_levels() {
    let dir = test_dir("folder");
    for name in [
        "b.mp4",
        "a/1.mp3",
        "a/x/2.png",
        "a/x/y/3.png",
        "c.png",
        "notes.txt",
    ] {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
    }

    // 相対パスの自然順で a/1.mp3 が先頭なので、音楽だけ
    let list = list_dir_images(&dir, MAX_DEPTH, None, None).unwrap();
    assert_eq!(file_names(&list), vec!["1.mp3"]);
    assert_eq!(list.kind, Some(MediaKind::Audio));
    assert_eq!(list.depth, MAX_DEPTH);
    assert!(list.prefix.ends_with(std::path::MAIN_SEPARATOR));

    // 読み直しでは最初に決めた種類を保つ。
    // a/x/2.png は 3 層目なので読み、a/x/y/3.png は 4 層目なので読まない
    let list = list_dir_images(&dir, MAX_DEPTH, Some(MediaKind::Image), None).unwrap();
    assert_eq!(file_names(&list), vec!["2.png", "c.png"]);

    // 空のフォルダは種類が決まらない
    let empty = test_dir("folder-empty");
    let list = list_dir_images(&empty, MAX_DEPTH, None, None).unwrap();
    assert!(list.images.is_empty());
    assert_eq!(list.kind, None);

    fs::remove_dir_all(&dir).ok();
    fs::remove_dir_all(&empty).ok();
}

#[test]
fn listing_change_only_reacts_to_images_appearing_or_disappearing() {
    use notify::event::{CreateKind, DataChange, EventKind, ModifyKind, RemoveKind, RenameMode};
    let event = |kind, paths: &[&str]| notify::Event {
        kind,
        paths: paths.iter().map(PathBuf::from).collect(),
        attrs: Default::default(),
    };
    let roots = [PathBuf::from("/x")];
    let is_listing_change = |e: &notify::Event| is_listing_change(e, &roots, 1);

    // 画像が増えた・消えた・名前が変わった → 一覧を作り直す
    assert!(is_listing_change(&event(
        EventKind::Create(CreateKind::File),
        &["/x/new.png"]
    )));
    assert!(is_listing_change(&event(
        EventKind::Remove(RemoveKind::File),
        &["/x/old.jpg"]
    )));
    assert!(is_listing_change(&event(
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
        &["/x/a.png", "/x/b.png"]
    )));
    // 種類が分からない通知は取りこぼすより拾う
    assert!(is_listing_change(&event(EventKind::Any, &["/x/new.png"])));

    // 中身だけの書き換えでは枚数も並び順も変わらない
    assert!(!is_listing_change(&event(
        EventKind::Modify(ModifyKind::Data(DataChange::Content)),
        &["/x/a.png"]
    )));
    // 動画も一覧に並ぶので対象
    assert!(is_listing_change(&event(
        EventKind::Create(CreateKind::File),
        &["/x/new.mp4"]
    )));
    // 画像・動画以外は無関係
    assert!(!is_listing_change(&event(
        EventKind::Create(CreateKind::File),
        &["/x/notes.txt"]
    )));
}

#[test]
fn listing_change_respects_the_depth() {
    use notify::event::{CreateKind, EventKind, RemoveKind};
    let event = |kind, path: &str| notify::Event {
        kind,
        paths: vec![PathBuf::from(path)],
        attrs: Default::default(),
    };
    let roots = [PathBuf::from("/x")];
    let created = |path: &str, depth: usize| {
        is_listing_change(
            &event(EventKind::Create(CreateKind::File), path),
            &roots,
            depth,
        )
    };

    // 3 層目までは拾い、4 層目は捨てる
    assert!(created("/x/a/b/c.png", 3));
    assert!(!created("/x/a/b/c/d.png", 3));
    // 直下だけを見ているときはサブフォルダの中を拾わない
    assert!(!created("/x/a/c.png", 1));

    // 消えたサブフォルダ（拡張子なし）は、中に一覧のファイルがあったかもしれないので拾う
    let removed = |path: &str, depth: usize| {
        is_listing_change(
            &event(EventKind::Remove(RemoveKind::Any), path),
            &roots,
            depth,
        )
    };
    assert!(removed("/x/chapter", 3));
    assert!(removed("/x/a/chapter", 3));
    // 3 層目のフォルダの中身は読まないので無関係。直下だけのときも無関係
    assert!(!removed("/x/a/b/chapter", 3));
    assert!(!removed("/x/chapter", 1));
}

#[test]
fn archive_extension_detection() {
    assert!(is_archive(Path::new("/x/book.CBZ")));
    assert!(is_archive(Path::new("/x/pics.zip")));
    assert!(!is_archive(Path::new("/x/pics.rar")));
    assert!(!is_archive(Path::new("/x/photo.png")));
}

/// 目印の直後から終端記号までを切り出し、その中の "…" を集める
fn quoted_items(text: &str, marker: &str, end: char) -> Vec<String> {
    let rest = text
        .split_once(marker)
        .unwrap_or_else(|| panic!("目印が見つかりません: {marker}"))
        .1;
    let block = &rest[..rest.find(end).expect("リストの終端が見つかりません")];
    block
        .split('"')
        .skip(1)
        .step_by(2)
        .map(String::from)
        .collect()
}

/// 同じく切り出した範囲から、`key: value` の key だけを集める
fn object_keys(text: &str, marker: &str, end: char) -> Vec<String> {
    let rest = text
        .split_once(marker)
        .unwrap_or_else(|| panic!("目印が見つかりません: {marker}"))
        .1;
    let block = &rest[..rest.find(end).expect("リストの終端が見つかりません")];
    block
        .split(',')
        .filter_map(|pair| pair.split_once(':'))
        .map(|(key, _)| key.trim().to_string())
        .collect()
}

fn sorted<I: IntoIterator<Item = S>, S: Into<String>>(items: I) -> Vec<String> {
    let mut v: Vec<String> = items.into_iter().map(Into::into).collect();
    v.sort();
    v
}

#[test]
fn dialog_text_loses_quotes_and_newlines() {
    // OS のコマンドに埋め込むので、クォートを壊す文字が残っていないこと
    let text = sanitize_dialog_text("a'b\"c\\d`e$f\ng\th");
    assert_eq!(text, "a b c d e f g h");
    assert!(!text.contains('\''));
    assert!(!text.contains('"'));
    assert!(!text.contains('\n'));
}

/// 対応拡張子の一覧（build.rs 生成定数 / media-formats.js / tauri.conf.json / tauri.macos.conf.json）がずれたらここで気付けるようにする
#[test]
fn supported_extensions_stay_in_sync() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("リポジトリのルートが取れません");
    let media_types_js = fs::read_to_string(root.join("src/viewer/media-formats.js"))
        .expect("viewer/media-formats.js を読めません");
    let read_conf = |name: &str| -> serde_json::Value {
        serde_json::from_str(
            &fs::read_to_string(root.join("src-tauri").join(name))
                .unwrap_or_else(|_| panic!("{name} を読めません")),
        )
        .unwrap_or_else(|_| panic!("{name} が JSON として壊れています"))
    };
    let conf = read_conf("tauri.conf.json");
    let mac_conf = read_conf("tauri.macos.conf.json");

    // fileAssociations から、指定した name の ext を取り出す
    let association = |c: &serde_json::Value, name: &str| -> Vec<String> {
        c["bundle"]["fileAssociations"]
            .as_array()
            .expect("fileAssociations がありません")
            .iter()
            .find(|a| a["name"] == name)
            .unwrap_or_else(|| panic!("fileAssociations に {name} がありません"))["ext"]
            .as_array()
            .expect("ext が配列ではありません")
            .iter()
            .map(|e| e.as_str().expect("ext が文字列ではありません").to_string())
            .collect()
    };

    let common_images = sorted(COMMON_IMAGE_EXTS.to_vec());
    let macos_images = sorted(MACOS_IMAGE_EXTS.to_vec());
    assert_eq!(
        sorted(quoted_items(
            &media_types_js,
            "const IMAGE_EXT_FILTER = [",
            ']'
        )),
        common_images,
        "media-formats.js の IMAGE_EXT_FILTER が COMMON_IMAGE_EXTS とずれています"
    );
    assert_eq!(
        sorted(quoted_items(
            &media_types_js,
            "const MACOS_IMAGE_EXT_FILTER = [",
            ']'
        )),
        macos_images,
        "media-formats.js の MACOS_IMAGE_EXT_FILTER が MACOS_IMAGE_EXTS とずれています"
    );
    assert_eq!(
        sorted(object_keys(&media_types_js, "const MIME = {", '}')),
        macos_images,
        "media-formats.js の MIME が MACOS_IMAGE_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&conf, "Image")),
        common_images,
        "tauri.conf.json の fileAssociations が COMMON_IMAGE_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&mac_conf, "Image")),
        macos_images,
        "tauri.macos.conf.json の fileAssociations が MACOS_IMAGE_EXTS とずれています"
    );
    if cfg!(target_os = "macos") {
        assert_eq!(sorted(IMAGE_EXTS.to_vec()), macos_images);
    } else {
        assert_eq!(sorted(IMAGE_EXTS.to_vec()), common_images);
    }

    let videos = sorted(VIDEO_EXTS.to_vec());
    assert_eq!(
        sorted(quoted_items(
            &media_types_js,
            "const VIDEO_EXT_FILTER = [",
            ']'
        )),
        videos,
        "media-formats.js の VIDEO_EXT_FILTER が VIDEO_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&conf, "Video")),
        videos,
        "tauri.conf.json の fileAssociations が VIDEO_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&mac_conf, "Video")),
        videos,
        "tauri.macos.conf.json の fileAssociations が VIDEO_EXTS とずれています"
    );
    let audios = sorted(AUDIO_EXTS.to_vec());
    assert_eq!(
        sorted(quoted_items(
            &media_types_js,
            "const AUDIO_EXT_FILTER = [",
            ']'
        )),
        audios,
        "media-formats.js の AUDIO_EXT_FILTER が AUDIO_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&conf, "Audio")),
        audios,
        "tauri.conf.json の fileAssociations が AUDIO_EXTS とずれています"
    );
    assert_eq!(
        sorted(association(&mac_conf, "Audio")),
        audios,
        "tauri.macos.conf.json の fileAssociations が AUDIO_EXTS とずれています"
    );

    let archives = sorted(ARCHIVE_EXTS.to_vec());
    assert_eq!(
        sorted(quoted_items(
            &media_types_js,
            "const ARCHIVE_EXT_FILTER = [",
            ']'
        )),
        archives,
        "media-formats.js の ARCHIVE_EXT_FILTER が ARCHIVE_EXTS とずれています"
    );
    // 書庫は開けるが OS には関連付けない（ドラッグ＆ドロップと O キーで開く）。
    // 関連付けは画像・動画・音楽の 3 件だけ
    assert_eq!(
        conf["bundle"]["fileAssociations"]
            .as_array()
            .map(|a| a.len()),
        Some(3),
        "tauri.conf.json の fileAssociations は画像・動画・音楽の 3 件だけにします"
    );
    assert_eq!(
        mac_conf["bundle"]["fileAssociations"]
            .as_array()
            .map(|a| a.len()),
        Some(3),
        "tauri.macos.conf.json の fileAssociations は画像・動画・音楽の 3 件だけにします"
    );
}

/// MP4 の箱を (種類, 中身) に分ける（テストで書き出した fMP4 を確かめる）
fn mp4_boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut p = 0;
    while p < data.len() {
        let size = u32::from_be_bytes(data[p..p + 4].try_into().unwrap()) as usize;
        assert!(
            size >= 8 && p + size <= data.len(),
            "箱の大きさが壊れています"
        );
        out.push((
            data[p + 4..p + 8].try_into().unwrap(),
            &data[p + 8..p + size],
        ));
        p += size;
    }
    out
}

fn mp4_child<'a>(data: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
    mp4_boxes(data)
        .into_iter()
        .find(|(k, _)| k == kind)
        .unwrap_or_else(|| panic!("{} がありません", String::from_utf8_lossy(kind)))
        .1
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().unwrap())
}

/// テスト用のサンプル（DTS, PTS, 長さ, キーフレームか。時刻はトラックの単位）
#[derive(Debug)]
struct ParsedSample {
    dts: i64,
    pts: i64,
    duration: i64,
    keyframe: bool,
}

/// 断片（moof + mdat）をトラック番号ごとのサンプルに分ける。data_offset と mdat も確かめる
fn parse_fragment(fragment: &[u8]) -> BTreeMap<u32, Vec<ParsedSample>> {
    let boxes = mp4_boxes(fragment);
    assert_eq!(boxes.len(), 2);
    assert_eq!(&boxes[0].0, b"moof");
    assert_eq!(&boxes[1].0, b"mdat");
    let moof_size = boxes[0].1.len() + 8;
    let mut out = BTreeMap::new();
    let mut expected_offset = moof_size + 8;
    for (kind, traf) in mp4_boxes(boxes[0].1) {
        if &kind != b"traf" {
            continue;
        }
        let track = be32(mp4_child(traf, b"tfhd"), 4);
        let tfdt = mp4_child(traf, b"tfdt");
        let mut dts = u64::from_be_bytes(tfdt[4..12].try_into().unwrap()) as i64;
        let trun = mp4_child(traf, b"trun");
        let flags = be32(trun, 0) & 0xFF_FFFF;
        let count = be32(trun, 4) as usize;
        assert_eq!(
            be32(trun, 8) as usize,
            expected_offset,
            "data_offset がずれています"
        );
        let has_cts = flags & 0x800 != 0;
        let stride = if has_cts { 16 } else { 12 };
        let mut samples = Vec::new();
        for i in 0..count {
            let at = 12 + i * stride;
            let duration = be32(trun, at) as i64;
            expected_offset += be32(trun, at + 4) as usize;
            let cts = if has_cts {
                be32(trun, at + 12) as i32 as i64
            } else {
                0
            };
            samples.push(ParsedSample {
                dts,
                pts: dts + cts,
                duration,
                keyframe: be32(trun, at + 8) & 0x0001_0000 == 0,
            });
            dts += duration;
        }
        out.insert(track, samples);
    }
    assert_eq!(
        expected_offset,
        fragment.len(),
        "mdat の大きさがサンプルの合計と違います"
    );
    out
}

fn remux_testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("testdata")
        .join(name)
}

#[test]
fn mkv_is_remuxed_to_fragmented_mp4() {
    // ffmpeg で作った 3 秒の動画（H.264・B フレームあり・24 fps・1 秒ごとのキーフレーム）。
    // 音声は AC-3（既定）と AAC（日本語）の 2 本
    let (mut stream, info) = MkvStream::open(&remux_testdata("remux.mkv"), None).unwrap();
    assert!(
        info.video_codec.starts_with("avc1.64"),
        "{}",
        info.video_codec
    );
    assert!((info.duration.unwrap() - 3.0).abs() < 0.1);
    assert_eq!(info.audio_tracks.len(), 2);
    assert_eq!(info.audio_tracks[0].codec, "AC-3");
    assert!(info.audio_tracks[0].default);
    assert_eq!(info.audio_tracks[0].codec_string, None);
    assert_eq!(info.audio_tracks[1].language.as_deref(), Some("jpn"));
    // 既定の AC-3 は詰め直せないので、詰め直せる AAC を鳴らす
    assert_eq!(info.audio, Some(1));
    assert_eq!(info.audio_codec.as_deref(), Some("mp4a.40.2"));

    let init = stream.init_segment();
    let top = mp4_boxes(&init);
    assert_eq!(&top[0].0, b"ftyp");
    assert_eq!(&top[1].0, b"moov");
    let moov = mp4_boxes(top[1].1);
    assert_eq!(moov.iter().filter(|(k, _)| k == b"trak").count(), 2);
    assert!(moov.iter().any(|(k, _)| k == b"mvex"));
    let has = |needle: &[u8]| init.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"avc1") && has(b"avcC") && has(b"mp4a") && has(b"esds"));

    let mut video = Vec::new();
    let mut audio_end: Option<i64> = None;
    loop {
        let fragment = stream.read_fragment().unwrap();
        if fragment.is_empty() {
            break;
        }
        let tracks = parse_fragment(&fragment);
        let v = &tracks[&1];
        assert!(v[0].keyframe, "断片はキーフレームから始めます");
        video.extend(tracks[&1].iter().map(|s| (s.dts, s.pts, s.keyframe)));
        // 音声は断片の継ぎ目で途切れも重なりもしない
        let a = &tracks[&2];
        if let Some(end) = audio_end {
            assert_eq!(a[0].dts, end);
        } else {
            assert_eq!(a[0].dts, 0);
        }
        audio_end = Some(a.last().unwrap().dts + 1024);
    }
    assert_eq!(video.len(), 72);
    assert_eq!(video.iter().filter(|v| v.2).count(), 3);
    assert_eq!(video[0].0, 0);
    for pair in video.windows(2) {
        assert!(pair[0].0 < pair[1].0, "DTS が増えていません: {pair:?}");
    }
    for v in &video {
        assert!(v.0 <= v.1, "DTS が PTS より後ろです: {v:?}");
    }
    // 表示時刻はそのまま（並べ替えると 1/24 秒おき。MKV はミリ秒単位なので ±1 ms）
    let mut pts: Vec<i64> = video.iter().map(|v| v.1).collect();
    pts.sort_unstable();
    for (i, p) in pts.iter().enumerate() {
        let exact = i as i64 * 90_000 / 24;
        assert!((p - exact).abs() <= 90, "{i}: {p} != {exact}");
    }
    // 音声は 3 秒ぶん（48 kHz）
    let audio_seconds = audio_end.unwrap() as f64 / 48_000.0;
    assert!((audio_seconds - 3.0).abs() < 0.05, "{audio_seconds}");
}

#[test]
fn mkv_seek_starts_at_previous_keyframe() {
    let (mut stream, _) = MkvStream::open(&remux_testdata("remux.mkv"), Some(1)).unwrap();
    for (target, keyframe) in [(1.5, 1.0), (0.2, 0.0), (2.0, 2.0), (10.0, 2.0)] {
        let found = stream.seek(target).unwrap();
        assert!((found - keyframe).abs() < 0.001, "{target}: {found}");
        let tracks = parse_fragment(&stream.read_fragment().unwrap());
        let first = &tracks[&1][0];
        assert!(first.keyframe);
        assert_eq!(first.pts, (keyframe * 90_000.0) as i64);
        // 音声もシーク先あたりから始まる（ファイルではキーフレームの少し前の音声が後ろに並ぶ）
        let audio = tracks[&2][0].dts as f64 / 48_000.0;
        assert!(audio > keyframe - 0.2 && audio < keyframe + 0.05, "{audio}");
    }
}

#[test]
fn mkv_audio_can_be_chosen_or_left_out() {
    let path = remux_testdata("remux.mkv");
    // 音声なし
    let (mut stream, info) = MkvStream::open(&path, Some(-1)).unwrap();
    assert_eq!(info.audio, None);
    assert_eq!(info.audio_codec, None);
    assert_eq!(
        mp4_boxes(&stream.init_segment())[1]
            .1
            .windows(4)
            .filter(|w| w == b"trak")
            .count(),
        1
    );
    assert!(!parse_fragment(&stream.read_fragment().unwrap()).contains_key(&2));
    // 詰め直せない音声（AC-3）を選んだら音声なし
    let (_, info) = MkvStream::open(&path, Some(0)).unwrap();
    assert_eq!(info.audio, None);
    // 音声の無い MKV
    let (_, info) = MkvStream::open(&remux_testdata("subtitles.mkv"), None).unwrap();
    assert!(info.audio_tracks.is_empty());
    assert_eq!(info.audio, None);
}

#[test]
fn mkv_with_unsupported_video_is_rejected() {
    let err = MkvStream::open(&remux_testdata("unsupported.mkv"), None)
        .err()
        .unwrap();
    assert_eq!(err, "この MKV の映像（MPEG-4 Visual）には対応していません");
}

#[test]
fn decode_times_stay_before_presentation_times() {
    // デコード順 I P B B（24 fps、90 kHz）。並べ替えの深さは 1 フレーム
    let f = 3750;
    let t = video_decode_times(&[0, 3 * f, f, 2 * f], f, None, f);
    // 頭の負の DTS は 0 から詰める
    assert_eq!(t.dts, vec![0, f / 2, f, 2 * f]);
    assert_eq!(t.durations, vec![f / 2, f / 2, f, f]);
    // ファイルの途中（負にならない）なら、昇順の PTS を深さだけ前へずらす。最後の長さは次の DTS まで
    let t = video_decode_times(&[40 * f, 43 * f, 41 * f, 42 * f], f, Some(43 * f), f);
    assert_eq!(t.dts, vec![39 * f, 40 * f, 41 * f, 42 * f]);
    assert_eq!(t.durations, vec![f, f, f, f]);
    assert_eq!(reorder_depth(&[0, 3 * f, f, 2 * f]), f);
    assert_eq!(reorder_depth(&[0, f, 2 * f]), 0);
}

#[test]
fn laced_frames_are_split() {
    // Xiph: 3 フレーム（2, 256, 1 バイト）
    let mut xiph = vec![2, 2, 255, 1];
    xiph.extend([1, 1]);
    xiph.extend(vec![2; 256]);
    xiph.push(3);
    let frames = split_laced_frames(&xiph, 1).unwrap();
    assert_eq!(
        frames.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![2, 256, 1]
    );
    assert_eq!(frames[2], vec![3]);
    // 固定長: 2 フレーム × 3 バイト
    let frames = split_laced_frames(&[1, 1, 2, 3, 4, 5, 6], 2).unwrap();
    assert_eq!(frames, vec![vec![1, 2, 3], vec![4, 5, 6]]);
    // EBML: 3 フレーム（4, 2, 1 バイト）。2 つ目は 1 つ目との差 -2（1 バイトの符号付き = 0x80 | (63 - 2)）
    let mut ebml = vec![2, 0x84, 0x80 | 61];
    ebml.extend([9; 7]);
    let frames = split_laced_frames(&ebml, 3).unwrap();
    assert_eq!(
        frames.iter().map(Vec::len).collect::<Vec<_>>(),
        vec![4, 2, 1]
    );
    // 足りないものは壊れているとみなす
    assert_eq!(split_laced_frames(&[1, 200, 1], 1), None);
}

#[test]
fn codec_strings_follow_the_mp4_rules() {
    assert_eq!(
        avc_codec_string(&[1, 0x64, 0x00, 0x1F, 0xFF, 0xE1, 0]).as_deref(),
        Some("avc1.64001F")
    );
    let mut hvcc = vec![0u8; 23];
    hvcc[0] = 1;
    hvcc[1] = 0x01; // Main
    hvcc[2] = 0x60;
    hvcc[6] = 0x90;
    hvcc[12] = 93;
    assert_eq!(hevc_codec_string(&hvcc).as_deref(), Some("hvc1.1.6.L93.90"));
    hvcc[1] = 0x22; // High tier、Main 10
    hvcc[2] = 0x20;
    hvcc[6] = 0xB0;
    hvcc[12] = 120;
    assert_eq!(
        hevc_codec_string(&hvcc).as_deref(),
        Some("hvc1.2.4.H120.B0")
    );
    assert_eq!(hevc_codec_string(&[1, 2, 3]), None);

    // AAC-LC 48 kHz ステレオ / 960 サンプルのフレーム / HE-AAC
    assert_eq!(parse_aac_config(&[0x11, 0x90]), Some((2, 48000, 1024)));
    assert_eq!(parse_aac_config(&[0x11, 0x94]), Some((2, 48000, 960)));
    assert_eq!(
        parse_aac_config(&[0x2B, 0x92, 0x08, 0x00]),
        Some((5, 22050, 1024))
    );
    // samplingFrequencyIndex = 15 (0x0F) で明示的な周波数 0 の場合は拒否する
    assert_eq!(parse_aac_config(&[0x17, 0x80, 0x00, 0x00, 0x00]), None);
    assert_eq!(
        legacy_aac_config("A_AAC/MPEG4/LC", 48000, 2),
        Some(vec![0x11, 0x90])
    );
    assert_eq!(
        legacy_aac_config("A_AAC/MPEG2/LC/SBR", 44100, 2),
        Some(vec![0x13, 0x90])
    );

    // Opus: 20 ms（CELT）1 フレーム / 10 ms × 2 / コード 3 で 60 ms ずつ 2 フレーム
    assert_eq!(opus_packet_samples(&[0xF8]), Some(960));
    assert_eq!(opus_packet_samples(&[(14 << 3) | 1]), Some(960));
    assert_eq!(opus_packet_samples(&[(3 << 3) | 3, 2]), Some(5760));
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 2, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0, 0, 0]);
    assert_eq!(
        opus_dops(&head),
        Some(vec![0, 2, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, 0])
    );
}

#[test]
fn mp4_descriptor_lengths_use_seven_bit_groups() {
    assert_eq!(mp4_descriptor(5, &[1, 2]), vec![5, 2, 1, 2]);
    let long = mp4_descriptor(5, &[0; 200]);
    assert_eq!(&long[..3], &[5, 0x81, 0x48]);
    assert_eq!(long.len(), 203);
}

#[test]
fn mkv_subtitles_are_read_from_srt_and_ass_tracks() {
    // ffmpeg で作った 2 秒の動画。字幕は SRT（日本語・既定）と ASS（英語）の 2 本
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/subtitles.mkv");
    let tracks = read_mkv_subtitles(&path).unwrap();
    assert_eq!(tracks.len(), 2);

    let srt = &tracks[0];
    assert_eq!(srt.name.as_deref(), Some("日本語"));
    assert_eq!(srt.language.as_deref(), Some("jpn"));
    assert!(srt.default);
    let texts: Vec<&str> = srt.cues.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, vec!["こんにちは\n<i>二行目</i>", "上に出す"]);
    assert!((srt.cues[0].start - 0.5).abs() < 0.01);
    assert!((srt.cues[0].end - 1.2).abs() < 0.01);

    let ass = &tracks[1];
    assert_eq!(ass.language.as_deref(), Some("eng"));
    assert!(!ass.default);
    let texts: Vec<&str> = ass.cues.iter().map(|c| c.text.as_str()).collect();
    // 上書きタグは外し、描画命令だけの行は捨て、記号は文字参照にする
    assert_eq!(texts, vec!["Hello, world\nline two", "a &lt; b"]);
    assert!((ass.cues[0].start - 0.2).abs() < 0.01);
    assert!((ass.cues[0].end - 1.0).abs() < 0.01);
}

#[test]
fn subtitles_are_only_read_from_mkv() {
    // MKV 以外は読まずに空を返す
    assert!(video_subtitles("/x/clip.mp4".into()).unwrap().is_empty());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/subtitles.mkv");
    assert_eq!(
        video_subtitles(path.to_string_lossy().into_owned())
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn ass_text_drops_override_tags_and_drawings() {
    assert_eq!(clean_ass_text(r"{\i1}a{\i0}\Nb\hc"), "a\nb\u{a0}c");
    assert_eq!(clean_ass_text(r"{\pos(10,20)}x"), "x");
    assert_eq!(clean_ass_text(r"a{\p1}m 0 0 l 1 1{\p0}b"), "ab");
    assert_eq!(
        subtitle_text(b"0,0,Default,,0,0,0,,{\\b1}Hi, there", SubtitleFormat::Ass).as_deref(),
        Some("Hi, there")
    );
    assert_eq!(subtitle_text(b"{\\an8}  \r\n", SubtitleFormat::Srt), None);
}

#[test]
fn subtitle_blocks_are_decompressed() {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(b"hello").unwrap();
    let zipped = z.finish().unwrap();
    assert_eq!(
        decode_subtitle_block(zipped, &[BlockDecode::Zlib]).as_deref(),
        Some(&b"hello"[..])
    );
    assert_eq!(
        decode_subtitle_block(b"llo".to_vec(), &[BlockDecode::Strip(b"he".to_vec())]).as_deref(),
        Some(&b"hello"[..])
    );
    assert_eq!(
        decode_subtitle_block(b"bad".to_vec(), &[BlockDecode::Zlib]),
        None
    );
}

#[test]
fn common_prefix_strips_only_a_shared_folder() {
    let v = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // 余計に一層挟まれている → その一層を吸収
    assert_eq!(
        common_dir_prefix(&v(&["book/001.png", "book/002.png"])),
        "book/"
    );
    assert_eq!(common_dir_prefix(&v(&["a/b/1.png", "a/b/2.png"])), "a/b/");
    // 章分けされている → 共通部分までしか削らない
    assert_eq!(common_dir_prefix(&v(&["a/b/1.png", "a/c/2.png"])), "a/");
    assert_eq!(common_dir_prefix(&v(&["ch1/1.png", "ch2/1.png"])), "");
    // 名前が前方一致するだけの別フォルダを誤って削らない
    assert_eq!(common_dir_prefix(&v(&["ch1/1.png", "ch10/1.png"])), "");
    // 書庫直下に画像が並んでいる → 削らない
    assert_eq!(common_dir_prefix(&v(&["001.png", "002.png"])), "");
    assert_eq!(common_dir_prefix(&[]), "");
}

/// 画像3枚とテキスト・動画各1件を含む zip を作り、一覧と単体取り出しを確認する
#[test]
fn archive_listing_and_single_entry_read() {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("sview-test-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sample.zip");
    {
        let mut w = zip::ZipWriter::new(File::create(&path).unwrap());
        let opts: zip::write::FileOptions<'_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, body) in [
            ("b/img10.png", "ten"),
            ("b/img2.png", "two"),
            ("readme.txt", "nope"),
            // 書庫の中の動画は一覧に出さない（丸ごとメモリに読む方式なので）
            ("b/clip.mp4", "video"),
            // 4 層目は読まない
            ("b/c/d/img1.png", "deep"),
        ] {
            w.start_file(name, opts).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        // 圧縮済みエントリも展開できることを確認するため 1 件だけ deflate で入れる
        let deflated: zip::write::FileOptions<'_, ()> =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        w.start_file("b/img3.png", deflated).unwrap();
        w.write_all(&b"three".repeat(500)).unwrap();
        w.finish().unwrap();
    }

    let cache = ArchiveCache::new();
    let list = list_archive_images(&path, &cache).unwrap();
    assert_eq!(list.images, vec!["b/img2.png", "b/img3.png", "b/img10.png"]);
    assert_eq!(list.kind, Some(MediaKind::Image));
    assert_eq!(
        list.archive.as_deref(),
        Some(path.to_string_lossy().as_ref())
    );
    // 画像はすべて b/ の下なので、その一層は表示名から取り除かれる
    assert_eq!(list.prefix, "b/");

    let bytes = read_archive_entry(&path, "b/img2.png", &cache).unwrap();
    assert_eq!(bytes, b"two");
    let bytes = read_archive_entry(&path, "b/img3.png", &cache).unwrap();
    assert_eq!(bytes, b"three".repeat(500));
    // 存在しないエントリ
    assert!(read_archive_entry(&path, "b/none.png", &cache).is_err());
    // 画像以外は取り出せない
    assert!(read_archive_entry(&path, "readme.txt", &cache).is_err());
    assert!(read_archive_entry(&path, "b/clip.mp4", &cache).is_err());

    fs::remove_dir_all(&dir).ok();
}

#[test]
fn av1_codec_string_and_helpers() {
    // 8bit Main / 10bit High / 12bit Professional
    assert_eq!(
        av1_codec_string(&[0x81, 0x04, 0x0C, 0x00]).as_deref(),
        Some("av01.0.04M.08")
    );
    assert_eq!(
        av1_codec_string(&[0x81, 0x0D, 0xCC, 0x00]).as_deref(),
        Some("av01.0.13H.10")
    );
    assert_eq!(
        av1_codec_string(&[0x81, 0x48, 0x6C, 0x00]).as_deref(),
        Some("av01.2.08M.12")
    );
    assert_eq!(av1_codec_string(&[0x80, 0x04, 0x0C, 0x00]), None);
    assert_eq!(av1_codec_string(&[0x81, 0x04, 0x0C]), None);
    assert_eq!(av1_codec_string(&[0x81, 0x60, 0x0C, 0x00]), None);

    // SPS / PPS から avcC を組み立てて codecs 文字列へ戻せる
    let avcc = build_avcc_from_sps_pps(&[0x67, 0x64, 0x00, 0x1F, 0xAC], &[0x68, 0xEE]).unwrap();
    assert_eq!(avc_codec_string(&avcc).as_deref(), Some("avc1.64001F"));
    assert_eq!(build_avcc_from_sps_pps(&[0x67, 0x64], &[0x68]), None);
    assert_eq!(
        build_avcc_from_sps_pps(&[0x67, 0x64, 0x00, 0x1F], &[]),
        None
    );

    // SDR はそのまま、HDR (PQ / HLG) は 8bit H.264 向けに BT.709 へ落とす、未指定は None
    let bt709 = ColorInfo {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: false,
    };
    assert_eq!(bt709.for_sdr_h264(), Some(bt709));
    let hdr_pq = ColorInfo {
        primaries: 9,
        transfer: 16,
        matrix: 9,
        full_range: false,
    };
    assert_eq!(hdr_pq.for_sdr_h264(), Some(bt709));
    let hdr_hlg = ColorInfo {
        primaries: 9,
        transfer: 18,
        matrix: 9,
        full_range: true,
    };
    assert_eq!(
        hdr_hlg.for_sdr_h264(),
        Some(ColorInfo {
            primaries: 1,
            transfer: 1,
            matrix: 1,
            full_range: true,
        })
    );
    let unspecified = ColorInfo {
        primaries: 2,
        transfer: 2,
        matrix: 2,
        full_range: false,
    };
    assert_eq!(unspecified.for_sdr_h264(), None);

    // ビットレートの上下限と 1080p の目安
    assert_eq!(target_h264_bitrate(64, 48, 24.0), 2_000_000);
    let fhd = target_h264_bitrate(1920, 1080, 30.0);
    assert!((10_000_000..=15_000_000).contains(&fhd), "{fhd}");
    assert_eq!(target_h264_bitrate(7680, 4320, 60.0), 60_000_000);
}

#[test]
fn nv12_conversion_handles_bit_depths_and_layouts() {
    // 1. 8bit I420（ストライド余白あり、dst が src より広いときのパディングも含む）
    let y_src = [10, 20, 30, 40, 99, 99, 50, 60, 70, 80, 99, 99];
    let u_src = [100, 110, 99];
    let v_src = [200, 210, 99];
    let frame = DecodedFrame {
        width: 4,
        height: 2,
        bpc: 8,
        layout: PixelLayout::I420,
        y: PlaneView::from_slice(&y_src, 6, 4, 2),
        u: Some(PlaneView::from_slice(&u_src, 3, 2, 1)),
        v: Some(PlaneView::from_slice(&v_src, 3, 2, 1)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0xFFu8; 8 * 4];
    let mut dst_uv = vec![0xFFu8; 8 * 2];
    copy_frame_to_nv12(&frame, 6, 4, &mut dst_y, 8, &mut dst_uv, 8);
    assert_eq!(&dst_y[0..6], &[10, 20, 30, 40, 16, 16]);
    assert_eq!(&dst_y[8..14], &[50, 60, 70, 80, 16, 16]);
    assert_eq!(&dst_y[16..22], &[16; 6]);
    assert_eq!(&dst_uv[0..6], &[100, 200, 110, 210, 128, 128]);
    assert_eq!(&dst_uv[8..14], &[128; 6]);

    // 2. 10bit I420（丸め付きダウンシフト）
    let mut y10 = Vec::new();
    for val in [0u16, 400, 1020, 1023, 200, 300, 500, 600] {
        y10.extend_from_slice(&val.to_le_bytes());
    }
    let mut u10 = Vec::new();
    for val in [512u16, 1022] {
        u10.extend_from_slice(&val.to_le_bytes());
    }
    let mut v10 = Vec::new();
    for val in [256u16, 768] {
        v10.extend_from_slice(&val.to_le_bytes());
    }
    let frame10 = DecodedFrame {
        width: 4,
        height: 2,
        bpc: 10,
        layout: PixelLayout::I420,
        y: PlaneView::from_slice(&y10, 8, 8, 2),
        u: Some(PlaneView::from_slice(&u10, 4, 4, 1)),
        v: Some(PlaneView::from_slice(&v10, 4, 4, 1)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0u8; 8];
    let mut dst_uv = vec![0u8; 4];
    copy_frame_to_nv12(&frame10, 4, 2, &mut dst_y, 4, &mut dst_uv, 4);
    assert_eq!(dst_y, vec![0, 100, 255, 255, 50, 75, 125, 150]);
    assert_eq!(dst_uv, vec![128, 64, 255, 192]);

    // 3. 12bit I420
    let mut y12 = Vec::new();
    for val in [0u16, 2048, 4095, 1024] {
        y12.extend_from_slice(&val.to_le_bytes());
    }
    let u12 = 2048u16.to_le_bytes();
    let v12 = 4095u16.to_le_bytes();
    let frame12 = DecodedFrame {
        width: 2,
        height: 2,
        bpc: 12,
        layout: PixelLayout::I420,
        y: PlaneView::from_slice(&y12, 4, 4, 2),
        u: Some(PlaneView::from_slice(&u12, 2, 2, 1)),
        v: Some(PlaneView::from_slice(&v12, 2, 2, 1)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0u8; 4];
    let mut dst_uv = vec![0u8; 2];
    copy_frame_to_nv12(&frame12, 2, 2, &mut dst_y, 2, &mut dst_uv, 2);
    assert_eq!(dst_y, vec![0, 128, 255, 64]);
    assert_eq!(dst_uv, vec![128, 255]);

    // 4. 8bit I422（縦 2 行おきに色差を間引く）
    let y422 = [1u8; 8];
    let u422 = [11, 22, 33, 44];
    let v422 = [55, 66, 77, 88];
    let frame422 = DecodedFrame {
        width: 4,
        height: 2,
        bpc: 8,
        layout: PixelLayout::I422,
        y: PlaneView::from_slice(&y422, 4, 4, 2),
        u: Some(PlaneView::from_slice(&u422, 2, 2, 2)),
        v: Some(PlaneView::from_slice(&v422, 2, 2, 2)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0u8; 8];
    let mut dst_uv = vec![0u8; 4];
    copy_frame_to_nv12(&frame422, 4, 2, &mut dst_y, 4, &mut dst_uv, 4);
    assert_eq!(dst_uv, vec![11, 55, 22, 66]);

    // 5. 8bit I444（横・縦とも 2 画素おきに間引く）
    let y444 = [2u8; 8];
    let u444 = [10, 11, 20, 21, 30, 31, 40, 41];
    let v444 = [50, 51, 60, 61, 70, 71, 80, 81];
    let frame444 = DecodedFrame {
        width: 4,
        height: 2,
        bpc: 8,
        layout: PixelLayout::I444,
        y: PlaneView::from_slice(&y444, 4, 4, 2),
        u: Some(PlaneView::from_slice(&u444, 4, 4, 2)),
        v: Some(PlaneView::from_slice(&v444, 4, 4, 2)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0u8; 8];
    let mut dst_uv = vec![0u8; 4];
    copy_frame_to_nv12(&frame444, 4, 2, &mut dst_y, 4, &mut dst_uv, 4);
    assert_eq!(dst_uv, vec![10, 50, 20, 60]);

    // 6. 8bit I400（モノクロ: UV を無彩色 128 で埋め、フルレンジ時は Y 余白を 0 にする）
    let y400 = [77, 88, 99, 111];
    let frame400 = DecodedFrame {
        width: 2,
        height: 2,
        bpc: 8,
        layout: PixelLayout::I400,
        y: PlaneView::from_slice(&y400, 2, 2, 2),
        u: None,
        v: None,
        pts: 0,
        color: Some(ColorInfo {
            primaries: 1,
            transfer: 1,
            matrix: 1,
            full_range: true,
        }),
    };
    let mut dst_y = vec![0xFFu8; 16];
    let mut dst_uv = vec![0u8; 8];
    copy_frame_to_nv12(&frame400, 4, 4, &mut dst_y, 4, &mut dst_uv, 4);
    assert_eq!(&dst_y[0..4], &[77, 88, 0, 0]);
    assert_eq!(&dst_y[4..8], &[99, 111, 0, 0]);
    assert_eq!(&dst_y[8..16], &[0; 8]);
    assert_eq!(dst_uv, vec![128; 8]);
}

#[test]
fn av1_video_detection_distinguishes_codecs_and_containers() {
    let mp4 = remux_testdata("av1.mp4");
    let webm = remux_testdata("av1.webm");
    let h264 = remux_testdata("remux.mkv");
    let mpeg4 = remux_testdata("unsupported.mkv");

    assert!(is_mp4_av1(&mp4));
    assert!(is_av1_video(&mp4));

    assert!(!is_mp4_av1(&webm));
    assert!(is_av1_video(&webm));

    assert!(!is_mp4_av1(&h264));
    assert!(!is_av1_video(&h264));
    assert!(!is_av1_video(&mpeg4));
}

/// WebM 音声断片（Cluster 列）から各 Opus パケットの時刻（0.1 ms 単位）と長さを読み出すテスト用ヘルパー
fn parse_webm_audio_ticks(data: &[u8]) -> Vec<(i64, usize)> {
    assert_eq!(WEBM_TIMESTAMP_SCALE_NS, 100_000);
    let mut walker = MkvWalker::new(std::io::Cursor::new(data), vec![(1, 0)]);
    let mut out = Vec::new();
    while let Some(frame) = walker.next(true).unwrap() {
        assert_eq!(frame.track, 1);
        assert!(frame.keyframe);
        out.push((frame.timestamp, frame.data.len()));
    }
    out
}

#[test]
fn av1_mp4_and_webm_remux_and_fragmented_mp4_roundtrip() {
    let mut fmp4_bytes = Vec::new();
    for (name, expected_audio_codec, expected_separate, sample_step) in [
        ("av1.mp4", "mp4a.40.2", false, 1024i64),
        ("av1.webm", "opus", true, 960i64),
    ] {
        let (mut stream, info) =
            MkvStream::open_with_options(&remux_testdata(name), None, Some(false)).unwrap();
        assert!(!info.transcoded);
        assert_eq!(info.separate_audio, expected_separate, "{name}");
        assert!(
            info.video_codec.starts_with("av01."),
            "{name}: {}",
            info.video_codec
        );
        assert_eq!(info.audio_codec.as_deref(), Some(expected_audio_codec));
        assert!((info.duration.unwrap() - 2.0).abs() < 0.15, "{name}");

        let init = stream.init_segment();
        let (v_init, a_init) = if info.separate_audio {
            let (v, a) = unpack_dual_payload(&init).unwrap();
            (v.to_vec(), Some(a.to_vec()))
        } else {
            (init.clone(), None)
        };
        let has = |needle: &[u8]| v_init.windows(needle.len()).any(|w| w == needle);
        assert!(
            has(b"av01") && has(b"av1C"),
            "{name}: av01/av1C がありません"
        );
        if name == "av1.mp4" {
            fmp4_bytes.extend_from_slice(&v_init);
        }

        let mut webm_audio = a_init.unwrap_or_default();
        let mut video = Vec::new();
        let mut audio_end: Option<i64> = None;
        let mut webm_audio_end_ticks: Option<i64> = None;
        loop {
            let fragment = stream.read_fragment().unwrap();
            if fragment.is_empty() {
                break;
            }
            if info.separate_audio {
                let (v_frag, a_frag) = unpack_dual_payload(&fragment).unwrap();
                if !v_frag.is_empty() {
                    let tracks = parse_fragment(v_frag);
                    assert!(
                        !tracks.contains_key(&2),
                        "{name}: 分離モードで fMP4 に音声あり"
                    );
                    let v = &tracks[&1];
                    assert!(v[0].keyframe, "{name}: 断片はキーフレームから始めます");
                    video.extend(v.iter().map(|s| (s.dts, s.pts, s.keyframe)));
                }
                if !a_frag.is_empty() {
                    webm_audio.extend_from_slice(a_frag);
                    let frames = parse_webm_audio_ticks(a_frag);
                    assert!(!frames.is_empty());
                    if let Some(end) = webm_audio_end_ticks {
                        assert_eq!(
                            frames[0].0, end,
                            "{name}: WebM 音声の継ぎ目 {} vs {end}",
                            frames[0].0
                        );
                    } else {
                        // 先頭プライミング込みの最初のパケットが欠落せず時刻 0 から始まること
                        assert_eq!(frames[0].0, 0, "{name}: WebM 音声開始 {}", frames[0].0);
                    }
                    webm_audio_end_ticks = Some(frames.last().unwrap().0 + 200);
                }
            } else {
                if name == "av1.mp4" {
                    fmp4_bytes.extend_from_slice(&fragment);
                }
                let tracks = parse_fragment(&fragment);
                let v = &tracks[&1];
                assert!(v[0].keyframe, "{name}: 断片はキーフレームから始めます");
                video.extend(v.iter().map(|s| (s.dts, s.pts, s.keyframe)));
                if let Some(a) = tracks.get(&2) {
                    if let Some(end) = audio_end {
                        assert_eq!(a[0].dts, end, "{name}: 音声の継ぎ目が途切れています");
                    } else {
                        assert!(
                            a[0].dts <= 2400,
                            "{name}: 音声の開始が遅れています {}",
                            a[0].dts
                        );
                    }
                    audio_end = Some(a.last().unwrap().dts + sample_step);
                }
            }
        }
        assert_eq!(video.len(), 48, "{name}: 映像フレーム数");
        if info.separate_audio {
            // 組み立てた WebM（init + clusters）が MatroskaFile として正常に読め、CodecDelay が保持されること
            let mkv = matroska_demuxer::MatroskaFile::open(std::io::Cursor::new(&webm_audio))
                .expect("生成した WebM 音声がパースできること");
            assert_eq!(mkv.tracks().len(), 1);
            assert_eq!(mkv.tracks()[0].codec_id(), "A_OPUS");
            assert_eq!(mkv.tracks()[0].codec_delay(), Some(6_500_000));
            assert!(
                mkv.tracks()[0]
                    .codec_private()
                    .unwrap()
                    .starts_with(b"OpusHead")
            );
            let audio_sec = webm_audio_end_ticks.unwrap() as f64 / 10_000.0;
            assert!((audio_sec - 2.0).abs() < 0.12, "{name}: {audio_sec}");
        } else {
            let audio_sec = audio_end.unwrap() as f64 / 48_000.0;
            assert!((audio_sec - 2.0).abs() < 0.12, "{name}: {audio_sec}");
        }
    }

    // 書き出した fMP4（moov + mvex + moof/mdat）をそのまま fragmented MP4 として読み戻せること
    let tmp = std::env::temp_dir().join(format!("sview-fmp4-test-{}.mp4", std::process::id()));
    fs::write(&tmp, &fmp4_bytes).unwrap();
    assert!(is_mp4_av1(&tmp));
    assert!(is_av1_video(&tmp));
    let (mut stream, info) = MkvStream::open_with_options(&tmp, None, Some(false)).unwrap();
    assert!(info.video_codec.starts_with("av01."));
    let mut frames = 0usize;
    let mut audio_samples = 0usize;
    loop {
        let fragment = stream.read_fragment().unwrap();
        if fragment.is_empty() {
            break;
        }
        let tracks = parse_fragment(&fragment);
        frames += tracks[&1].len();
        audio_samples += tracks.get(&2).map_or(0, Vec::len);
    }
    assert_eq!(frames, 48);
    assert!(audio_samples > 80, "{audio_samples}");
    fs::remove_file(&tmp).ok();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn av1_transcode_decodes_real_frames_and_keeps_av_sync() {
    #[cfg(target_os = "linux")]
    struct MockH264Encoder {
        width: usize,
        height: usize,
        avcc: Vec<u8>,
        pending: Vec<EncodedFrame>,
    }

    #[cfg(target_os = "linux")]
    impl VideoEncoder for MockH264Encoder {
        fn encode(&mut self, frame: &DecodedFrame<'_>, force_keyframe: bool) -> Result<(), String> {
            assert_eq!(frame.width, self.width);
            assert_eq!(frame.height, self.height);
            // 実際に rav1d がデコードした画素を NV12 変換して中身を確かめる
            let mut dst_y = vec![0u8; self.width * self.height];
            let mut dst_uv = vec![0u8; self.width * self.height.div_ceil(2)];
            copy_frame_to_nv12(
                frame,
                self.width,
                self.height,
                &mut dst_y,
                self.width,
                &mut dst_uv,
                self.width,
            );
            assert!(
                dst_y.iter().any(|&v| v != 0),
                "復号された Y プレーンが空です"
            );
            let nal_type = if force_keyframe { 0x65 } else { 0x41 };
            self.pending.push(EncodedFrame {
                data: vec![0, 0, 0, 2, nal_type, 0x88],
                pts: frame.pts,
                keyframe: force_keyframe,
            });
            Ok(())
        }

        fn flush(&mut self) -> Result<Vec<EncodedFrame>, String> {
            Ok(std::mem::take(&mut self.pending))
        }

        fn avcc(&self) -> Option<Vec<u8>> {
            Some(self.avcc.clone())
        }
    }

    let open_transcode = |path: &Path| -> Result<(MkvStream, MkvOpened), String> {
        #[cfg(target_os = "macos")]
        {
            MkvStream::open_with_options(path, None, Some(true))
        }
        #[cfg(target_os = "linux")]
        {
            let factory: EncoderFactory = Box::new(|w, h, _fps, _color| {
                let avcc = build_avcc_from_sps_pps(&[0x67, 0x64, 0x00, 0x1F, 0xAC], &[0x68, 0xEE])
                    .unwrap();
                Ok(Box::new(MockH264Encoder {
                    width: w as usize,
                    height: h as usize,
                    avcc,
                    pending: Vec::new(),
                }))
            });
            MkvStream::open_with_test_encoder(path, None, factory)
        }
    };

    for (name, expected_separate, sample_step) in
        [("av1.mp4", false, 1024i64), ("av1.webm", true, 960i64)]
    {
        let path = remux_testdata(name);
        let (mut stream, info) = open_transcode(&path).unwrap();
        assert!(info.transcoded, "{name}: 変換モードになっていること");
        assert!(!info.can_transcode);
        assert_eq!(info.separate_audio, expected_separate, "{name}");
        assert!(
            info.video_codec.starts_with("avc1."),
            "{name}: {}",
            info.video_codec
        );

        let init = stream.init_segment();
        let v_init = if info.separate_audio {
            unpack_dual_payload(&init).unwrap().0
        } else {
            &init
        };
        let has = |needle: &[u8]| v_init.windows(needle.len()).any(|w| w == needle);
        assert!(
            has(b"avc1") && has(b"avcC"),
            "{name}: avc1/avcC がありません"
        );
        assert!(!has(b"av01"), "{name}: 変換後に av01 が残っています");

        // 1. 先頭から末尾までの再生（全 48 フレーム・B フレームなし・映像も音声も断片境界 0 ティック連続）
        let mut video = Vec::new();
        let mut video_end: Option<i64> = None;
        let mut audio_end: Option<i64> = None;
        let mut webm_audio_end_ticks: Option<i64> = None;
        let mut fragments = 0usize;
        let mut first_frag_frames = 0usize;
        loop {
            let fragment = stream.read_fragment().unwrap();
            if fragment.is_empty() {
                break;
            }
            fragments += 1;
            let (v_frag, a_frag) = if info.separate_audio {
                let (v, a) = unpack_dual_payload(&fragment).unwrap();
                (v, Some(a))
            } else {
                (fragment.as_slice(), None)
            };
            let tracks = parse_fragment(v_frag);
            let v = &tracks[&1];
            if fragments == 1 {
                first_frag_frames = v.len();
            }
            assert!(v[0].keyframe, "{name}: 断片の先頭は必ずキーフレーム");
            if let Some(end) = video_end {
                assert_eq!(v[0].dts, end, "{name}: 映像断片の継ぎ目に隙間があります");
            }
            for s in v {
                assert_eq!(s.dts, s.pts, "{name}: B フレームなし (DTS == PTS) を保つ");
            }
            let v_last = v.last().unwrap();
            video_end = Some(v_last.dts + v_last.duration);
            video.extend(v.iter().map(|s| s.pts));
            if let Some(a_bytes) = a_frag {
                if !a_bytes.is_empty() {
                    let frames = parse_webm_audio_ticks(a_bytes);
                    if let Some(end) = webm_audio_end_ticks {
                        assert_eq!(
                            frames[0].0, end,
                            "{name}: WebM 音声の継ぎ目が途切れています {} vs {end}",
                            frames[0].0
                        );
                    } else {
                        assert_eq!(frames[0].0, 0, "{name}: WebM 音声開始 {}", frames[0].0);
                    }
                    webm_audio_end_ticks = Some(frames.last().unwrap().0 + 200);
                }
            } else if let Some(a) = tracks.get(&2) {
                if let Some(end) = audio_end {
                    assert_eq!(a[0].dts, end, "{name}: 音声の継ぎ目が途切れています");
                } else {
                    assert!(a[0].dts <= 2400, "{name}: 音声開始 {}", a[0].dts);
                }
                audio_end = Some(a.last().unwrap().dts + sample_step);
            }
        }
        assert!(fragments >= 3, "{name}: 初回短断片 + 後続断片に分かれる");
        assert!(
            (5..=8).contains(&first_frag_frames),
            "{name}: 初回断片は 0.25 秒前後で素早く返す: {first_frag_frames}"
        );
        assert_eq!(
            video.len(),
            48,
            "{name}: 全 48 フレームが復号・出力されること"
        );
        for pair in video.windows(2) {
            assert!(
                pair[0] < pair[1],
                "{name}: PTS が単調増加していません: {pair:?}"
            );
        }
        for (i, &p) in video.iter().enumerate() {
            let exact = i as i64 * 90_000 / 24;
            assert!((p - exact).abs() <= 90, "{name}[{i}]: {p} != {exact}");
        }
        let audio_sec = if info.separate_audio {
            webm_audio_end_ticks.unwrap() as f64 / 10_000.0
        } else {
            audio_end.unwrap() as f64 / 48_000.0
        };
        assert!(
            (audio_sec - 2.0).abs() < 0.12,
            "{name}: 音声長さ {audio_sec}"
        );

        // 2. GOP 途中（1.25 秒）へのシーク: 先頭断片が 1.25 秒を覆い、1 秒後以降の断片境界も隙間 0 で続く
        let sought = stream.seek(1.25).unwrap();
        assert!(
            (1.19..=1.25).contains(&sought),
            "{name}: シーク戻り値 {sought}"
        );
        let mut seek_video = Vec::new();
        let mut seek_video_end: Option<i64> = None;
        let mut seek_audio_start: Option<f64> = None;
        let mut seek_audio_end: Option<i64> = None;
        let mut seek_webm_end_ticks: Option<i64> = None;
        loop {
            let fragment = stream.read_fragment().unwrap();
            if fragment.is_empty() {
                break;
            }
            let (v_frag, a_frag) = if info.separate_audio {
                let (v, a) = unpack_dual_payload(&fragment).unwrap();
                (v, Some(a))
            } else {
                (fragment.as_slice(), None)
            };
            let tracks = parse_fragment(v_frag);
            let v = &tracks[&1];
            assert!(v[0].keyframe);
            if let Some(end) = seek_video_end {
                assert_eq!(
                    v[0].dts, end,
                    "{name}: シーク後の映像断片の継ぎ目に隙間があります"
                );
            }
            let v_last = v.last().unwrap();
            seek_video_end = Some(v_last.dts + v_last.duration);
            seek_video.extend(v.iter().map(|s| s.pts));
            if let Some(a_bytes) = a_frag {
                if !a_bytes.is_empty() {
                    let frames = parse_webm_audio_ticks(a_bytes);
                    if seek_audio_start.is_none() {
                        // WebM ワイヤ時刻から CodecDelay（6.5 ms = 65 ticks）を引いた実表示開始時刻
                        seek_audio_start = Some((frames[0].0 as f64 - 65.0) / 10_000.0);
                    }
                    if let Some(end) = seek_webm_end_ticks {
                        assert_eq!(
                            frames[0].0, end,
                            "{name}: シーク後の WebM 音声が途切れています"
                        );
                    }
                    seek_webm_end_ticks = Some(frames.last().unwrap().0 + 200);
                }
            } else if let Some(a) = tracks.get(&2) {
                if seek_audio_start.is_none() {
                    seek_audio_start = Some(a[0].dts as f64 / 48_000.0);
                }
                if let Some(end) = seek_audio_end {
                    assert_eq!(a[0].dts, end, "{name}: シーク後の音声が途切れています");
                }
                seek_audio_end = Some(a.last().unwrap().dts + sample_step);
            }
        }
        let first_sec = seek_video[0] as f64 / 90_000.0;
        assert!(
            (1.19..=1.25).contains(&first_sec),
            "{name}: シーク先頭映像({first_sec})は目標時刻 1.25 秒以下で覆うこと"
        );
        let a_start = seek_audio_start.unwrap();
        assert!(
            a_start <= first_sec + 0.01 && first_sec - a_start <= 0.05,
            "{name}: シーク直後の映像({first_sec})と音声({a_start})がずれています"
        );
        assert!(
            (18..=21).contains(&seek_video.len()),
            "{name}: 1.20〜2.0 秒のフレーム数 {}",
            seek_video.len()
        );

        // 3. 巻き戻しシーク（0.55 秒）でも継ぎ目なく再生できる
        let back = stream.seek(0.55).unwrap();
        assert!((0.49..=0.55).contains(&back), "{name}: {back}");
        let back_frag = stream.read_fragment().unwrap();
        let back_v = if info.separate_audio {
            unpack_dual_payload(&back_frag).unwrap().0
        } else {
            &back_frag
        };
        let back_tracks = parse_fragment(back_v);
        let back_first_sec = back_tracks[&1][0].pts as f64 / 90_000.0;
        assert!(
            (0.49..=0.55).contains(&back_first_sec),
            "{name}: 巻き戻し先頭 {back_first_sec}"
        );

        // 4. 末尾以降へのシークでも空にならず最後のキーフレームから再生できる
        let past_end = stream.seek(10.0).unwrap();
        assert!((past_end - 1.0).abs() < 0.05, "{name}: {past_end}");
        let tail_frag = stream.read_fragment().unwrap();
        assert!(
            !tail_frag.is_empty(),
            "{name}: 末尾以降のシークで断片が空です"
        );
        let tail_v = if info.separate_audio {
            unpack_dual_payload(&tail_frag).unwrap().0
        } else {
            &tail_frag
        };
        let tail_tracks = parse_fragment(tail_v);
        assert!(tail_tracks[&1][0].keyframe);

        // 5. シーク連打の中断フラグで read_fragment が即座に打ち切られ、次の seek で復帰できる
        stream.seek(0.5).unwrap();
        stream
            .abort_flag()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(stream.read_fragment().unwrap().is_empty());
        stream.seek(0.5).unwrap();
        assert!(!stream.read_fragment().unwrap().is_empty());
    }

    // 奇数解像度の偶数丸めと、5K / 8K 解像度の 4K 以下縮小
    assert_eq!(h264_output_dimensions(853, 480), (854, 480));
    assert_eq!(h264_output_dimensions(1920, 1079), (1920, 1080));
    assert_eq!(h264_output_dimensions(7680, 4320), (4096, 2304));
    assert_eq!(h264_output_dimensions(3840, 2160), (3840, 2160));

    // NV12 の縮小コピー（8K → 4K 相当）が境界外アクセスせず書き込める
    let big_y = vec![200u8; 8 * 6];
    let big_u = vec![90u8; 4 * 3];
    let big_v = vec![150u8; 4 * 3];
    let frame = DecodedFrame {
        width: 8,
        height: 6,
        bpc: 8,
        layout: PixelLayout::I420,
        y: PlaneView::from_slice(&big_y, 8, 8, 6),
        u: Some(PlaneView::from_slice(&big_u, 4, 4, 3)),
        v: Some(PlaneView::from_slice(&big_v, 4, 4, 3)),
        pts: 0,
        color: None,
    };
    let mut dst_y = vec![0u8; 4 * 4];
    let mut dst_uv = vec![0u8; 4 * 2];
    copy_frame_to_nv12(&frame, 4, 4, &mut dst_y, 4, &mut dst_uv, 4);
    assert!(dst_y.iter().all(|&v| v == 200));
    assert_eq!(&dst_uv[..4], &[90, 150, 90, 150]);
}

#[test]
fn vp9_codec_helpers_and_frame_header_parsing() {
    // vpcC（8 バイト）から codecs 文字列を作る
    assert_eq!(
        vp9_codec_string(&[0, 41, 0x80, 1, 1, 1, 0, 0]).as_deref(),
        Some("vp09.00.41.08")
    );
    assert_eq!(
        vp9_codec_string(&[2, 51, 0xA2, 9, 16, 9, 0, 0]).as_deref(),
        Some("vp09.02.51.10")
    );
    assert_eq!(vp9_codec_string(&[0, 41, 0x80]), None);
    assert_eq!(vp9_codec_string(&[4, 41, 0x80, 2, 2, 2, 0, 0]), None);
    // 仕様外のレベル値（25 など）は弾く
    assert_eq!(vp9_codec_string(&[0, 25, 0x80, 1, 1, 1, 0, 0]), None);

    // Matroska の V_VP9 CodecPrivate（TLV）: 仕様外のレベル 25 は無視してフォールバックさせる
    let private = [1, 1, 2, 2, 1, 50, 3, 1, 10, 4, 1, 1];
    assert_eq!(
        parse_mkv_vp9_private(&private),
        (Some(2), Some(50), Some(10), Some(1))
    );
    assert_eq!(parse_mkv_vp9_private(&[2, 1, 25]).1, None);

    // 解像度・フレームレートからのレベル算出（WebKit の上限に合わせ推定値は 60 まで）
    assert_eq!(vp9_level_for(64, 64, 24.0), 10);
    assert_eq!(vp9_level_for(1920, 1080, 30.0), 40);
    assert_eq!(vp9_level_for(1920, 1080, 60.0), 41);
    assert_eq!(vp9_level_for(3840, 2160, 30.0), 50);
    assert_eq!(vp9_level_for(3840, 2160, 60.0), 51);
    assert_eq!(vp9_level_for(3840, 2160, 1000.0), 52);
    assert_eq!(vp9_level_for(7680, 4320, 60.0), 60);

    // Profile 0・8bit・BT.709・limited のキーフレーム非圧縮ヘッダ
    // frame_marker=10, profile_low=0, profile_high=0, show_existing=0, frame_type=0, show=1, err_res=0 => 0x82
    // sync=0x49,0x83,0x42, color_space=2 (010), color_range=0 => 0b0100_0000 = 0x40
    let kf_p0 = [0x82, 0x49, 0x83, 0x42, 0x40];
    assert_eq!(
        parse_vp9_frame_header(&kf_p0),
        Some(Vp9FrameHeader {
            profile: 0,
            bit_depth: 8,
            chroma_subsampling: 0,
            full_range: false,
            primaries: 1,
            transfer: 1,
            matrix: 1,
        })
    );

    // Profile 2・10bit・BT.2020・limited のキーフレーム
    // frame_marker=10, profile_low=0, profile_high=1, show_existing=0, frame_type=0, show=1, err_res=0 => 0x92
    // sync=0x49,0x83,0x42, ten_or_twelve=0, color_space=5 (101), color_range=0 => 0b0101_0000 = 0x50
    let kf_p2 = [0x92, 0x49, 0x83, 0x42, 0x50];
    let hdr_p2 = parse_vp9_frame_header(&kf_p2).unwrap();
    assert_eq!(hdr_p2.profile, 2);
    assert_eq!(hdr_p2.bit_depth, 10);
    assert_eq!(
        (hdr_p2.primaries, hdr_p2.transfer, hdr_p2.matrix),
        (9, 14, 9)
    );

    // Matroska Colour の HDR PQ（transfer=16）と 4:2:0 colocated（1）は上書きせず保護する
    let mut vpcc = [0, 50, (8 << 4) | (1 << 1), 9, 16, 9, 0, 0];
    merge_vp9_header_into_vpcc(&mut vpcc, hdr_p2);
    assert_eq!(vpcc, [2, 50, (10 << 4) | (1 << 1), 9, 16, 9, 0, 0]);
    assert_eq!(
        vpcc_color_info(&vpcc),
        Some(ColorInfo {
            primaries: 9,
            transfer: 16,
            matrix: 9,
            full_range: false,
        })
    );
    assert_eq!(vpcc_color_info(&[0, 10, 0x80, 2, 2, 2, 0, 0]), None);

    // スーパーフレーム（1 枚目が非キー、2 枚目がキーフレーム）からキーフレームを探せる
    let non_kf = [0x86, 0x00]; // frame_type = 1
    let mut superframe = Vec::new();
    superframe.extend_from_slice(&non_kf);
    superframe.extend_from_slice(&kf_p0);
    // marker: 0b110_00_001 = 0xC1（1 バイト長 × 2 フレーム）
    superframe.extend_from_slice(&[0xC1, non_kf.len() as u8, kf_p0.len() as u8, 0xC1]);
    assert_eq!(
        parse_vp9_frame_header(&superframe),
        Some(Vp9FrameHeader {
            profile: 0,
            bit_depth: 8,
            chroma_subsampling: 0,
            full_range: false,
            primaries: 1,
            transfer: 1,
            matrix: 1,
        })
    );
    // フレーム長の合計がペイロード長と一致しない偽のインデックスは弾く
    let mut bad_superframe = vec![0x00];
    bad_superframe.extend_from_slice(&superframe);
    assert_eq!(parse_vp9_frame_header(&bad_superframe), None);

    // AlphaMode = 1 の透過 VP9 MKV は WebKit が透過デコード非対応のためエラーにする
    let ebml_alpha_vp9: &[u8] = &[
        0x1A, 0x45, 0xDF, 0xA3, 0x93, // EBML (19 bytes)
        0x42, 0x82, 0x88, b'm', b'a', b't', b'r', b'o', b's', b'k', b'a', // DocType
        0x42, 0x87, 0x81, 0x04, // DocTypeVersion = 4
        0x42, 0x85, 0x81, 0x02, // DocTypeReadVersion = 2
        0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, // Segment
        0x15, 0x49, 0xA9, 0x66, 0x88, // Info (8 bytes)
        0x4D, 0x80, 0x81, b't', // MuxingApp = "t"
        0x57, 0x41, 0x81, b't', // WritingApp = "t"
        0x16, 0x54, 0xAE, 0x6B, 0x9F, // Tracks (31 bytes)
        0xAE, 0x9D, // TrackEntry (29 bytes)
        0xD7, 0x81, 0x01, // TrackNumber = 1
        0x73, 0xC5, 0x81, 0x01, // TrackUID = 1
        0x83, 0x81, 0x01, // TrackType = Video (1)
        0x86, 0x85, b'V', b'_', b'V', b'P', b'9', // CodecID = "V_VP9"
        0xE0, 0x8A, // Video (10 bytes)
        0xB0, 0x81, 0x40, // PixelWidth = 64
        0xBA, 0x81, 0x40, // PixelHeight = 64
        0x53, 0xC0, 0x81, 0x01, // AlphaMode = 1
        0x1F, 0x43, 0xB6, 0x75, 0x84, 0xE7, 0x81, 0x00, // Cluster + Timestamp = 0
    ];
    let mkv_alpha =
        matroska_demuxer::MatroskaFile::open(std::io::Cursor::new(ebml_alpha_vp9)).unwrap();
    let err = remux_video_track(&mkv_alpha.tracks()[0]).unwrap_err();
    assert!(err.contains("VP9"), "err={err}");
}

#[test]
fn vp9_mkv_is_remuxed_to_fragmented_mp4() {
    let path = remux_testdata("vp9.mkv");
    let (mut stream, opened) = MkvStream::open(&path, None).unwrap();
    assert_eq!(opened.video_codec, "vp09.00.10.08");
    assert_eq!(opened.audio_codec.as_deref(), Some("opus"));
    assert!(opened.separate_audio);
    assert!(!opened.transcoded);
    assert!(!opened.can_transcode);

    // 初期化セグメントは映像 fMP4（vp09 + FullBox vpcC + colr）と音声 WebM（A_OPUS）に分かれる
    let init_packed = stream.init_segment();
    let (init, audio_init) = unpack_dual_payload(&init_packed).unwrap();
    assert!(init.windows(4).any(|w| w == b"vp09"));
    assert!(init.windows(4).any(|w| w == b"colr"));
    let vpcc_pos = init
        .windows(4)
        .position(|w| w == b"vpcC")
        .expect("init セグメントに vpcC が含まれること");
    let vpcc_size = u32::from_be_bytes(init[vpcc_pos - 4..vpcc_pos].try_into().unwrap()) as usize;
    assert_eq!(vpcc_size, 20); // header(8) + version/flags(4) + payload(8)
    assert_eq!(&init[vpcc_pos + 4..vpcc_pos + 8], &[1, 0, 0, 0]);
    let vpcc_body = &init[vpcc_pos + 8..vpcc_pos + 16];
    assert_eq!(vpcc_body[0], 0); // profile 0
    assert_eq!(vpcc_body[1], 10); // level 1.0 (64x64 24fps)
    assert_eq!(vpcc_body[2] >> 4, 8); // 8-bit
    assert_eq!(&vpcc_body[3..6], &[1, 1, 1]); // BT.709

    // 全断片を順に読み切って全 72 映像フレーム + WebM Opus 音声が 0 秒から連続して得られる
    let mut webm_audio = audio_init.to_vec();
    let mut video_count = 0usize;
    let mut video_end: Option<i64> = None;
    let mut audio_end_ticks: Option<i64> = None;
    let mut fragments = 0usize;
    loop {
        let fragment = stream.read_fragment().unwrap();
        if fragment.is_empty() {
            break;
        }
        fragments += 1;
        let (v_frag, a_frag) = unpack_dual_payload(&fragment).unwrap();
        if !v_frag.is_empty() {
            let tracks = parse_fragment(v_frag);
            assert!(!tracks.contains_key(&2));
            let v = &tracks[&1];
            assert!(v[0].keyframe);
            assert!(v.iter().all(|s| s.pts == s.dts));
            if let Some(end) = video_end {
                assert_eq!(v[0].dts, end);
            }
            let v_last = v.last().unwrap();
            video_end = Some(v_last.dts + v_last.duration);
            video_count += v.len();
        }
        if !a_frag.is_empty() {
            webm_audio.extend_from_slice(a_frag);
            let frames = parse_webm_audio_ticks(a_frag);
            if let Some(end) = audio_end_ticks {
                assert_eq!(frames[0].0, end);
            } else {
                assert_eq!(frames[0].0, 0);
            }
            audio_end_ticks = Some(frames.last().unwrap().0 + 200);
        }
    }
    assert!(fragments >= 2);
    assert_eq!(video_count, 72);
    assert!(audio_end_ticks.unwrap() > 20_000);
    let mkv = matroska_demuxer::MatroskaFile::open(std::io::Cursor::new(&webm_audio)).unwrap();
    assert_eq!(mkv.tracks()[0].codec_id(), "A_OPUS");
    assert_eq!(mkv.tracks()[0].codec_delay(), Some(6_500_000));

    // 途中（1.25 秒）へのシークは直前のキーフレーム（1.0 秒）から始まる
    let sought = stream.seek(1.25).unwrap();
    assert!((sought - 1.0).abs() < 0.05, "sought={sought}");
    let after_seek = stream.read_fragment().unwrap();
    let (v_seek, a_seek) = unpack_dual_payload(&after_seek).unwrap();
    let tracks = parse_fragment(v_seek);
    assert!(tracks[&1][0].keyframe);
    let first_sec = tracks[&1][0].pts as f64 / 90_000.0;
    assert!((first_sec - 1.0).abs() < 0.05, "first_sec={first_sec}");
    let seek_audio = parse_webm_audio_ticks(a_seek);
    assert!(!seek_audio.is_empty());
    assert!((seek_audio[0].0 as f64 / 10_000.0 - 1.0).abs() < 0.1);
}

#[test]
fn webm_opus_dops_roundtrip_and_cluster_splitting() {
    // OpusHead <-> dOps の往復変換（ステレオ・マルチチャンネル双方）
    let mut head = b"OpusHead".to_vec();
    head.extend([1, 2, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0x00, 0x00, 0]);
    assert_eq!(opus_head_pre_skip(&head), 312);
    let dops = opus_dops(&head).unwrap();
    assert_eq!(dops_to_opus_head(&dops).unwrap(), head);

    let mut surround = b"OpusHead".to_vec();
    surround.extend([
        1, 6, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0, 0, 1, 4, 2, 0, 4, 1, 2, 3, 5,
    ]);
    let dops6 = opus_dops(&surround).unwrap();
    assert_eq!(dops_to_opus_head(&dops6).unwrap(), surround);
    assert_eq!(dops_to_opus_head(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), None);
    assert_eq!(
        opus_dops(b"OpusHead\x01\x00\x00\x00\x80\xBB\x00\x00\x00\x00\x00"),
        None
    );

    // 2.5 ms（120 サンプル）の短フレーム精度と、3 秒超の長い断片での複数 Cluster 分割を両方検証
    let run = TrackRun {
        track_id: 2,
        base_decode_time: 0,
        samples: vec![
            Sample {
                data: vec![0xE0, 0x01],
                duration: 120, // 2.5 ms = 25 ticks
                composition_offset: 0,
                keyframe: true,
            },
            Sample {
                data: vec![0xE0, 0x02],
                duration: 120, // +2.5 ms -> 5.0 ms = 50 ticks
                composition_offset: 0,
                keyframe: true,
            },
            Sample {
                data: vec![0xF8, 0x03],
                duration: 48_000 * 4, // +4.0 s -> 新 Cluster（40,050 ticks）
                composition_offset: 0,
                keyframe: true,
            },
            Sample {
                data: vec![0xF8, 0x04],
                duration: 960,
                composition_offset: 0,
                keyframe: true,
            },
        ],
        has_composition_offsets: false,
    };
    let frag = build_webm_opus_fragment(&run);
    let parsed = parse_webm_audio_ticks(&frag);
    assert_eq!(parsed, vec![(0, 2), (25, 2), (50, 2), (40_050, 2)]);
}

// ---- ファイルの情報 ----

fn info_of(path: &Path, entry: Option<&str>) -> crate::info::MediaInfo {
    crate::info::collect_media_info(path, entry, &ArchiveCache::new()).unwrap()
}

fn info_value<'a>(info: &'a crate::info::MediaInfo, section: &str, label: &str) -> Option<&'a str> {
    info.sections
        .iter()
        .find(|s| s.title == section)
        .and_then(|s| s.get(label))
}

#[test]
fn info_formats_values_for_display() {
    use crate::info::format::*;
    assert_eq!(group_digits(1234567), "1,234,567");
    assert_eq!(group_digits(999), "999");
    assert_eq!(format_bytes(512), "512 バイト");
    assert_eq!(format_bytes(1536), "1.50 KB（1,536 バイト）");
    assert_eq!(
        format_bytes(50 * 1024 * 1024),
        "50.0 MB（52,428,800 バイト）"
    );
    assert_eq!(format_duration(3723.9).as_deref(), Some("1:02:03"));
    assert_eq!(format_duration(65.0).as_deref(), Some("1:05"));
    assert_eq!(format_duration(0.0), None);
    assert_eq!(format_bitrate(320_000.0).as_deref(), Some("320 kbps"));
    assert_eq!(format_bitrate(12_345_678.0).as_deref(), Some("12.3 Mbps"));
    assert_eq!(format_sample_rate(44_100.0).as_deref(), Some("44.1 kHz"));
    assert_eq!(format_sample_rate(48_000.0).as_deref(), Some("48 kHz"));
    assert_eq!(format_channels(2).as_deref(), Some("2（ステレオ）"));
    assert_eq!(format_channels(3).as_deref(), Some("3"));
    assert_eq!(format_fps(24_000.0 / 1001.0).as_deref(), Some("23.976 fps"));
    assert_eq!(format_aspect(1920, 1080).as_deref(), Some("16:9"));
    assert_eq!(format_aspect(1920, 804).as_deref(), Some("2.39:1"));
    assert_eq!(format_utc(0.0), "1970-01-01 00:00:00 UTC");
    assert_eq!(format_utc(1_709_210_096_000.0), "2024-02-29 12:34:56 UTC");
}

#[test]
fn info_reads_codec_profiles_from_config_records() {
    use crate::info::video::*;
    // avcC: version, profile 100 (High), compat, level 41
    let avc = avc_detail(Some(&[1, 100, 0, 41]));
    assert_eq!(avc.profile.as_deref(), Some("High@L4.1"));
    // hvcC: Main 10、level_idc 153 (5.1)、bitDepthLumaMinus8 = 2
    let mut hvcc = [0u8; 23];
    hvcc[0] = 1;
    hvcc[1] = 2;
    hvcc[12] = 153;
    hvcc[17] = 0xF8 | 2;
    let hevc = hevc_detail(Some(&hvcc), "H.265 (HEVC)");
    assert_eq!(hevc.profile.as_deref(), Some("Main 10@L5.1"));
    assert_eq!(hevc.bit_depth, Some(10));
    // av1C: marker, seq_profile 0 / seq_level_idx 8 (4.0), high_bitdepth
    let av1 = av1_detail(Some(&[0x81, 8, 0x40, 0]));
    assert_eq!(av1.profile.as_deref(), Some("Main@L4.0"));
    assert_eq!(av1.bit_depth, Some(10));
    // Matroska の VP9 CodecPrivate（ID, 長さ, 値）
    let vp9 = mkv_codec_name("V_VP9", Some(&[1, 1, 2, 2, 1, 41, 3, 1, 10]));
    assert_eq!(vp9.name, "VP9");
    assert_eq!(vp9.profile.as_deref(), Some("Profile 2@L4.1"));
    assert_eq!(vp9.bit_depth, Some(10));
    assert_eq!(mkv_codec_name("A_EAC3", None).name, "E-AC-3");
    assert_eq!(mkv_codec_name("S_HDMV/PGS", None).name, "PGS（画像字幕）");
    // AudioSpecificConfig: object 2 (LC) / 5 (SBR)
    assert_eq!(aac_name(Some(&[0x11, 0x90])), "AAC LC");
    assert_eq!(aac_name(Some(&[0x2B, 0x10])), "HE-AAC");
    assert_eq!(aac_name(None), "AAC");
}

#[test]
fn info_reads_video_tracks_from_mp4_and_matroska() {
    let mp4 = info_of(&remux_testdata("av1.mp4"), None);
    assert_eq!(mp4.kind, Some(MediaKind::Video));
    assert!(mp4.warning.is_none());
    assert_eq!(info_value(&mp4, "映像", "コーデック"), Some("AV1"));
    assert_eq!(info_value(&mp4, "映像", "解像度"), Some("128 × 96"));
    assert_eq!(info_value(&mp4, "映像", "フレームレート"), Some("24 fps"));
    assert_eq!(info_value(&mp4, "音声", "コーデック"), Some("AAC LC"));
    assert_eq!(
        info_value(&mp4, "音声", "サンプリング周波数"),
        Some("48 kHz")
    );
    assert!(
        info_value(&mp4, "全般", "コンテナ")
            .unwrap()
            .starts_with("MPEG-4")
    );

    let webm = info_of(&remux_testdata("av1.webm"), None);
    assert_eq!(info_value(&webm, "全般", "コンテナ"), Some("WebM"));
    assert_eq!(info_value(&webm, "映像", "コーデック"), Some("AV1"));
    assert_eq!(info_value(&webm, "音声", "コーデック"), Some("Opus"));
    // 非可逆圧縮の音声にはビット深度を出さない
    assert_eq!(info_value(&webm, "音声", "ビット深度"), None);

    let mkv = info_of(&remux_testdata("remux.mkv"), None);
    assert_eq!(info_value(&mkv, "全般", "コンテナ"), Some("Matroska"));
    assert_eq!(info_value(&mkv, "映像", "コーデック"), Some("H.264 (AVC)"));
    assert_eq!(info_value(&mkv, "音声 1", "コーデック"), Some("AC-3"));
    assert_eq!(info_value(&mkv, "音声 2", "コーデック"), Some("AAC LC"));
    assert_eq!(info_value(&mkv, "音声 2", "言語"), Some("jpn"));

    let subs = info_of(&remux_testdata("subtitles.mkv"), None);
    assert_eq!(info_value(&subs, "字幕 1", "形式"), Some("SRT"));
    assert_eq!(info_value(&subs, "字幕 1", "名前"), Some("日本語"));
    assert_eq!(info_value(&subs, "字幕 2", "形式"), Some("ASS"));
}

/// Exif（Make / Model / ExposureTime / FNumber / ISO / DateTimeOriginal）入りの小さな JPEG
fn jpeg_with_exif(width: u16, height: u16) -> Vec<u8> {
    // TIFF（ビッグエンディアン）。IFD0 は 8、Exif IFD は 64 から
    let mut tiff = vec![0u8; 154];
    tiff[..8].copy_from_slice(b"MM\0*\0\0\0\x08");
    let entry = |t: &mut Vec<u8>, at: usize, tag: u16, kind: u16, count: u32, value: u32| {
        t[at..at + 2].copy_from_slice(&tag.to_be_bytes());
        t[at + 2..at + 4].copy_from_slice(&kind.to_be_bytes());
        t[at + 4..at + 8].copy_from_slice(&count.to_be_bytes());
        t[at + 8..at + 12].copy_from_slice(&value.to_be_bytes());
    };
    tiff[8..10].copy_from_slice(&3u16.to_be_bytes());
    entry(&mut tiff, 10, 0x010F, 2, 6, 50); // Make
    entry(&mut tiff, 22, 0x0110, 2, 7, 56); // Model
    entry(&mut tiff, 34, 0x8769, 4, 1, 64); // ExifIFDPointer
    tiff[50..56].copy_from_slice(b"Canon\0");
    tiff[56..63].copy_from_slice(b"EOS R5\0");
    tiff[64..66].copy_from_slice(&4u16.to_be_bytes());
    entry(&mut tiff, 66, 0x829A, 5, 1, 118); // ExposureTime
    entry(&mut tiff, 78, 0x829D, 5, 1, 126); // FNumber
    entry(&mut tiff, 90, 0x8827, 3, 1, 400 << 16); // ISO
    entry(&mut tiff, 102, 0x9003, 2, 20, 134); // DateTimeOriginal
    tiff[118..126].copy_from_slice(&[0, 0, 0, 1, 0, 0, 0, 250]);
    tiff[126..134].copy_from_slice(&[0, 0, 0, 28, 0, 0, 0, 10]);
    tiff[134..154].copy_from_slice(b"2024:05:06 07:08:09\0");

    let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    jpeg.extend_from_slice(b"Exif\0\0");
    jpeg.extend_from_slice(&tiff);
    // SOF0（解像度）
    jpeg.extend_from_slice(&[0xFF, 0xC0, 0, 11, 8]);
    jpeg.extend_from_slice(&height.to_be_bytes());
    jpeg.extend_from_slice(&width.to_be_bytes());
    jpeg.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);
    jpeg
}

#[test]
fn info_reads_image_size_and_exif() {
    let dir = test_dir("info-image");
    let jpg = dir.join("photo.jpg");
    fs::write(&jpg, jpeg_with_exif(6000, 4000)).unwrap();
    let info = info_of(&jpg, None);
    assert_eq!(info.kind, Some(MediaKind::Image));
    assert_eq!(info_value(&info, "ファイル", "名前"), Some("photo.jpg"));
    assert_eq!(info_value(&info, "画像", "形式"), Some("JPEG"));
    assert_eq!(
        info_value(&info, "画像", "解像度"),
        Some("6000 × 4000（24 MP）")
    );
    assert_eq!(info_value(&info, "撮影情報", "メーカー"), Some("Canon"));
    assert_eq!(info_value(&info, "撮影情報", "機種"), Some("EOS R5"));
    assert_eq!(info_value(&info, "撮影情報", "露出時間"), Some("1/250 秒"));
    assert_eq!(info_value(&info, "撮影情報", "F 値"), Some("f/2.8"));
    assert_eq!(info_value(&info, "撮影情報", "ISO 感度"), Some("400"));
    assert_eq!(
        info_value(&info, "撮影情報", "撮影日時"),
        Some("2024-05-06 07:08:09")
    );

    // PNG（IHDR だけ）: Exif が無ければ撮影情報の欄は出さない
    let png = dir.join("image.png");
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    bytes.extend_from_slice(&320u32.to_be_bytes());
    bytes.extend_from_slice(&200u32.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    fs::write(&png, bytes).unwrap();
    let info = info_of(&png, None);
    assert_eq!(info_value(&info, "画像", "形式"), Some("PNG"));
    assert_eq!(info_value(&info, "画像", "解像度"), Some("320 × 200"));
    assert_eq!(info_value(&info, "画像", "色"), Some("8 bit / RGBA"));
    assert!(info.sections.iter().all(|s| s.title != "撮影情報"));
    assert!(info.sections.iter().all(|s| s.title != "メタ情報"));
    let _ = fs::remove_dir_all(&dir);
}

fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    out.extend_from_slice(&[0, 0, 0, 0]); // CRC（読み取り側ではスキップする）
    out
}

#[test]
fn info_reads_png_and_jpeg_metadata() {
    use std::io::Write;

    let dir = test_dir("info-image-meta");

    // 1. PNG: tEXt + zTXt + IDAT の後ろに置かれた iTXt（圧縮）+ Raw profile 除外 + XMP
    let png = dir.join("meta.png");
    let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&512u32.to_be_bytes());
    ihdr.extend_from_slice(&768u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_bytes.extend_from_slice(&png_chunk(b"IHDR", &ihdr));

    // tEXt: parameters（複数行）
    png_bytes.extend_from_slice(&png_chunk(
        b"tEXt",
        b"parameters\0masterpiece, best quality\nSteps: 20, Sampler: Euler a",
    ));
    // zTXt: Software（zlib 圧縮）
    let mut ztxt = b"Software\0\0".to_vec();
    let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc.write_all(b"ComfyUI").unwrap();
    ztxt.extend_from_slice(&enc.finish().unwrap());
    png_bytes.extend_from_slice(&png_chunk(b"zTXt", &ztxt));
    // Raw profile type exif はノイズなので省かれること
    png_bytes.extend_from_slice(&png_chunk(
        b"tEXt",
        b"Raw profile type exif\0\nexif\n   10\n4578",
    ));
    // IDAT を挟んでも後ろのチャンクを読めること
    png_bytes.extend_from_slice(&png_chunk(b"IDAT", &[0u8; 64]));
    // iTXt（圧縮あり・UTF-8 日本語）
    let mut itxt = b"prompt\0\x01\x00ja\0\0".to_vec();
    let mut enc2 = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    enc2.write_all("青空と海辺の風景".as_bytes()).unwrap();
    itxt.extend_from_slice(&enc2.finish().unwrap());
    png_bytes.extend_from_slice(&png_chunk(b"iTXt", &itxt));
    // iTXt: XML:com.adobe.xmp（主要項目だけ抜き出す）
    let xmp_xml = r#"<x:xmpmeta><rdf:RDF><rdf:Description xmp:CreatorTool="sView Studio"><dc:subject><rdf:Bag><rdf:li>sky</rdf:li><rdf:li>sea &amp; sun</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let mut xmp_itxt = b"XML:com.adobe.xmp\0\x00\x00\0\0".to_vec();
    xmp_itxt.extend_from_slice(xmp_xml.as_bytes());
    png_bytes.extend_from_slice(&png_chunk(b"iTXt", &xmp_itxt));
    png_bytes.extend_from_slice(&png_chunk(b"IEND", &[]));

    fs::write(&png, png_bytes).unwrap();
    let info = info_of(&png, None);
    assert_eq!(
        info_value(&info, "メタ情報", "parameters"),
        Some("masterpiece, best quality\nSteps: 20, Sampler: Euler a")
    );
    assert_eq!(info_value(&info, "メタ情報", "Software"), Some("ComfyUI"));
    assert_eq!(
        info_value(&info, "メタ情報", "prompt"),
        Some("青空と海辺の風景")
    );
    assert_eq!(
        info_value(&info, "メタ情報", "作成ツール"),
        Some("sView Studio")
    );
    assert_eq!(
        info_value(&info, "メタ情報", "キーワード"),
        Some("sky, sea & sun")
    );
    assert_eq!(info_value(&info, "メタ情報", "Raw profile type exif"), None);

    // 2. JPEG: Exif UserComment（UNICODE / UTF-16BE）+ COM セグメント + APP1 XMP
    let jpg = dir.join("meta.jpg");
    let comment_text = "日本語プロンプト\nSteps: 30";
    let mut user_comment = b"UNICODE\0".to_vec();
    for u in comment_text.encode_utf16() {
        user_comment.extend_from_slice(&u.to_be_bytes());
    }
    // TIFF（ビッグエンディアン）: IFD0 -> ExifIFD -> UserComment (0x9286)
    let mut tiff = vec![0u8; 64 + user_comment.len()];
    tiff[..8].copy_from_slice(b"MM\0*\0\0\0\x08");
    tiff[8..10].copy_from_slice(&1u16.to_be_bytes());
    // ExifIFDPointer (0x8769), LONG(4), count=1, value=26
    tiff[10..12].copy_from_slice(&0x8769u16.to_be_bytes());
    tiff[12..14].copy_from_slice(&4u16.to_be_bytes());
    tiff[14..18].copy_from_slice(&1u32.to_be_bytes());
    tiff[18..22].copy_from_slice(&26u32.to_be_bytes());
    // Exif IFD at 26: 1 entry (UserComment = 0x9286, UNDEFINED = 7, offset = 64)
    tiff[26..28].copy_from_slice(&1u16.to_be_bytes());
    tiff[28..30].copy_from_slice(&0x9286u16.to_be_bytes());
    tiff[30..32].copy_from_slice(&7u16.to_be_bytes());
    tiff[32..36].copy_from_slice(&(user_comment.len() as u32).to_be_bytes());
    tiff[36..40].copy_from_slice(&64u32.to_be_bytes());
    tiff[64..64 + user_comment.len()].copy_from_slice(&user_comment);

    let mut jpeg = vec![0xFF, 0xD8];
    // APP1 Exif
    jpeg.extend_from_slice(&[0xFF, 0xE1]);
    jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    jpeg.extend_from_slice(b"Exif\0\0");
    jpeg.extend_from_slice(&tiff);
    // COM セグメント
    let com = b"JPEG comment line";
    jpeg.extend_from_slice(&[0xFF, 0xFE]);
    jpeg.extend_from_slice(&((com.len() + 2) as u16).to_be_bytes());
    jpeg.extend_from_slice(com);
    // APP1 XMP
    let xmp_payload = [
        b"http://ns.adobe.com/xap/1.0/\0".as_slice(),
        br#"<x:xmpmeta><rdf:RDF><rdf:Description xmp:Rating="5"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Sunset</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    ]
    .concat();
    jpeg.extend_from_slice(&[0xFF, 0xE1]);
    jpeg.extend_from_slice(&((xmp_payload.len() + 2) as u16).to_be_bytes());
    jpeg.extend_from_slice(&xmp_payload);
    // SOF0（解像度）+ EOI
    jpeg.extend_from_slice(&[0xFF, 0xC0, 0, 11, 8]);
    jpeg.extend_from_slice(&400u16.to_be_bytes());
    jpeg.extend_from_slice(&600u16.to_be_bytes());
    jpeg.extend_from_slice(&[1, 1, 0x11, 0, 0xFF, 0xD9]);

    fs::write(&jpg, jpeg).unwrap();
    let info = info_of(&jpg, None);
    assert_eq!(
        info_value(&info, "撮影情報", "コメント"),
        Some(comment_text)
    );
    assert_eq!(
        info_value(&info, "メタ情報", "コメント"),
        Some("JPEG comment line")
    );
    assert_eq!(info_value(&info, "メタ情報", "タイトル"), Some("Sunset"));
    assert_eq!(info_value(&info, "メタ情報", "評価"), Some("5"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn info_reads_image_inside_archive() {
    use std::io::Write;
    let dir = test_dir("info-archive");
    let zip_path = dir.join("book.cbz");
    let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
    zip.start_file("vol1/p001.jpg", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&jpeg_with_exif(800, 600)).unwrap();
    zip.finish().unwrap();
    let info = info_of(&zip_path, Some("vol1/p001.jpg"));
    assert_eq!(info.name, "p001.jpg");
    assert_eq!(
        info_value(&info, "ファイル", "書庫内の場所"),
        Some("vol1/p001.jpg")
    );
    assert_eq!(
        info_value(&info, "画像", "解像度"),
        Some("800 × 600（0.5 MP）")
    );
    assert_eq!(info_value(&info, "撮影情報", "機種"), Some("EOS R5"));
    assert!(
        crate::info::collect_media_info(&zip_path, Some("missing.jpg"), &ArchiveCache::new())
            .is_err()
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn info_reads_audio_properties() {
    // 16 bit / 2 チャンネル / 44.1 kHz の 1 秒の無音 WAV
    let dir = test_dir("info-audio");
    let wav = dir.join("tone.wav");
    let data_len: u32 = 44_100 * 4;
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&44_100u32.to_le_bytes());
    bytes.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    bytes.resize(bytes.len() + data_len as usize, 0);
    fs::write(&wav, bytes).unwrap();
    let info = info_of(&wav, None);
    assert_eq!(info.kind, Some(MediaKind::Audio));
    assert_eq!(info_value(&info, "音声", "コーデック"), Some("PCM (WAV)"));
    assert_eq!(info_value(&info, "音声", "長さ"), Some("0:01"));
    assert_eq!(
        info_value(&info, "音声", "サンプリング周波数"),
        Some("44.1 kHz")
    );
    assert_eq!(info_value(&info, "音声", "ビット深度"), Some("16 bit"));
    assert_eq!(
        info_value(&info, "音声", "チャンネル"),
        Some("2（ステレオ）")
    );
    // タグが無ければタグの欄は出さない
    assert!(info.sections.iter().all(|s| s.title != "タグ"));

    // 中身が壊れていても、ファイルの欄は出して理由を添える
    let broken = dir.join("broken.mp3");
    fs::write(&broken, b"not audio").unwrap();
    let info = info_of(&broken, None);
    assert_eq!(info_value(&info, "ファイル", "名前"), Some("broken.mp3"));
    assert!(info.warning.is_some());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn read_zip_bounded_enforces_actual_size_limit() {
    // 上限以内はそのまま読める
    let ok = crate::archive::read_zip_bounded(std::io::Cursor::new(b"hello"), 5, "a.png", 10)
        .expect("上限以内は成功するはず");
    assert_eq!(ok, b"hello");

    // 申告サイズが上限を超える場合は即座に拒否される
    let err = crate::archive::read_zip_bounded(std::io::Cursor::new(b"hi"), 11, "big.png", 10)
        .unwrap_err();
    assert!(err.contains("大きすぎます"));

    // ヘッダの申告サイズが小さくても、実展開バイト数が上限を超えたら打ち切る（Zip Bomb 対策）
    let mut cursor = std::io::Cursor::new(vec![b'x'; 100]);
    let err = crate::archive::read_zip_bounded(&mut cursor, 4, "bomb.png", 10).unwrap_err();
    assert!(err.contains("大きすぎます"));
    // max_bytes + 1 バイトで読み込みを止めており、残りまで展開しないこと
    assert_eq!(cursor.position(), 11);
}

#[test]
fn sanitize_dialog_text_strips_smart_quotes() {
    let sanitized =
        sanitize_dialog_text("失敗: \u{2018}test\u{2019} \u{201C}foo\u{201D} \u{201A}bar\u{201B}");
    assert_eq!(sanitized, "失敗: test foo bar");
}

#[test]
fn ffmpeg_normalize_input_path_trims_and_unquotes() {
    use crate::ffmpeg::normalize_input_path;

    assert_eq!(normalize_input_path(""), "");
    assert_eq!(normalize_input_path("   "), "");
    assert_eq!(
        normalize_input_path("  /opt/homebrew/bin/ffmpeg  "),
        "/opt/homebrew/bin/ffmpeg"
    );
    assert_eq!(
        normalize_input_path("\"C:\\ffmpeg\\bin\\ffmpeg.exe\""),
        "C:\\ffmpeg\\bin\\ffmpeg.exe"
    );
    assert_eq!(
        normalize_input_path("  '/usr/local/bin/ffmpeg'  "),
        "/usr/local/bin/ffmpeg"
    );
    // 片側だけの引用符は剥がさない
    assert_eq!(normalize_input_path("\"unbalanced"), "\"unbalanced");
}

#[test]
fn ffmpeg_parse_version_handles_valid_and_wrong_binaries() {
    use crate::ffmpeg::parse_ffmpeg_version;

    let (ver, line) = parse_ffmpeg_version(
        "ffmpeg version 7.1.1 Copyright (c) 2000-2024 the FFmpeg developers\nbuilt with clang\n",
    )
    .expect("標準の FFmpeg 出力を認識できるはず");
    assert_eq!(ver, "7.1.1");
    assert_eq!(
        line,
        "ffmpeg version 7.1.1 Copyright (c) 2000-2024 the FFmpeg developers"
    );

    let (ver, _) = parse_ffmpeg_version(
        "\n  ffmpeg version N-117890-g1234567890-20241120 Copyright (c) 2000-2024\n",
    )
    .expect("git ビルドのバージョン文字列も認識できるはず");
    assert_eq!(ver, "N-117890-g1234567890-20241120");

    let (summary, detail) =
        parse_ffmpeg_version("ffprobe version 7.1.1 Copyright (c) 2007-2024").unwrap_err();
    assert!(summary.contains("ffprobe"));
    assert!(detail.contains("ffmpeg"));

    let (summary, _) =
        parse_ffmpeg_version("ffplay version 7.1.1 Copyright (c) 2003-2024").unwrap_err();
    assert!(summary.contains("ffplay"));

    let (summary, _) = parse_ffmpeg_version("GNU bash, version 5.2.21").unwrap_err();
    assert!(summary.contains("FFmpeg ではない"));

    assert!(parse_ffmpeg_version("   \n\n").is_err());
}

#[test]
fn ffmpeg_parse_muxers_and_encoders_extract_expected_capabilities() {
    use crate::ffmpeg::{parse_encoders, parse_mp4_muxer};

    let muxers = "\
File formats:
 D. = Demuxing supported
 .E = Muxing supported
 --
  E matroska        Matroska
  E mp4             MP4 (MPEG-4 Part 14)
  E webm            WebM
";
    assert!(parse_mp4_muxer(muxers));

    // FFmpeg 7 以降（3 列フラグ・"---" 区切り）でも mp4 出力を検出できること
    let muxers_v7 = "\
File formats:
 D.. = Demuxing supported
 .E. = Muxing supported
 ..d = Is a device
 ---
  E  matroska        Matroska
  E  mp4             MP4 (MPEG-4 Part 14)
";
    assert!(parse_mp4_muxer(muxers_v7));

    let no_mp4 = "\
File formats:
 --
  E matroska        Matroska
  E webm            WebM
";
    assert!(!parse_mp4_muxer(no_mp4));

    let encoders = "\
Encoders:
 V..... = Video
 A..... = Audio
 S..... = Subtitle
 ------
 V....D libx264              libx264 H.264 / AVC
 V....D h264_nvenc           NVIDIA NVENC H.264 encoder
 V....D h264_videotoolbox    VideoToolbox H.264 Encoder
 A....D libopus              libopus Opus
 A....D aac                  AAC (Advanced Audio Coding)
 S..... srt                  SubRip subtitle
";
    let (hw, sw, audio) = parse_encoders(encoders);
    assert_eq!(hw, vec!["h264_videotoolbox", "h264_nvenc"]);
    assert_eq!(sw, vec!["libx264"]);
    assert_eq!(audio, vec!["aac", "libopus"]);
}

#[test]
fn ffmpeg_check_path_rejects_empty_missing_and_directory() {
    use std::time::Duration;

    use crate::ffmpeg::check_ffmpeg_path;

    let empty = check_ffmpeg_path("   ", Duration::from_secs(1));
    assert!(!empty.ok);
    assert!(empty.error.is_some());

    let dir = test_dir("ffmpeg_validate");
    let missing = check_ffmpeg_path(
        &dir.join("no-such-ffmpeg").to_string_lossy(),
        Duration::from_secs(1),
    );
    assert!(!missing.ok);
    assert!(missing.summary.contains("見つかりません"));

    let is_dir = check_ffmpeg_path(&dir.to_string_lossy(), Duration::from_secs(1));
    assert!(!is_dir.ok);
    assert!(is_dir.summary.contains("実行ファイルではありません"));

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn ffmpeg_check_path_runs_script_and_enforces_timeout() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    use crate::ffmpeg::check_ffmpeg_path;

    let dir = test_dir("ffmpeg_exec");

    // 正常な偽 ffmpeg スクリプト
    let fake_ffmpeg = dir.join("ffmpeg");
    fs::write(
        &fake_ffmpeg,
        "#!/bin/sh\n\
         case \"$2\" in\n\
           -version)\n\
             echo 'ffmpeg version 7.1.1 Copyright (c) 2000-2024 the FFmpeg developers'\n\
             ;;\n\
           -muxers)\n\
             printf 'File formats:\\n --\\n  E mp4 MP4\\n'\n\
             ;;\n\
           -encoders)\n\
             printf 'Encoders:\\n ------\\n V....D h264_videotoolbox VT\\n V....D libx264 x264\\n A....D aac AAC\\n'\n\
             ;;\n\
         esac\n",
    )
    .unwrap();
    fs::set_permissions(&fake_ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();

    let res = check_ffmpeg_path(&fake_ffmpeg.to_string_lossy(), Duration::from_secs(3));
    assert!(res.ok, "unexpected error: {:?}", res.error);
    assert_eq!(res.version.as_deref(), Some("7.1.1"));
    let cap = res.capabilities.expect("capabilities があるはず");
    assert!(cap.mp4_muxer);
    assert_eq!(cap.video_hw_encoders, vec!["h264_videotoolbox"]);
    assert_eq!(cap.video_sw_encoders, vec!["libx264"]);
    assert_eq!(cap.audio_encoders, vec!["aac"]);

    // 実行権限が無いファイルは実行前に拒否される
    let no_exec = dir.join("no_exec");
    fs::write(&no_exec, "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(&no_exec, fs::Permissions::from_mode(0o644)).unwrap();
    let res = check_ffmpeg_path(&no_exec.to_string_lossy(), Duration::from_secs(1));
    assert!(!res.ok);
    assert!(res.summary.contains("実行権限"));

    // ffprobe を誤指定した場合
    let fake_ffprobe = dir.join("ffprobe");
    fs::write(
        &fake_ffprobe,
        "#!/bin/sh\necho 'ffprobe version 7.1.1 Copyright (c) 2007-2024'\n",
    )
    .unwrap();
    fs::set_permissions(&fake_ffprobe, fs::Permissions::from_mode(0o755)).unwrap();
    let res = check_ffmpeg_path(&fake_ffprobe.to_string_lossy(), Duration::from_secs(2));
    assert!(!res.ok);
    assert!(res.summary.contains("ffprobe"));

    // 異常終了するプログラム
    let failing = dir.join("failing");
    fs::write(&failing, "#!/bin/sh\necho 'bad arg' >&2\nexit 2\n").unwrap();
    fs::set_permissions(&failing, fs::Permissions::from_mode(0o755)).unwrap();
    let res = check_ffmpeg_path(&failing.to_string_lossy(), Duration::from_secs(2));
    assert!(!res.ok);
    assert!(res.error.as_deref().unwrap_or("").contains("bad arg"));

    // 応答が返らないプログラムはタイムアウトで打ち切る
    let hanging = dir.join("hanging");
    fs::write(&hanging, "#!/bin/sh\nsleep 10\n").unwrap();
    fs::set_permissions(&hanging, fs::Permissions::from_mode(0o755)).unwrap();
    let res = check_ffmpeg_path(&hanging.to_string_lossy(), Duration::from_millis(150));
    assert!(!res.ok);
    assert!(res.summary.contains("応答がありません"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ffmpeg_parse_duration_and_probe_output() {
    use crate::ffmpeg_stream::{parse_ffmpeg_duration, parse_probe_output};

    assert!((parse_ffmpeg_duration("01:02:03.50, start: 0.000000").unwrap() - 3723.5).abs() < 1e-6);
    assert_eq!(parse_ffmpeg_duration("N/A, bitrate: N/A"), None);
    assert_eq!(parse_ffmpeg_duration("00:00:00.00"), None);

    let stderr = "\
Input #0, matroska,webm, from 'sample.mkv':
  Duration: 00:02:15.40, start: 0.000000, bitrate: 4200 kb/s
  Stream #0:0: Video: mjpeg, yuvj444p, 600x600, 90k tbn (attached pic)
  Stream #0:1(eng): Video: mpeg4 (Simple Profile), yuv420p, 853x480 [SAR 1:1 DAR 853:480], 23.98 fps, 23.98 tbr, 1k tbn
  Stream #0:2(jpn): Audio: ac3, 48000 Hz, 5.1(side), fltp, 384 kb/s (default)
    Metadata:
      title           : 日本語 5.1ch
  Stream #0:3(und): Audio: dts (DTS), 48000 Hz, stereo, fltp
";
    let probed = parse_probe_output(stderr);
    assert!((probed.duration.unwrap() - 135.4).abs() < 1e-6);
    assert!(probed.has_video);
    assert!(probed.video_odd_size);
    assert!((probed.video_fps.unwrap() - 23.98).abs() < 1e-3);
    assert_eq!(probed.audio_tracks.len(), 2);
    assert_eq!(probed.audio_tracks[0].language.as_deref(), Some("jpn"));
    assert_eq!(probed.audio_tracks[0].codec, "AC3");
    assert_eq!(probed.audio_tracks[0].name.as_deref(), Some("日本語 5.1ch"));
    assert!(probed.audio_tracks[0].default);
    assert_eq!(
        probed.audio_tracks[0].codec_string.as_deref(),
        Some("mp4a.40.2")
    );
    assert_eq!(probed.audio_tracks[1].language, None);
    assert_eq!(probed.audio_tracks[1].codec, "DTS");
    assert!(!probed.audio_tracks[1].default);
}

#[test]
fn ffmpeg_build_args_respects_seek_audio_and_odd_size() {
    use crate::ffmpeg_stream::build_ffmpeg_args;

    let args = build_ffmpeg_args(
        Path::new("/tmp/video.mkv"),
        12.5,
        Some(1),
        "libx264",
        Some("aac"),
        Some(120.0),
        true,
    );
    let ss_pos = args.iter().position(|a| a == "-ss").unwrap();
    let i_pos = args.iter().position(|a| a == "-i").unwrap();
    assert!(ss_pos < i_pos, "-ss は高速シークのため -i より前に置く");
    assert_eq!(args[ss_pos + 1], "12.500");
    assert!(args.windows(2).any(|w| w == ["-map", "0:a:1"]));
    assert!(args.windows(2).any(|w| w == ["-c:a", "aac"]));
    assert!(
        args.windows(2)
            .any(|w| w == ["-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"])
    );
    assert!(args.windows(2).any(|w| w == ["-g", "60"]));
    assert_eq!(args.last().map(String::as_str), Some("pipe:1"));

    // 偶数サイズ・シークなし・音声なし
    let args2 = build_ffmpeg_args(
        Path::new("/tmp/video.mp4"),
        0.0,
        None,
        "h264_videotoolbox",
        None,
        None,
        false,
    );
    assert!(!args2.iter().any(|a| a == "-ss"));
    assert!(!args2.iter().any(|a| a == "-vf"));
    assert!(args2.iter().any(|a| a == "-an"));
    assert!(args2.windows(2).any(|w| w == ["-g", "30"]));
}

#[test]
fn ffmpeg_mp4_box_read_moov_parse_and_tfdt_shift() {
    use crate::ffmpeg_stream::{parse_moov_info, read_mp4_box, shift_moof_tfdt};

    // 最小の moov（track 1: avc1 + avcC (64 00 1F), timescale 90000 / track 2: mp4a, timescale 48000）
    let mut tkhd1 = vec![0u8; 20];
    tkhd1[8..12].copy_from_slice(&1u32.to_be_bytes());
    let tkhd1_box = mp4_full_box(b"tkhd", 0, 3, &tkhd1);
    let mut mdhd1 = vec![0u8; 20];
    mdhd1[8..12].copy_from_slice(&90_000u32.to_be_bytes());
    let mdhd1_box = mp4_full_box(b"mdhd", 0, 0, &mdhd1);
    let mut avc1_body = vec![0u8; 78];
    avc1_body.extend(mp4_box(b"avcC", &[1, 0x64, 0x00, 0x1F, 0xFF]));
    let mut stsd1_body = 1u32.to_be_bytes().to_vec();
    stsd1_body.extend(mp4_box(b"avc1", &avc1_body));
    let stsd1 = mp4_full_box(b"stsd", 0, 0, &stsd1_body);
    let mdia1 = mp4_box(
        b"mdia",
        &[mdhd1_box, mp4_box(b"minf", &mp4_box(b"stbl", &stsd1))].concat(),
    );
    let trak1 = mp4_box(b"trak", &[tkhd1_box, mdia1].concat());

    let mut tkhd2 = vec![0u8; 20];
    tkhd2[8..12].copy_from_slice(&2u32.to_be_bytes());
    let tkhd2_box = mp4_full_box(b"tkhd", 0, 3, &tkhd2);
    let mut mdhd2 = vec![0u8; 20];
    mdhd2[8..12].copy_from_slice(&48_000u32.to_be_bytes());
    let mdhd2_box = mp4_full_box(b"mdhd", 0, 0, &mdhd2);
    let mut stsd2_body = 1u32.to_be_bytes().to_vec();
    stsd2_body.extend(mp4_box(b"mp4a", &[0u8; 28]));
    let stsd2 = mp4_full_box(b"stsd", 0, 0, &stsd2_body);
    let mdia2 = mp4_box(
        b"mdia",
        &[mdhd2_box, mp4_box(b"minf", &mp4_box(b"stbl", &stsd2))].concat(),
    );
    let trak2 = mp4_box(b"trak", &[tkhd2_box, mdia2].concat());

    let ftyp = mp4_box(b"ftyp", b"iso5\x00\x00\x02\x00iso5mp41");
    let moov = mp4_box(b"moov", &[trak1, trak2].concat());

    // moof（track 1: tfdt v1 = 1000 / track 2: tfdt v0 = 500）
    let traf1 = mp4_box(
        b"traf",
        &[
            mp4_full_box(b"tfhd", 0, 0, &1u32.to_be_bytes()),
            mp4_full_box(b"tfdt", 1, 0, &1_000u64.to_be_bytes()),
        ]
        .concat(),
    );
    let traf2 = mp4_box(
        b"traf",
        &[
            mp4_full_box(b"tfhd", 0, 0, &2u32.to_be_bytes()),
            mp4_full_box(b"tfdt", 0, 0, &500u32.to_be_bytes()),
        ]
        .concat(),
    );
    let moof = mp4_box(b"moof", &[traf1, traf2].concat());
    let mdat = mp4_box(b"mdat", &[1, 2, 3, 4]);

    let stream_bytes = [ftyp.clone(), moov.clone(), moof.clone(), mdat.clone()].concat();
    let mut cursor = std::io::Cursor::new(stream_bytes);
    assert_eq!(read_mp4_box(&mut cursor).unwrap(), Some((*b"ftyp", ftyp)));
    let (k_moov, b_moov) = read_mp4_box(&mut cursor).unwrap().unwrap();
    assert_eq!(&k_moov, b"moov");
    let info = parse_moov_info(&b_moov);
    assert_eq!(info.video_codec, "avc1.64001F");
    assert!(info.has_audio);
    assert_eq!(info.timescales, vec![(1, 90_000), (2, 48_000)]);

    let (k_moof, mut b_moof) = read_mp4_box(&mut cursor).unwrap().unwrap();
    assert_eq!(&k_moof, b"moof");
    let orig_len = b_moof.len();
    shift_moof_tfdt(&mut b_moof, &info.timescales, 10.0);
    assert_eq!(b_moof.len(), orig_len);

    // track 1 (v1): 1000 + 10 * 90000 = 901000
    // track 2 (v0): 500 + 10 * 48000 = 480500
    let mut found_v1 = false;
    let mut found_v0 = false;
    let mut pos = 8;
    while pos + 8 <= b_moof.len() {
        let size = u32::from_be_bytes(b_moof[pos..pos + 4].try_into().unwrap()) as usize;
        if &b_moof[pos + 4..pos + 8] == b"traf" {
            let traf = &b_moof[pos + 8..pos + size];
            let mut tpos = 0;
            while tpos + 8 <= traf.len() {
                let tsize = u32::from_be_bytes(traf[tpos..tpos + 4].try_into().unwrap()) as usize;
                if &traf[tpos + 4..tpos + 8] == b"tfdt" {
                    if traf[tpos + 8] == 1 {
                        let v = u64::from_be_bytes(traf[tpos + 12..tpos + 20].try_into().unwrap());
                        assert_eq!(v, 901_000);
                        found_v1 = true;
                    } else {
                        let v = u32::from_be_bytes(traf[tpos + 12..tpos + 16].try_into().unwrap());
                        assert_eq!(v, 480_500);
                        found_v0 = true;
                    }
                }
                tpos += tsize;
            }
        }
        pos += size;
    }
    assert!(found_v1 && found_v0);

    assert_eq!(read_mp4_box(&mut cursor).unwrap(), Some((*b"mdat", mdat)));
    assert_eq!(read_mp4_box(&mut cursor).unwrap(), None);
}

#[cfg(unix)]
#[test]
fn ffmpeg_stream_open_fallback_seek_and_cancel() {
    use std::os::unix::fs::PermissionsExt;

    use crate::ffmpeg_stream::{FfmpegEncoderCache, FfmpegStream};

    let dir = test_dir("ffmpeg_stream_e2e");

    // 最小の fMP4 ペイロードをファイルに書き、偽 ffmpeg がそれを stdout に流すようにする
    let mut tkhd = vec![0u8; 20];
    tkhd[8..12].copy_from_slice(&1u32.to_be_bytes());
    let mut mdhd = vec![0u8; 20];
    mdhd[8..12].copy_from_slice(&90_000u32.to_be_bytes());
    let mut avc1_body = vec![0u8; 78];
    avc1_body.extend(mp4_box(b"avcC", &[1, 0x4D, 0x40, 0x1F, 0xFF]));
    let mut stsd_body = 1u32.to_be_bytes().to_vec();
    stsd_body.extend(mp4_box(b"avc1", &avc1_body));
    let mdia = mp4_box(
        b"mdia",
        &[
            mp4_full_box(b"mdhd", 0, 0, &mdhd),
            mp4_box(
                b"minf",
                &mp4_box(b"stbl", &mp4_full_box(b"stsd", 0, 0, &stsd_body)),
            ),
        ]
        .concat(),
    );
    let trak = mp4_box(
        b"trak",
        &[mp4_full_box(b"tkhd", 0, 3, &tkhd), mdia].concat(),
    );
    let ftyp = mp4_box(b"ftyp", b"iso5\x00\x00\x02\x00iso5mp41");
    let moov = mp4_box(b"moov", &trak);
    let traf = mp4_box(
        b"traf",
        &[
            mp4_full_box(b"tfhd", 0, 0, &1u32.to_be_bytes()),
            mp4_full_box(b"tfdt", 1, 0, &0u64.to_be_bytes()),
        ]
        .concat(),
    );
    let moof = mp4_box(b"moof", &traf);
    let mdat = mp4_box(b"mdat", &[0xAA, 0xBB, 0xCC, 0xDD]);
    let fmp4_bin = dir.join("out.fmp4");
    fs::write(
        &fmp4_bin,
        [&ftyp[..], &moov[..], &moof[..], &mdat[..]].concat(),
    )
    .unwrap();

    // 1 つ目のエンコーダ（libx264）を意図的に失敗させ、2 つ目（libopenh264）へフォールバックさせる偽 ffmpeg
    let fake_ffmpeg = dir.join("ffmpeg");
    let script = format!(
        "#!/bin/sh\n\
         case \"$*\" in\n\
           *-muxers*)\n\
             printf 'File formats:\\n --\\n  E mp4 MP4\\n'\n\
             exit 0\n\
             ;;\n\
           *-encoders*)\n\
             printf 'Encoders:\\n ------\\n V....D libx264 x264\\n V....D libopenh264 openh264\\n A....D aac AAC\\n'\n\
             exit 0\n\
             ;;\n\
           *-f\\ mp4*)\n\
             case \"$*\" in\n\
               *libx264*)\n\
                 echo 'simulated encoder failure' >&2\n\
                 exit 1\n\
                 ;;\n\
             esac\n\
             cat '{}'\n\
             exit 0\n\
             ;;\n\
           *-i*)\n\
             printf 'Input #0, matroska:\\n  Duration: 00:01:00.00, start: 0.000000\\n  Stream #0:0: Video: mpeg4, yuv420p, 1280x720, 30 fps\\n' >&2\n\
             exit 1\n\
             ;;\n\
         esac\n",
        fmp4_bin.display()
    );
    fs::write(&fake_ffmpeg, script).unwrap();
    fs::set_permissions(&fake_ffmpeg, fs::Permissions::from_mode(0o755)).unwrap();

    let dummy_video = dir.join("sample.mkv");
    fs::write(&dummy_video, b"dummy").unwrap();

    let cache = FfmpegEncoderCache::new();
    let (mut stream, opened) = FfmpegStream::open(&fake_ffmpeg, &cache, &dummy_video, None, false)
        .expect("フォールバックで開けるはず");
    assert_eq!(opened.video_codec, "avc1.4D401F");
    assert_eq!(opened.audio_codec, None);
    assert!(opened.transcoded);
    assert!((opened.duration.unwrap() - 60.0).abs() < 1e-6);

    // 動作したエンコーダ（libopenh264）がキャッシュに記憶されていること
    let cached_enc = cache
        .0
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|c| c.working_video_encoder.clone());
    assert_eq!(cached_enc.as_deref(), Some("libopenh264"));

    // init と最初の断片・EOF が読めること
    assert!(!stream.init_segment().is_empty());
    let frag1 = stream.read_fragment().unwrap();
    assert_eq!(frag1.len(), moof.len() + mdat.len());
    assert!(stream.read_fragment().unwrap().is_empty());

    // シーク後に tfdt がシフトされた断片が読めること
    let seeked = stream.seek(5.0).unwrap();
    assert!((seeked - 5.0).abs() < 1e-6);
    let frag2 = stream.read_fragment().unwrap();
    assert_eq!(frag2.len(), moof.len() + mdat.len());
    // moof の先頭から tfdt v1（offset 8+8+16+12 = 44..52）が 5 * 90000 = 450000 になっていること
    let tfdt_pos = frag2.windows(4).position(|w| w == b"tfdt").unwrap();
    let shifted = u64::from_be_bytes(frag2[tfdt_pos + 8..tfdt_pos + 16].try_into().unwrap());
    assert_eq!(shifted, 450_000);

    // cancel 後は空を返すこと
    stream.control().cancel();
    assert!(stream.read_fragment().unwrap().is_empty());

    drop(stream);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ffmpeg_args_video_copy_skips_reencode_flags() {
    use crate::ffmpeg_stream::build_ffmpeg_args;
    let args = build_ffmpeg_args(
        Path::new("/tmp/movie.mp4"),
        10.0,
        Some(1),
        "copy",
        Some("aac"),
        Some(30.0),
        true,
    );
    assert!(args.windows(2).any(|w| w == ["-c:v", "copy"]));
    assert!(args.windows(2).any(|w| w == ["-map", "0:a:1"]));
    assert!(args.windows(2).any(|w| w == ["-c:a", "aac"]));
    assert!(
        !args
            .iter()
            .any(|a| a == "-pix_fmt" || a == "-vf" || a == "-g")
    );
}

#[test]
fn ffmpeg_media_parses_chapters_audio_and_text_subtitles() {
    use crate::ffmpeg_media::{
        format_chapter_time, is_text_subtitle_codec, parse_video_metadata, parse_vtt_timestamp,
        parse_webvtt,
    };

    let stderr = "\
Input #0, matroska,webm, from 'sample.mkv':
  Duration: 01:02:03.50, start: 0.000000, bitrate: 1500 kb/s
  Chapters:
    Chapter #0:0: start 0.000000, end 90.000000
      Metadata:
        title           : オープニング
    Chapter #0:1: start 90.000000, end 1200.500000
      Metadata:
        title           : 本編
    Chapter #0:2: start 1200.500000, end 1500.000000
  Stream #0:0: Video: hevc (Main 10), yuv420p10le, 1920x1080
  Stream #0:1(jpn): Audio: ac3, 48000 Hz, 5.1, fltp (default)
    Metadata:
      title           : 日本語 5.1ch
  Stream #0:2(eng): Audio: aac (LC), 48000 Hz, stereo, fltp
  Stream #0:3(jpn): Subtitle: subrip (default)
    Metadata:
      title           : 日本語字幕
  Stream #0:4(eng): Subtitle: hdmv_pgs_subtitle
  Stream #0:5(eng): Subtitle: mov_text
";

    let meta = parse_video_metadata(stderr);
    assert_eq!(meta.chapters.len(), 3);
    assert_eq!(meta.chapters[0].title, "オープニング");
    assert!((meta.chapters[0].start - 0.0).abs() < 1e-6);
    assert_eq!(meta.chapters[1].title, "本編");
    assert!((meta.chapters[1].start - 90.0).abs() < 1e-6);
    assert_eq!(meta.chapters[2].title, "チャプター 3");

    assert_eq!(meta.audio_tracks.len(), 2);
    assert_eq!(meta.audio_tracks[0].name.as_deref(), Some("日本語 5.1ch"));
    assert_eq!(meta.audio_tracks[0].language.as_deref(), Some("jpn"));
    assert!(meta.audio_tracks[0].default);
    assert_eq!(meta.audio_tracks[1].language.as_deref(), Some("eng"));

    // 画像字幕（hdmv_pgs_subtitle）は除外され、テキスト字幕のみ残る
    assert_eq!(meta.subtitle_tracks.len(), 2);
    assert_eq!(meta.subtitle_tracks[0].index, 0);
    assert_eq!(meta.subtitle_tracks[0].name, "日本語字幕");
    assert_eq!(meta.subtitle_tracks[0].language, "jpn");
    assert_eq!(meta.subtitle_tracks[0].codec, "SUBRIP");
    assert_eq!(meta.subtitle_tracks[1].index, 2);
    assert_eq!(meta.subtitle_tracks[1].codec, "MOV_TEXT");

    assert!(is_text_subtitle_codec("subrip"));
    assert!(is_text_subtitle_codec("ass"));
    assert!(is_text_subtitle_codec("mov_text"));
    assert!(!is_text_subtitle_codec("hdmv_pgs_subtitle"));
    assert!(!is_text_subtitle_codec("dvd_subtitle"));

    assert_eq!(format_chapter_time(0.0), "0:00");
    assert_eq!(format_chapter_time(90.0), "1:30");
    assert_eq!(format_chapter_time(3723.0), "1:02:03");

    assert!((parse_vtt_timestamp("00:01:02.500").unwrap() - 62.5).abs() < 1e-6);
    assert!((parse_vtt_timestamp("02:03.250").unwrap() - 123.25).abs() < 1e-6);

    let vtt = "\u{feff}WEBVTT\n\n\
1\n\
00:00:01.000 --> 00:00:03.500 align:center\n\
<b>こんにちは</b>\n\
2行目\n\n\
NOTE コメント行\n\n\
00:05.000 --> 00:07.250\n\
&lt;テスト&gt; &amp; OK\n";
    let cues = parse_webvtt(vtt);
    assert_eq!(cues.len(), 2);
    assert!((cues[0].start - 1.0).abs() < 1e-6);
    assert!((cues[0].end - 3.5).abs() < 1e-6);
    assert_eq!(cues[0].text, "<b>こんにちは</b>\n2行目");
    assert!((cues[1].start - 5.0).abs() < 1e-6);
    assert_eq!(cues[1].text, "&lt;テスト&gt; &amp; OK");
}
