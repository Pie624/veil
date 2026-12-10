#[path = "src/icon_draw.rs"]
mod icon_draw;

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=src/icon_draw.rs");
    println!("cargo:rerun-if-changed=ui");

    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new().with_style("cupertino".into()),
    )
    .expect("Slint build failed");

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
    let images: Vec<(u32, Vec<u8>)> =
        sizes.iter().map(|&s| (s, icon_draw::draw_icon(s, true))).collect();
    let ico_path = out.join("veil.ico");
    std::fs::write(&ico_path, icon_draw::encode_ico(&images)).unwrap();

    let version = env!("CARGO_PKG_VERSION");
    let v: Vec<&str> = version.split('.').collect();
    let rc = format!(
        r#"LANGUAGE 0x09, 0x01
1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileDescription", "Veil"
      VALUE "ProductName", "Veil"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "Veil.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico_path.display().to_string().replace('\\', "\\\\"),
        a = v[0],
        b = v[1],
        c = v[2],
    );
    let rc_path = out.join("veil.rc");
    std::fs::write(&rc_path, rc).unwrap();
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
