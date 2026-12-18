//! Loopback benchmark of the control link, without radios.
//!
//! - `ctrl_bench server [ADDR]`: a current-thread server like commd. It answers transmits
//!   and, after a `GetInfoRequest`, floods `ReceiveModule` events.
//! - `ctrl_bench requests ADDR SECONDS SIZE`: transmit requests back to back.
//! - `ctrl_bench events ADDR SECONDS SIZE`: counts the server's events.
//!
//! Prints the rate and CPU time per message. `CTRL_MTU` sets the client's datagram size.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use kaonic_ctrl::{
    client::Client,
    peer::NETWORK_MTU,
    protocol::{Message, MessageBuilder, MessageCoder, Payload, ReceiveModule},
    radio::RadioClient,
    server::{Server, ServerHandler},
};
use kaonic_frame::frame::Frame;
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

const SERVER_SEGMENTS: usize = 5;

fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest.split_whitespace().collect())
        .unwrap_or_default();
    let ticks = |i: usize| fields.get(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    // utime and stime are fields 14 and 15; `rest` starts at field 3.
    (ticks(11) + ticks(12)) / 100.0
}

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find(|l| l.starts_with("VmHWM"))
        .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        .unwrap_or(0)
}

struct EchoHandler {
    start_flood: Arc<Notify>,
    flood_size: Arc<AtomicUsize>,
    requests: Arc<AtomicUsize>,
}

impl ServerHandler<Message> for EchoHandler {
    fn new_message(&mut self) -> Box<Message> {
        Box::new(Message::new())
    }

    fn handle_message(&mut self, request: &Message, mut response: Box<Message>) -> Option<Box<Message>> {
        response.pattern = request.pattern;
        response.version = request.version;
        response.id = request.id;
        response.flags = request.flags;
        response.payload = match &request.payload {
            Payload::TransmitModuleRequest(tx) => {
                self.requests.fetch_add(1, Ordering::Relaxed);
                self.flood_size.store(tx.frame.as_slice().len(), Ordering::Relaxed);
                Payload::TransmitModuleResponse
            }
            Payload::GetInfoRequest => {
                self.start_flood.notify_one();
                Payload::GetInfoResponse(kaonic_ctrl::protocol::GetInfoResponse {
                    module_count: 1,
                    serial: "bench".into(),
                    mtu: 2048,
                    version: "bench".into(),
                })
            }
            Payload::Ping => Payload::Pong,
            Payload::ConnectRequest(connect) => Payload::ConnectResponse(
                kaonic_ctrl::protocol::ConnectResponse::grant(connect, "ctrl_bench", NETWORK_MTU),
            ),
            _ => Payload::NotImplemented,
        };
        Some(response)
    }
}

async fn server(addr: &str) {
    let cancel = CancellationToken::new();
    let (client_send, client_recv) = mpsc::channel::<Box<Message>>(16);
    let start_flood = Arc::new(Notify::new());
    let flood_size = Arc::new(AtomicUsize::new(256));
    let requests = Arc::new(AtomicUsize::new(0));

    let _server = Server::listen(
        addr.parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SERVER_SEGMENTS>::new(),
        EchoHandler {
            start_flood: start_flood.clone(),
            flood_size: flood_size.clone(),
            requests: requests.clone(),
        },
        client_recv,
        cancel.clone(),
    )
    .await
    .expect("server");

    let flooding = Arc::new(AtomicBool::new(false));
    {
        let flooding = flooding.clone();
        tokio::spawn(async move {
            loop {
                start_flood.notified().await;
                flooding.store(true, Ordering::Relaxed);
            }
        });
    }

    println!("server on {addr}");
    let mut sent = 0u64;
    let mut last = Instant::now();
    let mut last_cpu = cpu_seconds();
    let mut last_requests = 0usize;
    loop {
        if flooding.load(Ordering::Relaxed) {
            let size = flood_size.load(Ordering::Relaxed);
            let mut rx = ReceiveModule::new();
            rx.frame.data[..size].fill(0x5a);
            rx.frame.len = size as u16;
            let message = MessageBuilder::new()
                .with_id(sent as u32)
                .with_payload(Payload::ReceiveModule(rx))
                .build();
            if client_send.send(Box::new(message)).await.is_err() {
                break;
            }
            sent += 1;
        } else {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        if last.elapsed() >= Duration::from_secs(5) {
            let cpu = cpu_seconds();
            let reqs = requests.load(Ordering::Relaxed);
            let msgs = sent as f64 + (reqs - last_requests) as f64;
            println!(
                "server: {} events, {} requests in 5 s, cpu {:.0} %, {:.0} us cpu/msg, hwm {} kB",
                sent,
                reqs - last_requests,
                (cpu - last_cpu) / last.elapsed().as_secs_f64() * 100.0,
                if msgs > 0.0 { (cpu - last_cpu) / msgs * 1e6 } else { 0.0 },
                rss_kb()
            );
            if sent > 0 && reqs == last_requests {
                // No client asking any more: stop flooding until the next one.
                flooding.store(false, Ordering::Relaxed);
            }
            sent = 0;
            last_requests = reqs;
            last = Instant::now();
            last_cpu = cpu;
        }
    }
}

async fn connect(addr: &str) -> (RadioClient, CancellationToken) {
    let cancel = CancellationToken::new();
    let mtu = std::env::var("CTRL_MTU").ok().and_then(|v| v.parse().ok()).unwrap_or(NETWORK_MTU as u16);
    let options = kaonic_ctrl::client::ConnectOptions { mtu, ..Default::default() };
    let client = Client::connect_with(
        "0.0.0.0:0".parse().unwrap(),
        addr.parse().unwrap(),
        MessageCoder::<NETWORK_MTU, SERVER_SEGMENTS>::new(),
        cancel.clone(),
        options,
    )
    .await
    .expect("client");
    let mut radio = RadioClient::new(client, cancel.clone()).await.expect("radio client");
    radio.set_timeout(Duration::from_millis(500));
    (radio, cancel)
}

async fn requests(addr: &str, seconds: u64, size: usize) {
    let (mut radio, _cancel) = connect(addr).await;
    let mut frame = Frame::<2048>::new();
    frame.alloc_buffer(size).unwrap().fill(0xa5);

    let cpu0 = cpu_seconds();
    let start = Instant::now();
    let (mut ok, mut failed) = (0u64, 0u64);
    let mut worst = Duration::ZERO;
    while start.elapsed() < Duration::from_secs(seconds) {
        let t = Instant::now();
        match radio.transmit(0, &frame).await {
            Ok(()) => ok += 1,
            Err(_) => failed += 1,
        }
        worst = worst.max(t.elapsed());
    }
    let elapsed = start.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - cpu0;
    println!(
        "requests: size {size}, {ok} ok, {failed} failed, {:.0} req/s, mean {:.0} us, worst {} us, client cpu {:.0} us/req, hwm {} kB",
        ok as f64 / elapsed,
        elapsed / ok.max(1) as f64 * 1e6,
        worst.as_micros(),
        cpu / ok.max(1) as f64 * 1e6,
        rss_kb()
    );
}

async fn events(addr: &str, seconds: u64, size: usize) {
    let (mut radio, cancel) = connect(addr).await;
    let mut events = radio.module_receive();

    // Tell the server the event size, then start the flood.
    let mut frame = Frame::<2048>::new();
    frame.alloc_buffer(size).unwrap();
    radio.transmit(0, &frame).await.expect("size request");
    radio.get_info().await.expect("start flood");

    // Keep the server's flood alive: it stops when requests stop.
    let keep = {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = tick.tick() => { let _ = radio.transmit(0, &frame).await; }
                    _ = cancel.cancelled() => break,
                }
            }
        })
    };

    let cpu0 = cpu_seconds();
    let start = Instant::now();
    let (mut count, mut lagged, mut bad) = (0u64, 0u64, 0u64);
    let deadline = tokio::time::sleep(Duration::from_secs(seconds));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            r = events.recv() => match r {
                Ok(rx) => {
                    if rx.frame.as_slice().len() != size { bad += 1; }
                    count += 1;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => lagged += n,
                Err(_) => break,
            }
        }
    }
    let elapsed = start.elapsed().as_secs_f64();
    let cpu = cpu_seconds() - cpu0;
    cancel.cancel();
    let _ = keep.await;
    println!(
        "events: size {size}, {count} received ({:.0}/s), {lagged} lagged, {bad} bad, client cpu {:.0} us/event, hwm {} kB",
        count as f64 / elapsed,
        cpu / count.max(1) as f64 * 1e6,
        rss_kb()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |i: usize, default: &str| args.get(i).cloned().unwrap_or_else(|| default.to_string());
    let mode = arg(1, "server");
    let addr = arg(2, "127.0.0.1:9190");
    let seconds: u64 = arg(3, "10").parse().unwrap();
    let size: usize = arg(4, "256").parse().unwrap();

    if mode == "server" {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let bind = if addr.starts_with("127.") { addr.replacen("127.0.0.1", "0.0.0.0", 1) } else { addr };
        rt.block_on(server(&bind));
    } else {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        match mode.as_str() {
            "requests" => rt.block_on(requests(&addr, seconds, size)),
            "events" => rt.block_on(events(&addr, seconds, size)),
            _ => eprintln!("usage: ctrl_bench server|requests|events [ADDR] [SECONDS] [SIZE]"),
        }
    }
}
