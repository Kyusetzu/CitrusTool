use super::AesKey;

/// A dummy key whose bytes count up from `start`: `start, start+1, … start+15`.
/// The counter wraps at 0xFF.
pub(crate) fn counting(start: u8) -> AesKey {
    AesKey::from_bytes(std::array::from_fn(|i| start.wrapping_add(i as u8)))
}

/// Upper-case hex of [`counting`].
#[allow(dead_code)]
pub(crate) fn hex(start: u8) -> String {
    counting(start).to_hex_upper()
}
