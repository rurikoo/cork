use std::collections::HashSet;
use std::fs;
use std::path::Path;

const ELFMAG: [u8; 4] = [0x7f, b'E', b'L', b'F'];
const ELFCLASS64: u8 = 2;
const EM_X86_64: u16 = 62;
const SHT_DYNSYM: u32 = 11;
const SHN_UNDEF: u16 = 0;
const FOCUSED_ANDROID_LOG: &[u8] = b"[FLog::NativeInput] handleTextBoxFocused_AndroidLayer_:";

/// extracts all undefined dynamic symbol names from a 64-bit ELF binary
#[must_use]
pub fn get_undefined_symbols(path: &Path) -> HashSet<String> {
    let mut symbols = HashSet::new();
    let Ok(data) = fs::read(path) else {
        return symbols;
    };

    if data.len() < 64 || data[0..4] != ELFMAG || data[4] != ELFCLASS64 {
        return symbols;
    }

    let Ok(shoff_bytes) = data[0x28..0x30].try_into() else {
        return symbols;
    };
    let Ok(shentsize_bytes) = data[0x3a..0x3c].try_into() else {
        return symbols;
    };
    let Ok(shnum_bytes) = data[0x3c..0x3e].try_into() else {
        return symbols;
    };

    let shoff = u64::from_le_bytes(shoff_bytes) as usize;
    let shentsize = u16::from_le_bytes(shentsize_bytes) as usize;
    let shnum = u16::from_le_bytes(shnum_bytes) as usize;

    if shentsize < 64 || shoff.saturating_add(shnum.saturating_mul(shentsize)) > data.len() {
        return symbols;
    }

    // locate the SHT_DYNSYM section header
    let mut dynsym_hdr = None;
    for i in 0..shnum {
        let offset = shoff + i * shentsize;
        let Ok(sh_type_bytes) = data[offset + 4..offset + 8].try_into() else {
            continue;
        };
        let sh_type = u32::from_le_bytes(sh_type_bytes);
        if sh_type == SHT_DYNSYM {
            dynsym_hdr = Some(offset);
            break;
        }
    }

    let Some(sym_hdr_offset) = dynsym_hdr else {
        return symbols;
    };

    let Ok(sym_sh_link_bytes) = data[sym_hdr_offset + 0x28..sym_hdr_offset + 0x2c].try_into()
    else {
        return symbols;
    };
    let Ok(sym_table_offset_bytes) = data[sym_hdr_offset + 0x18..sym_hdr_offset + 0x20].try_into()
    else {
        return symbols;
    };
    let Ok(sym_table_size_bytes) = data[sym_hdr_offset + 0x20..sym_hdr_offset + 0x28].try_into()
    else {
        return symbols;
    };

    let sym_sh_link = u32::from_le_bytes(sym_sh_link_bytes) as usize;
    let sym_table_offset = u64::from_le_bytes(sym_table_offset_bytes) as usize;
    let sym_table_size = u64::from_le_bytes(sym_table_size_bytes) as usize;

    if sym_sh_link >= shnum {
        return symbols;
    }

    let strtab_hdr_offset = shoff + sym_sh_link * shentsize;
    let Ok(strtab_offset_bytes) =
        data[strtab_hdr_offset + 0x18..strtab_hdr_offset + 0x20].try_into()
    else {
        return symbols;
    };
    let Ok(strtab_size_bytes) = data[strtab_hdr_offset + 0x20..strtab_hdr_offset + 0x28].try_into()
    else {
        return symbols;
    };

    let strtab_offset = u64::from_le_bytes(strtab_offset_bytes) as usize;
    let strtab_size = u64::from_le_bytes(strtab_size_bytes) as usize;

    if sym_table_offset.saturating_add(sym_table_size) > data.len()
        || strtab_offset.saturating_add(strtab_size) > data.len()
    {
        return symbols;
    }

    let sym_entries = sym_table_size / 24; // Elf64_Sym is 24 bytes
    for i in 0..sym_entries {
        let entry_offset = sym_table_offset + i * 24;
        let Ok(st_name_bytes) = data[entry_offset..entry_offset + 4].try_into() else {
            continue;
        };
        let Ok(st_shndx_bytes) = data[entry_offset + 6..entry_offset + 8].try_into() else {
            continue;
        };

        let st_name = u32::from_le_bytes(st_name_bytes) as usize;
        let st_shndx = u16::from_le_bytes(st_shndx_bytes);

        if st_shndx == SHN_UNDEF && st_name != 0 && st_name < strtab_size {
            let str_start = strtab_offset + st_name;
            let str_slice = &data[str_start..strtab_offset + strtab_size];
            if let Some(null_pos) = str_slice.iter().position(|&b| b == 0)
                && null_pos > 0
                && let Ok(name) = std::str::from_utf8(&str_slice[..null_pos])
            {
                symbols.insert(name.to_string());
            }
        }
    }

    symbols
}

fn read_u16_le(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn read_u64_le(data: &[u8], offset: usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    Some(u64::from_le_bytes(data.get(offset..end)?.try_into().ok()?))
}

fn find_section(data: &[u8], target_name: &[u8]) -> Option<(u64, usize, usize)> {
    let shoff = usize::try_from(read_u64_le(data, 0x28)?).ok()?;
    let shentsize = usize::from(read_u16_le(data, 0x3a)?);
    let shnum = usize::from(read_u16_le(data, 0x3c)?);
    let shstrndx = usize::from(read_u16_le(data, 0x3e)?);
    let table_size = shnum.checked_mul(shentsize)?;
    let table_end = shoff.checked_add(table_size)?;
    if shentsize < 64 || shstrndx >= shnum || table_end > data.len() {
        return None;
    }
    let shstr_hdr = shoff + shstrndx * shentsize;
    let shstr_off = usize::try_from(read_u64_le(data, shstr_hdr + 0x18)?).ok()?;
    let shstr_size = usize::try_from(read_u64_le(data, shstr_hdr + 0x20)?).ok()?;
    let shstr = data.get(shstr_off..shstr_off.checked_add(shstr_size)?)?;

    for i in 0..shnum {
        let hdr = shoff + i * shentsize;
        let name_off = usize::try_from(read_u32_le(data, hdr)?).ok()?;
        let rest = shstr.get(name_off..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        if &rest[..end] == target_name {
            let addr = read_u64_le(data, hdr + 0x10)?;
            let off = usize::try_from(read_u64_le(data, hdr + 0x18)?).ok()?;
            let size = usize::try_from(read_u64_le(data, hdr + 0x20)?).ok()?;
            data.get(off..off.checked_add(size)?)?;
            return Some((addr, off, size));
        }
    }
    None
}

/// locate `RBX::TextBox`'s native-overlay hide byte offset in an `x86_64` `libroblox.so`
///
/// Android `NativeInput::handleTextBoxFocused_AndroidLayer_` unconditionally sets this flag
/// to `1` so OpenGL skips rendering text under Android's `EditText` overlay.
/// shortcut: `x86_64` ELF scan only, add an aarch64 decoder when arm64 support lands.
#[must_use]
pub fn find_textbox_hide_offset(path: &Path) -> Option<usize> {
    let data = fs::read(path).ok()?;
    find_textbox_hide_offset_bytes(&data)
}

fn find_textbox_hide_offset_bytes(data: &[u8]) -> Option<usize> {
    if data.len() < 64
        || data[0..4] != ELFMAG
        || data[4] != ELFCLASS64
        || read_u16_le(data, 0x12)? != EM_X86_64
    {
        return None;
    }

    let (ro_addr, ro_off, ro_size) = find_section(data, b".rodata")?;
    let rodata = data.get(ro_off..ro_off + ro_size)?;
    let str_pos = rodata
        .windows(FOCUSED_ANDROID_LOG.len())
        .position(|w| w == FOCUSED_ANDROID_LOG)?;
    let str_va = ro_addr.checked_add(u64::try_from(str_pos).ok()?)?;

    let (text_addr, text_off, text_size) = find_section(data, b".text")?;
    let text = data.get(text_off..text_off + text_size)?;

    // find RIP-relative `lea reg, [rip + disp32]` pointing at the log string
    for i in 0..text.len().saturating_sub(7) {
        if !matches!(text[i], 0x48 | 0x4c) || text[i + 1] != 0x8d || (text[i + 2] & 0xc7) != 0x05 {
            continue;
        }
        let disp = i32::from_le_bytes(text[i + 3..i + 7].try_into().ok()?);
        let next_va = text_addr.checked_add(u64::try_from(i + 7).ok()?)?;
        if next_va.wrapping_add_signed(i64::from(disp)) != str_va {
            continue;
        }
        let window_end = (i + 512).min(text.len());
        if let Some(offset) = scan_hide_flag_setter(&text[i + 7..window_end]) {
            return Some(offset);
        }
    }
    None
}

/// match `cmpb $0, disp32(%reg); jne rel8; movb $1, disp32(%reg)` with matching reg and disp32
fn scan_hide_flag_setter(code: &[u8]) -> Option<usize> {
    for i in 0..code.len() {
        let mut p = i;
        let ext = code.get(p).copied() == Some(0x41);
        if ext {
            p += 1;
        }
        if code.get(p).copied() != Some(0x80) {
            continue;
        }
        let modrm = *code.get(p + 1)?;
        if (modrm & 0xf8) != 0xb8 {
            continue;
        }
        let rm = modrm & 7;
        p += 2;
        if rm == 4 {
            if code.get(p).copied() != Some(0x24) {
                continue;
            }
            p += 1;
        }
        let disp_bytes: [u8; 4] = code.get(p..p + 4)?.try_into().ok()?;
        let disp = u32::from_le_bytes(disp_bytes);
        if !(0x100..=0x4000).contains(&disp) || code.get(p + 4).copied() != Some(0x00) {
            continue;
        }
        p += 5;

        // `jne rel8`
        if code.get(p).copied() != Some(0x75) || code.get(p + 1).is_none() {
            continue;
        }
        p += 2;

        // matching `movb $1, disp32(%reg)`
        if ext {
            if code.get(p).copied() != Some(0x41) {
                continue;
            }
            p += 1;
        }
        if code.get(p).copied() != Some(0xc6) || code.get(p + 1).copied() != Some(0x80 | rm) {
            continue;
        }
        p += 2;
        if rm == 4 {
            if code.get(p).copied() != Some(0x24) {
                continue;
            }
            p += 1;
        }
        if code.get(p..p + 4) == Some(disp_bytes.as_slice()) && code.get(p + 4).copied() == Some(1)
        {
            return usize::try_from(disp).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_invalid_elf() {
        let non_existent = Path::new("/non/existent/file.so");
        assert!(get_undefined_symbols(non_existent).is_empty());
    }

    #[test]
    fn test_real_elf() {
        let test_path = Path::new("/usr/lib/x86_64-linux-gnu/libm.so.6");
        if test_path.exists() {
            let syms = get_undefined_symbols(test_path);
            assert!(
                !syms.is_empty(),
                "libm.so.6 should have undefined dynamic symbols"
            );
        }
    }

    #[test]
    fn find_textbox_hide_offset_decodes_x86_64_pattern() {
        // build minimal 64-bit ELF with .shstrtab, .rodata, and .text
        let shstrtab = b"\0.shstrtab\0.rodata\0.text\0";
        let rodata = FOCUSED_ANDROID_LOG;
        let ro_addr: u64 = 0x1000;
        let text_addr: u64 = 0x2000;
        let disp_to_str: i32 = (ro_addr as i64 - (text_addr as i64 + 7)) as i32;
        let mut text = Vec::new();
        // lea rcx, [rip + disp_to_str]
        text.extend_from_slice(&[0x48, 0x8d, 0x0d]);
        text.extend_from_slice(&disp_to_str.to_le_bytes());
        // padding instruction
        text.push(0x90);
        // cmpb $0, 0xbe6(%r14); jne +0x1d; movb $1, 0xbe6(%r14)
        text.extend_from_slice(&[0x41, 0x80, 0xbe, 0xe6, 0x0b, 0x00, 0x00, 0x00]);
        text.extend_from_slice(&[0x75, 0x1d]);
        text.extend_from_slice(&[0x41, 0xc6, 0x86, 0xe6, 0x0b, 0x00, 0x00, 0x01]);

        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(&ELFMAG);
        elf[4] = ELFCLASS64;
        elf[0x12..0x14].copy_from_slice(&EM_X86_64.to_le_bytes());

        let shstr_off = elf.len();
        elf.extend_from_slice(shstrtab);
        let ro_off = elf.len();
        elf.extend_from_slice(rodata);
        let text_off = elf.len();
        elf.extend_from_slice(&text);

        let shoff = elf.len();
        let write_shdr = |buf: &mut Vec<u8>, name: u32, addr: u64, off: usize, size: usize| {
            let mut h = [0u8; 64];
            h[0..4].copy_from_slice(&name.to_le_bytes());
            h[0x10..0x18].copy_from_slice(&addr.to_le_bytes());
            h[0x18..0x20].copy_from_slice(&(off as u64).to_le_bytes());
            h[0x20..0x28].copy_from_slice(&(size as u64).to_le_bytes());
            buf.extend_from_slice(&h);
        };
        write_shdr(&mut elf, 0, 0, 0, 0);
        write_shdr(&mut elf, 1, 0, shstr_off, shstrtab.len());
        write_shdr(&mut elf, 11, ro_addr, ro_off, rodata.len());
        write_shdr(&mut elf, 19, text_addr, text_off, text.len());

        elf[0x28..0x30].copy_from_slice(&(shoff as u64).to_le_bytes());
        elf[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        elf[0x3c..0x3e].copy_from_slice(&4u16.to_le_bytes());
        elf[0x3e..0x40].copy_from_slice(&1u16.to_le_bytes());

        assert_eq!(find_textbox_hide_offset_bytes(&elf), Some(0xbe6));
    }

    #[test]
    fn find_textbox_hide_offset_rejects_overflowing_section_table() {
        let mut elf = vec![0u8; 64];
        elf[0..4].copy_from_slice(&ELFMAG);
        elf[4] = ELFCLASS64;
        elf[0x12..0x14].copy_from_slice(&EM_X86_64.to_le_bytes());
        elf[0x28..0x30].copy_from_slice(&u64::MAX.to_le_bytes());
        elf[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        elf[0x3c..0x3e].copy_from_slice(&1u16.to_le_bytes());
        elf[0x3e..0x40].copy_from_slice(&0u16.to_le_bytes());

        assert_eq!(find_textbox_hide_offset_bytes(&elf), None);
    }
}
