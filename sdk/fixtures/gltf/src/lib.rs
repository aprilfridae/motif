wit_bindgen::generate!({ world: "reader", path: "../../wit" });
use motif::reader::{host_io, types::*};

struct Gltf;

impl Guest for Gltf {
    fn probe(prefix: Vec<u8>, _: u64) -> ProbeResult {
        match serde_json::from_slice::<serde_json::Value>(&prefix) {
            Ok(doc) if doc.pointer("/asset/version").and_then(|v| v.as_str()) == Some("2.0") => {
                ProbeResult::Recognized
            }
            Err(e) if e.is_eof() => ProbeResult::Possible,
            _ => ProbeResult::Unsupported,
        }
    }

    fn extract(settings: ReaderSettings) -> ExtractionBatch {
        let mut batch = ExtractionBatch {
            facts: vec![],
            references: vec![],
            segments: vec![],
            previews: vec![],
            status: CompletionStatus::Quarantined,
        };
        let len = host_io::file_length();
        if len > settings.max_read_bytes {
            return batch;
        }
        let Ok(bytes) = host_io::read_at(0, len as u32) else {
            return batch;
        };
        let doc = match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(doc) => doc,
            Err(e) => {
                if e.is_eof() {
                    batch.status = CompletionStatus::Partial
                }
                return batch;
            }
        };
        let Some("2.0") = doc.pointer("/asset/version").and_then(|v| v.as_str()) else {
            return batch;
        };
        let images = doc
            .get("images")
            .and_then(|v| v.as_array())
            .map_or(&[][..], Vec::as_slice);
        let fact = |id: &str, anchor: &str, key: &str, value| Fact {
            id: id.into(),
            anchor: anchor.into(),
            key: key.into(),
            value,
            confidence: 1.0,
        };
        batch.facts.push(fact(
            "version",
            "/asset/version",
            "gltf.version",
            "2.0".into(),
        ));
        batch.facts.push(fact(
            "images",
            "/images",
            "image.count",
            images.len().to_string(),
        ));
        for (i, image) in images.iter().enumerate() {
            if let Some(uri) = image.get("uri").and_then(|v| v.as_str()) {
                batch.references.push(Reference {
                    id: format!("image-{i}"),
                    anchor: format!("/images/{i}/uri"),
                    role: "texture".into(),
                    raw: uri.into(),
                });
            }
        }
        batch.status = CompletionStatus::Complete;
        batch
    }
}
export!(Gltf);
