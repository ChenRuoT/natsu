//! The HTTP client of one provider. Connections are kept only to serve a burst
//! of requests, such as one refresh: a connection that sat idle, above all
//! while the computer slept, may be dead without either side having said so.
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};

/// Covers a whole read, its retry included.
const TIMEOUT: Duration = Duration::from_secs(20);
/// Shorter than the idle limits servers and routers commonly use.
const MAX_IDLE: Duration = Duration::from_secs(10);

pub(super) struct Client {
    redirects: u32,
    timeout: Duration,
    max_idle: Duration,
    pool: Mutex<Option<Pool>>,
}

struct Pool {
    agent: ureq::Agent,
    account: [u8; 32],
    used: Used,
}

pub(super) enum Body<'a> {
    Empty,
    Json(&'a str),
    Form(&'a [(&'a str, &'a str)]),
}

/// The monotonic clock stops during sleep on some systems and the wall clock
/// can be set back, so a pool is recent only when both say so.
struct Used(Instant, SystemTime);

impl Used {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }

    fn within(&self, limit: Duration) -> bool {
        self.0.elapsed() <= limit && self.1.elapsed().is_ok_and(|idle| idle <= limit)
    }
}

impl Client {
    /// `redirects` is how many ureq may follow; it never forwards the
    /// `Authorization` header to the next address.
    pub(super) const fn new(redirects: u32) -> Self {
        Self {
            redirects,
            timeout: TIMEOUT,
            max_idle: MAX_IDLE,
            pool: Mutex::new(None),
        }
    }

    /// Send a request that changes nothing on the server. It may reuse a
    /// connection, and is sent once more on a new one if that turns out dead.
    /// `account` is the address and the credentials the request carries.
    #[allow(clippy::result_large_err)]
    pub(super) fn read(
        &self,
        account: &[&str],
        body: Body,
        request: impl Fn(&ureq::Agent) -> ureq::Request,
    ) -> Result<ureq::Response, ureq::Error> {
        let started = Instant::now();
        let account = digest(account);
        let (agent, reused) = self.pooled(account);
        let result = send(request(&agent), &body);
        if !matches!(&result, Err(ureq::Error::Transport(_))) {
            self.keep(account);
            return result;
        }
        // Whatever else the pool holds is as old as what just failed.
        *self.lock() = None;
        let left = self.timeout.saturating_sub(started.elapsed());
        if reused && !left.is_zero() && lost_connection(&result) {
            return send(request(&self.agent(left)), &body);
        }
        result
    }

    /// Send a request that changes something. It gets a connection of its own
    /// and is never repeated, by this client or by ureq, which resends some
    /// requests when a reused connection fails.
    #[allow(clippy::result_large_err)]
    pub(super) fn write(
        &self,
        body: Body,
        request: impl FnOnce(&ureq::Agent) -> ureq::Request,
    ) -> Result<ureq::Response, ureq::Error> {
        send(request(&self.agent(self.timeout)), &body)
    }

    fn agent(&self, timeout: Duration) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(timeout)
            .redirects(self.redirects)
            .max_idle_connections_per_host(super::MAX_CONCURRENT_REQUESTS)
            .build()
    }

    /// The agent to use, and whether it may hold a connection already.
    fn pooled(&self, account: [u8; 32]) -> (ureq::Agent, bool) {
        let mut pool = self.lock();
        if let Some(pool) = pool
            .as_mut()
            .filter(|pool| pool.account == account && pool.used.within(self.max_idle))
        {
            pool.used = Used::now();
            return (pool.agent.clone(), true);
        }
        let agent = self.agent(self.timeout);
        *pool = Some(Pool {
            agent: agent.clone(),
            account,
            used: Used::now(),
        });
        (agent, false)
    }

    /// Count the idle time from the reply, unless the pool is too old by now:
    /// the computer may have slept during the request.
    fn keep(&self, account: [u8; 32]) {
        if let Some(pool) = self
            .lock()
            .as_mut()
            .filter(|pool| pool.account == account && pool.used.within(self.max_idle))
        {
            pool.used = Used::now();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Pool>> {
        self.pool.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[allow(clippy::result_large_err)]
fn send(request: ureq::Request, body: &Body) -> Result<ureq::Response, ureq::Error> {
    match body {
        Body::Empty => request.call(),
        Body::Json(text) => request
            .set("Content-Type", "application/json")
            .send_string(text),
        Body::Form(fields) => request.send_form(fields),
    }
}

fn digest(account: &[&str]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in account {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part);
    }
    hash.finalize().into()
}

/// The request broke off, as opposed to never reaching the server at all or
/// using up its time.
#[allow(clippy::result_large_err)]
fn lost_connection(result: &Result<ureq::Response, ureq::Error>) -> bool {
    use ureq::ErrorKind::{BadHeader, BadStatus, Io};
    let Err(ureq::Error::Transport(error)) = result else {
        return false;
    };
    let timed_out = std::error::Error::source(error)
        .and_then(|source| source.downcast_ref::<std::io::Error>())
        .is_some_and(|source| source.kind() == std::io::ErrorKind::TimedOut);
    !timed_out && matches!(error.kind(), Io | BadStatus | BadHeader)
}

/// A loopback HTTP server for the providers' tests.
#[cfg(test)]
pub(super) mod testing {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// Tests that go through a provider's own client take turns: they share it
    /// when they run in one process.
    pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static TURN: Mutex<()> = Mutex::new(());
        TURN.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) enum Reply {
        Json(&'static str),
        Redirect(String),
        /// Custom HTTP status line, extra headers, and raw body bytes.
        Raw {
            status: String,
            headers: Vec<(String, String)>,
            body: Vec<u8>,
        },
        /// Close the connection without an answer.
        Close,
        /// Never answer.
        Hang,
    }

    #[derive(Clone, Debug)]
    pub(crate) struct Seen {
        /// Which connection carried it, counted from 0.
        pub connection: usize,
        /// Which request on that connection it was, counted from 0.
        pub turn: usize,
        /// Method and path.
        pub line: String,
        /// The header lines in lower case, except their values.
        pub headers: Vec<(String, String)>,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(known, _)| known == name)
                .map(|(_, value)| value.as_str())
        }
    }

    pub(crate) struct Server {
        pub url: String,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    impl Server {
        pub fn start(reply: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let seen = Arc::new(Mutex::new(Vec::new()));
            let (log, reply) = (seen.clone(), Arc::new(reply));
            std::thread::spawn(move || {
                for (connection, stream) in listener.incoming().enumerate() {
                    let (log, reply) = (log.clone(), reply.clone());
                    std::thread::spawn(move || {
                        serve(stream.unwrap(), connection, &log, reply.as_ref())
                    });
                }
            });
            Self { url, seen }
        }

        pub fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
    }

    fn serve(
        stream: TcpStream,
        connection: usize,
        log: &Mutex<Vec<Seen>>,
        reply: &(impl Fn(&Seen) -> Reply + ?Sized),
    ) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut stream = stream;
        for turn in 0.. {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let mut headers = Vec::new();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap_or(0) == 0 {
                    return;
                }
                let Some((name, value)) = header.trim_end().split_once(':') else {
                    break;
                };
                headers.push((name.to_ascii_lowercase(), value.trim().to_string()));
            }
            let seen = Seen {
                connection,
                turn,
                line: line.trim_end().trim_end_matches(" HTTP/1.1").to_string(),
                headers,
            };
            let length = seen
                .header("content-length")
                .and_then(|length| length.parse().ok())
                .unwrap_or(0);
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            log.lock().unwrap().push(seen.clone());
            let (head, body) = match reply(&seen) {
                Reply::Json(body) => ("200 OK".to_string(), body.as_bytes().to_vec()),
                Reply::Redirect(to) => (format!("302 Found\r\nLocation: {to}"), Vec::new()),
                Reply::Raw {
                    status,
                    headers,
                    body,
                } => {
                    let mut head = status;
                    for (name, value) in headers {
                        head.push_str(&format!("\r\n{name}: {value}"));
                    }
                    (head, body)
                }
                Reply::Close => return,
                Reply::Hang => {
                    std::thread::sleep(Duration::from_secs(30));
                    return;
                }
            };
            let mut response =
                format!("HTTP/1.1 {head}\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
            response.extend_from_slice(&body);
            if stream.write_all(&response).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{Reply, Server};
    use super::*;

    fn get(client: &Client, server: &Server, token: &str) -> Result<String, String> {
        client
            .read(&[&server.url, token], Body::Empty, |agent| {
                agent.get(&format!("{}/items", server.url))
            })
            .map_err(|error| error.to_string())?
            .into_string()
            .map_err(|error| error.to_string())
    }

    fn connections(server: &Server) -> Vec<usize> {
        server.seen().iter().map(|seen| seen.connection).collect()
    }

    #[test]
    fn a_burst_of_reads_shares_a_connection_until_it_has_been_idle() {
        let server = Server::start(|_| Reply::Json("{}"));
        let mut client = Client::new(0);
        for _ in 0..3 {
            get(&client, &server, "token").unwrap();
        }
        assert_eq!(connections(&server), [0, 0, 0]);
        client.max_idle = Duration::from_millis(30);
        std::thread::sleep(Duration::from_millis(60));
        get(&client, &server, "token").unwrap();
        assert_eq!(connections(&server), [0, 0, 0, 1]);
    }

    #[test]
    fn a_clock_that_kept_running_while_the_computer_slept_ends_the_reuse() {
        let used = Used(
            Instant::now(),
            SystemTime::now() - MAX_IDLE - Duration::from_secs(1),
        );
        assert!(!used.within(MAX_IDLE));
        // Set back: the idle time is unknown.
        let used = Used(
            Instant::now(),
            SystemTime::now() + Duration::from_secs(3600),
        );
        assert!(!used.within(MAX_IDLE));
        assert!(Used::now().within(MAX_IDLE));
    }

    #[test]
    fn another_account_never_gets_the_connection_of_the_last_one() {
        let server = Server::start(|_| Reply::Json("{}"));
        let client = Client::new(0);
        get(&client, &server, "first").unwrap();
        get(&client, &server, "second").unwrap();
        get(&client, &server, "second").unwrap();
        assert_eq!(connections(&server), [0, 1, 1]);
    }

    #[test]
    fn a_read_on_a_dead_connection_is_repeated_once_on_a_new_one() {
        // Each connection answers once and then drops the next request.
        let server = Server::start(|seen| match seen.turn {
            0 => Reply::Json("{}"),
            _ => Reply::Close,
        });
        let client = Client::new(0);
        get(&client, &server, "token").unwrap();
        get(&client, &server, "token").unwrap();
        assert_eq!(connections(&server), [0, 0, 1]);
    }

    #[test]
    fn a_read_that_fails_on_a_new_connection_is_not_repeated() {
        let server = Server::start(|_| Reply::Close);
        let client = Client::new(0);
        assert!(get(&client, &server, "token").is_err());
        assert_eq!(connections(&server), [0]);
    }

    #[test]
    fn a_connection_that_stopped_answering_costs_one_timeout_not_two() {
        let server = Server::start(|seen| match (seen.connection, seen.turn) {
            (0, 1) => Reply::Hang,
            _ => Reply::Json("{}"),
        });
        let mut client = Client::new(0);
        client.timeout = Duration::from_millis(600);
        get(&client, &server, "token").unwrap();
        let started = Instant::now();
        assert!(get(&client, &server, "token").is_err());
        assert!(started.elapsed() < Duration::from_millis(1100));
        // The next refresh does not meet the same connection again.
        get(&client, &server, "token").unwrap();
        assert_eq!(connections(&server), [0, 0, 1]);
    }

    #[test]
    fn a_write_gets_its_own_connection_and_is_sent_once() {
        let server = Server::start(|seen| match seen.line.as_str() {
            "POST /comment" => Reply::Close,
            _ => Reply::Json("{}"),
        });
        let client = Client::new(0);
        get(&client, &server, "token").unwrap();
        let result = client.write(Body::Json("{}"), |agent| {
            agent.post(&format!("{}/comment", server.url))
        });
        assert!(result.is_err());
        let seen = server.seen();
        assert_eq!(connections(&server), [0, 1]);
        assert_eq!(seen[1].line, "POST /comment");
    }

    #[test]
    fn concurrent_waves_reuse_up_to_max_concurrent_connections_per_host() {
        let server = Server::start(|_| {
            std::thread::sleep(Duration::from_millis(20));
            Reply::Json("{}")
        });
        let client = Client::new(0);
        // Run 3 waves of MAX_CONCURRENT_REQUESTS concurrent reads.
        for _ in 0..3 {
            let results = crate::inbox::map_bounded(
                (0..crate::inbox::MAX_CONCURRENT_REQUESTS).collect(),
                crate::inbox::MAX_CONCURRENT_REQUESTS,
                |_| get(&client, &server, "token"),
            );
            assert!(results.iter().all(Result::is_ok));
        }
        let seen = server.seen();
        assert_eq!(seen.len(), 3 * crate::inbox::MAX_CONCURRENT_REQUESTS);
        let distinct_connections: std::collections::HashSet<usize> =
            seen.iter().map(|entry| entry.connection).collect();
        assert!(
            distinct_connections.len() <= crate::inbox::MAX_CONCURRENT_REQUESTS,
            "expected at most {} keep-alive connections across waves, got {}",
            crate::inbox::MAX_CONCURRENT_REQUESTS,
            distinct_connections.len()
        );
        assert!(
            seen.iter().any(|entry| entry.turn >= 2),
            "expected keep-alive connections to be reused across waves"
        );
    }
}
