use super::*;
pub type Models = Vec<(String, String)>;
pub const ACTIVE: &str = "bionic-active";
pub fn resolve(models: &Models, s: &str) -> Result<String> {
    models
        .iter()
        .find(|(k, n)| k == s || n.eq_ignore_ascii_case(s))
        .map(|x| x.0.clone())
        .context("Unknown model. Run acp-bionic-bridge models")
}
#[cfg(test)]
pub fn extract(text: &str, tag: &str) -> Option<String> {
    let a = format!("BEGIN{tag}");
    let b = format!("END{tag}");
    if text.matches(&a).count() != 1 || text.matches(&b).count() != 1 {
        return None;
    }
    let content = text.split_once(&a)?.1.split_once(&b)?.0.trim();
    (!content.is_empty()).then(|| content.to_string())
}
pub fn sanitize(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace(['\r', '\u{0085}'], "\n")
        .chars()
        .filter(|&c| {
            (!c.is_control() || matches!(c, '\n' | '\t'))
                && !matches!(c, '\u{fffc}' | '\u{feff}' | '\u{200b}')
        })
        .collect()
}
pub fn validate(s: &str) -> Result<()> {
    ensure!(
        !s.trim().is_empty()
            && !s
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
        "Empty input or unsupported control character"
    );
    Ok(())
}
#[derive(Clone)]
pub struct Chat {
    pub model: String,
    pub new: bool,
    pub tag: Option<String>,
    pub title: Option<String>,
    pub cwd: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    pub title: String,
    pub kind: String,
    pub options: Vec<PermissionOption>,
}
pub trait Agent {
    fn ask(
        &mut self,
        chat: &mut Chat,
        prompt: &str,
        cancel: &AtomicBool,
        permission: &dyn Fn(PermissionRequest) -> Option<String>,
    ) -> Result<String>;
}
fn emit(v: Value) -> Result<()> {
    let mut o = io::stdout().lock();
    writeln!(o, "{v}")?;
    o.flush()?;
    Ok(())
}
fn reply(id: &Value, r: Value) -> Result<()> {
    emit(json!({"jsonrpc":"2.0","id":id,"result":r}))
}
fn error(id: &Value, code: i32, msg: &str) -> Result<()> {
    emit(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}))
}
fn text(p: &Value) -> Result<String> {
    let parts = p["prompt"].as_array().context("Missing prompt")?;
    let mut out = vec![];
    for x in parts {
        ensure!(x["type"] == "text", "Only text is supported");
        out.push(x["text"].as_str().context("Invalid text block")?)
    }
    let s = sanitize(&out.join("\n"));
    validate(&s)?;
    Ok(s)
}
fn clean_cwd(p: &Value) -> Option<String> {
    let raw = p["cwd"].as_str()?;
    let s = sanitize(raw);
    let trimmed = s.trim();
    (!trimmed.is_empty() && std::path::Path::new(trimmed).is_absolute()).then(|| trimmed.to_owned())
}
fn load_sessions(path: Option<&std::path::Path>) -> std::collections::HashMap<String, Chat> {
    let mut out = std::collections::HashMap::new();
    let Some(path) = path else {
        return out;
    };
    let Ok(bytes) = std::fs::read(path) else {
        return out;
    };
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
        return out;
    };
    for (k, v) in map {
        let Some(model) = v["model"].as_str() else {
            continue;
        };
        out.insert(
            k,
            Chat {
                model: model.to_owned(),
                new: v["new"].as_bool().unwrap_or(true),
                tag: v["tag"].as_str().map(str::to_owned),
                title: v["title"].as_str().map(str::to_owned),
                cwd: v["cwd"].as_str().map(str::to_owned),
            },
        );
    }
    out
}
fn save_sessions(
    path: Option<&std::path::Path>,
    sessions: &std::collections::HashMap<String, Chat>,
) {
    let Some(path) = path else {
        return;
    };
    let mut map = serde_json::Map::new();
    for (k, c) in sessions {
        map.insert(
            k.clone(),
            json!({
                "model": c.model,
                "new": c.new,
                "tag": c.tag,
                "title": c.title,
                "cwd": c.cwd,
            }),
        );
    }
    if let Ok(bytes) = serde_json::to_vec(&Value::Object(map)) {
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, bytes).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
            }
            let _ = std::fs::rename(&tmp, path);
        }
    }
}
pub fn serve(
    mut agent: impl Agent + Send + 'static,
    models: Models,
    template: Chat,
    store: Option<std::path::PathBuf>,
) -> Result<()> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(serde_json::from_str::<Value>(&line)).is_err() {
                break;
            }
        }
    });
    let prefix = format!(
        "acp-bionic-bridge-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    let mut sessions = load_sessions(store.as_deref());
    let mut created = 0u64;
    let cancel = Arc::new(AtomicBool::new(false));
    let (jobs, queue) = mpsc::channel::<(Chat, String)>();
    let (done, results) = mpsc::channel();
    let stop = cancel.clone();
    let (requests, permissions) =
        mpsc::channel::<(PermissionRequest, mpsc::Sender<Option<String>>)>();
    let mut approval: Option<(String, mpsc::Sender<Option<String>>, std::time::Instant)> = None;
    let mut sequence = 0u64;

    std::thread::spawn(move || {
        while let Ok((mut chat, s)) = queue.recv() {
            let result = agent.ask(&mut chat, &s, &stop, &|req| {
                let (answer, rx) = mpsc::channel();
                requests
                    .send((req, answer))
                    .ok()
                    .and_then(|()| rx.recv().ok())
                    .flatten()
            });
            if done.send((chat, result)).is_err() {
                break;
            }
        }
    });
    let mut pending: Option<(Value, String)> = None;
    loop {
        if let Some((id, sid)) = &pending {
            if let Ok((req, answer)) = permissions.try_recv() {
                sequence += 1;
                let key = format!("permission-{prefix}-{sequence}");
                let options: Vec<_> = req
                    .options
                    .iter()
                    .map(|o| json!({"optionId": o.id, "name": o.name, "kind": o.kind}))
                    .collect();
                emit(json!({
                    "jsonrpc": "2.0",
                    "id": key,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": sid,
                        "toolCall": {
                            "toolCallId": key,
                            "title": req.title,
                            "kind": req.kind,
                            "status": "pending"
                        },
                        "options": options
                    }
                }))?;
                approval = Some((key, answer, std::time::Instant::now()));
            }
            if cancel.load(Ordering::Acquire)
                || approval
                    .as_ref()
                    .is_some_and(|(_, _, start)| start.elapsed() >= Duration::from_secs(90))
            {
                approval.take();
            }
            match results.try_recv() {
                Ok((chat, result)) => {
                    sessions.insert(sid.clone(), chat);
                    save_sessions(store.as_deref(), &sessions);
                    if cancel.load(Ordering::Acquire) {
                        reply(id, json!({"stopReason":"cancelled"}))?
                    } else {
                        match result {
                            Ok(s) => {
                                emit(
                                    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":s}}}}),
                                )?;
                                reply(id, json!({"stopReason":"end_turn"}))?
                            }
                            Err(e) => error(id, -32000, &format!("{e:#}"))?,
                        }
                    }
                    pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => bail!("Worker stopped"),
                _ => (),
            }
        }
        let q = match rx.recv_timeout(Duration::from_millis(if pending.is_some() {
            25
        } else {
            30000
        })) {
            Ok(Ok(q)) => q,
            Ok(Err(_)) => {
                error(&Value::Null, -32700, "Invalid JSON")?;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => {
                cancel.store(true, Ordering::Release);
                break;
            }
        };
        let p = &q["params"];
        let id = &q["id"];
        if q.get("method").is_none() {
            if approval
                .as_ref()
                .is_some_and(|(key, _, _)| id == key.as_str())
            {
                let (_, answer, _) = approval.take().unwrap();
                let outcome = &q["result"]["outcome"];
                let chosen = (q.get("error").is_none() && outcome["outcome"] == "selected")
                    .then(|| outcome["optionId"].as_str().map(str::to_owned))
                    .flatten();
                let _ = answer.send(chosen);
            }
            continue;
        }
        let m = q["method"].as_str().unwrap_or("");
        let sid = p["sessionId"].as_str().unwrap_or_default();
        if m == "session/cancel" && pending.as_ref().is_some_and(|(_, active)| active == sid) {
            cancel.store(true, Ordering::Release);
            continue;
        }
        if id.is_null() {
            continue;
        }
        match m {
            "initialize" => reply(
                id,
                json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{}},"agentInfo":{"name":"acp-bionic-bridge","version":env!("CARGO_PKG_VERSION")},"authMethods":[]}),
            )?,
            "session/new" => {
                // T3 may supply MCP servers automatically. Desktop owns its tools.
                // Never execute or forward client-provided server definitions.
                created += 1;
                let sid = format!("{prefix}-{created}");
                let mut chat = template.clone();
                // Only the first session can explicitly adopt the visible chat.
                chat.new |= created > 1;
                chat.cwd = clean_cwd(p).or(chat.cwd);
                sessions.insert(sid.clone(), chat);
                save_sessions(store.as_deref(), &sessions);
                let list: Vec<_> = models
                    .iter()
                    .map(|(k, n)| json!({"modelId":k,"name":n}))
                    .collect();
                reply(
                    id,
                    json!({"sessionId":sid,"models":{"currentModelId":template.model,"availableModels":list}}),
                )?
            }
            "session/load" => {
                if sid.is_empty() {
                    error(id, -32602, "Missing sessionId")?;
                    continue;
                }
                let req_cwd = clean_cwd(p);
                if !sessions.contains_key(sid) {
                    let disk = load_sessions(store.as_deref());
                    let mut chat = disk.get(sid).cloned().unwrap_or_else(|| {
                        let mut fresh = template.clone();
                        fresh.new = true;
                        fresh.tag = None;
                        fresh.title = None;
                        fresh
                    });
                    if resolve(&models, &chat.model).is_err() {
                        chat.model = template.model.clone();
                    }
                    if let Some(cwd) = req_cwd {
                        chat.cwd = Some(cwd);
                    }
                    sessions.insert(sid.to_owned(), chat);
                    save_sessions(store.as_deref(), &sessions);
                } else if let Some(cwd) = req_cwd {
                    sessions.get_mut(sid).unwrap().cwd = Some(cwd);
                    save_sessions(store.as_deref(), &sessions);
                }
                let current = sessions[sid].model.clone();
                let list: Vec<_> = models
                    .iter()
                    .map(|(k, n)| json!({"modelId":k,"name":n}))
                    .collect();
                reply(
                    id,
                    json!({"models":{"currentModelId":current,"availableModels":list}}),
                )?
            }
            "session/set_model" | "session/prompt"
                if !sessions.contains_key(sid) || pending.is_some() =>
            {
                error(id, -32602, "Unknown or busy session")?
            }
            "session/set_model" => match resolve(&models, p["modelId"].as_str().unwrap_or("")) {
                Ok(k) => {
                    sessions.get_mut(sid).unwrap().model = k;
                    save_sessions(store.as_deref(), &sessions);
                    reply(id, json!({}))?
                }
                Err(e) => error(id, -32602, &e.to_string())?,
            },
            "session/prompt" => match text(p) {
                Ok(s) => {
                    cancel.store(false, Ordering::Release);
                    jobs.send((sessions[sid].clone(), s))
                        .map_err(|_| anyhow::anyhow!("Worker unavailable"))?;
                    pending = Some((id.clone(), sid.to_owned()))
                }
                Err(e) => error(id, -32602, &e.to_string())?,
            },
            _ => error(id, -32601, "Method not found")?,
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn markers() {
        assert_eq!(
            extract("other BEGINabc hello\nworld ENDabc", "abc").unwrap(),
            "hello\nworld"
        );
        assert!(extract("BEGINabc BEGINabc ENDabc", "abc").is_none());
        assert!(extract("BEGINab", "ab").is_none())
    }
    #[test]
    fn blocks() {
        assert_eq!(
            text(&json!({"prompt":[{"type":"text","text":"á\r\nb"}]})).unwrap(),
            "á\nb"
        );
        assert_eq!(
            text(&json!({"prompt":[{"type":"text","text":"step 1\rstep 2\x1b\u{feff}\0\tok"}]}))
                .unwrap(),
            "step 1\nstep 2\tok"
        );
        assert!(text(&json!({"prompt":[{"type":"text","text":"\r\x1b\0  "}]})).is_err());
        assert!(text(&json!({"prompt":[{"type":"image"}]})).is_err());
        assert!(validate("").is_err());
        assert!(validate("a\0b").is_err());
    }
    #[test]
    fn large_prompts_pass_through() {
        let input = "🦀".repeat(100_000);
        assert!(validate(&input).is_ok());
        let joined =
            text(&json!({"prompt":[{"type":"text","text":input},{"type":"text","text":"end"}]}))
                .unwrap();
        assert_eq!(joined, format!("{input}\nend"));
    }
}

#[cfg(test)]
mod mock_acp {
    use super::*;
    struct Echo;
    impl Agent for Echo {
        fn ask(
            &mut self,
            c: &mut Chat,
            s: &str,
            stop: &AtomicBool,
            _: &dyn Fn(PermissionRequest) -> Option<String>,
        ) -> Result<String> {
            if s == "wait" {
                for _ in 0..100 {
                    if stop.load(Ordering::Acquire) {
                        bail!("cancelled")
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            Ok(format!("{}:{}", c.model, s))
        }
    }
    #[test]
    fn bridge() {
        if std::env::var_os("BIONIC_TEST_CHILD").is_some() {
            serve(
                Echo,
                vec![
                    ("test".into(), "Test".into()),
                    ("other".into(), "Other".into()),
                ],
                Chat {
                    model: "test".into(),
                    new: true,
                    tag: None,
                    title: None,
                    cwd: None,
                },
                None,
            )
            .unwrap();
            return;
        }
        use std::process::Stdio;
        let mut proc = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "protocol::mock_acp::bridge", "--nocapture"])
            .env("BIONIC_TEST_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = proc.stdin.take().unwrap();
        let mut lines = io::BufReader::new(proc.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .filter_map(|s| serde_json::from_str::<Value>(&s).ok());
        writeln!(input, "{}", json!({"method":"session/new","id":1})).unwrap();
        let sid = lines.next().unwrap()["result"]["sessionId"].clone();
        writeln!(input, "{}", json!({"method":"session/new","id":4})).unwrap();
        let second = lines.next().unwrap()["result"]["sessionId"].clone();
        assert_ne!(sid, second);
        writeln!(input,"{}",json!({"method":"session/set_model","id":5,"params":{"sessionId":second,"modelId":"other"}})).unwrap();
        assert_eq!(lines.next().unwrap()["result"], json!({}));
        for (target, expected) in [(&second, "other:ping"), (&sid, "test:ping")] {
            writeln!(input,"{}",json!({"method":"session/prompt","id":6,"params":{"sessionId":target,"prompt":[{"type":"text","text":"ping"}]}})).unwrap();
            let update = lines.next().unwrap();
            assert_eq!(update["params"]["sessionId"], *target);
            assert_eq!(update["params"]["update"]["content"]["text"], expected);
            assert_eq!(lines.next().unwrap()["result"]["stopReason"], "end_turn");
        }
        for (i, p) in [(2, "hello"), (3, "wait")] {
            writeln!(input,"{}",json!({"id":i,"method":"session/prompt","params":{"sessionId":sid,"prompt":[{"type":"text","text":p}]}})).unwrap();
            if i == 2 {
                assert_eq!(
                    lines.next().unwrap()["params"]["update"]["content"]["text"],
                    "test:hello"
                );
                assert_eq!(lines.next().unwrap()["result"]["stopReason"], "end_turn")
            } else {
                writeln!(
                    input,
                    "{}",
                    json!({"method":"session/cancel","params":{"sessionId":sid}})
                )
                .unwrap();
                assert_eq!(lines.next().unwrap()["result"]["stopReason"], "cancelled")
            }
        }
        drop(input);
        assert!(proc.wait().unwrap().success());
    }
}
