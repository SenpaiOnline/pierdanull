use sha1::{Digest, Sha1};
use xxhash_rust::xxh3::Xxh3;

pub(crate) trait StreamHasher: Send + 'static {
    fn new() -> Self;
    fn update(&mut self, data: &[u8]);
    fn finalize_hex(self) -> String;
}

impl StreamHasher for Sha1 {
    fn new() -> Self {
        <Sha1 as Digest>::new()
    }

    fn update(&mut self, data: &[u8]) {
        Digest::update(self, data);
    }

    fn finalize_hex(self) -> String {
        format!("{:x}", self.finalize())
    }
}

impl StreamHasher for blake3::Hasher {
    fn new() -> Self {
        Self::new()
    }

    fn update(&mut self, data: &[u8]) {
        self.update(data);
    }

    fn finalize_hex(self) -> String {
        self.finalize().to_hex().as_str().to_owned()
    }
}

pub(crate) struct Xxh3_64Hasher(Box<Xxh3>);

impl StreamHasher for Xxh3_64Hasher {
    fn new() -> Self {
        Self(Box::new(Xxh3::new()))
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    fn finalize_hex(self) -> String {
        format!("{:016x}", self.0.digest())
    }
}

pub(crate) struct Xxh3_128Hasher(Box<Xxh3>);

impl StreamHasher for Xxh3_128Hasher {
    fn new() -> Self {
        Self(Box::new(Xxh3::new()))
    }

    fn update(&mut self, data: &[u8]) {
        self.0.update(data);
    }

    fn finalize_hex(self) -> String {
        format!("{:032x}", self.0.digest128())
    }
}
