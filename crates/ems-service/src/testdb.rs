//! A real PostgreSQL for a test.
//!
//! The fleet daemons deploy on PostgreSQL, so their SQL is tested against it and
//! not against another engine.
//!
//! One container serves the whole run, started by the first test that asks. Each
//! fixture creates its own database, named by **process id** and a counter,
//! because nextest runs every test in its own process against the same server.
//!
//! Every test process holds a connection to a Ryuk reaper, testcontainers' own,
//! which removes the labelled server ten seconds after the last process has gone,
//! a killed run included. A `static` handle that stops the container on `Drop`
//! would not work: statics are not dropped.
//!
//! `EMS_TEST_POSTGRES` points at a server that is already running, as in CI.
//! There is no way to skip: a test that cannot reach a database fails.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use crate::db::{Db, DbSettings, Migration};

/// The server every fixture in this process shares, as a `postgres://` base.
///
/// A `Result` rather than a panic inside the initialiser, so a broken
/// environment is diagnosed **once**: `OnceCell` does not remember a panicking
/// init, so every test in the binary would otherwise pay the readiness timeout
/// again — four failing tests, four minutes, and the same message four times.
static SERVER: OnceCell<Result<String, String>> = OnceCell::const_new();

/// Counts fixtures within one test binary. Not enough on its own — see
/// [`fresh_name`].
static NEXT: AtomicU32 = AtomicU32::new(1);

/// The one container a run shares across its test processes.
const CONTAINER: &str = "hems-test-postgres";

/// The label the reaper removes by.
const LABEL: &str = "org.ems.testdb=hems-test-postgres";

/// The reaper, and the image testcontainers itself runs (emstest's peers too).
const REAPER: &str = "hems-test-ryuk";
const REAPER_IMAGE: &str = "testcontainers/ryuk:0.8.1";
const REAPER_PORT: u16 = 55_433;

/// This process's connection to the reaper: held until the process exits,
/// which is what closes it.
static REAPER_LINK: OnceLock<TcpStream> = OnceLock::new();

/// The port it publishes on the host.
///
/// Deliberately **not** 5432: a developer with their own PostgreSQL should not
/// have to stop it to run this suite, and a fixed port keeps the connection
/// string guessable for `psql`.
const PORT: u16 = 55_432;

/// Pinned rather than `latest`: a suite whose database version moves under it is
/// a suite that can fail on a Tuesday for a reason nobody changed.
const IMAGE: &str = "postgres:18-alpine";

/// How much `/dev/shm` the server gets.
///
/// Docker's default is 64 MB and PostgreSQL puts its parallel workers' shared
/// memory there, so the default is enough for a fresh server and runs out on one
/// that has been up for a day. 256 MB is what the official image's own
/// documentation suggests for anything but a toy.
const SHM_SIZE: &str = "256m";

/// How long to wait for a freshly started server to accept connections.
const READY_TIMEOUT: Duration = Duration::from_secs(60);

/// A PostgreSQL database a test owns outright.
pub struct Postgres {
    /// The pool, ready to use.
    pub db: Db,
    /// Which database on the shared server, for a message.
    pub name: String,
}

impl Postgres {
    /// A fresh database with `migrations` applied.
    ///
    /// # Panics
    /// When no server can be reached — with a message naming both ways to give
    /// it one. A skip would be worse: a test that passes without having run its
    /// queries reports green for code nobody exercised.
    pub async fn start(migrations: &[Migration]) -> Self {
        Self::start_with(migrations, 4).await
    }

    /// The same, with a pool of a stated size.
    ///
    /// For a test whose subject *is* contention: the pool is where a
    /// PostgreSQL-backed service queues, so a test about what happens under load
    /// has to be able to say how many connections there are.
    ///
    /// # Panics
    /// As [`Postgres::start`].
    pub async fn start_with(migrations: &[Migration], pool_size: usize) -> Self {
        let fixture = Self::empty_with(pool_size).await;
        crate::db::migrate(&fixture.db, migrations)
            .await
            .expect("the schema applies to an empty database");
        fixture
    }

    /// A fresh database with nothing on it, for a test about migrating.
    ///
    /// # Panics
    /// As [`Postgres::start`].
    pub async fn empty() -> Self {
        Self::empty_with(4).await
    }

    /// The same, with a pool of a stated size.
    ///
    /// # Panics
    /// As [`Postgres::start`].
    pub async fn empty_with(pool_size: usize) -> Self {
        let base = match SERVER.get_or_init(server).await {
            Ok(base) => base,
            Err(why) => panic!("{why}"),
        };
        let name = fresh_name();

        let admin = connect_to(&format!("{base}/postgres"), 2).await;
        {
            let client = admin.get().await.expect("the server accepts a connection");
            // Dropped first, because a shared server outlives the suite: a
            // process id is unique among live processes and not across runs, so
            // a leftover from a crashed one would otherwise collide. `FORCE`
            // because that leftover may still have a connection on it.
            //
            // The name is built from a pid and a counter, so it carries no input
            // — but it is still an identifier being interpolated, and
            // `CREATE DATABASE` takes no parameter, so both are quoted.
            client
                .batch_execute(&format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)"))
                .await
                .expect("a stale database can be dropped");
            client
                .batch_execute(&format!("CREATE DATABASE \"{name}\""))
                .await
                .expect("a database can be created");
        }
        // Closed before the fixture is handed over: a pool held open on
        // `postgres` for the length of a test binary is a connection per fixture
        // against a server's own `max_connections`.
        admin.close();

        let db = connect_to(&format!("{base}/{name}"), pool_size).await;
        Self { db, name }
    }
}

/// A database name no other fixture can be using.
///
/// The counter alone is not enough and the way it failed is worth keeping. With
/// a server per test *binary* it was safe, because each binary had one to
/// itself. Against a **shared** server — which is what this is, and what
/// `EMS_TEST_POSTGRES` gives in CI — `cargo test` runs the binaries in parallel
/// and every one of them asked for `hems_test_1`. The process id is what makes
/// the name unique across binaries; the counter is what makes it unique within
/// one.
fn fresh_name() -> String {
    format!(
        "hems_test_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

async fn connect_to(url: &str, pool_size: usize) -> Db {
    let settings = DbSettings {
        url: crate::Secret::literal(url.to_owned()),
        // Loopback. The warning this prints is the point: nothing that crosses a
        // network should be here.
        tls: false,
        // Small by default: a test binary runs several fixtures at once against
        // a server whose own `max_connections` is a hundred.
        pool_size,
        // Long enough that a laptop under a full `cargo test` fails on the
        // assertion rather than on the pool.
        acquire_timeout_s: 30,
        ..DbSettings::default()
    };
    crate::db::connect(&settings, "hems-test")
        .await
        .expect("the test database accepts connections")
}

/// The server this run will use, as a `postgres://…` base with no database on
/// it.
async fn server() -> Result<String, String> {
    if let Ok(url) = std::env::var("EMS_TEST_POSTGRES") {
        // Given as a full URL with a database on it, or as a base. Taking
        // everything before the last `/` after the host is what a base *is*;
        // trimming a trailing segment blindly would guess.
        let base = url.trim_end_matches('/');
        let cut = base.rfind('/').filter(|c| *c > "postgres://".len());
        return Ok(cut.map_or_else(|| base.to_owned(), |c| base[..c].to_owned()));
    }

    let base = format!("postgres://postgres:postgres@127.0.0.1:{PORT}");
    hold_reaper()?;
    ensure_container()?;
    wait_until_ready(&base).await?;
    Ok(base)
}

/// Connect this process to the reaper, starting it when there is none.
///
/// Connected **before** the server is looked at: the reaper removes nothing
/// while any process holds a connection, so a server found running stays.
fn hold_reaper() -> Result<(), String> {
    if REAPER_LINK.get().is_some() {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut last = String::new();
    while Instant::now() < deadline {
        match link_to_reaper() {
            Ok(link) => {
                let _ = REAPER_LINK.set(link);
                return Ok(());
            }
            Err(why) => last = why,
        }
        // Absent, or exiting after its last prune: start one. A name already
        // taken is another process doing the same.
        let socket = std::env::var("TESTCONTAINERS_DOCKER_SOCKET_OVERRIDE")
            .unwrap_or_else(|_| "/var/run/docker.sock".to_owned());
        let started = docker(&[
            "run",
            "--rm",
            "-d",
            "--name",
            REAPER,
            "-v",
            &format!("{socket}:/var/run/docker.sock"),
            "-e",
            "RYUK_RECONNECTION_TIMEOUT=10s",
            "-p",
            &format!("127.0.0.1:{REAPER_PORT}:8080"),
            REAPER_IMAGE,
        ])?;
        if !started.status.success() && !taken(&started.stderr) {
            return Err(cannot_start("the reaper", &started.stderr));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "no reaper answered on port {REAPER_PORT}: {last}\n`just db-stop` \
         removes a stale one, or set EMS_TEST_POSTGRES to a server this suite \
         may create databases on."
    ))
}

/// One connection, registered for the server's label and acknowledged.
fn link_to_reaper() -> Result<TcpStream, String> {
    let mut link = TcpStream::connect(("127.0.0.1", REAPER_PORT)).map_err(|e| e.to_string())?;
    link.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    link.write_all(format!("label={LABEL}\n").as_bytes())
        .map_err(|e| e.to_string())?;
    let mut ack = String::new();
    BufReader::new(&link)
        .read_line(&mut ack)
        .map_err(|e| e.to_string())?;
    if ack.trim() != "ACK" {
        return Err(format!("the reaper said {ack:?}"));
    }
    Ok(link)
}

/// Start the shared server, or use the one that is already there.
///
/// Several test processes reach this at once, and a server may be on its way
/// in or out, so this loops on what Docker says: running is done, stopped or
/// `dead` is removed, absent is started, and a name another process just took
/// is waited for.
fn ensure_container() -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let status = docker(&["inspect", "-f", "{{.State.Status}}", CONTAINER])?;
        let status = String::from_utf8_lossy(&status.stdout).trim().to_owned();
        match status.as_str() {
            "running" => return Ok(()),
            // Another process's start, still on its way.
            "created" | "restarting" | "removing" => {}
            // A `dead` container publishes no ports and attaching to it is
            // how the suite once failed with `PortNotExposed`.
            "exited" | "dead" => {
                let _ = docker(&["rm", "-f", CONTAINER]);
            }
            _ => {
                let started = docker(&[
                    "run",
                    "--rm",
                    "-d",
                    "--name",
                    CONTAINER,
                    "--label",
                    LABEL,
                    // Docker's 64 MB of `/dev/shm` runs out under PostgreSQL's
                    // parallel workers as `SqlState(53100)`, "No space left on
                    // device", on a host with plenty: it is not the disk.
                    "--shm-size",
                    SHM_SIZE,
                    "-p",
                    &format!("127.0.0.1:{PORT}:5432"),
                    "-e",
                    "POSTGRES_USER=postgres",
                    "-e",
                    "POSTGRES_PASSWORD=postgres",
                    IMAGE,
                ])?;
                if started.status.success() {
                    return Ok(());
                }
                if !taken(&started.stderr) {
                    return Err(cannot_start("the test PostgreSQL", &started.stderr));
                }
            }
        }
        if Instant::now() >= deadline {
            // A name held by a container that never runs and cannot be
            // removed: Docker's metadata store has gone read-only, most often
            // on a full VM disk.
            return Err(format!(
                "`{CONTAINER}` stayed `{status}` for a minute. Docker itself is \
                 wedged, most often by a full VM disk: free it (`docker system \
                 prune`, or reset the runtime), or set EMS_TEST_POSTGRES to a \
                 server this suite may create databases on."
            ));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// `docker` with these arguments, or why it could not be run at all.
fn docker(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("docker").args(args).output().map_err(|e| {
        format!(
            "`docker` could not be run ({e}). The fleet daemons deploy on \
             PostgreSQL and their queries are tested against it, so this suite \
             needs either a container runtime (Docker, Podman or Colima) on the \
             PATH, or EMS_TEST_POSTGRES pointing at a server it may create \
             databases on"
        )
    })
}

/// Another process took the name first.
fn taken(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr).contains("already in use")
}

/// What the runtime said, carried through: "no space left on device" or
/// "Cannot connect to the Docker daemon" is the whole diagnosis.
fn cannot_start(what: &str, stderr: &[u8]) -> String {
    format!(
        "{what} could not be started: {}\nEither free the container runtime, or \
         set EMS_TEST_POSTGRES to a server this suite may create databases on.",
        String::from_utf8_lossy(stderr).trim()
    )
}

/// Wait until the server actually answers, or say what to do about it.
async fn wait_until_ready(base: &str) -> Result<(), String> {
    let settings = DbSettings {
        url: crate::Secret::literal(format!("{base}/postgres")),
        tls: false,
        pool_size: 1,
        acquire_timeout_s: 2,
        ..DbSettings::default()
    };
    let deadline = Instant::now() + READY_TIMEOUT;
    let mut last = String::new();
    while Instant::now() < deadline {
        match crate::db::connect(&settings, "hems-test").await {
            Ok(pool) => {
                pool.close();
                return Ok(());
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(format!(
        "the test PostgreSQL on port {PORT} did not accept a connection within \
         {}s: {last}\nRun `just db-stop` to remove a stale container, or set \
         EMS_TEST_POSTGRES to a server this suite may create databases on.",
        READY_TIMEOUT.as_secs()
    ))
}
