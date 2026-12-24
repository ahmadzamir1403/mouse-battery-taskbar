//! Pure-Rust PE/COFF `.rsrc` object generator.
//! Embeds `assets/app_icon.ico` (RT_ICON + RT_GROUP_ICON #1) and a Windows 11
//! PerMonitorV2 DPI-aware manifest (RT_MANIFEST #1) directly into the linked `.exe`
//! without requiring external `windres.exe` or `rc.exe`.

use std::env;
use std::fs;
use std::path::PathBuf;

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_MANIFEST: u32 = 24;
const LANG_EN_US: u32 = 0x0409;

const MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity version="2.4.0.0" processorArchitecture="amd64" name="MouseBatteryTaskbar" type="win32"/>
  <description>Wireless Mouse Battery Taskbar Indicator</description>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

struct ResItem {
    id: u32,
    data: Vec<u8>,
}

struct ResTypeGroup {
    type_id: u32,
    items: Vec<ResItem>,
}

fn read_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn push_u16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn push_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn parse_ico(ico: &[u8]) -> (Vec<ResItem>, Vec<u8>) {
    assert!(ico.len() >= 6, "Invalid ICO file");
    let count = read_u16(ico, 4) as usize;
    assert!(
        count > 0 && ico.len() >= 6 + count * 16,
        "Truncated ICO header"
    );

    let mut icons = Vec::with_capacity(count);
    let mut grp = Vec::with_capacity(6 + count * 14);
    push_u16(&mut grp, 0); // reserved
    push_u16(&mut grp, 1); // type = 1 (icon)
    push_u16(&mut grp, count as u16);

    for i in 0..count {
        let e = 6 + i * 16;
        let bytes_in_res = read_u32(ico, e + 8) as usize;
        let image_off = read_u32(ico, e + 12) as usize;
        let icon_id = (i + 1) as u16;

        // GRPICONDIRENTRY is first 12 bytes of ICONDIRENTRY + u16 nID
        grp.extend_from_slice(&ico[e..e + 12]);
        push_u16(&mut grp, icon_id);

        icons.push(ResItem {
            id: icon_id as u32,
            data: ico[image_off..image_off + bytes_in_res].to_vec(),
        });
    }

    (icons, grp)
}

fn build_rsrc_coff(groups: &[ResTypeGroup]) -> Vec<u8> {
    // 1. Build .rsrc section bytes & collect relocation offsets for DataEntry.OffsetToData
    let mut rsrc = Vec::new();
    let mut relocs: Vec<u32> = Vec::new();

    // Compute layout offsets:
    // Root Dir: 16 + 8 * num_types
    let num_types = groups.len();
    let root_size = 16 + 8 * num_types;

    // Name/ID dirs (one per type)
    let mut id_dir_offsets = Vec::with_capacity(num_types);
    let mut cursor = root_size;
    for g in groups {
        id_dir_offsets.push(cursor);
        cursor += 16 + 8 * g.items.len();
    }

    // Language dirs (one per item, 1 entry each -> 24 bytes each)
    let mut lang_dir_offsets: Vec<Vec<usize>> = Vec::with_capacity(num_types);
    for g in groups {
        let mut v = Vec::with_capacity(g.items.len());
        for _ in &g.items {
            v.push(cursor);
            cursor += 16 + 8;
        }
        lang_dir_offsets.push(v);
    }

    // Data entries (16 bytes each)
    let mut data_entry_offsets: Vec<Vec<usize>> = Vec::with_capacity(num_types);
    for g in groups {
        let mut v = Vec::with_capacity(g.items.len());
        for _ in &g.items {
            v.push(cursor);
            cursor += 16;
        }
        data_entry_offsets.push(v);
    }

    // Raw payloads (4-byte aligned)
    let mut payload_offsets: Vec<Vec<usize>> = Vec::with_capacity(num_types);
    for g in groups {
        let mut v = Vec::with_capacity(g.items.len());
        for item in &g.items {
            while cursor % 4 != 0 {
                cursor += 1;
            }
            v.push(cursor);
            cursor += item.data.len();
        }
        payload_offsets.push(v);
    }

    // Emit Root Dir
    push_u32(&mut rsrc, 0); // Characteristics
    push_u32(&mut rsrc, 0); // TimeDateStamp
    push_u16(&mut rsrc, 0); // MajorVersion
    push_u16(&mut rsrc, 0); // MinorVersion
    push_u16(&mut rsrc, 0); // NumberOfNamedEntries
    push_u16(&mut rsrc, num_types as u16); // NumberOfIdEntries
    for (ti, g) in groups.iter().enumerate() {
        push_u32(&mut rsrc, g.type_id);
        push_u32(&mut rsrc, 0x8000_0000 | (id_dir_offsets[ti] as u32));
    }

    // Emit ID Dirs
    for (ti, g) in groups.iter().enumerate() {
        assert_eq!(rsrc.len(), id_dir_offsets[ti]);
        push_u32(&mut rsrc, 0);
        push_u32(&mut rsrc, 0);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, 0);
        push_u16(&mut rsrc, g.items.len() as u16);
        for (ii, item) in g.items.iter().enumerate() {
            push_u32(&mut rsrc, item.id);
            push_u32(&mut rsrc, 0x8000_0000 | (lang_dir_offsets[ti][ii] as u32));
        }
    }

    // Emit Language Dirs
    for (ti, g) in groups.iter().enumerate() {
        for ii in 0..g.items.len() {
            assert_eq!(rsrc.len(), lang_dir_offsets[ti][ii]);
            push_u32(&mut rsrc, 0);
            push_u32(&mut rsrc, 0);
            push_u16(&mut rsrc, 0);
            push_u16(&mut rsrc, 0);
            push_u16(&mut rsrc, 0);
            push_u16(&mut rsrc, 1);
            push_u32(&mut rsrc, LANG_EN_US);
            push_u32(&mut rsrc, data_entry_offsets[ti][ii] as u32);
        }
    }

    // Emit Data Entries (recording ADDR32NB relocation for OffsetToData)
    for (ti, g) in groups.iter().enumerate() {
        for (ii, item) in g.items.iter().enumerate() {
            assert_eq!(rsrc.len(), data_entry_offsets[ti][ii]);
            relocs.push(rsrc.len() as u32);
            push_u32(&mut rsrc, payload_offsets[ti][ii] as u32); // OffsetToData (RVA via reloc)
            push_u32(&mut rsrc, item.data.len() as u32); // Size
            push_u32(&mut rsrc, 0); // CodePage
            push_u32(&mut rsrc, 0); // Reserved
        }
    }

    // Emit Payloads
    for (ti, g) in groups.iter().enumerate() {
        for (ii, item) in g.items.iter().enumerate() {
            pad4(&mut rsrc);
            assert_eq!(rsrc.len(), payload_offsets[ti][ii]);
            rsrc.extend_from_slice(&item.data);
        }
    }
    pad4(&mut rsrc);

    // 2. Wrap `.rsrc` in a valid x86_64 COFF object file
    let raw_data_ptr = 20 + 40; // COFF header + 1 section header
    let reloc_ptr = raw_data_ptr + rsrc.len();
    let symtab_ptr = reloc_ptr + relocs.len() * 10;

    let mut obj = Vec::with_capacity(symtab_ptr + 22);

    // COFF File Header (20 bytes)
    push_u16(&mut obj, 0x8664); // IMAGE_FILE_MACHINE_AMD64
    push_u16(&mut obj, 1); // NumberOfSections
    push_u32(&mut obj, 0); // TimeDateStamp
    push_u32(&mut obj, symtab_ptr as u32); // PointerToSymbolTable
    push_u32(&mut obj, 1); // NumberOfSymbols
    push_u16(&mut obj, 0); // SizeOfOptionalHeader
    push_u16(&mut obj, 0); // Characteristics

    // Section Header ".rsrc" (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0");
    push_u32(&mut obj, 0); // VirtualSize
    push_u32(&mut obj, 0); // VirtualAddress
    push_u32(&mut obj, rsrc.len() as u32); // SizeOfRawData
    push_u32(&mut obj, raw_data_ptr as u32); // PointerToRawData
    push_u32(&mut obj, reloc_ptr as u32); // PointerToRelocations
    push_u32(&mut obj, 0); // PointerToLinenumbers
    push_u16(&mut obj, relocs.len() as u16); // NumberOfRelocations
    push_u16(&mut obj, 0); // NumberOfLinenumbers
    push_u32(&mut obj, 0x4000_0040); // INITIALIZED_DATA | MEM_READ

    // Section raw data
    obj.extend_from_slice(&rsrc);

    // Relocations (10 bytes each): IMAGE_REL_AMD64_ADDR32NB = 0x0003
    for off in &relocs {
        push_u32(&mut obj, *off); // VirtualAddress within .rsrc
        push_u32(&mut obj, 0); // SymbolTableIndex = 0 (.rsrc section symbol)
        push_u16(&mut obj, 0x0003); // IMAGE_REL_AMD64_ADDR32NB
    }

    // Symbol Table (18 bytes): Symbol 0 = ".rsrc"
    obj.extend_from_slice(b".rsrc\0\0\0");
    push_u32(&mut obj, 0); // Value
    push_u16(&mut obj, 1); // SectionNumber (1-based)
    push_u16(&mut obj, 0); // Type
    obj.push(3); // StorageClass = IMAGE_SYM_CLASS_STATIC
    obj.push(0); // NumberOfAuxSymbols

    // Empty String Table (4 bytes)
    push_u32(&mut obj, 4);

    obj
}

fn main() {
    println!("cargo:rerun-if-changed=assets/app_icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let ico_path = PathBuf::from("assets/app_icon.ico");
    let ico_bytes = fs::read(&ico_path).expect("Missing assets/app_icon.ico");
    let (icon_items, group_icon_data) = parse_ico(&ico_bytes);

    // Resource types MUST be sorted in ascending numeric order: 3, 14, 24
    let groups = vec![
        ResTypeGroup {
            type_id: RT_ICON,
            items: icon_items,
        },
        ResTypeGroup {
            type_id: RT_GROUP_ICON,
            items: vec![ResItem {
                id: 1,
                data: group_icon_data,
            }],
        },
        ResTypeGroup {
            type_id: RT_MANIFEST,
            items: vec![ResItem {
                id: 1,
                data: MANIFEST_XML.as_bytes().to_vec(),
            }],
        },
    ];

    let coff = build_rsrc_coff(&groups);
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj_path = out_dir.join("app_resources.o");
    fs::write(&obj_path, &coff).expect("Failed to write app_resources.o");

    println!("cargo:rustc-link-arg={}", obj_path.display());
}
