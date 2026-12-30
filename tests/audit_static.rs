//! Workspace-wide static gates: forbidden crates, forbidden APIs, and zero network imports.

use std::fs;
use std::path::{Path, PathBuf};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_u16(b: &[u8], off: usize) -> Option<u16> {
    b.get(off..off + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_cstr(b: &[u8], off: usize) -> Option<String> {
    let rest = b.get(off..)?;
    let end = rest.iter().position(|&c| c == 0)?;
    Some(String::from_utf8_lossy(&rest[..end]).into_owned())
}

/// Parse the PE import directory (and delay-import directory) for module names.
fn pe_imported_modules(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let Some(e_lfanew) = read_u32(bytes, 0x3C).map(|v| v as usize) else {
        return out;
    };
    if bytes.get(e_lfanew..e_lfanew + 4) != Some(b"PE\0\0") {
        return out;
    }
    let coff = e_lfanew + 4;
    let Some(num_sections) = read_u16(bytes, coff + 2).map(|v| v as usize) else {
        return out;
    };
    let Some(opt_size) = read_u16(bytes, coff + 16).map(|v| v as usize) else {
        return out;
    };
    let opt = coff + 20;
    let Some(magic) = read_u16(bytes, opt) else {
        return out;
    };
    let (dd_off, num_dd_off) = match magic {
        0x10B => (opt + 96, opt + 92),
        0x20B => (opt + 112, opt + 108),
        _ => return out,
    };
    let Some(num_dirs) = read_u32(bytes, num_dd_off).map(|v| v as usize) else {
        return out;
    };
    let section_table = opt + opt_size;

    let mut sections: Vec<(usize, usize, usize)> = Vec::new();
    for i in 0..num_sections {
        let s = section_table + i * 40;
        let Some(vsize) = read_u32(bytes, s + 8).map(|v| v as usize) else {
            return out;
        };
        let Some(va) = read_u32(bytes, s + 12).map(|v| v as usize) else {
            return out;
        };
        let Some(raw_size) = read_u32(bytes, s + 16).map(|v| v as usize) else {
            return out;
        };
        let Some(raw_ptr) = read_u32(bytes, s + 20).map(|v| v as usize) else {
            return out;
        };
        sections.push((va, vsize.max(raw_size), raw_ptr));
    }

    let rva_to_off = |rva: usize| -> Option<usize> {
        sections
            .iter()
            .find(|(va, size, _)| rva >= *va && rva < va.saturating_add(*size))
            .map(|(va, _, ptr)| ptr + (rva - va))
    };

    for dir_idx in [1usize, 13usize] {
        if dir_idx >= num_dirs {
            continue;
        }
        let dir = dd_off + dir_idx * 8;
        let Some(rva) = read_u32(bytes, dir).map(|v| v as usize) else {
            continue;
        };
        if rva == 0 {
            continue;
        }
        let Some(mut off) = rva_to_off(rva) else {
            continue;
        };
        let stride = if dir_idx == 1 { 20 } else { 32 };
        let name_field = if dir_idx == 1 { 12 } else { 4 };
        for _ in 0..4096 {
            let Some(name_rva) = read_u32(bytes, off + name_field).map(|v| v as usize) else {
                break;
            };
            if name_rva == 0 {
                break;
            }
            if let Some(no) = rva_to_off(name_rva) {
                if let Some(name) = read_cstr(bytes, no) {
                    out.push(name.to_ascii_uppercase());
                }
            }
            off += stride;
        }
    }
    out
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|n| n.to_str()) == Some("target") {
                continue;
            }
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

#[test]
fn audit_normal_dependency_tree_has_no_forbidden_crates() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let run_tree = |extra: &[&str]| {
        let mut args = vec!["tree", "-e", "normal", "--prefix", "none"];
        args.extend_from_slice(extra);
        std::process::Command::new(&cargo)
            .args(&args)
            .current_dir(workspace_root())
            .output()
            .expect("cargo tree must run")
    };
    // Prefer the offline resolve (registry cache); fall back to an online resolve in a cold CI cache.
    let mut output = run_tree(&["--offline"]);
    if !output.status.success() {
        output = run_tree(&[]);
    }
    assert!(
        output.status.success(),
        "cargo tree -e normal failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let blacklist = [
        "opencv",
        "nokhwa",
        "tokio",
        "async-std",
        "reqwest",
        "hyper",
        "tungstenite",
        "image",
        "serde",
        "serde_json",
        "serde_derive",
        "bincode",
        "escapi",
        "criterion",
    ];
    let mut seen = 0usize;
    for line in text.lines() {
        let name = line.split_whitespace().next().unwrap_or("");
        if name.is_empty() {
            continue;
        }
        seen += 1;
        assert!(
            !blacklist.contains(&name),
            "forbidden crate in the normal dependency graph: {name}"
        );
    }
    assert!(seen > 0, "cargo tree -e normal produced no packages");
    // The lock file must still exist and stay in sync with the manifests.
    assert!(workspace_root().join("Cargo.lock").exists());
}

#[test]
fn audit_workspace_manifests_have_no_forbidden_dependencies() {
    let root = workspace_root();
    let manifests = [
        root.join("Cargo.toml"),
        root.join("crates/optic-protocol/Cargo.toml"),
        root.join("crates/optic-core/Cargo.toml"),
    ];
    let blacklist = [
        "opencv",
        "nokhwa",
        "tokio",
        "async-std",
        "reqwest",
        "hyper",
        "tungstenite",
        "image",
        "serde",
        "bincode",
        "escapi",
        "criterion",
    ];
    for manifest in manifests {
        let Ok(text) = fs::read_to_string(&manifest) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            for name in blacklist {
                let starts = line.starts_with(&format!("{name} "))
                    || line.starts_with(&format!("{name}="))
                    || line.starts_with(&format!("{name} ="));
                assert!(
                    !starts,
                    "forbidden dependency `{name}` in {}",
                    manifest.display()
                );
            }
        }
    }
}

#[test]
fn audit_protocol_crate_stays_dependency_free() {
    let manifest = workspace_root().join("crates/optic-protocol/Cargo.toml");
    let text = fs::read_to_string(&manifest).expect("protocol manifest must exist");
    let deps = text
        .split("[dependencies]")
        .nth(1)
        .unwrap_or("")
        .split("\n[")
        .next()
        .unwrap_or("");
    assert!(
        deps.trim().is_empty(),
        "optic-protocol must stay zero-dependency, found: {deps:?}"
    );
}

#[test]
fn audit_sources_for_forbidden_apis() {
    let root = workspace_root();
    let mut files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut files);
    collect_rs_files(&root.join("apps"), &mut files);
    let banned = [
        "LockWorkStation",
        "SendInput",
        "SystemTime::now",
        "std::net",
        "TcpStream",
        "UdpSocket",
        "ws2_32",
        "wsock32",
        "winhttp",
        "wininet",
    ];
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let lower = text.to_ascii_lowercase();
        for token in banned {
            let needle = token.to_ascii_lowercase();
            assert!(
                !lower.contains(&needle),
                "forbidden API/dependency `{token}` in {}",
                file.display()
            );
        }
    }
}

#[test]
fn audit_host_binary_zero_network_imports() {
    let exe_path = workspace_root().join("target/release/optic-host.exe");
    if !exe_path.exists() {
        return; // PE scan only runs when the release host binary has been built
    }
    let bytes = fs::read(&exe_path).expect("failed to read optic-host.exe");
    let modules = pe_imported_modules(&bytes);
    assert!(
        !modules.is_empty(),
        "PE import table parse produced no modules; parser or binary is broken"
    );
    let forbidden = [
        "WS2_32.DLL",
        "WSOCK32.DLL",
        "WINHTTP.DLL",
        "WININET.DLL",
        "HTTPAPI.DLL",
        "DNSAPI.DLL",
    ];
    for m in &modules {
        assert!(
            !forbidden.contains(&m.as_str()),
            "network library imported by optic-host.exe: {m}"
        );
    }
}

#[test]
fn pe_import_parser_handles_a_minimal_pe() {
    // Build a minimal PE32+ image with one section and one import descriptor -> "WS2_32.DLL".
    let mut b = vec![0u8; 0x400];
    b[0..2].copy_from_slice(b"MZ");
    b[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    b[0x80..0x84].copy_from_slice(b"PE\0\0");
    let coff = 0x84;
    b[coff + 2..coff + 4].copy_from_slice(&1u16.to_le_bytes()); // sections
    b[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes()); // opt header size
    let opt = coff + 20;
    b[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
    b[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // num dirs
    // data dir 1 (import) sits at opt + 112 + 1 * 8
    b[opt + 120..opt + 124].copy_from_slice(&0x1000u32.to_le_bytes()); // import RVA
    let sec = opt + 0xF0;
    b[sec + 8..sec + 12].copy_from_slice(&0x400u32.to_le_bytes()); // vsize
    b[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // va
    b[sec + 16..sec + 20].copy_from_slice(&0x400u32.to_le_bytes()); // raw size
    b[sec + 20..sec + 24].copy_from_slice(&0x200u32.to_le_bytes()); // raw ptr

    // import descriptor at RVA 0x1000 -> file 0x200
    let desc = 0x200;
    b[desc + 12..desc + 16].copy_from_slice(&0x1100u32.to_le_bytes()); // name RVA
    // name at RVA 0x1100 -> file 0x300
    let name = b"WS2_32.DLL\0";
    b[0x300..0x300 + name.len()].copy_from_slice(name);

    let modules = pe_imported_modules(&b);
    assert_eq!(modules, vec!["WS2_32.DLL".to_string()], "modules={modules:?}");
}
