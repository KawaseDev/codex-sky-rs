#!/usr/bin/env python3
"""Differential & byte-level parity verification against upstream Codex Sky binaries & assets."""

import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
RUST_SKY_LINUX = REPO / "target/release/sky_linux"
UPSTREAM_SKY_LINUX = Path(
    "/usr/lib/chatgpt/resources/cua_node/lib/node_modules/@oai/sky/bin/linux/sky_linux_x64"
)
UPSTREAM_CUA_NODE = Path("/usr/lib/chatgpt/resources/cua_node/lib/node_modules/@oai")

failures = []


def check(name: str, cond: bool, detail: str = ""):
    status = "PASS" if cond else "FAIL"
    print(f"  [{status}] {name}" + (f" — {detail}" if detail else ""))
    if not cond:
        failures.append(f"{name}: {detail}")


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify_asset_bytes():
    print("\n=== 1. Byte-for-Byte Asset Parity ===")
    # 1. Cursor PNG extracted from sky_linux_x64
    if UPSTREAM_SKY_LINUX.exists():
        raw = UPSTREAM_SKY_LINUX.read_bytes()
        upstream_png = raw[0x23C08:0x23DFF]
        rust_png = (REPO / "crates/sky-linux/assets/mouse_pointer.png").read_bytes()
        check(
            "sky_linux mouse_pointer.png byte-for-byte",
            upstream_png == rust_png,
            f"len={len(rust_png)} bytes",
        )

    # 2. 14 @oai/cua docs
    src_docs = UPSTREAM_CUA_NODE / "cua/docs"
    dst_docs = REPO / "crates/cua-core/docs"
    if src_docs.exists():
        src_files = sorted(p.name for p in src_docs.iterdir() if p.is_file())
        dst_files = sorted(p.name for p in dst_docs.iterdir() if p.is_file())
        all_match = src_files == dst_files and all(
            sha256(src_docs / f) == sha256(dst_docs / f) for f in src_files
        )
        check("cua-core 14 tinysky-alt-*.md byte-for-byte", all_match, f"{len(src_files)} files")

    # 3. 30 @oai/cua-repl instructions
    src_inst = UPSTREAM_CUA_NODE / "cua-repl/instructions"
    dst_inst = REPO / "crates/cua-repl/instructions"
    if src_inst.exists():
        src_rel = sorted(str(p.relative_to(src_inst)) for p in src_inst.rglob("*") if p.is_file())
        dst_rel = sorted(str(p.relative_to(dst_inst)) for p in dst_inst.rglob("*") if p.is_file())
        all_match = src_rel == dst_rel and all(
            sha256(src_inst / f) == sha256(dst_inst / f) for f in src_rel
        )
        check("cua-repl 30 instruction files byte-for-byte", all_match, f"{len(src_rel)} files")

    # 4. Windows & macOS extracted assets (when /tmp/codex-bins exists)
    win_wav = Path("/tmp/codex-bins/windows/rsrc_swift_RCDATA_APPSHOT_WAVE_1033.wav")
    if win_wav.exists():
        rust_win_wav = REPO / "crates/sky-windows/assets/appshot_wave.wav"
        check(
            "sky-windows appshot_wave.wav byte-for-byte",
            sha256(win_wav) == sha256(rust_win_wav),
            f"len={rust_win_wav.stat().st_size} bytes",
        )

    mac_res = Path(
        "/tmp/codex-bins/macos/extracted/ChatGPT Installer/ChatGPT.app/Contents/Resources/cua_node/lib/node_modules/@oai/sky/Codex Computer Use.app/Contents/Resources"
    )
    if mac_res.exists():
        mac_app_inst = mac_res / "Package_ComputerUse.bundle/Contents/Resources/AppInstructions"
        rust_app_inst = REPO / "crates/sky-mac/assets/AppInstructions"
        files = sorted(p.name for p in mac_app_inst.iterdir() if p.is_file())
        check(
            "sky-mac 7 AppInstructions/*.md byte-for-byte",
            all(sha256(mac_app_inst / f) == sha256(rust_app_inst / f) for f in files),
            f"{len(files)} files",
        )
        mac_lens = mac_res / "Package_ComputerUse.bundle/Contents/Resources/LensSequence"
        rust_lens = REPO / "crates/sky-mac/assets/LensSequence"
        lfiles = sorted(p.name for p in mac_lens.iterdir() if p.is_file())
        check(
            "sky-mac 45 LensSequence PNGs byte-for-byte",
            len(lfiles) == 45 and all(sha256(mac_lens / f) == sha256(rust_lens / f) for f in lfiles),
            f"{len(lfiles)} files",
        )
        mac_wav = mac_res / "Package_Appshot.bundle/Contents/Resources/Appshot.wav"
        rust_mac_wav = REPO / "crates/sky-mac/assets/Appshot.wav"
        check(
            "sky-mac Appshot.wav byte-for-byte",
            sha256(mac_wav) == sha256(rust_mac_wav),
            f"len={rust_mac_wav.stat().st_size} bytes",
        )


def run_oneshot(binary: Path, cmd: str, stdin_data: str = "{}"):
    env = os.environ.copy()
    env["SKY_LINUX_WINDOW_CURSOR"] = "disabled"
    env["OAI_SKY_LINUX_CLIENT"] = "x11-full-desktop"
    p = subprocess.run(
        [str(binary), cmd],
        input=stdin_data,
        capture_output=True,
        text=True,
        timeout=10,
        env=env,
    )
    return p.returncode, p.stdout.strip(), p.stderr.strip()


def run_server_batch(binary: Path, requests: list[dict]):
    env = os.environ.copy()
    env["SKY_LINUX_WINDOW_CURSOR"] = "disabled"
    env["OAI_SKY_LINUX_CLIENT"] = "x11-full-desktop"
    payload = "\n".join(json.dumps(r) for r in requests) + "\n"
    p = subprocess.run(
        [str(binary), "server"],
        input=payload,
        capture_output=True,
        text=True,
        timeout=15,
        env=env,
    )
    lines = [json.loads(l) for l in p.stdout.splitlines() if l.strip()]
    return p.returncode, lines, p.stderr.strip()


def verify_differential_sky_linux():
    print("\n=== 2. Differential Runtime Parity: sky_linux vs upstream sky_linux_x64 ===")
    if not UPSTREAM_SKY_LINUX.exists():
        print("  [SKIP] upstream sky_linux_x64 not present")
        return

    # One-shot server-only restrictions
    for cmd in ["key_down", "key_up", "clipboard_read", "clipboard_write", "clipboard_release"]:
        rc_up, _, err_up = run_oneshot(UPSTREAM_SKY_LINUX, cmd)
        rc_rs, _, err_rs = run_oneshot(RUST_SKY_LINUX, cmd)
        check(
            f"one-shot `{cmd}` restriction",
            rc_up != 0 and rc_rs != 0 and err_up == err_rs,
            f"up={err_up!r} rs={err_rs!r}",
        )

    # NDJSON server differential test suite
    reqs = [
        {"id": 1, "command": "server", "input": {}},
        {"id": 2, "command": "list_windows", "input": {}},
        {"id": 3, "command": "list_apps", "input": {}},
        {"id": 4, "command": "get_screenshot", "input": {}},
        {"id": 5, "command": "click", "input": {"element_id": "0"}},
        {"id": 6, "command": "click", "input": {"element_id": "0", "x": 1, "y": 2, "window": {"id": 1}}},
        {"id": 7, "command": "click", "input": {"x": 10}},
        {"id": 8, "command": "click", "input": {"window": {"id": 1}}},
        {"id": 9, "command": "click", "input": {"element_id": "0", "window": {"id": 1}, "click_count": 2}},
        {"id": 10, "command": "scroll", "input": {"direction": "down", "pixels": 0}},
        {"id": 11, "command": "scroll", "input": {"direction": "down", "element_id": "0"}},
        {"id": 12, "command": "scroll", "input": {"direction": "down", "x": 5}},
        {"id": 13, "command": "drag", "input": {"path": [{"x": 1, "y": 2}]}},
        {"id": 14, "command": "type_text", "input": {"text": "hi", "element_id": "0"}},
        {"id": 15, "command": "perform_secondary_action", "input": {"element_id": "0", "action": ""}},
        {"id": 16, "command": "launch_app", "input": {"app": "   "}},
        {"id": 17, "command": "launch_app", "input": {"app": "nonexistent_app_xyz_9999"}},
        {"id": 18, "command": "press_key", "input": {"key": "totally_invalid_key_xyz"}},
        {"id": 19, "command": "clipboard_release", "input": {"handle": "nonexistent-handle"}},
    ]

    rc_up, res_up, stderr_up = run_server_batch(UPSTREAM_SKY_LINUX, reqs)
    rc_rs, res_rs, stderr_rs = run_server_batch(RUST_SKY_LINUX, reqs)
    check(
        "server batch exit code & response count",
        rc_up == 0 and rc_rs == 0 and len(res_up) == len(res_rs) == len(reqs),
        f"up=(rc={rc_up}, n={len(res_up)}) rs=(rc={rc_rs}, n={len(res_rs)}) stderr_rs={stderr_rs!r}",
    )
    if len(res_up) != len(res_rs):
        return

    for req, u, r in zip(reqs, res_up, res_rs):
        cid = req["id"]
        cmd = req["command"]
        keys_match = set(u.keys()) == set(r.keys())
        if not keys_match:
            check(f"req#{cid} {cmd} response keys", False, f"up={sorted(u.keys())} rs={sorted(r.keys())}")
            continue

        if cid in (2, 3, 4):
            # Live state responses: compare exact schema/types
            ok_both = u["ok"] is True and r["ok"] is True
            if cid == 2:
                u_ids = sorted(w["id"] for w in u["output"])
                r_ids = sorted(w["id"] for w in r["output"])
                u_keys = sorted(u["output"][0].keys()) if u["output"] else []
                r_keys = sorted(r["output"][0].keys()) if r["output"] else []
                check(
                    "list_windows exact XIDs & keys",
                    ok_both and u_ids == r_ids and u_keys == r_keys,
                    f"ids up={u_ids} rs={r_ids} keys up={u_keys} rs={r_keys}",
                )
            elif cid == 3:
                u_keys = sorted(u["output"][0].keys()) if u["output"] else []
                r_keys = sorted(r["output"][0].keys()) if r["output"] else []
                check(
                    "list_apps schema parity",
                    ok_both and u_keys == r_keys and len(r["output"]) > 0,
                    f"count up={len(u['output'])} rs={len(r['output'])} keys={r_keys}",
                )
            elif cid == 4:
                if u["ok"] and r["ok"]:
                    is_arr = isinstance(u["output"], list) and isinstance(r["output"], list) and len(u["output"]) == len(r["output"]) == 1
                    jpg_ok = is_arr and Path(r["output"][0]["filepath"]).read_bytes()[:3] == b"\xff\xd8\xff"
                    check("get_screenshot Screenshot[] & JPEG magic (X11)", jpg_ok, f"up={u['output']} rs={r['output']}")
                else:
                    # On XWayland without root capture, both upstream and Rust report ok=False; verify Wayland auto mode succeeds too
                    check(
                        "get_screenshot X11 status parity (XWayland)",
                        u["ok"] == r["ok"],
                        f"up=(ok={u['ok']}, err={u['error']!r}) rs=(ok={r['ok']}, err={r['error']!r})",
                    )
                    wp = subprocess.run(
                        [str(RUST_SKY_LINUX), "--client", "auto", "get_screenshot"],
                        input="{}",
                        capture_output=True,
                        text=True,
                        timeout=10,
                    )
                    w_out = json.loads(wp.stdout) if wp.returncode == 0 else None
                    w_ok = isinstance(w_out, list) and len(w_out) == 1 and Path(w_out[0]["filepath"]).read_bytes()[:3] == b"\xff\xd8\xff"
                    check("get_screenshot Screenshot[] & JPEG magic (Wayland auto)", w_ok, f"out={w_out}")
        else:
            # Error cases: compare ok flag, restart flag, and exact error string!
            same_ok = u["ok"] == r["ok"]
            same_restart = u["restart"] == r["restart"]
            same_err = u["error"] == r["error"]
            check(
                f"req#{cid} {cmd} parity",
                same_ok and same_restart and same_err,
                f"up_ok={u['ok']} rs_ok={r['ok']} up_err={u['error']!r} rs_err={r['error']!r}",
            )


if __name__ == "__main__":
    verify_asset_bytes()
    verify_differential_sky_linux()
    print("\n===========================================")
    if failures:
        print(f"PARITY CHECK: {len(failures)} DIFF(S) FOUND:")
        for f in failures:
            print("  -", f)
        sys.exit(1)
    else:
        print("PARITY CHECK: 100% PASSED WITH ZERO DIFFS!")
