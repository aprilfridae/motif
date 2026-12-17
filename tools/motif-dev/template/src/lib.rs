wit_bindgen::generate!({ world: "reader" });
use motif::reader::{host_io, types::*};

struct Reader;
impl Guest for Reader {
    fn probe(prefix: Vec<u8>, _: u64) -> ProbeResult {
        if prefix.starts_with(b"MOTIF") {
            ProbeResult::Recognized
        } else {
            ProbeResult::Unsupported
        }
    }

    fn extract(_: ReaderSettings) -> ExtractionBatch {
        let mut batch = ExtractionBatch {
            facts: vec![],
            references: vec![],
            segments: vec![],
            previews: vec![],
            status: CompletionStatus::Quarantined,
        };
        if host_io::file_length() >= 5 && host_io::read_at(0, 5).as_deref() == Ok(b"MOTIF") {
            batch.status = CompletionStatus::Complete;
            batch.facts.push(Fact {
                id: "magic".into(),
                anchor: "byte:0".into(),
                key: "format".into(),
                value: "MOTIF".into(),
                confidence: 1.0,
            });
        }
        batch
    }
}
export!(Reader);
