use broker::indexer::CatalogWatchSink;
use catalog::{Catalog, EntryInput, FileStat, RootId};
use query::{
    decode_wav_reader, peak_pyramid, timbre_vector, top_k_similar, top_k_similar_unit, DIMENSIONS,
};
use rusqlite::params;
use serde::Serialize;
use std::fs;
use std::hint::black_box;
use std::io::Cursor;
use std::time::Instant;
use watch::{reconcile, OsVolumeProbe, RootRecord, ScanCursor, ScanPolicy, VolumeProbe, VolumeState};

#[derive(Debug, Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        // SplitMix64
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
    fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
    }
    fn next_signed_f32(&mut self) -> f32 {
        self.next_f32() * 2.0 - 1.0
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[derive(Serialize)]
struct IngestMetrics {
    files: usize,
    total_ms: f64,
    files_per_sec: f64,
}

#[derive(Serialize)]
struct QueryLatencyMetrics {
    rows: usize,
    queries: usize,
    total_hits: usize,
    p50_ms: f64,
    p95_ms: f64,
    qps: f64,
}

#[derive(Serialize)]
struct WatchReconcileMetrics {
    files: usize,
    cold_ms: f64,
    cold_files_per_sec: f64,
    warm_ms: f64,
    warm_files_per_sec: f64,
}

#[derive(Serialize)]
struct AudioDspMetrics {
    files: usize,
    total_ms: f64,
    ms_per_file: f64,
    files_per_sec: f64,
    checksum: f64,
}

#[derive(Serialize)]
struct DspScanMetrics {
    vectors: usize,
    queries: usize,
    top_k: usize,
    p50_ms: f64,
    p95_ms: f64,
    vectors_per_sec: f64,
    checksum: f64,
}

#[derive(Serialize)]
struct BenchReport {
    ingest_10k: IngestMetrics,
    ingest_10k_single: IngestMetrics,
    exact_100k: QueryLatencyMetrics,
    fts_100k: QueryLatencyMetrics,
    watch_reconcile_2k: WatchReconcileMetrics,
    audio_dsp_100: AudioDspMetrics,
    dsp_scan_100k: DspScanMetrics,
    dsp_scan_100k_unit: DspScanMetrics,
}

fn make_ingest_items(n: usize) -> Vec<(EntryInput, FileStat)> {
    let mut items = Vec::with_capacity(n);
    for i in 0..n {
        let pack = i / 100;
        let relpath = format!("pack_{pack:03}/sample_{i:05}.wav").into_bytes();
        let mut fs_key = Vec::with_capacity(16);
        fs_key.extend_from_slice(&1u64.to_le_bytes());
        fs_key.extend_from_slice(&(100_000u64 + i as u64).to_le_bytes());
        let digest = blake3::hash(&i.to_le_bytes()).to_hex().to_string();
        items.push((
            EntryInput {
                relpath,
                fs_key: Some(fs_key),
                kind: Some("audio".to_string()),
            },
            FileStat {
                bytes: 4096 + (i as u64 % 8192),
                mtime_ns: 1_700_000_000_000_000_000 + i as i64 * 1_000,
                digest: Some(digest),
                observed_ns: 1_700_000_100_000_000_000,
                metadata_json: None,
            },
        ));
    }
    items
}

fn bench_ingest_10k() -> (IngestMetrics, IngestMetrics) {
    const N: usize = 10_000;
    let items = make_ingest_items(N);

    // Batch ingestion via Catalog::observe_batch
    let dir_batch = tempfile::tempdir().unwrap();
    let catalog_batch = Catalog::open(dir_batch.path().join("ingest_batch.db")).unwrap();
    catalog_batch
        .enroll_root("studio", "Studio", b"/studio", "vol-studio", true)
        .unwrap();

    let t0 = Instant::now();
    let results = catalog_batch.observe_batch("studio", &items).unwrap();
    let elapsed_batch = t0.elapsed();
    assert_eq!(results.len(), N);
    black_box(results);
    let loc_count: i64 = catalog_batch
        .conn()
        .query_row("SELECT count(*) FROM location", [], |r| r.get(0))
        .unwrap();
    assert_eq!(loc_count as usize, N);

    let batch_metrics = IngestMetrics {
        files: N,
        total_ms: elapsed_batch.as_secs_f64() * 1000.0,
        files_per_sec: N as f64 / elapsed_batch.as_secs_f64(),
    };

    // Single-item ingestion via Catalog::observe in a loop
    let dir_single = tempfile::tempdir().unwrap();
    let catalog_single = Catalog::open(dir_single.path().join("ingest_single.db")).unwrap();
    catalog_single
        .enroll_root("studio", "Studio", b"/studio", "vol-studio", true)
        .unwrap();

    let t1 = Instant::now();
    for (entry, stat) in &items {
        let res = catalog_single.observe("studio", entry, stat).unwrap();
        black_box(res);
    }
    let elapsed_single = t1.elapsed();
    let single_count: i64 = catalog_single
        .conn()
        .query_row("SELECT count(*) FROM location", [], |r| r.get(0))
        .unwrap();
    assert_eq!(single_count as usize, N);

    let single_metrics = IngestMetrics {
        files: N,
        total_ms: elapsed_single.as_secs_f64() * 1000.0,
        files_per_sec: N as f64 / elapsed_single.as_secs_f64(),
    };

    (batch_metrics, single_metrics)
}

fn populate_100k_db(catalog: &Catalog) {
    catalog
        .enroll_root("ssd", "Studio SSD", b"/studio", "vol-ssd", true)
        .unwrap();
    catalog
        .enroll_root("usb", "Sample Drive", b"/samples", "vol-usb", false)
        .unwrap();

    const FAMILIES: [&str; 10] = [
        "kick", "snare", "hat", "clap", "bass", "synth", "piano", "pad", "perc", "vocal",
    ];
    const ADJECTIVES: [&str; 16] = [
        "warm", "punchy", "dusty", "bright", "dark", "crisp", "deep", "lush", "gritty", "clean",
        "vintage", "tight", "heavy", "soft", "wide", "dry",
    ];
    const STYLES: [&str; 12] = [
        "analog", "trap", "house", "techno", "lofi", "ambient", "boom", "jungle", "soul", "funk",
        "cinematic", "minimal",
    ];
    const KEYS: [&str; 12] = [
        "Cmin", "Dmin", "Emin", "Fmin", "Gmin", "Amin", "Cmaj", "Dmaj", "Emaj", "Fmaj", "Gmaj",
        "Amaj",
    ];

    let conn = catalog.conn();
    conn.execute_batch("BEGIN IMMEDIATE;").unwrap();
    {
        let mut ins_loc = conn
            .prepare(
                "INSERT INTO location(id,root_id,relpath,search_key,stem,ext,kind,fs_key,live,head_rev)
                 VALUES(?1,?2,?3,?4,?5,?6,'audio',?7,1,?8)",
            )
            .unwrap();
        let mut ins_content = conn
            .prepare("INSERT OR IGNORE INTO content(digest,bytes) VALUES(?1,?2)")
            .unwrap();
        let mut ins_rev = conn
            .prepare(
                "INSERT INTO revision(id,loc,seq,digest,size_bytes,mtime_ns,observed_ns,metadata_json)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,'{}')",
            )
            .unwrap();
        let mut ins_seg = conn
            .prepare(
                "INSERT INTO segment(rev,recipe,kind,locator,summary,metadata_json)
                 VALUES(?1,'reader.tags.v1','tags','meta',?2,'{}')",
            )
            .unwrap();

        for i in 0..100_000usize {
            let root = if i < 50_000 { "ssd" } else { "usb" };
            let sensitive = i < 50_000;
            let pack = (i / 250) % 200;
            let kit = (i / 25) % 10;
            let fam = FAMILIES[i % FAMILIES.len()];
            let rel_str = format!("packs/pack_{pack:03}/kit_{kit:02}/{fam}_{i:06}.wav");
            let search_key = if sensitive {
                rel_str.clone()
            } else {
                rel_str.to_ascii_lowercase()
            };
            let stem = format!("{fam}_{i:06}");
            let loc_id = format!("loc-{i:06}");
            let mut fs_key = [0u8; 16];
            fs_key[..8].copy_from_slice(&(if sensitive { 1u64 } else { 2u64 }).to_le_bytes());
            fs_key[8..].copy_from_slice(&(i as u64 + 1).to_le_bytes());
            let bytes = 44100u64 + (i as u64 % 96000);
            let digest = format!("dig-{i:06}");

            let head_rev = if i % 10 == 0 {
                format!("rev-{i:06}-2")
            } else {
                format!("rev-{i:06}-1")
            };

            ins_loc
                .execute(params![
                    loc_id,
                    root,
                    rel_str.as_bytes(),
                    search_key,
                    stem,
                    "wav",
                    &fs_key[..],
                    head_rev,
                ])
                .unwrap();

            // Give every 10th file a historical revision (seq=1) plus current head (seq=2)
            if i % 10 == 0 {
                let old_digest = format!("old-{i:06}");
                let old_rev = format!("rev-{i:06}-1");
                ins_content.execute(params![old_digest, bytes]).unwrap();
                ins_rev
                    .execute(params![
                        old_rev,
                        loc_id,
                        1i64,
                        old_digest,
                        bytes,
                        1_700_000_000i64,
                        1_700_000_000i64
                    ])
                    .unwrap();

                ins_content.execute(params![digest, bytes]).unwrap();
                ins_rev
                    .execute(params![
                        head_rev,
                        loc_id,
                        2i64,
                        digest,
                        bytes,
                        1_700_001_000i64,
                        1_700_001_000i64
                    ])
                    .unwrap();
            } else {
                ins_content.execute(params![digest, bytes]).unwrap();
                ins_rev
                    .execute(params![
                        head_rev,
                        loc_id,
                        1i64,
                        digest,
                        bytes,
                        1_700_000_000i64,
                        1_700_000_000i64
                    ])
                    .unwrap();
            }

            let adj = ADJECTIVES[(i * 7 + i / 13) % ADJECTIVES.len()];
            let style = STYLES[(i * 5 + i / 29) % STYLES.len()];
            let key = KEYS[(i * 3 + i / 17) % KEYS.len()];
            let bpm = 80 + (i % 65);
            let summary = format!(
                "{adj} {style} {fam} sample pack_{pack:03} kit_{kit:02} {key} {bpm}bpm take_{:04}",
                i % 1000
            );
            ins_seg.execute(params![head_rev, summary]).unwrap();
        }
    }
    conn.execute_batch("COMMIT;").unwrap();
}

fn bench_exact_and_fts_100k() -> (QueryLatencyMetrics, QueryLatencyMetrics) {
    let dir = tempfile::tempdir().unwrap();
    let catalog = Catalog::open(dir.path().join("search_100k.db")).unwrap();
    populate_100k_db(&catalog);

    let roots: Vec<RootId> = vec!["ssd".into(), "usb".into()];
    const FAMILIES: [&str; 10] = [
        "kick", "snare", "hat", "clap", "bass", "synth", "piano", "pad", "perc", "vocal",
    ];
    const ADJECTIVES: [&str; 16] = [
        "warm", "punchy", "dusty", "bright", "dark", "crisp", "deep", "lush", "gritty", "clean",
        "vintage", "tight", "heavy", "soft", "wide", "dry",
    ];
    const STYLES: [&str; 12] = [
        "analog", "trap", "house", "techno", "lofi", "ambient", "boom", "jungle", "soul", "funk",
        "cinematic", "minimal",
    ];

    // Exact lookup queries (10 warmup + 200 measured)
    let mut exact_queries = Vec::with_capacity(210);
    let mut rng = Rng::new(0xE1AC7_100_000);
    for q_idx in 0..210 {
        let i = (rng.next_u64() as usize) % 100_000;
        let fam = FAMILIES[i % FAMILIES.len()];
        let pack = (i / 250) % 200;
        let kit = (i / 25) % 10;
        let q = match q_idx % 5 {
            0 => format!("{fam}_{i:06}"),
            1 => format!("{fam}_{i:06}.wav"),
            2 => {
                // Uppercase filename against case-insensitive usb root or sensitive ssd
                format!("{}_{i:06}.WAV", fam.to_ascii_uppercase())
            }
            3 => format!("packs/pack_{pack:03}/kit_{kit:02}/{fam}_{i:06}.wav"),
            _ => format!("nonexistent_sample_{q_idx:04}.wav"),
        };
        exact_queries.push(q);
    }

    for q in &exact_queries[..10] {
        black_box(catalog.exact_lookup(q, &roots).unwrap());
    }
    let mut exact_latencies = Vec::with_capacity(200);
    let mut exact_hits = 0usize;
    let exact_total_t0 = Instant::now();
    for q in &exact_queries[10..] {
        let t0 = Instant::now();
        let hits = catalog.exact_lookup(q, &roots).unwrap();
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
        exact_hits += hits.len();
        black_box(hits);
        exact_latencies.push(dt_ms);
    }
    let exact_total_secs = exact_total_t0.elapsed().as_secs_f64();
    assert!(exact_hits > 100, "expected >100 exact hits, got {exact_hits}");
    exact_latencies.sort_by(|a, b| a.total_cmp(b));

    let exact_metrics = QueryLatencyMetrics {
        rows: 100_000,
        queries: 200,
        total_hits: exact_hits,
        p50_ms: percentile(&exact_latencies, 0.50),
        p95_ms: percentile(&exact_latencies, 0.95),
        qps: 200.0 / exact_total_secs,
    };

    // FTS5 phrase queries (10 warmup + 200 measured)
    let mut fts_queries = Vec::with_capacity(210);
    let mut rng_fts = Rng::new(0xF75_100_000);
    for _ in 0..210 {
        let adj = ADJECTIVES[(rng_fts.next_u64() as usize) % ADJECTIVES.len()];
        let style = STYLES[(rng_fts.next_u64() as usize) % STYLES.len()];
        let fam = FAMILIES[(rng_fts.next_u64() as usize) % FAMILIES.len()];
        fts_queries.push(format!("\"{adj} {style} {fam}\""));
    }

    for q in &fts_queries[..10] {
        black_box(catalog.fts_search(q, &roots, 20).unwrap());
    }
    let mut fts_latencies = Vec::with_capacity(200);
    let mut fts_hits = 0usize;
    let fts_total_t0 = Instant::now();
    for q in &fts_queries[10..] {
        let t0 = Instant::now();
        let hits = catalog.fts_search(q, &roots, 20).unwrap();
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
        fts_hits += hits.len();
        black_box(hits);
        fts_latencies.push(dt_ms);
    }
    let fts_total_secs = fts_total_t0.elapsed().as_secs_f64();
    assert!(fts_hits > 100, "expected >100 fts hits, got {fts_hits}");
    fts_latencies.sort_by(|a, b| a.total_cmp(b));

    let fts_metrics = QueryLatencyMetrics {
        rows: 100_000,
        queries: 200,
        total_hits: fts_hits,
        p50_ms: percentile(&fts_latencies, 0.50),
        p95_ms: percentile(&fts_latencies, 0.95),
        qps: 200.0 / fts_total_secs,
    };

    (exact_metrics, fts_metrics)
}

fn bench_watch_reconcile_2k() -> WatchReconcileMetrics {
    const N: usize = 2_000;
    let media_dir = tempfile::tempdir().unwrap();
    let db_dir = tempfile::tempdir().unwrap();

    // Create 2,000 real files across 20 subdirectories (2 KiB each)
    let mut payload = vec![0u8; 2048];
    for d in 0..20 {
        let sub = media_dir.path().join(format!("folder_{d:02}"));
        fs::create_dir_all(&sub).unwrap();
        for f in 0..100 {
            let idx = d * 100 + f;
            for (j, byte) in payload.iter_mut().enumerate() {
                *byte = ((idx * 31 + j * 17) & 0xff) as u8;
            }
            fs::write(sub.join(format!("clip_{idx:04}.wav")), &payload).unwrap();
        }
    }

    let probe = OsVolumeProbe;
    let VolumeState::Online { volume_token } = probe.probe_volume(media_dir.path()) else {
        panic!("tempdir volume should be online");
    };

    let catalog = Catalog::open(db_dir.path().join("watch.db")).unwrap();
    catalog
        .enroll_root(
            "watch_root",
            "Watch Bench",
            media_dir.path().as_os_str().as_encoded_bytes(),
            &volume_token,
            true,
        )
        .unwrap();

    let root = RootRecord {
        id: "watch_root".into(),
        mount_path: media_dir.path().to_path_buf(),
        volume_token,
        online: true,
        epoch: 1,
    };
    let sink = CatalogWatchSink::new(&catalog);
    let policy = ScanPolicy::default();

    let t0 = Instant::now();
    let cold = reconcile(&root, &ScanCursor::new(&root), &sink, &probe, &policy).unwrap();
    let cold_elapsed = t0.elapsed();
    assert!(cold.converged, "cold scan should converge: {cold:?}");
    assert_eq!(cold.created, N);

    let t1 = Instant::now();
    let warm = reconcile(&root, &cold.next_cursor, &sink, &probe, &policy).unwrap();
    let warm_elapsed = t1.elapsed();
    assert!(warm.converged, "warm scan should converge: {warm:?}");
    assert_eq!(warm.unchanged, N);
    assert_eq!(warm.created, 0);

    WatchReconcileMetrics {
        files: N,
        cold_ms: cold_elapsed.as_secs_f64() * 1000.0,
        cold_files_per_sec: N as f64 / cold_elapsed.as_secs_f64(),
        warm_ms: warm_elapsed.as_secs_f64() * 1000.0,
        warm_files_per_sec: N as f64 / warm_elapsed.as_secs_f64(),
    }
}

fn synth_wav_1s(seed: u64, channels: u16) -> Vec<u8> {
    let rate = 48_000u32;
    let frames = rate as usize;
    let mut rng = Rng::new(seed);
    let mut buf = Cursor::new(Vec::with_capacity(frames * channels as usize * 2 + 64));
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::new(&mut buf, spec).unwrap();
    let base_hz = 55.0 + (seed % 400) as f32;
    let decay = 3.0 + (seed % 10) as f32;
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let env = (-decay * t).exp();
        let tone = (std::f32::consts::TAU * base_hz * t).sin() * 0.55
            + (std::f32::consts::TAU * (base_hz * 2.01) * t).sin() * 0.25
            + rng.next_signed_f32() * 0.12;
        let left = (tone * env).clamp(-0.98, 0.98);
        let s_l = (left * 32767.0) as i16;
        writer.write_sample(s_l).unwrap();
        if channels == 2 {
            let right = ((tone * 0.92 + (std::f32::consts::TAU * (base_hz * 1.5) * t).cos() * 0.08)
                * env)
                .clamp(-0.98, 0.98);
            let s_r = (right * 32767.0) as i16;
            writer.write_sample(s_r).unwrap();
        }
    }
    writer.finalize().unwrap();
    buf.into_inner()
}

fn bench_audio_dsp_100() -> AudioDspMetrics {
    const N: usize = 100;
    let wavs: Vec<Vec<u8>> = (0..N)
        .map(|i| synth_wav_1s(0xA0D10 + i as u64, if i % 2 == 0 { 1 } else { 2 }))
        .collect();

    let t0 = Instant::now();
    let mut checksum = 0.0f64;
    for wav in &wavs {
        let decoded = decode_wav_reader(Cursor::new(wav.as_slice())).unwrap();
        let peaks = peak_pyramid(&decoded.mono);
        let timbre = timbre_vector(&decoded.mono, decoded.info.sample_rate);
        checksum += peaks.bars_64[0] as f64
            + peaks.bars_200[100] as f64
            + peaks.bars_600[300] as f64
            + timbre.values[0] as f64
            + timbre.values[89] as f64;
        black_box((decoded.info.duration_ms, &peaks, &timbre));
    }
    let elapsed = t0.elapsed();
    let total_ms = elapsed.as_secs_f64() * 1000.0;

    AudioDspMetrics {
        files: N,
        total_ms,
        ms_per_file: total_ms / N as f64,
        files_per_sec: N as f64 / elapsed.as_secs_f64(),
        checksum,
    }
}

fn random_unit_vec(rng: &mut Rng) -> [f32; DIMENSIONS] {
    let mut v = [0.0f32; DIMENSIONS];
    let mut norm_sq = 0.0f64;
    for slot in &mut v {
        let x = rng.next_f32();
        *slot = x;
        norm_sq += (x as f64) * (x as f64);
    }
    let inv = (1.0 / norm_sq.sqrt()) as f32;
    for slot in &mut v {
        *slot *= inv;
    }
    v
}

fn bench_dsp_scan_100k() -> (DspScanMetrics, DspScanMetrics) {
    const N: usize = 100_000;
    const WARMUPS: usize = 5;
    const QUERIES: usize = 50;
    const TOP_K: usize = 20;

    let mut rng = Rng::new(0xD5B_90D);
    let ids: Vec<String> = (0..N).map(|i| format!("rev_{i:06}")).collect();
    let id_refs: Vec<&str> = ids.iter().map(|s| s.as_str()).collect();
    let vecs: Vec<[f32; DIMENSIONS]> = (0..N).map(|_| random_unit_vec(&mut rng)).collect();
    let candidates: Vec<(&str, [f32; DIMENSIONS])> = ids
        .iter()
        .zip(vecs.iter())
        .map(|(id, v)| (id.as_str(), *v))
        .collect();
    let queries: Vec<[f32; DIMENSIONS]> = (0..WARMUPS + QUERIES)
        .map(|_| random_unit_vec(&mut rng))
        .collect();

    // 1. Standard top_k_similar
    for q in &queries[..WARMUPS] {
        black_box(top_k_similar(q, &candidates, TOP_K));
    }

    let mut latencies = Vec::with_capacity(QUERIES);
    let mut checksum = 0.0f64;
    let total_t0 = Instant::now();
    for q in &queries[WARMUPS..] {
        let t0 = Instant::now();
        let top = top_k_similar(q, &candidates, TOP_K);
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(top.len(), TOP_K);
        checksum += top[0].1 as f64 + top[TOP_K - 1].1 as f64;
        black_box(top);
        latencies.push(dt_ms);
    }
    let total_secs = total_t0.elapsed().as_secs_f64();
    latencies.sort_by(|a, b| a.total_cmp(b));

    let standard = DspScanMetrics {
        vectors: N,
        queries: QUERIES,
        top_k: TOP_K,
        p50_ms: percentile(&latencies, 0.50),
        p95_ms: percentile(&latencies, 0.95),
        vectors_per_sec: (QUERIES * N) as f64 / total_secs,
        checksum,
    };

    // 2. Pre-normalized contiguous-matrix top_k_similar_unit
    for q in &queries[..WARMUPS] {
        black_box(top_k_similar_unit(q, &id_refs, &vecs, TOP_K));
    }

    let mut unit_latencies = Vec::with_capacity(QUERIES);
    let mut unit_checksum = 0.0f64;
    let unit_t0 = Instant::now();
    for q in &queries[WARMUPS..] {
        let t0 = Instant::now();
        let top = top_k_similar_unit(q, &id_refs, &vecs, TOP_K);
        let dt_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(top.len(), TOP_K);
        unit_checksum += top[0].1 as f64 + top[TOP_K - 1].1 as f64;
        black_box(top);
        unit_latencies.push(dt_ms);
    }
    let unit_total_secs = unit_t0.elapsed().as_secs_f64();
    unit_latencies.sort_by(|a, b| a.total_cmp(b));

    let unit = DspScanMetrics {
        vectors: N,
        queries: QUERIES,
        top_k: TOP_K,
        p50_ms: percentile(&unit_latencies, 0.50),
        p95_ms: percentile(&unit_latencies, 0.95),
        vectors_per_sec: (QUERIES * N) as f64 / unit_total_secs,
        checksum: unit_checksum,
    };

    (standard, unit)
}

fn main() {
    eprintln!("Running Motif release benchmark suite...");
    let (ingest_10k, ingest_10k_single) = bench_ingest_10k();
    eprintln!("  [1/6] ingest_10k done");
    let (exact_100k, fts_100k) = bench_exact_and_fts_100k();
    eprintln!("  [2/6] exact_100k & [3/6] fts_100k done");
    let watch_reconcile_2k = bench_watch_reconcile_2k();
    eprintln!("  [4/6] watch_reconcile_2k done");
    let audio_dsp_100 = bench_audio_dsp_100();
    eprintln!("  [5/6] audio_dsp_100 done");
    let (dsp_scan_100k, dsp_scan_100k_unit) = bench_dsp_scan_100k();
    eprintln!("  [6/6] dsp_scan_100k done");

    let report = BenchReport {
        ingest_10k,
        ingest_10k_single,
        exact_100k,
        fts_100k,
        watch_reconcile_2k,
        audio_dsp_100,
        dsp_scan_100k,
        dsp_scan_100k_unit,
    };

    println!("================================================================================");
    println!("MOTIF PERFORMANCE BENCHMARK SUMMARY");
    println!("================================================================================");
    println!(
        "{:<24} | {:>14} | {:>14} | {:>18}",
        "Workload", "Primary", "Secondary", "Throughput"
    );
    println!("-------------------------+----------------+----------------+-------------------");
    println!(
        "{:<24} | {:>11.2} ms | {:>14} | {:>11.1} files/s",
        "ingest_10k (batch)",
        report.ingest_10k.total_ms,
        "-",
        report.ingest_10k.files_per_sec
    );
    println!(
        "{:<24} | {:>11.2} ms | {:>14} | {:>11.1} files/s",
        "ingest_10k (single)",
        report.ingest_10k_single.total_ms,
        "-",
        report.ingest_10k_single.files_per_sec
    );
    println!(
        "{:<24} | {:>8.3} ms p50| {:>8.3} ms p95| {:>13.1} qps",
        "exact_100k",
        report.exact_100k.p50_ms,
        report.exact_100k.p95_ms,
        report.exact_100k.qps
    );
    println!(
        "{:<24} | {:>8.3} ms p50| {:>8.3} ms p95| {:>13.1} qps",
        "fts_100k",
        report.fts_100k.p50_ms,
        report.fts_100k.p95_ms,
        report.fts_100k.qps
    );
    println!(
        "{:<24} | {:>8.2} ms cld| {:>8.2} ms wrm| {:>7.0} / {:>6.0} f/s",
        "watch_reconcile_2k",
        report.watch_reconcile_2k.cold_ms,
        report.watch_reconcile_2k.warm_ms,
        report.watch_reconcile_2k.cold_files_per_sec,
        report.watch_reconcile_2k.warm_files_per_sec
    );
    println!(
        "{:<24} | {:>11.2} ms | {:>8.3} ms/fl | {:>11.1} files/s",
        "audio_dsp_100",
        report.audio_dsp_100.total_ms,
        report.audio_dsp_100.ms_per_file,
        report.audio_dsp_100.files_per_sec
    );
    println!(
        "{:<24} | {:>8.3} ms p50| {:>8.3} ms p95| {:>11.2} Mvec/s",
        "dsp_scan_100k",
        report.dsp_scan_100k.p50_ms,
        report.dsp_scan_100k.p95_ms,
        report.dsp_scan_100k.vectors_per_sec / 1e6
    );
    println!(
        "{:<24} | {:>8.3} ms p50| {:>8.3} ms p95| {:>11.2} Mvec/s",
        "dsp_scan_100k_unit",
        report.dsp_scan_100k_unit.p50_ms,
        report.dsp_scan_100k_unit.p95_ms,
        report.dsp_scan_100k_unit.vectors_per_sec / 1e6
    );
    println!("================================================================================");
    println!("JSON:");
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
