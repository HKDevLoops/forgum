//! Control socket for daemon management.
//!
//! Implements a Unix domain socket (or named pipe on Windows) that accepts
//! newline-delimited JSON commands for controlling a running daemon.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;

use crossbeam_channel;

/// A command received over the control socket.
#[derive(Debug, Clone)]
pub enum ControlCmd {
    Stop,
    Pause,
    Resume,
    Effect(String),
    Speed(f32),
    Cow(String),
    Text(String),
    Think(String),
    Eyes(String),
    Tongue(String),
    Color(String),
    Status,
    Ping,
    /// Register as a peer in a sync session.
    PeerJoin {
        session_id: String,
    },
    /// Leave a sync session.
    PeerLeave,
    /// List peers in a sync session.
    PeerList,
    /// Request leadership (lowest PID wins).
    ClaimLeader,
    Unknown(String),
}

/// Peer information for sync protocol.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeerInfo {
    pub pid: u32,
    pub host: String,
    pub session_id: String,
    pub effect: String,
    pub speed: f32,
    pub is_leader: bool,
}

/// Response to send back over the socket.
#[derive(Debug, Serialize, Deserialize)]
pub struct ControlResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peers: Option<Vec<PeerInfo>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claim_leader: Option<ClaimLeaderResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimLeaderResult {
    pub is_leader: bool,
    pub pid: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StatusInfo {
    pub running: bool,
    pub paused: bool,
    pub effect: String,
    pub fps: u16,
    pub speed: f32,
}

/// Request JSON from the socket.
#[derive(Debug, Deserialize)]
struct ControlRequest {
    cmd: String,
    #[serde(default)]
    arg: Option<String>,
}

/// Shared engine state that the render loop updates and the control socket reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedEngineState {
    pub running: bool,
    pub paused: bool,
    pub effect: String,
    pub fps: u16,
    pub speed: f32,
}

impl Default for SharedEngineState {
    fn default() -> Self {
        Self {
            running: true,
            paused: false,
            effect: "default".into(),
            fps: 30,
            speed: 1.0,
        }
    }
}

/// A thread-safe handle to update engine state from the render loop.
pub type EngineStateHandle = Arc<Mutex<SharedEngineState>>;

/// Create a new shared engine state handle.
pub fn new_engine_state_handle() -> EngineStateHandle {
    Arc::new(Mutex::new(SharedEngineState::default()))
}

/// Create a new shared engine state handle with explicit fps and effect.
pub fn new_engine_state_handle_with_fps(fps: u16, effect: &str) -> EngineStateHandle {
    Arc::new(Mutex::new(SharedEngineState {
        running: true,
        paused: false,
        effect: effect.into(),
        fps: if fps == 0 { 30 } else { fps },
        speed: 1.0,
    }))
}

/// Parse a raw line from the control socket into a `ControlCmd`.
pub fn parse_cmd(line: &str) -> ControlCmd {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return ControlCmd::Unknown("empty".into());
    }
    match serde_json::from_str::<ControlRequest>(trimmed) {
        Ok(req) => match req.cmd.to_uppercase().as_str() {
            "STOP" => ControlCmd::Stop,
            "PAUSE" => ControlCmd::Pause,
            "RESUME" => ControlCmd::Resume,
            "EFFECT" => ControlCmd::Effect(req.arg.unwrap_or_default()),
            "SPEED" => {
                // E-05: clamp at the IPC boundary - the multiplier drives the
                // fixed-timestep and particle spawn loops, so an unbounded value
                // is a CPU/memory DoS. Non-finite values fall back to 1.0.
                let v = req
                    .arg
                    .and_then(|s| s.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0)
                    .clamp(0.05, 8.0);
                ControlCmd::Speed(v)
            }
            "COW" => ControlCmd::Cow(req.arg.unwrap_or_default()),
            "TEXT" => ControlCmd::Text(req.arg.unwrap_or_default()),
            "THINK" => ControlCmd::Think(req.arg.unwrap_or_default()),
            "EYES" => ControlCmd::Eyes(req.arg.unwrap_or_default()),
            "TONGUE" => ControlCmd::Tongue(req.arg.unwrap_or_default()),
            "COLOR" => ControlCmd::Color(req.arg.unwrap_or_default()),
            "STATUS" => ControlCmd::Status,
            "PING" => ControlCmd::Ping,
            "PEER-JOIN" => {
                let session_id = req.arg.unwrap_or_default();
                ControlCmd::PeerJoin { session_id }
            }
            "PEER-LEAVE" => ControlCmd::PeerLeave,
            "PEER-LIST" => ControlCmd::PeerList,
            "CLAIM-LEADER" => ControlCmd::ClaimLeader,
            other => ControlCmd::Unknown(other.to_string()),
        },
        Err(_) => ControlCmd::Unknown(trimmed.to_string()),
    }
}

/// Encode a response as a newline-terminated JSON string.
pub fn encode_response(resp: &ControlResponse) -> String {
    let mut json = serde_json::to_string(resp).unwrap_or_else(|_| r#"{"ok":false}"#.into());
    json.push('\n');
    json
}

/// A control socket server that accepts connections and dispatches commands.
#[derive(Debug)]
pub struct ControlServer {
    socket_path: PathBuf,
    _thread: thread::JoinHandle<()>,
}

impl ControlServer {
    /// Bind the control socket and start listening.
    ///
    /// Returns the receiver end of the command channel. The render loop
    /// reads commands from this receiver.
    pub fn start(
        socket_path: PathBuf,
    ) -> Result<(Self, crossbeam_channel::Receiver<ControlCmd>), Box<dyn std::error::Error>> {
        let state = new_engine_state_handle();
        Self::start_with_state(socket_path, state)
    }

    /// Bind the control socket with target fps and active effect.
    pub fn start_with_fps(
        socket_path: PathBuf,
        fps: u16,
        effect: &str,
    ) -> Result<(Self, crossbeam_channel::Receiver<ControlCmd>), Box<dyn std::error::Error>> {
        let state = new_engine_state_handle_with_fps(fps, effect);
        Self::start_with_state(socket_path, state)
    }

    /// Bind the control socket and start listening with a shared engine state.
    ///
    /// The `state` handle allows the render loop to update status information
    /// (effect, fps, speed) that will be returned in STATUS responses.
    pub fn start_with_state(
        socket_path: PathBuf,
        state: EngineStateHandle,
    ) -> Result<(Self, crossbeam_channel::Receiver<ControlCmd>), Box<dyn std::error::Error>> {
        // Bounded queue (E-12): backpressure instead of unbounded memory
        // growth when a local client floods the socket.
        let (tx, rx) = crossbeam_channel::bounded(64);
        let socket = forgum_platform::DaemonSocket::bind(&socket_path)?;

        let thread = thread::spawn(move || {
            Self::accept_loop(socket, tx, state);
        });

        Ok((
            Self {
                socket_path,
                _thread: thread,
            },
            rx,
        ))
    }

    fn accept_loop(
        socket: forgum_platform::DaemonSocket,
        tx: crossbeam_channel::Sender<ControlCmd>,
        state: EngineStateHandle,
    ) {
        loop {
            match socket.accept() {
                Ok(Some(mut conn)) => {
                    // Read commands from this connection.
                    loop {
                        match conn.read_line() {
                            Ok(Some(line)) => {
                                let cmd = parse_cmd(&line);
                                let is_stop = matches!(cmd, ControlCmd::Stop);
                                let is_status = matches!(cmd, ControlCmd::Status);
                                let is_ping = matches!(cmd, ControlCmd::Ping);

                                if is_status {
                                    // Read actual engine state from shared handle
                                    let status = {
                                        let state_guard = state.lock().unwrap_or_else(|e| {
                                            // If the mutex is poisoned, recover by taking the state
                                            e.into_inner()
                                        });
                                        StatusInfo {
                                            running: state_guard.running,
                                            paused: state_guard.paused,
                                            effect: state_guard.effect.clone(),
                                            fps: state_guard.fps,
                                            speed: state_guard.speed,
                                        }
                                    };
                                    let resp = ControlResponse {
                                        ok: true,
                                        error: None,
                                        status: Some(status),
                                        peers: None,
                                        claim_leader: None,
                                    };
                                    let _ = conn.write_response(&encode_response(&resp));
                                    continue;
                                }

                                if is_ping {
                                    let resp = ControlResponse {
                                        ok: true,
                                        error: None,
                                        status: None,
                                        peers: None,
                                        claim_leader: None,
                                    };
                                    let _ = conn.write_response(&encode_response(&resp));
                                    continue;
                                }

                                // Send command to render loop.
                                if tx.send(cmd.clone()).is_err() {
                                    return; // render loop dropped
                                }

                                // Update shared state based on command type
                                {
                                    let mut state_guard =
                                        state.lock().unwrap_or_else(|e| e.into_inner());
                                    match &cmd {
                                        ControlCmd::Stop => {
                                            state_guard.running = false;
                                        }
                                        ControlCmd::Pause => {
                                            state_guard.paused = true;
                                        }
                                        ControlCmd::Resume => {
                                            state_guard.paused = false;
                                        }
                                        ControlCmd::Effect(name) => {
                                            state_guard.effect = name.clone();
                                        }
                                        ControlCmd::Speed(s) => {
                                            state_guard.speed = *s;
                                        }
                                        _ => {}
                                    }
                                }

                                // Send generic OK response.
                                let resp = ControlResponse {
                                    ok: true,
                                    error: None,
                                    status: None,
                                    peers: None,
                                    claim_leader: None,
                                };
                                let _ = conn.write_response(&encode_response(&resp));

                                if is_stop {
                                    return; // stop accept loop
                                }
                            }
                            Ok(None) => break, // client disconnected
                            Err(_) => break,   // read error
                        }
                    }
                }
                Ok(None) => {
                    // No connection pending (non-blocking).
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(_) => {
                    // Accept error — keep trying.
                    thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }

    /// Path to the socket file.
    pub fn socket_path(&self) -> &std::path::Path {
        &self.socket_path
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        // Clean up the socket file.
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stop() {
        assert!(matches!(parse_cmd(r#"{"cmd":"STOP"}"#), ControlCmd::Stop));
    }

    #[test]
    fn parse_pause() {
        assert!(matches!(parse_cmd(r#"{"cmd":"PAUSE"}"#), ControlCmd::Pause));
    }

    #[test]
    fn parse_resume() {
        assert!(matches!(
            parse_cmd(r#"{"cmd":"RESUME"}"#),
            ControlCmd::Resume
        ));
    }

    #[test]
    fn parse_effect_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"EFFECT","arg":"aurora"}"#);
        assert!(matches!(cmd, ControlCmd::Effect(ref s) if s == "aurora"));
    }

    #[test]
    fn parse_effect_no_arg() {
        let cmd = parse_cmd(r#"{"cmd":"EFFECT"}"#);
        assert!(matches!(cmd, ControlCmd::Effect(ref s) if s.is_empty()));
    }

    #[test]
    fn parse_speed() {
        let cmd = parse_cmd(r#"{"cmd":"SPEED","arg":"2.5"}"#);
        assert!(matches!(cmd, ControlCmd::Speed(2.5)));
    }

    #[test]
    fn parse_speed_invalid() {
        let cmd = parse_cmd(r#"{"cmd":"SPEED","arg":"abc"}"#);
        assert!(matches!(cmd, ControlCmd::Speed(1.0)));
    }

    #[test]
    fn parse_speed_missing() {
        let cmd = parse_cmd(r#"{"cmd":"SPEED"}"#);
        assert!(matches!(cmd, ControlCmd::Speed(1.0)));
    }

    #[test]
    fn parse_cow_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"COW","arg":"tux"}"#);
        assert!(matches!(cmd, ControlCmd::Cow(ref s) if s == "tux"));
    }

    #[test]
    fn parse_text_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"TEXT","arg":"hello"}"#);
        assert!(matches!(cmd, ControlCmd::Text(ref s) if s == "hello"));
    }

    #[test]
    fn parse_think_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"THINK","arg":"pondering deeply"}"#);
        assert!(matches!(cmd, ControlCmd::Think(ref s) if s == "pondering deeply"));
    }

    #[test]
    fn parse_eyes_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"EYES","arg":"^^"}"#);
        assert!(matches!(cmd, ControlCmd::Eyes(ref s) if s == "^^"));
    }

    #[test]
    fn parse_tongue_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"TONGUE","arg":"U "}"#);
        assert!(matches!(cmd, ControlCmd::Tongue(ref s) if s == "U "));
    }

    #[test]
    fn parse_color_with_arg() {
        let cmd = parse_cmd(r#"{"cmd":"COLOR","arg":"rainbow"}"#);
        assert!(matches!(cmd, ControlCmd::Color(ref s) if s == "rainbow"));
    }

    #[test]
    fn parse_status() {
        assert!(matches!(
            parse_cmd(r#"{"cmd":"STATUS"}"#),
            ControlCmd::Status
        ));
    }

    #[test]
    fn parse_ping() {
        assert!(matches!(parse_cmd(r#"{"cmd":"PING"}"#), ControlCmd::Ping));
    }

    #[test]
    fn parse_peer_join() {
        let cmd = parse_cmd(r#"{"cmd":"PEER-JOIN","arg":"abc"}"#);
        assert!(matches!(cmd, ControlCmd::PeerJoin { ref session_id } if session_id == "abc"));
    }

    #[test]
    fn parse_peer_leave() {
        assert!(matches!(
            parse_cmd(r#"{"cmd":"PEER-LEAVE"}"#),
            ControlCmd::PeerLeave
        ));
    }

    #[test]
    fn parse_peer_list() {
        assert!(matches!(
            parse_cmd(r#"{"cmd":"PEER-LIST"}"#),
            ControlCmd::PeerList
        ));
    }

    #[test]
    fn parse_claim_leader() {
        assert!(matches!(
            parse_cmd(r#"{"cmd":"CLAIM-LEADER"}"#),
            ControlCmd::ClaimLeader
        ));
    }

    #[test]
    fn parse_empty_is_unknown() {
        assert!(matches!(parse_cmd(""), ControlCmd::Unknown(_)));
    }

    #[test]
    fn parse_invalid_json() {
        let cmd = parse_cmd("not json");
        assert!(matches!(cmd, ControlCmd::Unknown(ref s) if s == "not json"));
    }

    #[test]
    fn parse_unknown_command() {
        let cmd = parse_cmd(r#"{"cmd":"FOOBAR"}"#);
        assert!(matches!(cmd, ControlCmd::Unknown(ref s) if s == "FOOBAR"));
    }

    #[test]
    fn encode_ok_response() {
        let resp = ControlResponse {
            ok: true,
            error: None,
            status: None,
            peers: None,
            claim_leader: None,
        };
        let s = encode_response(&resp);
        assert!(s.contains(r#""ok":true"#));
    }

    #[test]
    fn encode_error_response() {
        let resp = ControlResponse {
            ok: false,
            error: Some("something broke".into()),
            status: None,
            peers: None,
            claim_leader: None,
        };
        let s = encode_response(&resp);
        assert!(s.contains(r#""ok":false"#));
        assert!(s.contains("something broke"));
    }

    #[test]
    fn encode_response_ends_with_newline() {
        let resp = ControlResponse {
            ok: true,
            error: None,
            status: None,
            peers: None,
            claim_leader: None,
        };
        let s = encode_response(&resp);
        assert!(s.ends_with('\n'));
    }
}
