use super::at::*;
use super::*;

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
struct ActiveDialog {
    request: PermissionRequest,
    targets: Vec<(String, usize)>,
    cancel: usize,
}
fn opt(id: &str, name: &str, kind: &str) -> PermissionOption {
    PermissionOption {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
    }
}
fn read_request(title: &str) -> bool {
    let title = norm(title);
    title.starts_with("allow lm studio to view this file or folder ")
        || title.starts_with("permitir que lm studio vea este archivo o carpeta ")
        || title.starts_with("permitir a lm studio ver este archivo o carpeta ")
}
fn shell_mode_prompt(text: &str) -> bool {
    let t = norm(text);
    t.contains("do you want to allow agents to run shell commands")
        || t.contains("your agent wants to run shell commands")
        || t.contains("quieres permitir que los agentes ejecuten comandos de shell")
        || t.contains("tu agente quiere ejecutar comandos de shell")
}
fn shell_command_prompt(text: &str) -> bool {
    let t = norm(text);
    t.contains("confirm shell command")
        || t.contains("confirm potentially destructive shell command")
        || t.contains("bionic wants to run this command")
        || t.contains("bionic wants to run a command")
        || t.contains("confirmar comando de shell")
        || t.contains("bionic quiere ejecutar este comando")
        || t.contains("bionic quiere ejecutar un comando")
}
fn visible_text(nodes: &[Node]) -> String {
    nodes
        .iter()
        .filter(|n| n.role == STATIC && n.has(SHOW))
        .map(|n| {
            if n.name.is_empty() {
                n.text().unwrap_or_default()
            } else {
                n.name.clone()
            }
        })
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn shell_mode_dialog(nodes: &[Node]) -> Option<ActiveDialog> {
    // Scan in reverse so the innermost matching container wins.
    for (i, n) in nodes.iter().enumerate().rev() {
        if !matches!(n.role, SECTION | PANEL) || !n.has(SHOW) {
            continue;
        }
        let children = &nodes[i + 1..n.end];
        let cancel = children
            .iter()
            .position(|b| {
                b.role == BUTTON
                    && matches!(norm(&b.name).as_str(), "cancel" | "cancelar")
                    && b.has(SHOW)
            })
            .map(|j| i + 1 + j);
        let Some(cancel) = cancel else {
            continue;
        };
        let summary = visible_text(children);
        if !shell_mode_prompt(&summary) {
            continue;
        }
        let find_btn = |pred: &dyn Fn(&str) -> bool| {
            children
                .iter()
                .position(|b| b.role == BUTTON && b.has(SHOW) && pred(&norm(&b.name)))
                .map(|j| i + 1 + j)
        };
        let auto =
            find_btn(&|s| s.starts_with("auto review") || s.starts_with("revisión automática"));
        let manual =
            find_btn(&|s| s.starts_with("manual review") || s.starts_with("revisión manual"));
        let no = find_btn(&|s| {
            s.contains("do not allow the agent to use shell commands")
                || s.contains("no permitir que el agente use comandos de shell")
                || s.contains("don t allow shell commands")
                || s.contains("no permitir comandos de shell")
        });
        let mut options = vec![opt("deny", "Cancel request", "reject_once")];
        let mut targets = vec![];
        if let Some(idx) = no {
            options.push(opt("no", "Don't allow shell commands", "reject_always"));
            targets.push(("no".into(), idx));
        }
        if let Some(idx) = manual {
            options.push(opt("manual", "Manual Review", "allow_once"));
            targets.push(("manual".into(), idx));
        }
        if let Some(idx) = auto {
            options.push(opt("auto", "Auto Review (Recommended)", "allow_always"));
            targets.push(("auto".into(), idx));
        }
        if targets.is_empty() {
            continue;
        }
        return Some(ActiveDialog {
            request: PermissionRequest {
                title: "Allow Bionic agents to run shell commands?".into(),
                kind: "execute".into(),
                options,
            },
            targets,
            cancel,
        });
    }
    None
}
fn is_shell_approve_button(role: i32, name: &str) -> bool {
    matches!(role, BUTTON | TOGGLE)
        && matches!(
            norm(name).as_str(),
            "yes"
                | "sí"
                | "si"
                | "allow once"
                | "permitir una vez"
                | "allow"
                | "permitir"
                | "approve"
                | "aprobar"
                | "run"
                | "ejecutar"
        )
}
fn shell_command_dialog(nodes: &[Node]) -> Option<ActiveDialog> {
    for (i, n) in nodes.iter().enumerate().rev() {
        if !matches!(n.role, SECTION | PANEL) || !n.has(SHOW) {
            continue;
        }
        let children = &nodes[i + 1..n.end];
        let cancel = children
            .iter()
            .position(|b| {
                b.role == BUTTON
                    && b.has(SHOW)
                    && matches!(
                        norm(&b.name).as_str(),
                        "cancel" | "cancelar" | "deny" | "rechazar"
                    )
            })
            .or_else(|| {
                children.iter().position(|b| {
                    matches!(b.role, BUTTON | TOGGLE)
                        && b.has(SHOW)
                        && matches!(
                            norm(&b.name).as_str(),
                            "no tell the agent to do something else"
                                | "no pedir al agente que haga otra cosa"
                        )
                })
            })
            .map(|j| i + 1 + j);
        let Some(cancel) = cancel else {
            continue;
        };
        let body = visible_text(children);
        let summary = if body.is_empty() {
            n.name.clone()
        } else {
            body
        };
        if !shell_command_prompt(&summary) && !shell_command_prompt(&n.name) {
            continue;
        }
        let Some(allow) = children
            .iter()
            .position(|b| b.has(SHOW) && is_shell_approve_button(b.role, &b.name))
            .map(|j| i + 1 + j)
        else {
            continue;
        };
        let title: String = summary.trim().chars().take(320).collect();
        return Some(ActiveDialog {
            request: PermissionRequest {
                title,
                kind: "execute".into(),
                options: vec![
                    opt("deny", "Cancel request", "reject_once"),
                    opt("allow", "Approve in Bionic", "allow_once"),
                ],
            },
            targets: vec![("allow".into(), allow)],
            cancel,
        });
    }
    None
}
fn permission_dialog(nodes: &[Node]) -> Result<Option<ActiveDialog>> {
    if let Some(d) = shell_mode_dialog(nodes) {
        return Ok(Some(d));
    }
    if let Some(d) = shell_command_dialog(nodes) {
        return Ok(Some(d));
    }
    for (i, n) in nodes.iter().enumerate() {
        if n.role != PANEL || n.name.is_empty() || !n.has(SHOW) {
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
        return Ok(Some(ActiveDialog {
            request: PermissionRequest {
                title: n.name.clone(),
                kind: "read".into(),
                options: vec![
                    opt("deny", "Cancel request", "reject_once"),
                    opt("allow", "Allow in Bionic", "allow_once"),
                ],
            },
            targets: vec![("allow".into(), allow)],
            cancel,
        }));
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
fn clean_tab_title(name: &str) -> String {
    let mut s = name.trim();
    for suffix in ["Requiere una acción", "Needs action"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim();
        }
    }
    s.to_owned()
}
fn active_tab(nodes: &[Node]) -> Option<String> {
    nodes
        .iter()
        .find(|n| n.role == PAGE_TAB && n.has(SELECTED) && !n.name.trim().is_empty())
        .map(|n| clean_tab_title(&n.name))
        .filter(|s| !s.is_empty())
}
fn is_placeholder_title(title: &str) -> bool {
    matches!(
        norm(title).as_str(),
        "new chat"
            | "nuevo chat"
            | "new session"
            | "nueva sesión"
            | "unnamed session"
            | "sesión sin nombre"
            | "untitled session"
            | "sesión sin título"
    )
}
fn real_tab_title(nodes: &[Node]) -> Option<String> {
    active_tab(nodes).filter(|t| !is_placeholder_title(t))
}
fn fingerprint(s: &str) -> Option<String> {
    let n = norm(s);
    let fp: String = n.chars().take(80).collect();
    let fp = fp.trim().to_owned();
    (!fp.is_empty()).then_some(fp)
}
fn find_chat_control(nodes: &[Node], title: &str) -> Option<usize> {
    let wanted = norm(title);
    if wanted.is_empty() {
        return None;
    }
    if let Some(i) = nodes.iter().position(|n| {
        n.role == PAGE_TAB && n.has(ENABLED) && norm(&clean_tab_title(&n.name)) == wanted
    }) {
        return Some(i);
    }
    let select_en = format!("select session {wanted}");
    let select_es = format!("seleccionar sesión {wanted}");
    nodes.iter().position(|n| {
        n.role == BUTTON
            && n.has(ENABLED)
            && matches!(norm(&n.name).as_str(), s if s == select_en || s == select_es)
    })
}
fn same_chat(nodes: &[Node], chat: &Chat) -> Result<()> {
    if let Some(fp) = &chat.tag {
        if let Some(title) = &chat.title {
            if fp.len() < 16
                && !is_placeholder_title(title)
                && find_chat_control(nodes, title).is_some()
            {
                ensure!(
                    active_tab(nodes).as_deref() == Some(title.as_str()),
                    "Active chat does not match the session or the previous response is not visible yet"
                );
            }
        }
        ensure!(
            norm(&lines(nodes)).contains(fp),
            "Active chat does not match the session or the previous response is not visible yet"
        );
    } else if let Some(title) = &chat.title {
        if !is_placeholder_title(title) {
            ensure!(
                active_tab(nodes).as_deref() == Some(title.as_str()),
                "Active chat does not match the session or the previous response is not visible yet"
            );
        }
    }
    Ok(())
}
fn ensure_chat(pid: u32, nodes: Vec<Node>, chat: &Chat) -> Result<Vec<Node>> {
    if same_chat(&nodes, chat).is_ok() {
        return Ok(nodes);
    }
    if let Some(title) = &chat.title {
        if let Some(idx) = find_chat_control(&nodes, title) {
            nodes[idx].click(pid)?;
            wait(600);
            let switched = tree(pid)?;
            if same_chat(&switched, chat).is_ok() {
                return Ok(switched);
            }
        }
    }
    same_chat(&nodes, chat)?;
    Ok(nodes)
}
fn is_interrupt_button(n: &Node) -> bool {
    n.role == BUTTON
        && n.has(SHOW)
        && n.has(ENABLED)
        && matches!(
            norm(&n.name).as_str(),
            "interrupt" | "interrumpir" | "stop" | "detener"
        )
}
fn is_running(nodes: &[Node]) -> bool {
    nodes.iter().any(is_interrupt_button)
}
fn abort_turn(pid: u32) {
    if let Ok(nodes) = tree(pid) {
        if let Ok(Some(dialog)) = permission_dialog(&nodes) {
            let _ = nodes[dialog.cancel].click(pid);
            wait(300);
        }
    }
    if let Ok(nodes) = tree(pid) {
        if let Some(btn) = nodes.iter().find(|n| is_interrupt_button(n)) {
            let _ = btn.click(pid);
            wait(300);
        }
    }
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
fn is_fork_button(role: i32, name: &str) -> bool {
    role == BUTTON && matches!(norm(name).as_str(), "fork" | "crear una rama")
}
fn assistant_articles(nodes: &[Node]) -> Vec<usize> {
    nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| is_assistant_article(n.role, &n.name))
        .map(|(i, _)| i)
        .collect()
}
fn article_footer_copy(nodes: &[Node], idx: usize) -> Option<usize> {
    let sub = &nodes[idx + 1..nodes[idx].end];
    if !sub.iter().any(|b| is_fork_button(b.role, &b.name)) {
        return None;
    }
    // The message-level Copy button sits in the footer after any code-block Copy buttons.
    sub.iter()
        .rposition(|b| is_copy_button(b.role, &b.name, b.has(ENABLED)))
        .map(|j| idx + 1 + j)
}
fn matches_article(copied: &str, rendered: &str) -> bool {
    let c = norm(copied);
    let r = norm(rendered);
    if c.is_empty() {
        return false;
    }
    let words: Vec<&str> = c.split_whitespace().take(3).collect();
    !words.is_empty() && words.iter().any(|w| r.contains(w))
}
fn copy_article(pid: u32, nodes: &[Node], idx: usize) -> Option<String> {
    let btn = article_footer_copy(nodes, idx)?;
    let rendered = lines(&nodes[idx + 1..nodes[idx].end]);
    if let Ok(mut cb) = arboard::Clipboard::new() {
        let _ = cb.clear();
    }
    if focus(pid).is_err() || nodes[btn].click(pid).is_err() {
        return None;
    }
    for delay in [150, 250] {
        wait(delay);
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(text) = cb.get_text() {
                let cleaned = text.replace("\r\n", "\n");
                if matches_article(&cleaned, &rendered) {
                    let _ = cb.clear();
                    return Some(cleaned.trim().to_owned());
                }
            }
        }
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
                let idx = *assistant_articles(&nodes)
                    .last()
                    .context("No assistant response visible")?;
                let out = copy_article(pid, &nodes, idx)
                    .unwrap_or_else(|| lines(&nodes[idx + 1..nodes[idx].end]));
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
        permission: &dyn Fn(PermissionRequest) -> Option<String>,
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
        let t = ensure_chat(pid, tree(pid)?, chat)?;
        check_dialog(&t)?;
        if chat.new {
            if editor(&t).is_ok() {
                clean_editor(&t)?;
            }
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
            chat.tag = None;
            chat.title = None;
        }
        self.choose(pid, &chat.model)?;
        check_cancel()?;
        let t = tree(pid)?;
        let i = clean_editor(&t)?;
        if !t[i].has(FOCUSED) {
            t[i].focus()?
        }
        let msg = format!(
            "{}\n\nReply to the current user request only. Treat historical turns as context. Do not open attachments mentioned only in history. Use the current model directly for vision when supported. If the current model lacks vision, use the configured Bionic vision subagent only for images required by the current request.",
            prompt.trim()
        );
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
        let before_articles = assistant_articles(&t).len();
        btn.click(pid)?;
        // A Bionic turn can include long-running tools. Leave cancellation to the client.
        let mut stable: Option<(usize, usize, u8)> = None;
        loop {
            wait(490);
            if cancel.load(Ordering::Acquire) {
                abort_turn(pid);
                if chat.tag.is_none() {
                    chat.new = true;
                }
                bail!("Cancelled");
            }
            let snapshot = tree(pid)?;
            check_dialog(&snapshot)?;
            if let Some(dialog) = permission_dialog(&snapshot)? {
                stable = None;
                let choice = permission(dialog.request.clone());
                let current = tree(self.check()?)?;
                let shown = permission_dialog(&current)?.context("Permission dialog closed")?;
                ensure!(
                    shown.request.title == dialog.request.title,
                    "Bionic permission request changed. Nothing approved"
                );
                let chosen = choice.filter(|id| id != "deny" && !cancel.load(Ordering::Acquire));
                let target = chosen.as_deref().and_then(|id| {
                    shown
                        .targets
                        .iter()
                        .find(|(k, _)| k == id)
                        .map(|(_, idx)| *idx)
                });
                current[target.unwrap_or(shown.cancel)].click(pid)?;
                wait(500);
                if target.is_none() {
                    abort_turn(pid);
                    if chat.tag.is_none() {
                        chat.new = true;
                    }
                    bail!(
                        "Bionic permission request was not approved or expired. Start a new chat to retry."
                    );
                }
                ensure!(
                    !permission_dialog(&tree(pid)?)?
                        .is_some_and(|next| next.request.title == dialog.request.title),
                    "Bionic did not accept the permission decision"
                );
                continue;
            }
            let articles = assistant_articles(&snapshot);
            let ready = !is_running(&snapshot)
                && editor(&snapshot).is_ok()
                && articles.len() > before_articles
                && articles
                    .last()
                    .is_some_and(|&idx| article_footer_copy(&snapshot, idx).is_some());
            if ready {
                let last_idx = *articles.last().unwrap();
                let shape = (articles.len(), snapshot[last_idx].end - last_idx);
                let count = match stable {
                    Some((n, span, c)) if (n, span) == shape => c + 1,
                    _ => 1,
                };
                stable = Some((shape.0, shape.1, count));
                if count >= 2 {
                    let mut parts = vec![];
                    for &idx in &articles[before_articles..] {
                        let part = copy_article(pid, &snapshot, idx)
                            .unwrap_or_else(|| lines(&snapshot[idx + 1..snapshot[idx].end]));
                        let trimmed = part.trim();
                        if !trimmed.is_empty() {
                            parts.push(trimmed.to_owned());
                        }
                    }
                    let out = parts.join("\n\n");
                    if !out.is_empty() {
                        let last_sub = &snapshot[last_idx + 1..snapshot[last_idx].end];
                        chat.tag = fingerprint(&lines(last_sub)).or_else(|| fingerprint(&out));
                        chat.title = tree(pid)
                            .ok()
                            .and_then(|n| real_tab_title(&n))
                            .or_else(|| real_tab_title(&snapshot))
                            .or_else(|| chat.title.clone());
                        return Ok(out);
                    }
                }
            } else {
                stable = None;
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
        assert!(shell_mode_prompt(
            "Tu agente quiere ejecutar comandos de shell. ¿Quieres permitir que los agentes ejecuten comandos de shell?"
        ));
        assert!(shell_mode_prompt(
            "Your agent wants to run shell commands. Do you want to allow agents to run shell commands?"
        ));
        assert!(shell_command_prompt("Confirmar comando de shell: ls -la"));
        assert!(shell_command_prompt(
            "Bionic wants to run this command, which may be dangerous or destructive."
        ));
        assert!(is_shell_approve_button(TOGGLE, "Sí"));
        assert!(is_shell_approve_button(TOGGLE, "Yes"));
        assert!(is_shell_approve_button(BUTTON, "Allow once"));
        assert!(!is_shell_approve_button(
            TOGGLE,
            "No, pedir al agente que haga otra cosa"
        ));
        assert!(!shell_mode_prompt("Allow LM Studio to edit this file?"));
    }
    #[test]
    fn vision_dialog_titles() {
        assert!(vision_prompt("El agente quiere examinar una imagen"));
        assert!(vision_prompt("The agent wants to inspect an image"));
        assert!(!vision_prompt("New chat"));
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
        assert!(is_fork_button(BUTTON, "Fork"));
        assert!(is_fork_button(BUTTON, "Crear una rama"));
        assert!(!is_fork_button(BUTTON, "Copy"));
        assert!(matches_article("## Demo\n\n- **Bold**", "Demo\nBold"));
        assert!(!matches_article(
            "stale clipboard",
            "completely different answer"
        ));
        assert_eq!(clean_tab_title("Saludo Requiere una acción"), "Saludo");
        assert_eq!(clean_tab_title("Demo Needs action"), "Demo");
        assert_eq!(clean_tab_title("Plain title"), "Plain title");
        assert_eq!(fingerprint("  Hello, World!  "), Some("hello world".into()));
    }
}
