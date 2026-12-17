//! glTF 2.0 metadata extraction. URIs are evidence only and are never resolved.
//! Bounds are the union of POSITION accessor bounds in mesh-local coordinates.
use reader_api::*;
use serde::Deserialize;
use serde_json::{json, Number, Value};

#[derive(Default, Debug)]
pub struct GltfReader;
impl Reader for GltfReader {
    fn id(&self) -> &'static str {
        "gltf"
    }
    fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["gltf", "glb"]
    }
    fn probe(&self, prefix: &[u8], _: u64) -> ProbeResult {
        let prefix = prefix.trim_ascii_start();
        if prefix.starts_with(b"glTF\x02\0\0\0")
            || (prefix.starts_with(b"{") && prefix.windows(7).any(|w| w == b"\"asset\""))
        {
            ProbeResult::Recognized
        } else {
            ProbeResult::Unsupported
        }
    }
    fn extract(&self, input: &mut dyn BoundedReader, settings: &ReaderSettings) -> ExtractionBatch {
        let mut out = ExtractionBatch::new(self);
        match document(input, settings.max_read_bytes) {
            Err(reason) => out.status = CompletionStatus::Quarantined { reason },
            Ok(doc) => {
                if let Err(reason) = doc.describe(&mut out) {
                    out.status = CompletionStatus::Partial {
                        reason: reason.into(),
                    }
                }
            }
        }
        out
    }
}

fn document(input: &mut dyn BoundedReader, limit: u64) -> Result<Document, String> {
    let total = input.len();
    let mut remaining = limit;
    let mut range = |offset: u64, len: u64| -> Result<Vec<u8>, String> {
        remaining = remaining.checked_sub(len).ok_or("read budget exceeded")?;
        let len = usize::try_from(len).map_err(|_| "range too large")?;
        let data = input.read_at(offset, len).map_err(|e| format!("{e:?}"))?;
        if data.len() != len {
            return Err("short read".into());
        }
        Ok(data)
    };
    let mut prefix = range(0, 4)?;
    let bytes = if prefix == b"glTF" {
        let header = range(4, 16)?;
        let word = |i: usize| u32::from_le_bytes(header[i..i + 4].try_into().unwrap()) as u64;
        if word(0) != 2 || word(4) != total || &header[12..] != b"JSON" {
            return Err("invalid GLB header".into());
        }
        let len = word(8);
        if !len.is_multiple_of(4) || 20 + len > total {
            return Err("invalid JSON chunk length".into());
        }
        let mut offset = 20 + len;
        while offset < total {
            let chunk = range(offset, 8)?;
            let size = u32::from_le_bytes(chunk[..4].try_into().unwrap()) as u64;
            offset += 8 + size;
            if !size.is_multiple_of(4) || offset > total || &chunk[4..] == b"JSON" {
                return Err("invalid GLB chunk".into());
            }
        }
        range(20, len)?
    } else {
        prefix.extend(range(4, total.checked_sub(4).ok_or("truncated document")?)?);
        prefix
    };
    let doc: Document = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if doc.asset.version != "2.0" {
        return Err("expected glTF 2.0".into());
    }
    Ok(doc)
}

#[derive(Deserialize)]
struct Asset {
    version: String,
    generator: Option<String>,
}
#[derive(Deserialize)]
struct Resource {
    uri: Option<String>,
}
#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}
#[derive(Deserialize)]
struct Mesh {
    name: Option<String>,
    #[serde(default)]
    primitives: Vec<Primitive>,
}
#[derive(Deserialize)]
struct Primitive {
    mode: Option<u32>,
    indices: Option<usize>,
    #[serde(default)]
    attributes: Attributes,
}
#[derive(Default, Deserialize)]
struct Attributes {
    #[serde(rename = "POSITION")]
    position: Option<usize>,
}
#[derive(Deserialize)]
struct Accessor {
    count: u64,
    min: Option<Vec<Number>>,
    max: Option<Vec<Number>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Document {
    asset: Asset,
    #[serde(default)]
    scenes: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    nodes: Vec<Named>,
    #[serde(default)]
    meshes: Vec<Mesh>,
    #[serde(default)]
    materials: Vec<Named>,
    #[serde(default)]
    textures: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    animations: Vec<Named>,
    #[serde(default)]
    extensions_used: Vec<String>,
    #[serde(default)]
    extensions_required: Vec<String>,
    #[serde(default)]
    images: Vec<Resource>,
    #[serde(default)]
    buffers: Vec<Resource>,
    #[serde(default)]
    accessors: Vec<Accessor>,
}

impl Document {
    fn describe(&self, out: &mut ExtractionBatch) -> Result<(), &'static str> {
        out.fact("gltf.version", &*self.asset.version, "/asset/version");
        out.fact(
            "gltf.generator",
            json!(self.asset.generator),
            "/asset/generator",
        );
        out.fact(
            "gltf.extensions_used",
            json!(self.extensions_used),
            "/extensionsUsed",
        );
        out.fact(
            "gltf.extensions_required",
            json!(self.extensions_required),
            "/extensionsRequired",
        );
        out.fact("gltf.scene_count", self.scenes.len(), "/scenes");
        out.fact("gltf.texture_count", self.textures.len(), "/textures");
        names(
            out,
            "node",
            "nodes",
            self.nodes.iter().map(|n| n.name.as_deref()),
        );
        names(
            out,
            "material",
            "materials",
            self.materials.iter().map(|n| n.name.as_deref()),
        );
        names(
            out,
            "animation",
            "animations",
            self.animations.iter().map(|n| n.name.as_deref()),
        );
        names(
            out,
            "mesh",
            "meshes",
            self.meshes.iter().map(|n| n.name.as_deref()),
        );
        for (items, group, role) in [
            (&self.images, "images", "texture"),
            (&self.buffers, "buffers", "buffer"),
        ] {
            for (i, item) in items.iter().enumerate() {
                let Some(uri) = &item.uri else { continue };
                let anchor = format!("/{group}/{i}/uri");
                if uri.starts_with("data:") {
                    if group == "images" {
                        out.fact("gltf.embedded_image", true, anchor)
                    }
                } else {
                    out.references.push(Reference {
                        raw: uri.clone(),
                        role: role.into(),
                        anchor,
                        encoding: Some("utf-8".into()),
                        byte_offset: None,
                        uncertain: false,
                    })
                }
            }
        }
        self.geometry(out)
    }

    fn geometry(&self, out: &mut ExtractionBatch) -> Result<(), &'static str> {
        let mut triangles = 0u64;
        let mut min = None;
        let mut max = None;
        let primitives = self.meshes.iter().flat_map(|mesh| &mesh.primitives);
        out.fact(
            "gltf.primitive_count",
            primitives.clone().count(),
            "/meshes",
        );
        for p in primitives {
            let position = p
                .attributes
                .position
                .map(|i| self.accessors.get(i).ok_or("missing POSITION accessor"))
                .transpose()?;
            if let Some(accessor) = position {
                include(&mut min, accessor.min.as_deref(), true)?;
                include(&mut max, accessor.max.as_deref(), false)?;
            }
            let mode = p.mode.unwrap_or(4);
            if !matches!(mode, 4..=6) {
                continue;
            }
            let elements = match p.indices {
                Some(index) => self.accessors.get(index),
                None => position,
            }
            .ok_or("missing triangle accessor")?
            .count;
            let count = if mode == 4 {
                elements / 3
            } else {
                elements.saturating_sub(2)
            };
            triangles = triangles
                .checked_add(count)
                .ok_or("triangle count overflow")?;
        }
        out.fact("gltf.triangle_count", triangles, "/meshes");
        out.fact("gltf.bounds_min", json!(min), "/meshes");
        out.fact("gltf.bounds_max", json!(max), "/meshes");
        Ok(())
    }
}

fn include(
    bounds: &mut Option<[Number; 3]>,
    point: Option<&[Number]>,
    minimum: bool,
) -> Result<(), &'static str> {
    let Some(point) = point else { return Ok(()) };
    let point: &[Number; 3] = point.try_into().map_err(|_| "invalid POSITION bounds")?;
    let current = bounds.get_or_insert_with(|| point.clone());
    for (value, next) in current.iter_mut().zip(point) {
        let (a, b) = (value.as_f64(), next.as_f64());
        if (minimum && b < a) || (!minimum && b > a) {
            *value = next.clone()
        }
    }
    Ok(())
}

fn names<'a>(
    out: &mut ExtractionBatch,
    kind: &str,
    group: &str,
    items: impl ExactSizeIterator<Item = Option<&'a str>>,
) {
    out.fact(
        format!("gltf.{kind}_count"),
        items.len(),
        format!("/{group}"),
    );
    let mut names = vec![];
    for (i, name) in items.enumerate() {
        if let Some(name) = name {
            names.push(name);
            out.segments.push(SegmentDraft {
                kind: kind.into(),
                locator: format!("/{group}/{i}/name"),
                summary: name.into(),
                metadata: Value::Null,
            });
        }
    }
    out.fact(
        format!("gltf.{kind}_names"),
        json!(names),
        format!("/{group}"),
    );
}
