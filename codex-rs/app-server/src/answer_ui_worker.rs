//! Private, line-delimited JSON-RPC on inherited pipes. No network, session
//! or model state. The bridge owns the source of truth and can restart us.
use codex_answer_ui::{Update, ViewStream};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::io::{self, BufRead, Read, Write};

const MAX_LINE: u64 = 64 << 20;
const MAX_STREAMS: usize = 256;

#[derive(Deserialize)]
struct Request {
    id: u64,
    method: Method,
    params: Params,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Method {
    Append,
    Replace,
    Finish,
    Cancel,
    Complete,
}

#[derive(Deserialize)]
struct Params {
    stream: String,
    #[serde(default)]
    text: String,
}

#[derive(Default)]
struct Worker {
    streams: HashMap<String, ViewStream>,
}

impl Worker {
    fn apply(&mut self, method: Method, params: Params) -> Option<Update> {
        let Params { stream, text } = params;
        match method {
            Method::Replace => {
                if self.streams.len() >= MAX_STREAMS && !self.streams.contains_key(&stream) {
                    return None;
                }
                let mut compiler = ViewStream::default();
                let update = compiler.project(text, /*finish*/ false);
                self.streams.insert(stream, compiler);
                Some(update)
            }
            Method::Append => Some(
                self.streams
                    .get_mut(&stream)?
                    .project(text, /*finish*/ false),
            ),
            Method::Finish | Method::Cancel => {
                Some(self.streams.remove(&stream)?.project(text, /*finish*/ true))
            }
            Method::Complete => {
                self.streams.remove(&stream);
                Some(Update {
                    reset: true,
                    ..ViewStream::default().project(text, /*finish*/ true)
                })
            }
        }
    }
}

pub(super) fn run() -> anyhow::Result<()> {
    let mut worker = Worker::default();
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        anyhow::ensure!(line.last() == Some(&b'\n'), "invalid answer frame");
        let Request { id, method, params } = serde_json::from_slice(&line)?;
        let response = match worker.apply(method, params) {
            Some(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            None => {
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"stream unavailable"}})
            }
        };
        serde_json::to_writer(&mut output, &response)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}
