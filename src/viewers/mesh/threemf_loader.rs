// SPDX-License-Identifier: GPL-3.0-only

//! 3MF (.3mf, including sliced .gcode.3mf): the package's build items are
//! flattened, with component and build transforms applied, into one triangle
//! soup. Colors, materials, slicer metadata and thumbnails are ignored.

use super::loader::{Loaded, MeshLoader};
use super::parse::{MAX_FILE_BYTES, MAX_TRIANGLES, Mesh};
use crate::viewers::load::CancelToken;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;

/// Inflated bytes accepted from one package entry. The declared size is not
/// trusted: reading stops one byte past this.
const MAX_ENTRY_BYTES: u64 = 128 << 20;
/// Inflated bytes accepted across all entries of one package.
const MAX_TOTAL_BYTES: u64 = 256 << 20;
/// Depth of the component chain below a build item.
const MAX_DEPTH: usize = 32;
/// Object visits across all build items and components.
const MAX_VISITS: usize = 200_000;
/// Vertices and triangles read across all visits. Each visit of an instanced
/// mesh costs its full size even when few triangles survive, so this bounds
/// work the triangle cap does not see.
const MAX_WORK: usize = 4 * 3 * MAX_TRIANGLES;
/// XML nodes accepted per model file.
const MAX_XML_NODES: u32 = 20_000_000;
/// How often (in elements) parsing looks at the cancel flag.
const CANCEL_STRIDE: usize = 8192;

const DEFAULT_MODEL: &str = "3D/3dmodel.model";

pub struct ThreeMfLoader;

impl MeshLoader for ThreeMfLoader {
    fn extensions(&self) -> &'static [&'static str] {
        &["3mf"]
    }
    fn mimes(&self) -> &'static [&'static str] {
        &[
            "model/3mf",
            "application/vnd.ms-3mfdocument",
            "application/vnd.ms-package.3dmanufacturing-3dmodel+xml",
        ]
    }
    /// A 3MF is a zip, which many other formats are too.
    fn sniff(&self, _head: &[u8]) -> bool {
        false
    }
    fn always_async(&self) -> bool {
        true
    }
    /// Build-plate coordinates: Z is up.
    fn z_up(&self) -> bool {
        true
    }
    fn load_cancellable(&self, path: &Path, cancel: &CancelToken) -> Result<Loaded, String> {
        load_3mf(path, cancel).map(|mesh| Loaded { mesh, note: None })
    }
}

type Xf = [[f32; 3]; 4];
const IDENTITY: Xf = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, 0.0]];

/// The 3MF matrix `first` then `second`. 3MF transforms are row-vector:
/// `p' = p * M`, with the three rows of the linear part followed by the
/// translation row.
fn then(first: &Xf, second: &Xf) -> Xf {
    let mut out = [[0.0f32; 3]; 4];
    for (r, row) in out.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            let linear: f32 = (0..3).map(|k| first[r][k] * second[k][c]).sum();
            *cell = linear + if r == 3 { second[3][c] } else { 0.0 };
        }
    }
    out
}

fn apply(m: &Xf, p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|c| p[0] * m[0][c] + p[1] * m[1][c] + p[2] * m[2][c] + m[3][c])
}

fn parse_transform(text: Option<&str>) -> Result<Xf, String> {
    let Some(text) = text else {
        return Ok(IDENTITY);
    };
    let n: Vec<f32> = text
        .split_whitespace()
        .map(|t| t.parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("bad transform: {text:?}"))?;
    if n.len() != 12 {
        return Err(format!("bad transform: expected 12 numbers, found {}", n.len()));
    }
    Ok(std::array::from_fn(|r| std::array::from_fn(|c| n[3 * r + c])))
}

fn number(node: roxmltree::Node, attr: &str) -> Result<f32, String> {
    let raw = node.attribute(attr).unwrap_or("");
    raw.trim()
        .parse::<f32>()
        .map_err(|_| format!("bad number {raw:?} in <{}>", node.tag_name().name()))
}

fn index(node: roxmltree::Node, attr: &str) -> Result<u32, String> {
    let raw = node.attribute(attr).unwrap_or("");
    raw.trim()
        .parse::<u32>()
        .map_err(|_| format!("bad number {raw:?} in <{}>", node.tag_name().name()))
}

/// Attribute by local name, so the production extension's `p:path` is found
/// whichever prefix or namespace revision the writer used.
fn local_attr<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name() == name).map(|a| a.value())
}

struct Mesh3 {
    verts: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
}

struct Component {
    /// Model file holding the object; `None` is the file the component is in.
    path: Option<String>,
    id: u32,
    xf: Xf,
}

#[derive(Default)]
struct Object {
    mesh: Option<Mesh3>,
    components: Vec<Component>,
    /// Support structures are print aids, not part of the model.
    support: bool,
}

#[derive(Default)]
struct ModelFile {
    objects: HashMap<u32, Object>,
    build: Vec<Component>,
}

struct Package {
    zip: zip::ZipArchive<std::fs::File>,
    read: u64,
    models: HashMap<String, ModelFile>,
}

fn normalize(path: &str) -> String {
    path.trim_start_matches('/').to_string()
}

impl Package {
    /// Inflated bytes of `name`, at most `MAX_ENTRY_BYTES` of them.
    fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let entry = match self.zip.by_name(name) {
            Ok(e) => e,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(format!("not a valid 3MF package: {e}")),
        };
        let mut data = Vec::new();
        entry
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("cannot read {name} in the 3MF package: {e}"))?;
        if data.len() as u64 > MAX_ENTRY_BYTES {
            return Err(format!("{name} is too large"));
        }
        self.read += data.len() as u64;
        if self.read > MAX_TOTAL_BYTES {
            return Err("3MF package is too large".to_string());
        }
        Ok(Some(data))
    }

    /// The package's root model: the `/3dmodel` relationship's target, else
    /// the conventional path.
    fn root_path(&mut self) -> Result<String, String> {
        if let Some(rels) = self.read("_rels/.rels")?
            && let Ok(text) = std::str::from_utf8(&rels)
            && let Ok(doc) = roxmltree::Document::parse(text)
            && let Some(target) = doc
                .descendants()
                .filter(|n| n.has_tag_name("Relationship"))
                .find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/3dmodel")))
                .and_then(|n| n.attribute("Target"))
        {
            return Ok(normalize(target));
        }
        Ok(DEFAULT_MODEL.to_string())
    }

    /// Parses `path` into `self.models` once.
    fn load_model(&mut self, path: &str, cancel: &CancelToken) -> Result<(), String> {
        if self.models.contains_key(path) {
            return Ok(());
        }
        let bytes = self
            .read(path)?
            .ok_or_else(|| format!("3MF model file missing: {path}"))?;
        let text = std::str::from_utf8(&bytes).map_err(|_| format!("{path} is not UTF-8 XML"))?;
        let opts = roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_XML_NODES,
            ..roxmltree::ParsingOptions::default()
        };
        let doc = roxmltree::Document::parse_with_options(text, opts)
            .map_err(|e| format!("bad XML in {path}: {e}"))?;
        let model = parse_model(&doc, cancel)?;
        self.models.insert(path.to_string(), model);
        Ok(())
    }
}

fn parse_model(doc: &roxmltree::Document, cancel: &CancelToken) -> Result<ModelFile, String> {
    let root = doc.root_element();
    let mut model = ModelFile::default();
    let mut seen = 0usize;
    let mut tick = |cancel: &CancelToken| -> Result<(), String> {
        seen += 1;
        if seen.is_multiple_of(CANCEL_STRIDE) && cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        Ok(())
    };
    for section in root.children().filter(|n| n.is_element()) {
        match section.tag_name().name() {
            "resources" => {
                for obj in section.children().filter(|n| n.has_tag_name("object")) {
                    let id = index(obj, "id")?;
                    let mut object = Object {
                        support: obj.attribute("type") == Some("support"),
                        ..Object::default()
                    };
                    for part in obj.children().filter(|n| n.is_element()) {
                        match part.tag_name().name() {
                            "mesh" => {
                                object.mesh = Some(parse_mesh(part, cancel, &mut tick)?);
                            }
                            "components" => {
                                for c in part.children().filter(|n| n.has_tag_name("component")) {
                                    tick(cancel)?;
                                    object.components.push(component(c)?);
                                }
                            }
                            _ => {}
                        }
                    }
                    model.objects.insert(id, object);
                }
            }
            "build" => {
                for item in section.children().filter(|n| n.has_tag_name("item")) {
                    tick(cancel)?;
                    model.build.push(component(item)?);
                }
            }
            _ => {}
        }
    }
    Ok(model)
}

/// A `<component>` or a build `<item>`: both name an object and a transform.
fn component(node: roxmltree::Node) -> Result<Component, String> {
    Ok(Component {
        path: local_attr(node, "path").map(normalize),
        id: index(node, "objectid")?,
        xf: parse_transform(node.attribute("transform"))?,
    })
}

fn parse_mesh(
    mesh: roxmltree::Node,
    cancel: &CancelToken,
    tick: &mut impl FnMut(&CancelToken) -> Result<(), String>,
) -> Result<Mesh3, String> {
    let mut out = Mesh3 {
        verts: Vec::new(),
        tris: Vec::new(),
    };
    for list in mesh.children().filter(|n| n.is_element()) {
        match list.tag_name().name() {
            "vertices" => {
                for v in list.children().filter(|n| n.has_tag_name("vertex")) {
                    tick(cancel)?;
                    out.verts
                        .push([number(v, "x")?, number(v, "y")?, number(v, "z")?]);
                }
            }
            "triangles" => {
                for t in list.children().filter(|n| n.has_tag_name("triangle")) {
                    tick(cancel)?;
                    if out.tris.len() >= MAX_TRIANGLES {
                        return Err("too many triangles".to_string());
                    }
                    out.tris
                        .push([index(t, "v1")?, index(t, "v2")?, index(t, "v3")?]);
                }
            }
            _ => {}
        }
    }
    let n = out.verts.len() as u32;
    if let Some(bad) = out.tris.iter().flatten().find(|&&i| i >= n) {
        return Err(format!(
            "triangle uses vertex {bad}, but the mesh has only {n} vertices"
        ));
    }
    Ok(out)
}

struct Walk<'a> {
    pkg: &'a mut Package,
    cancel: &'a CancelToken,
    tris: Vec<[[f32; 3]; 3]>,
    visits: usize,
    work: usize,
    /// Objects being expanded, to refuse a component that contains itself.
    stack: Vec<(String, u32)>,
}

impl Walk<'_> {
    fn visit(&mut self, file: &str, c: &Component, parent: &Xf) -> Result<(), String> {
        if self.stack.len() >= MAX_DEPTH {
            return Err("component hierarchy too deep".to_string());
        }
        if self.cancel.is_cancelled() {
            return Err("cancelled".to_string());
        }
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err("too many components".to_string());
        }
        let file = c.path.as_deref().unwrap_or(file).to_string();
        let key = (file.clone(), c.id);
        if self.stack.contains(&key) {
            return Err(format!("component cycle through object {}", c.id));
        }
        self.pkg.load_model(&file, self.cancel)?;
        let xf = then(&c.xf, parent);
        // Taken out of the cache for the walk so children can load more files.
        let model = self.pkg.models.remove(&file).expect("model just loaded");
        self.stack.push(key);
        let result = self.expand(&file, &model, c.id, &xf);
        self.stack.pop();
        self.pkg.models.insert(file, model);
        result
    }

    fn expand(&mut self, file: &str, model: &ModelFile, id: u32, xf: &Xf) -> Result<(), String> {
        let object = model
            .objects
            .get(&id)
            .ok_or_else(|| format!("object {id} not found in {file}"))?;
        if object.support {
            return Ok(());
        }
        if let Some(mesh) = &object.mesh {
            self.work += mesh.verts.len() + mesh.tris.len();
            if self.work > MAX_WORK {
                return Err("too many triangles (geometry instanced too many times)".to_string());
            }
            if self.tris.len() + mesh.tris.len() > MAX_TRIANGLES {
                return Err("too many triangles".to_string());
            }
            let world: Vec<[f32; 3]> = mesh.verts.iter().map(|&v| apply(xf, v)).collect();
            self.tris
                .extend(mesh.tris.iter().map(|t| t.map(|i| world[i as usize])));
        }
        for c in &object.components {
            self.visit(file, c, xf)?;
        }
        Ok(())
    }
}

impl Package {
    fn open(path: &Path) -> Result<Package, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let len = file.metadata().map_err(|e| e.to_string())?.len();
        if len > MAX_FILE_BYTES {
            return Err(format!("file too large: {len}"));
        }
        let zip = zip::ZipArchive::new(file).map_err(|e| format!("not a valid 3MF package: {e}"))?;
        Ok(Package {
            zip,
            read: 0,
            models: HashMap::new(),
        })
    }

    /// Where the package keeps a picture of itself: the `/thumbnail`
    /// relationship's target, else the names the slicers write.
    fn picture_path(&mut self) -> Result<Option<String>, String> {
        if let Some(rels) = self.read("_rels/.rels")?
            && let Ok(text) = std::str::from_utf8(&rels)
            && let Ok(doc) = roxmltree::Document::parse(text)
            && let Some(target) = doc
                .descendants()
                .filter(|n| n.has_tag_name("Relationship"))
                .find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/thumbnail")))
                .and_then(|n| n.attribute("Target"))
        {
            let target = normalize(target);
            if self.zip.index_for_name(&target).is_some() {
                return Ok(Some(target));
            }
        }
        let names: Vec<String> = self.zip.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect();
        let plate = |n: &String| {
            n.strip_prefix("Metadata/plate_")
                .and_then(|r| r.strip_suffix(".png"))
                .and_then(|num| num.parse::<u32>().ok())
        };
        Ok(["Metadata/thumbnail.png"]
            .iter()
            .map(|n| n.to_string())
            .find(|n| names.contains(n))
            .or_else(|| names.iter().filter(|n| plate(n).is_some()).min_by_key(|n| plate(n)).cloned()))
    }
}

/// Largest picture, in pixels a side, decoded from a package.
const MAX_PICTURE_SIDE: u32 = 4096;

/// The picture a 3MF package carries of itself, for a package with no mesh
/// to draw (sliced `.gcode.3mf` files keep only G-code and plate pictures).
pub fn embedded_picture(path: &Path) -> Result<image::DynamicImage, String> {
    let mut pkg = Package::open(path)?;
    let name = pkg.picture_path()?.ok_or("no picture in this 3MF")?;
    let bytes = pkg.read(&name)?.ok_or("no picture in this 3MF")?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_PICTURE_SIDE);
    limits.max_image_height = Some(MAX_PICTURE_SIDE);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("{name}: {e}"))
}

/// A 3MF file's own picture; any other file has none.
pub fn picture_for(path: &Path) -> Result<image::DynamicImage, String> {
    let is_3mf = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("3mf"));
    if !is_3mf {
        return Err("not a 3MF file".to_string());
    }
    embedded_picture(path)
}

fn load_3mf(path: &Path, cancel: &CancelToken) -> Result<Mesh, String> {
    let mut pkg = Package::open(path)?;
    let root_path = pkg.root_path()?;
    // A sliced package can hold only G-code and thumbnails.
    if pkg.zip.by_name(&root_path).is_err() {
        return Err("no mesh in this 3MF".to_string());
    }
    pkg.load_model(&root_path, cancel)?;
    let root = &pkg.models[&root_path];
    let mut items: Vec<Component> = root
        .build
        .iter()
        .map(|c| Component {
            path: c.path.clone(),
            id: c.id,
            xf: c.xf,
        })
        .collect();
    if items.is_empty() {
        // No build section: draw every object nothing else contains.
        let contained: std::collections::HashSet<u32> = root
            .objects
            .values()
            .flat_map(|o| o.components.iter())
            .filter(|c| c.path.is_none())
            .map(|c| c.id)
            .collect();
        let mut ids: Vec<u32> = root
            .objects
            .keys()
            .copied()
            .filter(|id| !contained.contains(id))
            .collect();
        ids.sort_unstable();
        items = ids
            .into_iter()
            .map(|id| Component {
                path: None,
                id,
                xf: IDENTITY,
            })
            .collect();
    }
    let mut w = Walk {
        pkg: &mut pkg,
        cancel,
        tris: Vec::new(),
        visits: 0,
        work: 0,
        stack: Vec::new(),
    };
    for item in &items {
        w.visit(&root_path, item, &IDENTITY)?;
    }
    if w.tris.is_empty() {
        return Err("no mesh in this 3MF".to_string());
    }
    Ok(Mesh { tris: w.tris })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewers::mesh::loader;
    use std::io::Write;
    use std::time::{Duration, Instant};

    const CORE_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
    const PROD_NS: &str = "http://schemas.microsoft.com/3dmanufacturing/production/2015/06";
    const ROOT_RELS: &str = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    /// `<object>` with a mesh of the given triangles, each three own vertices.
    fn mesh_object(id: u32, tris: &[[[f32; 3]; 3]]) -> String {
        let mut v = String::new();
        let mut t = String::new();
        for (i, tri) in tris.iter().enumerate() {
            for p in tri {
                v += &format!(r#"<vertex x="{}" y="{}" z="{}"/>"#, p[0], p[1], p[2]);
            }
            t += &format!(
                r#"<triangle v1="{}" v2="{}" v3="{}"/>"#,
                3 * i,
                3 * i + 1,
                3 * i + 2
            );
        }
        format!(
            r#"<object id="{id}" type="model"><mesh><vertices>{v}</vertices><triangles>{t}</triangles></mesh></object>"#
        )
    }

    fn model(resources: &str, build: &str) -> String {
        format!(
            r#"<?xml version="1.0"?><model unit="millimeter" xmlns="{CORE_NS}" xmlns:p="{PROD_NS}"><resources>{resources}</resources><build>{build}</build></model>"#
        )
    }

    /// A 3MF whose root model is `root`, plus any extra entries.
    fn package(root: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let mut e: Vec<(&str, &[u8])> = vec![
            ("_rels/.rels", ROOT_RELS.as_bytes()),
            ("3D/3dmodel.model", root.as_bytes()),
        ];
        e.extend_from_slice(extra);
        zip_of(&e)
    }

    const TRI: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

    fn cube(size: f32) -> Vec<[[f32; 3]; 3]> {
        let c = |x: f32, y: f32, z: f32| [x * size, y * size, z * size];
        let quad = |a, b, c2, d| vec![[a, b, c2], [a, c2, d]];
        let mut t = vec![];
        t.extend(quad(c(0., 0., 0.), c(0., 1., 0.), c(1., 1., 0.), c(1., 0., 0.)));
        t.extend(quad(c(0., 0., 1.), c(1., 0., 1.), c(1., 1., 1.), c(0., 1., 1.)));
        t.extend(quad(c(0., 0., 0.), c(1., 0., 0.), c(1., 0., 1.), c(0., 0., 1.)));
        t.extend(quad(c(1., 0., 0.), c(1., 1., 0.), c(1., 1., 1.), c(1., 0., 1.)));
        t.extend(quad(c(1., 1., 0.), c(0., 1., 0.), c(0., 1., 1.), c(1., 1., 1.)));
        t.extend(quad(c(0., 1., 0.), c(0., 0., 0.), c(0., 0., 1.), c(0., 1., 1.)));
        t
    }

    fn write(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        (dir, p)
    }

    /// Triangles as the loader returns them (Z-up, before the shared
    /// Y-up turn).
    fn raw(bytes: &[u8]) -> Result<Vec<[[f32; 3]; 3]>, String> {
        let (_d, p) = write("m.3mf", bytes);
        ThreeMfLoader
            .load_cancellable(&p, &CancelToken::default())
            .map(|l| l.mesh.tris)
    }

    fn bounds(tris: &[[[f32; 3]; 3]]) -> ([f32; 3], [f32; 3]) {
        crate::viewers::mesh::parse::bounds(tris.iter().flatten().copied())
    }

    fn near(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
    }

    /// Loads `bytes` and requires an error mentioning `needle`, quickly.
    fn fails(bytes: &[u8], needle: &str) {
        let t = Instant::now();
        let err = raw(bytes).expect_err("must not load");
        assert!(t.elapsed() < Duration::from_secs(20), "slow: {:?}", t.elapsed());
        assert!(err.contains(needle), "error {err:?} lacks {needle:?}");
    }

    #[test]
    fn single_mesh_loads() {
        let root = model(&mesh_object(1, &cube(10.0)), r#"<item objectid="1"/>"#);
        let tris = raw(&package(&root, &[])).unwrap();
        assert_eq!(tris.len(), 12);
        let (lo, hi) = bounds(&tris);
        assert!(near(lo, [0.0; 3]) && near(hi, [10.0; 3]), "{lo:?} {hi:?}");
    }

    #[test]
    fn build_transform_is_row_major_rows_then_translation() {
        // 90 degrees counter-clockwise about Z, then moved by (5, 6, 7).
        let root = model(
            &mesh_object(1, &[TRI]),
            r#"<item objectid="1" transform="0 1 0 -1 0 0 0 0 1 5 6 7"/>"#,
        );
        let tris = raw(&package(&root, &[])).unwrap();
        let want = [[5.0, 6.0, 7.0], [5.0, 7.0, 7.0], [4.0, 6.0, 7.0]];
        for (got, want) in tris[0].iter().zip(want) {
            assert!(near(*got, want), "{:?}", tris[0]);
        }
    }

    #[test]
    fn component_and_build_transforms_compose_per_instance() {
        // Object 2 holds the unit cube scaled x2 and moved +5 in X; it is
        // built twice, the second time moved +100 in X.
        let res = format!(
            r#"{}<object id="2"><components><component objectid="1" transform="2 0 0 0 2 0 0 0 2 5 0 0"/></components></object>"#,
            mesh_object(1, &cube(1.0))
        );
        let root = model(
            &res,
            r#"<item objectid="2"/><item objectid="2" transform="1 0 0 0 1 0 0 0 1 100 0 0"/>"#,
        );
        let tris = raw(&package(&root, &[])).unwrap();
        assert_eq!(tris.len(), 24);
        let (lo, hi) = bounds(&tris);
        assert!(near(lo, [5.0, 0.0, 0.0]) && near(hi, [107.0, 2.0, 2.0]), "{lo:?} {hi:?}");
        let first = bounds(&tris[..12]);
        assert!(near(first.0, [5.0, 0.0, 0.0]) && near(first.1, [7.0, 2.0, 2.0]));
        let second = bounds(&tris[12..]);
        assert!(near(second.0, [105.0, 0.0, 0.0]) && near(second.1, [107.0, 2.0, 2.0]));
    }

    #[test]
    fn nested_components_apply_outermost_last() {
        let res = format!(
            r#"{}<object id="2"><components><component objectid="1" transform="1 0 0 0 1 0 0 0 1 1 0 0"/></components></object><object id="3"><components><component objectid="2" transform="2 0 0 0 2 0 0 0 2 0 0 0"/></components></object>"#,
            mesh_object(1, &[TRI])
        );
        let root = model(&res, r#"<item objectid="3"/>"#);
        let (lo, hi) = bounds(&raw(&package(&root, &[])).unwrap());
        // x: (0..1) + 1 = 1..2, then x2 = 2..4.
        assert!(near(lo, [2.0, 0.0, 0.0]) && near(hi, [4.0, 2.0, 0.0]), "{lo:?} {hi:?}");
    }

    #[test]
    fn production_extension_path_resolves_into_another_model_file() {
        let root = model(
            r#"<object id="2"><components><component p:path="/3D/Objects/object_1.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 0 0 9"/></components></object>"#,
            r#"<item objectid="2"/>"#,
        );
        let part = model(&mesh_object(1, &cube(1.0)), "");
        let tris = raw(&package(&root, &[("3D/Objects/object_1.model", part.as_bytes())])).unwrap();
        assert_eq!(tris.len(), 12);
        let (lo, hi) = bounds(&tris);
        assert!(near(lo, [0.0, 0.0, 9.0]) && near(hi, [1.0, 1.0, 10.0]), "{lo:?} {hi:?}");
    }

    #[test]
    fn root_model_is_found_through_the_relationships() {
        let rels = ROOT_RELS.replace("/3D/3dmodel.model", "/3D/other.model");
        let root = model(&mesh_object(1, &[TRI]), r#"<item objectid="1"/>"#);
        let bytes = zip_of(&[("_rels/.rels", rels.as_bytes()), ("3D/other.model", root.as_bytes())]);
        assert_eq!(raw(&bytes).unwrap().len(), 1);
    }

    #[test]
    fn root_model_falls_back_to_the_default_path() {
        let root = model(&mesh_object(1, &[TRI]), r#"<item objectid="1"/>"#);
        let bytes = zip_of(&[("3D/3dmodel.model", root.as_bytes())]);
        assert_eq!(raw(&bytes).unwrap().len(), 1);
    }

    #[test]
    fn objects_unbuilt_are_drawn_when_there_is_no_build_section() {
        let root = model(&mesh_object(1, &[TRI]), "");
        assert_eq!(raw(&package(&root, &[])).unwrap().len(), 1);
    }

    #[test]
    fn z_axis_points_up_on_screen() {
        use crate::viewers::mesh::{State, ink_size};
        // 10 x 10 x 60 post: tall along Z, the build-plate up axis.
        let post: Vec<_> = cube(1.0)
            .into_iter()
            .map(|t| t.map(|v| [v[0] * 10.0, v[1] * 10.0, v[2] * 60.0]))
            .collect();
        let root = model(&mesh_object(1, &post), r#"<item objectid="1"/>"#);
        let (_d, p) = write("post.3mf", &package(&root, &[]));
        let state = State::new(loader::load(&p).unwrap());
        let (w, h) = ink_size(&state, (400.0, 400.0)).expect("post drawn");
        assert!(h > 2 * w, "post drawn {w}x{h}: the Z axis must point up on screen");
    }

    #[test]
    fn routes_through_the_shared_entry_point_including_gcode_3mf() {
        let root = model(&mesh_object(1, &[TRI]), r#"<item objectid="1"/>"#);
        let bytes = package(&root, &[]);
        for name in ["a.3mf", "a.gcode.3mf", "A.3MF"] {
            let (_d, p) = write(name, &bytes);
            assert_eq!(loader::load(&p).unwrap().tris.len(), 1, "{name}");
        }
    }

    #[test]
    fn out_of_range_vertex_index_errors() {
        let root = model(
            r#"<object id="1"><mesh><vertices><vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/></vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>"#,
            r#"<item objectid="1"/>"#,
        );
        fails(&package(&root, &[]), "vertex");
    }

    #[test]
    fn missing_object_id_errors() {
        let root = model(&mesh_object(1, &[TRI]), r#"<item objectid="7"/>"#);
        fails(&package(&root, &[]), "object 7");
    }

    #[test]
    fn missing_production_file_errors() {
        let root = model(
            r#"<object id="2"><components><component p:path="/3D/gone.model" objectid="1"/></components></object>"#,
            r#"<item objectid="2"/>"#,
        );
        fails(&package(&root, &[]), "gone.model");
    }

    #[test]
    fn component_cycle_errors() {
        let root = model(
            r#"<object id="1"><components><component objectid="2"/></components></object><object id="2"><components><component objectid="1"/></components></object>"#,
            r#"<item objectid="1"/>"#,
        );
        fails(&package(&root, &[]), "cycle");
    }

    #[test]
    fn self_referencing_production_file_errors() {
        let root = model(
            r#"<object id="1"><components><component p:path="/3D/3dmodel.model" objectid="1"/></components></object>"#,
            r#"<item objectid="1"/>"#,
        );
        fails(&package(&root, &[]), "cycle");
    }

    #[test]
    fn deep_component_chain_errors() {
        let mut res = mesh_object(1, &[TRI]);
        for i in 2..=200 {
            res += &format!(
                r#"<object id="{i}"><components><component objectid="{}"/></components></object>"#,
                i - 1
            );
        }
        let root = model(&res, r#"<item objectid="200"/>"#);
        fails(&package(&root, &[]), "deep");
    }

    #[test]
    fn instancing_a_big_mesh_many_times_hits_the_work_budget() {
        // 100 x 100 instances of a mesh with 30000 vertices and one
        // triangle: little geometry survives, but each visit reads it all.
        let verts = r#"<vertex x="0" y="0" z="0"/>"#.repeat(30_000);
        let mut res = format!(
            r#"<object id="1"><mesh><vertices>{verts}</vertices><triangles><triangle v1="0" v2="1" v3="2"/></triangles></mesh></object>"#
        );
        let comps = |id: u32, target: u32| {
            format!(
                r#"<object id="{id}"><components>{}</components></object>"#,
                format!(r#"<component objectid="{target}"/>"#).repeat(100)
            )
        };
        res += &comps(2, 1);
        res += &comps(3, 2);
        let root = model(&res, r#"<item objectid="3"/>"#);
        fails(&package(&root, &[]), "instanced");
    }

    #[test]
    fn instancing_triangles_many_times_hits_the_triangle_cap() {
        let mut res = mesh_object(1, &vec![TRI; 1000]);
        let comps = |id: u32, target: u32| {
            format!(
                r#"<object id="{id}"><components>{}</components></object>"#,
                format!(r#"<component objectid="{target}"/>"#).repeat(100)
            )
        };
        res += &comps(2, 1);
        res += &comps(3, 2);
        let root = model(&res, r#"<item objectid="3"/>"#);
        fails(&package(&root, &[]), "too many");
    }

    #[test]
    fn too_many_triangles_errors() {
        let mut v = String::from("<vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"1\" y=\"0\" z=\"0\"/><vertex x=\"0\" y=\"1\" z=\"0\"/>");
        v.push_str("");
        let tri = r#"<triangle v1="0" v2="1" v3="2"/>"#.repeat(MAX_TRIANGLES + 1);
        let res = format!(
            r#"<object id="1"><mesh><vertices>{v}</vertices><triangles>{tri}</triangles></mesh></object>"#
        );
        let root = model(&res, r#"<item objectid="1"/>"#);
        fails(&package(&root, &[]), "too many");
    }

    #[test]
    fn zip_bomb_entry_is_cut_off_at_the_size_limit() {
        // Highly compressible: tens of KB on disk, far past the entry cap
        // once inflated.
        let mut junk = String::from(r#"<model><resources>"#);
        let filler = " ".repeat(1 << 20);
        for _ in 0..(super::MAX_ENTRY_BYTES >> 20) + 2 {
            junk.push_str(&filler);
        }
        let bytes = package(&junk, &[]);
        assert!(bytes.len() < 2 << 20, "bomb is {} bytes", bytes.len());
        fails(&bytes, "too large");
    }

    #[test]
    fn entity_expansion_bomb_errors_promptly() {
        let root = format!(
            r#"<?xml version="1.0"?><!DOCTYPE model [<!ENTITY a "aaaaaaaaaa"><!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;"><!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;"><!ENTITY d "&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;">]><model xmlns="{CORE_NS}"><resources><object id="&d;"/></resources><build/></model>"#
        );
        fails(&package(&root, &[]), "XML");
    }

    #[test]
    fn not_a_zip_and_missing_model_error() {
        fails(b"definitely not a zip file", "3MF");
        fails(&zip_of(&[("readme.txt", b"hi")]), "no mesh in this 3MF");
    }

    #[test]
    fn malformed_xml_and_bad_numbers_error() {
        fails(&package("<model><resources>", &[]), "XML");
        let root = model(
            r#"<object id="1"><mesh><vertices><vertex x="abc" y="0" z="0"/></vertices><triangles/></mesh></object>"#,
            r#"<item objectid="1"/>"#,
        );
        fails(&package(&root, &[]), "number");
        let root = model(&mesh_object(1, &[TRI]), r#"<item objectid="1" transform="1 2 3"/>"#);
        fails(&package(&root, &[]), "transform");
    }

    #[test]
    fn package_without_mesh_says_so() {
        let root = model("", "");
        fails(&package(&root, &[("Metadata/plate_1.png", b"x")]), "no mesh in this 3MF");
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]))
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn a_sliced_package_offers_its_first_plate_picture() {
        let bytes = zip_of(&[
            ("Metadata/plate_9.png", &png(3, 3)),
            ("Metadata/plate_9_small.png", &png(1, 1)),
            ("Metadata/plate_2.png", &png(5, 4)),
            ("Metadata/plate_2.gcode", b"G28"),
        ]);
        let (_d, p) = write("s.gcode.3mf", &bytes);
        let img = embedded_picture(&p).unwrap();
        assert_eq!((img.width(), img.height()), (5, 4));
    }

    #[test]
    fn the_thumbnail_relationship_wins_over_plate_names() {
        let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/Metadata/cover.png" Id="t" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"/></Relationships>"#;
        let bytes = zip_of(&[
            ("_rels/.rels", rels.as_bytes()),
            ("Metadata/plate_1.png", &png(3, 3)),
            ("Metadata/cover.png", &png(7, 2)),
        ]);
        let (_d, p) = write("r.3mf", &bytes);
        let img = embedded_picture(&p).unwrap();
        assert_eq!((img.width(), img.height()), (7, 2));
    }

    #[test]
    fn a_package_without_a_picture_or_with_a_huge_one_errs() {
        let (_d, p) = write("n.3mf", &zip_of(&[("Metadata/plate_1.gcode", b"G28")]));
        assert!(embedded_picture(&p).is_err());
        let (_d2, p2) = write("h.3mf", &zip_of(&[("Metadata/plate_1.png", &png(MAX_PICTURE_SIDE + 1, 1))]));
        assert!(embedded_picture(&p2).is_err());
    }

    #[test]
    fn cancelled_load_stops() {
        let root = model(&mesh_object(1, &cube(1.0)), r#"<item objectid="1"/>"#);
        let (_d, p) = write("m.3mf", &package(&root, &[]));
        let cancel = CancelToken::default();
        cancel.cancel();
        let err = ThreeMfLoader.load_cancellable(&p, &cancel).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
    }

    #[test]
    fn supports_3mf_mimes_and_extensions() {
        use crate::registry::{Rank, Viewer};
        let v = crate::viewers::mesh::MeshViewer;
        for essence in [
            "model/3mf",
            "application/vnd.ms-3mfdocument",
            "application/vnd.ms-package.3dmanufacturing-3dmodel+xml",
        ] {
            let m: mime::Mime = essence.parse().unwrap();
            assert_eq!(v.supports(&m, Path::new("/x/a.bin")), Rank::Preferred);
        }
        let z: mime::Mime = "application/zip".parse().unwrap();
        assert_eq!(v.supports(&z, Path::new("/x/a.gcode.3mf")), Rank::Preferred);
        assert_eq!(v.supports(&z, Path::new("/x/a.zip")), Rank::None);
    }
}
