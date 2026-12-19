use std::{
    fmt::{self, Debug, Formatter},
    sync::Arc,
};

/// The certificate chain a TLS peer presented to identify itself, as DER-encoded X.509
/// certificates.
///
/// The chain is in the order the peer sent it: the peer's own certificate first, then any
/// intermediates it supplied. Only the first is guaranteed to be present. A TLS session resumed
/// from an earlier one may not carry the intermediates.
///
/// trillium neither parses nor verifies these bytes. Whether a certificate was required, and what
/// it was checked against, is up to the TLS configuration that accepted the connection, so a
/// configuration that accepts any certificate yields an unverified chain here. A configuration
/// that authenticates peers by raw public key (RFC 7250) yields a single entry holding the peer's
/// `SubjectPublicKeyInfo` instead of a certificate.
///
/// Cloning is a reference-count bump.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PeerCertificates(Arc<[Vec<u8>]>);

impl PeerCertificates {
    /// Build a chain from DER-encoded certificates, the peer's own certificate first.
    ///
    /// Returns `None` if `chain` is empty.
    pub fn new<I>(chain: I) -> Option<Self>
    where
        I: IntoIterator,
        I::Item: Into<Vec<u8>>,
    {
        let chain: Arc<[Vec<u8>]> = chain.into_iter().map(Into::into).collect();
        (!chain.is_empty()).then_some(Self(chain))
    }

    /// The peer's own certificate.
    #[must_use]
    pub fn end_entity(&self) -> &[u8] {
        &self.0[0]
    }

    /// Every certificate in the chain, the peer's own first.
    pub fn chain(&self) -> impl DoubleEndedIterator<Item = &[u8]> + ExactSizeIterator {
        self.0.iter().map(Vec::as_slice)
    }
}

// Lengths rather than contents: a chain is kilobytes of DER, and this is printed as part of a
// conn's state.
impl Debug for PeerCertificates {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerCertificates")
            .field(
                "der_lengths",
                &self.0.iter().map(Vec::len).collect::<Vec<_>>(),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::PeerCertificates;

    #[test]
    fn an_empty_chain_is_none() {
        assert_eq!(PeerCertificates::new(Vec::<Vec<u8>>::new()), None);
    }

    #[test]
    fn the_chain_keeps_its_order() {
        let chain = PeerCertificates::new([b"leaf".as_slice(), b"intermediate"]).unwrap();
        assert_eq!(chain.end_entity(), b"leaf");
        assert_eq!(
            chain.chain().collect::<Vec<_>>(),
            [b"leaf".as_slice(), b"intermediate"]
        );
    }

    #[test]
    fn debug_shows_lengths_not_bytes() {
        let chain = PeerCertificates::new([vec![0; 812], vec![0; 1204]]).unwrap();
        assert_eq!(
            format!("{chain:?}"),
            "PeerCertificates { der_lengths: [812, 1204] }"
        );
    }
}
