//! The two randomness and comparison primitives the moved stores use.
//!
//! The full console auth module (sessions, browser cookies) stays in the console until
//! C5c; the control role only ever needs the OS CSPRNG and a constant-time compare.

/// 32 bytes of OS randomness (`rand_core`'s OS-backed CSPRNG, the same boundary the
/// console's `auth.rs` uses).
pub fn random_32() -> [u8; 32] {
    use rand_core::{OsRng, RngCore};
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

/// Compare two byte slices without an early exit.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
}
