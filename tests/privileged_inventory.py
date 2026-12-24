#!/usr/bin/env python3
"""Check the reviewed AIOS source boundary. Read-only, Python 3.11+, no build or network."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import sys
import tomllib


PACKAGES = ("boot", "kernel", "contracts", "runtime", "vijnanamaya", "manomaya", "pranamaya")
ARCH = "kernel/src/arch/"
ASSEMBLY = {ARCH + "x86_64/entry.S", ARCH + "aarch64/transition.S",
            "boot/src/user/x86_64.S", "boot/src/user/aarch64.S"}
RAW_RUST = {
    "boot/src/user/domain.rs",
    "boot/src/main.rs", "kernel/src/stillness.rs", ARCH + "mod.rs",
    ARCH + "x86_64.rs", ARCH + "x86_64/tasks.rs",
    ARCH + "aarch64.rs", ARCH + "aarch64/tasks.rs",
}
CONFIG = ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml")

# Navigation index, deliberately inclusive of fixtures, declarations and tests.
# The source fingerprint covers whole files, including macros and multiline operands.
RULES = {
    "unsafe": r"\bunsafe\b",
    "asm": r"\b(?:global_asm|naked_asm|asm)\s*!",
    "abi": r'\bextern\s*"|#\[(?:no_mangle|export_name|link_section|naked)\b',
    "firmware": r"\b(?:efi_main|get_memory_map|exit_boot_services|set_watchdog_timer|disable_watchdog|inspect_map|MemoryMap|install_frames|install_frame_pages|image_page|frame_pages|boot_services)\b",
    "hardware": r"\b(?:inb|outb|io_wait|read32|write32|read_volatile|write_volatile|__cpuid|lidt|lgdt|ltr)\b",
    "mapping": r"\b(?:root|l1|l2|l3|leaf|privileged|idt|gdt|tss|prepare_pool|install_descriptors|identity|writable_identity|switch_root|aios_aa64_enter|aios_task_enter)\b",
    "dispatch": r"\b(?:prepare_tasks|reset_task|task_call|TaskOp|DispatchBank|ProcessStop|process_run|ProcessBank|Workers|install_workers|user_stack_top|account_tick|aios_aa64_task_tick|aios_x86_64_timer_handler)\b",
    "time": r"\b(?:on_timer_irq|arm_timer_irq|irq_ticks|read_ticks|calibrate|Calibration|wait_after|wake_armed|exception_level|idle_once|enter_stillness|halt|watchdog::\w+|time::ticks)\b",
    "authority": r"\b(?:VitalityAuthority|CallerContext|mint_vitality|authorize_vitality|authorize_creator|fresh_seal|lifecycle_only|authority|delegate_allocation|delegate_reserve|delegate_staging|StagingPort|StagingRight|staging_port|admit|revoke_entity|revoke_capability|check_capability|caller_is_live|grant_endpoint|quarantine|release_both)\b",
    "ipc": r"\b(?:ipc_send|ipc_recv|ipc_recv_band|spanda_send|spanda_recv|grant_stream_read|alloc_stream|stream_read|stream_write|stream_with_mut|release_stream)\b",
    "memory": r"\b(?:frame_\w+|pin|transfer_in|transfer_out|settle|retire_slot)\b",
    "device": r"\b(?:serial::\w+|serial_\w+|DeviceRequest|ConsoleGrants|submit_authorized|bind_endpoint|unbind_endpoint|bind_console|pulse_console)\b",
    "control": r"\b(?:Command::\w+|paused|self_heal_cycle|record_heartbeat|request_recovery|confirm_restart|report|stop_task|retire_probe|execute_approved|cancel_approval|cancel_pending)\b",
}
PATTERNS = {key: re.compile(pattern) for key, pattern in RULES.items()}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load_sources(root):
    """Read the working tree, including newly created but untracked source files."""
    files = {}

    def add(path):
        name = path.relative_to(root).as_posix()
        require(path.is_file() and not path.is_symlink(), f"missing or linked input {name}")
        files[name] = path.read_text(encoding="utf-8")  # normalize CRLF on Windows

    require(not (root / ".cargo").is_symlink(), "linked .cargo directory")
    for name in CONFIG:
        add(root / name)
    for name in (".cargo/config", "build.rs"):
        require(not (root / name).exists(), f"unreviewed build input {name}")
    members = tomllib.loads(files["Cargo.toml"])["workspace"]["members"]
    require(sorted(members) == sorted(PACKAGES), "workspace changed, review package ownership")
    for member in PACKAGES:
        crate = root / member
        require(not crate.is_symlink(), f"linked package {member}")
        if member == "boot":
            add(crate / "build.rs")
        else:
            require(not (crate / "build.rs").exists(), f"unreviewed build script in {member}")
        add(crate / "Cargo.toml")
        stack = [crate / "src"]
        while stack:
            directory = stack.pop()
            require(not directory.is_symlink(), f"linked source directory {directory}")
            for path in directory.iterdir():
                if path.is_dir():
                    stack.append(path)
                else:
                    name = path.relative_to(root).as_posix()
                    require(path.suffix == ".rs" or name in ASSEMBLY, f"unreviewed source type {name}")
                    add(path)
    return files


def index(files):
    require("boot/build.rs" in files, "missing reviewed build script")
    require("#![forbid(unsafe_code)]" in files["boot/build.rs"].splitlines(),
            "missing unsafe ban in boot/build.rs")
    for name in files:
        require(Path(name).name != "build.rs" or name == "boot/build.rs",
                f"unreviewed build script {name}")
    for name in ASSEMBLY | RAW_RUST:
        require(name in files, f"missing reviewed machine interface {name}")
    for member in PACKAGES:
        if member not in ("boot", "kernel"):
            name = f"{member}/src/lib.rs"
            require("#![forbid(unsafe_code)]" in files[name].splitlines(), f"missing unsafe ban in {name}")
    require("#![deny(unsafe_op_in_unsafe_fn)]" in files["kernel/src/lib.rs"].splitlines(),
            "missing kernel unsafe operation lint")
    result = {}
    for name, text in sorted(files.items()):
        record = {"sha256": hashlib.sha256(text.encode("utf-8")).hexdigest()}
        if name.endswith(".rs"):
            for number, line in enumerate(text.splitlines(), 1):
                body = line.partition("//")[0]
                for key, pattern in PATTERNS.items():
                    if pattern.search(body):
                        if key in ("unsafe", "asm", "abi"):
                            require(name in RAW_RUST, f"unreviewed {key} at {name}:{number}")
                        record.setdefault(key, []).append(number)
        elif name in ASSEMBLY:
            record["assembly"] = [i for i, line in enumerate(text.splitlines(), 1)
                                  if line.partition("//")[0].strip()]
        result[name] = record
    return result


def render(records):
    # One line per file makes a review diff local to the changed source.
    return "{\n" + ",\n".join(
        f"  {json.dumps(name)}: {json.dumps(record, separators=(',', ':'))}"
        for name, record in sorted(records.items())
    ) + "\n}\n"


def sites(files, records):
    for name, record in sorted(records.items()):
        for number, line in enumerate(files[name].splitlines(), 1):
            keys = [k for k, rows in record.items() if k != "sha256" and number in rows]
            if keys:
                yield f"{name}:{number} [{','.join(keys)}] {line.strip()}\n"


def compare(expected, records):
    require(isinstance(expected, dict), "manifest must be a JSON object")
    differences = []
    for name in sorted(expected.keys() | records.keys()):
        if name not in expected:
            differences.append(f"+ {name} new file")
        elif name not in records:
            differences.append(f"- {name} removed file")
        elif expected[name] != records[name]:
            before, after = expected[name], records[name]
            require(isinstance(before, dict), f"bad manifest entry {name}")
            changes = sorted(k for k in before.keys() | after.keys() if before.get(k) != after.get(k))
            differences.append(f"~ {name} changed {', '.join(changes)}")
    require(not differences, "review boundary changes before acceptance\n" + "\n".join(differences))


def self_test(files, expected):
    """Exercise rejections in memory. Never change the source or the expected record."""
    def reject(name, replacement, target):
        trial = files.copy()
        if replacement is None:
            del trial[name]
        else:
            trial[name] = replacement
        try:
            compare(expected, index(trial))
        except ValueError as exc:
            if target in str(exc):
                return
            raise
        raise ValueError(f"accepted unexpected fixture {name}")

    reject(ARCH + "x86_64/entry.S", None, "missing reviewed machine interface")
    name = ARCH + "aarch64/transition.S"
    reject(name, files[name].replace("tlbi vmalle1", "nop", 1), "changed sha256")
    name = "kernel/src/core.rs"
    reject(name, files[name] + "\nfn extra() { self.mint_vitality(); }\n", "changed authority")
    reject("runtime/src/extra.rs", "fn extra() {}\n", "new file")
    reject("runtime/src/extra.rs", "unsafe fn extra() {}\n", "unreviewed unsafe")
    reject("kernel/src/extra.rs", 'global_asm!("nop");\n', "unreviewed asm")
    name = "pranamaya/src/lib.rs"
    reject(name, files[name].replace("#![forbid(unsafe_code)]", ""), "missing unsafe ban")
    name = "kernel/src/watchdog.rs"
    reject(name, files[name].replace("= 330;", "= 331;", 1), "changed sha256")
    reject("boot/build.rs", None, "missing reviewed build script")
    reject("build.rs", "fn main() {}", "unreviewed build script")
    reject("kernel/build.rs", "fn main() {}", "unreviewed build script")
    reject("boot/build.rs", files["boot/build.rs"] + "\n", "changed sha256")
    reject("boot/src/user/domain.rs", None, "missing reviewed machine interface")


def main():
    here = Path(__file__).resolve()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=here.parents[1], help="AIOS source tree")
    parser.add_argument("--manifest", type=Path, default=here.with_suffix(".json"))
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--emit", action="store_true", help="print an unapproved candidate JSON only")
    modes.add_argument("--sites", action="store_true", help="print indexed source locations after verification")
    modes.add_argument("--self-test", action="store_true", help="verify baseline and exercise rejection fixtures")
    args = parser.parse_args()
    files = load_sources(args.root.resolve(strict=True))
    records = index(files)
    if args.emit:
        sys.stdout.buffer.write(render(records).encode("utf-8"))
        return
    frozen = args.manifest.read_text(encoding="utf-8")
    expected = json.loads(frozen)
    require(isinstance(expected, dict) and frozen == render(expected),
            "manifest is not canonical, check formatting and duplicate keys")
    compare(expected, records)
    if args.self_test:
        self_test(files, expected)
    if args.sites:
        sys.stdout.buffer.write("".join(sites(files, records)).encode("utf-8"))
        return
    totals = {k: sum(len(r.get(k, [])) for r in records.values()) for k in (*RULES, "assembly")}
    print(f"privileged inventory PASS files={len(files)} raw_rust={len(RAW_RUST)} "
          f"assembly_files={len(ASSEMBLY)} indexed_lines_by_category={json.dumps(totals, sort_keys=True)}")
    if args.self_test:
        print("inventory rejection fixtures PASS (13)")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError) as error:
        sys.exit(f"privileged inventory FAILED: {error}")
