use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use marfa_core::http::{Http, direct_when_local};
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport,
};

use super::{ANSWER_BUDGET, Remote};
use crate::error::CliError;

/// Says whether any of the request was handed to a connection already made, TLS handshake included.
#[derive(Debug, Default, Clone)]
pub struct Sent(Arc<AtomicBool>);

impl Sent {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The way to a token endpoint for one renewal. One deadline bounds the whole of it, from the name's lookup to the answer's last byte, since a signal waits for it.
pub fn door(url: &str) -> Result<(Remote, Sent), CliError> {
    let sent = Sent::default();
    let config = direct_when_local(
        marfa_tls::agent_config()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_per_call(Some(ANSWER_BUDGET)),
        url,
    )
    .build();
    let marks = sent.clone();
    let http = Http::with_connector(url, "", config, move || {
        DefaultConnector::default().chain(marks.clone())
    })?;
    let mut remote = Remote::public_at(url)?;
    remote.http = http;
    Ok((remote, sent))
}

impl<T: Transport> Connector<T> for Sent {
    type Out = Marked<T>;

    fn connect(
        &self,
        _: &ConnectionDetails,
        transport: Option<T>,
    ) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(transport.map(|transport| Marked {
            transport,
            sent: self.clone(),
        }))
    }
}

#[derive(Debug)]
pub struct Marked<T> {
    transport: T,
    sent: Sent,
}

impl<T: Transport> Transport for Marked<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.transport.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.sent.0.store(true, Ordering::Relaxed);
        self.transport.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        self.transport.await_input(timeout)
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
    use super::*;
    use crate::door::{Answer, Door};
    use crate::remote::request::Request;

    #[test]
    fn a_request_counts_as_sent_only_once_the_tls_handshake_is_done() {
        let post = || Request::post(&[]).public().reading();
        let plain = Door::open(vec![Answer::hung_up()]);
        let (remote, sent) = door(&plain.url).unwrap();
        assert!(remote.json(&post()).is_err());
        assert!(sent.get());

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", listener.local_addr().unwrap());
        let hung_up = std::thread::spawn(move || drop(listener.accept().unwrap()));
        let (remote, sent) = door(&url).unwrap();
        assert!(remote.json(&post()).is_err());
        assert!(!sent.get());
        hung_up.join().unwrap();
    }
}
