//! The STUN message codec: binding requests out, mapped addresses in.
//!
//! Encoding is three functions: [`transaction_id`] draws the 96-bit id,
//! [`binding_request`] builds a request with a fresh id and
//! [`binding_request_with`] builds one for a caller-supplied id. Decoding
//! is [`parse_binding_response`], which refuses anything that is not a
//! binding success answering the expected transaction id, and its helper
//! for the `XOR-MAPPED-ADDRESS` attribute. The socket drivers that send
//! and receive datagrams live in `stun/query.rs`; this module only
//! turns bytes into messages and messages into bytes.
//!
//! Visibility note (a pure move from `stun.rs`): the message-type and
//! header constants are `pub(super)` here so the query drivers and their
//! tests can still name them, as they did when they lived in `stun.rs`.
//! [`StunError`](super::StunError) lives in `stun/error.rs` and is
//! re-exported by the parent module, the shared error vocabulary of the
//! codec and the drivers alike. The codec tests move with the codec.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use super::StunError;

/// The STUN magic cookie (RFC 5389 §6).
pub const MAGIC_COOKIE: u32 = 0x2112_A442;

/// A transaction id is 96 bits, and it is what ties a response to a request.
pub const TRANSACTION_ID_BYTES: usize = 12;

/// A STUN transaction id.
pub type TransactionId = [u8; TRANSACTION_ID_BYTES];

/// A binding request type.
pub(super) const BINDING_REQUEST: u16 = 0x0001;

/// A binding success response type.
pub(super) const BINDING_SUCCESS: u16 = 0x0101;

/// The `XOR-MAPPED-ADDRESS` attribute type.
pub(super) const XOR_MAPPED_ADDRESS: u16 = 0x0020;

/// The header every STUN message starts with.
pub(super) const HEADER_BYTES: usize = 20;

/// The success response class (RFC 5389 §6: request=0, indication=1,
/// success=2, error=3). The class bits are not adjacent.
pub(super) const SUCCESS_CLASS: u8 = 2;

/// Draw a fresh 96-bit transaction id from the OS CSPRNG.
pub fn transaction_id() -> TransactionId {
    let mut id = [0u8; TRANSACTION_ID_BYTES];
    rand::fill(&mut id);
    id
}

/// Build a binding request with a fresh transaction id.
///
/// The id is returned beside the bytes: a response is only usable if it
/// carries the same id, so the caller must keep it.
pub fn binding_request() -> (TransactionId, Vec<u8>) {
    let id = transaction_id();
    (id, binding_request_with(&id))
}

/// Build a binding request for a caller-supplied transaction id.
pub fn binding_request_with(transaction_id: &TransactionId) -> Vec<u8> {
    let mut request = Vec::with_capacity(HEADER_BYTES);
    request.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
    request.extend_from_slice(&0u16.to_be_bytes()); // no attributes
    request.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    request.extend_from_slice(transaction_id);
    request
}

/// Parse a binding success response into the address the reflector observed.
///
/// `expected` is the transaction id of the request this response claims to
/// answer. A response with any other id is refused: accepting it would let a
/// stale or injected datagram become "our public address".
pub fn parse_binding_response(
    bytes: &[u8],
    expected: &TransactionId,
) -> Result<SocketAddr, StunError> {
    if bytes.len() < HEADER_BYTES {
        return Err(StunError::TooShort { len: bytes.len() });
    }
    let message_type = u16::from_be_bytes([bytes[0], bytes[1]]);
    let declared = u16::from_be_bytes([bytes[2], bytes[3]]) as usize;
    let cookie = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let actual = bytes.len() - HEADER_BYTES;

    if cookie != MAGIC_COOKIE {
        return Err(StunError::WrongCookie { found: cookie });
    }
    // RFC 5389 §6: the length counts everything after the header and is a
    // multiple of four. A datagram is exactly one message, so both must
    // agree; a longer or shorter field is a mangled message, not slack.
    if declared != actual || !declared.is_multiple_of(4) {
        return Err(StunError::BadLength { declared, actual });
    }

    let class = ((message_type & 0x0100) >> 7 | (message_type & 0x0010) >> 4) as u8;
    if class != SUCCESS_CLASS {
        return Err(StunError::NotSuccess {
            message_type,
            class,
        });
    }
    if message_type != BINDING_SUCCESS {
        return Err(StunError::WrongMethod { message_type });
    }
    if bytes[8..HEADER_BYTES] != expected[..] {
        return Err(StunError::WrongTransactionId);
    }

    let end = HEADER_BYTES + declared;
    let mut offset = HEADER_BYTES;
    while offset < end {
        if end - offset < 4 {
            return Err(StunError::MalformedAttribute { offset });
        }
        let attribute_type = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
        let attribute_len = u16::from_be_bytes([bytes[offset + 2], bytes[offset + 3]]) as usize;
        let value_start = offset + 4;
        // Padded to a four-byte boundary; the padding is counted in the
        // message length but not in the attribute length.
        let padded_len = (attribute_len + 3) & !3;
        let next = value_start + padded_len;
        if next > end {
            return Err(StunError::MalformedAttribute { offset });
        }
        if attribute_type == XOR_MAPPED_ADDRESS {
            return parse_xor_mapped_address(
                &bytes[value_start..value_start + attribute_len],
                expected,
            );
        }
        offset = next;
    }

    Err(StunError::NoMappedAddress)
}

/// Decode an `XOR-MAPPED-ADDRESS` value (RFC 5389 §15.2).
fn parse_xor_mapped_address(
    value: &[u8],
    transaction_id: &TransactionId,
) -> Result<SocketAddr, StunError> {
    if value.len() < 4 {
        return Err(StunError::MalformedMappedAddress {
            family: value.get(1).copied().unwrap_or(0),
            len: value.len(),
        });
    }
    let family = value[1];
    let port = u16::from_be_bytes([value[2], value[3]]) ^ (MAGIC_COOKIE >> 16) as u16;
    match family {
        0x01 => {
            if value.len() != 8 {
                return Err(StunError::MalformedMappedAddress {
                    family,
                    len: value.len(),
                });
            }
            let masked = u32::from_be_bytes([value[4], value[5], value[6], value[7]]);
            let address = masked ^ MAGIC_COOKIE;
            Ok(SocketAddr::from((Ipv4Addr::from(address), port)))
        }
        0x02 => {
            if value.len() != 20 {
                return Err(StunError::MalformedMappedAddress {
                    family,
                    len: value.len(),
                });
            }
            // The IPv6 mask is the magic cookie followed by the transaction
            // id — sixteen bytes, and not the four-byte IPv4 mask.
            let mut mask = [0u8; 16];
            mask[..4].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
            mask[4..].copy_from_slice(transaction_id);
            let mut octets = [0u8; 16];
            for (index, byte) in octets.iter_mut().enumerate() {
                *byte = value[4 + index] ^ mask[index];
            }
            Ok(SocketAddr::from((Ipv6Addr::from(octets), port)))
        }
        other => Err(StunError::UnsupportedFamily { family: other }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decode the hexadecimal test vectors from RFC 5769, which are written
    /// as byte pairs and whitespace.
    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|pair| u8::from_str_radix(pair, 16).expect("a hexadecimal byte"))
            .collect()
    }

    fn transaction_id_of(text: &str) -> TransactionId {
        hex(text).try_into().expect("a 96-bit transaction id")
    }

    /// RFC 5769 §2.2, complete with SOFTWARE, MESSAGE-INTEGRITY and
    /// FINGERPRINT attributes this parser must skip.
    const IPV4_RESPONSE: &str = "
        01 01 00 3c 21 12 a4 42 b7 e7 a7 01 bc 34 d6 86 fa 87 df ae
        80 22 00 0b 74 65 73 74 20 76 65 63 74 6f 72 20
        00 20 00 08 00 01 a1 47 e1 12 a6 43
        00 08 00 14 2b 91 f5 99 fd 9e 90 c3 8c 74 89 f9 2a f9 ba 53 f0 6b e7 d7
        80 28 00 04 c0 7d 4c 96";

    /// RFC 5769 §2.3: the same shape with an IPv6 mapped address. The IPv6
    /// mask is the cookie plus the transaction id, so this vector catches a
    /// parser that XORs only the first four bytes.
    const IPV6_RESPONSE: &str = "
        01 01 00 48 21 12 a4 42 b7 e7 a7 01 bc 34 d6 86 fa 87 df ae
        80 22 00 0b 74 65 73 74 20 76 65 63 74 6f 72 20
        00 20 00 14 00 02 a1 47 01 13 a9 fa a5 d3 f1 79 bc 25 f4 b5 be d2 b9 d9
        00 08 00 14 a3 82 95 4e 4b e6 7b f1 17 84 c9 7c 82 92 c2 75 bf e3 ed 41
        80 28 00 04 c8 fb 0b 4c";

    const VECTOR_TRANSACTION_ID: &str = "b7 e7 a7 01 bc 34 d6 86 fa 87 df ae";

    #[test]
    fn a_binding_request_is_twenty_bytes_with_the_magic_cookie() {
        let (id, request) = binding_request();
        assert_eq!(request.len(), HEADER_BYTES);
        assert_eq!(&request[..2], &BINDING_REQUEST.to_be_bytes());
        assert_eq!(&request[2..4], &0u16.to_be_bytes());
        assert_eq!(&request[4..8], &MAGIC_COOKIE.to_be_bytes());
        assert_eq!(&request[8..], &id);
    }

    #[test]
    fn each_binding_request_gets_a_fresh_transaction_id() {
        // The id is 96 random bits; two draws colliding would be a broken
        // random source, not a flaky test.
        let (first, _) = binding_request();
        let (second, _) = binding_request();
        assert_ne!(first, second);
    }

    #[test]
    fn the_ipv4_test_vector_decodes_to_its_mapped_address() {
        let response = hex(IPV4_RESPONSE);
        let expected: SocketAddr = "192.0.2.1:32853".parse().expect("an address");
        assert_eq!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Ok(expected)
        );
    }

    #[test]
    fn the_ipv6_test_vector_decodes_to_its_mapped_address() {
        let response = hex(IPV6_RESPONSE);
        let expected: SocketAddr = "[2001:db8:1234:5678:11:2233:4455:6677]:32853"
            .parse()
            .expect("an address");
        assert_eq!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Ok(expected)
        );
    }

    #[test]
    fn a_response_with_the_wrong_transaction_id_is_refused() {
        let response = hex(IPV4_RESPONSE);
        assert_eq!(
            parse_binding_response(&response, &[0u8; TRANSACTION_ID_BYTES]),
            Err(StunError::WrongTransactionId)
        );
    }

    #[test]
    fn a_mangled_length_is_refused() {
        let mut response = hex(IPV4_RESPONSE);
        // 0x3d is not a multiple of four and does not describe the body.
        response[2..4].copy_from_slice(&0x003du16.to_be_bytes());
        assert!(matches!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::BadLength { declared: 0x3d, .. })
        ));

        // The other direction: a length that claims more than the datagram
        // carries must not make the parser read past the end.
        let mut overrun = hex(IPV4_RESPONSE);
        overrun[2..4].copy_from_slice(&0x0040u16.to_be_bytes());
        assert!(matches!(
            parse_binding_response(&overrun, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::BadLength { declared: 0x40, .. })
        ));
    }

    #[test]
    fn a_non_success_class_is_refused() {
        let mut response = hex(IPV4_RESPONSE);
        // Binding error response: same method, class 3.
        response[..2].copy_from_slice(&0x0111u16.to_be_bytes());
        assert!(matches!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::NotSuccess {
                message_type: 0x0111,
                class: 3
            })
        ));
    }

    #[test]
    fn a_wrong_magic_cookie_is_refused() {
        let mut response = hex(IPV4_RESPONSE);
        response[4] ^= 0xff;
        assert!(matches!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::WrongCookie { .. })
        ));
    }

    #[test]
    fn a_truncated_header_is_refused() {
        let response = hex(IPV4_RESPONSE);
        assert_eq!(
            parse_binding_response(&response[..10], &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::TooShort { len: 10 })
        );
    }

    #[test]
    fn an_unknown_family_is_refused_rather_than_guessed() {
        let mut response = hex(IPV4_RESPONSE);
        // The family byte is the second byte of the XOR-MAPPED-ADDRESS
        // value; the attribute's value starts at byte 40 in this vector.
        response[41] = 0x03;
        assert_eq!(
            parse_binding_response(&response, &transaction_id_of(VECTOR_TRANSACTION_ID)),
            Err(StunError::UnsupportedFamily { family: 0x03 })
        );
    }
}
