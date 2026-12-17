//! The broker URL grammar and what a client trusts about a broker.
//!
//! A broker endpoint is an origin plus, optionally, the pin written after it
//! (`#pin=<64 lowercase hex>`); a list is a comma-separated set of them, and a
//! relay list is bare socket addresses. [`BrokerTrust`] is the key set a client
//! accepts, and the plaintext policy is decided here rather than at the socket.

use std::net::{IpAddr, SocketAddr};

use axum::http::Uri;

use crate::hello::PublicKey;
use crate::keys::{self, Identity, KeyError};

use super::http::pins_for;
use super::RendezvousError;

/// The most broker endpoints one mesh session may be configured with.
pub const MAX_BROKERS: usize = 8;

/// The most relay endpoints one mesh session may be configured with.
pub const MAX_RELAYS: usize = 8;

/// One broker endpoint: where the rendezvous is, and which key it must prove.
///
/// A legacy single broker is a one-element list of these. The pin is written
/// after the origin it belongs to (`#pin=<64 lowercase hex>`), so it travels
/// with its endpoint and never with the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrokerEndpoint {
    /// The broker's origin, such as `http://127.0.0.1:8080`.
    pub origin: Uri,
    /// The broker's Ed25519 public key, when the operator pinned it.
    pub pin: Option<PublicKey>,
}

impl BrokerEndpoint {
    /// An endpoint with no pin: the shape a legacy single broker has.
    pub fn plain(origin: Uri) -> Self {
        Self { origin, pin: None }
    }

    /// The endpoint rendered in the URL grammar, including `#pin=<hex>` when pinned.
    ///
    /// A session stores parsed endpoints and later builds the URL each broker request is made
    /// to. Building it from `origin` alone would drop a pin that arrived in the URL fragment and
    /// make every HTTPS exchange refuse with "https without a pin"; this is the one place that
    /// renders an endpoint back with the fragment its parser accepted.
    pub fn url(&self) -> String {
        match self.pin {
            Some(pin) => format!("{}#pin={}", self.origin, crate::keys::hex_encode(&pin)),
            None => self.origin.to_string(),
        }
    }

    /// Parse `<origin>[#pin=<64 lowercase hex>]`.
    ///
    /// The plaintext rule is the one the broker bind already uses
    /// ([`is_local_or_private`]): an `http` broker must be loopback or private,
    /// because the rendezvous is unauthenticated plaintext. An `https` broker
    /// must name the key it pins, and a plaintext one must not.
    pub fn parse(text: &str) -> Result<Self, RendezvousError> {
        Self::parse_with(text, false)
    }

    /// Parse as [`BrokerEndpoint::parse`], but let an explicit operator opt-in allow
    /// plaintext to a non-local address.
    ///
    /// The pin pairing is unchanged: this only relaxes the address boundary, which is
    /// a deployment choice (a broker behind an external TLS terminator), never a default.
    pub fn parse_with(text: &str, allow_insecure_plaintext: bool) -> Result<Self, RendezvousError> {
        Self::parse_policy(text, allow_insecure_plaintext, &[])
    }

    /// Parse as [`BrokerEndpoint::parse`], with the key set a client already trusts.
    ///
    /// The URL may leave the pin out when the trust carries it (a rotation trust has two
    /// keys and no URL can name both), and a URL pin must be one of the trusted keys: a
    /// client may not show one key and accept another.
    pub fn parse_trusted(text: &str, trust: &BrokerTrust) -> Result<Self, RendezvousError> {
        let endpoint = Self::parse_policy(text, trust.allows_insecure_plaintext(), trust.pins())?;
        // The same agreement rule a request applies, so startup and the first exchange
        // cannot disagree about which keys this endpoint may prove.
        pins_for(&endpoint, trust)?;
        Ok(endpoint)
    }

    /// The grammar with both policies as inputs: the plaintext opt-in and the trusted keys.
    fn parse_policy(
        text: &str,
        allow_insecure_plaintext: bool,
        trusted_pins: &[PublicKey],
    ) -> Result<Self, RendezvousError> {
        let text = text.trim();
        let (origin_text, fragment) = match text.split_once('#') {
            Some((origin, fragment)) => (origin, Some(fragment)),
            None => (text, None),
        };
        let origin: Uri = origin_text.parse().map_err(|_| {
            RendezvousError::BadUrl(format!(
                "a mesh broker URL is an origin such as http://127.0.0.1:8080; {text:?} is not"
            ))
        })?;
        if !matches!(origin.scheme_str(), Some("http") | Some("https"))
            || origin.authority().is_none()
            || origin.query().is_some()
            || !matches!(origin.path(), "" | "/")
        {
            return Err(RendezvousError::BadUrl(format!(
                "a mesh broker URL is an http(s) origin with no path or query; {text:?} is not"
            )));
        }
        if origin
            .authority()
            .is_some_and(|authority| authority.as_str().contains('@'))
        {
            return Err(RendezvousError::BadUrl(format!(
                "a mesh broker URL carries no userinfo; {text:?} does"
            )));
        }
        let pin = fragment.map(parse_broker_pin).transpose()?;
        match (origin.scheme_str(), pin) {
            (Some("https"), None) if trusted_pins.is_empty() => {
                Err(RendezvousError::BadUrl(format!(
                    "{origin_text:?} is https without a pin; name the broker key as \
                 #pin=<64 lowercase hex>"
                )))
            }
            (Some("https"), Some(pin))
                if !trusted_pins.is_empty() && !trusted_pins.contains(&pin) =>
            {
                Err(RendezvousError::BadUrl(format!(
                    "{origin_text:?} pins one broker key and the client trusts another; a \
                     client may not show one key and accept a different one"
                )))
            }
            (Some("http"), Some(_)) => Err(RendezvousError::BadUrl(format!(
                "{origin_text:?} is plaintext with a pin; a pin authenticates TLS, so it \
                 belongs on an https broker"
            ))),
            (Some("http"), None) => {
                if !trusted_pins.is_empty() {
                    return Err(RendezvousError::BadUrl(format!(
                        "{origin_text:?} is plaintext but the client trusts a broker pin; a \
                         pin authenticates TLS, so it belongs on an https broker"
                    )));
                }
                if !allow_insecure_plaintext {
                    refuse_public_plaintext(&origin, origin_text)?;
                }
                Ok(Self { origin, pin })
            }
            _ => Ok(Self { origin, pin }),
        }
    }

    /// The `host:port` authority the rendezvous client connects to.
    pub fn authority(&self) -> String {
        self.origin
            .authority()
            .map(|authority| authority.as_str().to_owned())
            .unwrap_or_default()
    }
}

/// Parse a comma-separated broker list: one to [`MAX_BROKERS`] endpoints.
///
/// An empty entry, a duplicate origin, a list over the cap or any endpoint the
/// single-endpoint grammar refuses refuses the whole list: a set half of which
/// is usable is a configuration the operator did not write.
pub fn parse_broker_list(text: &str) -> Result<Vec<BrokerEndpoint>, RendezvousError> {
    parse_broker_list_with(text, false)
}

/// Parse a comma-separated broker list, allowing public plaintext when the operator
/// explicitly opted in (see [`BrokerEndpoint::parse_with`]).
pub fn parse_broker_list_with(
    text: &str,
    allow_insecure_plaintext: bool,
) -> Result<Vec<BrokerEndpoint>, RendezvousError> {
    parse_broker_list_each(text, |entry| {
        BrokerEndpoint::parse_with(entry, allow_insecure_plaintext)
    })
}

/// Parse a comma-separated broker list under a client's trust.
///
/// Each entry is parsed by [`BrokerEndpoint::parse_trusted`], so the list shares the one
/// policy a startup check and a request apply.
pub fn parse_broker_list_trusted(
    text: &str,
    trust: &BrokerTrust,
) -> Result<Vec<BrokerEndpoint>, RendezvousError> {
    parse_broker_list_each(text, |entry| BrokerEndpoint::parse_trusted(entry, trust))
}

/// Parse a comma-separated broker list with one per-entry rule, then check the set.
fn parse_broker_list_each(
    text: &str,
    mut parse: impl FnMut(&str) -> Result<BrokerEndpoint, RendezvousError>,
) -> Result<Vec<BrokerEndpoint>, RendezvousError> {
    let mut brokers = Vec::new();
    for entry in text.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            return Err(RendezvousError::BadUrl(format!(
                "a broker list has no empty entry; {text:?} does"
            )));
        }
        brokers.push(parse(entry)?);
    }
    if brokers.len() > MAX_BROKERS {
        return Err(RendezvousError::BadUrl(format!(
            "a mesh configures at most {MAX_BROKERS} brokers, not {}",
            brokers.len()
        )));
    }
    let mut origins = std::collections::HashSet::new();
    for broker in &brokers {
        if !origins.insert(broker.authority().to_ascii_lowercase()) {
            return Err(RendezvousError::BadUrl(format!(
                "the broker {} is listed twice; one origin is one endpoint",
                broker.authority()
            )));
        }
    }
    Ok(brokers)
}

/// Parse a comma-separated relay list: zero to [`MAX_RELAYS`] socket addresses.
///
/// An empty text is the direct-only mesh, not an error: a relay is the floor,
/// and a floor is optional. A malformed address refuses the whole list.
pub fn parse_relay_list(text: &str) -> Result<Vec<SocketAddr>, RendezvousError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut relays = Vec::new();
    for entry in text.split(',') {
        let entry = entry.trim();
        relays.push(entry.parse::<SocketAddr>().map_err(|_| {
            RendezvousError::BadUrl(format!("a mesh relay is host:port; {entry:?} is not"))
        })?);
    }
    if relays.len() > MAX_RELAYS {
        return Err(RendezvousError::BadUrl(format!(
            "a mesh configures at most {MAX_RELAYS} relays, not {}",
            relays.len()
        )));
    }
    Ok(relays)
}

/// Whether `ip` is inside the mesh's plaintext boundary.
///
/// This is the broker-bind rule (B1), kept in one place so the broker binary
/// and the broker URL validation read one classifier instead of two copies:
/// loopback, RFC 1918 private, link-local, IPv6 unique-local (`fc00::/7`) and
/// the IPv4 shared range (`100.64.0.0/10`, the tailnet) are local enough to
/// carry plaintext; everything else - the wildcard, multicast, documentation
/// ranges and the public internet - is not.
pub fn is_local_or_private(ip: IpAddr) -> bool {
    // One owner for the boundary: `broker::is_local_address`, shared with the
    // broker binary's bind refusal so the two guards cannot drift.
    crate::broker::is_local_address(ip)
}

/// Parse the pin fragment: `pin=` and exactly 64 lowercase hex characters.
fn parse_broker_pin(fragment: &str) -> Result<PublicKey, RendezvousError> {
    let Some(hex) = fragment.strip_prefix("pin=") else {
        return Err(RendezvousError::BadUrl(format!(
            "a broker fragment is the pin, #pin=<64 lowercase hex>; {fragment:?} is not"
        )));
    };
    if hex.len() != 64
        || !hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(RendezvousError::BadUrl(format!(
            "a broker pin is 64 lowercase hex characters; {hex:?} is not"
        )));
    }
    let bytes = keys::hex_decode(hex).map_err(|error| {
        RendezvousError::BadUrl(format!(
            "a broker pin is 64 lowercase hex characters: {error}"
        ))
    })?;
    bytes
        .try_into()
        .map_err(|_| RendezvousError::BadUrl("a broker pin is a 32-byte Ed25519 key".to_owned()))
}

/// Refuse a plaintext origin whose host is not provably local.
fn refuse_public_plaintext(origin: &Uri, text: &str) -> Result<(), RendezvousError> {
    let authority = origin.authority().expect("the origin was checked");
    let host = authority.host();
    let bare = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    if bare.eq_ignore_ascii_case("localhost") {
        return Ok(());
    }
    match bare.parse::<IpAddr>() {
        Ok(ip) if is_local_or_private(ip) => Ok(()),
        Ok(_) => Err(RendezvousError::BadUrl(format!(
            "{text:?} is plaintext to a public address; point it at a loopback or \
             private/tailnet broker, or use https with a pin"
        ))),
        Err(_) => Err(RendezvousError::BadUrl(format!(
            "{text:?} is plaintext to {bare:?}, whose address is not known before it is \
             resolved; name a loopback or private IP literal (or localhost), or use https \
             with a pin"
        ))),
    }
}

/// What a client trusts about the broker it dials.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BrokerTrust {
    pins: Vec<PublicKey>,
    allow_insecure_plaintext: bool,
}

impl BrokerTrust {
    /// Trust these broker pins: one is the broker's key, two are a rotation
    /// (the current key and the next one).
    pub fn pinned(pins: impl Into<Vec<PublicKey>>) -> Self {
        Self {
            pins: pins.into(),
            allow_insecure_plaintext: false,
        }
    }

    /// Explicitly allow plaintext HTTP to a non-local broker address.
    ///
    /// This is for a broker behind an external TLS terminator, where the hop
    /// from the terminator to the broker is plaintext and trusted. On an
    /// untrusted network it hands the broker hop to anyone on the path; it is
    /// never the default.
    pub fn with_insecure_plaintext(mut self, allow: bool) -> Self {
        self.allow_insecure_plaintext = allow;
        self
    }

    /// The pinned broker keys, in trust order.
    pub fn pins(&self) -> &[PublicKey] {
        &self.pins
    }

    /// Whether public plaintext was explicitly allowed.
    pub fn allows_insecure_plaintext(&self) -> bool {
        self.allow_insecure_plaintext
    }

    /// Build a trust from the hex pins a configuration surface carries.
    ///
    /// `primary` is the broker's current key and `next` the rotation key that
    /// is trusted before the broker presents it. Each pin must be 64 hex
    /// characters naming a valid Ed25519 point. A next pin without a primary,
    /// a duplicate and a third pin are refused: the set is at most two keys.
    pub fn from_hex(
        primary: Option<&str>,
        next: Option<&str>,
        allow_insecure: bool,
    ) -> Result<Self, KeyError> {
        if primary.is_none() && next.is_some() {
            return Err(KeyError::InvalidPublicKey);
        }
        let mut pins = Vec::new();
        for hex in [primary, next].into_iter().flatten() {
            push_pin(&mut pins, Identity::public_from_hex(hex)?)?;
        }
        Ok(Self {
            pins,
            allow_insecure_plaintext: allow_insecure,
        })
    }
}

/// Add one pin to a trust set, refusing a duplicate and a third key.
fn push_pin(pins: &mut Vec<PublicKey>, pin: PublicKey) -> Result<(), KeyError> {
    if pins.len() >= 2 || pins.contains(&pin) {
        return Err(KeyError::InvalidPublicKey);
    }
    pins.push(pin);
    Ok(())
}
