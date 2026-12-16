use clap::{Parser, ValueEnum};
use std::borrow::Cow;
use std::num::IntErrorKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum HashAlgo {
    Sha1,
    Blake3,
    #[value(alias = "xxh3_64")]
    Xxh3,
    #[value(alias = "xxh3_128")]
    Xxh128,
    None,
}

impl HashAlgo {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Sha1 => "Sha1",
            Self::Blake3 => "Blake3",
            Self::Xxh3 => "Xxh3",
            Self::Xxh128 => "Xxh128",
            Self::None => "",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Parser)]
#[command(
    version,
    about = "Generate pseudorandom bytes to stdout and print their checksum to stderr"
)]
pub(crate) struct Cli {
    #[arg(
        value_name = "OUTPUT_SIZE",
        value_parser = parse_size,
        help = "Bytes to generate (supports '_' separators and 1024-based units: b, k/kb/kib, m/mb/mib, g/gb/gib, t/tb/tib)"
    )]
    pub(crate) output_size: u64,

    #[arg(
        long,
        value_name = "SEED",
        help = "64-bit unsigned integer seed for reproducible output"
    )]
    pub(crate) rng_seed: Option<u64>,

    #[arg(
        long,
        value_name = "ALGO",
        value_enum,
        ignore_case = true,
        default_value_t = HashAlgo::Sha1,
        conflicts_with = "no_hash",
        help = "Hash algorithm"
    )]
    hash: HashAlgo,

    #[arg(long, help = "Alias for --hash none")]
    no_hash: bool,
}

impl Cli {
    pub(crate) fn hash_algo(&self) -> HashAlgo {
        if self.no_hash {
            HashAlgo::None
        } else {
            self.hash
        }
    }
}

fn parse_size(input: &str) -> Result<u64, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Empty size value".to_owned());
    }

    let split_idx = input
        .find(|c: char| !c.is_ascii_digit() && c != '_')
        .unwrap_or(input.len());
    let (num_str, unit_str) = input.split_at(split_idx);

    if num_str.is_empty()
        || num_str.starts_with('_')
        || num_str.ends_with('_')
        || num_str.contains("__")
    {
        return Err(format!(
            "Invalid size value in '{input}'. Expected a non-negative integer with optional unit (b, k/kb/kib, m/mb/mib, g/gb/gib, t/tb/tib)."
        ));
    }

    let clean_num: Cow<'_, str> = if num_str.contains('_') {
        Cow::Owned(num_str.chars().filter(|&c| c != '_').collect())
    } else {
        Cow::Borrowed(num_str)
    };

    let value = clean_num.parse::<u64>().map_err(|err| {
        if *err.kind() == IntErrorKind::PosOverflow {
            format!("Size '{input}' is too large and overflows u64")
        } else {
            format!(
                "Invalid size value in '{input}'. Expected a non-negative integer with optional unit (b, k/kb/kib, m/mb/mib, g/gb/gib, t/tb/tib)."
            )
        }
    })?;

    let multiplier: u64 = match unit_str.trim().to_ascii_lowercase().as_str() {
        "b" | "" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024 * 1024 * 1024 * 1024,
        _ => {
            return Err(format!(
                "Invalid size unit in '{input}'. Valid units are: b, k/kb/kib, m/mb/mib, g/gb/gib, t/tb/tib."
            ));
        }
    };

    value
        .checked_mul(multiplier)
        .ok_or_else(|| format!("Size '{input}' is too large and overflows u64"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_size_valid() {
        assert_eq!(parse_size("0"), Ok(0));
        assert_eq!(parse_size("100"), Ok(100));
        assert_eq!(parse_size("100b"), Ok(100));
        assert_eq!(parse_size("1_000_000_000"), Ok(1_000_000_000));
        assert_eq!(parse_size("1_024kb"), Ok(1024 * 1024));
        assert_eq!(parse_size("1k"), Ok(1024));
        assert_eq!(parse_size("1kb"), Ok(1024));
        assert_eq!(parse_size("10KB"), Ok(10 * 1024));
        assert_eq!(parse_size("5mb"), Ok(5 * 1024 * 1024));
        assert_eq!(parse_size("2gb"), Ok(2 * 1024 * 1024 * 1024));
        assert_eq!(parse_size("1tb"), Ok(1024 * 1024 * 1024 * 1024));
        assert_eq!(parse_size(" 4 kib "), Ok(4 * 1024));
        assert_eq!(parse_size(&u64::MAX.to_string()), Ok(u64::MAX));
    }

    #[test]
    fn test_parse_size_invalid() {
        assert!(parse_size("").is_err());
        assert!(parse_size("gb").is_err());
        assert!(parse_size("_100").is_err());
        assert!(parse_size("100_").is_err());
        assert!(parse_size("100_kb").is_err());
        assert!(parse_size("1__000").is_err());
        assert!(parse_size("10xyzgb").is_err());
        assert!(parse_size("10..kb").is_err());
        assert!(parse_size("10pb").is_err());
        assert!(
            parse_size("20000000tb")
                .unwrap_err()
                .contains("overflows u64")
        );
        assert!(
            parse_size("99999999999999999999b")
                .unwrap_err()
                .contains("overflows u64")
        );
    }

    #[test]
    fn test_cli_valid() {
        let cli = Cli::try_parse_from(["pierdanull", "10mb", "--rng-seed", "42"]).unwrap();
        assert_eq!(cli.output_size, 10 * 1024 * 1024);
        assert_eq!(cli.rng_seed, Some(42));
        assert_eq!(cli.hash_algo(), HashAlgo::Sha1);

        let cli = Cli::try_parse_from(["pierdanull", "--rng-seed=99", "--no-hash", "--", "512b"])
            .unwrap();
        assert_eq!(cli.output_size, 512);
        assert_eq!(cli.rng_seed, Some(99));
        assert_eq!(cli.hash_algo(), HashAlgo::None);

        let cli = Cli::try_parse_from(["pierdanull", "--hash", "blake3", "1gb"]).unwrap();
        assert_eq!(cli.hash_algo(), HashAlgo::Blake3);

        let cli = Cli::try_parse_from(["pierdanull", "--hash=XXH3", "1gb"]).unwrap();
        assert_eq!(cli.hash_algo(), HashAlgo::Xxh3);

        let cli = Cli::try_parse_from(["pierdanull", "--hash=xxh128", "1gb"]).unwrap();
        assert_eq!(cli.hash_algo(), HashAlgo::Xxh128);

        let help_err = Cli::try_parse_from(["pierdanull", "--help"]).unwrap_err();
        assert_eq!(help_err.kind(), clap::error::ErrorKind::DisplayHelp);
    }

    #[test]
    fn test_cli_invalid() {
        assert!(Cli::try_parse_from(["pierdanull"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--unknown", "1kb"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "1kb", "2kb"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--rng-seed"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--rng-seed=abc", "1kb"]).is_err());
        assert!(
            Cli::try_parse_from(["pierdanull", "--rng-seed=1", "--rng-seed=2", "1kb"]).is_err()
        );
        assert!(Cli::try_parse_from(["pierdanull", "--no-hash", "--no-hash", "1kb"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--hash", "sha1", "--no-hash", "1kb"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--hash=md5", "1kb"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--hash"]).is_err());
        assert!(Cli::try_parse_from(["pierdanull", "--", "-h"]).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn test_cli_non_utf8() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        assert!(Cli::try_parse_from([OsString::from("pierdanull"), bad]).is_err());
    }
}
