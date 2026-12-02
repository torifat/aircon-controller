//! Connection to the AirTouch 5 console, turning its pushed state into snapshots.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, interval, sleep, timeout, timeout_at};
use ts_rs::TS;

use crate::models::{
    AcReading, Command, Direction, Fan, SetpointLimits, Snapshot, ZoneControl, ZoneReading,
};
use crate::now;
use crate::protocol::{
    self, AcAbility, AcControl, AcMode, AcPower, AcStatus, Decoder, FanSpeed, Message, Request,
    ZonePower, ZoneStatus, ZoneValue,
};

const DEFAULT_PORT: u16 = 9005;
const AC: u8 = 0; // one AC per console here
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY: Duration = Duration::from_secs(10);
// The console only talks when something changes, so poke it after a quiet spell and give
// up on the connection if even that gets no answer.
const KEEPALIVE_AFTER: Duration = Duration::from_secs(4 * 60);
const DEAD_AFTER: Duration = Duration::from_secs(5 * 60);
const DISCOVERY_PORT: u16 = 49005;
const DISCOVERY_REQUEST: &[u8] = b"::REQUEST-POLYAIRE-AIRTOUCH-DEVICE-INFO:;";
const DISCOVERY_WAIT: Duration = Duration::from_secs(2);
const SEARCH_CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const SEARCH_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DeviceInfo {
    pub host: Option<String>,
    pub port: u16,
    pub connected: bool,
    pub last_packet_at: Option<f64>,
    pub last_error: Option<String>,
    pub console_version: Option<String>,
}

/// A console that answered the discovery broadcast or the search on port 9005.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct FoundConsole {
    pub host: String,
    /// What the console calls itself; "AirTouch 5" when found by the search.
    pub name: String,
}

/// What the controller needs from the console; faked in tests.
pub trait Device: Send + Sync + 'static {
    fn snapshot(&self) -> Option<Snapshot>;
    fn info(&self) -> DeviceInfo;
    /// Notified once fresh state is in after every (re)connect.
    fn ready(&self) -> &Notify;
    /// Connect here instead, from settings: `None` falls back to the default.
    fn set_address(&self, host: Option<String>, port: Option<u16>);
    /// Consoles on the controller's own network and, as broadcasts don't cross routers,
    /// on `near`'s /24.
    fn discover(
        &self,
        near: Option<Ipv4Addr>,
    ) -> impl Future<Output = anyhow::Result<Vec<FoundConsole>>> + Send;
    fn send_ac(&self, cmd: Command) -> impl Future<Output = anyhow::Result<()>> + Send;
    fn send_zone(
        &self,
        zone: u8,
        on: Option<bool>,
        value: Option<ZoneValue>,
    ) -> impl Future<Output = anyhow::Result<()>> + Send;
}

#[derive(Default)]
struct Shared {
    /// A session is up and has delivered AC and zone status.
    ready: bool,
    last_packet_at: Option<f64>,
    last_error: Option<String>,
    console_version: Option<String>,
    ability: Option<AcAbility>,
    names: BTreeMap<u8, String>,
    ac: Option<AcStatus>,
    zones: BTreeMap<u8, ZoneStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    host: Option<String>,
    port: u16,
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.host.as_deref().unwrap_or("—"), self.port)
    }
}

pub struct AirTouch {
    /// From `AIRCON_AIRTOUCH_HOST`, for when settings have none.
    default_host: Option<String>,
    address: watch::Sender<Address>,
    shared: Mutex<Shared>,
    tx: mpsc::Sender<Request>,
    rx: tokio::sync::Mutex<mpsc::Receiver<Request>>,
    ready: Notify,
}

impl AirTouch {
    pub fn new(default_host: Option<String>) -> Arc<Self> {
        let (tx, rx) = mpsc::channel(16);
        let address = Address {
            host: default_host.clone(),
            port: DEFAULT_PORT,
        };
        Arc::new(Self {
            default_host,
            address: watch::Sender::new(address),
            shared: Mutex::default(),
            tx,
            rx: tokio::sync::Mutex::new(rx),
            ready: Notify::new(),
        })
    }

    /// Keeps a session open forever, reconnecting after failures and when the address
    /// changes.
    pub async fn run(self: Arc<Self>) {
        let mut rx = self.rx.lock().await;
        let mut address = self.address.subscribe();
        loop {
            // Commands queued while we were down are stale: drop them.
            while rx.try_recv().is_ok() {}
            let addr = address.borrow_and_update().clone();
            let Some(host) = addr.host.as_deref() else {
                self.lock().last_error = Some("No AirTouch address: set one in Settings".into());
                let _ = address.changed().await;
                continue;
            };
            let err = tokio::select! {
                r = self.session(host, addr.port, &mut rx) => r.unwrap_err(),
                _ = address.changed() => {
                    // The old session may have pushed state since `set_address` cleared it.
                    self.forget();
                    continue;
                }
            };
            let message = format!("{err:#}");
            tracing::warn!(
                "AirTouch {addr}: {message}; retrying in {}s",
                RETRY.as_secs()
            );
            {
                let mut s = self.lock();
                s.ready = false;
                s.last_error = Some(message);
            }
            tokio::select! {
                () = sleep(RETRY) => {}
                _ = address.changed() => {}
            }
        }
    }

    /// Drop everything from the last console: another one may answer next.
    fn forget(&self) {
        *self.lock() = Shared::default();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn session(
        &self,
        host: &str,
        port: u16,
        rx: &mut mpsc::Receiver<Request>,
    ) -> anyhow::Result<()> {
        let stream = timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
            .await
            .context("connect timed out")?
            .context("connect failed")?;
        let (mut reader, mut writer) = stream.into_split();
        let mut id: u8 = 0;
        let mut packet = |req: &Request| {
            id = id.wrapping_add(1);
            protocol::encode(id, req)
        };

        for req in [
            Request::AcAbility,
            Request::ZoneNames,
            Request::ConsoleVersion,
            Request::ZoneStatus,
            Request::AcStatus,
        ] {
            writer.write_all(&packet(&req)).await?;
        }

        let mut decoder = Decoder::default();
        let mut buf = [0u8; 4096];
        let mut last_rx = Instant::now();
        let mut keepalive_sent = false;
        let mut check = interval(Duration::from_secs(15));
        let mut have = (false, false); // (AC status, zone status) seen this session

        loop {
            tokio::select! {
                n = reader.read(&mut buf) => {
                    let n = n.context("read failed")?;
                    if n == 0 {
                        bail!("connection closed by console");
                    }
                    last_rx = Instant::now();
                    keepalive_sent = false;
                    for msg in decoder.push(&buf[..n]) {
                        match &msg {
                            Message::AcStatus(_) => have.0 = true,
                            Message::ZoneStatus(_) => have.1 = true,
                            _ => {}
                        }
                        self.apply(msg);
                    }
                    let became_ready = {
                        let mut s = self.lock();
                        s.last_packet_at = Some(now());
                        let became = !s.ready && have.0 && have.1;
                        if became {
                            s.ready = true;
                            s.last_error = None;
                        }
                        became
                    };
                    if became_ready {
                        tracing::info!("Connected to AirTouch {host}:{port}");
                        self.ready.notify_one();
                    }
                }
                Some(req) = rx.recv() => {
                    writer.write_all(&packet(&req)).await.context("write failed")?;
                }
                _ = check.tick() => {
                    let idle = last_rx.elapsed();
                    if idle > DEAD_AFTER {
                        bail!("no reply for {}s", idle.as_secs());
                    }
                    if idle > KEEPALIVE_AFTER && !keepalive_sent {
                        writer.write_all(&packet(&Request::ConsoleVersion)).await?;
                        keepalive_sent = true;
                    }
                }
            }
        }
    }

    fn apply(&self, msg: Message) {
        let mut s = self.lock();
        match msg {
            Message::AcStatus(acs) => {
                if let Some(ac) = acs.into_iter().find(|a| a.ac == AC) {
                    s.ac = Some(ac);
                }
            }
            Message::ZoneStatus(zones) => {
                for z in zones {
                    s.zones.insert(z.zone, z);
                }
            }
            Message::AcAbility(acs) => s.ability = acs.into_iter().find(|a| a.ac == AC),
            Message::ZoneNames(names) => s.names.extend(names),
            Message::ConsoleVersion { version, .. } => s.console_version = Some(version),
            Message::Other => {}
        }
    }

    async fn send(&self, req: Request) -> anyhow::Result<()> {
        if !self.lock().ready {
            bail!("Not connected to AirTouch");
        }
        self.tx.send(req).await.context("connection task stopped")
    }
}

impl Device for AirTouch {
    fn snapshot(&self) -> Option<Snapshot> {
        let s = self.lock();
        if !s.ready {
            return None;
        }
        let status = s.ac.as_ref()?;
        let ability = s.ability.as_ref();

        let fans = match ability {
            Some(a) => [
                (Fan::Low, a.fan_low),
                (Fan::Medium, a.fan_medium),
                (Fan::High, a.fan_high),
            ]
            .into_iter()
            .filter_map(|(f, ok)| ok.then_some(f))
            .collect(),
            None => vec![Fan::Low, Fan::Medium, Fan::High],
        };
        let limits = ability.map_or_else(SetpointLimits::default, |a| SetpointLimits {
            cool: (f64::from(a.cool_min), f64::from(a.cool_max)),
            heat: (f64::from(a.heat_min), f64::from(a.heat_max)),
        });
        let (mode, direction) = match status.mode {
            AcMode::Auto => ("auto", Direction::None),
            AcMode::Heat => ("heat", Direction::Heat),
            AcMode::Dry => ("dry", Direction::None),
            AcMode::Fan => ("fan", Direction::None),
            AcMode::Cool => ("cool", Direction::Cool),
            AcMode::AutoHeat => ("auto_heat", Direction::Heat),
            AcMode::AutoCool => ("auto_cool", Direction::Cool),
            AcMode::Unknown(_) => ("unknown", Direction::None),
        };
        let ac = AcReading {
            on: status.power.is_on(),
            mode: mode.into(),
            direction,
            fan: match status.fan {
                FanSpeed::Auto => Fan::Auto,
                FanSpeed::Low => Fan::Low,
                FanSpeed::Medium => Fan::Medium,
                FanSpeed::High => Fan::High,
                _ => Fan::Other,
            },
            setpoint: status.setpoint,
            temperature: status.temperature,
            spill: status.spill,
            error_code: status.error_code,
            fans,
            limits,
        };

        let range = ability.map_or(0..u8::MAX, |a| {
            a.start_zone..a.start_zone.saturating_add(a.zone_count)
        });
        let zones = s
            .zones
            .values()
            .filter(|z| range.contains(&z.zone))
            .map(|z| ZoneReading {
                number: z.zone,
                name: s
                    .names
                    .get(&z.zone)
                    .cloned()
                    .unwrap_or_else(|| format!("Zone {}", z.zone + 1)),
                on: z.power != ZonePower::Off,
                control: if z.percentage_control {
                    ZoneControl::Percentage
                } else {
                    ZoneControl::Temperature
                },
                setpoint: z.setpoint,
                temperature: z.temperature.filter(|_| z.has_sensor),
                damper: f64::from(z.open) / 100.0,
                spill: z.spill,
                has_sensor: z.has_sensor,
                low_battery: z.low_battery,
            })
            .collect();
        Some(Snapshot { ac, zones })
    }

    fn info(&self) -> DeviceInfo {
        let addr = self.address.borrow().clone();
        let s = self.lock();
        DeviceInfo {
            host: addr.host,
            port: addr.port,
            connected: s.ready,
            last_packet_at: s.last_packet_at,
            last_error: s.last_error.clone(),
            console_version: s.console_version.clone(),
        }
    }

    fn ready(&self) -> &Notify {
        &self.ready
    }

    fn set_address(&self, host: Option<String>, port: Option<u16>) {
        let next = Address {
            host: host.or_else(|| self.default_host.clone()),
            port: port.unwrap_or(DEFAULT_PORT),
        };
        let changed = self.address.send_if_modified(|a| {
            let changed = *a != next;
            *a = next.clone();
            changed
        });
        if changed {
            tracing::info!("AirTouch address now {next}");
            // Not ready until the new console answers, and nothing from the old one shows.
            self.forget();
        }
    }

    async fn discover(&self, near: Option<Ipv4Addr>) -> anyhow::Result<Vec<FoundConsole>> {
        find_consoles(near).await
    }

    async fn send_ac(&self, cmd: Command) -> anyhow::Result<()> {
        let fan = cmd.fan.and_then(|f| match f {
            Fan::Auto => Some(FanSpeed::Auto),
            Fan::Low => Some(FanSpeed::Low),
            Fan::Medium => Some(FanSpeed::Medium),
            Fan::High => Some(FanSpeed::High),
            Fan::Other => None,
        });
        let control = AcControl {
            ac: AC,
            power: cmd.power,
            fan,
            setpoint: cmd.setpoint,
        };
        self.send(Request::AcControl(vec![control])).await?;
        // As for zones: a check right after must not mistake the console's lag for
        // someone else changing the AC back.
        if let Some(ac) = self.lock().ac.as_mut() {
            if let Some(on) = cmd.power {
                ac.power = if on { AcPower::On } else { AcPower::Off };
            }
            ac.fan = fan.unwrap_or(ac.fan);
            ac.setpoint = cmd.setpoint.or(ac.setpoint);
        }
        self.send(Request::AcStatus).await
    }

    async fn send_zone(
        &self,
        zone: u8,
        on: Option<bool>,
        value: Option<ZoneValue>,
    ) -> anyhow::Result<()> {
        let control = protocol::ZoneControl {
            zone,
            power: on,
            value,
        };
        self.send(Request::ZoneControl(vec![control])).await?;
        // The console takes a second or so to push the zone's new status. Assume the change
        // took until then, so a check right after already sees it (and the push corrects us
        // if it didn't), and ask for that status now rather than waiting.
        {
            let mut s = self.lock();
            if let Some(z) = s.zones.get_mut(&zone) {
                if let Some(on) = on {
                    z.power = if on { ZonePower::On } else { ZonePower::Off };
                }
                // A switch between temperature and percentage control is left for the
                // console to report: the next check sends the move again if it didn't take.
                if let Some(ZoneValue::Setpoint(c)) = value {
                    z.setpoint = Some(c);
                }
            }
        }
        self.send(Request::ZoneStatus).await
    }
}

/// Consoles answering the discovery broadcast, plus any host on `near`'s /24 that speaks
/// AirTouch on 9005.
async fn find_consoles(near: Option<Ipv4Addr>) -> anyhow::Result<Vec<FoundConsole>> {
    let hosts: Vec<Ipv4Addr> = near.map_or_else(Vec::new, |ip| {
        let [a, b, c, _] = ip.octets();
        (1..=254).map(|d| Ipv4Addr::new(a, b, c, d)).collect()
    });
    let (broadcast, searched) = tokio::join!(broadcast_discovery(), search(&hosts, DEFAULT_PORT));
    let mut found = match broadcast {
        Ok(found) => found,
        // The search can still turn the console up.
        Err(e) if near.is_some() => {
            tracing::warn!("AirTouch discovery: {e:#}");
            Vec::new()
        }
        Err(e) => return Err(e),
    };
    for console in searched {
        if !found.iter().any(|f| f.host == console.host) {
            found.push(console);
        }
    }
    Ok(found)
}

/// Hosts with `port` open that answer a console version request, as only an AirTouch does.
async fn search(hosts: &[Ipv4Addr], port: u16) -> Vec<FoundConsole> {
    let mut tasks = JoinSet::new();
    for &ip in hosts {
        tasks.spawn(identify(SocketAddr::from((ip, port))));
    }
    let mut found: Vec<FoundConsole> = tasks.join_all().await.into_iter().flatten().collect();
    found.sort_by_key(|c| c.host.parse::<Ipv4Addr>().ok());
    found
}

async fn identify(addr: SocketAddr) -> Option<FoundConsole> {
    let mut stream = timeout(SEARCH_CONNECT_TIMEOUT, TcpStream::connect(addr))
        .await
        .ok()?
        .ok()?;
    stream
        .write_all(&protocol::encode(1, &Request::ConsoleVersion))
        .await
        .ok()?;
    let mut decoder = Decoder::default();
    let mut buf = [0u8; 1024];
    let answered = timeout(SEARCH_REPLY_TIMEOUT, async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => {
                    let messages = decoder.push(&buf[..n]);
                    if messages
                        .iter()
                        .any(|m| matches!(m, Message::ConsoleVersion { .. }))
                    {
                        return true;
                    }
                }
            }
        }
    })
    .await;
    answered.unwrap_or(false).then(|| FoundConsole {
        host: addr.ip().to_string(),
        name: "AirTouch 5".into(),
    })
}

/// Broadcast the AirTouch 5 discovery request and collect who answers.
async fn broadcast_discovery() -> anyhow::Result<Vec<FoundConsole>> {
    // airtouch5py listens on the discovery port itself, so consoles may answer there rather
    // than to the sender's port; take it when it's free.
    let socket = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT)).await {
        Ok(s) => s,
        Err(_) => UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
            .await
            .context("binding a UDP socket")?,
    };
    socket.set_broadcast(true)?;
    let mut targets = vec![SocketAddr::from((Ipv4Addr::BROADCAST, DISCOVERY_PORT))];
    // Some hosts have no route for the limited broadcast (macOS behind a VPN): try the
    // LAN's own as well, taking it to be a /24.
    if let Some(ip) = lan_ip().await {
        let [a, b, c, _] = ip.octets();
        targets.push(SocketAddr::from((
            Ipv4Addr::new(a, b, c, 255),
            DISCOVERY_PORT,
        )));
    }
    probe(&socket, &targets, DISCOVERY_WAIT).await
}

/// The address of the interface the default route uses. Connecting a UDP socket only
/// picks the route; nothing is sent.
async fn lan_ip() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await.ok()?;
    socket.connect((Ipv4Addr::new(1, 1, 1, 1), 9)).await.ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

async fn probe(
    socket: &UdpSocket,
    targets: &[SocketAddr],
    wait: Duration,
) -> anyhow::Result<Vec<FoundConsole>> {
    let mut sent = false;
    let mut last_err = None;
    for target in targets {
        match socket.send_to(DISCOVERY_REQUEST, target).await {
            Ok(_) => sent = true,
            Err(e) => last_err = Some(e),
        }
    }
    if !sent {
        return Err(last_err.map_or_else(|| anyhow::anyhow!("nowhere to send"), Into::into))
            .context("broadcast failed");
    }
    let deadline = Instant::now() + wait;
    let mut found: Vec<FoundConsole> = Vec::new();
    let mut buf = [0u8; 512];
    while let Ok(received) = timeout_at(deadline, socket.recv_from(&mut buf)).await {
        let Ok((n, from)) = received else { break };
        if let Some(console) = parse_found(&buf[..n], from.ip())
            && !found.iter().any(|f| f.host == console.host)
        {
            found.push(console);
        }
    }
    Ok(found)
}

/// "192.168.1.10,AT5N202502000000,AirTouch5,4300000,Upstairs": IP, console ID, model,
/// AirTouch ID, name. Our own request, echoed back, has no commas.
fn parse_found(reply: &[u8], from: IpAddr) -> Option<FoundConsole> {
    let text = std::str::from_utf8(reply).ok()?.trim();
    let fields: Vec<&str> = text.split(',').map(str::trim).collect();
    let [ip, _console_id, _model, _airtouch_id, name] = fields.try_into().ok()?;
    Some(FoundConsole {
        host: ip.parse::<IpAddr>().unwrap_or(from).to_string(),
        name: name.into(),
    })
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    async fn accept(listener: &TcpListener) -> TcpStream {
        timeout(Duration::from_secs(2), listener.accept())
            .await
            .expect("no connection within 2s")
            .unwrap()
            .0
    }

    #[tokio::test]
    async fn reconnects_when_the_address_changes() {
        let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let airtouch = AirTouch::new(Some("127.0.0.1".into()));
        airtouch.set_address(None, Some(first.local_addr().unwrap().port()));
        tokio::spawn(Arc::clone(&airtouch).run());

        let mut old = accept(&first).await;
        let port = second.local_addr().unwrap().port();
        airtouch.set_address(None, Some(port));
        accept(&second).await;
        assert_eq!(airtouch.info().port, port);
        // The first session is dropped, not left open alongside.
        let mut buf = [0u8; 256];
        let closed = timeout(Duration::from_secs(2), async {
            while old.read(&mut buf).await.unwrap() > 0 {}
        })
        .await;
        assert!(closed.is_ok(), "old session still open");
    }

    #[tokio::test]
    async fn a_new_address_skips_the_retry_wait() {
        let refused = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let refused_port = refused.local_addr().unwrap().port();
        drop(refused);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let airtouch = AirTouch::new(Some("127.0.0.1".into()));
        airtouch.set_address(None, Some(refused_port));
        tokio::spawn(Arc::clone(&airtouch).run());

        timeout(Duration::from_secs(2), async {
            while airtouch.info().last_error.is_none() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("first connect never failed");
        airtouch.set_address(None, Some(listener.local_addr().unwrap().port()));
        accept(&listener).await;
    }

    #[test]
    fn parses_discovery_replies() {
        let from = IpAddr::from([10, 0, 0, 2]);
        assert_eq!(
            parse_found(
                b"192.168.1.10,AT5N202502000000,AirTouch5,4300000,Upstairs\r\n",
                from
            ),
            Some(FoundConsole {
                host: "192.168.1.10".into(),
                name: "Upstairs".into(),
            })
        );
        assert_eq!(parse_found(DISCOVERY_REQUEST, from), None);
        assert_eq!(parse_found(b"a,b,c", from), None);
        let odd = parse_found(b"?,AT5N1,AirTouch5,1,Home", from).unwrap();
        assert_eq!(odd.host, "10.0.0.2");
    }

    #[tokio::test]
    async fn finds_a_console_that_answers() {
        // A console on loopback, answering the sender twice.
        let console = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = console.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let (n, from) = console.recv_from(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], DISCOVERY_REQUEST);
            for _ in 0..2 {
                let reply = b"127.0.0.1,AT5N1,AirTouch5,42,Home";
                console.send_to(reply, from).await.unwrap();
            }
        });
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let found = probe(&socket, &[addr], Duration::from_millis(300))
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Home");
    }

    /// Serves one connection: checks the request, writes `reply` and hangs up.
    async fn console_answering(reply: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = stream.read(&mut buf).await.unwrap();
            assert_eq!(&buf[..n], protocol::encode(1, &Request::ConsoleVersion));
            stream.write_all(reply).await.unwrap();
        });
        addr
    }

    #[tokio::test]
    async fn identifies_a_console_on_9005() {
        // Captured from a console on 1.3.3: a `55 55 55 AB` preamble, then the version.
        let reply = b"\x55\x55\x55\xab\x00\x00\x00\x15\x00\x15\
            \x55\x55\x55\xaa\xb0\x90\x01\x1f\x00\x09\xff\x30\x01\x05\x31\x2e\x33\x2e\x33\x3d\xe8";
        let console = console_answering(reply).await;
        assert_eq!(
            identify(console).await,
            Some(FoundConsole {
                host: "127.0.0.1".into(),
                name: "AirTouch 5".into(),
            })
        );
        let other = console_answering(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        assert_eq!(identify(other).await, None);
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        assert!(search(&[Ipv4Addr::LOCALHOST], port).await.is_empty());
    }

    #[tokio::test]
    async fn waits_for_an_address() {
        let airtouch = AirTouch::new(None);
        tokio::spawn(Arc::clone(&airtouch).run());
        sleep(Duration::from_millis(50)).await;
        let info = airtouch.info();
        assert_eq!(info.host, None);
        assert!(info.last_error.unwrap().contains("Settings"));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        airtouch.set_address(Some("127.0.0.1".into()), Some(port));
        accept(&listener).await;
    }
}
