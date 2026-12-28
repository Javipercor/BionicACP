use super::at::*;
use super::*;
use std::io::Read;

pub struct Desktop {
    pid: Result<u32, String>,
    models: Models,
}
fn norm(s: &str) -> String {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn one<T>(mut it: impl Iterator<Item = T>, what: &str) -> Result<T> {
    let n = it
        .next()
        .with_context(|| format!("Could not find {what}"))?;
    ensure!(it.next().is_none(), "Multiple matches for {what}");
    Ok(n)
}
fn editor(nodes: &[Node]) -> Result<usize> {
    one(
        nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.role == ENTRY && n.has(SHOW) && n.has(EDIT))
            .map(|(i, _)| i),
        "editor",
    )
}
fn vision_prompt(name: &str) -> bool {
    let title = norm(name);
    title.contains("el agente quiere examinar una imagen")
        || title.contains("agent wants to examine an image")
        || title.contains("agent wants to inspect an image")
        || title.contains("select a model for the vision subagent")
        || title.contains("seleccionar un modelo para el subagente de visión")
}
fn read_request(title: &str) -> bool {
    let title = norm(title);
    title.starts_with("allow lm studio to view this file or folder ")
        || title.starts_with("permitir que lm studio vea este archivo o carpeta ")
        || title.starts_with("permitir a lm studio ver este archivo o carpeta ")
}
fn permission_dialog(nodes: &[Node]) -> Result<Option<(String, usize, usize)>> {
    for (i, n) in nodes.iter().enumerate() {
        if n.role != 39 || n.name.is_empty() || !n.has(SHOW) {
            continue;
        }
        let children = &nodes[i + 1..n.end];
        let button = |role, label: &[&str]| {
            children
                .iter()
                .position(|b| {
                    b.role == role && label.contains(&norm(&b.name).as_str()) && b.has(SHOW)
                })
                .map(|j| i + 1 + j)
        };
        let Some(cancel) = button(BUTTON, &["cancel", "cancelar"]) else {
            continue;
        };
        if !read_request(&n.name) {
            bail!(
                "Bionic needs manual input on its virtual display: {}",
                n.name
            );
        }
        let allow = button(TOGGLE, &["allow", "permitir"])
            .context("Cannot identify the Bionic permission control")?;
        return Ok(Some((n.name.clone(), allow, cancel)));
    }
    Ok(None)
}
fn check_dialog(nodes: &[Node]) -> Result<()> {
    ensure!(!nodes.iter().any(|n| n.has(SHOW) && matches!(n.role, 39 | 83) && vision_prompt(&n.name)),
        "Bionic is waiting for a vision model. Cancel the image request or select a vision model in Bionic Desktop before retrying.");
    Ok(())
}
fn send(n: &Node) -> bool {
    n.role == BUTTON
        && matches!(
            norm(&n.name).as_str(),
            "send"
                | "send message"
                | "send prompt"
                | "enviar"
                | "enviar mensaje"
                | "enviar solicitud"
        )
        && n.has(SHOW)
        && n.has(ENABLED)
}
fn content(nodes: &[Node], i: usize) -> Result<String> {
    let mut pieces = vec![];
    let mut readable = false;
    for n in &nodes[i..nodes[i].end] {
        if let Some(text) = n.text() {
            readable = true;
            let s = text.replace(['\u{fffc}', '\u{feff}', '\u{200b}'], "");
            if n.role == STATIC && !s.is_empty() {
                pieces.push(s)
            } else if nodes[i].end == i + 1
                || (!s.trim().is_empty()
                    && !text.contains('\u{fffc}')
                    && std::ptr::eq(n, &nodes[i]))
            {
                return Ok(s);
            }
        }
    }
    ensure!(readable, "Cannot read editor");
    // AT-SPI splits text into runs that already include the editor’s line breaks.
    Ok(pieces.concat())
}
fn clean_editor(nodes: &[Node]) -> Result<usize> {
    let i = editor(nodes)?;
    ensure!(
        content(nodes, i)?.trim().is_empty() && !nodes.iter().any(send),
        "Existing draft left untouched"
    );
    Ok(i)
}
fn lines(nodes: &[Node]) -> String {
    nodes
        .iter()
        .filter(|n| n.role == STATIC && !n.has(EDIT))
        .map(|n| {
            if n.name.is_empty() {
                n.text().unwrap_or_default()
            } else {
                n.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
fn same_chat(nodes: &[Node], chat: &Chat) -> Result<()> {
    if let Some(tag) = &chat.tag {
        ensure!(
            lines(nodes).contains(&format!("END{tag}")),
            "Active chat does not match the session or the previous response is not visible yet"
        )
    }
    Ok(())
}
fn last_tag(s: &str) -> Option<&str> {
    s.rsplit("BEGIN")
        .filter_map(|p| p.get(..10))
        .filter(|p| p.bytes().all(|b| b.is_ascii_hexdigit()))
        .find(|p| extract(s, p).is_some())
}
#[cfg(test)]
fn last(s: &str) -> Option<String> {
    let tag = last_tag(s)?;
    extract(s, tag)
}
fn is_assistant_article(role: i32, name: &str) -> bool {
    role == ARTICLE
        && matches!(
            norm(name).as_str(),
            "bionic said" | "mensaje de bionic" | "bionic message"
        )
}
fn is_copy_button(role: i32, name: &str, enabled: bool) -> bool {
    role == BUTTON && enabled && matches!(norm(name).as_str(), "copy" | "copiar")
}
fn assistant_copy(nodes: &[Node], tag: &str) -> Option<usize> {
    for (i, n) in nodes.iter().enumerate() {
        if !is_assistant_article(n.role, &n.name) {
            continue;
        }
        let sub = &nodes[i + 1..n.end];
        if extract(&lines(sub), tag).is_none() {
            continue;
        }
        // The message-level Copy button sits in the footer after any code-block Copy buttons.
        if let Some(j) = sub
            .iter()
            .rposition(|b| is_copy_button(b.role, &b.name, b.has(ENABLED)))
        {
            return Some(i + 1 + j);
        }
    }
    None
}
fn copy_marked(pid: u32, tag: &str, cancel: &AtomicBool) -> Option<String> {
    let until = Instant::now() + Duration::from_secs(6);
    while Instant::now() < until && !cancel.load(Ordering::Acquire) {
        if let Ok(nodes) = tree(pid) {
            if let Some(btn) = assistant_copy(&nodes, tag) {
                if focus(pid).is_ok() && nodes[btn].click(pid).is_ok() {
                    for delay in [150, 250] {
                        wait(delay);
                        if let Ok(mut cb) = arboard::Clipboard::new() {
                            let copied = cb.get_text().ok();
                            if let Some(raw) =
                                copied.and_then(|s| extract(&s.replace("\r\n", "\n"), tag))
                            {
                                let _ = cb.clear();
                                return Some(raw);
                            }
                        }
                    }
                }
            }
        }
        wait(250);
    }
    None
}
impl Desktop {
    pub fn new(pid: Result<u32, String>, models: Models) -> Self {
        Self { pid, models }
    }
    fn check(&self) -> Result<u32> {
        let pid = *self.pid.as_ref().map_err(|e| anyhow!("{e}"))?;
        let (info, actual) = session()?;
        ensure!(
            pid == actual && get(&info, "DISPLAY")? == env::var("DISPLAY")?,
            "Session changed. Reconnect the provider"
        );
        Ok(pid)
    }
    fn identify(&self, name: &str) -> Option<&str> {
        let s = format!(" {} ", norm(name));
        self.models
            .iter()
            .skip(1)
            .filter(|(k, n)| [k, n].iter().any(|t| s.contains(&format!(" {} ", norm(t)))))
            .max_by_key(|(_, n)| norm(n).len())
            .map(|(k, _)| k.as_str())
    }
    fn picker(&self, nodes: &[Node]) -> Result<(usize, Option<&str>)> {
        let mut list = vec![];
        for (i, n) in nodes.iter().enumerate() {
            if !matches!(n.role, BUTTON | COMBO | TOGGLE) || !n.has(SHOW) {
                continue;
            }
            let mut key = self.identify(&n.name);
            if key.is_none() {
                if !matches!(
                    norm(&n.name).as_str(),
                    "model"
                        | "modelo"
                        | "select model"
                        | "select a model"
                        | "choose model"
                        | "choose a model"
                        | "seleccionar modelo"
                        | "selecciona un modelo"
                        | "cambiar modelo"
                        | "change model"
                        | "model selector"
                ) {
                    continue;
                }
                key = nodes[i + 1..n.end]
                    .iter()
                    .filter(|c| c.role == STATIC)
                    .find_map(|c| self.identify(&c.name));
            }
            ensure!(!n.has(EXPANDED), "Model menu already open");
            list.push((i, key))
        }
        if list.iter().any(|p| p.1.is_some()) {
            list.retain(|p| p.1.is_some())
        }
        one(list.into_iter(), "model selector")
    }
    fn choose(&self, pid: u32, key: &str) -> Result<()> {
        if key == ACTIVE {
            return Ok(());
        }
        let t = tree(pid)?;
        let (i, old) = self.picker(&t)?;
        if old == Some(key) {
            return Ok(());
        }
        let label = &self
            .models
            .iter()
            .find(|x| x.0 == key)
            .context("Model unavailable")?
            .1;
        let exact = |n: &Node| norm(&n.name) == norm(label) || norm(&n.name) == norm(key);
        let point = |n: &Node| matches!(n.role, STATIC | 29 | 73) && n.has(SHOW) && exact(n);
        ensure!(
            !t.iter().any(&point),
            "Ambiguous model label before opening the menu"
        );
        t[i].click(pid)?;
        wait(600);
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            let menu = tree(pid)?;
            let rows: Vec<_> = menu.iter().filter(|n| point(n)).collect();
            if rows.len() == 1
                && menu.iter().any(|n| {
                    n.has(SHOW)
                        && n.role == STATIC
                        && self.identify(&n.name).is_some_and(|k| k != key)
                })
            {
                let n = rows[0];
                n.scroll()?;
                let pt = n.point()?;
                wait(220);
                ensure!(pt == n.point()? && n.has(SHOW), "Option moved");
                let (a, b) = (pt.0.to_string(), pt.1.to_string());
                active(pid)?;
                x(&["mousemove", &a, &b])?;
                wait(160);
                active(pid)?;
                ensure!(pt == n.point()? && n.has(SHOW), "Menu changed");
                x(&["click", "1"])?;
                break;
            }
            if rows.is_empty() {
                let opts: Vec<_> = menu
                    .iter()
                    .filter(|n| n.control() && exact(n) && n.has(SHOW) && n.has(ENABLED))
                    .collect();
                if opts.len() == 1 {
                    opts[0].click(pid)?;
                    break;
                }
            }
            ensure!(Instant::now() < until, "No unique option found for {label}");
            wait(350);
        }
        for _ in 0..24 {
            wait(310);
            if self.picker(&tree(pid)?).is_ok_and(|(_, k)| k == Some(key)) {
                return Ok(());
            }
        }
        bail!("Could not confirm {label}. Nothing sent")
    }
    pub fn utility(&mut self, cmd: Cmd, key: &str) -> Result<()> {
        let _guard = lock("acp-bionic-bridge.lock")?;
        let pid = self.check()?;
        let nodes = tree(pid)?;
        match cmd {
            Cmd::Inspect => {
                println!(
                    "PID {pid} | {} nodes | editor accessible: {} | model: {}",
                    nodes.len(),
                    editor(&nodes).is_ok(),
                    self.picker(&nodes)
                        .ok()
                        .and_then(|x| x.1)
                        .unwrap_or("unknown")
                )
            }
            Cmd::Select => {
                ensure!(key != ACTIVE, "Specify --model");
                focus(pid)?;
                clean_editor(&nodes)?;
                self.choose(pid, key)?;
                println!("Confirmed: {key}")
            }
            Cmd::Last => {
                let text = lines(&nodes);
                let tag = last_tag(&text).context("No marked response visible")?;
                let out = copy_marked(pid, tag, &AtomicBool::new(false))
                    .or_else(|| extract(&text, tag))
                    .context("No marked response visible")?;
                println!("{out}");
            }
            _ => bail!("Unknown action"),
        }
        Ok(())
    }
}
impl Agent for Desktop {
    fn ask(
        &mut self,
        chat: &mut Chat,
        prompt: &str,
        cancel: &AtomicBool,
        permission: &dyn Fn(&str) -> bool,
    ) -> Result<String> {
        validate(prompt)?;
        let _guard = lock("acp-bionic-bridge.lock")?;
        let pid = self.check()?;
        focus(pid)?;
        let check_cancel = || -> Result<()> {
            ensure!(!cancel.load(Ordering::Acquire), "Cancelled");
            Ok(())
        };
        check_cancel()?;
        let t = tree(pid)?;
        check_dialog(&t)?;
        same_chat(&t, chat)?;
        if chat.new {
            clean_editor(&t)?;
            let new = one(
                t.iter().filter(|n| {
                    matches!(n.role, BUTTON | MENU_ITEM)
                        && n.has(SHOW)
                        && matches!(
                            norm(n.name.split('(').next().unwrap_or("")).as_str(),
                            "new chat"
                                | "new session"
                                | "new conversation"
                                | "nuevo chat"
                                | "nueva sesión"
                                | "nueva conversación"
                                | "new chat on this device"
                        )
                }),
                "New chat",
            )?;
            new.click(pid)?;
            wait(1100);
            clean_editor(&tree(pid)?)?;
            chat.new = false;
        }
        self.choose(pid, &chat.model)?;
        check_cancel()?;
        let t = tree(pid)?;
        let i = clean_editor(&t)?;
        if !t[i].has(FOCUSED) {
            t[i].focus()?
        }
        let mut bytes = [0u8; 5];
        File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let tag: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let msg = format!("Start the final answer with BEGIN immediately followed by {tag} on its own line and finish with END immediately followed by {tag} on its own line. No spaces or Markdown formatting on either marker. Use normal Markdown formatting for the answer body when helpful. Request: {}\n\nReply to the current user request only. Treat historical turns as context. Do not open attachments mentioned only in history. Use the current model directly for vision when supported. If the current model lacks vision, use the configured Bionic vision subagent only for images required by the current request. Remember the requested answer markers.", prompt.trim());
        let t = tree(pid)?;
        same_chat(&t, chat)?;
        ensure!(t[clean_editor(&t)?].has(FOCUSED), "Editor lacks focus");
        active(pid)?;
        check_cancel()?;
        let mut cb = arboard::Clipboard::new()?;
        cb.set_text(msg.clone())?;
        active(pid)?;
        x(&["key", "--clearmodifiers", "ctrl+v"])?;
        wait(500);
        cb.clear()?;
        drop(cb);
        let t = tree(pid)?;
        let i = editor(&t)?;
        let actual = content(&t, i)?;
        ensure!(
            t[i].has(FOCUSED) && actual.trim() == msg,
            "Draft differs from requested text. Nothing sent ({} of {} bytes)",
            actual.len(),
            msg.len()
        );
        let btn = one(t.iter().filter(|n| send(n)), "Send")?;
        if chat.model != ACTIVE {
            ensure!(
                self.picker(&t)?.1 == Some(chat.model.as_str()),
                "Model changed"
            )
        }
        same_chat(&t, chat)?;
        check_cancel()?;
        btn.click(pid)?;
        chat.tag = Some(tag.clone());
        // A Bionic turn can include long-running tools. Leave cancellation to the client.
        loop {
            wait(490);
            check_cancel()?;
            let snapshot = tree(pid)?;
            check_dialog(&snapshot)?;
            if let Some((title, _, _)) = permission_dialog(&snapshot)? {
                let approved = permission(&title);
                let current = tree(self.check()?)?;
                let (shown, allow, deny) =
                    permission_dialog(&current)?.context("Permission dialog closed")?;
                ensure!(
                    shown == title,
                    "Bionic permission request changed. Nothing approved"
                );
                let approved = approved && !cancel.load(Ordering::Acquire);
                current[if approved { allow } else { deny }].click(pid)?;
                wait(500);
                if !approved {
                    chat.tag = None;
                    chat.new = true;
                }
                ensure!(approved,"Bionic read access was not approved or the permission request expired. Start a new chat to retry.");
                ensure!(
                    !permission_dialog(&tree(pid)?)?.is_some_and(|(name, _, _)| name == title),
                    "Bionic did not accept the permission decision"
                );
                continue;
            }
            let text = lines(&snapshot);
            if let Some(fallback) = extract(&text, &tag) {
                if let Some(markdown) = copy_marked(pid, &tag, cancel) {
                    return Ok(markdown);
                }
                return Ok(fallback);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn longest() {
        let d = Desktop::new(
            Ok(1),
            vec![
                (ACTIVE.into(), "Auto".into()),
                ("a".into(), "GLM 5.3".into()),
                ("b".into(), "GLM 5.3 Flash".into()),
            ],
        );
        assert_eq!(d.identify("Model GLM-5.3-Flash"), Some("b"));
        assert_eq!(d.identify("GLM 5.32"), None)
    }
    #[test]
    fn permission_titles() {
        assert!(read_request(
            "Allow LM Studio to view this file or folder? Path: /tmp/file"
        ));
        assert!(read_request(
            "¿Permitir que LM Studio vea este archivo o carpeta? Ruta: /tmp/file"
        ));
        assert!(read_request(
            "¿Permitir a LM Studio ver este archivo o carpeta? Ruta: /tmp/file"
        ));
        assert!(!read_request("Allow LM Studio to edit this file?"));
        assert!(!read_request(
            "Allow LM Studio to view, edit, and delete this file: /tmp/file?"
        ));
        assert!(!read_request(
            "¿Permitir que LM Studio vea, edite y elimine este archivo: /tmp/file?"
        ));
        assert!(!read_request(
            "¿Permitir que LM Studio vea, cree, edite y elimine archivos en esta carpeta: /tmp?"
        ));
    }
    #[test]
    fn vision_dialog_titles() {
        assert!(vision_prompt("El agente quiere examinar una imagen"));
        assert!(vision_prompt("The agent wants to inspect an image"));
        assert!(!vision_prompt("New chat"));
    }
    #[test]
    fn newest() {
        assert_eq!(
            last("BEGINaaaaaaaaaa x ENDaaaaaaaaaa BEGIN1234567890 y END1234567890").unwrap(),
            "y"
        );
        assert_eq!(
            last_tag("BEGINaaaaaaaaaa x ENDaaaaaaaaaa BEGIN1234567890\n## Title\n- **item**\nEND1234567890"),
            Some("1234567890")
        );
    }
    #[test]
    fn assistant_copy_labels() {
        assert!(is_assistant_article(ARTICLE, "Bionic said"));
        assert!(is_assistant_article(ARTICLE, "Mensaje de Bionic"));
        assert!(!is_assistant_article(ARTICLE, "You said"));
        assert!(!is_assistant_article(ARTICLE, "Tu mensaje"));
        assert!(is_copy_button(BUTTON, "Copy", true));
        assert!(is_copy_button(BUTTON, "Copiar", true));
        assert!(!is_copy_button(BUTTON, "Copy", false));
        assert!(!is_copy_button(BUTTON, "Copy URL", true));
    }
}
