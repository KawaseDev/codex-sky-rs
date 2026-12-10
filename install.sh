#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="${HOME}/.local/bin"
AGENTS_SKILL_DIR="${HOME}/.agents/skills/codex-sky"
GEMINI_SKILLS_DIR="${HOME}/.gemini/config/skills"
MCP_CONFIG="${HOME}/.gemini/config/mcp_config.json"

echo "[codex-sky-rs] building release binaries..."
cargo build --release --workspace --manifest-path "${REPO_DIR}/Cargo.toml"

echo "[codex-sky-rs] installing binaries into ${BIN_DIR}..."
mkdir -p "${BIN_DIR}"
install -m 755 "${REPO_DIR}/target/release/sky_linux" "${BIN_DIR}/sky_linux"
install -m 755 "${REPO_DIR}/target/release/node_repl" "${BIN_DIR}/node_repl"
install -m 755 "${REPO_DIR}/target/release/cua_repl" "${BIN_DIR}/cua_repl"

echo "[codex-sky-rs] installing Antigravity skill..."
mkdir -p "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}"
install -m 644 "${REPO_DIR}/skills/codex-sky/SKILL.md" "${AGENTS_SKILL_DIR}/SKILL.md"
ln -sfn "${AGENTS_SKILL_DIR}" "${GEMINI_SKILLS_DIR}/codex-sky"

if [[ -f "${MCP_CONFIG}" ]]; then
  echo "[codex-sky-rs] registering codex-sky MCP server in ${MCP_CONFIG}..."
  python3 - "${MCP_CONFIG}" "${BIN_DIR}" << 'PY'
import json, sys
cfg_path, bin_dir = sys.argv[1], sys.argv[2]
with open(cfg_path, "r", encoding="utf-8") as f:
    data = json.load(f)
servers = data.setdefault("mcpServers", {})
servers["codex-sky"] = {
    "command": f"{bin_dir}/cua_repl",
    "args": [],
    "disabled": False,
    "env": {
        "CUA_REPL_ENABLED_SURFACES": "computer",
        "CUA_REPL_NODE_REPL_PATH": f"{bin_dir}/node_repl",
        "OAI_SKY_LINUX_BIN": f"{bin_dir}/sky_linux",
        "OAI_SKY_LINUX_CLIENT": "auto",
    },
}
with open(cfg_path, "w", encoding="utf-8") as f:
    json.dump(data, f, indent=2)
    f.write("\n")
PY
fi

echo "[codex-sky-rs] installed successfully:"
echo "  binaries : ${BIN_DIR}/{sky_linux,node_repl,cua_repl}"
echo "  skill    : ${GEMINI_SKILLS_DIR}/codex-sky -> ${AGENTS_SKILL_DIR}"
echo "  mcp      : codex-sky (${MCP_CONFIG})"
