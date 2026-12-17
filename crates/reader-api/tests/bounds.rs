use reader_api::*;

fn check(input: &mut dyn BoundedReader) {
    use BoundedReadError::*;
    assert_eq!(input.read_at(u64::MAX, 1), Err(OutOfBounds));
    assert_eq!(input.read_at(input.len(), 1), Err(OutOfBounds));
    assert_eq!(input.read_at(input.len(), 0), Ok(vec![]));
    assert_eq!(input.read_at(1, 2).unwrap(), b"pa");
    assert_eq!(input.read_at(0, 2), Err(ReadLimitExceeded));
    assert_eq!(input.read_at(0, 1).unwrap(), b"[");
    assert_eq!(input.read_at(0, 1), Err(ReadLimitExceeded));
}

#[test]
fn cumulative_limits_and_checked_ranges() {
    check(&mut MemoryBoundedReader::with_limit(b"[package]", 3));
    check(&mut FileBoundedReader::open_with_limit("Cargo.toml", 3).unwrap());
    assert_eq!(ReaderSettings::default().max_events, 250_000);
    assert_eq!(ReaderSettings::default().max_read_bytes, 16 * 1024 * 1024);
}
