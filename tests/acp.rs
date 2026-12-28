use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
#[test]
fn isolated_protocol() {
    let dir = std::env::temp_dir().join(format!("bionic-test-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join(".lmstudio/apps/bionic/.internal");
    std::fs::create_dir_all(&file).unwrap();
    std::fs::write(
        file.join("ng-cloud-models.json"),
        r#"{"payload":[{"modelIdentifier":"test/glm","label":"GLM"}]}"#,
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_acp-bionic-bridge"))
        .arg("acp")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut send = |id: i32, method: &str, params: Value| -> Value {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        let result: Value = serde_json::from_str(&output.next().unwrap().unwrap()).unwrap();
        assert_eq!(result["id"], id);
        result
    };
    let init = send(1, "initialize", json!({}));
    assert_eq!(init["result"]["protocolVersion"], 1);
    assert_eq!(init["result"]["agentCapabilities"]["loadSession"], true);
    let session = send(
        2,
        "session/new",
        json!({
            "cwd":dir,
            "mcpServers":[{"name":"test","command":"/nonexistent/ignored","args":[],"env":[]}]
        }),
    );
    assert!(session["result"]["sessionId"].is_string(), "{session}");
    assert_eq!(
        session["result"]["models"]["availableModels"][1]["modelId"],
        "test/glm"
    );
    let sid = session["result"]["sessionId"].as_str().unwrap().to_owned();
    let second = send(11, "session/new", json!({}));
    assert!(second["result"]["sessionId"].is_string());
    assert_ne!(second["result"]["sessionId"], sid);
    assert_eq!(
        send(
            3,
            "session/set_model",
            json!({"sessionId":&sid,"modelId":"test/glm"})
        )["result"],
        json!({})
    );
    assert_eq!(
        send(
            4,
            "session/set_model",
            json!({"sessionId":&sid,"modelId":"absent"})
        )["error"]["code"],
        -32602
    );
    assert_eq!(
        send(
            5,
            "session/prompt",
            json!({"sessionId":&sid,"prompt":[{"type":"text","text":"A\ntest"}]})
        )["error"]["code"],
        -32000
    );
    drop(input);
    assert!(child.wait().unwrap().success());

    // Restart process and verify session/load restores persisted model and accepts legacy IDs.
    let mut child2 = Command::new(env!("CARGO_BIN_EXE_acp-bionic-bridge"))
        .arg("acp")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input2 = child2.stdin.take().unwrap();
    let mut output2 = BufReader::new(child2.stdout.take().unwrap()).lines();
    let mut send2 = |id: i32, method: &str, params: Value| -> Value {
        writeln!(
            input2,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        let result: Value = serde_json::from_str(&output2.next().unwrap().unwrap()).unwrap();
        assert_eq!(result["id"], id);
        result
    };
    let loaded = send2(
        1,
        "session/load",
        json!({"sessionId":&sid,"cwd":dir,"mcpServers":[]}),
    );
    assert_eq!(loaded["result"]["models"]["currentModelId"], "test/glm");
    let legacy = send2(
        2,
        "session/load",
        json!({"sessionId":"legacy-session-id","cwd":dir,"mcpServers":[]}),
    );
    assert_eq!(
        legacy["result"]["models"]["currentModelId"],
        "bionic-active"
    );
    drop(input2);
    assert!(child2.wait().unwrap().success());
    std::fs::remove_dir_all(dir).unwrap();
}
