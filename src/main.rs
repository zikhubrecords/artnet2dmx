//! Art-Net bridge for FT4232H DMX512 and Raspberry Pi nRF24L01+ outputs.

mod artnet;
mod config;
mod dmx;
mod error;
#[cfg(feature = "ftdi")]
mod ftdi;
#[cfg(all(feature = "rf", target_os = "linux"))]
mod rf;
mod stats;

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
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
    about = "Art-Net bridge for FTDI DMX512 and Raspberry Pi nRF24L01+ outputs"
)]
struct Cli {
    /// FT4232H to drive: serial number or zero-based index. Defaults to the first one found.
    #[arg(short, long, value_name = "DEVICE")]
    output: Option<String>,

    /// YAML configuration file. Without one, universe 0 is mapped to port A.
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Interface name or IPv4 address to bind the Art-Net socket to.
    /// Defaults to 0.0.0.0, the only binding that receives both unicast and
    /// broadcast Art-Net.
    #[arg(short, long, value_name = "INTERFACE_OR_IP")]
    bind: Option<String>,

    /// IPv4 address advertised in ArtPollReply. Defaults to the detected local one.
    #[arg(short, long, value_name = "IP")]
    advertise: Option<Ipv4Addr>,

    /// Host mask used to derive the directed broadcast ArtPollReply is sent to.
    #[arg(short, long, value_name = "MASK")]
    mask: Option<Ipv4Addr>,

    /// Seconds between statistics lines.
    #[arg(short, long, value_name = "SECONDS")]
    stats_interval: Option<u64>,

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
    #[cfg(not(all(feature = "rf", target_os = "linux")))]
    if config.rf.enabled {
        return Err(Error::Config(
            "`rf.enabled` requires a Raspberry Pi Linux build with Cargo feature `rf`".into(),
        ));
    }

    // The CLI wins over the config file for every address setting.
    let bind_ip = resolve_bind(cli.bind.as_deref().or(config.bind.as_deref()));
    let advertise_ip = resolve_advertise(cli.advertise.or(config.advertise));
    // The CLI bypasses the config file's own validation, so the merged values
    // are checked here rather than trusting whichever source they came from.
    let mask = cli.mask.unwrap_or(config.mask);
    config::validate_host_mask(mask)?;
    let reply_destination = directed_broadcast(advertise_ip, mask);

    let socket = open_socket(bind_ip)?;
    log::info!(
        "listening on {}:{}, advertising {}, ArtPollReply to {}",
        bind_ip,
        artnet::ARTNET_PORT,
        advertise_ip,
        reply_destination
    );
    let stats_interval_sec = cli.stats_interval.unwrap_or(config.stats_interval_sec);
    if stats_interval_sec == 0 {
        return Err(Error::Config(
            "`--stats-interval` must be greater than 0".into(),
        ));
    }
    let stats_interval = Duration::from_secs(stats_interval_sec);

    let epoch = Instant::now();
    let stats = Arc::new(Stats::default());
    let running = Arc::new(AtomicBool::new(true));
    let failed = Arc::new(AtomicBool::new(false));

    // One shared state per mapped output, in config order.
    let outputs = Arc::new(OutputTable::from_mappings(&config.mappings));

    let rf_outputs = Arc::new(OutputTable::from_mappings(if config.rf.enabled {
        &config.rf.mappings
    } else {
        &[]
    }));

    let backends = if outputs.len() == 0 {
        Vec::new()
    } else {
        open_backends(cli.output.as_deref(), &outputs)?
    };
    #[cfg(all(feature = "rf", target_os = "linux"))]
    let radio = config.rf.enabled.then(rf::Radio::open).transpose()?;

    let frame_time = Duration::from_micros(1_000_000 / config.refresh_hz as u64);
    let timeout = match config.frame_timeout_ms {
        0 => None,
        ms => Some(Duration::from_millis(ms)),
    };
    if !backends.is_empty() {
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
    }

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
        let failed = Arc::clone(&failed);
        workers.push(
            thread::Builder::new()
                .name(format!("dmx-{}", (b'A' + channel) as char))
                .spawn(move || {
                    dmx::run_output(state, backend, output_config, stats, running, failed, epoch)
                })
                .map_err(|e| Error::Other(format!("cannot spawn DMX thread: {}", e)))?,
        );
    }

    #[cfg(all(feature = "rf", target_os = "linux"))]
    if let Some(radio) = radio {
        let rf_outputs = Arc::clone(&rf_outputs);
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        let failed = Arc::clone(&failed);
        let timeout_ms = config.rf.timeout_ms;
        log::info!(
            "{} RF output(s) at 30 Hz, timeout {timeout_ms} ms",
            rf_outputs.len()
        );
        workers.push(
            thread::Builder::new()
                .name("rf-tx".into())
                .spawn(move || {
                    rf::run(
                        radio,
                        &rf_outputs,
                        timeout_ms,
                        &stats,
                        &running,
                        &failed,
                        epoch,
                    )
                })
                .map_err(|e| Error::Other(format!("cannot spawn RF thread: {e}")))?,
        );
    }

    let poll_replies = build_poll_replies(advertise_ip, &outputs, &rf_outputs);
    {
        let outputs = Arc::clone(&outputs);
        let rf_outputs = Arc::clone(&rf_outputs);
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        workers.push(
            thread::Builder::new()
                .name("artnet-rx".into())
                .spawn(move || {
                    run_receiver(
                        socket,
                        [&outputs, &rf_outputs],
                        &poll_replies,
                        SocketAddrV4::new(reply_destination, artnet::ARTNET_PORT),
                        &stats,
                        &running,
                        epoch,
                    )
                })
                .map_err(|e| Error::Other(format!("cannot spawn receive thread: {}", e)))?,
        );
    }

    {
        let active = outputs.channels();
        let rf_active = rf_outputs.channels();
        let stats = Arc::clone(&stats);
        let running = Arc::clone(&running);
        workers.push(
            thread::Builder::new()
                .name("stats".into())
                .spawn(move || run_stats(active, rf_active, stats_interval, stats, running))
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
    // A non-zero exit is what makes systemd (Restart=on-failure) start us again.
    if failed.load(Ordering::Relaxed) {
        return Err(Error::Other(
            "output device lost, exiting for the service manager to restart".into(),
        ));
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
/// reusable buffer and copied straight into the mapped output frames.
fn run_receiver(
    socket: UdpSocket,
    outputs: [&OutputTable; 2],
    poll_replies: &[[u8; POLL_REPLY_LEN]],
    broadcast: SocketAddrV4,
    stats: &Stats,
    running: &AtomicBool,
    epoch: Instant,
) {
    let mut buf = [0u8; artnet::MAX_PACKET_LEN];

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
                if route_frame(
                    outputs,
                    port_address,
                    sequence,
                    data,
                    epoch.elapsed().as_micros() as u64,
                ) {
                    stats.note_out_of_order();
                }
            }
            Some(Packet::Poll) => {
                stats.note_poll();
                for reply in poll_replies {
                    if let Err(e) = socket.send_to(reply, broadcast) {
                        log::warn!("cannot send ArtPollReply: {}", e);
                    }
                }
            }
            Some(Packet::Ignored) => stats.note_ignored(),
            None => stats.note_malformed(),
        }
    }
}

fn route_frame(
    outputs: [&OutputTable; 2],
    universe: u16,
    sequence: u8,
    data: &[u8],
    now_us: u64,
) -> bool {
    let mut out_of_order = false;
    for output in outputs
        .into_iter()
        .flat_map(|table| table.matching(universe))
    {
        out_of_order |= output.state.note_sequence(sequence);
        output.state.update(data, now_us);
    }
    out_of_order
}

fn run_stats(
    active: Vec<u8>,
    rf_active: Vec<u8>,
    interval: Duration,
    stats: Arc<Stats>,
    running: Arc<AtomicBool>,
) {
    let mut next = Instant::now() + interval;
    while running.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(100));
        if Instant::now() >= next {
            stats.report(&active, &rf_active);
            next += interval;
        }
    }
}

fn build_poll_replies(
    local_ip: Ipv4Addr,
    outputs: &OutputTable,
    rf_outputs: &OutputTable,
) -> Vec<[u8; POLL_REPLY_LEN]> {
    let mut replies = Vec::new();
    if outputs.len() != 0 {
        let mut port_addresses = [None; MAX_OUTPUTS];
        for output in outputs.iter() {
            port_addresses[usize::from(output.channel)] = Some(output.universe);
        }
        replies.push(build_poll_reply(local_ip, SHORT_NAME, 1, port_addresses));
    }

    // NetSwitch and SubSwitch are shared by all ports in one reply. Advertise
    // each RF net/sub-net as a separate binding, including RF-only nodes.
    let mut groups = BTreeMap::<u16, Vec<u16>>::new();
    for output in rf_outputs.iter() {
        let ports = groups.entry(output.universe >> 4).or_default();
        if !ports.contains(&output.universe) {
            ports.push(output.universe);
        }
    }
    for ports in groups.into_values() {
        let mut port_addresses = [None; MAX_OUTPUTS];
        for (port, universe) in port_addresses.iter_mut().zip(ports) {
            *port = Some(universe);
        }
        replies.push(build_poll_reply(
            local_ip,
            "artnet2dmx RF",
            replies.len() as u8 + 1,
            port_addresses,
        ));
    }
    replies
}

fn build_poll_reply(
    local_ip: Ipv4Addr,
    short_name: &str,
    bind_index: u8,
    port_addresses: [Option<u16>; MAX_OUTPUTS],
) -> [u8; POLL_REPLY_LEN] {
    let long_name = format!("{} {}", short_name, env!("CARGO_PKG_VERSION"));
    let node_report = format!("#0001 [0000] {} ready", short_name);

    let mut reply = [0u8; POLL_REPLY_LEN];
    artnet::build_poll_reply(
        &mut reply,
        &NodeIdentity {
            ip: local_ip,
            // The MAC is advertised as zero: reading it needs a platform
            // specific lookup that no controller depends on.
            mac: [0; 6],
            short_name,
            long_name: &long_name,
            node_report: &node_report,
            port_addresses,
            bind_index,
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

/// Returns the address to bind the Art-Net socket to.
///
/// The default is 0.0.0.0 on purpose. A socket bound to one address only ever
/// receives datagrams addressed to exactly that address, so binding to this
/// machine's own address drops the broadcast ArtPoll, and binding to the
/// network's broadcast address drops unicast ArtDmx. Only 0.0.0.0 receives
/// both. An explicit --bind is still honoured for multi-homed setups that need
/// to pin the socket to one interface.
fn resolve_bind(spec: Option<&str>) -> Ipv4Addr {
    let Some(spec) = spec else {
        return Ipv4Addr::UNSPECIFIED;
    };

    if let Ok(ip) = spec.parse::<Ipv4Addr>() {
        return ip;
    }
    if let Some(ip) = interface_address(spec) {
        return ip;
    }
    log::warn!(
        "`{}` is neither an IPv4 address nor an interface with one; binding to {}",
        spec,
        Ipv4Addr::UNSPECIFIED
    );
    Ipv4Addr::UNSPECIFIED
}

/// Returns the address to advertise in ArtPollReply.
///
/// Controllers read this to decide where to unicast ArtDmx, so it must be a
/// real address of this machine even though the socket binds to 0.0.0.0.
fn resolve_advertise(configured: Option<Ipv4Addr>) -> Ipv4Addr {
    if let Some(ip) = configured {
        return ip;
    }
    match local_ipv4_addresses().as_slice() {
        [only] => {
            log::info!("auto-detected local address {}", only);
            *only
        }
        [] => {
            log::warn!(
                "no non-loopback IPv4 address found; advertising {}. Set `advertise` \
                 if controllers need to reach this node.",
                Ipv4Addr::UNSPECIFIED
            );
            Ipv4Addr::UNSPECIFIED
        }
        many => {
            log::warn!(
                "{} candidate addresses ({:?}); advertising {}. Set `advertise` to choose.",
                many.len(),
                many,
                many[0]
            );
            many[0]
        }
    }
}

/// Derives the directed broadcast address ArtPollReply is sent to.
///
/// The limited broadcast 255.255.255.255 is never forwarded and is dropped by
/// plenty of switches and stacks, so the network's own broadcast address is
/// preferred: 192.168.1.50 | 0.0.0.255 = 192.168.1.255. Without a usable local
/// address there is nothing to derive it from, so the limited broadcast stands
/// as the fallback.
fn directed_broadcast(advertise: Ipv4Addr, mask: Ipv4Addr) -> Ipv4Addr {
    if advertise.is_unspecified() {
        return Ipv4Addr::BROADCAST;
    }
    Ipv4Addr::from(u32::from(advertise) | u32::from(mask))
}

fn interface_address(name: &str) -> Option<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .find_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) if i.name == name => Some(ip),
            _ => None,
        })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Mapping;
    use crate::dmx::FRAME_LEN;

    #[test]
    fn artdmx_routes_to_wired_and_all_matching_rf_outputs() {
        let wired = OutputTable::from_mappings(&[Mapping {
            universe: 300,
            output_channel: 0,
        }]);
        let rf = OutputTable::from_mappings(&[
            Mapping {
                universe: 300,
                output_channel: 1,
            },
            Mapping {
                universe: 300,
                output_channel: 3,
            },
            Mapping {
                universe: 301,
                output_channel: 0,
            },
        ]);
        assert!(!route_frame([&wired, &rf], 300, 11, &[255; 512], 1));
        assert!(route_frame([&wired, &rf], 300, 10, &[12, 34], 2));
        for output in wired.matching(300).chain(rf.matching(300)) {
            let mut frame = [0; FRAME_LEN];
            output.state.snapshot(&mut frame);
            assert_eq!(frame[..3], [0, 12, 34]);
            assert!(frame[3..].iter().all(|&slot| slot == 0));
            assert_eq!(output.state.last_update_us(), 2);
        }
        assert!(!rf.matching(301).next().unwrap().state.has_received());
    }

    #[test]
    fn rf_discovery_uses_the_mapped_artnet_addresses_and_distinct_bind_indices() {
        let wired = OutputTable::from_mappings(&[Mapping {
            universe: 2,
            output_channel: 0,
        }]);
        let rf = OutputTable::from_mappings(&[
            Mapping {
                universe: 0x123,
                output_channel: 3,
            },
            Mapping {
                universe: 0x125,
                output_channel: 1,
            },
            Mapping {
                universe: 0x200,
                output_channel: 0,
            },
            Mapping {
                universe: 0x123,
                output_channel: 2,
            },
        ]);
        let ip = Ipv4Addr::LOCALHOST;
        let replies = build_poll_replies(ip, &wired, &rf);
        assert_eq!(replies.len(), 3);
        assert_eq!((replies[0][211], replies[0][190]), (1, 2));
        assert_eq!(
            (
                replies[1][211],
                replies[1][18],
                replies[1][19],
                replies[1][173]
            ),
            (2, 1, 2, 2)
        );
        assert_eq!(&replies[1][190..192], &[3, 5]);
        assert_eq!(
            (
                replies[2][211],
                replies[2][18],
                replies[2][19],
                replies[2][190]
            ),
            (3, 2, 0, 0)
        );

        let rf_only = build_poll_replies(ip, &OutputTable::from_mappings(&[]), &rf);
        assert_eq!(rf_only.len(), 2);
        assert_eq!(rf_only[0][211], 1);
    }

    /// Controllers must receive ArtPollReply on the network's own broadcast
    /// address: 255.255.255.255 is not forwarded and is widely filtered.
    #[test]
    fn reply_goes_to_the_networks_own_broadcast_address() {
        let mask = Ipv4Addr::new(0, 0, 0, 255);
        assert_eq!(
            directed_broadcast(Ipv4Addr::new(192, 168, 1, 50), mask),
            Ipv4Addr::new(192, 168, 1, 255)
        );
        assert_eq!(
            directed_broadcast(Ipv4Addr::new(10, 0, 3, 7), mask),
            Ipv4Addr::new(10, 0, 3, 255)
        );
        // A /16 host mask widens the broadcast accordingly.
        assert_eq!(
            directed_broadcast(Ipv4Addr::new(172, 17, 0, 2), Ipv4Addr::new(0, 0, 255, 255)),
            Ipv4Addr::new(172, 17, 255, 255)
        );
    }

    /// With no local address there is nothing to derive a directed broadcast
    /// from, so the limited broadcast must stand in rather than 0.0.0.255.
    #[test]
    fn reply_falls_back_to_the_limited_broadcast_without_a_local_address() {
        assert_eq!(
            directed_broadcast(Ipv4Addr::UNSPECIFIED, Ipv4Addr::new(0, 0, 0, 255)),
            Ipv4Addr::BROADCAST
        );
    }

    /// Binding anywhere but 0.0.0.0 silently drops half of Art-Net: the node's
    /// own address misses the broadcast ArtPoll, a broadcast address misses
    /// unicast ArtDmx. The default must stay 0.0.0.0.
    #[test]
    fn binding_defaults_to_every_address() {
        assert_eq!(resolve_bind(None), Ipv4Addr::UNSPECIFIED);
        assert_eq!(
            resolve_bind(Some("not-an-interface-or-address")),
            Ipv4Addr::UNSPECIFIED
        );
        assert_eq!(
            resolve_bind(Some("192.168.1.50")),
            Ipv4Addr::new(192, 168, 1, 50),
            "an explicit address is still honoured"
        );
    }

    /// An explicitly configured advertisement must win over detection, which is
    /// the whole point of the setting on a multi-homed machine.
    #[test]
    fn configured_advertisement_wins_over_detection() {
        let chosen = Ipv4Addr::new(192, 168, 1, 50);
        assert_eq!(resolve_advertise(Some(chosen)), chosen);
    }
}
