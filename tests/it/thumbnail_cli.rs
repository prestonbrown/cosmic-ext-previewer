// SPDX-License-Identifier: GPL-3.0-only

//! The `--thumbnail` mode as a file manager runs it: a child process that
//! writes one PNG or fails without leaving a file.

use cosmic_ext_previewer::thumbnail::{self, Kind};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_cosmic-ext-previewer");
const KEYFILE: &str = include_str!("../../res/io.github.prestonbrown.cosmic-ext-previewer.thumbnailer");

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(rel)
}

/// A binary STL of `n` small tetrahedra spread along X.
fn write_stl(path: &Path, n: u32) {
    let tet: [[[f32; 3]; 3]; 4] = [
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [[0.0, 0.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    ];
    let mut bytes = vec![0u8; 80];
    bytes.extend_from_slice(&(n * 4).to_le_bytes());
    for i in 0..n {
        for tri in tet {
            bytes.extend_from_slice(&[0u8; 12]);
            for v in tri {
                let moved = [
                    v[0] + (i % 1000) as f32 * 1.5,
                    v[1] + (i / 1000) as f32 * 1.5,
                    v[2],
                ];
                for c in moved {
                    bytes.extend_from_slice(&c.to_le_bytes());
                }
            }
            bytes.extend_from_slice(&[0u8; 2]);
        }
    }
    std::fs::write(path, bytes).unwrap();
}

fn thumbnail_cmd(input: &Path, output: &Path, size: u32) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.arg("--thumbnail")
        .arg(input)
        .arg(output)
        .arg(size.to_string());
    // No display and no session bus: the mode must not need either.
    cmd.env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS");
    cmd
}

fn run(cmd: &mut Command) -> (Output, Duration) {
    let start = Instant::now();
    let out = cmd.output().expect("spawn cosmic-ext-previewer");
    (out, start.elapsed())
}

/// The PNG's size, asserting it has some variation (is not one flat colour).
fn png_size(path: &Path) -> (u32, u32) {
    let img = image::open(path).expect("output is a PNG").to_rgba8();
    let first = img.get_pixel(0, 0);
    assert!(
        img.pixels().any(|p| p != first),
        "thumbnail is one flat colour"
    );
    img.dimensions()
}

#[test]
fn writes_a_png_within_size_for_stl_gltf_and_woff2() {
    let dir = tempfile::tempdir().unwrap();
    let stl = dir.path().join("part.stl");
    write_stl(&stl, 3);
    let cases = [
        stl,
        repo("tests/fixtures/mesh/triangle.glb"),
        repo("tests/fixtures/mesh/scene.gltf"),
        repo("assets/test-font-subset.woff2"),
    ];
    for input in cases {
        for size in [64u32, 256] {
            let out = dir.path().join(format!("out-{size}.png"));
            let (res, _) = run(&mut thumbnail_cmd(&input, &out, size));
            assert!(res.status.success(), "{input:?}: {res:?}");
            let (w, h) = png_size(&out);
            assert!(
                w <= size && h <= size && w.max(h) > 0,
                "{input:?}: {w}x{h} for {size}"
            );
            std::fs::remove_file(&out).unwrap();
        }
    }
}

#[cfg(feature = "heic")]
#[test]
fn writes_a_png_within_size_for_heic() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(&repo("assets/test.heic"), &out, 32));
    assert!(res.status.success(), "{res:?}");
    let (w, h) = image::image_dimensions(&out).unwrap();
    assert!(w <= 32 && h <= 32 && w > 0 && h > 0);
}

#[cfg(feature = "heic")]
#[test]
fn writes_a_png_within_size_for_avif() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(&repo("assets/test.avif"), &out, 32));
    assert!(res.status.success(), "{res:?}");
    let (w, h) = image::image_dimensions(&out).unwrap();
    assert!(w <= 32 && h <= 32 && w > 0 && h > 0);
}

#[test]
fn writes_a_png_within_size_for_jpeg_xl() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(&repo("assets/test.jxl"), &out, 32));
    assert!(res.status.success(), "{res:?}");
    assert_eq!(image::image_dimensions(&out).unwrap(), (32, 21));
}

/// A TIFF-structured RAW whose only content is a JPEG preview, left half red.
fn write_raw(path: &Path, w: u32, h: u32, orientation: u16) {
    let mut jpeg = Vec::new();
    let img = image::RgbImage::from_fn(w, h, |x, _| {
        if x < w / 2 {
            image::Rgb([255, 0, 0])
        } else {
            image::Rgb([0, 0, 255])
        }
    });
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode_image(&img)
        .unwrap();
    let ifd_len = 2 + 3 * 12 + 4;
    let mut f = b"II*\0\x08\0\0\0".to_vec();
    f.extend_from_slice(&3u16.to_le_bytes());
    for (tag, kind, value) in [
        (0x0112u16, 3u16, u32::from(orientation)),
        (0x0201, 4, (8 + ifd_len) as u32),
        (0x0202, 4, jpeg.len() as u32),
    ] {
        f.extend_from_slice(&tag.to_le_bytes());
        f.extend_from_slice(&kind.to_le_bytes());
        f.extend_from_slice(&1u32.to_le_bytes());
        f.extend_from_slice(&value.to_le_bytes());
    }
    f.extend_from_slice(&[0; 4]);
    f.extend(jpeg);
    std::fs::write(path, f).unwrap();
}

#[test]
fn a_raw_thumbnail_is_its_preview_scaled_and_upright() {
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("shot.nef");
    // 128x64 preview, orientation 6 (rotate 90 clockwise): upright is 64x128.
    write_raw(&raw, 128, 64, 6);
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(&raw, &out, 32));
    assert!(res.status.success(), "{res:?}");
    let thumb = image::open(&out).unwrap().to_rgb8();
    assert_eq!((thumb.width(), thumb.height()), (16, 32));
    let top = thumb.get_pixel(8, 4).0;
    let bottom = thumb.get_pixel(8, 28).0;
    assert!(top[0] > 200 && top[2] < 60, "top {top:?}");
    assert!(bottom[2] > 200 && bottom[0] < 60, "bottom {bottom:?}");
}

#[test]
fn raw_jxl_and_avif_types_dispatch_to_their_renderers() {
    for mime in cosmic_ext_previewer::viewers::raw::MIME_TYPES {
        assert_eq!(thumbnail::kind_for_mime(mime), Some(Kind::Raw), "{mime}");
        assert!(keyfile_mimes().contains(mime), "{mime} not in the keyfile");
    }
    assert_eq!(thumbnail::kind_for_mime("image/jxl"), Some(Kind::Jxl));
    assert_eq!(thumbnail::kind_for_mime("image/avif"), Some(Kind::Heif));
}

#[test]
fn a_sliced_3mf_without_a_mesh_shows_its_plate_picture() {
    let dir = tempfile::tempdir().unwrap();
    let mut plate = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(400, 200, image::Rgba([10, 200, 10, 255]))
        .write_to(&mut plate, image::ImageFormat::Png)
        .unwrap();
    let sliced = dir.path().join("plate.gcode.3mf");
    let mut w = zip::ZipWriter::new(std::fs::File::create(&sliced).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    w.start_file("Metadata/plate_1.png", opts).unwrap();
    std::io::Write::write_all(&mut w, plate.get_ref()).unwrap();
    w.start_file("Metadata/plate_1.gcode", opts).unwrap();
    std::io::Write::write_all(&mut w, b"G28").unwrap();
    w.finish().unwrap();
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(&sliced, &out, 128));
    assert!(res.status.success(), "{res:?}");
    let img = image::open(&out).unwrap().to_rgba8();
    assert_eq!(img.dimensions(), (128, 64));
    assert_eq!(img.get_pixel(64, 32).0, [10, 200, 10, 255]);
}

#[test]
fn a_file_uri_is_accepted_as_input() {
    let dir = tempfile::tempdir().unwrap();
    let stl = dir.path().join("a part%.stl");
    write_stl(&stl, 1);
    let uri = format!(
        "file://{}",
        stl.to_str()
            .unwrap()
            .replace('%', "%25")
            .replace(' ', "%20")
    );
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(Path::new(&uri), &out, 64));
    assert!(res.status.success(), "{uri}: {res:?}");
    png_size(&out);
}

#[test]
fn corrupt_and_missing_inputs_fail_and_leave_no_output() {
    let dir = tempfile::tempdir().unwrap();
    let junk: Vec<u8> = (0..4000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
        .collect();
    for name in [
        "bad.stl",
        "bad.glb",
        "bad.woff2",
        "bad.step",
        "bad.heic",
        "bad.avif",
        "bad.jxl",
        "bad.cr2",
        "bad.dng",
        "bad.raf",
        "empty.stl",
    ] {
        let input = dir.path().join(name);
        std::fs::write(
            &input,
            if name.starts_with("empty") {
                &[][..]
            } else {
                &junk
            },
        )
        .unwrap();
        let out = dir.path().join(format!("{name}.png"));
        let (res, _) = run(&mut thumbnail_cmd(&input, &out, 128));
        assert!(!res.status.success(), "{name} should fail");
        assert!(!out.exists(), "{name} left an output behind");
    }
    let out = dir.path().join("missing.png");
    let (res, _) = run(&mut thumbnail_cmd(&dir.path().join("nope.stl"), &out, 128));
    assert!(!res.status.success() && !out.exists());
}

#[test]
fn bad_arguments_fail() {
    for args in [
        vec!["--thumbnail"],
        vec!["--thumbnail", "a.stl", "b.png"],
        vec!["--thumbnail", "a.stl", "b.png", "big"],
        vec!["--thumbnail", "a.stl", "b.png", "0"],
    ] {
        let res = Command::new(BIN).args(&args).output().unwrap();
        assert!(!res.status.success(), "{args:?}");
    }
}

#[test]
fn a_slow_input_fails_at_the_time_limit_and_leaves_no_output() {
    let dir = tempfile::tempdir().unwrap();
    // About 60 MB: parsing takes far longer than the 1 ms limit and has no
    // cancel points, so the process must give up on it and exit.
    let stl = dir.path().join("big.stl");
    write_stl(&stl, 300_000);
    let out = dir.path().join("out.png");
    let mut cmd = thumbnail_cmd(&stl, &out, 128);
    cmd.env(thumbnail::TIME_LIMIT_ENV, "1");
    let (res, took) = run(&mut cmd);
    assert!(!res.status.success(), "{res:?}");
    assert!(!out.exists());
    assert!(took < Duration::from_secs(4), "took {took:?}");
    // The same file under the normal limit renders, so the failure above was
    // the limit and not the input.
    let (res, _) = run(&mut thumbnail_cmd(&stl, &out, 128));
    assert!(res.status.success(), "{res:?}");
}

#[cfg(feature = "step-occt")]
#[test]
fn step_helper_is_stopped_at_the_time_limit() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.png");
    let step = repo("tests/fixtures/mesh/box_assembly.step");
    let mut cmd = thumbnail_cmd(&step, &out, 128);
    cmd.env(thumbnail::TIME_LIMIT_ENV, "1");
    let (res, took) = run(&mut cmd);
    assert!(!res.status.success(), "{res:?}");
    assert!(!out.exists());
    assert!(took < Duration::from_secs(4), "took {took:?}");
    let (res, _) = run(&mut thumbnail_cmd(&step, &out, 128));
    assert!(res.status.success(), "{res:?}");
    png_size(&out);
}

#[cfg(feature = "step-occt")]
#[test]
fn writes_a_png_for_step() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.png");
    let (res, _) = run(&mut thumbnail_cmd(
        &repo("tests/fixtures/mesh/box.step"),
        &out,
        96,
    ));
    assert!(res.status.success(), "{res:?}");
    let (w, h) = png_size(&out);
    assert!(w <= 96 && h <= 96);
}

fn keyfile_field(name: &str) -> &'static str {
    KEYFILE
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("keyfile has no {name}"))
}

fn keyfile_mimes() -> Vec<&'static str> {
    keyfile_field("MimeType")
        .split(';')
        .filter(|m| !m.is_empty())
        .collect()
}

const STEP_MIMES: &[&str] = &["model/step", "application/step", "application/x-step"];

#[test]
fn keyfile_lists_exactly_the_types_the_mode_accepts() {
    let mut listed = keyfile_mimes();
    let mut accepted: Vec<&str> = thumbnail::MIME_TYPES.to_vec();
    listed.sort_unstable();
    accepted.sort_unstable();
    assert_eq!(listed, accepted);
}

#[test]
fn every_listed_type_dispatches_to_a_renderer() {
    for mime in keyfile_mimes() {
        // The STEP loader exists only in `step-occt` builds (the .deb's).
        if STEP_MIMES.contains(&mime) && !cfg!(feature = "step-occt") {
            continue;
        }
        assert!(
            thumbnail::kind_for_mime(mime).is_some(),
            "{mime} is listed but no renderer takes it"
        );
    }
    assert_eq!(thumbnail::kind_for_mime("font/woff2"), Some(Kind::Woff2));
    assert_eq!(thumbnail::kind_for_mime("model/stl"), Some(Kind::Mesh));
}

#[test]
fn types_that_other_thumbnailers_cover_are_not_listed() {
    for mime in keyfile_mimes() {
        for taken in [
            "video/",
            "audio/",
            "application/pdf",
            "image/svg",
            "image/png",
            "image/jpeg",
            "font/ttf",
            "font/otf",
            "font/woff;",
        ] {
            assert!(!mime.starts_with(taken), "{mime}");
        }
        assert_ne!(mime, "font/woff");
    }
}

#[test]
fn three_mf_types_dispatch_to_the_mesh_renderer() {
    for mime in ["model/3mf", "application/vnd.ms-3mfdocument"] {
        assert_eq!(thumbnail::kind_for_mime(mime), Some(Kind::Mesh), "{mime}");
    }
}

#[test]
fn the_exec_line_runs_as_a_file_manager_expands_it() {
    // COSMIC Files splits Exec with shlex and substitutes %i/%u, %o and %s.
    let exec = keyfile_field("Exec");
    let dir = tempfile::tempdir().unwrap();
    let stl = dir.path().join("part.stl");
    write_stl(&stl, 2);
    let out = dir.path().join("out.png");
    let mut parts = exec.split_whitespace();
    assert_eq!(parts.next(), Some(keyfile_field("TryExec")));
    let mut cmd = Command::new(BIN);
    for arg in parts {
        match arg {
            "%i" | "%u" => cmd.arg(&stl),
            "%o" => cmd.arg(&out),
            "%s" => cmd.arg("100"),
            other => {
                assert!(!other.starts_with('%'), "unsupported Exec code {other}");
                cmd.arg(other)
            }
        };
    }
    let (res, _) = run(&mut cmd);
    assert!(res.status.success(), "{res:?}");
    let (w, h) = png_size(&out);
    assert!(w <= 100 && h <= 100);
}

#[test]
fn the_step_mime_type_stays_a_text_plain_subclass() {
    // Without the parent, installing the package would take .step files away
    // from every text editor's Open With list.
    let xml = include_str!("../../res/io.github.prestonbrown.cosmic-ext-previewer.xml");
    let start = xml
        .find(r#"<mime-type type="model/step">"#)
        .expect("model/step defined");
    let block = &xml[start..xml[start..].find("</mime-type>").unwrap() + start];
    assert!(block.contains(r#"<sub-class-of type="text/plain"/>"#));
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        w.start_file(*name, opts).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn striped_png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(w, h, |_, y| {
        if y % 20 < 10 {
            image::Rgba([250, 250, 250, 255])
        } else {
            image::Rgba([20, 20, 20, 255])
        }
    });
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

#[test]
fn office_files_draw_their_embedded_picture_or_first_rows() {
    let dir = tempfile::tempdir().unwrap();
    let odt = dir.path().join("letter.odt");
    std::fs::write(&odt, zip_of(&[("Thumbnails/thumbnail.png", &striped_png(181, 256))])).unwrap();
    let out = dir.path().join("odt.png");
    let (o, _) = run(&mut thumbnail_cmd(&odt, &out, 128));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(png_size(&out), (91, 128));

    let sheet = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>Part</t></is></c><c r="B1" t="inlineStr"><is><t>Qty</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>bolt</t></is></c><c r="B2"><v>4</v></c></row></sheetData></worksheet>"#;
    let xlsx = dir.path().join("parts.xlsx");
    std::fs::write(
        &xlsx,
        zip_of(&[
            ("[Content_Types].xml", br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>"#),
            ("_rels/.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
            ("xl/workbook.xml", br#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="S" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
            ("xl/worksheets/sheet1.xml", sheet.as_bytes()),
        ]),
    )
    .unwrap();
    let out = dir.path().join("xlsx.png");
    let (o, _) = run(&mut thumbnail_cmd(&xlsx, &out, 96));
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(png_size(&out), (96, 96));

    // A DOCX without a picture of itself fails and leaves no file; the
    // thumbnailer never starts LibreOffice.
    let docx = dir.path().join("plain.docx");
    std::fs::write(&docx, zip_of(&[("word/document.xml", b"<w:document/>")])).unwrap();
    let out = dir.path().join("docx.png");
    let (o, took) = run(thumbnail_cmd(&docx, &out, 128).env("COSMIC_EXT_PREVIEWER_SOFFICE", "/bin/false"));
    assert!(!o.status.success());
    assert!(!out.exists());
    assert!(took < Duration::from_secs(3), "{took:?}");
}

#[test]
fn office_types_dispatch_to_the_office_renderer() {
    for mime in [
        "application/vnd.oasis.opendocument.text",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ] {
        assert!(matches!(thumbnail::kind_for_mime(mime), Some(Kind::Office(_))), "{mime}");
    }
    assert_eq!(thumbnail::kind_for_mime("application/msword"), None);
}
