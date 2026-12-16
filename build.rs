//! Embeds the app icon and version information into memor.exe. GPUI loads the icon with
//! resource ID 1 for its windows, so the title bar and the taskbar use it too.

use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/app/memor.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out_dir = env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let out_dir = Path::new(&out_dir);
    // The repository path may hold non-ASCII characters, which rc.exe would read in the
    // ANSI code page. The icon is copied next to the generated script and named relatively.
    fs::copy("assets/app/memor.ico", out_dir.join("memor.ico")).expect("copy the icon");

    let version = env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let numbers: Vec<u16> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|part| part.parse().unwrap_or(0))
        .collect();
    let [major, minor, patch] = [0, 1, 2].map(|i| numbers.get(i).copied().unwrap_or(0));
    // Keep the script ASCII: rc.exe and windres then read it alike, with no code page pragma.
    let script = format!(
        r#"1 ICON "memor.ico"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "041104B0"
    BEGIN
      VALUE "FileDescription", "memoR"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "memor"
      VALUE "OriginalFilename", "memor.exe"
      VALUE "ProductName", "memoR"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x411, 1200
  END
END
"#
    );
    let rc = out_dir.join("memor.rc");
    fs::write(&rc, script).expect("write the resource script");
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .expect("compile the resource script");
}
