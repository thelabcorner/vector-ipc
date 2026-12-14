//! Reproducible native build for VectorIPC.
//!
//! Compiles the vendored, pinned copy of the upstream C sources under
//! `vendor/` — byte-identical to
//! https://github.com/thelabcorner/vector-ipc tag `v0.1.3`
//! (commit `13696f3e2d6965961db924ffab5f690ec628a3d7`), MIT license
//! included. `vendor/MANIFEST.sha256` records the provenance and the
//! SHA-256 of every vendored file; this script verifies all digests
//! before compiling and fails the build on any mismatch, so a routine
//! build needs no network, no git checkout, and no sibling paths.
//!
//! Source list mirrors the upstream CMake `vectoripc` static library
//! (CMakeLists.txt):
//!
//! - `vendor/src/core/vipc_protocol.c`     (always)
//! - `vendor/src/core/vipc_status.c`       (always)
//! - `vendor/src/platform/win/vipc_win_pipe.c`    (Windows targets)
//! - `vendor/src/platform/posix/vipc_posix_unimplemented.c` (others)
//!
//! Deliberately excluded: the ExtendScript ExternalObject adapter and
//! its ESABI dependency (no FetchContent, no network), tests, and
//! benchmarks (the CMake/`npm test` gate owns those upstream).
//!
//! Warning flags mirror CMake for MSVC (`/W4 /WX /sdl`) and other
//! compilers (`-Wall -Wextra -Wpedantic -Wshadow -Wconversion`).
//! Windows defines mirror the CMake target (`WIN32_LEAN_AND_MEAN`,
//! `NOMINMAX`, `_WIN32_WINNT=0x0601`), and `advapi32` is linked
//! publicly on Windows targets, exactly as the CMake target declares
//! it. One documented deviation: CMake's `/guard:cf` is an INTERFACE
//! link option there; Cargo does not propagate it through a sys
//! crate, so consumers needing Control Flow Guard add it at their
//! final link.

use std::path::{Path, PathBuf};

fn main() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let vendor = crate_dir.join("vendor");

    // Known-vector self-check so a broken SHA-256 fails loudly here
    // rather than silently accepting tampered vendored sources.
    assert_eq!(
        to_hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );

    verify_manifest(&vendor);

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    let platform_source = if target_os == "windows" {
        "src/platform/win/vipc_win_pipe.c"
    } else {
        "src/platform/posix/vipc_posix_unimplemented.c"
    };
    let sources = [
        vendor.join("src/core/vipc_protocol.c"),
        vendor.join("src/core/vipc_status.c"),
        vendor.join(platform_source),
    ];
    for source in &sources {
        assert!(
            source.is_file(),
            "vendored VectorIPC source missing: {}",
            source.display()
        );
        println!("cargo:rerun-if-changed={}", source.display());
    }
    println!(
        "cargo:rerun-if-changed={}",
        vendor.join("MANIFEST.sha256").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        vendor.join("include").display()
    );
    println!("cargo:rerun-if-env-changed=CC");
    println!("cargo:rerun-if-env-changed=CFLAGS");

    let mut build = cc::Build::new();
    build
        .files(&sources)
        .include(vendor.join("include"))
        // Upstream CMake also adds src/ as a private include; none of
        // the vendored translation units include private headers, but
        // keep parity so a future vendored refresh stays drop-in.
        .include(vendor.join("src"))
        .std("c11");

    let is_msvc = build.get_compiler().is_like_msvc();
    if is_msvc {
        build.flag("/W4").flag("/WX").flag("/sdl");
    } else if target_os == "windows" {
        build.flag("-Wall").flag("-Wextra").flag("-Wpedantic");
    } else {
        build
            .flag("-Wall")
            .flag("-Wextra")
            .flag("-Wpedantic")
            .flag("-Wshadow")
            .flag("-Wconversion");
    }

    if target_os == "windows" {
        build
            .define("WIN32_LEAN_AND_MEAN", None)
            .define("NOMINMAX", None)
            .define("_WIN32_WINNT", Some("0x0601"));
        // Target-specific public link, mirroring CMake `advapi32`.
        println!("cargo:rustc-link-lib=advapi32");
    }

    build.compile("vectoripc");
}

/// Verify every vendored file against `vendor/MANIFEST.sha256`.
/// Format: `<64-hex sha256><two spaces><path relative to vendor/>`,
/// `#` lines are provenance comments.
fn verify_manifest(vendor: &Path) {
    let manifest_path = vendor.join("MANIFEST.sha256");
    let manifest = std::fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", manifest_path.display()));
    let mut remaining = std::collections::BTreeSet::from([
        "LICENSE",
        "include/vectoripc/vipc.h",
        "include/vectoripc/vipc_protocol.h",
        "src/core/vipc_protocol.c",
        "src/core/vipc_status.c",
        "src/platform/posix/vipc_posix_unimplemented.c",
        "src/platform/win/vipc_win_pipe.c",
    ]);
    for (line_no, raw_line) in manifest.lines().enumerate() {
        let line = raw_line.trim().trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, "  ");
        let expected = parts.next().unwrap_or("");
        let rel = parts.next().unwrap_or("").trim();
        assert!(
            expected.len() == 64
                && expected.bytes().all(|b| b.is_ascii_hexdigit())
                && !rel.is_empty(),
            "MANIFEST.sha256:{} malformed line: {line:?}",
            line_no + 1
        );
        assert!(
            remaining.remove(rel),
            "unexpected or duplicate manifest path: {rel}"
        );
        let path = vendor.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("cannot read vendored file {}: {e}", path.display()));
        let actual = to_hex(&sha256(&bytes));
        assert!(
            actual.eq_ignore_ascii_case(expected),
            "vendored file digest mismatch for {rel}: expected {expected}, got {actual}. \
             The vendored tree is pinned to VectorIPC v0.1.3; regenerate MANIFEST.sha256 \
             only from a verified upstream tag tree."
        );
    }
    assert!(
        remaining.is_empty(),
        "MANIFEST.sha256 missing files: {remaining:?}"
    );
}

fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Minimal self-contained SHA-256 (FIPS 180-4) — build-script only,
/// no external crypto dependency.
fn sha256(input: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}
