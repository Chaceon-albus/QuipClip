//! One period of access to the MCP service, and the token that opens it.

use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

/// The number of random bytes of a token: 256 bits.
const TOKEN_BYTES: usize = 32;

/// The number of random bytes of the name of an access. The page takes no other length.
const OWNER_BYTES: usize = 16;

/// The access that one token gives.
///
/// It begins at a start of the service or at a rotation of the token, and it ends at the next
/// rotation or at the end of the service. An access that ended never comes back, so a request, a
/// connection or a tool that holds an old one can do nothing more with it.
///
/// A paired client has an access of its own, which also ends with the one that it comes from
/// (`pairing`).
///
/// This type has no `Debug`, so no log line can print the token by accident.
pub(super) struct Access {
    token: String,
    digest: [u8; 32],
    owner: String,
    end: CancellationToken,
}

/// `BYTES` bytes from the random source of the system, in lowercase hexadecimal.
pub(super) fn random_hex<const BYTES: usize>() -> Result<String, getrandom::Error> {
    let mut bytes = [0_u8; BYTES];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Access {
    /// Makes an access with a new token from the random source of the system.
    pub(super) fn new() -> Result<Self, getrandom::Error> {
        Self::ending_with(CancellationToken::new())
    }

    /// Makes an access with a token of its own that ends with `parent` at the latest. Its own end
    /// does not cancel `parent`. When `parent` is cancelled already, the access has ended.
    pub(super) fn within(parent: &CancellationToken) -> Result<Self, getrandom::Error> {
        Self::ending_with(parent.child_token())
    }

    fn ending_with(end: CancellationToken) -> Result<Self, getrandom::Error> {
        let token = random_hex::<TOKEN_BYTES>()?;
        Ok(Self {
            digest: Sha256::digest(token.as_bytes()).into(),
            token,
            owner: random_hex::<OWNER_BYTES>()?,
            end,
        })
    }

    /// The name of this access for the page of the main window alone, which keeps the steps of each
    /// client apart with it. It opens nothing and has no relation to the token or to the ID of a paired
    /// client. No client learns it, and no status, event or log has it.
    pub(super) fn owner(&self) -> &str {
        &self.owner
    }

    /// The token, for the AI window alone, or for the one client that paired.
    pub(super) fn token(&self) -> &str {
        &self.token
    }

    /// True when `presented` is the token and the access did not end.
    ///
    /// The comparison is between two digests. Its time depends on the digest of the presented
    /// text, so it tells a caller nothing about how much of the token was right.
    pub(super) fn admits(&self, presented: &[u8]) -> bool {
        let digest: [u8; 32] = Sha256::digest(presented).into();
        digest == self.digest && !self.has_ended()
    }

    /// Ends the access for good.
    pub(super) fn end(&self) {
        self.end.cancel();
    }

    pub(super) fn has_ended(&self) -> bool {
        self.end.is_cancelled()
    }

    /// Waits for the end of the access.
    pub(super) async fn ended(&self) {
        self.end.cancelled().await;
    }

    /// A signal that comes with the end of the access. A cancel of the signal itself does not end
    /// the access.
    pub(super) fn end_signal(&self) -> CancellationToken {
        self.end.child_token()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_has_256_bits_in_hexadecimal_and_is_new_each_time() {
        let first = Access::new().expect("the system gives random bytes");
        let second = Access::new().expect("the system gives random bytes");
        for access in [&first, &second] {
            assert_eq!(access.token().len(), 64);
            assert!(access.token().bytes().all(|byte| byte.is_ascii_hexdigit()));
        }
        assert_ne!(first.token(), second.token());
        assert!(!first.admits(second.token().as_bytes()));
    }

    #[test]
    fn each_access_has_an_owner_of_its_own_that_opens_nothing() {
        let parent = Access::new().expect("the system gives random bytes");
        let child = Access::within(&parent.end_signal()).expect("the system gives random bytes");
        for access in [&parent, &child] {
            let owner = access.owner();
            assert_eq!(owner.len(), 32);
            assert!(owner
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')));
            assert!(!access.token().contains(owner));
            assert!(!access.admits(owner.as_bytes()));
        }
        assert_ne!(parent.owner(), child.owner());
    }

    #[test]
    fn only_the_whole_token_opens_the_access() {
        let access = Access::new().expect("the system gives random bytes");
        let token = access.token().to_owned();
        assert!(access.admits(token.as_bytes()));
        for wrong in [
            String::new(),
            token[..63].to_owned(),
            format!("{token}0"),
            format!(" {token}"),
        ] {
            assert!(!access.admits(wrong.as_bytes()));
        }
    }

    #[test]
    fn an_access_that_ended_admits_nobody_and_signals_its_end() {
        let access = Access::new().expect("the system gives random bytes");
        let token = access.token().to_owned();
        let signal = access.end_signal();

        // A holder of the signal cannot end the access.
        access.end_signal().cancel();
        assert!(!access.has_ended());
        assert!(!signal.is_cancelled());

        access.end();
        assert!(access.has_ended());
        assert!(signal.is_cancelled());
        assert!(!access.admits(token.as_bytes()));
    }

    #[test]
    fn an_access_within_another_one_has_its_own_token_and_ends_with_it() {
        let parent = Access::new().expect("the system gives random bytes");
        let within = |parent: &Access| {
            Access::within(&parent.end_signal()).expect("the system gives random bytes")
        };
        let (first, second) = (within(&parent), within(&parent));
        for (access, other) in [(&parent, &first), (&first, &parent), (&first, &second)] {
            assert!(!access.admits(other.token().as_bytes()));
        }

        first.end();
        assert!(first.has_ended() && !second.has_ended() && !parent.has_ended());

        parent.end();
        assert!(!second.admits(second.token().as_bytes()));
        assert!(within(&parent).has_ended());
    }
}
