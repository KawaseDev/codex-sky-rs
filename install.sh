#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
AGENTS_SKILL_DIR="${HOME}/.agents/skills/codex-sky"
GEMINI_SKILLS_DIR="${HOME}/.gemini/config/skills"

DO_BUILD=1
HARNESSES=()
ALL_HARNESSES=0
BINARIES_ONLY=0

usage() {
  cat << 'EOF'
Usage: ./install.sh [OPTIONS]

Builds sky_linux, node_repl, and cua_repl, installs them into ~/.local/bin,
installs the codex-sky skill, and registers the MCP server in selected harnesses.

Options:
  --all              Install MCP config into every detected harness on this machine
  --binaries-only    Install binaries + skill only (do not edit MCP configs)
  --skip-build       Skip `cargo build --release` (use existing target/release binaries)
  --antigravity      Configure Antigravity (~/.gemini/config/mcp_config.json) [default]
  --codex            Configure Codex CLI / Desktop (~/.codex/config.toml)
  --claude-code      Configure Claude Code (~/.claude.json + ~/.claude/skills/codex-sky)
  --claude-desktop   Configure Claude Desktop (~/.config/Claude/claude_desktop_config.json)
  --cursor           Configure Cursor (~/.cursor/mcp.json)
  --windsurf         Configure Windsurf (~/.codeium/windsurf/mcp_config.json)
  --opencode         Configure OpenCode (~/.config/opencode/opencode.json)
  --gemini           Configure Gemini CLI (~/.gemini/settings.json)
  --zed              Configure Zed (~/.config/zed/settings.json)
  --vscode           Configure VS Code (~/.config/Code/User/mcp.json)
  -h, --help         Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --all) ALL_HARNESSES=1 ;;
    --binaries-only) BINARIES_ONLY=1 ;;
    --skip-build) DO_BUILD=0 ;;
    --antigravity) HARNESSES+=("antigravity") ;;
    --codex) HARNESSES+=("codex") ;;
    --claude-code) HARNESSES+=("claude-code") ;;
    --claude-desktop) HARNESSES+=("claude-desktop") ;;
    --cursor) HARNESSES+=("cursor") ;;
    --windsurf) HARNESSES+=("windsurf") ;;
    --opencode) HARNESSES+=("opencode") ;;
    --gemini) HARNESSES+=("gemini") ;;
    --zed) HARNESSES+=("zed") ;;
    --vscode) HARNESSES+=("vscode") ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done

if [[ "${DO_BUILD}" -eq 1 ]]; then
  echo "[codex-sky-rs] building release binaries..."
  cargo build --release --workspace --manifest-path "${REPO_DIR}/Cargo.toml"
fi

echo "[codex-sky-rs] installing binaries into ${BIN_DIR}..."
mkdir -p "${BIN_DIR}"
install -m 755 "${REPO_DIR}/target/release/sky_linux" "${BIN_DIR}/sky_linux"
install -m 755 "${REPO_DIR}/target/release/node_repl" "${BIN_DIR}/node_repl"
install -m 755 "${REPO_DIR}/target/release/cua_repl" "${BIN_DIR}/cua_repl"

echo "[codex-sky-rs] installing skill..."
mkdir -p "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}"
install -m 644 "${REPO_DIR}/skills/codex-sky/SKILL.md" "${AGENTS_SKILL_DIR}/SKILL.md"
ln -sfn "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}/codex-sky"

if [[ "${BINARIES_ONLY}" -eq 1 ]]; then
  echo "[codex-sky-rs] installed binaries + skill (skipped MCP config patching)."
  exit 0
fi

if [[ "${ALL_HARNESSES}" -eq 1 ]]; then
  HARNESSES=(antigravity codex claude-code claude-desktop cursor windsurf opencode gemini zed vscode)
elif [[ "${#HARNESSES[@]}" -eq 0 ]]; then
  HARNESSES=("antigravity")
fi

python3 - "${BIN_DIR}" "${REPO_DIR}/skills/codex-sky/SKILL.md" "${ALL_HARNESSES}" "${HARNESSES[@]}" << 'PY'
import json, os, re, shutil, sys
from pathlib import Path

bin_dir = sys.argv[1]
skill_src = Path(sys.argv[2])
only_if_parent_exists = sys.argv[3] == "1"
targets = sys.argv[4:]
home = Path.home()

env_block = {
    "CUA_REPL_ENABLED_SURFACES": "computer",
    "CUA_REPL_NODE_REPL_PATH": f"{bin_dir}/node_repl",
    "OAI_SKY_LINUX_BIN": f"{bin_dir}/sky_linux",
    "OAI_SKY_LINUX_CLIENT": "auto",
}
cua_cmd = f"{bin_dir}/cua_repl"

def patch_json(path: Path, root_key: str, entry: dict):
    if only_if_parent_exists and not path.parent.exists() and not path.exists():
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    data = {}
    if path.exists():
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except Exception:
            data = {}
    section = data.setdefault(root_key, {})
    section["codex-sky"] = entry
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return True

def patch_codex_toml(path: Path):
    if only_if_parent_exists and not path.parent.exists() and not path.exists():
        return False
    path.parent.mkdir(parents=True, exist_ok=True)
    text = path.read_text(encoding="utf-8") if path.exists() else ""
    block = (
        '[mcp_servers.codex-sky]\n'
        f'command = "{cua_cmd}"\n'
        'args = []\n'
        'startup_timeout_sec = 120\n\n'
        '[mcp_servers.codex-sky.env]\n'
        'CUA_REPL_ENABLED_SURFACES = "computer"\n'
        f'CUA_REPL_NODE_REPL_PATH = "{bin_dir}/node_repl"\n'
        f'OAI_SKY_LINUX_BIN = "{bin_dir}/sky_linux"\n'
        'OAI_SKY_LINUX_CLIENT = "auto"\n'
    )
    pattern = re.compile(
        r'(?ms)^\[mcp_servers\.codex-sky\].*?(?=^\[(?!(?:mcp_servers\.codex-sky\b))|\Z)'
    )
    if pattern.search(text):
        text = pattern.sub(block + "\n", text)
    else:
        if text and not text.endswith("\n"):
            text += "\n"
        if text:
            text += "\n"
        text += block
    path.write_text(text, encoding="utf-8")
    return True

configured = []
for h in targets:
    if h == "antigravity":
        p = home / ".gemini/config/mcp_config.json"
        if patch_json(p, "mcpServers", {"command": cua_cmd, "args": [], "disabled": False, "env": env_block}):
            configured.append(f"antigravity ({p})")
    elif h == "codex":
        p = home / ".codex/config.toml"
        if patch_codex_toml(p):
            configured.append(f"codex ({p})")
    elif h == "claude-code":
        p = home / ".claude.json"
        if patch_json(p, "mcpServers", {"type": "stdio", "command": cua_cmd, "args": [], "env": env_block}):
            sk = home / ".claude/skills/codex-sky/SKILL.md"
            sk.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(skill_src, sk)
            configured.append(f"claude-code ({p})")
    elif h == "claude-desktop":
        p = home / ".config/Claude/claude_desktop_config.json"
        if patch_json(p, "mcpServers", {"command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"claude-desktop ({p})")
    elif h == "cursor":
        p = home / ".cursor/mcp.json"
        if patch_json(p, "mcpServers", {"command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"cursor ({p})")
    elif h == "windsurf":
        p = home / ".codeium/windsurf/mcp_config.json"
        if patch_json(p, "mcpServers", {"command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"windsurf ({p})")
    elif h == "opencode":
        p = home / ".config/opencode/opencode.json"
        if patch_json(p, "mcp", {"type": "local", "command": [cua_cmd], "enabled": True, "environment": env_block}):
            configured.append(f"opencode ({p})")
    elif h == "gemini":
        p = home / ".gemini/settings.json"
        if patch_json(p, "mcpServers", {"command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"gemini ({p})")
    elif h == "zed":
        p = home / ".config/zed/settings.json"
        if patch_json(p, "context_servers", {"command": {"path": cua_cmd, "args": [], "env": env_block}}):
            configured.append(f"zed ({p})")
    elif h == "vscode":
        p = home / ".config/Code/User/mcp.json"
        if patch_json(p, "servers", {"type": "stdio", "command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"vscode ({p})")

print("[codex-sky-rs] configured harnesses:")
for item in configured:
    print("  -", item)
PY
