//! Art-Net to DMX512 bridge for FT4232H interfaces.

mod artnet;
mod config;
mod dmx;
mod error;
#[cfg(feature = "ftdi")]
mod ftdi;
mod stats;

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::{Parser, ValueEnum};
use socket2::{Domain, Protocol, Socket, Type};

use crate::artnet::{NodeIdentity, Packet, POLL_REPLY_LEN};
use crate::config::{Config, MAX_OUTPUTS};
use crate::dmx::{DmxBackend, OutputConfig, OutputTable};
use crate::error::{Error, Result};
use crate::stats::Stats;

const SHORT_NAME: &str = "artnet2dmx";
const RECV_TIMEOUT: Duration = Duration::from_millis(500);
/// Upper bound on how long shutdown may take before the process is forced out.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

#[derive(Parser)]
#[command(
    name = "artnet2dmx",
    version,
    about = "Art-Net to DMX512 bridge for FTDI FT4232H interfaces"
)]
struct Cli {
    /// FT4232H to drive: serial number or zero-based index. Defaults to the first one found.
    #[arg(short, long, value_name = "DEVICE")]
    output: Option<String>,

    /// YAML configuration file. Without one, universe 0 is mapped to port A.
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Interface name or IPv4 address to bind the Art-Net socket to.
    #[arg(short, long, value_name = "INTERFACE_OR_IP")]
    bind: Option<String>,

    #[arg(long, value_enum, default_value_t = LogLevel::Info)]
    log_level: LogLevel,
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum)]
enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl From<LogLevel> for log::LevelFilter {
    fn from(level: LogLevel) -> Self {
        match level {
            LogLevel::Error => log::LevelFilter::Error,
            LogLevel::Warn => log::LevelFilter::Warn,
            LogLevel::Info => log::LevelFilter::Info,
            LogLevel::Debug => log::LevelFilter::Debug,
            LogLevel::Trace => log::LevelFilter::Trace,
        }
    }
}

fn main() {
    let cli = Cli::parse();
    env_logger::Builder::new()
        .filter_level(cli.log_level.into())
        .format_timestamp_secs()
        .init();

    if let Err(e) = run(cli) {
        log::error!("{}", e);
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let config = match &cli.config {
        Some(path) => Config::load(path)?,
        None => {
            let config = Config::default();
            config.validate()?;
            log::info!("no config file given, defaulting to universe 0 on port A");
            config
        }
    };

    // The CLI wins over the config file for the bind address.
    let bind_spec = cli.bind.as_deref().or(config.bind.as_deref());
    let (bind_ip, local_ip) = resolve_bind(bind_spec);
    let socket = open_socket(bind_ip)?;
    log::info!(
        "listening on {}:{}, advertising {}",
        bind_ip,
        artnet::ARTNET_PORT,
        local_ip
    );

    let epoch = Instant::now();
    let stats = Arc::new(Stats::default());
    let running = Arc::new(AtomicBool::new(true));

    // One shared state per mapped output, in config order.
    let outputs = Arc::new(OutputTable::from_mappings(&config.mappings));

    let backends = open_backends(cli.output.as_deref(), &outputs)?;

    let frame_time = Duration::from_micros(1_000_000 / config.refresh_hz as u64);
    let timeout = match config.frame_timeout_ms {
        0 => None,
        ms => Some(Duration::from_millis(ms)),
    };
    log::info!(
        "{} output(s) at {} Hz ({:.1} ms/frame), timeout {}",
        outputs.len(),
        config.refresh_hz,
        frame_time.as_secs_f64() * 1000.0,
        match timeout {
            None => "disabled".to_string(),
            Some(t) => format!("{} ms ({:?})", t.as_millis(), config.timeout_behavior),
        }
    );

    let mut workers = Vec::new();

    for (backend, output) in backends.into_iter().zip(outputs.iter()) {
        let channel = &output.channel;
        let output_config = OutputConfig {
            channel: *channel,
            frame_time,
            timeout,
            behavior: config.timeout_behavior,
        };
        let state = Arc::clone(&output.state);
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        workers.push(
            thread::Builder::new()
                .name(format!("dmx-{}", (b'A' + channel) as char))
                .spawn(move || {
                    dmx::run_output(state, backend, output_config, stats, running, epoch)
                })
                .map_err(|e| Error::Other(format!("cannot spawn DMX thread: {}", e)))?,
        );
    }

    let poll_reply = build_poll_reply(local_ip, &outputs);
    {
        let outputs = Arc::clone(&outputs);
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        workers.push(
            thread::Builder::new()
                .name("artnet-rx".into())
                .spawn(move || run_receiver(socket, outputs, poll_reply, stats, running, epoch))
                .map_err(|e| Error::Other(format!("cannot spawn receive thread: {}", e)))?,
        );
    }

    {
        let active = outputs.channels();
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        workers.push(
            thread::Builder::new()
                .name("stats".into())
                .spawn(move || run_stats(active, stats, running))
                .map_err(|e| Error::Other(format!("cannot spawn stats thread: {}", e)))?,
        );
    }

    wait_for_signal(&running)?;

    log::info!("shutting down");
    running.store(false, Ordering::Relaxed);

    // A wedged USB write must not keep the process alive indefinitely.
    let grace = thread::spawn(move || {
        thread::sleep(SHUTDOWN_GRACE);
        log::error!(
            "workers did not stop within {:?}, forcing exit",
            SHUTDOWN_GRACE
        );
        std::process::exit(1);
    });
    drop(grace);

    for worker in workers {
        let _ = worker.join();
    }
    log::info!("stopped");
    Ok(())
}

/// Blocks until SIGINT or SIGTERM arrives.
fn wait_for_signal(running: &Arc<AtomicBool>) -> Result<()> {
    let shutdown = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&shutdown))
            .map_err(|e| Error::Other(format!("cannot install signal handler: {}", e)))?;
    }
    while !shutdown.load(Ordering::Relaxed) && running.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Receives Art-Net packets and pushes them onto the mapped outputs.
///
/// Nothing in this loop allocates: the datagram is parsed in place out of a
/// reusable buffer and copied straight into the target output's frame.
fn run_receiver(
    socket: UdpSocket,
    outputs: Arc<OutputTable>,
    poll_reply: [u8; POLL_REPLY_LEN],
    stats: Arc<Stats>,
    running: Arc<AtomicBool>,
    epoch: Instant,
) {
    let mut buf = [0u8; artnet::MAX_PACKET_LEN];
    let broadcast = SocketAddr::from(SocketAddrV4::new(Ipv4Addr::BROADCAST, artnet::ARTNET_PORT));

    while running.load(Ordering::Relaxed) {
        let len = match socket.recv_from(&mut buf) {
            Ok((len, _)) => len,
            Err(e) => {
                match e.kind() {
                    // Expected: the read timeout is what lets us observe shutdown.
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {}
                    std::io::ErrorKind::Interrupted => {}
                    _ => {
                        log::error!("socket receive failed: {}", e);
                        thread::sleep(Duration::from_millis(100));
                    }
                }
                continue;
            }
        };

        match artnet::parse(&buf[..len]) {
            Some(Packet::Dmx {
                port_address,
                sequence,
                data,
            }) => {
                stats.note_dmx();
                if let Some(output) = outputs.find(port_address) {
                    if output.state.note_sequence(sequence) {
                        stats.note_out_of_order();
                    }
                    output
                        .state
                        .update(data, epoch.elapsed().as_micros() as u64);
                }
            }
            Some(Packet::Poll) => {
                stats.note_poll();
                if let Err(e) = socket.send_to(&poll_reply, broadcast) {
                    log::warn!("cannot send ArtPollReply: {}", e);
                }
            }
            Some(Packet::Ignored) => stats.note_ignored(),
            None => stats.note_malformed(),
        }
    }
}

fn run_stats(active: Vec<u8>, stats: Arc<Stats>, running: Arc<AtomicBool>) {
    let interval = Duration::from_secs(stats::REPORT_INTERVAL_SECS);
    let mut next = Instant::now() + interval;
    while running.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
        if Instant::now() >= next {
            stats.report(&active);
            next += interval;
        }
    }
}

fn build_poll_reply(local_ip: Ipv4Addr, outputs: &OutputTable) -> [u8; POLL_REPLY_LEN] {
    let mut port_addresses = [None; MAX_OUTPUTS];
    for output in outputs.iter() {
        if let Some(slot) = port_addresses.get_mut(output.channel as usize) {
            *slot = Some(output.universe);
        }
    }

    let long_name = format!("{} {}", SHORT_NAME, env!("CARGO_PKG_VERSION"));
    let node_report = format!("#0001 [0000] {} ready", SHORT_NAME);

    let mut reply = [0u8; POLL_REPLY_LEN];
    artnet::build_poll_reply(
        &mut reply,
        &NodeIdentity {
            ip: local_ip,
            // The MAC is advertised as zero: reading it needs a platform
            // specific lookup that no controller depends on.
            mac: [0; 6],
            short_name: SHORT_NAME,
            long_name: &long_name,
            node_report: &node_report,
            port_addresses,
        },
    );
    reply
}

fn open_socket(bind_ip: Ipv4Addr) -> Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(RECV_TIMEOUT))?;
    socket.bind(&SocketAddrV4::new(bind_ip, artnet::ARTNET_PORT).into())?;
    Ok(socket.into())
}

/// Returns the address to bind to and the address to advertise in ArtPollReply.
fn resolve_bind(spec: Option<&str>) -> (Ipv4Addr, Ipv4Addr) {
    let local_addresses = local_ipv4_addresses();

    if let Some(spec) = spec {
        if let Ok(ip) = spec.parse::<Ipv4Addr>() {
            return (ip, ip);
        }
        match if_addrs::get_if_addrs()
            .ok()
            .and_then(|interfaces| {
                interfaces
                    .into_iter()
                    .find(|i| i.name == spec && matches!(i.ip(), std::net::IpAddr::V4(_)))
            })
            .map(|i| i.ip())
        {
            Some(std::net::IpAddr::V4(ip)) => return (ip, ip),
            _ => log::warn!(
                "`{}` is neither an IPv4 address nor an interface with one; falling back to {}",
                spec,
                Ipv4Addr::UNSPECIFIED
            ),
        }
    }

    // Auto-detection: only unambiguous when exactly one candidate exists.
    match local_addresses.as_slice() {
        [only] => {
            log::info!("auto-detected local address {}", only);
            (*only, *only)
        }
        [] => {
            log::warn!(
                "no non-loopback IPv4 address found; binding to {}",
                Ipv4Addr::UNSPECIFIED
            );
            (Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED)
        }
        many => {
            log::warn!(
                "{} candidate addresses ({:?}); binding to {} and advertising {}",
                many.len(),
                many,
                Ipv4Addr::UNSPECIFIED,
                many[0]
            );
            (Ipv4Addr::UNSPECIFIED, many[0])
        }
    }
}

fn local_ipv4_addresses() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) => Some(ip),
            std::net::IpAddr::V6(_) => None,
        })
        .collect()
}

#[cfg(feature = "ftdi")]
fn open_backends(
    selector: Option<&str>,
    outputs: &OutputTable,
) -> Result<Vec<Box<dyn DmxBackend>>> {
    let device = ftdi::find_device(selector)?;
    log::info!("using FT4232H {} ({})", device.serial, device.description);

    let mut backends: Vec<Box<dyn DmxBackend>> = Vec::with_capacity(outputs.len());
    for output in outputs.iter() {
        backends.push(Box::new(ftdi::FtdiPort::open(
            &device.serial,
            output.channel,
        )?));
    }
    Ok(backends)
}

#[cfg(not(feature = "ftdi"))]
fn open_backends(
    _selector: Option<&str>,
    _outputs: &OutputTable,
) -> Result<Vec<Box<dyn DmxBackend>>> {
    Err(Error::Other(
        "this binary was built without the `ftdi` feature and cannot drive hardware".into(),
    ))
}
