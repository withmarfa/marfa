//! What `ureq` 3.6 does not say of an answer, noted by a wrapper around its connector.

use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ureq::Error;
use ureq::http::header::CONTENT_ENCODING;
use ureq::unversioned::transport::{Buffers, ConnectionDetails, Connector, NextTimeout, Transport};

// As many as `ureq-proto` 0.7 reads.
const MOST_HEADERS: usize = 128;

#[derive(Debug, Default)]
pub struct Unsaid {
    broken: AtomicBool,
    encodings: AtomicUsize,
}

impl Unsaid {
    // `ureq` takes a reset, and a TLS connection closed without `close_notify`, as the end of a
    // body that declares no length.
    pub fn broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }

    // `ureq` undoes the first `Content-Encoding` line and drops every one from the answer.
    pub fn encodings(&self) -> usize {
        self.encodings.load(Ordering::Relaxed)
    }
}

pub(super) fn noting<C: Connector>(connector: C, unsaid: Arc<Unsaid>) -> impl Connector {
    Noting { connector, unsaid }
}

#[derive(Debug)]
struct Noting<C> {
    connector: C,
    unsaid: Arc<Unsaid>,
}

impl<C: Connector> Connector for Noting<C> {
    type Out = Noted<C::Out>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, Error> {
        let transport = self.connector.connect(details, chained)?;
        Ok(transport.map(|transport| Noted {
            transport,
            unsaid: self.unsaid.clone(),
            head_over: false,
        }))
    }
}

#[derive(Debug)]
struct Noted<T> {
    transport: T,
    unsaid: Arc<Unsaid>,
    head_over: bool,
}

impl<T: Transport> Noted<T> {
    fn read_head(&mut self) {
        let mut input = self.transport.buffers().input();
        loop {
            let mut headers = [httparse::EMPTY_HEADER; MOST_HEADERS];
            let mut head = httparse::Response::new(&mut headers);
            match head.parse(input) {
                Ok(httparse::Status::Complete(length)) if matches!(head.code, Some(100..=199)) => {
                    input = input.get(length..).unwrap_or_default();
                }
                Ok(httparse::Status::Partial) => return,
                Ok(httparse::Status::Complete(_)) | Err(_) => {
                    let encodings = head
                        .headers
                        .iter()
                        .filter(|header| {
                            header.name.eq_ignore_ascii_case(CONTENT_ENCODING.as_str())
                        })
                        .count();
                    self.unsaid.encodings.store(encodings, Ordering::Relaxed);
                    self.head_over = true;
                    return;
                }
            }
        }
    }
}

impl<T: Transport> Transport for Noted<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.transport.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        self.transport.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let arrived = self.transport.await_input(timeout);
        if let Err(Error::Io(error)) = &arrived
            && matches!(
                error.kind(),
                ErrorKind::UnexpectedEof
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::ConnectionReset
            )
        {
            self.unsaid.broken.store(true, Ordering::Relaxed);
        }
        if arrived.is_ok() && !self.head_over {
            self.read_head();
        }
        arrived
    }

    fn is_open(&mut self) -> bool {
        self.transport.is_open()
    }

    fn is_tls(&self) -> bool {
        self.transport.is_tls()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
    use std::time::Duration;

    use marfa_tls::Handshake;
    use rustls::pki_types::PrivateKeyDer;
    use rustls::{ClientConfig, RootCertStore, ServerConfig, ServerConnection, StreamOwned};
    use ureq::unversioned::transport::{Connector, TcpConnector};

    use super::super::agent::{Policy, To, UserAgent, assemble};
    use super::*;

    const NAME: &str = "unsaid.test";

    // Answers one `https` request with `answer`, then closes with `close_notify` or without.
    fn host(answer: &'static str, properly: bool) -> (SocketAddr, ClientConfig) {
        let certified =
            rcgen::generate_simple_self_signed(vec![NAME.to_string()]).expect("a certificate");
        let key = PrivateKeyDer::try_from(certified.signing_key.serialize_der()).expect("a key");
        let root = certified.cert.der().clone();
        let config = ServerConfig::builder_with_provider(marfa_tls::provider())
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_no_client_auth()
            .with_single_cert(vec![root.clone()], key)
            .expect("a server config");
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("an address");
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("a connection");
            let connection = ServerConnection::new(Arc::new(config)).expect("a session");
            let mut tls: StreamOwned<_, TcpStream> = StreamOwned::new(connection, stream);
            let mut seen = Vec::new();
            let mut buffer = [0u8; 1024];
            while !seen.ends_with(b"\r\n\r\n") {
                let read = tls.read(&mut buffer).expect("a request");
                seen.extend_from_slice(&buffer[..read]);
            }
            tls.write_all(answer.as_bytes()).expect("an answer");
            tls.flush().expect("an answer sent");
            if properly {
                tls.conn.send_close_notify();
                tls.conn.complete_io(&mut tls.sock).expect("a close");
            }
            let _ = tls.sock.shutdown(Shutdown::Both);
        });
        let mut roots = RootCertStore::empty();
        roots.add(root).expect("a root");
        let trusted = ClientConfig::builder_with_provider(marfa_tls::provider())
            .with_safe_default_protocol_versions()
            .expect("protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        (address, trusted)
    }

    fn read(answer: &'static str, properly: bool) -> (String, Arc<Unsaid>) {
        let (address, trusted) = host(answer, properly);
        let policy = Policy {
            to: To::Pinned(vec![address]),
            https_only: true,
            time: Duration::from_secs(10),
            connect_time: None,
            most_header_bytes: 16 * 1024,
            user_agent: UserAgent::Plain,
        };
        let unsaid = Arc::new(Unsaid::default());
        // The TLS step `agent_noting` connects through, trusting the test's own certificate.
        let step = ().chain(TcpConnector::default()).chain(Handshake::with(trusted));
        let body = assemble(policy, marfa_tls::for_ureq(), noting(step, unsaid.clone()))
            .get(&format!("https://{NAME}:{}/", address.port()))
            .call()
            .expect("an answer")
            .body_mut()
            .read_to_string()
            .expect("a body");
        (body, unsaid)
    }

    #[test]
    fn an_https_body_closed_without_close_notify_is_broken_and_one_closed_with_it_is_not() {
        const ANSWER: &str = "HTTP/1.1 200 OK\r\n\r\nthe file";
        for (properly, broken) in [(true, false), (false, true)] {
            let (body, unsaid) = read(ANSWER, properly);
            assert_eq!(body, "the file");
            assert_eq!(unsaid.broken(), broken);
            assert_eq!(unsaid.encodings(), 0);
        }
    }

    #[test]
    fn every_encoding_line_of_the_final_answer_is_counted_and_none_of_its_body() {
        let (body, unsaid) = read(
            "HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Encoding: a\r\ncontent-encoding: b\r\n\r\nContent-Encoding: c\r\n\r\n",
            true,
        );
        assert_eq!(body, "Content-Encoding: c\r\n\r\n");
        assert_eq!(unsaid.encodings(), 2);
    }
}
