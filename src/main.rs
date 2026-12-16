mod cli;
mod hash;
mod stream;

use crate::cli::{Cli, HashAlgo};
use crate::stream::{StreamOutcome, generate_stream};
use clap::Parser;
use rand_xoshiro::Xoshiro256PlusPlus;
use rand_xoshiro::rand_core::SeedableRng;
use std::io::{self, ErrorKind, Write};
use std::process;

#[cfg(unix)]
const BROKEN_PIPE_EXIT_CODE: i32 = 128 + 13;
#[cfg(not(unix))]
const BROKEN_PIPE_EXIT_CODE: i32 = 1;

fn main() {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => {
            if let Err(io_err) = err.print()
                && io_err.kind() != ErrorKind::BrokenPipe
            {
                let _ = writeln!(io::stderr(), "Error: {io_err}");
                process::exit(1);
            }
            process::exit(err.exit_code());
        }
    };

    let hash_algo = cli.hash_algo();
    match run(&cli, hash_algo) {
        Ok(StreamOutcome::Complete(Some(hash))) => {
            let _ = writeln!(io::stderr(), "{} hash: {hash}", hash_algo.label());
        }
        Ok(StreamOutcome::Complete(None)) => {}
        Ok(StreamOutcome::BrokenPipe) => {
            process::exit(BROKEN_PIPE_EXIT_CODE);
        }
        Err(err) => {
            let _ = writeln!(io::stderr(), "Error: {err}");
            process::exit(1);
        }
    }
}

fn resolve_seed(rng_seed: Option<u64>) -> io::Result<u64> {
    match rng_seed {
        Some(seed) => Ok(seed),
        None => {
            let mut bytes = [0u8; 8];
            getrandom::fill(&mut bytes).map_err(io::Error::other)?;
            Ok(u64::from_le_bytes(bytes))
        }
    }
}

fn run(cli: &Cli, hash_algo: HashAlgo) -> io::Result<StreamOutcome> {
    let seed = resolve_seed(cli.rng_seed)?;
    if cli.rng_seed.is_none() {
        let _ = writeln!(io::stderr(), "Rng seed: {seed}");
    }
    let mut rng = Xoshiro256PlusPlus::seed_from_u64(seed);

    let stdout = io::stdout();
    let mut stdout_lock = stdout.lock();

    // Bypass Stdout's LineWriter so random '\n' bytes do not split 256 KiB writes.
    #[cfg(unix)]
    let mut out = {
        use std::os::fd::AsFd;
        let fd = stdout_lock.as_fd();
        #[cfg(target_os = "linux")]
        try_enlarge_pipe(fd, cli.output_size);
        let file = std::fs::File::from(fd.try_clone_to_owned()?);
        let _ = &mut stdout_lock;
        file
    };
    #[cfg(not(unix))]
    let mut out = &mut stdout_lock;

    generate_stream(&mut rng, cli.output_size, hash_algo, &mut out)
}

#[cfg(target_os = "linux")]
fn try_enlarge_pipe(fd: std::os::fd::BorrowedFd<'_>, output_size: u64) {
    use std::os::fd::AsRawFd;
    const PIPE_SIZES: [usize; 3] = [1024 * 1024, 512 * 1024, 256 * 1024];

    if output_size <= 64 * 1024 {
        return;
    }
    let raw_fd = fd.as_raw_fd();
    // SAFETY: fcntl(F_GETPIPE_SZ / F_SETPIPE_SZ) on a valid borrowed fd is memory-safe.
    unsafe {
        let current = libc::fcntl(raw_fd, libc::F_GETPIPE_SZ);
        if current <= 0 {
            return;
        }
        let current = current as usize;
        for &target in &PIPE_SIZES {
            if target <= current {
                break;
            }
            if output_size >= (target as u64) / 2
                && libc::fcntl(raw_fd, libc::F_SETPIPE_SZ, target as libc::c_int) > 0
            {
                break;
            }
        }
    }
}
