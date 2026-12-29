# acp-bionic-bridge 0.1.2

Unofficial local [Agent Client Protocol (ACP)](https://agentclientprotocol.com/) wrapper for using Bionic Desktop from external clients such as T3 Code on Linux.

> **Unofficial community project:** `acp-bionic-bridge` is an independent, experimental wrapper I built to invoke Bionic Desktop from outside its GUI (for example, inside a T3 Code thread). It is **not** an official LM Studio or Bionic product, and is not affiliated with, endorsed by, or supported by LM Studio / Element Labs, Inc.
>
> **Use & Terms notice:** This project is intended strictly for personal, interactive single-user use against your own local Bionic Desktop installation and account — not for bulk automation, credential sharing, reselling, or multi-user proxying. You are solely responsible for reviewing and complying with the [LM Studio Desktop App Terms of Service](https://lmstudio.ai/app-terms) and [LM Studio Hub Terms of Use](https://lmstudio.ai/hub-terms); use is entirely at your own risk (including UI breakage or account restrictions). If Element Labs, Inc. requests modification or removal of this repository, please open an issue or contact the maintainer and it will be addressed promptly.

T3 Code (or any ACP client) launches this Rust binary as a local ACP provider over stdio. The bridge sends text to Bionic Desktop through AT-SPI on a private Xvfb display and returns the reply to the client.

**Check the active workspace before approving edits.** The bridge forwards the ACP client's working directory (`cwd`) to Bionic, enforces that write permission prompts target paths inside `cwd` (never Bionic's internal project folder), and flags if Bionic edits files in its own internal workspace. Client MCP servers are ignored.

## Prerequisites

- **Install Bionic Desktop from the official download page ([bionic.com](https://bionic.com/) / [lmstudio.ai](https://lmstudio.ai/download)) first.** The tested reference version for `acp-bionic-bridge` 0.1.2 is **`lmstudio-bionic 1.2.9+2`** on Ubuntu Linux x86_64. The wrapper requires an executable at `/usr/bin/bionic`. Other versions may expose different accessibility controls.
- Sign in to Bionic using the same unprivileged Linux account as your ACP client. Quit Bionic completely before starting a new virtual display, or reuse an existing compatible virtual session.
- Install Xvfb, xauth, xdotool, dbus-daemon, at-spi2-core, libatspi2.0-0 and procps. The optional T3 and vision setup flags also require jq.

Check the installed package version with `dpkg-query -W lmstudio-bionic`. The installer warns if the version differs or cannot be verified.

## Install on Ubuntu Linux x86_64

Install Rust 1.90 or later and Git. The installer builds from source and installs the executable in `~/.local/bin/acp-bionic-bridge`. It stops if the executable already exists. If you download a prebuilt release tarball, skip the first two commands and run the rest from the extracted directory. The package installer also copies sources to `$ACP_BIONIC_PROJECT/rust`, defaulting to `~/.local/share/acp-bionic-bridge/rust`.

```bash
git clone https://github.com/Javipercor/acp-bionic-bridge.git
cd acp-bionic-bridge
bash install.sh
B="$HOME/.local/bin/acp-bionic-bridge"
"$B" start
"$B" inspect
"$B" models
```

Choose a model from the local catalog. Real requests may consume Bionic+ quota.

```bash
"$B" ask --model 'GLM 5.4' 'Briefly explain CUDA'
"$B" ask --current 'Summarize your previous answer'
printf 'Summarize this text:\nHello world\n' | "$B" ask
```

## Permissions

During an ACP turn, the wrapper forwards recognized English and Spanish Bionic permission prompts to the client through `session/request_permission`:

- **File and folder read requests** (`read`): review the full path and allow or cancel.
- **File and folder write/edit/delete requests inside the client workspace (`cwd`)** (`edit`): verified against the session's `cwd` (canonicalized, blocking path traversal and Bionic's internal `.lmstudio/apps/bionic/projects` folder). Requests outside `cwd` are automatically cancelled and rejected.
- **Shell access setup** (`execute`): choose **Auto Review (Recommended)**, **Manual Review**, **Don't allow shell commands**, or **Cancel request**.
- **Shell command confirmations** (`execute`): review the command (with a warning if Bionic targets its own workspace instead of `cwd`) and approve once or cancel.

A cancellation, client error or 90 seconds without a decision cancels the request in Bionic. This deadline applies only to permission decisions. The standalone CLI declines these requests.

## Vision fallback

The optional vision setup uses **GLM-5.3-Flash** as the default vision subagent. Models with native vision handle images directly. Text-only models such as GLM-5.3 can delegate image analysis without changing the main model.

To enable this cloud model, close Bionic Desktop (including the virtual session), then run `bash install.sh --vision` with jq installed. Restart Bionic with `acp-bionic-bridge start`. The command checks the local model catalog, backs up Bionic settings and preserves any existing vision selection. Alternatively, select GLM-5.3-Flash under Bionic Settings → Agent → Vision subagent model.

Images processed by the cloud subagent may consume quota. ACP input remains text-only. Bionic must be able to access the image referenced in the request.

## Connect T3 Code

1. In T3 Code, open **Settings → Providers → Local ACP command**.
2. Enter the absolute path printed by the installer (by default `~/.local/bin/acp-bionic-bridge`) as the command. Add `acp` as the only argument. Any MCP servers supplied by T3 are ignored.
3. Restart T3 Code, select the provider in a new thread and ask “What project are you working in?” Check the answer before requesting changes.
4. Send a follow-up in the same thread to verify continuity. Reconnect the provider if you restart Xvfb.

For an existing `acpRegistry_bionic` instance, close T3 and run `bash install.sh --t3`. This checks editor accessibility, backs up the settings privately and updates the command and arguments. To undo the change, close T3 and restore the printed backup if no other settings have changed.

## Operate the desktop

- `start` launches a persistent virtual display (isolated in a transient user systemd unit when available) or validates the existing session. `acp` also starts the virtual display automatically when needed. `status` reports its display and PID. `inspect` checks the editor and model selector.
- `models` reads the cached cloud catalog from `~/.lmstudio/apps/bionic/.internal/ng-cloud-models.json`. A listing does not guarantee account access. `select --model "Kimi K3.1 Pro"` switches models without sending a prompt. ACP applies a requested model on the next prompt.
- `ask` reads its argument or stdin. By default it starts a new chat. Use `--current` to continue the visible conversation. The wrapper pastes through the virtual clipboard, clears it after pasting, checks the draft before sending, and copies the assistant's Markdown reply via Bionic's Copy control (falling back to accessibility text if needed).
- `last` copies the latest assistant reply visible in the active Bionic chat (with Markdown intact). Check it before retrying an interrupted request.
- `stop` requests termination of the verified Bionic process and waits for it to exit. Review `$XDG_RUNTIME_DIR/bionic-virtual/rust.log` before sharing it.

## Limits and evidence

Bionic controls model context, generation limits and [plan usage](https://lmstudio.ai/pricing). The [ACP prompt turn specification](https://agentclientprotocol.com/protocol/v1/prompt-turn) sets no universal character cap or reply deadline. The wrapper passes text through without truncating it or imposing a response timer. It normalizes CR and CRLF line endings, strips unsupported control characters, rejects blank input, joins ACP text blocks with newlines, and trims the prompt.

To inspect the cached model context values on this machine, run

```bash
jq -r '.payload[] | [.label, .maxContextLength] | @tsv' "$HOME/.lmstudio/apps/bionic/.internal/ng-cloud-models.json"
```

These are model context sizes in tokens. History and instructions also consume context. The catalog can be stale and cannot predict how much input Bionic will accept for a turn. For large CLI prompts, use stdin to avoid shell argument size limits.

**If a reply never appears**, including when Bionic displays an unhandled error without creating an assistant message, polling can continue indefinitely. Use ACP `session/cancel` or press Ctrl+C in the CLI (which clicks Bionic's Cancel/Interrupt controls). Check Bionic before resending. Startup and model selection still have separate UI readiness checks.

### Desktop wrapper constraints

These constraints come from controlling one visible editor through AT-SPI. They are independent of plan quotas and ACP protocol limits.

| Behavior | Source and scope |
| --- | --- |
| Multiple ACP sessions per process | [serve](src/protocol.rs) keeps separate model choices, client `cwd`, reply fingerprints and tab titles (persisted privately in `$XDG_RUNTIME_DIR/bionic-virtual/sessions.json` for `session/load` across provider restarts), switching tabs automatically when needed. Only one turn can run at a time. Only the first session can use `--current`. |
| One cooperating desktop operation at a time | [lock and run](src/linux.rs) and [Desktop::ask and utility](src/linux/ui.rs) use a nonblocking `acp-bionic-bridge.lock` in the runtime directory, normally per user. Contending operations fail immediately. Startup uses a separate lock. |
| One text update per successful turn | [Desktop::ask](src/linux/ui.rs) waits until a new assistant message finishes (Interrupt gone, editor editable, footer Copy/Fork controls stable across two polls) and copies its Markdown via Bionic's Copy control, falling back to accessibility text if needed. Cancellation clicks Cancel/Interrupt in Bionic. |
| Accessibility traversal | [visit](src/linux/at.rs) walks the tree iteratively, rejecting cycles without a fixed node or depth cap. |

Bionic uses its own project and permissions. Xvfb separates graphical input but shares the user's filesystem. Review sensitive material before sending it to a cloud model. Changes to desktop labels, editor behavior or the accessibility tree can break automation. The wrapper recognizes English and Spanish control labels.

## Build and verify

Use Rust 1.90 or later with the system libraries listed above.

```bash
cargo test --locked --release
cargo build --locked --release
```

To replace an installed executable from source, stop the provider first and run `install -Dm755 target/release/acp-bionic-bridge "$HOME/.local/bin/acp-bionic-bridge"`.

Tests cover model matching, marker extraction, large text prompts, prompt sanitization, English/Spanish read permission titles, ACP session handling, simulated cancellation and operation without a desktop session. They do not measure live desktop timing, model capacity or account quotas.

GitHub Actions runs formatting, tests and release build verification on every push and pull request to `main` (`.github/workflows/ci.yml`). Pushing a tag matching `v*` (or running `.github/workflows/release.yml` manually) builds and publishes the Linux x86_64 binary, tarball and `SHA256SUMS` automatically.

## License

[MIT](LICENSE) © 2026 Javipercor.
