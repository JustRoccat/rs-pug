use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::{mpsc, oneshot},
    time::timeout,
};

const CMD_TIMEOUT_SECS: u64 = 5;
const RECONNECT_WAIT_MS: u64 = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MpvEvent {
    EndFile { reason: String },
}

struct Req {
    payload: Value,
    done: oneshot::Sender<Result<Value>>,
}

pub struct Mpv {
    req_tx: mpsc::UnboundedSender<Req>,
    timeout: Duration,
}

impl Mpv {
    pub fn connect(path: &str, event_tx: mpsc::UnboundedSender<MpvEvent>) -> Self {
        Self::connect_with_timeout(path, event_tx, Duration::from_secs(CMD_TIMEOUT_SECS))
    }

    fn connect_with_timeout(
        path: &str,
        event_tx: mpsc::UnboundedSender<MpvEvent>,
        timeout: Duration,
    ) -> Self {
        let (req_tx, req_rx) = mpsc::unbounded_channel();
        let path = path.to_owned();
        tokio::spawn(async move { conn_loop(&path, req_rx, event_tx).await });
        Self { req_tx, timeout }
    }

    async fn roundtrip(&self, payload: Value) -> Result<Value> {
        let (done, rx) = oneshot::channel();
        self.req_tx
            .send(Req { payload, done })
            .map_err(|_| anyhow::anyhow!("mpv task gone"))?;
        let resp = timeout(self.timeout, rx)
            .await
            .map_err(|_| anyhow::anyhow!("mpv response timeout"))?
            .map_err(|_| anyhow::anyhow!("mpv connection lost"))??;
        Ok(resp)
    }

    pub async fn cmd(&self, command: Value) -> Result<()> {
        let resp = self.roundtrip(json!({ "command": command })).await?;
        match resp.get("error").and_then(|e| e.as_str()) {
            Some("success") => Ok(()),
            Some(err) => anyhow::bail!("mpv: {err}"),
            None => anyhow::bail!("mpv: malformed response"),
        }
    }

    pub async fn get(&self, property: &str) -> Result<Value> {
        let resp = self
            .roundtrip(json!({ "command": ["get_property", property] }))
            .await?;
        if resp.get("error").and_then(|e| e.as_str()) != Some("success") {
            return Ok(Value::Null);
        }
        Ok(resp.get("data").cloned().unwrap_or(Value::Null))
    }
}

async fn conn_loop(
    path: &str,
    mut rx: mpsc::UnboundedReceiver<Req>,
    event_tx: mpsc::UnboundedSender<MpvEvent>,
) {
    loop {
        match UnixStream::connect(path).await {
            Ok(stream) => serve(stream, &mut rx, &event_tx).await,
            Err(_) => tokio::time::sleep(Duration::from_millis(RECONNECT_WAIT_MS)).await,
        }
        if rx.is_closed() {
            return;
        }
    }
}

async fn serve(
    stream: UnixStream,
    rx: &mut mpsc::UnboundedReceiver<Req>,
    event_tx: &mpsc::UnboundedSender<MpvEvent>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut pending: VecDeque<oneshot::Sender<Result<Value>>> = VecDeque::new();
    loop {
        tokio::select! {
            req = rx.recv() => {
                let Some(req) = req else { return };
                if req.done.is_closed() {
                    continue;
                }
                let mut raw = serde_json::to_vec(&req.payload).unwrap_or_default();
                raw.push(b'\n');
                if writer.write_all(&raw).await.is_err() {
                    let _ = req.done.send(Err(anyhow::anyhow!("mpv connection lost")));
                    return;
                }
                pending.push_back(req.done);
            }
            line = lines.next_line() => {
                let line = match line {
                    Ok(Some(line)) => line,
                    _ => {
                        fail_pending(&mut pending);
                        return;
                    }
                };
                let parsed: Value = match serde_json::from_str(line.trim()) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                // unsolicited events are not replies; consuming one as a reply shifts every later answer
                if parsed.get("event").is_some() {
                    if let Some(event) = mpv_event(&parsed) {
                        let _ = event_tx.send(event);
                    }
                } else if let Some(done) = pending.pop_front() {
                    let _ = done.send(Ok(parsed));
                }
            }
        }
    }
}

fn fail_pending(pending: &mut VecDeque<oneshot::Sender<Result<Value>>>) {
    for done in pending.drain(..) {
        let _ = done.send(Err(anyhow::anyhow!("mpv connection lost")));
    }
}

fn mpv_event(parsed: &Value) -> Option<MpvEvent> {
    if parsed.get("event").and_then(|e| e.as_str()) != Some("end-file") {
        return None;
    }
    let reason = parsed
        .get("reason")
        .and_then(|r| r.as_str())
        .unwrap_or("unknown")
        .to_owned();
    Some(MpvEvent::EndFile { reason })
}

pub fn parse_bool(data: &Value) -> Result<bool> {
    data.as_bool().context("mpv: expected bool property")
}

pub fn parse_bool_opt(data: &Value) -> Option<bool> {
    data.as_bool()
}

pub fn parse_number_opt(data: &Value) -> Option<f64> {
    data.as_f64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    async fn fake_mpv(path: String, script: Vec<String>) {
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        for reply in script {
            let line = lines.next_line().await.unwrap().unwrap();
            assert!(line.contains("command"), "unexpected payload: {line}");
            writer
                .write_all(format!("{reply}\n").as_bytes())
                .await
                .unwrap();
        }
    }

    fn sock(name: &str) -> String {
        std::env::temp_dir()
            .join(format!(
                "rs-pug-mpv-test-{name}-{}.sock",
                std::process::id()
            ))
            .to_string_lossy()
            .into_owned()
    }

    #[tokio::test]
    async fn cmd_ok_and_get_data() {
        let path = sock("ok");
        let server = tokio::spawn(fake_mpv(
            path.clone(),
            vec![
                r#"{"error":"success"}"#.to_owned(),
                r#"{"data":70.0,"error":"success"}"#.to_owned(),
            ],
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (_evt_tx, mut evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, _evt_tx);
        mpv.cmd(json!(["set_property", "volume", 70]))
            .await
            .unwrap();
        let data = mpv.get("volume").await.unwrap();
        assert_eq!(data, json!(70.0));
        assert!(evt_rx.try_recv().is_err());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn cmd_error_surfaces() {
        let path = sock("err");
        let server = tokio::spawn(fake_mpv(
            path.clone(),
            vec![r#"{"error":"invalid parameter"}"#.to_owned()],
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (evt_tx, _evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, evt_tx);
        let err = mpv.cmd(json!(["bogus"])).await.unwrap_err();
        assert!(err.to_string().contains("invalid parameter"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn event_arrives_between_responses() {
        let path = sock("evt");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            lines.next_line().await.unwrap().unwrap();
            writer
                .write_all(b"{\"event\":\"end-file\",\"reason\":\"error\"}\n")
                .await
                .unwrap();
            writer
                .write_all(b"{\"error\":\"success\"}\n")
                .await
                .unwrap();
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (evt_tx, mut evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, evt_tx);
        mpv.cmd(json!(["loadfile", "u", "replace"])).await.unwrap();
        let event = timeout(Duration::from_secs(2), evt_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            event,
            MpvEvent::EndFile {
                reason: "error".to_owned()
            }
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unsolicited_event_does_not_consume_reply() {
        let path = sock("evt-before-reply");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            lines.next_line().await.unwrap().unwrap();
            writer
                .write_all(b"{\"event\":\"start-file\"}\n")
                .await
                .unwrap();
            writer
                .write_all(b"{\"error\":\"success\"}\n")
                .await
                .unwrap();
            lines.next_line().await.unwrap().unwrap();
            writer
                .write_all(b"{\"data\":42.0,\"error\":\"success\"}\n")
                .await
                .unwrap();
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (evt_tx, _evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, evt_tx);
        mpv.cmd(json!(["cycle", "pause"])).await.unwrap();
        assert_eq!(mpv.get("volume").await.unwrap(), json!(42.0));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn timed_out_request_is_not_executed_on_reconnect() {
        let path = sock("stale-req");
        let _ = std::fs::remove_file(&path);
        let (evt_tx, _evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect_with_timeout(&path, evt_tx, Duration::from_millis(200));
        assert!(mpv.cmd(json!(["cycle", "pause"])).await.is_err());
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            assert!(
                timeout(Duration::from_millis(800), lines.next_line())
                    .await
                    .is_err(),
                "stale request was executed"
            );
            lines.next_line().await.unwrap().unwrap();
            writer
                .write_all(b"{\"error\":\"success\"}\n")
                .await
                .unwrap();
        });
        tokio::time::sleep(Duration::from_millis(1500)).await;
        mpv.cmd(json!(["cycle", "mute"])).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn reconnects_after_drop() {
        let path = sock("re");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let killer = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            drop(stream);
        });
        let (evt_tx, _evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, evt_tx);
        killer.await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            lines.next_line().await.unwrap().unwrap();
            writer
                .write_all(b"{\"error\":\"success\"}\n")
                .await
                .unwrap();
        });
        mpv.cmd(json!(["cycle", "pause"])).await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn unavailable_property_returns_null() {
        let path = sock("unavail");
        let server = tokio::spawn(fake_mpv(
            path.clone(),
            vec![r#"{"error":"property unavailable"}"#.to_owned()],
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (evt_tx, _evt_rx) = mpsc::unbounded_channel();
        let mpv = Mpv::connect(&path, evt_tx);
        assert_eq!(mpv.get("time-pos").await.unwrap(), Value::Null);
        server.await.unwrap();
    }
}
