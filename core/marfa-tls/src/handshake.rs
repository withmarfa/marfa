//! The TLS step of a `ureq` agent. `ureq` 3.6.1's own builds its verifier itself and takes no other.

use std::io::{self, Read, Write};
use std::sync::{Arc, OnceLock};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use ureq::unversioned::transport::time::{Duration, Instant};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, LazyBuffers, NextTimeout, Transport, TransportAdapter,
};

use crate::check::{EndsBy, Unchecked};

/// Puts TLS on a connection to an `https` address, and leaves any other as it is.
#[derive(Debug, Default)]
pub struct Handshake(OnceLock<Arc<ClientConfig>>);

impl Handshake {
    /// Connects with `config` rather than with the platform's verifier.
    pub fn with(config: ClientConfig) -> Handshake {
        Handshake(OnceLock::from(Arc::new(config)))
    }

    fn config(&self) -> Result<Arc<ClientConfig>, rustls::Error> {
        if let Some(config) = self.0.get() {
            return Ok(Arc::clone(config));
        }
        let config = Arc::new(crate::client_config(&[], crate::CHECK_LIMIT)?);
        Ok(Arc::clone(self.0.get_or_init(|| config)))
    }
}

impl<In: Transport> Connector<In> for Handshake {
    type Out = Box<dyn Transport>;

    fn connect(
        &self,
        details: &ConnectionDetails,
        chained: Option<In>,
    ) -> Result<Option<Box<dyn Transport>>, ureq::Error> {
        let Some(transport) = chained else {
            return Ok(None);
        };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Box::new(transport)));
        }
        let host = details.uri.host().unwrap_or_default();
        let host = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        let name = ServerName::try_from(host.to_string())
            .map_err(|_| ureq::Error::Tls("the server's address is not a host name"))?;
        let mut connection = ClientConnection::new(self.config()?, name)?;
        let mut socket = TransportAdapter::new(transport.boxed(), details.current_time.clone());
        let timeout = remaining(details.timeout, details.now, (details.current_time)());
        socket.set_timeout(timeout);
        {
            let _ends = EndsBy::hold(match timeout.after {
                Duration::Exact(left) => Some(std::time::Instant::now() + left),
                Duration::NotHappening => None,
            });
            connection.complete_io(&mut socket).map_err(failed)?;
        }
        Ok(Some(Box::new(Tls {
            buffers: LazyBuffers::new(
                details.config.input_buffer_size(),
                details.config.output_buffer_size(),
            ),
            stream: StreamOwned::new(connection, socket),
        })))
    }
}

fn failed(error: io::Error) -> ureq::Error {
    let unchecked = error
        .get_ref()
        .and_then(|error| match error.downcast_ref::<rustls::Error>() {
            Some(rustls::Error::Other(other)) => other.0.downcast_ref::<Unchecked>(),
            _ => None,
        });
    match unchecked {
        Some(unchecked) => io::Error::new(io::ErrorKind::TimedOut, unchecked.clone()).into(),
        None => error.into(),
    }
}

fn remaining(mut timeout: NextTimeout, started: Instant, now: Instant) -> NextTimeout {
    if let (Duration::Exact(limit), Instant::Exact(started), Instant::Exact(now)) =
        (timeout.after, started, now)
    {
        timeout.after =
            Duration::Exact(limit.saturating_sub(now.saturating_duration_since(started)));
    }
    timeout
}

struct Tls {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl std::fmt::Debug for Tls {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tls").finish_non_exhaustive()
    }
}

impl Transport for Tls {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let output = &self.buffers.output()[..amount];
        self.stream.write_all(output)?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.stream.get_mut().set_timeout(timeout);
        let input = self.buffers.input_append_buf();
        let amount = self.stream.read(input)?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}
