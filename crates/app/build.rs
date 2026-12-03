use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/openscreenrec.ico");
    println!("cargo:rerun-if-changed=assets/openscreenrec.manifest");
    println!("cargo:rerun-if-changed=assets/openscreenrec.rc");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    let ico_bytes = fs::read(manifest_dir.join("assets/openscreenrec.ico"))
        .expect("Failed to read assets/openscreenrec.ico");
    let manifest_bytes = fs::read(manifest_dir.join("assets/openscreenrec.manifest"))
        .expect("Failed to read assets/openscreenrec.manifest");

    let (icons, group_icon) = parse_ico(&ico_bytes);
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.2.0".to_string());
    let version_info = build_version_info(&version);

    let mut icon_entries: Vec<(u16, Vec<u8>)> = Vec::with_capacity(icons.len());
    for (idx, data) in icons.into_iter().enumerate() {
        icon_entries.push(((idx + 1) as u16, data));
    }

    // Resource types must be sorted ascending by ID: 3 (RT_ICON), 14 (RT_GROUP_ICON), 16 (RT_VERSION), 24 (RT_MANIFEST)
    let resources: Vec<(u16, Vec<(u16, Vec<u8>)>)> = vec![
        (3, icon_entries),
        (14, vec![(1, group_icon)]),
        (16, vec![(1, version_info)]),
        (24, vec![(1, manifest_bytes)]),
    ];

    let coff_obj = build_rsrc_coff(&resources);
    let obj_path = out_dir.join("openscreenrec_rsrc.o");
    fs::write(&obj_path, coff_obj).expect("Failed to write COFF resource object");

    println!(
        "cargo:rustc-link-arg-bin=openscreenrec={}",
        obj_path.display()
    );
}

fn parse_ico(ico: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    assert!(ico.len() >= 6, "Invalid .ico file");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(ico.len() >= 6 + count * 16, "Truncated .ico directory");

    let mut icons = Vec::with_capacity(count);
    let mut grp = Vec::with_capacity(6 + count * 14);
    grp.extend_from_slice(&ico[0..6]); // idReserved, idType=1, idCount

    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        assert!(offset + size <= ico.len(), "Truncated .ico image");
        icons.push(ico[offset..offset + size].to_vec());

        // GRPICONDIRENTRY: first 12 bytes match ICONDIRENTRY, followed by u16 nID (1-based)
        grp.extend_from_slice(&entry[0..12]);
        grp.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }

    (icons, grp)
}

fn encode_utf16_nul(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((s.len() + 1) * 2);
    for u in s.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn pad4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn build_ver_node(
    key: &str,
    w_type: u16,
    value: &[u8],
    value_len_override: Option<u16>,
    children: &[Vec<u8>],
) -> Vec<u8> {
    let mut buf = Vec::new();
    let val_len = value_len_override.unwrap_or(value.len() as u16);
    buf.extend_from_slice(&0u16.to_le_bytes()); // wLength placeholder
    buf.extend_from_slice(&val_len.to_le_bytes());
    buf.extend_from_slice(&w_type.to_le_bytes());
    buf.extend_from_slice(&encode_utf16_nul(key));
    pad4(&mut buf);

    if !value.is_empty() {
        buf.extend_from_slice(value);
        if !children.is_empty() {
            pad4(&mut buf);
        }
    }

    for (idx, child) in children.iter().enumerate() {
        buf.extend_from_slice(child);
        if idx + 1 < children.len() {
            pad4(&mut buf);
        }
    }

    let total_len = (buf.len() as u16).to_le_bytes();
    buf[0] = total_len[0];
    buf[1] = total_len[1];
    buf
}

fn build_version_info(version: &str) -> Vec<u8> {
    let mut parts = version.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(2);
    let patch = parts.next().unwrap_or(0);
    let build = parts.next().unwrap_or(0);

    let ver_ms = ((major as u32) << 16) | (minor as u32);
    let ver_ls = ((patch as u32) << 16) | (build as u32);

    let mut fixed = Vec::with_capacity(52);
    fixed.extend_from_slice(&0xFEEF04BDu32.to_le_bytes()); // dwSignature
    fixed.extend_from_slice(&0x00010000u32.to_le_bytes()); // dwStrucVersion
    fixed.extend_from_slice(&ver_ms.to_le_bytes());
    fixed.extend_from_slice(&ver_ls.to_le_bytes());
    fixed.extend_from_slice(&ver_ms.to_le_bytes());
    fixed.extend_from_slice(&ver_ls.to_le_bytes());
    fixed.extend_from_slice(&0x0000003Fu32.to_le_bytes()); // VS_FFI_FILEFLAGSMASK
    fixed.extend_from_slice(&0u32.to_le_bytes()); // dwFileFlags
    fixed.extend_from_slice(&0x00040004u32.to_le_bytes()); // VOS_NT_WINDOWS32
    fixed.extend_from_slice(&0x00000001u32.to_le_bytes()); // VFT_APP
    fixed.extend_from_slice(&0u32.to_le_bytes()); // dwFileSubtype
    fixed.extend_from_slice(&0u32.to_le_bytes()); // dwFileDateMS
    fixed.extend_from_slice(&0u32.to_le_bytes()); // dwFileDateLS

    let strings_spec = [
        ("CompanyName", "OpenScreenRec Project"),
        ("FileDescription", "OpenScreenRec Screen Recorder"),
        ("FileVersion", version),
        ("InternalName", "openscreenrec"),
        (
            "LegalCopyright",
            "Copyright (c) 2026 OpenScreenRec Project (MIT License)",
        ),
        ("OriginalFilename", "openscreenrec.exe"),
        ("ProductName", "OpenScreenRec"),
        ("ProductVersion", version),
    ];

    let string_nodes: Vec<Vec<u8>> = strings_spec
        .iter()
        .map(|(k, v)| {
            let val = encode_utf16_nul(v);
            let wchars = (val.len() / 2) as u16;
            build_ver_node(k, 1, &val, Some(wchars), &[])
        })
        .collect();

    let string_table = build_ver_node("040904B0", 1, &[], Some(0), &string_nodes);
    let string_file_info = build_ver_node("StringFileInfo", 1, &[], Some(0), &[string_table]);

    let translation_val = [0x0409u16.to_le_bytes(), 0x04B0u16.to_le_bytes()].concat();
    let var_node = build_ver_node("Translation", 0, &translation_val, None, &[]);
    let var_file_info = build_ver_node("VarFileInfo", 1, &[], Some(0), &[var_node]);

    build_ver_node(
        "VS_VERSION_INFO",
        0,
        &fixed,
        None,
        &[string_file_info, var_file_info],
    )
}

fn push_dir_header(buf: &mut Vec<u8>, id_count: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    buf.extend_from_slice(&id_count.to_le_bytes()); // NumberOfIdEntries
}

fn build_rsrc_coff(resources: &[(u16, Vec<(u16, Vec<u8>)>)]) -> Vec<u8> {
    let mut rsrc = Vec::new();
    let mut reloc_offsets = Vec::new();

    // Level 1: Type directory
    let l1_dir_offset = rsrc.len();
    push_dir_header(&mut rsrc, resources.len() as u16);
    let l1_entries_offset = rsrc.len();
    rsrc.resize(rsrc.len() + resources.len() * 8, 0);

    // Level 2: Name/ID directories
    let mut l2_entry_positions = Vec::new();
    for (i, (type_id, items)) in resources.iter().enumerate() {
        let l2_dir_offset = rsrc.len() as u32;
        let entry_pos = l1_entries_offset + i * 8;
        rsrc[entry_pos..entry_pos + 4].copy_from_slice(&(*type_id as u32).to_le_bytes());
        rsrc[entry_pos + 4..entry_pos + 8]
            .copy_from_slice(&(0x8000_0000u32 | l2_dir_offset).to_le_bytes());

        push_dir_header(&mut rsrc, items.len() as u16);
        let l2_entries_offset = rsrc.len();
        rsrc.resize(rsrc.len() + items.len() * 8, 0);
        for (j, (res_id, data)) in items.iter().enumerate() {
            l2_entry_positions.push((l2_entries_offset + j * 8, *res_id, data.as_slice()));
        }
    }

    // Level 3: Language directories (0x0409)
    let mut data_entry_positions = Vec::new();
    for (entry_pos, res_id, data) in l2_entry_positions {
        let l3_dir_offset = rsrc.len() as u32;
        rsrc[entry_pos..entry_pos + 4].copy_from_slice(&(res_id as u32).to_le_bytes());
        rsrc[entry_pos + 4..entry_pos + 8]
            .copy_from_slice(&(0x8000_0000u32 | l3_dir_offset).to_le_bytes());

        push_dir_header(&mut rsrc, 1);
        let l3_entry_offset = rsrc.len();
        rsrc.extend_from_slice(&0x0409u32.to_le_bytes()); // English (US)
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // DataEntry offset placeholder
        data_entry_positions.push((l3_entry_offset, data));
    }

    // IMAGE_RESOURCE_DATA_ENTRY records
    let mut payload_positions = Vec::new();
    for (l3_entry_offset, data) in data_entry_positions {
        let data_entry_offset = rsrc.len() as u32;
        rsrc[l3_entry_offset + 4..l3_entry_offset + 8]
            .copy_from_slice(&data_entry_offset.to_le_bytes());

        reloc_offsets.push(rsrc.len() as u32);
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // OffsetToData (RVA, relocated)
        rsrc.extend_from_slice(&(data.len() as u32).to_le_bytes()); // Size
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // CodePage
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // Reserved
        payload_positions.push((data_entry_offset as usize, data));
    }

    // Payloads (4-byte aligned)
    for (data_entry_offset, data) in payload_positions {
        pad4(&mut rsrc);
        let payload_offset = rsrc.len() as u32;
        rsrc[data_entry_offset..data_entry_offset + 4]
            .copy_from_slice(&payload_offset.to_le_bytes());
        rsrc.extend_from_slice(data);
    }
    pad4(&mut rsrc);

    let _ = l1_dir_offset;
    let raw_data_offset = 20u32 + 40u32;
    let reloc_table_offset = raw_data_offset + rsrc.len() as u32;
    let sym_table_offset = reloc_table_offset + (reloc_offsets.len() as u32) * 10;

    let mut coff = Vec::with_capacity(sym_table_offset as usize + 18 + 4);
    // IMAGE_FILE_HEADER (AMD64)
    coff.extend_from_slice(&0x8664u16.to_le_bytes()); // Machine
    coff.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    coff.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    coff.extend_from_slice(&sym_table_offset.to_le_bytes()); // PointerToSymbolTable
    coff.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    coff.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    coff.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // IMAGE_SECTION_HEADER (.rsrc)
    coff.extend_from_slice(b".rsrc\0\0\0");
    coff.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    coff.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    coff.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    coff.extend_from_slice(&raw_data_offset.to_le_bytes()); // PointerToRawData
    coff.extend_from_slice(&reloc_table_offset.to_le_bytes()); // PointerToRelocations
    coff.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    coff.extend_from_slice(&(reloc_offsets.len() as u16).to_le_bytes()); // NumberOfRelocations
    coff.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    coff.extend_from_slice(&0x4000_0040u32.to_le_bytes()); // IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ

    // Section raw data
    coff.extend_from_slice(&rsrc);

    // Relocations (IMAGE_REL_AMD64_ADDR32NB = 3)
    for off in reloc_offsets {
        coff.extend_from_slice(&off.to_le_bytes()); // VirtualAddress
        coff.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex (.rsrc)
        coff.extend_from_slice(&3u16.to_le_bytes()); // Type = IMAGE_REL_AMD64_ADDR32NB
    }

    // Symbol table: .rsrc static section symbol
    coff.extend_from_slice(b".rsrc\0\0\0");
    coff.extend_from_slice(&0u32.to_le_bytes()); // Value
    coff.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    coff.extend_from_slice(&0u16.to_le_bytes()); // Type
    coff.push(3); // StorageClass = IMAGE_SYM_CLASS_STATIC
    coff.push(0); // NumberOfAuxSymbols

    // String table (empty, 4-byte size)
    coff.extend_from_slice(&4u32.to_le_bytes());

    let _ = Path::new("");
    coff
}
