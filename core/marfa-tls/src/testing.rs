//! Reads what a client's TLS ClientHello offers, for tests that hold a client to the provider.

use std::io::{self, Read};
use std::net::{SocketAddr, TcpListener};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rustls::NamedGroup;

const HANDSHAKE: u8 = 22;
const CLIENT_HELLO: u8 = 1;
const SUPPORTED_GROUPS: u16 = 0x000a;
const KEY_SHARE: u16 = 0x0033;
const WAIT: Duration = Duration::from_secs(30);

/// The key exchange groups a ClientHello offers, each list in the client's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    supported_groups: Vec<NamedGroup>,
    key_shares: Vec<NamedGroup>,
}

impl Offered {
    /// Panics unless `X25519MLKEM768` is first in both lists.
    pub fn assert_post_quantum_first(&self) {
        let first = (self.supported_groups.first(), self.key_shares.first());
        let wanted = Some(&NamedGroup::X25519MLKEM768);
        assert_eq!(first, (wanted, wanted), "{self:?}");
    }
}

/// Takes one connection on a loopback port, reads its ClientHello and closes it unanswered.
pub struct Listener {
    address: SocketAddr,
    read: JoinHandle<Result<Offered, String>>,
}

impl Listener {
    pub fn start() -> Listener {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("the port's address");
        let read = std::thread::spawn(move || {
            let mut stream = accept(&listener).map_err(|error| format!("accepting: {error}"))?;
            stream
                .set_read_timeout(Some(WAIT))
                .map_err(|error| error.to_string())?;
            client_hello(&mut stream)
        });
        Listener { address, read }
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Waits for the ClientHello. Panics when none arrived or it does not parse.
    pub fn offered(self) -> Offered {
        match self.read.join() {
            Ok(Ok(offered)) => offered,
            Ok(Err(reason)) => panic!("no ClientHello was read: {reason}"),
            Err(_) => panic!("the listener's thread panicked"),
        }
    }
}

// A client that never connects ends the wait rather than the test run.
fn accept(listener: &TcpListener) -> io::Result<std::net::TcpStream> {
    listener.set_nonblocking(true)?;
    let until = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Reads the records that carry the first handshake message, which must be a ClientHello.
pub fn client_hello(stream: &mut impl Read) -> Result<Offered, String> {
    let mut handshake = Vec::new();
    loop {
        let mut header = [0u8; 5];
        stream
            .read_exact(&mut header)
            .map_err(|error| format!("reading a record header: {error}"))?;
        if header[0] != HANDSHAKE {
            return Err(format!("a record of type {} came first", header[0]));
        }
        let mut fragment = vec![0u8; usize::from(u16::from_be_bytes([header[3], header[4]]))];
        stream
            .read_exact(&mut fragment)
            .map_err(|error| format!("reading a record: {error}"))?;
        handshake.extend_from_slice(&fragment);
        let mut message = Reader(&handshake);
        if let (Ok(kind), Ok(length)) = (message.u8(), message.u24()) {
            if kind != CLIENT_HELLO {
                return Err(format!("a handshake message of type {kind} came first"));
            }
            if let Ok(body) = message.take(length) {
                return parse(body);
            }
        }
    }
}

fn parse(body: &[u8]) -> Result<Offered, String> {
    let mut hello = Reader(body);
    hello.take(2 + 32)?;
    hello.vector8()?;
    hello.vector16()?;
    hello.vector8()?;
    let mut extensions = Reader(hello.vector16()?);
    let mut offered = Offered {
        supported_groups: Vec::new(),
        key_shares: Vec::new(),
    };
    while !extensions.0.is_empty() {
        let kind = extensions.u16()?;
        let mut data = Reader(extensions.vector16()?);
        match kind {
            SUPPORTED_GROUPS => {
                let mut groups = Reader(data.vector16()?);
                while !groups.0.is_empty() {
                    offered
                        .supported_groups
                        .push(NamedGroup::from(groups.u16()?));
                }
            }
            KEY_SHARE => {
                let mut shares = Reader(data.vector16()?);
                while !shares.0.is_empty() {
                    offered.key_shares.push(NamedGroup::from(shares.u16()?));
                    shares.vector16()?;
                }
            }
            _ => {}
        }
    }
    Ok(offered)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        if self.0.len() < count {
            return Err(format!("{count} bytes wanted, {} left", self.0.len()));
        }
        let (taken, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u24(&mut self) -> Result<usize, String> {
        let bytes = self.take(3)?;
        Ok(usize::from(bytes[0]) << 16 | usize::from(bytes[1]) << 8 | usize::from(bytes[2]))
    }

    fn vector8(&mut self) -> Result<&'a [u8], String> {
        let length = self.u8()?;
        self.take(usize::from(length))
    }

    fn vector16(&mut self) -> Result<&'a [u8], String> {
        let length = self.u16()?;
        self.take(usize::from(length))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rustls::crypto::CryptoProvider;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, ClientConnection, RootCertStore};

    use super::*;

    fn written_by(provider: CryptoProvider) -> Vec<u8> {
        let config = ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth();
        let name = ServerName::try_from("hello.test").unwrap();
        let mut connection = ClientConnection::new(Arc::new(config), name).unwrap();
        let mut written = Vec::new();
        connection.write_tls(&mut written).unwrap();
        written
    }

    #[test]
    fn the_provider_offers_post_quantum_first_and_the_reader_sees_the_order() {
        let read =
            client_hello(&mut &written_by(Arc::unwrap_or_clone(crate::provider()))[..]).unwrap();
        assert_eq!(
            read,
            Offered {
                supported_groups: vec![
                    NamedGroup::X25519MLKEM768,
                    NamedGroup::secp384r1,
                    NamedGroup::X25519,
                    NamedGroup::secp256r1,
                ],
                key_shares: vec![NamedGroup::X25519MLKEM768, NamedGroup::secp384r1],
            }
        );
        read.assert_post_quantum_first();

        // The witness: a client that prefers a classical group fails the assertion.
        let mut classical = Arc::unwrap_or_clone(crate::provider());
        classical.kx_groups.rotate_left(1);
        let read = client_hello(&mut &written_by(classical)[..]).unwrap();
        assert_eq!(read.supported_groups[0], NamedGroup::secp384r1);
        assert!(std::panic::catch_unwind(|| read.assert_post_quantum_first()).is_err());
    }

    #[test]
    fn reads_a_client_hello_split_across_records() {
        let written = written_by(Arc::unwrap_or_clone(crate::provider()));
        let body = &written[5..];
        let (first, second) = body.split_at(body.len() / 2);
        let mut split = Vec::new();
        for fragment in [first, second] {
            split.extend_from_slice(&written[..3]);
            split.extend_from_slice(&u16::try_from(fragment.len()).unwrap().to_be_bytes());
            split.extend_from_slice(fragment);
        }
        assert_eq!(
            client_hello(&mut &split[..]).unwrap(),
            client_hello(&mut &written[..]).unwrap()
        );
    }

    #[test]
    fn refuses_what_is_not_a_client_hello() {
        assert!(client_hello(&mut &b"GET / HTTP/1.1\r\n\r\n"[..]).is_err());
        assert!(client_hello(&mut &[22, 3, 1, 0, 4, 2, 0, 0, 0][..]).is_err());
    }
}
