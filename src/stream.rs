use crate::cli::HashAlgo;
use crate::hash::{StreamHasher, Xxh3_64Hasher, Xxh3_128Hasher};
use rand_xoshiro::rand_core::Rng;
use sha1::Sha1;
use std::io::{self, ErrorKind, Write};
use std::sync::mpsc;
use std::thread;

const BUFFER_SIZE: usize = 256 * 1024;
const PIPELINE_BUFFERS: usize = 3;
const MIN_PIPELINE_SIZE: u64 = 8 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StreamOutcome {
    Complete(Option<String>),
    BrokenPipe,
}

enum PipelineAttempt {
    Done(io::Result<String>),
    SpawnFailed,
}

fn should_pipeline(hash_algo: HashAlgo, output_size: u64) -> bool {
    hash_algo != HashAlgo::None
        && output_size >= MIN_PIPELINE_SIZE
        && thread::available_parallelism().is_ok_and(|n| n.get() > 1)
}

pub(crate) fn generate_stream<R: Rng, W: Write>(
    rng: &mut R,
    output_size: u64,
    hash_algo: HashAlgo,
    writer: &mut W,
) -> io::Result<StreamOutcome> {
    let res = match hash_algo {
        HashAlgo::None => generate_stream_no_hash(rng, output_size, writer).map(|()| None),
        HashAlgo::Sha1 => generate_hashed::<Sha1, _, _>(rng, output_size, hash_algo, writer),
        HashAlgo::Blake3 => {
            generate_hashed::<blake3::Hasher, _, _>(rng, output_size, hash_algo, writer)
        }
        HashAlgo::Xxh3 => {
            generate_hashed::<Xxh3_64Hasher, _, _>(rng, output_size, hash_algo, writer)
        }
        HashAlgo::Xxh128 => {
            generate_hashed::<Xxh3_128Hasher, _, _>(rng, output_size, hash_algo, writer)
        }
    };

    match res {
        Ok(hash) => Ok(StreamOutcome::Complete(hash)),
        Err(err) if err.kind() == ErrorKind::BrokenPipe => Ok(StreamOutcome::BrokenPipe),
        Err(err) => Err(err),
    }
}

fn generate_hashed<H: StreamHasher, R: Rng, W: Write>(
    rng: &mut R,
    output_size: u64,
    hash_algo: HashAlgo,
    writer: &mut W,
) -> io::Result<Option<String>> {
    if should_pipeline(hash_algo, output_size) {
        match try_generate_stream_pipelined::<H, _, _>(rng, output_size, writer) {
            PipelineAttempt::Done(res) => return res.map(Some),
            PipelineAttempt::SpawnFailed => {}
        }
    }
    generate_stream_single::<H, _, _>(rng, output_size, writer).map(Some)
}

fn generate_stream_no_hash<R: Rng, W: Write>(
    rng: &mut R,
    output_size: u64,
    writer: &mut W,
) -> io::Result<()> {
    let buf_len = output_size.min(BUFFER_SIZE as u64) as usize;
    let mut buf = vec![0u8; buf_len];
    let mut remaining = output_size;

    while remaining > 0 {
        let chunk_len = remaining.min(BUFFER_SIZE as u64) as usize;
        let chunk = &mut buf[..chunk_len];
        rng.fill_bytes(chunk);
        writer.write_all(chunk)?;
        remaining -= chunk_len as u64;
    }
    writer.flush()
}

fn generate_stream_single<H: StreamHasher, R: Rng, W: Write>(
    rng: &mut R,
    output_size: u64,
    writer: &mut W,
) -> io::Result<String> {
    let mut hasher = H::new();
    let buf_len = output_size.min(BUFFER_SIZE as u64) as usize;
    let mut buf = vec![0u8; buf_len];
    let mut remaining = output_size;

    while remaining > 0 {
        let chunk_len = remaining.min(BUFFER_SIZE as u64) as usize;
        let chunk = &mut buf[..chunk_len];
        rng.fill_bytes(chunk);
        hasher.update(&*chunk);
        writer.write_all(chunk)?;
        remaining -= chunk_len as u64;
    }
    writer.flush()?;

    Ok(hasher.finalize_hex())
}

fn try_generate_stream_pipelined<H: StreamHasher, R: Rng, W: Write>(
    rng: &mut R,
    output_size: u64,
    writer: &mut W,
) -> PipelineAttempt {
    thread::scope(|s| {
        let (work_tx, work_rx) = mpsc::sync_channel::<(Vec<u8>, usize)>(PIPELINE_BUFFERS);
        let (recycle_tx, recycle_rx) = mpsc::sync_channel::<Vec<u8>>(PIPELINE_BUFFERS);

        let Ok(hasher_handle) = thread::Builder::new()
            .name("hasher".to_owned())
            .spawn_scoped(s, move || {
                let mut hasher = H::new();
                while let Ok((buf, len)) = work_rx.recv() {
                    hasher.update(&buf[..len]);
                    let _ = recycle_tx.send(buf);
                }
                hasher.finalize_hex()
            })
        else {
            return PipelineAttempt::SpawnFailed;
        };

        let mut unallocated_buffers = PIPELINE_BUFFERS;
        let write_res: io::Result<()> = (|| {
            let mut remaining = output_size;
            while remaining > 0 {
                let mut buf = if unallocated_buffers > 0 {
                    unallocated_buffers -= 1;
                    vec![0u8; BUFFER_SIZE]
                } else {
                    recycle_rx
                        .recv()
                        .map_err(|_| io::Error::other("hasher thread terminated unexpectedly"))?
                };
                let chunk_len = remaining.min(BUFFER_SIZE as u64) as usize;
                let chunk = &mut buf[..chunk_len];
                rng.fill_bytes(chunk);
                writer.write_all(chunk)?;
                work_tx
                    .send((buf, chunk_len))
                    .map_err(|_| io::Error::other("hasher thread terminated unexpectedly"))?;
                remaining -= chunk_len as u64;
            }
            writer.flush()?;
            Ok(())
        })();

        drop(work_tx);

        let res = match hasher_handle.join() {
            Ok(hash) => write_res.map(|()| hash),
            Err(_) => Err(io::Error::other("hasher thread panicked")),
        };
        PipelineAttempt::Done(res)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_xoshiro::Xoshiro256PlusPlus;
    use rand_xoshiro::rand_core::SeedableRng;

    struct FailingWriter {
        fail_after: usize,
        written: usize,
        error_kind: ErrorKind,
    }

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.fail_after {
                return Err(io::Error::new(self.error_kind, "simulated write error"));
            }
            let allowed = (self.fail_after - self.written).min(buf.len());
            self.written += allowed;
            Ok(allowed)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn test_generate_stream_empty_all_algos() {
        let cases = [
            (
                HashAlgo::Sha1,
                Some("da39a3ee5e6b4b0d3255bfef95601890afd80709"),
            ),
            (
                HashAlgo::Blake3,
                Some("af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"),
            ),
            (HashAlgo::Xxh3, Some("2d06800538d394c2")),
            (HashAlgo::Xxh128, Some("99aa06d3014798d86001c324468d497f")),
            (HashAlgo::None, None),
        ];

        for (algo, expected) in cases {
            let mut rng = Xoshiro256PlusPlus::seed_from_u64(0);
            let mut out = Vec::new();
            let outcome = generate_stream(&mut rng, 0, algo, &mut out).unwrap();
            assert!(out.is_empty());
            assert_eq!(
                outcome,
                StreamOutcome::Complete(expected.map(str::to_owned))
            );
        }
    }

    #[test]
    fn test_generate_stream_golden_1mb_all_algos() {
        let size = 1024 * 1024;
        let mut rng_ref = Xoshiro256PlusPlus::seed_from_u64(42);
        let mut out_ref = Vec::new();
        let outcome_sha1 =
            generate_stream(&mut rng_ref, size, HashAlgo::Sha1, &mut out_ref).unwrap();
        assert_eq!(out_ref.len() as u64, size);
        assert_eq!(
            outcome_sha1,
            StreamOutcome::Complete(Some("60f83211671e9f3e29d099a27085517177ae8104".to_owned()))
        );

        let mut rng_b3 = Xoshiro256PlusPlus::seed_from_u64(42);
        let mut out_b3 = Vec::new();
        let outcome_b3 = generate_stream(&mut rng_b3, size, HashAlgo::Blake3, &mut out_b3).unwrap();
        assert_eq!(out_b3, out_ref);
        assert_eq!(
            outcome_b3,
            StreamOutcome::Complete(Some(blake3::hash(&out_ref).to_hex().as_str().to_owned()))
        );

        let mut rng_x3 = Xoshiro256PlusPlus::seed_from_u64(42);
        let mut out_x3 = Vec::new();
        let outcome_x3 = generate_stream(&mut rng_x3, size, HashAlgo::Xxh3, &mut out_x3).unwrap();
        assert_eq!(out_x3, out_ref);
        assert_eq!(
            outcome_x3,
            StreamOutcome::Complete(Some(format!(
                "{:016x}",
                xxhash_rust::xxh3::xxh3_64(&out_ref)
            )))
        );

        let mut rng_none = Xoshiro256PlusPlus::seed_from_u64(42);
        let mut out_none = Vec::new();
        let outcome_none =
            generate_stream(&mut rng_none, size, HashAlgo::None, &mut out_none).unwrap();
        assert_eq!(outcome_none, StreamOutcome::Complete(None));
        assert_eq!(out_none, out_ref);
    }

    #[test]
    fn test_generate_stream_single_matches_pipelined_all_algos() {
        let size = (BUFFER_SIZE as u64) * 3 + 123;

        fn check<H: StreamHasher>(size: u64) {
            let mut rng_single = Xoshiro256PlusPlus::seed_from_u64(7);
            let mut out_single = Vec::new();
            let hash_single =
                generate_stream_single::<H, _, _>(&mut rng_single, size, &mut out_single).unwrap();

            let mut rng_pipe = Xoshiro256PlusPlus::seed_from_u64(7);
            let mut out_pipe = Vec::new();
            let PipelineAttempt::Done(Ok(hash_pipe)) =
                try_generate_stream_pipelined::<H, _, _>(&mut rng_pipe, size, &mut out_pipe)
            else {
                panic!("expected pipelined execution to succeed");
            };

            assert_eq!(out_single.len() as u64, size);
            assert_eq!(out_single, out_pipe);
            assert_eq!(hash_single, hash_pipe);
        }

        check::<Sha1>(size);
        check::<blake3::Hasher>(size);
        check::<Xxh3_64Hasher>(size);
        check::<Xxh3_128Hasher>(size);
    }

    #[test]
    fn test_generate_stream_broken_pipe_and_other_errors() {
        assert!(!should_pipeline(HashAlgo::Sha1, MIN_PIPELINE_SIZE - 1));
        assert!(!should_pipeline(HashAlgo::None, MIN_PIPELINE_SIZE));

        for size in [(BUFFER_SIZE as u64) * 3, MIN_PIPELINE_SIZE] {
            let mut rng = Xoshiro256PlusPlus::seed_from_u64(1);
            let mut bp_writer = FailingWriter {
                fail_after: BUFFER_SIZE + 500,
                written: 0,
                error_kind: ErrorKind::BrokenPipe,
            };
            assert_eq!(
                generate_stream(&mut rng, size, HashAlgo::Xxh3, &mut bp_writer).unwrap(),
                StreamOutcome::BrokenPipe
            );

            let mut rng = Xoshiro256PlusPlus::seed_from_u64(1);
            let mut full_writer = FailingWriter {
                fail_after: 100,
                written: 0,
                error_kind: ErrorKind::StorageFull,
            };
            let err =
                generate_stream(&mut rng, size, HashAlgo::Blake3, &mut full_writer).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::StorageFull);
        }
    }
}
