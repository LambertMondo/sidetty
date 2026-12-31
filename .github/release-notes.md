**sidetty v0.7.1** — *The terminal in the middle. Git on the side.*

Codex and Antigravity (`agy`) agents now read like Claude's: click one in the Agents panel and you get a clean conversation instead of raw JSON. When an `agy` agent fails, its tab says why.

---

## Fixed

### Agents panel, both flavours
- **Raw JSON after a warning:** sidetty chose how to display an agent from the very first line of its output. When a CLI printed a warning first (`agy` with `warning: --mode auto is not available…`, for example), the whole tab showed raw JSON. The start of the stream is now looked for in the first 50 lines: the warnings show right away, then the tab switches to the conversation. Agents already recorded read correctly too.
- **Codex agents:** the output of `codex exec --json` was not understood and always showed as raw JSON. Messages, reasoning, commands and their output, edited files, MCP calls, web searches, task lists and errors now have their proper display.
- **Why an `agy` agent stopped:** credits exhausted, network failure or interruption: the reason was in the log but not on screen. It now closes the conversation, in red. Without a transcript, the tab showed the agent's whole answer in red instead.
- **Instructions for AI tools:** the text sidetty offers to add to your AI tools never said which output format to use, so only some agents could be watched live. It now gives the exact command for `claude`, `codex` and `agy`, and asks for one agent per launch.
- **Instructions for `agy`:** *Add to…* now also offers `~/.gemini/config/GEMINI.md`, the global file Antigravity CLI reads. The setup assistant offers it too.

**After upgrading,** open the palette (`Alt+Shift+X`), choose `Agents: instructions for AI tools`, and add the block again to each of your tools: sidetty never rewrites these files on its own, so they keep the old text until you do.

## Also new
- **Select and copy everywhere (terminal flavour):** previews, diffs and agent logs now have the same mouse selection as the terminals. Drag to select and copy on release, double-click for a word, triple-click for a line; dragging past an edge scrolls.

---

## Install / Upgrade (Linux)

From v0.6.0 on, sidetty tells you about this version in a small box in the bottom-right corner: `Install` opens a terminal tab with the right command already typed. You can also update by hand with the commands below.

### Terminal flavour — `sidetty-tui` (Rust; `x86_64` & `aarch64`)

```sh
# 1-line installer (recommended, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install.sh | sh

# Or via npm / npx
npx sidetty
# npm install -g sidetty

# Or via Cargo / Nix
cargo binstall sidetty-tui
# cargo install sidetty-tui --locked
# nix run github:LambertMondo/sidetty
```

Or download `sidetty-tui-v0.7.1-<arch>-linux.tar.gz` (and `.sha256`) from the assets below:

```sh
sha256sum -c sidetty-tui-v0.7.1-x86_64-linux.tar.gz.sha256
tar xzf sidetty-tui-v0.7.1-x86_64-linux.tar.gz
install -Dm755 sidetty-tui ~/.local/bin/sidetty-tui
sidetty-tui --version
```

### Desktop app — `sidetty` (Python, GTK 4, libadwaita, VTE; any architecture)

```sh
# Dependencies on Ubuntu 24.04+ / Debian 13+ (Fedora & Arch: docs/build-gtk.md)
sudo apt install git python3-gi python3-gi-cairo gir1.2-gtk-4.0 gir1.2-adw-1 gir1.2-vte-3.91 python3-pygments

# 1-line installer (downloads only sidetty-gtk-v0.7.1.tar.gz, SHA-256 verified)
curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh
```

Already running the desktop app from a clone? `git pull` in the clone still updates it, or run the installer above: it takes over the `sidetty` command. To install the archive from the assets below yourself: `sh install-gtk.sh --archive sidetty-gtk-v0.7.1.tar.gz` (checked against the `.sha256` file next to it). To uninstall: `curl -fsSL https://raw.githubusercontent.com/LambertMondo/sidetty/main/install-gtk.sh | sh -s -- --uninstall`.

---

**Full Changelog:** https://github.com/LambertMondo/sidetty/compare/v0.7.0...v0.7.1
