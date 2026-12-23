# MiD 🐌

Native GPU-accelerated Markdown, Plain-Text, and Todo-Timeline desktop app built with Rust & GPUI — compatible with Obsidian vaults, featuring an embedded HTTP + WebUI + MCP server and a standalone headless `mid-cli` (CLI + TUI).

## Highlights

- **Native Desktop GUI (`mid`)**: macOS vibrancy + Windows support, Edit / Merged Live / Dual / View modes, visual interactive Table editor, `/` quick-insert slash menu, `$math$` / `$$math$$` rendering, YAML Property editor, Vim keybindings, CJK IME, Pin & Bookmark, wildcard hiding, and `*.todo.md` Timeline view.
- **Sync & Vault `.mid/` Layout**: Auto-save (`Cmd/Ctrl+S` triggers sync), WebDAV & Git sync with automatic 3-way merge + manual conflict modal, per-device naming, non-secret vault config in `<vault>/.mid/config.json`, JSONL AI chats in `.mid/chats/*.jsonl`, and strictly local-only secrets.
- **Native High-Speed AI & MCP (Zero Vectorization)**: OpenAI-compatible AI sidebar with auto-fetched model picker, live auto-collapsing tool call trace, and `mid --mcp` stdio + `POST /mcp` Streamable HTTP MCP server exposing `list_files`, `search_vault`, `read_note`, `edit_note`, `write_note`, `get_active_note`, `get_open_tabs`, `list_tags`, `manage_todos`.
- **HTTP Server + Authenticated WebUI**: Built-in HTTP server with toggleable WebUI & password login (`HttpOnly` cookie sessions), sharing the exact same REST API as `mid-cli` / TUI, with live GUI hot-reload.
- **Standalone `mid-cli` (CLI + TUI)**: Compiles cleanly on headless Linux with zero GUI dependencies (`cargo build --release --no-default-features --bin mid-cli`). Connects locally or remotely to a Windows/macOS MiD GUI via `~/.config/mid/config.json`.
- **Zero-API-Quota Auto-Update**: Both GUI and `mid-cli update` detect the latest version via a lightweight `HEAD` redirect on `https://github.com/qiudaomao/MiD/releases/latest` (zero `api.github.com` rate-limit usage).

## Quick Start

```bash
# Desktop GUI + CLI (macOS / Windows)
cargo build --release --bins

# Headless CLI + TUI only (Linux servers — zero GUI dependencies)
cargo build --release --no-default-features --bin mid-cli

# Save remote GUI endpoint once, then open TUI with one command:
mid-cli config set --remote http://<host-ip>:3927 --password <pass> -p win
mid-cli

# Check / install updates without touching GitHub REST API quota:
mid-cli update --check
mid-cli update
```
