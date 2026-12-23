//! iceoryx2 request/response transport for the alpha services.
//!
//! Carries `protocol` frames as bounded byte slices between the CLI, UI,
//! Model, and Playback processes. Every request is sent with a timeout
//! and its response ID is matched to the request ID; a missing or
//! mismatched service is an explicit error, never a hang.

use std::{
    error::Error,
    io::{self, Write},
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use iceoryx2::{port::publisher::Publisher, port::subscriber::Subscriber};

use super::{
    protocol::{Command, MAX_FRAME_BYTES, Request, Response},
    runtime::create_node,
    spectrum::SPECTRUM_BAND_COUNT,
};

/// Publish/subscribe topic carrying spectrum band levels from the
/// Playback process (publisher) to the status UI (subscriber). This is
/// deliberately not request/response: the Model stays off the realtime
/// path, and the UI simply drains the latest frame each render tick.
pub const VISUALIZER_SERVICE_NAME: &str = "osno2/visualizer";

const POLL_INTERVAL: Duration = Duration::from_millis(5);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

type IpcResult<T> = Result<T, Box<dyn Error>>;

/// Runs a one-request Model service instance, primarily for process-boundary smoke tests.
/// Production supervision will own the long-lived Model process lifecycle.
pub fn run_model_once(service_name: &str) -> IpcResult<()> {
    let node = create_node()?;
    let name = service_name.try_into()?;
    let service = node
        .service_builder(&name)
        .request_response::<[u8], [u8]>()
        .open_or_create()?;
    let server = service
        .server_builder()
        .initial_max_slice_len(MAX_FRAME_BYTES)
        .create()?;

    println!("READY");
    io::stdout().flush()?;

    loop {
        if let Some(active_request) = server.receive()? {
            let request = Request::decode(active_request.payload())?;
            let response = match request.command {
                Command::Status => Response::success(request.request_id, "model=ready"),
                _ => Response::error(
                    request.request_id,
                    "this alpha Model milestone supports status only",
                ),
            };
            let frame = response.encode()?;
            let response = active_request
                .loan_slice_uninit(frame.len())?
                .write_from_fn(|index| frame[index]);
            response.send()?;
            return Ok(());
        }

        thread::sleep(POLL_INTERVAL);
    }
}

/// Sends a typed command frame and waits for one correlated service response.
pub fn request_command(
    service_name: &str,
    request: Request,
    timeout: Duration,
) -> IpcResult<Response> {
    let request_id = request.request_id;
    let node = create_node()?;
    let name = service_name.try_into()?;
    let service = node
        .service_builder(&name)
        .request_response::<[u8], [u8]>()
        .open_or_create()?;
    let client = service
        .client_builder()
        .initial_max_slice_len(MAX_FRAME_BYTES)
        .create()?;

    let frame = request.encode()?;
    let pending_response = client
        .loan_slice_uninit(frame.len())?
        .write_from_fn(|index| frame[index])
        .send()?;

    if pending_response.number_of_server_connections() == 0 {
        return Err(Box::new(io::Error::new(
            io::ErrorKind::NotConnected,
            format!("no service is available at {service_name}"),
        )));
    }

    let deadline = Instant::now() + timeout;
    loop {
        if let Some(response) = pending_response.receive()? {
            let response = Response::decode(response.payload())?;
            if response.request_id != request_id {
                return Err(Box::new(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "service response id {} does not match request id {request_id}",
                        response.request_id
                    ),
                )));
            }
            return Ok(response);
        }

        if !pending_response.is_connected() {
            return Err(Box::new(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "service closed the request without responding",
            )));
        }
        if Instant::now() >= deadline {
            return Err(Box::new(io::Error::new(
                io::ErrorKind::TimedOut,
                "timed out waiting for service response",
            )));
        }

        thread::sleep(POLL_INTERVAL);
    }
}

/// Sends a status request and reports a Model-specific missing-service error.
pub fn request_model_command(
    service_name: &str,
    command: Command,
    timeout: Duration,
) -> IpcResult<String> {
    let response = request_command(
        service_name,
        Request {
            request_id: next_request_id(),
            command,
        },
        timeout,
    )?;
    response
        .result
        .map_err(|message| Box::new(io::Error::other(message)) as Box<dyn Error>)
}

pub fn notify_shell_aborted(service_name: &str) -> IpcResult<()> {
    request_model_command(service_name, Command::ShellAborted, DEFAULT_REQUEST_TIMEOUT)?;
    Ok(())
}

pub fn request_status(
    service_name: &str,
    request_id: u64,
    timeout: Duration,
) -> IpcResult<Response> {
    request_command(
        service_name,
        Request {
            request_id,
            command: Command::Status,
        },
        timeout,
    )
    .map_err(|error| {
        if error.to_string().starts_with("no service is available") {
            Box::new(io::Error::new(
                io::ErrorKind::NotConnected,
                "no Model service is available",
            )) as Box<dyn Error>
        } else {
            error
        }
    })
}

/// Per-process request-ID seed, mixed once from the pid and the current
/// time so IDs are not predictable sequential integers across processes.
static REQUEST_ID_SEED: OnceLock<u64> = OnceLock::new();
static REQUEST_ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Returns the next request ID for this process.
///
/// IDs only need to correlate one request/response pair and be unique
/// among concurrent clients of a service, so a wrapping counter seeded
/// per process is sufficient — no clock reads, no truncation casts, and
/// uniqueness holds even if the system clock steps backwards.
pub fn next_request_id() -> u64 {
    let seed = *REQUEST_ID_SEED.get_or_init(|| {
        let time_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        (u64::from(std::process::id()) << 32) ^ time_nanos.rotate_left(17)
    });
    seed.wrapping_add(REQUEST_ID_COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Publishes spectrum band levels to the visualizer topic. Owned by the
/// Playback decoder worker; sending with no subscriber is a no-op in
/// iceoryx2, so this never blocks audio work.
pub struct VisualizerPublisher {
    publisher: Publisher<iceoryx2::service::ipc::Service, [u8; SPECTRUM_BAND_COUNT], ()>,
}

impl VisualizerPublisher {
    pub fn publish_band_levels(&mut self, band_levels: &[u8; SPECTRUM_BAND_COUNT]) {
        let _ = self.publisher.send_copy(*band_levels);
    }
}

/// Creates the visualizer publisher. The caller decides the failure
/// policy (the Playback sink treats failure as "no visualizer", never
/// as a playback error).
pub fn create_visualizer_publisher(service_name: &str) -> IpcResult<VisualizerPublisher> {
    let node = create_node()?;
    let name = service_name.try_into()?;
    let service = node
        .service_builder(&name)
        .publish_subscribe::<[u8; SPECTRUM_BAND_COUNT]>()
        .open_or_create()?;
    let publisher = service.publisher_builder().create()?;
    Ok(VisualizerPublisher { publisher })
}

/// Subscribes to the visualizer topic (status UI side).
pub struct VisualizerSubscriber {
    subscriber: Subscriber<iceoryx2::service::ipc::Service, [u8; SPECTRUM_BAND_COUNT], ()>,
}

impl VisualizerSubscriber {
    /// Drains every queued frame and returns only the newest one —
    /// intermediate frames are stale by the time a 100 ms render tick
    /// looks at them.
    pub fn receive_latest_band_levels(&mut self) -> IpcResult<Option<[u8; SPECTRUM_BAND_COUNT]>> {
        let mut latest_band_levels = None;
        while let Some(sample) = self.subscriber.receive()? {
            latest_band_levels = Some(*sample);
        }
        Ok(latest_band_levels)
    }
}

/// Creates the visualizer subscriber. Fails explicitly if the service
/// is unavailable; the UI treats that as "no spectrum yet" and retries
/// on its poll loop.
pub fn create_visualizer_subscriber(service_name: &str) -> IpcResult<VisualizerSubscriber> {
    let node = create_node()?;
    let name = service_name.try_into()?;
    let service = node
        .service_builder(&name)
        .publish_subscribe::<[u8; SPECTRUM_BAND_COUNT]>()
        .open_or_create()?;
    let subscriber = service.subscriber_builder().create()?;
    Ok(VisualizerSubscriber { subscriber })
}

pub fn print_status(service_name: &str) -> IpcResult<()> {
    let response = request_status(service_name, next_request_id(), DEFAULT_REQUEST_TIMEOUT)?;

    match response.result {
        Ok(message) => {
            println!("{message}");
            Ok(())
        }
        Err(message) => Err(Box::new(io::Error::other(message))),
    }
}
