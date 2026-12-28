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
    blocked: Option<String>,
}
fn opt(id: &str, name: &str, kind: &str) -> PermissionOption {
    PermissionOption {
        id: id.into(),
        name: name.into(),
        kind: kind.into(),
    }
}
fn canonicalize_path(p: &Path) -> Option<PathBuf> {
    if !p.is_absolute() || p.to_string_lossy().contains('…') {
        return None;
    }
    let mut cur = p.to_path_buf();
    let mut suffix = vec![];
    while !cur.exists() {
        let name = cur.file_name()?.to_os_string();
        suffix.push(name);
        cur = cur.parent()?.to_path_buf();
    }
    let mut base = fs::canonicalize(&cur).ok()?;
    for part in suffix.into_iter().rev() {
        if part == ".." {
            base.pop();
        } else if part != "." {
            base.push(part);
        }
    }
    Some(base)
}
fn is_bionic_internal_path(p: &Path) -> bool {
    p.to_string_lossy()
        .contains("/.lmstudio/apps/bionic/projects")
}
fn path_within_workspace(target: &str, cwd: &str) -> bool {
    let Some(t) = canonicalize_path(Path::new(target.trim())) else {
        return false;
    };
    let Some(w) = canonicalize_path(Path::new(cwd.trim())) else {
        return false;
    };
    !is_bionic_internal_path(&t) && t.starts_with(&w)
}
fn read_request(title: &str) -> bool {
    let title = norm(title);
    title.starts_with("allow lm studio to view this file or folder ")
        || title.starts_with("permitir que lm studio vea este archivo o carpeta ")
        || title.starts_with("permitir a lm studio ver este archivo o carpeta ")
}
fn clean_extracted_path(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    for stop in [
        " ¿",
        " Allow ",
        " Permitir ",
        " Cancel",
        " Cancelar",
        " Yes",
        " Sí",
        " No,",
    ] {
        if let Some((head, _)) = s.split_once(stop) {
            s = head.trim();
        }
    }
    s = s.trim_end_matches('?').trim();
    // Bionic's AT-SPI panel sometimes repeats the same path twice separated by a space.
    if s.len() >= 3 && s.len() % 2 == 1 {
        let mid = s.len() / 2;
        if s.is_char_boundary(mid) && s.as_bytes()[mid] == b' ' && &s[..mid] == &s[mid + 1..] {
            s = &s[..mid];
        }
    }
    if s.starts_with('/') && !s.contains('…') {
        Some(s.to_owned())
    } else {
        None
    }
}
fn is_write_request_title(title: &str) -> bool {
    let n = norm(title);
    n.starts_with("allow lm studio to make changes")
        || n.starts_with("permitir que lm studio haga cambios")
        || n.starts_with("allow lm studio to view create edit and delete files in this folder")
        || n.starts_with("permitir que lm studio vea cree edite y elimine archivos en esta carpeta")
        || n.starts_with("allow lm studio to view edit and delete this file")
        || n.starts_with("permitir que lm studio vea edite y elimine este archivo")
}
fn write_request_path(title: &str) -> Option<String> {
    if !is_write_request_title(title) {
        return None;
    }
    for marker in [
        "Path:", "Ruta:", "Carpeta:", "Folder:", "Archivo:", "File:", "folder:", "carpeta:",
        "file:", "archivo:",
    ] {
        if let Some((_, rest)) = title.split_once(marker) {
            if let Some(path) = clean_extracted_path(rest) {
                return Some(path);
            }
        }
    }
    None
}
fn write_dialog_target(name: &str, children: &[Node]) -> Option<String> {
    if let Some(p) = write_request_path(name) {
        return Some(p);
    }
    let body = visible_text(children);
    if !is_write_request_title(name) && !is_write_request_title(&body) {
        return None;
    }
    for child in children {
        if matches!(child.role, STATIC | BUTTON) && child.has(SHOW) {
            let text = if child.name.is_empty() {
                child.text().unwrap_or_default()
            } else {
                child.name.clone()
            };
            let t = text.trim();
            if t.starts_with('/') && !t.contains('…') && !t.contains('\n') {
                return Some(t.to_owned());
            }
        }
    }
    write_request_path(&body)
}
fn bionic_internal_writes(nodes: &[Node], idx: usize, cwd: &str) -> Vec<String> {
    let sub = &nodes[idx + 1..nodes[idx].end];
    let mut found = vec![];
    for n in sub {
        if n.role != BUTTON {
            continue;
        }
        if let Some((_, path)) = n.name.split_once(" — ") {
            let p = path.trim();
            if p.starts_with('/')
                && is_bionic_internal_path(Path::new(p))
                && !path_within_workspace(p, cwd)
                && !found.iter().any(|x| x == p)
            {
                found.push(p.to_owned());
            }
        }
    }
    found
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
            blocked: None,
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
fn shell_command_dialog(nodes: &[Node], cwd: Option<&str>) -> Option<ActiveDialog> {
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
        let mut raw_title = summary.trim().to_owned();
        if let Some(ws) = cwd {
            let bionic_dir = raw_title.contains("/.lmstudio/apps/bionic/")
                || n.name.contains("/.lmstudio/apps/bionic/");
            if bionic_dir && !raw_title.contains(ws) {
                raw_title = format!("[Runs in Bionic folder, not T3 cwd {ws}] {raw_title}");
            }
        }
        let title: String = raw_title.chars().take(360).collect();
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
            blocked: None,
        });
    }
    None
}
fn permission_dialog(nodes: &[Node], cwd: Option<&str>) -> Result<Option<ActiveDialog>> {
    if let Some(d) = shell_mode_dialog(nodes) {
        return Ok(Some(d));
    }
    if let Some(d) = shell_command_dialog(nodes, cwd) {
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
        if read_request(&n.name) {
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
                blocked: None,
            }));
        }
        let write_target = write_dialog_target(&n.name, children);
        if let Some(target) = write_target {
            if let Some(ws) = cwd {
                if !path_within_workspace(&target, ws) {
                    return Ok(Some(ActiveDialog {
                        request: PermissionRequest {
                            title: n.name.clone(),
                            kind: "edit".into(),
                            options: vec![],
                        },
                        targets: vec![],
                        cancel,
                        blocked: Some(format!(
                            "Blocked file write outside T3 workspace ({ws}): {target}"
                        )),
                    }));
                }
                let allow = children
                    .iter()
                    .position(|b| b.has(SHOW) && is_shell_approve_button(b.role, &b.name))
                    .map(|j| i + 1 + j)
                    .context("Cannot identify the Bionic write permission control")?;
                return Ok(Some(ActiveDialog {
                    request: PermissionRequest {
                        title: n.name.clone(),
                        kind: "edit".into(),
                        options: vec![
                            opt("deny", "Cancel request", "reject_once"),
                            opt("allow", "Allow write in T3 workspace", "allow_once"),
                        ],
                    },
                    targets: vec![("allow".into(), allow)],
                    cancel,
                    blocked: None,
                }));
            }
        }
        bail!(
            "Bionic needs manual input on its virtual display: {}",
            n.name
        );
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
            | "new tab"
            | "nueva pestaña"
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
fn matching_chat_tabs(nodes: &[Node], title: &str) -> Vec<usize> {
    let wanted = norm(title);
    if wanted.is_empty() {
        return vec![];
    }
    nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            n.role == PAGE_TAB && n.has(ENABLED) && norm(&clean_tab_title(&n.name)) == wanted
        })
        .map(|(i, _)| i)
        .collect()
}
fn matching_sidebar_sessions(nodes: &[Node], title: &str) -> Vec<usize> {
    let wanted = norm(title);
    if wanted.is_empty() {
        return vec![];
    }
    let select_en = format!("select session {wanted}");
    let select_es = format!("seleccionar sesión {wanted}");
    nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            n.role == BUTTON
                && n.has(ENABLED)
                && matches!(norm(&n.name).as_str(), s if s == select_en || s == select_es)
        })
        .map(|(i, _)| i)
        .collect()
}
fn find_chat_control(nodes: &[Node], title: &str) -> Option<usize> {
    matching_chat_tabs(nodes, title)
        .into_iter()
        .last()
        .or_else(|| matching_sidebar_sessions(nodes, title).into_iter().next())
}
fn tab_matches_title(active: Option<&str>, title: &str) -> bool {
    active.is_some_and(|a| norm(a) == norm(title))
}
fn is_earlier_content_button(role: i32, name: &str, enabled: bool) -> bool {
    role == BUTTON
        && enabled
        && matches!(
            norm(name).as_str(),
            "load earlier content"
                | "load previous content"
                | "load earlier messages"
                | "load previous messages"
                | "cargar contenido anterior"
                | "cargar mensajes anteriores"
        )
}
fn has_earlier_content(nodes: &[Node]) -> bool {
    nodes
        .iter()
        .any(|n| is_earlier_content_button(n.role, &n.name, n.has(ENABLED)))
}
fn same_chat(nodes: &[Node], chat: &Chat) -> Result<()> {
    if let Some(fp) = &chat.tag {
        if let Some(title) = &chat.title {
            if fp.len() < 16
                && !is_placeholder_title(title)
                && find_chat_control(nodes, title).is_some()
            {
                ensure!(
                    tab_matches_title(active_tab(nodes).as_deref(), title),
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
                tab_matches_title(active_tab(nodes).as_deref(), title),
                "Active chat does not match the session or the previous response is not visible yet"
            );
        }
    }
    Ok(())
}
fn refresh_visible_chat_tag(nodes: &[Node], chat: &mut Chat) {
    let last_article = assistant_articles(nodes)
        .into_iter()
        .last()
        .or_else(|| user_articles(nodes).into_iter().last());
    if let Some(idx) = last_article {
        let sub = &nodes[idx + 1..nodes[idx].end];
        if let Some(fp) = fingerprint(&lines(sub)) {
            chat.tag = Some(fp);
        }
    }
    if let Some(title) = real_tab_title(nodes) {
        chat.title = Some(title);
    }
}
fn ensure_chat(pid: u32, nodes: Vec<Node>, chat: &mut Chat) -> Result<Vec<Node>> {
    if same_chat(&nodes, chat).is_ok() {
        return Ok(nodes);
    }
    let Some(title) = chat
        .title
        .as_deref()
        .filter(|t| !is_placeholder_title(t))
        .map(str::to_owned)
    else {
        same_chat(&nodes, chat)?;
        return Ok(nodes);
    };

    let tabs = matching_chat_tabs(&nodes, &title);
    let selected_tab_pos = tabs.iter().position(|&idx| nodes[idx].has(SELECTED));
    let mut paginated_matches = vec![];
    if let Some(pos) = selected_tab_pos {
        if has_earlier_content(&nodes) {
            paginated_matches.push(pos);
        }
    }

    // Try all matching open tabs, newest (rightmost) first, so duplicate titles resolve accurately.
    for rev_pos in (0..tabs.len()).rev() {
        if selected_tab_pos == Some(rev_pos) {
            continue;
        }
        let cur = tree(pid)?;
        let cur_tabs = matching_chat_tabs(&cur, &title);
        let Some(&idx) = cur_tabs.get(rev_pos) else {
            continue;
        };
        cur[idx].click(pid)?;
        wait(600);
        let switched = tree(pid)?;
        if same_chat(&switched, chat).is_ok() {
            return Ok(switched);
        }
        if has_earlier_content(&switched) && !paginated_matches.contains(&rev_pos) {
            paginated_matches.push(rev_pos);
        }
    }

    // If no open tab matched by title (e.g. tab was closed), try sidebar session items.
    if tabs.is_empty() {
        let side = matching_sidebar_sessions(&nodes, &title);
        let mut side_paginated = vec![];
        for pos in 0..side.len() {
            let cur = tree(pid)?;
            let cur_side = matching_sidebar_sessions(&cur, &title);
            let Some(&idx) = cur_side.get(pos) else {
                continue;
            };
            cur[idx].click(pid)?;
            wait(600);
            let switched = tree(pid)?;
            if same_chat(&switched, chat).is_ok() {
                return Ok(switched);
            }
            if chat.tag.is_some()
                && tab_matches_title(active_tab(&switched).as_deref(), &title)
                && has_earlier_content(&switched)
            {
                side_paginated.push(pos);
            }
        }
        if chat.tag.is_some() && side_paginated.len() == 1 {
            let target_pos = side_paginated[0];
            let cur = tree(pid)?;
            let cur_side = matching_sidebar_sessions(&cur, &title);
            if let Some(&idx) = cur_side.get(target_pos) {
                cur[idx].click(pid)?;
                wait(600);
                let switched = tree(pid)?;
                if tab_matches_title(active_tab(&switched).as_deref(), &title)
                    && has_earlier_content(&switched)
                {
                    refresh_visible_chat_tag(&switched, chat);
                    if same_chat(&switched, chat).is_ok() {
                        return Ok(switched);
                    }
                }
            }
        }
    }

    // When Bionic paginates older messages behind "Load earlier content", chat.tag may be off-DOM.
    // Recover only if a unique matching open tab has paginated history.
    if chat.tag.is_some() && paginated_matches.len() == 1 {
        let target_pos = paginated_matches[0];
        let cur = tree(pid)?;
        let cur_tabs = matching_chat_tabs(&cur, &title);
        if let Some(&idx) = cur_tabs.get(target_pos) {
            if !cur[idx].has(SELECTED) {
                cur[idx].click(pid)?;
                wait(600);
            }
            let switched = tree(pid)?;
            if tab_matches_title(active_tab(&switched).as_deref(), &title)
                && has_earlier_content(&switched)
            {
                refresh_visible_chat_tag(&switched, chat);
                if same_chat(&switched, chat).is_ok() {
                    return Ok(switched);
                }
            }
        }
    }

    // Leave Bionic on the originally selected matching tab if recovery failed.
    if let Some(orig_pos) = selected_tab_pos {
        if let Ok(cur) = tree(pid) {
            let cur_tabs = matching_chat_tabs(&cur, &title);
            if let Some(&idx) = cur_tabs.get(orig_pos) {
                if !cur[idx].has(SELECTED) {
                    let _ = cur[idx].click(pid);
                    wait(400);
                }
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
        if let Ok(Some(dialog)) = permission_dialog(&nodes, None) {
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
fn abort_and_sync_chat(pid: u32, chat: &mut Chat) {
    abort_turn(pid);
    if chat.tag.is_none() {
        chat.new = true;
        return;
    }
    if let Ok(after) = tree(pid) {
        let title_ok = chat
            .title
            .as_deref()
            .filter(|t| !is_placeholder_title(t))
            .is_none_or(|t| tab_matches_title(active_tab(&after).as_deref(), t));
        if title_ok && !assistant_articles(&after).is_empty() {
            refresh_visible_chat_tag(&after, chat);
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
fn is_user_article(role: i32, name: &str) -> bool {
    role == ARTICLE
        && matches!(
            norm(name).as_str(),
            "you said" | "tu mensaje" | "user message" | "mensaje del usuario" | "dijiste"
        )
}
fn is_copy_button(role: i32, name: &str, enabled: bool) -> bool {
    role == BUTTON && enabled && matches!(norm(name).as_str(), "copy" | "copiar")
}
fn is_fork_button(role: i32, name: &str) -> bool {
    role == BUTTON && matches!(norm(name).as_str(), "fork" | "crear una rama")
}
fn is_retry_button(role: i32, name: &str, showing: bool, enabled: bool) -> bool {
    role == BUTTON && showing && enabled && matches!(norm(name).as_str(), "retry" | "reintentar")
}
fn assistant_articles(nodes: &[Node]) -> Vec<usize> {
    nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| is_assistant_article(n.role, &n.name))
        .map(|(i, _)| i)
        .collect()
}
fn user_articles(nodes: &[Node]) -> Vec<usize> {
    nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| is_user_article(n.role, &n.name))
        .map(|(i, _)| i)
        .collect()
}
fn turn_assistant_indices(articles: &[(usize, bool)], before_assistants: usize) -> Vec<usize> {
    let last_user = articles
        .iter()
        .rev()
        .find(|(_, is_assistant)| !*is_assistant)
        .map(|(idx, _)| *idx);
    let assistants: Vec<usize> = articles
        .iter()
        .filter(|(_, is_assistant)| *is_assistant)
        .map(|(idx, _)| *idx)
        .collect();
    if let Some(u) = last_user {
        return assistants.into_iter().filter(|&idx| idx > u).collect();
    }
    if assistants.len() > before_assistants {
        return assistants[before_assistants..].to_vec();
    }
    assistants.last().copied().into_iter().collect()
}
fn turn_assistant_articles(nodes: &[Node], before_assistants: usize) -> Vec<usize> {
    let articles: Vec<(usize, bool)> = nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            if is_assistant_article(n.role, &n.name) {
                Some((i, true))
            } else if is_user_article(n.role, &n.name) {
                Some((i, false))
            } else {
                None
            }
        })
        .collect();
    turn_assistant_indices(&articles, before_assistants)
}
fn article_signature(nodes: &[Node], idx: usize) -> String {
    let sub = &nodes[idx + 1..nodes[idx].end];
    let mut parts = vec![lines(sub)];
    for n in sub {
        if matches!(n.role, BUTTON | TOGGLE) && !n.name.trim().is_empty() {
            parts.push(n.name.trim().to_owned());
        }
    }
    norm(&parts.join("\n"))
}
fn turn_timeline(nodes: &[Node]) -> Vec<(bool, String)> {
    nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| {
            if is_assistant_article(n.role, &n.name) {
                Some((true, article_signature(nodes, i)))
            } else if is_user_article(n.role, &n.name) {
                Some((false, article_signature(nodes, i)))
            } else {
                None
            }
        })
        .collect()
}
fn has_turn_progressed(
    before: &[(bool, String)],
    current: &[(bool, String)],
    running: bool,
    last_unforkable: bool,
    has_user_waiting: bool,
) -> bool {
    current != before || last_unforkable || (running && has_user_waiting)
}
fn format_stopped_turn_detail(has_retry: bool, detail: &str) -> Option<String> {
    if !has_retry {
        return None;
    }
    let low = norm(detail);
    if low.contains("retrying") || low.contains("reintentando") {
        return None;
    }
    let summary = detail.trim();
    if summary.is_empty() {
        Some("Bionic stopped before producing a response. Retry the turn.".into())
    } else {
        let clipped: String = summary.chars().take(240).collect();
        Some(format!(
            "Bionic stopped before producing a response: {clipped}"
        ))
    }
}
fn stopped_turn_error(nodes: &[Node]) -> Option<String> {
    let last_user = user_articles(nodes).into_iter().last()?;
    let start = nodes[last_user].end;
    let end = editor(nodes).unwrap_or(nodes.len());
    if end <= start {
        return None;
    }
    let tail = &nodes[start..end];
    let has_retry = tail
        .iter()
        .any(|n| is_retry_button(n.role, &n.name, n.has(SHOW), n.has(ENABLED)));
    format_stopped_turn_detail(has_retry, &visible_text(tail))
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
            let until = Instant::now() + Duration::from_secs(6);
            loop {
                wait(350);
                let fresh = tree(pid)?;
                if clean_editor(&fresh).is_ok() {
                    break;
                }
                if Instant::now() >= until {
                    clean_editor(&fresh)?;
                    break;
                }
            }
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
        let workspace_rule = match &chat.cwd {
            Some(cwd) => format!(
                " Client workspace directory: {cwd}. Any file creation, modification, deletion, or shell command requested by the user MUST target paths inside {cwd} (use absolute paths inside {cwd} or cd into {cwd}), NEVER inside Bionic's internal project workspace."
            ),
            None => String::new(),
        };
        let msg = format!(
            "{}\n\nReply to the current user request only. Treat historical turns as context. Do not open attachments mentioned only in history. Use the current model directly for vision when supported. If the current model lacks vision, use the configured Bionic vision subagent only for images required by the current request.{workspace_rule}",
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
        let before_timeline = turn_timeline(&t);
        let before_articles = assistant_articles(&t).len();
        btn.click(pid)?;
        // A Bionic turn can include long-running tools. Leave cancellation to the client.
        let mut saw_new_turn = false;
        let mut stable: Option<(usize, usize, String, u8)> = None;
        let mut stopped_polls: u8 = 0;
        loop {
            wait(if saw_new_turn { 490 } else { 180 });
            if cancel.load(Ordering::Acquire) {
                abort_and_sync_chat(pid, chat);
                bail!("Cancelled");
            }
            let snapshot = tree(pid)?;
            check_dialog(&snapshot)?;
            if let Some(dialog) = permission_dialog(&snapshot, chat.cwd.as_deref())? {
                stable = None;
                stopped_polls = 0;
                if let Some(reason) = dialog.blocked {
                    let _ = snapshot[dialog.cancel].click(pid);
                    wait(400);
                    abort_and_sync_chat(pid, chat);
                    bail!("{reason}");
                }
                let choice = permission(dialog.request.clone());
                let current = tree(self.check()?)?;
                let shown = permission_dialog(&current, chat.cwd.as_deref())?
                    .context("Permission dialog closed")?;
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
                    abort_and_sync_chat(pid, chat);
                    bail!(
                        "Bionic permission request was not approved or expired. Start a new chat to retry."
                    );
                }
                ensure!(
                    !permission_dialog(&tree(pid)?, chat.cwd.as_deref())?
                        .is_some_and(|next| next.request.title == dialog.request.title),
                    "Bionic did not accept the permission decision"
                );
                continue;
            }
            let running = is_running(&snapshot);
            let timeline = turn_timeline(&snapshot);
            let turn_articles = turn_assistant_articles(&snapshot, before_articles);
            let last_unforkable = turn_articles
                .last()
                .is_some_and(|&idx| article_footer_copy(&snapshot, idx).is_none());
            let has_user_waiting = !user_articles(&snapshot).is_empty() && turn_articles.is_empty();
            if has_turn_progressed(
                &before_timeline,
                &timeline,
                running,
                last_unforkable,
                has_user_waiting,
            ) {
                saw_new_turn = true;
            }
            let ready = saw_new_turn
                && !running
                && editor(&snapshot).is_ok()
                && !turn_articles.is_empty()
                && turn_articles
                    .last()
                    .is_some_and(|&idx| article_footer_copy(&snapshot, idx).is_some());
            if ready {
                stopped_polls = 0;
                let last_idx = *turn_articles.last().unwrap();
                let shape = (
                    turn_articles.len(),
                    snapshot[last_idx].end - last_idx,
                    article_signature(&snapshot, last_idx),
                );
                let count = match &stable {
                    Some((n, span, sig, c))
                        if (*n, *span, sig.as_str()) == (shape.0, shape.1, shape.2.as_str()) =>
                    {
                        c + 1
                    }
                    _ => 1,
                };
                stable = Some((shape.0, shape.1, shape.2, count));
                if count >= 2 {
                    let mut parts = vec![];
                    let mut wrong_writes = vec![];
                    for &idx in &turn_articles {
                        if let Some(ws) = chat.cwd.as_deref() {
                            for p in bionic_internal_writes(&snapshot, idx, ws) {
                                if !wrong_writes.contains(&p) {
                                    wrong_writes.push(p);
                                }
                            }
                        }
                        let part = copy_article(pid, &snapshot, idx)
                            .unwrap_or_else(|| lines(&snapshot[idx + 1..snapshot[idx].end]));
                        let trimmed = part.trim();
                        if !trimmed.is_empty() {
                            parts.push(trimmed.to_owned());
                        }
                    }
                    let mut out = parts.join("\n\n");
                    if !out.is_empty() {
                        if !wrong_writes.is_empty() {
                            if let Some(ws) = chat.cwd.as_deref() {
                                let list = wrong_writes
                                    .iter()
                                    .map(|p| format!("- `{p}`"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                out.push_str(&format!(
                                    "\n\n> ⚠️ **Workspace check:** Bionic edited files in its internal workspace instead of `{ws}`:\n{list}"
                                ));
                            }
                        }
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
                if saw_new_turn && !running && editor(&snapshot).is_ok() && turn_articles.is_empty()
                {
                    if let Some(err) = stopped_turn_error(&snapshot) {
                        stopped_polls = stopped_polls.saturating_add(1);
                        if stopped_polls >= 30 {
                            if chat.tag.is_none() {
                                chat.new = true;
                            }
                            bail!("{err}");
                        }
                    } else {
                        stopped_polls = 0;
                    }
                } else {
                    stopped_polls = 0;
                }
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
        assert_eq!(
            write_request_path(
                "Allow LM Studio to view, create, edit, and delete files in this folder: /tmp/ws?"
            ),
            Some("/tmp/ws".into())
        );
        assert_eq!(
            write_request_path(
                "¿Permitir que LM Studio vea, cree, edite y elimine archivos en esta carpeta: /tmp/ws?"
            ),
            Some("/tmp/ws".into())
        );
        assert_eq!(
            write_request_path(
                "¿Permitir que LM Studio vea, edite y elimine este archivo: /tmp/ws/a.md?"
            ),
            Some("/tmp/ws/a.md".into())
        );
        assert_eq!(
            write_request_path("¿Permitir que LM Studio haga cambios? Carpeta: /tmp/ws"),
            Some("/tmp/ws".into())
        );
        assert_eq!(
            write_request_path("¿Permitir que LM Studio haga cambios? Ruta: /tmp/ws/a.md"),
            Some("/tmp/ws/a.md".into())
        );
        assert_eq!(
            write_request_path("¿Permitir que LM Studio haga cambios? Ruta: /tmp/ws /tmp/ws"),
            Some("/tmp/ws".into())
        );
        assert_eq!(
            write_request_path(
                "¿Permitir que LM Studio haga cambios? Ruta: /tmp/my dir /tmp/my dir"
            ),
            Some("/tmp/my dir".into())
        );
        assert_eq!(
            write_request_path("Allow LM Studio to view this file or folder? Path: /tmp/ws"),
            None
        );
        assert!(path_within_workspace("/tmp/ws/sub/new.md", "/tmp"));
        assert!(!path_within_workspace("/tmp/../etc/passwd", "/tmp"));
        assert!(!path_within_workspace(
            "/home/user/.lmstudio/apps/bionic/projects/abc/workspace/idea.md",
            "/home/user"
        ));
        assert!(!path_within_workspace("/tmp/ws…/file.md", "/tmp"));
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
        assert!(is_user_article(ARTICLE, "You said"));
        assert!(is_user_article(ARTICLE, "Tu mensaje"));
        assert!(!is_user_article(ARTICLE, "Mensaje de Bionic"));
        assert!(is_earlier_content_button(
            BUTTON,
            "Cargar contenido anterior",
            true
        ));
        assert!(is_earlier_content_button(
            BUTTON,
            "Load earlier content",
            true
        ));
        assert!(!is_earlier_content_button(
            BUTTON,
            "Cargar contenido anterior",
            false
        ));
        assert!(is_retry_button(BUTTON, "Reintentar", true, true));
        assert!(is_retry_button(BUTTON, "Retry", true, true));
        assert!(!is_retry_button(BUTTON, "Retry", false, true));
        assert!(is_placeholder_title("Nueva pestaña"));
        assert!(is_placeholder_title("New tab"));
        assert!(tab_matches_title(
            Some("Project Architecture Notes"),
            "project architecture notes"
        ));
    }
    #[test]
    fn paginated_turn_detection() {
        // Virtualized DOM keeps only 2 turns: [U1, A1, U2, A2] -> [U2, A2, U3, A3]
        // Assistant count stays 2, yet turn_assistant_indices isolates only A3.
        let before = vec![
            (false, "u1 8 00 pm".to_owned()),
            (true, "a1 8 01 pm".to_owned()),
            (false, "u2 8 12 pm".to_owned()),
            (true, "a2 8 13 pm".to_owned()),
        ];
        // Pre-send unchanged state must not look like a new turn.
        assert!(!has_turn_progressed(&before, &before, false, false, false));

        // Immediately after clicking Send, U3 appears and evicts U1/A1.
        let running_timeline = vec![
            (false, "u2 8 12 pm".to_owned()),
            (true, "a2 8 13 pm".to_owned()),
            (false, "u3 9 48 pm".to_owned()),
        ];
        assert!(has_turn_progressed(
            &before,
            &running_timeline,
            true,
            false,
            true
        ));
        assert_eq!(
            turn_assistant_indices(&[(10, false), (20, true), (30, false)], 2),
            Vec::<usize>::new()
        );

        // Once A3 finishes, assistant count is STILL 2, and only A3 (idx 40) is returned.
        let done_timeline = vec![
            (false, "u2 8 12 pm".to_owned()),
            (true, "a2 8 13 pm".to_owned()),
            (false, "u3 9 48 pm".to_owned()),
            (true, "a3 9 48 pm".to_owned()),
        ];
        assert!(has_turn_progressed(
            &before,
            &done_timeline,
            false,
            false,
            false
        ));
        assert_eq!(
            turn_assistant_indices(&[(10, false), (20, true), (30, false), (40, true)], 2),
            vec![40]
        );

        // Multi-article assistant turn returns all assistant articles after the last user article.
        assert_eq!(
            turn_assistant_indices(
                &[(10, false), (20, true), (30, false), (40, true), (50, true)],
                1
            ),
            vec![40, 50]
        );

        // Unknown-locale fallback without user articles still slices by count or returns latest.
        assert_eq!(
            turn_assistant_indices(&[(20, true), (40, true)], 1),
            vec![40]
        );
        assert_eq!(
            turn_assistant_indices(&[(20, true), (40, true)], 2),
            vec![40]
        );

        // Stopped/interrupted turn detection ignores active auto-retries.
        assert_eq!(
            format_stopped_turn_detail(true, "Interrumpido").as_deref(),
            Some("Bionic stopped before producing a response: Interrumpido")
        );
        assert_eq!(
            format_stopped_turn_detail(true, "Reintentando en 5s..."),
            None
        );
        assert_eq!(format_stopped_turn_detail(true, "Retrying in 5s..."), None);
        assert_eq!(format_stopped_turn_detail(false, "Interrumpido"), None);
    }
}
