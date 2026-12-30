//! Keep a single HTTP exchange. On Windows a socket shutdown can send FIN
//! without waking an already blocked receive until the peer also closes.
//! Bound waits below TLS, so no HTTP request, record or write is replayed.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use ureq::{
    Agent, Error,
    config::Config,
    unversioned::{
        resolver::DefaultResolver,
        transport::{
            Buffers, ConnectionDetails, Connector, NextTimeout, RustlsConnector, TcpConnector,
            Transport,
        },
    },
};

pub(super) fn client(config: Config, stop: Arc<AtomicBool>) -> Agent {
    let connector = Interruptible(stop).chain(RustlsConnector::default());
    Agent::with_parts(config, connector, DefaultResolver::default())
}

#[derive(Debug)]
struct Interruptible(Arc<AtomicBool>);
#[derive(Debug)]
struct Socket<T> {
    inner: T,
    stop: Arc<AtomicBool>,
}
fn check(flag: &AtomicBool) -> Result<(), Error> {
    if flag.load(Ordering::Acquire) {
        return Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted).into());
    }
    Ok(())
}
impl Connector<()> for Interruptible {
    type Out = Socket<<TcpConnector as Connector<()>>::Out>;
    fn connect(
        &self,
        details: &ConnectionDetails<'_>,
        chained: Option<()>,
    ) -> Result<Option<Self::Out>, Error> {
        check(&self.0)?;
        let socket = TcpConnector::default().connect(details, chained)?;
        check(&self.0)?;
        Ok(socket.map(|inner| Socket {
            inner,
            stop: self.0.clone(),
        }))
    }
}
impl<T: Transport> Transport for Socket<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.inner.buffers()
    }
    fn is_open(&mut self) -> bool {
        !self.stop.load(Ordering::Acquire) && self.inner.is_open()
    }
    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), Error> {
        check(&self.stop)?;
        self.inner.transmit_output(amount, timeout)
    }
    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, Error> {
        let start = Instant::now();
        let budget = timeout.for_read();
        loop {
            check(&self.stop)?;
            let left = budget.after.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(Error::Timeout(budget.reason));
            }
            let mut slice = budget;
            slice.after = left.min(Duration::from_millis(225)).into();
            match self.inner.await_input(slice) {
                Err(Error::Timeout(_)) => continue,
                result => return result,
            }
        }
    }
}
