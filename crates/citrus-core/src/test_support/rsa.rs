//! A throwaway RSA-2048 test key (public exponent 65537), generated once with `openssl genrsa 2048`
//! for the synthetic signature tests. It has no relation to any Nintendo key and protects nothing.

/// Modulus, big-endian hex.
const MODULUS: [&str; 8] = [
    "b057103f2295252809db8d2dbe6dc490447eee20e62e63c7f21f757d238d0e77",
    "ad3eea9094f6c2641b8b572bd7cc612ebf617e489794cf6ed54e2d9201b6942b",
    "a82784b2658fab67e17a18dd95466446233d2c61e351a817fe6616cc3129fe70",
    "b1d86ddc6e206f77a9fa93912c0cb3290e1175e7d7a8b960c930ada614c0a428",
    "a4f5d9f9b2c590884efc4b6c4e08b616a927b355cf1fa78fe0176e7c9d3a09e8",
    "d74df5e1a657ace525ace63a5730e5619a468f3cff602f98e138ece8e75571ed",
    "4d9467018839fda73736c81a31c666c5bc81c2b415cb82dc997465dd52885b18",
    "3e7f8134f686cab1aca9009e958650b5e68467ca9acda73bd5378d73d8b9de8d",
];

/// Private exponent, big-endian hex.
const PRIVATE_EXPONENT: [&str; 8] = [
    "136fad3740410f24e01d466cd5d1f479f04acb456e098beef4657a462e3e746b",
    "4579ab51ff514970ce4667f7c9a3d9cc54c4d2adfea324cff30bd86300f45655",
    "8f85b78f1039ab2b5a83622d3e30518a17853d1896fd1f99716d6032e67259fc",
    "a2e5978a55cb166e2a9a975c476e28eb2c0549a921b093aa32d2be39118d802a",
    "59aa62b0c22f6ef46717dd27b0ac4b9588183b872ec48c5e0df9348ba0f97040",
    "68544b45a10ca48d43392652c2d2bc6579a4bc8a3749c3b8e6a6f2606bb955d8",
    "ea6683cfa67b594aa4b378dcc50420cb3bf16c9fa85a4e6217d3efc3cf775e92",
    "c625f2e3fa70a633d03b60bdef04d7aa8af0aad92c16dad963cf1d0cc15605f3",
];

fn decode(parts: &[&str; 8]) -> [u8; 256] {
    let hex: String = parts.concat();
    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
}

/// The test key pair: (modulus, private exponent), both 256 bytes big-endian.
pub fn test_rsa_key() -> ([u8; 256], [u8; 256]) {
    (decode(&MODULUS), decode(&PRIVATE_EXPONENT))
}
