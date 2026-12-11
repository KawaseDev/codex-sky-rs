#!/usr/bin/env bash
set -euo pipefail

REPO_SLUG="KawaseDev/sky-computer-use-rs"
RAW_BASE="https://raw.githubusercontent.com/${REPO_SLUG}/main"
BIN_DIR="${HOME}/.local/bin"
AGENTS_SKILL_DIR="${HOME}/.agents/skills/codex-sky"
GEMINI_SKILLS_DIR="${HOME}/.gemini/config/skills"

SCRIPT_DIR=""
if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

FROM_SOURCE=0
SKIP_BUILD=0
BINARIES_ONLY=0
ALL_HARNESSES=0
UNINSTALL=0
RELEASE_TAG="latest"
HARNESSES=()

usage() {
  cat << 'EOF'
sky-computer-use-rs installer (Linux & macOS)

Downloads prebuilt release binaries (or builds from source in a local clone / --from-source),
installs binaries into ~/.local/bin, installs the codex-sky skill, and auto-configures MCP
entries for your chosen AI coding harnesses — zero manual JSON/TOML editing required.

Usage:
  curl -fsSL https://raw.githubusercontent.com/KawaseDev/sky-computer-use-rs/main/install.sh | bash -s -- [OPTIONS]
  ./install.sh [OPTIONS]

Harness Targets (combine any, or pass --all):
  --all              Auto-detect and configure every installed harness on this machine
  --antigravity      Configure Antigravity (~/.gemini/config/mcp_config.json + skill)
  --codex            Configure OpenAI Codex CLI / App (~/.codex/config.toml + skill)
  --claude-code      Configure Claude Code (~/.claude.json + ~/.claude/skills/codex-sky)
  --claude-desktop   Configure Claude Desktop (Linux/macOS claude_desktop_config.json)
  --cursor           Configure Cursor (~/.cursor/mcp.json)
  --windsurf         Configure Windsurf (~/.codeium/windsurf/mcp_config.json)
  --opencode         Configure OpenCode (~/.config/opencode/opencode.json)
  --gemini           Configure Gemini CLI (~/.gemini/settings.json)
  --zed              Configure Zed (~/.config/zed/settings.json)
  --vscode           Configure VS Code Copilot MCP (User/mcp.json)

Install Modes:
  --binaries-only    Install binaries + skill only (do not touch MCP configs)
  --from-source      Force building from source with Cargo instead of downloading release binaries
  --skip-build       When inside a local clone, reuse existing target/release binaries
  --version <TAG>    Install a specific GitHub Release tag (e.g. v0.1.0; default: latest)
  --uninstall        Remove codex-sky MCP entries from all harnesses + remove binaries & skill
  -h, --help         Show this help
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --all) ALL_HARNESSES=1 ;;
    --binaries-only) BINARIES_ONLY=1 ;;
    --from-source) FROM_SOURCE=1 ;;
    --skip-build) SKIP_BUILD=1 ;;
    --uninstall) UNINSTALL=1 ;;
    --version)
      shift
      [[ $# -gt 0 ]] || { echo "Missing value for --version" >&2; exit 2; }
      RELEASE_TAG="$1"
      ;;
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

OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "${OS_RAW}" in
  Linux) OS_KIND="linux" ;;
  Darwin) OS_KIND="macos" ;;
  *) echo "[sky-computer-use-rs] unsupported OS: ${OS_RAW} (use install.ps1 on Windows)" >&2; exit 1 ;;
esac

case "${OS_KIND}:${ARCH_RAW}" in
  linux:x86_64|linux:amd64) TARGET_TRIPLE="x86_64-unknown-linux-gnu"; PLATFORM_BIN="sky_linux" ;;
  linux:aarch64|linux:arm64) TARGET_TRIPLE="aarch64-unknown-linux-gnu"; PLATFORM_BIN="sky_linux" ;;
  macos:arm64|macos:aarch64) TARGET_TRIPLE="aarch64-apple-darwin"; PLATFORM_BIN="sky_mac" ;;
  macos:x86_64) TARGET_TRIPLE="x86_64-apple-darwin"; PLATFORM_BIN="sky_mac" ;;
  *) echo "[sky-computer-use-rs] unsupported platform: ${OS_RAW}/${ARCH_RAW}" >&2; exit 1 ;;
esac

if [[ "${UNINSTALL}" -eq 1 ]]; then
  echo "[sky-computer-use-rs] uninstalling binaries, skills, and MCP entries..."
  rm -f "${BIN_DIR}/sky_linux" "${BIN_DIR}/sky_mac" "${BIN_DIR}/node_repl" "${BIN_DIR}/cua_repl"
  rm -rf "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}/codex-sky" "${HOME}/.claude/skills/codex-sky" "${HOME}/.codex/skills/codex-sky"
  python3 - "${OS_KIND}" << 'PY'
import json, re, sys
from pathlib import Path

os_kind = sys.argv[1]
home = Path.home()

json_targets = [
    (home / ".gemini/config/mcp_config.json", "mcpServers"),
    (home / ".claude.json", "mcpServers"),
    (
        (home / "Library/Application Support/Claude/claude_desktop_config.json")
        if os_kind == "macos"
        else (home / ".config/Claude/claude_desktop_config.json"),
        "mcpServers",
    ),
    (home / ".cursor/mcp.json", "mcpServers"),
    (home / ".codeium/windsurf/mcp_config.json", "mcpServers"),
    (home / ".config/opencode/opencode.json", "mcp"),
    (home / ".gemini/settings.json", "mcpServers"),
    (home / ".config/zed/settings.json", "context_servers"),
    (
        (home / "Library/Application Support/Code/User/mcp.json")
        if os_kind == "macos"
        else (home / ".config/Code/User/mcp.json"),
        "servers",
    ),
]

for path, root_key in json_targets:
    if not path.exists():
        continue
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if isinstance(data.get(root_key), dict) and "codex-sky" in data[root_key]:
            del data[root_key]["codex-sky"]
            path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
            print(f"  - removed codex-sky from {path}")
    except Exception as exc:
        print(f"  ! skipped {path}: {exc}", file=sys.stderr)

codex_toml = home / ".codex/config.toml"
if codex_toml.exists():
    text = codex_toml.read_text(encoding="utf-8")
    pattern = re.compile(
        r'(?ms)\n?^\[mcp_servers\.codex-sky\].*?(?=^\[(?!(?:mcp_servers\.codex-sky\b))|\Z)'
    )
    new_text = pattern.sub("", text)
    if new_text != text:
        codex_toml.write_text(new_text.rstrip() + "\n", encoding="utf-8")
        print(f"  - removed codex-sky from {codex_toml}")
PY
  echo "[sky-computer-use-rs] uninstalled cleanly."
  exit 0
fi

TEMP_WORK="$(mktemp -d)"
trap 'rm -rf "${TEMP_WORK}"' EXIT

IN_LOCAL_REPO=0
if [[ -n "${SCRIPT_DIR}" && -f "${SCRIPT_DIR}/Cargo.toml" && -d "${SCRIPT_DIR}/crates/cua-repl" ]]; then
  IN_LOCAL_REPO=1
fi

install_from_local_repo() {
  local repo="$1"
  if [[ "${SKIP_BUILD}" -eq 0 ]]; then
    echo "[sky-computer-use-rs] building release binaries (${PLATFORM_BIN}, node_repl, cua_repl)..."
    cargo build --release --manifest-path "${repo}/Cargo.toml" -p "${PLATFORM_BIN//_/-}" -p node-repl -p cua-repl
  fi
  mkdir -p "${BIN_DIR}"
  install -m 755 "${repo}/target/release/${PLATFORM_BIN}" "${BIN_DIR}/${PLATFORM_BIN}"
  install -m 755 "${repo}/target/release/node_repl" "${BIN_DIR}/node_repl"
  install -m 755 "${repo}/target/release/cua_repl" "${BIN_DIR}/cua_repl"
  SKILL_SRC="${repo}/skills/codex-sky/SKILL.md"
}

try_install_from_release() {
  local asset_name="sky-computer-use-rs-${TARGET_TRIPLE}.tar.gz"
  local url
  if [[ "${RELEASE_TAG}" == "latest" ]]; then
    url="https://github.com/${REPO_SLUG}/releases/latest/download/${asset_name}"
  else
    url="https://github.com/${REPO_SLUG}/releases/download/${RELEASE_TAG}/${asset_name}"
  fi

  echo "[sky-computer-use-rs] downloading prebuilt release (${TARGET_TRIPLE}) from ${url}..."
  if ! curl -fsSL --retry 2 -o "${TEMP_WORK}/${asset_name}" "${url}"; then
    return 1
  fi

  mkdir -p "${TEMP_WORK}/extract" "${BIN_DIR}"
  tar -xzf "${TEMP_WORK}/${asset_name}" -C "${TEMP_WORK}/extract"

  for bin in "${PLATFORM_BIN}" node_repl cua_repl; do
    if [[ ! -f "${TEMP_WORK}/extract/${bin}" ]]; then
      echo "[sky-computer-use-rs] archive missing binary: ${bin}" >&2
      return 1
    fi
    install -m 755 "${TEMP_WORK}/extract/${bin}" "${BIN_DIR}/${bin}"
  done

  if [[ -f "${TEMP_WORK}/extract/SKILL.md" ]]; then
    SKILL_SRC="${TEMP_WORK}/extract/SKILL.md"
  elif [[ -f "${TEMP_WORK}/extract/skills/codex-sky/SKILL.md" ]]; then
    SKILL_SRC="${TEMP_WORK}/extract/skills/codex-sky/SKILL.md"
  else
    curl -fsSL "${RAW_BASE}/skills/codex-sky/SKILL.md" -o "${TEMP_WORK}/SKILL.md"
    SKILL_SRC="${TEMP_WORK}/SKILL.md"
  fi
  return 0
}

SKILL_SRC=""
if [[ "${FROM_SOURCE}" -eq 1 || ( "${IN_LOCAL_REPO}" -eq 1 && "${RELEASE_TAG}" == "latest" ) ]]; then
  if [[ "${IN_LOCAL_REPO}" -eq 1 ]]; then
    install_from_local_repo "${SCRIPT_DIR}"
  else
    echo "[sky-computer-use-rs] cloning ${REPO_SLUG} to build from source..."
    git clone --depth 1 "https://github.com/${REPO_SLUG}.git" "${TEMP_WORK}/src"
    install_from_local_repo "${TEMP_WORK}/src"
  fi
else
  if ! try_install_from_release; then
    echo "[sky-computer-use-rs] prebuilt archive for ${TARGET_TRIPLE} unavailable; falling back to source build..."
    command -v cargo >/dev/null 2>&1 || {
      echo "[sky-computer-use-rs] cargo is required to build from source (https://rustup.rs)" >&2
      exit 1
    }
    git clone --depth 1 "https://github.com/${REPO_SLUG}.git" "${TEMP_WORK}/src"
    install_from_local_repo "${TEMP_WORK}/src"
  fi
fi

echo "[sky-computer-use-rs] installing skill..."
mkdir -p "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}"
install -m 644 "${SKILL_SRC}" "${AGENTS_SKILL_DIR}/SKILL.md"
ln -sfn "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}/codex-sky"

if [[ "${BINARIES_ONLY}" -eq 1 ]]; then
  echo "[sky-computer-use-rs] installed binaries into ${BIN_DIR} and skill into ${AGENTS_SKILL_DIR}."
  exit 0
fi

if [[ "${ALL_HARNESSES}" -eq 1 ]]; then
  HARNESSES=(antigravity codex claude-code claude-desktop cursor windsurf opencode gemini zed vscode)
elif [[ "${#HARNESSES[@]}" -eq 0 ]]; then
  # Default: auto-detect all installed harnesses; fall back to Antigravity if none detected.
  ALL_HARNESSES=1
  HARNESSES=(antigravity codex claude-code claude-desktop cursor windsurf opencode gemini zed vscode)
fi

python3 - "${BIN_DIR}" "${SKILL_SRC}" "${OS_KIND}" "${PLATFORM_BIN}" "${ALL_HARNESSES}" "${HARNESSES[@]}" << 'PY'
import json, os, re, shutil, sys
from pathlib import Path

bin_dir = sys.argv[1]
skill_src = Path(sys.argv[2])
os_kind = sys.argv[3]
platform_bin = sys.argv[4]
only_if_parent_exists = sys.argv[5] == "1"
targets = sys.argv[6:]
home = Path.home()

cua_cmd = f"{bin_dir}/cua_repl"
env_block = {
    "CUA_REPL_ENABLED_SURFACES": "computer",
    "CUA_REPL_NODE_REPL_PATH": f"{bin_dir}/node_repl",
}
if os_kind == "linux":
    env_block["OAI_SKY_LINUX_BIN"] = f"{bin_dir}/{platform_bin}"
    env_block["OAI_SKY_LINUX_CLIENT"] = "auto"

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
    env_lines = "\n".join(f'{k} = "{v}"' for k, v in env_block.items())
    block = (
        '[mcp_servers.codex-sky]\n'
        f'command = "{cua_cmd}"\n'
        'args = []\n'
        'startup_timeout_sec = 120\n\n'
        '[mcp_servers.codex-sky.env]\n'
        f'{env_lines}\n'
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
            sk = home / ".codex/skills/codex-sky/SKILL.md"
            sk.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(skill_src, sk)
            configured.append(f"codex ({p})")
    elif h == "claude-code":
        p = home / ".claude.json"
        if patch_json(p, "mcpServers", {"type": "stdio", "command": cua_cmd, "args": [], "env": env_block}):
            sk = home / ".claude/skills/codex-sky/SKILL.md"
            sk.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(skill_src, sk)
            configured.append(f"claude-code ({p})")
    elif h == "claude-desktop":
        p = (
            home / "Library/Application Support/Claude/claude_desktop_config.json"
            if os_kind == "macos"
            else home / ".config/Claude/claude_desktop_config.json"
        )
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
        p = (
            home / "Library/Application Support/Code/User/mcp.json"
            if os_kind == "macos"
            else home / ".config/Code/User/mcp.json"
        )
        if patch_json(p, "servers", {"type": "stdio", "command": cua_cmd, "args": [], "env": env_block}):
            configured.append(f"vscode ({p})")

print("[sky-computer-use-rs] installed binaries:")
print(f"  - {bin_dir}/{platform_bin}")
print(f"  - {bin_dir}/node_repl")
print(f"  - {bin_dir}/cua_repl")
print("[sky-computer-use-rs] configured harnesses:")
if configured:
    for item in configured:
        print(f"  - {item}")
else:
    print("  (none auto-detected; pass an explicit flag like --antigravity, --claude-code, or --cursor)")
PY
