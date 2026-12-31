//! The private endpoint of a QuipClip that runs. A bridge process of the same user finds it by the
//! name of the instance, which is the first part of a pairing code.
//!
//! It is a Unix socket in a private folder (`socket`) or a named pipe with a list of who can open it
//! (`pipe`). The system itself keeps other users away, in both directions: no other user can
//! connect to a [`Listener`], and [`connect`] refuses an endpoint that another user made. So a
//! bridge never sends a code to a program of somebody else, and no program of somebody else can
//! try one.
//!
//! The endpoint does not tell two programs of the same user apart. The code does that.

#[cfg(windows)]
mod pipe;
#[cfg(unix)]
mod socket;

#[cfg(windows)]
use self::pipe as system;
#[cfg(unix)]
use self::socket as system;

use std::io;
use tokio::io::{AsyncRead, AsyncWrite};

/// The characters of an instance: capital letters and digits without `I`, `O`, `0` and `1`.
const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// The number of characters of an instance.
const LENGTH: usize = 4;

/// The endpoint of one instance. Its drop closes the endpoint and leaves the streams that it gave
/// open.
pub(crate) struct Listener(system::Listener);

impl Listener {
    /// Opens the endpoint of `instance`. It needs the context of a Tokio runtime.
    ///
    /// The error is [`io::ErrorKind::AddrInUse`] when another listener has the name. Another name
    /// can succeed then.
    pub(crate) fn bind(instance: &str) -> io::Result<Self> {
        check(instance)?;
        system::Listener::bind(instance).map(Self)
    }

    /// Waits for the next program of this user. A caller can drop the wait and lose no client.
    pub(crate) async fn accept(
        &mut self,
    ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
        self.0.accept().await
    }
}

/// Connects to the endpoint of `instance`, and checks that this user made it before it gives the
/// stream.
///
/// The error is [`io::ErrorKind::NotFound`] when there is no such endpoint. The wait for an endpoint
/// that is busy has no limit of its own, so the caller must set one.
pub(crate) async fn connect(
    instance: &str,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + 'static> {
    check(instance)?;
    system::connect(instance).await
}

/// Refuses a text that is no instance. The name becomes a part of a path, and a bridge gets it from
/// its client.
fn check(instance: &str) -> io::Result<()> {
    if is_instance(instance) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the name of the instance is not valid",
        ))
    }
}

fn is_instance(text: &str) -> bool {
    text.len() == LENGTH && text.bytes().all(|byte| ALPHABET.contains(&byte))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::future::Future;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    use tauri::async_runtime::block_on;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::{sleep, timeout};

    /// A name that no other test uses, also in another process that runs the tests now. All tests
    /// take their names here, because a second counter would give the same ones.
    pub(in crate::mcp) fn new_instance() -> String {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = std::process::id()
            .wrapping_mul(64)
            .wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        (0..LENGTH)
            .map(|place| char::from(ALPHABET[(number >> (5 * place)) as usize % ALPHABET.len()]))
            .collect()
    }

    /// Runs `test` with a limit, so an endpoint that does not answer fails the test.
    pub(super) fn run<T>(test: impl Future<Output = T>) -> T {
        block_on(async {
            timeout(Duration::from_secs(20), test)
                .await
                .expect("the endpoint answers in time")
        })
    }

    pub(super) fn failure<T>(result: io::Result<T>) -> Option<io::ErrorKind> {
        result.err().map(|error| error.kind())
    }

    /// Whether the other side closed `stream`. Its end can be an error on Windows.
    async fn has_ended(stream: &mut (impl AsyncRead + Unpin)) -> bool {
        matches!(stream.read(&mut [0; 1]).await, Ok(0) | Err(_))
    }

    #[test]
    fn only_four_characters_of_the_alphabet_are_a_name() {
        assert!(is_instance("K7MX") && is_instance(&new_instance()));
        run(async {
            for wrong in [
                "", "K7M", "K7MXA", "k7mx", "K0MX", "K1MX", "KIMX", "KOMX", "../K", "K/MX",
                "K\\MX", "K7M\0", "K7é",
            ] {
                let invalid = Some(io::ErrorKind::InvalidInput);
                assert_eq!(failure(Listener::bind(wrong)), invalid, "{wrong:?}");
                assert_eq!(failure(connect(wrong).await), invalid, "{wrong:?}");
            }
        });
    }

    #[test]
    fn both_sides_talk_and_each_one_sees_the_end_of_the_other() {
        run(async {
            let name = new_instance();
            let mut listener = Listener::bind(&name).expect("the name is free");
            let (server, client) = tokio::join!(listener.accept(), connect(&name));
            let mut server = server.expect("a client connects");
            let mut client = client.expect("the endpoint is there");

            let mut text = [0; 5];
            client.write_all(b"code\n").await.expect("it is open");
            server.read_exact(&mut text).await.expect("it is open");
            assert_eq!(&text, b"code\n");
            server.write_all(b"port\n").await.expect("it is open");
            client.read_exact(&mut text).await.expect("it is open");
            assert_eq!(&text, b"port\n");

            drop(client);
            assert!(has_ended(&mut server).await);

            let (server, client) = tokio::join!(listener.accept(), connect(&name));
            let mut client = client.expect("the endpoint is still there");
            drop(server.expect("another client connects"));
            assert!(has_ended(&mut client).await);
        });
    }

    #[test]
    fn several_clients_have_streams_of_their_own_that_outlive_the_listener() {
        run(async {
            let name = new_instance();
            let mut listener = Listener::bind(&name).expect("the name is free");
            let mut pairs = Vec::new();
            for _ in 0..3 {
                let (server, client) = tokio::join!(listener.accept(), connect(&name));
                pairs.push((
                    server.expect("a client connects"),
                    client.expect("the endpoint is there"),
                ));
            }
            drop(listener);
            for (number, (_, client)) in (0_u8..).zip(&mut pairs) {
                client.write_all(&[number]).await.expect("it is open");
            }
            for (number, (server, _)) in (0_u8..).zip(&mut pairs) {
                assert_eq!(server.read_u8().await.expect("it is open"), number);
            }
        });
    }

    #[test]
    fn a_client_that_leaves_early_does_not_stop_the_listener() {
        run(async {
            let name = new_instance();
            let mut listener = Listener::bind(&name).expect("the name is free");
            drop(connect(&name).await.expect("the endpoint is there"));

            let server = async {
                loop {
                    // The system can still give the stream of the client that left.
                    let mut stream = listener.accept().await.expect("the listener goes on");
                    if let Ok(byte) = stream.read_u8().await {
                        break byte;
                    }
                }
            };
            let client = async {
                let mut stream = connect(&name).await.expect("the endpoint is there");
                stream.write_all(&[7]).await.expect("it is open");
                stream
            };
            let (byte, _client) = tokio::join!(server, client);
            assert_eq!(byte, 7);
        });
    }

    #[test]
    fn a_second_listener_does_not_get_the_name_or_disturb_the_first_one() {
        run(async {
            let name = new_instance();
            let mut listener = Listener::bind(&name).expect("the name is free");
            assert_eq!(
                failure(Listener::bind(&name)),
                Some(io::ErrorKind::AddrInUse)
            );
            let _other = Listener::bind(&new_instance()).expect("another name is free");

            let (server, client) = tokio::join!(listener.accept(), connect(&name));
            assert!(server.is_ok() && client.is_ok());
        });
    }

    #[test]
    fn a_closed_endpoint_is_gone_and_its_name_is_free() {
        run(async {
            let name = new_instance();
            drop(Listener::bind(&name).expect("the name is free"));
            // Windows closes a pipe a moment after the drop.
            while failure(connect(&name).await) != Some(io::ErrorKind::NotFound) {
                sleep(Duration::from_millis(5)).await;
            }
            assert!(Listener::bind(&name).is_ok());
        });
    }
}
