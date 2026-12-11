// SPDX-License-Identifier: GPL-3.0-only

//! Stanford PLY (.ply): ASCII and binary (either byte order). Vertex
//! positions are read from whichever properties are named `x`, `y`, `z`, in
//! whatever order and with whatever other properties around them; faces from
//! a `face` element's index list (and `tristrips`). Colors, normals, texture
//! coordinates and unknown elements are read past and ignored.

use super::loader::{Loaded, MeshLoader};
use super::parse::{MAX_FILE_BYTES, MAX_TRIANGLES, Mesh};
use super::polygon;
use crate::viewers::load::CancelToken;
use std::path::Path;

/// Vertices accepted; a file declaring more is refused.
const MAX_VERTICES: usize = 8_000_000;
/// Header bytes searched for `end_header`.
const MAX_HEADER_BYTES: usize = 64 << 10;
const MAX_ELEMENTS: usize = 64;
const MAX_PROPERTIES: usize = 64;
/// Corners accepted in one face; a longer list ends the read of the file.
const MAX_LIST: f64 = 65_536.0;
/// How often (in rows) reading looks at the cancel flag.
const CANCEL_STRIDE: usize = 8192;

pub struct PlyLoader;

impl MeshLoader for PlyLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["ply"]
    }
    fn mimes(&self) -> &'static [&'static str] {
        &["model/x.ply", "model/ply", "application/x-ply"]
    }
    fn sniff(&self, head: &[u8]) -> bool {
        head.starts_with(b"ply\n") || head.starts_with(b"ply\r")
    }
    fn always_async(&self) -> bool {
        true
    }
    /// PLY files carry no axis convention; scans and models are mostly Y-up.
    fn z_up(&self) -> bool {
        false
    }
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if len > MAX_FILE_BYTES {
            return Err(format!("file too large: {len}"));
        }
        let data = std::fs::read(path).map_err(|e| e.to_string())?;
        parse(&data, &Limits::default(), cancel)
    }
}

pub struct Limits {
    pub max_tris: usize,
    pub max_verts: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_tris: MAX_TRIANGLES, max_verts: MAX_VERTICES }
    }
}

#[derive(Clone, Copy)]
enum Ty {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Ty {
    fn parse(name: &str) -> Option<Ty> {
        Some(match name {
            "char" | "int8" => Ty::I8,
            "uchar" | "uint8" => Ty::U8,
            "short" | "int16" => Ty::I16,
            "ushort" | "uint16" => Ty::U16,
            "int" | "int32" => Ty::I32,
            "uint" | "uint32" => Ty::U32,
            "float" | "float32" => Ty::F32,
            "double" | "float64" => Ty::F64,
            _ => return None,
        })
    }
}

struct Prop {
    name: String,
    ty: Ty,
    /// The type of the length, for a list property.
    count: Option<Ty>,
}

struct Element {
    name: String,
    count: u64,
    props: Vec<Prop>,
}

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Ascii,
    Little,
    Big,
}

struct Header {
    encoding: Encoding,
    elements: Vec<Element>,
    /// Offset of the first byte after `end_header` and its line break.
    body: usize,
}

fn parse_header(data: &[u8]) -> Result<Header, String> {
    let bad = |what: &str| format!("not a valid PLY file: {what}");
    let window = &data[..data.len().min(MAX_HEADER_BYTES)];
    let mut encoding = None;
    let mut elements: Vec<Element> = Vec::new();
    let mut at = 0;
    let mut first = true;
    loop {
        // Lines end in LF, CR LF, or (older Mac writers) CR alone.
        let Some(end) = window[at..].iter().position(|&b| b == b'\n' || b == b'\r') else {
            return Err(bad("no end_header"));
        };
        let line = String::from_utf8_lossy(&window[at..at + end]);
        at += end + 1;
        if window[at - 1] == b'\r' && window.get(at) == Some(&b'\n') {
            at += 1;
        }
        let mut t = line.split_whitespace();
        let word = t.next().unwrap_or("");
        if first {
            if word != "ply" {
                return Err(bad("missing ply signature"));
            }
            first = false;
            continue;
        }
        match word {
            "format" => {
                encoding = Some(match t.next() {
                    Some("ascii") => Encoding::Ascii,
                    Some("binary_little_endian") => Encoding::Little,
                    Some("binary_big_endian") => Encoding::Big,
                    _ => return Err(bad("unknown format")),
                });
            }
            "element" => {
                if elements.len() >= MAX_ELEMENTS {
                    return Err(bad("too many elements"));
                }
                let name = t.next().ok_or_else(|| bad("element without a name"))?;
                let count = t.next().and_then(|c| c.parse().ok()).ok_or_else(|| bad("bad element count"))?;
                elements.push(Element { name: name.to_string(), count, props: Vec::new() });
            }
            "property" => {
                let el = elements.last_mut().ok_or_else(|| bad("property before any element"))?;
                if el.props.len() >= MAX_PROPERTIES {
                    return Err(bad("too many properties"));
                }
                let kind = t.next().ok_or_else(|| bad("empty property"))?;
                let prop = if kind == "list" {
                    let count = t.next().and_then(Ty::parse).ok_or_else(|| bad("bad list type"))?;
                    let ty = t.next().and_then(Ty::parse).ok_or_else(|| bad("bad list type"))?;
                    Prop { name: t.next().unwrap_or("").to_string(), ty, count: Some(count) }
                } else {
                    let ty = Ty::parse(kind).ok_or_else(|| bad("unknown property type"))?;
                    Prop { name: t.next().unwrap_or("").to_string(), ty, count: None }
                };
                el.props.push(prop);
            }
            "end_header" => {
                let encoding = encoding.ok_or_else(|| bad("no format line"))?;
                return Ok(Header { encoding, elements, body: at });
            }
            _ => {}
        }
    }
}

/// Why reading an element stopped early.
#[derive(Debug)]
enum Stop {
    /// The data ended, or held a value that cannot be one.
    Short,
    Cancelled,
}

trait Source {
    fn scalar(&mut self, ty: Ty) -> Option<f64>;
}

struct Binary<'a> {
    data: &'a [u8],
    pos: usize,
    big: bool,
}

impl Binary<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let bytes: [u8; N] = self.data.get(self.pos..self.pos + N)?.try_into().ok()?;
        self.pos += N;
        Some(if self.big {
            let mut b = bytes;
            b.reverse();
            b
        } else {
            bytes
        })
    }
}

impl Source for Binary<'_> {
    fn scalar(&mut self, ty: Ty) -> Option<f64> {
        Some(match ty {
            Ty::I8 => f64::from(i8::from_le_bytes(self.take()?)),
            Ty::U8 => f64::from(u8::from_le_bytes(self.take()?)),
            Ty::I16 => f64::from(i16::from_le_bytes(self.take()?)),
            Ty::U16 => f64::from(u16::from_le_bytes(self.take()?)),
            Ty::I32 => f64::from(i32::from_le_bytes(self.take()?)),
            Ty::U32 => f64::from(u32::from_le_bytes(self.take()?)),
            Ty::F32 => f64::from(f32::from_le_bytes(self.take()?)),
            Ty::F64 => f64::from_le_bytes(self.take()?),
        })
    }
}

struct Ascii<'a> {
    tokens: Box<dyn Iterator<Item = &'a [u8]> + 'a>,
}

impl<'a> Ascii<'a> {
    fn new(data: &'a [u8]) -> Self {
        Ascii { tokens: Box::new(data.split(|b| b.is_ascii_whitespace()).filter(|t| !t.is_empty())) }
    }
}

impl Source for Ascii<'_> {
    fn scalar(&mut self, _ty: Ty) -> Option<f64> {
        std::str::from_utf8(self.tokens.next()?).ok()?.parse().ok()
    }
}

/// Reads the rows of `el`. `vals` holds each row's scalar properties, `list`
/// the items of the property `want_list`; `row` returns `false` to stop.
fn read_rows(
    src: &mut dyn Source,
    el: &Element,
    want_list: Option<usize>,
    cancel: &CancelToken,
    mut row: impl FnMut(&[f64], &[f64]) -> bool,
) -> Result<(), Stop> {
    if el.props.is_empty() {
        return Ok(());
    }
    let mut vals = vec![f64::NAN; el.props.len()];
    let mut list: Vec<f64> = Vec::new();
    let mut n = 0usize;
    while (n as u64) < el.count {
        if n.is_multiple_of(CANCEL_STRIDE) && cancel.is_cancelled() {
            return Err(Stop::Cancelled);
        }
        n += 1;
        list.clear();
        for (i, p) in el.props.iter().enumerate() {
            match p.count {
                None => vals[i] = src.scalar(p.ty).ok_or(Stop::Short)?,
                Some(cty) => {
                    let len = src.scalar(cty).ok_or(Stop::Short)?;
                    if !(0.0..=MAX_LIST).contains(&len) {
                        return Err(Stop::Short);
                    }
                    for _ in 0..len as usize {
                        let v = src.scalar(p.ty).ok_or(Stop::Short)?;
                        if want_list == Some(i) {
                            list.push(v);
                        }
                    }
                }
            }
        }
        if !row(&vals, &list) {
            break;
        }
    }
    Ok(())
}

/// The index of the property holding a face element's vertex indices.
fn index_list(el: &Element) -> Option<usize> {
    el.props
        .iter()
        .position(|p| p.count.is_some() && (p.name == "vertex_indices" || p.name == "vertex_index"))
        .or_else(|| el.props.iter().position(|p| p.count.is_some()))
}

fn corner(v: f64) -> Option<u32> {
    (v >= 0.0 && v <= f64::from(u32::MAX) && v.fract() == 0.0).then_some(v as u32)
}

pub fn parse(data: &[u8], limits: &Limits, cancel: &CancelToken) -> Result<Loaded, String> {
    let header = parse_header(data)?;
    let body = &data[header.body..];
    let mut src: Box<dyn Source + '_> = match header.encoding {
        Encoding::Ascii => Box::new(Ascii::new(body)),
        enc => Box::new(Binary { data: body, pos: 0, big: enc == Encoding::Big }),
    };
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut tris: Vec<[[f32; 3]; 3]> = Vec::new();
    let mut partial = None::<&str>;
    for el in &header.elements {
        let result = match el.name.as_str() {
            "vertex" => {
                if el.count > limits.max_verts as u64 {
                    return Err(format!("too many vertices: {}", el.count));
                }
                let at = |name: &str| {
                    el.props
                        .iter()
                        .position(|p| p.count.is_none() && p.name == name)
                        .ok_or_else(|| format!("no {name} coordinate in this PLY"))
                };
                let (xi, yi, zi) = (at("x")?, at("y")?, at("z")?);
                verts.reserve(el.count.min(1 << 20) as usize);
                let r = read_rows(&mut *src, el, None, cancel, |v, _| {
                    verts.push([v[xi] as f32, v[yi] as f32, v[zi] as f32]);
                    true
                });
                match r {
                    Err(Stop::Short) => return Err("the vertex data ends early".to_string()),
                    other => other,
                }
            }
            "face" | "tristrips" => {
                let Some(list_at) = index_list(el) else {
                    continue;
                };
                let strips = el.name == "tristrips";
                let mut corners: Vec<u32> = Vec::new();
                read_rows(&mut *src, el, Some(list_at), cancel, |_, list| {
                    corners.clear();
                    for &v in list {
                        match corner(v) {
                            Some(c) => corners.push(c),
                            // -1 ends a strip; any other bad index drops the face.
                            None if strips && v == -1.0 => corners.push(u32::MAX),
                            None => return true,
                        }
                    }
                    if strips {
                        return strip(&corners, &verts, &mut tris, limits.max_tris);
                    }
                    polygon::fan(&corners, &verts, &mut tris, limits.max_tris)
                })
            }
            _ => read_rows(&mut *src, el, None, cancel, |_, _| true),
        };
        match result {
            Ok(()) => {}
            Err(Stop::Cancelled) => return Err("cancelled".to_string()),
            Err(Stop::Short) => {
                partial = Some("the file ends early");
                break;
            }
        }
        if tris.len() >= limits.max_tris {
            partial = Some("triangle limit");
            break;
        }
    }
    if tris.is_empty() {
        return Err("no faces in this PLY".to_string());
    }
    let note = partial.map(|why| format!("partial: {} triangles ({why})", tris.len()));
    Ok(Loaded { mesh: Mesh { tris }, note })
}

/// Appends the triangles of the strips in `corners` (separated by
/// `u32::MAX`), alternating winding. Returns `false` at the cap.
fn strip(corners: &[u32], verts: &[[f32; 3]], tris: &mut Vec<[[f32; 3]; 3]>, max: usize) -> bool {
    for s in corners.split(|&c| c == u32::MAX) {
        for (k, w) in s.windows(3).enumerate() {
            if w[0] == w[1] || w[1] == w[2] || w[0] == w[2] {
                continue;
            }
            let tri = if k % 2 == 0 { [w[0], w[1], w[2]] } else { [w[1], w[0], w[2]] };
            if !polygon::fan(&tri, verts, tris, max) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim() -> Limits {
        Limits { max_tris: 1000, max_verts: 1000 }
    }
    fn run(data: &[u8]) -> Result<Loaded, String> {
        parse(data, &lim(), &CancelToken::default())
    }

    const TRI: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.5]];

    /// A binary PLY: per vertex `x y z` as f32 after a leading `uchar tag`
    /// and followed by `nx` as f64; faces are `uchar n, int*n`.
    fn binary(big: bool, faces: &[&[i32]]) -> Vec<u8> {
        let fmt = if big { "binary_big_endian" } else { "binary_little_endian" };
        let mut out = format!(
            "ply\nformat {fmt} 1.0\ncomment made by a test\nobj_info anything\n\
             element vertex 3\nproperty uchar tag\nproperty float x\nproperty float y\nproperty float z\nproperty double nx\n\
             element face {}\nproperty list uchar int vertex_indices\nend_header\n",
            faces.len()
        )
        .into_bytes();
        let f32b = |v: f32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        for v in TRI {
            out.push(7);
            for c in v {
                out.extend_from_slice(&f32b(c));
            }
            out.extend_from_slice(&if big { 0.5f64.to_be_bytes() } else { 0.5f64.to_le_bytes() });
        }
        for f in faces {
            out.push(f.len() as u8);
            for &i in *f {
                out.extend_from_slice(&if big { i.to_be_bytes() } else { i.to_le_bytes() });
            }
        }
        out
    }

    #[test]
    fn binary_little_endian_with_extra_properties() {
        let l = run(&binary(false, &[&[0, 1, 2]])).unwrap();
        assert_eq!(l.mesh.tris, vec![TRI]);
        assert!(l.note.is_none());
    }

    #[test]
    fn binary_big_endian() {
        assert_eq!(run(&binary(true, &[&[0, 1, 2]])).unwrap().mesh.tris, vec![TRI]);
    }

    #[test]
    fn quads_in_binary_are_fanned() {
        let mut d = binary(false, &[&[0, 1, 2]]);
        // Rewrite as a quad that repeats vertex 0: 4 corners.
        let at = d.len() - 13;
        d.truncate(at);
        d.push(4);
        for i in [0i32, 1, 2, 0] {
            d.extend_from_slice(&i.to_le_bytes());
        }
        assert_eq!(run(&d).unwrap().mesh.tris.len(), 2);
    }

    #[test]
    fn ascii_with_other_elements_and_property_order() {
        let s = "ply\nformat ascii 1.0\nelement camera 1\nproperty float fov\n\
                 element vertex 4\nproperty uchar red\nproperty float z\nproperty float x\nproperty float y\n\
                 element face 2\nproperty list uchar uint vertex_index\nproperty int flags\nend_header\n\
                 60.0\n\
                 1 0.5 0 0\n1 0.5 1 0\n1 0.5 1 1\n1 0.5 0 1\n\
                 3 0 1 2 9\n4 0 1 2 3 0\n";
        let t = run(s.as_bytes()).unwrap().mesh.tris;
        assert_eq!(t.len(), 3);
        assert_eq!(t[0], [[0.0, 0.0, 0.5], [1.0, 0.0, 0.5], [1.0, 1.0, 0.5]]);
    }

    #[test]
    fn double_coordinates_and_short_names() {
        let s = "ply\nformat ascii 1.0\nelement vertex 3\nproperty double x\nproperty float64 y\nproperty int32 z\n\
                 element face 1\nproperty list uint8 uint32 vertex_indices\nend_header\n0 0 0\n1.5 0 0\n0 2.5 3\n3 0 1 2\n";
        assert_eq!(run(s.as_bytes()).unwrap().mesh.tris[0][2], [0.0, 2.5, 3.0]);
    }

    #[test]
    fn windows_line_endings_in_the_header() {
        let s = "ply\r\nformat ascii 1.0\r\nelement vertex 3\r\nproperty float x\r\nproperty float y\r\nproperty float z\r\n\
                 element face 1\r\nproperty list uchar int vertex_indices\r\nend_header\r\n0 0 0\r\n1 0 0\r\n0 1 0\r\n3 0 1 2\r\n";
        assert_eq!(run(s.as_bytes()).unwrap().mesh.tris.len(), 1);
    }

    #[test]
    fn a_header_whose_lines_end_in_carriage_returns_alone() {
        let mut d = b"ply\rformat binary_little_endian 1.0\relement vertex 3\rproperty float x\rproperty float y\rproperty float z\r\
                      element face 1\rproperty list uchar int vertex_indices\rend_header\r".to_vec();
        for v in TRI {
            for c in v {
                d.extend_from_slice(&c.to_le_bytes());
            }
        }
        d.push(3);
        for i in 0..3i32 {
            d.extend_from_slice(&i.to_le_bytes());
        }
        assert_eq!(run(&d).unwrap().mesh.tris, vec![TRI]);
    }

    #[test]
    fn triangle_strips_are_expanded() {
        let s = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\n\
                 element tristrips 1\nproperty list int int vertex_indices\nend_header\n\
                 0 0 0\n1 0 0\n0 1 0\n1 1 0\n5 0 1 2 3 -1\n";
        assert_eq!(run(s.as_bytes()).unwrap().mesh.tris.len(), 2);
    }

    #[test]
    fn invalid_faces_are_skipped() {
        let mut faces: Vec<&[i32]> = vec![&[0, 1, 2], &[0, 1, 9], &[0, 1], &[-1, 0, 1]];
        faces.push(&[0, 2, 1]);
        let l = run(&binary(false, &faces)).unwrap();
        assert_eq!(l.mesh.tris.len(), 2);
    }

    #[test]
    fn a_file_cut_short_in_the_faces_keeps_what_was_read() {
        let mut d = binary(false, &[&[0, 1, 2], &[2, 1, 0]]);
        d.truncate(d.len() - 6);
        let l = run(&d).unwrap();
        assert_eq!(l.mesh.tris.len(), 1);
        assert!(l.note.unwrap().contains("partial"));
    }

    #[test]
    fn a_file_cut_short_in_the_vertices_is_an_error() {
        let mut d = binary(false, &[&[0, 1, 2]]);
        let header = d.windows(11).position(|w| w == b"end_header\n").unwrap() + 11;
        d.truncate(header + 20);
        assert!(run(&d).is_err());
    }

    #[test]
    fn broken_headers_are_errors() {
        for h in [
            "",
            "ply",
            "plx\nformat ascii 1.0\nend_header\n",
            "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\n",
            "ply\nformat bogus 1.0\nend_header\n",
            "ply\nformat ascii 1.0\nelement vertex 3\nproperty weird x\nend_header\n",
            "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nend_header\n1\n2\n3\n",
            "ply\nformat ascii 1.0\nelement vertex abc\nproperty float x\nend_header\n",
            "ply\nformat ascii 1.0\nproperty float x\nend_header\n",
        ] {
            assert!(run(h.as_bytes()).is_err(), "{h:?}");
        }
    }

    #[test]
    fn absurd_counts_are_refused_without_allocating() {
        let s = "ply\nformat binary_little_endian 1.0\nelement vertex 4000000000\nproperty float x\nproperty float y\nproperty float z\n\
                 element face 1\nproperty list uchar int vertex_indices\nend_header\n";
        assert!(run(s.as_bytes()).is_err());
        let s = "ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
                 element face 4000000000\nproperty list uchar int vertex_indices\nend_header\n";
        let mut d = s.as_bytes().to_vec();
        d.extend_from_slice(&[0u8; 36]);
        let r = run(&d);
        assert!(r.is_err());
    }

    #[test]
    fn a_huge_list_count_does_not_loop_forever() {
        let s = "ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
                 element face 1\nproperty list uint int vertex_indices\nend_header\n";
        let mut d = s.as_bytes().to_vec();
        d.extend_from_slice(&[0u8; 36]);
        d.extend_from_slice(&u32::MAX.to_le_bytes());
        d.extend_from_slice(&[0u8; 12]);
        let _ = run(&d);
    }

    #[test]
    fn a_face_with_an_absurd_corner_count_ends_the_read() {
        let s = "ply\nformat binary_little_endian 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n\
                 element face 1\nproperty list uint int vertex_indices\nend_header\n";
        let mut d = s.as_bytes().to_vec();
        d.extend_from_slice(&[0u8; 36]);
        d.extend_from_slice(&70_000u32.to_le_bytes());
        d.extend(std::iter::repeat_n(0u8, 70_000 * 4));
        assert!(run(&d).is_err());
    }

    #[test]
    fn a_header_without_an_end_is_refused() {
        let mut d = b"ply\nformat ascii 1.0\n".to_vec();
        d.extend(std::iter::repeat_n(b'x', 2 << 20));
        assert!(run(&d).is_err());
    }

    #[test]
    fn caps_give_partial_results_or_errors() {
        let faces: Vec<&[i32]> = vec![&[0, 1, 2]; 20];
        let d = binary(false, &faces);
        let l = parse(&d, &Limits { max_tris: 5, max_verts: 100 }, &CancelToken::default()).unwrap();
        assert_eq!(l.mesh.tris.len(), 5);
        assert!(l.note.unwrap().contains("partial"));
        assert!(parse(&d, &Limits { max_tris: 5, max_verts: 2 }, &CancelToken::default()).is_err());
    }

    #[test]
    fn a_cancelled_parse_stops() {
        let mut s = String::from("ply\nformat ascii 1.0\nelement vertex 200000\nproperty float x\nproperty float y\nproperty float z\nend_header\n");
        s.push_str(&"1 2 3\n".repeat(200_000));
        let c = CancelToken::default();
        c.cancel();
        let err = parse(s.as_bytes(), &Limits { max_tris: 10, max_verts: 1_000_000 }, &c).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
    }

    #[test]
    fn the_ply_file_goes_through_the_shared_entry_point_y_up() {
        use crate::viewers::mesh::loader;
        let d = tempfile::tempdir().unwrap();
        // Extension unknown: the content sniff finds it.
        for name in ["a.PLY", "a.bin"] {
            let f = d.path().join(name);
            std::fs::write(&f, binary(false, &[&[0, 1, 2]])).unwrap();
            let mesh = loader::load(&f).unwrap();
            assert_eq!(mesh.tris[0], TRI, "{name}");
        }
        assert!(loader::claimed_by("model/x.ply", Path::new("/x/a.bin")).is_some());
        assert!(loader::claimed_by("text/plain", Path::new("/x/a.ply")).is_some());
    }
}
