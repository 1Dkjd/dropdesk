//! Embeds assets/icon-*.png as the exe's icon (Explorer, taskbar, Alt+Tab) by writing a Windows
//! resource file by hand, so no extra build dependency or resource compiler is needed.
use std::{env, fs, path::PathBuf};

const SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

/// One .res record with numeric type and name ids.
fn record(out: &mut Vec<u8>, ty: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes()); // header size
    out.extend([0xFF, 0xFF]);
    out.extend(ty.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(id.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(0x1030u16.to_le_bytes()); // moveable | pure | discardable
    out.extend(0x0409u16.to_le_bytes()); // language
    out.extend(0u32.to_le_bytes()); // version
    out.extend(0u32.to_le_bytes()); // characteristics
    out.extend(data);
    pad4(out);
}

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets");
    let mut res = Vec::new();
    record(&mut res, 0, 0, &[]); // mandatory empty first record
    let mut group = vec![0, 0, 1, 0];
    group.extend((SIZES.len() as u16).to_le_bytes());
    for (i, s) in SIZES.iter().enumerate() {
        let png = fs::read(dir.join(format!("icon-{s}.png"))).expect("icon png");
        let id = (i + 1) as u16;
        record(&mut res, 3, id, &png); // RT_ICON
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        group.extend([dim, dim, 0, 0]);
        group.extend(1u16.to_le_bytes()); // planes
        group.extend(32u16.to_le_bytes()); // bits per pixel
        group.extend((png.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    record(&mut res, 14, 1, &group); // RT_GROUP_ICON
    let path = PathBuf::from(env::var("OUT_DIR").unwrap()).join("icon.res");
    fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}
