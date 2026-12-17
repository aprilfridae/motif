wit_bindgen::generate!({ world: "reader", path: "../../../../sdk/wit" });
use motif::reader::{host_io, types::*};
use std::cell::Cell;
thread_local! {static CALLS: Cell<u32> = const { Cell::new(0) };}

struct Bad;
impl Guest for Bad {
    fn probe(_: Vec<u8>, _: u64) -> ProbeResult {
        ProbeResult::Recognized
    }
    fn extract(_: ReaderSettings) -> ExtractionBatch {
        let len = host_io::file_length();
        let input = host_io::read_at(0, len as u32).unwrap();
        let mut batch = ExtractionBatch {
            facts: vec![],
            references: vec![],
            segments: vec![],
            previews: vec![],
            status: CompletionStatus::Complete,
        };
        let mut fact = Fact {
            id: "bad".into(),
            anchor: "byte:0".into(),
            key: "format".into(),
            value: "bad".into(),
            confidence: 1.0,
        };
        match input.as_slice() {
            b"bounds" => {
                let _ = host_io::read_at(len, 1);
            }
            b"unstable" => CALLS.with(|count| {
                fact.value = count.get().to_string();
                count.set(count.get() + 1);
            }),
            b"receipt" => fact.key = "host.receipt".into(),
            b"duplicate" => batch.facts.push(fact.clone()),
            b"nan" => fact.confidence = f64::NAN,
            b"loop" => loop {
                std::hint::spin_loop()
            },
            _ => batch.status = CompletionStatus::Partial,
        }
        batch.facts.push(fact);
        batch
    }
}
export!(Bad);
